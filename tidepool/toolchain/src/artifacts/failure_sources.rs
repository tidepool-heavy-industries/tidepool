//! Bounded diagnostic custody of declared compiler inputs, never admission.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cache::{DependencyEvidence, SourceEvidence};

const BYTE_LIMIT: u64 = 128 << 20;
const ENTRY_LIMIT: usize = 4096;
const DEPTH_LIMIT: usize = 16;

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Capture {
    Matching { retained_path: PathBuf },
    Missing,
    Drift { observed_sha256: String },
    Unavailable { reason: String },
    Bound,
}

#[derive(Serialize)]
struct SourceCapture {
    original_path: PathBuf,
    expected_sha256: String,
    inventories: Vec<PathBuf>,
    #[serde(flatten)]
    capture: Capture,
}

#[derive(Serialize)]
struct Manifest {
    scope: &'static str,
    complete: bool,
    byte_limit: u64,
    bytes_read: u64,
    inventories_discovered: usize,
    inventories_decoded: usize,
    issues: Vec<String>,
    sources: Vec<SourceCapture>,
}

pub(super) struct WorldInputs {
    pub(super) files: crate::compiler_world::WorldFileOffer,
    pub(super) sources: std::sync::Arc<crate::compiler_world::CapturedCompilerSources>,
}

struct Retention<'a> {
    world: Option<&'a WorldInputs>,
    remaining: u64,
    entries: usize,
    declarations: usize,
    inventories_discovered: usize,
    inventories_decoded: usize,
    issues: Vec<String>,
    sources: BTreeMap<(PathBuf, String), SourceCapture>,
}

#[derive(Debug)]
enum ReadFailure {
    Bound,
    Io(io::Error),
}

impl From<io::Error> for ReadFailure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bound => f.write_str("source diagnostics exceed byte bound"),
            Self::Io(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

impl<'a> Retention<'a> {
    fn read(&mut self, path: &Path, limit: u64) -> Result<Vec<u8>, ReadFailure> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("declared input is not a regular file").into());
        }
        let limit = limit.min(self.remaining);
        if metadata.len() > limit {
            return Err(ReadFailure::Bound);
        }
        let mut bytes = Vec::new();
        let result = file.take(limit + 1).read_to_end(&mut bytes);
        self.remaining = self.remaining.saturating_sub(bytes.len() as u64);
        result?;
        if bytes.len() as u64 > limit {
            return Err(ReadFailure::Bound);
        }
        Ok(bytes)
    }

    fn source_bytes(&mut self, path: &Path, captured: bool) -> Result<Cow<'a, [u8]>, ReadFailure> {
        if captured {
            let world = self
                .world
                .ok_or_else(|| io::Error::other("no captured World source domain"))?;
            let bytes = world.sources.source_body(path).map_err(io::Error::other)?;
            self.remaining = self
                .remaining
                .checked_sub(bytes.len() as u64)
                .ok_or(ReadFailure::Bound)?;
            Ok(Cow::Borrowed(bytes))
        } else {
            if !path.is_absolute() {
                return Err(io::Error::other("declared source path is not absolute").into());
            }
            self.read(path, BYTE_LIMIT).map(Cow::Owned)
        }
    }

    fn capture(
        &mut self,
        root: &Path,
        inventory: &Path,
        source: SourceEvidence,
        captured: bool,
    ) -> io::Result<()> {
        self.declarations = self
            .declarations
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("source diagnostic declarations exceed 65536"))?;
        if source.path == Path::new("@generated-source") {
            // The unchanged graph retains the generated target's actual text.
            return Ok(());
        }
        let key = (source.path.clone(), source.sha256.clone());
        if let Some(previous) = self.sources.get_mut(&key) {
            if !previous.inventories.iter().any(|path| path == inventory) {
                previous.inventories.push(inventory.to_owned());
            }
            return Ok(());
        }
        if self.sources.len() >= ENTRY_LIMIT {
            return Err(io::Error::other("declared source inventory exceeds 4096"));
        }
        let _span = tracing::debug_span!(target: "exomonad_harness::timing", "diagnostics.source_capture", inclusive = true, source = %source.path.display()).entered();
        let capture_timing = crate::timing::InvocationTiming::start_scoped(
            "diagnostics.source_capture",
            "read_hash_copy_and_capture_row",
        );
        let capture = match self.source_bytes(&source.path, captured) {
            Ok(bytes) => {
                tracing::debug!(target: "exomonad_harness::timing", bytes = bytes.len(), "diagnostic source bytes read");
                let observed_sha256 = crate::checked_cell::hash(&bytes);
                if observed_sha256 != source.sha256 {
                    Capture::Drift { observed_sha256 }
                } else {
                    let retained_path = PathBuf::from("consumed-sources").join(&observed_sha256);
                    match fs::write(root.join(&retained_path), bytes) {
                        Ok(()) => Capture::Matching { retained_path },
                        Err(error) => Capture::Unavailable {
                            reason: error.to_string(),
                        },
                    }
                }
            }
            Err(ReadFailure::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                Capture::Missing
            }
            Err(ReadFailure::Bound) => Capture::Bound,
            Err(error) => Capture::Unavailable {
                reason: error.to_string(),
            },
        };
        self.sources.insert(
            key,
            SourceCapture {
                original_path: source.path,
                expected_sha256: source.sha256,
                inventories: vec![inventory.to_owned()],
                capture,
            },
        );
        capture_timing.finish(true);
        Ok(())
    }

    fn world_body(&mut self, path: &Path, digest: &[u8; 32]) -> Result<Cow<'a, [u8]>, ReadFailure> {
        // Only an absent member may be satisfied by this transaction's offer.
        let limit = 4 << 20;
        match self.read(path, limit) {
            Ok(bytes) => Ok(Cow::Owned(bytes)),
            Err(ReadFailure::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                let bytes = self
                    .world
                    .and_then(|world| world.files.diagnostic_bytes(digest))
                    .ok_or(error)?;
                if bytes.len() as u64 > limit.min(self.remaining) {
                    return Err(ReadFailure::Bound);
                }
                self.remaining -= bytes.len() as u64;
                Ok(Cow::Borrowed(bytes))
            }
            Err(error) => Err(error),
        }
    }

    fn world_sources(
        &mut self,
        directory: &Path,
        descriptor_bytes: &[u8],
    ) -> Result<Vec<SourceEvidence>, ReadFailure> {
        use crate::declaration_context::{
            world_source_header, WorldDependencyDescriptor, WorldSelectedDescriptor,
        };
        use tidepool_repr::execution_schema::InventoryOperation;
        let world = self
            .world
            .ok_or_else(|| io::Error::other("no captured World source domain"))?;
        let domain = world.sources.as_ref();
        let operation = InventoryOperation::new(Default::default());
        let descriptor = WorldDependencyDescriptor::decode(descriptor_bytes, &operation)
            .map_err(io::Error::other)?;
        let receipt = self.read(
            &directory.join("world-source.cbor"),
            crate::certified_products::COMPILER_RECEIPT_BYTES_LIMIT as u64,
        )?;
        let value = operation
            .decode_value(&receipt, receipt.len())
            .map_err(io::Error::other)?;
        let header = world_source_header(&value, domain.seal()).map_err(io::Error::other)?;
        let target = header[5]
            .as_array()
            .and_then(|fields| fields.first())
            .and_then(|name| name.as_text())
            .map(Path::new)
            .filter(|path| {
                path.parent().and_then(Path::to_str)
                    == directory.file_name().and_then(|name| name.to_str())
            })
            .and_then(Path::file_name)
            .ok_or_else(|| io::Error::other("generated source is not a stage file"))?;
        let base = self.world_body(
            &directory.join(descriptor.base_name()),
            &descriptor.base_digest,
        )?;
        let mut sources = descriptor
            .diagnostic_sources(&base, domain, &operation)
            .map_err(io::Error::other)?;
        let selection = header[9]
            .as_array()
            .filter(|fields| fields.len() == 2)
            .ok_or_else(|| io::Error::other("invalid World selection"))?;
        let claims = selection[0]
            .as_array()
            .ok_or_else(|| io::Error::other("invalid World claims"))?;
        if claims.is_empty() {
            if selection[1] != ciborium::value::Value::Null {
                return Err(io::Error::other("unexpected World selection body").into());
            }
        } else {
            let selected =
                WorldSelectedDescriptor::decode(&selection[1], receipt.len(), domain, &operation)
                    .map_err(io::Error::other)?;
            let bytes = self.world_body(&directory.join(selected.name()), &selected.digest)?;
            let selected_sources = selected
                .diagnostic_sources(&bytes, &operation)
                .map_err(io::Error::other)?;
            if selected_sources.len() != claims.len() {
                return Err(io::Error::other("World selection source count differs").into());
            }
            sources.extend(selected_sources);
        }
        if sources.len() > ENTRY_LIMIT {
            return Err(io::Error::other("declared source inventory exceeds 4096").into());
        }
        for source in &mut sources {
            if source.path.as_os_str() == crate::cache::GENERATED_SOURCE {
                source.path = directory.join(target);
            } else {
                domain.coordinate(&source.path).map_err(io::Error::other)?;
            }
        }
        Ok(sources)
    }

    fn inventory(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        let relative = path.strip_prefix(root).expect("retained artifact child");
        let graph = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name == "execution-source.cbor"
                    || (name.starts_with("execution-") && name.ends_with(".cbor"))
            });
        let world = path.file_name() == Some(std::ffi::OsStr::new("dependencies.cbor"));
        let dependencies = path.file_name() == Some(std::ffi::OsStr::new("dependencies.json"))
            || (relative.parent() == Some(Path::new("selected-candidate-evidence"))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("evidence-") && name.ends_with(".json")));
        if !graph && !world && !dependencies {
            return Ok(());
        }
        self.inventories_discovered += 1;
        let _span = tracing::debug_span!(target: "exomonad_harness::timing", "diagnostics.source_inventory", inclusive = true, relative = %relative.display(), graph).entered();
        let mut inventory_timing = crate::timing::InvocationTiming::start_scoped(
            "diagnostics.source_inventory",
            "read_and_decode_inventory",
        );
        let limit = if graph {
            crate::execution_source::GRAPH_BYTES_LIMIT as u64
        } else {
            4 << 20
        };
        let sources = self.read(path, limit).and_then(|bytes| {
            if world {
                self.world_sources(path.parent().expect("inventory directory"), &bytes)
            } else if graph {
                crate::execution_source::diagnostic_source_inventory(&bytes)
                    .map_err(|error| ReadFailure::Io(io::Error::other(error)))
            } else {
                let evidence: DependencyEvidence =
                    serde_json::from_slice(&bytes).map_err(io::Error::other)?;
                if evidence.sources.len() > ENTRY_LIMIT {
                    return Err(io::Error::other("declared source inventory exceeds 4096").into());
                }
                Ok(evidence.sources)
            }
        });
        match sources {
            Ok(sources) => {
                inventory_timing.advance("capture_consumed_sources");
                self.inventories_decoded += 1;
                for source in sources {
                    let captured = world && source.path.is_relative();
                    self.capture(root, relative, source, captured)?;
                }
            }
            Err(error) => self.issues.push(format!("{}: {error}", relative.display())),
        }
        inventory_timing.finish(true);
        Ok(())
    }

    fn walk(&mut self, root: &Path, directory: &Path, depth: usize) -> io::Result<()> {
        if depth > DEPTH_LIMIT {
            return Err(io::Error::other("source diagnostic depth exceeds 16"));
        }
        let mut children = fs::read_dir(directory)?
            .take(self.entries + 1)
            .collect::<Result<Vec<_>, _>>()?;
        self.entries = self
            .entries
            .checked_sub(children.len())
            .ok_or_else(|| io::Error::other("source diagnostic entries exceed 4096"))?;
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            // Only the already retained request tree is visited; links are not
            // traversed and no source workspace directory is searched.
            if child.file_name() == "consumed-sources" {
                continue;
            }
            let kind = child.file_type()?;
            if kind.is_dir() {
                self.walk(root, &child.path(), depth + 1)?;
            } else if kind.is_file() {
                self.inventory(root, &child.path())?;
            }
        }
        Ok(())
    }
}

pub(super) fn retain(root: &Path, prior_issues: Vec<String>) -> io::Result<()> {
    retain_with_world(root, prior_issues, None)
}

pub(super) fn retain_with_world(
    root: &Path,
    prior_issues: Vec<String>,
    world: Option<&WorldInputs>,
) -> io::Result<()> {
    retain_with_limit(root, BYTE_LIMIT, prior_issues, world)
}

fn retain_with_limit(
    root: &Path,
    byte_limit: u64,
    prior_issues: Vec<String>,
    world: Option<&WorldInputs>,
) -> io::Result<()> {
    let mut retention_timing = crate::timing::InvocationTiming::start_scoped(
        "diagnostics.consumed_sources",
        "second_tree_walk_and_retention",
    );
    fs::create_dir(root.join("consumed-sources"))?;
    let mut retention = Retention {
        world,
        remaining: byte_limit,
        entries: ENTRY_LIMIT,
        declarations: 65536,
        inventories_discovered: 0,
        inventories_decoded: 0,
        issues: prior_issues,
        sources: BTreeMap::new(),
    };
    if let Err(error) = retention.walk(root, root, 0) {
        retention.issues.push(error.to_string());
    }
    if retention.inventories_discovered == 0 {
        retention
            .issues
            .push("no declared source inventory discovered".into());
    }
    retention_timing.advance("construct_consumed_source_manifest");
    let complete = retention.issues.is_empty()
        && retention
            .sources
            .values()
            .all(|source| matches!(source.capture, Capture::Matching { .. }));
    let manifest = Manifest {
        scope: "declared compiler inputs; diagnostic only; never compiler authority",
        complete,
        byte_limit,
        bytes_read: byte_limit - retention.remaining,
        inventories_discovered: retention.inventories_discovered,
        inventories_decoded: retention.inventories_decoded,
        issues: retention.issues,
        sources: retention.sources.into_values().collect(),
    };
    tracing::debug!(target: "exomonad_harness::timing", bytes_read = manifest.bytes_read, inventories_discovered = manifest.inventories_discovered, inventories_decoded = manifest.inventories_decoded, captured_sources = manifest.sources.len(), "diagnostic consumed source counts");
    struct BoundedWriter {
        file: fs::File,
        remaining: usize,
    }
    impl io::Write for BoundedWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.remaining {
                return Err(io::Error::other(
                    "source diagnostic manifest exceeds eight MiB",
                ));
            }
            let written = io::Write::write(&mut self.file, bytes)?;
            self.remaining -= written;
            Ok(written)
        }
        fn flush(&mut self) -> io::Result<()> {
            io::Write::flush(&mut self.file)
        }
    }
    retention_timing.advance("encode_and_write_consumed_source_manifest");
    let path = root.join("consumed-sources.json");
    let writer = BoundedWriter {
        file: fs::File::create(&path)?,
        remaining: 8 << 20,
    };
    if let Err(error) = serde_json::to_writer_pretty(writer, &manifest) {
        // Keep a valid explicit partial report even if metadata itself exceeds
        // its bound; the original retained inventory files remain unchanged.
        retention_timing.advance("write_partial_consumed_source_manifest");
        let result = serde_json::to_writer(
            fs::File::create(path)?,
            &serde_json::json!({
                "scope": manifest.scope,
                "complete": false,
                "issues": [format!("source capture manifest unavailable: {error}")],
                "captured_source_rows": manifest.sources.len(),
                "byte_limit": byte_limit,
            "bytes_read": manifest.bytes_read,
            "inventories_discovered": manifest.inventories_discovered,
            "inventories_decoded": manifest.inventories_decoded,
            }),
        )
        .map_err(io::Error::other);
        retention_timing.advance("temporary_consumed_manifest_drop");
        drop(manifest);
        retention_timing.finish(result.is_ok());
        return result;
    }
    retention_timing.advance("temporary_consumed_manifest_drop");
    drop(manifest);
    retention_timing.finish(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_inventory_is_distinct_from_declared_empty_inventory() {
        let absent = tempfile::tempdir().unwrap();
        retain(absent.path(), vec![]).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(absent.path().join("consumed-sources.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["complete"], false);
        assert_eq!(manifest["inventories_discovered"], 0);
        assert_eq!(
            manifest["issues"],
            serde_json::json!(["no declared source inventory discovered"])
        );

        let empty = tempfile::tempdir().unwrap();
        let evidence = DependencyEvidence {
            version: 4,
            cache_safe: true,
            selection_complete: true,
            sources: vec![],
            resolutions: vec![],
            packages: vec![],
            modules: vec![],
        };
        fs::write(
            empty.path().join("dependencies.json"),
            serde_json::to_vec(&evidence).unwrap(),
        )
        .unwrap();
        retain(empty.path(), vec![]).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(empty.path().join("consumed-sources.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["complete"], true);
        assert_eq!(manifest["inventories_discovered"], 1);
        assert_eq!(manifest["inventories_decoded"], 1);
        assert_eq!(manifest["sources"], serde_json::json!([]));
    }

    #[test]
    fn nested_failure_sources_survive_cleanup_with_explicit_drift_and_missing() {
        use std::os::unix::fs::symlink;
        let inputs = tempfile::tempdir().unwrap();
        let retained = tempfile::tempdir().unwrap();
        let (graph, _) = crate::execution_source::test_graph(inputs.path());
        let scope = retained.path().join("exact-scope/artifacts");
        fs::create_dir_all(&scope).unwrap();
        graph.capture_descriptor(&scope).unwrap();
        let item = retained.path().join("item-0");
        fs::create_dir(&item).unwrap();
        let missing = inputs.path().join("Gone.hs");
        let changed = inputs.path().join("Changed.hs");
        fs::write(&changed, "changed").unwrap();
        let shared = SourceEvidence {
            path: inputs.path().join("A.hs"),
            sha256: crate::checked_cell::hash(&fs::read(inputs.path().join("A.hs")).unwrap()),
        };
        let mut evidence = DependencyEvidence {
            version: 4,
            cache_safe: true,
            selection_complete: true,
            sources: vec![
                shared.clone(),
                SourceEvidence {
                    path: missing.clone(),
                    sha256: crate::checked_cell::hash(b"missing"),
                },
                SourceEvidence {
                    path: changed.clone(),
                    sha256: crate::checked_cell::hash(b"original"),
                },
            ],
            resolutions: vec![],
            packages: vec![],
            modules: vec![],
        };
        fs::write(
            item.join("dependencies.json"),
            serde_json::to_vec(&evidence).unwrap(),
        )
        .unwrap();
        let candidates = retained.path().join("selected-candidate-evidence");
        fs::create_dir(&candidates).unwrap();
        evidence.sources = vec![shared.clone()];
        fs::write(
            candidates.join("evidence-shared.json"),
            serde_json::to_vec(&evidence).unwrap(),
        )
        .unwrap();
        let unrelated = tempfile::tempdir().unwrap();
        fs::write(unrelated.path().join("dependencies.json"), b"not selected").unwrap();
        symlink(unrelated.path(), retained.path().join("unrelated-link")).unwrap();
        retain(retained.path(), vec![]).unwrap();
        drop(inputs);
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(retained.path().join("consumed-sources.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["complete"], false);
        assert_eq!(manifest["issues"], serde_json::json!([]));
        let rows = manifest["sources"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.iter()
                .find(|row| row["original_path"] == shared.path.to_str().unwrap())
                .unwrap()["inventories"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        for row in rows.iter().filter(|row| row["status"] == "matching") {
            let bytes =
                fs::read(retained.path().join(row["retained_path"].as_str().unwrap())).unwrap();
            assert_eq!(crate::checked_cell::hash(&bytes), row["expected_sha256"]);
            assert!(!Path::new(row["original_path"].as_str().unwrap()).exists());
        }
        assert_eq!(
            rows.iter()
                .find(|row| row["original_path"] == missing.to_str().unwrap())
                .unwrap()["status"],
            "missing"
        );
        let drift = rows
            .iter()
            .find(|row| row["original_path"] == changed.to_str().unwrap())
            .unwrap();
        assert_eq!(drift["status"], "drift");
        assert_eq!(
            drift["observed_sha256"],
            crate::checked_cell::hash(b"changed")
        );
    }

    #[test]
    fn source_diagnostics_share_one_byte_budget() {
        let inputs = tempfile::tempdir().unwrap();
        let retained = tempfile::tempdir().unwrap();
        let path = inputs.path().join("TooLarge.hs");
        let bytes = vec![b'x'; 1024];
        fs::write(&path, &bytes).unwrap();
        let evidence = DependencyEvidence {
            version: 4,
            cache_safe: true,
            selection_complete: true,
            sources: vec![SourceEvidence {
                path,
                sha256: crate::checked_cell::hash(&bytes),
            }],
            resolutions: vec![],
            packages: vec![],
            modules: vec![],
        };
        let encoded = serde_json::to_vec(&evidence).unwrap();
        fs::write(retained.path().join("dependencies.json"), &encoded).unwrap();
        retain_with_limit(retained.path(), encoded.len() as u64 + 8, vec![], None).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(retained.path().join("consumed-sources.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["complete"], false);
        assert_eq!(manifest["sources"][0]["status"], "bound");
        assert_eq!(manifest["bytes_read"], encoded.len());
        assert_eq!(
            fs::read_dir(retained.path().join("consumed-sources"))
                .unwrap()
                .count(),
            0
        );
    }
}
