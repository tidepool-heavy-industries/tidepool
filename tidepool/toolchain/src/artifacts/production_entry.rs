//! Complete original entries, distinct from source-authority-free fixtures.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;
use crate::toolchain::{
    AdmittedCompilerDeployment, CompilerDeploymentAuthority, CompilerDeploymentConfiguration,
};

/// Observations of an existing source owner's immutable ordered snapshot.
/// These are expected inputs, not compilation authority: loading still requires
/// the complete original output and the existing original-product validator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenEntrySources {
    roots: Vec<FrozenEntryRoot>,
    source: PathBuf,
    source_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrozenEntryRoot {
    path: PathBuf,
    files: Vec<(PathBuf, String)>,
}

impl FrozenEntrySources {
    pub fn capture(roots: &[PathBuf], source: &Path) -> Result<Self, CompileError> {
        let roots = roots
            .iter()
            .map(|root| {
                let path = std::fs::canonicalize(root)?;
                Ok(FrozenEntryRoot {
                    files: crate::cache::source_root_manifest(&path).map_err(|error| {
                        if error.source.kind() == std::io::ErrorKind::Interrupted {
                            CompileError::Io(error.source)
                        } else {
                            invalid(error)
                        }
                    })?,
                    path,
                })
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        let source = std::fs::canonicalize(source)?;
        let source_sha256 = hex_sha256(&crate::host_work::read(&source)?);
        Ok(Self {
            roots,
            source,
            source_sha256,
        })
    }

    /// Compare a generated wrapper without exposing or retaining partial bytes.
    /// Acquisition still authenticates the complete source and output closure.
    pub fn source_file_matches(source: &Path, expected: &[u8]) -> Result<bool, CompileError> {
        Ok(crate::host_work::read(source)? == expected)
    }

    fn revalidate(&self) -> Result<(), CompileError> {
        if Self::capture(&self.include_roots(), &self.source)? != *self {
            return Err(invalid("frozen original source snapshot changed"));
        }
        Ok(())
    }

    pub fn include_roots(&self) -> Vec<PathBuf> {
        self.roots.iter().map(|root| root.path.clone()).collect()
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    /// Apply the existing ordered-root identity to these actual observations.
    /// This comparison does not issue compiler custody or source replay rights.
    pub fn source_revision(&self, domain: &[u8]) -> Result<String, CompileError> {
        let manifests = self
            .roots
            .iter()
            .map(|root| {
                crate::cache::SourceRootManifest::from_file_digests(root.files.iter().cloned())
                    .map_err(invalid)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(crate::cache::source_manifests_identity(domain, &manifests))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "selection", rename_all = "snake_case")]
pub enum ProductionEntrySources {
    FrozenWorkspace(FrozenEntrySources),
}

impl ProductionEntrySources {
    fn include_roots(&self) -> Vec<PathBuf> {
        match self {
            Self::FrozenWorkspace(selection) => selection.include_roots(),
        }
    }

    fn revalidate(&self, source: &Path) -> Result<(), CompileError> {
        match self {
            Self::FrozenWorkspace(selection) => {
                if source != selection.source() {
                    return Err(invalid("original frozen wrapper differs"));
                }
                selection.revalidate()?;
            }
        }
        Ok(())
    }
}

/// Owned decoded program and complete original compiler custody. Opening this
/// entry does not execute source, select runtime candidates, or start a compiler.
#[derive(Debug)]
pub struct ProductionEntryOutput {
    prepared: Arc<PreparedProgram>,
    table: DataConTable,
    warnings: MetaWarnings,
    sites: Vec<YieldSite>,
    products: Arc<SealedTurnProducts>,
    source: String,
    source_path: PathBuf,
}

#[cfg(test)]
thread_local! {
    static ENTRY_OBSERVED_INPUTS: std::cell::RefCell<std::collections::BTreeSet<PathBuf>> = Default::default();
}

#[cfg(test)]
pub(super) fn entry_observed_inputs() -> std::collections::BTreeSet<PathBuf> {
    ENTRY_OBSERVED_INPUTS.with(|inputs| inputs.borrow().clone())
}

// Publication-only coupling of the existing semantic owner to the exact
// physical bytes admitted by its private constructor.
pub(super) struct AdmittedOriginalEntry {
    output: ProductionEntryOutput,
    physical: crate::recovery_artifacts::RetainedRecoveryArtifactObservations,
}

impl AdmittedOriginalEntry {
    fn verify_physical(
        &self,
        raw: &Path,
        files: &BTreeMap<PathBuf, String>,
    ) -> Result<(), CompileError> {
        self.physical
            .verify_entry_inventory(raw, files)
            .map_err(invalid)?;
        self.physical
            .observe(raw, &mut Default::default())
            .map_err(invalid)
    }
}

/// Retained native output authenticated by the original-entry loader. This is
/// completed artifact provenance, separate from live compiler service readiness.
pub(super) struct VerifiedEntryOutput<'a> {
    root: &'a Path,
    manifest: &'a EntryManifest,
}

impl VerifiedEntryOutput<'_> {
    pub(super) fn root(&self) -> &Path {
        self.root
    }
    pub(super) fn producer(&self) -> [u8; 32] {
        self.manifest.producer
    }
    pub(super) fn profile(&self) -> [u8; 32] {
        self.manifest.profile
    }
    pub(super) fn issuing_root(&self) -> &Path {
        &self.manifest.issuing_output_root
    }
}

// Only entry acquisition can turn physical inputs into an original entry.
// This retains the existing product issuer rather than recreating its facts.
fn admit_original_entry(
    raw: &Path,
    source_path: &Path,
    source: String,
    prepared_bytes: &[u8],
    metadata: &[u8],
    asks: &[u8],
    offer: &SelectedModuleCandidateOffer,
    native: &invocation_output::CompletedNativeOutputBundle<invocation_output::OriginalOutput>,
) -> Result<AdmittedOriginalEntry, CompileError> {
    let root = std::fs::canonicalize(raw)?;
    let (output, physical) = crate::recovery_artifacts::PackageInterfaceValidation::capture_entry(
        &root,
        Arc::clone(native.bundle.operation()),
        |validation| {
            native.record_captured_members(validation)?;
            for (name, bytes) in [
                (prepared_artifact_name("__prepared"), prepared_bytes),
                ("meta.cbor".to_owned(), metadata),
                ("asks.json".to_owned(), asks),
            ] {
                validation
                    .record_captured_bytes(&root.join(name), bytes)
                    .map_err(invalid)?;
            }
            let prepared = Arc::new(tidepool_repr::execution_schema::parse_program(
                prepared_bytes,
                &crate::prepared_artifact::production_requirements()?,
                DecodeLimits::default(),
            )?);
            let program =
                crate::prepared_artifact::PreparedArtifact::bind_package_program_from_bytes(
                    Arc::new(prepared_bytes.to_vec()),
                    Arc::clone(&prepared),
                    &crate::prepared_artifact::production_requirements()?,
                    DecodeLimits::default(),
                )?;
            let (table, warnings) =
                tidepool_repr::serial::read_metadata_for_program(metadata, &prepared)?;
            let sites = parse_asks(asks)?.sites();
            let products = seal_turn_outputs_with_validation(
                offer,
                offer
                    .exact
                    .as_ref()
                    .map(|request| request.receipt_admission()),
                &root,
                source_path,
                &source,
                &program,
                "__prepared",
                Some((&table, &sites)),
                OriginalOutputPublication::RetainedEntry,
                (&native.native_output(), &native.receipt),
                validation,
            )?
            .ok_or_else(|| invalid("original native custody unavailable"))?;
            if products.checked.is_some() || products.original_compile_input.is_none() {
                return Err(invalid("entry has no complete original source custody"));
            }
            Ok(ProductionEntryOutput {
                prepared,
                table,
                warnings,
                sites,
                products: Arc::new(products),
                source,
                source_path: source_path.to_owned(),
            })
        },
    )?;
    #[cfg(test)]
    ENTRY_OBSERVED_INPUTS.with(|inputs| *inputs.borrow_mut() = physical.entry_owned_paths());
    #[cfg(test)]
    ENTRY_ADMISSIONS.with(|count| count.set(count.get() + 1));
    Ok(AdmittedOriginalEntry { output, physical })
}

impl ProductionEntryOutput {
    pub fn target_owned(&self) -> Arc<PreparedProgram> {
        Arc::clone(&self.prepared)
    }
    pub fn table(&self) -> &DataConTable {
        &self.table
    }
    pub fn warnings(&self) -> &MetaWarnings {
        &self.warnings
    }
    pub fn products(&self) -> &Arc<SealedTurnProducts> {
        &self.products
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Exact named source from the validated original-entry provenance.
    pub fn source_path(&self) -> &Path {
        &self.source_path
    }
    pub fn yield_sites(&self) -> &[YieldSite] {
        &self.sites
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryManifest {
    schema: u32,
    purpose: EntryPurpose,
    producer: [u8; 32],
    worker: [u8; 32],
    profile: [u8; 32],
    issuing_output_root: PathBuf,
    target: String,
    source: PathBuf,
    sources: ProductionEntrySources,
    files: BTreeMap<PathBuf, String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum EntryPurpose {
    OriginalSource,
}

const MANIFEST: &str = "entry.json";
const ENTRY_SCHEMA: u32 = 6;
const MANIFEST_BYTES_LIMIT: u64 = 16 << 20;
const MAX_FILES: usize = 32_768;
const MAX_FILE_BYTES: u64 = 256 << 20;
const MAX_CONTAINER_BYTES: u64 = 2 << 30;

fn invalid(detail: impl std::fmt::Display) -> CompileError {
    CompileError::ExtractFailed(format!("production entry: {detail}"))
}

fn hex_sha256(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").ok();
            hex
        })
}

/// Execute fresh source into one complete retained entry through the runtime
/// compiler endpoint. The complete original owns its dependency closure;
/// source replay and ordinary mutable module candidates are unavailable.
/// The caller durably establishes the output parent before requesting publication.
/// An existing unfinished reservation refuses another execution of that identity.
/// The validated output is handed off only after the complete entry and its
/// publication are durable. An unconfirmed publication must use the completed
/// loader to recover that original, rather than execute source again.
pub fn prepare_frozen_production_entry(
    sources: &FrozenEntrySources,
    scratch: &Path,
    output: &Path,
    settlement: &mut dyn FnMut(tidepool_extract_cmd::CompilerTransactionClose),
) -> Result<ProductionEntryOutput, CompileError> {
    sources.revalidate()?;
    if output.exists() || !scratch.is_dir() {
        return Err(invalid(
            "requires private scratch and an absent entry output",
        ));
    }
    let source = std::fs::read_to_string(sources.source())?;
    let include = sources.include_roots();
    let invocation = CompileInvocation {
        source: &source,
        targets: &["__prepared"],
        include: &include,
        fallback_module_name: "Input",
    };
    let output = compile_invocation_inner(
        &invocation,
        &mut |_, _, _| {},
        CompilationPolicy::RetainedEntry {
            source_path: sources.source(),
            output,
            sources: &ProductionEntrySources::FrozenWorkspace(sources.clone()),
            settlement,
        },
    )?;
    output.into_original()
}

/// One original preparation, exclusively reserved and made durable before the
/// compiler can execute. Drop preserves unfinished raw output. Only successful
/// full sealing moves this same container to the caller's ready path.
pub(super) struct EntryPreparation {
    staging: PathBuf,
    raw: PathBuf,
    output: PathBuf,
    submission: EntrySubmission,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EntrySubmission {
    DefinitelyUnsubmitted,
    MayHaveExecuted,
}

impl EntryPreparation {
    pub(super) fn reserve(output: &Path) -> Result<Self, CompileError> {
        require_absent_output(output)?;
        let parent =
            std::fs::canonicalize(output.parent().ok_or_else(|| invalid("output parent"))?)?;
        let _parent = tidepool_atomic_write::DirectoryAnchor::open_existing(&parent)
            .map_err(|error| CompileError::Io(error.into()))?;
        let output_name = output
            .file_name()
            .ok_or_else(|| invalid("output name"))?
            .to_os_string();
        let output = parent.join(&output_name);
        let mut name = output_name;
        name.push(".preparing");
        let staging = parent.join(name);
        // Confirm any previous known-unsubmitted removal before reusing its
        // absent identity. A failed barrier cannot fall through to execution.
        checkpoint(EntryCheckpoint::AbsenceConfirmation)?;
        tidepool_atomic_write::sync_parent_directory(&staging)
            .map_err(|error| CompileError::Io(error.into()))?;
        match std::fs::create_dir(&staging) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(CompileError::EntryPreparationUnfinished { path: staging });
            }
            Err(error) => return Err(error.into()),
        }
        // Even a failure to confirm this reservation retains its identity.
        // Compiler execution is allowed only after every sync has succeeded.
        checkpoint(EntryCheckpoint::ReservationSync)?;
        tidepool_atomic_write::sync_parent_directory(&staging)
            .map_err(|error| CompileError::Io(error.into()))?;
        let raw = staging.join("raw");
        std::fs::create_dir(&raw)?;
        std::fs::File::open(&raw)?.sync_all()?;
        std::fs::File::open(&staging)?.sync_all()?;
        Ok(Self {
            staging,
            raw,
            output,
            submission: EntrySubmission::DefinitelyUnsubmitted,
        })
    }

    pub(super) fn raw(&self) -> &Path {
        &self.raw
    }

    pub(super) fn begin_execution(&mut self) -> EntrySubmission {
        let previous = self.submission;
        self.submission = EntrySubmission::MayHaveExecuted;
        previous
    }

    pub(super) fn confirm_unsubmitted_attempt(&mut self, previous: EntrySubmission) {
        // A later unsubmitted attempt cannot erase an earlier ambiguous or
        // completed submission. Only this attempt's conservative arm is undone.
        self.submission = previous;
    }

    pub(super) fn mark_uncertain_submission(&mut self) {
        self.submission = EntrySubmission::MayHaveExecuted;
    }

    pub(super) fn release_if_unsubmitted(self) -> Result<(), CompileError> {
        if self.submission == EntrySubmission::MayHaveExecuted {
            return Ok(());
        }
        std::fs::remove_dir_all(&self.staging)
            .map_err(|source| tidepool_atomic_write::WriteError {
                path: self.staging.clone(),
                source,
            })
            .and_then(|()| {
                checkpoint(EntryCheckpoint::ReleaseSync).map_err(|source| {
                    tidepool_atomic_write::WriteError {
                        path: self.staging.clone(),
                        source,
                    }
                })?;
                tidepool_atomic_write::sync_parent_directory(&self.staging)
            })
            .map_err(|source| CompileError::EntryReservationReleaseUnconfirmed {
                path: self.staging.clone(),
                source,
            })
    }

    pub(super) fn admit(
        &self,
        source_path: &Path,
        source: &str,
        native: &invocation_output::CompletedNativeOutputBundle<invocation_output::OriginalOutput>,
        offer: &SelectedModuleCandidateOffer,
    ) -> Result<AdmittedOriginalEntry, CompileError> {
        let bundle = &native.bundle;
        let targets = bundle.targets();
        let [target] = targets.as_slice() else {
            return Err(invalid("original output requires one named target"));
        };
        if target.target != "__prepared" {
            return Err(invalid("original output requires its settled target"));
        }
        checkpoint(EntryCheckpoint::OriginalAdmission)?;
        admit_original_entry(
            self.raw(),
            source_path,
            source.to_owned(),
            &target.prepared_bytes,
            bundle.metadata(),
            &target.asks_bytes,
            offer,
            native,
        )
        .map_err(|error| {
            if let CompileError::CompilerEvidence(cause) = &error {
                if let certified_products::CertificationError::EvidenceRead {
                    path,
                    failure: certified_products::EvidenceReadFailure::Io { error: io, .. },
                } = cause.as_ref()
                {
                    if io.kind() == std::io::ErrorKind::NotFound
                        && [
                            CompilerSidecar::ModuleProducts,
                            CompilerSidecar::ModulePackageImports,
                        ]
                        .iter()
                        .any(|member| path == &self.raw().join(member.filename()))
                    {
                        return CompileError::MissingOutput(path.clone());
                    }
                }
            }
            error
        })
    }

    pub(super) fn seal(
        self,
        admitted: AdmittedOriginalEntry,
        source: &Path,
        sources: &ProductionEntrySources,
        deployment: &AdmittedCompilerDeployment,
        targets: &[&str],
    ) -> Result<ProductionEntryOutput, CompileError> {
        if targets != ["__prepared"] {
            return Err(invalid(
                "requires one original settled target and absent output",
            ));
        }
        require_absent_output(&self.output)?;
        if admitted.output.source_path() != source {
            return Err(invalid("admitted original selects another source"));
        }
        let files = inventory(self.raw())?;
        admitted
            .physical
            .verify_entry_inventory(self.raw(), &files)
            .map_err(invalid)?;
        let manifest = EntryManifest {
            schema: ENTRY_SCHEMA,
            purpose: EntryPurpose::OriginalSource,
            producer: deployment.producer_identity,
            worker: deployment.consumed_worker_identity,
            profile: *deployment
                .package_source_association()
                .ok_or_else(|| invalid("original output requires admitted package profile"))?
                .profile_id(),
            issuing_output_root: std::fs::canonicalize(self.raw())?,
            target: "__prepared".into(),
            source: source.to_owned(),
            sources: sources.clone(),
            files,
        };
        let manifest_bytes = serde_json::to_vec(&manifest).map_err(invalid)?;
        if manifest_bytes.len() as u64 > MANIFEST_BYTES_LIMIT {
            return Err(invalid("original manifest exceeds its read budget"));
        }
        checkpoint(EntryCheckpoint::ManifestWrite)?;
        std::fs::write(self.staging.join(MANIFEST), &manifest_bytes)?;
        if crate::checked_cell::read(self.staging.join(MANIFEST), MANIFEST_BYTES_LIMIT)?
            != manifest_bytes
        {
            return Err(invalid("original manifest changed before publication"));
        }
        let CompilerDeploymentConfiguration::Configured(authority) =
            CompilerDeploymentConfiguration::from_env().map_err(invalid)?
        else {
            return Err(invalid("configured compiler deployment unavailable"));
        };
        CompilerDeploymentConfiguration::Configured(authority)
            .revalidate_admitted(deployment)
            .map_err(invalid)?;
        sources.revalidate(source)?;
        if inventory(self.raw())? != manifest.files {
            return Err(invalid("complete original container differs"));
        }
        admitted.verify_physical(self.raw(), &manifest.files)?;
        checkpoint(EntryCheckpoint::TreeSync)?;
        sync_entry_tree(&self.staging)?;
        checkpoint(EntryCheckpoint::ReadyRename)?;
        require_absent_output(&self.output)?;
        std::fs::rename(&self.staging, &self.output)?;
        // A failure here means the entry is visible. Confirm its durability
        // through the completed loader, never by repeating source execution.
        checkpoint(EntryCheckpoint::PublicationSync)
            .map_err(|source| tidepool_atomic_write::WriteError {
                path: self.output.parent().unwrap().to_owned(),
                source,
            })
            .and_then(|()| tidepool_atomic_write::sync_parent_directory(&self.output))
            .map_err(|source| CompileError::EntryPublicationUnconfirmed {
                path: self.output.clone(),
                source,
            })?;
        checkpoint(EntryCheckpoint::SourceRevalidation)?;
        sources.revalidate(source)?;
        checkpoint(EntryCheckpoint::Handoff)?;
        Ok(admitted.output)
    }
}

fn require_absent_output(output: &Path) -> Result<(), CompileError> {
    match std::fs::symlink_metadata(output) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(invalid("requires an absent ready entry output")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EntryCheckpoint {
    OriginalAdmission,
    AbsenceConfirmation,
    ReservationSync,
    ReleaseSync,
    ManifestWrite,
    TreeSync,
    ReadyRename,
    PublicationSync,
    SourceRevalidation,
    Handoff,
}

fn checkpoint(stage: EntryCheckpoint) -> std::io::Result<()> {
    #[cfg(test)]
    OBSERVER.with(|observer| {
        if let Some(observer) = observer.borrow_mut().as_mut() {
            observer(stage);
        }
    });
    #[cfg(test)]
    if FAILURE.with(|failure| {
        if failure.get().is_some_and(|(selected, _)| selected == stage) {
            failure.set(Some((stage, true)));
            true
        } else {
            false
        }
    }) {
        return Err(std::io::Error::other("injected entry preparation failure"));
    }
    let _ = stage;
    crate::host_work::checkpoint()
}

#[cfg(test)]
thread_local! { static FAILURE: std::cell::Cell<Option<(EntryCheckpoint, bool)>> = const { std::cell::Cell::new(None) }; }

#[cfg(test)]
thread_local! {
    static OBSERVER: std::cell::RefCell<Option<Box<dyn FnMut(EntryCheckpoint)>>> = const { std::cell::RefCell::new(None) };
    static ENTRY_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ENTRY_ADMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn entry_admission_count() -> usize {
    ENTRY_ADMISSIONS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn entry_load_count() -> usize {
    ENTRY_LOADS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn with_checkpoint_observer<T>(
    observer: impl FnMut(EntryCheckpoint) + 'static,
    action: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<Box<dyn FnMut(EntryCheckpoint)>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVER.with(|observer| *observer.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(OBSERVER.with(|slot| slot.replace(Some(Box::new(observer)))));
    action()
}

#[cfg(test)]
pub(super) fn with_failure<T>(stage: EntryCheckpoint, action: impl FnOnce() -> T) -> T {
    struct Restore(Option<(EntryCheckpoint, bool)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FAILURE.with(|failure| failure.set(self.0));
        }
    }
    let _restore = Restore(FAILURE.with(|failure| failure.replace(Some((stage, false)))));
    let result = action();
    assert!(
        FAILURE.with(|failure| failure.get() == Some((stage, true))),
        "preparation did not reach injected checkpoint {stage:?}"
    );
    result
}

fn sync_entry_tree(directory: &Path) -> Result<(), CompileError> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_entry_tree(&entry.path())?;
        } else {
            std::fs::File::open(entry.path())?.sync_all()?;
        }
    }
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

/// Open an explicitly selected completed artifact. Snapshot equality does not
/// claim that a fresh compilation with untracked inputs would yield this output.
pub fn load_selected_production_entry(
    directory: &Path,
    authority: &CompilerDeploymentAuthority,
    sources: &ProductionEntrySources,
) -> Result<ProductionEntryOutput, CompileError> {
    #[cfg(test)]
    ENTRY_LOADS.with(|loads| loads.set(loads.get() + 1));
    crate::host_work::checkpoint()?;
    let bytes = crate::checked_cell::read(directory.join(MANIFEST), MANIFEST_BYTES_LIMIT)?;
    let manifest: EntryManifest = serde_json::from_slice(&bytes).map_err(invalid)?;
    if manifest.schema != ENTRY_SCHEMA
        || manifest.purpose != EntryPurpose::OriginalSource
        || manifest.target != "__prepared"
        || &manifest.sources != sources
    {
        return Err(invalid(
            "original purpose, target or configured source selection differs",
        ));
    }
    CompilerDeploymentConfiguration::Configured(authority.clone())
        .validate_product_provenance(manifest.producer, manifest.worker)
        .map_err(invalid)?;
    let crate::toolchain::ConfiguredPackageSource::Rooted {
        supported_profile_id,
        ..
    } = &authority.package_source
    else {
        return Err(invalid(
            "original native output requires configured rooted package profile",
        ));
    };
    if manifest.profile == [0; 32] || &manifest.profile != supported_profile_id {
        return Err(invalid("original native output package profile differs"));
    }
    sources.revalidate(&manifest.source)?;
    let raw = directory.join("raw");
    if inventory(&raw)? != manifest.files {
        return Err(invalid("complete original container differs"));
    }
    let source = String::from_utf8(crate::host_work::read(&manifest.source)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let verified = VerifiedEntryOutput {
        root: &raw,
        manifest: &manifest,
    };
    let native = invocation_output::capture_retained(
        &verified,
        Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
            Default::default(),
        )),
    )?;
    let targets = native.bundle.targets();
    let [target] = targets.as_slice() else {
        return Err(invalid("retained output target count"));
    };
    let offer = ModuleCandidateOffer {
        selected: None,
        producer: manifest.producer.to_vec(),
        include: sources.include_roots(),
        exact: None,
        checked_values: None,
        activation_preview: None,
    };
    let offer = SelectedModuleCandidateOffer {
        offer,
        selected_session_values: SelectedSessionValueOwners::capture(std::iter::empty())
            .expect("validated retained-entry format has no session selections"),
    };
    let admitted = admit_original_entry(
        &raw,
        &manifest.source,
        source,
        &target.prepared_bytes,
        native.bundle.metadata(),
        &target.asks_bytes,
        &offer,
        &native,
    )?;
    admitted.verify_physical(&raw, &manifest.files)?;
    crate::host_work::checkpoint()?;
    Ok(admitted.output)
}

fn inventory(root: &Path) -> Result<BTreeMap<PathBuf, String>, CompileError> {
    if !std::fs::symlink_metadata(root)?.is_dir() {
        return Err(invalid("container root is not a directory"));
    }
    let mut remaining = vec![root.to_owned()];
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    while let Some(directory) = remaining.pop() {
        crate::host_work::checkpoint()?;
        for entry in std::fs::read_dir(directory)? {
            crate::host_work::checkpoint()?;
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                remaining.push(path);
                continue;
            }
            if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
                return Err(invalid(
                    "container contains an alias, special file or oversized artifact",
                ));
            }
            total = total
                .checked_add(metadata.len())
                .ok_or_else(|| invalid("container bound"))?;
            if total > MAX_CONTAINER_BYTES || files.len() >= MAX_FILES {
                return Err(invalid("container bound"));
            }
            let relative = path.strip_prefix(root).map_err(invalid)?.to_owned();
            files.insert(
                relative,
                format!("{:x}", Sha256::digest(crate::host_work::read(&path)?)),
            );
        }
    }
    Ok(files)
}

#[cfg(test)]
mod source_selection_tests {
    use super::*;
    use crate::certified_products::ProductOrigin;
    use proptest::prelude::*;
    use proptest::test_runner::FileFailurePersistence;

    #[derive(Clone, Debug)]
    enum ReservationOperation {
        Reserve,
        Submit,
        Release { fail_sync: bool },
        Abandon,
    }

    fn reservation_operation() -> impl Strategy<Value = ReservationOperation> {
        prop_oneof![
            Just(ReservationOperation::Reserve),
            Just(ReservationOperation::Submit),
            any::<bool>().prop_map(|fail_sync| ReservationOperation::Release { fail_sync }),
            Just(ReservationOperation::Abandon),
        ]
    }

    fn property_config() -> ProptestConfig {
        let mut config = ProptestConfig::default();
        if std::env::var_os("PROPTEST_CASES").is_none() {
            config.cases = 128;
        }
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        config
    }

    proptest! {
        #![proptest_config(property_config())]
        #[test]
        fn reservation_histories_preserve_submitted_originals(
            operations in prop::collection::vec(reservation_operation(), 1..48),
        ) {
            let root = tempfile::tempdir().unwrap();
            let output = root.path().join("entry");
            let staging = root.path().join("entry.preparing");
            let mut reservation = None;
            let mut reserved = false;
            let mut submitted = false;
            for operation in operations {
                match operation {
                    ReservationOperation::Reserve => {
                        let result = EntryPreparation::reserve(&output);
                        if reserved {
                            prop_assert!(matches!(result, Err(CompileError::EntryPreparationUnfinished { .. })), "unfinished original cannot be reserved again");
                        } else {
                            reservation = Some(result.unwrap());
                            reserved = true;
                            submitted = false;
                        }
                    }
                    ReservationOperation::Submit => {
                        if let Some(owner) = reservation.as_mut() {
                            owner.begin_execution();
                            std::fs::write(owner.raw().join("original"), b"issued bytes").unwrap();
                            submitted = true;
                        }
                    }
                    ReservationOperation::Release { fail_sync } => {
                        if let Some(owner) = reservation.take() {
                            let result = if fail_sync && !submitted {
                                with_failure(EntryCheckpoint::ReleaseSync, || owner.release_if_unsubmitted())
                            } else {
                                owner.release_if_unsubmitted()
                            };
                            if fail_sync && !submitted {
                                prop_assert!(matches!(result, Err(CompileError::EntryReservationReleaseUnconfirmed { .. })), "failed sync cannot confirm release");
                            } else {
                                prop_assert!(result.is_ok());
                            }
                            if !submitted {
                                reserved = false;
                            }
                        }
                    }
                    ReservationOperation::Abandon => { drop(reservation.take()); }
                }
                prop_assert_eq!(staging.exists(), reserved);
                prop_assert!(!output.exists(), "reservation never issues a published handoff");
                if submitted {
                    prop_assert_eq!(std::fs::read(staging.join("raw/original")).unwrap(), b"issued bytes");
                }
            }
        }
    }

    #[test]
    fn frozen_original_authentication_interrupts_without_source_or_container_fallback() {
        use tidepool_extract_cmd::{
            with_compiler_transaction_cancellable, CompilerTransactionCancellation,
            CompilerTransactionClose,
        };
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Original.hs");
        std::fs::write(&source, b"module Original where\nvalue = 1\n").unwrap();
        let cancellation = CompilerTransactionCancellation::new();
        cancellation.cancel();
        let stopped = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || FrozenEntrySources::capture(&[root.path().to_owned()], &source),
        );
        assert!(
            matches!(stopped.action, Err(CompileError::Io(error)) if error.kind() == std::io::ErrorKind::Interrupted)
        );
        assert_eq!(stopped.close, CompilerTransactionClose::NotStarted);
        let fresh = with_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || {
                let sources = FrozenEntrySources::capture(&[root.path().to_owned()], &source)?;
                assert!(FrozenEntrySources::source_file_matches(
                    &source,
                    b"module Original where\nvalue = 1\n"
                )?);
                sources.revalidate()
            },
        );
        fresh.action.unwrap();
        assert_eq!(fresh.close, CompilerTransactionClose::NotStarted);
    }
}
