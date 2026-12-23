//! Input continuity is distinct from native inventory identity. The digest
//! excludes compiler-assigned output identifiers; its private proof binds the
//! entire output bundle that consumed those inputs in this process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tidepool_repr::{execution_schema::PreparedProgram, DataConTable};

use crate::artifacts::YieldSite;
use crate::cache::{DependencyEvidence, ModuleImportEvidence, ResolutionEvidence};
use crate::certified_products::{
    CertifiedTargetPackageInterfaces, PackageInterfaceWitness, PendingCertifiedGroup,
    PendingImportOwner,
};
use crate::CompileError;

/// Compiler-issued custody of one completed original source compilation.
/// Cloning this proof does not authorize a different native output bundle.
#[derive(Debug, Clone)]
pub struct SealedOriginalCompileInput {
    identity: String,
    source: Arc<str>,
    original_execution: Arc<crate::declaration_context::OriginalExecutionEvidence>,
    target: Arc<PreparedProgram>,
    groups: Arc<[PendingCertifiedGroup]>,
    target_owners: Arc<[PendingImportOwner]>,
    package_interfaces: CertifiedTargetPackageInterfaces,
    table: DataConTable,
    sites: Arc<[YieldSite]>,
    native_sites: crate::checked_cell::SelectedNativeSites,
    replay: SourceReplayEligibility,
}

/// Eligibility of the original consumed source evidence for a new source recipe.
/// Completed native output custody is independent of this decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceReplayEligibility {
    Eligible,
    UntrackedInputs,
    IncompleteSelection,
    UntrackedInputsAndIncompleteSelection,
}

impl SourceReplayEligibility {
    fn from_evidence(evidence: &DependencyEvidence) -> Self {
        match (evidence.cache_safe, evidence.selection_complete) {
            (true, true) => Self::Eligible,
            (false, true) => Self::UntrackedInputs,
            (true, false) => Self::IncompleteSelection,
            (false, false) => Self::UntrackedInputsAndIncompleteSelection,
        }
    }
}

impl SealedOriginalCompileInput {
    /// Completion authority follows this original target's issued native closure.
    pub fn selected_native_sites(&self) -> &crate::checked_cell::SelectedNativeSites {
        &self.native_sites
    }

    /// Exact generated source bytes consumed by this completed original.
    pub fn original_source(&self) -> &str {
        &self.source
    }

    pub fn source_replay_eligibility(&self) -> SourceReplayEligibility {
        self.replay
    }

    /// Source-recipe intent is available only when its original evidence permits
    /// replay. The returned text remains an observation, never execution authority.
    pub fn replay_eligible_identity(&self) -> Option<&str> {
        (self.replay == SourceReplayEligibility::Eligible).then_some(self.identity.as_str())
    }

    pub(crate) fn issued_original_execution(
        &self,
    ) -> &Arc<crate::declaration_context::OriginalExecutionEvidence> {
        &self.original_execution
    }

    /// Versioned observation of original source continuity. This string alone
    /// is not executable authority and cannot reconstruct the private proof.
    pub fn original_input_identity(&self) -> &str {
        &self.identity
    }

    /// Validate the complete compiler output before lending its requested type source.
    #[allow(clippy::too_many_arguments)]
    pub fn validated_original_source(
        &self,
        prepared: &PreparedProgram,
        groups: &[PendingCertifiedGroup],
        target_owners: &[PendingImportOwner],
        package_interfaces: &CertifiedTargetPackageInterfaces,
        table: &DataConTable,
        yield_sites: &[YieldSite],
    ) -> Result<crate::declaration_context::ValidatedOriginalSource<'_>, CompileError> {
        if !self.matches_bundle(
            prepared,
            groups,
            target_owners,
            package_interfaces,
            table,
            yield_sites,
        ) {
            return Err(CompileError::ExtractFailed(
                "original source belongs to another compiler output bundle".into(),
            ));
        }
        Ok(
            crate::declaration_context::ValidatedOriginalSource::inputs_from(
                &self.original_execution,
                &self.target,
                &self.sites,
                self.selected_native_sites(),
                &[],
            ),
        )
    }

    /// Borrow execution evidence only after authenticating this output bundle.
    #[allow(clippy::too_many_arguments)]
    pub fn original_execution_evidence(
        &self,
        prepared: &PreparedProgram,
        groups: &[PendingCertifiedGroup],
        target_owners: &[PendingImportOwner],
        package_interfaces: &CertifiedTargetPackageInterfaces,
        table: &DataConTable,
        yield_sites: &[YieldSite],
    ) -> Result<Arc<crate::declaration_context::OriginalExecutionEvidence>, CompileError> {
        self.validated_original_source(
            prepared,
            groups,
            target_owners,
            package_interfaces,
            table,
            yield_sites,
        )?;
        Ok(Arc::clone(&self.original_execution))
    }

    /// Observe retained facts without claiming complete instance capture.
    #[allow(clippy::too_many_arguments)]
    pub fn original_execution_context(
        &self,
        prepared: &PreparedProgram,
        groups: &[PendingCertifiedGroup],
        target_owners: &[PendingImportOwner],
        package_interfaces: &CertifiedTargetPackageInterfaces,
        table: &DataConTable,
        yield_sites: &[YieldSite],
    ) -> Result<Arc<crate::declaration_context::ExactDeclarationContext>, CompileError> {
        Ok(Arc::clone(
            self.original_execution_evidence(
                prepared,
                groups,
                target_owners,
                package_interfaces,
                table,
                yield_sites,
            )?
            .context(),
        ))
    }

    pub fn matches_bundle(
        &self,
        prepared: &PreparedProgram,
        groups: &[PendingCertifiedGroup],
        target_owners: &[PendingImportOwner],
        package_interfaces: &CertifiedTargetPackageInterfaces,
        table: &DataConTable,
        yield_sites: &[YieldSite],
    ) -> bool {
        (std::ptr::eq(self.target.as_ref(), prepared) || self.target.as_ref() == prepared)
            && self.groups.as_ref() == groups
            && self.target_owners.as_ref() == target_owners
            && self
                .package_interfaces
                .matches_bundle(package_interfaces, prepared)
            && &self.table == table
            && same_sites(&self.sites, yield_sites)
    }
}

fn same_sites(left: &[YieldSite], right: &[YieldSite]) -> bool {
    crate::artifacts::yield_sites_metadata_digest(left)
        .ok()
        .zip(crate::artifacts::yield_sites_metadata_digest(right).ok())
        .is_some_and(|(left, right)| left == right)
}

/// Failure to authenticate the compiler's complete consumed package inputs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompileInputError {
    #[error("compiler input proof unavailable: {}", path.display())]
    Unavailable { path: PathBuf },
    #[error("malformed or oversized compiler input proof")]
    Malformed,
    #[error("unsupported compiler input proof version {found}; expected 1")]
    UnsupportedVersion { found: u64 },
    #[error("compiler input proof belongs to different dependency evidence")]
    DependencyMismatch,
    #[error("compiler input proof lacks exact checked module coverage")]
    OwnerCoverage,
    #[error("compiler input proof source differs for {unit}:{module}")]
    SourceMismatch { unit: String, module: String },
    #[error("compiler input proof does not support SOURCE boot owner {unit}:{module}")]
    UnsupportedBoot { unit: String, module: String },
    #[error("compiler input proof does not support compiler-provided direct import {imported_unit}:{imported_module} of {unit}:{module}")]
    UnsupportedWiredInput {
        unit: String,
        module: String,
        imported_unit: String,
        imported_module: String,
    },
    #[error("compiler input proof omits package import {imported} of {unit}:{module}")]
    MissingPackageImport {
        unit: String,
        module: String,
        imported: String,
    },
    #[error("compiler input proof has conflicting package selection for {unit}:{module}")]
    PackageConflict { unit: String, module: String },
    #[error("compiler input closure omits a checked package root")]
    IncompleteClosure,
    #[error("compiler input package interface changed: {}", path.display())]
    InterfaceChanged { path: PathBuf },
}

#[derive(Debug)]
pub(crate) struct ValidatedInputPackages {
    interfaces: BTreeMap<(String, String), PackageInterfaceWitness>,
    direct: Vec<((String, String), Vec<(String, String)>)>,
}

impl ValidatedInputPackages {
    #[cfg(test)]
    pub(crate) fn fixture_observations(
        &self,
    ) -> (
        Vec<(String, String)>,
        Vec<((String, String), Vec<(String, String)>)>,
    ) {
        (
            self.interfaces.keys().cloned().collect(),
            self.direct.clone(),
        )
    }

    pub(crate) fn decode_supported(
        bytes: &[u8],
        source: &crate::artifacts::SourceEvidenceAdmission<'_>,
    ) -> Result<Option<Self>, CompileInputError> {
        Self::supported(Self::decode(
            bytes,
            source.worker_bytes(),
            source
                .completed()
                .ordinary()
                .ok_or(CompileInputError::DependencyMismatch)?,
        ))
    }

    #[cfg(test)]
    fn read_supported_observations(
        path: &Path,
        evidence_bytes: &[u8],
        evidence: &DependencyEvidence,
    ) -> Result<Option<Self>, CompileInputError> {
        Self::supported(Self::read_observations(path, evidence_bytes, evidence))
    }

    fn supported(
        result: Result<Self, CompileInputError>,
    ) -> Result<Option<Self>, CompileInputError> {
        match result {
            Ok(proof) => Ok(Some(proof)),
            Err(
                failure @ (CompileInputError::UnsupportedBoot { .. }
                | CompileInputError::UnsupportedWiredInput { .. }),
            ) => {
                tracing::debug!(
                    ?failure,
                    "stable compiler input proof unavailable for unsupported input category"
                );
                Ok(None)
            }
            Err(failure) => Err(failure),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(interfaces: BTreeMap<(String, String), PackageInterfaceWitness>) -> Self {
        Self {
            interfaces,
            direct: Vec::new(),
        }
    }

    #[cfg(test)]
    fn read_observations(
        path: &Path,
        evidence_bytes: &[u8],
        evidence: &DependencyEvidence,
    ) -> Result<Self, CompileInputError> {
        Self::decode(&Self::read_bytes(path)?, evidence_bytes, evidence)
    }

    pub(crate) fn read_bytes(path: &Path) -> Result<Vec<u8>, CompileInputError> {
        use std::io::Read;
        let file = std::fs::File::open(path)
            .map_err(|_| CompileInputError::Unavailable { path: path.into() })?;
        let mut bytes = Vec::new();
        file.take((4 << 20) + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| CompileInputError::Unavailable { path: path.into() })?;
        Ok(bytes)
    }

    #[cfg(test)]
    pub(crate) fn fixture_read_observed(
        path: &Path,
        evidence_bytes: &[u8],
        evidence: &DependencyEvidence,
    ) -> Result<(Result<Self, CompileInputError>, [u8; 32]), CompileInputError> {
        let bytes = Self::read_bytes(path)?;
        let mut body_sha256 = None;
        let result = Self::decode_observed(&bytes, evidence_bytes, evidence, |body| {
            let mut canonical = vec![];
            ciborium::ser::into_writer(body, &mut canonical).expect("closed input body encoding");
            body_sha256 = Some(Sha256::digest(&canonical).into());
        });
        match body_sha256 {
            Some(digest) => Ok((result, digest)),
            None => Err(result.err().unwrap_or(CompileInputError::Malformed)),
        }
    }

    fn decode(
        bytes: &[u8],
        evidence_bytes: &[u8],
        evidence: &DependencyEvidence,
    ) -> Result<Self, CompileInputError> {
        Self::decode_observed(bytes, evidence_bytes, evidence, |_| {})
    }

    fn decode_observed(
        bytes: &[u8],
        evidence_bytes: &[u8],
        evidence: &DependencyEvidence,
        observe_body: impl FnOnce(&ciborium::value::Value),
    ) -> Result<Self, CompileInputError> {
        use ciborium::value::Value;
        if bytes.len() > 4 << 20 {
            return Err(CompileInputError::Malformed);
        }
        let mut cursor = std::io::Cursor::new(bytes);
        let value: Value = ciborium::de::from_reader_with_recursion_limit(&mut cursor, 16)
            .map_err(|_| CompileInputError::Malformed)?;
        if cursor.position() != bytes.len() as u64 {
            return Err(CompileInputError::Malformed);
        }
        let header = proof_row(&value, 4)?;
        if proof_string(&header[0])? != "TPCINPUT" {
            return Err(CompileInputError::Malformed);
        }
        let version: u64 = header[1]
            .as_integer()
            .and_then(|n| n.try_into().ok())
            .ok_or(CompileInputError::Malformed)?;
        if version != 1 {
            return Err(CompileInputError::UnsupportedVersion { found: version });
        }
        if proof_hash(&header[2])? != <[u8; 32]>::from(Sha256::digest(evidence_bytes)) {
            return Err(CompileInputError::DependencyMismatch);
        }
        let body = header[3].as_array().ok_or(CompileInputError::Malformed)?;
        observe_body(&header[3]);
        if body.first().and_then(Value::as_text) == Some("unsupported-wired") {
            let row = proof_row(&header[3], 4)?;
            let owner = proof_owner(&row[1])?;
            let checked: Vec<_> = evidence
                .modules
                .iter()
                .filter(|module| {
                    (module.unit.as_str(), module.module.as_str())
                        == (owner.0.as_str(), owner.1.as_str())
                        && !module.boot
                })
                .collect();
            if checked.len() != 1 {
                return Err(CompileInputError::OwnerCoverage);
            }
            let source = evidence
                .sources
                .iter()
                .filter(|source| source.path == checked[0].source)
                .collect::<Vec<_>>();
            if source.len() != 1 || source[0].sha256 != proof_string(&row[2])? {
                return Err(CompileInputError::SourceMismatch {
                    unit: owner.0,
                    module: owner.1,
                });
            }
            let provided = crate::recovery_artifacts::decode_compiler_provided_imports(&row[3])
                .map_err(|_| CompileInputError::Malformed)?;
            if provided != [crate::recovery_artifacts::CompilerProvidedImport::Primitive] {
                return Err(CompileInputError::Malformed);
            }
            return Err(CompileInputError::UnsupportedWiredInput {
                unit: owner.0,
                module: owner.1,
                imported_unit: "ghc-prim".into(),
                imported_module: "GHC.Prim".into(),
            });
        }
        if body.first().and_then(Value::as_text) == Some("unsupported-boot") {
            let owners = proof_row(&header[3], 2)?[1]
                .as_array()
                .ok_or(CompileInputError::Malformed)?;
            if owners.is_empty() || owners.len() > 4096 {
                return Err(CompileInputError::Malformed);
            }
            let mut selected = std::collections::BTreeSet::new();
            for owner in owners {
                if !selected.insert(proof_owner(owner)?) {
                    return Err(CompileInputError::OwnerCoverage);
                }
            }
            let expected: std::collections::BTreeSet<_> = evidence
                .modules
                .iter()
                .filter(|module| module.boot)
                .map(|module| (module.unit.clone(), module.module.clone()))
                .collect();
            if selected != expected {
                return Err(CompileInputError::OwnerCoverage);
            }
            let owner = selected
                .into_iter()
                .next()
                .ok_or(CompileInputError::Malformed)?;
            return Err(CompileInputError::UnsupportedBoot {
                unit: owner.0,
                module: owner.1,
            });
        }
        let body = proof_row(&header[3], 3)?;
        if proof_string(&body[0])? != "checked" {
            return Err(CompileInputError::Malformed);
        }
        let rows = body[1].as_array().ok_or(CompileInputError::Malformed)?;
        if rows.len() > 4096 {
            return Err(CompileInputError::Malformed);
        }
        let sources: BTreeMap<_, _> = evidence
            .sources
            .iter()
            .map(|source| (&source.path, &source.sha256))
            .collect();
        let mut expected = BTreeMap::new();
        for module in &evidence.modules {
            if module.boot {
                return Err(CompileInputError::OwnerCoverage);
            }
            if expected
                .insert((module.unit.clone(), module.module.clone()), module)
                .is_some()
            {
                return Err(CompileInputError::OwnerCoverage);
            }
        }
        let interfaces = proof_packages(&body[2])?;
        let mut direct = BTreeMap::new();
        for row in rows {
            let row = proof_row(row, 3)?;
            let owner = proof_owner(&row[0])?;
            let module = expected
                .get(&owner)
                .ok_or(CompileInputError::OwnerCoverage)?;
            if sources.get(&module.source).copied().map(String::as_str)
                != Some(proof_string(&row[1])?)
            {
                return Err(CompileInputError::SourceMismatch {
                    unit: owner.0,
                    module: owner.1,
                });
            }
            let roots = proof_packages(&row[2])?;
            for (package, witness) in &roots {
                if interfaces.get(package) != Some(witness) {
                    return Err(CompileInputError::IncompleteClosure);
                }
            }
            for imported in module
                .imports
                .iter()
                .filter(|imported| imported.selected.is_none())
            {
                let matches = roots
                    .keys()
                    .any(|(unit, name)| package_import_matches(imported, unit, name));
                if !matches {
                    return Err(CompileInputError::MissingPackageImport {
                        unit: owner.0.clone(),
                        module: owner.1.clone(),
                        imported: imported.module.clone(),
                    });
                }
            }
            if direct
                .insert(owner, roots.into_keys().collect::<Vec<_>>())
                .is_some()
            {
                return Err(CompileInputError::OwnerCoverage);
            }
        }
        if direct.keys().ne(expected.keys()) {
            return Err(CompileInputError::OwnerCoverage);
        }
        let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
        for witness in interfaces.values() {
            validation
                .verify(&witness.selected_path, &witness.sha256)
                .map_err(|_| CompileInputError::InterfaceChanged {
                    path: witness.selected_path.clone(),
                })?;
        }
        Ok(Self {
            interfaces,
            direct: direct.into_iter().collect(),
        })
    }
}

fn package_import_matches(import: &ModuleImportEvidence, unit: &str, module: &str) -> bool {
    module == import.module
        && match &import.qualifier {
            crate::cache::ImportQualifier::Unqualified => true,
            crate::cache::ImportQualifier::ThisUnit(required)
            | crate::cache::ImportQualifier::OtherUnit(required) => unit == required,
        }
}

fn proof_row(
    value: &ciborium::value::Value,
    len: usize,
) -> Result<&[ciborium::value::Value], CompileInputError> {
    value
        .as_array()
        .filter(|row| row.len() == len)
        .map(Vec::as_slice)
        .ok_or(CompileInputError::Malformed)
}
fn proof_string(value: &ciborium::value::Value) -> Result<&str, CompileInputError> {
    value
        .as_text()
        .filter(|s| !s.is_empty())
        .ok_or(CompileInputError::Malformed)
}
fn proof_owner(value: &ciborium::value::Value) -> Result<(String, String), CompileInputError> {
    let row = proof_row(value, 2)?;
    Ok((proof_string(&row[0])?.into(), proof_string(&row[1])?.into()))
}
fn proof_hash(value: &ciborium::value::Value) -> Result<[u8; 32], CompileInputError> {
    let text = proof_string(value)?;
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(CompileInputError::Malformed);
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
            .map_err(|_| CompileInputError::Malformed)?;
    }
    Ok(hash)
}
fn proof_packages(
    value: &ciborium::value::Value,
) -> Result<BTreeMap<(String, String), PackageInterfaceWitness>, CompileInputError> {
    let rows = value
        .as_array()
        .filter(|rows| rows.len() <= 16384)
        .ok_or(CompileInputError::Malformed)?;
    let mut packages = BTreeMap::new();
    for row in rows {
        let row = proof_row(row, 4)?;
        let owner = (
            proof_string(&row[0])?.to_owned(),
            proof_string(&row[1])?.to_owned(),
        );
        let path = PathBuf::from(proof_string(&row[2])?);
        if !path.is_absolute() {
            return Err(CompileInputError::Malformed);
        }
        let witness = PackageInterfaceWitness {
            selected_path: path,
            sha256: proof_hash(&row[3])?,
        };
        if packages.insert(owner.clone(), witness).is_some() {
            return Err(CompileInputError::PackageConflict {
                unit: owner.0,
                module: owner.1,
            });
        }
    }
    Ok(packages)
}

#[derive(Serialize)]
struct InputRecipe<'a> {
    version: &'static str,
    producer: &'a [u8],
    source: &'a str,
    target: &'a str,
    include: &'a [PathBuf],
    sources: Vec<&'a crate::cache::SourceEvidence>,
    modules: Vec<ModuleInput<'a>>,
    resolutions: Vec<&'a ResolutionEvidence>,
    packages: Vec<&'a str>,
    package_roots: &'a [((String, String), Vec<(String, String)>)],
    package_interfaces: Vec<(&'a (String, String), &'a Path, [u8; 32])>,
}

#[derive(Serialize)]
struct ModuleInput<'a> {
    unit: &'a str,
    module: &'a str,
    boot: bool,
    source: &'a Path,
    imports: Vec<&'a ModuleImportEvidence>,
}

fn canonical_rows<T: Serialize>(mut rows: Vec<T>) -> Vec<T> {
    // These closed evidence types serialize without fallible values.
    rows.sort_by_cached_key(|row| serde_json::to_vec(row).expect("closed input evidence"));
    rows
}

fn input_identity(
    producer: &[u8],
    include: &[PathBuf],
    evidence: &DependencyEvidence,
    packages: &ValidatedInputPackages,
    source: &str,
    target: &str,
) -> Result<String, CompileError> {
    let mut package_units: Vec<_> = evidence.packages.iter().map(String::as_str).collect();
    package_units.sort_unstable();
    package_units.dedup();
    // Map tuple keys cannot be serialized as a JSON object. Preserve the full
    // authenticated closure, including instance/family-only package imports.
    let recipe = InputRecipe {
        version: "tidepool-compile-input-v2",
        producer,
        source,
        target,
        include,
        sources: canonical_rows(evidence.sources.iter().collect()),
        modules: canonical_rows(
            evidence
                .modules
                .iter()
                .map(|module| ModuleInput {
                    unit: &module.unit,
                    module: &module.module,
                    boot: module.boot,
                    source: &module.source,
                    imports: canonical_rows(module.imports.iter().collect()),
                })
                .collect(),
        ),
        resolutions: canonical_rows(evidence.resolutions.iter().collect()),
        packages: package_units,
        package_roots: &packages.direct,
        package_interfaces: packages
            .interfaces
            .iter()
            .map(|(owner, witness)| (owner, witness.selected_path.as_path(), witness.sha256))
            .collect(),
    };
    let bytes = serde_json::to_vec(&recipe)
        .map_err(|error| CompileError::ExtractFailed(format!("compile input recipe: {error}")))?;
    Ok(format!(
        "tidepool-compile-input-v2:{:x}",
        Sha256::digest(bytes)
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn seal(
    producer: &[u8],
    include: &[PathBuf],
    admission: &crate::artifacts::SourceEvidenceAdmission<'_>,
    packages: &ValidatedInputPackages,
    source: &str,
    target: &str,
    prepared: &Arc<PreparedProgram>,
    groups: &Arc<[PendingCertifiedGroup]>,
    target_owners: &[PendingImportOwner],
    package_interfaces: &CertifiedTargetPackageInterfaces,
    table: DataConTable,
    sites: Vec<YieldSite>,
    native_sites: crate::checked_cell::SelectedNativeSites,
    issued: &crate::artifacts::AdmittedNativeTargetProducts,
) -> Result<Option<SealedOriginalCompileInput>, CompileError> {
    let evidence = admission.completed().ordinary().ok_or_else(|| {
        CompileError::ExtractFailed("ordinary compile input received a World observation".into())
    })?;
    if admission.exact().is_some() {
        return Err(CompileError::ExtractFailed(
            "ordinary compile input received exact source admission".into(),
        ));
    }
    // Original completed source output can retain compile-time execution.
    // Mutable resident Val/Lib interfaces belong to their exact context owner.
    if target_owners
        .iter()
        .chain(groups.iter().flat_map(PendingCertifiedGroup::imports))
        .any(|owner| matches!(owner, PendingImportOwner::Retained { .. }))
        || evidence.modules.iter().any(|module| {
            module.module.starts_with("Tidepool.Session.")
                || module
                    .imports
                    .iter()
                    .any(|import| import.module.starts_with("Tidepool.Session."))
        })
    {
        return Ok(None);
    }
    let completed = admission.completed().validate_expected_source(source);
    if producer.is_empty()
        || completed.is_err()
        || !package_interfaces.matches_target(prepared)
        || !issued.target().matches_prepared(prepared)
    {
        return Err(CompileError::ExtractFailed(
            "compile input identity lacks validated input or output ownership".into(),
        ));
    }
    crate::artifacts::YieldSites::from_sites(sites.clone())
        .map_err(|error| CompileError::Asks(error.to_string()))?;
    let include = include
        .iter()
        .map(std::path::absolute)
        .collect::<Result<Vec<_>, _>>()?;
    let original_execution =
        crate::declaration_context::OriginalExecutionEvidence::issue_ordinary_output(
            producer, admission, issued,
        )?;
    Ok(Some(SealedOriginalCompileInput {
        identity: input_identity(producer, &include, evidence, packages, source, target)?,
        source: source.into(),
        original_execution,
        target: prepared.clone(),
        groups: groups.clone(),
        target_owners: target_owners.to_vec().into(),
        package_interfaces: package_interfaces.clone(),
        table,
        sites: sites.into(),
        native_sites,
        replay: SourceReplayEligibility::from_evidence(evidence),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{ImportQualifier, ModuleEvidence, ProductAvailability, SourceEvidence};

    fn identity(
        producer: &[u8],
        include: &[PathBuf],
        evidence: &DependencyEvidence,
        packages: &BTreeMap<(String, String), PackageInterfaceWitness>,
        source: &str,
        target: &str,
    ) -> Result<String, CompileError> {
        input_identity(
            producer,
            include,
            evidence,
            &ValidatedInputPackages {
                interfaces: packages.clone(),
                direct: Vec::new(),
            },
            source,
            target,
        )
    }

    #[test]
    fn source_replay_eligibility_preserves_each_refusal() {
        for (cache_safe, selection_complete, eligibility) in [
            (true, true, SourceReplayEligibility::Eligible),
            (false, true, SourceReplayEligibility::UntrackedInputs),
            (true, false, SourceReplayEligibility::IncompleteSelection),
            (
                false,
                false,
                SourceReplayEligibility::UntrackedInputsAndIncompleteSelection,
            ),
        ] {
            let mut observed = evidence();
            observed.cache_safe = cache_safe;
            observed.selection_complete = selection_complete;
            assert_eq!(
                SourceReplayEligibility::from_evidence(&observed),
                eligibility
            );
        }
    }

    #[test]
    fn sealed_original_source_lends_evidence_only_for_its_actual_output() {
        let root = crate::artifacts::test_support::compiler_input_directory().unwrap();
        let authored = root.path().join("sources");
        std::fs::create_dir(&authored).unwrap();
        let source = authored.join("PreparedOriginal.hs");
        std::fs::write(
            &source,
            "module PreparedOriginal where\n__prepared :: Int\n__prepared = 42\n",
        )
        .unwrap();
        let sources = crate::artifacts::FrozenEntrySources::capture(&[authored], &source).unwrap();
        let entry = crate::artifacts::test_support::prepare_frozen_production_entry(
            &sources,
            root.path(),
            &root.path().join("entry"),
        )
        .unwrap();
        let other_entry = crate::artifacts::test_support::prepare_frozen_production_entry(
            &sources,
            root.path(),
            &root.path().join("other-entry"),
        )
        .unwrap();
        let proof = entry.products().original_compile_input().unwrap();
        let validated = proof
            .validated_original_source(
                &proof.target,
                &proof.groups,
                &proof.target_owners,
                &proof.package_interfaces,
                &proof.table,
                &proof.sites,
            )
            .unwrap();
        let crate::declaration_context::OriginalExecutionSource::Original(original) =
            validated.execution()
        else {
            panic!("ordinary output must retain actual original execution");
        };
        let other_input = other_entry.products().original_compile_input().unwrap();
        assert!(!Arc::ptr_eq(
            &original,
            other_input.issued_original_execution()
        ));
        assert_eq!(
            proof.original_input_identity(),
            other_input.original_input_identity(),
            "equal input observations do not pair separate output issuers"
        );
        let mismatch = original
            .completed()
            .unwrap()
            .issue_published_source_original("revision", other_input, original.target())
            .unwrap_err();
        assert!(matches!(mismatch, CompileError::ExtractFailed(message)
            if message == "exact declaration context: published source input belongs to another original execution"));
        assert!(Arc::ptr_eq(&original, &proof.original_execution));
        assert!(Arc::ptr_eq(
            &original,
            &entry.products().original_execution_evidence().unwrap()
        ));
        assert!(
            crate::declaration_context::CapturedTemplateImports::capture_fixture(&original, [])
                .unwrap()
                .is_none()
        );
        let projected = validated.project_type_interfaces(&[], &[]).unwrap();
        assert!(projected
            .compiler_source_support()
            .projection()
            .roles()
            .is_empty());
        assert_eq!(
            projected.toolchain_identity_sha256(),
            original.context().toolchain_identity_sha256()
        );
        assert_eq!(
            proof.source_replay_eligibility(),
            SourceReplayEligibility::Eligible
        );
        assert!(proof.matches_bundle(
            &proof.target,
            &proof.groups,
            &proof.target_owners,
            &proof.package_interfaces,
            &proof.table,
            &proof.sites,
        ));
        let mut changed = tidepool_repr::execution_schema::testing::wire_program();
        changed
            .globals
            .push(tidepool_repr::execution_schema::GlobalDecl {
                identity: tidepool_repr::execution_schema::testing::identity("Other", "value"),
                rep: tidepool_repr::execution_schema::RuntimeRep::LiftedRef,
                entry_signature: None,
                required_evaluated: false,
                required_generation: None,
            });
        let changed = tidepool_repr::execution_schema::testing::prepare(changed).unwrap();
        assert!(proof
            .validated_original_source(
                &changed,
                &proof.groups,
                &proof.target_owners,
                &proof.package_interfaces,
                &proof.table,
                &proof.sites,
            )
            .is_err());
        let mut edited_table = DataConTable::new();
        edited_table
            .insert_checked(tidepool_repr::DataCon {
                identity: {
                    let mut symbol =
                        tidepool_repr::execution_schema::testing::identity("Fixture", "Edited");
                    symbol.namespace = "constructor".into();
                    let mut family = symbol.clone();
                    family.namespace = "type".into();
                    tidepool_repr::execution_schema::testing::constructor_identity(symbol, family)
                },
                id: tidepool_repr::DataConId(99),
                name: "Edited".into(),
                tag: 1,
                rep_arity: 0,
                field_bangs: vec![],
                qualified_name: None,
                type_name: "Edited".into(),
            })
            .expect("valid fixture metadata");
        assert!(proof
            .validated_original_source(
                &proof.target,
                &proof.groups,
                &proof.target_owners,
                &proof.package_interfaces,
                &edited_table,
                &proof.sites,
            )
            .is_err());
        let sites = vec![YieldSite {
            site: 1,
            origin: "Root".into(),
            ordinal: 0,
            ty: "Int".into(),
            modules: vec![],
            heads: vec![],
            inputs: vec![],
            input_type_witnesses: vec![],
            reply_declaration: None,
            request_type_signatures: None,
        }];
        assert!(proof
            .validated_original_source(
                &proof.target,
                &proof.groups,
                &proof.target_owners,
                &proof.package_interfaces,
                &proof.table,
                &sites,
            )
            .is_err());
    }

    fn evidence() -> DependencyEvidence {
        DependencyEvidence {
            version: 4,
            cache_safe: true,
            selection_complete: true,
            sources: vec![
                SourceEvidence {
                    path: "@generated-source".into(),
                    sha256: "a".repeat(64),
                },
                SourceEvidence {
                    path: "/source/Driver.hs".into(),
                    sha256: "b".repeat(64),
                },
            ],
            modules: vec![ModuleEvidence {
                unit: "main".into(),
                module: "Root".into(),
                boot: false,
                source: "@generated-source".into(),
                product: ProductAvailability::Ready,
                imports: vec![ModuleImportEvidence {
                    qualifier: ImportQualifier::Unqualified,
                    module: "Driver".into(),
                    boot: false,
                    selected: Some("/source/Driver.hs".into()),
                }],
            }],
            resolutions: vec![ResolutionEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: "Driver".into(),
                boot: false,
                selected: Some("/source/Driver.hs".into()),
                candidates: vec!["/negative/Driver.hs".into(), "/source/Driver.hs".into()],
            }],
            packages: vec!["base".into(), "text".into()],
        }
    }

    #[test]
    fn compile_input_generated_source_relocation_is_stable() {
        let source = "module Root where root = 42";
        let input_at = |root: &Path| {
            let input = root.join("Root.hs");
            std::fs::write(&input, source).unwrap();
            let evidence = DependencyEvidence {
                version: 4,
                cache_safe: true,
                selection_complete: true,
                sources: vec![SourceEvidence {
                    path: input.clone(),
                    sha256: format!("{:x}", Sha256::digest(source)),
                }],
                modules: vec![ModuleEvidence {
                    unit: "main".into(),
                    module: "Root".into(),
                    boot: false,
                    source: input.clone(),
                    imports: vec![],
                    product: ProductAvailability::Ready,
                }],
                resolutions: vec![],
                packages: vec![],
            };
            let bytes = serde_json::to_vec(&evidence).unwrap();
            DependencyEvidence::from_worker(&bytes, &input, source).unwrap()
        };
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first = input_at(first.path());
        let second = input_at(second.path());
        assert_eq!(
            identity(b"producer", &[], &first, &BTreeMap::new(), source, "root").unwrap(),
            identity(b"producer", &[], &second, &BTreeMap::new(), source, "root").unwrap()
        );
    }

    #[test]
    fn compile_input_canonical_order_preserves_source_and_resolution_identity() {
        let evidence = evidence();
        let include = vec!["/negative".into(), "/source".into()];
        let packages = BTreeMap::from([(
            ("base".into(), "Instances".into()),
            PackageInterfaceWitness {
                selected_path: "/package/Instances.hi".into(),
                sha256: [3; 32],
            },
        )]);
        let identity = |evidence: &DependencyEvidence,
                        include: &[PathBuf],
                        producer: &[u8],
                        packages: &BTreeMap<_, _>| {
            identity(
                producer,
                include,
                evidence,
                packages,
                "complete source",
                "root",
            )
            .unwrap()
        };
        let expected = identity(&evidence, &include, b"producer", &packages);
        let mut reordered = evidence.clone();
        reordered.sources.reverse();
        reordered.packages.reverse();
        reordered.modules[0].product = ProductAvailability::InterfaceOnly;
        assert_eq!(
            expected,
            identity(&reordered, &include, b"producer", &packages)
        );
        let mut changed = evidence.clone();
        changed.sources[1].sha256 = "c".repeat(64);
        assert_ne!(
            expected,
            identity(&changed, &include, b"producer", &packages)
        );
        let mut changed = evidence.clone();
        changed.resolutions[0].candidates.reverse();
        assert_ne!(
            expected,
            identity(&changed, &include, b"producer", &packages)
        );
        let mut changed_include = include.clone();
        changed_include.reverse();
        assert_ne!(
            expected,
            identity(&evidence, &changed_include, b"producer", &packages)
        );
        assert_ne!(
            expected,
            identity(&evidence, &include, b"other producer", &packages)
        );
        let mut changed_packages = packages.clone();
        changed_packages.values_mut().next().unwrap().sha256 = [4; 32];
        assert_ne!(
            expected,
            identity(&evidence, &include, b"producer", &changed_packages)
        );
    }
    fn package_packet(
        evidence: &DependencyEvidence,
        raw: &[u8],
        packages: &BTreeMap<(String, String), PackageInterfaceWitness>,
    ) -> ciborium::value::Value {
        use ciborium::value::Value;
        let text = |s: String| Value::Text(s);
        let package_rows = || {
            Value::Array(
                packages
                    .iter()
                    .map(|((unit, module), witness)| {
                        Value::Array(vec![
                            text(unit.clone()),
                            text(module.clone()),
                            text(witness.selected_path.to_string_lossy().into()),
                            text(format!(
                                "{:x}",
                                Sha256::digest(std::fs::read(&witness.selected_path).unwrap())
                            )),
                        ])
                    })
                    .collect(),
            )
        };
        let rows = evidence
            .modules
            .iter()
            .map(|module| {
                Value::Array(vec![
                    Value::Array(vec![text(module.unit.clone()), text(module.module.clone())]),
                    text(
                        evidence
                            .sources
                            .iter()
                            .find(|source| source.path == module.source)
                            .unwrap()
                            .sha256
                            .clone(),
                    ),
                    Value::Array(
                        package_rows()
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|row| row.as_array().unwrap()[1].as_text() == Some("Facade"))
                            .cloned()
                            .collect(),
                    ),
                ])
            })
            .collect();
        Value::Array(vec![
            text("TPCINPUT".into()),
            Value::Integer(1.into()),
            text(format!("{:x}", Sha256::digest(raw))),
            Value::Array(vec![
                text("checked".into()),
                Value::Array(rows),
                package_rows(),
            ]),
        ])
    }
    fn packet_bytes(value: &ciborium::value::Value) -> Vec<u8> {
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(value, &mut bytes).unwrap();
        bytes
    }
    fn packet_fixture(
        root: &Path,
    ) -> (
        DependencyEvidence,
        BTreeMap<(String, String), PackageInterfaceWitness>,
    ) {
        let mut evidence = evidence();
        evidence.modules[0].imports.clear();
        evidence.resolutions.clear();
        evidence.modules[0].imports.push(ModuleImportEvidence {
            qualifier: ImportQualifier::OtherUnit("package".into()),
            module: "Facade".into(),
            boot: false,
            selected: None,
        });
        let packages = ["Facade", "Orphan", "Family"]
            .into_iter()
            .map(|module| {
                let path = root.join(format!("{module}.hi"));
                std::fs::write(&path, module).unwrap();
                (
                    ("package".into(), module.into()),
                    PackageInterfaceWitness {
                        selected_path: path,
                        sha256: Sha256::digest(module).into(),
                    },
                )
            })
            .collect();
        (evidence, packages)
    }
    #[test]
    fn compile_input_packet_binds_output_but_ignores_optional_product_availability() {
        let root = tempfile::tempdir().unwrap();
        let (cold, packages) = packet_fixture(root.path());
        let mut warm = cold.clone();
        warm.modules[0].product = ProductAvailability::InterfaceOnly;
        let cold_raw = serde_json::to_vec(&cold).unwrap();
        let warm_raw = serde_json::to_vec(&warm).unwrap();
        let cold_packet = packet_bytes(&package_packet(&cold, &cold_raw, &packages));
        let warm_packet = packet_bytes(&package_packet(&warm, &warm_raw, &packages));
        assert_ne!(cold_packet, warm_packet);
        let cold_proof = ValidatedInputPackages::decode(&cold_packet, &cold_raw, &cold).unwrap();
        let warm_proof = ValidatedInputPackages::decode(&warm_packet, &warm_raw, &warm).unwrap();
        assert_eq!(
            input_identity(b"producer", &[], &cold, &cold_proof, "same source", "root").unwrap(),
            input_identity(b"producer", &[], &warm, &warm_proof, "same source", "root").unwrap()
        );
        assert!(matches!(
            ValidatedInputPackages::decode(&cold_packet, &warm_raw, &warm),
            Err(CompileInputError::DependencyMismatch)
        ));
        let mut changed = warm.clone();
        changed.modules[0].imports[0].qualifier =
            ImportQualifier::OtherUnit("other-package".into());
        assert_ne!(
            input_identity(b"producer", &[], &cold, &cold_proof, "same source", "root").unwrap(),
            input_identity(
                b"producer",
                &[],
                &changed,
                &warm_proof,
                "same source",
                "root"
            )
            .unwrap()
        );
    }
    #[test]
    fn compile_input_packet_refuses_missing_owners_roots_and_versions() {
        use ciborium::value::Value;
        let root = tempfile::tempdir().unwrap();
        let (evidence, packages) = packet_fixture(root.path());
        let raw = serde_json::to_vec(&evidence).unwrap();
        let value = package_packet(&evidence, &raw, &packages);
        let mut missing = value.clone();
        missing.as_array_mut().unwrap()[3].as_array_mut().unwrap()[1] = Value::Array(vec![]);
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&missing), &raw, &evidence),
            Err(CompileInputError::OwnerCoverage)
        ));
        let mut missing = value.clone();
        missing.as_array_mut().unwrap()[3].as_array_mut().unwrap()[1]
            .as_array_mut()
            .unwrap()[0]
            .as_array_mut()
            .unwrap()[2] = Value::Array(vec![]);
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&missing), &raw, &evidence),
            Err(CompileInputError::MissingPackageImport { .. })
        ));
        let mut missing = value.clone();
        missing.as_array_mut().unwrap()[3].as_array_mut().unwrap()[2] = Value::Array(vec![]);
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&missing), &raw, &evidence),
            Err(CompileInputError::IncompleteClosure)
        ));
        let mut version = value.clone();
        version.as_array_mut().unwrap()[1] = Value::Integer(2.into());
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&version), &raw, &evidence),
            Err(CompileInputError::UnsupportedVersion { found: 2 })
        ));
        assert!(matches!(
            ValidatedInputPackages::decode(b"not cbor", &raw, &evidence),
            Err(CompileInputError::Malformed)
        ));
        assert!(matches!(
            ValidatedInputPackages::read_observations(
                &root.path().join("missing"),
                &raw,
                &evidence
            ),
            Err(CompileInputError::Unavailable { .. })
        ));
        let mut source = value.clone();
        source.as_array_mut().unwrap()[3].as_array_mut().unwrap()[1]
            .as_array_mut()
            .unwrap()[0]
            .as_array_mut()
            .unwrap()[1] = Value::Text("0".repeat(64));
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&source), &raw, &evidence),
            Err(CompileInputError::SourceMismatch { .. })
        ));
        let mut duplicate = value.clone();
        let closure = duplicate.as_array_mut().unwrap()[3].as_array_mut().unwrap()[2]
            .as_array_mut()
            .unwrap();
        closure.push(closure[0].clone());
        assert!(matches!(
            ValidatedInputPackages::decode(&packet_bytes(&duplicate), &raw, &evidence),
            Err(CompileInputError::PackageConflict { .. })
        ));
    }

    #[test]
    fn compile_input_optional_proof_withholds_only_explicit_unsupported_categories() {
        use ciborium::value::Value;
        let root = tempfile::tempdir().unwrap();
        let (evidence, packages) = packet_fixture(root.path());
        let raw = serde_json::to_vec(&evidence).unwrap();
        let owner = Value::Array(vec![
            Value::Text(evidence.modules[0].unit.clone()),
            Value::Text(evidence.modules[0].module.clone()),
        ]);
        let mut value = package_packet(&evidence, &raw, &packages);
        value.as_array_mut().unwrap()[3] = Value::Array(vec![
            Value::Text("unsupported-wired".into()),
            owner.clone(),
            Value::Text(
                evidence
                    .sources
                    .iter()
                    .find(|source| source.path == evidence.modules[0].source)
                    .unwrap()
                    .sha256
                    .clone(),
            ),
            Value::Array(vec![Value::Array(vec![
                Value::Text("primitive".into()),
                Value::Text("ghc-prim".into()),
                Value::Text("GHC.Prim".into()),
            ])]),
        ]);
        let path = root.path().join("compiler-inputs.cbor");
        std::fs::write(&path, packet_bytes(&value)).unwrap();
        assert!(matches!(
            ValidatedInputPackages::read_observations(&path, &raw, &evidence),
            Err(CompileInputError::UnsupportedWiredInput { .. })
        ));
        assert!(
            ValidatedInputPackages::read_supported_observations(&path, &raw, &evidence)
                .unwrap()
                .is_none()
        );
        let mut bare = value.clone();
        bare.as_array_mut().unwrap()[3]
            .as_array_mut()
            .unwrap()
            .pop();
        std::fs::write(&path, packet_bytes(&bare)).unwrap();
        assert!(matches!(
            ValidatedInputPackages::read_supported_observations(&path, &raw, &evidence),
            Err(CompileInputError::Malformed)
        ));
        let mut changed = value.clone();
        changed.as_array_mut().unwrap()[3].as_array_mut().unwrap()[2] = Value::Text("0".repeat(64));
        std::fs::write(&path, packet_bytes(&changed)).unwrap();
        assert!(matches!(
            ValidatedInputPackages::read_supported_observations(&path, &raw, &evidence),
            Err(CompileInputError::SourceMismatch { .. })
        ));
        value.as_array_mut().unwrap()[3] = Value::Array(vec![
            Value::Text("unsupported-boot".into()),
            Value::Array(vec![owner]),
        ]);
        std::fs::write(&path, packet_bytes(&value)).unwrap();
        assert!(matches!(
            ValidatedInputPackages::read_supported_observations(&path, &raw, &evidence),
            Err(CompileInputError::OwnerCoverage)
        ));
        let mut boot = evidence.clone();
        boot.modules[0].boot = true;
        let boot_raw = serde_json::to_vec(&boot).unwrap();
        value.as_array_mut().unwrap()[2] = Value::Text(format!("{:x}", Sha256::digest(&boot_raw)));
        std::fs::write(&path, packet_bytes(&value)).unwrap();
        assert!(
            ValidatedInputPackages::read_supported_observations(&path, &boot_raw, &boot)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            ValidatedInputPackages::read_supported_observations(&path, b"another offer", &evidence),
            Err(CompileInputError::DependencyMismatch)
        ));
        std::fs::write(&path, b"malformed").unwrap();
        assert!(matches!(
            ValidatedInputPackages::read_supported_observations(&path, &raw, &evidence),
            Err(CompileInputError::Malformed)
        ));
    }
    #[test]
    fn compile_input_packet_checks_transitive_orphan_and_family_bytes() {
        let root = tempfile::tempdir().unwrap();
        let (evidence, packages) = packet_fixture(root.path());
        let raw = serde_json::to_vec(&evidence).unwrap();
        let bytes = packet_bytes(&package_packet(&evidence, &raw, &packages));
        for module in ["Orphan", "Family"] {
            let path = root.path().join(format!("{module}.hi"));
            std::fs::write(&path, "changed").unwrap();
            assert!(
                matches!(ValidatedInputPackages::decode(&bytes,&raw,&evidence),Err(CompileInputError::InterfaceChanged{path:p}) if p==path)
            );
            std::fs::write(&path, module).unwrap();
        }
    }
}
