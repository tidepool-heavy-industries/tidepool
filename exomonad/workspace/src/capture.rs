//! Capture, inspection and bounded reads share one source-tree traversal.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::Result;

/// Copy the authored package into an isolated check repository, excluding
/// runtime trees.
///
/// The project's `flake.nix` and `flake.lock` travel with it: a package whose
/// `[haskell.flake_sources]` names pinned Haskell does not compile without the
/// pin, so a copy that left them behind would be a package the copy cannot
/// build. The copy is files only; `nix` reads a Git tree's tracked files, so a
/// destination that is a repository has to commit what it received.
pub fn copy_authored(workspace: &Path, destination: &Path) -> Result<()> {
    capture_tree(
        &workspace.join(".exomonad"),
        Path::new(".exomonad"),
        destination,
        &mut BTreeMap::new(),
        true,
    )?;
    for name in ["flake.nix", "flake.lock"] {
        if workspace.join(name).is_file() {
            std::fs::copy(workspace.join(name), destination.join(name))?;
        }
    }
    Ok(())
}

pub fn capture_sources(
    source: &Path,
    relative: &Path,
    destination: &Path,
    files: &mut BTreeMap<PathBuf, String>,
) -> Result<()> {
    capture_tree(source, relative, destination, files, false)
}

/// Inspect the same files and enforce the same source-tree policy as capture,
/// without publishing or writing any source bytes.
pub fn inspect_sources(source: &Path) -> Result<BTreeMap<PathBuf, String>> {
    let mut files = BTreeMap::new();
    inspect_source_tree(source, Path::new(""), None, &mut files, false, &mut None)?;
    Ok(files)
}

/// Preserve direct filesystem/checkpoint I/O through the captured source traversal.
#[derive(Debug, thiserror::Error)]
pub enum CapturedSourceReadError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Invalid(#[source] Box<dyn std::error::Error>),
}

impl CapturedSourceReadError {
    fn invalid(error: impl Into<Box<dyn std::error::Error>>) -> Self {
        Self::Invalid(error.into())
    }
}

impl From<String> for CapturedSourceReadError {
    fn from(error: String) -> Self {
        Self::invalid(error)
    }
}

type CapturedSourceResult<T> = std::result::Result<T, CapturedSourceReadError>;

/// A capture-local allocation safeguard, shared across every ordered root.
/// Body bytes and retained record/path storage consume the existing capture
/// allowance. The factory separately checks exact encoded framing size.
pub struct CapturedSourceReadBudget {
    limit: u64,
    consumed: u64,
}

impl CapturedSourceReadBudget {
    pub fn new(limit: u64) -> Self {
        Self { limit, consumed: 0 }
    }

    fn charge(&mut self, bytes: u64) -> CapturedSourceResult<()> {
        let observed = self.consumed.checked_add(bytes).ok_or_else(|| {
            format!("captured compiler source collection accounting overflow after {} bytes; allowance is {} bytes", self.consumed, self.limit)
        })?;
        if observed > self.limit {
            return Err(format!(
                "captured compiler source collection observed {observed} accounted bytes; allowance is {} bytes",
                self.limit,
            ).into());
        }
        self.consumed = observed;
        Ok(())
    }
}

/// Run compiler cancellation checks at traversal and chunk boundaries and
/// account for actual reads, including the first byte beyond the allowance.
pub trait SourceReadObserver {
    fn checkpoint(&self) -> std::io::Result<()>;
    fn record_read(&self, first_read: bool, bytes: u64);
}

struct CapturedSourceFileBodies<'a> {
    bodies: BTreeMap<PathBuf, std::sync::Arc<[u8]>>,
    budget: &'a mut CapturedSourceReadBudget,
    observer: &'a dyn SourceReadObserver,
}

impl CapturedSourceFileBodies<'_> {
    fn read(&mut self, source: &Path, relative: &Path) -> CapturedSourceResult<Vec<u8>> {
        use std::io::Read;
        // Charge both retained map keys and their value headers, plus the
        // 64-byte hex digest, before allocating another retained record. This
        // bounds record count too; it is not a claim of exact allocator usage.
        let path_bytes = relative.as_os_str().as_encoded_bytes().len() as u64;
        let record_bytes = std::mem::size_of::<(PathBuf, String)>() as u64
            + std::mem::size_of::<(PathBuf, std::sync::Arc<[u8]>)>() as u64
            + 64;
        self.budget
            .charge(path_bytes.saturating_mul(2).saturating_add(record_bytes))?;
        let mut file = std::fs::File::from(
            rustix::fs::open(
                source,
                rustix::fs::OFlags::RDONLY
                    | rustix::fs::OFlags::CLOEXEC
                    | rustix::fs::OFlags::NOFOLLOW
                    | rustix::fs::OFlags::NONBLOCK,
                rustix::fs::Mode::empty(),
            )
            .map_err(CapturedSourceReadError::invalid)?,
        );
        if !file.metadata()?.is_file() {
            return Err(format!(
                "captured compiler source is not a regular file: {}",
                source.display()
            )
            .into());
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut observed_file = false;
        loop {
            self.observer.checkpoint()?;
            // Read at most one byte beyond the remaining allowance to observe
            // growth/oversize without allocating or retaining that byte.
            let capacity = self
                .budget
                .limit
                .saturating_sub(self.budget.consumed)
                .saturating_add(1)
                .min(chunk.len() as u64) as usize;
            let count = file.read(&mut chunk[..capacity])?;
            self.observer.record_read(!observed_file, count as u64);
            observed_file = true;
            self.budget.charge(count as u64)?;
            self.observer.checkpoint()?;
            if count == 0 {
                return Ok(bytes);
            }
            bytes
                .try_reserve(count)
                .map_err(CapturedSourceReadError::invalid)?;
            bytes.extend_from_slice(&chunk[..count]);
        }
    }
}

type CapturedSources = (
    BTreeMap<PathBuf, String>,
    BTreeMap<PathBuf, std::sync::Arc<[u8]>>,
);

/// Read the same captured namespace and bodies in one traversal. The caller
/// retains the source root owner; these bytes do not select a compiler world.
pub fn read_captured_source_files(
    source: &Path,
    budget: &mut CapturedSourceReadBudget,
    observer: &dyn SourceReadObserver,
) -> CapturedSourceResult<CapturedSources> {
    let mut files = BTreeMap::new();
    let mut captured = CapturedSourceFileBodies {
        bodies: BTreeMap::new(),
        budget,
        observer,
    };
    inspect_source_tree(
        source,
        Path::new(""),
        None,
        &mut files,
        false,
        &mut Some(&mut captured),
    )?;
    Ok((files, captured.bodies))
}

fn is_haskell_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("hs" | "lhs" | "hs-boot" | "lhs-boot" | "h")
    )
}

fn capture_tree(
    source: &Path,
    relative: &Path,
    destination: &Path,
    files: &mut BTreeMap<PathBuf, String>,
    all_authored: bool,
) -> Result<()> {
    inspect_source_tree(
        source,
        relative,
        Some(destination),
        files,
        all_authored,
        &mut None,
    )
    .map_err(Into::into)
}

/// Durable memory is not authored source, even when `.exomonad` is a source root.
/// Match the runtime's exact path so ordinary authored directories named `state`
/// remain source inputs.
fn is_runtime_state_tree(path: &Path) -> bool {
    path.ancestors().any(|ancestor| {
        ancestor.file_name().is_some_and(|name| name == "state")
            && ancestor
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == ".exomonad")
    })
}

fn inspect_source_tree(
    source: &Path,
    relative: &Path,
    destination: Option<&Path>,
    files: &mut BTreeMap<PathBuf, String>,
    all_authored: bool,
    bodies: &mut Option<&mut CapturedSourceFileBodies<'_>>,
) -> CapturedSourceResult<()> {
    if let Some(captured) = bodies.as_ref() {
        captured.observer.checkpoint()?;
    }
    if let Some(destination) = destination {
        std::fs::create_dir_all(destination.join(relative))?;
    }
    if is_runtime_state_tree(source) {
        return Ok(());
    }
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        if is_runtime_state_tree(&entry.path()) {
            continue;
        }
        let name = entry.file_name();
        // Source roots may be `.exomonad` itself. Runtime/build trees are not inputs.
        if matches!(
            name.to_str(),
            Some("logs" | "sessions" | "runtime" | "build" | ".git" | "dist-newstyle" | "target")
        ) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(format!(
                "configured source tree contains a symlink: {}",
                entry.path().display()
            )
            .into());
        }
        let path = relative.join(&name);
        if kind.is_dir() {
            inspect_source_tree(
                &entry.path(),
                &path,
                destination,
                files,
                all_authored,
                bodies,
            )?;
        } else if all_authored || is_haskell_source(&entry.path()) {
            if bodies.is_some() && !kind.is_file() {
                return Err(format!(
                    "captured compiler source is not a regular file: {}",
                    entry.path().display()
                )
                .into());
            }
            if let Some(captured) = bodies.as_ref() {
                captured.observer.checkpoint()?;
            }
            let bytes = match bodies.as_mut() {
                Some(captured) => captured.read(&entry.path(), &path)?,
                None => std::fs::read(entry.path())?,
            };
            if let Some(destination) = destination {
                tidepool_atomic_write::write_durable(&destination.join(&path), &bytes)
                    .map_err(CapturedSourceReadError::invalid)?;
            }
            if let Some(bodies) = bodies.as_mut() {
                bodies
                    .bodies
                    .insert(path.clone(), std::sync::Arc::from(bytes.as_slice()));
            }
            files.insert(path, blake3::hash(&bytes).to_hex().to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;
    use std::io;

    #[test]
    fn copy_capture_and_inspection_exclude_only_runtime_state() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().join(".exomonad");
        fs::create_dir_all(root.join("state")).unwrap();
        fs::create_dir_all(root.join("Project/state")).unwrap();
        fs::write(root.join("state/Memory.hs"), "memory").unwrap();
        fs::write(root.join("Project/state/Prompt.hs"), "module").unwrap();
        fs::write(root.join("notes.md"), "authored").unwrap();
        let expected = BTreeMap::from([(
            PathBuf::from("Project/state/Prompt.hs"),
            blake3::hash(b"module").to_hex().to_string(),
        )]);
        assert_eq!(inspect_sources(&root).unwrap(), expected);
        let captured = tempfile::tempdir().unwrap();
        let mut files = BTreeMap::new();
        capture_sources(&root, Path::new(""), captured.path(), &mut files).unwrap();
        assert_eq!(files, expected);
        assert_eq!(inspect_sources(captured.path()).unwrap(), expected);
        assert!(!captured.path().join("notes.md").exists());
        let copy = tempfile::tempdir().unwrap();
        copy_authored(project.path(), copy.path()).unwrap();
        let copied = copy.path().join(".exomonad");
        assert_eq!(inspect_sources(&copied).unwrap(), expected);
        assert_eq!(fs::read(copied.join("notes.md")).unwrap(), b"authored");
        assert!(!copied.join("state").exists());
    }

    #[test]
    fn bounded_read_preserves_cancellation_after_first_chunk() {
        struct CancelAfterRead(Cell<bool>);
        impl SourceReadObserver for CancelAfterRead {
            fn checkpoint(&self) -> io::Result<()> {
                if self.0.get() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            }

            fn record_read(&self, first_read: bool, bytes: u64) {
                assert!(first_read);
                assert!(bytes > 0);
                self.0.set(true);
            }
        }

        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("Module.hs"), b"module").unwrap();
        let error = read_captured_source_files(
            root.path(),
            &mut CapturedSourceReadBudget::new(1024),
            &CancelAfterRead(Cell::new(false)),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            CapturedSourceReadError::Io(error) if error.kind() == io::ErrorKind::Interrupted
        ));
    }
}
