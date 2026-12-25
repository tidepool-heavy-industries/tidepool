//! Ordered project source resolution for initial capture and live reload.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{HaskellConfig, Result};

/// The `nix` executable that fetches the project's flake inputs when
/// `[haskell.flake_sources]` pins Haskell source outside the workspace. Set by
/// the packaged `exomonad` wrapper and the dev shell; otherwise the one on `PATH`.
const ENV_NIX_BIN: &str = "EXOMONAD_NIX_BIN";
/// When present, source admission uses only already available pinned inputs.
pub const ENV_NIX_OFFLINE: &str = "EXOMONAD_NIX_OFFLINE";

/// The workspace's Haskell source roots, in search order: the authored
/// `[haskell] source_roots` relative to `.exomonad`, then whatever
/// `[haskell.flake_sources]` selects out of the project's flake inputs.
///
/// One resolver, used both when a run freezes its capture and when a live
/// reload re-reads the same roots, so a reload cannot silently read a
/// different set of directories than the run started from.
pub fn resolve_source_roots(workspace: &Path, config: &HaskellConfig) -> Result<Vec<PathBuf>> {
    let base = workspace.join(".exomonad");
    let mut roots = Vec::new();
    for root in &config.source_roots {
        roots.push(base.join(root).canonicalize()?);
    }
    roots.extend(flake_source_roots(workspace, config)?);
    Ok(roots)
}

/// The `nix` executable Exomonad invokes. One resolution, shared by the fetch
/// that materializes a run's pinned inputs and by the lock `exomonad new` writes.
pub fn nix_bin() -> PathBuf {
    std::env::var_os(ENV_NIX_BIN).map_or_else(|| PathBuf::from("nix"), PathBuf::from)
}

/// Locking and source capture share the declared executable and network policy.
pub fn nix_command() -> std::process::Command {
    #[allow(
        clippy::disallowed_methods,
        reason = "one-shot Nix source admission; not a long-lived child"
    )]
    let mut command = std::process::Command::new(nix_bin());
    if std::env::var_os(ENV_NIX_OFFLINE).is_some() {
        command.arg("--offline");
    }
    command
}

/// Fetch the project's flake inputs and return the Haskell source directories
/// `[haskell.flake_sources]` selects from them, ordered by input name.
///
/// `nix flake archive` locks the project's `flake.nix`, fetches every input,
/// and reports where each one landed. The returned directories are ordinary
/// source roots from that point on: the caller captures them into this run's
/// frozen workspace exactly like an authored `source_roots` entry, so a pinned
/// dependency compiles through the same pipeline, reaches every actor through
/// the same resident include list, and is fingerprinted by the same content
/// walk. There is no separate dependency registry and no precompiled package.
///
/// The workspace is handed to `nix` the way any other `nix` command receives a
/// project directory, so a Git workspace contributes its tracked working-tree
/// files and a dirty `flake.nix` is read as written.
///
/// `[haskell.flake_overrides]` replaces an input with a local directory for
/// this run. The project's `flake.lock` is left alone while an override is in
/// play, so editing a dependency in place stays a working change rather than a
/// re-pin.
/// What `nix flake archive` answered for one project, and the state of the
/// flake files it answered for.
type ArchivedRoots = ((PathBuf, String), (FileStamp, FileStamp), Vec<PathBuf>);

/// A file's size and modification time, or `None` when it is absent.
type FileStamp = Option<(u64, std::time::SystemTime)>;

fn file_stamp(path: &Path) -> FileStamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// [`archive_flake_sources`], remembered while the project's flake files are
/// unchanged.
///
/// A pinned input is a store path fixed by `flake.lock`, so asking again while
/// `flake.nix` and `flake.lock` are unchanged evaluates the flake to learn what
/// is already known. Source status and drift are read on a timer for every
/// actor, which made that one `nix` process per actor every few seconds. An
/// override names a local directory whose contents can change under the same
/// flake files, so an overridden project is always asked again.
fn flake_source_roots(workspace: &Path, config: &HaskellConfig) -> Result<Vec<PathBuf>> {
    static REMEMBERED: std::sync::Mutex<Vec<ArchivedRoots>> = std::sync::Mutex::new(Vec::new());
    if config.flake_sources.is_empty() || !config.flake_overrides.is_empty() {
        return archive_flake_sources(workspace, config);
    }
    let key = (
        workspace.to_path_buf(),
        format!("{:?}", config.flake_sources),
    );
    let stamp = (
        file_stamp(&workspace.join("flake.nix")),
        file_stamp(&workspace.join("flake.lock")),
    );
    if let Ok(remembered) = REMEMBERED.lock() {
        if let Some((_, _, roots)) = remembered
            .iter()
            .find(|(known, known_stamp, _)| *known == key && *known_stamp == stamp)
        {
            return Ok(roots.clone());
        }
    }
    let roots = archive_flake_sources(workspace, config)?;
    // The lock file may have been written by the call above; stamp what is
    // there now, so the next read matches it.
    let stamp = (
        file_stamp(&workspace.join("flake.nix")),
        file_stamp(&workspace.join("flake.lock")),
    );
    if let Ok(mut remembered) = REMEMBERED.lock() {
        remembered.retain(|(known, _, _)| *known != key);
        remembered.push((key, stamp, roots.clone()));
    }
    Ok(roots)
}

fn archive_flake_sources(workspace: &Path, config: &HaskellConfig) -> Result<Vec<PathBuf>> {
    for input in config.flake_overrides.keys() {
        if !config.flake_sources.contains_key(input) {
            return Err(format!(
                "[haskell.flake_overrides] names {input:?}, which [haskell.flake_sources] does not use"
            )
            .into());
        }
    }
    if config.flake_sources.is_empty() {
        return Ok(Vec::new());
    }
    if !workspace.join("flake.nix").is_file() {
        return Err(format!(
            "[haskell.flake_sources] pins source through the project's flake, but {} has no flake.nix",
            workspace.display()
        )
        .into());
    }
    let base = workspace.join(".exomonad");
    let nix = nix_bin();
    let mut command = nix_command();
    command
        .arg("--extra-experimental-features")
        .arg("nix-command flakes")
        .args(["flake", "archive", "--json"]);
    if !config.flake_overrides.is_empty() {
        command.arg("--no-write-lock-file");
    }
    // `--override-input <name> path:<dir>` copies the whole directory into
    // the nix store (a `path:` URL, chosen deliberately elsewhere so the
    // workspace itself is handed to nix as a bare directory rather than
    // copying build trees). Fine for a small sibling checkout; slow for one
    // with build artifacts alongside it.
    for (input, path) in &config.flake_overrides {
        let directory = base.join(path).canonicalize()?;
        let directory = directory.to_str().ok_or_else(|| {
            format!("[haskell.flake_overrides] {input:?} is not a text path: {directory:?}")
        })?;
        command
            .arg("--override-input")
            .arg(input)
            .arg(format!("path:{directory}"));
    }
    let report = command.arg(workspace).output().map_err(|error| {
        format!(
            "cannot start {} to fetch flake inputs: {error}",
            nix.display()
        )
    })?;
    if !report.status.success() {
        return Err(format!(
            "cannot fetch the project's flake inputs ({}): {}",
            report.status,
            String::from_utf8_lossy(&report.stderr).trim()
        )
        .into());
    }
    #[derive(Deserialize)]
    struct Archive {
        #[serde(default)]
        inputs: BTreeMap<String, ArchivedInput>,
    }
    #[derive(Deserialize)]
    struct ArchivedInput {
        #[serde(default)]
        path: Option<PathBuf>,
    }
    let archive: Archive = serde_json::from_slice(&report.stdout)?;
    let mut roots = Vec::new();
    for (input, directories) in &config.flake_sources {
        let fetched = archive
            .inputs
            .get(input)
            .ok_or_else(|| format!("the project's flake.nix declares no input named {input:?}"))?;
        let fetched_path = fetched
            .path
            .as_ref()
            .ok_or_else(|| format!("flake input {input:?} has no archived source path"))?;
        if directories.is_empty() {
            return Err(
                format!("[haskell.flake_sources] {input:?} names no source directory").into(),
            );
        }
        for directory in directories {
            if directory.is_absolute()
                || directory.components().any(|part| {
                    !matches!(
                        part,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )
                })
            {
                return Err(format!(
                    "[haskell.flake_sources] {input:?} directory must stay inside the input: {}",
                    directory.display()
                )
                .into());
            }
            let root = fetched_path.join(directory);
            if !root.is_dir() {
                return Err(format!(
                    "flake input {input:?} has no directory {}",
                    directory.display()
                )
                .into());
            }
            roots.push(root);
        }
    }
    Ok(roots)
}
