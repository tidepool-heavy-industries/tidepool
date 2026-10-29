//! Build-owned Exomonad sources paired with the Tidepool stdlib.

use std::path::{Path, PathBuf};

use tidepool::haskell_sources::EMBEDDED_STDLIB;
use tidepool_toolchain::source_bundle::{content_hash, materialize};
include!(concat!(env!("OUT_DIR"), "/embedded_exomonad_haskell.rs"));
include!(concat!(env!("OUT_DIR"), "/dev_source_identity.rs"));

pub(crate) const DEV_SOURCE_DOMAIN: &[u8] = b"tidepool-facade-dev-source-identity";

/// Identity of the library interfaces embedded in this build. Workspace
/// selections must not silently resume against a different imported surface.
///
/// A dev build embeds no source bytes, but its build script binds this binary
/// to the complete source identity it saw at build time.
pub(crate) fn source_identity() -> Result<String, tidepool_toolchain::cache::SourceManifestError> {
    if EMBEDDED_STDLIB.is_empty() && EMBEDDED_EXOMONAD_HASKELL.is_empty() {
        return Ok(DEV_SOURCE_IDENTITY
            .expect("dev Haskell source identity is emitted by build.rs")
            .to_owned());
    }
    Ok(format!(
        "{}:{}",
        content_hash(EMBEDDED_STDLIB),
        content_hash(EMBEDDED_EXOMONAD_HASKELL)
    ))
}

/// Resolve a run's selected library pair or this binary's embedded sources.
/// A dev build refuses source bytes changed after its build.
pub(crate) fn runtime_source_roots() -> Result<[PathBuf; 2], Box<dyn std::error::Error>> {
    let roots = match std::env::var_os(tidepool_toolchain::toolchain::ENV_PRELUDE_DIR) {
        Some(stdlib) => selected_runtime_source_roots(PathBuf::from(stdlib))?,
        None => builtin_source_roots()?,
    };
    let expected = runtime_capture_identity(&roots)?;
    verify_runtime_capture(&roots, &expected)?;
    Ok(roots)
}

/// Embedded checks select this binary's library pair independently of runtime
/// launch overrides. Development builds retain their build-matched source fallback.
pub(crate) fn builtin_source_roots() -> Result<[PathBuf; 2], Box<dyn std::error::Error>> {
    Ok([
        tidepool::haskell_sources::ensure_embedded_stdlib()?,
        ensure_builtin_exomonad_haskell()?,
    ])
}

/// A selected runtime library owns both trees. Missing selected sources refuse
/// before any development checkout or embedded fallback can contribute bytes.
fn selected_runtime_source_roots(
    stdlib: PathBuf,
) -> Result<[PathBuf; 2], Box<dyn std::error::Error>> {
    if !tidepool_toolchain::toolchain::is_stdlib_root(&stdlib) {
        return Err(format!(
            "selected runtime stdlib is unavailable: {}",
            stdlib.display()
        )
        .into());
    }
    let actors = stdlib
        .parent()
        .ok_or("selected runtime stdlib has no source parent")?
        .join("actors");
    if !is_actors_root(&actors) {
        return Err(format!(
            "selected runtime actors are unavailable: {}",
            actors.display()
        )
        .into());
    }
    Ok([stdlib, actors])
}

/// The capture must compare its copied bytes with the binary's fixed dev
/// identity, not another reading of a mutable checkout after admission.
pub(crate) fn runtime_capture_identity(
    roots: &[PathBuf; 2],
) -> Result<String, tidepool_toolchain::cache::SourceManifestError> {
    match DEV_SOURCE_IDENTITY {
        Some(identity) => Ok(identity.to_owned()),
        None => tidepool_toolchain::cache::source_roots_identity(DEV_SOURCE_DOMAIN, roots),
    }
}

pub(crate) fn verify_runtime_capture(
    roots: &[PathBuf; 2],
    expected_identity: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if DEV_SOURCE_IDENTITY.is_some() {
        return verify_dev_source_roots(roots, expected_identity);
    }
    for (root, entries) in roots
        .iter()
        .zip([EMBEDDED_STDLIB, EMBEDDED_EXOMONAD_HASKELL])
    {
        tidepool_toolchain::source_bundle::verify_embedded(root, entries)?;
    }
    Ok(())
}

fn verify_dev_source_roots(
    roots: &[PathBuf; 2],
    expected: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let selected = tidepool_toolchain::cache::source_roots_identity(DEV_SOURCE_DOMAIN, roots)?;
    if selected != expected {
        return Err(
            "dev Haskell library differs from this build; rebuild Exomonad before starting a run"
                .into(),
        );
    }
    Ok(())
}

/// Locate `bridge/haskell/actors` on disk, mirroring
/// `tidepool_toolchain::toolchain::locate_stdlib`'s in-repo walk-up: try every
/// ancestor of the current directory, then fall back to the `actors` sibling
/// of wherever the stdlib itself resolved (covering a launch cwd outside the
/// checkout that still has a stdlib override in play).
fn locate_exomonad_haskell() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_actors_from(&cwd) {
            return Some(found);
        }
    }
    let stdlib = tidepool::haskell_sources::ensure_embedded_stdlib().ok()?;
    let candidate = stdlib.parent()?.join("actors");
    is_actors_root(&candidate).then_some(candidate)
}

fn find_actors_from(start: &Path) -> Option<PathBuf> {
    // `bridge/haskell/actors` from the checkout root or above; `haskell/actors`
    // from inside `bridge/`.
    tidepool_toolchain::toolchain::walk_up_for(
        start,
        &[
            Path::new("bridge/haskell/actors"),
            Path::new("haskell/actors"),
        ],
        is_actors_root,
    )
}

/// `Tidepool/Check.hs` is an ordinary production module directly under the
/// actors root, present in every checkout and not excluded by
/// `build.rs`'s `collect` filters — a stable sentinel for "this directory is
/// `bridge/haskell/actors`".
fn is_actors_root(dir: &Path) -> bool {
    dir.join("Tidepool").join("Check.hs").is_file()
}

/// Resolve the Haskell modules used by Exomonad's interactive workbench: the
/// embedded bundle when this build carries one, otherwise the checkout's
/// `bridge/haskell/actors` located on disk.
pub fn ensure_exomonad_haskell() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let [_, actors] = runtime_source_roots()?;
    Ok(actors)
}

fn ensure_builtin_exomonad_haskell() -> Result<PathBuf, Box<dyn std::error::Error>> {
    if EMBEDDED_EXOMONAD_HASKELL.is_empty() {
        return locate_exomonad_haskell().ok_or_else(|| {
            "this build has no embedded Exomonad Haskell and no bridge/haskell/actors was found \
             above the current directory; build with TIDEPOOL_EMBED_HASKELL=1 or run inside the checkout"
                .into()
        });
    }
    let hash = content_hash(EMBEDDED_EXOMONAD_HASKELL);
    Ok(materialize(
        EMBEDDED_EXOMONAD_HASKELL,
        tidepool_toolchain::paths::cache_dir()
            .join("exomonad-haskell")
            .join(hash),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_runtime_pair_ignores_a_divergent_checkout_and_refuses_missing_sources() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected");
        let stdlib = selected.join("lib");
        let actors = selected.join("actors");
        std::fs::create_dir_all(stdlib.join("Tidepool")).unwrap();
        std::fs::create_dir_all(actors.join("Tidepool")).unwrap();
        std::fs::write(
            stdlib.join("Tidepool/Prelude.hs"),
            "module Tidepool.Prelude where\n",
        )
        .unwrap();
        std::fs::write(
            actors.join("Tidepool/Check.hs"),
            "module Tidepool.Check where\n",
        )
        .unwrap();
        let checkout = root.path().join("checkout");
        let divergent = checkout.join("bridge/haskell/actors");
        std::fs::create_dir_all(divergent.join("Tidepool")).unwrap();
        std::fs::write(
            divergent.join("Tidepool/Check.hs"),
            "module Divergent where\n",
        )
        .unwrap();
        assert_eq!(find_actors_from(&checkout), Some(divergent));
        assert_eq!(
            selected_runtime_source_roots(stdlib.clone()).unwrap(),
            [stdlib.clone(), actors.clone()]
        );
        std::fs::remove_dir_all(actors).unwrap();
        assert!(selected_runtime_source_roots(stdlib.clone()).is_err());
        std::fs::remove_dir_all(stdlib.clone()).unwrap();
        assert!(selected_runtime_source_roots(stdlib).is_err());
    }

    #[test]
    fn find_actors_from_locates_bridge_haskell_actors_from_any_descendant() {
        // Mirrors `locate_stdlib`'s walk: the sentinel is found from any
        // descendant of the `bridge` ancestor directory — e.g. a crate nested
        // under `exomonad/host`, not just `bridge` itself.
        let root = tempfile::tempdir().unwrap();
        let actors = root.path().join("bridge/haskell/actors");
        std::fs::create_dir_all(actors.join("Tidepool")).unwrap();
        std::fs::write(
            actors.join("Tidepool/Check.hs"),
            "module Tidepool.Check where\n",
        )
        .unwrap();

        let deep = root.path().join("exomonad/host/some/deeply/nested/cwd");
        std::fs::create_dir_all(&deep).unwrap();

        assert_eq!(
            find_actors_from(&deep).unwrap().canonicalize().unwrap(),
            actors.canonicalize().unwrap()
        );
    }

    #[test]
    fn find_actors_from_returns_none_without_a_sentinel() {
        let root = tempfile::tempdir().unwrap();
        // A directory tree with no `bridge/haskell/actors` at all.
        let deep = root.path().join("exomonad/host/some/other/tree");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(find_actors_from(&deep).is_none());
    }

    #[test]
    fn find_actors_from_returns_none_when_the_sentinel_module_is_missing() {
        let root = tempfile::tempdir().unwrap();
        // The directory exists but lacks the sentinel module, e.g. a
        // half-populated checkout.
        std::fs::create_dir_all(root.path().join("bridge/haskell/actors/Tidepool")).unwrap();
        let deep = root.path().join("exomonad/host/some/cwd");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(find_actors_from(&deep).is_none());
    }

    #[test]
    fn dev_source_selection_rejects_an_edit_or_missing_tree() {
        for changed in 0..2 {
            let root = tempfile::tempdir().unwrap();
            let stdlib = root.path().join("lib");
            let actors = root.path().join("actors");
            std::fs::create_dir_all(&stdlib).unwrap();
            std::fs::create_dir_all(&actors).unwrap();
            std::fs::write(stdlib.join("Prelude.hs"), "module Tidepool.Prelude where\n").unwrap();
            std::fs::write(actors.join("Check.hs"), "module Tidepool.Check where\n").unwrap();
            let roots = [stdlib, actors];
            let before =
                tidepool_toolchain::cache::source_roots_identity(DEV_SOURCE_DOMAIN, &roots)
                    .unwrap();
            verify_dev_source_roots(&roots, &before).unwrap();
            let module = if changed == 0 {
                "Prelude.hs"
            } else {
                "Check.hs"
            };
            std::fs::write(roots[changed].join(module), "module Changed where\n").unwrap();
            assert!(verify_dev_source_roots(&roots, &before).is_err());
            std::fs::remove_dir_all(&roots[changed]).unwrap();
            assert!(verify_dev_source_roots(&roots, &before).is_err());
        }
    }
}
