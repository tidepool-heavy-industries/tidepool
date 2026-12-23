//! Bounded durable storage for worker-certified module products. Records are
//! candidates only; the resident compiler must recheck their GHC semantics.

use ciborium::value::Value;
use serde::{Deserialize, Serialize};

mod candidate_diagnostics;
#[cfg(test)]
mod codec_measurement;
pub(crate) mod dependencies;
#[cfg(test)]
mod fixture_packets;
mod inventory;
#[cfg(test)]
mod product_decode_observer;
#[cfg(test)]
mod protected_native_availability_tests;
#[cfg(test)]
pub(crate) mod publication_observer {
    use std::cell::RefCell;

    #[derive(Clone, Debug, Eq, PartialEq)]
    pub(crate) enum Stage {
        BeforeOwner,
        BeforeDependencies,
        BeforeRecord,
        Completed,
        ProofEncoded {
            sha256: String,
            bytes: u64,
        },
        ProofPublished {
            sha256: String,
            bytes: u64,
            path: std::path::PathBuf,
        },
    }

    type Observer = Box<dyn FnMut(Stage)>;

    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
    }

    pub(super) fn observe(stage: Stage) {
        OBSERVER.with_borrow_mut(|observer| {
            if let Some(observer) = observer {
                observer(stage);
            }
        });
    }

    pub(crate) fn with_observer<T>(
        observer: impl FnMut(Stage) + 'static,
        action: impl FnOnce() -> T,
    ) -> T {
        struct Restore(Option<Observer>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OBSERVER.with_borrow_mut(|observer| *observer = self.0.take());
            }
        }
        let _restore =
            Restore(OBSERVER.with_borrow_mut(|active| active.replace(Box::new(observer))));
        action()
    }
}

pub(crate) mod shared_evidence;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tidepool_repr::execution_schema::{
    CachedHomeOwner, InventoryDecodeLimits, ModuleVersion, ProjectedGroup, RawModuleProduct,
    ResultContract, RuntimeRep, Signature, SymbolIdentity,
};

use crate::cache::DependencyEvidence;
#[cfg(test)]
use crate::cache::ProductAvailability;
use crate::certified_products::{CurrentProducts, VerifiedCandidateProduct};
use crate::recovery_artifacts::{
    CertifiedRecoveryProduct, PackageInterfaceValidation, RecoveryArtifactError,
    RecoveryArtifactRef,
};

pub(crate) const RECORD_LIMIT: usize = 32 << 20;
const MANIFEST_LIMIT: usize = 4 << 20;
const CANDIDATE_LIMIT: usize = 128;
const RECORD_DIR: &str = "module-candidates-v13";
const RECORD_MAGIC: &[u8; 8] = b"TPCRE12\n";
const RECORD_VERSION: u32 = 12;
const HEADER_LIMIT: usize = 64 << 10;
const PAYLOAD_LIMIT: usize = 128 << 20;
// A measured 33,955,557-byte ordinary resident display graph fits within one
// module's bound. The enclosing inventory can contain many such owners.
pub(crate) const PRODUCT_MODULE_MAX_BYTES: usize = 64 << 20;

pub(crate) fn product_decode_limits() -> InventoryDecodeLimits {
    InventoryDecodeLimits {
        max_module_bytes: PRODUCT_MODULE_MAX_BYTES,
        ..InventoryDecodeLimits::default()
    }
}

/// The worker emits one sealed package-import witness for each fresh product.
/// Keep its original bytes: candidate identity and recovery must bind the same
/// direct selections that GHC actually loaded in this transaction.
pub(crate) fn split_package_imports(
    bytes: &[u8],
    products: &[impl AsRef<RawModuleProduct>],
) -> Option<BTreeMap<(String, String), Vec<u8>>> {
    split_package_imports_with_operation(
        bytes,
        products,
        &tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
    )
    .ok()
    .flatten()
}

pub(crate) fn split_package_imports_with_operation(
    bytes: &[u8],
    products: &[impl AsRef<RawModuleProduct>],
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<Option<BTreeMap<(String, String), Vec<u8>>>, tidepool_repr::execution_schema::ParseError>
{
    let value = match operation.decode_value(bytes, operation.limits().max_bytes) {
        Ok(value) => value,
        Err(
            error @ tidepool_repr::execution_schema::ParseError::LimitExceeded(
                "work" | "accounting owner",
            ),
        )
        | Err(error @ tidepool_repr::execution_schema::ParseError::ByteLimit { .. }) => {
            return Err(error)
        }
        Err(_) => return Ok(None),
    };
    operation.charge_value_copies(&value, 1)?;
    operation.charge(bytes.len())?;
    struct OriginalEncoding<'a> {
        bytes: &'a [u8],
        position: usize,
    }
    impl std::io::Write for OriginalEncoding<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let end = self
                .position
                .checked_add(bytes.len())
                .ok_or_else(|| std::io::Error::other("canonical size overflow"))?;
            if self.bytes.get(self.position..end) != Some(bytes) {
                return Err(std::io::Error::other("noncanonical package bundle"));
            }
            self.position = end;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut original = OriginalEncoding { bytes, position: 0 };
    if ciborium::ser::into_writer(&value, &mut original).is_err()
        || original.position != bytes.len()
    {
        return Ok(None);
    }
    let decoded = (|| {
        let Value::Array(fields) = value else {
            return None;
        };
        let [Value::Text(magic), Value::Integer(version), Value::Array(rows)] =
            <[Value; 3]>::try_from(fields).ok()?
        else {
            return None;
        };
        if magic != "TPPKGBUNDLES" || version != 1.into() || rows.len() != products.len() {
            return None;
        }
        let mut by_owner = BTreeMap::new();
        for row in rows {
            let Value::Array(fields) = row else {
                return None;
            };
            let [Value::Text(unit), Value::Text(module), Value::Bytes(sidecar)] =
                <[Value; 3]>::try_from(fields).ok()?
            else {
                return None;
            };
            if sidecar.len() > (4 << 20)
                || !products.iter().any(|product| {
                    product.as_ref().unit == unit && product.as_ref().module == module
                })
                || by_owner.insert((unit, module), sidecar).is_some()
            {
                return None;
            }
        }
        Some(by_owner)
    })();
    Ok(decoded)
}

fn identity_value(identity: &SymbolIdentity) -> Value {
    Value::Array(vec![
        Value::Text(identity.unit.clone()),
        Value::Text(identity.module.clone()),
        Value::Text(identity.namespace.clone()),
        Value::Text(identity.occurrence.clone()),
        identity
            .record_parent
            .clone()
            .map_or(Value::Null, Value::Text),
    ])
}

fn rep_value(rep: RuntimeRep) -> Value {
    let (tag, bits) = match rep {
        RuntimeRep::Void => ("void", 0),
        RuntimeRep::LiftedRef => ("lifted", 0),
        RuntimeRep::UnliftedRef => ("unlifted", 0),
        RuntimeRep::Address => ("address", 0),
        RuntimeRep::Int(bits) => ("int", bits),
        RuntimeRep::Word(bits) => ("word", bits),
        RuntimeRep::Float(bits) => ("float", bits),
    };
    Value::Array(vec![Value::Text(tag.into()), Value::Integer(bits.into())])
}

fn signature_value(signature: &Signature) -> Value {
    let (tag, results) = match &signature.results {
        ResultContract::Returns(results) => ("returns", results.as_slice()),
        ResultContract::NoSuccess => ("no_success", &[][..]),
        ResultContract::CallerResult => ("caller_result", &[][..]),
    };
    Value::Array(vec![
        Value::Array(signature.arguments.iter().copied().map(rep_value).collect()),
        Value::Array(vec![
            Value::Text(tag.into()),
            Value::Array(results.iter().copied().map(rep_value).collect()),
        ]),
    ])
}

#[cfg(test)]
fn group_inventory(group: &ProjectedGroup) -> Value {
    let signatures = group.definitions();
    Value::Array(vec![
        Value::Integer(group.original_ordinal().into()),
        Value::Array(group.binders().iter().map(identity_value).collect()),
        Value::Array(
            group
                .globals()
                .iter()
                .map(|global| {
                    Value::Array(vec![
                        identity_value(&global.identity),
                        rep_value(global.rep),
                        global
                            .entry_signature
                            .and_then(|id| signatures.signatures().get(id.0 as usize))
                            .map_or(Value::Null, signature_value),
                        Value::Bool(global.required_evaluated),
                        global
                            .required_generation
                            .map_or(Value::Null, |generation| Value::Integer(generation.into())),
                    ])
                })
                .collect(),
        ),
    ])
}

/// A singleton product and the exact bounded bytes that issued it. Construction
/// stays with the decoder; later certification borrows this immutable pairing.
#[derive(Debug)]
pub(crate) struct CandidateProduct {
    bytes: Arc<[u8]>,
    decoded: RawModuleProduct,
}

impl CandidateProduct {
    #[cfg(test)]
    fn decode_product(
        bytes: &[u8],
        requirements: &tidepool_repr::execution_schema::ProgramRequirements,
    ) -> Option<RawModuleProduct> {
        let operation =
            tidepool_repr::execution_schema::InventoryOperation::new(product_decode_limits());
        Self::decode_product_with_operation(bytes, requirements, &operation).ok()?
    }

    fn decode_product_with_operation(
        bytes: &[u8],
        requirements: &tidepool_repr::execution_schema::ProgramRequirements,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<Option<RawModuleProduct>, tidepool_repr::execution_schema::ParseError> {
        #[cfg(test)]
        product_decode_observer::record();
        let (product, coverage) = operation.parse_recovery_module_product(bytes, requirements)?;
        Ok(
            (coverage == tidepool_repr::execution_schema::ModuleProductCoverage::Complete)
                .then_some(product),
        )
    }

    #[cfg(test)]
    pub(crate) fn decode(bytes: Vec<u8>) -> Option<Self> {
        let requirements = crate::prepared_artifact::production_requirements().ok()?;
        let operation =
            tidepool_repr::execution_schema::InventoryOperation::new(product_decode_limits());
        Self::decode_with_operation(bytes.into(), &requirements, &operation).ok()?
    }

    pub(crate) fn decode_with_operation(
        bytes: Arc<[u8]>,
        requirements: &tidepool_repr::execution_schema::ProgramRequirements,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<Option<Self>, tidepool_repr::execution_schema::ParseError> {
        Ok(
            Self::decode_product_with_operation(&bytes, requirements, operation)?
                .map(|decoded| Self { bytes, decoded }),
        )
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub(crate) fn decoded(&self) -> &RawModuleProduct {
        &self.decoded
    }
}

impl std::ops::Deref for CandidateProduct {
    type Target = RawModuleProduct;
    fn deref(&self) -> &Self::Target {
        &self.decoded
    }
}

#[derive(Debug)]
pub(crate) struct CandidateBundle {
    pub owner: CachedHomeOwner,
    pub product: VerifiedCandidateProduct,
    pub source: PathBuf,
    pub source_sha256: String,
    pub iface_path: PathBuf,
    pub iface_sha256: String,
    pub package_imports_path: PathBuf,
    pub package_imports_sha256: String,
    pub package_imports_bytes: Vec<u8>,
    pub evidence: shared_evidence::SharedEvidence,
    pub target_source: String,
    pub original_execution: Option<OriginalCandidateExecution>,
    pub original_module_interface: crate::certified_products::CertifiedModuleInterface,
    pub(crate) execution_admitted: bool,
}

/// Certified candidate facts used by admission and retained native availability.
/// Request transport is a separate owner and cannot be reconstructed from this inventory.
#[derive(Debug)]
pub(crate) struct CandidateInventory {
    pub by_owner: BTreeMap<(String, String), CandidateBundle>,
    pub(crate) contextual_native_availability:
        Vec<crate::recovery_artifacts::CertifiedRecoveryProduct>,
}

#[derive(Debug)]
pub(crate) struct CandidateSet {
    pub(crate) inventory: CandidateInventory,
    manifest: inventory::CandidateManifest,
    acquisition: crate::declaration_context::original_inputs::OriginalInputAcquisition,
}

impl std::ops::Deref for CandidateSet {
    type Target = CandidateInventory;
    fn deref(&self) -> &CandidateInventory {
        &self.inventory
    }
}

impl CandidateSet {
    pub(crate) fn materialize(
        &self,
        resources: &mut tidepool_extract_cmd::CompilerInputResources,
    ) -> Result<Option<PathBuf>, crate::CompileError> {
        let mut request_resources = tidepool_extract_cmd::CompilerInputResources::default();
        let acquisition = self.acquisition.materialize(&mut request_resources)?;
        let bytes = match self
            .manifest
            .clone()
            .encode_with_acquisition(|_| Ok((acquisition, ())))
        {
            Ok((bytes, ())) => bytes,
            Err(inventory::InventoryEncodingError::Budget {
                resource: inventory::InventoryResource::ManifestBytes,
                ..
            }) => return Ok(None),
            Err(error) => {
                return Err(crate::CompileError::ExtractFailed(format!(
                    "candidate manifest encoding: {error:?}"
                )))
            }
        };
        let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
        let path = directory.path().join("module-candidates.cbor");
        tidepool_atomic_write::write_best_effort(&path, &bytes).map_err(std::io::Error::from)?;
        request_resources.add_directory(directory);
        resources.extend(request_resources);
        Ok(Some(path))
    }
}

struct CandidatePreparation {
    manifest: inventory::CandidateManifest,
    graph_paths: BTreeMap<[u8; 32], PathBuf>,
    by_owner: BTreeMap<(String, String), CandidateBundle>,
    contextual_native_availability: Vec<crate::recovery_artifacts::CertifiedRecoveryProduct>,
    transport: CandidateInputTransport,
    producer: Vec<u8>,
}
impl CandidatePreparation {
    fn finish(self) -> Result<Option<CandidateSet>, crate::CompileError> {
        // Even the smallest acquisition descriptor cannot rescue an oversized
        // semantic envelope. Refuse it before allocating any transport arena.
        match self.manifest.clone().encode_with_acquisition(|_| {
            Ok((Value::Array(vec![Value::Text("fresh-files".into())]), ()))
        }) {
            Ok(_) => {}
            Err(inventory::InventoryEncodingError::Budget {
                resource: inventory::InventoryResource::ManifestBytes,
                ..
            }) => return Ok(None),
            Err(error) => {
                return Err(crate::CompileError::ExtractFailed(format!(
                    "candidate manifest encoding: {error:?}"
                )))
            }
        }

        let acquisition = match self.transport {
            CandidateInputTransport::OwnedArena => candidate_owned_acquisition(
                &self.manifest.selected_metadata(),
                &self.graph_paths,
                &self.by_owner,
                &self.producer,
            )?,
            #[cfg(test)]
            CandidateInputTransport::DurableFiles => {
                crate::declaration_context::original_inputs::OriginalInputAcquisition::durable_files(
                )
            }
        };
        Ok(Some(CandidateSet {
            manifest: self.manifest,
            acquisition,
            inventory: CandidateInventory {
                by_owner: self.by_owner,
                contextual_native_availability: self.contextual_native_availability,
            },
        }))
    }
}

/// The original version recipe is retained, never inferred from a later offer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum CandidateVersionOrigin {
    Ordinary,
    Exact { semantic_sha256: [u8; 32] },
}

/// Constructed only after the original owner, Home seal and graph are verified.
#[derive(Clone, Debug)]
pub(crate) struct OriginalCandidateExecution {
    pub(crate) graph: Arc<crate::execution_source::CertifiedExecutionSourceGraph>,
}

/// The source lookup recipe is portable across requests. It identifies the
/// issuing compilation, never a new version for the consumer's include roots.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateRecipe {
    #[serde(with = "opaque_bytes")]
    endpoint: Vec<u8>,
    include: Vec<PathBuf>,
    unit: String,
    module: String,
    source: PathBuf,
    source_sha256: String,
    target_source: String,
    version_origin: CandidateVersionOrigin,
}

impl CandidateRecipe {
    fn producer(&self) -> [u8; 32] {
        crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(&self.endpoint)
            .sha256()
    }

    fn version(&self, interface: &[u8], products: &[u8], packages: &[u8]) -> Option<ModuleVersion> {
        Some(match &self.version_origin {
            CandidateVersionOrigin::Ordinary => module_version_for_product(
                &self.endpoint,
                &self.include,
                &self.source_sha256,
                interface,
                products,
                packages,
            ),
            CandidateVersionOrigin::Exact { semantic_sha256 } => exact_module_version_for_product(
                &self.endpoint,
                semantic_sha256,
                &self.unit,
                &self.module,
                &parse_sha(&self.source_sha256)?,
                interface,
                products,
                packages,
            ),
        })
    }

    /// Storage authenticates the canonical and native artifacts together.
    /// Bind that exact delivery to the *original* source recipe as well.
    fn matches(
        &self,
        owner: &CachedHomeOwner,
        canonical: &crate::certified_products::CertifiedModuleInterface,
        product: &[u8],
        graph: Option<&Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
    ) -> bool {
        let semantic = match self.version_origin {
            CandidateVersionOrigin::Ordinary => None,
            CandidateVersionOrigin::Exact { semantic_sha256 } => Some(semantic_sha256),
        };
        owner.unit == self.unit
            && owner.module == self.module
            && canonical.producer_sha256() == self.producer()
            && Some(canonical.source_sha256()) == parse_sha(&self.source_sha256)
            && graph.is_none_or(|graph| {
                graph.semantic_sha256() == semantic
                    && graph.producer_sha256() == canonical.producer_sha256()
            })
            && self
                .version(
                    canonical.interface_bytes(),
                    product,
                    canonical.package_imports_bytes(),
                )
                .as_ref()
                == Some(&owner.module_version)
    }
}

/// The only publishable input is an exact current issuance joined with the
/// dependency proof from that invocation. A custody inventory cannot issue it.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
struct PreparedRecord {
    group_rows: usize,
    recipe: CandidateRecipe,
    evidence: shared_evidence::SharedEvidence,
    original: CertifiedRecoveryProduct,
}

impl PreparedRecord {
    fn materialize(
        &self,
        root: &Path,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Record, RecoveryArtifactError> {
        let mut references =
            crate::recovery_artifacts::materialize_certified_products_with_validation(
                root,
                self.recipe.producer(),
                std::slice::from_ref(&self.original),
                validation,
                crate::recovery_artifacts::MaterializationMode::Scratch,
            )?;
        let original = references.pop().expect("one reference per original");
        let evidence = self
            .evidence
            .reference()
            .expect("captured dependency proof")
            .clone();
        Ok(Record {
            root: root.to_owned(),
            data: RecordData {
                tag: "TPMCAN".into(),
                version: RECORD_VERSION,
                recipe: self.recipe.clone(),
                evidence,
                original,
            },
            evidence: self.evidence.clone(),
        })
    }
}

/// Lookup rows carry references only. Verify the immutable dependencies at
/// admission, after checking the request and source freshness.
#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(Clone))]
#[serde(deny_unknown_fields)]
struct RecordData {
    tag: String,
    version: u32,
    recipe: CandidateRecipe,
    evidence: shared_evidence::EvidenceRef,
    original: RecoveryArtifactRef,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
struct Record {
    root: PathBuf,
    data: RecordData,
    evidence: shared_evidence::SharedEvidence,
}

impl std::ops::Deref for Record {
    type Target = CandidateRecipe;
    fn deref(&self) -> &Self::Target {
        &self.data.recipe
    }
}

#[cfg(test)]
impl std::ops::DerefMut for Record {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data.recipe
    }
}

struct ValidatedCandidate {
    recipe: CandidateRecipe,
    evidence: shared_evidence::SharedEvidence,
    product: VerifiedCandidateProduct,
    canonical: crate::certified_products::CertifiedModuleInterface,
    execution_source: Option<Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
    packages: crate::recovery_artifacts::ValidatedPackageImports,
}

impl std::ops::Deref for ValidatedCandidate {
    type Target = CandidateRecipe;
    fn deref(&self) -> &Self::Target {
        &self.recipe
    }
}

/// Opaque compiler buffers are byte strings, never element-wise integer arrays.
/// Record readers bound the entire encoded payload before invoking serde;
/// ciborium grows buffers from consumed chunks, not an untrusted length hint.
mod opaque_bytes {
    use serde::{de, Deserializer, Serializer};

    struct Bytes<const LIMIT: usize>;

    impl<'de, const LIMIT: usize> de::Visitor<'de> for Bytes<LIMIT> {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "a byte string of at most {LIMIT} bytes")
        }

        fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
            if value.len() > LIMIT {
                return Err(E::custom("candidate byte string exceeds field limit"));
            }
            Ok(value.to_vec())
        }

        fn visit_byte_buf<E: de::Error>(self, value: Vec<u8>) -> Result<Self::Value, E> {
            if value.len() > LIMIT {
                return Err(E::custom("candidate byte string exceeds field limit"));
            }
            Ok(value)
        }
    }

    fn serialize_bounded<S: Serializer, const LIMIT: usize>(
        value: &[u8],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if value.len() > LIMIT {
            return Err(serde::ser::Error::custom(
                "candidate byte string exceeds field limit",
            ));
        }
        serializer.serialize_bytes(value)
    }

    pub(super) fn serialize<S: Serializer>(value: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serialize_bounded::<S, 4096>(value, serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        deserializer.deserialize_byte_buf(Bytes::<4096>)
    }
}

fn sha(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn absolute(path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    canonical.is_absolute().then_some(canonical)
}

pub(crate) fn context_paths(include: &[PathBuf]) -> Option<Vec<PathBuf>> {
    include.iter().map(|p| absolute(p)).collect()
}

fn record_dir(endpoint_identity: &[u8]) -> PathBuf {
    crate::paths::compile_cache_dir()
        .join(RECORD_DIR)
        .join(sha(endpoint_identity))
}

/// This bounded projection is discovery advice, never compilation authority.
/// The selected payload must authenticate it before ordinary record validation.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RecordHeader {
    endpoint: Vec<u8>,
    include: Vec<PathBuf>,
    unit: String,
    module: String,
    source: PathBuf,
    payload_len: u64,
    payload_sha256: String,
}

impl RecordHeader {
    fn for_record(record: &CandidateRecipe, payload: &[u8]) -> Self {
        Self {
            endpoint: record.endpoint.clone(),
            include: record.include.clone(),
            unit: record.unit.clone(),
            module: record.module.clone(),
            source: record.source.clone(),
            payload_len: payload.len() as u64,
            payload_sha256: sha(payload),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PublicationDisposition {
    IncludeUnavailable,
    InvocationProofRejected,
    ProductSplitRejected,
    PackageBundleRejected,
    GenerationDependent,
    PackageWitnessMissing,
    PackageWitnessRejected,
    ProductOwnerRejected,
    ModuleEvidenceRejected,
    GeneratedRequestTarget,
    SourceUnavailable,
    SourceEvidenceRejected,
    Eligible,
    SourceRootUnavailable,
    DirectoryUnavailable,
    PayloadEncodingRejected,
    PayloadLimit,
    HeaderEncodingRejected,
    HeaderLimit,
    WriteRejected,
    Published,
    ExactContext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RecordEncodingRejection {
    disposition: PublicationDisposition,
    payload_bytes: Option<usize>,
}

struct PublicationDiagnostics {
    remaining: usize,
}

impl PublicationDiagnostics {
    fn new() -> Self {
        Self {
            remaining: if std::env::var(crate::timing::TIMING_ENV).as_deref() == Ok("1") {
                CANDIDATE_LIMIT
            } else {
                0
            },
        }
    }

    fn report(
        &mut self,
        product: &RawModuleProduct,
        original_bytes: Option<usize>,
        encoded_payload_bytes: Option<usize>,
        disposition: PublicationDisposition,
    ) {
        self.report_owner(
            &product.unit,
            &product.module,
            product.groups.len(),
            original_bytes,
            encoded_payload_bytes,
            disposition,
        );
    }

    fn report_owner(
        &mut self,
        unit: &str,
        module: &str,
        group_rows: usize,
        original_bytes: Option<usize>,
        encoded_payload_bytes: Option<usize>,
        disposition: PublicationDisposition,
    ) {
        if self.remaining == 0 {
            return;
        }
        self.remaining -= 1;
        tracing::debug!(target: "tidepool_toolchain::module_candidates",
            phase = "candidate_publication_owner", disposition = ?disposition,
            unit, module, group_rows,
            original_bytes_known = original_bytes.is_some(),
            original_bytes = original_bytes.unwrap_or_default(),
            encoded_payload_bytes_known = encoded_payload_bytes.is_some(),
            encoded_payload_bytes = encoded_payload_bytes.unwrap_or_default(),
            "ordinary module candidate publication disposition");
    }
}

pub(crate) fn record_exact_context_publication_skip(products: &[impl AsRef<RawModuleProduct>]) {
    let mut diagnostics = PublicationDiagnostics::new();
    for product in products {
        diagnostics.report(
            product.as_ref(),
            None,
            None,
            PublicationDisposition::ExactContext,
        );
    }
}

fn encode_record_checked(record: &Record) -> Result<Vec<u8>, RecordEncodingRejection> {
    let payload = shared_evidence::encode_record(record).ok_or(RecordEncodingRejection {
        disposition: PublicationDisposition::PayloadEncodingRejected,
        payload_bytes: None,
    })?;
    if payload.len() > RECORD_LIMIT {
        return Err(RecordEncodingRejection {
            disposition: PublicationDisposition::PayloadLimit,
            payload_bytes: Some(payload.len()),
        });
    }
    let header = serde_json::to_vec(&RecordHeader::for_record(record, &payload)).map_err(|_| {
        RecordEncodingRejection {
            disposition: PublicationDisposition::HeaderEncodingRejected,
            payload_bytes: Some(payload.len()),
        }
    })?;
    if header.len() > HEADER_LIMIT {
        return Err(RecordEncodingRejection {
            disposition: PublicationDisposition::HeaderLimit,
            payload_bytes: Some(payload.len()),
        });
    }
    let mut framed = Vec::with_capacity(12 + header.len() + payload.len());
    framed.extend_from_slice(RECORD_MAGIC);
    framed.extend_from_slice(&(header.len() as u32).to_be_bytes());
    framed.extend(header);
    framed.extend(payload);
    Ok(framed)
}

#[cfg(test)]
fn encode_record(record: &Record) -> Option<Vec<u8>> {
    let mut fixture = record.clone();
    fixture.data.evidence = fixture.evidence.reference()?.clone();
    encode_record_checked(&fixture).ok()
}

fn read_header(file: &mut fs::File) -> Option<RecordHeader> {
    let mut prefix = [0; 12];
    file.read_exact(&mut prefix).ok()?;
    if &prefix[..8] != RECORD_MAGIC {
        return None;
    }
    let len = u32::from_be_bytes(prefix[8..].try_into().ok()?) as usize;
    if len > HEADER_LIMIT {
        return None;
    }
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes).ok()?;
    let header: RecordHeader = serde_json::from_slice(&bytes).ok()?;
    if header.endpoint.len() > 4096
        || header.payload_len > RECORD_LIMIT as u64
        || file.metadata().ok()?.len() != 12 + len as u64 + header.payload_len
        || !header.source.is_absolute()
    {
        return None;
    }
    Some(header)
}

fn read_record(
    file: &mut fs::File,
    header: &RecordHeader,
    producer_dir: &Path,
    budget: &mut shared_evidence::ReadBudget,
) -> Result<Record, CacheOfferOmission> {
    budget.charge(header.payload_len)?;
    let mut payload = vec![
        0;
        usize::try_from(header.payload_len)
            .map_err(|_| CacheOfferOmission::InvalidRecord)?
    ];
    let mut remaining = payload.as_mut_slice();
    while !remaining.is_empty() {
        crate::host_work::checkpoint().map_err(|_| CacheOfferOmission::InvalidRecord)?;
        let count = remaining.len().min(64 * 1024);
        file.read_exact(&mut remaining[..count])
            .map_err(|_| CacheOfferOmission::InvalidRecord)?;
        remaining = &mut remaining[count..];
    }
    if sha(&payload) != header.payload_sha256 {
        return Err(CacheOfferOmission::InvalidRecord);
    }
    shared_evidence::decode_record(&payload, header, producer_dir, budget)
}

#[cfg(test)]
fn read_record_path(path: &Path) -> Option<Record> {
    let mut file = fs::File::open(path).ok()?;
    let header = read_header(&mut file).or_else(|| {
        eprintln!("candidate fixture header refused: {}", path.display());
        None
    })?;
    read_record(
        &mut file,
        &header,
        path.parent()?.parent()?,
        &mut shared_evidence::ReadBudget::default(),
    )
    .inspect_err(|error| {
        eprintln!(
            "candidate fixture record body or shared proof refused: {} {error:?}",
            path.display()
        );
    })
    .ok()
}

/// Conservative discovery filter for ordinary .hs/.lhs source owners. GHC
/// remains responsible for definitive current import selection.
fn current_home_path(module: &str, include: &[PathBuf]) -> Result<Option<PathBuf>, ()> {
    if module.split('.').any(|part| {
        part.is_empty()
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'\'')
    }) {
        return Err(());
    }
    let relative = module.replace('.', "/");
    for root in include {
        for extension in ["hs", "lhs"] {
            let candidate = root.join(format!("{relative}.{extension}"));
            match fs::metadata(&candidate) {
                Ok(metadata) if metadata.is_file() => {
                    return absolute(&candidate).map(Some).ok_or(());
                }
                Ok(_) => return Err(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(()),
            }
        }
    }
    Ok(None)
}

fn current_source_matches(module: &str, source: &Path, include: &[PathBuf]) -> bool {
    include.is_empty()
        || matches!(current_home_path(module, include), Ok(Some(path)) if path == source)
}

/// Partition advice by the root that actually selected this ordinary source,
/// not by the entire invocation's include vector. Unsupported or ambiguous
/// conventions remain a miss; the original record and version stay intact.
fn selected_record_root(record: &CandidateRecipe) -> Option<PathBuf> {
    let relative = record.module.replace('.', "/");
    for root in &record.include {
        let mut selected = Vec::new();
        for extension in ["hs", "lhs"] {
            let candidate = root.join(format!("{relative}.{extension}"));
            match fs::metadata(&candidate) {
                Ok(metadata) if metadata.is_file() => selected.push(absolute(&candidate)?),
                Ok(_) => return None,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        match selected.as_slice() {
            [] => {}
            [source] if source == &record.source => return absolute(root),
            _ => return None,
        }
    }
    None
}

fn root_shard(producer_dir: &Path, root: &Path) -> PathBuf {
    producer_dir.join(sha(root.as_os_str().as_encoded_bytes()))
}

/// Request-local candidate records. Construction consumes the exact decoded
/// inventory; durable writes remain deferred until the front door admits targets.
pub(crate) struct PreparedPublication<'a> {
    endpoint_identity: &'a [u8],
    include: &'a [PathBuf],
    cohort: shared_evidence::PublicationCohort<'a>,
    pub(super) inventory: Arc<tidepool_repr::execution_schema::InventoryOperation>,
}

pub(crate) fn prepare_publication<'a>(
    endpoint_identity: &'a [u8],
    include: &'a [PathBuf],
    evidence: &'a DependencyEvidence,
    products: crate::certified_products::ParsedModuleProducts,
    target_source: &str,
    version_origin: CandidateVersionOrigin,
    certified: CurrentProducts<'_>,
) -> Result<
    (Vec<RawModuleProduct>, PreparedPublication<'a>),
    crate::certified_products::CertificationError,
> {
    let start = std::time::Instant::now();
    let bytes = products.aggregate_bytes_len();
    let owners = products.products().len();
    let inventory = Arc::clone(products.operation());
    let mut diagnostics = PublicationDiagnostics::new();
    let mut cohort = shared_evidence::PublicationCohort::new(evidence);
    let products = eligible_records_with_report(
        endpoint_identity,
        include,
        &mut cohort,
        products,
        target_source,
        &version_origin,
        certified,
        &mut |product, bytes, disposition| diagnostics.report(product, bytes, None, disposition),
    )?;
    crate::timing::record_stage_with_owners(
        crate::timing::NO_NODE,
        crate::timing::NO_ROUND,
        "products.publication_prepare",
        start.elapsed(),
        bytes as u64,
        owners,
    );
    Ok((
        products,
        PreparedPublication {
            endpoint_identity,
            include,
            cohort,
            inventory,
        },
    ))
}

fn eligible_records_with_report(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    cohort: &mut shared_evidence::PublicationCohort<'_>,
    parsed: crate::certified_products::ParsedModuleProducts,
    target_source: &str,
    version_origin: &CandidateVersionOrigin,
    certified: CurrentProducts<'_>,
    report: &mut impl FnMut(&RawModuleProduct, Option<usize>, PublicationDisposition),
) -> Result<Vec<RawModuleProduct>, crate::certified_products::CertificationError> {
    let (inventory, products, package_imports) = parsed.into_publication_parts()?;
    inventory.reserve::<RawModuleProduct>(products.len())?;
    macro_rules! reject_all {
        ($disposition:expr) => {{
            for product in products.iter().take(CANDIDATE_LIMIT) {
                report(product, None, $disposition);
            }
            return Ok(products
                .into_iter()
                .map(|product| product.into_product(&inventory))
                .collect::<Result<Vec<_>, _>>()?);
        }};
    }
    let Some(include) = context_paths(include) else {
        reject_all!(PublicationDisposition::IncludeUnavailable);
    };
    if endpoint_identity.is_empty()
        || endpoint_identity.len() > 4096
        || !cohort.evidence().valid(target_source)
        || !cohort.evidence().selection_complete
    {
        reject_all!(PublicationDisposition::InvocationProofRejected);
    }
    if products
        .iter()
        .any(|product| product.framing().len() > inventory.limits().max_module_bytes)
    {
        reject_all!(PublicationDisposition::ProductSplitRejected);
    }
    let Some(mut package_imports) = package_imports else {
        reject_all!(PublicationDisposition::PackageBundleRejected);
    };
    let Some(()) = cohort.capture() else {
        reject_all!(PublicationDisposition::InvocationProofRejected);
    };
    let mut output = Vec::with_capacity(products.len());
    for framed in products {
        let (product, module_bytes) = framed.into_parts(&inventory)?;
        output.push(product);
        let product = output.last().expect("just inserted product");
        let evidence = cohort.evidence();
        let original_bytes = Some(module_bytes.len());
        if generation_dependent(product) {
            report(
                product,
                original_bytes,
                PublicationDisposition::GenerationDependent,
            );
            continue;
        }
        let Some(package_imports_bytes) =
            package_imports.remove(&(product.unit.clone(), product.module.clone()))
        else {
            report(
                product,
                original_bytes,
                PublicationDisposition::PackageWitnessMissing,
            );
            continue;
        };
        let iface_sha: [u8; 32] = Sha256::digest(&product.interface).into();
        if crate::recovery_artifacts::validate_package_imports(
            &package_imports_bytes,
            &product.unit,
            &product.module,
            &iface_sha,
            Path::new("module-package-imports.cbor"),
        )
        .is_err()
        {
            report(
                product,
                original_bytes,
                PublicationDisposition::PackageWitnessRejected,
            );
            continue;
        }
        if product.unit.is_empty() || product.module.is_empty() || product.interface.is_empty() {
            report(
                product,
                original_bytes,
                PublicationDisposition::ProductOwnerRejected,
            );
            continue;
        }
        let selected = match CandidateSource::resolve(evidence, &product.unit, &product.module) {
            Ok(source) => source,
            Err(reason) => {
                report(product, original_bytes, reason);
                continue;
            }
        };
        if !cohort.issue_record(
            CandidateRecipe {
                endpoint: endpoint_identity.to_vec(),
                include: include.clone(),
                unit: product.unit.clone(),
                module: product.module.clone(),
                source: selected.path,
                source_sha256: selected.sha256.to_owned(),
                target_source: target_source.to_owned(),
                version_origin: version_origin.clone(),
            },
            product,
            &module_bytes,
            &package_imports_bytes,
            certified,
        ) {
            report(
                product,
                original_bytes,
                PublicationDisposition::ProductOwnerRejected,
            );
            continue;
        }
        report(product, original_bytes, PublicationDisposition::Eligible);
    }
    Ok(output)
}

/// Persist each eligible ordinary source module in its own bounded record.
pub(crate) fn publish_prepared(prepared: PreparedPublication<'_>) -> std::io::Result<()> {
    crate::host_work::checkpoint()?;
    let start = std::time::Instant::now();
    let owners = prepared.cohort.records().len();
    let mut encoded_bytes = 0u64;
    let mut diagnostics = PublicationDiagnostics::new();
    let producer_dir = record_dir(prepared.endpoint_identity);
    // A reference becomes visible only after its complete immutable proof.
    if prepared.cohort.publish_if_records(&producer_dir).is_none() {
        return crate::host_work::checkpoint();
    }
    let mut validation = PackageInterfaceValidation::default();
    for prepared_record in prepared.cohort.into_records() {
        #[cfg(test)]
        publication_observer::observe(publication_observer::Stage::BeforeOwner);
        crate::host_work::checkpoint()?;
        let recipe = &prepared_record.recipe;
        let mut report = |encoded_payload_bytes, disposition| {
            diagnostics.report_owner(
                &recipe.unit,
                &recipe.module,
                prepared_record.group_rows,
                Some(prepared_record.original.product_bytes().len()),
                encoded_payload_bytes,
                disposition,
            );
        };
        let Some(root) = selected_record_root(recipe) else {
            report(None, PublicationDisposition::SourceRootUnavailable);
            continue;
        };
        let dir = root_shard(&producer_dir, &root);
        if fs::create_dir_all(&dir).is_err() {
            report(None, PublicationDisposition::DirectoryUnavailable);
            continue;
        }
        #[cfg(test)]
        publication_observer::observe(publication_observer::Stage::BeforeDependencies);
        crate::host_work::checkpoint()?;
        let record = match prepared_record.materialize(&producer_dir, &mut validation) {
            Ok(record) => record,
            Err(
                RecoveryArtifactError::Io(error) | RecoveryArtifactError::Unreadable { error, .. },
            ) if error.kind() == std::io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                tracing::debug!(target: "tidepool_toolchain::module_candidates",
                    unit = recipe.unit.as_str(), module = recipe.module.as_str(), ?error,
                    "optional candidate delivery unavailable");
                report(None, PublicationDisposition::WriteRejected);
                continue;
            }
        };
        #[cfg(test)]
        publication_observer::observe(publication_observer::Stage::BeforeRecord);
        crate::host_work::checkpoint()?;
        let bytes = match encode_record_checked(&record) {
            Ok(bytes) => bytes,
            Err(rejection) => {
                report(rejection.payload_bytes, rejection.disposition);
                continue;
            }
        };
        crate::host_work::checkpoint()?;
        encoded_bytes += bytes.len() as u64;
        let header_bytes = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let payload_bytes = bytes.len() - 12 - header_bytes;
        let mut key_material = Vec::new();
        key_material.extend_from_slice(&record.endpoint);
        key_material.extend_from_slice(record.unit.as_bytes());
        key_material.push(0);
        key_material.extend_from_slice(record.module.as_bytes());
        key_material.push(0);
        key_material.extend_from_slice(record.source.as_os_str().as_encoded_bytes());
        // Lookup retains ordered include recipes and prefers an exact recipe
        // for disjoint offers. Another recipe must not replace its dependency
        // products while leaving the original importers in the store.
        key_material.push(0);
        key_material.extend_from_slice(&(record.include.len() as u64).to_be_bytes());
        for root in &record.include {
            let bytes = root.as_os_str().as_encoded_bytes();
            key_material.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
            key_material.extend_from_slice(bytes);
        }
        let key = sha(&key_material);
        let disposition =
            if tidepool_atomic_write::write_best_effort(&dir.join(format!("{key}.cbor")), &bytes)
                .is_ok()
            {
                PublicationDisposition::Published
            } else {
                PublicationDisposition::WriteRejected
            };
        report(Some(payload_bytes), disposition);
        crate::host_work::checkpoint()?;
    }
    #[cfg(test)]
    publication_observer::observe(publication_observer::Stage::Completed);
    crate::host_work::checkpoint()?;
    crate::timing::record_stage_with_owners(
        crate::timing::NO_NODE,
        crate::timing::NO_ROUND,
        "products.publication_encode_write",
        start.elapsed(),
        encoded_bytes,
        owners,
    );
    Ok(())
}

pub(crate) fn exact_module_version_for_product(
    producer: &[u8],
    semantic: &[u8; 32],
    unit: &str,
    module: &str,
    source_sha256: &[u8; 32],
    interface: &[u8],
    products: &[u8],
    packages: &[u8],
) -> ModuleVersion {
    let producer =
        crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(producer)
            .sha256();
    let mut digest = Sha256::new();
    for field in [
        b"tidepool-exact-source-home-v2".as_slice(),
        producer.as_slice(),
        semantic.as_slice(),
        unit.as_bytes(),
        module.as_bytes(),
        source_sha256.as_slice(),
        interface,
        products,
        packages,
    ] {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    ModuleVersion(digest.finalize().into())
}

fn parse_sha(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut result = [0; 32];
    for (slot, pair) in result.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *slot = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(result)
}

#[cfg(test)]
pub(crate) fn test_candidate_graph_path(producer: &[u8], digest: [u8; 32]) -> PathBuf {
    record_dir(producer).join(crate::recovery_artifacts::execution_source_path(&digest))
}

#[cfg(test)]
pub(crate) fn test_candidate_fragment_paths(
    producer: &[u8],
    include: &[PathBuf],
    owner: &CachedHomeOwner,
) -> Vec<[PathBuf; 2]> {
    let records = ordinary_records(producer, include, false).unwrap();
    let matching = records
        .iter()
        .filter(|record| record.verified().certification().owner() == owner)
        .collect::<Vec<_>>();
    let [record] = matching.as_slice() else {
        panic!("exactly one current candidate")
    };
    record
        .data
        .original
        .fragment_paths()
        .zip(record.data.original.witness_paths())
        .map(|(body, witness)| [record.root.join(body), record.root.join(witness)])
        .collect()
}

/// The include paths must already be canonicalized by `context_paths`.
pub(crate) fn module_version_for_product(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    source_sha256: &str,
    interface: &[u8],
    products: &[u8],
    package_imports: &[u8],
) -> ModuleVersion {
    let mut h = Sha256::new();
    h.update(b"tidepool-module-candidate-v6\0");
    h.update(endpoint_identity);
    for path in include {
        h.update(path.as_os_str().as_encoded_bytes());
        h.update([0]);
    }
    h.update(source_sha256);
    h.update(interface);
    h.update(products);
    h.update(package_imports);
    ModuleVersion(h.finalize().into())
}

fn ordinary_records(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    exact_context: bool,
) -> Option<Vec<Record>> {
    ordinary_records_with_limits(
        endpoint_identity,
        include,
        exact_context,
        CacheOfferLimits::default(),
    )
    .map(|offer| offer.records)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum CacheOfferOmission {
    OwnerLimit,
    ReadBudget,
    InvalidRecord,
    OperationBudget,
    RequiredInterfaceUnavailable,
}

#[derive(Clone, Copy)]
struct CacheOfferLimits {
    owners: usize,
    payload_bytes: u64,
}

impl Default for CacheOfferLimits {
    fn default() -> Self {
        Self {
            owners: CANDIDATE_LIMIT,
            payload_bytes: PAYLOAD_LIMIT as u64,
        }
    }
}

struct CacheOffer {
    records: Vec<Record>,
    diagnostics: CacheOfferDiagnostics,
}

#[derive(Default)]
struct CacheOfferDiagnostics {
    omissions: BTreeMap<CacheOfferOmission, usize>,
    sampled: usize,
}

impl CacheOfferDiagnostics {
    fn omit(&mut self, unit: &str, module: &str, reason: CacheOfferOmission) {
        *self.omissions.entry(reason).or_default() += 1;
        if self.sampled < CANDIDATE_LIMIT {
            self.sampled += 1;
            tracing::debug!(target: "tidepool_toolchain::module_candidates",
                phase = "candidate_offer_omission", unit, module, ?reason,
                "ordinary cache owner omitted from optional candidate offer");
        }
    }

    fn total(&self) -> usize {
        self.omissions.values().sum()
    }

    fn count(&self, reason: CacheOfferOmission) -> usize {
        self.omissions.get(&reason).copied().unwrap_or_default()
    }
}

impl CacheOffer {
    fn omit(&mut self, owner: &(String, String), reason: CacheOfferOmission) {
        self.diagnostics.omit(&owner.0, &owner.1, reason);
    }
}

fn operation_budget_error(error: &crate::certified_products::CertificationError) -> bool {
    use crate::certified_products::CertificationError;
    match error {
        CertificationError::Product(cause) => operation_parse_budget_error(cause),
        CertificationError::SizeLimit { .. }
        | CertificationError::EvidenceRead {
            failure: crate::certified_products::EvidenceReadFailure::SizeLimit { .. },
            ..
        }
        | CertificationError::CapturedModulePayload(
            crate::recovery_artifacts::RecoveryArtifactError::InventoryAccounting(_),
        ) => true,
        _ => false,
    }
}

fn operation_parse_budget_error(error: &tidepool_repr::execution_schema::ParseError) -> bool {
    matches!(
        error,
        tidepool_repr::execution_schema::ParseError::LimitExceeded(_)
            | tidepool_repr::execution_schema::ParseError::InventoryByteLimit { .. }
            | tidepool_repr::execution_schema::ParseError::ByteLimit { .. }
            | tidepool_repr::execution_schema::ParseError::ModuleByteLimit { .. }
    )
}

fn recovery_operation_budget_error(
    error: &crate::recovery_artifacts::RecoveryArtifactError,
) -> bool {
    matches!(
        error,
        crate::recovery_artifacts::RecoveryArtifactError::InventoryAccounting(_)
    )
}

fn ordinary_records_with_limits(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    exact_context: bool,
    limits: CacheOfferLimits,
) -> Option<CacheOffer> {
    let include = context_paths(include)?;
    let producer_dir = record_dir(endpoint_identity);
    let started = std::time::Instant::now();
    let roots = include.iter().cloned().collect::<BTreeSet<_>>();
    let mut headers_read = 0_u64;
    let mut header_bytes = 0_u64;
    let mut offer = CacheOffer {
        records: Vec::new(),
        diagnostics: CacheOfferDiagnostics::default(),
    };
    let mut selected: BTreeMap<(String, String), (RecordHeader, fs::File, PathBuf)> =
        BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    for root in &roots {
        crate::host_work::checkpoint().ok()?;
        match fs::read_dir(root_shard(&producer_dir, root)) {
            Ok(entries) => {
                for entry in entries {
                    crate::host_work::checkpoint().ok()?;
                    let path = entry.ok()?.path();
                    if !path.extension().is_some_and(|x| x == "cbor") {
                        continue;
                    }
                    let Ok(mut file) = fs::File::open(&path) else {
                        continue;
                    };
                    let Some(header) = read_header(&mut file) else {
                        continue;
                    };
                    headers_read += 1;
                    let owner = (header.unit.clone(), header.module.clone());
                    let position = match file.stream_position() {
                        Ok(position) => position,
                        Err(_) => {
                            offer.omit(&owner, CacheOfferOmission::InvalidRecord);
                            continue;
                        }
                    };
                    header_bytes += position;
                    if header.endpoint != endpoint_identity
                        || (!exact_context && header.include != include)
                        || (exact_context
                            && !current_source_matches(&header.module, &header.source, &include))
                    {
                        continue;
                    }
                    let key = (header.unit.clone(), header.module.clone());
                    if ambiguous.contains(&key) {
                        continue;
                    }
                    if let Some((previous, _, previous_path)) = selected.get(&key) {
                        if previous.source != header.source {
                            selected.remove(&key);
                            ambiguous.insert(key);
                            continue;
                        }
                        // Directory order is not a preference. Preserve exact
                        // recipe preference and the former sorted-path tie break.
                        let previous_matches = previous.include == include;
                        let current_matches = header.include == include;
                        if (previous_matches && !current_matches)
                            || (previous_matches == current_matches && previous_path <= &path)
                        {
                            continue;
                        }
                    }
                    selected.insert(key, (header, file, path));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    let mut record_bytes = 0_u64;
    let mut budget = shared_evidence::ReadBudget::new(limits.payload_bytes);
    for (owner, (header, mut file, _)) in selected {
        crate::host_work::checkpoint().ok()?;
        if offer.records.len() >= limits.owners {
            offer.omit(&owner, CacheOfferOmission::OwnerLimit);
            continue;
        }
        // The header was authenticated against the file length by read_header;
        // recheck before allocating the payload in case the file changed.
        let metadata_len = match file.metadata() {
            Ok(metadata) => metadata.len(),
            Err(_) => {
                offer.omit(&owner, CacheOfferOmission::InvalidRecord);
                continue;
            }
        };
        let payload_position = match file.stream_position() {
            Ok(position) => position,
            Err(_) => {
                offer.omit(&owner, CacheOfferOmission::InvalidRecord);
                continue;
            }
        };
        if metadata_len != payload_position + header.payload_len {
            offer.omit(&owner, CacheOfferOmission::InvalidRecord);
            continue;
        }
        match read_record(&mut file, &header, &producer_dir, &mut budget) {
            Ok(record) => {
                record_bytes += header.payload_len;
                offer.records.push(record);
            }
            Err(reason) => offer.omit(&owner, reason),
        }
    }
    tracing::info!(target: "tidepool_toolchain::module_candidates",
        phase = "candidate_record_read_decode", elapsed_ms = started.elapsed().as_millis() as u64,
        active_roots = roots.len(), headers_read, header_bytes, record_bytes,
        charged_bytes = budget.bytes, limit = limits.payload_bytes,
        evidence_bytes = budget.evidence_bytes, unique_evidence = budget.evidence_count(),
        decoded_records = offer.records.len(), owner_limit_omitted = offer.diagnostics.count(CacheOfferOmission::OwnerLimit),
        read_budget_omitted = offer.diagnostics.count(CacheOfferOmission::ReadBudget),
        invalid_record_omitted = offer.diagnostics.count(CacheOfferOmission::InvalidRecord));
    Some(offer)
}

/// Only the exact compiler namespace and lexical context constrain new source
/// suggestions. A retained native body can be absent from both. Use this same
/// rule when a worker returns a candidate in a completed receipt.
pub(crate) fn protected_candidate_owners(
    context: &crate::declaration_join::ExactDeclarationContext,
    selected: &crate::artifact_inventory::CompilerArtifactMetadata,
) -> BTreeSet<(String, String)> {
    let mut protected = BTreeSet::new();
    let mut add = |owner: &crate::declaration_join::ExactModuleIdentity| {
        protected.insert((owner.unit.clone(), owner.module.clone()));
    };
    for (owner, entry) in &selected.entries {
        add(owner);
        entry.requirements.iter().for_each(&mut add);
    }
    for node in context.lexical_graph() {
        add(&node.owner);
        node.imports.iter().for_each(&mut add);
    }
    protected
}

/// Exact owners and planned generated modules are issued by the owning compile
/// request after its context and checked values have been admitted.
#[derive(Debug)]
pub(crate) struct ExactCandidateContext {
    protected: BTreeSet<(String, String)>,
    reserved: BTreeSet<String>,
    originals: Vec<crate::recovery_artifacts::CertifiedRecoveryProduct>,
    interface_seals: BTreeMap<(String, String), [u8; 32]>,
}

impl ExactCandidateContext {
    pub(crate) fn capture(
        context: &crate::declaration_join::ExactDeclarationContext,
        reserved: BTreeSet<String>,
    ) -> Result<Self, crate::CompileError> {
        let selected = context.compiler_metadata_snapshot()?;
        let protected = protected_candidate_owners(context, &selected);
        let mut originals = Vec::new();
        let mut interface_seals = BTreeMap::new();
        for (owner, entry) in &selected.entries {
            interface_seals.insert(
                (owner.unit.clone(), owner.module.clone()),
                entry.descriptor.interface_sha256,
            );
            if let crate::artifact_inventory::ArtifactPayload::Original(product) = &entry.payload {
                originals.push(product.clone());
            }
        }
        Ok(Self {
            protected,
            reserved,
            originals,
            interface_seals,
        })
    }

    #[cfg(test)]
    pub(crate) fn new(protected: BTreeSet<(String, String)>, reserved: BTreeSet<String>) -> Self {
        Self {
            protected,
            reserved,
            originals: Vec::new(),
            interface_seals: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_originals(
        mut self,
        originals: Vec<crate::recovery_artifacts::CertifiedRecoveryProduct>,
    ) -> Self {
        self.originals = originals;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_interface_seals(
        mut self,
        seals: BTreeMap<(String, String), [u8; 32]>,
    ) -> Self {
        self.interface_seals = seals;
        self
    }
}

/// Configuration enters here from the owning compile front door, never from
/// product comparators or the worker's source-resolution checks.
pub(crate) fn select_configured(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
) -> Result<Option<CandidateSet>, crate::CompileError> {
    select(endpoint_identity, include, scratch, None)
}

pub(crate) fn select(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
    context: Option<&ExactCandidateContext>,
) -> Result<Option<CandidateSet>, crate::CompileError> {
    crate::host_work::checkpoint()?;
    let records =
        ordinary_records(endpoint_identity, include, context.is_some()).unwrap_or_default();
    let selected = prepare_records(
        endpoint_identity,
        include,
        scratch,
        records,
        context,
        CandidateInputTransport::OwnedArena,
    )
    .map(CandidatePreparation::finish)
    .transpose()?
    .flatten();
    crate::host_work::checkpoint()?;
    Ok(selected)
}

#[cfg(test)]
fn select_records(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
    records: Vec<Record>,
) -> Option<CandidateSet> {
    select_records_inner(endpoint_identity, include, scratch, records, None)
}

enum CandidateInputTransport {
    OwnedArena,
    #[cfg(test)]
    DurableFiles,
}

#[cfg(test)]
fn select_records_inner(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
    records: Vec<Record>,
    context: Option<&ExactCandidateContext>,
) -> Option<CandidateSet> {
    select_records_inner_with_transport(
        endpoint_identity,
        include,
        scratch,
        records,
        context,
        CandidateInputTransport::OwnedArena,
    )
}

#[cfg(test)]
fn select_records_inner_with_transport(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
    records: Vec<Record>,
    context: Option<&ExactCandidateContext>,
    transport: CandidateInputTransport,
) -> Option<CandidateSet> {
    prepare_records(
        endpoint_identity,
        include,
        scratch,
        records,
        context,
        transport,
    )
    .map(CandidatePreparation::finish)
    .transpose()
    .expect("candidate input preparation")
    .flatten()
}

/// Reserve once per distinct claim before recovery checks the file. An
/// unverified size cannot determine the size of another owner's proof.
#[derive(Default)]
struct GraphBudget {
    bytes: u64,
    claims: BTreeSet<([u8; 32], u64)>,
}

impl GraphBudget {
    fn reserve(
        &mut self,
        original: &RecoveryArtifactRef,
        validation: &PackageInterfaceValidation,
    ) -> Result<(), CacheOfferOmission> {
        let Some(graph) = &original.execution_source else {
            return Ok(());
        };
        let claim = (graph.sha256, graph.bytes);
        if self.claims.contains(&claim) {
            return Ok(());
        }
        let bytes = self
            .bytes
            .checked_add(graph.bytes)
            .filter(|&total| total <= crate::execution_source::GRAPH_BYTES_LIMIT as u64)
            .ok_or(CacheOfferOmission::ReadBudget)?;
        validation.inventory.charge(graph.bytes as usize)?;
        self.claims.insert(claim);
        self.bytes = bytes;
        Ok(())
    }
}

impl From<crate::certified_products::CertificationError> for CacheOfferOmission {
    fn from(error: crate::certified_products::CertificationError) -> Self {
        if operation_budget_error(&error) {
            Self::OperationBudget
        } else {
            Self::InvalidRecord
        }
    }
}

impl From<tidepool_repr::execution_schema::ParseError> for CacheOfferOmission {
    fn from(error: tidepool_repr::execution_schema::ParseError) -> Self {
        if operation_parse_budget_error(&error) {
            Self::OperationBudget
        } else {
            Self::InvalidRecord
        }
    }
}

impl From<RecoveryArtifactError> for CacheOfferOmission {
    fn from(error: RecoveryArtifactError) -> Self {
        if recovery_operation_budget_error(&error) {
            Self::OperationBudget
        } else {
            Self::InvalidRecord
        }
    }
}

/// Restoring a receipt can register captured package bytes under a logical
/// import path. Those bytes prove the earlier compilation, which alone says
/// nothing about what an ordinary candidate would import today. Both scopes
/// charge the same request budget.
struct CandidateValidation {
    captured: PackageInterfaceValidation,
    current: PackageInterfaceValidation,
    graphs: GraphBudget,
    sources: shared_evidence::ValidationStage,
}

impl CandidateValidation {
    fn new() -> Self {
        let captured = PackageInterfaceValidation::default();
        let current = PackageInterfaceValidation::with_inventory(Arc::clone(&captured.inventory));
        Self {
            captured,
            current,
            graphs: GraphBudget::default(),
            sources: shared_evidence::ValidationStage::acquisition(),
        }
    }
}

/// The same exact authored source must back publication and every reoffer.
/// Join the selected module to its witness before normalizing the path. The
/// generated target is a distinct input, even if a path has the same spelling.
struct CandidateSource<'a> {
    path: PathBuf,
    sha256: &'a str,
}

impl<'a> CandidateSource<'a> {
    fn resolve(
        evidence: &'a DependencyEvidence,
        unit: &str,
        module: &str,
    ) -> Result<Self, PublicationDisposition> {
        let mut candidates = evidence.modules.iter().filter(|row| {
            row.unit == unit
                && row.module == module
                && !row.boot
                && row.product.has_native_product()
        });
        let row = candidates
            .next()
            .filter(|_| candidates.next().is_none())
            .ok_or(PublicationDisposition::ModuleEvidenceRejected)?;
        if row.source == Path::new(crate::cache::GENERATED_SOURCE) {
            return Err(PublicationDisposition::GeneratedRequestTarget);
        }
        let path = absolute(&row.source).ok_or(PublicationDisposition::SourceUnavailable)?;
        let source = evidence
            .sources
            .iter()
            .find(|source| source.path == row.source)
            .ok_or(PublicationDisposition::SourceEvidenceRejected)?;
        Ok(Self {
            path,
            sha256: &source.sha256,
        })
    }
}

impl Record {
    fn validate_source(
        &self,
        validation: &mut CandidateValidation,
    ) -> Result<(), CacheOfferOmission> {
        if self.source.is_relative() || !self.evidence.selection_complete {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        let selected = CandidateSource::resolve(&self.evidence, &self.unit, &self.module)
            .map_err(|_| CacheOfferOmission::InvalidRecord)?;
        if selected.path != self.source || selected.sha256 != self.source_sha256 {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        let source = crate::certified_products::read_bounded_with_operation(
            &self.source,
            RECORD_LIMIT as u64,
            &validation.current.inventory,
        )?;
        if sha(&source) != self.source_sha256
            || validation
                .sources
                .validate(&self.evidence, &self.target_source)
                .is_err()
        {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        Ok(())
    }

    fn admit(
        self,
        requirements: &tidepool_repr::execution_schema::ProgramRequirements,
        validation: &mut CandidateValidation,
    ) -> Result<ValidatedCandidate, CacheOfferOmission> {
        validation
            .graphs
            .reserve(&self.data.original, &validation.captured)?;
        // Different captures may refer to different revisions of the same
        // package path. A stale offer must not veto its current neighbor.
        let verified = validation
            .captured
            .with_isolated_package_observations(|captured| {
                crate::recovery_artifacts::verify_materialized_ref_with_validation(
                    &self.root,
                    &self.data.original,
                    captured,
                )
            })?;
        let canonical = verified.module_interface().clone();
        if canonical.core_bytes().is_none() {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        // Recovery authenticates captured package custody. An ordinary offer
        // must additionally observe the package interfaces *currently* on disk.
        let packages = crate::recovery_artifacts::validate_package_import_evidence_with_validation(
            canonical.package_imports_bytes(),
            &self.unit,
            &self.module,
            &canonical.interface_sha256(),
            Path::new("module-package-imports.cbor"),
            &mut validation.current,
        )?;
        verified
            .certification()
            .check_candidate_packages(&packages)?;
        if !self.matches(
            verified.certification().owner(),
            &canonical,
            verified.product_bytes(),
            verified.execution_source(),
        ) {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        let execution_source = verified.execution_source().cloned();
        let product =
            VerifiedCandidateProduct::admit(verified, requirements, &mut validation.current)?;
        if generation_dependent(&product) {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        Ok(ValidatedCandidate {
            recipe: self.data.recipe,
            evidence: self.evidence,
            product,
            canonical,
            execution_source,
            packages,
        })
    }
}

fn prepare_records(
    endpoint_identity: &[u8],
    include: &[PathBuf],
    scratch: &Path,
    records: Vec<Record>,
    context: Option<&ExactCandidateContext>,
    transport: CandidateInputTransport,
) -> Option<CandidatePreparation> {
    let include = context_paths(include)?;
    let requirements = crate::prepared_artifact::production_requirements().ok()?;
    let mut validation = CandidateValidation::new();
    let mut validated = BTreeMap::new();
    let mut validation_elapsed = std::time::Duration::ZERO;
    let mut decode_elapsed = std::time::Duration::ZERO;
    let mut decoded_bytes = 0_u64;
    fs::create_dir_all(scratch).ok()?;
    let scratch = absolute(scratch)?;
    let mut selection_omissions = CacheOfferDiagnostics::default();
    for record in records {
        crate::host_work::checkpoint().ok()?;
        let key = (record.unit.clone(), record.module.clone());
        if record.endpoint != endpoint_identity
            || (context.is_none() && record.include != include)
            || context.is_some_and(|context| {
                context.reserved.contains(&record.module) || context.protected.contains(&key)
            })
        {
            continue;
        }
        let validation_started = std::time::Instant::now();
        let valid = record.validate_source(&mut validation);
        validation_elapsed += validation_started.elapsed();
        if let Err(reason) = valid {
            selection_omissions.omit(&key.0, &key.1, reason);
            continue;
        }
        let decode_started = std::time::Instant::now();
        let candidate = record.admit(&requirements, &mut validation);
        decode_elapsed += decode_started.elapsed();
        let candidate = match candidate {
            Ok(candidate) => candidate,
            Err(reason) => {
                selection_omissions.omit(&key.0, &key.1, reason);
                continue;
            }
        };
        decoded_bytes += candidate.product.bytes().len() as u64;
        if validated.insert(key, candidate).is_some() {
            return None;
        }
    }
    tracing::info!(target: "tidepool_toolchain::module_candidates",
        phase = "candidate_record_validation", validation_ms = validation_elapsed.as_millis() as u64,
        original_admission_ms = decode_elapsed.as_millis() as u64, decoded_product_bytes = decoded_bytes,
        validated = validated.len());
    retain_closed_candidates(&mut validated, context, &include, &mut selection_omissions);
    tracing::info!(target: "tidepool_toolchain::module_candidates",
        phase = "candidate_offer_omissions",
        required_interface_unavailable = selection_omissions.omissions.get(&CacheOfferOmission::RequiredInterfaceUnavailable).copied().unwrap_or_default(),
        operation_budget = selection_omissions.omissions.get(&CacheOfferOmission::OperationBudget).copied().unwrap_or_default(),
        invalid_record = selection_omissions.omissions.get(&CacheOfferOmission::InvalidRecord).copied().unwrap_or_default(),
        total = selection_omissions.total(),
        "ordinary optional cache offer omissions");
    tracing::debug!(target: "tidepool_toolchain::module_candidates", phase = "candidate_inventory", owners = validated.len());
    let inventory = inventory::PreparedInventory::new(validated.into_iter(), |(_, candidate)| {
        Some(candidate.product.groups.as_slice())
    })
    .ok()?;
    let contextual_native_availability = Vec::new();
    let mut by_owner = BTreeMap::new();
    let manifest = inventory.try_finish(|(key, record)| {
        tracing::debug!(target: "tidepool_toolchain::module_candidates", phase = "candidate_manifest_row", unit = %key.0, module = %key.1);
        crate::host_work::checkpoint().ok()?;
        let Some((evidence_sha, module_evidence)) = inventory::manifest_source_evidence(
            record.evidence.json_sha256().map(|digest| hex(&digest)),
            || record.evidence.modules.iter().find(|module| {
                module.unit == record.unit
                    && module.module == record.module
                    && !module.boot
                    && absolute(&module.source).as_ref() == Some(&record.source)
            }),
        ) else {
            // These records already contributed tables, but the existing policy
            // omits their manifest row. Availability-only input is distinct.
            return Some(inventory::ManifestDisposition::Omit);
        };
        let imports = module_evidence
            .imports
            .iter()
            .map(|imported| {
                Value::Array(vec![
                    Value::Text(String::from(imported.qualifier.clone())),
                    Value::Text(imported.module.clone()),
                    Value::Bool(imported.boot),
                    Value::Text(
                        imported
                            .selected
                            .as_ref()
                            .map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
                    ),
                ])
            })
            .collect();
        let owner = record.product.owner().clone();
        let canonical = record.canonical;
        let reference = crate::recovery_artifacts::materialize_module_interface(
            &scratch, &canonical, &mut validation.captured,
            crate::recovery_artifacts::MaterializationMode::Scratch).ok()?;
        let iface_path = scratch.join(&reference.interface.interface_path);
        let package_imports_path = scratch.join(&reference.interface.package_imports_path);
        let core = reference.core.as_ref()?;
        let (certificate_path, certificate_sha256, core_path, core_sha256) =
            (scratch.join(&reference.certificate_path), reference.certificate_sha256,
             scratch.join(&core.path), core.sha256);
        let census_path = scratch.join(format!("candidate-{}.census", hex(&owner.module_version.0)));
        let product_path = scratch.join(format!("candidate-{}.tpmod", hex(&owner.module_version.0)));
        // The live compiler resolves these aliases from the owned input arena.
        // Only a standalone packet needs another physical copy of these bytes.
        #[cfg(test)]
        if matches!(transport, CandidateInputTransport::DurableFiles) {
            tidepool_atomic_write::write_best_effort(&census_path, record.product.census_bytes()).ok()?;
            tidepool_atomic_write::write_best_effort(&product_path, record.product.bytes()).ok()?;
        }
        let census_sha256 = Sha256::digest(record.product.census_bytes()).into();
        let bundle = CandidateBundle {
            owner: owner.clone(),
            product: record.product,
            source: record.recipe.source,
            source_sha256: record.recipe.source_sha256,
            iface_path: iface_path.clone(),
            iface_sha256: hex(&canonical.interface_sha256()),
            package_imports_path: package_imports_path.clone(),
            package_imports_sha256: hex(&canonical.package_imports_sha256()),
            package_imports_bytes: canonical.package_imports_bytes().to_vec(),
            evidence: record.evidence,
            target_source: record.recipe.target_source,
            original_module_interface: canonical.clone(),
            original_execution: record.execution_source.map(|graph| OriginalCandidateExecution { graph }),
            execution_admitted: false,
        };
        let std::collections::btree_map::Entry::Vacant(slot) = by_owner.entry(key) else {
            return None;
        };
        let selected = slot.insert(bundle);
        Some(inventory::ManifestDisposition::Emit(inventory::CandidateManifestMetadata {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            source: selected.source.clone(),
            source_sha256: selected.source_sha256.clone(),
            interface: iface_path,
            interface_sha256: selected.iface_sha256.clone(),
            module_version: hex(&owner.module_version.0),
            product_sha256: hex(&owner.product_sha256),
            evidence_sha256: evidence_sha,
            imports,
            packages: package_imports_path,
            packages_sha256: selected.package_imports_sha256.clone(),
            product: product_path,
            canonical_requirements: canonical.requirements().clone(),
            certificate: certificate_path,
            certificate_sha256,
            core: core_path,
            core_sha256,
            census: census_path,
            census_sha256,
        }))
    }).ok()?;
    let originals = context
        .into_iter()
        .flat_map(|context| context.originals.iter())
        .chain(contextual_native_availability.iter())
        .cloned()
        .collect::<Vec<_>>();
    retain_closed_execution_capabilities(&mut by_owner, &originals);
    let graph_paths = by_owner
        .values()
        .filter(|bundle| bundle.execution_admitted)
        .filter_map(|bundle| bundle.original_execution.as_ref())
        .map(|proof| (proof.graph.digest(), &proof.graph))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .map(|(digest, graph)| Some((digest, graph.capture_descriptor(&scratch).ok()?)))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let value = manifest.into_manifest(
        graph_paths
            .iter()
            .map(|(digest, path)| {
                Value::Array(vec![
                    Value::Text(hex(digest)),
                    Value::Text(path.to_string_lossy().into_owned()),
                ])
            })
            .collect(),
        by_owner
            .values()
            .filter_map(|bundle| {
                if !bundle.execution_admitted {
                    return None;
                }
                let proof = bundle.original_execution.as_ref()?;
                let owner = &bundle.owner;
                Some(Value::Array(vec![
                    Value::Text(owner.unit.clone()),
                    Value::Text(owner.module.clone()),
                    Value::Text(hex(&owner.module_version.0)),
                    Value::Text(hex(&owner.skinny_iface_sha256)),
                    Value::Text(hex(&owner.product_sha256)),
                    Value::Text(hex(&proof.graph.digest())),
                ]))
            })
            .collect(),
        &crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(
            endpoint_identity,
        )
        .hex(),
    );
    Some(CandidatePreparation {
        manifest: value,
        graph_paths,
        by_owner,
        contextual_native_availability,
        transport,
        producer: endpoint_identity.to_vec(),
    })
}

#[cfg(test)]
fn encode_candidate_manifest(value: &Value) -> Option<Vec<u8>> {
    let mut encoded = Vec::new();
    ciborium::ser::into_writer(value, &mut encoded).ok()?;
    if encoded.len() > MANIFEST_LIMIT {
        tracing::info!(target: "tidepool_toolchain::module_candidates", reason = ?CandidateExecutionUnavailable::ManifestBound,
            manifest_bytes = encoded.len(), limit = MANIFEST_LIMIT,
            "candidate offer omitted because its execution provenance exceeds the manifest bound");
        return None;
    }
    Some(encoded)
}

/// Close only compatible protected roots. Native dependencies retain full
/// original owners; canonical requirements may need private support interfaces.
fn candidate_owned_acquisition(
    rows: &[&inventory::CandidateManifestMetadata],
    graphs: &BTreeMap<[u8; 32], PathBuf>,
    bundles: &BTreeMap<(String, String), CandidateBundle>,
    producer: &[u8],
) -> Result<
    crate::declaration_context::original_inputs::OriginalInputAcquisition,
    crate::CompileError,
> {
    use crate::declaration_context::original_inputs::{
        encode_image, OriginalInputArenaTable, OriginalInputKind as Kind, OriginalInputPart,
    };
    use crate::owned_input_arena::OwnedInputPayload;
    let failure = |message: &str| crate::CompileError::ExtractFailed(message.into());
    let mut table = OriginalInputArenaTable::with_byte_limit(
        tidepool_repr::execution_schema::InventoryDecodeLimits::default().max_bytes as u64,
    );
    let mut images = Vec::new();
    let mut graph_payloads = BTreeMap::<[u8; 32], OwnedInputPayload>::new();
    let producer =
        crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(producer).hex();
    for row in rows {
        let key = (row.unit.clone(), row.module.clone());
        let bundle = bundles
            .get(&key)
            .ok_or_else(|| failure("candidate metadata lacks its selected owner"))?;
        let canonical = &bundle.original_module_interface;
        if canonical.core_bytes().is_none() {
            return Err(failure("selected candidate lacks Core bytes"));
        }
        let mut payloads = canonical.compiler_type_transport(u64::MAX)?;
        payloads.push((
            Kind::Census,
            OwnedInputPayload::from_bytes(Arc::clone(bundle.product.census_bytes()))?,
        ));
        payloads.push((
            Kind::Native,
            OwnedInputPayload::from_bytes(Arc::clone(&bundle.product.bytes))?,
        ));
        let mut parts = Vec::new();
        for (kind, payload) in payloads {
            let path = match kind {
                Kind::Census => &row.census,
                Kind::Interface => &row.interface,
                Kind::Packages => &row.packages,
                Kind::Native => &row.product,
                Kind::Certificate => &row.certificate,
                Kind::Core => &row.core,
                Kind::Graph => return Err(failure("canonical input unexpectedly carries a graph")),
            };
            parts.push(OriginalInputPart {
                kind,
                path: path.clone(),
                sha256: hex(payload.sha256()),
                bytes: payload.len(),
                transport: payload,
            });
        }
        if bundle.execution_admitted {
            if let Some(execution) = &bundle.original_execution {
                let digest = execution.graph.digest();
                let path = graphs
                    .get(&digest)
                    .ok_or_else(|| failure("selected candidate lacks its graph alias"))?;
                let payload = match graph_payloads.entry(digest) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.get().clone(),
                    std::collections::btree_map::Entry::Vacant(entry) => entry
                        .insert(OwnedInputPayload::from_bytes(
                            execution.graph.bytes_owned(),
                        )?)
                        .clone(),
                };
                parts.push(OriginalInputPart {
                    kind: Kind::Graph,
                    path: path.clone(),
                    sha256: hex(payload.sha256()),
                    bytes: payload.len(),
                    transport: payload,
                });
            }
        }
        images.push(encode_image(&producer, &key.0, &key.1, parts, None, &mut table)?.into_value());
    }
    table.acquisition(images)
}

/// Encoding data is separate from the retained executable candidate set.
#[cfg(test)]
struct CandidateManifestRow<'a> {
    unit: &'a str,
    module: &'a str,
    source: &'a Path,
    source_sha256: &'a str,
    interface: &'a Path,
    interface_sha256: &'a str,
    module_version: &'a str,
    product_sha256: &'a str,
    evidence_sha256: &'a str,
    imports: Vec<Value>,
    groups: Value,
    packages: &'a Path,
    packages_sha256: &'a str,
    product: &'a Path,
    canonical_requirements: &'a BTreeMap<(String, String), [u8; 32]>,
    certificate: &'a Path,
    certificate_sha256: &'a [u8; 32],
    core: &'a Path,
    core_sha256: &'a [u8; 32],
    census: &'a Path,
    census_sha256: &'a [u8; 32],
}

#[cfg(test)]
fn candidate_manifest_row(row: CandidateManifestRow<'_>) -> Value {
    let path = |path: &Path| Value::Text(path.to_string_lossy().into_owned());
    Value::Array(vec![
        Value::Text(row.unit.into()),
        Value::Text(row.module.into()),
        path(row.source),
        Value::Text(row.source_sha256.into()),
        path(row.interface),
        Value::Text(row.interface_sha256.into()),
        Value::Text(row.module_version.into()),
        Value::Text(row.product_sha256.into()),
        Value::Text(row.evidence_sha256.into()),
        Value::Array(row.imports),
        row.groups,
        path(row.packages),
        Value::Text(row.packages_sha256.into()),
        path(row.product),
        Value::Array(
            row.canonical_requirements
                .keys()
                .map(|(unit, module)| {
                    Value::Array(vec![Value::Text(unit.clone()), Value::Text(module.clone())])
                })
                .collect(),
        ),
        Value::Array(vec![
            Value::Text("module".into()),
            path(row.certificate),
            Value::Text(hex(row.certificate_sha256)),
            path(row.core),
            Value::Text(hex(row.core_sha256)),
        ]),
        Value::Array(vec![
            Value::Text("native-census".into()),
            path(row.census),
            Value::Text(hex(row.census_sha256)),
        ]),
    ])
}

#[cfg(test)]
fn candidate_manifest_value(
    symbols: Value,
    globals: Value,
    rows: Vec<Value>,
    graphs: Vec<Value>,
    owners: Vec<Value>,
    producer: &str,
) -> Value {
    Value::Array(vec![
        Value::Text("TPMCAN".into()),
        Value::Text("12".into()),
        symbols,
        globals,
        Value::Array(rows),
        Value::Array(vec![Value::Array(graphs), Value::Array(owners)]),
        Value::Text(producer.into()),
        Value::Array(vec![Value::Text("fresh-files".into())]),
    ])
}

#[derive(Clone, Copy, Debug)]
enum CandidateExecutionUnavailable {
    ManifestBound,
}

fn retain_closed_execution_capabilities(
    bundles: &mut BTreeMap<(String, String), CandidateBundle>,
    originals: &[crate::recovery_artifacts::CertifiedRecoveryProduct],
) {
    let inventory =
        dependencies::CandidateDependencyInventory::from_candidates(bundles.values(), originals);
    for bundle in bundles.values_mut() {
        let Some(proof) = bundle.original_execution.as_ref() else {
            continue;
        };
        let result = inventory.verify(&bundle.owner, &proof.graph);
        bundle.execution_admitted = result.is_ok();
        if let Err(reason) = result {
            tracing::debug!(target: "tidepool_toolchain::module_candidates",
                unit = bundle.owner.unit.as_str(), module = bundle.owner.module.as_str(),
                ?reason, "candidate retains native products without execution capability");
        }
    }
}

fn generation_dependent(product: &RawModuleProduct) -> bool {
    product.groups.iter().any(|group| {
        group
            .globals()
            .iter()
            .any(|global| global.required_generation.is_some())
    })
}

/// Authenticated direct package selections and closed compiler-provided
/// categories alone classify pathless imports. Missing home/Val evidence
/// cannot acquire package authority from its spelling.
pub(crate) fn package_edge_matches(
    edge: &crate::cache::ModuleImportEvidence,
    evidence: &crate::recovery_artifacts::ValidatedPackageImports,
) -> bool {
    use crate::cache::ImportQualifier;
    use crate::recovery_artifacts::CompilerProvidedImport;
    if edge.boot || edge.selected.is_some() {
        return false;
    }
    let primitive = edge.module == "GHC.Prim"
        && evidence
            .compiler_provided()
            .contains(&CompilerProvidedImport::Primitive);
    match &edge.qualifier {
        ImportQualifier::OtherUnit(unit) => {
            evidence
                .roots()
                .contains_key(&(unit.clone(), edge.module.clone()))
                || (unit == "ghc-prim" && primitive)
        }
        ImportQualifier::Unqualified => {
            evidence
                .roots()
                .keys()
                .filter(|(_, module)| module == &edge.module)
                .count()
                + usize::from(primitive)
                == 1
        }
        ImportQualifier::ThisUnit(_) => false,
    }
}

/// Candidate, canonical and execution requirements all refer to the same
/// surviving set. Removing a row for any reason can invalidate another
/// requirement, including a different kind of edge.
fn retain_closed_candidates(
    candidates: &mut BTreeMap<(String, String), ValidatedCandidate>,
    context: Option<&ExactCandidateContext>,
    include: &[PathBuf],
    omissions: &mut CacheOfferDiagnostics,
) {
    use dependencies::{CandidateDependencyInventory, DependencyKind};
    loop {
        let inventory = context.map(|context| {
            CandidateDependencyInventory::new(
                candidates
                    .values()
                    .map(|record| {
                        (
                            record.product.owner().clone(),
                            record.execution_source.clone(),
                            DependencyKind::Candidate,
                        )
                    })
                    .chain(context.originals.iter().map(|original| {
                        (
                            original.owner().clone(),
                            original.execution_source().cloned(),
                            DependencyKind::Original,
                        )
                    })),
            )
        });
        let rejected: Vec<_> = candidates
            .iter()
            .filter_map(|(key, record)| {
                for (owner, expected) in record.canonical.requirements() {
                    let available = context
                        .and_then(|ctx| ctx.interface_seals.get(owner))
                        .copied()
                        .or_else(|| candidates.get(owner)
                            .map(|entry| entry.canonical.interface_sha256()));
                    if available != Some(*expected) {
                        omissions.omit(&key.0, &key.1, CacheOfferOmission::RequiredInterfaceUnavailable);
                        tracing::debug!(target: "tidepool_toolchain::module_candidates",
                            unit = key.0.as_str(), module = key.1.as_str(), ?owner, ?expected, ?available,
                            "candidate required interface unavailable");
                        return Some(key.clone());
                    }
                }
                let (context, inventory) = context.zip(inventory.as_ref())?;
                let owner = record.product.owner();
                let packages = &record.packages;
                let originals = match &record.execution_source {
                    Some(graph) => match inventory.direct_originals(owner, graph) {
                        Ok(originals) => originals,
                        Err(reason) => {
                            tracing::debug!(target: "tidepool_toolchain::module_candidates",
                            unit = owner.unit.as_str(), module = owner.module.as_str(),
                            ?reason, "candidate dependency proof refused");
                            return Some(key.clone());
                        }
                    },
                    None => BTreeMap::new(),
                };
                // Generated modules are reserved even if an old recipe happens
                // to contain a matching product for the same spelling.
                if originals
                    .keys()
                    .any(|(_, module)| context.reserved.contains(module))
                {
                    return Some(key.clone());
                }
                let source_owner = record.evidence.modules.iter().find(|m| {
                    m.unit == record.unit
                        && m.module == record.module
                        && !m.boot
                        && absolute(&m.source).as_ref() == Some(&record.source)
                });
                let closed = source_owner.is_some_and(|source_owner| {
                    source_owner.imports.iter().all(|edge| {
                        use crate::cache::ImportQualifier;
                        if edge.boot {
                            return false;
                        }
                        if edge.selected.is_none() {
                            if package_edge_matches(edge, packages) {
                                return !matches!(edge.qualifier, ImportQualifier::Unqualified)
                                    || matches!(
                                        current_home_path(&edge.module, include),
                                        Ok(None)
                                    );
                            }
                            // A pathless home edge needs the graph's exact owner
                            // proof; its module spelling cannot grant authority.
                            return originals
                                .keys()
                                .filter(|(unit, module)| {
                                    module == &edge.module
                                        && match &edge.qualifier {
                                            ImportQualifier::Unqualified => true,
                                            ImportQualifier::ThisUnit(requested) => {
                                                unit == requested
                                            }
                                            ImportQualifier::OtherUnit(_) => false,
                                        }
                                })
                                .count()
                                == 1;
                        }
                        let Some(selected) = edge.selected.as_ref().and_then(|p| absolute(p))
                        else {
                            return false;
                        };
                        let mut matches = record.evidence.modules.iter().filter(|m| {
                            m.module == edge.module
                                && !m.boot
                                && absolute(&m.source).as_ref() == Some(&selected)
                                && match &edge.qualifier {
                                    ImportQualifier::ThisUnit(unit) => &m.unit == unit,
                                    ImportQualifier::Unqualified => true,
                                    ImportQualifier::OtherUnit(_) => false,
                                }
                        });
                        let Some(dependency) = matches.next() else {
                            return false;
                        };
                        if matches.next().is_some() || context.reserved.contains(&dependency.module)
                        {
                            return false;
                        }
                        let dependency_key = (dependency.unit.clone(), dependency.module.clone());
                        if originals.contains_key(&dependency_key) {
                            return true;
                        }
                        candidates
                            .get(&dependency_key)
                            .is_some_and(|body| body.source == selected)
                    })
                });
                (!closed).then(|| key.clone())
            })
            .collect();
        if rejected.is_empty() {
            break;
        }
        for key in rejected {
            candidates.remove(&key);
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
pub(crate) mod tests {
    mod product_carry;

    use super::*;
    use crate::cache::{ModuleEvidence, SourceEvidence};
    use proptest::prelude::*;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};

    mod retained_diagnostics {
        use super::*;

        #[test]
        #[ignore = "requires retained Core record input and fresh output directory"]
        fn retained_core_candidate_production_emitter() {
            let input = PathBuf::from(
                std::env::var_os("TIDEPOOL_CANDIDATE_RECORD_INPUT").expect("retained Core record"),
            );
            let output = PathBuf::from(
                std::env::var_os("TIDEPOOL_CANDIDATE_RECORD_OUTPUT")
                    .expect("fresh output directory"),
            );
            assert!(!output.exists(), "diagnostic output must be fresh");
            let input_bytes = fs::read(&input).unwrap();
            assert!(input_bytes.len() <= RECORD_LIMIT + HEADER_LIMIT + 12);
            let record = read_record_path(&input).expect("authenticated production record");
            assert_eq!(record.unit, "main");
            assert_eq!(record.module, "Tidepool.Effects.Core");
            let endpoint = record.endpoint.clone();
            let include = record.include.clone();
            let verified = record.verified();
            let original_products = verified.product_bytes();
            let original_interface = verified.interface_bytes();
            let original_packages = verified.package_imports_bytes();
            let original_version = record.data.original.module_version;
            // Ordinary selection exercises the production emitter without asserting
            // that this single vertex closes an exact-context candidate graph.
            let selected = select_records_inner_with_transport(
                &endpoint,
                &include,
                &output,
                vec![record],
                None,
                CandidateInputTransport::DurableFiles,
            )
            .expect("production candidate selection");
            assert_eq!(selected.by_owner.len(), 1);
            let bundle = &selected.by_owner[&("main".into(), "Tidepool.Effects.Core".into())];
            assert_eq!(bundle.product.groups.len(), 6037);
            assert!(!generation_dependent(&bundle.product));
            assert_eq!(bundle.owner.module_version.0, original_version);
            assert_eq!(bundle.product.bytes(), original_products);
            assert_eq!(fs::read(&bundle.iface_path).unwrap(), original_interface);
            assert_eq!(
                fs::read(&bundle.package_imports_path).unwrap(),
                original_packages
            );
            let original_product_path =
                output.join(format!("candidate-{}.tpmod", hex(&original_version)));
            assert_eq!(fs::read(&original_product_path).unwrap(), original_products);
            assert_eq!(fs::read(&input).unwrap(), input_bytes);
            // Diagnostic artifacts use the persistent aliases emitted alongside
            // the selected metadata, not request-scoped descriptor paths.
            let (manifest_bytes, ()) = selected
                .manifest
                .clone()
                .encode_with_acquisition(|_| {
                    Ok((Value::Array(vec![Value::Text("fresh-files".into())]), ()))
                })
                .unwrap();
            let manifest_path = output.join("module-candidates.cbor");
            fs::write(&manifest_path, manifest_bytes).unwrap();
            fs::write(
                output.join("emitter-result.json"),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "scope": "production ordinary emitter; not exact closure or worker admission",
                    "record": input,
                    "record_sha256": sha(&input_bytes),
                    "manifest": manifest_path,
                    "module": bundle.owner.module,
                    "group_rows": bundle.product.groups.len(),
                    "module_version": hex(&original_version),
                    "products": {"path": original_product_path, "bytes": original_products.len(), "sha256": sha(&original_products)},
                    "interface": {"path": bundle.iface_path, "bytes": original_interface.len(), "sha256": sha(&original_interface)},
                    "packages": {"path": bundle.package_imports_path, "bytes": original_packages.len(), "sha256": sha(&original_packages)}
                }))
                .unwrap(),
            )
            .unwrap();
        }
    }
    #[test]
    #[ignore = "requires matched Haskell worker and Rust frontend"]
    #[serial_test::serial]
    fn real_worker_source_boot_products_reuse_and_refuse_changed_boot() {
        use crate::certified_products::ProductOrigin;

        let work = tempfile::tempdir().unwrap();
        let fixtures = PathBuf::from(
            std::env::var_os("TIDEPOOL_SOURCE_BOOT_FIXTURES")
                .expect("declared SOURCE boot fixtures"),
        );
        for name in ["CacheEven.hs", "CacheEven.hs-boot", "CacheOdd.hs"] {
            fs::copy(fixtures.join(name), work.path().join(name)).unwrap();
        }
        let wrapper = fs::read_to_string(fixtures.join("CacheEntry.hs")).unwrap();
        let compile = |salt: u32| {
            crate::artifacts::test_support::compile_targets(
                &format!("{wrapper}\n-- distinct consumer {salt}\n"),
                &["result"],
                &[work.path().to_path_buf()],
                |_, _, _| {},
            )
        };
        let assert_origin =
            |artifacts: &crate::artifacts::CompiledArtifacts, expected| {
                for name in ["CacheEven", "CacheOdd"] {
                    assert!(artifacts.certified_groups.iter().any(|group|
                    group.owner().module == name && group.origin() == expected),
                    "{name} did not have expected {expected:?} product origin");
                    assert!(!artifacts
                        .certified_groups
                        .iter()
                        .any(|group| group.owner().module == name && group.origin() != expected));
                }
            };
        let cold = compile(0).unwrap();
        assert_origin(&cold, ProductOrigin::Fresh);
        let warm = compile(1).unwrap();
        assert_origin(&warm, ProductOrigin::Cached);
        let fresh = compile(2).unwrap();
        assert_origin(&fresh, ProductOrigin::Cached);
        let boot = work.path().join("CacheEven.hs-boot");
        let original = fs::read(&boot).unwrap();
        fs::write(&boot, b"module CacheEven where\neven' :: Bool -> Bool\n").unwrap();
        let failure = compile(3).err().expect("incompatible boot interface");
        let crate::CompileError::Diagnostics(diagnostics) = failure else {
            panic!("expected a GHC source diagnostic for the changed boot interface: {failure:?}");
        };
        assert!(diagnostics
            .iter()
            .any(|diag| diag.message.contains("CacheEven.Parity")));
        fs::write(&boot, &original).unwrap();
        assert_origin(&compile(4).unwrap(), ProductOrigin::Cached);
        fs::write(
            &boot,
            [b"{-# LANGUAGE CPP #-}\n".as_slice(), &original].concat(),
        )
        .unwrap();
        // CPP makes the original SCC ineligible for reuse, while this source remains valid.
        assert_origin(&compile(5).unwrap(), ProductOrigin::Fresh);
        fs::write(&boot, &original).unwrap();
        assert_origin(&compile(6).unwrap(), ProductOrigin::Cached);
    }

    fn digest(bytes: &[u8]) -> String {
        sha(bytes)
    }

    pub(crate) fn product_bytes(unit: &str, module: &str, iface: &[u8]) -> Vec<u8> {
        let value = Value::Array(vec![
            Value::Text("TPMOD".into()),
            Value::Integer(1.into()),
            Value::Array(vec![Value::Array(vec![
                Value::Text(unit.into()),
                Value::Text(module.into()),
                Value::Bytes(iface.into()),
                Value::Array(vec![]),
            ])]),
        ]);
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&value, &mut bytes).unwrap();
        bytes
    }

    pub(super) fn package_imports(unit: &str, module: &str, iface: &[u8]) -> Vec<u8> {
        package_imports_with_roots(unit, module, iface, vec![])
    }

    pub(crate) fn package_imports_with_roots(
        unit: &str,
        module: &str,
        iface: &[u8],
        roots: Vec<Value>,
    ) -> Vec<u8> {
        let value = Value::Array(vec![
            Value::Text("TPPKGROOTS".into()),
            Value::Text("2".into()),
            Value::Array(vec![
                Value::Text(unit.into()),
                Value::Text(module.into()),
                Value::Text(sha(iface)),
            ]),
            Value::Array(roots),
            Value::Array(vec![]),
        ]);
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&value, &mut bytes).unwrap();
        bytes
    }

    pub(super) fn package_bundle(unit: &str, module: &str, iface: &[u8]) -> Vec<u8> {
        package_bundle_with_sidecars(vec![(
            unit.into(),
            module.into(),
            package_imports(unit, module, iface),
        )])
    }

    pub(crate) fn package_bundle_with_sidecars(
        sidecars: Vec<(String, String, Vec<u8>)>,
    ) -> Vec<u8> {
        let value = Value::Array(vec![
            Value::Text("TPPKGBUNDLES".into()),
            Value::Integer(1.into()),
            Value::Array(
                sidecars
                    .into_iter()
                    .map(|(unit, module, sidecar)| {
                        Value::Array(vec![
                            Value::Text(unit),
                            Value::Text(module),
                            Value::Bytes(sidecar),
                        ])
                    })
                    .collect(),
            ),
        ]);
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&value, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn unrelated_module_does_not_change_product_owner() {
        let first = product_bytes("u", "Library", &[0x42]);
        let second = product_bytes("u", "Unrelated", &[0x43]);
        let Value::Array(one) = ciborium::de::from_reader::<Value, _>(first.as_slice()).unwrap()
        else {
            unreachable!()
        };
        let Value::Array(two) = ciborium::de::from_reader::<Value, _>(second.as_slice()).unwrap()
        else {
            unreachable!()
        };
        let Value::Array(mut first_rows) = one[2].clone() else {
            unreachable!()
        };
        let Value::Array(second_rows) = two[2].clone() else {
            unreachable!()
        };
        first_rows.extend(second_rows);
        let mut combined = Vec::new();
        ciborium::ser::into_writer(
            &Value::Array(vec![
                Value::Text("TPMOD".into()),
                Value::Integer(1.into()),
                Value::Array(first_rows),
            ]),
            &mut combined,
        )
        .unwrap();
        let requirements = crate::prepared_artifact::production_requirements().unwrap();
        let parsed = tidepool_repr::execution_schema::parse_module_products_with_framing(
            &combined,
            &requirements,
            product_decode_limits(),
        )
        .unwrap();
        assert_eq!(parsed[0].framing(), first);
        assert_eq!(parsed[1].framing(), second);
        assert_eq!(
            module_version_for_product(
                b"compiler",
                &[],
                "source-sha",
                &[0x42],
                parsed[0].framing(),
                &package_imports("u", "Library", &[0x42])
            ),
            module_version_for_product(
                b"compiler",
                &[],
                "source-sha",
                &[0x42],
                &first,
                &package_imports("u", "Library", &[0x42])
            ),
        );
    }

    #[test]
    fn candidate_product_carrier_keeps_exact_decode_and_refuses_corrupt_bytes() {
        let bytes = product_bytes("u", "Library", &[0x42]);
        let carrier = CandidateProduct::decode(bytes.clone()).unwrap();
        assert_eq!(carrier.bytes(), bytes);
        assert_eq!(carrier.decoded().unit, "u");
        assert_eq!(carrier.decoded().module, "Library");
        assert_eq!(carrier.decoded().interface, [0x42]);
        // A delivery with a single complete carrier can still have a different
        // purpose. Candidate ingress accepts only the original singleton.
        use crate::certified_products::tests::{world_module_manifest, world_module_pack};
        let manifest = world_module_manifest(&[("u", "Library", &bytes)]);
        let pack = world_module_pack(&[&bytes]);
        for purpose in ["portable", "preview"] {
            let archive = Value::Array(vec![
                Value::Text("TPFRAGARCH".into()),
                Value::Integer(1.into()),
                Value::Array(vec![
                    Value::Text(purpose.into()),
                    Value::Bytes(manifest.clone()),
                    Value::Bytes(pack.clone()),
                ]),
            ]);
            let mut wrapped = Vec::new();
            ciborium::ser::into_writer(&archive, &mut wrapped).unwrap();
            assert!(CandidateProduct::decode(wrapped).is_none());
        }
        let mut sliced: Value = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        sliced.as_array_mut().unwrap()[0] = Value::Text("TPSLICE".into());
        let mut selected = Vec::new();
        ciborium::ser::into_writer(&sliced, &mut selected).unwrap();
        assert!(CandidateProduct::decode(selected).is_none());
        assert!(CandidateProduct::decode(b"corrupt product".to_vec()).is_none());
        let mut trailing = bytes;
        trailing.push(0);
        assert!(CandidateProduct::decode(trailing).is_none());
    }

    #[test]
    fn execution_capability_requires_current_full_local_source_owner() {
        let root = tempfile::tempdir().unwrap();
        let (graph, owners) =
            crate::execution_source::test_graph_with_local_source_dependency(root.path());
        let record = candidate_fixture(root.path(), "Unrelated");
        let verified = record.verified();
        let make_bundle = |owner: CachedHomeOwner, proof: bool| CandidateBundle {
            owner,
            product: VerifiedCandidateProduct::admit(
                record.verified(),
                &crate::prepared_artifact::production_requirements().unwrap(),
                &mut PackageInterfaceValidation::default(),
            )
            .unwrap(),
            source: record.source.clone(),
            source_sha256: record.source_sha256.clone(),
            iface_path: root.path().join("fixture.hi"),
            iface_sha256: sha(verified.interface_bytes()),
            package_imports_path: root.path().join("fixture.packages"),
            package_imports_sha256: sha(verified.package_imports_bytes()),
            package_imports_bytes: verified.package_imports_bytes().to_vec(),
            evidence: record.evidence.clone(),
            target_source: record.target_source.clone(),
            original_module_interface: verified.module_interface().clone(),
            original_execution: proof.then(|| OriginalCandidateExecution {
                graph: Arc::clone(&graph),
            }),
            execution_admitted: false,
        };
        let key = |owner: &CachedHomeOwner| (owner.unit.clone(), owner.module.clone());
        let mut bundles = BTreeMap::from([
            (key(&owners[0]), make_bundle(owners[0].clone(), true)),
            (key(&owners[1]), make_bundle(owners[1].clone(), false)),
        ]);
        retain_closed_execution_capabilities(&mut bundles, &[]);
        assert!(
            bundles[&key(&owners[0])].execution_admitted,
            "local dependency requires exact owner, not its own graph"
        );
        bundles
            .get_mut(&key(&owners[1]))
            .unwrap()
            .owner
            .module_version = ModuleVersion([99; 32]);
        retain_closed_execution_capabilities(&mut bundles, &[]);
        assert!(!bundles[&key(&owners[0])].execution_admitted);
        assert!(
            bundles[&key(&owners[0])].original_execution.is_some(),
            "original custody is retained"
        );
        assert_eq!(
            bundles.len(),
            2,
            "native candidates survive execution-only refusal"
        );
        bundles.get_mut(&key(&owners[1])).unwrap().owner = owners[1].clone();
        bundles.insert(key(&owners[2]), make_bundle(owners[2].clone(), true));
        retain_closed_execution_capabilities(&mut bundles, &[]);
        assert!(
            bundles[&key(&owners[0])].execution_admitted,
            "the same original proof resumes with its original dependency"
        );
        assert!(
            !bundles[&key(&owners[2])].execution_admitted,
            "unrelated unsupported root is refused independently"
        );
        assert!(Arc::ptr_eq(
            &bundles[&key(&owners[0])]
                .original_execution
                .as_ref()
                .unwrap()
                .graph,
            &graph
        ));
        let retained = crate::execution_source::test_graph_requiring_original(
            &graph,
            &owners[1],
            graph.digest(),
        );
        bundles
            .get_mut(&key(&owners[0]))
            .unwrap()
            .original_execution = Some(OriginalCandidateExecution { graph: retained });
        retain_closed_execution_capabilities(&mut bundles, &[]);
        assert!(
            !bundles[&key(&owners[0])].execution_admitted,
            "explicit retained edge requires its graph ref"
        );
        bundles
            .get_mut(&key(&owners[1]))
            .unwrap()
            .original_execution = Some(OriginalCandidateExecution {
            graph: Arc::clone(&graph),
        });
        retain_closed_execution_capabilities(&mut bundles, &[]);
        assert!(bundles[&key(&owners[0])].execution_admitted);
    }

    #[test]
    fn original_execution_proof_requires_original_owner_producer_semantic_and_seal() {
        use crate::execution_source::{
            CertifiedExecutionSourceGraph, ExecutionSourceAdmission, ExecutionSourceGraphInput,
        };
        let root = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        let owner = record.verified().certification().owner().clone();
        let input = root.path().join("Input.hs");
        fs::write(&input, &record.target_source).unwrap();
        let make_graph = |producer: &[u8], semantic_sha256| {
            let ExecutionSourceAdmission::Available(graph) =
                CertifiedExecutionSourceGraph::admit(ExecutionSourceGraphInput {
                    producer:
                        crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(
                            producer,
                        ),
                    semantic_sha256,
                    include: &record.include,
                    source_path: &input,
                    source: &record.target_source,
                    evidence: &record.evidence,
                    exact_imports: &BTreeMap::new(),
                    owners: std::slice::from_ref(&owner),
                    fresh_owners: &BTreeSet::from([crate::declaration_join::ExactModuleIdentity {
                        unit: owner.unit.clone(),
                        module: owner.module.clone(),
                    }]),
                    retained_sources: &BTreeMap::new(),
                    packages: &BTreeMap::new(),
                })
                .unwrap()
            else {
                panic!("graph");
            };
            graph
        };
        let graph = make_graph(&record.endpoint, None);
        let wrong_producer = make_graph(b"another producer", None);
        let wrong_semantic = make_graph(&record.endpoint, Some([8; 32]));
        let original = record.with_graph(Arc::clone(&graph));
        let matches = |graph: &Arc<_>| {
            record.matches(
                original.owner(),
                original.module_interface(),
                original.product_bytes(),
                Some(graph),
            )
        };
        assert!(matches(&graph));
        assert!(!matches(&wrong_producer));
        assert!(!matches(&wrong_semantic));
        let changed_semantic = record.with_graph(wrong_semantic);
        record = record.with_original_at(original, &record.root);
        let requirements = crate::prepared_artifact::production_requirements().unwrap();
        let mut validation = CandidateValidation::new();
        let mut validate = |record: Record| record.admit(&requirements, &mut validation);
        let mut truncated = record.clone();
        truncated
            .data
            .original
            .execution_source
            .as_mut()
            .unwrap()
            .bytes -= 1;
        assert!(validate(truncated.clone()).is_err());
        // This digest can be referenced by more than one owner. A malformed
        // size on one receipt must not reserve a different size for them all.
        assert_eq!(
            validate(record.clone())
                .unwrap()
                .execution_source
                .unwrap()
                .digest(),
            graph.digest()
        );
        assert!(validate(truncated).is_err());
        let validate =
            |record: Record| record.admit(&requirements, &mut CandidateValidation::new());
        let mut changed = record.clone();
        changed.data.original.module_version = [99; 32];
        assert!(validate(changed).is_err());
        let mut changed = record.clone();
        changed.data.original.execution_source = None;
        assert!(validate(changed).is_err());
        let changed = record.with_original_at(changed_semantic, &record.root);
        assert!(validate(changed).is_err());
        fs::write(
            record.root.join(record.data.original.header_path()),
            b"corrupt seal",
        )
        .unwrap();
        assert!(validate(record).is_err());
    }

    #[test]
    fn product_module_bound_admits_measured_display_graph() {
        assert!(product_decode_limits().max_module_bytes >= 33_955_557);
        assert_eq!(RECORD_LIMIT, 32 << 20);
    }

    #[test]
    fn package_bundle_requires_exact_owner_pair_and_changes_module_version() {
        let product = product_bytes("u", "Library", &[0x42]);
        let requirements = crate::prepared_artifact::production_requirements().unwrap();
        let parsed = tidepool_repr::execution_schema::parse_module_products(
            &product,
            &requirements,
            product_decode_limits(),
        )
        .unwrap();
        let bundle = package_bundle("u", "Library", &[0x42]);
        let selected = split_package_imports(&bundle, &parsed).unwrap();
        let roots = &selected[&("u".into(), "Library".into())];
        let original =
            module_version_for_product(b"compiler", &[], "source-sha", &[0x42], &product, roots);
        let altered_roots = package_imports("u", "Library", &[0x43]);
        let altered = module_version_for_product(
            b"compiler",
            &[],
            "source-sha",
            &[0x42],
            &product,
            &altered_roots,
        );
        assert_ne!(original, altered);
        assert!(split_package_imports(&package_bundle("u", "Other", &[0x42]), &parsed).is_none());
        let mut trailing = bundle;
        trailing.push(0);
        assert!(split_package_imports(&trailing, &parsed).is_none());
    }

    fn fixture_record_dir(root: &Path) -> PathBuf {
        root_shard(
            &root.join(RECORD_DIR).join(sha(b"endpoint")),
            &absolute(root).unwrap(),
        )
    }

    fn write_record(
        root: &Path,
        source: &Path,
        unit: &str,
        module: &str,
        interface: &[u8],
        products: Vec<u8>,
    ) -> Record {
        let source = fs::canonicalize(source).unwrap();
        let source_bytes = fs::read(&source).unwrap();
        let target_source = "target".to_owned();
        let evidence = DependencyEvidence {
            version: 4,
            cache_safe: true,
            selection_complete: true,
            sources: vec![
                SourceEvidence {
                    path: "@generated-source".into(),
                    sha256: digest(target_source.as_bytes()),
                },
                SourceEvidence {
                    path: source.clone(),
                    sha256: digest(&source_bytes),
                },
            ],
            resolutions: vec![],
            packages: vec![],
            modules: vec![ModuleEvidence {
                unit: unit.into(),
                module: module.into(),
                boot: false,
                source: source.clone(),
                imports: vec![],
                product: ProductAvailability::Ready,
            }],
        };
        let recipe = CandidateRecipe {
            endpoint: b"endpoint".to_vec(),
            include: vec![absolute(root).unwrap()],
            unit: unit.into(),
            module: module.into(),
            source: source.clone(),
            source_sha256: digest(&source_bytes),
            target_source,
            version_origin: CandidateVersionOrigin::Ordinary,
        };
        let packages = package_imports(unit, module, interface);
        let original = issue_fixture_original(&recipe, interface, &products, &packages, None);
        let dir = fixture_record_dir(root);
        fs::create_dir_all(&dir).unwrap();
        let producer_dir = dir.parent().unwrap();
        let prepared = PreparedRecord {
            recipe,
            group_rows: 0,
            original,
            evidence: evidence.into(),
        };
        shared_evidence::publish(producer_dir, &prepared.evidence).unwrap();
        let record = prepared
            .materialize(producer_dir, &mut PackageInterfaceValidation::default())
            .expect("materialize genuine fixture dependencies");
        let name = format!(
            "{}.cbor",
            sha(format!("{unit}:{module}:{}", source.display()).as_bytes())
        );
        let path = dir.join(name);
        fs::write(&path, encode_record(&record).unwrap()).unwrap();
        let restored = read_record_path(&path).expect("lookup row round trip");
        assert_eq!(restored.data.original, record.data.original);
        restored
    }

    fn issue_fixture_original(
        recipe: &CandidateRecipe,
        interface: &[u8],
        products: &[u8],
        packages: &[u8],
        requirements: Option<BTreeMap<(String, String), [u8; 32]>>,
    ) -> CertifiedRecoveryProduct {
        let owner = CachedHomeOwner {
            unit: recipe.unit.clone(),
            module: recipe.module.clone(),
            module_version: recipe.version(interface, products, packages).unwrap(),
            skinny_iface_sha256: Sha256::digest(interface).into(),
            product_sha256: Sha256::digest(products).into(),
        };
        let original = crate::recovery_artifacts::OriginalDraft::from_certification(
            owner.clone(),
            interface.to_vec(),
            products.to_vec(),
            packages.to_vec(),
            crate::certified_products::encode_home_certification(&owner, &[], &BTreeMap::new())
                .unwrap(),
        );
        crate::certified_products::fixture_finalized_product_with_requirements_and_source(
            original,
            recipe.producer(),
            requirements,
            parse_sha(&recipe.source_sha256).unwrap(),
        )
    }

    impl Record {
        pub(super) fn verified(&self) -> crate::recovery_artifacts::VerifiedRecoveryArtifact {
            crate::recovery_artifacts::verify_materialized_ref(&self.root, &self.data.original)
                .expect("fixture original and certificate")
        }

        pub(super) fn original(&self) -> CertifiedRecoveryProduct {
            crate::certified_products::certify_recovery_products_with_validation(
                vec![self.verified()],
                &mut PackageInterfaceValidation::default(),
            )
            .unwrap()
            .pop()
            .unwrap()
            .product
        }

        pub(super) fn with_original_at(
            &self,
            original: CertifiedRecoveryProduct,
            root: &Path,
        ) -> Self {
            PreparedRecord {
                recipe: self.data.recipe.clone(),
                group_rows: 0,
                original,
                evidence: self.evidence.clone(),
            }
            .materialize(root, &mut PackageInterfaceValidation::default())
            .unwrap()
        }

        fn with_graph(
            &self,
            graph: Arc<crate::execution_source::CertifiedExecutionSourceGraph>,
        ) -> CertifiedRecoveryProduct {
            let recovered = self.verified();
            let owner = recovered.certification().owner();
            let certificate = crate::certified_products::bind_home_execution_source(
                recovered.certification_bytes(),
                owner,
                graph.digest(),
                &mut PackageInterfaceValidation::default(),
            )
            .unwrap();
            let draft = crate::recovery_artifacts::OriginalDraft::from_certification(
                owner.clone(),
                recovered.interface_bytes().to_vec(),
                recovered.product_bytes().to_vec(),
                recovered.package_imports_bytes().to_vec(),
                certificate,
            )
            .with_module_interface(recovered.module_interface().clone())
            .unwrap()
            .with_execution_source(graph)
            .unwrap();
            crate::certified_products::certify_original_draft_with_validation(
                draft,
                &mut PackageInterfaceValidation::default(),
            )
            .unwrap()
        }

        fn reissue(&mut self, requirements: Option<BTreeMap<(String, String), [u8; 32]>>) {
            let original = self.verified();
            let issued = issue_fixture_original(
                self,
                original.interface_bytes(),
                original.product_bytes(),
                original.package_imports_bytes(),
                requirements,
            );
            *self = self.with_original_at(issued, &self.root);
        }
    }

    pub(super) fn candidate_fixture(root: &Path, module: &str) -> Record {
        let source = root.join(format!("{module}.hs"));
        fs::write(&source, format!("module {module} where\n")).unwrap();
        // Defining owners have distinct interface bytes. A real GHC interface
        // contains its owner; sharing one marker across owners fabricates a
        // package-sidecar conflict at the immutable interface-content path.
        let interface = format!("u:{module}").into_bytes();
        write_record(
            root,
            &source,
            "u",
            module,
            &interface,
            product_bytes("u", module, &interface),
        )
    }

    pub(crate) fn select_recovered_fixture(
        root: &Path,
        original: &CertifiedRecoveryProduct,
        certificate: &[u8],
    ) -> Option<CandidateBundle> {
        let seed = candidate_fixture(root, &original.owner().module);
        let mut record = seed.with_original_at(original.clone(), &seed.root);
        record
            .data
            .original
            .replace_certificate_fixture(&record.root, certificate);
        // Both the leaf and envelope digests must agree. Only the binding to
        // the actual TPMOD can distinguish the changed group metadata.
        assert_eq!(record.verified().certification_bytes(), certificate);
        let scratch = tempfile::tempdir().unwrap();
        let selected =
            select_records(&seed.endpoint, &seed.include, scratch.path(), vec![record]).unwrap();
        selected.inventory.by_owner.into_values().next()
    }

    fn publication_fixture_report(
        record: &Record,
    ) -> (Vec<PreparedRecord>, Vec<PublicationDisposition>) {
        let original = record.original();
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            original.product_bytes(),
            &package_bundle(&record.unit, &record.module, original.interface_bytes()),
        )
        .unwrap();
        let certified = [original];
        let mut dispositions = Vec::new();
        let mut cohort = shared_evidence::PublicationCohort::new(&record.evidence);
        eligible_records_with_report(
            &record.endpoint,
            &record.include,
            &mut cohort,
            parsed,
            &record.target_source,
            &CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&certified),
            &mut |_, _, disposition| dispositions.push(disposition),
        )
        .unwrap();
        (cohort.into_records(), dispositions)
    }

    #[test]
    fn candidate_admission_requires_exact_durable_and_in_memory_canonical_identity() {
        use crate::recovery_artifacts::{
            RecoveryCoreRef, RecoveryJoinRef, RecoveryModuleInterfaceRef,
        };
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        let reference = &record.data.original.module_interface;
        let core = reference.core.as_ref().unwrap();
        let admit = |record: Record| {
            record.admit(
                &crate::prepared_artifact::production_requirements().unwrap(),
                &mut CandidateValidation::new(),
            )
        };
        assert_eq!(
            admit(record.clone()).unwrap().canonical,
            *record.verified().module_interface()
        );
        let Value::Map(mut fields) = Value::serialized(&record.data.original).unwrap() else {
            panic!("fixture original must be a map");
        };
        fields.retain(|(key, _)| key.as_text() != Some("module_interface"));
        assert!(Value::Map(fields)
            .deserialized::<RecoveryArtifactRef>()
            .is_err());
        let mismatches = [
            RecoveryModuleInterfaceRef {
                interface: RecoveryJoinRef {
                    toolchain_identity_sha256: [91; 32],
                    ..reference.interface.clone()
                },
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                interface: RecoveryJoinRef {
                    unit: "other".into(),
                    ..reference.interface.clone()
                },
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                interface: RecoveryJoinRef {
                    module: "Other".into(),
                    ..reference.interface.clone()
                },
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                interface: RecoveryJoinRef {
                    skinny_iface_sha256: [91; 32],
                    ..reference.interface.clone()
                },
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                interface: RecoveryJoinRef {
                    package_imports_sha256: [91; 32],
                    ..reference.interface.clone()
                },
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                certificate_sha256: [91; 32],
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                core: None,
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                core: Some(RecoveryCoreRef {
                    sha256: [91; 32],
                    ..core.clone()
                }),
                ..reference.clone()
            },
            RecoveryModuleInterfaceRef {
                core: Some(RecoveryCoreRef {
                    bytes: core.bytes + 1,
                    ..core.clone()
                }),
                ..reference.clone()
            },
        ];
        for reference in mismatches {
            let mut inconsistent = record.clone();
            inconsistent.data.original.module_interface = reference;
            assert!(admit(inconsistent).is_err());
        }
        let other = candidate_fixture(root.path(), "Other");
        let mut substituted = record;
        substituted.data.original = other.data.original;
        assert!(admit(substituted).is_err());
    }

    #[test]
    fn publication_preparation_defers_writes_and_preserves_original_frames() {
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        fs::rename(
            fixture_record_dir(root.path()),
            root.path().join("original-fixture-records"),
        )
        .unwrap();
        let certified = [record.original()];
        let package = package_bundle(&record.unit, &record.module, certified[0].interface_bytes());
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            certified[0].product_bytes(),
            &package,
        )
        .unwrap();
        let (products, prepared) = prepare_publication(
            &record.endpoint,
            &record.include,
            &record.evidence,
            parsed,
            &record.target_source,
            CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&certified),
        )
        .unwrap();
        assert_eq!(products.len(), 1);
        assert_eq!(prepared.cohort.records().len(), 1);
        let prepared_original = &prepared.cohort.records()[0].original;
        assert_eq!(prepared_original.owner(), certified[0].owner());
        for (held, issued) in prepared_original
            .original_byte_anchors()
            .into_iter()
            .zip(certified[0].original_byte_anchors())
        {
            assert!(
                Arc::ptr_eq(held, issued),
                "current issuance must retain the exact immutable anchors"
            );
        }
        assert!(!fixture_record_dir(root.path()).exists());
        drop(prepared); // Discarding a prepared request has no durable side effects.
        assert!(!fixture_record_dir(root.path()).exists());
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            certified[0].product_bytes(),
            &package,
        )
        .unwrap();
        let mut uncertified = shared_evidence::PublicationCohort::new(&record.evidence);
        let mut dispositions = Vec::new();
        eligible_records_with_report(
            &record.endpoint,
            &record.include,
            &mut uncertified,
            parsed,
            &record.target_source,
            &CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&[]),
            &mut |_, _, disposition| dispositions.push(disposition),
        )
        .unwrap();
        assert!(uncertified.records().is_empty());
        assert_eq!(dispositions, [PublicationDisposition::ProductOwnerRejected]);
        assert!(!fixture_record_dir(root.path()).exists());
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            certified[0].product_bytes(),
            b"invalid package bundle",
        )
        .unwrap();
        let (_, rejected) = prepare_publication(
            &record.endpoint,
            &record.include,
            &record.evidence,
            parsed,
            &record.target_source,
            CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&certified),
        )
        .unwrap();
        assert!(rejected.cohort.records().is_empty());
        assert!(!fixture_record_dir(root.path()).exists());
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            certified[0].product_bytes(),
            &package,
        )
        .unwrap();
        let remaining = parsed.operation().work_usage().unwrap().1;
        parsed.operation().charge(remaining).unwrap();
        let mut cohort = shared_evidence::PublicationCohort::new(&record.evidence);
        let mut dispositions = Vec::new();
        assert!(matches!(
            eligible_records_with_report(
                &record.endpoint,
                &record.include,
                &mut cohort,
                parsed,
                &record.target_source,
                &CandidateVersionOrigin::Ordinary,
                CurrentProducts::fixture(&certified),
                &mut |_, _, disposition| dispositions.push(disposition)
            ),
            Err(crate::certified_products::CertificationError::Product(
                tidepool_repr::execution_schema::ParseError::LimitExceeded("work")
            ))
        ));
        assert!(cohort.records().is_empty());
        assert!(
            dispositions.is_empty(),
            "allocation refusal precedes optional publication policy"
        );
        assert!(!fixture_record_dir(root.path()).exists());
    }

    #[test]
    fn publication_materialized_generated_dependency_is_eligible_but_request_target_is_not() {
        let root = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Tidepool.Effects.Core");
        let source = root.path().join("Tidepool/Effects/Core.hs");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::rename(&record.source, &source).unwrap();
        record.source = fs::canonicalize(source).unwrap();
        record.evidence.make_mut().sources[1].path = record.source.clone();
        record.evidence.make_mut().modules[0].source = record.source.clone();
        let (eligible, dispositions) = publication_fixture_report(&record);
        assert_eq!(dispositions, [PublicationDisposition::Eligible]);
        assert_eq!(eligible.len(), 1);
        assert_eq!(
            selected_record_root(&eligible[0].recipe),
            Some(root.path().into())
        );

        record.target_source = fs::read_to_string(&record.source).unwrap();
        record.evidence.make_mut().sources.remove(1);
        record.evidence.make_mut().sources[0].sha256 = sha(record.target_source.as_bytes());
        record.evidence.make_mut().modules[0].source = "@generated-source".into();
        let (eligible, dispositions) = publication_fixture_report(&record);
        assert!(eligible.is_empty());
        assert_eq!(
            dispositions,
            [PublicationDisposition::GeneratedRequestTarget]
        );
    }

    #[test]
    fn publication_disposition_retains_source_and_package_proof_refusals() {
        let root = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        record.evidence.make_mut().sources[1].sha256 = sha(b"unconsumed source");
        let (eligible, dispositions) = publication_fixture_report(&record);
        assert!(eligible.is_empty());
        assert_eq!(
            dispositions,
            [PublicationDisposition::InvocationProofRejected]
        );
        record.evidence.make_mut().sources[1].sha256 = sha(&fs::read(&record.source).unwrap());
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            record.verified().product_bytes(),
            &package_bundle(&record.unit, &record.module, &[0x43]),
        )
        .unwrap();
        let mut dispositions = Vec::new();
        let mut cohort = shared_evidence::PublicationCohort::new(&record.evidence);
        eligible_records_with_report(
            &record.endpoint,
            &record.include,
            &mut cohort,
            parsed,
            &record.target_source,
            &CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&[]),
            &mut |_, _, disposition| dispositions.push(disposition),
        )
        .unwrap();
        assert!(cohort.records().is_empty());
        assert_eq!(
            dispositions,
            [PublicationDisposition::PackageWitnessRejected]
        );
    }

    #[test]
    fn publication_payload_limit_reports_actual_encoded_size_with_byte_strings() {
        let root = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        record.target_source = "x".repeat(RECORD_LIMIT - 1);
        let rejection = encode_record_checked(&record).unwrap_err();
        assert_eq!(rejection.disposition, PublicationDisposition::PayloadLimit);
        assert!(record.target_source.len() < RECORD_LIMIT);
        assert!(rejection.payload_bytes.unwrap() > RECORD_LIMIT);
    }

    #[test]
    fn publication_diagnostics_preserve_record_encoding_bytes() {
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        let bytes = encode_record_checked(&record).unwrap();
        let payload = shared_evidence::encode_record(&record).unwrap();
        let header = serde_json::to_vec(&RecordHeader::for_record(&record, &payload)).unwrap();
        assert_eq!(&bytes[..8], RECORD_MAGIC);
        assert_eq!(&bytes[8..12], &(header.len() as u32).to_be_bytes());
        assert_eq!(&bytes[12..12 + header.len()], header);
        assert_eq!(&bytes[12 + header.len()..], payload);
    }

    #[test]
    fn candidate_byte_strings_preserve_opaque_buffers_and_module_identity() {
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        let identity = record.data.original.module_version;
        let framed = encode_record_checked(&record).unwrap();
        let header_len = u32::from_be_bytes(framed[8..12].try_into().unwrap()) as usize;
        let payload = &framed[12 + header_len..];
        let Value::Map(fields) = ciborium::de::from_reader::<Value, _>(payload).unwrap() else {
            panic!("record must be a map")
        };
        let recipe = &fields
            .iter()
            .find(|(key, _)| key.as_text() == Some("recipe"))
            .unwrap()
            .1;
        assert_eq!(
            recipe
                .as_map()
                .unwrap()
                .iter()
                .find(|(key, _)| key.as_text() == Some("endpoint"))
                .unwrap()
                .1,
            Value::Bytes(record.endpoint.clone())
        );
        let header = RecordHeader::for_record(&record, payload);
        let decoded = shared_evidence::decode_record(
            payload,
            &header,
            fixture_record_dir(root.path()).parent().unwrap(),
            &mut shared_evidence::ReadBudget::default(),
        )
        .unwrap();
        assert_eq!(decoded.endpoint, record.endpoint);
        assert_eq!(decoded.data.original, record.data.original);
        assert_eq!(decoded.data.original.module_version, identity);
        let reopened = decoded.verified();
        let before = record.verified();
        assert_eq!(reopened.product_bytes(), before.product_bytes());
        assert_eq!(reopened.interface_bytes(), before.interface_bytes());
        assert_eq!(
            reopened.package_imports_bytes(),
            before.package_imports_bytes()
        );
        assert_eq!(encode_record_checked(&decoded).unwrap(), framed);
    }

    #[test]
    fn candidate_byte_strings_refuse_legacy_arrays_and_oversized_fields() {
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        let payload = shared_evidence::encode_record(&record).unwrap();
        let Value::Map(fields) = ciborium::de::from_reader::<Value, _>(payload.as_slice()).unwrap()
        else {
            unreachable!()
        };
        let endpoint_values = [
            Value::Array(
                record
                    .endpoint
                    .iter()
                    .map(|byte| Value::Integer((*byte).into()))
                    .collect(),
            ),
            Value::Bytes(vec![0; 4097]),
        ];
        for invalid in endpoint_values {
            let mut legacy = fields.clone();
            let Value::Map(recipe) = &mut legacy
                .iter_mut()
                .find(|(key, _)| key.as_text() == Some("recipe"))
                .unwrap()
                .1
            else {
                panic!("recipe map")
            };
            recipe
                .iter_mut()
                .find(|(key, _)| key.as_text() == Some("endpoint"))
                .unwrap()
                .1 = invalid;
            let mut encoded = Vec::new();
            ciborium::ser::into_writer(&Value::Map(legacy), &mut encoded).unwrap();
            assert!(ciborium::de::from_reader::<RecordData, _>(encoded.as_slice()).is_err());
        }
        for field in [
            "products",
            "interface",
            "package_imports",
            "original_certification",
        ] {
            let mut inline = fields.clone();
            inline.push((Value::Text(field.into()), Value::Bytes(vec![])));
            assert!(Value::Map(inline).deserialized::<RecordData>().is_err());
        }
    }

    #[test]
    fn candidate_byte_string_migration_refuses_previous_framing_and_record_version() {
        let root = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        let mut framed = encode_record_checked(&record).unwrap();
        framed[..8].copy_from_slice(b"TPCRE10\n");
        let path = fixture_record_dir(root.path()).join("old-framing.cbor");
        fs::write(&path, framed).unwrap();
        assert!(read_record_path(&path).is_none());
        fs::write(&path, encode_record_checked(&record).unwrap()).unwrap();
        assert!(read_record_path(&path).is_some());
        record.data.version = RECORD_VERSION - 1;
        fs::write(&path, encode_record_checked(&record).unwrap()).unwrap();
        assert!(read_record_path(&path).is_none());
    }

    fn import_candidate(record: &mut Record, dependency: &Record) {
        use crate::cache::{ImportQualifier, ModuleImportEvidence, ResolutionEvidence};
        let selected = dependency.source.clone();
        record.evidence.make_mut().modules[0]
            .imports
            .push(ModuleImportEvidence {
                qualifier: ImportQualifier::ThisUnit(dependency.unit.clone()),
                module: dependency.module.clone(),
                boot: false,
                selected: Some(selected.clone()),
            });
        record
            .evidence
            .make_mut()
            .resolutions
            .push(ResolutionEvidence {
                qualifier: ImportQualifier::ThisUnit(dependency.unit.clone()),
                module: dependency.module.clone(),
                boot: false,
                selected: Some(selected.clone()),
                candidates: vec![selected],
            });
        record.evidence.make_mut().sources.extend(
            dependency
                .evidence
                .sources
                .iter()
                .filter(|s| s.path != Path::new("@generated-source"))
                .cloned(),
        );
        record
            .evidence
            .make_mut()
            .modules
            .extend(dependency.evidence.modules.iter().cloned());
        record
            .evidence
            .make_mut()
            .resolutions
            .extend(dependency.evidence.resolutions.iter().cloned());
        assert!(record.evidence.valid(&record.target_source));
    }

    fn select_context_records(
        scratch: &Path,
        records: Vec<Record>,
        context: &ExactCandidateContext,
    ) -> CandidateSet {
        select_records_inner(b"endpoint", &[], scratch, records, Some(context)).unwrap()
    }

    #[test]
    #[serial_test::serial]
    fn hidden_native_history_does_not_reserve_a_candidate_name() {
        use crate::artifact_inventory::{
            ArtifactEntry, ArtifactInventory, CanonicalProducerIdentity, CompilerInputProjection,
            NativeArtifactDemand,
        };
        use crate::declaration_context::recover_fixture_compiler_support;
        use crate::declaration_join::ExactDeclarationContext;
        let root = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "History");
        let producer = CanonicalProducerIdentity::from_producer_bytes(&record.endpoint).sha256();
        let mut older_record = record.clone();
        older_record.include.push(cache.path().to_owned());
        older_record.reissue(None);
        let latest = record.original();
        let earlier = older_record.original();
        assert_eq!(latest.module_interface(), earlier.module_interface());
        assert_ne!(latest.owner(), earlier.owner());
        let entries = [latest.clone(), earlier]
            .into_iter()
            .map(|product| Arc::new(ArtifactEntry::original(producer, product).unwrap()))
            .collect::<Vec<_>>();
        let inventory = ArtifactInventory::default();
        let view = inventory
            .admit_shared_with_demand(
                &inventory.empty_view(),
                entries.clone(),
                NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        let context = |projection| {
            let support = recover_fixture_compiler_support(
                projection,
                view.clone(),
                [],
                &mut Default::default(),
            )
            .unwrap();
            ExactDeclarationContext::empty()
                .extend_issued_compiler_support(&support)
                .unwrap()
        };
        let hidden = context(CompilerInputProjection::default());
        assert!(hidden.compiler_input_roles().is_empty());
        assert_eq!(
            hidden
                .artifact_view()
                .metadata_snapshot()
                .ambiguous_native_owners
                .len(),
            1
        );
        assert!(hidden.artifact_view().selected_native_groups().is_empty());
        store_fixture(cache.path(), &record, "current");
        std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        let select_offer = |context, reserved| {
            let context = ExactCandidateContext::capture(context, reserved).unwrap();
            select(
                &record.endpoint,
                &record.include,
                scratch.path(),
                Some(&context),
            )
            .unwrap()
            .unwrap()
        };
        let selected = select_offer(&hidden, BTreeSet::new());
        let key = (record.unit.clone(), record.module.clone());
        let offered = selected
            .by_owner
            .get(&key)
            .expect("hidden custody cannot hide an independently issued ordinary candidate");
        assert_eq!(&offered.owner, latest.owner());
        assert_eq!(
            offered.product.census_bytes().as_ref(),
            latest.certification_bytes()
        );
        assert!(hidden.compiler_input_roles().is_empty());
        assert!(hidden.artifact_view().selected_native_groups().is_empty());
        assert!(
            select_offer(&hidden, BTreeSet::from([record.module.clone()]))
                .by_owner
                .is_empty()
        );
        let original = CompilerInputProjection::from_issued_entries(&entries[1..]).unwrap();
        let type_only = context(original.interface_only());
        assert!(select_offer(&type_only, BTreeSet::new())
            .by_owner
            .is_empty());
        assert!(type_only.compiler_input_roles()[0].original().is_none());
        let explicit = context(original);
        assert!(select_offer(&explicit, BTreeSet::new()).by_owner.is_empty());
        assert_eq!(
            explicit.compiler_input_roles()[0].original(),
            Some(entries[1].descriptor.id)
        );
    }

    #[test]
    fn exact_candidates_keep_greatest_closed_subset_and_original_bytes() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut a = candidate_fixture(root.path(), "A");
        let mut b = candidate_fixture(root.path(), "B");
        let c = candidate_fixture(root.path(), "C");
        let d = candidate_fixture(root.path(), "D");
        let expected = d.verified();
        let expected_products = expected.product_bytes();
        let expected_packages = expected.package_imports_bytes();
        import_candidate(&mut b, &c);
        import_candidate(&mut a, &b);
        let context =
            ExactCandidateContext::new(BTreeSet::from([("u".into(), "C".into())]), BTreeSet::new());
        let selected = select_records_inner_with_transport(
            b"endpoint",
            &[],
            scratch.path(),
            vec![a, b, c, d],
            Some(&context),
            CandidateInputTransport::DurableFiles,
        )
        .unwrap();
        assert_eq!(
            selected.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "D".into())]
        );
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let manifest_path = selected
            .materialize(&mut resources)
            .unwrap()
            .expect("bounded fixture");
        let manifest: Value =
            ciborium::de::from_reader(fs::File::open(&manifest_path).unwrap()).unwrap();
        let fields = manifest.as_array().unwrap();
        assert_eq!(fields[1].as_text(), Some("12"));
        let row = fields[4].as_array().unwrap()[0].as_array().unwrap();
        assert_eq!(row.len(), 17);
        let original = fs::read(row[13].as_text().unwrap()).unwrap();
        let bundle = &selected.by_owner[&("u".into(), "D".into())];
        assert_eq!(original, expected_products);
        assert_eq!(original, bundle.product.bytes());
        let packages = fs::read(row[11].as_text().unwrap()).unwrap();
        assert_eq!(packages, expected_packages);
        assert_eq!(packages, bundle.package_imports_bytes);
        assert_eq!(row[12].as_text(), Some(sha(&packages).as_str()));
        assert_eq!(row[7].as_text(), Some(sha(&original).as_str()));
        assert_eq!(
            row[6].as_text(),
            Some(hex(&bundle.owner.module_version.0).as_str())
        );
    }

    #[test]
    fn exact_candidates_reuse_a_dependency_original_without_offering_its_root() {
        use crate::declaration_join::ExactModuleIdentity;
        use crate::execution_source::{
            CertifiedExecutionSourceGraph, ExecutionSourceAdmission, ExecutionSourceGraphInput,
        };
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut a = candidate_fixture(root.path(), "A");
        let b = candidate_fixture(root.path(), "B");
        assert_ne!(
            a.verified().interface_bytes(),
            b.verified().interface_bytes()
        );
        assert_ne!(
            a.data.original.module_interface,
            b.data.original.module_interface
        );
        // Reissue the defining product after its authored dependency changes.
        // The canonical carrier and native seal must name the same exact B.
        fs::write(&a.source, "module A where\nimport B\n").unwrap();
        a.source_sha256 = sha(&fs::read(&a.source).unwrap());
        for source in &mut a.evidence.make_mut().sources {
            if source.path == a.data.recipe.source {
                source.sha256 = a.data.recipe.source_sha256.clone();
            }
        }
        import_candidate(&mut a, &b);
        let original = b.original();
        let canonical_requirements = BTreeMap::from([(
            (b.unit.clone(), b.module.clone()),
            original.owner().skinny_iface_sha256,
        )]);
        a.reissue(Some(canonical_requirements.clone()));
        let finalized_a = a.original();
        let canonical_a = finalized_a.module_interface();
        assert_eq!(canonical_a.requirements(), &canonical_requirements);
        assert_eq!(
            canonical_a.source_sha256(),
            parse_sha(&a.source_sha256).unwrap()
        );
        let owners = vec![finalized_a.owner().clone(), original.owner().clone()];
        let input = root.path().join("Input.hs");
        fs::write(&input, &a.target_source).unwrap();
        let ExecutionSourceAdmission::Available(graph) =
            CertifiedExecutionSourceGraph::admit(ExecutionSourceGraphInput {
                producer: crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(
                    &a.endpoint,
                ),
                semantic_sha256: None,
                include: &a.include,
                source_path: &input,
                source: &a.target_source,
                evidence: &a.evidence,
                exact_imports: &BTreeMap::new(),
                owners: &owners,
                fresh_owners: &owners
                    .iter()
                    .map(|owner| ExactModuleIdentity {
                        unit: owner.unit.clone(),
                        module: owner.module.clone(),
                    })
                    .collect(),
                retained_sources: &BTreeMap::new(),
                packages: &BTreeMap::new(),
            })
            .unwrap()
        else {
            panic!("fixture graph unavailable")
        };
        a = a.with_original_at(a.with_graph(Arc::clone(&graph)), &a.root);
        let context =
            ExactCandidateContext::new(BTreeSet::from([("u".into(), "B".into())]), BTreeSet::new())
                .with_originals(vec![original])
                .with_interface_seals(canonical_requirements.clone());
        let selected = select_context_records(scratch.path(), vec![a.clone(), b.clone()], &context);
        assert_eq!(
            selected.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "A".into())]
        );
        assert_eq!(
            selected.by_owner[&("u".into(), "A".into())].product.bytes(),
            a.verified().product_bytes()
        );

        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let manifest_path = selected
            .materialize(&mut resources)
            .unwrap()
            .expect("bounded fixture");
        let manifest: Value =
            ciborium::de::from_reader(fs::File::open(&manifest_path).unwrap()).unwrap();
        let fields = manifest.as_array().unwrap();
        assert_eq!(fields.len(), 8);
        assert_eq!(fields[1].as_text(), Some("12"));
        let parcel = fields[5].as_array().unwrap();
        assert_eq!(parcel.len(), 2);
        let descriptors = parcel[0].as_array().unwrap();
        assert_eq!(descriptors.len(), 1);
        let descriptor = descriptors[0].as_array().unwrap();
        assert_eq!(descriptor.len(), 2);
        let graph_path = Path::new(descriptor[1].as_text().unwrap());
        assert_eq!(
            graph_path.parent(),
            Some(scratch.path()),
            "graph alias remains in its original captured directory"
        );
        let captured = fs::read(graph_path).unwrap();
        assert_eq!(descriptor[0].as_text(), Some(sha(&captured).as_str()));
        assert_eq!(captured, graph.bytes());

        // Missing original proof retains the old conservative refusal. A
        // same-name candidate cannot replace the protected dependency.
        let without_original =
            ExactCandidateContext::new(context.protected.clone(), BTreeSet::new())
                .with_interface_seals(canonical_requirements);
        assert!(select_context_records(
            scratch.path(),
            vec![a.clone(), b.clone()],
            &without_original
        )
        .by_owner
        .is_empty());
        // A planned generated module cannot be satisfied by an old original.
        let reserved = ExactCandidateContext {
            reserved: BTreeSet::from(["B".into()]),
            ..context
        };
        assert!(
            select_context_records(scratch.path(), vec![a, b], &reserved)
                .by_owner
                .is_empty()
        );
    }

    #[test]
    fn exact_candidates_use_selected_paths_and_ignore_unreached_transaction_owners() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut a = candidate_fixture(root.path(), "A");
        let mut b = candidate_fixture(root.path(), "B");
        let hidden = candidate_fixture(root.path(), "Hidden");
        // A selected the original B. A different same-named fresh body is not
        // proof of that edge, even when both files contain the same bytes.
        import_candidate(&mut a, &b);
        let relocated = root.path().join("FreshB.hs");
        fs::copy(&b.source, &relocated).unwrap();
        b.source = fs::canonicalize(relocated).unwrap();
        b.evidence.make_mut().sources[1].path = b.source.clone();
        b.evidence.make_mut().modules[0].source = b.source.clone();
        // Hidden was consumed in another target in the same compilation, but
        // there is no selected import edge from B to Hidden.
        b.evidence.make_mut().sources.extend(
            hidden
                .evidence
                .sources
                .iter()
                .filter(|s| s.path != Path::new("@generated-source"))
                .cloned(),
        );
        b.evidence
            .make_mut()
            .modules
            .extend(hidden.evidence.modules.clone());
        let context = ExactCandidateContext::new(
            BTreeSet::from([("u".into(), "Hidden".into())]),
            BTreeSet::new(),
        );
        let selected = select_context_records(scratch.path(), vec![a, b, hidden], &context);
        assert_eq!(
            selected.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "B".into())]
        );
    }

    #[test]
    fn exact_candidates_refuse_missing_ambiguous_and_reserved_dependencies() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut a = candidate_fixture(root.path(), "A");
        let b = candidate_fixture(root.path(), "B");
        import_candidate(&mut a, &b);
        let empty = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        assert!(
            select_context_records(scratch.path(), vec![a.clone()], &empty)
                .by_owner
                .is_empty()
        );
        let reserved = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::from(["B".into()]));
        assert!(
            select_context_records(scratch.path(), vec![a.clone(), b.clone()], &reserved)
                .by_owner
                .is_empty()
        );
        a.evidence.make_mut().modules[0].imports[0].qualifier =
            crate::cache::ImportQualifier::Unqualified;
        a.evidence.make_mut().resolutions[0].qualifier = crate::cache::ImportQualifier::Unqualified;
        let mut ambiguous = a.evidence.make_mut().modules[1].clone();
        ambiguous.unit = "another-unit".into();
        a.evidence.make_mut().modules.push(ambiguous);
        assert!(a.evidence.valid(&a.target_source));
        let selected = select_context_records(scratch.path(), vec![a, b], &empty);
        assert_eq!(selected.by_owner.len(), 1);
        assert!(selected.by_owner.contains_key(&("u".into(), "B".into())));
    }

    fn store_fixture(root: &Path, record: &Record, name: &str) {
        let producer = root.join(RECORD_DIR).join(sha(b"endpoint"));
        fs::create_dir_all(&producer).unwrap();
        let dir = root_shard(&producer, &selected_record_root(record).unwrap());
        let record = record.with_original_at(record.original(), &producer);
        shared_evidence::publish(&producer, &record.evidence).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(format!("{name}.cbor")),
            encode_record(&record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn ordinary_cache_offer_admits_a_deterministic_owner_subset_with_original_proofs() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let records = ["A", "B", "C"]
            .into_iter()
            .map(|module| candidate_fixture(sources.path(), module))
            .collect::<Vec<_>>();
        for (index, record) in records.iter().enumerate() {
            store_fixture(cache.path(), record, &format!("candidate-{index}"));
        }
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let include = records[0].include.clone();
        let limits = CacheOfferLimits {
            owners: 2,
            payload_bytes: PAYLOAD_LIMIT as u64,
        };
        let first = ordinary_records_with_limits(b"endpoint", &include, false, limits).unwrap();
        let second = ordinary_records_with_limits(b"endpoint", &include, false, limits).unwrap();
        let names = |offer: &CacheOffer| {
            offer
                .records
                .iter()
                .map(|record| record.module.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&first), vec!["A".to_owned(), "B".to_owned()]);
        assert_eq!(names(&second), vec!["A".to_owned(), "B".to_owned()]);
        assert_eq!(first.diagnostics.count(CacheOfferOmission::OwnerLimit), 1);

        let selected =
            select_records_inner(b"endpoint", &include, scratch.path(), first.records, None)
                .unwrap();
        assert_eq!(
            selected.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "A".into()), ("u".into(), "B".into())]
        );
        for record in &records[..2] {
            let bundle = &selected.by_owner[&(record.unit.clone(), record.module.clone())];
            assert_eq!(bundle.product.bytes(), record.verified().product_bytes());
            assert_eq!(
                bundle.original_module_interface,
                *record.verified().module_interface()
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn ordinary_cache_offer_skips_an_unfittable_owner_and_admits_a_later_small_record() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let small = candidate_fixture(sources.path(), "B");
        store_fixture(cache.path(), &small, "small");
        let producer = cache.path().join(RECORD_DIR).join(sha(b"endpoint"));
        let shard = root_shard(&producer, &selected_record_root(&small).unwrap());
        let small_path = shard.join("small.cbor");
        let small_original = small.verified();
        let small_payload = read_header(&mut fs::File::open(small_path).unwrap())
            .unwrap()
            .payload_len
            + (small_original.product_bytes().len()
                + small_original.interface_bytes().len()
                + small_original.certification_bytes().len()
                + small_original.package_imports_bytes().len()
                + shared_evidence::encode_evidence(&small.evidence)
                    .unwrap()
                    .1
                    .len()) as u64;
        let mut large = candidate_fixture(sources.path(), "A");
        large.target_source = "x".repeat(usize::try_from(small_payload).unwrap());
        large.evidence.make_mut().sources[0].sha256 = sha(large.target_source.as_bytes());
        large.data.evidence = large.evidence.reference().unwrap().clone();
        store_fixture(cache.path(), &large, "large");
        assert!(
            read_header(&mut fs::File::open(shard.join("large.cbor")).unwrap())
                .unwrap()
                .payload_len
                > small_payload
        );
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let offer = ordinary_records_with_limits(
            b"endpoint",
            &small.include,
            false,
            CacheOfferLimits {
                owners: 2,
                payload_bytes: small_payload,
            },
        )
        .unwrap();
        assert_eq!(offer.records.len(), 1);
        assert_eq!(offer.records[0].module, "B");
        assert_eq!(offer.diagnostics.count(CacheOfferOmission::ReadBudget), 1);
        let short = ordinary_records_with_limits(
            b"endpoint",
            &small.include,
            false,
            CacheOfferLimits {
                owners: 2,
                payload_bytes: small_payload - 1,
            },
        )
        .unwrap();
        assert!(short.records.is_empty());
        assert_eq!(short.diagnostics.count(CacheOfferOmission::ReadBudget), 2);
    }

    #[test]
    #[serial_test::serial]
    fn ordinary_cache_offer_keeps_independent_proof_when_a_selected_owner_lacks_closure() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut dependent = candidate_fixture(sources.path(), "A");
        let independent = candidate_fixture(sources.path(), "B");
        let beyond_limit = candidate_fixture(sources.path(), "C");
        dependent.reissue(Some(BTreeMap::from([(
            ("u".to_owned(), "Missing".to_owned()),
            [0x55; 32],
        )])));
        let mut importer = candidate_fixture(sources.path(), "Importer");
        import_candidate(&mut importer, &dependent);
        let select = |context: &ExactCandidateContext| {
            select_context_records(
                scratch.path(),
                vec![dependent.clone(), independent.clone(), importer.clone()],
                context,
            )
        };
        let contextual = select(&ExactCandidateContext::new(
            BTreeSet::new(),
            BTreeSet::new(),
        ));
        assert_eq!(
            contextual.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "B".into())],
            "an importer cannot outlive a candidate rejected by canonical closure",
        );
        let complete =
            ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new()).with_interface_seals(
                BTreeMap::from([(("u".to_owned(), "Missing".to_owned()), [0x55; 32])]),
            );
        assert_eq!(
            select(&complete)
                .by_owner
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec![
                ("u".into(), "A".into()),
                ("u".into(), "B".into()),
                ("u".into(), "Importer".into()),
            ],
        );
        for (index, record) in [&dependent, &independent, &beyond_limit]
            .into_iter()
            .enumerate()
        {
            store_fixture(cache.path(), record, &format!("candidate-{index}"));
        }
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let include = dependent.include.clone();
        let offer = ordinary_records_with_limits(
            b"endpoint",
            &include,
            false,
            CacheOfferLimits {
                owners: 2,
                payload_bytes: PAYLOAD_LIMIT as u64,
            },
        )
        .unwrap();
        assert_eq!(
            offer
                .records
                .iter()
                .map(|record| record.module.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "B"]
        );
        let selected =
            select_records_inner(b"endpoint", &include, scratch.path(), offer.records, None)
                .unwrap();
        assert_eq!(
            selected.by_owner.keys().cloned().collect::<Vec<_>>(),
            vec![("u".into(), "B".into())]
        );
        assert_eq!(
            selected.by_owner[&("u".into(), "B".into())].product.bytes(),
            independent.verified().product_bytes()
        );
    }

    #[test]
    #[serial_test::serial]
    fn publication_preserves_dependency_products_per_ordered_include_recipe() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let extra = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut importer = candidate_fixture(sources.path(), "Importer");
        let dependency = candidate_fixture(sources.path(), "Dependency");
        import_candidate(&mut importer, &dependency);
        let sources = absolute(sources.path()).unwrap();
        let extra = absolute(extra.path()).unwrap();
        let full = vec![extra.clone(), sources.clone()];
        let narrow = vec![sources.clone()];
        let reversed = vec![sources, extra];
        importer.include = full.clone();
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        importer.reissue(None);
        publish_query_fixture(&importer);
        let mut expected = Vec::new();
        for (include, interface) in [(&full, 0x42), (&narrow, 0x43), (&reversed, 0x44)] {
            let mut record = dependency.clone();
            record.include = include.clone();
            let interface = [interface];
            let issued = issue_fixture_original(
                &record,
                &interface,
                &product_bytes(&record.unit, &record.module, &interface),
                &package_imports(&record.unit, &record.module, &interface),
                None,
            );
            expected.push(issued.owner().module_version.0);
            publish_query_fixture(&record.with_original_at(issued, &record.root));
        }
        let context = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        for (include, version) in [&full, &narrow, &reversed].into_iter().zip(expected) {
            for disjoint in [false, true] {
                let records = ordinary_records(b"endpoint", include, disjoint).unwrap();
                let selected = select_records_inner(
                    b"endpoint",
                    include,
                    scratch.path(),
                    records,
                    disjoint.then_some(&context),
                )
                .unwrap();
                assert_eq!(
                    selected
                        .by_owner
                        .get(&("u".into(), "Dependency".into()))
                        .expect("dependency survives publication under another recipe")
                        .owner
                        .module_version
                        .0,
                    version,
                    "select the dependency from the exact ordered recipe"
                );
                if include == &full {
                    assert!(selected
                        .by_owner
                        .contains_key(&("u".into(), "Importer".into())));
                } else if !disjoint {
                    assert!(!selected
                        .by_owner
                        .contains_key(&("u".into(), "Importer".into())));
                }
            }
        }
        fs::write(&dependency.source, "module Dependency where\nchanged\n").unwrap();
        let records = ordinary_records(b"endpoint", &full, true).unwrap();
        let selected =
            select_records_inner(b"endpoint", &full, scratch.path(), records, Some(&context))
                .unwrap();
        assert!(
            selected.by_owner.is_empty(),
            "changed dependency invalidates its importer"
        );
        let old_namespace = cache.path().join("module-candidates-v11");
        fs::rename(cache.path().join(RECORD_DIR), &old_namespace).unwrap();
        assert!(ordinary_records(b"endpoint", &full, false)
            .unwrap()
            .is_empty());
        assert!(old_namespace.is_dir(), "old records remain on disk");
    }

    #[test]
    #[serial_test::serial]
    fn exact_discovery_crosses_include_recipes_but_refuses_current_shadow() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let extra = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(cache.path(), "Library");
        let source = sources.path().join("Library.hs");
        fs::copy(&record.source, &source).unwrap();
        record.source = absolute(&source).unwrap();
        record.evidence.make_mut().sources[1].path = record.source.clone();
        record.evidence.make_mut().modules[0].source = record.source.clone();
        record.include = vec![absolute(sources.path()).unwrap()];
        record.reissue(None);
        let original_version = record.data.original.module_version;
        store_fixture(cache.path(), &record, "original");
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let include = vec![extra.path().into(), sources.path().into()];
        assert!(ordinary_records(b"endpoint", &include, false)
            .unwrap()
            .is_empty());
        let records = ordinary_records(b"endpoint", &include, true).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].data.original.module_version, original_version);
        let context = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        let selected = select_records_inner(
            b"endpoint",
            &include,
            scratch.path(),
            records,
            Some(&context),
        )
        .unwrap();
        assert_eq!(selected.by_owner.len(), 1);
        assert_eq!(
            selected.by_owner[&("u".into(), "Library".into())]
                .owner
                .module_version
                .0,
            original_version
        );
        // Equal bytes at a newly higher-priority path are a different selection.
        fs::copy(&source, extra.path().join("Library.hs")).unwrap();
        assert!(ordinary_records(b"endpoint", &include, true)
            .unwrap()
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn discovery_requires_matching_header_payload_and_ignores_old_format() {
        let root = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", root.path());
        }
        let dir = fixture_record_dir(root.path());
        for entry in fs::read_dir(&dir).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        let mut framed = encode_record(&record).unwrap();
        *framed.last_mut().unwrap() ^= 1;
        fs::write(dir.join("tampered.cbor"), framed).unwrap();
        assert!(ordinary_records(b"endpoint", &[root.path().into()], true)
            .unwrap()
            .is_empty());
        fs::remove_file(dir.join("tampered.cbor")).unwrap();
        let mut legacy = Vec::new();
        ciborium::ser::into_writer(&record.data, &mut legacy).unwrap();
        fs::write(dir.join("legacy.cbor"), legacy).unwrap();
        assert!(ordinary_records(b"endpoint", &[root.path().into()], true)
            .unwrap()
            .is_empty());
        let payload = shared_evidence::encode_record(&record).unwrap();
        let mut header = RecordHeader::for_record(&record, &payload);
        header.module = "Other".into();
        let header = serde_json::to_vec(&header).unwrap();
        let mut mismatch = RECORD_MAGIC.to_vec();
        mismatch.extend_from_slice(&(header.len() as u32).to_be_bytes());
        mismatch.extend(header);
        mismatch.extend(payload);
        fs::write(dir.join("mismatch.cbor"), mismatch).unwrap();
        assert!(ordinary_records(b"endpoint", &[root.path().into()], true)
            .unwrap()
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn discovery_ignores_inactive_roots_and_flat_layout() {
        let cache = tempfile::tempdir().unwrap();
        let sources = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(sources.path(), "Library");
        record.include = vec![absolute(sources.path()).unwrap()];
        store_fixture(cache.path(), &record, "current");
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let producer = record_dir(b"endpoint");
        for n in 0..600 {
            let shard = root_shard(&producer, &cache.path().join(format!("historical-{n}")));
            fs::create_dir_all(&shard).unwrap();
            fs::write(shard.join("historical.cbor"), b"not decoded").unwrap();
            // Flat V7 and flat V8 records must not participate in discovery.
            fs::write(producer.join(format!("flat-{n}.cbor")), b"not decoded").unwrap();
        }
        let legacy = cache
            .path()
            .join("module-candidates-v7")
            .join(sha(b"endpoint"));
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("legacy.cbor"), encode_record(&record).unwrap()).unwrap();
        let include = vec![sources.path().into(), sources.path().join(".")];
        assert_eq!(
            ordinary_records(b"endpoint", &include, true).unwrap().len(),
            1
        );
    }

    #[test]
    #[serial_test::serial]
    fn active_history_keeps_current_candidate_and_source_refusals() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let current = candidate_fixture(root.path(), "Library");
        let historical = candidate_fixture(root.path(), "Historical");
        let historical_bytes = encode_record(&historical).unwrap();
        let dir = fixture_record_dir(root.path());
        // Historical advice retains its original authenticated producer and
        // product. Its source no longer exists in the current selection.
        fs::remove_file(&historical.source).unwrap();
        for n in 0..600 {
            fs::write(dir.join(format!("historical-{n}.cbor")), &historical_bytes).unwrap();
        }
        for n in 0..32 {
            fs::write(dir.join(format!("malformed-{n}.cbor")), b"not decoded").unwrap();
        }
        assert!(fs::read_dir(&dir).unwrap().count() > 512);
        let selected = select_in(root.path(), scratch.path()).unwrap();
        assert_eq!(selected.by_owner.len(), 1);
        let offered = &selected.by_owner[&("u".into(), "Library".into())];
        assert_eq!(&offered.owner, current.verified().certification().owner());
        assert_eq!(offered.product.bytes(), current.verified().product_bytes());
        assert_eq!(
            fs::read(&offered.iface_path).unwrap(),
            current.verified().interface_bytes()
        );

        let shadow = tempfile::tempdir().unwrap();
        fs::write(shadow.path().join("Library.hs"), "module Library where\n").unwrap();
        assert!(ordinary_records(
            b"endpoint",
            &[shadow.path().into(), root.path().into()],
            true,
        )
        .unwrap()
        .is_empty());
        fs::write(&current.source, "module Library where\nchanged = True\n").unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());
    }

    #[test]
    fn selected_root_requires_original_first_selection_and_unambiguous_source_convention() {
        let root = tempfile::tempdir().unwrap();
        let earlier = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        record.include.insert(0, absolute(earlier.path()).unwrap());
        assert_eq!(selected_record_root(&record), absolute(root.path()));
        fs::copy(&record.source, earlier.path().join("Library.hs")).unwrap();
        assert!(selected_record_root(&record).is_none());
        fs::remove_file(earlier.path().join("Library.hs")).unwrap();
        fs::write(root.path().join("Library.lhs"), b"literate shadow").unwrap();
        assert!(selected_record_root(&record).is_none());
    }

    #[test]
    fn exact_package_edges_require_authenticated_unique_direct_roots() {
        use crate::cache::{ImportQualifier, ModuleImportEvidence, ResolutionEvidence};
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "Library");
        let package = root.path().join("List.hi");
        fs::write(&package, b"package-interface").unwrap();
        let mut sidecar: Value =
            ciborium::de::from_reader(record.verified().package_imports_bytes()).unwrap();
        sidecar.as_array_mut().unwrap()[3] = Value::Array(vec![Value::Array(vec![
            Value::Text("base".into()),
            Value::Text("Data.List".into()),
            Value::Text(package.to_str().unwrap().into()),
            Value::Text(sha(b"package-interface")),
        ])]);
        let mut package_bytes = Vec::new();
        ciborium::ser::into_writer(&sidecar, &mut package_bytes).unwrap();
        record.evidence.make_mut().modules[0]
            .imports
            .push(ModuleImportEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: "Data.List".into(),
                boot: false,
                selected: None,
            });
        record
            .evidence
            .make_mut()
            .resolutions
            .push(ResolutionEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: "Data.List".into(),
                boot: false,
                selected: None,
                candidates: vec![root.path().join("Data/List.hs")],
            });
        let without_package = record.clone();
        let initial = record.verified();
        let original = issue_fixture_original(
            &record,
            initial.interface_bytes(),
            initial.product_bytes(),
            &package_bytes,
            None,
        );
        let interface_sha256 = original.owner().skinny_iface_sha256;
        let package_root = tempfile::tempdir().unwrap();
        record = record.with_original_at(original, package_root.path());
        let empty = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        assert_eq!(
            select_context_records(scratch.path(), vec![record.clone()], &empty)
                .by_owner
                .len(),
            1
        );
        fs::write(&package, b"changed package").unwrap();
        assert!(select_context_records(scratch.path(), vec![record], &empty)
            .by_owner
            .is_empty());
        fs::write(&package, b"package-interface").unwrap();
        assert!(
            select_context_records(scratch.path(), vec![without_package], &empty)
                .by_owner
                .is_empty()
        );
        let rows = sidecar.as_array_mut().unwrap()[3].as_array_mut().unwrap();
        let mut other = rows[0].clone();
        other.as_array_mut().unwrap()[0] = Value::Text("other".into());
        rows.push(other);
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&sidecar, &mut bytes).unwrap();
        let roots = crate::recovery_artifacts::validate_package_import_evidence_with_validation(
            &bytes,
            "u",
            "Library",
            &interface_sha256,
            Path::new("packages"),
            &mut crate::recovery_artifacts::PackageInterfaceValidation::default(),
        )
        .unwrap();
        let mut edge = ModuleImportEvidence {
            qualifier: ImportQualifier::Unqualified,
            module: "Data.List".into(),
            boot: false,
            selected: None,
        };
        assert!(!package_edge_matches(&edge, &roots));
        edge.qualifier = ImportQualifier::OtherUnit("base".into());
        assert!(package_edge_matches(&edge, &roots));
        edge.qualifier = ImportQualifier::ThisUnit("base".into());
        assert!(!package_edge_matches(&edge, &roots));
        sidecar.as_array_mut().unwrap()[4] = Value::Array(vec![Value::Array(vec![
            Value::Text("primitive".into()),
            Value::Text("ghc-prim".into()),
            Value::Text("GHC.Prim".into()),
        ])]);
        bytes.clear();
        ciborium::ser::into_writer(&sidecar, &mut bytes).unwrap();
        let roots = crate::recovery_artifacts::validate_package_import_evidence_with_validation(
            &bytes,
            "u",
            "Library",
            &interface_sha256,
            Path::new("packages"),
            &mut crate::recovery_artifacts::PackageInterfaceValidation::default(),
        )
        .unwrap();
        edge.module = "GHC.Prim".into();
        edge.qualifier = ImportQualifier::OtherUnit("ghc-prim".into());
        assert!(package_edge_matches(&edge, &roots));
        edge.qualifier = ImportQualifier::OtherUnit("other".into());
        assert!(!package_edge_matches(&edge, &roots));
    }

    #[test]
    fn generation_bound_products_are_not_ordinary_source_products() {
        use tidepool_repr::execution_schema::{testing, GlobalDecl};
        let mut wire = testing::wire_program();
        wire.globals.push(GlobalDecl {
            identity: testing::identity("Val", "retained"),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: Some(7),
        });
        let group = testing::projected_group(wire, 0).unwrap();
        let product = RawModuleProduct {
            unit: "fixture".into(),
            module: "Fixture".into(),
            interface: vec![0x42],
            groups: vec![group],
        };
        assert!(generation_dependent(&product));
    }

    #[test]
    fn durable_old_record_and_unrelated_product_rows_are_not_offered() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let mut record = candidate_fixture(root.path(), "A");
        let path = fixture_record_dir(root.path()).join("stale.cbor");
        record.data.version = RECORD_VERSION - 1;
        fs::write(&path, encode_record(&record).unwrap()).unwrap();
        assert!(read_record_path(&path).is_none());
        // Check the singleton parser independently so a stale header cannot
        // be the reason a second unrelated owner was refused.
        let original = record.verified();
        assert!(CandidateProduct::decode(original.product_bytes().to_vec()).is_some());
        let mut value: Value = ciborium::de::from_reader(original.product_bytes()).unwrap();
        let extra: Value =
            ciborium::de::from_reader(product_bytes("u", "Hidden", &[0x42]).as_slice()).unwrap();
        value.as_array_mut().unwrap()[2]
            .as_array_mut()
            .unwrap()
            .push(extra.as_array().unwrap()[2].as_array().unwrap()[0].clone());
        let mut invalid = Vec::new();
        ciborium::ser::into_writer(&value, &mut invalid).unwrap();
        assert!(CandidateProduct::decode(invalid.clone()).is_none());
        let context = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        record.data.version = RECORD_VERSION;
        assert_eq!(
            select_context_records(scratch.path(), vec![record.clone()], &context)
                .by_owner
                .len(),
            1
        );
        record.data.original.product_sha256 = Sha256::digest(&invalid).into();
        assert!(
            select_context_records(scratch.path(), vec![record], &context)
                .by_owner
                .is_empty()
        );
    }

    fn select_in(root: &Path, scratch: &Path) -> Option<CandidateSet> {
        // The cache path is process-global; serialize this module's tests.
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", root);
        }
        select_configured(b"endpoint", &[root.into()], scratch)
            .expect("ordinary candidate selection should read the configured cache")
    }

    #[test]
    #[serial_test::serial]
    fn cold_store_still_offers_empty_manifest_for_product_emission() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let selected = select_in(root.path(), scratch.path()).unwrap();
        assert!(selected.by_owner.is_empty());
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let manifest_path = selected
            .materialize(&mut resources)
            .unwrap()
            .expect("bounded fixture");
        let manifest = fs::read(&manifest_path).unwrap();
        let Value::Array(fields) =
            ciborium::de::from_reader::<Value, _>(manifest.as_slice()).unwrap()
        else {
            panic!("candidate manifest envelope")
        };
        assert_eq!(fields[0].as_text(), Some("TPMCAN"));
        assert_eq!(fields[1].as_text(), Some("12"));
        assert_eq!(fields.len(), 8);
        assert_eq!(fields[2], Value::Array(vec![]));
        assert_eq!(fields[3], Value::Array(vec![]));
        assert_eq!(fields[4], Value::Array(vec![]));
        assert_eq!(
            fields[5],
            Value::Array(vec![Value::Array(vec![]), Value::Array(vec![])])
        );
    }

    #[test]
    #[serial_test::serial]
    fn source_boot_witness_survives_selection_and_invalidates_ordinary_product() {
        use crate::cache::{ImportQualifier, ModuleImportEvidence, ResolutionEvidence};
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let source = root.path().join("CacheOdd.hs");
        let boot = root.path().join("CacheEven.hs-boot");
        fs::write(
            &source,
            "module CacheOdd where\nimport {-# SOURCE #-} CacheEven\n",
        )
        .unwrap();
        let boot_bytes = b"module CacheEven where\neven' :: Int -> Bool\n";
        fs::write(&boot, boot_bytes).unwrap();
        write_record(
            root.path(),
            &source,
            "u",
            "CacheOdd",
            &[0x42],
            product_bytes("u", "CacheOdd", &[0x42]),
        );
        let record_path = fs::read_dir(fixture_record_dir(root.path()))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut record = read_record_path(&record_path).unwrap();
        let boot = fs::canonicalize(boot).unwrap();
        record.evidence.make_mut().sources.push(SourceEvidence {
            path: boot.clone(),
            sha256: digest(boot_bytes),
        });
        record.evidence.make_mut().modules[0]
            .imports
            .push(ModuleImportEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: "CacheEven".into(),
                boot: true,
                selected: Some(boot.clone()),
            });
        record.evidence.make_mut().modules.push(ModuleEvidence {
            unit: "u".into(),
            module: "CacheEven".into(),
            boot: true,
            source: boot.clone(),
            imports: vec![],
            product: ProductAvailability::Boot,
        });
        record
            .evidence
            .make_mut()
            .resolutions
            .push(ResolutionEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: "CacheEven".into(),
                boot: true,
                selected: Some(boot.clone()),
                candidates: vec![boot.clone()],
            });
        assert!(record.evidence.valid(&record.target_source));
        shared_evidence::publish(
            record_path.parent().unwrap().parent().unwrap(),
            &record.evidence,
        )
        .unwrap();
        fs::write(&record_path, encode_record(&record).unwrap()).unwrap();
        let exact_record = read_record_path(&record_path).unwrap();
        let empty = ExactCandidateContext::new(BTreeSet::new(), BTreeSet::new());
        assert!(
            select_context_records(scratch.path(), vec![exact_record], &empty)
                .by_owner
                .is_empty()
        );
        let selected = select_in(root.path(), scratch.path()).unwrap();
        assert_eq!(selected.by_owner.len(), 1);
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let manifest_path = selected
            .materialize(&mut resources)
            .unwrap()
            .expect("bounded fixture");
        let manifest: Value =
            ciborium::de::from_reader(fs::read(&manifest_path).unwrap().as_slice()).unwrap();
        let fields = manifest.as_array().unwrap();
        let candidate = fields[4].as_array().unwrap()[0].as_array().unwrap();
        let imported = candidate[9].as_array().unwrap()[0].as_array().unwrap();
        assert_eq!(imported[1].as_text(), Some("CacheEven"));
        assert_eq!(imported[2], Value::Bool(true));
        assert_eq!(imported[3].as_text(), boot.to_str());
        // The defining ordinary source is unchanged. Its consumed boot input
        // must still invalidate the durable product before compiler admission.
        fs::write(&boot, b"module CacheEven where\neven' :: Bool -> Bool\n").unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());
        fs::write(&boot, boot_bytes).unwrap();
        assert_eq!(
            select_in(root.path(), scratch.path())
                .unwrap()
                .by_owner
                .len(),
            1
        );
        fs::remove_file(&boot).unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn selection_rejects_changed_source_and_corrupt_product_pair() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let source = root.path().join("Library.hs");
        fs::write(&source, "module Library where").unwrap();
        write_record(
            root.path(),
            &source,
            "u",
            "Library",
            &[0x42],
            product_bytes("u", "Library", &[0x42]),
        );
        fs::write(&source, "module Library where\nchanged").unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());

        fs::write(&source, "module Library where").unwrap();
        assert_eq!(
            select_in(root.path(), scratch.path())
                .unwrap()
                .by_owner
                .len(),
            1
        );
        let path = fs::read_dir(fixture_record_dir(root.path()))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut record = read_record_path(&path).unwrap();
        record.data.original.product_bytes += 1;
        fs::write(path, encode_record(&record).unwrap()).unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn selection_rejects_mispaired_package_import_witness() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let source = root.path().join("Library.hs");
        fs::write(&source, "module Library where").unwrap();
        write_record(
            root.path(),
            &source,
            "u",
            "Library",
            &[0x42],
            product_bytes("u", "Library", &[0x42]),
        );
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", root.path());
        }
        let dir = fixture_record_dir(root.path());
        let path = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        let record = read_record_path(&path).unwrap();
        assert_eq!(
            select_in(root.path(), scratch.path())
                .unwrap()
                .by_owner
                .len(),
            1
        );
        let packages = record.verified().package_imports_path().to_owned();
        fs::write(packages, package_imports("u", "Other", &[0x42])).unwrap();
        assert!(select_in(root.path(), scratch.path())
            .unwrap()
            .by_owner
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn publish_and_select_accept_canonical_equivalent_source_paths() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("nested")).unwrap();
        let source = root.path().join("Library.hs");
        fs::write(&source, "module Library where").unwrap();
        write_record(
            root.path(),
            &source,
            "u",
            "Library",
            &[0x42],
            product_bytes("u", "Library", &[0x42]),
        );
        let dir = fixture_record_dir(root.path());
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let mut record: Record = read_record_path(&path).unwrap();
        fs::remove_file(path).unwrap();
        let equivalent = root.path().join("nested/../Library.hs");
        record.evidence.make_mut().sources[1].path = equivalent.clone();
        record.evidence.make_mut().modules[0].source = equivalent;
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            record.verified().product_bytes(),
            &package_bundle("u", "Library", &[0x42]),
        )
        .unwrap();
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", root.path());
        }
        let include = [root.path().into()];
        let certified = [record.original()];
        let (_, publication) = prepare_publication(
            b"endpoint",
            &include,
            &record.evidence,
            parsed,
            &record.target_source,
            CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&certified),
        )
        .unwrap();
        publish_prepared(publication).unwrap();
        let selected = select_in(root.path(), scratch.path()).unwrap();
        assert!(selected
            .by_owner
            .contains_key(&("u".into(), "Library".into())));
    }

    #[test]
    #[serial_test::serial]
    fn discovery_selects_one_intact_duplicate_record_per_owner() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let source = root.path().join("Library.hs");
        fs::write(&source, "module Library where").unwrap();
        write_record(
            root.path(),
            &source,
            "u",
            "Library",
            &[0x42],
            product_bytes("u", "Library", &[0x42]),
        );
        let dir = fixture_record_dir(root.path());
        let original = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        fs::copy(original, dir.join("duplicate.cbor")).unwrap();
        assert_eq!(
            select_in(root.path(), scratch.path())
                .unwrap()
                .by_owner
                .len(),
            1
        );
    }

    #[test]
    fn candidate_manifest_encoding_obeys_exact_byte_bound() {
        // For this length CBOR's byte-string header occupies five bytes.
        // Exercise the encoder directly: malformed candidate owners are omitted
        // during selection and cannot establish an oversized manifest premise.
        for (payload_bytes, accepted) in [
            (MANIFEST_LIMIT - 6, true),
            (MANIFEST_LIMIT - 5, true),
            (MANIFEST_LIMIT - 4, false),
        ] {
            let value = Value::Bytes(vec![0; payload_bytes]);
            let encoded = encode_candidate_manifest(&value);
            assert_eq!(encoded.is_some(), accepted);
            if let Some(encoded) = encoded {
                assert_eq!(encoded.len(), payload_bytes + 5);
                let decoded: Value = ciborium::de::from_reader(encoded.as_slice()).unwrap();
                assert_eq!(decoded, value);
            }
        }
    }

    const QUERY_OWNER_COUNT: usize = 4;

    #[derive(Clone, Debug)]
    enum CatalogOp {
        Offer(u8, u8),
        Remove(u8),
        Query(u8),
    }

    fn catalog_operation() -> impl Strategy<Value = CatalogOp> {
        prop_oneof![
            3 => (0u8..QUERY_OWNER_COUNT as u8, 0u8..2)
                .prop_map(|(owner, revision)| CatalogOp::Offer(owner, revision)),
            2 => (0u8..QUERY_OWNER_COUNT as u8).prop_map(CatalogOp::Remove),
            3 => (0u8..(1 << QUERY_OWNER_COUNT)).prop_map(CatalogOp::Query),
        ]
    }

    fn catalog_history() -> impl Strategy<Value = Vec<CatalogOp>> {
        prop_oneof![
            prop::collection::vec(catalog_operation(), 1..25),
            targeted_catalog_history(),
        ]
    }

    fn targeted_catalog_history() -> impl Strategy<Value = Vec<CatalogOp>> {
        (
            prop::collection::vec(catalog_operation(), 0..5),
            prop::collection::vec(catalog_operation(), 0..5),
        )
            .prop_map(|(mut prefix, suffix)| {
                prefix.extend([
                    CatalogOp::Offer(0, 0),
                    CatalogOp::Query(0b0001), // warm the same root before replacement
                    CatalogOp::Offer(0, 1),   // same path and size, new source identity
                    CatalogOp::Query(0b0001),
                    CatalogOp::Offer(0, 1), // identical reoffer
                    CatalogOp::Remove(0),
                    CatalogOp::Query(0b0001), // deleted source leaves no query result
                    CatalogOp::Offer(0, 0),   // recreate and publish the original version
                    CatalogOp::Query(0b0001),
                    CatalogOp::Offer(2, 0),
                    CatalogOp::Query(0b0101), // sparse roots return a sparse owner set
                    CatalogOp::Remove(1),
                    CatalogOp::Query(0b0010), // absent root remains empty
                    CatalogOp::Offer(1, 0),
                    CatalogOp::Query(0b0011),
                ]);
                prefix.extend(suffix);
                prefix
            })
    }

    fn query_source(module: &str, revision: u8) -> Vec<u8> {
        format!("module {module} where\n-- revision {revision:02}\n").into_bytes()
    }

    fn query_fixture_record(root: &Path, module: &str, revision: u8) -> Record {
        let source = root.join(format!("{module}.hs"));
        fs::write(&source, query_source(module, revision)).unwrap();
        let interface = format!("u:{module}").into_bytes();
        write_record(
            root,
            &source,
            "u",
            module,
            &interface,
            product_bytes("u", module, &interface),
        )
    }

    fn prepare_query_fixture(record: &Record) -> PreparedPublication<'_> {
        let certified = record.original();
        let parsed = crate::certified_products::ParsedModuleProducts::decode(
            certified.product_bytes(),
            &package_bundle_with_sidecars(vec![(
                record.unit.clone(),
                record.module.clone(),
                certified.package_imports_bytes().to_vec(),
            )]),
        )
        .unwrap();
        let (_, prepared) = prepare_publication(
            &record.endpoint,
            &record.include,
            &record.evidence,
            parsed,
            &record.target_source,
            CandidateVersionOrigin::Ordinary,
            CurrentProducts::fixture(&[certified]),
        )
        .unwrap();
        assert_eq!(prepared.cohort.records().len(), 1);
        prepared
    }

    fn publish_query_fixture(record: &Record) {
        publish_prepared(prepare_query_fixture(record)).unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn candidate_record_reopens_an_exact_original_reference_and_refuses_missing_evidence() {
        let sources = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let record = query_fixture_record(sources.path(), "Library", 0);
        std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        publish_query_fixture(&record);
        let acquire = || {
            select_configured(&record.endpoint, &record.include, scratch.path())
                .unwrap()
                .expect("candidate manifest within budget")
        };
        let offered = acquire();
        assert_eq!(offered.by_owner.len(), 1);
        let current = &offered.by_owner[&(record.unit.clone(), record.module.clone())];
        let producer = record_dir(&record.endpoint);
        let dir = root_shard(&producer, &record.include[0]);
        let mut records = fs::read_dir(dir).unwrap();
        let path = records.next().unwrap().unwrap().path();
        assert!(records.next().is_none());
        let mut file = fs::File::open(path).unwrap();
        let header = read_header(&mut file).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(header.payload_sha256, sha(&bytes));
        let Value::Map(fields) = ciborium::de::from_reader(bytes.as_slice()).unwrap() else {
            panic!("candidate map")
        };
        assert!(
            fields.iter().all(|(name, _)| !matches!(
                name.as_text(),
                Some("products" | "package_imports" | "interface" | "original_certification")
            )),
            "lookup rows cannot own a second copy of the native delivery"
        );
        let reference = fields
            .into_iter()
            .find(|(name, _)| name.as_text() == Some("original"))
            .unwrap()
            .1;
        let reference: crate::recovery_artifacts::RecoveryArtifactRef =
            reference.deserialized().unwrap();
        let verified =
            crate::recovery_artifacts::verify_materialized_ref(&producer, &reference).unwrap();
        assert_eq!(verified.product_bytes(), current.product.bytes());
        assert_eq!(
            verified.certification_bytes(),
            current.product.census_bytes().as_ref()
        );
        assert_eq!(
            verified.module_interface(),
            &current.original_module_interface
        );
        fs::remove_file(producer.join(reference.header_path())).unwrap();
        assert!(acquire().by_owner.is_empty());
        assert_eq!(
            verified.certification_bytes(),
            current.product.census_bytes().as_ref()
        );
    }

    fn package_candidate(source: &Path, holding: &Path, module: &str, bytes: &[u8]) -> Record {
        let fixture = candidate_fixture(source, module);
        let seal: [u8; 32] = Sha256::digest(bytes).into();
        let path = source.join("Library.hi");
        fs::write(&path, bytes).unwrap();
        let raw = fixture.verified();
        let packages = package_imports_with_roots(
            &fixture.unit,
            &fixture.module,
            raw.interface_bytes(),
            vec![Value::Array(vec![
                Value::Text("package".into()),
                Value::Text("Package.Module".into()),
                Value::Text(path.to_string_lossy().into_owned()),
                Value::Text(hex(&seal)),
            ])],
        );
        let original = issue_fixture_original(
            &fixture,
            raw.interface_bytes(),
            raw.product_bytes(),
            &packages,
            None,
        );
        fixture.with_original_at(original, holding)
    }

    #[test]
    #[serial_test::serial]
    fn stale_package_observations_cannot_veto_an_independent_current_candidate() {
        let source = tempfile::tempdir().unwrap();
        let holding = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        let select = || {
            let scratch = tempfile::tempdir().unwrap();
            let offer = select_configured(b"endpoint", &[source.path().into()], scratch.path())
                .unwrap()
                .unwrap();
            offer
                .by_owner
                .keys()
                .map(|(_, module)| module.clone())
                .collect::<Vec<_>>()
        };
        let earlier = package_candidate(source.path(), holding.path(), "Alpha", b"old package");
        publish_query_fixture(&earlier);
        assert_eq!(select(), ["Alpha"]);
        let later = package_candidate(source.path(), holding.path(), "Beta", b"new package");
        publish_query_fixture(&later);
        assert_eq!(
            ordinary_records(b"endpoint", &later.include, false)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(select(), ["Beta"]);
        fs::write(source.path().join("Library.hi"), b"old package").unwrap();
        assert_eq!(select(), ["Alpha"]);
        fs::remove_file(source.path().join("Library.hi")).unwrap();
        assert!(select().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn optional_package_custody_publication_preserves_refusal_and_cancellation_policy() {
        use tidepool_extract_cmd::{
            with_compiler_transaction_cancellable, CompilerTransactionCancellation,
            CompilerTransactionClose,
        };

        let source = tempfile::tempdir().unwrap();
        let holding = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let bytes = b"package interface custody";
        let record = package_candidate(source.path(), holding.path(), "PackageConsumer", bytes);
        let seal: [u8; 32] = Sha256::digest(bytes).into();
        let package = &record.data.original.module_interface.package_interfaces[0];
        assert_eq!(package.sha256, seal);
        std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", target.path());
        let root = record_dir(&record.endpoint);
        let destination = root.join(&package.path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, b"changed existing cache artifact").unwrap();
        let offered = || ordinary_records(&record.endpoint, &record.include, false).unwrap();
        publish_query_fixture(&record);
        assert!(
            offered().is_empty(),
            "an optional write refusal must withhold the lookup row"
        );
        assert_eq!(
            fs::read(&destination).unwrap(),
            b"changed existing cache artifact"
        );
        let cancellation = CompilerTransactionCancellation::new();
        let stop = cancellation.clone();
        let prepared = prepare_query_fixture(&record);
        let result = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || {
                stop.cancel();
                publish_prepared(prepared)
            },
        );
        assert_eq!(
            result.action.unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );
        assert_eq!(result.close, CompilerTransactionClose::NotStarted);
        assert!(offered().is_empty());
        fs::remove_file(&destination).unwrap();
        publish_query_fixture(&record);
        assert_eq!(offered().len(), 1);
        assert_eq!(fs::read(destination).unwrap(), bytes);
    }

    #[test]
    #[serial_test::serial]
    fn publication_cancellation_refuses_interface_and_final_handoff_without_removing_written_records(
    ) {
        use publication_observer::Stage;
        use tidepool_extract_cmd::{
            with_compiler_transaction_cancellable, CompilerTransactionCancellation,
            CompilerTransactionClose,
        };
        for stage in [
            Stage::BeforeOwner,
            Stage::BeforeDependencies,
            Stage::BeforeRecord,
            Stage::Completed,
        ] {
            let root = tempfile::tempdir().unwrap();
            let record = query_fixture_record(root.path(), "Library", 0);
            for entry in fs::read_dir(fixture_record_dir(root.path())).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            unsafe {
                std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", root.path());
            }
            let cancellation = CompilerTransactionCancellation::new();
            let stop = cancellation.clone();
            let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let observed = reached.clone();
            let spawns = tidepool_extract_cmd::extract_spawn_count();
            let expected_stage = stage.clone();
            let result = publication_observer::with_observer(
                move |actual| {
                    if actual == expected_stage {
                        observed.store(true, std::sync::atomic::Ordering::SeqCst);
                        stop.cancel();
                    }
                },
                || {
                    with_compiler_transaction_cancellable(
                        cancellation,
                        |_| {},
                        || publish_prepared(prepare_query_fixture(&record)),
                    )
                },
            );
            assert!(reached.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(
                result.action.unwrap_err().kind(),
                std::io::ErrorKind::Interrupted
            );
            assert_eq!(result.close, CompilerTransactionClose::NotStarted);
            let written = fs::read_dir(fixture_record_dir(root.path()))
                .unwrap()
                .map(|entry| read_record_path(&entry.unwrap().path()).unwrap())
                .collect::<Vec<_>>();
            if stage == Stage::Completed {
                assert_eq!(
                    written.len(),
                    1,
                    "final cancellation preserves the atomic write"
                );
                assert_eq!(written[0].data.original, record.data.original);
                assert_eq!(
                    written[0].verified().product_bytes(),
                    record.verified().product_bytes()
                );
            } else {
                assert!(
                    written.is_empty(),
                    "interrupted interface materialization publishes no record"
                );
            }
            publish_query_fixture(&record);
            assert_eq!(
                fs::read_dir(fixture_record_dir(root.path()))
                    .unwrap()
                    .count(),
                1
            );
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                spawns,
                "publication retry must not rerun the physical compiler request"
            );
        }
    }

    #[derive(Clone, Copy, Debug, Default)]
    struct CatalogCoverage {
        offers: usize,
        replacements: usize,
        identical_reoffers: usize,
        removes: usize,
        absent_removes: usize,
        reoffers_after_remove: usize,
        queries: usize,
        sparse_queries: usize,
        empty_queries: usize,
        warm_mutations: usize,
    }

    impl CatalogCoverage {
        fn accumulate(&mut self, other: Self) {
            self.offers += other.offers;
            self.replacements += other.replacements;
            self.identical_reoffers += other.identical_reoffers;
            self.removes += other.removes;
            self.absent_removes += other.absent_removes;
            self.reoffers_after_remove += other.reoffers_after_remove;
            self.queries += other.queries;
            self.sparse_queries += other.sparse_queries;
            self.empty_queries += other.empty_queries;
            self.warm_mutations += other.warm_mutations;
        }
    }

    fn catalog_config() -> Config {
        let mut config = Config::default();
        if std::env::var_os("PROPTEST_CASES").is_none() {
            config.cases = 64;
        }
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        config
    }

    fn query_catalog(
        roots: &[tempfile::TempDir],
        variants: &[Vec<Record>],
        model: &[(usize, u8)],
        mask: u8,
    ) -> Result<(), TestCaseError> {
        // Candidate discovery is advisory. The fixture pool is valid, unique,
        // and below the offer budgets; final product admission is outside this
        // query oracle.
        let include = roots
            .iter()
            .enumerate()
            .filter(|(owner, _)| mask & (1u8 << *owner) != 0)
            .map(|(_, root)| root.path().to_path_buf())
            .collect::<Vec<_>>();
        let offer = ordinary_records_with_limits(
            b"endpoint",
            &include,
            true,
            CacheOfferLimits {
                owners: CANDIDATE_LIMIT,
                payload_bytes: PAYLOAD_LIMIT as u64,
            },
        )
        .expect("active temporary root shards are readable");
        prop_assert_eq!(offer.diagnostics.total(), 0);

        let mut expected = model
            .iter()
            .filter(|(owner, _)| mask & (1u8 << *owner) != 0)
            .map(|(owner, revision)| &variants[*owner][*revision as usize])
            .collect::<Vec<_>>();
        expected
            .sort_by(|left, right| (&left.unit, &left.module).cmp(&(&right.unit, &right.module)));
        let mut actual = offer.records.iter().collect::<Vec<_>>();
        actual.sort_by(|left, right| (&left.unit, &left.module).cmp(&(&right.unit, &right.module)));
        prop_assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.into_iter().zip(expected) {
            prop_assert_eq!(
                (&actual.unit, &actual.module),
                (&expected.unit, &expected.module)
            );
            prop_assert_eq!(&actual.source, &expected.source);
            prop_assert_eq!(&actual.source_sha256, &expected.source_sha256);
            prop_assert_eq!(&actual.data.original, &expected.data.original);
        }
        Ok(())
    }

    fn catalog_history_coverage(ops: &[CatalogOp]) -> CatalogCoverage {
        let mut model = Vec::<(usize, u8)>::new();
        let mut ever_offered = [false; QUERY_OWNER_COUNT];
        let mut covered = CatalogCoverage::default();
        let mut previous_was_query = false;
        for op in ops {
            match *op {
                CatalogOp::Offer(owner, revision) => {
                    let owner = owner as usize;
                    if previous_was_query {
                        covered.warm_mutations += 1;
                    }
                    match model.iter_mut().find(|(existing, _)| *existing == owner) {
                        Some((_, current)) if *current == revision => {
                            covered.identical_reoffers += 1;
                        }
                        Some((_, current)) => {
                            covered.replacements += 1;
                            *current = revision;
                        }
                        None => {
                            if ever_offered[owner] {
                                covered.reoffers_after_remove += 1;
                            }
                            model.push((owner, revision));
                        }
                    }
                    ever_offered[owner] = true;
                    covered.offers += 1;
                    previous_was_query = false;
                }
                CatalogOp::Remove(owner) => {
                    let owner = owner as usize;
                    if previous_was_query {
                        covered.warm_mutations += 1;
                    }
                    if let Some(position) =
                        model.iter().position(|(existing, _)| *existing == owner)
                    {
                        model.remove(position);
                        covered.removes += 1;
                    } else {
                        covered.absent_removes += 1;
                    }
                    previous_was_query = false;
                }
                CatalogOp::Query(mask) => {
                    if mask.count_ones() < QUERY_OWNER_COUNT as u32 {
                        covered.sparse_queries += 1;
                    }
                    if model.iter().all(|(owner, _)| mask & (1u8 << *owner) == 0) {
                        covered.empty_queries += 1;
                    }
                    covered.queries += 1;
                    previous_was_query = true;
                }
            }
        }
        covered
    }

    fn replay_catalog_history(
        cache: &Path,
        roots: &[tempfile::TempDir],
        variants: &[Vec<Record>],
        ops: &[CatalogOp],
    ) -> Result<CatalogCoverage, TestCaseError> {
        fs::remove_dir_all(cache).unwrap();
        fs::create_dir_all(cache).unwrap();
        for (owner, root) in roots.iter().enumerate() {
            let source = root.path().join(format!("CacheOwner{owner}.hs"));
            if source.exists() {
                fs::remove_file(source).unwrap();
            }
        }

        let mut model = Vec::<(usize, u8)>::new();
        let mut ever_offered = [false; QUERY_OWNER_COUNT];
        let mut covered = CatalogCoverage::default();
        let mut previous_was_query = false;
        for op in ops {
            let observation_mask = match *op {
                CatalogOp::Offer(owner, revision) => {
                    let owner = owner as usize;
                    let revision = revision as usize;
                    if previous_was_query {
                        covered.warm_mutations += 1;
                    }
                    match model.iter_mut().find(|(existing, _)| *existing == owner) {
                        Some((_, current)) if *current as usize == revision => {
                            covered.identical_reoffers += 1;
                        }
                        Some((_, current)) => {
                            covered.replacements += 1;
                            *current = revision as u8;
                        }
                        None => {
                            if ever_offered[owner] {
                                covered.reoffers_after_remove += 1;
                            }
                            model.push((owner, revision as u8));
                        }
                    }
                    let record = &variants[owner][revision];
                    fs::write(&record.source, query_source(&record.module, revision as u8))
                        .unwrap();
                    publish_query_fixture(record);
                    ever_offered[owner] = true;
                    covered.offers += 1;
                    1 << owner
                }
                CatalogOp::Remove(owner) => {
                    let owner = owner as usize;
                    if previous_was_query {
                        covered.warm_mutations += 1;
                    }
                    let position = model.iter().position(|(existing, _)| *existing == owner);
                    if let Some(position) = position {
                        model.remove(position);
                        covered.removes += 1;
                    } else {
                        covered.absent_removes += 1;
                    }
                    let source = roots[owner].path().join(format!("CacheOwner{owner}.hs"));
                    if source.exists() {
                        fs::remove_file(source).unwrap();
                    }
                    1 << owner
                }
                CatalogOp::Query(mask) => {
                    if mask.count_ones() < QUERY_OWNER_COUNT as u32 {
                        covered.sparse_queries += 1;
                    }
                    if model.iter().all(|(owner, _)| mask & (1u8 << *owner) == 0) {
                        covered.empty_queries += 1;
                    }
                    mask
                }
            };
            query_catalog(roots, variants, &model, observation_mask)?;
            if matches!(op, CatalogOp::Query(_)) {
                covered.queries += 1;
                previous_was_query = true;
            } else {
                previous_was_query = false;
            }
        }
        Ok(covered)
    }

    #[test]
    #[serial_test::serial]
    fn generated_ordinary_catalog_queries_match_a_vec_full_scan() {
        struct RestoreCache(Option<std::ffi::OsString>);
        impl Drop for RestoreCache {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(value) => unsafe {
                        std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", value)
                    },
                    None => unsafe { std::env::remove_var("TIDEPOOL_COMPILE_CACHE_DIR") },
                }
            }
        }

        let cache = tempfile::tempdir().unwrap();
        let roots = (0..QUERY_OWNER_COUNT)
            .map(|_| tempfile::tempdir().unwrap())
            .collect::<Vec<_>>();
        let _restore = RestoreCache(std::env::var_os("TIDEPOOL_COMPILE_CACHE_DIR"));
        unsafe {
            std::env::set_var("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        }
        let variants = roots
            .iter()
            .enumerate()
            .map(|(owner, root)| {
                let module = format!("CacheOwner{owner}");
                let records = (0..2)
                    .map(|revision| query_fixture_record(root.path(), &module, revision))
                    .collect::<Vec<_>>();
                assert_eq!(records[0].source, records[1].source);
                assert_eq!(
                    fs::metadata(&records[0].source).unwrap().len(),
                    query_source(&module, 0).len() as u64
                );
                assert_eq!(
                    query_source(&module, 0).len(),
                    query_source(&module, 1).len(),
                    "same-key source revisions keep the source size"
                );
                assert_ne!(records[0].source_sha256, records[1].source_sha256);
                records
            })
            .collect::<Vec<_>>();

        // Census only the deterministic history shape here; every production
        // replay stays inside the configured runner so it can shrink and persist.
        let mut support_runner = TestRunner::deterministic();
        let mut support = CatalogCoverage::default();
        for _ in 0..8 {
            let tree = targeted_catalog_history()
                .new_tree(&mut support_runner)
                .unwrap();
            support.accumulate(catalog_history_coverage(&tree.current()));
        }
        assert!(support.replacements >= 8);
        assert!(support.identical_reoffers >= 8);
        assert!(support.removes >= 8);
        assert!(support.reoffers_after_remove >= 8);
        assert!(support.queries >= 32);
        assert!(support.sparse_queries >= 16);
        assert!(support.empty_queries >= 8);
        assert!(support.warm_mutations >= 16);

        let mut config = proptest::test_runner::contextualize_config(catalog_config());
        config.source_file = Some(file!());
        config.test_name = Some(concat!(
            module_path!(),
            "::generated_ordinary_catalog_queries_match_a_vec_full_scan"
        ));
        let mut runner = TestRunner::new(config);
        let observed = std::cell::RefCell::new(CatalogCoverage::default());
        let result = runner.run(&catalog_history(), |ops| {
            observed.borrow_mut().accumulate(replay_catalog_history(
                cache.path(),
                &roots,
                &variants,
                &ops,
            )?);
            Ok(())
        });
        eprintln!(
            "ordinary candidate catalog observations: mixed={:?}, targeted_shape={support:?}",
            *observed.borrow()
        );
        if let Err(error) = result {
            panic!("ordinary candidate catalog property failed: {error}");
        }
    }
}

#[cfg(test)]
#[path = "module_candidates/publication_refusal_tests.rs"]
mod publication_refusal_tests;
