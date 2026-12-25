//! Compiler-owned worlds and their exact cold input owners.

use std::any::Any;

pub(crate) mod native_demand;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tidepool_extract_cmd::{
    CompilerResponseRejection, InspectionNamespace, InspectionScope, StructuredInspection,
};

use crate::artifact_inventory::{ArtifactBinding, CanonicalProducerIdentity};
use crate::cache::SourceRootManifest;
use crate::checked_cell::CheckedValueArtifact;
use crate::declaration_context::{
    CheckedValueDependencyRow, CheckedValueTypeProduct, ExactDeclarationContext,
};
use crate::exact_context::{
    DecodedContext, MaterializedMap, Materializer, ReachableBlocks, SemanticRoots,
};
use crate::CompileError;

/// One closed captured source namespace. The capture owner decides its supported
/// file cohort; this type does not imply that foreign headers were captured.
#[derive(Clone, Debug)]
pub struct CapturedCompilerSourceRoot {
    pub manifest: SourceRootManifest,
    pub bodies: BTreeMap<PathBuf, Arc<[u8]>>,
}

/// Files retained in one root after checking the input manifest. The capture
/// owner keeps that manifest, so the World need not retain another path index.
#[derive(Debug)]
pub struct CompilerSourceFiles {
    pub bodies: BTreeMap<PathBuf, CapturedCompilerFile>,
}

/// Inspection receipts and dependency evidence name the same immutable bytes.
/// Only sources actually used by either consumer need a SHA-256 digest.
#[derive(Clone, Debug)]
pub struct CapturedCompilerFile {
    bytes: Arc<[u8]>,
    sha256: std::sync::OnceLock<[u8; 32]>,
}

impl AsRef<[u8]> for CapturedCompilerFile {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl CapturedCompilerFile {
    pub(crate) fn sha256(&self) -> &[u8; 32] {
        self.sha256.get_or_init(|| world_digest(&self.bytes))
    }
}

/// Immutable input data issued by the configured source capture. It does not
/// itself select a notebook world or grant an operation.
#[derive(Clone)]
pub struct CapturedCompilerSources {
    roots: Arc<[CompilerSourceFiles]>,
    origin: Arc<[u8]>,
    _owner: Arc<dyn Any + Send + Sync>,
    encoded: Arc<[u8]>,
    seal: [u8; 32],
}

impl fmt::Debug for CapturedCompilerSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturedCompilerSources")
            .field("roots", &self.roots.len())
            .field("encoded_bytes", &self.encoded.len())
            .field("seal", &self.seal)
            .finish_non_exhaustive()
    }
}

impl CapturedCompilerSources {
    /// Bound source retention during the existing owner traversal, before bodies
    /// accumulate. The factory also checks exact framed encoding size.
    pub fn capture_byte_allowance() -> Result<u64, CompileError> {
        capture_allowance()
    }

    /// Capture data only. The cold world builder couples it with the admitted
    /// primary selection and actual physical rows before the service issues a world.
    pub fn from_captured_roots(
        roots: Vec<CapturedCompilerSourceRoot>,
        origin: Arc<[u8]>,
        owner: Arc<dyn Any + Send + Sync>,
    ) -> Result<Self, CompileError> {
        u32::try_from(origin.len()).map_err(|_| source_size_failure())?;
        u32::try_from(roots.len()).map_err(|_| source_size_failure())?;
        let mut encoded_size = 8usize
            .checked_add(4)
            .and_then(|n| n.checked_add(origin.len()))
            .and_then(|n| n.checked_add(4))
            .ok_or_else(source_size_failure)?;
        let mut ordering_scratch = 0usize;
        let mut digest_storage = 0usize;
        for root in &roots {
            let per_file = size_of::<CapturedCompilerFile>() - size_of::<Arc<[u8]>>();
            digest_storage = root
                .bodies
                .len()
                .checked_mul(per_file)
                .and_then(|n| digest_storage.checked_add(n))
                .ok_or_else(source_size_failure)?;
            ordering_scratch = ordering_scratch.max(
                root.bodies
                    .len()
                    .checked_mul(size_of::<(PathBuf, Arc<[u8]>)>())
                    .ok_or_else(source_size_failure)?,
            );
            u32::try_from(root.bodies.len()).map_err(|_| source_size_failure())?;
            crate::host_work::checkpoint()?;
            encoded_size = encoded_size
                .checked_add(4)
                .ok_or_else(source_size_failure)?;
            for (path, body) in &root.bodies {
                crate::host_work::checkpoint()?;
                if path
                    .ancestors()
                    .skip(1)
                    .any(|parent| root.bodies.contains_key(parent))
                {
                    return Err(source_failure(format!(
                        "captured source file is also a directory: {}",
                        path.display()
                    )));
                }
                let path = relative_source_path(path)?;
                u32::try_from(path.len()).map_err(|_| source_size_failure())?;
                u32::try_from(body.len()).map_err(|_| source_size_failure())?;
                encoded_size = encoded_size
                    .checked_add(8)
                    .and_then(|n| n.checked_add(path.len()))
                    .and_then(|n| n.checked_add(body.len()))
                    .ok_or_else(source_size_failure)?;
            }
        }
        let allowance = capture_allowance()?;
        let required = encoded_size
            .checked_add(ordering_scratch)
            .and_then(|n| n.checked_add(digest_storage))
            .ok_or_else(source_size_failure)?;
        if required as u64 > allowance {
            return Err(source_failure(format!(
                "captured compiler sources require {required} bytes including source digest storage and canonical ordering scratch; request capture allowance is {allowance} bytes")));
        }
        for root in &roots {
            let actual = SourceRootManifest::from_file_digests(
                root.bodies
                    .iter()
                    .map(|(path, body)| (path.clone(), blake3::hash(body).to_hex().to_string())),
            )
            .map_err(|error| source_failure(error.to_string()))?;
            if !actual
                .files()
                .map(|(name, digest)| (name.as_os_str(), digest))
                .eq(root
                    .manifest
                    .files()
                    .map(|(name, digest)| (name.as_os_str(), digest)))
            {
                return Err(source_failure("captured compiler source namespace or bytes differ from the retained generation"));
            }
        }
        let mut encoded = Vec::with_capacity(encoded_size);
        encoded.extend_from_slice(b"TPCSRC01");
        source_frame(&mut encoded, &origin)?;
        source_count(&mut encoded, roots.len())?;
        let mut captured = Vec::with_capacity(roots.len());
        for root in roots {
            source_count(&mut encoded, root.bodies.len())?;
            // PathBuf compares components, while the wire compares the complete
            // UTF-8 relative path. Move the validated files through canonical wire
            // order into the single captured namespace, preserving root precedence.
            let mut ordered = root.bodies.into_iter().collect::<Vec<_>>();
            ordered.sort_unstable_by(|(left, _), (right, _)| {
                left.as_os_str()
                    .as_encoded_bytes()
                    .cmp(right.as_os_str().as_encoded_bytes())
            });
            let mut bodies = BTreeMap::new();
            for (path, bytes) in ordered {
                crate::host_work::checkpoint()?;
                source_frame(&mut encoded, relative_source_path(&path)?.as_bytes())?;
                source_frame(&mut encoded, &bytes)?;
                bodies.insert(
                    path,
                    CapturedCompilerFile {
                        bytes,
                        sha256: Default::default(),
                    },
                );
            }
            captured.push(CompilerSourceFiles { bodies });
        }
        let seal = world_digest(&encoded);
        Ok(Self {
            roots: captured.into(),
            origin,
            _owner: owner,
            encoded: encoded.into(),
            seal,
        })
    }

    pub fn roots(&self) -> &[CompilerSourceFiles] {
        &self.roots
    }
    pub fn origin(&self) -> &[u8] {
        &self.origin
    }
    pub fn seal(&self) -> &[u8; 32] {
        &self.seal
    }
    pub(crate) fn encoded(&self) -> &[u8] {
        &self.encoded
    }
}

fn source_failure(message: impl Into<String>) -> CompileError {
    CompileError::ExtractFailed(message.into())
}

fn source_size_failure() -> CompileError {
    source_failure("captured compiler source size overflow")
}

fn capture_allowance() -> Result<u64, CompileError> {
    match std::env::var("TIDEPOOL_REQUEST_CAPTURE_BYTES") {
        Ok(value) => value
            .parse::<u64>()
            .ok()
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                source_failure("TIDEPOOL_REQUEST_CAPTURE_BYTES must be a positive integer")
            }),
        Err(std::env::VarError::NotPresent) => Ok(4 * 1024 * 1024 * 1024),
        Err(error) => Err(source_failure(error.to_string())),
    }
}

fn relative_source_path(path: &Path) -> Result<&str, CompileError> {
    // Path::components normalizes interior "." and repeated separators.
    // The wire commits to the exact spelling of every relative name.
    let text = path
        .to_str()
        .filter(|value| !value.contains('\0'))
        .ok_or_else(|| source_failure("captured source path is not non-NUL UTF-8"))?;
    if text.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(source_failure(format!(
            "invalid captured relative source path {}",
            path.display()
        )));
    }
    Ok(text)
}

fn source_count(out: &mut Vec<u8>, count: usize) -> Result<(), CompileError> {
    out.extend_from_slice(
        &u32::try_from(count)
            .map_err(|_| source_size_failure())?
            .to_le_bytes(),
    );
    Ok(())
}

fn source_frame(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), CompileError> {
    source_count(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicModuleQuestionKind {
    StructuredInfo,
    StructuredType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicModuleQuestion {
    kind: PublicModuleQuestionKind,
    query: StructuredInspection,
}

impl PublicModuleQuestion {
    pub fn structured_info(module: String, namespace: InspectionNamespace, name: String) -> Self {
        Self::new(
            PublicModuleQuestionKind::StructuredInfo,
            module,
            namespace,
            name,
        )
    }
    pub fn structured_type(module: String, namespace: InspectionNamespace, name: String) -> Self {
        Self::new(
            PublicModuleQuestionKind::StructuredType,
            module,
            namespace,
            name,
        )
    }
    fn new(
        kind: PublicModuleQuestionKind,
        module: String,
        namespace: InspectionNamespace,
        name: String,
    ) -> Self {
        Self {
            kind,
            query: StructuredInspection {
                scope: InspectionScope::PublicModule(module),
                namespace,
                name,
                generation: 0,
                fingerprint: String::new(),
            },
        }
    }
    pub fn with_provenance(mut self, generation: u64, fingerprint: String) -> Self {
        self.query.generation = generation;
        self.query.fingerprint = fingerprint;
        self
    }
    pub fn kind(&self) -> PublicModuleQuestionKind {
        self.kind
    }
    pub fn module(&self) -> &str {
        match &self.query.scope {
            InspectionScope::PublicModule(module) => module,
            InspectionScope::Current => unreachable!("private public-module constructor"),
        }
    }
    pub fn namespace(&self) -> InspectionNamespace {
        self.query.namespace
    }
    pub fn name(&self) -> &str {
        &self.query.name
    }
    pub fn generation(&self) -> u64 {
        self.query.generation
    }
    pub fn fingerprint(&self) -> &str {
        &self.query.fingerprint
    }
}

/// Primary declaration/source facts and visible value rows remain separate.
/// Historical compiler/native support in a row is custody, not selected roots.
pub struct CompilerWorldBinding<'a> {
    occurrence: &'a str,
    symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
    session_var: tidepool_repr::SessionVarId,
    defining_scope: u64,
    row: Arc<CheckedValueArtifact>,
}

impl<'a> CompilerWorldBinding<'a> {
    /// Borrow data from the runtime's one publication capture. This does not
    /// issue a runtime client, world, source lease or operation admission.
    pub fn from_checked_value(
        occurrence: &'a str,
        symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
        session_var: tidepool_repr::SessionVarId,
        defining_scope: u64,
        row: Arc<CheckedValueArtifact>,
    ) -> Self {
        Self {
            occurrence,
            symbol,
            session_var,
            defining_scope,
            row,
        }
    }
}

/// A visible host binding carried with the actual compiler proof that issued
/// its type row. Runtime identities remain coordinates; the proof selects the
/// exact row and distinguishes checked execution from a thin host interface.
pub struct CompilerWorldHostBinding<'a> {
    occurrence: &'a str,
    symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
    session_var: tidepool_repr::SessionVarId,
    defining_scope: u64,
    issuer: PrivateHostBindingIssuer,
}

enum PrivateHostBindingIssuer {
    CheckedExecution(Arc<crate::checked_cell::ExactCompiledItem>),
    HostInterface(Arc<crate::checked_cell::ExactHostBindingInterface>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateHostBindingKind {
    CheckedExecution,
    HostInterface,
}

impl<'a> CompilerWorldHostBinding<'a> {
    pub fn from_checked_execution(
        occurrence: &'a str,
        symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
        session_var: tidepool_repr::SessionVarId,
        defining_scope: u64,
        execution: Arc<crate::checked_cell::ExactCompiledItem>,
    ) -> Self {
        Self {
            occurrence,
            symbol,
            session_var,
            defining_scope,
            issuer: PrivateHostBindingIssuer::CheckedExecution(execution),
        }
    }

    pub fn from_host_interface(
        occurrence: &'a str,
        symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
        session_var: tidepool_repr::SessionVarId,
        defining_scope: u64,
        interface: Arc<crate::checked_cell::ExactHostBindingInterface>,
    ) -> Self {
        Self {
            occurrence,
            symbol,
            session_var,
            defining_scope,
            issuer: PrivateHostBindingIssuer::HostInterface(interface),
        }
    }

    fn row(&self) -> Result<Arc<CheckedValueArtifact>, CompileError> {
        match &self.issuer {
            PrivateHostBindingIssuer::CheckedExecution(execution) => execution
                .value_interface_certificate()
                .ok_or_else(|| source_failure("checked host execution has no value interface")),
            PrivateHostBindingIssuer::HostInterface(interface) => {
                Ok(interface.value_interface_certificate())
            }
        }
    }

    fn kind(&self) -> PrivateHostBindingKind {
        match &self.issuer {
            PrivateHostBindingIssuer::CheckedExecution(_) => {
                PrivateHostBindingKind::CheckedExecution
            }
            PrivateHostBindingIssuer::HostInterface(_) => PrivateHostBindingKind::HostInterface,
        }
    }
}

#[derive(Clone, Debug)]
struct PrivateHostBindingProgressBinding {
    occurrence: String,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    session_var: tidepool_repr::SessionVarId,
    defining_scope: u64,
    row: Arc<CheckedValueArtifact>,
    kind: PrivateHostBindingKind,
}

/// Closed proof of the visible host-binding rows projected into a private
/// compiler World. Only the compiler World projection below issues it.
#[derive(Debug)]
pub struct PrivateHostBindingProgress {
    bindings: Vec<PrivateHostBindingProgressBinding>,
}

impl PrivateHostBindingProgress {
    pub fn len(&self) -> usize {
        self.bindings.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
    pub fn checked_execution_bindings(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.kind == PrivateHostBindingKind::CheckedExecution)
            .count()
    }
    pub fn host_interface_bindings(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.kind == PrivateHostBindingKind::HostInterface)
            .count()
    }

    fn resumed_from(prior: &Arc<Self>, extension: &Arc<Self>) -> Result<Arc<Self>, CompileError> {
        let mut bindings = prior.bindings.clone();
        for binding in &extension.bindings {
            if bindings
                .iter()
                .any(|held| held.session_var == binding.session_var)
            {
                return Err(source_failure(
                    "visible host binding progress repeats an occurrence",
                ));
            }
            bindings.push(binding.clone());
        }
        Ok(Arc::new(Self { bindings }))
    }
}

pub struct CompilerWorldHostSuccessor {
    predecessor: Arc<CompilerWorld>,
    world: Arc<CompilerWorld>,
    progress: Arc<PrivateHostBindingProgress>,
}

impl CompilerWorldHostSuccessor {
    pub fn world(&self) -> &Arc<CompilerWorld> {
        &self.world
    }
    pub fn progress(&self) -> &Arc<PrivateHostBindingProgress> {
        &self.progress
    }
}

#[derive(Clone, Debug)]
struct WorldBindingFact {
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    session_var: tidepool_repr::SessionVarId,
    defining_scope: u64,
    row: Arc<CheckedValueArtifact>,
}

/// The two host-owned bindings exposed by the resident cell source producer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldCellOperandExposure {
    Input,
    SessionInput,
}

/// One checked host value supplied to a cell operation. This compiler evidence
/// does not publish a World binding or authorize access to a runtime value.
#[derive(Debug)]
pub struct CompilerWorldCellOperand {
    exposure: WorldCellOperandExposure,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    session_var: tidepool_repr::SessionVarId,
    defining_scope: u64,
    row: Arc<CheckedValueArtifact>,
    row_fact_cid: cid::Cid,
    semantic_sha256: [u8; 32],
    descriptor: crate::declaration_context::original_inputs::OriginalInputDescriptor,
}

impl CompilerWorldCellOperand {
    pub fn from_host_interface(
        world: &CompilerWorld,
        exposure: WorldCellOperandExposure,
        defining_scope: u64,
        interface: &Arc<crate::checked_cell::ExactHostBindingInterface>,
    ) -> Result<Arc<Self>, CompileError> {
        Self::from_binder(
            world,
            exposure,
            defining_scope,
            interface.binder(),
            interface.value_interface_certificate(),
        )
    }

    pub fn from_checked_host_execution(
        world: &CompilerWorld,
        exposure: WorldCellOperandExposure,
        defining_scope: u64,
        execution: &Arc<crate::checked_cell::ExactCompiledItem>,
    ) -> Result<Arc<Self>, CompileError> {
        let row = execution
            .value_interface_certificate()
            .ok_or_else(|| source_failure("host execution has no checked value interface"))?;
        let mut binders = execution.checked_bound_binders();
        let binder = binders
            .next()
            .ok_or_else(|| source_failure("host execution has no bound operand"))?;
        if binders.next().is_some() {
            return Err(source_failure("host execution has more than one operand"));
        }
        Self::from_binder(world, exposure, defining_scope, binder, row)
    }

    fn from_binder(
        world: &CompilerWorld,
        exposure: WorldCellOperandExposure,
        defining_scope: u64,
        binder: &ciborium::value::Value,
        artifact: Arc<CheckedValueArtifact>,
    ) -> Result<Arc<Self>, CompileError> {
        let fields = crate::checked_cell::row(binder, 7)?;
        let name = crate::checked_cell::string(&fields[0])?;
        let module = crate::checked_cell::string(&fields[2])?;
        let var = match &fields[1] {
            ciborium::value::Value::Integer(value) => u64::try_from(*value)
                .map_err(|_| source_failure("host operand runtime identity"))?,
            _ => return Err(source_failure("host operand runtime identity")),
        };
        let producer = world.restoration.producer;
        if module != artifact.owner().module_name() || artifact.world_issuer().0 != producer {
            return Err(source_failure(
                "host operand belongs to another compiler owner",
            ));
        }
        let symbol = tidepool_repr::execution_schema::SymbolIdentity {
            unit: "main".into(),
            module: module.into(),
            namespace: "value".into(),
            occurrence: name.into(),
            record_parent: None,
        };
        let mut rows = WorldColdRows {
            producer,
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: crate::declaration_context::original_inputs::OriginalInputArenaTable::with_byte_limit(capture_allowance()?),
            diagnostics: None,
        };
        let mut remaining = capture_allowance()?;
        let mut dependencies = BTreeMap::new();
        let (offered, row_fact) = encode_checked_value_row(
            &artifact,
            &mut rows,
            &WorldDependencyRows::new(),
            &mut dependencies,
            &mut remaining,
        )?;
        let offered_dependencies = dependencies
            .into_iter()
            .map(|(binding, row)| dependency_edit(binding, row.offered))
            .collect::<Result<Vec<_>, _>>()?;
        let store = fvm_ipld_blockstore::MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        let row_fact_cid = materializer
            .materialize_value(&row_fact)
            .map_err(|error| source_failure(error.to_string()))?;
        let staged = materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let blocks = staged
            .blocks()
            .iter()
            .map(|(cid, body)| world_array(vec![world_blob(cid.to_bytes()), world_blob(body)]))
            .collect();
        let acquisition = rows
            .arenas
            .acquisition(rows.images.into_values().collect())?;
        let exposure_tag: ciborium::value::Value = match exposure {
            WorldCellOperandExposure::Input => 0u64,
            WorldCellOperandExposure::SessionInput => 1,
        }
        .into();
        let reference = world_array(vec![
            world_array(vec![
                world_text(&symbol.unit),
                world_text(&symbol.module),
                world_text(&symbol.namespace),
                world_text(&symbol.occurrence),
                ciborium::value::Value::Null,
            ]),
            var.into(),
            defining_scope.into(),
            artifact.owner().gen.0.into(),
            world_blob(row_fact_cid.to_bytes()),
        ]);
        let semantic_sha256 = world_operand_identity(&exposure_tag, &reference)?;
        let descriptor = crate::declaration_context::original_inputs::OriginalInputDescriptor::new(
            vec![
                world_text("TPCWCELLOPERAND2"),
                exposure_tag,
                reference,
                world_array(blocks),
                offered,
                world_array(offered_dependencies),
            ],
            acquisition,
            Vec::new(),
        );
        Ok(Arc::new(Self {
            exposure,
            symbol,
            session_var: tidepool_repr::SessionVarId::from_extract(var),
            defining_scope,
            row: artifact,
            row_fact_cid,
            semantic_sha256,
            descriptor,
        }))
    }

    pub fn exposure(&self) -> WorldCellOperandExposure {
        self.exposure
    }
    pub fn symbol(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.symbol
    }
    pub fn session_var(&self) -> tidepool_repr::SessionVarId {
        self.session_var
    }
    pub fn defining_scope(&self) -> u64 {
        self.defining_scope
    }
    pub fn generation(&self) -> u64 {
        self.row.owner().gen.0
    }
    pub fn row_fact_cid(&self) -> &cid::Cid {
        &self.row_fact_cid
    }
    pub fn checked_row(&self) -> &Arc<CheckedValueArtifact> {
        &self.row
    }
    pub(crate) fn semantic_sha256(&self) -> [u8; 32] {
        self.semantic_sha256
    }

    fn materialize_request(
        &self,
        resources: &mut tidepool_extract_cmd::CompilerInputResources,
    ) -> Result<tidepool_extract_cmd::WorldCellOperandRequest, CompileError> {
        let materialized = self
            .descriptor
            .materialize("cell-operand.cbor", resources)?;
        Ok(tidepool_extract_cmd::WorldCellOperandRequest {
            sha256: materialized.digest,
            descriptor: materialized.path,
            semantic_sha256: self.semantic_sha256,
        })
    }
}

// Identity commits the already-issued exact reference, never physical arena
// offsets or descriptor paths. The worker independently checks the same fields.
fn world_operand_identity(
    exposure: &ciborium::value::Value,
    reference: &ciborium::value::Value,
) -> Result<[u8; 32], CompileError> {
    Ok(world_digest(&world_bytes(&world_array(vec![
        world_text("TPCWCELLOPERANDIDENTITY1"),
        exposure.clone(),
        reference.clone(),
    ]))?))
}

/// The current occurrence table, coupled to genuine checked rows by its
/// publication owner. Aliases keep independent names and share their row.
#[derive(Clone)]
pub struct VisibleWorldBindings {
    query_scope: u64,
    entries: imbl::OrdMap<String, WorldBindingFact>,
    metadata_bytes: u64,
    row_users: imbl::OrdMap<String, usize>,
    rows: imbl::OrdMap<String, Arc<CheckedValueArtifact>>,
}

struct VisibleWorldBindingAdvance {
    bindings: VisibleWorldBindings,
    occurrences: std::collections::BTreeSet<String>,
    rows: std::collections::BTreeSet<String>,
}

// The occurrence is the existing SnapshotKey<String>. The row link names the
// independently materialized exact semantic row plus its original issuer.
// Compiler generation comes from that retained row owner; SessionVarId remains
// an independent runtime identity and never supplies a compiler generation.
// Preserve this nested sequence at the persistence edge: changing it changes
// binding CIDs and the World identities that include them.
type WorldBindingSnapshotWire = (
    (String, String, String, String, Option<String>),
    u64,
    u64,
    u64,
    cid::Cid,
);

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorldBindingSnapshotFact {
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    session_var: u64,
    defining_scope: u64,
    generation: u64,
    row: cid::Cid,
}

impl serde::Serialize for WorldBindingSnapshotFact {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let symbol = &self.symbol;
        let wire = (
            (
                &symbol.unit,
                &symbol.module,
                &symbol.namespace,
                &symbol.occurrence,
                &symbol.record_parent,
            ),
            self.session_var,
            self.defining_scope,
            self.generation,
            &self.row,
        );
        serde::Serialize::serialize(&wire, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for WorldBindingSnapshotFact {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (symbol, session_var, defining_scope, generation, row) =
            <WorldBindingSnapshotWire as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self {
            symbol: tidepool_repr::execution_schema::SymbolIdentity {
                unit: symbol.0,
                module: symbol.1,
                namespace: symbol.2,
                occurrence: symbol.3,
                record_parent: symbol.4,
            },
            session_var,
            defining_scope,
            generation,
            row,
        })
    }
}

impl WorldBindingSnapshotFact {
    fn from_binding(binding: &WorldBindingFact, row: cid::Cid) -> Self {
        Self {
            symbol: binding.symbol.clone(),
            session_var: binding.session_var.raw(),
            defining_scope: binding.defining_scope,
            generation: binding.row.owner().gen.0,
            row,
        }
    }
}

impl VisibleWorldBindings {
    /// Charge borrowed metadata before cloning it. Callers can feed the actual
    /// BindingTable iterator directly; no intermediate all-binding Vec is needed.
    pub fn from_published_bindings<'a>(
        query_scope: u64,
        bindings: impl IntoIterator<Item = CompilerWorldBinding<'a>>,
    ) -> Result<Self, CompileError> {
        let mut selected = Self {
            query_scope,
            entries: Default::default(),
            metadata_bytes: 128,
            row_users: Default::default(),
            rows: Default::default(),
        };
        let allowance = capture_allowance()?;
        if selected.metadata_bytes > allowance {
            return Err(binding_capture_refusal(selected.metadata_bytes, allowance));
        }
        for input in bindings {
            crate::host_work::checkpoint()?;
            selected.insert(input)?;
        }
        Ok(selected)
    }

    fn insert(&mut self, input: CompilerWorldBinding<'_>) -> Result<(), CompileError> {
        let symbol = input.symbol;
        let fields = [
            input.occurrence,
            symbol.unit.as_str(),
            symbol.module.as_str(),
            symbol.namespace.as_str(),
            symbol.occurrence.as_str(),
        ];
        if fields
            .iter()
            .any(|field| field.is_empty() || field.contains('\0'))
            || symbol
                .record_parent
                .as_ref()
                .is_some_and(|parent| parent.contains('\0'))
            || symbol.unit != "main"
            || symbol.namespace != "value"
            || symbol.module != input.row.owner().module_name()
        {
            return Err(source_failure("invalid current compiler binding identity"));
        }
        if self.entries.contains_key(input.occurrence) {
            return Err(source_failure("duplicate visible compiler occurrence"));
        }
        let metadata_bytes = self
            .metadata_bytes
            .checked_add(binding_metadata_bound(
                fields.map(str::len),
                symbol.record_parent.as_ref().map_or(0, String::len),
            )?)
            .ok_or_else(source_size_failure)?;
        let allowance = capture_allowance()?;
        if metadata_bytes > allowance {
            return Err(binding_capture_refusal(metadata_bytes, allowance));
        }
        let owner = input.row.owner().module_name();
        if self
            .rows
            .get(&owner)
            .is_some_and(|old| !old.same_world_type_row(&input.row))
        {
            return Err(source_failure(
                "competing checked rows for one current compiler owner",
            ));
        }
        let users = self
            .row_users
            .get(&owner)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(source_size_failure)?;
        self.metadata_bytes = metadata_bytes;
        self.row_users.insert(owner.clone(), users);
        if !self.rows.contains_key(&owner) {
            self.rows.insert(owner, input.row.clone());
        }
        self.entries.insert(
            input.occurrence.to_owned(),
            WorldBindingFact {
                symbol: symbol.clone(),
                session_var: input.session_var,
                defining_scope: input.defining_scope,
                row: input.row,
            },
        );
        Ok(())
    }

    fn remove(&mut self, occurrence: &str) -> Result<(), CompileError> {
        let Some(old) = self.entries.remove(occurrence) else {
            return Ok(());
        };
        self.metadata_bytes = self
            .metadata_bytes
            .checked_sub(binding_metadata_bound(
                [
                    occurrence.len(),
                    old.symbol.unit.len(),
                    old.symbol.module.len(),
                    old.symbol.namespace.len(),
                    old.symbol.occurrence.len(),
                ],
                old.symbol.record_parent.as_ref().map_or(0, String::len),
            )?)
            .ok_or_else(|| source_failure("predecessor binding metadata charge underflow"))?;
        let owner = old.row.owner().module_name();
        let users = self
            .row_users
            .get(&owner)
            .copied()
            .ok_or_else(|| source_failure("predecessor binding has no row custody count"))?;
        if users == 1 {
            self.row_users.remove(&owner);
            self.rows.remove(&owner);
        } else {
            self.row_users.insert(owner, users - 1);
        }
        Ok(())
    }

    fn advance(
        &self,
        query_scope: u64,
        changes: impl IntoIterator<Item = (String, Option<WorldBindingFact>)>,
    ) -> Result<VisibleWorldBindingAdvance, CompileError> {
        let changes: Vec<_> = changes.into_iter().collect();
        let mut occurrences = std::collections::BTreeSet::new();
        let mut rows = std::collections::BTreeSet::new();
        for (occurrence, fact) in &changes {
            if !occurrences.insert(occurrence.clone()) {
                return Err(source_failure("duplicate visible compiler binding change"));
            }
            if let Some(old) = self.entries.get(occurrence) {
                rows.insert(old.row.owner().module_name());
            }
            if let Some(fact) = fact {
                rows.insert(fact.row.owner().module_name());
            }
        }
        let mut bindings = self.clone();
        bindings.query_scope = query_scope;
        for (occurrence, _) in &changes {
            bindings.remove(occurrence)?;
        }
        for (occurrence, fact) in changes {
            if let Some(fact) = fact {
                bindings.insert(CompilerWorldBinding::from_checked_value(
                    &occurrence,
                    &fact.symbol,
                    fact.session_var,
                    fact.defining_scope,
                    fact.row,
                ))?;
            }
        }
        Ok(VisibleWorldBindingAdvance {
            bindings,
            occurrences,
            rows,
        })
    }

    #[cfg(test)]
    pub(crate) fn assert_shared_row_alias_removal_for_test(&self) {
        assert_eq!(self.entries.len(), 2);
        assert_eq!(self.rows.len(), 1);
        assert_eq!(
            self.row_users.values().copied().collect::<Vec<_>>(),
            vec![2]
        );
        let names = self.entries.keys().cloned().collect::<Vec<_>>();
        assert!(self
            .advance(
                self.query_scope,
                [(names[0].clone(), None), (names[0].clone(), None)]
            )
            .is_err());
        assert_eq!(
            self.entries.len(),
            2,
            "refused change preserves predecessor"
        );
        let next = self
            .advance(self.query_scope, [(names[0].clone(), None)])
            .unwrap()
            .bindings;
        let expected = Self::from_published_bindings(
            self.query_scope,
            next.entries.iter().map(|(name, fact)| {
                CompilerWorldBinding::from_checked_value(
                    name,
                    &fact.symbol,
                    fact.session_var,
                    fact.defining_scope,
                    fact.row.clone(),
                )
            }),
        )
        .unwrap();
        assert_eq!(next.entries.len(), 1);
        assert_eq!(
            next.row_users.values().copied().collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(next.rows.len(), expected.rows.len());
        assert_eq!(next.metadata_bytes, expected.metadata_bytes);
        for (owner, row) in &next.rows {
            assert!(expected.rows.get(owner).unwrap().same_world_type_row(row));
            assert!(self.rows.get(owner).unwrap().same_world_type_row(row));
        }
        let empty = next
            .advance(self.query_scope, [(names[1].clone(), None)])
            .unwrap()
            .bindings;
        let expected_empty =
            Self::from_published_bindings(self.query_scope, std::iter::empty()).unwrap();
        assert!(empty.entries.is_empty() && empty.rows.is_empty() && empty.row_users.is_empty());
        assert_eq!(empty.metadata_bytes, expected_empty.metadata_bytes);
        assert_eq!(
            self.entries.len(),
            2,
            "successful derivation preserves predecessor"
        );
    }

    /// The scope this occurrence table was published for.
    pub fn scope(&self) -> u64 {
        self.query_scope
    }

    /// The visible occurrences and their defining identities, in occurrence
    /// order. Enumeration answers need nothing else: presentation and row
    /// availability belong to `info`, which does inspect a target.
    pub fn names(&self) -> impl Iterator<Item = WorldBindingName> + '_ {
        self.entries
            .iter()
            .map(|(occurrence, fact)| WorldBindingName {
                occurrence: occurrence.clone(),
                unit: fact.symbol.unit.clone(),
                module: fact.symbol.module.clone(),
                namespace: fact.symbol.namespace.clone(),
            })
    }

    fn cold_snapshot(
        &self,
        rows: &imbl::OrdMap<String, cid::Cid>,
    ) -> Result<imbl::OrdMap<String, WorldBindingSnapshotFact>, CompileError> {
        let mut facts = imbl::OrdMap::new();
        for (occurrence, entry) in &self.entries {
            crate::host_work::checkpoint()?;
            let row = rows.get(&entry.row.owner().module_name()).ok_or_else(|| {
                source_failure("current compiler binding lacks its exact materialized row")
            })?;
            facts.insert(
                occurrence.clone(),
                WorldBindingSnapshotFact::from_binding(entry, *row),
            );
        }
        Ok(facts)
    }
}

/// One published occurrence, reduced to the identity an enumeration answer
/// carries. The defining row stays with its artifact owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldBindingName {
    pub occurrence: String,
    pub unit: String,
    pub module: String,
    pub namespace: String,
}

/// The selected declaration facade remains with its issuing publication owner.
/// Availability of another interface does not select it for source imports.
#[derive(Clone, Debug)]
pub enum WorldDeclarationSelection {
    Joined(Arc<crate::declaration_join::AcceptedJoin>),
    Recovered(Arc<crate::declaration_join::RecoveredDeclarationTip>),
}

/// Descriptive profile of a protected compiler observation, never execution authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorldObservationProfile {
    Workbench,
    HostCarrier,
}

/// Source-independent declarations issued by the actor's common source producer.
/// Native request types retain their original checked-signature representation.
/// Static imports are specifications without the leading `import`; the compiler
/// renders that keyword separately from the World's complete lexical import lines.
#[derive(Clone, Debug)]
pub struct WorldObservationScaffold {
    profile: WorldObservationProfile,
    fragment: Arc<str>,
    static_imports: Arc<[String]>,
    request: Option<ObservedRequest>,
    input: Option<Arc<crate::checked_cell::ExactHostBindingPrototype>>,
    declaration_projections: Arc<[crate::declaration_join::PublicationComposition]>,
    metadata_bytes: u64,
}

/// The original issuer and only the name owners used by the observation.
#[derive(Clone, Debug)]
struct ObservedRequest {
    issuer: crate::declaration_join::RequestAnnotations,
    interfaces: Arc<crate::declaration_context::SelectedTypeInterfaces>,
}

impl PartialEq for WorldObservationScaffold {
    fn eq(&self, other: &Self) -> bool {
        self.profile == other.profile
            && self.fragment == other.fragment
            && self.static_imports == other.static_imports
            && self.request.as_ref().map(|request| &request.issuer)
                == other.request.as_ref().map(|request| &request.issuer)
            && match (self.input_prototype(), other.input_prototype()) {
                (Some(input), Some(other)) => Arc::ptr_eq(input, other),
                (None, None) => true,
                _ => false,
            }
            && same_declaration_projections(
                &self.declaration_projections,
                &other.declaration_projections,
            )
    }
}
impl Eq for WorldObservationScaffold {}

fn same_declaration_projections(
    left: &[crate::declaration_join::PublicationComposition],
    right: &[crate::declaration_join::PublicationComposition],
) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.same_selected_acquisitions(b))
}

impl WorldObservationScaffold {
    pub fn new(
        profile: WorldObservationProfile,
        fragment: Arc<str>,
        static_imports: Vec<String>,
        request: Option<crate::declaration_join::RequestAnnotations>,
        input: Option<Arc<crate::checked_cell::ExactHostBindingPrototype>>,
    ) -> Result<Self, CompileError> {
        if fragment.is_empty() || fragment.contains('\0') {
            return Err(source_failure("invalid protected observation fragment"));
        }
        for import in &static_imports {
            if import.is_empty() || import.contains(['\0', '\n']) {
                return Err(source_failure("invalid protected observation import"));
            }
        }
        let allowance = capture_allowance()?;
        let input_bytes =
            static_imports
                .iter()
                .try_fold(fragment.len() as u64, |total, import| {
                    total
                        .checked_add(import.len() as u64)
                        .ok_or_else(source_size_failure)
                })?;
        if input_bytes > allowance {
            return Err(binding_capture_refusal(input_bytes, allowance));
        }
        let request = request
            .map(|issuer| -> Result<_, CompileError> {
                let signatures = issuer.signatures().iter().collect::<Vec<_>>();
                let interfaces = issuer.request().interfaces().select(&[], &signatures)?;
                Ok(ObservedRequest {
                    issuer,
                    interfaces: Arc::new(interfaces),
                })
            })
            .transpose()?;
        let mut scaffold = Self {
            profile,
            fragment,
            static_imports: static_imports.into(),
            request,
            input,
            declaration_projections: Arc::default(),
            metadata_bytes: 0,
        };
        let bytes = world_bytes(&scaffold.value(&[]))?.len() as u64;
        if bytes > allowance {
            return Err(binding_capture_refusal(bytes, allowance));
        }
        scaffold.metadata_bytes = bytes;
        Ok(scaffold)
    }

    /// Attach declaration facades issued for the actor and its current request. A TYPE interface
    /// alone does not select a source name or a native implementation.
    pub fn with_declaration_projections(
        mut self,
        projections: Vec<crate::declaration_join::PublicationComposition>,
    ) -> Result<Self, CompileError> {
        if projections.is_empty() && self.declaration_projections.is_empty() {
            return Ok(self);
        }
        let mut selected = BTreeMap::new();
        for projection in projections {
            let reference = projection.selected_facade_reference()?;
            let owner = reference.owner();
            if !self.static_imports.contains(&owner.module) {
                return Err(source_failure(
                    "declaration facade lacks its protected source import",
                ));
            }
            if let Some(prior) = selected.insert(owner.clone(), projection.clone()) {
                if !prior.same_selected_acquisitions(&projection) {
                    return Err(source_failure(
                        "declaration facades disagree on their selected compiler owner",
                    ));
                }
            }
        }
        self.declaration_projections = selected.into_values().collect();
        let mut bytes = world_bytes(&self.value(&[]))?.len() as u64;
        for projection in self.declaration_projections.iter() {
            let join = projection.join();
            bytes = bytes
                .checked_add(
                    (join.reserved().unit.len() + join.reserved().module.len()) as u64 + 64,
                )
                .ok_or_else(source_size_failure)?;
            bytes = declaration_metadata_bytes(bytes, join.exports())?;
        }
        let allowance = capture_allowance()?;
        if bytes > allowance {
            return Err(binding_capture_refusal(bytes, allowance));
        }
        self.metadata_bytes = bytes;
        Ok(self)
    }

    /// Actual selected original TYPE owners, retained separately from wire data.
    /// The World primary issuer validates and incorporates their canonical roles.
    fn type_interfaces(
        &self,
    ) -> impl Iterator<Item = &Arc<crate::declaration_context::SelectedTypeInterfaces>> {
        self.request
            .iter()
            .map(|request| &request.interfaces)
            .chain(self.input.iter().map(|input| input.type_interfaces()))
    }

    pub(crate) fn input_prototype(
        &self,
    ) -> Option<&Arc<crate::checked_cell::ExactHostBindingPrototype>> {
        self.input.as_ref()
    }

    fn value(
        &self,
        installed: &[crate::declaration_join::SelectedFacadeReference],
    ) -> ciborium::value::Value {
        let lexical = installed
            .iter()
            .map(|facade| facade.owner().module.as_str())
            .collect::<BTreeSet<_>>();
        world_array(vec![
            match self.profile {
                WorldObservationProfile::Workbench => 0u64,
                WorldObservationProfile::HostCarrier => 1u64,
            }
            .into(),
            world_text(self.fragment.as_ref()),
            world_array(
                self.static_imports
                    .iter()
                    .filter(|spec| !lexical.contains(spec.as_str()))
                    .map(world_text)
                    .collect(),
            ),
            if self.request.is_none() && self.input.is_none() {
                ciborium::value::Value::Null
            } else {
                world_array(vec![
                    self.request
                        .as_ref()
                        .map_or(ciborium::value::Value::Null, |request| {
                            world_array(vec![
                                world_text(request.issuer.helper_recipe().as_str()),
                                request.issuer.signatures().authorization_value(),
                            ])
                        }),
                    self.input_prototype()
                        .map_or(ciborium::value::Value::Null, |prototype| {
                            crate::checked_cell::encode_signature(prototype.signature())
                        }),
                ])
            },
        ])
    }
}

/// A recovered winner still hides inherited values even though its heap slot
/// no longer exists. It grants neither a checked binding nor a new interface.
#[derive(Clone, Debug, Default)]
struct UnavailableWorldValues {
    names: imbl::OrdSet<String>,
    metadata_bytes: u64,
}

impl UnavailableWorldValues {
    fn charge(name: &str) -> u64 {
        name.len() as u64 + 32
    }

    fn supersede<'a>(&mut self, winners: impl IntoIterator<Item = &'a str>) -> bool {
        let before = self.names.len();
        if before != 0 {
            for name in winners {
                if self.names.remove(name).is_some() {
                    self.metadata_bytes -= Self::charge(name);
                }
            }
        }
        self.names.len() != before
    }
}

/// Ordered import syntax with separately issued declaration and observation facts.
/// Source selection and runtime grants remain with their owning admissions.
#[derive(Clone, Debug)]
pub struct CompilerWorldLexicalSurface {
    import_lines: Arc<[String]>,
    installed: Arc<[crate::declaration_join::SelectedFacadeReference]>,
    declaration: Option<WorldDeclarationSelection>,
    unavailable: UnavailableWorldValues,
    observation: Option<Arc<WorldObservationScaffold>>,
    /// Observation grants whose source owner is not already installed in this scope.
    request_publications: Arc<[crate::declaration_join::PublicationComposition]>,
    metadata_bytes: u64,
}

fn declaration_metadata_bytes(
    mut bytes: u64,
    exports: &[crate::declaration_join::DeclarationExport],
) -> Result<u64, CompileError> {
    for export in exports {
        crate::host_work::checkpoint()?;
        bytes = bytes.checked_add(64).ok_or_else(source_size_failure)?;
        for name in std::iter::once(&export.head).chain(&export.children) {
            let text = name
                .unit
                .len()
                .saturating_add(name.module.len())
                .saturating_add(name.occurrence.len())
                .saturating_add(name.record_parent.as_ref().map_or(0, String::len));
            bytes = bytes
                .checked_add(text as u64 + 128)
                .ok_or_else(source_size_failure)?;
        }
    }
    Ok(bytes)
}

impl CompilerWorldLexicalSurface {
    /// Original TYPE selections attached by the protected source issuer.
    pub(crate) fn observation_type_interfaces(
        &self,
    ) -> impl Iterator<Item = &Arc<crate::declaration_context::SelectedTypeInterfaces>> {
        self.observation
            .iter()
            .flat_map(|scaffold| scaffold.type_interfaces())
    }

    /// Incremental TYPE import anchors every existing owner. Once an observation
    /// contributes rows, changing its issuers must select the whole new batch
    /// against the scope again, even when neither request imports a facade.
    fn can_extend_primary_from(&self, previous: &Self) -> bool {
        if !same_declaration_projections(&self.request_publications, &previous.request_publications)
        {
            return false;
        }
        fn selections(
            lexical: &CompilerWorldLexicalSurface,
        ) -> impl Iterator<Item = &crate::artifact_inventory::CompilerSourceSupport> {
            lexical
                .observation_type_interfaces()
                .map(|types| types.compiler_source_support())
                .filter(|support| !support.compiler_roles().is_empty())
        }
        let mut prior = selections(previous).peekable();
        if prior.peek().is_none() {
            return true;
        }
        let mut next = selections(self);
        prior.all(|old| {
            next.next()
                .is_some_and(|new| std::ptr::eq(old, new) || old.same_selected_acquisitions(new))
        }) && next.next().is_none()
    }

    /// Complete Haskell import statements used to render compiler source.
    /// This checks statement framing and size; the compiler parses the syntax.
    /// Source publication requires its selected context's lexical proof.
    /// Raw template specifications must be rendered before this boundary.
    pub fn from_import_lines(
        import_lines: Vec<String>,
        declaration: Option<WorldDeclarationSelection>,
    ) -> Result<Self, CompileError> {
        Self::from_scope_imports(import_lines, declaration, Arc::default())
    }

    pub fn from_scope_imports(
        import_lines: Vec<String>,
        declaration: Option<WorldDeclarationSelection>,
        installed: Arc<[crate::declaration_join::SelectedFacadeReference]>,
    ) -> Result<Self, CompileError> {
        let mut bytes = import_lines.iter().try_fold(128u64, |bytes, line| {
            if !line.strip_prefix("import").is_some_and(|rest| {
                rest.starts_with(char::is_whitespace) && !rest.trim().is_empty()
            }) || line.contains('\0')
                || line.contains('\n')
            {
                return Err(source_failure(
                    "published compiler imports require complete import lines",
                ));
            }
            bytes
                .checked_add(line.len() as u64 + 32)
                .ok_or_else(source_size_failure)
        })?;
        if installed
            .windows(2)
            .any(|rows| rows[0].owner() >= rows[1].owner())
        {
            return Err(source_failure(
                "installed declaration facades are unordered or repeated",
            ));
        }
        if !installed.is_empty() {
            let imports = import_lines
                .iter()
                .filter_map(|line| line.strip_prefix("import "))
                .collect::<BTreeSet<_>>();
            for facade in installed.iter() {
                let owner = facade.owner();
                if !imports.contains(owner.module.as_str()) {
                    return Err(source_failure(
                        "installed declaration facade lacks its scoped source import",
                    ));
                }
                bytes = bytes
                    .checked_add(owner.unit.len() as u64)
                    .and_then(|n| n.checked_add(owner.module.len() as u64))
                    .and_then(|n| n.checked_add(128))
                    .ok_or_else(source_size_failure)?;
            }
        }
        let exports = match &declaration {
            Some(WorldDeclarationSelection::Joined(join)) => join.exports(),
            Some(WorldDeclarationSelection::Recovered(tip)) => tip.exports(),
            None => &[],
        };
        bytes = declaration_metadata_bytes(bytes, exports)?;
        let allowance = capture_allowance()?;
        if bytes > allowance {
            return Err(binding_capture_refusal(bytes, allowance));
        }
        Ok(Self {
            installed,
            import_lines: import_lines.into(),
            declaration,
            unavailable: UnavailableWorldValues::default(),
            observation: None,
            request_publications: Arc::default(),
            metadata_bytes: bytes,
        })
    }

    /// Supply the unavailable VALUE winners of this exact lexical scope.
    /// Original declarations retain their complete certified export groups.
    pub fn with_unavailable_values(
        mut self,
        names: impl IntoIterator<Item = String>,
    ) -> Result<Self, CompileError> {
        let mut unavailable = UnavailableWorldValues::default();
        let allowance = capture_allowance()?;
        for name in names {
            crate::host_work::checkpoint()?;
            if name.is_empty() || name.contains('\0') {
                return Err(source_failure("invalid unavailable World value"));
            }
            unavailable.metadata_bytes = unavailable
                .metadata_bytes
                .checked_add(UnavailableWorldValues::charge(&name))
                .ok_or_else(source_size_failure)?;
            let bytes = self
                .metadata_bytes
                .checked_add(unavailable.metadata_bytes)
                .ok_or_else(source_size_failure)?;
            if bytes > allowance {
                return Err(binding_capture_refusal(bytes, allowance));
            }
            if unavailable.names.insert(name).is_some() {
                return Err(source_failure("duplicate unavailable World value"));
            }
        }
        self.unavailable = unavailable;
        Ok(self)
    }

    fn declaration_successor<'a>(
        &self,
        import_lines: Vec<String>,
        join: Arc<crate::declaration_join::AcceptedJoin>,
        declared_names: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CompileError> {
        let mut next = Self::from_scope_imports(
            import_lines,
            Some(WorldDeclarationSelection::Joined(join)),
            self.installed.clone(),
        )?;
        next.unavailable = self.unavailable.clone();
        next.unavailable.supersede(declared_names);
        next.with_observation(self.observation.clone())
    }

    pub fn with_observation(
        mut self,
        observation: Option<Arc<WorldObservationScaffold>>,
    ) -> Result<Self, CompileError> {
        let old = self
            .observation
            .as_ref()
            .map_or(0, |fact| fact.metadata_bytes);
        let new = observation.as_ref().map_or(0, |fact| fact.metadata_bytes);
        let bytes = self
            .metadata_bytes
            .checked_sub(old)
            .and_then(|bytes| bytes.checked_add(new))
            .ok_or_else(source_size_failure)?;
        let allowance = capture_allowance()?;
        let total = bytes
            .checked_add(self.unavailable.metadata_bytes)
            .ok_or_else(source_size_failure)?;
        if total > allowance {
            return Err(binding_capture_refusal(total, allowance));
        }
        self.request_publications = match &observation {
            None => Arc::default(),
            Some(scaffold) if self.installed.is_empty() => scaffold.declaration_projections.clone(),
            Some(scaffold) => {
                let mut publications = Vec::new();
                for projection in scaffold.declaration_projections.iter() {
                    let reference = projection.selected_facade_reference()?;
                    match self
                        .installed
                        .binary_search_by(|root| root.owner().cmp(reference.owner()))
                    {
                        Ok(i) if self.installed[i] == reference => {}
                        Ok(_) => {
                            return Err(source_failure(
                                "observation differs from the installed declaration facade",
                            ))
                        }
                        Err(_) => publications.push(projection.clone()),
                    }
                }
                publications.into()
            }
        };
        self.observation = observation;
        self.metadata_bytes = bytes;
        Ok(self)
    }

    fn materialize<BS: fvm_ipld_blockstore::Blockstore>(
        &self,
        primary: &ExactDeclarationContext,
        materializer: &mut Materializer<'_, BS>,
    ) -> Result<cid::Cid, CompileError> {
        let declaration_value = |selected: &WorldDeclarationSelection| -> Result<_, CompileError> {
            let (owner, expected_artifact, expected_interface, exports) = match selected {
                WorldDeclarationSelection::Joined(join) => (
                    crate::declaration_join::ExactModuleIdentity {
                        unit: join.reserved().unit.clone(),
                        module: join.reserved().module.clone(),
                    },
                    Some(join.artifact_id()),
                    crate::checked_cell::hash(join.interface_bytes()),
                    join.exports(),
                ),
                WorldDeclarationSelection::Recovered(tip) => {
                    let roles = tip
                        .context()
                        .compiler_source_support()
                        .projection()
                        .snapshot_roles();
                    let interface = roles
                        .get(tip.root())
                        .ok_or_else(|| {
                            source_failure(
                                "recovered declaration facade lacks its issuing primary role",
                            )
                        })?
                        .interface();
                    (
                        tip.root().clone(),
                        Some(interface),
                        tip.interface_sha256().to_owned(),
                        tip.exports(),
                    )
                }
            };
            let roles = primary
                .compiler_source_support()
                .projection()
                .snapshot_roles();
            let interface = roles
                .get(&owner)
                .ok_or_else(|| {
                    source_failure("selected declaration facade has no primary compiler role")
                })?
                .interface();
            if expected_artifact.is_some_and(|expected| expected != interface) {
                return Err(source_failure(
                    "selected declaration facade has another primary interface",
                ));
            }
            let payloads = primary
                .compiler_source_support()
                .artifacts()
                .retained_payloads();
            let artifact = payloads.get(&interface).ok_or_else(|| {
                source_failure("selected declaration facade lacks its primary interface custody")
            })?;
            if artifact.descriptor.owner != owner
                || world_hex(&artifact.descriptor.interface_sha256) != expected_interface
            {
                return Err(source_failure(
                    "selected declaration facade differs from its published interface",
                ));
            }
            let encoded_exports = crate::declaration_join::encode_declaration_exports(exports);
            Ok(world_array(vec![
                world_text(owner.unit),
                world_text(owner.module),
                world_blob(interface.0),
                world_blob(encoded_exports),
            ]))
        };
        let declaration = self
            .declaration
            .as_ref()
            .map(declaration_value)
            .transpose()?
            .unwrap_or(ciborium::value::Value::Null);
        // with_observation checked each overlapping selection against its
        // installed reference. Only new requests need a second source of
        // declarations. GHC must see one wildcard import per original.
        let projections = &self.request_publications;
        let has_unavailable = !self.unavailable.names.is_empty();
        let version = if has_unavailable {
            "TPCWLEX5"
        } else if !self.installed.is_empty() {
            "TPCWLEX4"
        } else if !projections.is_empty() {
            "TPCWLEX3"
        } else {
            "TPCWLEX2"
        };
        let mut fields = vec![
            world_text(version),
            world_array(self.import_lines.iter().map(world_text).collect()),
            declaration,
            self.observation
                .as_ref()
                .map_or(ciborium::value::Value::Null, |scaffold| {
                    scaffold.value(&self.installed)
                }),
        ];
        if !projections.is_empty() || !self.installed.is_empty() || has_unavailable {
            let mut facades = Vec::with_capacity(projections.len());
            for projection in projections.iter() {
                projection
                    .selected_facade_reference()?
                    .validate_in(primary)?;
                facades.push(declaration_value(&WorldDeclarationSelection::Joined(
                    projection.join().clone(),
                ))?);
            }
            fields.push(world_array(facades));
        }
        if !self.installed.is_empty() || has_unavailable {
            let mut installed = Vec::with_capacity(self.installed.len());
            for facade in self.installed.iter() {
                facade.validate_in(primary)?;
                let binding = facade.binding();
                installed.push(world_array(vec![
                    world_text(&facade.owner().unit),
                    world_text(&facade.owner().module),
                    world_blob(binding.artifact.0),
                    world_blob(binding.selection.0),
                ]));
            }
            fields.push(world_array(installed));
        }
        if has_unavailable {
            fields.push(world_array(
                self.unavailable.names.iter().map(world_text).collect(),
            ));
        }
        let lexical = world_array(fields);
        let root = materializer
            .materialize_value(&lexical)
            .map_err(|error| source_failure(error.to_string()))?;
        Ok(root)
    }
}

/// Acquired native occurrences of a live World, independent of its compiler
/// namespace, request-only imports, binding choices and scratch directory.
/// Only the issuing World can supply these live owners after eviction.
pub struct RetainedWorldCompletion {
    producer: [u8; 32],
    profile: [u8; 32],
    closures: crate::artifact_inventory::AcquiredNativeClosures,
}

#[derive(Clone)]
pub struct CompilerWorldOpenInputs {
    primary_context: Arc<ExactDeclarationContext>,
    completion: Option<Arc<RetainedWorldCompletion>>,
    resources: WorldInputResources,
}

#[derive(Clone)]
struct WorldInputResources {
    support_receipts: Arc<crate::certified_products::SupportReceipts>,
    support_facts: Arc<crate::certified_products::SupportFacts>,
    module_bodies: Arc<tidepool_repr::execution_schema::ModuleProductBodyCache<WorldFileOffer>>,
    bindings: VisibleWorldBindings,
    sources: Arc<CapturedCompilerSources>,
    lexical: CompilerWorldLexicalSurface,
    directory: Arc<tempfile::TempDir>,
}

impl CompilerWorldOpenInputs {
    pub(crate) fn from_primary_selection(
        primary_context: Arc<ExactDeclarationContext>,
        bindings: VisibleWorldBindings,
        sources: Arc<CapturedCompilerSources>,
        lexical: CompilerWorldLexicalSurface,
        directory: Arc<tempfile::TempDir>,
    ) -> Result<Self, CompileError> {
        if lexical
            .unavailable
            .names
            .iter()
            .any(|name| bindings.entries.contains_key(name))
        {
            return Err(source_failure(
                "World value is both visible and unavailable",
            ));
        }
        Ok(Self {
            primary_context,
            completion: None,
            resources: WorldInputResources {
                support_receipts: Arc::default(),
                support_facts: Arc::default(),
                module_bodies: Arc::default(),
                bindings,
                sources,
                lexical,
                directory,
            },
        })
    }
}

pub struct CompilerWorldRestoration {
    logical_id: [u8; 32],
    inputs: WorldInputResources,
    product: Arc<[u8]>,
    compiler_input_identity: [u8; 32],
    primary_root: DecodedContext,
    runtime_context_blocks: ReachableBlocks,
    primary_blocks: ReachableBlocks,
    primary_associations: MaterializedMap<crate::declaration_join::ExactModuleIdentity, cid::Cid>,
    primary_inputs: crate::declaration_context::WorldPrimaryInputs,
    bindings: MaterializedMap<String, WorldBindingSnapshotFact>,
    binding_rows: imbl::OrdMap<String, cid::Cid>,
    dependency_rows: WorldDependencyRows,
    lexical_root: cid::Cid,
    producer: [u8; 32],
    profile: [u8; 32],
    descriptor: crate::declaration_context::original_inputs::OriginalInputDescriptor,
    successor: Option<WorldSuccessorAcquisition>,
}

#[derive(Clone, Debug)]
struct WorldRealizationObservation {
    reference: tidepool_extract_cmd::WorldRealizationRef,
    location: Option<tidepool_extract_cmd::CompilerWorkerLocation>,
    residency: tidepool_extract_cmd::WorldResidency,
}

impl WorldRealizationObservation {
    fn received(
        reference: tidepool_extract_cmd::WorldRealizationRef,
        location: Option<tidepool_extract_cmd::CompilerWorkerLocation>,
        residency: tidepool_extract_cmd::WorldResidency,
    ) -> Result<Self, CompileError> {
        if location
            .as_ref()
            .is_some_and(|actual| !reference.matches_location(actual))
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        Ok(Self {
            reference,
            location,
            residency,
        })
    }
}

struct WorldSuccessorAcquisition {
    predecessor: [u8; 32],
    realization: Arc<Mutex<Option<WorldRealizationObservation>>>,
    cold: Mutex<Option<Arc<CompilerWorldRestoration>>>,
}

impl fmt::Debug for CompilerWorldRestoration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompilerWorldRestoration")
            .field("logical_id", &self.logical_id)
            .field("compiler_input_identity", &self.compiler_input_identity)
            .field("primary_root", &self.primary_root)
            .field("primary_frontier_work", &self.primary_blocks.work())
            .field("primary_association_root", self.primary_associations.root())
            .field("binding_root", self.bindings.root())
            .finish_non_exhaustive()
    }
}

impl CompilerWorldRestoration {
    fn advance_declaration_primary(
        &self,
        publication: &crate::declaration_join::PublicationComposition,
    ) -> Result<crate::declaration_context::WorldPrimaryProgramSupport, CompileError> {
        self.primary_inputs
            .with_declaration_projection(publication, &self.inputs.lexical.request_publications)
    }

    /// Rebuild only from this product's current immutable facts. The receiving
    /// compiler still decides whether a complete acquisition is needed.
    fn prepare_cold(&self) -> Result<Arc<Self>, CompileError> {
        let cold = self.inputs.clone().prepare_for(
            self.primary_inputs.clone(),
            self.producer,
            self.profile,
        )?;
        if cold.logical_id != self.logical_id
            || cold.compiler_input_identity != self.compiler_input_identity
        {
            return Err(source_failure(
                "successor cold restoration changed logical product",
            ));
        }
        Ok(cold)
    }

    #[cfg(test)]
    /// Diagnostic DATA only; this does not issue a World or admission.
    pub(crate) fn export_cold_observation_for_test(
        &self,
        destination: &Path,
    ) -> Result<(), CompileError> {
        self.prepare_cold()?
            .export_transport_observation_for_test(destination)
    }

    #[cfg(test)]
    /// Preserve the actual writer envelope and sealed arena bytes before their
    /// physical aliases retire. Reader controls may replace transport aliases.
    pub(crate) fn export_transport_observation_for_test(
        &self,
        destination: &Path,
    ) -> Result<(), CompileError> {
        use ciborium::value::Value;
        use std::os::unix::fs::FileExt;
        std::fs::create_dir_all(destination)?;
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let physical = self
            .descriptor
            .materialize("observed-world.cbor", &mut resources)?;
        let bytes = std::fs::read(&physical.path)?;
        let value: Value = ciborium::de::from_reader(bytes.as_slice())
            .map_err(|error| source_failure(error.to_string()))?;
        let fields = value
            .as_array()
            .ok_or_else(|| source_failure("observation descriptor is not an array"))?;
        let (kind, product, acquisition) = match fields.first().and_then(Value::as_text) {
            Some("TPCWORLD")
                if fields.len() == 11
                    && fields[1]
                        .as_integer()
                        .is_some_and(|version| version == 6u64.into()) =>
            {
                ("cold", &fields[2], &fields[7])
            }
            Some("TPCWSUCC6") if fields.len() == 7 => ("successor", &fields[1], &fields[6]),
            _ => return Err(source_failure("observation descriptor format")),
        };
        let product = product
            .as_bytes()
            .ok_or_else(|| source_failure("observation product bytes"))?;
        let acquisition = acquisition
            .as_array()
            .ok_or_else(|| source_failure("observation acquisition"))?;
        let arenas = acquisition
            .get(1)
            .and_then(Value::as_array)
            .ok_or_else(|| source_failure("observation acquisition arenas"))?;
        let mut remaining = capture_allowance()?;
        let mut exported = Vec::new();
        for (index, arena) in arenas.iter().enumerate() {
            let fields = arena
                .as_array()
                .ok_or_else(|| source_failure("observation arena"))?;
            let endpoint = fields
                .first()
                .and_then(Value::as_text)
                .ok_or_else(|| source_failure("observation arena endpoint"))?;
            let extent = fields
                .get(1)
                .and_then(Value::as_integer)
                .and_then(|value| u64::try_from(value).ok())
                .ok_or_else(|| source_failure("observation arena extent"))?;
            remaining = remaining
                .checked_sub(extent)
                .ok_or_else(source_size_failure)?;
            let file = std::fs::File::open(endpoint)?;
            if file.metadata()?.len() != extent {
                return Err(source_failure("observation arena extent changed"));
            }
            let mut body = vec![0; usize::try_from(extent).map_err(|_| source_size_failure())?];
            file.read_exact_at(&mut body, 0)?;
            let name = format!("arena-{index}.bin");
            std::fs::write(destination.join(&name), &body)?;
            exported.push(
                serde_json::json!({"index":index,"original_endpoint":endpoint,
                "file":name,"extent":extent,"sha256":world_hex(&world_digest(&body))}),
            );
        }
        std::fs::write(destination.join("descriptor.cbor"), &bytes)?;
        if kind == "cold" {
            std::fs::write(
                destination.join("sources.bin"),
                self.inputs.sources.encoded(),
            )?;
        }
        std::fs::write(destination.join("observation.json"), serde_json::to_vec_pretty(&serde_json::json!({
            "schema":1,"kind":kind,"authority":false,"logical_id":world_hex(&self.logical_id),
            "product_sha256":world_hex(&world_digest(product)),
            "descriptor_file":"descriptor.cbor","descriptor_sha256":world_hex(&world_digest(&bytes)),
            "sources_file":(kind == "cold").then_some("sources.bin"),"arenas":exported,
        })).map_err(|error| source_failure(error.to_string()))?)?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn input_directory_for_test(&self) -> &Arc<tempfile::TempDir> {
        &self.inputs.directory
    }

    pub(crate) fn captured_source_domain(&self) -> &[u8; 32] {
        self.inputs.sources.seal()
    }

    pub fn logical_id(&self) -> &[u8; 32] {
        &self.logical_id
    }

    pub fn lexical_root(&self) -> &cid::Cid {
        &self.lexical_root
    }

    /// Occurrence identities of the restored binding table. A restored world
    /// keeps only snapshot facts, not the runtime's checked rows, so this
    /// yields exactly what enumeration may answer without a compiler call.
    pub fn binding_names(&self) -> impl Iterator<Item = WorldBindingName> + '_ {
        self.bindings
            .facts()
            .iter()
            .map(|(occurrence, fact)| WorldBindingName {
                occurrence: occurrence.clone(),
                unit: fact.symbol.unit.clone(),
                module: fact.symbol.module.clone(),
                namespace: fact.symbol.namespace.clone(),
            })
    }
}

impl CapturedCompilerSources {
    /// World compiler evidence names a root slot and a canonical UTF-8
    /// suffix in this capture. These names are never filesystem inputs.
    pub(crate) fn coordinate<'p>(&self, path: &'p Path) -> Result<(usize, &'p Path), CompileError> {
        let invalid = || source_failure("invalid World dependency root or relative path");
        let (slot, suffix) = path
            .to_str()
            .and_then(|s| s.split_once('/'))
            .ok_or_else(invalid)?;
        let index = slot.parse::<usize>().map_err(|_| invalid())?;
        if slot != index.to_string() || index >= self.roots.len() {
            return Err(invalid());
        }
        let path = Path::new(suffix);
        relative_source_path(path)?;
        Ok((index, path))
    }

    pub(crate) fn source_body(&self, path: &Path) -> Result<&[u8], CompileError> {
        self.source_observation(path)
            .map(AsRef::as_ref)
            .map_err(|reason| {
                source_failure(format!("invalid captured World dependency: {reason:?}"))
            })
    }

    pub(crate) fn source_observation(
        &self,
        path: &Path,
    ) -> Result<&CapturedCompilerFile, crate::cache::SourceWitnessFailure> {
        use crate::cache::SourceWitnessFailure;
        let (index, relative) = self
            .coordinate(path)
            .map_err(|_| SourceWitnessFailure::Malformed)?;
        self.roots[index]
            .bodies
            .get(relative)
            .ok_or(SourceWitnessFailure::Unavailable)
    }

    /// Match the worker's closed source search for execution and inspection.
    /// An obstructed candidate prevents both fallback and a closed-domain miss.
    pub(crate) fn lookup_module(
        &self,
        name: &str,
        boot: bool,
        mut visit: impl FnMut(usize) -> Result<(), CompileError>,
    ) -> Result<Option<(usize, &Path)>, CompileError> {
        if name.contains(['/', '\0']) || name.split('.').any(str::is_empty) {
            return Err(source_failure("invalid World module search name"));
        }
        let mut relative = PathBuf::from(name.replace('.', "/"));
        for (slot, root) in self.roots.iter().enumerate() {
            crate::host_work::checkpoint()?;
            for extension in crate::cache::SOURCE_EXTENSIONS {
                relative.set_extension(extension);
                visit(relative.as_os_str().len())?;
                let Some((path, _)) = root.bodies.get_key_value(&relative) else {
                    self.require_absent_at(slot, &relative)?;
                    continue;
                };
                if !boot {
                    return Ok(Some((slot, path)));
                }
                // SOURCE imports only search beside the ordinary winner.
                relative.as_mut_os_string().push("-boot");
                visit(relative.as_os_str().len())?;
                if let Some((companion, _)) = root.bodies.get_key_value(&relative) {
                    return Ok(Some((slot, companion)));
                }
                self.require_absent_at(slot, &relative)?;
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// A producer claiming a winner or miss behind an obstruction invalidates
    /// its transaction. Host cancellation belongs to the calling operation.
    fn inspection_winner(&self, name: &str) -> Result<Option<(usize, &Path)>, CompileError> {
        self.lookup_module(name, false, |_| Ok(()))
            .map_err(|error| match error {
                CompileError::ExtractFailed(_) => CompileError::CompilerEndpoint(
                    tidepool_extract_cmd::reject_compiler_response_with_cause(
                        CompilerResponseRejection::ProvenanceMismatch,
                        std::io::Error::new(std::io::ErrorKind::InvalidData, error),
                    ),
                ),
                _ => error,
            })
    }

    /// Only called with an authenticated root index and canonical relative path.
    /// A directory at the candidate or a file above it would also fail the
    /// ordinary validator's requirement for an unambiguous missing file.
    fn require_absent_at(&self, index: usize, relative: &Path) -> Result<(), CompileError> {
        use std::ops::Bound;
        let files = &self
            .roots
            .get(index)
            .ok_or_else(|| source_failure("world source root index"))?
            .bodies;
        if files
            .range::<Path, _>((Bound::Included(relative), Bound::Unbounded))
            .next()
            .is_some_and(|(path, _)| path.starts_with(relative))
            || relative
                .ancestors()
                .skip(1)
                .any(|parent| files.contains_key(parent))
        {
            return Err(source_failure(
                "world source negative candidate is present or unavailable",
            ));
        }
        Ok(())
    }
}

/// One issued compiler World. Observations retain this shared owner; only a
/// checked successor or explicit restoration creates another World.
#[derive(Debug)]
pub struct CompilerWorld {
    restoration: Arc<CompilerWorldRestoration>,
    realization: Arc<Mutex<Option<WorldRealizationObservation>>>,
    position: Option<WorldCellPosition>,
}

/// The completed compiler progress a private execution can carry into public
/// promotion. Changed branches retain their issuing settled frontier; promotion
/// authenticates its exact kind and lineage. Runtime does not infer progress
/// from tool names, absent positions or pointer identity.
#[derive(Clone, Debug)]
pub enum CompletedPrivateCompilerProgress {
    /// The private World is the exact borrowed public product with no compiler
    /// additions. Publication keeps the latest public World instead of
    /// restoring the older borrowed base.
    Unchanged,
    /// A real completed checked-cell successor was issued by the cell owner.
    /// The existing checked promotion path validates its full lineage.
    Checked(Arc<PrivateSettledFrontier>),
    /// An authenticated terminal transfer stopped at one checked native item.
    /// Only the completed predecessor is promotable; the current item did not
    /// return its captures and the remaining program was not executed.
    TerminalPrefix(Arc<PrivateSettledFrontier>),
    /// Accepted visible host bindings issued a real compiler row and their
    /// named facts were projected into the private World. No checked item
    /// completed for this invocation.
    HostChanged(Arc<PrivateSettledFrontier>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivatePublicationDiagnostic {
    pub same_product: bool,
    pub position_present: bool,
    pub fences_match: bool,
    pub original_base_matches: bool,
    pub position_complete: bool,
    pub host_matches: bool,
}

/// Runtime-observed lifecycle of the checked item belonging to one private
/// execution. The runtime moves this only at the actual prefix start and
/// settlement boundaries; the compiler still validates the resulting World.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateCheckedItemProgress {
    NotStarted,
    Started,
    Completed,
    TerminalPrefix,
}

#[derive(Clone, Debug)]
struct WorldCellPosition {
    original_base: [u8; 32],
    certificate: [u8; 32],
    next_item: usize,
    total_items: usize,
}

impl CompilerWorld {
    /// Offer an exact live TYPE binding to the physical output issuer only
    /// after that issuer has finalized the canonical artifact identity. This
    /// does not select a compiler role or retain a historical value after its
    /// last visible row disappears.
    pub(crate) fn retain_live_type_candidates(
        &self,
        primary: &crate::artifact_inventory::CompilerSourceSupport,
        baseline: &crate::artifact_inventory::ArtifactView,
        entries: &[Arc<crate::artifact_inventory::ArtifactEntry>],
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<crate::artifact_inventory::ArtifactView, CompileError> {
        use crate::artifact_inventory::{ArtifactInventoryFailure, ArtifactPayload};
        let charge = |result: Result<(), tidepool_repr::execution_schema::ParseError>| {
            result.map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))
        };
        let mut wanted = BTreeMap::new();
        for entry in entries {
            charge(operation.charge(1))?;
            if matches!(&entry.payload, ArtifactPayload::Canonical(interface)
                if matches!(interface.origin(), crate::certified_products::CanonicalOrigin::SourceOriginal { .. }))
                && primary
                    .compiler_primary_input(&entry.descriptor.owner)?
                    .is_none()
            {
                charge(operation.reserve::<(
                    crate::artifact_inventory::ArtifactId,
                    &Arc<crate::artifact_inventory::ArtifactEntry>,
                )>(1))?;
                wanted.insert(entry.descriptor.id, entry);
            }
        }
        if wanted.is_empty() {
            return Ok(baseline.clone());
        }
        let mut selected = BTreeMap::new();
        for (&id, entry) in &wanted {
            let first = ArtifactBinding {
                artifact: id,
                selection: crate::artifact_inventory::ArtifactSelectionId([0; 32]),
            };
            let last = ArtifactBinding {
                artifact: id,
                selection: crate::artifact_inventory::ArtifactSelectionId([u8::MAX; 32]),
            };
            for (binding, dependency) in self.restoration.dependency_rows.range(first..=last) {
                crate::host_work::checkpoint()?;
                charge(operation.charge(1))?;
                if !dependency.row.entry().same_issued_facts(entry) {
                    charge(operation.charge(
                        entry.descriptor.owner.unit.len() + entry.descriptor.owner.module.len(),
                    ))?;
                    if dependency.row.entry().as_ref() != entry.as_ref() {
                        return Err(source_failure(
                            "live TYPE artifact differs from its finalized facts",
                        ));
                    }
                }
                charge(
                    operation
                        .reserve::<(crate::artifact_inventory::ArtifactId, ArtifactBinding)>(1),
                )?;
                if selected
                    .insert(binding.artifact, *binding)
                    .is_some_and(|prior| prior != *binding)
                {
                    return Err(crate::artifact_inventory::admission_failure(
                        ArtifactInventoryFailure::BindingAmbiguity {
                            artifact: binding.artifact,
                        },
                    ));
                }
            }
        }
        let mut retained = baseline.clone();
        // Distinct live rows, rather than aliases, own the witnesses. The
        // dependency index above owns liveness; a retained graph is not a census.
        for artifact in self.restoration.inputs.bindings.rows.values() {
            if selected.is_empty() {
                break;
            }
            let support = artifact.type_interfaces().compiler_source_support();
            let mut accepted = Vec::new();
            for (id, binding) in &selected {
                charge(operation.charge(1))?;
                if !artifact.type_product().dependencies().contains_key(binding) {
                    continue;
                }
                let entry = wanted[id];
                let Some(row) = support.compiler_primary_input(&entry.descriptor.owner)? else {
                    continue;
                };
                if row.interface() == *binding {
                    retained = retained.retain_type_issuance_candidate(
                        support,
                        &entry.descriptor.owner,
                        *binding,
                        artifact.type_product(),
                    )?;
                    charge(operation.reserve::<crate::artifact_inventory::ArtifactId>(1))?;
                    accepted.push(*id);
                }
            }
            for id in accepted {
                selected.remove(&id);
            }
        }
        if !selected.is_empty() {
            return Err(source_failure(
                "live TYPE dependency lacks its checked value witness",
            ));
        }
        Ok(retained)
    }

    pub fn binding_scope(&self) -> u64 {
        self.restoration.inputs.bindings.query_scope
    }

    pub(crate) fn host_binding_context(&self) -> &ExactDeclarationContext {
        self.restoration.primary_inputs.context()
    }

    pub(crate) fn observed_input_prototype(
        &self,
    ) -> Option<&Arc<crate::checked_cell::ExactHostBindingPrototype>> {
        self.restoration
            .inputs
            .lexical
            .observation
            .as_ref()?
            .input_prototype()
    }

    pub fn logical_id(&self) -> &[u8; 32] {
        &self.restoration.logical_id
    }
    /// Begin a private lineage at this exact borrowed World. This cannot pair
    /// a caller-selected successor with a different birth World.
    pub fn private_frontier(self: &Arc<Self>) -> Arc<PrivateSettledFrontier> {
        Arc::new(PrivateSettledFrontier {
            birth: *self.logical_id(),
            world: self.clone(),
            kind: PrivateSettledKind::Borrowed,
        })
    }

    pub fn diagnose_private_publication(
        private: &Arc<Self>,
        original_public: &Arc<Self>,
        host: Option<Arc<PrivateHostBindingProgress>>,
    ) -> PrivatePublicationDiagnostic {
        let fences_match = |candidate: &Self, base: &Self| {
            candidate.restoration.producer == base.restoration.producer
                && candidate.restoration.profile == base.restoration.profile
                && candidate.restoration.inputs.sources.seal()
                    == base.restoration.inputs.sources.seal()
        };
        let same_product = private.logical_id() == original_public.logical_id();
        let (position_present, original_base_matches, complete) = match private.position.as_ref() {
            Some(position) => (
                true,
                position.original_base == *original_public.logical_id(),
                position.next_item == position.total_items,
            ),
            None => (false, false, false),
        };
        let host_matches = host.as_ref().is_none_or(|host| {
            host.bindings.iter().all(|binding| {
                private
                    .restoration
                    .inputs
                    .bindings
                    .entries
                    .get(&binding.occurrence)
                    .is_some_and(|fact| {
                        fact.symbol == binding.symbol
                            && fact.session_var == binding.session_var
                            && fact.defining_scope == binding.defining_scope
                            && Arc::ptr_eq(&fact.row, &binding.row)
                    })
            })
        });
        PrivatePublicationDiagnostic {
            same_product,
            position_present,
            fences_match: fences_match(private, original_public),
            original_base_matches,
            position_complete: complete,
            host_matches,
        }
    }
    /// The last actual Ready admission's optional storage observation. This
    /// is neither current residency nor a lease and may be stale after END.
    pub fn last_admission_residency(
        &self,
    ) -> Result<Option<tidepool_extract_cmd::WorldResidency>, CompileError> {
        Ok(self
            .realization
            .lock()
            .map_err(|_| source_failure("world realization lock poisoned"))?
            .as_ref()
            .map(|observed| observed.residency))
    }

    pub fn restoration(&self) -> &Arc<CompilerWorldRestoration> {
        &self.restoration
    }

    /// Keep exact completion custody when discarding the optional World.
    /// Empty compiler-only Worlds need no auxiliary owner.
    pub fn retain_native_completion(&self) -> Option<Arc<RetainedWorldCompletion>> {
        let restoration = &self.restoration;
        let closures = restoration
            .primary_inputs
            .context()
            .compiler_source_support()
            .acquired_native_closures();
        (!closures.is_empty()).then(|| {
            Arc::new(RetainedWorldCompletion {
                producer: restoration.producer,
                profile: restoration.profile,
                closures: closures.clone(),
            })
        })
    }

    /// Admit the original TYPE owners and protected lexical scaffold as one
    /// derived product of this held predecessor.
    pub fn with_observation_scaffold(
        self: &Arc<Self>,
        scope_primary: Option<&ExactDeclarationContext>,
        observation: Option<Arc<WorldObservationScaffold>>,
    ) -> Result<Arc<Self>, CompileError> {
        let lexical = self
            .restoration
            .inputs
            .lexical
            .clone()
            .with_observation(observation)?;
        let prior = &self.restoration;
        if !lexical.can_extend_primary_from(&prior.inputs.lexical) {
            // A new request replaces its private selection. Rebuild from the scope
            // owner's current primary while preserving completion custody for live values.
            let mut inputs = prior.inputs.clone();
            inputs.lexical = lexical;
            inputs.directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
            let empty = ExactDeclarationContext::empty();
            let primary = inputs
                .capture_primary(scope_primary.unwrap_or(&empty), prior.producer)?
                .with_native_completion_from(prior.primary_inputs.context())?;
            let restoration = inputs.prepare_for(primary, prior.producer, prior.profile)?;
            return Ok(Arc::new(Self {
                restoration,
                realization: Arc::new(Mutex::new(None)),
                position: None,
            }));
        }
        self.with_primary_and_lexical(lexical.observation_type_interfaces(), Some(&lexical))
    }
}

/// Immutable certificate of the current settled private lineage. Runtime owns
/// its replacement and the active lease; this value retains no history graph.
pub struct PrivateSettledFrontier {
    birth: [u8; 32],
    world: Arc<CompilerWorld>,
    kind: PrivateSettledKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateSettledKind {
    Borrowed,
    Host,
    Checked,
    TerminalPrefix,
}

impl std::fmt::Debug for PrivateSettledFrontier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrivateSettledFrontier")
            .field("birth", &self.birth)
            .field("current", self.world.logical_id())
            .field("kind", &self.kind)
            .finish()
    }
}

impl PrivateSettledFrontier {
    pub fn matches_world(&self, world: &Arc<CompilerWorld>) -> bool {
        Arc::ptr_eq(&self.world, world)
    }

    pub fn publication(self: &Arc<Self>) -> CompletedPrivateCompilerProgress {
        match self.kind {
            PrivateSettledKind::Borrowed => CompletedPrivateCompilerProgress::Unchanged,
            PrivateSettledKind::Host => CompletedPrivateCompilerProgress::HostChanged(self.clone()),
            PrivateSettledKind::Checked => CompletedPrivateCompilerProgress::Checked(self.clone()),
            PrivateSettledKind::TerminalPrefix => {
                CompletedPrivateCompilerProgress::TerminalPrefix(self.clone())
            }
        }
    }

    /// Validate this program's terminal independently of its runtime lifecycle.
    /// Runtime may commit this candidate only with the same active program.
    pub fn complete_program(
        &self,
        program: &crate::checked_cell::CellProgram,
        successor: &CheckedWorldSuccessor,
    ) -> Result<Arc<Self>, CompileError> {
        let output = program.world_program();
        let position = successor.world.position.as_ref().ok_or_else(|| {
            source_failure("private frontier requires its completed program cursor")
        })?;
        if self.world.logical_id() != output.logical().logical_id()
            || position.original_base != *self.world.logical_id()
            || position.certificate != *output.certificate_sha256()
            || position.total_items != program.items().len()
            || position.next_item != position.total_items
            || successor.world.restoration.producer != self.world.restoration.producer
            || successor.world.restoration.profile != self.world.restoration.profile
            || successor.world.restoration.inputs.sources.seal()
                != self.world.restoration.inputs.sources.seal()
        {
            return Err(source_failure(
                "private terminal belongs to another frontier or program",
            ));
        }
        Ok(Arc::new(Self {
            birth: self.birth,
            world: successor.world.clone(),
            kind: PrivateSettledKind::Checked,
        }))
    }

    pub fn complete_empty_program(
        &self,
        program: &crate::checked_cell::CellProgram,
    ) -> Result<Arc<Self>, CompileError> {
        let output = program.world_program();
        if !program.items().is_empty()
            || self.world.logical_id() != output.logical().logical_id()
            || self.world.restoration.producer != *output.producer_sha256()
            || self.world.restoration.profile != output.logical().profile_sha256
        {
            return Err(source_failure(
                "empty terminal belongs to another private frontier",
            ));
        }
        Ok(Arc::new(Self {
            birth: self.birth,
            world: self.world.clone(),
            kind: PrivateSettledKind::Checked,
        }))
    }

    /// Authenticate the predecessor of the actual native terminal item without
    /// advancing its cursor or manufacturing the item's unreturned bindings.
    pub fn complete_terminal_prefix(
        &self,
        program: &crate::checked_cell::CellProgram,
        current: &Arc<crate::checked_cell::ExactCompiledItem>,
        predecessor: &Arc<CompilerWorld>,
    ) -> Result<Arc<Self>, CompileError> {
        let output = program.world_program();
        let ordinal = current.item().index();
        let issued = program
            .items()
            .get(ordinal)
            .filter(|issued| issued.checked_item() == current.item())
            .and_then(crate::checked_cell::CellProgramItem::native)
            .is_some_and(|issued| Arc::ptr_eq(issued, current));
        let ordered = if ordinal == 0 {
            predecessor.logical_id() == output.logical().logical_id()
        } else {
            predecessor.position.as_ref().is_some_and(|position| {
                position.original_base == *output.logical().logical_id()
                    && position.certificate == *output.certificate_sha256()
                    && position.next_item == ordinal
                    && position.total_items == program.items().len()
            })
        };
        if !issued
            || !ordered
            || self.world.logical_id() != output.logical().logical_id()
            || predecessor.restoration.producer != self.world.restoration.producer
            || predecessor.restoration.profile != self.world.restoration.profile
            || predecessor.restoration.inputs.sources.seal()
                != self.world.restoration.inputs.sources.seal()
        {
            return Err(source_failure(
                "terminal prefix belongs to another frontier, item or program",
            ));
        }
        Ok(Arc::new(Self {
            birth: self.birth,
            world: predecessor.clone(),
            kind: PrivateSettledKind::TerminalPrefix,
        }))
    }

    pub fn apply_host_successor(
        &self,
        successor: &CompilerWorldHostSuccessor,
    ) -> Result<Arc<Self>, CompileError> {
        if !self.matches_world(&successor.predecessor) {
            return Err(source_failure(
                "host successor belongs to another private frontier",
            ));
        }
        Ok(Arc::new(Self {
            birth: self.birth,
            world: successor.world.clone(),
            kind: match self.kind {
                PrivateSettledKind::Checked | PrivateSettledKind::TerminalPrefix => self.kind,
                _ if !successor.progress.is_empty() => PrivateSettledKind::Host,
                _ => self.kind,
            },
        }))
    }

    fn validate_publication(
        &self,
        birth: &Arc<CompilerWorld>,
        current: &Arc<CompilerWorld>,
        expected: PrivateSettledKind,
    ) -> Result<(), CompileError> {
        if self.birth != *birth.logical_id()
            || !self.matches_world(current)
            || self.kind != expected
        {
            return Err(source_failure(
                "private publication has another settled frontier",
            ));
        }
        Ok(())
    }
}

/// A successful checked item's next compiler state, including its native
/// completion. The active World is not the scope's declaration projection.
/// Only checked item advancement issues this owner.
pub struct CheckedWorldSuccessor {
    world: Arc<CompilerWorld>,
}

impl CheckedWorldSuccessor {
    pub fn world(&self) -> &Arc<CompilerWorld> {
        &self.world
    }
}

impl crate::checked_cell::CellProgram {
    /// Advance a declaration only from its actual checked item and the
    /// authenticated cumulative facade prepared for that item.
    pub fn declaration_item_successor<'a>(
        self: &Arc<Self>,
        predecessor: &Arc<CompilerWorld>,
        item: &crate::checked_cell::ExactCheckedItem,
        publication: &crate::declaration_join::PublicationComposition,
        import_lines: Vec<String>,
        visible_changes: impl IntoIterator<Item = (&'a str, Option<CompilerWorldBinding<'a>>)>,
    ) -> Result<CheckedWorldSuccessor, CompileError> {
        let joined = publication.join();
        let projection_context = publication.context();
        let program = self.world_program();
        let ordinal = item.index();
        let issued = self
            .items()
            .get(ordinal)
            .filter(|issued| issued.checked_item() == item)
            .ok_or_else(|| source_failure("declaration belongs to another checked output"))?;
        let observed = program
            .item(ordinal)
            .ok_or_else(|| source_failure("declaration lacks its captured World proof"))?;
        let ordered = if ordinal == 0 {
            predecessor.logical_id() == program.logical().logical_id()
        } else {
            predecessor.position.as_ref().is_some_and(|position| {
                position.original_base == *program.logical().logical_id()
                    && position.certificate == *program.certificate_sha256()
                    && position.next_item == ordinal
                    && position.total_items == program.items().len()
            })
        };
        let authored = item
            .planned_declaration()
            .ok_or_else(|| source_failure("World successor is not a declaration item"))?;
        if !ordered
            || predecessor.restoration.producer != *program.producer_sha256()
            || predecessor.restoration.profile != program.logical.profile_sha256
            || authored.product().owner().unit != "main"
            || authored.product().owner().module
                != tidepool_repr::SessionModule::lib(tidepool_repr::Generation(
                    observed
                        .generation()
                        .ok_or_else(|| source_failure("declaration has no generation"))?,
                ))
                .module_name()
        {
            return Err(source_failure(
                "declaration successor has a foreign checked prefix",
            ));
        }
        let product_owner = authored.product().owner();
        let owner = crate::declaration_join::ExactModuleIdentity {
            unit: product_owner.unit.clone(),
            module: product_owner.module.clone(),
        };
        let expected = authored
            .compiler_source_support()
            .world_primary_type_row(&owner)
            .ok_or_else(|| source_failure("authored item lacks its issued primary binding"))?;
        // The accepted join retains the exact authored input selection. Its
        // public projection may select only that owner's canonical interface.
        let input = joined
            .context()
            .compiler_source_support()
            .world_primary_type_row(&owner)
            .ok_or_else(|| source_failure("declaration join omits the actual authored input"))?;
        if input.interface_binding != expected.interface_binding
            || input.original_binding != expected.original_binding
        {
            return Err(source_failure(
                "declaration projection substitutes its authored binding",
            ));
        }
        let actual = projection_context
            .compiler_source_support()
            .world_primary_type_row(&owner)
            .ok_or_else(|| {
                source_failure("declaration projection omits the actual authored owner")
            })?;
        if actual.interface_binding != expected.interface_binding {
            return Err(source_failure(
                "declaration projection substitutes its authored interface",
            ));
        }
        let declaration = predecessor
            .restoration
            .advance_declaration_primary(publication)?;
        let advance = declaration.with_native_completion_from(issued.compiler_context())?;
        tracing::debug!(target: "exomonad_harness::timing",
            promotion_qualifier_invocations = advance.promotion_qualifier_invocations,
            changed_primary_owners = advance.changed_owners.len(),
            "World declaration support admitted");
        let introduced = authored
            .introduced_exports()
            .iter()
            .flat_map(|export| std::iter::once(&export.head).chain(&export.children))
            .filter(|id| id.namespace != crate::declaration_join::ExportNamespace::Type)
            .map(|id| id.occurrence.as_str());
        let lexical = predecessor
            .restoration
            .inputs
            .lexical
            .declaration_successor(import_lines, joined.clone(), introduced)?;
        let mut changes = BTreeMap::new();
        let mut added = Vec::new();
        for (name, binding) in visible_changes {
            if name.is_empty() || name.contains('\0') || changes.contains_key(name) {
                return Err(source_failure("invalid declaration binding delta"));
            }
            if let Some(binding) = binding {
                if binding.occurrence != name {
                    return Err(source_failure("declaration winner has another occurrence"));
                }
                added.push(binding);
                changes.insert(name.to_owned(), true);
            } else {
                changes.insert(name.to_owned(), false);
            }
        }
        let mut additions = VisibleWorldBindings::from_published_bindings(
            predecessor.restoration.inputs.bindings.query_scope,
            added,
        )?;
        let changes = changes.into_iter().map(|(name, present)| {
            let fact = present.then(|| {
                additions
                    .entries
                    .remove(&name)
                    .expect("validated declaration winner")
            });
            (name, fact)
        });
        let world = predecessor.project_bindings_with_primary(
            predecessor.restoration.inputs.bindings.query_scope,
            changes,
            Some(WorldCellPosition {
                original_base: *program.logical().logical_id(),
                certificate: *program.certificate_sha256(),
                next_item: ordinal + 1,
                total_items: program.items().len(),
            }),
            Some(WorldPrimaryAdvance::Declaration { advance, lexical }),
        )?;
        Ok(CheckedWorldSuccessor { world })
    }
    /// Issue the compiler facts of one successful runtime prefix. The caller
    /// supplies descriptions of the actual installed delta; this owner checks
    /// them against the same captured item and retains its type/native custody.
    /// Runtime source admission and atomic installation remain runtime-owned.
    pub fn item_successor<'a>(
        self: &Arc<Self>,
        predecessor: &Arc<CompilerWorld>,
        item: &crate::checked_cell::ExactCheckedItem,
        bindings: impl IntoIterator<Item = CompilerWorldBinding<'a>>,
    ) -> Result<CheckedWorldSuccessor, CompileError> {
        let program = self.world_program();
        let ordinal = item.index();
        let issued = self
            .items()
            .get(ordinal)
            .filter(|issued| issued.checked_item() == item)
            .ok_or_else(|| source_failure("successor item belongs to another checked output"))?;
        let observed = program
            .item(ordinal)
            .ok_or_else(|| source_failure("successor item has no captured World proof"))?;
        let ordered = if ordinal == 0 {
            predecessor.logical_id() == program.logical().logical_id()
        } else {
            predecessor.position.as_ref().is_some_and(|position| {
                position.original_base == *program.logical().logical_id()
                    && position.certificate == *program.certificate_sha256()
                    && position.next_item == ordinal
                    && position.total_items == program.items().len()
            })
        };
        if !ordered
            || predecessor.restoration.producer != *program.producer_sha256()
            || predecessor.restoration.profile != program.logical.profile_sha256
        {
            return Err(source_failure(
                "successor predecessor is not this item's checked prefix",
            ));
        }
        let position = Some(WorldCellPosition {
            original_base: *program.logical().logical_id(),
            certificate: *program.certificate_sha256(),
            next_item: ordinal + 1,
            total_items: program.items().len(),
        });
        if item.requirement() == crate::checked_cell::CheckedItemRequirement::PureDiscard {
            if issued.native().is_some()
                || !observed.binders().is_empty()
                || bindings.into_iter().next().is_some()
            {
                return Err(source_failure(
                    "a checked pure discard cannot carry executable output or bindings",
                ));
            }
            let world = predecessor.project_bindings(predecessor.binding_scope(), [], position)?;
            return Ok(CheckedWorldSuccessor { world });
        }
        let native = issued.native().ok_or_else(|| {
            source_failure("declaration successor requires its checked lexical product")
        })?;
        let row = native.value_interface_certificate();
        let additions = VisibleWorldBindings::from_published_bindings(
            predecessor.restoration.inputs.bindings.query_scope,
            bindings,
        )?;
        if additions.entries.len() != observed.binders().len() {
            return Err(source_failure(
                "runtime delta does not cover this item's captured binders",
            ));
        }
        for binder in observed.binders() {
            let fact = additions
                .entries
                .get(binder.name())
                .ok_or_else(|| source_failure("runtime delta omits a captured binder"))?;
            if fact.session_var.raw() != binder.varid()
                || fact.symbol.module != binder.module()
                || fact.symbol.occurrence != binder.name()
                || fact.symbol.namespace != "value"
                || fact.symbol.record_parent.is_some()
                || Some(fact.row.owner().gen.0) != observed.generation()
                || row
                    .as_ref()
                    .is_none_or(|row| !row.same_world_type_row(&fact.row))
            {
                return Err(source_failure(
                    "runtime delta has another captured binder or row",
                ));
            }
        }
        let advance = predecessor
            .restoration
            .primary_inputs
            .native_completion_delta(issued.compiler_context())?;
        let world = predecessor.project_bindings_with_primary(
            predecessor.restoration.inputs.bindings.query_scope,
            additions
                .entries
                .into_iter()
                .map(|(name, fact)| (name, Some(fact))),
            position,
            advance.map(WorldPrimaryAdvance::NativeCompletion),
        )?;
        Ok(CheckedWorldSuccessor { world })
    }
}

/// Runtime completion can advance without changing the compiler namespace.
/// Only a declaration also replaces the lexical surface.
enum WorldPrimaryAdvance {
    NativeCompletion(crate::declaration_context::WorldPrimaryInputs),
    Declaration {
        advance: crate::declaration_context::WorldPrimaryProgramSupport,
        lexical: CompilerWorldLexicalSurface,
    },
}

/// A declaration delta prepared against one exact public World owner.
/// Runtime still authenticates its publication ticket and owns the commit.
pub struct CompilerWorldDeclarationPublication {
    base: Arc<CompilerWorld>,
    advance: crate::declaration_context::WorldPrimaryProgramSupport,
    lexical: CompilerWorldLexicalSurface,
}

impl CompilerWorld {
    /// Prepare the common joined publication before the runtime commit claim.
    /// The runtime supplies the same winning names used to retire public
    /// bindings. A cumulative join may also contain older hidden exports.
    /// The primary owner validates the facade's exact issued binding and keeps
    /// the coherent context and inputs together in the returned product.
    pub fn prepare_declaration_publication(
        self: &Arc<Self>,
        publication: &crate::declaration_join::PublicationComposition,
        import_lines: Vec<String>,
        declared_names: &[String],
    ) -> Result<CompilerWorldDeclarationPublication, CompileError> {
        let joined = publication.join();
        let advance = self.restoration.advance_declaration_primary(publication)?;
        let lexical = self.restoration.inputs.lexical.declaration_successor(
            import_lines,
            joined.clone(),
            declared_names.iter().map(String::as_str),
        )?;
        Ok(CompilerWorldDeclarationPublication {
            base: self.clone(),
            advance,
            lexical,
        })
    }

    /// Project a completed checked execution onto the latest public compiler
    /// product. Runtime still owns source gates, binding publication and the
    /// atomic installation of this prospective immutable product.
    pub fn promote_private_bindings<'a>(
        self: &Arc<Self>,
        original_public: &Arc<Self>,
        private: &Arc<Self>,
        target_scope: u64,
        progress: &CompletedPrivateCompilerProgress,
        declaration: Option<CompilerWorldDeclarationPublication>,
        visible_changes: impl IntoIterator<Item = (&'a str, Option<(tidepool_repr::SessionVarId, u64)>)>,
    ) -> Result<Arc<Self>, CompileError> {
        let checked_prefix = match progress {
            CompletedPrivateCompilerProgress::Checked(frontier) => {
                frontier.validate_publication(
                    original_public,
                    private,
                    PrivateSettledKind::Checked,
                )?;
                true
            }
            CompletedPrivateCompilerProgress::TerminalPrefix(frontier) => {
                frontier.validate_publication(
                    original_public,
                    private,
                    PrivateSettledKind::TerminalPrefix,
                )?;
                true
            }
            CompletedPrivateCompilerProgress::HostChanged(frontier) => {
                frontier.validate_publication(
                    original_public,
                    private,
                    PrivateSettledKind::Host,
                )?;
                false
            }
            CompletedPrivateCompilerProgress::Unchanged => {
                return Err(source_failure(
                    "private publication progress is not promotable",
                ));
            }
        };
        if private.restoration.producer != original_public.restoration.producer
            || private.restoration.profile != original_public.restoration.profile
            || self.restoration.producer != private.restoration.producer
            || self.restoration.profile != private.restoration.profile
            || original_public.restoration.inputs.sources.seal()
                != private.restoration.inputs.sources.seal()
            || self.restoration.inputs.sources.seal() != private.restoration.inputs.sources.seal()
        {
            return Err(source_failure(
                "private publication has an incomplete or foreign checked lineage",
            ));
        }
        self.validate_private_promotion(original_public, private, target_scope)?;
        let completed = private.restoration.primary_inputs.context();
        let primary = if let Some(declaration) = declaration {
            if !checked_prefix {
                return Err(source_failure(
                    "host-only publication cannot carry a declaration successor",
                ));
            }
            if !Arc::ptr_eq(&declaration.base, self) {
                return Err(source_failure(
                    "declaration publication belongs to another World",
                ));
            }
            Some(WorldPrimaryAdvance::Declaration {
                advance: declaration.advance.with_native_completion_from(completed)?,
                lexical: declaration.lexical,
            })
        } else {
            self.restoration
                .primary_inputs
                .native_completion_delta(completed)?
                .map(WorldPrimaryAdvance::NativeCompletion)
        };
        let changes = Self::private_binding_changes(private, self, visible_changes)?;
        self.project_bindings_with_primary(target_scope, changes, None, primary)
    }

    fn validate_private_promotion(
        self: &Arc<Self>,
        original_public: &Arc<Self>,
        private: &Arc<Self>,
        target_scope: u64,
    ) -> Result<(), CompileError> {
        if private.restoration.producer != original_public.restoration.producer
            || private.restoration.profile != original_public.restoration.profile
            || self.restoration.producer != private.restoration.producer
            || self.restoration.profile != private.restoration.profile
            || original_public.restoration.inputs.sources.seal()
                != private.restoration.inputs.sources.seal()
            || self.restoration.inputs.sources.seal() != private.restoration.inputs.sources.seal()
        {
            return Err(source_failure(
                "private publication has an incomplete or foreign checked lineage",
            ));
        }
        if self.restoration.inputs.bindings.query_scope != target_scope {
            return Err(source_failure(
                "public compiler projection belongs to another scope",
            ));
        }
        Ok(())
    }

    fn private_binding_changes<'a>(
        private: &Arc<Self>,
        latest: &Arc<Self>,
        visible_changes: impl IntoIterator<Item = (&'a str, Option<(tidepool_repr::SessionVarId, u64)>)>,
    ) -> Result<BTreeMap<String, Option<WorldBindingFact>>, CompileError> {
        let mut changes = BTreeMap::new();
        for (name, binding) in visible_changes {
            crate::host_work::checkpoint()?;
            if name.is_empty() || name.contains('\0') || changes.contains_key(name) {
                return Err(source_failure("invalid or duplicate promotion occurrence"));
            }
            let fact = match binding {
                None => None,
                Some((id, defining_scope)) => {
                    let matches = |fact: &&WorldBindingFact| {
                        fact.session_var == id && fact.defining_scope == defining_scope
                    };
                    let fact = private
                        .restoration
                        .inputs
                        .bindings
                        .entries
                        .get(name)
                        .filter(matches)
                        .or_else(|| {
                            latest
                                .restoration
                                .inputs
                                .bindings
                                .entries
                                .get(name)
                                .filter(matches)
                        })
                        .ok_or_else(|| {
                            source_failure("runtime promotion has no same issued compiler binding")
                        })?;
                    Some(fact.clone())
                }
            };
            changes.insert(name.to_owned(), fact);
        }
        Ok(changes)
    }

    /// Project accepted visible host rows into a private World. Each row is
    /// issued by the host interface that installed the runtime binding; this
    /// operation preserves any completed checked prefix and its position.
    pub fn with_visible_host_bindings<'a>(
        self: &Arc<Self>,
        target_scope: u64,
        bindings: impl IntoIterator<Item = CompilerWorldHostBinding<'a>>,
    ) -> Result<CompilerWorldHostSuccessor, CompileError> {
        self.with_visible_host_bindings_resuming(target_scope, bindings, None)
    }

    /// Extend one private World with accepted host rows while carrying the
    /// exact host-binding progress already applied to that same lineage.
    pub fn with_visible_host_bindings_resuming<'a>(
        self: &Arc<Self>,
        target_scope: u64,
        bindings: impl IntoIterator<Item = CompilerWorldHostBinding<'a>>,
        prior_progress: Option<Arc<PrivateHostBindingProgress>>,
    ) -> Result<CompilerWorldHostSuccessor, CompileError> {
        let mut progress = Vec::new();
        let mut compiler_bindings = Vec::new();
        for binding in bindings {
            let row = binding.row()?;
            progress.push(PrivateHostBindingProgressBinding {
                occurrence: binding.occurrence.to_owned(),
                symbol: binding.symbol.clone(),
                session_var: binding.session_var,
                defining_scope: binding.defining_scope,
                row: row.clone(),
                kind: binding.kind(),
            });
            compiler_bindings.push(CompilerWorldBinding::from_checked_value(
                binding.occurrence,
                binding.symbol,
                binding.session_var,
                binding.defining_scope,
                row,
            ));
        }
        let additions = VisibleWorldBindings::from_published_bindings(
            self.restoration.inputs.bindings.query_scope,
            compiler_bindings,
        )?;
        if additions.entries.is_empty() {
            let extension = Arc::new(PrivateHostBindingProgress { bindings: progress });
            let progress = match prior_progress {
                Some(prior) => PrivateHostBindingProgress::resumed_from(&prior, &extension)?,
                None => extension,
            };
            return Ok(CompilerWorldHostSuccessor {
                predecessor: self.clone(),
                world: self.clone(),
                progress,
            });
        }
        for (occurrence, fact) in &additions.entries {
            if fact.symbol.occurrence != occurrence.as_str()
                || fact.row.world_issuer().0 != self.restoration.producer
            {
                return Err(source_failure(
                    "visible host binding has a foreign compiler issuer",
                ));
            }
        }
        let world = self.project_bindings_with_primary(
            target_scope,
            additions
                .entries
                .into_iter()
                .map(|(occurrence, fact)| (occurrence, Some(fact))),
            self.position.clone(),
            None,
        )?;
        let extension = Arc::new(PrivateHostBindingProgress { bindings: progress });
        let progress = prior_progress
            .map(|prior| PrivateHostBindingProgress::resumed_from(&prior, &extension))
            .transpose()?
            .unwrap_or(extension);
        Ok(CompilerWorldHostSuccessor {
            predecessor: self.clone(),
            world,
            progress,
        })
    }

    /// Extend the held primary with only canonical TYPE roles selected by
    /// the original signature owners. Native choices and lexical source
    /// authority remain with the existing primary owner.
    pub(crate) fn with_imported_type_interfaces<'a>(
        self: &Arc<Self>,
        contexts: impl IntoIterator<Item = &'a Arc<crate::declaration_context::SelectedTypeInterfaces>>,
    ) -> Result<Arc<Self>, CompileError> {
        self.with_primary_and_lexical(contexts, None)
    }

    fn with_primary_and_lexical<'a>(
        self: &Arc<Self>,
        contexts: impl IntoIterator<Item = &'a Arc<crate::declaration_context::SelectedTypeInterfaces>>,
        lexical: Option<&CompilerWorldLexicalSurface>,
    ) -> Result<Arc<Self>, CompileError> {
        let prior = &self.restoration;
        let advance = prior.primary_inputs.import_type_interfaces(contexts)?;
        let lexical_changed =
            lexical.is_some_and(|lexical| prior.inputs.lexical.observation != lexical.observation);
        if advance.changed_owners.is_empty() && !lexical_changed {
            return Ok(self.clone());
        }
        let mut inputs = prior.inputs.clone();
        let primary_inputs = advance.primary.clone();
        if let Some(lexical) = lexical {
            inputs.lexical = lexical.clone();
        }
        let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
        inputs.directory = directory.clone();
        let mut rows = WorldColdRows {
            producer: prior.producer,
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: crate::declaration_context::original_inputs::OriginalInputArenaTable::with_byte_limit(capture_allowance()?),
            diagnostics: None,
        };
        let mut runtime_materializer = Materializer::new(&prior.runtime_context_blocks);
        let primary_root = runtime_materializer
            .materialize_context(
                Some(&prior.primary_root),
                &primary_inputs.context().snapshot(),
            )
            .map_err(|error| source_failure(error.to_string()))?;
        let runtime_staged = runtime_materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let runtime_context_blocks = prior
            .runtime_context_blocks
            .replace_roots(&runtime_staged, vec![*primary_root.root().cid()])
            .map_err(|error| source_failure(error.to_string()))?;
        let mut materializer = Materializer::new(&prior.primary_blocks);
        let mut association_facts = prior.primary_associations.facts().clone();
        let mut primary_changes = Vec::new();
        let mut remaining_raw = capture_allowance()?;
        let support = advance.primary.inputs().compiler_source_support();
        for (ordinal, owner) in advance.changed_owners.iter().enumerate() {
            let selected = support
                .compiler_primary_input(owner)?
                .ok_or_else(|| source_failure("TYPE delta omits its issued primary row"))?;
            if selected.original().is_some() {
                return Err(source_failure("TYPE delta cannot select an implementation"));
            }
            let (row, fact) = materialize_primary_type_row(
                &selected,
                &prior.producer,
                directory.path(),
                ordinal,
                &mut rows,
                &mut materializer,
                &mut remaining_raw,
            )?;
            if association_facts
                .insert(selected.owner().clone(), fact)
                .is_some_and(|old| old != fact)
            {
                return Err(source_failure(
                    "TYPE delta changes an existing exact primary association",
                ));
            }
            primary_changes.push(world_array(vec![
                world_text(owner.unit.clone()),
                world_text(owner.module.clone()),
                row,
            ]));
        }
        let primary_associations = materializer
            .materialize_map(Some(&prior.primary_associations), &association_facts)
            .map_err(|error| source_failure(error.to_string()))?;
        let lexical_root = if lexical_changed {
            inputs
                .lexical
                .materialize(primary_inputs.context(), &mut materializer)?
        } else {
            prior.lexical_root
        };
        let staged = materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let changed_blocks = staged
            .blocks()
            .iter()
            .map(|(cid, bytes)| world_array(vec![world_blob(cid.to_bytes()), world_blob(bytes)]))
            .collect();
        let roots = SemanticRoots {
            primary: *primary_root.root().cid(),
            associations: *primary_associations.root().cid(),
            bindings: *prior.bindings.root().cid(),
            lexical: lexical_root,
        };
        let primary_blocks = prior
            .primary_blocks
            .replace_roots(
                &staged,
                vec![roots.associations, roots.bindings, roots.lexical],
            )
            .map_err(|error| source_failure(error.to_string()))?;
        let product = world_restoration_product(
            &roots,
            inputs.sources.seal(),
            &prior.producer,
            &prior.profile,
            inputs.bindings.query_scope,
        )?;
        let logical_id = world_digest(&product);
        let compiler_input_identity = compiler_input_identity(
            &roots,
            inputs.sources.seal(),
            &prior.producer,
            &prior.profile,
            inputs.bindings.query_scope,
        )?;
        let acquisition = rows
            .arenas
            .acquisition(rows.images.into_values().collect())?;
        let descriptor = crate::declaration_context::original_inputs::OriginalInputDescriptor::new(
            vec![
                world_text("TPCWSUCC6"),
                world_blob(&product),
                world_array(changed_blocks),
                world_array(primary_changes),
                world_array(Vec::new()),
                world_array(Vec::new()),
            ],
            acquisition,
            Vec::new(),
        );
        let restoration = Arc::new(CompilerWorldRestoration {
            logical_id,
            compiler_input_identity,
            inputs,
            product: product.into(),
            primary_root,
            runtime_context_blocks,
            primary_blocks,
            primary_associations,
            primary_inputs: advance.primary,
            bindings: prior.bindings.clone(),
            binding_rows: prior.binding_rows.clone(),
            dependency_rows: prior.dependency_rows.clone(),
            lexical_root,
            producer: prior.producer,
            profile: prior.profile,
            descriptor,
            successor: Some(WorldSuccessorAcquisition {
                predecessor: *self.logical_id(),
                realization: self.realization.clone(),
                cold: Mutex::new(None),
            }),
        });
        Ok(Arc::new(Self {
            restoration,
            realization: Arc::new(Mutex::new(None)),
            position: None,
        }))
    }

    fn project_bindings(
        self: &Arc<Self>,
        query_scope: u64,
        changes: impl IntoIterator<Item = (String, Option<WorldBindingFact>)>,
        position: Option<WorldCellPosition>,
    ) -> Result<Arc<Self>, CompileError> {
        self.project_bindings_with_primary(query_scope, changes, position, None)
    }

    fn project_bindings_with_primary(
        self: &Arc<Self>,
        query_scope: u64,
        changes: impl IntoIterator<Item = (String, Option<WorldBindingFact>)>,
        position: Option<WorldCellPosition>,
        primary: Option<WorldPrimaryAdvance>,
    ) -> Result<Arc<Self>, CompileError> {
        let prior = &self.restoration;
        let delta = prior.inputs.bindings.advance(query_scope, changes)?;
        if primary.is_none()
            && delta.occurrences.is_empty()
            && query_scope == prior.inputs.bindings.query_scope
        {
            // The settled frontier authenticates the wrapper. Only immutable
            // inputs and the worker's revalidated residency hint are shared.
            return Ok(Arc::new(Self {
                restoration: Arc::clone(prior),
                realization: Arc::clone(&self.realization),
                position,
            }));
        }
        let mut inputs = prior.inputs.clone();
        let primary_inputs = match &primary {
            None => prior.primary_inputs.clone(),
            Some(WorldPrimaryAdvance::NativeCompletion(completed)) => completed.clone(),
            Some(WorldPrimaryAdvance::Declaration { advance, lexical }) => {
                inputs.lexical = lexical.clone();
                advance.primary.clone()
            }
        };
        let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
        inputs.directory = directory.clone();
        inputs.bindings = delta.bindings;
        let superseded = inputs.lexical.unavailable.supersede(
            delta
                .occurrences
                .iter()
                .filter(|name| inputs.bindings.entries.contains_key(*name))
                .map(String::as_str),
        );
        if query_scope != prior.inputs.bindings.query_scope {
            let restoration = inputs.prepare_for(primary_inputs, prior.producer, prior.profile)?;
            return Ok(Arc::new(Self {
                restoration,
                realization: Arc::new(Mutex::new(None)),
                position,
            }));
        }
        let mut facts = prior.bindings.facts().clone();
        let mut row_roots = prior.binding_rows.clone();
        let mut visible_changes = BTreeMap::new();
        let mut staged_dependencies = BTreeMap::new();
        let mut row_changes = BTreeMap::new();
        let mut remaining_rows = capture_allowance()?;
        let mut rows = WorldColdRows {
            producer: prior.producer,
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: crate::declaration_context::original_inputs::OriginalInputArenaTable::with_byte_limit(capture_allowance()?),
            diagnostics: None,
        };
        let mut materializer = Materializer::new(&prior.primary_blocks);
        let mut primary_root = prior.primary_root.clone();
        let mut runtime_context_blocks = prior.runtime_context_blocks.clone();
        let mut primary_associations = prior.primary_associations.clone();
        let mut primary_changes = Vec::new();
        let mut lexical_root = prior.lexical_root;
        if primary.is_some() {
            let mut runtime_materializer = Materializer::new(&prior.runtime_context_blocks);
            primary_root = runtime_materializer
                .materialize_context(
                    Some(&prior.primary_root),
                    &primary_inputs.context().snapshot(),
                )
                .map_err(|error| source_failure(error.to_string()))?;
            let runtime_staged = runtime_materializer
                .finish()
                .map_err(|error| source_failure(error.to_string()))?;
            runtime_context_blocks = prior
                .runtime_context_blocks
                .replace_roots(&runtime_staged, vec![*primary_root.root().cid()])
                .map_err(|error| source_failure(error.to_string()))?;
        }
        if let Some(WorldPrimaryAdvance::Declaration { advance, .. }) = &primary {
            let mut associations = prior.primary_associations.facts().clone();
            let support = advance.primary.inputs().compiler_source_support();
            for (ordinal, owner) in advance.changed_owners.iter().enumerate() {
                let selected = support.compiler_primary_input(owner)?.ok_or_else(|| {
                    source_failure("declaration delta omits its issued primary row")
                })?;
                let (row, fact) = materialize_primary_type_row(
                    &selected,
                    &prior.producer,
                    directory.path(),
                    ordinal,
                    &mut rows,
                    &mut materializer,
                    &mut remaining_rows,
                )?;
                associations.insert(selected.owner().clone(), fact);
                primary_changes.push(world_array(vec![
                    world_text(&owner.unit),
                    world_text(&owner.module),
                    row,
                ]));
            }
            primary_associations = materializer
                .materialize_map(Some(&prior.primary_associations), &associations)
                .map_err(|error| source_failure(error.to_string()))?;
        }
        if superseded || matches!(primary, Some(WorldPrimaryAdvance::Declaration { .. })) {
            lexical_root = inputs
                .lexical
                .materialize(primary_inputs.context(), &mut materializer)?;
        }
        for owner in delta.rows {
            let selected = inputs.bindings.rows.get(&owner);
            let previous = prior.inputs.bindings.rows.get(&owner);
            if let Some(artifact) = selected {
                if previous.is_some_and(|old| old.same_world_type_row(artifact)) {
                    if !row_roots.contains_key(&owner) {
                        return Err(source_failure(
                            "predecessor checked row lacks its semantic root",
                        ));
                    }
                    continue;
                }
                let (transport, row_fact) = encode_checked_value_row(
                    artifact,
                    &mut rows,
                    &prior.dependency_rows,
                    &mut staged_dependencies,
                    &mut remaining_rows,
                )?;
                let root = materializer
                    .materialize_value(&row_fact)
                    .map_err(|error| source_failure(error.to_string()))?;
                if let Some(old) = previous {
                    let old_root = *row_roots
                        .get(&owner)
                        .ok_or_else(|| source_failure("predecessor row lacks its semantic root"))?;
                    record_row_change(&mut row_changes, old_root, -1, old.type_product())?;
                }
                record_row_change(&mut row_changes, root, 1, artifact.type_product())?;
                row_roots.insert(owner, root);
                let entry = artifact.type_product().leaf_entry();
                visible_changes.insert(
                    (
                        entry.descriptor.owner.unit.clone(),
                        entry.descriptor.owner.module.clone(),
                    ),
                    transport,
                );
            } else if let Some(old) = previous {
                let old_root = row_roots
                    .remove(&owner)
                    .ok_or_else(|| source_failure("predecessor row lacks its semantic root"))?;
                record_row_change(&mut row_changes, old_root, -1, old.type_product())?;
                let interface = old.certified_interface().interface();
                visible_changes.insert(
                    (interface.unit().to_owned(), interface.module().to_owned()),
                    ciborium::value::Value::Null,
                );
            }
        }
        let (dependency_rows, dependency_changes) =
            settle_dependency_rows(&prior.dependency_rows, row_changes, staged_dependencies)?;
        for occurrence in delta.occurrences {
            let Some(fact) = inputs.bindings.entries.get(&occurrence) else {
                facts.remove(&occurrence);
                continue;
            };
            let row = *row_roots
                .get(&fact.row.owner().module_name())
                .ok_or_else(|| source_failure("captured binder lacks its row root"))?;
            facts.insert(
                occurrence,
                WorldBindingSnapshotFact::from_binding(fact, row),
            );
        }
        let bindings = materializer
            .materialize_map(Some(&prior.bindings), &facts)
            .map_err(|error| source_failure(error.to_string()))?;
        let staged = materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let changed_blocks = staged
            .blocks()
            .iter()
            .map(|(cid, bytes)| world_array(vec![world_blob(cid.to_bytes()), world_blob(bytes)]))
            .collect();
        let roots = SemanticRoots {
            primary: *primary_root.root().cid(),
            associations: *primary_associations.root().cid(),
            bindings: *bindings.root().cid(),
            lexical: lexical_root,
        };
        let primary_blocks = prior
            .primary_blocks
            .replace_roots(
                &staged,
                vec![roots.associations, roots.bindings, roots.lexical],
            )
            .map_err(|error| source_failure(error.to_string()))?;
        let product = world_restoration_product(
            &roots,
            inputs.sources.seal(),
            &prior.producer,
            &prior.profile,
            query_scope,
        )?;
        let logical_id = world_digest(&product);
        let compiler_input_identity = compiler_input_identity(
            &roots,
            inputs.sources.seal(),
            &prior.producer,
            &prior.profile,
            inputs.bindings.query_scope,
        )?;
        let acquisition = rows
            .arenas
            .acquisition(rows.images.into_values().collect())?;
        let descriptor = crate::declaration_context::original_inputs::OriginalInputDescriptor::new(
            vec![
                world_text("TPCWSUCC6"),
                world_blob(&product),
                world_array(changed_blocks),
                world_array(primary_changes),
                world_array(
                    visible_changes
                        .into_iter()
                        .map(|((unit, module), row)| {
                            world_array(vec![world_text(unit), world_text(module), row])
                        })
                        .collect(),
                ),
                world_array(dependency_changes),
            ],
            acquisition,
            Vec::new(),
        );
        let restoration = Arc::new(CompilerWorldRestoration {
            logical_id,
            compiler_input_identity,
            inputs,
            product: product.into(),
            primary_root,
            runtime_context_blocks,
            primary_blocks,
            primary_associations,
            primary_inputs,
            bindings,
            binding_rows: row_roots,
            dependency_rows,
            lexical_root,
            producer: prior.producer,
            profile: prior.profile,
            descriptor,
            successor: Some(WorldSuccessorAcquisition {
                predecessor: *self.logical_id(),
                realization: self.realization.clone(),
                cold: Mutex::new(None),
            }),
        });
        Ok(Arc::new(CompilerWorld {
            restoration,
            realization: Arc::new(Mutex::new(None)),
            position,
        }))
    }
}

pub use tidepool_extract_report::world_query::{
    ClosedModuleAbsence, WorldAnswer, WorldModuleOrigin, WorldModuleReceipt, WorldModuleResolution,
    WorldObservationOutcome, WorldObservationQuestion, WorldQueryRejection,
};

#[derive(Clone, Debug)]
pub struct WorldQueryResult {
    world: Arc<CompilerWorld>,
    question: PublicModuleQuestion,
    answer: WorldAnswer,
}

impl WorldQueryResult {
    pub fn world(&self) -> &Arc<CompilerWorld> {
        &self.world
    }
    pub fn question(&self) -> &PublicModuleQuestion {
        &self.question
    }
    pub fn resolution(&self) -> WorldModuleResolution {
        self.answer.resolution()
    }
    pub fn defining_module(&self) -> Option<&WorldModuleReceipt> {
        self.answer.defining_module()
    }
    pub fn answer(&self) -> &WorldAnswer {
        &self.answer
    }
    pub fn into_answer(self) -> WorldAnswer {
        self.answer
    }
}

/// A scoped answer issued only by an actual admitted service operation.
/// Runtime END, cancellation and the current actor view remain separate gates.
#[derive(Clone, Debug)]
pub struct ScopedWorldQueryResult {
    world: Arc<CompilerWorld>,
    question: WorldObservationQuestion,
    decoded: tidepool_extract_report::world_query::DecodedWorldObservation,
}
impl ScopedWorldQueryResult {
    pub fn world(&self) -> &Arc<CompilerWorld> {
        &self.world
    }
    pub fn question(&self) -> &WorldObservationQuestion {
        &self.question
    }
    pub fn provenance(&self) -> &crate::inspection::ScopeProvenance {
        &self.decoded.provenance
    }
    pub fn into_outcome(self) -> WorldObservationOutcome {
        self.decoded.outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captured(path: &str, body: &[u8]) -> CapturedCompilerSourceRoot {
        CapturedCompilerSourceRoot {
            manifest: SourceRootManifest::from_file_digests([(
                PathBuf::from(path),
                blake3::hash(body).to_hex().to_string(),
            )])
            .unwrap(),
            bodies: BTreeMap::from([(PathBuf::from(path), Arc::from(body))]),
        }
    }

    #[test]
    fn captured_sources_reject_changed_body_and_namespace_escape() {
        let mut changed = captured("Module.hs", b"module Module where\nx = 1\n");
        changed.bodies.insert(
            PathBuf::from("Module.hs"),
            Arc::from(&b"module Module where\nx = 2\n"[..]),
        );
        assert!(CapturedCompilerSources::from_captured_roots(
            vec![changed],
            Arc::from(&b"owner"[..]),
            Arc::new(())
        )
        .is_err());
        for path in [
            "../Module.hs",
            "nested//Module.hs",
            "nested/./Module.hs",
            "nested/Module.hs/",
        ] {
            let escaped = captured(path, b"module Module where\n");
            assert!(
                CapturedCompilerSources::from_captured_roots(
                    vec![escaped],
                    Arc::from(&b"owner"[..]),
                    Arc::new(())
                )
                .is_err(),
                "{path}"
            );
        }
        let mut mismatched = captured("nested/Module.hs", b"module Module where\n");
        mismatched.manifest = captured("nested//Module.hs", b"module Module where\n").manifest;
        assert!(CapturedCompilerSources::from_captured_roots(
            vec![mismatched],
            Arc::from(&b"owner"[..]),
            Arc::new(())
        )
        .is_err());
        let mut widened = captured("Module.hs", b"module Module where\n");
        widened.bodies.insert(
            PathBuf::from("Later.hs"),
            Arc::from(&b"module Later where\n"[..]),
        );
        assert!(CapturedCompilerSources::from_captured_roots(
            vec![widened],
            Arc::from(&b"owner"[..]),
            Arc::new(())
        )
        .is_err());
    }

    #[test]
    fn captured_source_wire_uses_complete_utf8_path_order() {
        let bodies: BTreeMap<PathBuf, Arc<[u8]>> = [
            (
                "Tidepool/Effects/Core.hs",
                &b"module Tidepool.Effects.Core where"[..],
            ),
            ("Tidepool/Effects.hs", &b"module Tidepool.Effects where"[..]),
            (
                "Tidepool/Actor/Source.hs",
                &b"module Tidepool.Actor.Source where"[..],
            ),
            ("Tidepool/Actor.hs", &b"module Tidepool.Actor where"[..]),
            ("Tidepool/É.hs", &b"module Tidepool.Unicode where"[..]),
        ]
        .into_iter()
        .map(|(path, body)| (PathBuf::from(path), Arc::from(body)))
        .collect();
        let root = CapturedCompilerSourceRoot {
            manifest: SourceRootManifest::from_file_digests(
                bodies
                    .iter()
                    .map(|(path, body)| (path.clone(), blake3::hash(body).to_hex().to_string())),
            )
            .unwrap(),
            bodies,
        };
        // This fixture distinguishes component order from the receiving codec's
        // full-string order, rather than relying on the production sort twice.
        let captured = CapturedCompilerSources::from_captured_roots(
            vec![root.clone(), root],
            Arc::from(&b"owner"[..]),
            Arc::new(()),
        )
        .unwrap();
        fn count(input: &mut &[u8]) -> usize {
            let (word, rest) = input.split_at(4);
            *input = rest;
            u32::from_le_bytes(word.try_into().unwrap()) as usize
        }
        fn frame<'a>(input: &mut &'a [u8]) -> &'a [u8] {
            let length = count(input);
            let (value, rest) = input.split_at(length);
            *input = rest;
            value
        }
        let mut input = &captured.encoded()[8..];
        assert_eq!(frame(&mut input), b"owner");
        assert_eq!(count(&mut input), 2);
        for _ in 0..2 {
            assert_eq!(count(&mut input), 5);
            let mut paths = Vec::new();
            for _ in 0..5 {
                paths.push(std::str::from_utf8(frame(&mut input)).unwrap());
                frame(&mut input);
            }
            assert_eq!(
                paths,
                [
                    "Tidepool/Actor.hs",
                    "Tidepool/Actor/Source.hs",
                    "Tidepool/Effects.hs",
                    "Tidepool/Effects/Core.hs",
                    "Tidepool/É.hs"
                ]
            );
            assert!(paths
                .windows(2)
                .all(|pair| pair[0].as_bytes() < pair[1].as_bytes()));
        }
        assert!(input.is_empty());
    }

    #[test]
    fn ordered_roots_and_unimported_bodies_bind_source_capture() {
        let a = captured("Module.hs", b"module Module where\nx = 1\n");
        let b = captured("Module.hs", b"module Module where\nx = 2\n");
        let make = |roots| {
            CapturedCompilerSources::from_captured_roots(
                roots,
                Arc::from(&b"owner"[..]),
                Arc::new(()),
            )
            .unwrap()
        };
        let ab = make(vec![a.clone(), b.clone()]);
        let ba = make(vec![b, a.clone()]);
        assert_ne!(ab.seal(), ba.seal());
        let mut extra = a;
        extra.bodies.insert(
            PathBuf::from("Unimported.hs"),
            Arc::from(&b"module Unimported where\ny = True\n"[..]),
        );
        extra.manifest = SourceRootManifest::from_file_digests(
            extra
                .bodies
                .iter()
                .map(|(path, body)| (path.clone(), blake3::hash(body).to_hex().to_string())),
        )
        .unwrap();
        assert_ne!(
            make(vec![extra]).seal(),
            make(vec![captured("Module.hs", b"module Module where\nx = 1\n")]).seal()
        );
    }
}

pub(crate) fn world_bytes(value: &ciborium::value::Value) -> Result<Vec<u8>, CompileError> {
    crate::host_work::record_host_work(crate::host_work::HostWorkCounter::SemanticEncoding, 1);
    struct Bounded {
        bytes: Vec<u8>,
        remaining: u64,
    }
    impl std::io::Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() as u64 > self.remaining {
                return Err(std::io::Error::other(
                    "compiler world encoding exceeds capture allowance",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            self.remaining -= bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Bounded {
        bytes: Vec::new(),
        remaining: capture_allowance()?,
    };
    ciborium::ser::into_writer(value, &mut writer).map_err(|e| source_failure(e.to_string()))?;
    crate::host_work::record_host_work(
        crate::host_work::HostWorkCounter::ScopeEncodedByte,
        writer.bytes.len() as u64,
    );
    Ok(writer.bytes)
}

fn world_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            write!(out, "{b:02x}").expect("String formatting");
            out
        })
}
pub(crate) fn world_digest(bytes: &[u8]) -> [u8; 32] {
    crate::host_work::record_host_work(
        crate::host_work::HostWorkCounter::SemanticDigestInputByte,
        bytes.len() as u64,
    );
    Sha256::digest(bytes).into()
}

fn world_restoration_product(
    roots: &SemanticRoots,
    source_seal: &[u8; 32],
    producer: &[u8; 32],
    profile: &[u8; 32],
    query_scope: u64,
) -> Result<Vec<u8>, CompileError> {
    world_bytes(&world_array(vec![
        world_text("TPCWREST"),
        6u64.into(),
        world_blob(roots.primary.to_bytes()),
        world_blob(source_seal),
        world_blob(producer),
        world_blob(profile),
        query_scope.into(),
        world_blob(roots.associations.to_bytes()),
        world_blob(roots.bindings.to_bytes()),
        world_blob(roots.lexical.to_bytes()),
    ]))
}

fn compiler_input_identity(
    roots: &SemanticRoots,
    source_seal: &[u8; 32],
    producer: &[u8; 32],
    profile: &[u8; 32],
    query_scope: u64,
) -> Result<[u8; 32], CompileError> {
    Ok(world_digest(&world_bytes(&world_array(vec![
        world_text("TPCWINPUT1"),
        world_blob(source_seal),
        world_blob(producer),
        world_blob(profile),
        query_scope.into(),
        world_blob(roots.associations.to_bytes()),
        world_blob(roots.bindings.to_bytes()),
        world_blob(roots.lexical.to_bytes()),
    ]))?))
}

fn world_text(value: impl Into<String>) -> ciborium::value::Value {
    ciborium::value::Value::Text(value.into())
}
fn world_blob(bytes: impl AsRef<[u8]>) -> ciborium::value::Value {
    ciborium::value::Value::Bytes(bytes.as_ref().to_vec())
}
fn world_array(values: Vec<ciborium::value::Value>) -> ciborium::value::Value {
    ciborium::value::Value::Array(values)
}
fn world_path(path: &Path) -> Result<ciborium::value::Value, CompileError> {
    path.to_str()
        .filter(|v| path.is_absolute() && !v.contains('\0'))
        .map(world_text)
        .ok_or_else(|| source_failure("world input path must be absolute UTF-8"))
}

fn binding_capture_refusal(estimated: u64, allowance: u64) -> CompileError {
    source_failure(format!("compiler binding capture/staging reservation requires {estimated} bytes; configured capture allowance is {allowance} bytes; actual encoded size UNKNOWN"))
}

// Bound the actual fixed HAMT representation before copying borrowed fields.
// SHA256 has at most 52 five-bit routing levels. Charge each occurrence for an
// entire private path: every node header plus a CID edge, even though real
// paths share nodes. This is 4759 bytes plus borrowed strings per occurrence,
// roughly 0.9 million small occurrences under the default 4 GiB capture allowance.
// It reserves staging work, not actual encoded bytes or optional cache retention.
// The separate row-fact check includes its exact requirements. If real workloads
// hit this pessimistic reservation, use actual-path preflight in Materializer.
fn binding_metadata_bound(fields: [usize; 5], parent_bytes: usize) -> Result<u64, CompileError> {
    let cid_link: u64 = 9 + 9 + 39;
    let hamt_node = 9 + (9 + 4) + 9;
    let routing = 52 * (hamt_node + cid_link);
    let key_bucket_heads = 5 * 9;
    let binding_heads = 2 * 9 + 5 * 9 + 3 * 9 + cid_link;
    fields.into_iter().chain([parent_bytes]).try_fold(
        routing + key_bucket_heads + binding_heads,
        |size, field| {
            size.checked_add(field as u64)
                .ok_or_else(source_size_failure)
        },
    )
}

fn binding_row_metadata_bound(
    unit: &str,
    module: &str,
    requires: &[crate::declaration_join::ExactModuleIdentity],
) -> Result<u64, CompileError> {
    // Complete row facts also reserve the binding and dependency manifest below.
    let fixed = 2 * 9 + 2 * 9 + 4 * (9 + 32) + (9 + 32) + 9;
    requires.iter().try_fold(
        fixed + unit.len() as u64 + module.len() as u64,
        |size, key| {
            size.checked_add(3 * 9)
                .and_then(|n| n.checked_add(key.unit.len() as u64))
                .and_then(|n| n.checked_add(key.module.len() as u64))
                .ok_or_else(source_size_failure)
        },
    )
}

// ArtifactBinding's derived codec is a two-field map of fixed 32-byte
// arrays. Reserve its key, both acquired bindings and the complete private
// HAMT path before staging any association or copying semantic row fields.
fn primary_association_metadata_bound(
    coverage: &PrimaryNative<'_>,
    unit: &str,
    module: &str,
    requires: &[crate::declaration_join::ExactModuleIdentity],
) -> Result<u64, CompileError> {
    let binding = 9 + 2 * (9 + 9 + 32 * 9);
    let routing = 52 * ((9 + 9 + 4 + 9) + (9 + 9 + 39));
    let base = binding_row_metadata_bound(unit, module, requires)?
        .checked_add(routing + 5 * 9 + 3 * binding + 9 + 20 + 1)
        .ok_or_else(source_size_failure)?;
    let PrimaryNative::Fragments(_, native) = coverage else {
        return Ok(base);
    };
    // Header, one [ordinal, binders] per group and three fields per binder.
    // Use maximal CBOR heads before copying any symbol strings.
    let mut size = base.checked_add(9).ok_or_else(source_size_failure)?;
    for (_, binders) in native.group_binders() {
        crate::host_work::checkpoint()?;
        size = size.checked_add(3 * 9).ok_or_else(source_size_failure)?;
        for binder in binders {
            size = size
                .checked_add(4 * 9)
                .and_then(|n| n.checked_add(binder.namespace.len() as u64))
                .and_then(|n| n.checked_add(binder.occurrence.len() as u64))
                .and_then(|n| {
                    n.checked_add(binder.record_parent.as_ref().map_or(0, String::len) as u64)
                })
                .ok_or_else(source_size_failure)?;
        }
    }
    Ok(size)
}

// Dependency custody is indexed independently of visible module owners: different
// historical bindings may name the same module, but only one exact manifest is
// selected by a row fact. Counts measure distinct live row CIDs, not occurrences.
type WorldDependencyRows = imbl::OrdMap<ArtifactBinding, WorldDependencyEntry>;
#[derive(Clone)]
struct WorldDependencyEntry {
    row: CheckedValueDependencyRow,
    semantic: Arc<ciborium::value::Value>,
    references: std::num::NonZeroU64,
}
struct StagedWorldDependency {
    row: CheckedValueDependencyRow,
    semantic: Arc<ciborium::value::Value>,
    offered: ciborium::value::Value,
}
type WorldRowChanges = BTreeMap<cid::Cid, (i64, Arc<CheckedValueTypeProduct>)>;

fn world_artifact_binding(
    binding: ArtifactBinding,
) -> Result<ciborium::value::Value, CompileError> {
    ciborium::value::Value::serialized(&binding).map_err(|error| source_failure(error.to_string()))
}
fn dependency_edit(
    binding: ArtifactBinding,
    offered: ciborium::value::Value,
) -> Result<ciborium::value::Value, CompileError> {
    Ok(world_array(vec![world_artifact_binding(binding)?, offered]))
}
fn reserve_world_row(
    entry: &crate::artifact_inventory::ArtifactEntry,
    remaining: &mut u64,
) -> Result<(), CompileError> {
    let bytes = binding_row_metadata_bound(
        &entry.descriptor.owner.unit,
        &entry.descriptor.owner.module,
        &entry.requirements,
    )?;
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(|| binding_capture_refusal(bytes, *remaining))?;
    Ok(())
}
fn reserve_world_parts(
    parts: &[crate::declaration_context::original_inputs::OriginalInputPart],
    remaining: &mut u64,
) -> Result<(), CompileError> {
    for part in parts {
        crate::host_work::checkpoint()?;
        *remaining = remaining
            .checked_sub(part.bytes)
            .ok_or_else(|| binding_capture_refusal(part.bytes, *remaining))?;
    }
    Ok(())
}

// All three transports commit to this complete row fact. Physical aliases enter
// only the offered rows, never the binding/semantic manifest or its CID.
fn encode_checked_value_row(
    artifact: &CheckedValueArtifact,
    rows: &mut WorldColdRows,
    prior: &WorldDependencyRows,
    staged: &mut BTreeMap<ArtifactBinding, StagedWorldDependency>,
    remaining: &mut u64,
) -> Result<(ciborium::value::Value, ciborium::value::Value), CompileError> {
    let product = artifact.type_product();
    reserve_world_row(product.leaf_entry(), remaining)?;
    // Include the full binding key, its canonical serde codec and temporary and
    // retained manifest/index cells before allocating the manifest vector.
    let manifest_bytes = binding_manifest_metadata_bound(product.dependencies().len())?;
    *remaining = remaining
        .checked_sub(manifest_bytes)
        .ok_or_else(|| binding_capture_refusal(manifest_bytes, *remaining))?;
    let parts = product.leaf_parts()?;
    reserve_world_parts(&parts, remaining)?;
    let offered = rows.row(product.leaf_entry(), parts)?.0;
    let mut manifest = Vec::with_capacity(product.dependencies().len());
    for (binding, dependency) in product.dependencies() {
        crate::host_work::checkpoint()?;
        reserve_world_row(dependency.entry(), remaining)?;
        let semantic = if let Some(held) = prior.get(binding) {
            if held.row.entry().as_ref() != dependency.entry().as_ref() {
                return Err(source_failure(
                    "dependency binding has conflicting immutable entry",
                ));
            }
            held.semantic.as_ref().clone()
        } else if let Some(held) = staged.get(binding) {
            if held.row.entry().as_ref() != dependency.entry().as_ref() {
                return Err(source_failure(
                    "dependency binding has conflicting staged entry",
                ));
            }
            held.semantic.as_ref().clone()
        } else {
            let parts = dependency.parts()?;
            reserve_world_parts(&parts, remaining)?;
            let dependency_offered = rows.row(dependency.entry(), parts)?.0;
            let semantic = world_semantic_row(&dependency_offered, &rows.producer)?;
            staged.insert(
                *binding,
                StagedWorldDependency {
                    row: dependency.clone(),
                    semantic: Arc::new(semantic.clone()),
                    offered: dependency_offered,
                },
            );
            semantic
        };
        manifest.push(world_array(vec![
            world_artifact_binding(*binding)?,
            semantic,
        ]));
    }
    let fact = world_value_row_fact(
        world_semantic_row(&offered, &rows.producer)?,
        product.leaf_binding(),
        artifact.certified_interface().artifact_id(),
        &artifact.world_issuer().1,
        manifest,
    )?;
    Ok((offered, fact))
}

fn binding_manifest_metadata_bound(dependencies: usize) -> Result<u64, CompileError> {
    let binding_bytes = 9 + 2 * (9 + 9 + 32 * 9);
    u64::try_from(dependencies)
        .map_err(|_| source_size_failure())?
        .checked_mul(3 * binding_bytes + 512)
        .and_then(|bytes| bytes.checked_add(binding_bytes + 4 * 9))
        .ok_or_else(source_size_failure)
}

fn world_value_row_fact(
    semantic: ciborium::value::Value,
    binding: ArtifactBinding,
    artifact: crate::artifact_inventory::ArtifactId,
    receipt: &[u8],
    manifest: Vec<ciborium::value::Value>,
) -> Result<ciborium::value::Value, CompileError> {
    if binding.artifact != artifact {
        return Err(source_failure(
            "checked value leaf binding differs from its certified artifact",
        ));
    }
    Ok(world_array(vec![
        semantic,
        world_artifact_binding(binding)?,
        world_blob(artifact.0),
        world_blob(receipt),
        world_array(manifest),
    ]))
}

fn record_row_change(
    changes: &mut WorldRowChanges,
    cid: cid::Cid,
    change: i64,
    product: &Arc<CheckedValueTypeProduct>,
) -> Result<(), CompileError> {
    let fact = changes.entry(cid).or_insert_with(|| (0, product.clone()));
    fact.0 = fact.0.checked_add(change).ok_or_else(source_size_failure)?;
    Ok(())
}

fn dependency_count_deltas<I, J>(changes: I) -> Result<BTreeMap<ArtifactBinding, i64>, CompileError>
where
    I: IntoIterator<Item = (i64, J)>,
    J: IntoIterator<Item = ArtifactBinding>,
{
    let mut deltas = BTreeMap::<ArtifactBinding, i64>::new();
    let mut remaining = capture_allowance()?;
    for (change, dependencies) in changes {
        crate::host_work::checkpoint()?;
        if !(-1..=1).contains(&change) {
            return Err(source_failure(
                "dependency transition repeats a distinct row CID",
            ));
        }
        if change == 0 {
            continue;
        }
        for binding in dependencies {
            crate::host_work::checkpoint()?;
            if !deltas.contains_key(&binding) {
                let bytes = (std::mem::size_of::<ArtifactBinding>()
                    + std::mem::size_of::<i64>()
                    + 4 * std::mem::size_of::<usize>()) as u64;
                remaining = remaining
                    .checked_sub(bytes)
                    .ok_or_else(|| binding_capture_refusal(bytes, remaining))?;
            }
            let delta = deltas.entry(binding).or_default();
            *delta = delta.checked_add(change).ok_or_else(source_size_failure)?;
        }
    }
    deltas.retain(|_, delta| *delta != 0);
    Ok(deltas)
}

fn settle_dependency_rows(
    prior: &WorldDependencyRows,
    changes: WorldRowChanges,
    mut staged: BTreeMap<ArtifactBinding, StagedWorldDependency>,
) -> Result<(WorldDependencyRows, Vec<ciborium::value::Value>), CompileError> {
    let deltas = dependency_count_deltas(
        changes
            .values()
            .map(|(change, product)| (*change, product.dependencies().keys().copied())),
    )?;
    let mut next = prior.clone();
    let mut edits = Vec::new();
    for (binding, delta) in deltas {
        crate::host_work::checkpoint()?;
        let previous = prior.get(&binding);
        let count = previous.map_or(0, |held| held.references.get());
        let count = if delta < 0 {
            count.checked_sub(delta.unsigned_abs())
        } else {
            count.checked_add(delta as u64)
        }
        .ok_or_else(|| source_failure("dependency reference count overflow or underflow"))?;
        match (previous, std::num::NonZeroU64::new(count)) {
            (Some(held), Some(references)) => {
                let mut held = held.clone();
                held.references = references;
                next.insert(binding, held);
            }
            (Some(_), None) => {
                next.remove(&binding);
                edits.push(dependency_edit(binding, ciborium::value::Value::Null)?);
            }
            (None, Some(references)) => {
                let held = staged
                    .remove(&binding)
                    .ok_or_else(|| source_failure("new dependency lacks its coupled transport"))?;
                edits.push(dependency_edit(binding, held.offered)?);
                next.insert(
                    binding,
                    WorldDependencyEntry {
                        row: held.row,
                        semantic: held.semantic,
                        references,
                    },
                );
            }
            (None, None) => return Err(source_failure("retired dependency was not retained")),
        }
    }
    if !staged.is_empty() {
        return Err(source_failure("staged dependency has no live row fact"));
    }
    Ok((next, edits))
}

struct WorldColdRows {
    producer: [u8; 32],
    images: BTreeMap<(String, String, String), ciborium::value::Value>,
    rows: BTreeMap<(String, String, String), ciborium::value::Value>,
    arenas: crate::declaration_context::original_inputs::OriginalInputArenaTable,
    diagnostics: Option<crate::artifacts::InputArtifactDiagnostics>,
}
impl WorldColdRows {
    fn row(
        &mut self,
        entry: &crate::artifact_inventory::ArtifactEntry,
        parts: Vec<crate::declaration_context::original_inputs::OriginalInputPart>,
    ) -> Result<(ciborium::value::Value, [u8; 32]), CompileError> {
        use crate::artifact_inventory::{ArtifactPayload, JoinedInterfaceRole};
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::ColdWorldBuilderRowVisit,
            1,
        );
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::InputFdSelectedRowVisit,
            1,
        );
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::InputFdSliceVisit,
            parts.len() as u64,
        );
        use crate::declaration_context::original_inputs::{encode_image, OriginalInputKind as K};
        use ciborium::value::Value;
        if entry.descriptor.producer_sha256 != self.producer {
            return Err(source_failure(
                "world row has a different compiler producer",
            ));
        }
        if let Some(capture) = &mut self.diagnostics {
            if let Err(error) = capture.original_parts(
                &self.producer,
                &entry.descriptor.owner.unit,
                &entry.descriptor.owner.module,
                &parts,
            ) {
                tracing::warn!(%error,"compiler world input diagnostics are incomplete");
            }
        }
        let find = |kind| {
            parts
                .iter()
                .find(|p| p.kind == kind)
                .ok_or_else(|| source_failure("world row lacks required type bytes"))
        };
        let iface = find(K::Interface)?;
        let packages = find(K::Packages)?;
        let canonical = match &entry.payload {
            ArtifactPayload::Original(product) => Some(product.module_interface()),
            ArtifactPayload::Canonical(interface) => Some(interface),
            ArtifactPayload::Interface(..) | ArtifactPayload::PackageCode(_) => None,
        };
        let evidence = if let Some(interface) = canonical {
            let certificate = find(K::Certificate)?;
            let core = parts.iter().find(|p| p.kind == K::Core);
            world_array(vec![
                world_text(match interface.origin() {
                    crate::certified_products::CanonicalOrigin::SourceOriginal { .. } => "module",
                    crate::certified_products::CanonicalOrigin::NativeAuthoredDeclaration {
                        ..
                    } => "native-declaration",
                }),
                world_path(&certificate.path)?,
                world_text(certificate.sha256.clone()),
                core.map(|p| world_path(&p.path))
                    .transpose()?
                    .unwrap_or(Value::Null),
                core.map(|p| world_text(p.sha256.clone()))
                    .unwrap_or(Value::Null),
            ])
        } else {
            world_array(vec![world_text(match &entry.payload {
                ArtifactPayload::Interface(_, JoinedInterfaceRole::LexicalJoin) => "join",
                ArtifactPayload::Interface(_, JoinedInterfaceRole::ValueInterface) => "value",
                _ => {
                    return Err(source_failure(
                        "world original lacks its canonical type proof",
                    ))
                }
            })])
        };
        let owner = &entry.descriptor.owner;
        let interface_row = world_array(vec![
            world_text(owner.unit.clone()),
            world_text(owner.module.clone()),
            world_path(&iface.path)?,
            world_text(iface.sha256.clone()),
            world_array(
                entry
                    .requirements
                    .iter()
                    .map(|key| {
                        world_array(vec![
                            world_text(key.unit.clone()),
                            world_text(key.module.clone()),
                        ])
                    })
                    .collect(),
            ),
            world_path(&packages.path)?,
            world_text(packages.sha256.clone()),
            evidence,
        ]);
        let image = encode_image(
            &world_hex(&self.producer),
            &owner.unit,
            &owner.module,
            parts,
            None,
            &mut self.arenas,
        )?;
        let digest = image.image_id();
        let image_id = world_hex(&digest);
        let key = (owner.unit.clone(), owner.module.clone(), image_id);
        // Equal immutable type content shares the original receiving aliases.
        // Its independently issued historical runtime receipt remains in visibility.
        let row = self.receiving_aliases(key.clone(), interface_row)?;
        self.images.entry(key).or_insert(image.into_value());
        Ok((world_array(vec![row, world_blob(digest)]), digest))
    }
    fn receiving_aliases(
        &mut self,
        key: (String, String, String),
        incoming: ciborium::value::Value,
    ) -> Result<ciborium::value::Value, CompileError> {
        use std::collections::btree_map::Entry;
        match self.rows.entry(key) {
            Entry::Vacant(slot) => Ok(slot.insert(incoming).clone()),
            Entry::Occupied(slot) => {
                if world_interface_semantics(slot.get())? != world_interface_semantics(&incoming)? {
                    return Err(source_failure(
                        "equal world input image has conflicting role or required owners",
                    ));
                }
                Ok(slot.get().clone())
            }
        }
    }
}

/// Logical transfer facts only: paths and descriptor aliases do not identify a
/// row. The image binds all immutable part hashes; role and required owners are
/// separate semantic facts and must also survive transport unchanged.
fn world_interface_semantics(
    interface: &ciborium::value::Value,
) -> Result<(&str, std::collections::BTreeSet<(&str, &str)>), CompileError> {
    use ciborium::value::Value;
    let Value::Array(fields) = interface else {
        return Err(source_failure("invalid world interface row"));
    };
    let [_, _, _, _, Value::Array(requires), _, _, Value::Array(evidence)] = fields.as_slice()
    else {
        return Err(source_failure("invalid world interface row"));
    };
    let Some(Value::Text(role)) = evidence.first() else {
        return Err(source_failure("invalid world row role"));
    };
    if !matches!(
        role.as_str(),
        "module" | "native-declaration" | "join" | "value"
    ) {
        return Err(source_failure("invalid world row role"));
    }
    let mut owners = std::collections::BTreeSet::new();
    for owner in requires {
        let Value::Array(key) = owner else {
            return Err(source_failure("invalid world row requirement"));
        };
        let [Value::Text(unit), Value::Text(module)] = key.as_slice() else {
            return Err(source_failure("invalid world required owner"));
        };
        if !owners.insert((unit.as_str(), module.as_str())) {
            return Err(source_failure("duplicate world required owner"));
        }
    }
    Ok((role, owners))
}

fn world_semantic_row(
    row: &ciborium::value::Value,
    producer: &[u8; 32],
) -> Result<ciborium::value::Value, CompileError> {
    use ciborium::value::Value;
    let Value::Array(row) = row else {
        return Err(source_failure("invalid world row"));
    };
    let [interface @ Value::Array(fields), Value::Bytes(image)] = row.as_slice() else {
        return Err(source_failure("invalid world row image"));
    };
    let [Value::Text(unit), Value::Text(module), ..] = fields.as_slice() else {
        return Err(source_failure("invalid world interface row"));
    };
    if image.len() != 32 {
        return Err(source_failure("invalid world row image identity"));
    }
    let (role, owners) = world_interface_semantics(interface)?;
    Ok(world_array(vec![
        world_text(unit.clone()),
        world_text(module.clone()),
        world_blob(producer),
        world_blob(image),
        world_text(role),
        world_array(
            owners
                .into_iter()
                .map(|(unit, module)| world_array(vec![world_text(unit), world_text(module)]))
                .collect(),
        ),
    ]))
}

/// Partial originals describe all physically present groups, even when the
/// current grant withholds some. Only absent definitions may be prepared
/// from retained Core.
enum PrimaryNative<'a> {
    InterfaceOnly,
    Complete(ArtifactBinding),
    Fragments(
        ArtifactBinding,
        &'a crate::certified_products::OriginalNativeWitness,
    ),
}

impl<'a> PrimaryNative<'a> {
    fn from_selection(
        selected: &crate::artifact_inventory::CompilerPrimaryInput<'a>,
    ) -> Result<Self, CompileError> {
        let Some(binding) = selected.original() else {
            return Ok(Self::InterfaceOnly);
        };
        let crate::artifact_inventory::ArtifactPayload::Original(product) =
            &selected.entry().payload
        else {
            return Err(source_failure(
                "primary original is missing its native product",
            ));
        };
        let native = product.original_native();
        if native.descriptor().id != binding.artifact {
            return Err(source_failure("primary original has another issuer"));
        }
        Ok(if native.is_complete() {
            Self::Complete(binding)
        } else {
            Self::Fragments(binding, native)
        })
    }

    fn encode(self, interface: ArtifactBinding) -> Result<ciborium::value::Value, CompileError> {
        let interface = world_artifact_binding(interface)?;
        Ok(match self {
            Self::InterfaceOnly => world_array(vec![0u64.into(), interface]),
            Self::Complete(original) => world_array(vec![
                1u64.into(),
                interface,
                world_artifact_binding(original)?,
            ]),

            Self::Fragments(original, native) => {
                let mut groups = Vec::with_capacity(native.group_binders().len());
                for (ordinal, binders) in native.group_binders() {
                    crate::host_work::checkpoint()?;
                    let symbols = binders
                        .iter()
                        .map(|binder| {
                            world_array(vec![
                                world_text(&binder.namespace),
                                world_text(&binder.occurrence),
                                binder
                                    .record_parent
                                    .as_deref()
                                    .map(world_text)
                                    .unwrap_or(ciborium::value::Value::Null),
                            ])
                        })
                        .collect();
                    groups.push(world_array(vec![ordinal.into(), world_array(symbols)]));
                }
                world_array(vec![
                    2u64.into(),
                    interface,
                    world_artifact_binding(original)?,
                    world_array(groups),
                ])
            }
        })
    }
}

fn materialize_primary_association<BS: fvm_ipld_blockstore::Blockstore>(
    materializer: &mut Materializer<'_, BS>,
    interface: ArtifactBinding,
    coverage: PrimaryNative<'_>,
    semantic: &ciborium::value::Value,
) -> Result<cid::Cid, CompileError> {
    let binding = coverage.encode(interface)?;
    materializer
        .materialize_value(&world_array(vec![
            world_text("TPCWPRIMARY3"),
            binding,
            semantic.clone(),
        ]))
        .map_err(|error| source_failure(error.to_string()))
}

fn materialize_primary_type_row<BS: fvm_ipld_blockstore::Blockstore>(
    selected: &crate::artifact_inventory::CompilerPrimaryInput<'_>,
    producer: &[u8; 32],
    directory: &Path,
    ordinal: usize,
    rows: &mut WorldColdRows,
    materializer: &mut Materializer<'_, BS>,
    remaining_raw: &mut u64,
) -> Result<(ciborium::value::Value, cid::Cid), CompileError> {
    use crate::artifact_inventory::ArtifactPayload;
    use crate::declaration_context::original_inputs::{OriginalInputKind as K, OriginalInputPart};
    let owner = selected.owner();
    let entry = selected.entry();
    if owner != &entry.descriptor.owner {
        return Err(source_failure("primary acquired row has another owner"));
    }
    crate::host_work::checkpoint()?;
    let coverage = PrimaryNative::from_selection(selected)?;
    let estimate = primary_association_metadata_bound(
        &coverage,
        &entry.descriptor.owner.unit,
        &entry.descriptor.owner.module,
        &entry.requirements,
    )?;
    *remaining_raw = remaining_raw
        .checked_sub(estimate)
        .ok_or_else(|| binding_capture_refusal(estimate, *remaining_raw))?;
    let root = directory.join(format!("primary-{ordinal}"));
    for (kind, bytes) in crate::declaration_context::original_inputs::entry_payloads(entry) {
        if matches!(kind, K::Native | K::Census | K::Graph) {
            continue;
        }
        if bytes.is_empty() || bytes.len() as u64 > kind.byte_limit() {
            return Err(source_failure("world type input exceeds its format bound"));
        }
        *remaining_raw = remaining_raw
            .checked_sub(bytes.len() as u64)
            .ok_or_else(source_size_failure)?;
    }
    // Admission and logical byte charges apply to every receiving World, even
    // when its immutable issuer lends the same byte payload.
    let transport = match &entry.payload {
        ArtifactPayload::Original(product) => product
            .module_interface()
            .compiler_type_transport(capture_allowance()?),
        ArtifactPayload::Canonical(interface) => {
            interface.compiler_type_transport(capture_allowance()?)
        }
        ArtifactPayload::Interface(interface, _) => {
            interface.compiler_type_transport(capture_allowance()?)
        }
        ArtifactPayload::PackageCode(_) => {
            return Err(source_failure(
                "package product is not a primary TYPE input",
            ))
        }
    }
    .map_err(CompileError::from)?;
    let parts = transport
        .into_iter()
        .map(|(kind, transport)| {
            Ok(OriginalInputPart {
                kind,
                path: root.join(kind.wire_tag()),
                sha256: world_hex(transport.sha256()),
                bytes: transport.len(),
                transport,
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let row = rows.row(entry, parts)?.0;
    let semantic = world_semantic_row(&row, producer)?;
    let fact =
        materialize_primary_association(materializer, selected.interface(), coverage, &semantic)?;
    Ok((row, fact))
}

fn materialize_primary_associations<BS: fvm_ipld_blockstore::Blockstore>(
    context: &ExactDeclarationContext,
    producer: &[u8; 32],
    directory: &Path,
    rows: &mut WorldColdRows,
    materializer: &mut Materializer<'_, BS>,
    remaining_raw: &mut u64,
) -> Result<
    (
        Vec<ciborium::value::Value>,
        MaterializedMap<crate::declaration_join::ExactModuleIdentity, cid::Cid>,
    ),
    CompileError,
> {
    let mut primary_facts = imbl::OrdMap::new();
    let mut base = Vec::new();
    for (ordinal, selected) in context
        .compiler_source_support()
        .compiler_primary_inputs()
        .enumerate()
    {
        let selected = selected?;
        let (row, fact) = materialize_primary_type_row(
            &selected,
            producer,
            directory,
            ordinal,
            rows,
            materializer,
            remaining_raw,
        )?;
        if primary_facts
            .insert(selected.owner().clone(), fact)
            .is_some()
        {
            return Err(source_failure("duplicate primary transport binding"));
        }
        base.push(row);
    }
    let primary_associations = materializer
        .materialize_map(None, &primary_facts)
        .map_err(|error| source_failure(error.to_string()))?;
    Ok((base, primary_associations))
}

/// DATA from an already-issued context, through the production association
/// writer. The fixture packet owns copied arena bytes until its actual reader
/// completes. Its tagged file ranges are DATA, not a production acquisition:
/// the existing Haskell fixture owner must reseal them before the real reader.
/// These bytes issue no new compiler or runtime permission.
#[cfg(test)]
pub(crate) fn world_context_fixture(
    context: &ExactDeclarationContext,
    directory: &Path,
) -> Result<Vec<u8>, CompileError> {
    use ciborium::value::Value;
    use std::os::unix::fs::FileExt;
    let snapshot = context.snapshot();
    let producer = snapshot.producer_sha256();
    let store = fvm_ipld_blockstore::MemoryBlockstore::new();
    let mut runtime_materializer = Materializer::new(&store);
    let primary = runtime_materializer
        .materialize_context(None, &snapshot)
        .map_err(|error| source_failure(error.to_string()))?;
    let mut materializer = Materializer::new(&store);
    let mut rows = WorldColdRows {
        producer,
        images: BTreeMap::new(),
        rows: BTreeMap::new(),
        arenas:
            crate::declaration_context::original_inputs::OriginalInputArenaTable::with_byte_limit(
                capture_allowance()?,
            ),
        diagnostics: None,
    };
    let mut remaining = capture_allowance()?;
    let (base, associations) = materialize_primary_associations(
        context,
        &producer,
        directory,
        &mut rows,
        &mut materializer,
        &mut remaining,
    )?;
    let lexical = CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None)?
        .materialize(context, &mut materializer)?;
    let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
    let mut acquisition = rows
        .arenas
        .acquisition(rows.images.into_values().collect())?
        .materialize(&mut resources)?;
    let Value::Array(fields) = &mut acquisition else {
        unreachable!()
    };
    fields[0] = world_text("TPCWORLDFIXTUREBYTES2");
    let Value::Array(arenas) = &mut fields[1] else {
        unreachable!()
    };
    for (index, descriptor) in arenas.iter_mut().enumerate() {
        let Value::Array(fields) = descriptor else {
            unreachable!()
        };
        let Value::Text(endpoint) = &fields[0] else {
            unreachable!()
        };
        let extent: u64 = fields[1]
            .as_integer()
            .and_then(|n| n.try_into().ok())
            .ok_or_else(|| source_failure("fixture arena extent"))?;
        let file = std::fs::File::open(endpoint)?;
        let destination = directory.join(format!("world-arena-{index}"));
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)?;
        let mut offset = 0;
        let mut buffer = [0u8; 65536];
        while offset < extent {
            crate::host_work::checkpoint()?;
            let count = (extent - offset).min(buffer.len() as u64) as usize;
            file.read_exact_at(&mut buffer[..count], offset)?;
            std::io::Write::write_all(&mut output, &buffer[..count])?;
            offset += count as u64;
        }
        fields[0] = world_path(&destination)?;
    }
    let staged = materializer
        .finish()
        .map_err(|error| source_failure(error.to_string()))?;
    world_bytes(&world_array(vec![
        world_blob(primary.root().cid().to_bytes()),
        world_blob(associations.root().cid().to_bytes()),
        world_array(base),
        acquisition,
        world_array(
            staged
                .blocks()
                .iter()
                .map(|(cid, body)| world_array(vec![world_blob(cid.to_bytes()), world_blob(body)]))
                .collect(),
        ),
        world_blob(lexical.to_bytes()),
    ]))
}

/// DATA-only fixtures from real checked-value issuers, using the same cold,
/// successor and operand writers that own production transport. The receiving
/// fixture harness must reseal the copied arena files before admission.
#[cfg(test)]
pub(crate) fn world_value_transport_fixture(directory: &Path) -> Result<Vec<u8>, CompileError> {
    let (first, second) =
        crate::artifacts::test_support::prepare_checked_value_dependency_pair_fixture(601, 602);
    world_value_transport_fixture_rows(directory, first, second)
}

#[cfg(test)]
pub(crate) fn world_captured_value_transport_fixture(
    directory: &Path,
) -> Result<Vec<u8>, CompileError> {
    let (first, second) =
        crate::artifacts::test_support::prepare_checked_value_captured_type_pair_fixture(601, 602);
    world_value_transport_fixture_rows(directory, first, second)
}

#[cfg(test)]
pub(crate) fn world_historical_value_transport_fixture(
    directory: &Path,
) -> Result<Vec<u8>, CompileError> {
    use ciborium::value::Value;
    let (first, second) =
        crate::artifacts::test_support::prepare_checked_value_historical_pair_fixture();
    assert_eq!(
        first.type_product().dependencies().len(),
        1,
        "first nominal fixture has one exact HOME dependency"
    );
    assert_eq!(
        second.type_product().dependencies().len(),
        1,
        "second nominal fixture has one exact HOME dependency"
    );
    let (first_binding, first_dependency) =
        first.type_product().dependencies().iter().next().unwrap();
    let (second_binding, second_dependency) =
        second.type_product().dependencies().iter().next().unwrap();
    assert_eq!(
        first_dependency.entry().descriptor.owner,
        second_dependency.entry().descriptor.owner
    );
    assert_ne!(
        first_binding, second_binding,
        "historical versions must have different full bindings"
    );
    assert_ne!(
        first_binding.artifact, second_binding.artifact,
        "genuine nominal representations differ"
    );
    let symbol = |row: &CheckedValueArtifact| tidepool_repr::execution_schema::SymbolIdentity {
        unit: "main".into(),
        module: row.owner().module_name(),
        namespace: "value".into(),
        occurrence: "supplied".into(),
        record_parent: None,
    };
    let first_symbol = symbol(&first);
    let second_symbol = symbol(&second);
    let inputs = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
        None,
        VisibleWorldBindings::from_published_bindings(
            0,
            [
                CompilerWorldBinding::from_checked_value(
                    "first",
                    &first_symbol,
                    tidepool_repr::SessionVarId::from_extract(77),
                    0,
                    first.clone(),
                ),
                CompilerWorldBinding::from_checked_value(
                    "second",
                    &second_symbol,
                    tidepool_repr::SessionVarId::from_extract(78),
                    0,
                    second.clone(),
                ),
            ],
        )?,
        Arc::new(CapturedCompilerSources::from_captured_roots(
            Vec::new(),
            Arc::from([]),
            Arc::new(()),
        )?),
        CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None)?,
    )?;
    let world = CompilerWorld {
        restoration: inputs.prepare_for(first.world_issuer().0, [0; 32])?,
        realization: Arc::new(Mutex::new(None)),
        position: None,
    };
    assert_eq!(world.restoration.dependency_rows.len(), 2);
    assert_live_type_candidate_history(&world, &[&first])?;
    assert_live_type_candidate_history(&world, &[&second])?;
    assert!(world
        .restoration
        .dependency_rows
        .values()
        .all(|row| row.references.get() == 1));
    let cold = world_transport_fixture_descriptor(&world.restoration, &directory.join("cold"))?;
    let operand =
        |name: &str, var: u64, row: Arc<CheckedValueArtifact>| -> Result<Value, CompileError> {
            let binder = world_array(vec![
                world_text("supplied"),
                var.into(),
                world_text(row.owner().module_name()),
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
            ]);
            let operand = CompilerWorldCellOperand::from_binder(
                &world,
                WorldCellOperandExposure::Input,
                0,
                &binder,
                row,
            )?;
            world_transport_fixture_value(&operand.descriptor, &directory.join(name))
        };
    world_bytes(&world_array(vec![
        world_text("TPCWHISTORICALTYPEFIXTURE1"),
        cold,
        operand("first", 77, first)?,
        operand("second", 78, second)?,
    ]))
}

#[cfg(test)]
fn assert_live_type_candidate_history(
    world: &CompilerWorld,
    issuers: &[&CheckedValueArtifact],
) -> Result<(), CompileError> {
    use crate::artifact_inventory::{
        ArtifactInventory, ArtifactInventoryFailure, ArtifactPayload, JoinedInterfaceRole,
    };
    let entries = issuers
        .iter()
        .flat_map(|issuer| issuer.type_product().dependencies().values())
        .filter(|row| matches!(row.entry().payload, ArtifactPayload::Canonical(_)))
        .map(|row| (row.entry().descriptor.id, row.entry()))
        .collect::<BTreeMap<_, _>>();
    let empty_primary = crate::artifact_inventory::CompilerSourceSupport::empty();
    let primary = &empty_primary;
    let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
    let entries =
        entries
            .into_values()
            .map(|entry| {
                let ArtifactPayload::Canonical(interface) = &entry.payload else {
                    unreachable!()
                };
                let reacquired = Arc::new(crate::artifact_inventory::ArtifactEntry::canonical(
                    crate::certified_products::recover_module_interface(
                        interface.producer_sha256(),
                        interface.certificate_bytes().to_vec(),
                        interface.interface_bytes().to_vec(),
                        interface.package_imports_bytes().to_vec(),
                        interface.core_bytes().map(<[u8]>::to_vec),
                        interface.package_interfaces(),
                        &mut validation,
                    )
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error)))?,
                ));
                assert_eq!(entry, &reacquired);
                assert!(
                    !entry.same_issued_facts(&reacquired),
                    "fresh facts must not borrow the old allocation"
                );
                for value in world.restoration.inputs.bindings.rows.values() {
                    for (binding, dependency) in value.type_product().dependencies() {
                        if dependency.entry().descriptor.id == entry.descriptor.id {
                            assert!(value.type_product()
                            .retain_dependency_custody(*binding, &reacquired).is_err(),
                            "equal reacquired facts cannot replace the selected physical issuer");
                        }
                    }
                }
                Ok(reacquired)
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
    let baseline = ArtifactInventory::default().empty_view();
    let operation = tidepool_repr::execution_schema::InventoryOperation::new(Default::default());
    let namespace = |view: &crate::artifact_inventory::ArtifactView| {
        view.capture_graph_selection()
            .namespace
            .into_iter()
            .map(|binding| (binding.artifact, binding))
            .collect::<BTreeMap<_, _>>()
    };
    let retained = world.retain_live_type_candidates(primary, &baseline, &entries, &operation)?;
    let mut expected = BTreeMap::new();
    // Independent oracle starts from the current visible row manifests, not
    // the incrementally maintained dependency reference counts.
    for row in world.restoration.inputs.bindings.rows.values() {
        for (binding, dependency) in row.type_product().dependencies() {
            if matches!(&dependency.entry().payload, ArtifactPayload::Canonical(interface)
                if matches!(interface.origin(), crate::certified_products::CanonicalOrigin::SourceOriginal { .. }))
                && entries
                    .iter()
                    .any(|entry| entry.descriptor.id == binding.artifact)
                && primary
                    .compiler_primary_input(&dependency.entry().descriptor.owner)?
                    .is_none()
            {
                assert!(expected
                    .insert(binding.artifact, *binding)
                    .is_none_or(|prior| prior == *binding));
            }
        }
    }
    assert_eq!(namespace(&retained), expected);
    assert!(retained.selected_native_groups().is_empty());
    let fixed = world
        .restoration
        .primary_inputs
        .inputs()
        .compiler_source_support();
    let priority = world.retain_live_type_candidates(fixed, &baseline, &entries, &operation)?;
    for entry in &entries {
        if fixed
            .compiler_primary_input(&entry.descriptor.owner)?
            .is_some()
        {
            assert!(
                !namespace(&priority).contains_key(&entry.descriptor.id),
                "an existing primary TYPE or SOURCE role takes precedence over fallback"
            );
        }
    }
    if let Some(entry) = entries.first() {
        let unrelated = Arc::new(crate::artifact_inventory::ArtifactEntry::canonical(
            crate::certified_products::fixture_module_interface(
                entry.descriptor.producer_sha256,
                &entry.descriptor.owner.unit,
                &entry.descriptor.owner.module,
                BTreeMap::new(),
            ),
        ));
        assert_ne!(entry.descriptor.id, unrelated.descriptor.id);
        let fresh =
            world.retain_live_type_candidates(primary, &baseline, &[unrelated], &operation)?;
        assert!(
            namespace(&fresh).is_empty(),
            "same-owner historical TYPE does not anchor a different finalized artifact"
        );
    }
    // The fixed output batch retains both issuers' custody even after the
    // last visible use. It does not extend the World's fallback namespace.
    let mut issuance = retained.clone();
    for issuer in issuers {
        issuance = issuance.retain_custody(
            issuer
                .type_interfaces()
                .compiler_source_support()
                .artifacts(),
        )?;
    }
    assert_eq!(namespace(&issuance), expected);
    // An authored declaration can capture a value. Physical issuance must
    // supply that exact TYPE input independently of SourceOriginal fallback.
    for issuer in issuers {
        for (binding, dependency) in issuer.type_product().dependencies() {
            let entry = dependency.entry();
            if !matches!(
                entry.payload,
                ArtifactPayload::Interface(_, JoinedInterfaceRole::ValueInterface)
            ) {
                continue;
            }
            let owner = &entry.descriptor.owner;
            if !entries
                .iter()
                .any(|output| output.requirements.contains(owner))
            {
                continue;
            }
            assert!(
                matches!(
                    issuance.inventory().admit_shared(&issuance, entries.clone()),
                    Err(CompileError::ArtifactInventory(error))
                        if matches!(&error.failure, ArtifactInventoryFailure::MissingDependency { required, .. } if required == owner)
                ),
                "custody alone must not supply a captured TYPE input"
            );
            issuance = issuance.retain_type_issuance_candidate(
                issuer.type_interfaces().compiler_source_support(),
                owner,
                *binding,
                issuer.type_product(),
            )?;
            assert!(expected.insert(binding.artifact, *binding).is_none());
        }
    }
    assert_eq!(namespace(&issuance), expected);
    let issued = issuance
        .inventory()
        .admit_shared(&issuance, entries.to_vec())?;
    for (id, binding) in expected {
        assert_eq!(
            namespace(&issued).get(&id),
            Some(&binding),
            "physical issuance reuses the exact selected TYPE binding"
        );
    }
    Ok(())
}

#[cfg(test)]
fn world_value_transport_fixture_rows(
    directory: &Path,
    first: Arc<CheckedValueArtifact>,
    second: Arc<CheckedValueArtifact>,
) -> Result<Vec<u8>, CompileError> {
    use ciborium::value::Value;
    use std::collections::BTreeSet;
    assert!(
        !first.type_product().dependencies().is_empty(),
        "fixture must own genuine TYPE dependencies"
    );
    let shared = first
        .type_product()
        .dependencies()
        .keys()
        .filter(|binding| second.type_product().dependencies().contains_key(*binding))
        .copied()
        .collect::<BTreeSet<_>>();
    assert!(
        !shared.is_empty(),
        "distinct issued rows must share exact dependency bindings"
    );
    let symbol = |row: &CheckedValueArtifact| tidepool_repr::execution_schema::SymbolIdentity {
        unit: "main".into(),
        module: row.owner().module_name(),
        namespace: "value".into(),
        occurrence: "supplied".into(),
        record_parent: None,
    };
    let first_symbol = symbol(&first);
    let second_symbol = symbol(&second);
    let input = |name, symbol, row| {
        CompilerWorldBinding::from_checked_value(
            name,
            symbol,
            tidepool_repr::SessionVarId::from_extract(77),
            0,
            row,
        )
    };
    let bindings = VisibleWorldBindings::from_published_bindings(
        0,
        [
            input("left", &first_symbol, first.clone()),
            input("right", &first_symbol, first.clone()),
        ],
    )?;
    let resources = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
        None,
        bindings,
        Arc::new(CapturedCompilerSources::from_captured_roots(
            Vec::new(),
            Arc::from([]),
            Arc::new(()),
        )?),
        CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None)?,
    )?;
    let initial = Arc::new(CompilerWorld {
        restoration: resources.prepare_for(first.world_issuer().0, [0; 32])?,
        realization: Arc::new(Mutex::new(None)),
        position: None,
    });
    let assert_census = |world: &Arc<CompilerWorld>| -> Result<(), CompileError> {
        assert_live_type_candidate_history(world, &[&first, &second])?;
        let restoration = &world.restoration;
        let mut seen = BTreeSet::new();
        let mut expected = BTreeMap::<ArtifactBinding, u64>::new();
        for (occurrence, fact) in &restoration.inputs.bindings.entries {
            let cid = restoration.bindings.facts().get(occurrence).unwrap().row;
            if seen.insert(cid) {
                for binding in fact.row.type_product().dependencies().keys() {
                    *expected.entry(*binding).or_default() += 1;
                }
            }
        }
        assert_eq!(
            restoration
                .dependency_rows
                .iter()
                .map(|(binding, held)| (*binding, held.references.get()))
                .collect::<BTreeMap<_, _>>(),
            expected
        );
        let cold = restoration.prepare_cold()?;
        assert_eq!(cold.logical_id, restoration.logical_id);
        assert_eq!(
            cold.compiler_input_identity,
            restoration.compiler_input_identity
        );
        assert_eq!(cold.bindings.facts(), restoration.bindings.facts());
        assert_eq!(cold.bindings.root(), restoration.bindings.root());
        assert_eq!(
            cold.dependency_rows
                .iter()
                .map(|(binding, held)| (*binding, held.references.get()))
                .collect::<BTreeMap<_, _>>(),
            expected
        );
        Ok(())
    };
    assert_census(&initial)?;
    let left = initial
        .restoration
        .bindings
        .facts()
        .get("left")
        .unwrap()
        .row;
    assert_eq!(
        left,
        initial
            .restoration
            .bindings
            .facts()
            .get("right")
            .unwrap()
            .row,
        "alias premise requires identical row CID"
    );
    assert!(initial
        .restoration
        .dependency_rows
        .values()
        .all(|row| row.references.get() == 1));
    let initial_packet =
        world_transport_fixture_descriptor(&initial.restoration, &directory.join("initial"))?;
    let fact = |symbol: &tidepool_repr::execution_schema::SymbolIdentity,
                row: Arc<CheckedValueArtifact>| WorldBindingFact {
        symbol: symbol.clone(),
        session_var: tidepool_repr::SessionVarId::from_extract(77),
        defining_scope: 0,
        row,
    };
    let mut steps = Vec::new();
    let mut current = initial.clone();
    let mut retain_step =
        |label: &str, next: Arc<CompilerWorld>| -> Result<Arc<CompilerWorld>, CompileError> {
            assert_census(&next)?;
            let successor = world_transport_fixture_descriptor(
                &next.restoration,
                &directory.join(label).join("successor"),
            )?;
            let cold = world_transport_fixture_descriptor(
                next.restoration.prepare_cold()?.as_ref(),
                &directory.join(label).join("cold"),
            )?;
            steps.push(world_array(vec![world_text(label), successor, cold]));
            Ok(next)
        };
    let added = current.project_bindings(
        0,
        [("second".into(), Some(fact(&second_symbol, second.clone())))],
        None,
    )?;
    assert_ne!(
        left,
        added
            .restoration
            .bindings
            .facts()
            .get("second")
            .unwrap()
            .row
    );
    for binding in &shared {
        assert_eq!(
            added
                .restoration
                .dependency_rows
                .get(binding)
                .unwrap()
                .references
                .get(),
            2
        );
    }
    current = retain_step("distinct-shared", added)?;
    let removed_alias = current.project_bindings(0, [("left".into(), None)], None)?;
    let descriptor = observed_world_descriptor(&removed_alias.restoration.descriptor)?;
    assert!(answer_array(&answer_array(&descriptor, 7)?[5], 0)?.is_empty());
    current = retain_step("remove-alias", removed_alias)?;
    let removed_first = current.project_bindings(0, [("right".into(), None)], None)?;
    for binding in &shared {
        assert_eq!(
            removed_first
                .restoration
                .dependency_rows
                .get(binding)
                .unwrap()
                .references
                .get(),
            1
        );
    }
    current = retain_step("remove-row", removed_first)?;
    let replaced = current.project_bindings(
        0,
        [
            ("second".into(), None),
            (
                "replacement".into(),
                Some(fact(&first_symbol, first.clone())),
            ),
        ],
        None,
    )?;
    let descriptor = observed_world_descriptor(&replaced.restoration.descriptor)?;
    for edit in answer_array(&descriptor, 7)?[5]
        .as_array()
        .ok_or_else(|| source_failure("fixture dependency edits"))?
    {
        let edit = answer_array(edit, 2)?;
        let binding: ArtifactBinding = edit[0]
            .deserialized()
            .map_err(|error| source_failure(error.to_string()))?;
        assert!(
            !shared.contains(&binding),
            "positive-to-positive shared dependencies emit no edit"
        );
    }
    current = retain_step("net-replacement", replaced)?;
    let renamed = current.project_bindings(
        0,
        [
            ("replacement".into(), None),
            ("renamed".into(), Some(fact(&first_symbol, first.clone()))),
        ],
        None,
    )?;
    let descriptor = observed_world_descriptor(&renamed.restoration.descriptor)?;
    assert!(answer_array(&answer_array(&descriptor, 7)?[5], 0)?.is_empty());
    assert_eq!(
        left,
        renamed
            .restoration
            .bindings
            .facts()
            .get("renamed")
            .unwrap()
            .row
    );
    current = retain_step("same-cid-replacement", renamed)?;
    let lexical = current
        .restoration
        .inputs
        .lexical
        .clone()
        .with_observation(Some(Arc::new(WorldObservationScaffold::new(
            WorldObservationProfile::Workbench,
            Arc::from("fixtureObservation = ()"),
            Vec::new(),
            None,
            None,
        )?)))?;
    let primary_only = current.with_primary_and_lexical(
        &[crate::declaration_context::SelectedTypeInterfaces::from_checked_value(&first)],
        Some(&lexical),
    )?;
    let descriptor = observed_world_descriptor(&primary_only.restoration.descriptor)?;
    assert!(
        !answer_array(&descriptor, 7)?[3]
            .as_array()
            .ok_or_else(|| source_failure("fixture primary changes"))?
            .is_empty(),
        "primary-only fixture must transport actual TYPE additions"
    );
    assert!(answer_array(&answer_array(&descriptor, 7)?[5], 0)?.is_empty());
    current = retain_step("primary-only", primary_only)?;
    let empty = current.project_bindings(0, [("renamed".into(), None)], None)?;
    assert!(empty.restoration.dependency_rows.is_empty());
    let descriptor = observed_world_descriptor(&empty.restoration.descriptor)?;
    assert_eq!(
        answer_array(&descriptor, 7)?[5]
            .as_array()
            .ok_or_else(|| source_failure("fixture dependency edits"))?
            .len(),
        first.type_product().dependencies().len()
    );
    retain_step("last-reference", empty)?;
    let binder = world_array(vec![
        world_text("supplied"),
        77u64.into(),
        world_text(first.owner().module_name()),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
    ]);
    let operand = CompilerWorldCellOperand::from_binder(
        &initial,
        WorldCellOperandExposure::Input,
        0,
        &binder,
        first,
    )?;
    assert_eq!(
        *operand.row_fact_cid(),
        left,
        "operand and World use one complete row fact encoder"
    );
    let operand = world_transport_fixture_value(&operand.descriptor, &directory.join("operand"))?;
    world_bytes(&world_array(vec![
        world_text("TPCWVALUETYPEFIXTURE1"),
        initial_packet,
        world_array(steps),
        operand,
    ]))
}

#[cfg(test)]
fn observed_world_descriptor(
    descriptor: &crate::declaration_context::original_inputs::OriginalInputDescriptor,
) -> Result<ciborium::value::Value, CompileError> {
    let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
    let physical = descriptor.materialize("observed-world.cbor", &mut resources)?;
    answer_cbor(&std::fs::read(&physical.path)?)
}

#[cfg(test)]
fn world_transport_fixture_descriptor(
    restoration: &CompilerWorldRestoration,
    directory: &Path,
) -> Result<ciborium::value::Value, CompileError> {
    let mut value = world_transport_fixture_value(&restoration.descriptor, directory)?;
    if let ciborium::value::Value::Array(fields) = &mut value {
        if fields[0].as_text() == Some("TPCWORLD") {
            let source = directory.join("sources.bin");
            std::fs::write(&source, restoration.inputs.sources.encoded())?;
            fields[3] = world_path(&source)?;
        }
    }
    Ok(value)
}

#[cfg(test)]
fn world_transport_fixture_value(
    descriptor: &crate::declaration_context::original_inputs::OriginalInputDescriptor,
    directory: &Path,
) -> Result<ciborium::value::Value, CompileError> {
    use ciborium::value::Value;
    use std::os::unix::fs::FileExt;
    std::fs::create_dir_all(directory)?;
    let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
    let physical = descriptor.materialize("fixture-input.cbor", &mut resources)?;
    let mut value = answer_cbor(&std::fs::read(&physical.path)?)?;
    let Value::Array(fields) = &mut value else {
        return Err(source_failure("fixture descriptor is not an array"));
    };
    let acquisition = match fields[0].as_text() {
        Some("TPCWORLD") if fields.len() == 11 => &mut fields[7],
        Some("TPCWSUCC6" | "TPCWCELLOPERAND2") if fields.len() == 7 => &mut fields[6],
        _ => return Err(source_failure("fixture transport format")),
    };
    let Value::Array(acquisition) = acquisition else {
        return Err(source_failure("fixture acquisition is not an array"));
    };
    acquisition[0] = world_text("TPCWORLDFIXTUREBYTES2");
    let Value::Array(arenas) = &mut acquisition[1] else {
        return Err(source_failure("fixture arenas are not an array"));
    };
    let mut remaining = capture_allowance()?;
    for (index, arena) in arenas.iter_mut().enumerate() {
        let Value::Array(fields) = arena else {
            return Err(source_failure("fixture arena is not an array"));
        };
        let endpoint = answer_text(&fields[0])?;
        let extent = answer_u64(&fields[1])?;
        remaining = remaining
            .checked_sub(extent)
            .ok_or_else(source_size_failure)?;
        let file = std::fs::File::open(endpoint)?;
        if file.metadata()?.len() != extent {
            return Err(source_failure("fixture arena extent differs"));
        }
        let destination = directory.join(format!("arena-{index}.bin"));
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)?;
        let mut offset = 0;
        let mut buffer = [0; 65536];
        while offset < extent {
            crate::host_work::checkpoint()?;
            let count = (extent - offset).min(buffer.len() as u64) as usize;
            file.read_exact_at(&mut buffer[..count], offset)?;
            std::io::Write::write_all(&mut output, &buffer[..count])?;
            offset += count as u64;
        }
        fields[0] = world_path(&destination)?;
    }
    Ok(value)
}

impl CompilerWorldOpenInputs {
    /// A cold World gets lexical and TYPE authority from its own selected
    /// primary. Only already-issued native completion survives the old World.
    pub fn with_retained_completion(
        mut self,
        completion: Option<Arc<RetainedWorldCompletion>>,
    ) -> Self {
        self.completion = completion;
        self
    }

    fn prepare(
        self,
        endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    ) -> Result<Arc<CompilerWorldRestoration>, CompileError> {
        let identity = endpoint.identity();
        let producer = CanonicalProducerIdentity::from_compiler(identity).sha256();
        let profile = *identity
            .package_source_association()
            .ok_or_else(|| {
                source_failure("compiler world requires a retained service package source")
            })?
            .profile_id();
        self.prepare_for(producer, profile)
    }

    fn prepare_for(
        self,
        producer: [u8; 32],
        profile: [u8; 32],
    ) -> Result<Arc<CompilerWorldRestoration>, CompileError> {
        let mut primary = self
            .resources
            .capture_primary(&self.primary_context, producer)?;
        if let Some(completion) = self.completion {
            if completion.profile != profile {
                return Err(source_failure(
                    "native completion differs from the compiler profile",
                ));
            }
            if let Some(advanced) =
                primary.native_completion_from_owners(completion.producer, &completion.closures)?
            {
                primary = advanced;
            }
        }
        self.resources.prepare_for(primary, producer, profile)
    }
}

impl WorldInputResources {
    fn capture_primary(
        &self,
        base: &ExactDeclarationContext,
        producer: [u8; 32],
    ) -> Result<crate::declaration_context::WorldPrimaryInputs, CompileError> {
        let context = base
            .clone()
            .admit_producer(producer)?
            .admit_publications(&self.lexical.request_publications)?;
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::ColdWorldCompilerBasisCapture,
            1,
        );
        let primary = Arc::new(context).capture_world_primary_inputs(producer)?;
        Ok(primary
            .import_type_interfaces(self.lexical.observation_type_interfaces())?
            .primary)
    }

    fn materialize_primary(
        primary: &crate::declaration_context::WorldPrimaryInputs,
    ) -> Result<(DecodedContext, ReachableBlocks), CompileError> {
        let snapshot = primary.context().snapshot();
        let store = fvm_ipld_blockstore::MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        let context = materializer
            .materialize_context(None, &snapshot)
            .map_err(|error| source_failure(error.to_string()))?;
        let primary_root = context;
        let staged = materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let primary_blocks = ReachableBlocks::default()
            .replace_roots(&staged, vec![*primary_root.root().cid()])
            .map_err(|error| source_failure(error.to_string()))?;
        let work = primary_blocks.work();
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::SemanticDigestInputByte,
            work.verified_bytes,
        );
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::MaterializationGraphVisit,
            work.link_visits.saturating_add(work.unlink_visits),
        );
        Ok((primary_root, primary_blocks))
    }

    fn prepare_for(
        self,
        primary_inputs: crate::declaration_context::WorldPrimaryInputs,
        producer: [u8; 32],
        profile: [u8; 32],
    ) -> Result<Arc<CompilerWorldRestoration>, CompileError> {
        let (primary_root, runtime_context_blocks) = Self::materialize_primary(&primary_inputs)?;
        let primary_blocks = ReachableBlocks::default();
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::InputFdEnumeration,
            1,
        );
        let mut rows = WorldColdRows {
            producer,
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: crate::declaration_context::original_inputs::OriginalInputArenaTable::with_byte_limit(capture_allowance()?),
            diagnostics: crate::artifacts::CompilerDiagnosticCapture::input_artifacts(
                self.directory.path(),
            ),
        };
        // Reserve source encoding and semantic metadata before staging compiler inputs.
        let envelope_bytes = (self.sources.encoded().len() as u64)
            .checked_add(self.bindings.metadata_bytes)
            .and_then(|n| n.checked_add(self.lexical.metadata_bytes))
            .and_then(|n| n.checked_add(self.lexical.unavailable.metadata_bytes))
            .ok_or_else(source_size_failure)?;
        let mut remaining_raw = capture_allowance()?
            .checked_sub(envelope_bytes)
            .ok_or_else(source_size_failure)?;
        let mut binding_materializer = Materializer::new(&primary_blocks);
        let (base, primary_associations) = materialize_primary_associations(
            primary_inputs.context(),
            &producer,
            self.directory.path(),
            &mut rows,
            &mut binding_materializer,
            &mut remaining_raw,
        )?;
        let mut binding_rows = imbl::OrdMap::new();
        let mut visible = Vec::with_capacity(self.bindings.rows.len());
        let mut staged_dependencies = BTreeMap::new();
        let mut row_changes = BTreeMap::new();
        for artifact in self.bindings.rows.values() {
            crate::host_work::checkpoint()?;
            let (row, row_fact) = encode_checked_value_row(
                artifact,
                &mut rows,
                &WorldDependencyRows::new(),
                &mut staged_dependencies,
                &mut remaining_raw,
            )?;
            let row_root = binding_materializer
                .materialize_value(&row_fact)
                .map_err(|error| source_failure(error.to_string()))?;
            binding_rows.insert(artifact.owner().module_name(), row_root);
            // Alias multiplicity never changes a distinct row fact's dependency count.
            row_changes
                .entry(row_root)
                .or_insert((1, artifact.type_product().clone()));
            visible.push(row);
        }
        let (dependency_rows, dependency_changes) = settle_dependency_rows(
            &WorldDependencyRows::new(),
            row_changes,
            staged_dependencies,
        )?;
        if let Some(capture) = &rows.diagnostics {
            if let Err(error) = capture.finish_original_parts() {
                tracing::warn!(%error,"compiler world input diagnostic manifest is incomplete");
            }
        }
        let binding_facts = self.bindings.cold_snapshot(&binding_rows)?;
        let bindings = binding_materializer
            .materialize_map(None, &binding_facts)
            .map_err(|error| source_failure(error.to_string()))?;
        let lexical_root = self
            .lexical
            .materialize(primary_inputs.context(), &mut binding_materializer)?;
        let staged = binding_materializer
            .finish()
            .map_err(|error| source_failure(error.to_string()))?;
        let semantic_roots = SemanticRoots {
            primary: *primary_root.root().cid(),
            associations: *primary_associations.root().cid(),
            bindings: *bindings.root().cid(),
            lexical: lexical_root,
        };
        let primary_blocks = primary_blocks
            .replace_roots(
                &staged,
                vec![
                    semantic_roots.associations,
                    semantic_roots.bindings,
                    semantic_roots.lexical,
                ],
            )
            .map_err(|error| source_failure(error.to_string()))?;
        let work = primary_blocks.work();
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::SemanticDigestInputByte,
            work.verified_bytes,
        );
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::MaterializationGraphVisit,
            work.link_visits.saturating_add(work.unlink_visits),
        );
        let visibility = world_bytes(&world_array(vec![
            world_text("TPCWBIND4"),
            self.bindings.query_scope.into(),
            world_blob(bindings.root().cid().to_bytes()),
        ]))?;
        let blocks = primary_blocks
            .blocks()
            .map(|(cid, body)| world_array(vec![world_blob(cid.to_bytes()), world_blob(body)]))
            .collect();
        // CID-validated roots bind logical facts. Cold transfer order and raw
        // image inventory are not part of a live successor's fixed identity.
        let product = world_restoration_product(
            &semantic_roots,
            self.sources.seal(),
            &producer,
            &profile,
            self.bindings.query_scope,
        )?;
        let logical_id = world_digest(&product);
        let compiler_input_identity = compiler_input_identity(
            &semantic_roots,
            self.sources.seal(),
            &producer,
            &profile,
            self.bindings.query_scope,
        )?;
        let source_path = self.directory.path().join("sources.bin");
        std::fs::write(&source_path, self.sources.encoded())?;
        let acquisition = rows
            .arenas
            .acquisition(rows.images.into_values().collect())?;
        let descriptor = crate::declaration_context::original_inputs::OriginalInputDescriptor::new(
            vec![
                world_text("TPCWORLD"),
                6u64.into(),
                world_blob(&product),
                world_path(&source_path)?,
                world_blob(producer),
                world_blob(profile),
                world_array(vec![
                    world_array(base),
                    world_array(visible),
                    world_array(dependency_changes),
                ]),
            ],
            acquisition,
            vec![
                world_blob(&visibility),
                world_blob(primary_associations.root().cid().to_bytes()),
                world_array(blocks),
            ],
        );
        Ok(Arc::new(CompilerWorldRestoration {
            logical_id,
            compiler_input_identity,
            inputs: self,
            product: product.into(),
            primary_root,
            runtime_context_blocks,
            primary_blocks,
            primary_associations,
            primary_inputs,
            bindings,
            binding_rows,
            dependency_rows,
            lexical_root,
            producer,
            profile,
            descriptor,
            successor: None,
        }))
    }
}

fn scoped_world_action<T>(
    action: impl FnOnce() -> Result<T, CompileError>,
) -> Result<T, CompileError> {
    if tidepool_extract_cmd::CompilerTransactionOrigin::current().is_none() {
        return Err(source_failure(
            "compiler world requires the runtime source compiler transaction",
        ));
    }
    action()
}

fn world_command(
    identity: &tidepool_extract_cmd::CompilerIdentity,
    affinity: Option<&tidepool_extract_cmd::CompilerWorkerLocation>,
) -> Result<
    (
        tidepool_extract_cmd::ExtractCmd,
        tidepool_extract_cmd::CompilerEndpoint,
    ),
    CompileError,
> {
    crate::host_work::checkpoint()?;
    let mut cmd =
        tidepool_extract_cmd::ExtractCmd::new().map_err(|e| source_failure(e.to_string()))?;
    cmd.set_worker_affinity_hint(affinity.cloned());
    let endpoint = cmd.bind().map_err(CompileError::CompilerEndpoint)?;
    if endpoint.identity() != identity {
        return Err(source_failure(
            "compiler world endpoint changed before submission",
        ));
    }
    Ok((cmd, endpoint))
}

fn world_execute(
    cmd: &tidepool_extract_cmd::ExtractCmd,
    endpoint: tidepool_extract_cmd::CompilerEndpoint,
    resources: tidepool_extract_cmd::CompilerInputResources,
) -> Result<tidepool_extract_cmd::ExtractRun, CompileError> {
    CompileError::compiler_invocation_result(endpoint.execute_with_input_resources(
        cmd,
        resources,
        |_| {},
    ))
}

enum WorldAcquisitionOutcome {
    Ready(WorldRealizationObservation),
    Missing(tidepool_extract_cmd::WorldAcquisitionMiss),
}

fn world_acquisition_outcome(
    run: tidepool_extract_cmd::ExtractRun,
    root: &str,
) -> Result<WorldAcquisitionOutcome, CompileError> {
    use tidepool_extract_cmd::EnsureExactInputsOutcome as O;
    match O::decode(&run.output.stdout).map_err(world_response_decode_error)? {
        O::Ready {
            world,
            realization,
            residency,
        } if world == root => {
            WorldRealizationObservation::received(realization, run.worker_location, residency)
                .map(WorldAcquisitionOutcome::Ready)
        }
        O::NeedsAcquisition { world, reason } if world == root => {
            Ok(WorldAcquisitionOutcome::Missing(reason))
        }
        O::Rejected(reason) => Err(source_failure(format!(
            "compiler refused world acquisition: {reason:?}"
        ))),
        _ => Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        )),
    }
}

fn cold_world_acquisition(
    restoration: &CompilerWorldRestoration,
) -> Result<
    (
        tidepool_extract_cmd::ExactInputsAcquisition,
        tidepool_extract_cmd::CompilerInputResources,
    ),
    CompileError,
> {
    use tidepool_extract_cmd::ExactInputsAcquisition as A;
    match &restoration.successor {
        Some(successor) => {
            let mut cached = successor
                .cold
                .lock()
                .map_err(|_| source_failure("successor recovery lock poisoned"))?;
            if cached.is_none() {
                *cached = Some(restoration.prepare_cold()?);
            }
            let cold = cached.as_ref().expect("checked successor cold restoration");
            let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
            resources.add_directory(cold.inputs.directory.clone());
            let descriptor = cold.descriptor.materialize("world.cbor", &mut resources)?;
            Ok((A::Complete(descriptor.path), resources))
        }
        None => {
            let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
            resources.add_directory(restoration.inputs.directory.clone());
            let descriptor = restoration
                .descriptor
                .materialize("world.cbor", &mut resources)?;
            Ok((A::Complete(descriptor.path), resources))
        }
    }
}

fn ensure_world(
    world: &CompilerWorld,
    identity: &tidepool_extract_cmd::CompilerIdentity,
) -> Result<tidepool_extract_cmd::WorldRealizationRef, CompileError> {
    use tidepool_extract_cmd::{ExactInputsAcquisition as A, ExactInputsRequest};
    let restoration = &world.restoration;
    if CanonicalProducerIdentity::from_compiler(identity).sha256() != restoration.producer
        || identity
            .package_source_association()
            .map(|s| s.profile_id())
            != Some(&restoration.profile)
    {
        return Err(source_failure(
            "compiler world producer/package profile differs",
        ));
    }
    let root = world_hex(world.logical_id());
    let observed = world
        .realization
        .lock()
        .map_err(|_| source_failure("world realization lock poisoned"))?
        .clone();
    if let Some(previous) = &observed {
        // Only an actual issued reference can make a resident lookup meaningful.
        let (mut cmd, endpoint) = world_command(identity, previous.location.as_ref())?;
        cmd.ensure_exact_inputs(ExactInputsRequest {
            root: root.clone(),
            acquisition: A::Resident(previous.reference.clone()),
        });
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::WorldEnsureResidentProbe,
            1,
        );
        match world_acquisition_outcome(world_execute(&cmd, endpoint, Default::default())?, &root)?
        {
            WorldAcquisitionOutcome::Ready(ready) => {
                crate::host_work::record_host_work(
                    crate::host_work::HostWorkCounter::WorldEnsureResidentHit,
                    1,
                );
                let reference = ready.reference.clone();
                *world
                    .realization
                    .lock()
                    .map_err(|_| source_failure("world realization lock poisoned"))? = Some(ready);
                return Ok(reference);
            }
            WorldAcquisitionOutcome::Missing(_reason) => {
                crate::host_work::record_host_work(
                    crate::host_work::HostWorkCounter::WorldEnsureNeedsAcquisition,
                    1,
                );
            }
        }
    }
    if !tidepool_extract_cmd::retain_compiler_input_directory(Arc::clone(
        &restoration.inputs.directory,
    )) {
        return Err(source_failure(
            "world acquisition requires its compiler scope",
        ));
    }
    let predecessor = restoration
        .successor
        .as_ref()
        .map(|successor| {
            successor
                .realization
                .lock()
                .map(|held| held.clone())
                .map_err(|_| source_failure("predecessor realization lock poisoned"))
        })
        .transpose()?
        .flatten();
    let (acquisition, files, is_successor) = match (&restoration.successor, &predecessor) {
        (Some(successor), Some(previous)) => {
            let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
            resources.add_directory(restoration.inputs.directory.clone());
            let descriptor = restoration
                .descriptor
                .materialize("successor.cbor", &mut resources)?;
            (
                A::Successor {
                    predecessor: world_hex(&successor.predecessor),
                    realization: previous.reference.clone(),
                    descriptor: descriptor.path,
                },
                resources,
                true,
            )
        }
        _ => {
            let (acquisition, files) = cold_world_acquisition(restoration)?;
            (acquisition, files, false)
        }
    };
    let affinity = observed
        .as_ref()
        .or(predecessor.as_ref())
        .and_then(|previous| previous.location.as_ref());
    let submit = |acquisition,
                  files: tidepool_extract_cmd::CompilerInputResources|
     -> Result<WorldAcquisitionOutcome, CompileError> {
        let (mut cmd, endpoint) = world_command(identity, affinity)?;
        cmd.ensure_exact_inputs(ExactInputsRequest {
            root: root.clone(),
            acquisition,
        });
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::InputFdExport,
            files.file_count() as u64,
        );
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::WorldEnsureComplete,
            1,
        );
        let diagnostics = crate::artifacts::CompilerDiagnosticCapture::start(
            restoration.inputs.directory.path(),
            &cmd,
        );
        let run = world_execute(&cmd, endpoint, files)?;
        diagnostics.completed(
            restoration.inputs.directory.path(),
            &cmd,
            run.success(),
            &run.output.stderr,
        );
        world_acquisition_outcome(run, &root)
    };
    let ready = match submit(acquisition, files)? {
        WorldAcquisitionOutcome::Ready(ready) => ready,
        WorldAcquisitionOutcome::Missing(_reason) if is_successor => {
            // A known missing predecessor is reconstructed from this exact
            // retained World owner. No query, accepted compile, or effect is retried.
            let (acquisition, files) = cold_world_acquisition(restoration)?;
            match submit(acquisition, files)? {
                WorldAcquisitionOutcome::Ready(ready) => ready,
                WorldAcquisitionOutcome::Missing(_) => {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ))
                }
            }
        }
        WorldAcquisitionOutcome::Missing(_) => {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ))
        }
    };
    crate::host_work::record_host_work(
        crate::host_work::HostWorkCounter::WorldEnsureCompleteReady,
        1,
    );
    let reference = ready.reference.clone();
    *world
        .realization
        .lock()
        .map_err(|_| source_failure("world realization lock poisoned"))? = Some(ready);
    Ok(reference)
}

#[cfg(test)]
pub(crate) fn assert_observation_completion(
    action: &CompilerWorld,
    published: &CompilerWorld,
    issued: &crate::artifact_inventory::AcquiredNativeClosures,
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
) -> Result<(), CompileError> {
    let action = action
        .retain_native_completion()
        .expect("effect acquired native code");
    let held = published
        .retain_native_completion()
        .expect("publication retained completion");
    assert!(action.closures.same_held_owners(issued));
    assert!(held.closures.same_held_owners(issued));
    let prior = &published.restoration.inputs;
    let cold = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
        None,
        prior.bindings.clone(),
        prior.sources.clone(),
        prior.lexical.clone(),
    )?;
    let empty = cold.clone().prepare(endpoint)?;
    assert!(empty
        .primary_inputs
        .context()
        .compiler_source_support()
        .acquired_native_closures()
        .is_empty());
    let retained = cold.with_retained_completion(Some(held.clone()));
    let restored = open_world(retained.clone(), endpoint)?;
    assert_eq!(published.logical_id(), restored.logical_id());
    assert!(restored
        .retain_native_completion()
        .expect("cold observation retained completion")
        .closures
        .same_held_owners(issued));
    let mut producer = held.producer;
    producer[0] ^= 1;
    let mut profile = held.profile;
    profile[0] ^= 1;
    for (producer, profile) in [(producer, held.profile), (held.producer, profile)] {
        let crossed = Arc::new(RetainedWorldCompletion {
            producer,
            profile,
            closures: held.closures.clone(),
        });
        assert!(matches!(
            retained
                .clone()
                .with_retained_completion(Some(crossed))
                .prepare(endpoint),
            Err(CompileError::ExtractFailed(_))
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn assert_actual_world_reference_pairing(
    world: &CompilerWorld,
    identity: &tidepool_extract_cmd::CompilerIdentity,
) -> Result<(), CompileError> {
    use tidepool_extract_cmd::{ExactInputsAcquisition, ExactInputsRequest};
    ensure_world(world, identity)?;
    let before = world
        .realization
        .lock()
        .unwrap()
        .clone()
        .expect("actual acquired World");
    assert!(before.location.is_some(), "real daemon BEGIN location");
    let root = world_hex(world.logical_id());
    let (mut cmd, endpoint) = world_command(identity, before.location.as_ref())?;
    cmd.ensure_exact_inputs(ExactInputsRequest {
        root: root.clone(),
        acquisition: ExactInputsAcquisition::Resident(before.reference.clone()),
    });
    let mut run = world_execute(&cmd, endpoint, Default::default())?;
    assert!(before
        .reference
        .matches_location(run.worker_location.as_ref().expect("actual BEGIN")));
    let decoded = tidepool_extract_cmd::EnsureExactInputsOutcome::decode(&run.output.stdout)
        .expect("actual Ready response");
    assert!(
        matches!(decoded, tidepool_extract_cmd::EnsureExactInputsOutcome::Ready { ref realization, .. }
        if realization == &before.reference)
    );
    // Alter only transport DATA, retaining the actual BEGIN observation and
    // the same production response decoder used before cache publication.
    let reference = before.reference.as_str().as_bytes();
    let offset = run
        .output
        .stdout
        .windows(reference.len())
        .position(|bytes| bytes == reference)
        .expect("actual encoded reference");
    run.output.stdout[offset] = if reference[0] == b'0' { b'1' } else { b'0' };
    let error = world_acquisition_outcome(run, &root)
        .err()
        .expect("crossed worker must refuse");
    let CompileError::CompilerEndpoint(error) = error else {
        panic!("typed protocol refusal")
    };
    assert_eq!(
        error.response_rejection(),
        Some(tidepool_extract_cmd::CompilerResponseRejection::ProvenanceMismatch)
    );
    let after = world.realization.lock().unwrap();
    assert_eq!(after.as_ref().unwrap().reference, before.reference);
    assert_eq!(after.as_ref().unwrap().location, before.location);
    Ok(())
}

/// Acquire the exact published logical world independently of its next demand.
/// Runtime source admission owns the current physical transaction and its END.
pub fn open_world(
    cold: CompilerWorldOpenInputs,
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
) -> Result<Arc<CompilerWorld>, CompileError> {
    scoped_world_action(|| {
        let restoration = cold.prepare(endpoint)?;
        let world = Arc::new(CompilerWorld {
            restoration,
            realization: Arc::new(Mutex::new(None)),
            position: None,
        });
        ensure_world(&world, endpoint.identity())?;
        Ok(world)
    })
}

/// Observe the held logical world with a fresh operation authority. Residency
/// loss restores its retained product; accepted/uncertain queries are not replayed.
pub fn query_public_module(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    question: PublicModuleQuestion,
) -> Result<WorldQueryResult, CompileError> {
    scoped_world_action(|| query_world_inner(endpoint.identity(), Arc::clone(world), question))
}

/// Observe current lexical/type facts of the same held World. The supplied
/// view is descriptive correlation; it does not issue runtime admission.
pub fn query_scope(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    question: WorldObservationQuestion,
    provenance: &crate::inspection::ScopeProvenance,
) -> Result<ScopedWorldQueryResult, CompileError> {
    if provenance.scope != crate::inspection::NameScope::Current {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    scoped_world_action(|| {
        let bytes = query_world_transport(
            endpoint.identity(),
            world,
            scoped_question_wire(&question, provenance),
        )?;
        let decoded = tidepool_extract_report::world_query::decode_world_observation(
            &bytes,
            &tidepool_extract_report::world_query::WorldObservationExpectation {
                world: world.logical_id(),
                question: &question,
                generation: provenance.generation,
                fingerprint: &provenance.fingerprint,
            },
        )
        .map_err(world_answer_decode_error)?;
        Ok(ScopedWorldQueryResult {
            world: Arc::clone(world),
            question,
            decoded,
        })
    })
}

fn scoped_question_wire(
    question: &WorldObservationQuestion,
    provenance: &crate::inspection::ScopeProvenance,
) -> tidepool_extract_cmd::WorldQueryQuestion {
    use crate::inspection::{IdentifierNamespace, NameNamespace};
    use tidepool_extract_cmd::WorldQueryQuestion as Q;
    let structured = |namespace, name: String| StructuredInspection {
        scope: InspectionScope::Current,
        namespace,
        name,
        generation: provenance.generation,
        fingerprint: provenance.fingerprint.clone(),
    };
    let query_namespace = |namespace| match namespace {
        NameNamespace::Any => InspectionNamespace::Any,
        NameNamespace::Value => InspectionNamespace::Value,
        NameNamespace::Type => InspectionNamespace::Type,
        NameNamespace::Constructor => InspectionNamespace::Constructor,
    };
    match question {
        WorldObservationQuestion::Info(query) => Q::ScopeInfo(structured(
            query_namespace(query.namespace),
            query.name.clone(),
        )),
        WorldObservationQuestion::Type(query) => Q::ScopeType(structured(
            query_namespace(query.namespace),
            query.name.clone(),
        )),
        WorldObservationQuestion::RowFit(reference) => Q::RowFit {
            query: structured(
                match reference.namespace {
                    IdentifierNamespace::Value => InspectionNamespace::Value,
                    IdentifierNamespace::Type => InspectionNamespace::Type,
                    IdentifierNamespace::Constructor => InspectionNamespace::Constructor,
                    IdentifierNamespace::Field => InspectionNamespace::Field,
                },
                reference.name.clone(),
            ),
            defining_module: reference.module.clone(),
        },
        WorldObservationQuestion::Expression(expression) => Q::Expression {
            generation: provenance.generation,
            fingerprint: provenance.fingerprint.clone(),
            expression: expression.clone(),
        },
        WorldObservationQuestion::TypeSearch { pattern, limit } => Q::TypeSearch {
            generation: provenance.generation,
            fingerprint: provenance.fingerprint.clone(),
            pattern: pattern.clone(),
            limit: *limit,
        },
    }
}

/// Parse current authored input in the logical world. Source authority and
/// physical END remain with the caller's runtime source compiler transaction.
pub fn plan_cell(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    recipe: Arc<tidepool_extract_cmd::WorldCellRecipe>,
    operand: Option<Arc<CompilerWorldCellOperand>>,
) -> Result<Arc<crate::cell_plan::CompilerWorldCellPlan>, CompileError> {
    scoped_world_action(|| {
        let producer = CanonicalProducerIdentity::from_compiler(endpoint.identity()).sha256();
        let profile = endpoint
            .identity()
            .package_source_association()
            .ok_or_else(|| {
                source_failure("cell planning requires its retained compiler deployment")
            })?;
        if producer != world.restoration.producer
            || profile.profile_id() != &world.restoration.profile
            || operand
                .as_ref()
                .is_some_and(|operand| operand.row.world_issuer().0 != producer)
        {
            return Err(source_failure(
                "cell operand or World belongs to another compiler deployment",
            ));
        }
        let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
        let output = directory.path().join("cell-plan.cbor");
        if !tidepool_extract_cmd::retain_compiler_input_directory(Arc::clone(&directory)) {
            return Err(source_failure(
                "world cell planning requires its compiler scope",
            ));
        }
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        resources.add_directory(directory.clone());
        let operand_identity = operand.as_ref().map(|operand| operand.semantic_sha256());
        let lexical = &world.restoration.inputs.lexical;
        let request = tidepool_extract_cmd::WorldCellPlanRequest {
            world: *world.logical_id(),
            import_lines: Arc::clone(&lexical.import_lines),
            declaration_module: lexical
                .declaration
                .as_ref()
                .map(|selection| match selection {
                    WorldDeclarationSelection::Joined(join) => join.reserved().module.clone(),
                    WorldDeclarationSelection::Recovered(tip) => tip.root().module.clone(),
                }),
            recipe: Arc::clone(&recipe),
            operand: operand_identity,
            output: output.clone(),
        };
        let (mut command, bound) = world_command(endpoint.identity(), None)?;
        command
            .world_cell_plan(request)
            .map_err(|error| source_failure(error.to_string()))?;
        let diagnostics =
            crate::artifacts::CompilerDiagnosticCapture::start(directory.path(), &command);
        let result = world_execute(&command, bound, resources)?;
        diagnostics.completed(
            directory.path(),
            &command,
            result.success(),
            &result.output.stderr,
        );
        crate::diag::decode_extract_result(
            result.success(),
            &result.output.stdout,
            &result.output.stderr,
        )?;
        let receipt = crate::checked_cell::read(output, 8 << 20)?;
        crate::cell_plan::admit_world_plan(
            Arc::clone(world),
            recipe,
            operand,
            CanonicalProducerIdentity::from_compiler(endpoint.identity()).sha256(),
            receipt,
        )
    })
}

/// Physical completion of one world-bound preparation. Only the checked
/// program issuer in this module can turn these observations into authority.
struct WorldCellOutputAdmission {
    compiler_observation: WorldCellCompilerObservation,
    request_correlation: String,
    plan_receipt_sha256: [u8; 32],
    pub(crate) origin: tidepool_extract_cmd::CompilerTransactionOrigin,
    pub(crate) reservation: Arc<crate::cell_plan::CompilerWorldCellReservation>,
    pub(crate) directory: Arc<tempfile::TempDir>,
    pub(crate) observations: Arc<[u8]>,
    pub(crate) common_files: BTreeMap<PathBuf, [u8; 32]>,
    package_sets: BTreeMap<PathBuf, WorldPackageSet>,
    pub(crate) demanded_rows: Vec<Arc<CheckedValueArtifact>>,
    pub(crate) captured_files: BTreeMap<PathBuf, WorldOutputFile>,
    pub(crate) validation: crate::recovery_artifacts::PackageInterfaceValidation,
    native_demands: Arc<native_demand::WorldNativeDemandCompletion>,
    segments: Vec<Arc<crate::checked_cell::CheckedTypedSegmentPlan>>,
    stages: Vec<Arc<CheckedWorldCellStage>>,
    item_proofs: Vec<Arc<WorldItemProof>>,
}

impl WorldCellOutputAdmission {
    pub(crate) fn reservation(&self) -> &Arc<crate::cell_plan::CompilerWorldCellReservation> {
        &self.reservation
    }

    pub(crate) fn primary_context(&self) -> &Arc<ExactDeclarationContext> {
        self.native_demands.primary.context()
    }
    pub(crate) fn segments(&self) -> &[Arc<crate::checked_cell::CheckedTypedSegmentPlan>] {
        &self.segments
    }

    /// One decoded item proof per reservation slot, correlated with the same
    /// physical output that produced the captured files.
    pub(crate) fn item_proofs(&self) -> &[Arc<WorldItemProof>] {
        &self.item_proofs
    }
}

/// Bytes and their observed seal from the one named output acquisition. This
/// carries physical custody, independently of semantic or native admission.
#[derive(Clone, Debug)]
pub(crate) struct WorldOutputFile {
    pub(crate) dependency_base:
        std::sync::OnceLock<Arc<crate::declaration_context::WorldDependencyBase>>,
    pub(crate) package_relation:
        std::sync::OnceLock<Arc<crate::certified_products::WorldPackageRelation>>,
    pub(crate) offered_package: Option<Arc<crate::certified_products::ParsedPackageBody>>,
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}

impl WorldOutputFile {
    fn from_private_source(body: &str, expected: [u8; 32]) -> Result<Self, CompileError> {
        let sha256 = world_digest(body.as_bytes());
        if sha256 != expected {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        Ok(Self {
            bytes: Arc::from(body.as_bytes()),
            sha256,
            dependency_base: Default::default(),
            package_relation: Default::default(),
            offered_package: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(bytes: Vec<u8>) -> Self {
        Self {
            sha256: world_digest(&bytes),
            bytes: bytes.into(),
            dependency_base: Default::default(),
            package_relation: Default::default(),
            offered_package: None,
        }
    }

    fn offer_cost(&self) -> usize {
        self.bytes
            .len()
            .saturating_add(std::mem::size_of::<([u8; 32], Self, [usize; 6])>())
    }

    pub(crate) fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
    pub(crate) fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
}

fn world_stage_ordinal(namespace: &str) -> Option<usize> {
    let n = namespace.strip_prefix("stage-")?;
    if (n.len() > 1 && n.starts_with('0')) || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

// Product paths in a World are canonical functions of their digest. A held
// relation and the same sorted sequence of individually transferred envelopes
// therefore commit to the same stage identity.
pub(crate) type HeldPackageTables =
    BTreeMap<[u8; 32], Arc<crate::certified_products::WorldPackageRelation>>;

enum WorldPackageSet {
    Individual([u8; 32]),
    Held(HeldPackageTables, Option<[u8; 32]>),
}

fn package_product_namespace(path: &Path) -> Option<&Path> {
    let directory = path.parent()?;
    (directory.file_name()? == "package-products")
        .then(|| directory.parent())
        .flatten()
}

fn package_relation_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split_once('.'))
        .is_some_and(|(_, suffix)| suffix == "packages.cbor")
}

impl WorldPackageSet {
    fn capture(
        common: &BTreeMap<PathBuf, [u8; 32]>,
        omitted: &BTreeMap<&Path, u64>,
        captured: &BTreeMap<PathBuf, WorldOutputFile>,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<BTreeMap<PathBuf, Self>, CompileError> {
        let mut sets = BTreeMap::new();
        let mut groups = BTreeMap::<PathBuf, HeldPackageTables>::new();
        let reject = || world_response_error(CompilerResponseRejection::ProvenanceMismatch);
        // Canonical paths for each stage are consecutive in the manifest.
        let mut files = common.iter().peekable();
        while let Some((path, digest)) = files.next() {
            let (namespace, set) = if let Some(namespace) = package_product_namespace(path) {
                let siblings = std::iter::from_fn(|| {
                    files.next_if(|(path, _)| package_product_namespace(path) == Some(namespace))
                });
                let mut hash = blake3::Hasher::new();
                for (path, digest) in std::iter::once((path, digest)).chain(siblings) {
                    if !WorldFileOffer::eligible(path, digest) {
                        return Err(reject());
                    }
                    hash.update(digest);
                }
                (namespace, Self::Individual(*hash.finalize().as_bytes()))
            } else if package_relation_path(path) && omitted.contains_key(path.as_path()) {
                let namespace = path.parent().ok_or_else(reject)?;
                let relation = captured
                    .get(path)
                    .and_then(|file| file.package_relation.get())
                    .ok_or_else(reject)?;
                if groups
                    .entry(namespace.to_owned())
                    .or_default()
                    .insert(*digest, Arc::clone(relation))
                    .is_some()
                {
                    return Err(reject());
                }
                continue;
            } else {
                continue;
            };
            if sets.insert(namespace.to_owned(), set).is_some() {
                return Err(reject());
            }
        }
        for (namespace, tables) in groups {
            let seal =
                crate::certified_products::WorldPackageRelation::held_inventory(&tables, operation)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error)))?;
            if sets.insert(namespace, Self::Held(tables, seal)).is_some() {
                return Err(reject());
            }
        }
        Ok(sets)
    }

    fn seal(&self) -> Option<[u8; 32]> {
        match self {
            Self::Individual(hash) => Some(*hash),
            Self::Held(_, hash) => *hash,
        }
    }
}

/// Immutable bytes and bounded package or dependency parses. The receiving
/// stage supplies its paths, roles, interface witnesses and execution authority.
#[derive(Clone, Default)]
pub(crate) struct WorldFileOffer(Arc<BTreeMap<[u8; 32], WorldOutputFile>>);

impl WorldFileOffer {
    pub(crate) fn diagnostic_bytes(&self, digest: &[u8; 32]) -> Option<&[u8]> {
        self.0.get(digest).map(|file| file.bytes.as_ref())
    }

    fn from_stage(
        namespace: &Path,
        captured: &BTreeMap<PathBuf, WorldOutputFile>,
        packages: &[Arc<crate::certified_products::CertifiedPackageCodeProduct>],
        mut remaining: usize,
    ) -> Self {
        let mut bodies = BTreeMap::new();
        for (path, file) in captured {
            if !path.starts_with(namespace)
                || !Self::eligible(path, file.sha256())
                || file.bytes.is_empty()
                || file.bytes.len() as u64
                    > tidepool_extract_cmd::WorldCellPrepareRequest::MAX_OFFERED_BODY_BYTES
                || bodies.contains_key(file.sha256())
            {
                continue;
            }
            // The body and its index must fit in the unused row retention
            // allowance. A skipped body simply travels physically next time.
            if let Some(rest) = remaining.checked_sub(file.offer_cost()) {
                remaining = rest;
                bodies.insert(
                    file.sha256,
                    WorldOutputFile {
                        bytes: Arc::clone(file.bytes()),
                        sha256: file.sha256,
                        package_relation: Default::default(),
                        offered_package: None,
                        dependency_base: Default::default(),
                    },
                );
            }
        }
        // A grouped hit has no individual capture paths. Preserve partial
        // transfers for a later, different relation using the exact products
        // admitted by this stage, under the same retention budget.
        if captured.iter().any(|(path, source)| {
            path.starts_with(namespace)
                && source
                    .package_relation
                    .get()
                    .is_some_and(|r| r.pins_products(packages))
        }) {
            for product in packages {
                let sha256 = *product.envelope_sha256();
                if product.bytes().len() as u64
                    > tidepool_extract_cmd::WorldCellPrepareRequest::MAX_OFFERED_BODY_BYTES
                {
                    continue;
                }
                if let std::collections::btree_map::Entry::Vacant(entry) = bodies.entry(sha256) {
                    let file = WorldOutputFile {
                        bytes: Arc::clone(product.bytes()),
                        sha256,
                        package_relation: Default::default(),
                        offered_package: None,
                        dependency_base: Default::default(),
                    };
                    if let Some(rest) = remaining.checked_sub(file.offer_cost()) {
                        remaining = rest;
                        entry.insert(file);
                    }
                }
            }
        }
        // Preserve file priority. Never inherit a proof from an earlier offer
        // unless this exact envelope was admitted by the newly sealed stage.
        for product in packages {
            let Some(file) = bodies.get_mut(product.envelope_sha256()) else {
                continue;
            };
            if file.offered_package.is_none() && Arc::ptr_eq(file.bytes(), product.bytes()) {
                let body = product.parsed_body();
                if let Some(rest) = remaining.checked_sub(body.retention_cost()) {
                    remaining = rest;
                    file.offered_package = Some(Arc::new(body.clone()));
                }
            }
        }
        // Decoded dependency rows may travel only with the exact byte pin that
        // issued them. Prefer retaining the existing native files and parses.
        for (path, source) in captured {
            if !path.starts_with(namespace) {
                continue;
            }
            if let (Some(base), Some(file)) = (
                source.dependency_base.get(),
                bodies.get_mut(source.sha256()),
            ) {
                if Arc::ptr_eq(source.bytes(), file.bytes()) {
                    if let Some(rest) = remaining.checked_sub(base.retention_cost()) {
                        remaining = rest;
                        let _ = file.dependency_base.set(Arc::clone(base));
                    }
                }
            }
        }
        // The issued relation owns no additional envelope or interface bytes.
        // Keep it only if every one of its pins also survived this publication.
        for (path, source) in captured {
            if !path.starts_with(namespace) {
                continue;
            }
            let Some(relation) = source.package_relation.get() else {
                continue;
            };
            let Some(rest) = relation
                .retention_cost(&bodies, packages)
                .and_then(|cost| remaining.checked_sub(cost))
            else {
                continue;
            };
            if let Some(file) = bodies
                .get(source.sha256())
                .filter(|file| Arc::ptr_eq(source.bytes(), file.bytes()))
            {
                remaining = rest;
                let _ = file.package_relation.set(Arc::clone(relation));
            }
        }
        // A relation offer promises its complete envelope inventory. Never
        // advertise a bare descriptor after evicting a parse or interface.
        for (path, source) in captured {
            if path.starts_with(namespace)
                && package_relation_path(path)
                && bodies
                    .get(source.sha256())
                    .is_some_and(|file| file.package_relation.get().is_none())
            {
                bodies.remove(source.sha256());
            }
        }
        Self(Arc::new(bodies))
    }

    fn eligible(path: &Path, digest: &[u8; 32]) -> bool {
        let Some((stage, member)) = path.to_str().and_then(|s| s.split_once('/')) else {
            return false;
        };
        let Some((stem, suffix)) = member.split_once('.') else {
            return false;
        };
        if world_stage_ordinal(stage).is_none() {
            return false;
        }
        let seal = world_hex(digest);
        match stem.split_once('/') {
            Some(("package-interfaces", name)) => name == seal && suffix == "hi",
            Some(("package-products", name)) => name == seal && suffix == "cbor",
            None => {
                stem == seal
                    && matches!(
                        suffix,
                        "finalized.hi"
                            | "finalized.core"
                            | "finalized.certificate.cbor"
                            | "finalized.packages.cbor"
                            | "finalized.value.hi"
                            | "finalized.value.packages.cbor"
                            | "packages.cbor"
                            | "support.cbor"
                            | "dependencies.cbor"
                            | "selected.cbor"
                    )
            }
            _ => false,
        }
    }

    fn resolve(
        &self,
        reference: &WorldStageFileRef,
        len: u64,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<WorldOutputFile, CompileError> {
        world_output_relative(reference.relative())?;
        let file = self
            .0
            .get(reference.sha256())
            .filter(|file| {
                Self::eligible(reference.relative(), reference.sha256())
                    && (!package_relation_path(reference.relative())
                        || file.package_relation.get().is_some())
                    && file.bytes.len() as u64 == len
                    && file.bytes.len() <= operation.limits().max_bytes
            })
            .ok_or_else(|| world_response_error(CompilerResponseRejection::ProvenanceMismatch))?;
        // Charge the same bounded read, digest pass and Arc custody as a
        // physical transfer, in order, even though the pin avoids all three.
        operation
            .charge(file.bytes.len() + 1)
            .and_then(|_| operation.charge(file.bytes.len()))
            .and_then(|_| operation.charge(file.bytes.len()))
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        Ok(file.clone())
    }
}

/// Closed identity of one actual compiler stage. Original stages do not own a
/// typed executable plan or a native entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorldCellStageIdentity {
    Executable {
        typed_digest: String,
    },
    Declaration {
        ordinal: u64,
        owner: crate::declaration_join::ExactModuleIdentity,
    },
    Prologue {
        ordinal: u64,
        owner: crate::declaration_join::ExactModuleIdentity,
    },
}

impl WorldCellStageIdentity {
    /// The requested environment fixes the execution contract. Agreement
    /// among returned items alone would permit an entire stage to downgrade.
    fn admit_entry_ownership<'a>(
        &self,
        environment: &tidepool_extract_cmd::WorldCellEnvironment,
        outputs: impl Iterator<Item = &'a WorldItemOutputEvidence>,
    ) -> Result<bool, CompileError> {
        let private = matches!(self, Self::Executable { .. })
            && matches!(
                environment,
                tidepool_extract_cmd::WorldCellEnvironment::Resident { .. }
            );
        let mut instances: Option<&PrivateWorldEntry> = None;
        for proof in outputs {
            if proof.private() != private {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            if let Some(WorldEntryOwner::Private(row)) =
                proof.executable().map(WorldExecutableItemProof::owner)
            {
                if instances.replace(row).is_some_and(|prev| {
                    prev.source != row.source
                        || prev.orphans != row.orphans
                        || prev.families != row.families
                }) {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
            }
        }

        Ok(private)
    }

    pub(crate) fn decode(value: &ciborium::value::Value) -> Result<Self, CompileError> {
        let ciborium::value::Value::Array(fields) = value else {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        };
        match fields.first().map(answer_text).transpose()? {
            Some("exec") if fields.len() == 2 => {
                let typed_digest = answer_text(&fields[1])?;
                let digest = crate::execution_source::parse_digest(typed_digest)
                    .map_err(world_response_decode_error)?;
                if world_hex(&digest) != typed_digest {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                Ok(Self::Executable {
                    typed_digest: typed_digest.to_owned(),
                })
            }
            Some(kind @ ("declaration" | "prologue")) if fields.len() == 4 => {
                let ordinal = answer_u64(&fields[1])?;
                let owner = crate::declaration_join::ExactModuleIdentity {
                    unit: answer_text(&fields[2])?.to_owned(),
                    module: answer_text(&fields[3])?.to_owned(),
                };
                Ok(if kind == "declaration" {
                    Self::Declaration { ordinal, owner }
                } else {
                    Self::Prologue { ordinal, owner }
                })
            }
            _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
        }
    }

    pub(crate) fn original_owner(&self) -> Option<&crate::declaration_join::ExactModuleIdentity> {
        match self {
            Self::Executable { .. } => None,
            Self::Declaration { owner, .. } | Self::Prologue { owner, .. } => Some(owner),
        }
    }

    pub(crate) fn identity_bytes(&self) -> Vec<u8> {
        let fields = match self {
            Self::Executable { typed_digest } => vec![
                ciborium::value::Value::Text("exec".into()),
                ciborium::value::Value::Text(typed_digest.clone()),
            ],
            Self::Declaration { ordinal, owner } | Self::Prologue { ordinal, owner } => vec![
                ciborium::value::Value::Text(
                    if matches!(self, Self::Declaration { .. }) {
                        "declaration"
                    } else {
                        "prologue"
                    }
                    .into(),
                ),
                ciborium::value::Value::Integer((*ordinal).into()),
                ciborium::value::Value::Text(owner.unit.clone()),
                ciborium::value::Value::Text(owner.module.clone()),
            ],
        };
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&ciborium::value::Value::Array(fields), &mut bytes)
            .expect("in-memory stage identity");
        bytes
    }
}

#[derive(Clone, Debug)]
pub(crate) struct WorldStageFileRef {
    relative: PathBuf,
    sha256: [u8; 32],
}
impl WorldStageFileRef {
    pub(crate) fn relative(&self) -> &Path {
        &self.relative
    }
    pub(crate) fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
}
#[derive(Clone, Debug)]
pub(crate) struct WorldStageOutputs {
    generated: PathBuf,
    generated_range: std::ops::Range<usize>,
    source_receipt: WorldStageFileRef,
    module_manifest: WorldStageFileRef,
    certified_products: WorldStageFileRef,
}
impl WorldStageOutputs {
    pub(crate) fn generated(&self) -> &Path {
        &self.generated
    }
    pub(crate) fn checked_source<'a>(&self, source: &'a str) -> Option<&'a str> {
        source.get(self.generated_range.clone())
    }
    pub(crate) fn source_receipt(&self) -> &WorldStageFileRef {
        &self.source_receipt
    }
    pub(crate) fn certified_products(&self) -> &WorldStageFileRef {
        &self.certified_products
    }
}
/// Stage ownership comes only from the same completed preparation and its
/// exact ordered reservation. Named outputs remain in that physical owner.
#[derive(Clone, Debug)]
pub(crate) struct CheckedWorldCellStage {
    private: bool,
    index: usize,
    identity: WorldCellStageIdentity,
    ordinals: Vec<usize>,
    outputs: WorldStageOutputs,
    module_products: Arc<tidepool_repr::execution_schema::WorldModuleProducts>,
    compiler_inputs: Vec<WorldCellInput>,
    compiler_rows: Vec<Arc<CheckedValueArtifact>>,
    runtime_inputs: Vec<WorldCellInput>,
    dependencies: Arc<SealedStageDependencies>,
    runtime_rows: Vec<Arc<CheckedValueArtifact>>,
}
impl CheckedWorldCellStage {
    pub(crate) fn private(&self) -> bool {
        self.private
    }
    pub(crate) fn index(&self) -> usize {
        self.index
    }
    pub(crate) fn identity(&self) -> &WorldCellStageIdentity {
        &self.identity
    }
    pub(crate) fn ordinals(&self) -> &[usize] {
        &self.ordinals
    }
    pub(crate) fn outputs(&self) -> &WorldStageOutputs {
        &self.outputs
    }
    pub(crate) fn module_products(
        &self,
    ) -> &Arc<tidepool_repr::execution_schema::WorldModuleProducts> {
        &self.module_products
    }
    pub(crate) fn contains_output(&self, path: &Path) -> bool {
        path.starts_with(format!("stage-{}", self.ordinals[0]))
    }
    pub(crate) fn compiler_rows(&self) -> &[Arc<CheckedValueArtifact>] {
        &self.compiler_rows
    }
    pub(crate) fn runtime_rows(&self) -> &[Arc<CheckedValueArtifact>] {
        &self.runtime_rows
    }
    pub(crate) fn dependencies(&self) -> &Arc<SealedStageDependencies> {
        &self.dependencies
    }
}

/// A borrowed view of one authenticated stage's selected runtime inputs.
/// These observations do not grant access to a live runtime value.
pub struct WorldCellRuntimeInputs<'a> {
    stage: &'a CheckedWorldCellStage,
}
impl<'a> WorldCellRuntimeInputs<'a> {
    pub fn stage_first_ordinal(&self) -> usize {
        self.stage.ordinals[0]
    }
    pub fn inputs(&self) -> &'a [WorldCellInput] {
        &self.stage.runtime_inputs
    }
}

#[derive(Clone, Debug)]
enum WorldCellInputSource {
    BaseWorld {
        binding: WorldBindingFact,
        seal: ParsedWorldRowSeal,
    },
    CellOperand {
        operand: Arc<CompilerWorldCellOperand>,
        seal: ParsedWorldRowSeal,
    },
    PriorStage(WorldPriorProducedInput),
}

#[derive(Clone, Debug)]
struct WorldPriorProducedInput {
    producer: Arc<WorldItemOutputEvidence>,
    consumer: usize,
    binder_index: usize,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    defining_scope: u64,
    interface: WorldOutputFile,
}

/// Input evidence linked to its actual issuing binding, operand or captured
/// producer output. It grants no access to a live runtime value.
#[derive(Clone, Debug)]
pub struct WorldCellInput {
    occurrence: String,
    source: WorldCellInputSource,
}
impl WorldCellInput {
    fn view(&self) -> WorldInputRefView<'_> {
        let (origin, symbol, session_var, defining_scope, generation, seal): (
            _,
            _,
            _,
            _,
            _,
            &[u8],
        ) = match &self.source {
            WorldCellInputSource::BaseWorld { binding, seal } => (
                WorldCellInputOrigin::BaseWorld,
                &binding.symbol,
                binding.session_var.raw(),
                binding.defining_scope,
                binding.row.owner().gen.0,
                seal.encoded.as_slice(),
            ),
            WorldCellInputSource::CellOperand { operand, seal } => (
                WorldCellInputOrigin::CellOperand,
                operand.symbol(),
                operand.session_var().raw(),
                operand.defining_scope(),
                operand.generation(),
                seal.encoded.as_slice(),
            ),
            WorldCellInputSource::PriorStage(prior) => {
                let binder = &prior
                    .producer
                    .executable()
                    .expect("issued prior producer")
                    .binders()[prior.binder_index];
                (
                    WorldCellInputOrigin::PriorStage {
                        producer: prior.producer.index,
                        consumer: prior.consumer,
                    },
                    &prior.symbol,
                    binder.varid(),
                    prior.defining_scope,
                    prior
                        .producer
                        .placement
                        .value_generation()
                        .expect("issued prior binder producer"),
                    prior.interface.sha256(),
                )
            }
        };
        WorldInputRefView {
            origin,
            occurrence: &self.occurrence,
            symbol,
            session_var,
            defining_scope,
            generation,
            seal,
        }
    }
    pub fn origin(&self) -> WorldCellInputOrigin {
        self.view().origin
    }
    pub fn occurrence(&self) -> &str {
        &self.occurrence
    }
    pub fn symbol(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        self.view().symbol
    }
    pub fn session_var(&self) -> tidepool_repr::SessionVarId {
        tidepool_repr::SessionVarId::from_extract(self.view().session_var)
    }
    pub fn defining_scope(&self) -> u64 {
        self.view().defining_scope
    }
    pub fn generation(&self) -> u64 {
        self.view().generation
    }
    pub fn seal(&self) -> &[u8] {
        self.view().seal
    }
    pub fn checked_row(&self) -> Option<&Arc<CheckedValueArtifact>> {
        match &self.source {
            WorldCellInputSource::BaseWorld { binding, .. } => Some(&binding.row),
            WorldCellInputSource::CellOperand { operand, .. } => Some(operand.checked_row()),
            WorldCellInputSource::PriorStage(_) => None,
        }
    }
}

/// Parsed stage data remains private until its input owners and captured
/// producer evidence have been authenticated by preparation admission.
#[derive(Clone)]
struct DecodedWorldCellStage {
    index: usize,
    identity: WorldCellStageIdentity,
    ordinals: Vec<usize>,
    outputs: WorldStageOutputs,
    module_pack: WorldStageFileRef,
    compiler_inputs: Vec<WorldInputRef>,
    runtime_inputs: Vec<WorldInputRef>,
    dependency_terminals: Vec<DependencyTerminalReference>,
}
#[cfg(test)]
impl DecodedWorldCellStage {
    fn index(&self) -> usize {
        self.index
    }
    fn identity(&self) -> &WorldCellStageIdentity {
        &self.identity
    }
    fn ordinals(&self) -> &[usize] {
        &self.ordinals
    }
    fn contains_output(&self, path: &Path) -> bool {
        path.starts_with(format!("stage-{}", self.ordinals[0]))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PrivateInstanceInventory {
    pub(crate) owner: crate::declaration_join::ExactModuleIdentity,
    pub(crate) classes: Vec<String>,
    pub(crate) families: Vec<String>,
}

/// A private executable is issued by the checked stage itself. It exports no
/// driver-owned definitions; its prepared target owns every external slot.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PrivateWorldEntry {
    pub(crate) source: [u8; 32],
    pub(crate) target: [u8; 32],
    pub(crate) orphans: Vec<crate::declaration_join::ExactModuleIdentity>,
    pub(crate) families: Vec<crate::declaration_join::ExactModuleIdentity>,
    pub(crate) instances: Vec<PrivateInstanceInventory>,
}

#[derive(Debug)]
pub(crate) enum WorldEntryOwner {
    Original(u32),
    Private(Arc<PrivateWorldEntry>),
}

impl WorldEntryOwner {
    fn decode(
        tag: &str,
        field: &ciborium::value::Value,
        symbol: &tidepool_repr::execution_schema::SymbolIdentity,
        prepared: &[u8; 32],
    ) -> Result<Self, CompileError> {
        use crate::declaration_join::ExactModuleIdentity;
        if tag == "TPCWITEM3" {
            return Ok(Self::Original(
                u32::try_from(answer_u64(field)?).map_err(world_response_decode_error)?,
            ));
        }
        let mismatch = || world_response_error(CompilerResponseRejection::ProvenanceMismatch);
        let fields = answer_array(field, 5)?;
        if tag != "TPCWPRIVATE2" || answer_hash(&fields[1])? != *prepared {
            return Err(mismatch());
        }
        let module_identity = |row: &ciborium::value::Value| {
            crate::host_work::checkpoint()?;
            let parts = answer_array(row, 2)?;
            let unit = answer_text(&parts[0])?;
            let module = answer_text(&parts[1])?;
            if unit.is_empty()
                || module.is_empty()
                || unit.contains('\0')
                || module.contains('\0')
                || (unit == symbol.unit && module == symbol.module)
            {
                return Err(mismatch());
            }
            Ok(ExactModuleIdentity {
                unit: unit.into(),
                module: module.into(),
            })
        };
        let modules = |rows: &ciborium::value::Value| {
            let mut seen = BTreeSet::new();
            let rows = rows.as_array().ok_or_else(mismatch)?;
            // The same edge budget bounds the paired activation preview recipe.
            if rows.len() > 65536 {
                return Err(mismatch());
            }
            rows.iter()
                .map(|row| {
                    let owner = module_identity(row)?;
                    if !seen.insert(owner.clone()) {
                        return Err(mismatch());
                    }
                    Ok(owner)
                })
                .collect::<Result<Vec<_>, _>>()
        };
        let names = |row: &ciborium::value::Value| {
            let mut members = Vec::<String>::new();
            for item in row.as_array().ok_or_else(mismatch)? {
                crate::host_work::checkpoint()?;
                let name = answer_text(item)?;
                if name.is_empty()
                    || name.contains('\0')
                    || members.last().is_some_and(|last| last.as_str() >= name)
                {
                    return Err(mismatch());
                }
                members.push(name.to_owned());
            }
            Ok(members)
        };
        let mut instances = Vec::<PrivateInstanceInventory>::new();
        for row in fields[4].as_array().ok_or_else(mismatch)? {
            let parts = answer_array(row, 3)?;
            let owner = module_identity(&parts[0])?;
            let classes = names(&parts[1])?;
            let families = names(&parts[2])?;
            if owner.unit != symbol.unit
                || (classes.is_empty() && families.is_empty())
                || instances.last().is_some_and(|last| last.owner >= owner)
            {
                return Err(mismatch());
            }
            instances.push(PrivateInstanceInventory {
                owner,
                classes,
                families,
            });
        }
        Ok(Self::Private(Arc::new(PrivateWorldEntry {
            source: answer_hash(&fields[0])?,
            target: *prepared,
            orphans: modules(&fields[2])?,
            families: modules(&fields[3])?,
            instances,
        })))
    }
}

#[derive(Debug)]
pub(crate) struct WorldExecutableItemProof {
    entry: String,
    owner: WorldEntryOwner,
    segment_digest: String,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    binders: Vec<crate::checked_cell::WorldItemBinder>,
    signatures: Vec<crate::checked_cell::ExactCheckedSignature>,
    manifest: BTreeMap<PathBuf, [u8; 32]>,
}
impl WorldExecutableItemProof {
    pub(crate) fn entry(&self) -> &str {
        &self.entry
    }
    pub(crate) fn owner(&self) -> &WorldEntryOwner {
        &self.owner
    }
    pub(crate) fn segment_digest(&self) -> &str {
        &self.segment_digest
    }
    pub(crate) fn symbol(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.symbol
    }
    pub(crate) fn binders(&self) -> &[crate::checked_cell::WorldItemBinder] {
        &self.binders
    }
    pub(crate) fn manifest(&self) -> &BTreeMap<PathBuf, [u8; 32]> {
        &self.manifest
    }
}
#[derive(Debug)]
pub(crate) struct WorldOriginalItemProof {
    owner: crate::declaration_join::ExactModuleIdentity,
    iface_sha256: [u8; 32],
    inventory_json: String,
}
impl WorldOriginalItemProof {
    pub(crate) fn owner(&self) -> &crate::declaration_join::ExactModuleIdentity {
        &self.owner
    }
    pub(crate) fn iface_sha256(&self) -> &[u8; 32] {
        &self.iface_sha256
    }
    pub(crate) fn inventory_json(&self) -> &str {
        &self.inventory_json
    }
}
#[derive(Debug)]
pub(crate) enum WorldItemProofKind {
    Executable(WorldExecutableItemProof),
    PureDiscard {
        private: bool,
        segment_digest: String,
        entry: String,
        warnings: Vec<String>,
    },
    Declaration(WorldOriginalItemProof),
    Prologue(WorldOriginalItemProof),
}
/// One normalized proof shared by the physical output and checked item. Raw
/// transport trees and copied native manifests are not retained alongside it.
#[derive(Debug)]
pub(crate) struct WorldItemProof {
    output: Arc<WorldItemOutputEvidence>,
    stage: Arc<CheckedWorldCellStage>,
}
#[derive(Debug)]
struct WorldItemOutputEvidence {
    index: usize,
    ordinal: u64,
    placement: crate::checked_cell::CheckedPlannedCellSlot,
    stage_index: usize,
    kind: WorldItemProofKind,
}
impl WorldItemOutputEvidence {
    fn private(&self) -> bool {
        match &self.kind {
            WorldItemProofKind::Executable(proof) => {
                matches!(proof.owner, WorldEntryOwner::Private(_))
            }
            WorldItemProofKind::PureDiscard { private, .. } => *private,
            _ => false,
        }
    }
    fn executable(&self) -> Option<&WorldExecutableItemProof> {
        match &self.kind {
            WorldItemProofKind::Executable(proof) => Some(proof),
            _ => None,
        }
    }
}
impl WorldItemProof {
    pub(crate) fn index(&self) -> usize {
        self.output.index
    }
    pub(crate) fn ordinal(&self) -> u64 {
        self.output.ordinal
    }
    pub(crate) fn generation(&self) -> Option<u64> {
        self.output.placement.generation()
    }
    pub(crate) fn stage(&self) -> &Arc<CheckedWorldCellStage> {
        &self.stage
    }
    pub(crate) fn kind(&self) -> &WorldItemProofKind {
        &self.output.kind
    }
    pub(crate) fn executable(&self) -> Option<&WorldExecutableItemProof> {
        self.output.executable()
    }
    pub(crate) fn signatures(&self) -> &[crate::checked_cell::ExactCheckedSignature] {
        self.executable()
            .map_or(&[], |proof| proof.signatures.as_slice())
    }
}

/// Exact source selection supplied by the runtime source-admission owner.
/// The toolchain cannot name runtime scope leases, so the Host supplies these
/// plain facts and retains the leases themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldSourceSelection {
    sha256: [u8; 32],
    revision: String,
}

impl WorldSourceSelection {
    pub fn new(sha256: [u8; 32], revision: impl Into<String>) -> Result<Self, CompileError> {
        let revision = revision.into();
        if sha256 == [0; 32] || revision.is_empty() || revision.len() > 65536 {
            return Err(source_failure("world source selection is incomplete"));
        }
        Ok(Self { sha256, revision })
    }

    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }
}

/// Exact logical world issued with a checked cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldCellLogicalIdentity {
    logical_id: [u8; 32],
    producer_sha256: [u8; 32],
    profile_sha256: [u8; 32],
}

impl WorldCellLogicalIdentity {
    pub fn logical_id(&self) -> &[u8; 32] {
        &self.logical_id
    }

    pub fn producer_sha256(&self) -> &[u8; 32] {
        &self.producer_sha256
    }

    pub fn profile_sha256(&self) -> &[u8; 32] {
        &self.profile_sha256
    }
}

/// One checked World item retained with the certificate that issued it. The
/// ordered generation and native ordinal are the exact rows the compiler
/// preparation observed; they grant no runtime value or execution permission.
#[derive(Clone, Debug)]
pub struct CheckedWorldCellItem {
    proof: Arc<WorldItemProof>,
    checked: crate::checked_cell::CheckedItem,
}
impl CheckedWorldCellItem {
    pub(crate) fn checked_item_observation(&self) -> &crate::checked_cell::CheckedItem {
        &self.checked
    }
    pub(crate) fn selected_runtime_inputs(&self) -> WorldCellRuntimeInputs<'_> {
        WorldCellRuntimeInputs {
            stage: self.proof.stage(),
        }
    }
    pub fn ordinal(&self) -> usize {
        self.proof.index()
    }
    pub fn generation(&self) -> Option<u64> {
        self.proof.generation()
    }
    pub(crate) fn proof(&self) -> &WorldItemProof {
        &self.proof
    }
    pub(crate) fn kind(&self) -> &WorldItemProofKind {
        self.proof.kind()
    }
    pub(crate) fn executable(&self) -> Option<&WorldExecutableItemProof> {
        self.proof.executable()
    }
    pub(crate) fn binders(&self) -> &[crate::checked_cell::WorldItemBinder] {
        self.executable().map_or(&[], |proof| proof.binders())
    }
    pub(crate) fn signatures(&self) -> &[crate::checked_cell::ExactCheckedSignature] {
        self.checked.signatures()
    }
}

/// Diagnostics from the same physical World preparation response. These
/// observations grant no execution or native-product authority.
#[derive(Debug)]
pub struct WorldCellCompilerObservation {
    stderr: Arc<[u8]>,
    diagnostics: Vec<crate::diag::ExtractDiag>,
}
impl WorldCellCompilerObservation {
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }
    pub fn diagnostics(&self) -> &[crate::diag::ExtractDiag] {
        &self.diagnostics
    }
}

/// A bounded explanatory projection retained in the native failure receipt.
/// It grants no compiler-input, checked-product or execution authority.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldCellPreparationObservation {
    pub stderr: String,
    pub diagnostics: Vec<crate::diag::ExtractDiag>,
    pub truncated: bool,
}
impl WorldCellPreparationObservation {
    fn capture(response: WorldCellCompilerObservation) -> Self {
        // Reporting allowances, independent of source admission: at most 4 KiB
        // of UTF-8 text and sixteen diagnostic records. Empty records therefore
        // cannot create an unbounded serialized list. The worker transport
        // separately bounds the full input before this projection.
        let mut remaining = 4096;
        let mut truncated = false;
        let mut capture = |text: &str| {
            let prefix = crate::diag::truncate_head(text, remaining);
            remaining -= prefix.len();
            truncated |= prefix.len() != text.len();
            prefix.to_owned()
        };
        let total = response.diagnostics.len();
        let mut diagnostics = Vec::new();
        // Structured compiler explanations are primary. A large stderr stream
        // cannot consume their allowance before the message and span arrive.
        for mut diagnostic in response.diagnostics.into_iter().take(16) {
            diagnostic.message = capture(&diagnostic.message);
            if let Some(span) = &mut diagnostic.span {
                span.file = capture(&span.file);
                if span.file.is_empty() {
                    diagnostic.span = None;
                }
            }
            if !diagnostic.message.is_empty() || diagnostic.span.is_some() {
                diagnostics.push(diagnostic);
            }
        }
        let stderr = capture(String::from_utf8_lossy(&response.stderr).trim());
        truncated |= diagnostics.len() != total;
        Self {
            stderr,
            diagnostics,
            truncated,
        }
    }
}

/// A genuine refusal issued from one authenticated physical preparation reply.
#[derive(Debug)]
pub struct WorldCellPreparationRefusal {
    reason: WorldQueryRejection,
    request_correlation: String,
    observation: WorldCellPreparationObservation,
}
impl WorldCellPreparationRefusal {
    pub fn reason(&self) -> WorldQueryRejection {
        self.reason
    }
    pub fn request_correlation(&self) -> &str {
        &self.request_correlation
    }
    pub fn observation(&self) -> &WorldCellPreparationObservation {
        &self.observation
    }
}
impl std::fmt::Display for WorldCellPreparationRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{:?} (compiler request {})",
            self.reason, self.request_correlation
        )?;
        if !self.observation.stderr.is_empty() {
            write!(
                formatter,
                "\ncompiler worker stderr:\n{}",
                self.observation.stderr
            )?;
        }
        for diagnostic in &self.observation.diagnostics {
            write!(formatter, "\n{}", diagnostic.message)?;
        }
        if self.observation.truncated {
            write!(formatter, "\n[diagnostic truncated]")?;
        }
        Ok(())
    }
}

/// All module rows emitted by one authenticated stage's physical native packet.
/// This is distinct from its selected targets, demand and retained custody.
pub struct WorldStageNativeEmission {
    first_ordinal: usize,
    owners: Vec<crate::declaration_join::ExactModuleIdentity>,
}
impl WorldStageNativeEmission {
    pub fn first_ordinal(&self) -> usize {
        self.first_ordinal
    }
    pub fn owners(&self) -> &[crate::declaration_join::ExactModuleIdentity] {
        &self.owners
    }
}

/// The SAME-certified checked World CellProgram. It can only be issued from
/// one physical `WorldCellOutputAdmission`; a raw completion or a decoded
/// receipt is not authority. It binds the reservation, logical world, labeled
/// original/target selections, producer and issuing transaction origin,
/// per-item generations and the exact output certificate.
// boundary: see CELL-PREPARATION-BOUNDARY.md
pub struct CheckedWorldCellProgram {
    pub(crate) pending_support_facts: crate::certified_products::SupportFacts,
    output: WorldCellOutputAdmission,
    original: WorldSourceSelection,
    target: WorldSourceSelection,
    logical: WorldCellLogicalIdentity,
    items: Vec<CheckedWorldCellItem>,
    checked_source: Arc<str>,
    certificate_sha256: [u8; 32],
    producer_identity: [u8; 32],
}

impl CheckedWorldCellProgram {
    pub(crate) fn checked_source(&self) -> &Arc<str> {
        &self.checked_source
    }

    pub(crate) fn observations(&self) -> &Arc<[u8]> {
        &self.output.observations
    }

    #[cfg(test)]
    pub(crate) fn assert_rejects_reclassified_observation(&self) {
        use ciborium::value::Value;
        let admit = |bytes: &[u8]| {
            crate::checked_cell::admit_world_checked_items(
                bytes,
                self.reservation(),
                &self.output.segments,
                &self.output.item_proofs,
                &self.output.validation.inventory,
            )
        };
        assert!(admit(self.observations()).is_ok());
        for (index, forged) in [(0, "effectful"), (1, "pure")] {
            let mut value: Value = ciborium::de::from_reader(self.observations().as_ref()).unwrap();
            let mut lift = &mut value;
            for field in [2, 4, index, 1] {
                let Value::Array(fields) = lift else {
                    panic!("cell observation row")
                };
                lift = &mut fields[field];
            }
            assert_ne!(*lift, Value::Text(forged.into()));
            *lift = Value::Text(forged.into());
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(&value, &mut bytes).unwrap();
            assert!(
                admit(&bytes).is_err(),
                "the item proof must independently confirm the checked expression lift"
            );
        }
    }

    #[cfg(test)]
    pub(crate) fn assert_package_offer_bounds(
        &self,
        cold: &Self,
        issued: &[Arc<crate::certified_products::CertifiedPackageCodeProduct>],
    ) {
        let product = &issued[0];
        let digest = product.envelope_sha256();
        let namespace = Path::new("stage-0");
        let relation = self
            .held_package_relation(namespace)
            .expect("whole package transfer")
            .values()
            .next()
            .unwrap();
        assert!(relation.pins_products(issued));
        let individual = &cold.output.package_sets[namespace];
        assert!(matches!(individual, WorldPackageSet::Individual(_)));
        assert_eq!(
            individual.seal(),
            self.output.package_sets[namespace].seal()
        );
        let path = namespace.join(format!("package-products/{}.cbor", world_hex(digest)));
        assert!(cold.captured_files().contains_key(&path));
        assert!(!self.captured_files().contains_key(&path));
        let next = WorldFileOffer::from_stage(namespace, self.captured_files(), issued, usize::MAX);
        let file = &next.0[digest];
        assert!(file.offered_package.is_some());
        let (key, group) = next
            .0
            .iter()
            .find(|(_, file)| file.package_relation.get().is_some())
            .unwrap();
        assert!(Arc::ptr_eq(group.package_relation.get().unwrap(), relation));
        let partial = WorldFileOffer::from_stage(namespace, self.captured_files(), &[], usize::MAX);
        assert!(!partial.0.contains_key(key));
        let relation_path = namespace.join(format!("{}.packages.cbor", world_hex(key)));
        let both = BTreeMap::from([(relation_path.clone(), *key), (path.clone(), *digest)]);
        let omitted = BTreeMap::from([(relation_path.as_path(), group.bytes.len() as u64)]);
        assert!(WorldPackageSet::capture(
            &both,
            &omitted,
            self.captured_files(),
            &tidepool_repr::execution_schema::InventoryOperation::new(Default::default())
        )
        .is_err());
        let captured = BTreeMap::from([(path, file.clone())]);
        let products = std::slice::from_ref(product);
        let cost = file.offer_cost() + product.parsed_body().retention_cost();
        for (current, allowance, expect_parse) in [
            (products, cost, true),
            (products, cost - 1, false),
            (&[][..], cost, false),
        ] {
            let next = WorldFileOffer::from_stage(namespace, &captured, current, allowance);
            let retained = &next.0[digest];
            assert!(Arc::ptr_eq(retained.bytes(), product.bytes()));
            assert_eq!(retained.offered_package.is_some(), expect_parse);
        }
    }

    /// Replay data-only refusal controls after the actual compiler transaction
    /// has closed; this never returns an admitted owner to its caller.
    #[cfg(test)]
    pub(crate) fn assert_captured_stage_output_refusals(&self) {
        answer_tests::assert_captured_stage_output_refusals(self);
    }

    #[cfg(test)]
    pub(crate) fn assert_actual_base_world_row_refusals(&self) {
        answer_tests::assert_actual_base_world_row_refusals(self);
    }

    pub(crate) fn support_receipts(&self) -> &crate::certified_products::SupportReceipts {
        &self
            .reservation()
            .plan()
            .world()
            .restoration
            .inputs
            .support_receipts
    }

    pub(crate) fn support_facts(&self) -> &crate::certified_products::SupportFacts {
        &self
            .reservation()
            .plan()
            .world()
            .restoration
            .inputs
            .support_facts
    }

    pub(crate) fn publish_module_product_bodies(
        &self,
        packages: &[Arc<crate::certified_products::CertifiedPackageCodeProduct>],
    ) -> Result<(), CompileError> {
        if let Some(stage) = self.output.stages.last() {
            self.reservation()
                .plan()
                .world()
                .restoration
                .inputs
                .module_bodies
                .publish_with_files(stage.module_products(), |remaining| {
                    let namespace = stage
                        .outputs()
                        .source_receipt()
                        .relative()
                        .parent()
                        .expect("checked stage namespace");
                    WorldFileOffer::from_stage(
                        namespace,
                        &self.output.captured_files,
                        packages,
                        remaining,
                    )
                })
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        }
        self.support_facts().publish(&self.pending_support_facts);
        Ok(())
    }

    pub fn compiler_observation(&self) -> &WorldCellCompilerObservation {
        &self.output.compiler_observation
    }

    /// Report every row in each authenticated manifest, including rows outside executable demand.
    pub fn emitted_native_modules(&self) -> Result<Vec<WorldStageNativeEmission>, CompileError> {
        self.output
            .validation
            .inventory
            .reserve::<WorldStageNativeEmission>(self.output.stages.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut emissions = Vec::with_capacity(self.output.stages.len());
        for stage in &self.output.stages {
            let modules = stage.module_products().products();
            self.output
                .validation
                .inventory
                .reserve::<crate::declaration_join::ExactModuleIdentity>(modules.len())
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            for module in modules {
                self.output
                    .validation
                    .inventory
                    .charge(module.unit.len() + module.module.len())
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            }
            emissions.push(WorldStageNativeEmission {
                first_ordinal: stage.ordinals()[0],
                owners: modules
                    .iter()
                    .map(|module| crate::declaration_join::ExactModuleIdentity {
                        unit: module.unit.clone(),
                        module: module.module.clone(),
                    })
                    .collect(),
            });
        }
        Ok(emissions)
    }

    pub fn reservation(&self) -> &Arc<crate::cell_plan::CompilerWorldCellReservation> {
        &self.output.reservation
    }

    pub fn origin(&self) -> &tidepool_extract_cmd::CompilerTransactionOrigin {
        &self.output.origin
    }

    pub fn original_source(&self) -> &WorldSourceSelection {
        &self.original
    }

    pub fn target_source(&self) -> &WorldSourceSelection {
        &self.target
    }

    pub fn logical(&self) -> &WorldCellLogicalIdentity {
        &self.logical
    }

    pub fn producer_sha256(&self) -> &[u8; 32] {
        self.logical.producer_sha256()
    }

    /// Raw endpoint producer identity bytes retained by the same admission
    /// that bound the plan. Their canonical digest is `producer_sha256`.
    // boundary: see CELL-PREPARATION-BOUNDARY.md
    pub(crate) fn producer_identity_bytes(&self) -> &[u8; 32] {
        &self.producer_identity
    }

    pub fn plan_digest(&self) -> [u8; 32] {
        self.output.plan_receipt_sha256
    }

    pub fn certificate_sha256(&self) -> &[u8; 32] {
        &self.certificate_sha256
    }

    pub fn items(&self) -> &[CheckedWorldCellItem] {
        &self.items
    }

    pub fn item(&self, ordinal: usize) -> Option<&CheckedWorldCellItem> {
        self.items.get(ordinal)
    }

    pub(crate) fn primary_context(&self) -> &Arc<ExactDeclarationContext> {
        self.output.primary_context()
    }
    pub(crate) fn primary_inputs(&self) -> &crate::declaration_context::WorldPrimaryInputs {
        &self.output.native_demands.primary
    }
    pub(crate) fn native_demand_completion(
        &self,
    ) -> &Arc<native_demand::WorldNativeDemandCompletion> {
        &self.output.native_demands
    }
    pub(crate) fn segments(&self) -> &[Arc<crate::checked_cell::CheckedTypedSegmentPlan>] {
        &self.output.segments
    }

    pub(crate) fn stages(&self) -> &[Arc<CheckedWorldCellStage>] {
        &self.output.stages
    }

    pub(crate) fn validation(&self) -> &crate::recovery_artifacts::PackageInterfaceValidation {
        &self.output.validation
    }

    pub(crate) fn directory(&self) -> &Arc<tempfile::TempDir> {
        &self.output.directory
    }

    pub(crate) fn held_package_relation(&self, namespace: &Path) -> Option<&HeldPackageTables> {
        match self.output.package_sets.get(namespace)? {
            WorldPackageSet::Held(tables, _) => Some(tables),
            WorldPackageSet::Individual(_) => None,
        }
    }

    pub(crate) fn common_files(&self) -> &BTreeMap<PathBuf, [u8; 32]> {
        &self.output.common_files
    }

    pub(crate) fn captured_files(&self) -> &BTreeMap<PathBuf, WorldOutputFile> {
        &self.output.captured_files
    }

    pub(crate) fn demanded_rows(&self) -> &[Arc<CheckedValueArtifact>] {
        &self.output.demanded_rows
    }

    pub(crate) fn item_proofs(&self) -> &[Arc<WorldItemProof>] {
        &self.output.item_proofs
    }

    pub(crate) fn source_domain(&self) -> &CapturedCompilerSources {
        &self.reservation().plan().world().restoration.inputs.sources
    }

    fn admit(
        mut output: WorldCellOutputAdmission,
        original: WorldSourceSelection,
        target: WorldSourceSelection,
        origin: &tidepool_extract_cmd::CompilerTransactionOrigin,
        producer_identity: [u8; 32],
    ) -> Result<Self, CompileError> {
        // These labeled descriptions may agree. Runtime admission retains and
        // checks the actual original transaction and receiving placement.
        if output.origin != *origin {
            return Err(source_failure(
                "world cell preparation belongs to another compiler transaction",
            ));
        }
        let reservation = &output.reservation;
        if *reservation.admission_digest() == [0; 32] {
            return Err(source_failure(
                "world cell reservation has no issued admission",
            ));
        }
        let plan = reservation.plan();
        let logical_id = *plan.world().logical_id();
        if logical_id == [0; 32] {
            return Err(source_failure("world cell plan has no logical world"));
        }
        let producer_sha256 = *plan.producer_sha256();
        if producer_sha256 == [0; 32] {
            return Err(source_failure("world cell plan has no producer"));
        }
        if CanonicalProducerIdentity::from_producer_bytes(&producer_identity).sha256()
            != producer_sha256
        {
            return Err(source_failure(
                "world cell plan belongs to another compiler producer",
            ));
        }
        if output.item_proofs.len() != reservation.slots().len() {
            return Err(source_failure(
                "world cell preparation does not cover every reserved slot",
            ));
        }
        let (checked_source, checked_items) = crate::checked_cell::admit_world_checked_items(
            &output.observations,
            reservation,
            &output.segments,
            &output.item_proofs,
            &output.validation.inventory,
        )?;
        // Each stage consumes one consecutive UTF-8 range of the checked
        // whole-cell observation. Private stages have no filesystem authority.
        let mut offset = 0;
        let mismatch = || world_response_error(CompilerResponseRejection::ProvenanceMismatch);
        for stage in &output.stages {
            crate::host_work::checkpoint()?;
            let source = stage.outputs.generated();
            if stage.outputs.generated_range.start != offset {
                return Err(mismatch());
            }
            let body = stage
                .outputs
                .checked_source(&checked_source)
                .ok_or_else(mismatch)?;
            offset = stage.outputs.generated_range.end;
            let digest = *output.common_files.get(source).ok_or_else(mismatch)?;
            match output.captured_files.get(source) {
                Some(file)
                    if file.sha256() == &digest && file.bytes().as_ref() == body.as_bytes() => {}
                None if stage.private() => {
                    let operation = &output.validation.inventory;
                    operation
                        .reserve::<(PathBuf, WorldOutputFile)>(1)
                        .and_then(|()| {
                            operation.charge(
                                source.as_os_str().len()
                                    + output.directory.path().as_os_str().len()
                                    + 1,
                            )
                        })
                        .and_then(|()| operation.charge(body.len()))
                        .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
                    let file = WorldOutputFile::from_private_source(body, digest)?;
                    output
                        .validation
                        .record_captured_bytes(&output.directory.path().join(source), file.bytes())
                        .map_err(|error| source_failure(error.to_string()))?;
                    output.captured_files.insert(source.to_owned(), file);
                }
                _ => return Err(mismatch()),
            }
        }
        if offset != checked_source.len() {
            return Err(mismatch());
        }
        let mut items = Vec::with_capacity(output.item_proofs.len());
        for (ordinal, ((proof, slot), checked)) in output
            .item_proofs
            .iter()
            .zip(reservation.slots())
            .zip(checked_items)
            .enumerate()
        {
            if proof.index() != ordinal
                || proof.ordinal() != ordinal as u64
                || proof.generation() != slot.generation()
            {
                return Err(source_failure(
                    "world cell item proof differs from its reservation",
                ));
            }
            items.push(CheckedWorldCellItem {
                proof: Arc::clone(proof),
                checked,
            });
        }
        let logical = WorldCellLogicalIdentity {
            logical_id,
            producer_sha256,
            profile_sha256: plan.world().restoration.profile,
        };
        let certificate_sha256 = world_cell_output_certificate(
            reservation,
            &original,
            &target,
            &logical,
            &items,
            &output,
        )?;
        Ok(Self {
            output,
            original,
            target,
            logical,
            items,
            checked_source,
            certificate_sha256,
            pending_support_facts: Default::default(),
            producer_identity,
        })
    }
}

fn world_cell_output_certificate(
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
    original: &WorldSourceSelection,
    target: &WorldSourceSelection,
    logical: &WorldCellLogicalIdentity,
    items: &[CheckedWorldCellItem],
    output: &WorldCellOutputAdmission,
) -> Result<[u8; 32], CompileError> {
    let mut digest = blake3::Hasher::new();
    let mut frame = |bytes: &[u8]| {
        digest.update(&(bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    };
    frame(b"TidepoolCheckedWorldCellProgram10");
    frame(reservation.admission_digest());
    frame(&output.plan_receipt_sha256);
    frame(logical.logical_id());
    frame(logical.producer_sha256());
    frame(logical.profile_sha256());
    for selection in [original, target] {
        frame(selection.sha256());
        frame(selection.revision().as_bytes());
    }
    for item in items {
        frame(&(item.ordinal() as u64).to_le_bytes());
        if let Some(generation) = item.generation() {
            frame(&generation.to_le_bytes());
        } else {
            frame(&[]);
        }
        let Some(item) = item.executable() else {
            frame(&item.proof.stage.identity.identity_bytes());
            if let WorldItemProofKind::PureDiscard {
                private,
                segment_digest,
                entry,
                warnings,
            } = item.kind()
            {
                frame(if *private {
                    b"TPCWDISCARD2"
                } else {
                    b"TPCWDISCARD1"
                });
                frame(segment_digest.as_bytes());
                frame(entry.as_bytes());
                frame(&(warnings.len() as u64).to_le_bytes());
                for warning in warnings {
                    frame(warning.as_bytes());
                }
                continue;
            }
            let (WorldItemProofKind::Declaration(original)
            | WorldItemProofKind::Prologue(original)) = item.kind()
            else {
                unreachable!()
            };
            frame(original.owner.unit.as_bytes());
            frame(original.owner.module.as_bytes());
            frame(&original.iface_sha256);
            frame(original.inventory_json.as_bytes());
            continue;
        };
        frame(item.entry.as_bytes());
        match &item.owner {
            WorldEntryOwner::Original(ordinal) => frame(&ordinal.to_le_bytes()),
            WorldEntryOwner::Private(proof) => {
                frame(b"TPCWPRIVATE2");
                frame(&proof.source);
                frame(&proof.target);
                for owners in [&proof.orphans, &proof.families] {
                    frame(&(owners.len() as u64).to_le_bytes());
                    for owner in owners {
                        frame(owner.unit.as_bytes());
                        frame(owner.module.as_bytes());
                    }
                }
                frame(&(proof.instances.len() as u64).to_le_bytes());
                for inventory in &proof.instances {
                    frame(inventory.owner.unit.as_bytes());
                    frame(inventory.owner.module.as_bytes());
                    for names in [&inventory.classes, &inventory.families] {
                        frame(&(names.len() as u64).to_le_bytes());
                        for name in names {
                            frame(name.as_bytes());
                        }
                    }
                }
            }
        }
        frame(item.segment_digest.as_bytes());
        for part in [
            item.symbol.unit.as_str(),
            item.symbol.module.as_str(),
            item.symbol.namespace.as_str(),
            item.symbol.occurrence.as_str(),
        ] {
            frame(part.as_bytes());
        }
        frame(
            item.symbol
                .record_parent
                .as_deref()
                .unwrap_or("")
                .as_bytes(),
        );
        for (path, digest) in &item.manifest {
            frame(path.as_os_str().as_encoded_bytes());
            frame(digest);
        }
        for binder in &item.binders {
            frame(binder.name().as_bytes());
            frame(&binder.varid().to_le_bytes());
            frame(binder.module().as_bytes());
            frame(binder.type_display().as_bytes());
            frame(&[match binder.tier() {
                crate::checked_cell::WorldItemBinderTier::ForceData => 0,
                crate::checked_cell::WorldItemBinderTier::RetainOpaque => 1,
            }]);
        }
        for signature in &item.signatures {
            frame(signature.key().as_bytes());
            frame(signature.presentation().as_bytes());
            for name in signature.names() {
                frame(name.unit().as_bytes());
                frame(name.module().as_bytes());
                frame(name.namespace().as_bytes());
                frame(name.occurrence().as_bytes());
            }
        }
    }
    // The certificate frames a sorted set of runtime IDs in addition to
    // per-stage references. Only the references retain the issuing evidence.
    let count = output
        .stages
        .iter()
        .map(|stage| stage.runtime_inputs.len())
        .sum();
    output
        .validation
        .inventory
        .reserve::<u64>(count)
        .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
    let mut bindings = Vec::with_capacity(count);
    frame(&(output.stages.len() as u64).to_le_bytes());
    for stage in &output.stages {
        frame_world_stage_inputs(
            &stage.identity,
            &stage.ordinals,
            stage.compiler_inputs.iter().map(WorldCellInput::view),
            stage
                .runtime_inputs
                .iter()
                .map(WorldCellInput::view)
                .inspect(|input| bindings.push(input.session_var)),
            &mut frame,
        );
        frame(&(stage.dependencies.rows.len() as u64).to_le_bytes());
        for row in &stage.dependencies.rows {
            let terminal = &row.reference;
            frame_dependency_terminal(terminal, &mut frame);
        }
    }
    bindings.sort_unstable();
    bindings.dedup();
    for id in &bindings {
        frame(&id.to_le_bytes());
    }
    for row in &output.demanded_rows {
        let (producer, interface) = row.world_issuer();
        frame(&producer);
        frame(&interface);
    }
    for (namespace, set) in &output.package_sets {
        if let Some(seal) = set.seal() {
            frame(namespace.as_os_str().as_encoded_bytes());
            frame(&seal);
        }
    }
    for (path, digest) in &output.common_files {
        if package_product_namespace(path).is_some() {
            continue;
        }
        frame(path.as_os_str().as_encoded_bytes());
        frame(digest);
    }
    for (path, file) in &output.captured_files {
        if package_product_namespace(path).is_some_and(|ns| output.package_sets.contains_key(ns)) {
            continue;
        }
        frame(path.as_os_str().as_encoded_bytes());
        frame(file.sha256());
    }
    let certificate_sha256 = *digest.finalize().as_bytes();
    if certificate_sha256 == [0; 32] {
        return Err(source_failure("world cell output certificate is empty"));
    }
    tracing::debug!(target: "exomonad_harness::timing",
        logical_world = ?logical.logical_id(),
        compile_request = %output.request_correlation,
        output_certificate = ?certificate_sha256,
        visible_bindings = reservation.plan().world().restoration.inputs.bindings.entries.len(),
        demanded_runtime_roots = bindings.len(),
        demanded_binding_ids = ?bindings,
        retained_type_rows = output.demanded_rows.len(),
        "checked World cell output admitted");
    Ok(certificate_sha256)
}

fn frame_dependency_terminal(
    terminal: &DependencyTerminalReference,
    frame: &mut impl FnMut(&[u8]),
) {
    let symbol = |symbol: &tidepool_repr::execution_schema::SymbolIdentity,
                  frame: &mut dyn FnMut(&[u8])| {
        for part in [
            &symbol.unit,
            &symbol.module,
            &symbol.namespace,
            &symbol.occurrence,
        ] {
            frame(part.as_bytes());
        }
        match &symbol.record_parent {
            None => frame(&[0]),
            Some(parent) => {
                frame(&[1]);
                frame(parent.as_bytes());
            }
        }
    };
    let binding = |binding: crate::artifact_inventory::ArtifactBinding,
                   frame: &mut dyn FnMut(&[u8])| {
        frame(&binding.artifact.0);
        frame(&binding.selection.0);
    };
    frame(&[match terminal.origin {
        DependencyTerminalOrigin::SourceDefinition => 0,
        DependencyTerminalOrigin::NativeOriginal => 1,
    }]);
    let crate::certified_products::ReceiptImportOwner::OriginalBinding {
        unit,
        module,
        interface,
        original,
        binder,
    } = &terminal.original_use
    else {
        unreachable!("a decoded terminal names an Original binding")
    };
    frame(unit.as_bytes());
    frame(module.as_bytes());
    binding(*interface, frame);
    binding(*original, frame);
    symbol(binder, frame);
    frame(&terminal.demander.binding.artifact().0);
    frame(&terminal.demander.binding.selection().0);
    frame(&terminal.demander.original_ordinal.to_le_bytes());
    frame(&terminal.global_index.to_le_bytes());
    binding(terminal.binding, frame);
    symbol(&terminal.identity, frame);
    frame(&terminal.generation.to_le_bytes());
}

fn frame_world_stage_inputs<'a>(
    identity: &WorldCellStageIdentity,
    ordinals: &[usize],
    compiler: impl ExactSizeIterator<Item = WorldInputRefView<'a>>,
    runtime: impl ExactSizeIterator<Item = WorldInputRefView<'a>>,
    frame: &mut impl FnMut(&[u8]),
) {
    frame(b"compiler-inputs");
    frame_world_stage_selection(identity, ordinals, compiler, frame);
    frame(b"runtime-inputs");
    frame_world_stage_selection(identity, ordinals, runtime, frame);
}

fn frame_world_stage_selection<'a>(
    identity: &WorldCellStageIdentity,
    ordinals: &[usize],
    selected: impl ExactSizeIterator<Item = WorldInputRefView<'a>>,
    frame: &mut impl FnMut(&[u8]),
) {
    frame(&identity.identity_bytes());
    frame(&(ordinals.len() as u64).to_le_bytes());
    for ordinal in ordinals {
        frame(&(*ordinal as u64).to_le_bytes());
    }
    frame(&(selected.len() as u64).to_le_bytes());
    for input in selected {
        match input.origin {
            WorldCellInputOrigin::BaseWorld => frame(&[0]),
            WorldCellInputOrigin::PriorStage { producer, consumer } => {
                frame(&[1]);
                frame(&(producer as u64).to_le_bytes());
                frame(&(consumer as u64).to_le_bytes());
            }
            WorldCellInputOrigin::CellOperand => frame(&[2]),
        }
        frame(input.occurrence.as_bytes());
        for part in [
            &input.symbol.unit,
            &input.symbol.module,
            &input.symbol.namespace,
            &input.symbol.occurrence,
        ] {
            frame(part.as_bytes());
        }
        match &input.symbol.record_parent {
            None => frame(&[0]),
            Some(parent) => {
                frame(&[1]);
                frame(parent.as_bytes());
            }
        }
        frame(&input.session_var.to_le_bytes());
        frame(&input.defining_scope.to_le_bytes());
        frame(&input.generation.to_le_bytes());
        frame(&input.seal);
    }
}

/// Prepare and issue the SAME-certified checked World CellProgram. Preparation
/// refusal retains its typed reason and compiler observation; a decoded completion or a
/// caller-built reservation cannot enter this owner.
// boundary: see CELL-PREPARATION-BOUNDARY.md
pub fn admit_world_cell_program(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    reservation: Arc<crate::cell_plan::CompilerWorldCellReservation>,
    original: WorldSourceSelection,
    target: WorldSourceSelection,
    origin: &tidepool_extract_cmd::CompilerTransactionOrigin,
) -> Result<Result<Arc<CheckedWorldCellProgram>, WorldCellPreparationRefusal>, CompileError> {
    let producer_identity = *endpoint.identity().producer_bytes();
    match prepare_world_cell_outputs(endpoint, reservation)? {
        Ok(output) => {
            CheckedWorldCellProgram::admit(output, original, target, origin, producer_identity)
                .map(|program| Ok(Arc::new(program)))
        }
        Err(rejection) => Ok(Err(rejection)),
    }
}

/// Request construction retains the exact source owners before transport.
struct WorldNativeRequest {
    directory: Arc<tempfile::TempDir>,
    output: PathBuf,
    command: tidepool_extract_cmd::ExtractCmd,
    bound: tidepool_extract_cmd::CompilerEndpoint,
    row_offer: tidepool_repr::execution_schema::ModuleProductOffer,
    file_offer: WorldFileOffer,
}

fn world_native_request(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    reservation: &Arc<crate::cell_plan::CompilerWorldCellReservation>,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<WorldNativeRequest, CompileError> {
    let plan = reservation.plan();
    if *plan.producer_sha256()
        != CanonicalProducerIdentity::from_compiler(endpoint.identity()).sha256()
    {
        return Err(source_failure(
            "world cell plan belongs to another compiler producer",
        ));
    }
    let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
    let output = directory.path().join("cell-prepared.cbor");
    let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
    resources.add_directory(directory.clone());
    let operand_request = plan
        .operand()
        .map(|operand| operand.materialize_request(&mut resources))
        .transpose()?;
    let world_id = world_hex(plan.world().logical_id());
    let cwd = std::env::current_dir().map_err(|error| source_failure(error.to_string()))?;
    let max_rows = tidepool_extract_cmd::WorldCellPrepareRequest::row_offer_capacity(
        &world_id,
        None,
        plan.recipe(),
        operand_request.as_ref(),
        plan.receipt(),
        reservation
            .items()
            .iter()
            .enumerate()
            .map(|(ordinal, item)| (ordinal as u64, item.request_slot())),
        directory.path(),
        &output,
        &cwd,
    )
    .map_err(|error| source_failure(error.to_string()))?;
    if !tidepool_extract_cmd::retain_compiler_input_directory(Arc::clone(&directory)) {
        return Err(source_failure(
            "world cell preparation requires its compiler scope",
        ));
    }
    let requirements = crate::prepared_artifact::production_requirements()
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let (row_offer, mut file_offer) = plan
        .world()
        .restoration
        .inputs
        .module_bodies
        .offer_with_files(&requirements, operation.limits(), max_rows)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    if file_offer.0.len() > max_rows - row_offer.offered_fragments().len() {
        file_offer = WorldFileOffer::default();
    }
    let request = tidepool_extract_cmd::WorldCellPrepareRequest {
        world: world_id,
        realization: ensure_world(plan.world(), endpoint.identity())?,
        recipe: plan.recipe_owned(),
        operand: operand_request,
        plan: plan.receipt_owned(),
        admission: *reservation.admission_digest(),
        defining_scope: reservation.defining_scope(),
        slots: world_cell_slots(reservation),
        directory: directory.path().to_path_buf(),
        output: output.clone(),
        row_offer: row_offer.offered_fragments().collect(),
        file_offer: file_offer
            .0
            .iter()
            .map(|(digest, file)| (*digest, file.bytes.len() as u64))
            .collect(),
    };
    let (mut command, bound) = world_command(endpoint.identity(), None)?;
    command
        .world_cell_prepare(request)
        .map_err(|error| source_failure(error.to_string()))?;
    resources
        .retain_in_transaction()
        .map_err(|_| source_failure("native preparation lost its compiler input scope"))?;
    Ok(WorldNativeRequest {
        directory,
        output,
        command,
        bound,
        row_offer,
        file_offer,
    })
}

/// Obtain the actual held-world completion. This is kept private to the
/// artifact front door: parsing a completion cannot issue checked execution.
fn prepare_world_cell_outputs(
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    reservation: Arc<crate::cell_plan::CompilerWorldCellReservation>,
) -> Result<Result<WorldCellOutputAdmission, WorldCellPreparationRefusal>, CompileError> {
    scoped_world_action(|| {
        let origin = tidepool_extract_cmd::CompilerTransactionOrigin::current()
            .ok_or_else(|| source_failure("world cell preparation requires its compiler scope"))?;
        let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
        let WorldNativeRequest {
            directory,
            output,
            command,
            bound,
            row_offer,
            file_offer,
        } = world_native_request(endpoint, &reservation, &validation.inventory)?;
        let capture = WorldOutputDirectory::open(directory)?;
        let diagnostics =
            crate::artifacts::CompilerDiagnosticCapture::start(capture.owner.path(), &command)
                .with_world_inputs(
                    &file_offer,
                    &reservation.plan().world().restoration.inputs.sources,
                );
        let resolver =
            native_demand::WorldNativeDemandResolver::new(&reservation, &mut validation)?;
        let completed = bound
            .execute_with_native_demand(&command, resolver)
            .inspect_err(|error| {
                if let CompileError::NativeDemandRefused {
                    execution: crate::NativeDemandExecution::Received(run),
                    ..
                } = error
                {
                    diagnostics.completed(
                        capture.owner.path(),
                        &command,
                        run.success(),
                        &run.output.stderr,
                    );
                }
            })?;
        let (run, native_demands) = completed.into_parts();

        diagnostics.completed(
            capture.owner.path(),
            &command,
            run.success(),
            &run.output.stderr,
        );
        let report = crate::diag::decode_extract_result(
            run.success(),
            &run.output.stdout,
            &run.output.stderr,
        )?;
        let relative = output
            .strip_prefix(capture.owner.path())
            .map_err(world_response_decode_error)?;
        let bytes = capture.read(relative, 8 << 20, &validation.inventory)?;
        validation
            .inventory
            .charge(run.output.stderr.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        admit_world_preparation_response(
            origin,
            run.request_correlation,
            reservation,
            capture,
            row_offer,
            file_offer,
            &bytes,
            WorldCellCompilerObservation {
                stderr: Arc::from(run.output.stderr),
                diagnostics: report.diagnostics,
            },
            validation,
            native_demands,
        )
    })
}

fn world_cell_slots(
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
) -> Vec<(u64, tidepool_extract_cmd::PlannedCellSlot)> {
    use crate::checked_cell::CheckedPlannedCellSlot as S;
    use tidepool_extract_cmd::PlannedCellSlot as P;
    reservation
        .slots()
        .enumerate()
        .map(|(index, slot)| {
            (
                index as u64,
                match slot {
                    S::Prologue { declaration } => P::Prologue(declaration),
                    S::Declaration { declaration } => P::Declaration(declaration),
                    S::Bind { value } => P::Bind(value),
                    S::Expression => P::Expression,
                },
            )
        })
        .collect()
}

fn world_cell_generation(value: &ciborium::value::Value) -> Result<Option<u64>, CompileError> {
    match value {
        ciborium::value::Value::Null => Ok(None),
        value => answer_u64(value).map(Some),
    }
}

fn world_output_relative(path: &Path) -> Result<&str, CompileError> {
    relative_source_path(path).map_err(world_response_decode_error)
}

fn world_output_manifest<'a>(
    value: &'a ciborium::value::Value,
    inventory: &tidepool_repr::execution_schema::InventoryOperation,
    mut omitted: Option<&mut BTreeMap<&'a Path, u64>>,
) -> Result<BTreeMap<PathBuf, [u8; 32]>, CompileError> {
    let ciborium::value::Value::Array(entries) = value else {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    };
    inventory
        .charge_value_copies(value, 1)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let mut files = BTreeMap::new();
    for entry in entries {
        crate::host_work::checkpoint()?;
        let entry = match entry.as_array() {
            Some(v) if v.len() == 2 || (v.len() == 3 && omitted.is_some()) => v,
            _ => return Err(world_response_error(CompilerResponseRejection::Malformed)),
        };
        let path = Path::new(answer_text(&entry[0])?);
        world_output_relative(path)?;
        if let (Some(len), Some(files)) = (entry.get(2), omitted.as_mut()) {
            inventory
                .reserve::<(&Path, u64, [usize; 4])>(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            files.insert(path, answer_u64(len)?);
        }
        if matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("module-product-pack.cbor" | "module-products.cbor")
        ) {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        if files
            .insert(path.to_owned(), answer_hash(&entry[1])?)
            .is_some()
        {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        }
    }
    Ok(files)
}

fn world_output_symbol(
    value: &ciborium::value::Value,
) -> Result<tidepool_repr::execution_schema::SymbolIdentity, CompileError> {
    let fields = answer_array(value, 5)?;
    // ExecutionEncode's option codec is deliberately distinct from the
    // nullable record-parent field in the persistent binding HAMT.
    let parent = match &fields[4] {
        ciborium::value::Value::Array(v) if v.len() == 1 && answer_u64(&v[0])? == 0 => None,
        ciborium::value::Value::Array(v) if v.len() == 2 && answer_u64(&v[0])? == 1 => {
            Some(answer_text(&v[1])?.to_owned())
        }
        _ => return Err(world_response_error(CompilerResponseRejection::Malformed)),
    };
    Ok(tidepool_repr::execution_schema::SymbolIdentity {
        unit: answer_text(&fields[0])?.to_owned(),
        module: answer_text(&fields[1])?.to_owned(),
        namespace: answer_text(&fields[2])?.to_owned(),
        occurrence: answer_text(&fields[3])?.to_owned(),
        record_parent: parent,
    })
}

/// Validate the native entry observation without confusing it with a captured
/// value's owner. The original-product issuer authenticates the generated
/// scaffold owner and native ordinal; the value-interface issuer independently
/// authenticates captured binders in their reserved Val module.
fn validate_world_native_entry_observation(
    symbol: &tidepool_repr::execution_schema::SymbolIdentity,
    typed_item: &crate::checked_cell::CheckedTypedSegmentItem,
) -> Result<(), CompileError> {
    let bounded = |value: &str| !value.is_empty() && value.len() <= 65536;
    if symbol.namespace != "value"
        || symbol.record_parent.is_some()
        || !bounded(&symbol.unit)
        || !bounded(&symbol.module)
        || !bounded(&symbol.namespace)
        || !bounded(&symbol.occurrence)
        || symbol.occurrence != typed_item.entry()
    {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    Ok(())
}

/// The origin is part of the correlation key. A prior row may be demanded by
/// more than one later stage, and an authored alias may shadow a base binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorldCellInputOrigin {
    BaseWorld,
    PriorStage { producer: usize, consumer: usize },
    CellOperand,
}

impl WorldCellInputOrigin {
    fn decode(value: &ciborium::value::Value) -> Result<Self, CompileError> {
        let ciborium::value::Value::Array(fields) = value else {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        };
        match fields.as_slice() {
            [tag] if answer_u64(tag)? == 0 => Ok(Self::BaseWorld),
            [tag, producer, consumer] if answer_u64(tag)? == 1 => Ok(Self::PriorStage {
                producer: usize::try_from(answer_u64(producer)?)
                    .map_err(world_response_decode_error)?,
                consumer: usize::try_from(answer_u64(consumer)?)
                    .map_err(world_response_decode_error)?,
            }),
            [tag] if answer_u64(tag)? == 2 => Ok(Self::CellOperand),
            _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
        }
    }
}

/// A row seal is parsed as a CID at ingress; its encoded form is retained for
/// exact observation framing. It cannot be confused with an interface digest.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedWorldRowSeal {
    cid: cid::Cid,
    encoded: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedWorldInputSource {
    BaseWorld(ParsedWorldRowSeal),
    PriorStage {
        producer: usize,
        consumer: usize,
        interface: [u8; 32],
    },
    CellOperand(ParsedWorldRowSeal),
}

/// Decoded observations contain no checked row or producer authority.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WorldInputRef {
    source: ParsedWorldInputSource,
    occurrence: String,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    session_var: u64,
    defining_scope: u64,
    generation: u64,
}

/// Borrowed facts used only for ordering, comparison and receipt framing.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct WorldInputRefView<'a> {
    origin: WorldCellInputOrigin,
    occurrence: &'a str,
    symbol: &'a tidepool_repr::execution_schema::SymbolIdentity,
    session_var: u64,
    defining_scope: u64,
    generation: u64,
    seal: &'a [u8],
}

impl PartialOrd for WorldInputRef {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for WorldInputRef {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.view().cmp(&other.view())
    }
}

impl WorldInputRef {
    fn decode(value: &ciborium::value::Value) -> Result<Self, CompileError> {
        let fields = answer_array(value, 7)?;
        let origin = WorldCellInputOrigin::decode(&fields[0])?;
        let bytes = answer_blob(&fields[6])?;
        let source = match origin {
            WorldCellInputOrigin::PriorStage { producer, consumer } => {
                ParsedWorldInputSource::PriorStage {
                    producer,
                    consumer,
                    interface: answer_hash(&fields[6])?,
                }
            }
            WorldCellInputOrigin::BaseWorld | WorldCellInputOrigin::CellOperand => {
                let seal = ParsedWorldRowSeal {
                    cid: cid::Cid::try_from(bytes).map_err(world_response_decode_error)?,
                    encoded: bytes.to_vec(),
                };
                if origin == WorldCellInputOrigin::BaseWorld {
                    ParsedWorldInputSource::BaseWorld(seal)
                } else {
                    ParsedWorldInputSource::CellOperand(seal)
                }
            }
        };
        Ok(Self {
            source,
            occurrence: answer_text(&fields[1])?.to_owned(),
            symbol: world_output_symbol(&fields[2])?,
            session_var: answer_u64(&fields[3])?,
            defining_scope: answer_u64(&fields[4])?,
            generation: answer_u64(&fields[5])?,
        })
    }
    fn view(&self) -> WorldInputRefView<'_> {
        let (origin, seal): (_, &[u8]) = match &self.source {
            ParsedWorldInputSource::BaseWorld(seal) => {
                (WorldCellInputOrigin::BaseWorld, &seal.encoded)
            }
            ParsedWorldInputSource::CellOperand(seal) => {
                (WorldCellInputOrigin::CellOperand, &seal.encoded)
            }
            ParsedWorldInputSource::PriorStage {
                producer,
                consumer,
                interface,
            } => (
                WorldCellInputOrigin::PriorStage {
                    producer: *producer,
                    consumer: *consumer,
                },
                interface,
            ),
        };
        WorldInputRefView {
            origin,
            occurrence: &self.occurrence,
            symbol: &self.symbol,
            session_var: self.session_var,
            defining_scope: self.defining_scope,
            generation: self.generation,
            seal,
        }
    }
    fn matches(
        &self,
        symbol: &tidepool_repr::execution_schema::SymbolIdentity,
        session_var: tidepool_repr::SessionVarId,
        defining_scope: u64,
        generation: u64,
    ) -> bool {
        self.symbol == *symbol
            && self.session_var == session_var.raw()
            && self.defining_scope == defining_scope
            && self.generation == generation
    }
}

/// The compiler reports why this exact acquired dependency was reached. The
/// tag does not grant source or native permission without its request owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DependencyTerminalOrigin {
    SourceDefinition,
    NativeOriginal,
}

/// Untrusted observations decoded from one emitted stage. In particular, a
/// retained value has no SessionVarId until the runtime binds the selected
/// occurrence to its own live value and custody.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DependencyTerminalReference {
    origin: DependencyTerminalOrigin,
    original_use: crate::certified_products::ReceiptImportOwner,
    demander: crate::artifact_inventory::NativeGroupBinding,
    global_index: u32,
    binding: crate::artifact_inventory::ArtifactBinding,
    identity: tidepool_repr::execution_schema::SymbolIdentity,
    generation: u64,
}

impl DependencyTerminalReference {
    fn occurrence(&self) -> crate::declaration_context::NativeRetainedOccurrence<'_> {
        crate::declaration_context::NativeRetainedOccurrence {
            demander: self.demander,
            global_index: self.global_index,
            binding: &self.binding,
            identity: &self.identity,
            generation: self.generation,
        }
    }

    fn decode(value: &ciborium::value::Value) -> Result<Self, CompileError> {
        use crate::artifact_inventory::{
            ArtifactBinding, ArtifactId, ArtifactSelectionId, NativeGroupBinding, NativeGroupIssuer,
        };
        let fields = answer_array(value, 7)?;
        let origin = match answer_u64(&fields[0])? {
            0 => DependencyTerminalOrigin::SourceDefinition,
            1 => DependencyTerminalOrigin::NativeOriginal,
            _ => return Err(world_response_error(CompilerResponseRejection::Malformed)),
        };
        let decode_binding = |value: &ciborium::value::Value| {
            let fields = answer_array(value, 2)?;
            Ok::<_, CompileError>(ArtifactBinding {
                artifact: ArtifactId(answer_hash(&fields[0])?),
                selection: ArtifactSelectionId(answer_hash(&fields[1])?),
            })
        };
        // Dependency receipts use the certified-product identity codec. Its
        // nullable parent is distinct from WorldInputRef's execution option.
        let decode_identity = |value: &ciborium::value::Value| {
            let fields = answer_array(value, 5)?;
            Ok::<_, CompileError>(tidepool_repr::execution_schema::SymbolIdentity {
                unit: answer_text(&fields[0])?.to_owned(),
                module: answer_text(&fields[1])?.to_owned(),
                namespace: answer_text(&fields[2])?.to_owned(),
                occurrence: answer_text(&fields[3])?.to_owned(),
                record_parent: match &fields[4] {
                    ciborium::value::Value::Null => None,
                    parent => Some(answer_text(parent)?.to_owned()),
                },
            })
        };
        let original = answer_array(&fields[1], 5)?;
        let original_use = crate::certified_products::ReceiptImportOwner::OriginalBinding {
            unit: answer_text(&original[0])?.to_owned(),
            module: answer_text(&original[1])?.to_owned(),
            interface: decode_binding(&original[2])?,
            original: decode_binding(&original[3])?,
            binder: decode_identity(&original[4])?,
        };
        let demander = answer_array(&fields[2], 3)?;
        Ok(Self {
            origin,
            original_use,
            demander: NativeGroupBinding {
                binding: NativeGroupIssuer::from_observation(
                    ArtifactId(answer_hash(&demander[0])?),
                    ArtifactSelectionId(answer_hash(&demander[1])?),
                ),
                original_ordinal: u32::try_from(answer_u64(&demander[2])?)
                    .map_err(world_response_decode_error)?,
            },
            global_index: u32::try_from(answer_u64(&fields[3])?)
                .map_err(world_response_decode_error)?,
            binding: decode_binding(&fields[4])?,
            identity: decode_identity(&fields[5])?,
            generation: answer_u64(&fields[6])?,
        })
    }
}

/// Once-authenticated dependency rows for an actually emitted stage.
/// Rows retain immutable facts, never a backreference to their stage or handles.
#[derive(Debug)]
pub struct SealedStageDependencies {
    request: Arc<native_demand::DependencyRequestIdentity>,
    first_ordinal: usize,
    rows: Vec<SealedDependencyRow>,
}

#[derive(Debug)]
struct SealedDependencyRow {
    reference: DependencyTerminalReference,
    evidence: crate::declaration_context::RetainedValueEvidence,
}

impl SealedStageDependencies {
    pub fn terminals(
        self: &Arc<Self>,
    ) -> impl ExactSizeIterator<Item = SelectedDependencyTerminal> + '_ {
        (0..self.rows.len()).map(|index| SelectedDependencyTerminal {
            owner: Arc::clone(self),
            index,
        })
    }
}

/// An exact terminal selected by the issuing source or native dependency
/// owner of this request and stage. Runtime value authority remains separate.
#[derive(Clone, Debug)]
pub struct SelectedDependencyTerminal {
    owner: Arc<SealedStageDependencies>,
    index: usize,
}

impl SelectedDependencyTerminal {
    fn reference(&self) -> &DependencyTerminalReference {
        &self.owner.rows[self.index].reference
    }
    /// Compare immutable compiler evidence only. The receiving runtime must
    /// independently resolve and retain its actual scoped prepared value.
    pub fn matches_checked_value(&self, row: &CheckedValueArtifact) -> Result<bool, CompileError> {
        self.owner.rows[self.index]
            .evidence
            .matches_checked_value(row)
    }

    pub fn origin(&self) -> DependencyTerminalOrigin {
        self.reference().origin
    }
    pub fn original_use(&self) -> &crate::certified_products::ReceiptImportOwner {
        &self.reference().original_use
    }
    pub fn demander(&self) -> crate::artifact_inventory::NativeGroupBinding {
        self.reference().demander
    }
    pub fn global_index(&self) -> u32 {
        self.reference().global_index
    }
    pub fn binding(&self) -> crate::artifact_inventory::ArtifactBinding {
        self.reference().binding
    }
    pub fn identity(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.reference().identity
    }
    pub fn generation(&self) -> u64 {
        self.reference().generation
    }
    pub fn stage_first_ordinal(&self) -> usize {
        self.owner.first_ordinal
    }
}

struct LinkedWorldInputReferences {
    selected: Vec<WorldCellInput>,
    rows: Vec<Arc<CheckedValueArtifact>>,
}

#[derive(Clone, Copy)]
enum WorldStageInputRole {
    Compiler,
    Runtime,
}
impl WorldStageInputRole {
    fn inputs(self, stage: &DecodedWorldCellStage) -> &[WorldInputRef] {
        match self {
            Self::Compiler => &stage.compiler_inputs,
            Self::Runtime => &stage.runtime_inputs,
        }
    }
}

struct LinkedWorldStageInputs {
    compiler: LinkedWorldInputReferences,
    runtime: LinkedWorldInputReferences,
}

fn link_world_stage_inputs(
    decoded: &DecodedWorldCellStage,
    stage_table: &[DecodedWorldCellStage],
    outputs: &[Arc<WorldItemOutputEvidence>],
    captured_files: &BTreeMap<PathBuf, WorldOutputFile>,
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<LinkedWorldStageInputs, CompileError> {
    let link = |role| {
        link_world_input_references(
            role,
            decoded,
            stage_table,
            outputs,
            captured_files,
            reservation,
            operation,
        )
    };
    Ok(LinkedWorldStageInputs {
        compiler: link(WorldStageInputRole::Compiler)?,
        runtime: link(WorldStageInputRole::Runtime)?,
    })
}

fn link_world_input_references(
    role: WorldStageInputRole,
    decoded: &DecodedWorldCellStage,
    stage_table: &[DecodedWorldCellStage],
    outputs: &[Arc<WorldItemOutputEvidence>],
    captured_files: &BTreeMap<PathBuf, WorldOutputFile>,
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<LinkedWorldInputReferences, CompileError> {
    let inputs = role.inputs(decoded);
    operation
        .reserve::<WorldCellInput>(inputs.len())
        .and_then(|_| operation.reserve::<(String, Arc<CheckedValueArtifact>)>(inputs.len()))
        .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
    let plan = reservation.plan();
    let world = plan.world();
    let mut rows = BTreeMap::<String, Arc<CheckedValueArtifact>>::new();
    let mut selected_inputs = Vec::with_capacity(inputs.len());
    for input in inputs {
        crate::host_work::checkpoint()?;
        let source = match &input.source {
            ParsedWorldInputSource::BaseWorld(seal) => {
                let actual = world
                    .restoration
                    .inputs
                    .bindings
                    .entries
                    .get(&input.occurrence)
                    .ok_or_else(|| {
                        world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                    })?;
                let expected = world
                    .restoration
                    .bindings
                    .facts()
                    .get(&input.occurrence)
                    .ok_or_else(|| {
                        world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                    })?;
                if !input.matches(
                    &actual.symbol,
                    actual.session_var,
                    actual.defining_scope,
                    actual.row.owner().gen.0,
                ) || seal.cid != expected.row
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                WorldCellInputSource::BaseWorld {
                    binding: actual.clone(),
                    seal: seal.clone(),
                }
            }
            ParsedWorldInputSource::CellOperand(seal) => {
                let operand = plan.operand().ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
                let alias = match operand.exposure() {
                    WorldCellOperandExposure::Input => "input",
                    WorldCellOperandExposure::SessionInput => "sessionInput",
                };
                if input.occurrence != alias
                    || !input.matches(
                        operand.symbol(),
                        operand.session_var(),
                        operand.defining_scope(),
                        operand.generation(),
                    )
                    || seal.cid != *operand.row_fact_cid()
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                WorldCellInputSource::CellOperand {
                    operand: Arc::clone(operand),
                    seal: seal.clone(),
                }
            }
            ParsedWorldInputSource::PriorStage {
                producer, consumer, ..
            } => {
                let output = outputs.get(*producer).ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
                let consumer = stage_table
                    .binary_search_by_key(consumer, |stage| stage.ordinals[0])
                    .ok()
                    .and_then(|index| stage_table.get(index))
                    .ok_or_else(|| {
                        world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                    })?;
                WorldCellInputSource::PriorStage(link_world_prior_input(
                    role,
                    input,
                    output,
                    consumer,
                    decoded,
                    reservation.defining_scope(),
                    captured_files,
                )?)
            }
        };
        let selected = WorldCellInput {
            occurrence: input.occurrence.clone(),
            source,
        };
        if let Some(row) = selected.checked_row() {
            operation
                .charge(64)
                .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
            match rows.entry(row.owner().module_name()) {
                std::collections::btree_map::Entry::Occupied(old)
                    if !old.get().same_world_type_row(row) =>
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Arc::clone(row));
                }
            }
        }
        selected_inputs.push(selected);
    }
    Ok(LinkedWorldInputReferences {
        selected: selected_inputs,
        rows: rows.into_values().collect(),
    })
}

fn admit_world_stage_inputs(
    private: bool,
    decoded: DecodedWorldCellStage,
    linked: LinkedWorldStageInputs,
    dependencies: Arc<SealedStageDependencies>,
    module_products: Arc<tidepool_repr::execution_schema::WorldModuleProducts>,
) -> Arc<CheckedWorldCellStage> {
    Arc::new(CheckedWorldCellStage {
        private,
        index: decoded.index,
        identity: decoded.identity,
        ordinals: decoded.ordinals,
        outputs: decoded.outputs,
        module_products,
        compiler_inputs: linked.compiler.selected,
        compiler_rows: linked.compiler.rows,
        runtime_inputs: linked.runtime.selected,
        dependencies,
        runtime_rows: linked.runtime.rows,
    })
}

fn link_world_prior_input(
    role: WorldStageInputRole,
    input: &WorldInputRef,
    producer: &Arc<WorldItemOutputEvidence>,
    consumer: &DecodedWorldCellStage,
    enclosing: &DecodedWorldCellStage,
    defining_scope: u64,
    captured_files: &BTreeMap<PathBuf, WorldOutputFile>,
) -> Result<WorldPriorProducedInput, CompileError> {
    let ParsedWorldInputSource::PriorStage {
        producer: ordinal,
        consumer: consumer_ordinal,
        interface: seal,
    } = &input.source
    else {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    };
    let executable = producer
        .executable()
        .ok_or_else(|| world_response_error(CompilerResponseRejection::ProvenanceMismatch))?;
    if producer.index != *ordinal
        || consumer.ordinals.first() != Some(consumer_ordinal)
        || producer.stage_index >= consumer.index
        || consumer.index > enclosing.index
        || (consumer.index < enclosing.index && role.inputs(consumer).binary_search(input).is_err())
        || input.defining_scope != defining_scope
        || Some(input.generation) != producer.placement.generation()
    {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    let binder_index = executable
        .binders()
        .iter()
        .position(|binder| binder.name() == input.occurrence)
        .ok_or_else(|| world_response_error(CompilerResponseRejection::ProvenanceMismatch))?;
    let binder = &executable.binders()[binder_index];
    if binder.module()
        != tidepool_repr::SessionModule::val(tidepool_repr::Generation(
            producer.placement.value_generation()?,
        ))
        .module_name()
        || input.session_var != binder.varid()
        || input.symbol.unit != "main"
        || input.symbol.module != binder.module()
        || input.symbol.namespace != "value"
        || input.symbol.occurrence != binder.name()
        || input.symbol.record_parent.is_some()
    {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    let interface = captured_files
        .get(&PathBuf::from(format!("item-{ordinal}/value.hi")))
        .ok_or_else(|| world_response_error(CompilerResponseRejection::ProvenanceMismatch))?;
    if executable.manifest.get(Path::new("value.hi")) != Some(seal) || seal != interface.sha256() {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    Ok(WorldPriorProducedInput {
        producer: Arc::clone(producer),
        consumer: *consumer_ordinal,
        binder_index,
        symbol: input.symbol.clone(),
        defining_scope,
        interface: interface.clone(),
    })
}

fn admit_world_preparation_response(
    origin: tidepool_extract_cmd::CompilerTransactionOrigin,
    request_correlation: String,
    reservation: Arc<crate::cell_plan::CompilerWorldCellReservation>,
    capture: WorldOutputDirectory,
    row_offer: tidepool_repr::execution_schema::ModuleProductOffer,
    file_offer: WorldFileOffer,
    bytes: &[u8],
    compiler_observation: WorldCellCompilerObservation,
    mut validation: crate::recovery_artifacts::PackageInterfaceValidation,
    mut native_demands: native_demand::WorldDependencyObservations,
) -> Result<Result<WorldCellOutputAdmission, WorldCellPreparationRefusal>, CompileError> {
    if !Arc::ptr_eq(&reservation, &native_demands.reservation)
        || !Arc::ptr_eq(&validation.inventory, &native_demands.operation)
    {
        return Err(source_failure(
            "World native demand completion belongs to another request",
        ));
    }
    let packet = validation
        .inventory
        .decode_value(bytes, 8 << 20)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let fields = answer_array(&packet, 9)?;
    let plan = reservation.plan();
    let base = plan.world().logical_id();
    let plan_digest = world_digest(plan.receipt());
    if answer_text(&fields[0])? != "TPCWPREP12"
        || answer_hash(&fields[1])? != *base
        || answer_hash(&fields[2])? != plan_digest
        || answer_hash(&fields[3])? != *reservation.admission_digest()
    {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    let outcome = answer_array(&fields[4], 2)?;
    if answer_text(&outcome[0])? == "rejected" {
        if !answer_blob(&fields[5])?.is_empty()
            || !answer_array(&fields[6], 0)?.is_empty()
            || !answer_array(&fields[7], 0)?.is_empty()
            || !answer_array(&fields[8], 0)?.is_empty()
        {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        }
        let reason = match answer_u64(&outcome[1])? {
            0 => WorldQueryRejection::Unsupported,
            1 => WorldQueryRejection::Unavailable,
            2 => WorldQueryRejection::Corrupt,
            _ => return Err(world_response_error(CompilerResponseRejection::Malformed)),
        };
        return Ok(Err(WorldCellPreparationRefusal {
            reason,
            request_correlation,
            observation: WorldCellPreparationObservation::capture(compiler_observation),
        }));
    }
    if answer_text(&outcome[0])? != "prepared" {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    validation
        .inventory
        .charge_value_copies(&fields[7], 1)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let segments = crate::checked_cell::decode_world_typed_segment_plans(&fields[7], &reservation)?;
    validation
        .inventory
        .reserve::<Arc<crate::checked_cell::CheckedTypedSegmentPlan>>(segments.len())
        .and_then(|_| {
            validation
                .inventory
                .reserve::<(usize, (usize, usize))>(reservation.slots().len())
        })
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let segments: Vec<_> = segments.into_iter().map(Arc::new).collect();
    let by_ordinal: BTreeMap<_, _> = segments
        .iter()
        .enumerate()
        .flat_map(|(segment, plan)| {
            plan.items()
                .iter()
                .enumerate()
                .map(move |(item, planned)| (planned.ordinal(), (segment, item)))
        })
        .collect();
    let completed = answer_array(&outcome[1], reservation.slots().len())?;
    validation
        .inventory
        .reserve::<ciborium::value::Value>(completed.len())
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let mut omitted = BTreeMap::new();
    let common_files =
        world_output_manifest(&fields[6], &validation.inventory, Some(&mut omitted))?;
    let decoded_stages = decode_world_stages(
        &fields[8],
        &reservation.slots().collect::<Vec<_>>(),
        &segments,
        &common_files,
        &validation.inventory,
    )?;
    validation
        .inventory
        .reserve::<Arc<WorldItemOutputEvidence>>(completed.len())
        .and_then(|_| validation.inventory.reserve::<usize>(completed.len()))
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let stage_indices_by_ordinal: Vec<_> = decoded_stages
        .iter()
        .flat_map(|stage| stage.ordinals.iter().map(move |_| stage.index))
        .collect();
    let mut output_evidence = Vec::with_capacity(completed.len());
    let mut captured_files = BTreeMap::new();
    for (index, (completed, slot)) in completed.iter().zip(reservation.slots()).enumerate() {
        crate::host_work::checkpoint()?;
        let completed = answer_array(completed, 3)?;
        if answer_u64(&completed[0])? != index as u64
            || world_cell_generation(&completed[1])? != slot.generation()
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let item_path = PathBuf::from(format!("item-{index}/world-item.cbor"));
        let item_bytes = capture.read(&item_path, 4 << 20, &validation.inventory)?;
        validation
            .inventory
            .charge(item_bytes.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        if world_digest(&item_bytes) != answer_hash(&completed[2])? {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let item = validation
            .inventory
            .decode_value(&item_bytes, 4 << 20)
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let stage = &decoded_stages[stage_indices_by_ordinal[index]];
        let original = matches!(
            slot,
            crate::checked_cell::CheckedPlannedCellSlot::Prologue { .. }
                | crate::checked_cell::CheckedPlannedCellSlot::Declaration { .. }
        );
        let discard = matches!(&item, ciborium::value::Value::Array(fields)
            if matches!(fields.first(), Some(ciborium::value::Value::Text(tag)) if tag == "TPCWDISCARD1" || tag == "TPCWDISCARD2"));
        let observed = answer_array(
            &item,
            if original {
                8
            } else if discard {
                10
            } else {
                13
            },
        )?;
        let source_index = if original { 6 } else { 7 };
        if answer_hash(&observed[1])? != *base
            || answer_hash(&observed[2])? != plan_digest
            || answer_hash(&observed[3])? != *reservation.admission_digest()
            || answer_u64(&observed[4])? != index as u64
            || world_cell_generation(&observed[5])? != slot.generation()
            || answer_hash(&observed[source_index])?
                != world_digest(plan.items()[index].source().as_bytes())
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let kind = if original {
            validation
                .inventory
                .charge_value_copies(&observed[7], 1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            if answer_text(&observed[0])? != "TPCWORIGINAL1" {
                return Err(world_response_error(CompilerResponseRejection::Malformed));
            }
            let fields = answer_array(&observed[7], 5)?;
            let expected_kind = match slot {
                crate::checked_cell::CheckedPlannedCellSlot::Prologue { .. } => "prologue",
                _ => "declaration",
            };
            let owner = stage.identity.original_owner().ok_or_else(|| {
                world_response_error(CompilerResponseRejection::ProvenanceMismatch)
            })?;
            if answer_text(&fields[0])? != expected_kind
                || answer_text(&fields[1])? != owner.unit
                || answer_text(&fields[2])? != owner.module
            {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            let original = WorldOriginalItemProof {
                owner: owner.clone(),
                iface_sha256: answer_hash(&fields[3])?,
                inventory_json: answer_text(&fields[4])?.to_owned(),
            };
            if expected_kind == "prologue" {
                WorldItemProofKind::Prologue(original)
            } else {
                WorldItemProofKind::Declaration(original)
            }
        } else {
            let &(segment_index, item_index) = by_ordinal.get(&index).ok_or_else(|| {
                world_response_error(CompilerResponseRejection::ProvenanceMismatch)
            })?;
            let segment = &segments[segment_index];
            let typed_item = &segment.items()[item_index];
            if answer_text(&observed[6])? != segment.digest()
                || answer_text(&observed[8])? != typed_item.entry()
            {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            if discard {
                if !matches!(
                    slot,
                    crate::checked_cell::CheckedPlannedCellSlot::Expression
                ) || !matches!(
                    typed_item.body(),
                    crate::checked_cell::CheckedTypedSegmentBody::Observation { .. }
                ) || !reservation.items()[index].bindings().is_empty()
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                validation
                    .inventory
                    .charge_value_copies(&observed[9], 1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                let ciborium::value::Value::Array(warnings) = &observed[9] else {
                    return Err(world_response_error(CompilerResponseRejection::Malformed));
                };
                WorldItemProofKind::PureDiscard {
                    private: answer_text(&observed[0])? == "TPCWDISCARD2",
                    segment_digest: segment.digest().to_owned(),
                    entry: typed_item.entry().to_owned(),
                    warnings: warnings
                        .iter()
                        .map(|warning| answer_text(warning).map(str::to_owned))
                        .collect::<Result<Vec<_>, _>>()?,
                }
            } else {
                validation
                    .inventory
                    .charge_value_copies(&observed[9], 1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                let symbol = world_output_symbol(&observed[9])?;
                validate_world_native_entry_observation(&symbol, typed_item)?;
                validation
                    .inventory
                    .charge_value_copies(&observed[10], 1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                // Field 11 is the two-list `[binders, signatures]`. Binder order and
                // identity must match the reservation, and each signature must name
                // this typed item's entry and ordered capture.
                validation
                    .inventory
                    .charge_value_copies(&observed[11], 1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                let evidence = answer_array(&observed[11], 2)?;
                let expected_bindings = reservation.items().get(index).ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
                let binders = crate::checked_cell::decode_world_item_binders(
                    &evidence[0],
                    expected_bindings.bindings(),
                )?;
                let captures = typed_item.body().captures();
                let signatures = crate::checked_cell::decode_world_item_signatures(
                    &evidence[1],
                    typed_item.entry(),
                    &captures,
                )?;
                let manifest = world_output_manifest(&observed[12], &validation.inventory, None)?;
                // One item owns exactly one prepared physical program output. The
                // writer emits `writePreparedArtifacts child [output]` per item.
                let mut prepared = manifest.iter().filter_map(|(path, digest)| {
                    path.to_str()
                        .is_some_and(|path| path.ends_with(".prepared.cbor"))
                        .then_some(digest)
                });
                let (Some(digest), None) = (prepared.next(), prepared.next()) else {
                    return Err(world_response_error(CompilerResponseRejection::Malformed));
                };
                let owner = WorldEntryOwner::decode(
                    answer_text(&observed[0])?,
                    &observed[10],
                    &symbol,
                    digest,
                )?;
                for (path, digest) in &manifest {
                    validation
                        .inventory
                        .charge(path.as_os_str().len() + 32)
                        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                    capture_world_output(
                        &capture,
                        PathBuf::from(format!("item-{index}")).join(path),
                        *digest,
                        None,
                        &mut captured_files,
                        &mut validation,
                    )?;
                }
                WorldItemProofKind::Executable(WorldExecutableItemProof {
                    entry: typed_item.entry().to_owned(),
                    owner,
                    segment_digest: segment.digest().to_owned(),
                    symbol,
                    binders,
                    signatures,
                    manifest,
                })
            }
        };
        validation
            .inventory
            .reserve::<(PathBuf, WorldOutputFile)>(1)
            .and_then(|_| validation.inventory.charge(item_bytes.len()))
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        captured_files.insert(
            item_path,
            WorldOutputFile {
                package_relation: Default::default(),
                offered_package: None,
                dependency_base: Default::default(),
                bytes: item_bytes.into(),
                sha256: answer_hash(&completed[2])?,
            },
        );
        output_evidence.push(Arc::new(WorldItemOutputEvidence {
            index,
            ordinal: index as u64,
            placement: slot,
            stage_index: stage.index,
            kind,
        }));
    }
    let linked_inputs = decoded_stages
        .iter()
        .map(|stage| {
            link_world_stage_inputs(
                stage,
                &decoded_stages,
                &output_evidence,
                &captured_files,
                &reservation,
                &validation.inventory,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (path, digest) in &common_files {
        // The checked observation supplies a private stage's generated body.
        // Never accept an offer or open a like-named scratch file for it.
        if path.extension().is_some_and(|ext| ext == "hs") {
            let start = path
                .parent()
                .and_then(Path::to_str)
                .and_then(world_stage_ordinal)
                .ok_or_else(|| world_response_error(CompilerResponseRejection::Malformed))?;
            let stage = decoded_stages
                .binary_search_by_key(&start, |stage| stage.ordinals[0])
                .ok()
                .and_then(|index| decoded_stages.get(index))
                .ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
            if stage.outputs.generated() != path || omitted.contains_key(path.as_path()) {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            if output_evidence[start].private() {
                continue;
            }
        }
        validation
            .inventory
            .charge(path.as_os_str().len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        capture_world_output(
            &capture,
            path.clone(),
            *digest,
            omitted.get(path.as_path()).map(|len| (&file_offer, *len)),
            &mut captured_files,
            &mut validation,
        )?;
    }
    let package_sets = WorldPackageSet::capture(
        &common_files,
        &omitted,
        &captured_files,
        &validation.inventory,
    )?;
    tracing::debug!(
        target: "exomonad_harness::timing",
        compile_request = %request_correlation,
        common_files = common_files.len(),
        reused_files = omitted.len(),
        reused_bytes = omitted.values().sum::<u64>(),
        "World common output handoff resolved"
    );
    let requirements = crate::prepared_artifact::production_requirements()?;
    let stage_count = decoded_stages.len();
    let stages = decoded_stages
        .into_iter()
        .zip(linked_inputs)
        .map(|(mut stage, linked)| {
            let private = stage.identity.admit_entry_ownership(
                &plan.recipe().environment,
                stage
                    .ordinals
                    .iter()
                    .map(|ordinal| output_evidence[*ordinal].as_ref()),
            )?;
            let dependencies = native_demands.seal_stage_dependencies(
                stage.ordinals[0],
                std::mem::take(&mut stage.dependency_terminals),
            )?;
            crate::host_work::checkpoint()?;
            let manifest = captured_files
                .get(stage.outputs.module_manifest.relative())
                .ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
            use tidepool_repr::execution_schema::ModuleOfferEligibility;
            let eligibility = if stage.index + 1 == stage_count {
                ModuleOfferEligibility::FinalStage
            } else {
                ModuleOfferEligibility::IntermediateStage
            };
            let (products, pack_bytes) = capture.resolve_stage_modules(
                &stage.module_pack,
                manifest.bytes(),
                &row_offer,
                &requirements,
                &validation.inventory,
                eligibility,
            )?;
            crate::host_work::checkpoint()?;
            let received_fragments = products.received_fragments();
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::WorldProjectedGroupReuse,
                products.reused_groups() as u64,
            );
            tracing::debug!(
                target: "exomonad_harness::timing",
                compile_request = %request_correlation,
                first_ordinal = stage.ordinals[0],
                manifest_bytes = manifest.bytes().len(),
                pack_bytes,
                expanded_bytes = products.expanded_len(),
                manifest_rows = products.products().len(),
                received_fragments,
                reused_fragments = products.fragment_count() - received_fragments,
                reused_groups = products.reused_groups(),
                "World stage module product handoff resolved"
            );
            Ok(admit_world_stage_inputs(
                private,
                stage,
                linked,
                dependencies,
                Arc::new(products),
            ))
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let native_demands = native_demands.bind_emitted_stages(&stages)?;
    validation
        .inventory
        .reserve::<Arc<WorldItemProof>>(output_evidence.len())
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let item_proofs = output_evidence
        .into_iter()
        .map(|output| {
            Arc::new(WorldItemProof {
                stage: Arc::clone(&stages[output.stage_index]),
                output,
            })
        })
        .collect();
    let mut demanded = BTreeMap::<String, Arc<CheckedValueArtifact>>::new();
    for stage in &stages {
        validation
            .inventory
            .reserve::<(String, Arc<CheckedValueArtifact>)>(stage.runtime_rows().len())
            .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
        for row in stage.runtime_rows() {
            validation
                .inventory
                .charge(64)
                .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
            match demanded.entry(row.owner().module_name()) {
                std::collections::btree_map::Entry::Occupied(old)
                    if !old.get().same_world_type_row(row) =>
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Arc::clone(row));
                }
            }
        }
    }

    validation
        .inventory
        .charge_value_copies(&fields[5], 1)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    validation
        .inventory
        .reserve::<Arc<CheckedValueArtifact>>(demanded.len())
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    Ok(Ok(WorldCellOutputAdmission {
        compiler_observation,
        request_correlation,
        plan_receipt_sha256: plan_digest,
        origin,
        reservation,
        directory: capture.owner,
        observations: Arc::from(answer_blob(&fields[5])?),
        common_files,
        package_sets,
        captured_files,
        validation,
        native_demands,
        segments,
        stages,
        item_proofs,
        demanded_rows: demanded.into_values().collect(),
    }))
}

fn decode_world_stages(
    value: &ciborium::value::Value,
    slots: &[crate::checked_cell::CheckedPlannedCellSlot],
    segments: &[Arc<crate::checked_cell::CheckedTypedSegmentPlan>],
    manifest: &BTreeMap<PathBuf, [u8; 32]>,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<Vec<DecodedWorldCellStage>, CompileError> {
    use crate::checked_cell::CheckedPlannedCellSlot as Slot;
    let ciborium::value::Value::Array(rows) = value else {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    };
    if rows.len() > slots.len() {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    operation
        .charge_value_copies(value, 1)
        .and_then(|_| operation.reserve::<DecodedWorldCellStage>(rows.len()))
        .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
    let mut stages = Vec::with_capacity(rows.len());
    let mut next = 0usize;
    let mut next_segment = 0usize;
    let mut source_offset = 0usize;
    for row in rows {
        let fields = answer_array(row, 6)?;
        let identity = WorldCellStageIdentity::decode(&fields[0])?;
        let ciborium::value::Value::Array(raw_ordinals) = &fields[1] else {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        };
        if raw_ordinals.is_empty() || raw_ordinals.len() > slots.len().saturating_sub(next) {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let ordinals = raw_ordinals
            .iter()
            .map(|value| usize::try_from(answer_u64(value)?).map_err(world_response_decode_error))
            .collect::<Result<Vec<_>, _>>()?;
        if ordinals.iter().copied().ne(next..next + ordinals.len()) {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        match &identity {
            WorldCellStageIdentity::Executable { typed_digest } => {
                let segment = segments.get(next_segment).ok_or_else(|| {
                    world_response_error(CompilerResponseRejection::ProvenanceMismatch)
                })?;
                if typed_digest != segment.digest()
                    || segment
                        .items()
                        .iter()
                        .map(|item| item.ordinal())
                        .ne(ordinals.iter().copied())
                {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                next_segment += 1;
            }
            WorldCellStageIdentity::Declaration { ordinal, owner }
            | WorldCellStageIdentity::Prologue { ordinal, owner } => {
                if ordinals.len() != 1 || *ordinal != next as u64 {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                let generation = match (slots.get(next), &identity) {
                    (
                        Some(Slot::Declaration { declaration }),
                        WorldCellStageIdentity::Declaration { .. },
                    )
                    | (
                        Some(Slot::Prologue { declaration }),
                        WorldCellStageIdentity::Prologue { .. },
                    ) => *declaration,
                    _ => {
                        return Err(world_response_error(
                            CompilerResponseRejection::ProvenanceMismatch,
                        ))
                    }
                };
                let expected =
                    tidepool_repr::SessionModule::lib(tidepool_repr::Generation(generation))
                        .module_name();
                if owner.unit != "main" || owner.module != expected {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
            }
        }
        let bundle = answer_array(&fields[2], 5)?;
        let namespace = PathBuf::from(format!("stage-{next}"));
        let decode_ref = |value: &ciborium::value::Value,
                          expected: &str|
         -> Result<WorldStageFileRef, CompileError> {
            let fields = answer_array(value, 2)?;
            let relative = PathBuf::from(answer_text(&fields[0])?);
            world_output_relative(&relative)?;
            let sha256 = answer_hash(&fields[1])?;
            if relative.as_os_str() != namespace.join(expected).as_os_str() {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            Ok(WorldStageFileRef { relative, sha256 })
        };
        let logical_ref = |value, name| {
            let reference = decode_ref(value, name)?;
            if manifest.get(reference.relative()) != Some(reference.sha256()) {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
            Ok(reference)
        };
        let body = answer_array(&bundle[4], 2)?;
        let generated = PathBuf::from(answer_text(&body[0])?);
        world_output_relative(&generated)?;
        let generated_len = usize::try_from(answer_u64(&body[1])?)
            .map_err(|_| world_response_error(CompilerResponseRejection::Malformed))?;
        if generated.parent() != Some(namespace.as_path())
            || generated.extension().is_none_or(|ext| ext != "hs")
            || generated_len == 0
            || !manifest.contains_key(&generated)
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let end = source_offset
            .checked_add(generated_len)
            .ok_or_else(|| world_response_error(CompilerResponseRejection::Malformed))?;
        let generated_range = source_offset..end;
        source_offset = end;
        let outputs = WorldStageOutputs {
            generated,
            generated_range,
            source_receipt: logical_ref(&bundle[0], "world-source.cbor")?,
            module_manifest: logical_ref(&bundle[1], "module-product-manifest.cbor")?,
            certified_products: logical_ref(&bundle[2], "certified-products.cbor")?,
        };
        let module_pack = decode_ref(&bundle[3], "module-product-pack.cbor")?;
        if manifest.contains_key(module_pack.relative()) {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        let decode_inputs =
            |value: &ciborium::value::Value| -> Result<Vec<WorldInputRef>, CompileError> {
                let ciborium::value::Value::Array(raw_inputs) = value else {
                    return Err(world_response_error(CompilerResponseRejection::Malformed));
                };
                operation
                    .reserve::<WorldInputRef>(raw_inputs.len())
                    .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
                let mut selected_inputs = raw_inputs
                    .iter()
                    .map(WorldInputRef::decode)
                    .collect::<Result<Vec<_>, _>>()?;
                selected_inputs.sort_unstable();
                if selected_inputs.windows(2).any(|pair| {
                    pair[0].view().origin == pair[1].view().origin
                        && pair[0].occurrence == pair[1].occurrence
                }) {
                    return Err(world_response_error(
                        CompilerResponseRejection::ProvenanceMismatch,
                    ));
                }
                Ok(selected_inputs)
            };
        let compiler_inputs = decode_inputs(&fields[3])?;
        let selected_inputs = decode_inputs(&fields[4])?;
        let ciborium::value::Value::Array(raw_terminals) = &fields[5] else {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        };
        operation
            .reserve::<DependencyTerminalReference>(raw_terminals.len())
            .map_err(|e| CompileError::CompilerEvidence(Box::new(e.into())))?;
        let mut dependency_terminals = raw_terminals
            .iter()
            .map(DependencyTerminalReference::decode)
            .collect::<Result<Vec<_>, _>>()?;
        dependency_terminals.sort_unstable();
        if dependency_terminals
            .windows(2)
            .any(|pair| pair[0] == pair[1])
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        next += ordinals.len();
        stages.push(DecodedWorldCellStage {
            index: stages.len(),
            identity,
            ordinals,
            outputs,
            module_pack,
            compiler_inputs,
            runtime_inputs: selected_inputs,
            dependency_terminals,
        });
    }
    if next != slots.len() || next_segment != segments.len() {
        return Err(world_response_error(
            CompilerResponseRejection::ProvenanceMismatch,
        ));
    }
    // Check both physical and borrowed files against the receiving stages.
    // An item's files can only be issued in its own completion.
    for path in manifest.keys() {
        let Some(namespace) = path.iter().next().and_then(|part| part.to_str()) else {
            return Err(world_response_error(CompilerResponseRejection::Malformed));
        };
        if namespace.starts_with("item-")
            || (namespace.starts_with("stage-")
                && world_stage_ordinal(namespace).is_none_or(|ordinal| {
                    stages
                        .binary_search_by_key(&ordinal, |stage| stage.ordinals[0])
                        .is_err()
                }))
        {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
    }
    Ok(stages)
}

/// Pin the private output root before dispatch. Component-wise no-follow opens
/// keep a replaced stage directory or file from redirecting any captured bytes.
struct WorldOutputDirectory {
    owner: Arc<tempfile::TempDir>,
    root: std::fs::File,
}

impl WorldOutputDirectory {
    fn open(owner: Arc<tempfile::TempDir>) -> Result<Self, CompileError> {
        use rustix::fs::{open, Mode, OFlags};
        let root = open(
            owner.path(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| world_response_io_error(error.into()))?;
        Ok(Self {
            owner,
            root: root.into(),
        })
    }

    fn read(
        &self,
        relative: &Path,
        limit: u64,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<Vec<u8>, CompileError> {
        use rustix::fs::{openat, Mode, OFlags};
        use std::os::fd::{AsFd, OwnedFd};
        crate::host_work::checkpoint()?;
        world_output_relative(relative)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let mut directory: Option<OwnedFd> = None;
        let mut parts = relative.iter().peekable();
        while let Some(part) = parts.next() {
            let parent = directory
                .as_ref()
                .map(AsFd::as_fd)
                .unwrap_or(self.root.as_fd());
            let is_parent = parts.peek().is_some();
            let flags = if is_parent {
                flags | OFlags::DIRECTORY
            } else {
                flags
            };
            let file = openat(parent, part, flags, Mode::empty())
                .map_err(|error| world_response_io_error(error.into()))?;
            if !is_parent {
                return crate::certified_products::read_bounded_file_with_operation(
                    &self.owner.path().join(relative),
                    file.into(),
                    limit,
                    operation,
                )
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error)));
            }
            directory = Some(file);
        }
        Err(world_response_error(CompilerResponseRejection::Malformed))
    }

    fn resolve_stage_modules(
        &self,
        reference: &WorldStageFileRef,
        manifest: &[u8],
        offer: &tidepool_repr::execution_schema::ModuleProductOffer,
        requirements: &tidepool_repr::execution_schema::ProgramRequirements,
        operation: &Arc<tidepool_repr::execution_schema::InventoryOperation>,
        eligibility: tidepool_repr::execution_schema::ModuleOfferEligibility,
    ) -> Result<(tidepool_repr::execution_schema::WorldModuleProducts, usize), CompileError> {
        let pack = self.read_verified(reference, operation)?;
        let physical_len = pack.len();
        let products = offer
            .resolve(
                manifest,
                &pack,
                requirements,
                Arc::clone(operation),
                eligibility,
            )
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        // read_verified accounts for the file read and its digest. A sparse
        // transfer consumes the same logical allowance before the next issuer.
        let omitted = products
            .full_pack_len()
            .checked_sub(physical_len)
            .ok_or_else(|| world_response_error(CompilerResponseRejection::Malformed))?;
        operation
            .charge(omitted.checked_mul(2).ok_or_else(source_size_failure)?)
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        Ok((products, physical_len))
    }

    fn read_verified(
        &self,
        reference: &WorldStageFileRef,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<Vec<u8>, CompileError> {
        let bytes = self.read(
            reference.relative(),
            operation.limits().max_bytes as u64,
            operation,
        )?;
        operation
            .charge(bytes.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut digest = Sha256::new();
        for chunk in bytes.chunks(64 << 10) {
            crate::host_work::checkpoint()?;
            digest.update(chunk);
        }
        if <[u8; 32]>::from(digest.finalize()) != *reference.sha256() {
            return Err(world_response_error(
                CompilerResponseRejection::ProvenanceMismatch,
            ));
        }
        Ok(bytes)
    }
}

fn capture_world_output(
    root: &WorldOutputDirectory,
    relative: PathBuf,
    digest: [u8; 32],
    offered: Option<(&WorldFileOffer, u64)>,
    files: &mut BTreeMap<PathBuf, WorldOutputFile>,
    validation: &mut crate::recovery_artifacts::PackageInterfaceValidation,
) -> Result<(), CompileError> {
    crate::host_work::checkpoint()?;
    if files.contains_key(&relative) {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    validation
        .inventory
        .reserve::<(PathBuf, WorldOutputFile)>(1)
        .and_then(|()| {
            validation
                .inventory
                .charge(root.owner.path().as_os_str().len() + relative.as_os_str().len() + 1)
        })
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let reference = WorldStageFileRef {
        relative,
        sha256: digest,
    };
    let file = match offered {
        Some((offer, len)) => offer.resolve(&reference, len, &validation.inventory)?,
        None => {
            let bytes = root.read_verified(&reference, &validation.inventory)?;
            validation
                .inventory
                .charge(bytes.len())
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::SemanticDigestInputByte,
                bytes.len() as u64,
            );
            WorldOutputFile {
                bytes: Arc::from(bytes),
                sha256: digest,
                package_relation: Default::default(),
                offered_package: None,
                dependency_base: Default::default(),
            }
        }
    };
    validation
        .record_captured_bytes(&root.owner.path().join(reference.relative()), file.bytes())
        .map_err(|error| source_failure(error.to_string()))?;
    files.insert(reference.relative, file);
    Ok(())
}

fn query_world_inner(
    identity: &tidepool_extract_cmd::CompilerIdentity,
    world: Arc<CompilerWorld>,
    question: PublicModuleQuestion,
) -> Result<WorldQueryResult, CompileError> {
    let wire = match question.kind {
        PublicModuleQuestionKind::StructuredInfo => {
            tidepool_extract_cmd::WorldQueryQuestion::PublicInfo(question.query.clone())
        }
        PublicModuleQuestionKind::StructuredType => {
            tidepool_extract_cmd::WorldQueryQuestion::PublicType(question.query.clone())
        }
    };
    let bytes = query_world_transport(identity, &world, wire)?;
    decode_world_answer(world, question, &bytes)
}

fn query_world_transport(
    identity: &tidepool_extract_cmd::CompilerIdentity,
    world: &Arc<CompilerWorld>,
    question: tidepool_extract_cmd::WorldQueryQuestion,
) -> Result<Vec<u8>, CompileError> {
    let realization = ensure_world(&world, identity)?;
    let output_owner = Arc::new(
        tempfile::Builder::new()
            .prefix("tidepool-world-answer-")
            .tempdir()?,
    );
    let output = output_owner.path().join("answer.cbor");
    if !tidepool_extract_cmd::retain_compiler_input_directory(Arc::clone(&output_owner)) {
        return Err(source_failure("world question requires its compiler scope"));
    }
    let (mut cmd, endpoint) = world_command(identity, None)?;
    cmd.world_query(tidepool_extract_cmd::WorldQueryRequest {
        world: world_hex(world.logical_id()),
        realization,
        question,
        output: output.clone(),
    });
    let run = world_execute(&cmd, endpoint, Default::default())?;
    crate::diag::decode_extract_result(run.success(), &run.output.stdout, &run.output.stderr)?;
    let file = std::fs::File::open(&output).map_err(world_response_io_error)?;
    let allowance = capture_allowance()?;
    if file.metadata()?.len() > allowance {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    crate::host_work::read_to_end(&mut file.take(allowance.saturating_add(1)), &mut bytes)?;
    if bytes.len() as u64 > allowance {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    tracing::debug!(
        reply_bytes = bytes.len(),
        allowance,
        "compiler World query reply consumed"
    );
    Ok(bytes)
}

fn world_response_error(reason: CompilerResponseRejection) -> CompileError {
    CompileError::CompilerEndpoint(tidepool_extract_cmd::reject_compiler_response(reason))
}

fn world_response_decode_error(
    cause: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> CompileError {
    CompileError::CompilerEndpoint(tidepool_extract_cmd::reject_compiler_response_with_cause(
        CompilerResponseRejection::Malformed,
        std::io::Error::new(std::io::ErrorKind::InvalidData, cause),
    ))
}

fn world_response_io_error(cause: std::io::Error) -> CompileError {
    CompileError::CompilerEndpoint(tidepool_extract_cmd::reject_compiler_response_with_cause(
        CompilerResponseRejection::UnreadableOutput,
        cause,
    ))
}

fn world_answer_decode_error(
    cause: tidepool_extract_report::world_query::WorldAnswerDecodeError,
) -> CompileError {
    use tidepool_extract_cmd::CompilerResponseRejection as R;
    use tidepool_extract_report::world_query::WorldAnswerDecodeError as E;
    let reason = match &cause {
        E::Malformed(_) => R::Malformed,
        E::ProvenanceMismatch(_) => R::ProvenanceMismatch,
    };
    CompileError::CompilerEndpoint(tidepool_extract_cmd::reject_compiler_response_with_cause(
        reason,
        std::io::Error::new(std::io::ErrorKind::InvalidData, cause),
    ))
}

fn answer_array(
    value: &ciborium::value::Value,
    count: usize,
) -> Result<&[ciborium::value::Value], CompileError> {
    match value {
        ciborium::value::Value::Array(v) if v.len() == count => Ok(v),
        _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
    }
}
fn answer_text(value: &ciborium::value::Value) -> Result<&str, CompileError> {
    match value {
        ciborium::value::Value::Text(v) => Ok(v),
        _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
    }
}
fn answer_u64(value: &ciborium::value::Value) -> Result<u64, CompileError> {
    match value {
        ciborium::value::Value::Integer(v) => {
            u64::try_from(*v).map_err(world_response_decode_error)
        }
        _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
    }
}
fn answer_blob(value: &ciborium::value::Value) -> Result<&[u8], CompileError> {
    match value {
        ciborium::value::Value::Bytes(v) => Ok(v),
        _ => Err(world_response_error(CompilerResponseRejection::Malformed)),
    }
}
fn answer_hash(value: &ciborium::value::Value) -> Result<[u8; 32], CompileError> {
    answer_blob(value)?
        .try_into()
        .map_err(world_response_decode_error)
}
fn answer_cbor(bytes: &[u8]) -> Result<ciborium::value::Value, CompileError> {
    let mut input = std::io::Cursor::new(bytes);
    let value = ciborium::de::from_reader(&mut input).map_err(world_response_decode_error)?;
    if input.position() != bytes.len() as u64 {
        return Err(world_response_error(CompilerResponseRejection::Malformed));
    }
    Ok(value)
}
#[derive(Clone, Copy)]
enum ModuleReceiptUse {
    Requested,
    Defining,
}

fn authenticate_module_receipt(
    receipt: &WorldModuleReceipt,
    sources: &CapturedCompilerSources,
    expected_profile: &[u8; 32],
    receipt_use: ModuleReceiptUse,
) -> Result<(), CompileError> {
    match &receipt.origin {
        WorldModuleOrigin::Package { profile } => {
            if profile != expected_profile
                || (matches!(receipt_use, ModuleReceiptUse::Requested)
                    && sources.inspection_winner(&receipt.module)?.is_some())
            {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
        }
        WorldModuleOrigin::Home {
            root,
            path,
            source_sha256,
        } => {
            let winner = sources.inspection_winner(&receipt.module)?;
            if !winner.is_some_and(|(slot, suffix)| {
                slot == *root as usize
                    && suffix.to_str() == Some(path.as_str())
                    && sources.roots[slot].bodies[suffix].sha256() == source_sha256
            }) {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
        }
    }
    Ok(())
}

fn decode_world_answer(
    world: Arc<CompilerWorld>,
    question: PublicModuleQuestion,
    bytes: &[u8],
) -> Result<WorldQueryResult, CompileError> {
    use crate::inspection::IdentifierNamespace as N;
    use tidepool_extract_report::world_query::{self, WorldQueryExpectation, WorldQueryKind};
    let namespace = match question.namespace() {
        InspectionNamespace::Any => None,
        InspectionNamespace::Value => Some(N::Value),
        InspectionNamespace::Type => Some(N::Type),
        InspectionNamespace::Constructor => Some(N::Constructor),
        InspectionNamespace::Field => Some(N::Field),
    };
    let answer = world_query::decode_world_answer(
        bytes,
        &WorldQueryExpectation {
            world: world.logical_id(),
            kind: match question.kind() {
                PublicModuleQuestionKind::StructuredInfo => WorldQueryKind::Info,
                PublicModuleQuestionKind::StructuredType => WorldQueryKind::Type,
            },
            module: question.module(),
            namespace,
            name: question.name(),
            generation: question.generation(),
            fingerprint: question.fingerprint(),
        },
    )
    .map_err(world_answer_decode_error)?;
    let sources = &world.restoration.inputs.sources;
    let profile = &world.restoration.profile;
    match &answer {
        WorldAnswer::Info {
            requested,
            defining,
            ..
        }
        | WorldAnswer::Type {
            requested,
            defining,
            ..
        } => {
            authenticate_module_receipt(requested, sources, profile, ModuleReceiptUse::Requested)?;
            authenticate_module_receipt(defining, sources, profile, ModuleReceiptUse::Defining)?;
        }
        WorldAnswer::NameRefused { requested, .. } => {
            authenticate_module_receipt(requested, sources, profile, ModuleReceiptUse::Requested)?
        }
        WorldAnswer::Absent(absence) => {
            if sources.inspection_winner(&absence.module)?.is_some()
                || absence.source_domain != *sources.seal()
                || absence.package_profile != *profile
            {
                return Err(world_response_error(
                    CompilerResponseRejection::ProvenanceMismatch,
                ));
            }
        }
        WorldAnswer::Rejected(_) => {}
    }
    Ok(WorldQueryResult {
        world,
        question,
        answer,
    })
}

/// Re-establish an issued logical world from its retained restoration owner.
/// This rehydrates compiler facts; it never runs notebook cells or effects.
pub fn restore_world(
    restoration: &Arc<CompilerWorldRestoration>,
    endpoint: &crate::toolchain::AdmittedCompilerEndpoint,
    question: PublicModuleQuestion,
) -> Result<WorldQueryResult, CompileError> {
    let world = Arc::new(CompilerWorld {
        restoration: Arc::clone(restoration),
        realization: Arc::new(Mutex::new(None)),
        position: None,
    });
    query_public_module(endpoint, &world, question)
}

#[cfg(test)]
mod answer_tests {
    #[test]
    fn private_entry_seal_refuses_legacy_ordinal_foreign_target_and_self_instances() {
        use ciborium::value::Value;
        let entry = tidepool_repr::execution_schema::SymbolIdentity {
            unit: "main".into(),
            module: "Driver".into(),
            namespace: "value".into(),
            occurrence: "entry".into(),
            record_parent: None,
        };
        let row = |module: &str| {
            Value::Array(vec![Value::Text("main".into()), Value::Text(module.into())])
        };
        let inventory =
            |owner, classes| Value::Array(vec![owner, Value::Array(classes), Value::Array(vec![])]);
        let dfun = Value::Text("$fExample".into());
        let private = |imports, rows| {
            Value::Array(vec![
                Value::Bytes(vec![3; 32]),
                Value::Bytes(vec![4; 32]),
                Value::Array(imports),
                Value::Array(vec![]),
                Value::Array(rows),
            ])
        };
        let valid = inventory(row("Imported"), vec![dfun.clone()]);
        let issued = private(vec![row("Imported")], vec![valid.clone()]);
        let ordinal = Value::Integer(2.into());
        let decode =
            |tag, field: &Value, digest| WorldEntryOwner::decode(tag, field, &entry, &[digest; 32]);
        assert!(matches!(
            decode("TPCWITEM3", &ordinal, 4),
            Ok(WorldEntryOwner::Original(2))
        ));
        assert!(matches!(
            decode("TPCWPRIVATE2", &issued, 4),
            Ok(WorldEntryOwner::Private(entry)) if entry.instances.len() == 1 && entry.instances[0].classes == ["$fExample"]
        ));
        assert!(decode("TPCWPRIVATE1", &issued, 4).is_err());
        for malformed in [
            vec![valid.clone(), valid],
            vec![inventory(row("Driver"), vec![dfun.clone()])],
            vec![inventory(row("Empty"), vec![])],
            vec![inventory(row("A"), vec![dfun.clone(), dfun])],
        ] {
            assert!(decode("TPCWPRIVATE2", &private(vec![], malformed), 4).is_err());
        }
        assert!(decode("TPCWITEM3", &issued, 4).is_err());
        assert!(decode("TPCWPRIVATE2", &ordinal, 4).is_err());
        assert!(decode("TPCWPRIVATE2", &issued, 5).is_err());
        assert!(decode("TPCWPRIVATE2", &private(vec![row("Driver")], vec![]), 4).is_err());
        assert!(decode(
            "TPCWPRIVATE2",
            &private(vec![row("A"), row("A")], vec![]),
            4
        )
        .is_err());
    }
    #[test]
    fn private_entry_mode_refuses_whole_stage_fallback_and_mixed_discards() {
        use tidepool_extract_cmd::WorldCellEnvironment;
        let resident = WorldCellEnvironment::Resident {
            preamble: String::new(),
            effect_row: String::new(),
        };
        let custom = WorldCellEnvironment::Custom(String::new());
        let stage = WorldCellStageIdentity::Executable {
            typed_digest: "11".repeat(32),
        };
        let discard = |private| WorldItemOutputEvidence {
            index: 0,
            ordinal: 0,
            placement: crate::checked_cell::CheckedPlannedCellSlot::Expression,
            stage_index: 0,
            kind: WorldItemProofKind::PureDiscard {
                private,
                segment_digest: "11".repeat(32),
                entry: "discard".into(),
                warnings: vec![],
            },
        };
        let private = discard(true);
        let original = discard(false);
        assert!(stage
            .admit_entry_ownership(&resident, [&private].into_iter())
            .unwrap());
        assert!(!stage
            .admit_entry_ownership(&custom, [&original].into_iter())
            .unwrap());
        for (env, outputs) in [
            (&resident, vec![&original]),
            (&resident, vec![&private, &original]),
            (&custom, vec![&private]),
        ] {
            assert_response_rejection(
                stage.admit_entry_ownership(env, outputs.into_iter()),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
    }

    use super::*;
    fn assert_response_rejection<T>(
        result: Result<T, CompileError>,
        expected: CompilerResponseRejection,
    ) -> tidepool_extract_cmd::SpawnError {
        let Err(CompileError::CompilerEndpoint(error)) = result else {
            panic!("expected a typed accepted-response refusal: {expected:?}");
        };
        assert_eq!(error.source.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(error.response_rejection(), Some(expected));
        assert!(!error.definitely_unsubmitted());
        assert!(!error.permits_rebind());
        error
    }

    pub(super) fn assert_actual_base_world_row_refusals(program: &CheckedWorldCellProgram) {
        use tidepool_extract_cmd::CompilerResponseRejection as Rejection;

        assert!(tidepool_extract_cmd::CompilerTransactionOrigin::current().is_none());
        let bytes = std::fs::read(program.directory().path().join("cell-prepared.cbor"))
            .expect("actual retained visible-binding preparation output");
        let packet = program
            .output
            .validation
            .inventory
            .decode_value(&bytes, 8 << 20)
            .expect("actual retained preparation packet");
        let fields = answer_array(&packet, 9).expect("actual preparation fields");
        let slots = program.reservation().slots().collect::<Vec<_>>();
        let stages = decode_world_stages(
            &fields[8],
            &slots,
            &program.output.segments,
            &program.output.common_files,
            &program.output.validation.inventory,
        )
        .expect("actual visible-binding stages");
        let output_evidence = program
            .output
            .item_proofs
            .iter()
            .map(|proof| Arc::clone(&proof.output))
            .collect::<Vec<_>>();
        let link = |stages: &[DecodedWorldCellStage], stage_index: usize| {
            link_world_stage_inputs(
                &stages[stage_index],
                stages,
                &output_evidence,
                &program.output.captured_files,
                program.reservation(),
                &program.output.validation.inventory,
            )
        };
        for role in [WorldStageInputRole::Compiler, WorldStageInputRole::Runtime] {
            let (stage_index, input_index) = stages
                .iter()
                .enumerate()
                .find_map(|(stage_index, stage)| {
                    role.inputs(stage)
                        .iter()
                        .position(|input| {
                            matches!(input.source, ParsedWorldInputSource::BaseWorld(_))
                        })
                        .map(|input_index| (stage_index, input_index))
                })
                .expect("actual visible binding must issue a BaseWorld input");
            link(&stages, stage_index).expect("actual BaseWorld input links unchanged");
            let refuse = |mutate: &dyn Fn(&mut WorldInputRef)| {
                let mut crossed = stages.clone();
                let inputs = match role {
                    WorldStageInputRole::Compiler => &mut crossed[stage_index].compiler_inputs,
                    WorldStageInputRole::Runtime => &mut crossed[stage_index].runtime_inputs,
                };
                mutate(&mut inputs[input_index]);
                assert_response_rejection(
                    link(&crossed, stage_index),
                    Rejection::ProvenanceMismatch,
                );
            };
            refuse(&|input| {
                let ParsedWorldInputSource::BaseWorld(seal) = &mut input.source else {
                    unreachable!("selected actual BaseWorld input")
                };
                let wrong_row = cid::Cid::new_v1(
                    0x71,
                    cid::multihash::Multihash::<64>::wrap(0x12, &[0xa5; 32]).unwrap(),
                );
                assert_ne!(seal.cid, wrong_row);
                seal.cid = wrong_row;
                seal.encoded = wrong_row.to_bytes();
            });
            refuse(&|input| input.occurrence.push_str("_forged_extra"));
            refuse(&|input| input.symbol.occurrence.push_str("_crossed"));
            refuse(&|input| input.session_var = input.session_var.wrapping_add(1));
            refuse(&|input| input.defining_scope = input.defining_scope.wrapping_add(1));
            refuse(&|input| input.generation = input.generation.wrapping_add(1));
        }
    }

    #[test]
    fn response_rejections_preserve_typed_cause_and_uncertain_settlement() {
        use tidepool_extract_cmd::CompilerResponseRejection as R;
        for expected in [R::Malformed, R::ProvenanceMismatch] {
            let CompileError::CompilerEndpoint(error) = world_response_error(expected) else {
                panic!("response refusal must retain endpoint cause");
            };
            assert_eq!(error.source.kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(error.response_rejection(), Some(expected),);
            assert!(!error.definitely_unsubmitted());
            assert!(!error.permits_rebind());
        }
    }

    #[test]
    fn malformed_cbor_retains_decoder_cause_and_refuses_replay() {
        let error = answer_cbor(&[0xff]).expect_err("invalid CBOR must not become absence");
        let CompileError::CompilerEndpoint(rejection) = error else {
            panic!("decoder refusal must preserve endpoint settlement");
        };
        let failure = rejection
            .response_failure()
            .expect("response boundary reason");
        assert_eq!(failure.reason(), CompilerResponseRejection::Malformed);
        assert!(failure
            .cause()
            .get_ref()
            .is_some_and(|cause| cause.is::<ciborium::de::Error<std::io::Error>>()));
        assert!(!rejection.definitely_unsubmitted());
        assert!(!rejection.permits_rebind());
    }

    #[test]
    fn unreadable_response_preserves_missing_and_inaccessible_output() {
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied,
        ] {
            let error = world_response_io_error(std::io::Error::from(kind));
            let CompileError::CompilerEndpoint(rejection) = error else {
                panic!("unreadable accepted output must refuse");
            };
            assert_eq!(rejection.source.kind(), kind);
            let failure = rejection
                .response_failure()
                .expect("response boundary reason");
            assert_eq!(
                failure.reason(),
                CompilerResponseRejection::UnreadableOutput
            );
            assert_eq!(failure.cause().kind(), kind);
            assert!(!rejection.definitely_unsubmitted());
            assert!(!rejection.permits_rebind());
        }
    }

    pub(super) fn assert_captured_stage_output_refusals(program: &CheckedWorldCellProgram) {
        use ciborium::value::Value;
        use tidepool_extract_cmd::CompilerResponseRejection as Rejection;

        // A malformed accepted response poisons an active transaction. These
        // controls inspect a completed producer's bytes, outside that scope.
        assert!(tidepool_extract_cmd::CompilerTransactionOrigin::current().is_none());
        let bytes = std::fs::read(program.directory().path().join("cell-prepared.cbor"))
            .expect("actual retained preparation output");
        let output_evidence = program
            .output
            .item_proofs
            .iter()
            .map(|proof| Arc::clone(&proof.output))
            .collect::<Vec<_>>();
        let slots = program.reservation().slots().collect::<Vec<_>>();
        let replay = |bytes: &[u8]| -> Result<(), CompileError> {
            let packet = program
                .output
                .validation
                .inventory
                .decode_value(bytes, 8 << 20)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let fields = answer_array(&packet, 9)?;
            let stages = decode_world_stages(
                &fields[8],
                &slots,
                &program.output.segments,
                &program.output.common_files,
                &program.output.validation.inventory,
            )?;
            for stage in &stages {
                link_world_stage_inputs(
                    stage,
                    &stages,
                    &output_evidence,
                    &program.output.captured_files,
                    program.reservation(),
                    &program.output.validation.inventory,
                )?;
            }
            Ok(())
        };
        replay(&bytes).expect("actual retained stage table and linked inputs");
        let packet = answer_cbor(&bytes).expect("actual preparation packet");
        let fields = answer_array(&packet, 9).expect("actual preparation fields");
        let Value::Array(stages) = &fields[8] else {
            panic!("actual preparation stage table");
        };
        assert!(stages.len() >= 2, "requires a genuine multi-stage producer");
        let last = stages.len() - 1;
        let bundle_ref = |stage: usize, role: usize| {
            answer_array(&answer_array(&stages[stage], 6).unwrap()[2], 5).unwrap()[role].clone()
        };
        let assert_refused = |mutated: Value, expected: Rejection| {
            // All correlation, reservation, manifest and item fields are the
            // unchanged actual output. Only the named stage bundle is altered.
            assert_eq!(&answer_array(&mutated, 9).unwrap()[..8], &fields[..8]);
            let mut encoded = Vec::new();
            ciborium::ser::into_writer(&mutated, &mut encoded).unwrap();
            assert_response_rejection(replay(&encoded), expected);
        };
        for stage in [0, last] {
            for role in 0..5 {
                let mut missing = packet.clone();
                let Value::Array(fields) = &mut missing else {
                    unreachable!()
                };
                let Value::Array(stages) = &mut fields[8] else {
                    unreachable!()
                };
                let Value::Array(row) = &mut stages[stage] else {
                    unreachable!()
                };
                let Value::Array(bundle) = &mut row[2] else {
                    unreachable!()
                };
                bundle.remove(role);
                assert_refused(missing, Rejection::Malformed);

                let mut crossed = packet.clone();
                let Value::Array(fields) = &mut crossed else {
                    unreachable!()
                };
                let Value::Array(stages) = &mut fields[8] else {
                    unreachable!()
                };
                let Value::Array(row) = &mut stages[stage] else {
                    unreachable!()
                };
                let Value::Array(bundle) = &mut row[2] else {
                    unreachable!()
                };
                bundle[role] = bundle_ref(if stage == 0 { last } else { 0 }, role);
                assert_refused(crossed, Rejection::ProvenanceMismatch);
            }
        }
        let (prior_stage, prior_input) = stages
            .iter()
            .enumerate()
            .find_map(|(stage_index, stage)| {
                let stage = answer_array(stage, 6).unwrap();
                let Value::Array(inputs) = &stage[4] else {
                    unreachable!()
                };
                inputs.iter().enumerate().find_map(|(index, input)| {
                    let reference = WorldInputRef::decode(input).unwrap();
                    matches!(reference.source, ParsedWorldInputSource::PriorStage { .. })
                        .then_some((stage_index, index))
                })
            })
            .expect("actual historical producer fixture selects a prior value");
        for mutation in 0..5 {
            let mut altered = packet.clone();
            let Value::Array(fields) = &mut altered else {
                unreachable!()
            };
            let Value::Array(stages) = &mut fields[8] else {
                unreachable!()
            };
            let Value::Array(stage) = &mut stages[prior_stage] else {
                unreachable!()
            };
            let Value::Array(inputs) = &mut stage[4] else {
                unreachable!()
            };
            let Value::Array(reference) = &mut inputs[prior_input] else {
                unreachable!()
            };
            match mutation {
                0 => {
                    let Value::Array(origin) = &mut reference[0] else {
                        unreachable!()
                    };
                    origin[1] = (slots.len() as u64).into();
                }
                1 => reference[1] = world_text("missingProducerBinder"),
                2 => reference[4] = answer_u64(&reference[4]).unwrap().saturating_add(1).into(),
                3 => reference[5] = answer_u64(&reference[5]).unwrap().saturating_add(1).into(),
                _ => reference[6] = world_blob([5; 31]),
            }
            assert_refused(
                altered,
                if mutation == 4 {
                    Rejection::Malformed
                } else {
                    Rejection::ProvenanceMismatch
                },
            );
        }
        eprintln!("actual stage decoder/link controls: 1 baseline, 16 output and 5 prior-input typed refusals");
    }
    #[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct ObservedFragment {
        bytes: usize,
        sha256: [u8; 32],
    }

    struct ObservedStageRows {
        manifest: Vec<ObservedFragment>,
        transferred: Vec<ObservedFragment>,
    }

    // Read the producer's manifest and pack independently of the admission decoder.
    // An admitted stage alone cannot establish which bytes actually crossed the wire.
    fn physical_stage_rows(program: &CheckedWorldCellProgram) -> Vec<ObservedStageRows> {
        use ciborium::value::Value;
        let read = |path: &Path| std::fs::read(program.directory().path().join(path)).unwrap();
        let preparation = answer_cbor(&read(Path::new("cell-prepared.cbor"))).unwrap();
        let fields = preparation.as_array().unwrap();
        assert_eq!(fields[0].as_text(), Some("TPCWPREP12"));
        let stages = fields[8].as_array().unwrap();
        assert_eq!(stages.len(), program.stages().len());
        stages
            .iter()
            .zip(program.stages())
            .map(|(stage, admitted)| {
                let outputs = stage.as_array().unwrap()[2].as_array().unwrap();
                let namespace = PathBuf::from(format!("stage-{}", admitted.ordinals()[0]));
                assert_eq!(outputs.len(), 5);
                let source = admitted.outputs().generated();
                let recorded = &program.captured_files()[source];
                assert_eq!(
                    recorded.bytes().len(),
                    admitted.outputs().generated_range.len()
                );
                assert_eq!(
                    world_digest(recorded.bytes()),
                    program.common_files()[source]
                );
                assert_eq!(
                    program.directory().path().join(source).exists(),
                    !admitted.private()
                );
                let members = |role: usize, name: &str, magic: &str| {
                    let relative = namespace.join(name);
                    let reference = outputs[role].as_array().unwrap();
                    assert_eq!(reference[0].as_text(), relative.to_str());
                    let bytes = read(&relative);
                    let digest = world_digest(&bytes);
                    assert_eq!(reference[1].as_bytes().unwrap().as_slice(), digest);
                    if role == 1 {
                        assert_eq!(program.common_files().get(&relative), Some(&digest));
                        assert_eq!(admitted.module_products().manifest_sha256(), &digest);
                    } else {
                        assert!(!program.common_files().contains_key(&relative));
                        assert!(!program.captured_files().contains_key(&relative));
                    }
                    let Value::Array(mut envelope) = answer_cbor(&bytes).unwrap() else {
                        panic!("expected a stage product envelope")
                    };
                    assert_eq!(envelope.len(), 3);
                    assert_eq!(envelope[0].as_text(), Some(magic));
                    assert_eq!(answer_u64(&envelope[1]).unwrap(), 1);
                    let Value::Array(rows) = envelope.pop().unwrap() else {
                        panic!("expected ordered stage product rows")
                    };
                    rows
                };
                use tidepool_repr::execution_schema::ModuleProductCoverage;
                let rows = members(1, "module-product-manifest.cbor", "TPFRAGMAN");
                let resolved = admitted.module_products();
                assert_eq!(rows.len(), resolved.products().len());
                let mut seen = std::collections::BTreeSet::new();
                let mut manifest = Vec::new();
                let mut observe = |fields: &[Value], body: &[u8]| {
                    assert_eq!(fields.len(), 2);
                    let reference = ObservedFragment {
                        bytes: usize::try_from(answer_u64(&fields[0]).unwrap()).unwrap(),
                        sha256: answer_hash(&fields[1]).unwrap(),
                    };
                    assert_eq!(reference.bytes, body.len());
                    assert_eq!(reference.sha256, world_digest(body));
                    if seen.insert(reference.sha256) {
                        manifest.push(reference);
                    }
                };
                for (row, product) in rows.iter().zip(resolved.products()) {
                    let fields = answer_array(row, 5).unwrap();
                    assert_eq!(fields[0].as_text(), Some(product.unit.as_str()));
                    assert_eq!(fields[1].as_text(), Some(product.module.as_str()));
                    let coverage = match product.coverage() {
                        ModuleProductCoverage::Complete => "complete",
                        ModuleProductCoverage::Selected => "selected",
                    };
                    assert_eq!(fields[2].as_text(), Some(coverage));
                    observe(fields[3].as_array().unwrap(), &product.interface);
                    let groups = fields[4].as_array().unwrap();
                    assert_eq!(groups.len(), product.groups.len());
                    for (index, entry) in groups.iter().enumerate() {
                        let fields = answer_array(entry, 3).unwrap();
                        let (group, bytes, digest) = product.group_fragment(index).unwrap();
                        assert_eq!(
                            answer_u64(&fields[0]).unwrap(),
                            u64::from(group.original_ordinal())
                        );
                        assert_eq!(answer_hash(&fields[2]).unwrap(), *digest);
                        observe(&fields[1..], bytes);
                    }
                }
                assert_eq!(manifest.len(), resolved.fragment_count());
                let transferred: Vec<_> = members(3, "module-product-pack.cbor", "TPFRAGPACK")
                    .iter()
                    .map(|value| {
                        let bytes = value.as_bytes().unwrap();
                        ObservedFragment {
                            bytes: bytes.len(),
                            sha256: world_digest(bytes),
                        }
                    })
                    .collect();
                assert_eq!(resolved.received_fragments(), transferred.len());
                ObservedStageRows {
                    manifest,
                    transferred,
                }
            })
            .collect()
    }

    // Send an actual stage through the receiving representation with exactly one
    // authenticated predecessor row. Hold every other byte and the decode policy fixed.
    fn assert_partial_pack_from_same_stage(program: &CheckedWorldCellProgram) {
        use ciborium::value::Value;
        use tidepool_repr::execution_schema::{
            InventoryOperation, ModuleOfferEligibility, ModuleProductBodyCache, ModuleProductOffer,
            ParseError,
        };

        let stage = program
            .stages()
            .iter()
            .find(|s| s.module_products().products().len() > 1)
            .expect("the mixed cell must contain a multi-module stage");
        let directory = program
            .directory()
            .path()
            .join(format!("stage-{}", stage.ordinals()[0]));
        let manifest = std::fs::read(directory.join("module-product-manifest.cbor")).unwrap();
        let pack = std::fs::read(directory.join("module-product-pack.cbor")).unwrap();
        let slice = |bytes: &[u8], count: usize, first: bool| {
            let Value::Array(mut packet) = answer_cbor(bytes).unwrap() else {
                panic!("expected envelope")
            };
            let Value::Array(rows) = &mut packet[2] else {
                panic!("expected rows")
            };
            assert!(rows.len() > count);
            if first {
                rows.truncate(count);
            } else {
                rows.drain(..count);
            }
            let mut encoded = Vec::new();
            ciborium::ser::into_writer(&Value::Array(packet), &mut encoded).unwrap();
            encoded
        };
        let requirements = crate::prepared_artifact::production_requirements().unwrap();
        let limits = program.validation().inventory.limits();
        let resolve = |offer: &ModuleProductOffer, manifest: &[u8], pack: &[u8], eligibility| {
            offer.resolve(
                manifest,
                pack,
                &requirements,
                Arc::new(InventoryOperation::new(limits)),
                eligibility,
            )
        };
        let empty = ModuleProductOffer::default();
        let first_count = 1 + stage.module_products().products()[0].groups.len();
        let seed = resolve(
            &empty,
            &slice(&manifest, 1, true),
            &slice(&pack, first_count, true),
            ModuleOfferEligibility::FinalStage,
        )
        .unwrap();
        let cache = ModuleProductBodyCache::default();
        cache.publish(&seed).unwrap();
        let pin = cache.offer(&requirements, limits, first_count).unwrap();
        assert_eq!(pin.offered_fragments().len(), first_count);
        let partial_pack = slice(&pack, first_count, false);
        let partial = resolve(
            &pin,
            &manifest,
            &partial_pack,
            ModuleOfferEligibility::IntermediateStage,
        )
        .unwrap();
        assert_eq!(
            partial.received_fragments() + first_count,
            stage.module_products().fragment_count()
        );
        assert_eq!(partial.products(), stage.module_products().products());
        assert!(
            matches!(
                resolve(
                    &empty,
                    &manifest,
                    &partial_pack,
                    ModuleOfferEligibility::IntermediateStage
                ),
                Err(ParseError::Malformed(_))
            ),
            "the same omitted row requires its exact receiving offer"
        );
    }

    // Reissue the same completion with a different physical representation. All
    // semantic files, item proofs, stage dependencies, request and origin stay
    // with the issuing completion. Each pack is read from its actual producer.
    fn assert_literal_transport_certificate(
        issued: CheckedWorldCellProgram,
        donor: &CheckedWorldCellProgram,
    ) -> CheckedWorldCellProgram {
        use tidepool_repr::execution_schema::{ModuleOfferEligibility, ModuleProductOffer};
        let read_table = |program: &CheckedWorldCellProgram| {
            let bytes =
                std::fs::read(program.directory().path().join("cell-prepared.cbor")).unwrap();
            let mut packet = answer_cbor(&bytes).unwrap();
            packet.as_array_mut().unwrap().pop().unwrap()
        };
        let mut table = read_table(&issued);
        let donor_table = read_table(donor);
        let stages = table.as_array_mut().unwrap();
        assert_eq!(stages.len(), donor_table.as_array().unwrap().len());
        for (stage, donor_stage) in stages.iter_mut().zip(donor_table.as_array().unwrap()) {
            let stage = stage.as_array_mut().unwrap();
            let donor_stage = donor_stage.as_array().unwrap();
            assert_eq!(&stage[..2], &donor_stage[..2]);
            let outputs = stage[2].as_array_mut().unwrap();
            let donor_outputs = donor_stage[2].as_array().unwrap();
            assert_eq!(outputs[1], donor_outputs[1], "same ordered row manifest");
            outputs[3] = donor_outputs[3].clone();
        }
        let inventory = &issued.validation().inventory;
        let stages = decode_world_stages(
            &table,
            &issued.reservation().slots().collect::<Vec<_>>(),
            issued.segments(),
            issued.common_files(),
            inventory,
        )
        .unwrap();
        let outputs: Vec<_> = issued
            .item_proofs()
            .iter()
            .map(|p| Arc::clone(&p.output))
            .collect();
        let links: Vec<_> = stages
            .iter()
            .map(|s| {
                link_world_stage_inputs(
                    s,
                    &stages,
                    &outputs,
                    issued.captured_files(),
                    issued.reservation(),
                    inventory,
                )
                .unwrap()
            })
            .collect();
        let genuine_pack = WorldOutputDirectory::open(Arc::clone(donor.directory())).unwrap();
        let sparse_pack = WorldOutputDirectory::open(Arc::clone(issued.directory())).unwrap();
        let last = stages.last().unwrap();
        assert_response_rejection(
            sparse_pack.read_verified(&last.module_pack, inventory),
            tidepool_extract_cmd::CompilerResponseRejection::ProvenanceMismatch,
        );
        let requirements = crate::prepared_artifact::production_requirements().unwrap();
        let literal = ModuleProductOffer::default();
        let witnessed = stages
            .into_iter()
            .zip(links)
            .zip(issued.stages())
            .map(|((stage, linked), original)| {
                let manifest = &issued.captured_files()[stage.outputs.module_manifest.relative()];
                let bytes = genuine_pack
                    .read_verified(&stage.module_pack, inventory)
                    .unwrap();
                let eligibility = if stage.index + 1 == issued.stages().len() {
                    ModuleOfferEligibility::FinalStage
                } else {
                    ModuleOfferEligibility::IntermediateStage
                };
                let products = literal
                    .resolve(
                        manifest.bytes(),
                        &bytes,
                        &requirements,
                        Arc::clone(inventory),
                        eligibility,
                    )
                    .unwrap();
                assert_eq!(products.products(), original.module_products().products());
                assert_eq!(products.received_fragments(), products.fragment_count());
                admit_world_stage_inputs(
                    original.private(),
                    stage,
                    linked,
                    Arc::clone(original.dependencies()),
                    Arc::new(products),
                )
            })
            .collect();
        let expected = *issued.certificate_sha256();
        let origin = issued.output.origin.clone();
        let producer = issued.producer_identity;
        let (original, target) = (issued.original, issued.target);
        let mut output = issued.output;
        let sparse_stages = std::mem::replace(&mut output.stages, witnessed);
        let rebound = outputs
            .into_iter()
            .map(|item| {
                Arc::new(WorldItemProof {
                    stage: Arc::clone(&output.stages[item.stage_index]),
                    output: item,
                })
            })
            .collect();
        let sparse_items = std::mem::replace(&mut output.item_proofs, rebound);
        let replay = CheckedWorldCellProgram::admit(
            output,
            original.clone(),
            target.clone(),
            &origin,
            producer,
        )
        .unwrap();
        assert_eq!(
            *replay.certificate_sha256(),
            expected,
            "pack-only change on one issued completion"
        );
        let mut output = replay.output;
        output.stages = sparse_stages;
        output.item_proofs = sparse_items;
        let normal =
            CheckedWorldCellProgram::admit(output, original, target, &origin, producer).unwrap();
        assert_eq!(*normal.certificate_sha256(), expected);
        normal
    }

    impl CheckedWorldCellProgram {
        pub(crate) fn assert_cancelled_module_offer_absent(&self) {
            let requirements = crate::prepared_artifact::production_requirements().unwrap();
            let cache = &self
                .reservation()
                .plan()
                .world()
                .restoration
                .inputs
                .module_bodies;
            let (rows, files) = cache
                .offer_with_files(
                    &requirements,
                    self.validation().inventory.limits(),
                    usize::MAX,
                )
                .unwrap();
            assert_eq!(rows.offered_fragments().len(), 0);
            assert!(files.0.is_empty());
        }

        pub(crate) fn assert_warm_stage_transport_after_seal(&self) {
            use tidepool_extract_cmd::{
                settle_compiler_transaction_cancellable, CompilerTransactionCancellation,
                CompilerTransactionClose, CompilerTransactionOrigin,
            };

            let cold = physical_stage_rows(self);
            let requirements = crate::prepared_artifact::production_requirements().unwrap();
            let limits = self.validation().inventory.limits();
            for stage in &self.stages()[..self.stages().len() - 1] {
                let isolated = tidepool_repr::execution_schema::ModuleProductBodyCache::default();
                isolated.publish(stage.module_products()).unwrap();
                assert_eq!(
                    isolated
                        .offer(&requirements, limits, usize::MAX)
                        .unwrap()
                        .offered_fragments()
                        .len(),
                    0,
                    "intermediate stages cannot fund a future request"
                );
            }
            assert_partial_pack_from_same_stage(self);
            assert!(cold.iter().all(|stage| stage.manifest == stage.transferred));
            let offered: std::collections::BTreeSet<_> =
                cold.last().unwrap().manifest.iter().collect();
            assert!(
                !offered.is_empty(),
                "the final sealed stage supplies the next offer"
            );

            let settled = settle_compiler_transaction_cancellable(
                CompilerTransactionCancellation::new(),
                |close| assert!(matches!(close, CompilerTransactionClose::Clean)),
                || {
                    let configured =
                        crate::toolchain::CompilerDeploymentConfiguration::from_env().unwrap();
                    let (endpoint, _, _) =
                        crate::toolchain::bind_admitted_extract_endpoint(&configured).unwrap();
                    let endpoint =
                        crate::toolchain::AdmittedCompilerEndpoint::from_bound(endpoint).unwrap();
                    let origin = CompilerTransactionOrigin::current().unwrap();
                    assert_ne!(origin, self.output.origin);
                    admit_world_cell_program(
                        &endpoint,
                        Arc::clone(self.reservation()),
                        self.original.clone(),
                        self.target.clone(),
                        &origin,
                    )
                    .unwrap()
                    .unwrap()
                },
            );
            let admission = settled.host_admission_cancellation().unwrap().clone();
            assert!(settled.belongs_to(&settled.action().output.origin));
            let checked = Arc::try_unwrap(settled.into_outcome().action).ok().unwrap();
            let checked = assert_literal_transport_certificate(checked, self);
            let mut interfaces = BTreeMap::new();
            let program = crate::artifacts::prepare_world_cell_program_observing_home_contracts(
                Arc::new(checked),
                &mut |_, originals| {
                    for (owner, witness) in &originals.receipt().packages {
                        interfaces.insert(
                            witness.selected_path.clone(),
                            (owner.clone(), witness.clone()),
                        );
                    }
                },
            )
            .unwrap()
            .seal(&admission)
            .unwrap();
            let hot = program.world_program();
            assert!(Arc::ptr_eq(self.reservation(), hot.reservation()));
            let warm = physical_stage_rows(hot);
            let packet = answer_cbor(
                &std::fs::read(hot.directory().path().join("cell-prepared.cbor")).unwrap(),
            )
            .unwrap();
            let mut reused_core = 0;
            let mut reused_package = 0;
            let prior = self.stages().last().unwrap();
            for reference in packet.as_array().unwrap()[6].as_array().unwrap() {
                let fields = reference.as_array().unwrap();
                let path = Path::new(fields[0].as_text().unwrap());
                let captured = hot.captured_files()[path].bytes();
                let physical = hot.directory().path().join(path);
                assert_eq!(world_digest(captured), answer_hash(&fields[1]).unwrap());
                if let Some(length) = fields.get(2) {
                    assert_eq!(captured.len() as u64, answer_u64(length).unwrap());
                    assert_eq!(
                        std::fs::metadata(physical).unwrap_err().kind(),
                        std::io::ErrorKind::NotFound
                    );
                    assert!(self
                        .captured_files()
                        .iter()
                        .any(|(source, body)| prior.contains_output(source)
                            && Arc::ptr_eq(body.bytes(), captured)));
                    if path.extension().is_some_and(|ext| ext == "core") {
                        reused_core += 1;
                    }
                    if path.iter().any(|part| part == "package-interfaces") {
                        if reused_package == 0 {
                            let (owner, witness) = &interfaces[&hot.directory().path().join(path)];
                            crate::certified_products::CertifiedPackageInterface::assert_world_pin(
                                hot, owner, witness, captured,
                            );
                        }
                        reused_package += 1;
                    }
                } else {
                    assert_eq!(
                        std::fs::read(physical).unwrap().as_slice(),
                        captured.as_ref()
                    );
                }
            }
            assert!(
                reused_core > 0 && reused_package > 0,
                "expected offered Core and package bodies, got {reused_core} and {reused_package}"
            );
            assert_eq!(cold.len(), warm.len());
            for (original, next) in cold.iter().zip(&warm) {
                assert_eq!(original.manifest, next.manifest);
                let missing: Vec<_> = original
                    .manifest
                    .iter()
                    .filter(|row| !offered.contains(row))
                    .collect();
                assert_eq!(missing, next.transferred.iter().collect::<Vec<_>>());
            }
            assert!(
                warm.last().unwrap().transferred.is_empty(),
                "the same sealed final stage is completely offered"
            );
            assert_ne!(
                cold.last().unwrap().transferred,
                warm.last().unwrap().transferred
            );
            let same_files = self
                .common_files()
                .iter()
                .filter(|(path, _)| package_product_namespace(path).is_none())
                .eq(hot
                    .common_files()
                    .iter()
                    .filter(|(path, _)| package_product_namespace(path).is_none()));
            let packages = |program: &CheckedWorldCellProgram| {
                program
                    .output
                    .package_sets
                    .iter()
                    .filter_map(|(stage, products)| {
                        products.seal().map(|seal| (stage.clone(), seal))
                    })
                    .collect::<BTreeMap<_, _>>()
            };
            if !same_files || packages(self) != packages(hot) {
                assert_ne!(
                    self.certificate_sha256(),
                    hot.certificate_sha256(),
                    "changing issued source evidence changes the checked certificate"
                );
            }
        }
    }

    fn captured_root(files: &[(&str, &[u8])]) -> CapturedCompilerSourceRoot {
        CapturedCompilerSourceRoot {
            manifest: SourceRootManifest::from_file_digests(files.iter().map(|(path, body)| {
                (PathBuf::from(path), blake3::hash(body).to_hex().to_string())
            }))
            .unwrap(),
            bodies: files
                .iter()
                .map(|(path, body)| (PathBuf::from(path), Arc::<[u8]>::from(*body)))
                .collect(),
        }
    }
    fn captured_roots<const N: usize>(roots: [&[(&str, &[u8])]; N]) -> CapturedCompilerSources {
        CapturedCompilerSources::from_captured_roots(
            roots.into_iter().map(captured_root).collect(),
            Arc::from(&b"retained-generation"[..]),
            Arc::new(()),
        )
        .unwrap()
    }

    fn sources(first: &[u8], second: &[u8]) -> CapturedCompilerSources {
        captured_roots([&[("Module.hs", first)], &[("Module.hs", second)]])
    }
    fn home(root: u32, body: &[u8]) -> WorldModuleReceipt {
        WorldModuleReceipt {
            unit: "main".into(),
            module: "Module".into(),
            origin: WorldModuleOrigin::Home {
                root,
                path: "Module.hs".into(),
                source_sha256: world_digest(body),
            },
        }
    }
    #[test]
    fn dependency_terminal_wire_preserves_occurrence_and_refuses_other_identity_codecs() {
        use ciborium::value::Value;
        let integer = |n: u64| Value::Integer(n.into());
        let binding = |artifact, selection| {
            world_array(vec![
                world_blob([artifact; 32]),
                world_blob([selection; 32]),
            ])
        };
        let symbol = world_array(vec![
            world_text("main"),
            world_text("Tidepool.Session.Val.G7"),
            world_text("value"),
            world_text("captured"),
            Value::Null,
        ]);
        let packet = world_array(vec![
            integer(0),
            world_array(vec![
                world_text("main"),
                world_text("Source"),
                binding(1, 2),
                binding(3, 4),
                symbol.clone(),
            ]),
            world_array(vec![world_blob([5; 32]), world_blob([6; 32]), integer(9)]),
            integer(2),
            binding(7, 8),
            symbol,
            integer(7),
        ]);
        let decoded = DependencyTerminalReference::decode(&packet).unwrap();
        assert_eq!(decoded.origin, DependencyTerminalOrigin::SourceDefinition);
        assert_eq!(decoded.demander.binding.artifact().0, [5; 32]);
        assert_eq!(decoded.demander.binding.selection().0, [6; 32]);
        assert_eq!(decoded.demander.original_ordinal, 9);
        assert_eq!(decoded.global_index, 2);
        assert_eq!(decoded.binding.artifact.0, [7; 32]);
        assert_eq!(decoded.binding.selection.0, [8; 32]);
        assert_eq!(decoded.generation, 7);
        let commitment = |terminal: &DependencyTerminalReference| {
            let mut digest = blake3::Hasher::new();
            frame_dependency_terminal(terminal, &mut |bytes| {
                digest.update(&(bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
            });
            *digest.finalize().as_bytes()
        };
        let original_commitment = commitment(&decoded);
        for field in 0..5 {
            let mut different = decoded.clone();
            match field {
                0 => different.origin = DependencyTerminalOrigin::NativeOriginal,
                1 => different.demander.original_ordinal += 1,
                2 => different.global_index += 1,
                3 => different.binding.selection.0[0] ^= 1,
                _ => {
                    let crate::certified_products::ReceiptImportOwner::OriginalBinding {
                        original,
                        ..
                    } = &mut different.original_use
                    else {
                        unreachable!()
                    };
                    original.selection.0[0] ^= 1;
                }
            }
            assert_ne!(original_commitment, commitment(&different));
        }
        for (field, replacement) in [
            (0, integer(2)),
            (
                2,
                world_array(vec![world_blob([5; 32]), world_blob([6; 32])]),
            ),
            (3, integer(u64::MAX)),
            (
                4,
                world_array(vec![world_blob([7; 31]), world_blob([8; 32])]),
            ),
        ] {
            let Value::Array(mut fields) = packet.clone() else {
                unreachable!()
            };
            fields[field] = replacement;
            assert!(DependencyTerminalReference::decode(&world_array(fields)).is_err());
        }
        let Value::Array(mut fields) = packet else {
            unreachable!()
        };
        let Value::Array(identity) = &mut fields[5] else {
            unreachable!()
        };
        identity[4] = world_array(vec![integer(0)]);
        assert!(DependencyTerminalReference::decode(&world_array(fields)).is_err());
    }

    #[test]
    fn input_refs_keep_closed_origins_and_actual_prior_stage_scope_distinct() {
        use ciborium::value::Value;
        let integer = |value: u64| Value::Integer(value.into());
        let symbol = tidepool_repr::execution_schema::SymbolIdentity {
            unit: "main".into(),
            module: "Tidepool.Session.Val.G7".into(),
            namespace: "value".into(),
            occurrence: "x".into(),
            record_parent: None,
        };
        let encoded_symbol = world_array(vec![
            world_text("main"),
            world_text("Tidepool.Session.Val.G7"),
            world_text("value"),
            world_text("x"),
            world_array(vec![integer(0)]),
        ]);
        let packet = world_array(vec![
            world_array(vec![integer(1), integer(0), integer(2)]),
            world_text("x"),
            encoded_symbol,
            integer(71),
            integer(900),
            integer(7),
            world_blob([5; 32]),
        ]);
        let input = WorldInputRef::decode(&packet).unwrap();
        assert_eq!(
            input.view().origin,
            WorldCellInputOrigin::PriorStage {
                producer: 0,
                consumer: 2
            }
        );
        assert!(input.matches(
            &symbol,
            tidepool_repr::SessionVarId::from_extract(71),
            900,
            7
        ));
        assert!(!input.matches(
            &symbol,
            tidepool_repr::SessionVarId::from_extract(71),
            100,
            7
        ));
        let file = |name: &str| WorldStageFileRef {
            relative: PathBuf::from(name),
            sha256: [1; 32],
        };
        let stage = |index, ordinal| DecodedWorldCellStage {
            index,
            identity: WorldCellStageIdentity::Executable {
                typed_digest: "11".repeat(32),
            },
            ordinals: vec![ordinal],
            outputs: WorldStageOutputs {
                generated: PathBuf::from("generated.hs"),
                generated_range: 0..1,
                source_receipt: file("source"),
                module_manifest: file("manifest"),
                certified_products: file("certified"),
            },
            module_pack: file("pack"),
            compiler_inputs: vec![],
            runtime_inputs: vec![],
            dependency_terminals: vec![],
        };
        let consumer = stage(1, 2);
        // DATA for the correlation check, without a checked-program issuer or
        // native/interface authority. Joined producer tests own that evidence.
        let binders = crate::checked_cell::decode_world_item_binders(
            &world_array(vec![world_array(vec![
                world_text("x"),
                integer(71),
                world_text("Tidepool.Session.Val.G7"),
                world_text("ForceData"),
                world_text("Int"),
                Value::Null,
                Value::Null,
            ])]),
            &[("x".into(), tidepool_repr::SessionVarId::from_extract(71))],
        )
        .unwrap();
        let make_producer = |manifest| {
            Arc::new(WorldItemOutputEvidence {
                index: 0,
                ordinal: 0,
                placement: crate::checked_cell::CheckedPlannedCellSlot::Bind { value: 7 },
                stage_index: 0,
                kind: WorldItemProofKind::Executable(WorldExecutableItemProof {
                    entry: "entry".into(),
                    owner: WorldEntryOwner::Original(4),
                    segment_digest: "11".repeat(32),
                    symbol: symbol.clone(),
                    binders: binders.clone(),
                    signatures: vec![],
                    manifest,
                }),
            })
        };
        let files = BTreeMap::from([(
            PathBuf::from("item-0/value.hi"),
            WorldOutputFile {
                package_relation: Default::default(),
                offered_package: None,
                dependency_base: Default::default(),
                bytes: Arc::from(&b"observed"[..]),
                sha256: [5; 32],
            },
        )]);
        let producer = make_producer(BTreeMap::from([(PathBuf::from("value.hi"), [5; 32])]));
        let unnamed = make_producer(BTreeMap::new());
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &unnamed,
                &consumer,
                &consumer,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert!(link_world_prior_input(
            WorldStageInputRole::Runtime,
            &input,
            &producer,
            &consumer,
            &consumer,
            900,
            &files
        )
        .is_ok());
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &consumer,
                &consumer,
                100,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &stage(0, 2),
                &consumer,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &stage(1, 1),
                &consumer,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &consumer,
                &consumer,
                900,
                &BTreeMap::new(),
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let wrong = BTreeMap::from([(
            PathBuf::from("item-0/value.hi"),
            WorldOutputFile {
                package_relation: Default::default(),
                offered_package: None,
                dependency_base: Default::default(),
                bytes: Arc::clone(&files[Path::new("item-0/value.hi")].bytes),
                sha256: [6; 32],
            },
        )]);
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &consumer,
                &consumer,
                900,
                &wrong,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let later = stage(3, 5);
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &consumer,
                &later,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let mut selected_consumer = consumer.clone();
        selected_consumer.runtime_inputs.push(input.clone());
        assert!(link_world_prior_input(
            WorldStageInputRole::Runtime,
            &input,
            &producer,
            &selected_consumer,
            &later,
            900,
            &files
        )
        .is_ok());
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Compiler,
                &input,
                &producer,
                &selected_consumer,
                &later,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let mut compiler_only_consumer = consumer.clone();
        compiler_only_consumer.compiler_inputs.push(input.clone());
        assert!(link_world_prior_input(
            WorldStageInputRole::Compiler,
            &input,
            &producer,
            &compiler_only_consumer,
            &later,
            900,
            &files
        )
        .is_ok());
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &compiler_only_consumer,
                &later,
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        for changed in [0, 1, 2, 3] {
            let mut altered = selected_consumer.clone();
            let reference = &mut altered.runtime_inputs[0];
            match changed {
                0 => {
                    let ParsedWorldInputSource::PriorStage { interface, .. } =
                        &mut reference.source
                    else {
                        unreachable!()
                    };
                    interface[0] ^= 1;
                }
                1 => reference.defining_scope += 1,
                2 => reference.session_var += 1,
                _ => reference.generation += 1,
            }
            assert_response_rejection(
                link_world_prior_input(
                    WorldStageInputRole::Runtime,
                    &input,
                    &producer,
                    &altered,
                    &later,
                    900,
                    &files,
                ),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        assert_response_rejection(
            link_world_prior_input(
                WorldStageInputRole::Runtime,
                &input,
                &producer,
                &consumer,
                &stage(0, 0),
                900,
                &files,
            ),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let Value::Array(fields) = &packet else {
            unreachable!()
        };
        let mut old = fields.clone();
        old.remove(0);
        assert_response_rejection(
            WorldInputRef::decode(&world_array(old)),
            CompilerResponseRejection::Malformed,
        );
        for origin in [
            world_array(vec![integer(3)]),
            world_array(vec![integer(1), integer(0)]),
            world_array(vec![integer(0), integer(0)]),
            world_array(vec![]),
        ] {
            let mut changed = fields.clone();
            changed[0] = origin;
            assert_response_rejection(
                WorldInputRef::decode(&world_array(changed)),
                CompilerResponseRejection::Malformed,
            );
        }
        for bad_seal in [world_blob([5; 31]), world_blob([5; 33])] {
            let mut changed = fields.clone();
            changed[6] = bad_seal;
            assert_response_rejection(
                WorldInputRef::decode(&world_array(changed)),
                CompilerResponseRejection::Malformed,
            );
        }
        let mut as_base = fields.clone();
        as_base[0] = world_array(vec![integer(0)]);
        let error = assert_response_rejection(
            WorldInputRef::decode(&world_array(as_base)),
            CompilerResponseRejection::Malformed,
        );
        let failure = error.response_failure().unwrap();
        assert!(failure
            .cause()
            .get_ref()
            .is_some_and(|cause| cause.is::<cid::Error>()));
        let a = (
            WorldCellInputOrigin::PriorStage {
                producer: 0,
                consumer: 2,
            },
            "x",
        );
        let b = (
            WorldCellInputOrigin::PriorStage {
                producer: 0,
                consumer: 4,
            },
            "x",
        );
        let c = (WorldCellInputOrigin::BaseWorld, "x");
        let mut seen = std::collections::BTreeSet::from([a]);
        assert!(seen.insert(b));
        assert!(seen.insert(c));
        assert!(!seen.insert(a));
    }

    #[test]
    fn stage_selected_refs_bind_attribution_and_preserve_exact_normalized_identity() {
        use ciborium::value::Value;
        let integer = |value: u64| Value::Integer(value.into());
        let input = |origin, alias: &str, id, seal| {
            WorldInputRef::decode(&world_array(vec![
                origin,
                world_text(alias),
                world_array(vec![
                    world_text("main"),
                    world_text("Value"),
                    world_text("value"),
                    world_text(alias),
                    world_array(vec![integer(0)]),
                ]),
                integer(id),
                integer(900),
                integer(7),
                world_blob(
                    cid::Cid::new_v1(
                        0x71,
                        cid::multihash::Multihash::<64>::wrap(0x12, &[seal; 32]).unwrap(),
                    )
                    .to_bytes(),
                ),
            ]))
            .unwrap()
        };
        let base = input(world_array(vec![integer(0)]), "x", 71, 5);
        let operand = input(world_array(vec![integer(2)]), "input", 72, 6);
        let identities = [0, 1].map(|ordinal| WorldCellStageIdentity::Declaration {
            ordinal,
            owner: crate::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: format!("Tidepool.Session.Lib.G{}", ordinal + 7),
            },
        });
        // Pure normalized framing DATA. Native/runtime authority is established
        // only by the real preparation and checked-item consumers.
        let hash = |selections: [Vec<WorldInputRef>; 2]| {
            let mut digest = blake3::Hasher::new();
            let mut frame = |bytes: &[u8]| {
                digest.update(&(bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
            };
            for (ordinal, mut refs) in selections.into_iter().enumerate() {
                refs.sort_unstable();
                frame_world_stage_selection(
                    &identities[ordinal],
                    &[ordinal],
                    refs.iter().map(WorldInputRef::view),
                    &mut frame,
                );
            }
            *digest.finalize().as_bytes()
        };
        let roles_hash = |compiler: &[WorldInputRef], runtime: &[WorldInputRef]| {
            let mut digest = blake3::Hasher::new();
            frame_world_stage_inputs(
                &identities[0],
                &[0],
                compiler.iter().map(WorldInputRef::view),
                runtime.iter().map(WorldInputRef::view),
                &mut |bytes| {
                    digest.update(&(bytes.len() as u64).to_le_bytes());
                    digest.update(bytes);
                },
            );
            *digest.finalize().as_bytes()
        };
        let compiler_only = roles_hash(std::slice::from_ref(&base), &[]);
        assert_ne!(
            compiler_only,
            roles_hash(&[], std::slice::from_ref(&base)),
            "TYPE selection cannot substitute for runtime demand"
        );
        assert_ne!(
            compiler_only,
            roles_hash(&[], &[]),
            "omitted compiler refs change the certificate"
        );
        assert_ne!(
            compiler_only,
            roles_hash(&[base.clone(), operand.clone()], &[]),
            "extra compiler refs change the certificate"
        );
        assert_ne!(
            compiler_only,
            roles_hash(std::slice::from_ref(&base), std::slice::from_ref(&base)),
            "additional runtime demand changes the certificate"
        );
        let original = hash([vec![base.clone()], vec![operand.clone()]]);
        assert_ne!(
            original,
            hash([vec![operand.clone()], vec![base.clone()]]),
            "an identical whole-cell union cannot replace stage ownership"
        );
        assert_eq!(
            hash([vec![base.clone(), operand.clone()], vec![]]),
            hash([vec![operand.clone(), base.clone()], vec![]]),
            "normalization order does not change the exact selected facts"
        );
        for changed in [0, 1, 2, 3, 4] {
            let mut different = base.clone();
            match changed {
                0 => {
                    let ParsedWorldInputSource::BaseWorld(seal) = &mut different.source else {
                        unreachable!()
                    };
                    seal.encoded[0] ^= 1;
                }
                1 => different.defining_scope += 1,
                2 => different.session_var += 1,
                3 => different.generation += 1,
                _ => different.symbol.module.push('X'),
            }
            assert_ne!(original, hash([vec![different], vec![operand.clone()]]));
        }
        let repeated = hash([vec![base.clone()], vec![base.clone()]]);
        assert_ne!(
            repeated,
            hash([vec![base], vec![]]),
            "a legitimate repeated base reference remains attributed to both stages"
        );
    }

    #[test]
    fn private_generated_source_checks_its_receipt_and_counts_each_byte_once() {
        use crate::host_work::{HostWorkCounter, HostWorkObservation};
        let source = "π = 7\n";
        let digest = Sha256::digest(source.as_bytes()).into();
        let capture = |body: &str| {
            let work = HostWorkObservation::new();
            let result = work.scope(|| WorldOutputFile::from_private_source(body, digest));
            assert_eq!(
                work.snapshot()
                    .get(HostWorkCounter::SemanticDigestInputByte),
                body.len() as u64
            );
            result
        };
        let file = capture(source).unwrap();
        assert_eq!(file.bytes().as_ref(), source.as_bytes());
        assert_eq!(*file.sha256(), digest);
        assert_response_rejection(
            capture("π = 8\n"),
            CompilerResponseRejection::ProvenanceMismatch,
        );
    }

    #[test]
    fn full_language_stage_table_refuses_crossed_ownership_and_incomplete_coverage() {
        fn world_integer(value: u64) -> ciborium::value::Value {
            ciborium::value::Value::Integer(value.into())
        }
        use crate::checked_cell::CheckedPlannedCellSlot as Slot;
        use ciborium::value::Value;
        use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};
        let slots = [
            Slot::Prologue { declaration: 7 },
            Slot::Declaration { declaration: 8 },
        ];
        let mut manifest = BTreeMap::new();
        let stage =
            |ordinal: u64, kind: &str, module: &str, manifest: &mut BTreeMap<PathBuf, [u8; 32]>| {
                let mut refs: Vec<_> = [
                    "world-source.cbor",
                    "module-product-manifest.cbor",
                    "certified-products.cbor",
                    "module-product-pack.cbor",
                ]
                .into_iter()
                .map(|name| {
                    let path = format!("stage-{ordinal}/{name}");
                    if name != "module-product-pack.cbor" {
                        manifest.insert(PathBuf::from(&path), [ordinal as u8 + 1; 32]);
                    }
                    world_array(vec![
                        world_text(&path),
                        Value::Bytes(vec![ordinal as u8 + 1; 32]),
                    ])
                })
                .collect();
                let source = format!("stage-{ordinal}/{module}.hs");
                manifest.insert(PathBuf::from(&source), [ordinal as u8 + 1; 32]);
                refs.push(world_array(vec![world_text(&source), world_integer(23)]));
                world_array(vec![
                    world_array(vec![
                        world_text(kind),
                        world_integer(ordinal),
                        world_text("main"),
                        world_text(module),
                    ]),
                    world_array(vec![world_integer(ordinal)]),
                    world_array(refs),
                    world_array(vec![]),
                    world_array(vec![]),
                    world_array(vec![]),
                ])
            };
        let rows = vec![
            stage(0, "prologue", "Tidepool.Session.Lib.G7", &mut manifest),
            stage(1, "declaration", "Tidepool.Session.Lib.G8", &mut manifest),
        ];
        let decode = |rows: Vec<Value>, manifest: &BTreeMap<PathBuf, [u8; 32]>| {
            decode_world_stages(
                &world_array(rows),
                &slots,
                &[],
                manifest,
                &InventoryOperation::new(Default::default()),
            )
        };
        let decoded = decode(rows.clone(), &manifest).unwrap();
        let source = format!("{}λ{}", "x".repeat(22), "y".repeat(22));
        assert!(decoded[0].outputs.checked_source(&source).is_none());
        assert!(decoded[1].outputs.checked_source(&source).is_none());
        let source = format!("{}λ{}", "x".repeat(21), "y".repeat(23));
        assert_eq!(
            decoded[0].outputs.checked_source(&source),
            Some(&source[..23])
        );
        assert_eq!(
            decoded[1].outputs.checked_source(&source),
            Some(&source[23..])
        );
        for namespace in ["stage-999", "stage-00"] {
            let mut outside = manifest.clone();
            let digest = [42; 32];
            outside.insert(
                PathBuf::from(namespace).join(format!("{}.finalized.core", world_hex(&digest))),
                digest,
            );
            assert_response_rejection(
                decode(rows.clone(), &outside),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        let row_seal = |byte| {
            cid::Cid::new_v1(
                0x71,
                cid::multihash::Multihash::<64>::wrap(0x12, &[byte; 32]).unwrap(),
            )
            .to_bytes()
        };
        let base = world_array(vec![
            world_array(vec![world_integer(0)]),
            world_text("x"),
            world_array(vec![
                world_text("main"),
                world_text("Value"),
                world_text("value"),
                world_text("x"),
                world_array(vec![world_integer(0)]),
            ]),
            world_integer(71),
            world_integer(900),
            world_integer(7),
            world_blob(row_seal(5)),
        ]);
        let mut repeated = rows.clone();
        for row in &mut repeated {
            let Value::Array(fields) = row else {
                unreachable!()
            };
            fields[4] = world_array(vec![base.clone()]);
        }
        let repeated = decode(repeated, &manifest).unwrap();
        assert_eq!(
            repeated[0].runtime_inputs, repeated[1].runtime_inputs,
            "a base reference may be selected independently by distinct stages"
        );
        let mut separate = rows.clone();
        let Value::Array(fields) = &mut separate[0] else {
            unreachable!()
        };
        fields[4] = world_array(vec![base.clone()]);
        let separate = decode(separate, &manifest).unwrap();
        assert_eq!(separate[0].runtime_inputs.len(), 1);
        assert!(
            separate[1].runtime_inputs.is_empty(),
            "the whole-cell union is not a later stage selection"
        );
        for role_index in [3, 4] {
            for (index, mut duplicate) in [base.clone(), base.clone()].into_iter().enumerate() {
                if index == 1 {
                    let Value::Array(fields) = &mut duplicate else {
                        unreachable!()
                    };
                    fields[6] = world_blob(row_seal(9));
                }
                let mut changed = rows.clone();
                let Value::Array(fields) = &mut changed[0] else {
                    unreachable!()
                };
                fields[role_index] = world_array(vec![base.clone(), duplicate]);
                assert_response_rejection(
                    decode(changed, &manifest),
                    CompilerResponseRejection::ProvenanceMismatch,
                );
            }
        }
        let checked = decode(rows.clone(), &manifest).unwrap();
        assert_eq!(checked[0].ordinals(), &[0]);
        assert_eq!(checked[0].index(), 0);
        assert_eq!(checked[1].index(), 1);
        assert!(
            matches!(checked[1].identity(), WorldCellStageIdentity::Declaration { ordinal: 1, owner } if owner.module == "Tidepool.Session.Lib.G8")
        );
        assert!(checked[0].contains_output(Path::new("stage-0/dependencies.cbor")));
        assert!(!checked[0].contains_output(Path::new("stage-1/dependencies.cbor")));
        assert!(!checked[0].contains_output(Path::new("stage-01/dependencies.cbor")));
        for unowned in ["stage-0/module-product-pack.cbor", "item-0/value.hi"] {
            let mut extra = manifest.clone();
            extra.insert(unowned.into(), [1; 32]);
            assert_response_rejection(
                decode(rows.clone(), &extra),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        let mut old_rows = rows.clone();
        let Value::Array(old_fields) = &mut old_rows[0] else {
            unreachable!()
        };
        old_fields.pop();
        assert_response_rejection(
            decode(old_rows, &manifest),
            CompilerResponseRejection::Malformed,
        );
        assert_response_rejection(
            decode(vec![], &manifest),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            decode(rows[..1].to_vec(), &manifest),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            decode(vec![rows[1].clone(), rows[0].clone()], &manifest),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        assert_response_rejection(
            decode(vec![rows[0].clone(), rows[0].clone()], &manifest),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let mut corrupt = manifest.clone();
        corrupt.insert(
            PathBuf::from("stage-0/module-product-manifest.cbor"),
            [99; 32],
        );
        assert_response_rejection(
            decode(rows.clone(), &corrupt),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        corrupt.remove(Path::new("stage-0/module-product-manifest.cbor"));
        assert_response_rejection(
            decode(rows.clone(), &corrupt),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        // Every field remains independently checked against the actual slot,
        // its original kind and the exact namespace, rather than just a seal.
        for (field, replacement) in [
            (
                0,
                world_array(vec![
                    world_text("declaration"),
                    world_integer(0),
                    world_text("main"),
                    world_text("Tidepool.Session.Lib.G7"),
                ]),
            ),
            (
                0,
                world_array(vec![
                    world_text("prologue"),
                    world_integer(0),
                    world_text("other-unit"),
                    world_text("Tidepool.Session.Lib.G7"),
                ]),
            ),
            (
                0,
                world_array(vec![
                    world_text("prologue"),
                    world_integer(0),
                    world_text("main"),
                    world_text("Tidepool.Session.Lib.G8"),
                ]),
            ),
            (1, world_array(vec![world_integer(0), world_integer(1)])),
            (
                2,
                match &rows[1] {
                    Value::Array(fields) => fields[2].clone(),
                    _ => unreachable!(),
                },
            ),
        ] {
            let mut changed = rows.clone();
            let Value::Array(fields) = &mut changed[0] else {
                unreachable!()
            };
            fields[field] = replacement;
            assert_response_rejection(
                decode(changed, &manifest),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        let exhausted = InventoryOperation::new(InventoryDecodeLimits {
            max_work: 0,
            ..Default::default()
        });
        assert!(matches!(
            decode_world_stages(&world_array(rows), &slots, &[], &manifest, &exhausted),
            Err(CompileError::CompilerEvidence(error)) if matches!(*error,
                crate::certified_products::CertificationError::Product(
                    tidepool_repr::execution_schema::ParseError::LimitExceeded("work")
                )
            )
        ));
        assert_response_rejection(
            WorldCellStageIdentity::decode(&world_text("exec")),
            CompilerResponseRejection::Malformed,
        );
        assert_response_rejection(
            WorldCellStageIdentity::decode(&world_array(vec![
                world_text("exec"),
                world_text("bad digest"),
            ])),
            CompilerResponseRejection::Malformed,
        );
        assert_response_rejection(
            WorldCellStageIdentity::decode(&world_array(vec![
                world_text("future-stage"),
                world_integer(0),
                world_text("main"),
                world_text("Tidepool.Session.Lib.G7"),
            ])),
            CompilerResponseRejection::Malformed,
        );
    }

    #[test]
    fn world_selected_source_receipt_reuses_only_matching_slot_evidence() {
        use crate::declaration_context::WorldDependencyBase;
        use ciborium::value::Value;
        use serde_json::json;
        use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};

        let domain = sources(b"first", b"second");
        let operation = InventoryOperation::new(Default::default());
        let directory = WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
        let namespace = Path::new("stage-0");
        std::fs::create_dir(directory.owner.path().join(namespace)).unwrap();
        let document = json!({
            "version":4, "cache_safe":true, "selection_complete":true,
            "sources":[{"path":"0/Module.hs","sha256":world_hex(&world_digest(b"first"))}],
            "modules":[{"unit":"main","module":"Module","boot":false,"source":"0/Module.hs",
                "imports":[{"qualifier":"none","module":"Missing","boot":false,"selected":null}],"product":"interface_only"}],
            "resolutions":[
                {"qualifier":"none","module":"Module","boot":false,"selected":"0/Module.hs","candidates":[]},
                {"qualifier":"none","module":"Missing","boot":false,"selected":null,
                    "candidates":[]}
            ],
            "packages":["Missing"]
        });
        let acquire = |doc: &serde_json::Value, offer: Option<&WorldFileOffer>| {
            let bytes = serde_json::to_vec(doc).unwrap();
            let digest = world_digest(&bytes);
            let path = namespace.join(format!("{}.selected.cbor", world_hex(&digest)));
            let physical = directory.owner.path().join(&path);
            if offer.is_none() {
                std::fs::write(&physical, &bytes).unwrap();
            } else {
                assert!(!physical.exists());
            }
            let mut files = BTreeMap::new();
            let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
            capture_world_output(
                &directory,
                path.clone(),
                digest,
                offer.map(|pin| (pin, bytes.len() as u64)),
                &mut files,
                &mut validation,
            )
            .unwrap();
            let descriptor = world_array(vec![
                world_text("TPCWSELECT2"),
                world_blob(digest),
                Value::Integer((bytes.len() as u64).into()),
                world_blob(domain.seal()),
            ]);
            (descriptor, BTreeMap::from([(path, digest)]), files)
        };
        let (descriptor, common, cold) = acquire(&document, None);
        let parse = |desc: &Value,
                     files: &BTreeMap<PathBuf, WorldOutputFile>,
                     domain: &CapturedCompilerSources| {
            WorldDependencyBase::resolve_selected(
                desc, namespace, 64, &common, files, domain, &operation,
            )
        };
        let start = operation.work_usage().unwrap().0;
        let parsed = parse(&descriptor, &cold, &domain).unwrap();
        let work = operation.work_usage().unwrap().0 - start;
        assert!(!parsed.matches_fresh_domain(&domain));
        let selected = parsed.selected_evidence(&domain).unwrap();
        assert_eq!(selected.sources[0].path, Path::new("0/Module.hs"));
        assert!(selected.resolutions.iter().all(|r| r.candidates.is_empty()));
        let (name, file) = cold.first_key_value().unwrap();
        let allowance = file.offer_cost() + parsed.retention_cost();
        let offer = WorldFileOffer::from_stage(namespace, &cold, &[], allowance);
        let limited = WorldFileOffer::from_stage(namespace, &cold, &[], allowance - 1);
        assert!(limited.0[file.sha256()].dependency_base.get().is_none());
        std::fs::remove_file(directory.owner.path().join(name)).unwrap();
        let (_, _, hot) = acquire(&document, Some(&offer));
        let start = operation.work_usage().unwrap().0;
        let reused = parse(&descriptor, &hot, &domain).unwrap();
        assert_eq!(operation.work_usage().unwrap().0 - start, work);
        assert!(Arc::ptr_eq(&parsed, &reused));
        let changed = sources(b"changed", b"second");
        assert!(reused.selected_evidence(&changed).is_err());
        assert!(parse(&descriptor, &hot, &changed).is_err());
        assert!(parse(&descriptor, &BTreeMap::new(), &domain).is_err());
        assert!(parse(&world_text("legacy JSON"), &hot, &domain).is_err());
        assert!(WorldDependencyBase::resolve_selected(
            &descriptor,
            Path::new("stage-1"),
            64,
            &common,
            &hot,
            &domain,
            &operation
        )
        .is_err());
        assert!(WorldDependencyBase::resolve_selected(
            &descriptor,
            namespace,
            usize::MAX,
            &common,
            &hot,
            &domain,
            &operation
        )
        .is_err());
        let exhausted = InventoryOperation::new(InventoryDecodeLimits {
            max_work: 0,
            ..Default::default()
        });
        assert!(WorldDependencyBase::resolve_selected(
            &descriptor,
            namespace,
            64,
            &common,
            &hot,
            &domain,
            &exhausted
        )
        .is_err());
        for (slot, replacement) in [
            (0, world_text("TPCWSELECT1")),
            (1, world_blob([4; 32])),
            (2, Value::Integer(1u64.into())),
            (3, world_blob([5; 32])),
        ] {
            let mut fields = descriptor.as_array().unwrap().to_vec();
            fields[slot] = replacement;
            assert!(parse(&world_array(fields), &hot, &domain).is_err());
        }
        // Give each forged search its own correct file seal and current
        // descriptor. These refusals depend on the decoded row contents.
        for (pointer, replacement) in [
            ("/cache_safe", json!(false)),
            ("/selection_complete", json!(false)),
            ("/modules/0/source", json!("@generated-source")),
            ("/modules/0/imports/0/selected", json!("@generated-source")),
            ("/sources/0/path", json!("2/Module.hs")),
            (
                "/sources/0/sha256",
                json!(world_hex(&world_digest(b"second"))),
            ),
            ("/resolutions/0/selected", json!("1/Module.hs")),
            ("/resolutions/0/selected", json!(null)),
            ("/resolutions/0/selected", json!("0/./Module.hs")),
            ("/resolutions/0/qualifier", json!("this:other")),
            ("/resolutions/0/qualifier", json!("other:external")),
            ("/resolutions/1/module", json!("Module")),
            ("/resolutions/1/candidates", json!(["0/Missing.hs"])),
        ] {
            let mut forged = document.clone();
            *forged.pointer_mut(pointer).unwrap() = replacement;
            let (desc, named, files) = acquire(&forged, None);
            assert!(
                WorldDependencyBase::resolve_selected(
                    &desc, namespace, 64, &named, &files, &domain, &operation
                )
                .is_err(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn world_dependency_descriptor_checks_the_full_captured_search() {
        use crate::cache::CompletedSourceEvidence;
        use crate::declaration_context::WorldDependencyDescriptor;
        use ciborium::value::Value;
        use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};

        let domain = sources(b"first", b"second");
        let operation = InventoryOperation::new(Default::default());
        let base = serde_json::to_vec(&serde_json::json!({
            "version":4, "cache_safe":false, "selection_complete":false,
            "sources":[{"path":"0/Module.hs","sha256":world_hex(&world_digest(b"first"))}],
            "modules":[{"unit":"main","module":"Module","boot":false,"source":"0/Module.hs","imports":[],"product":"ready"}],
            "resolutions":[
                {"qualifier":"none","module":"Module","boot":false,"selected":"0/Module.hs","candidates":[]},
                {"qualifier":"none","module":"Missing","boot":false,"selected":null,"candidates":[]}
            ],
            "packages":["Missing"]
        })).unwrap();
        let file = WorldOutputFile {
            sha256: world_digest(&base),
            bytes: Arc::from(base),
            package_relation: Default::default(),
            offered_package: None,
            dependency_base: Default::default(),
        };
        let target = serde_json::to_vec(&serde_json::json!({
            "version":4, "cache_safe":false, "selection_complete":false,
            "sources":[{"path":"@generated-source","sha256":world_hex(&world_digest(b"target"))}],
            "modules":[{"unit":"main","module":"Target","boot":false,"source":"@generated-source",
                "imports":[{"qualifier":"none","module":"Module","boot":false,"selected":"0/Module.hs"}],"product":"ready"}],
            "resolutions":[], "packages":[]
        })).unwrap();
        let stage = |source: u64, module: u64, target: &[u8]| {
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(
                &world_array(vec![
                    world_text("TPCWDEPS2"),
                    world_blob(file.sha256),
                    Value::Integer((file.bytes.len() as u64).into()),
                    Value::Integer(source.into()),
                    Value::Integer(module.into()),
                    world_blob(target),
                    world_blob(domain.seal()),
                ]),
                &mut bytes,
            )
            .unwrap();
            WorldDependencyDescriptor::decode(&bytes, &operation).unwrap()
        };
        let descriptor = || stage(1, 0, &target);
        let input = Path::new("/stage-0/Target.hs");
        let other_domain = sources(b"other", b"second");
        assert!(descriptor()
            .resolve(&file, input, &other_domain, &operation)
            .is_err());
        let start = operation.work_usage().unwrap().0;
        let observed = crate::host_work::HostWorkObservation::new();
        let hashed = || {
            observed
                .snapshot()
                .get(crate::host_work::HostWorkCounter::SemanticDigestInputByte)
        };
        let (evidence, base) = observed
            .scope(|| descriptor().resolve(&file, input, &domain, &operation))
            .unwrap();
        assert_eq!(hashed(), b"first".len() as u64);
        let work = operation.work_usage().unwrap().0 - start;
        assert!(base.selected_evidence(&domain).is_err());
        let receipt = home(0, b"first");
        observed
            .scope(|| {
                authenticate_module_receipt(
                    &receipt,
                    &domain,
                    &[7; 32],
                    ModuleReceiptUse::Requested,
                )
            })
            .unwrap();
        assert_eq!(hashed(), b"first".len() as u64);
        // Commit the altered body independently so each refusal has to
        // examine the actual candidate, even with the correct base seal.
        for (path, value) in [
            (
                "/resolutions/1/candidates",
                serde_json::json!(["0/Missing.hs"]),
            ),
            ("/resolutions/0/selected", serde_json::json!("1/Module.hs")),
            ("/resolutions/0/selected", serde_json::json!(null)),
            ("/resolutions/0/qualifier", serde_json::json!("this:other")),
            ("/resolutions/0/boot", serde_json::json!(true)),
            ("/resolutions/1/module", serde_json::json!("Module")),
            ("/sources/0/path", serde_json::json!("00/Module.hs")),
            ("/sources/0/path", serde_json::json!("1/../Missing.hs")),
            ("/sources/0/path", serde_json::json!("1//Missing.hs")),
            ("/sources/0/path", serde_json::json!("@generated-source")),
            ("/sources/0/path", serde_json::json!("1/Missing.hs")),
            (
                "/sources/0/sha256",
                serde_json::json!(world_hex(&world_digest(b"second"))),
            ),
            ("/modules/0/source", serde_json::json!("@generated-source")),
        ] {
            let mut document: serde_json::Value = serde_json::from_slice(file.bytes()).unwrap();
            *document.pointer_mut(path).unwrap() = value;
            let bytes = serde_json::to_vec(&document).unwrap();
            let altered = WorldOutputFile {
                sha256: world_digest(&bytes),
                bytes: Arc::from(bytes),
                package_relation: Default::default(),
                offered_package: None,
                dependency_base: Default::default(),
            };
            let mut changed = descriptor();
            changed.base_digest = *altered.sha256();
            changed.base_len = altered.bytes().len();
            if document["sources"][0]["path"] == "@generated-source" {
                assert!(changed
                    .diagnostic_sources(altered.bytes(), &domain, &operation)
                    .is_err());
            }
            let error = changed
                .resolve(&altered, input, &domain, &operation)
                .unwrap_err();
            if path.starts_with("/sources/") {
                use crate::cache::{DependencyEvidenceFailure, SourceWitnessFailure};
                use crate::certified_products::CertificationError;
                // Invalid source bytes cannot issue a pin. A valid base can
                // still fail the current target's independent unit check.
                assert!(altered.dependency_base.get().is_none());
                let CompileError::CompilerEvidence(error) = error else {
                    panic!("missing source failure for {path}")
                };
                let CertificationError::CompletedSourceEvidence {
                    input: actual,
                    failure,
                } = *error
                else {
                    panic!("missing source evidence for {path}")
                };
                assert_eq!(actual, input);
                let DependencyEvidenceFailure::Source { index, reason } = *failure else {
                    panic!("missing source row for {path}")
                };
                assert_eq!(index, 0);
                match path {
                    "/sources/0/sha256" => {
                        assert!(matches!(reason, SourceWitnessFailure::Changed { .. }))
                    }
                    _ if document["sources"][0]["path"] == "1/Missing.hs" => {
                        assert_eq!(reason, SourceWitnessFailure::Unavailable)
                    }
                    _ => assert_eq!(reason, SourceWitnessFailure::Malformed),
                }
            }
        }
        let namespace = Path::new("stage-0");
        let captured_files =
            BTreeMap::from([(namespace.join(descriptor().base_name()), file.clone())]);
        let cost = file.offer_cost() + base.retention_cost();
        let offered = WorldFileOffer::from_stage(namespace, &captured_files, &[], cost);
        let limited = WorldFileOffer::from_stage(namespace, &captured_files, &[], cost - 1);
        assert!(limited.0[file.sha256()].dependency_base.get().is_none());
        let next = || {
            descriptor()
                .resolve(&offered.0[file.sha256()], input, &domain, &operation)
                .unwrap()
        };
        let start = operation.work_usage().unwrap().0;
        let (again, pin) = observed.scope(&next);
        assert_eq!(operation.work_usage().unwrap().0 - start, work);
        assert!(Arc::ptr_eq(&base, &pin));
        assert!(again.belongs_to(&pin));
        let first_rows = evidence.view();
        let held_rows = again.view();
        assert!(std::ptr::eq(
            first_rows.sources.iter().next().unwrap(),
            held_rows.sources.iter().next().unwrap()
        ));
        assert!(std::ptr::eq(
            first_rows.modules.iter().nth(1).unwrap(),
            held_rows.modules.iter().nth(1).unwrap()
        ));
        assert!(std::ptr::eq(first_rows.resolutions, held_rows.resolutions));
        let document = evidence.clone().materialize();
        assert_eq!(
            serde_json::to_vec(&first_rows).unwrap(),
            serde_json::to_vec(&document).unwrap()
        );
        assert!(CompletedSourceEvidence::from_world(again, &other_domain, &pin, "target").is_err());
        assert_eq!(document.sources[0].path, Path::new("0/Module.hs"));
        assert_eq!(document.modules[0].module, "Target");
        assert_eq!(
            descriptor()
                .diagnostic_sources(file.bytes(), &domain, &operation)
                .unwrap(),
            document.sources
        );
        let mut corrupt = file.bytes().to_vec();
        corrupt[0] ^= 1;
        assert!(descriptor()
            .diagnostic_sources(&corrupt, &domain, &operation)
            .is_err());
        let checked = observed
            .scope(|| CompletedSourceEvidence::from_world(evidence, &domain, &base, "target"))
            .unwrap();
        assert_eq!(hashed(), b"first".len() as u64);
        checked.revalidate("target").unwrap();
        assert!(checked.revalidate("changed").is_err());
        // The held proof covers only the immutable rows. Compare stage
        // mutations with a cold admission over the same physical bytes.
        let admit = |file: &WorldOutputFile, descriptor: WorldDependencyDescriptor| {
            let (delta, base) = descriptor
                .resolve(file, input, &domain, &operation)
                .unwrap();
            CompletedSourceEvidence::from_world(delta, &domain, &base, "target")
        };
        let held = &offered.0[file.sha256()];
        for source in 0..=1 {
            for module in 0..=1 {
                let rows = admit(held, stage(source, module, &target)).unwrap();
                let mut expected = document.clone();
                expected.sources.swap(1, source as usize);
                expected.modules.swap(0, module as usize);
                assert_eq!(
                    serde_json::to_vec(&rows).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
            }
        }
        for (source, module) in [(2, 0), (0, 2)] {
            assert!(stage(source, module, &target)
                .resolve(held, input, &domain, &operation)
                .is_err());
        }
        for (path, value) in [
            (
                "/sources/0/sha256",
                serde_json::json!(world_hex(&world_digest(b"stale"))),
            ),
            ("/modules/0/module", serde_json::json!("Module")),
            ("/modules/0/boot", serde_json::json!(true)),
            ("/modules/0/imports/0/selected", serde_json::json!(null)),
            ("/modules/0/imports/0/module", serde_json::json!("Missing")),
            (
                "/modules/0/imports/0/qualifier",
                serde_json::json!("this:main"),
            ),
        ] {
            let mut altered: serde_json::Value = serde_json::from_slice(&target).unwrap();
            *altered.pointer_mut(path).unwrap() = value;
            let bytes = serde_json::to_vec(&altered).unwrap();
            let cold = WorldOutputFile {
                dependency_base: Default::default(),
                ..file.clone()
            };
            let expected = admit(&cold, stage(0, 0, &bytes)).unwrap_err();
            assert_eq!(
                admit(held, stage(0, 0, &bytes)).unwrap_err(),
                expected,
                "{path}"
            );
        }
        let mut foreign: serde_json::Value = serde_json::from_slice(&target).unwrap();
        foreign["modules"][0]["unit"] = "other".into();
        assert!(stage(0, 0, &serde_json::to_vec(&foreign).unwrap())
            .resolve(held, input, &domain, &operation)
            .is_err());
        let mut shadow = next().0;
        shadow.base_mut().resolutions[1]
            .candidates
            .push(PathBuf::from("1/Module.hs"));
        assert!(CompletedSourceEvidence::from_world(shadow, &domain, &pin, "target").is_err());
        let mut alias = next().0;
        alias.base_mut().resolutions[0].selected = Some("0/./Module.hs".into());
        assert!(CompletedSourceEvidence::from_world(alias, &domain, &pin, "target").is_err());
        let mut alias = next().0;
        alias.base_mut().sources[0].path = "0//Module.hs".into();
        assert!(CompletedSourceEvidence::from_world(alias, &domain, &pin, "target").is_err());
        let mut changed = next().0;
        changed.base_mut().sources[0].sha256 = world_hex(&world_digest(b"second"));
        assert!(CompletedSourceEvidence::from_world(changed, &domain, &pin, "target").is_err());
        let exhausted = InventoryOperation::new(InventoryDecodeLimits {
            max_work: 0,
            ..Default::default()
        });
        assert!(descriptor()
            .resolve(&file, input, &domain, &exhausted)
            .is_err());
        let restored = sources(b"first", b"second");
        let (reissued, restored_pin) = descriptor()
            .resolve(&file, input, &restored, &operation)
            .unwrap();
        assert!(Arc::ptr_eq(&base, &restored_pin));
        CompletedSourceEvidence::from_world(reissued, &restored, &restored_pin, "target").unwrap();
    }

    #[test]
    fn world_failure_retains_generated_fresh_and_selected_sources_from_held_outputs() {
        use crate::artifacts::{compiler_scratch_directory, CompilerDiagnosticCapture};
        use ciborium::value::Value;
        use serde_json::json;
        let domain = Arc::new(captured_roots([
            &[("Fresh.hs", b"fresh")],
            &[("Selected.hs", b"selected")],
        ]));
        let evidence = |selected: bool, module: &str, path: &str, body: &[u8]| {
            serde_json::to_vec(&json!({
                "version":4, "cache_safe":selected, "selection_complete":selected,
                "sources":[{"path":path,"sha256":world_hex(&world_digest(body))}],
                "modules":[{"unit":"main","module":module,"boot":false,"source":path,"imports":[],
                  "product":if selected {"interface_only"} else {"ready"}}],
                "resolutions":[], "packages":[]
            }))
            .unwrap()
        };
        let fresh = evidence(false, "Fresh", "0/Fresh.hs", b"fresh");
        let selected = evidence(true, "Selected", "1/Selected.hs", b"selected");
        let target = evidence(false, "Target", "@generated-source", b"generated");
        let namespace = Path::new("stage-0");
        let selected_name = format!("{}.selected.cbor", world_hex(&world_digest(&selected)));
        let base_name = format!("{}.dependencies.cbor", world_hex(&world_digest(&fresh)));
        let offer = {
            let output =
                WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
            std::fs::create_dir(output.owner.path().join(namespace)).unwrap();
            let mut files = BTreeMap::new();
            let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
            for (name, body) in [(&base_name, &fresh), (&selected_name, &selected)] {
                let path = namespace.join(name);
                std::fs::write(output.owner.path().join(&path), body).unwrap();
                capture_world_output(
                    &output,
                    path,
                    world_digest(body),
                    None,
                    &mut files,
                    &mut validation,
                )
                .unwrap();
            }
            WorldFileOffer::from_stage(namespace, &files, &[], 1 << 20)
        };
        let digest = |bytes: &[u8]| world_blob(world_digest(bytes));
        let count = |n: usize| Value::Integer((n as u64).into());
        let descriptor = world_bytes(&world_array(vec![
            world_text("TPCWDEPS2"),
            digest(&fresh),
            count(fresh.len()),
            count(1),
            count(1),
            world_blob(target),
            world_blob(domain.seal()),
        ]))
        .unwrap();
        let mut header = vec![Value::Null; 12];
        header[0] = world_text("TPCWSOURCE8");
        header[5] = world_array(vec![world_text("stage-0/Target.hs"), digest(b"generated")]);
        header[6] = world_array(vec![
            world_text("stage-0/dependencies.cbor"),
            digest(&descriptor),
        ]);
        let claim = world_array(vec![
            world_text("main"),
            world_text("Selected"),
            world_text(&"a".repeat(64)),
            world_text(&"b".repeat(64)),
            world_text(&world_hex(&world_digest(b"selected"))),
        ]);
        header[9] = world_array(vec![
            world_array(vec![claim]),
            world_array(vec![
                world_text("TPCWSELECT2"),
                digest(&selected),
                count(selected.len()),
                world_blob(domain.seal()),
            ]),
        ]);
        header[10] = world_blob(domain.seal());

        let capture = |damaged: bool| {
            let owner = compiler_scratch_directory().unwrap();
            let root = owner.path();
            let command = tidepool_extract_cmd::ExtractCmd::with_bin(
                tidepool_extract_cmd::ResolvedExtractBin::assume_resolved("/diagnostic/compiler"),
            );
            let diagnostic =
                CompilerDiagnosticCapture::start(root, &command).with_world_inputs(&offer, &domain);
            let directory = root.join(namespace);
            std::fs::create_dir(&directory).unwrap();
            std::fs::write(
                directory.join("world-source.cbor"),
                world_bytes(&world_array(header.clone())).unwrap(),
            )
            .unwrap();
            std::fs::write(directory.join("dependencies.cbor"), &descriptor).unwrap();
            std::fs::write(directory.join("Target.hs"), b"generated").unwrap();
            if damaged {
                // A physically present bad member must not fall back to a valid held body.
                std::fs::write(directory.join(&selected_name), b"damaged").unwrap();
            }
            diagnostic.completed(root, &command, false, b"failed after source receipt");
            let manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(root.join("consumed-sources.json")).unwrap())
                    .unwrap();
            assert_eq!(manifest["complete"], !damaged, "{manifest}");
            assert_eq!(manifest["inventories_discovered"], 1);
            if damaged {
                assert!(!manifest["issues"].as_array().unwrap().is_empty());
            } else {
                let rows = manifest["sources"].as_array().unwrap();
                assert_eq!(rows.len(), 3);
                for (path, body) in [
                    (PathBuf::from("0/Fresh.hs"), "fresh"),
                    (PathBuf::from("1/Selected.hs"), "selected"),
                    (directory.join("Target.hs"), "generated"),
                ] {
                    let row = rows
                        .iter()
                        .find(|row| row["original_path"] == json!(path))
                        .unwrap();
                    assert_eq!(row["status"], "matching");
                    assert_eq!(
                        std::fs::read(root.join(row["retained_path"].as_str().unwrap())).unwrap(),
                        body.as_bytes()
                    );
                }
            }
        };
        capture(false);
        capture(true);
    }

    #[test]
    fn captured_source_coordinates_require_canonical_slots_and_exact_precedence() {
        let captured = sources(b"first", b"second");
        assert_eq!(
            captured.lookup_module("Module", false, |_| Ok(())).unwrap(),
            Some((0, Path::new("Module.hs")))
        );
        assert_eq!(
            captured.source_body(Path::new("1/Module.hs")).unwrap(),
            b"second"
        );
        for path in [
            "/retired/root-0/Module.hs",
            "00/Module.hs",
            "0//Module.hs",
            "0/./Module.hs",
            "2/Module.hs",
            "0/../escape.hs",
            "0/",
            "0/a\0b",
        ] {
            assert!(captured.coordinate(Path::new(path)).is_err(), "{path}");
        }
        assert!(captured
            .require_absent_at(0, Path::new("Module.hs"))
            .is_err());
        assert!(captured
            .require_absent_at(0, Path::new("Module.hs/Missing.hs"))
            .is_err());
        captured
            .require_absent_at(0, Path::new("Missing.hs"))
            .unwrap();
    }

    #[test]
    fn world_search_follows_the_regular_winner_for_boot_inspection_and_negative_evidence() {
        use crate::cache::{ImportQualifier, ResolutionEvidence};
        use tidepool_repr::execution_schema::InventoryOperation;
        let first: &[(&str, &[u8])] = &[
            ("A.B.hs", b"flat"),
            ("N.lhs", b"lit"),
            ("Ω.hs", b"ordinary"),
            ("Ω.hs-boot", b"boot"),
            ("D.hs/Unrelated.hs", b"directory"),
            ("E", b"file"),
        ];
        let sources = captured_roots([
            first,
            &[
                ("A/B.hs", b"nested"),
                ("N.hs", b"late"),
                ("N.hs-boot", b"wrong boot"),
                ("D.hs", b"hidden"),
                ("E/F.hs", b"blocked"),
            ],
        ]);
        let operation = InventoryOperation::new(Default::default());
        let search = |name: &str, boot, selected: Option<&str>| {
            let row = ResolutionEvidence {
                qualifier: ImportQualifier::Unqualified,
                module: name.to_owned(),
                boot,
                selected: selected.map(PathBuf::from),
                candidates: Vec::new(),
            };
            crate::execution_source::validate_world_search_order(
                &sources,
                &[row],
                false,
                &operation,
            )
        };
        search("N", false, Some("0/N.lhs")).unwrap();
        search("N", true, None).unwrap();
        assert!(search("N", true, Some("1/N.hs-boot")).is_err());
        search("Ω", true, Some("0/Ω.hs-boot")).unwrap();
        assert!(search("Ω", true, None).is_err());
        search("A.B", false, Some("1/A/B.hs")).unwrap();
        assert!(search("A.B", false, Some("0/A.B.hs")).is_err());
        let mut roots = vec![
            CapturedCompilerSourceRoot {
                manifest: SourceRootManifest::from_file_digests([]).unwrap(),
                bodies: BTreeMap::new(),
            };
            4097
        ];
        roots[0] = captured_root(first);
        let broad = CapturedCompilerSources::from_captured_roots(
            roots,
            Arc::from(&b"broad"[..]),
            Arc::new(()),
        )
        .unwrap();
        let first = [ResolutionEvidence {
            qualifier: ImportQualifier::Unqualified,
            module: "N".into(),
            boot: false,
            selected: Some("0/N.lhs".into()),
            candidates: vec![],
        }];
        let broad_search = |selected| {
            crate::execution_source::validate_world_search_order(
                &broad, &first, selected, &operation,
            )
        };
        assert_eq!(broad_search(false).unwrap(), "N.hs".len() + "N.lhs".len());
        assert!(broad_search(true).is_err());
        for (name, hidden) in [("D", "1/D.hs"), ("E.F", "1/E/F.hs")] {
            assert!(search(name, false, None).is_err());
            assert!(search(name, false, Some(hidden)).is_err());
            let package = WorldModuleReceipt {
                unit: "base".into(),
                module: name.into(),
                origin: WorldModuleOrigin::Package { profile: [7; 32] },
            };
            assert_response_rejection(
                authenticate_module_receipt(
                    &package,
                    &sources,
                    &[7; 32],
                    ModuleReceiptUse::Requested,
                ),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        let home = |root, path: &str, body: &[u8]| WorldModuleReceipt {
            unit: "main".into(),
            module: "A.B".into(),
            origin: WorldModuleOrigin::Home {
                root,
                path: path.into(),
                source_sha256: world_digest(body),
            },
        };
        authenticate_module_receipt(
            &home(1, "A/B.hs", b"nested"),
            &sources,
            &[0; 32],
            ModuleReceiptUse::Requested,
        )
        .unwrap();
        assert!(authenticate_module_receipt(
            &home(0, "A.B.hs", b"flat"),
            &sources,
            &[0; 32],
            ModuleReceiptUse::Defining
        )
        .is_err());
    }

    #[test]
    fn world_receipts_share_source_digests_across_reexports_and_direct_queries() {
        use crate::host_work::{HostWorkCounter, HostWorkObservation};
        use sha2::{Digest, Sha256};

        let facade = b"module Facade (value) where\nimport Module (value)\n";
        let definition = b"module Module where\nvalue = True\n";
        let changed = b"module Module where\nvalue = 1234\n";
        let domain = captured_roots([&[("Facade.hs", facade), ("Module.hs", definition)]]);
        let requested = WorldModuleReceipt {
            unit: "main".into(),
            module: "Facade".into(),
            origin: WorldModuleOrigin::Home {
                root: 0,
                path: "Facade.hs".into(),
                source_sha256: Sha256::digest(facade).into(),
            },
        };
        let defining = home(0, definition);
        let foreign = home(0, changed);
        let query = |sources: &CapturedCompilerSources, module: &WorldModuleReceipt| {
            authenticate_module_receipt(module, sources, &[7; 32], ModuleReceiptUse::Requested)
                .unwrap();
            authenticate_module_receipt(&defining, sources, &[7; 32], ModuleReceiptUse::Defining)
                .unwrap();
        };
        let work = HostWorkObservation::new();
        let hashed = || {
            work.snapshot()
                .get(HostWorkCounter::SemanticDigestInputByte)
        };
        work.scope(|| query(&domain, &requested));
        assert_eq!(hashed(), (facade.len() + definition.len()) as u64);
        let held = domain.clone();
        work.scope(|| {
            query(&held, &defining);
            query(&held, &requested);
            assert_response_rejection(
                authenticate_module_receipt(&foreign, &held, &[7; 32], ModuleReceiptUse::Defining),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        });
        assert_eq!(hashed(), (facade.len() + definition.len()) as u64);
    }

    #[test]
    fn world_receipt_refuses_later_source_even_with_its_correct_hash() {
        let a = b"module Module where\nvalue = (1 :: Int)\n";
        let b = b"module Module where\nvalue = True\n";
        let ab = sources(a, b);
        assert!(authenticate_module_receipt(
            &home(0, a),
            &ab,
            &[7; 32],
            ModuleReceiptUse::Requested
        )
        .is_ok());
        assert!(authenticate_module_receipt(
            &home(1, b),
            &ab,
            &[7; 32],
            ModuleReceiptUse::Requested
        )
        .is_err());
        let ba = sources(b, a);
        assert!(authenticate_module_receipt(
            &home(0, b),
            &ba,
            &[7; 32],
            ModuleReceiptUse::Requested
        )
        .is_ok());
        assert!(authenticate_module_receipt(
            &home(1, a),
            &ba,
            &[7; 32],
            ModuleReceiptUse::Requested
        )
        .is_err());
        assert_ne!(ab.seal(), ba.seal());
        let package = WorldModuleReceipt {
            unit: "base".into(),
            module: "Module".into(),
            origin: WorldModuleOrigin::Package { profile: [7; 32] },
        };
        assert!(
            authenticate_module_receipt(&package, &ab, &[7; 32], ModuleReceiptUse::Requested)
                .is_err()
        );
        // A package-qualified reexport may define a name in a different unit
        // despite a same-named home module in the captured search namespace.
        assert!(
            authenticate_module_receipt(&package, &ab, &[7; 32], ModuleReceiptUse::Defining)
                .is_ok()
        );
        assert!(
            authenticate_module_receipt(&package, &ab, &[8; 32], ModuleReceiptUse::Defining)
                .is_err()
        );
    }
    #[test]
    fn scope_change_rebuilds_cold_world_instead_of_emitting_foreign_successor() {
        let inputs = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
            None,
            VisibleWorldBindings::from_published_bindings(0, []).unwrap(),
            Arc::new(
                CapturedCompilerSources::from_captured_roots(
                    Vec::new(),
                    Arc::from([]),
                    Arc::new(()),
                )
                .unwrap(),
            ),
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap(),
        )
        .unwrap();
        let predecessor = Arc::new(CompilerWorld {
            restoration: inputs.prepare_for([3; 32], [4; 32]).unwrap(),
            realization: Arc::new(Mutex::new(None)),
            position: None,
        });
        let original_descriptor =
            observed_world_descriptor(&predecessor.restoration.descriptor).unwrap();
        let same = predecessor.project_bindings(0, [], None).unwrap();
        assert!(Arc::ptr_eq(&same.restoration, &predecessor.restoration));
        assert!(Arc::ptr_eq(&same.realization, &predecessor.realization));
        let next = same.project_bindings(1, [], None).unwrap();
        assert!(!Arc::ptr_eq(&next.realization, &same.realization));
        assert_eq!(
            observed_world_descriptor(&predecessor.restoration.descriptor).unwrap(),
            original_descriptor
        );
        assert_ne!(
            original_descriptor,
            observed_world_descriptor(&next.restoration.descriptor).unwrap()
        );
        assert!(next.restoration.successor.is_none());
        assert_eq!(predecessor.restoration.inputs.bindings.query_scope, 0);
        assert_eq!(next.restoration.inputs.bindings.query_scope, 1);
        assert_ne!(predecessor.logical_id(), next.logical_id());
        let descriptor = observed_world_descriptor(&next.restoration.descriptor).unwrap();
        assert_eq!(
            answer_text(&answer_array(&descriptor, 11).unwrap()[0]).unwrap(),
            "TPCWORLD"
        );
        assert_eq!(
            next.restoration.prepare_cold().unwrap().logical_id,
            next.restoration.logical_id
        );
    }

    #[test]
    fn operand_semantic_identity_matches_independent_canonical_vector() {
        use ciborium::value::Value;
        let mut cid = vec![0x01, 0x71, 0x12, 0x20];
        cid.extend([4; 32]);
        let reference = world_array(vec![
            world_array(vec![
                world_text("main"),
                world_text("Tidepool.Session.Val.G7"),
                world_text("value"),
                world_text("supplied"),
                Value::Null,
            ]),
            77u64.into(),
            19u64.into(),
            7u64.into(),
            world_blob(cid),
        ]);
        let expected = [
            "254fffd3a70a49dd95f1eac0c0d3c6263c44bc2c943319978d62909d101884b9",
            "338e94ccf269d39d4637a80abc442047825f2a7ac3016abcf92a3f1fad8fe501",
        ];
        for (exposure, expected) in expected.iter().enumerate() {
            let exposure = Value::Integer((exposure as u64).into());
            assert_eq!(
                world_hex(&world_operand_identity(&exposure, &reference).unwrap()),
                *expected
            );
            let mut variants = Vec::new();
            for index in 0..5 {
                let mut changed = reference.as_array().unwrap().clone();
                if index == 0 {
                    let Value::Array(symbol) = &mut changed[index] else {
                        unreachable!()
                    };
                    symbol[3] = world_text("different");
                } else if index == 4 {
                    changed[index] = world_blob([9; 36]);
                } else {
                    changed[index] = 999u64.into();
                }
                variants.push(world_array(changed));
            }
            for changed in variants {
                assert_ne!(
                    world_hex(&world_operand_identity(&exposure, &changed).unwrap()),
                    *expected
                );
            }
        }
    }

    #[test]
    fn complete_value_row_fact_binds_exact_dependency_associations() {
        use crate::artifact_inventory::{ArtifactId, ArtifactSelectionId};
        let binding = |artifact, selection| ArtifactBinding {
            artifact: ArtifactId([artifact; 32]),
            selection: ArtifactSelectionId([selection; 32]),
        };
        let leaf = binding(1, 2);
        let dependency = binding(3, 4);
        let row = |path| {
            world_array(vec![
                world_array(vec![
                    world_text("main"),
                    world_text("Dependency"),
                    world_text(path),
                    world_text("interface-hash"),
                    world_array(Vec::new()),
                    world_text("/package-alias"),
                    world_text("package-hash"),
                    world_array(vec![world_text("value")]),
                ]),
                world_blob([7; 32]),
            ])
        };
        let semantic = world_semantic_row(&row("/original"), &[5; 32]).unwrap();
        let relocated = world_semantic_row(&row("/relocated"), &[5; 32]).unwrap();
        assert_eq!(semantic, relocated);
        let fact = |leaf, dependency, dep_semantic, receipt: &[u8]| {
            world_value_row_fact(
                world_text("leaf-semantic"),
                leaf,
                leaf.artifact,
                receipt,
                vec![world_array(vec![
                    world_artifact_binding(dependency).unwrap(),
                    dep_semantic,
                ])],
            )
            .unwrap()
        };
        let cid = |fact| {
            let store = fvm_ipld_blockstore::MemoryBlockstore::new();
            Materializer::new(&store).materialize_value(&fact).unwrap()
        };
        let original = cid(fact(leaf, dependency, semantic.clone(), &[6; 32]));
        assert_eq!(
            original,
            cid(fact(leaf, dependency, relocated, &[6; 32])),
            "physical aliases have the same row CID"
        );
        assert_ne!(
            original,
            cid(fact(binding(1, 8), dependency, semantic.clone(), &[6; 32]))
        );
        assert_ne!(
            original,
            cid(fact(leaf, binding(3, 8), semantic.clone(), &[6; 32]))
        );
        assert_ne!(
            original,
            cid(fact(
                leaf,
                dependency,
                world_text("different-semantic"),
                &[6; 32]
            ))
        );
        assert_ne!(original, cid(fact(leaf, dependency, semantic, &[8; 32])));
        assert!(world_value_row_fact(
            world_text("leaf"),
            leaf,
            ArtifactId([9; 32]),
            &[6; 32],
            Vec::new()
        )
        .is_err());
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(64))]
        #[test]
        fn dependency_deltas_match_full_distinct_row_census(
            generated in proptest::collection::vec((0usize..8, 0usize..5), 0..100)
        ) {
            use crate::artifact_inventory::{ArtifactId, ArtifactSelectionId};
            use std::collections::BTreeSet;
            let binding = |n| ArtifactBinding { artifact: ArtifactId([n; 32]), selection: ArtifactSelectionId([1; 32]) };
            let manifests = [vec![binding(1), binding(2)], vec![binding(2), binding(3)], vec![binding(2)], Vec::new()];
            let mut aliases = [None::<usize>; 8];
            let mut counts = BTreeMap::<ArtifactBinding, i64>::new();
            // Cover shared dependencies, same-row aliases, last alias, atomic
            // replacement, net-zero changes and an unrelated primary-only step.
            let prefix = [(0,0),(1,0),(2,1),(0,4),(1,4),(2,0),(3,0),(2,4),(3,4),(7,4)];
            for (slot, row) in prefix.into_iter().chain(generated) {
                let before = aliases.iter().flatten().copied().collect::<BTreeSet<_>>();
                aliases[slot] = (row < manifests.len()).then_some(row);
                let after = aliases.iter().flatten().copied().collect::<BTreeSet<_>>();
                let changes = before.difference(&after).map(|row| (-1, manifests[*row].clone()))
                    .chain(after.difference(&before).map(|row| (1, manifests[*row].clone())));
                let deltas = dependency_count_deltas(changes).unwrap();
                for (binding, delta) in deltas {
                    let count = counts.entry(binding).or_default();
                    *count += delta;
                    proptest::prop_assert!(*count >= 0);
                }
                counts.retain(|_, count| *count != 0);
                // Independent cold census starts from aliases and deduplicates
                // whole live rows, then recomputes every dependency count.
                let mut oracle = BTreeMap::<ArtifactBinding, i64>::new();
                for row in aliases.iter().flatten().copied().collect::<BTreeSet<_>>() {
                    for dependency in &manifests[row] { *oracle.entry(*dependency).or_default() += 1; }
                }
                proptest::prop_assert_eq!(&counts, &oracle);
            }
            proptest::prop_assert!(dependency_count_deltas([(2, manifests[0].clone())]).is_err());
            proptest::prop_assert!(dependency_count_deltas([(-2, manifests[0].clone())]).is_err());
            proptest::prop_assert!(dependency_count_deltas([(-1, manifests[0].clone()), (1, manifests[0].clone())]).unwrap().is_empty());
        }
    }

    #[test]
    #[ignore = "requires declared compiler; genuine historical TYPE fixture issuer owns it"]
    fn genuine_historical_type_versions_remain_passive_custody() {
        let directory = crate::artifacts::test_support::compiler_input_directory().unwrap();
        let encoded = world_historical_value_transport_fixture(directory.path()).unwrap();
        std::fs::write(directory.path().join("packet.cbor"), &encoded).unwrap();
        assert_eq!(
            answer_array(&answer_cbor(&encoded).unwrap(), 4)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    #[ignore = "requires declared compiler; genuine captured TYPE fixture issuer owns it"]
    fn genuine_captured_type_transport_retains_visible_dependency_leaf() {
        let directory = crate::artifacts::test_support::compiler_input_directory().unwrap();
        let encoded = world_captured_value_transport_fixture(directory.path()).unwrap();
        std::fs::write(directory.path().join("packet.cbor"), &encoded).unwrap();
        assert_eq!(
            answer_array(&answer_cbor(&encoded).unwrap(), 4)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    #[ignore = "requires declared compiler; genuine World TYPE transport fixture issuer owns it"]
    fn genuine_world_type_transport_matches_cold_dependency_census() {
        let directory = crate::artifacts::test_support::compiler_input_directory().unwrap();
        let encoded = world_value_transport_fixture(directory.path()).unwrap();
        std::fs::write(directory.path().join("packet.cbor"), &encoded).unwrap();
        let packet = answer_cbor(&encoded).unwrap();
        let fields = answer_array(&packet, 4).unwrap();
        assert_eq!(answer_text(&fields[0]).unwrap(), "TPCWVALUETYPEFIXTURE1");
        assert_eq!(answer_array(&fields[2], 7).unwrap().len(), 7);
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires declared compiler; genuine World candidate and value issuers"]
    fn live_type_candidates_share_dependency_custody_across_value_captures() {
        use crate::artifact_inventory::{ArtifactInventory, CompilerSourceSupport};
        use crate::declaration_context::{CheckedValueRowSource, RetainedArtifactMaterialization};

        let (first, second) =
            crate::artifacts::test_support::prepare_checked_value_dependency_pair_fixture(601, 602);
        let symbol = tidepool_repr::execution_schema::SymbolIdentity {
            unit: "main".into(),
            module: first.owner().module_name(),
            namespace: "value".into(),
            occurrence: "supplied".into(),
            record_parent: None,
        };
        let inputs = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
            None,
            VisibleWorldBindings::from_published_bindings(
                0,
                [CompilerWorldBinding::from_checked_value(
                    "supplied",
                    &symbol,
                    tidepool_repr::SessionVarId::from_extract(77),
                    0,
                    first.clone(),
                )],
            )
            .unwrap(),
            Arc::new(
                CapturedCompilerSources::from_captured_roots(
                    Vec::new(),
                    Arc::from([]),
                    Arc::new(()),
                )
                .unwrap(),
            ),
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap(),
        )
        .unwrap();
        let world = CompilerWorld {
            restoration: inputs.prepare_for(first.world_issuer().0, [0; 32]).unwrap(),
            realization: Arc::new(Mutex::new(None)),
            position: None,
        };
        let entries = first
            .type_product()
            .dependencies()
            .values()
            .map(|dependency| dependency.entry().clone())
            .collect::<Vec<_>>();
        assert!(!entries.is_empty());
        assert_eq!(
            first
                .type_product()
                .dependencies()
                .keys()
                .collect::<Vec<_>>(),
            second
                .type_product()
                .dependencies()
                .keys()
                .collect::<Vec<_>>()
        );
        let expected = first
            .type_product()
            .dependencies()
            .iter()
            .map(|(binding, dependency)| (*binding, dependency.test_row_owner()))
            .collect::<BTreeMap<_, _>>();
        let origin_leaf_weak = first.type_product().test_leaf_row_owner();
        assert!(
            first
                .type_product()
                .retain_dependency_custody(
                    first.type_product().leaf_binding(),
                    first.type_product().leaf_entry(),
                )
                .is_err(),
            "a value leaf cannot enter the dependency-only handoff"
        );
        let (&binding, dependency) = first.type_product().dependencies().iter().next().unwrap();
        let mut absent = binding;
        absent.selection = crate::artifact_inventory::ArtifactSelectionId([0; 32]);
        assert_ne!(absent, binding);
        assert!(first
            .type_product()
            .retain_dependency_custody(absent, dependency.entry())
            .is_err());
        let detached = first
            .type_product()
            .retain_dependency_custody(binding, dependency.entry())
            .unwrap();
        assert_eq!(detached.test_ownership_shape(), (1, 1));
        drop(detached);

        {
            let inventory = ArtifactInventory::default();
            let mut competing_entries = entries.clone();
            competing_entries.push(second.type_product().leaf_entry().clone());
            let competing = inventory
                .admit_shared(&inventory.empty_view(), competing_entries)
                .unwrap();
            let competing_binding = competing
                .capture_graph_selection()
                .namespace
                .into_iter()
                .find(|candidate| candidate.artifact == binding.artifact)
                .unwrap();
            assert_eq!(competing_binding.artifact, binding.artifact);
            assert_ne!(competing_binding, binding);
            let operation =
                tidepool_repr::execution_schema::InventoryOperation::new(Default::default());
            let result = world.retain_live_type_candidates(
                &CompilerSourceSupport::empty(),
                &competing,
                &entries,
                &operation,
            );
            assert!(
                matches!(result, Err(CompileError::ArtifactInventory(ref error))
                if matches!(&error.failure,
                    crate::artifact_inventory::ArtifactInventoryFailure::BindingAmbiguity { artifact }
                    if *artifact == binding.artifact)),
                "live candidate custody must refuse a competing exact selected issuer"
            );
        }

        let selected = first
            .type_interfaces()
            .compiler_source_support()
            .selected_interfaces()
            .unwrap()
            .type_interfaces_for_owners(
                entries
                    .iter()
                    .map(|entry| entry.descriptor.owner.clone())
                    .collect(),
            )
            .unwrap();
        {
            let cold = selected
                .admit_value_interfaces(&[second.certified_interface().clone()])
                .unwrap();
            let (product, _) = RetainedArtifactMaterialization::capture_checked_value(
                &cold,
                CheckedValueRowSource::Fresh(second.certified_interface()),
            )
            .unwrap();
            for (binding, row) in product.dependencies() {
                assert!(
                    !std::sync::Weak::ptr_eq(&expected[binding], &row.test_row_owner()),
                    "the pre-promotion TYPE projection must not already carry the dependency row"
                );
            }
        }
        // Each receiving context is new. Only the actual live World handoff can
        // supply the already issued dependency rows to this later value capture.
        let mut captures = Vec::new();
        for _ in 0..8 {
            let inventory = ArtifactInventory::default();
            let operation =
                tidepool_repr::execution_schema::InventoryOperation::new(Default::default());
            let retained = world
                .retain_live_type_candidates(
                    &CompilerSourceSupport::empty(),
                    &inventory.empty_view(),
                    &entries,
                    &operation,
                )
                .unwrap();
            let support = selected
                .retain_custody(&retained)
                .unwrap()
                .admit_value_interfaces(&[second.certified_interface().clone()])
                .unwrap();
            let (product, _) = RetainedArtifactMaterialization::capture_checked_value(
                &support,
                CheckedValueRowSource::Fresh(second.certified_interface()),
            )
            .unwrap();
            for (binding, dependency) in product.dependencies() {
                assert!(
                    std::sync::Weak::ptr_eq(&dependency.test_row_owner(), &expected[binding]),
                    "live TYPE dependency row was reissued instead of transferred"
                );
            }
            captures.push(product);
        }
        let mut leaves = std::collections::BTreeSet::new();
        let mut all_rows = std::collections::BTreeSet::new();
        for product in &captures {
            let leaf = product.test_leaf_row_owner();
            assert!(
                leaves.insert(leaf.as_ptr() as usize),
                "fresh value leaf issuers remain distinct"
            );
            all_rows.insert(leaf.as_ptr() as usize);
            for row in product.dependencies().values() {
                all_rows.insert(row.test_row_owner().as_ptr() as usize);
            }
        }
        assert_eq!(
            all_rows.len(),
            captures.len() + expected.len(),
            "immutable issued rows grow by distinct value leaves, not repeated dependency closures"
        );
        let dependency_rows = expected.into_values().collect::<Vec<_>>();
        drop(entries);
        drop(selected);
        drop(world);
        drop(first);
        drop(second);
        assert!(
            origin_leaf_weak.upgrade().is_none(),
            "transferred rows must not retain the old value"
        );
        let last = captures.pop().unwrap();
        drop(captures);
        assert!(dependency_rows.iter().all(|row| row.upgrade().is_some()));
        for row in last.dependencies().values() {
            for part in row.parts().unwrap() {
                assert_eq!(part.transport.bytes().len() as u64, part.bytes);
                assert_eq!(
                    crate::checked_cell::hash(part.transport.bytes()),
                    part.sha256
                );
            }
        }
        drop(last);
        assert!(
            dependency_rows.iter().all(|row| row.upgrade().is_none()),
            "the final consumer must release shared dependency rows"
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires declared compiler; genuine World TYPE inputs before descriptor exhaustion"]
    fn genuine_world_type_transport_preserves_descriptor_exhaustion() {
        const CHILD: &str = "TIDEPOOL_WORLD_ARENA_FD_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "compiler_world::answer_tests::genuine_world_type_transport_preserves_descriptor_exhaustion", "--ignored", "--nocapture", "--test-threads=1"])
                .env(CHILD, "1").status().unwrap();
            assert!(status.success());
            return;
        }
        use crate::artifact_inventory::{
            ArtifactInventory, ArtifactPayload, CompilerInputProjection,
        };
        let context_for = |generation| {
            let (value, _) =
                crate::artifacts::test_support::prepare_checked_value_dependency_pair_fixture(
                    generation,
                    generation + 1,
                );
            let producer = value.world_issuer().0;
            let entries = value
                .type_product()
                .dependencies()
                .values()
                .filter(|row| matches!(row.entry().payload, ArtifactPayload::Canonical(_)))
                .map(|row| row.entry().clone())
                .collect::<Vec<_>>();
            assert!(
                !entries.is_empty(),
                "actual value retains canonical TYPE dependencies"
            );
            let inventory = ArtifactInventory::default();
            let view = inventory
                .admit_shared(&inventory.empty_view(), entries.clone())
                .unwrap();
            let context = ExactDeclarationContext::from_authenticated_interfaces(
                producer,
                &view,
                CompilerInputProjection::from_issued_entries(&entries).unwrap(),
            )
            .unwrap();
            (producer, context)
        };
        let (producer, context) = context_for(601);
        let (other_producer, other_context) = context_for(603);
        assert_eq!(producer, other_producer);
        let selected = context
            .compiler_source_support()
            .compiler_primary_inputs()
            .next()
            .unwrap()
            .unwrap();
        let distinct = other_context
            .compiler_source_support()
            .compiler_primary_inputs()
            .next()
            .unwrap()
            .unwrap();
        let directory = crate::artifacts::test_support::compiler_input_directory().unwrap();
        let store = fvm_ipld_blockstore::MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        let new_rows = || WorldColdRows {
            producer,
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: Default::default(),
            diagnostics: None,
        };
        let fd_count = || {
            std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| {
                    std::fs::read_link(entry.path()).is_ok_and(|target| {
                        target
                            .to_string_lossy()
                            .contains("memfd:tidepool-owned-compiler-inputs")
                    })
                })
                .count()
        };
        let baseline_fds = fd_count();
        let mut retained = Vec::new();
        let mut semantic = None;
        let mut expected_charge = None;
        for ordinal in 0..32 {
            let mut rows = new_rows();
            let mut remaining = capture_allowance().unwrap();
            let (row, _) = materialize_primary_type_row(
                &selected,
                &producer,
                directory.path(),
                ordinal,
                &mut rows,
                &mut materializer,
                &mut remaining,
            )
            .unwrap();
            let actual = world_semantic_row(&row, &producer).unwrap();
            assert_eq!(semantic.get_or_insert(actual.clone()), &actual);
            assert_eq!(
                *expected_charge.get_or_insert(remaining),
                remaining,
                "shared physical bytes do not bypass per-World logical charges"
            );
            retained.push(
                rows.arenas
                    .acquisition(rows.images.into_values().collect())
                    .unwrap(),
            );
        }
        assert_eq!(
            fd_count(),
            baseline_fds,
            "retaining genuine World TYPE plans must retain no arena descriptors"
        );
        let expected_bytes =
            crate::declaration_context::original_inputs::entry_payloads(selected.entry())
                .into_iter()
                .filter(|(kind, _)| {
                    !matches!(
                        kind,
                        crate::declaration_context::original_inputs::OriginalInputKind::Native
                            | crate::declaration_context::original_inputs::OriginalInputKind::Census
                            | crate::declaration_context::original_inputs::OriginalInputKind::Graph
                    )
                })
                .flat_map(|(_, bytes)| bytes.iter().copied())
                .collect::<Vec<_>>();
        let first_identity = retained[0]
            .materialize(&mut tidepool_extract_cmd::CompilerInputResources::default())
            .unwrap()
            .as_array()
            .unwrap()[2]
            .as_array()
            .unwrap()[0]
            .as_array()
            .unwrap()[3]
            .clone();
        assert_eq!(fd_count(), baseline_fds);
        let mut old = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: the pointer names initialized storage for this process's rlimit.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut old) }, 0);
        for free_descriptors in [0, 1] {
            let high_fd = std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .map(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .to_str()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap()
                })
                .max()
                .unwrap();
            let limited = libc::rlimit {
                rlim_cur: old.rlim_cur.min(high_fd + 32),
                rlim_max: old.rlim_max,
            };
            let mut fillers = Vec::with_capacity(limited.rlim_cur as usize);
            let mut rows = new_rows();
            let mut remaining = capture_allowance().unwrap();
            // SAFETY: only this isolated child lowers its soft limit; the hard limit is unchanged.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limited) }, 0);
            let exhausted = loop {
                match std::fs::File::open("/dev/null") {
                    Ok(file) => fillers.push(file),
                    Err(error) => break error,
                }
            };
            // Logical capture remains descriptor-free for both exact issuers.
            // Physical request materialization still requires creation and the
            // mandatory endpoint-open check at zero/one free descriptor.
            for _ in 0..free_descriptors {
                drop(fillers.pop());
            }
            let reused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                materialize_primary_type_row(
                    &selected,
                    &producer,
                    directory.path(),
                    40,
                    &mut rows,
                    &mut materializer,
                    &mut remaining,
                )
            }));
            let mut cold_rows = new_rows();
            let cold_plan = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                materialize_primary_type_row(
                    &distinct,
                    &producer,
                    directory.path(),
                    41,
                    &mut cold_rows,
                    &mut materializer,
                    &mut capture_allowance().unwrap(),
                )
            }));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                retained[0]
                    .materialize(&mut tidepool_extract_cmd::CompilerInputResources::default())
            }));
            // SAFETY: restore before assertions and before fixtures or directories are released.
            let restored = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &old) };
            drop(fillers);
            assert_eq!(restored, 0);
            reused
                .unwrap()
                .expect("live TYPE planning requires no descriptor");
            cold_plan
                .unwrap()
                .expect("independent TYPE planning requires no descriptor");
            assert_eq!(exhausted.raw_os_error(), Some(libc::EMFILE));
            let error = result.unwrap().unwrap_err();
            assert!(
                matches!(&error, CompileError::Io(source) if source.raw_os_error() == Some(libc::EMFILE)),
                "free descriptors: {free_descriptors}, {error:?}"
            );
            let envelope = crate::failclass::classify_compile(&error);
            assert_eq!(
                (envelope.class, envelope.phase),
                (
                    crate::failclass::FailureClass::Infra,
                    crate::failclass::Phase::Compile
                )
            );
            assert_eq!(
                envelope.cause,
                Some(crate::failclass::CompileFailureCause::Io)
            );
        }
        // Each request gets a fresh arena even while all logical plans remain
        // live; clean owner release leaves only immutable facts.
        for plan in &retained {
            let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
            let value = plan.materialize(&mut resources).unwrap();
            let acquisition = value.as_array().unwrap();
            assert_eq!(
                acquisition[2].as_array().unwrap()[0].as_array().unwrap()[3],
                first_identity
            );
            let arenas = acquisition[1].as_array().unwrap();
            assert_eq!(arenas.len(), 1);
            assert_eq!(resources.file_count(), 1);
            assert_eq!(fd_count(), baseline_fds + 1);
            let endpoint = arenas[0].as_array().unwrap()[0].as_text().unwrap();
            assert_eq!(std::fs::read(endpoint).unwrap(), expected_bytes);
            drop(resources);
            assert_eq!(fd_count(), baseline_fds);
        }
        drop(retained);
        assert_eq!(fd_count(), baseline_fds);
    }

    #[test]
    fn cold_world_row_seal_binds_roles_requirements_order_and_ignores_aliases() {
        let row = |name: &str, alias: &str, role: &str, required: &str| {
            world_array(vec![
                world_array(vec![
                    world_text("main"),
                    world_text(name),
                    world_text(alias),
                    world_text("iface-hash"),
                    world_array(vec![world_array(vec![
                        world_text("main"),
                        world_text(required),
                    ])]),
                    world_text("/package-alias"),
                    world_text("packages-hash"),
                    world_array(vec![world_text(role)]),
                ]),
                world_blob([9; 32]),
            ])
        };
        let seal = |rows: Vec<ciborium::value::Value>| {
            world_digest(
                &world_bytes(&world_array(
                    rows.iter()
                        .map(|r| world_semantic_row(r, &[3; 32]).unwrap())
                        .collect(),
                ))
                .unwrap(),
            )
        };
        let original = row("A", "/original", "module", "Dependency");
        assert_eq!(
            seal(vec![original.clone()]),
            seal(vec![row("A", "/relocated", "module", "Dependency")])
        );
        assert_ne!(
            seal(vec![original.clone()]),
            seal(vec![row("A", "/original", "join", "Dependency")])
        );
        assert_ne!(
            seal(vec![original.clone()]),
            seal(vec![row("A", "/original", "module", "Other")])
        );
        assert_ne!(seal(vec![original.clone()]), seal(vec![]));
        let second = row("B", "/second", "module", "Dependency");
        assert_ne!(
            seal(vec![original.clone(), second.clone()]),
            seal(vec![second, original])
        );
    }
    #[test]
    fn equal_world_image_reuses_aliases_only_with_equal_semantics() {
        let interface = |role: &str, required: &str, path: &str| {
            world_array(vec![
                world_text("main"),
                world_text("Module"),
                world_text(path),
                world_text("ifacehash"),
                world_array(vec![world_array(vec![
                    world_text("main"),
                    world_text(required),
                ])]),
                world_text("packages"),
                world_text("packagehash"),
                world_array(vec![world_text(role)]),
            ])
        };
        let mut rows = WorldColdRows {
            producer: [0; 32],
            images: BTreeMap::new(),
            rows: BTreeMap::new(),
            arenas: Default::default(),
            diagnostics: None,
        };
        let key = ("main".into(), "Module".into(), "image".into());
        let first = rows
            .receiving_aliases(key.clone(), interface("value", "Dependency", "/first"))
            .unwrap();
        assert_eq!(
            rows.receiving_aliases(key.clone(), interface("value", "Dependency", "/alias"))
                .unwrap(),
            first
        );
        assert!(rows
            .receiving_aliases(key.clone(), interface("join", "Dependency", "/first"))
            .is_err());
        assert!(rows
            .receiving_aliases(key, interface("value", "Other", "/first"))
            .is_err());
        assert_eq!(rows.rows.len(), 1);
    }

    #[test]
    fn cold_primary_binds_actual_admitted_producer_before_root_sealing() {
        use fvm_ipld_blockstore::Blockstore;
        let configured = crate::toolchain::CompilerDeploymentConfiguration::from_env()
            .expect("declared compiler deployment");
        let (endpoint, _, _) = crate::toolchain::bind_admitted_extract_endpoint(&configured)
            .expect("actual configured compiler endpoint");
        let endpoint = crate::toolchain::AdmittedCompilerEndpoint::from_bound(endpoint)
            .expect("actual admitted endpoint");
        let canonical = CanonicalProducerIdentity::from_compiler(endpoint.identity()).sha256();
        let raw = *endpoint.identity().producer_bytes();
        assert_ne!(canonical, raw);
        let sources = Arc::new(sources(b"module Module where\n", b"module Module where\n"));
        let cold = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
            None,
            VisibleWorldBindings::from_published_bindings(0, std::iter::empty()).unwrap(),
            Arc::clone(&sources),
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap(),
        )
        .unwrap();
        assert_eq!(cold.primary_context.snapshot().producer_sha256(), [0; 32]);
        let prepared = cold.clone().prepare_for(canonical, [0; 32]).unwrap();
        let bound = prepared.primary_inputs.context().clone();
        let root = prepared.primary_root.clone();
        let blocks = &prepared.runtime_context_blocks;
        assert_eq!(bound.snapshot().producer_sha256(), canonical);
        // The original published owner remains unchanged. Inspect the actual
        // production materializer's root through its independent reader.
        assert_eq!(cold.primary_context.snapshot().producer_sha256(), [0; 32]);
        let store = fvm_ipld_blockstore::MemoryBlockstore::new();
        for (cid, body) in blocks.blocks() {
            store.put_keyed(cid, body).unwrap();
        }
        let restored = crate::exact_context::hydrate_context(&store, root.root()).unwrap();
        assert_eq!(restored.snapshot().producer_sha256(), canonical);
        let issued = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
            Some(bound),
            VisibleWorldBindings::from_published_bindings(0, std::iter::empty()).unwrap(),
            Arc::clone(&sources),
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap(),
        )
        .unwrap();
        assert_eq!(
            issued
                .prepare_for(canonical, [0; 32])
                .unwrap()
                .primary_root
                .root(),
            root.root()
        );
        let wrong = crate::artifacts::ModuleCandidateOffer::compiler_world_inputs(
            Some(Arc::new(
                (*cold.primary_context).clone().admit_producer(raw).unwrap(),
            )),
            VisibleWorldBindings::from_published_bindings(0, std::iter::empty()).unwrap(),
            sources,
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap(),
        )
        .unwrap();
        assert!(wrong.prepare_for(canonical, [0; 32]).is_err());
    }

    #[test]
    fn world_binding_snapshot_preserves_nested_wire_bytes_and_cid() {
        use cid::multihash::Multihash;

        let row = cid::Cid::new_v1(0x71, Multihash::<64>::wrap(0x12, &[47; 32]).unwrap());
        for record_parent in [None, Some("Parent.E".to_owned())] {
            let old: WorldBindingSnapshotWire = (
                (
                    "unit-a".into(),
                    "Module.B".into(),
                    "namespace-c".into(),
                    "occurrence-d".into(),
                    record_parent.clone(),
                ),
                11,
                22,
                33,
                row,
            );
            let named = WorldBindingSnapshotFact {
                symbol: tidepool_repr::execution_schema::SymbolIdentity {
                    unit: "unit-a".into(),
                    module: "Module.B".into(),
                    namespace: "namespace-c".into(),
                    occurrence: "occurrence-d".into(),
                    record_parent,
                },
                session_var: 11,
                defining_scope: 22,
                generation: 33,
                row,
            };
            let old_bytes = fvm_ipld_encoding::to_vec(&old).unwrap();
            assert_eq!(fvm_ipld_encoding::to_vec(&named).unwrap(), old_bytes);
            assert_eq!(
                fvm_ipld_encoding::from_slice::<WorldBindingSnapshotFact>(&old_bytes).unwrap(),
                named
            );
            let store = fvm_ipld_blockstore::MemoryBlockstore::new();
            let mut materializer = Materializer::new(&store);
            assert_eq!(
                materializer.materialize_value(&old).unwrap(),
                materializer.materialize_value(&named).unwrap(),
            );
        }
    }

    #[test]
    fn cold_visibility_rejects_oversize_before_clone_or_allocation() {
        assert!(binding_metadata_bound([usize::MAX; 5], 0).is_err());
        assert!(binding_metadata_bound([0; 5], usize::MAX).is_err());
        // Data-only values through the actual Materializer, including a large
        // requirement list omitted by the old flat-visibility estimate.
        let requires = (0..256)
            .map(|n| crate::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: format!("Dependency.LongModule{n}"),
            })
            .collect::<Vec<_>>();
        let row_bound = binding_row_metadata_bound("main", "ValueOwner", &requires).unwrap()
            + binding_manifest_metadata_bound(0).unwrap();
        assert!(row_bound > binding_row_metadata_bound("main", "ValueOwner", &[]).unwrap());
        let semantic = world_array(vec![
            world_text("main"),
            world_text("ValueOwner"),
            world_blob([0; 32]),
            world_blob([1; 32]),
            world_text("value"),
            world_array(
                requires
                    .iter()
                    .map(|key| world_array(vec![world_text(&key.unit), world_text(&key.module)]))
                    .collect(),
            ),
        ]);
        let binding = ArtifactBinding {
            artifact: crate::artifact_inventory::ArtifactId([2; 32]),
            selection: crate::artifact_inventory::ArtifactSelectionId([4; 32]),
        };
        let row_fact =
            world_value_row_fact(semantic, binding, binding.artifact, &[3; 32], Vec::new())
                .unwrap();
        assert!(world_bytes(&row_fact).unwrap().len() as u64 <= row_bound);
        let store = fvm_ipld_blockstore::MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        let row = materializer.materialize_value(&row_fact).unwrap();
        let mut facts = imbl::OrdMap::<String, WorldBindingSnapshotFact>::new();
        let mut bound = 128 + row_bound;
        for index in 0..128 {
            let occurrence = format!("alias{index}");
            let symbol = tidepool_repr::execution_schema::SymbolIdentity {
                unit: "main".into(),
                module: "Original.Defining".into(),
                namespace: "value".into(),
                occurrence: "original".into(),
                record_parent: Some("Parent".into()),
            };
            bound += binding_metadata_bound(
                [
                    occurrence.len(),
                    symbol.unit.len(),
                    symbol.module.len(),
                    symbol.namespace.len(),
                    symbol.occurrence.len(),
                ],
                symbol.record_parent.as_ref().unwrap().len(),
            )
            .unwrap();
            facts.insert(
                occurrence,
                WorldBindingSnapshotFact {
                    symbol,
                    session_var: index,
                    defining_scope: index,
                    generation: index,
                    row,
                },
            );
        }
        materializer.materialize_map(None, &facts).unwrap();
        let staged = materializer.finish().unwrap();
        assert!(staged.metrics().staged_bytes <= bound);
    }
    #[test]
    fn compiler_identity_excludes_only_passive_runtime_commitment() {
        use cid::multihash::Multihash;
        let cid = |byte| cid::Cid::new_v1(0x71, Multihash::<64>::wrap(0x12, &[byte; 32]).unwrap());
        let roots = SemanticRoots {
            primary: cid(1),
            associations: cid(2),
            bindings: cid(3),
            lexical: cid(4),
        };
        let compiler = |roots: &SemanticRoots, source, producer, profile, scope| {
            compiler_input_identity(roots, &[source; 32], &[producer; 32], &[profile; 32], scope)
                .unwrap()
        };
        let runtime = |roots: &SemanticRoots| {
            world_digest(
                &world_restoration_product(roots, &[5; 32], &[6; 32], &[7; 32], 8).unwrap(),
            )
        };
        let initial = compiler(&roots, 5, 6, 7, 8);
        let passive = SemanticRoots {
            primary: cid(9),
            ..roots.clone()
        };
        assert_ne!(runtime(&roots), runtime(&passive));
        assert_eq!(initial, compiler(&passive, 5, 6, 7, 8));
        for changed in [
            SemanticRoots {
                associations: cid(9),
                ..roots.clone()
            },
            SemanticRoots {
                bindings: cid(9),
                ..roots.clone()
            },
            SemanticRoots {
                lexical: cid(9),
                ..roots.clone()
            },
        ] {
            assert_ne!(initial, compiler(&changed, 5, 6, 7, 8));
        }
        for args in [(9, 6, 7, 8), (5, 9, 7, 8), (5, 6, 9, 8), (5, 6, 7, 9)] {
            assert_ne!(initial, compiler(&roots, args.0, args.1, args.2, args.3));
        }
    }

    #[test]
    fn empty_context_parcel_uses_production_primary_association_writer() {
        let context = ExactDeclarationContext::new(&[], &[], vec![])
            .unwrap()
            .admit_producer([7; 32])
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let encoded = world_context_fixture(&context, directory.path()).unwrap();
        let parcel: ciborium::value::Value = ciborium::de::from_reader(encoded.as_slice()).unwrap();
        let fields = parcel.as_array().unwrap();
        assert_eq!(fields.len(), 6);
        assert!(fields[2].as_array().unwrap().is_empty());
        let blocks = fields[4].as_array().unwrap();
        assert!(
            !blocks
                .iter()
                .any(|block| &block.as_array().unwrap()[0] == &fields[0]),
            "opaque runtime Context is not exported"
        );
        for root in [&fields[1], &fields[5]] {
            assert!(blocks
                .iter()
                .any(|block| &block.as_array().unwrap()[0] == root));
        }
    }

    #[test]
    fn preparation_refusal_preserves_diagnostics_and_classifies_its_typed_reason() {
        use crate::failclass::{classify_compile, CompileFailureCause, FailureClass};
        for (reason, class) in [
            (
                WorldQueryRejection::Unsupported,
                FailureClass::InputRejected,
            ),
            (WorldQueryRejection::Unavailable, FailureClass::Infra),
            (WorldQueryRejection::Corrupt, FailureClass::VersionSkew),
        ] {
            let diagnostic = crate::diag::ExtractDiag {
                span: None,
                severity: crate::diag::DiagnosticSeverity::Error,
                message: "actual response diagnostic".to_owned(),
            };
            let observation =
                WorldCellPreparationObservation::capture(WorldCellCompilerObservation {
                    stderr: Arc::from(&b"first acquisition failure"[..]),
                    diagnostics: vec![diagnostic.clone()],
                });
            assert_eq!(observation.diagnostics, [diagnostic]);
            assert!(!observation.truncated);
            let refusal = WorldCellPreparationRefusal {
                reason,
                request_correlation: "c8abbee68d4cb55f".to_owned(),
                observation: observation.clone(),
            };
            let error = CompileError::WorldCellPreparationRefused(refusal);
            let classified = classify_compile(&error);
            assert_eq!(classified.class, class);
            assert_eq!(
                classified.cause,
                Some(CompileFailureCause::WorldCellPreparation {
                    reason,
                    request_correlation: "c8abbee68d4cb55f".to_owned(),
                    observation,
                })
            );
            assert!(classified.message.contains("first acquisition failure"));
            assert!(classified.message.contains("actual response diagnostic"));
            let json = serde_json::to_value(&classified).unwrap();
            assert_eq!(json["cause"]["kind"], "world_cell_preparation");
            assert_eq!(json["cause"]["request_correlation"], "c8abbee68d4cb55f");
            assert_eq!(
                json["cause"]["observation"]["diagnostics"][0]["message"],
                "actual response diagnostic"
            );
            assert_eq!(
                json["cause"]["observation"]["stderr"],
                "first acquisition failure"
            );
        }
        let mut competing = (0..32)
            .map(|_| crate::diag::ExtractDiag {
                span: None,
                severity: crate::diag::DiagnosticSeverity::Error,
                message: "additional compiler explanation".to_owned(),
            })
            .collect::<Vec<_>>();
        competing[0] = crate::diag::ExtractDiag {
            span: Some(crate::diag::DiagSpan {
                file: "Authored.hs".to_owned(),
                start_line: 2,
                start_col: 3,
                end_line: 2,
                end_col: 12,
            }),
            severity: crate::diag::DiagnosticSeverity::Error,
            message: "primary compiler explanation".to_owned(),
        };
        let large = WorldCellPreparationObservation::capture(WorldCellCompilerObservation {
            stderr: Arc::from("界😀".repeat(4096).into_bytes()),
            diagnostics: competing,
        });
        assert!(large.truncated);
        assert_eq!(large.diagnostics.len(), 16);
        assert!(large.stderr.len() < 4096);
        assert!(!large.stderr.contains('\u{fffd}'));
        assert_eq!(large.diagnostics[0].message, "primary compiler explanation");
        assert_eq!(
            large.diagnostics[0].span.as_ref().unwrap().file,
            "Authored.hs"
        );
        assert!(large
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.is_empty()));
        let empty = WorldCellPreparationObservation::capture(WorldCellCompilerObservation {
            stderr: Arc::from(&b"refusal reason"[..]),
            diagnostics: vec![crate::diag::ExtractDiag {
                span: None,
                severity: crate::diag::DiagnosticSeverity::Error,
                message: String::new(),
            }],
        });
        assert!(empty.diagnostics.is_empty());
        assert!(empty.truncated);
        assert_eq!(empty.stderr, "refusal reason");
    }

    #[test]
    fn compiler_world_refuses_an_unscoped_action_before_preparation() {
        let reached = std::cell::Cell::new(false);
        assert!(scoped_world_action(|| {
            reached.set(true);
            Ok(())
        })
        .is_err());
        assert!(!reached.get());
    }

    #[test]
    fn sparse_world_stage_capture_preserves_the_next_package_receivers_work_limit() {
        use crate::certified_products::tests::{world_module_manifest, world_module_pack};
        use crate::module_candidates::tests::{
            package_bundle_with_sidecars, package_imports_with_roots, product_bytes,
        };
        use tidepool_repr::execution_schema::{
            InventoryDecodeLimits, InventoryOperation, ModuleOfferEligibility::FinalStage,
            ModuleProductBodyCache, ModuleProductOffer, ParseError,
        };

        let a = product_bytes("main", "A", &[1; 24]);
        let b = product_bytes("main", "B", &[2; 256]);
        let rows = [("main", "A", a.as_slice()), ("main", "B", b.as_slice())];
        let manifest = world_module_manifest(&rows);
        let full = world_module_pack(&[&a, &b]);
        let partial = world_module_pack(&[&b]);
        let empty = world_module_pack(&[]);
        let packages = package_bundle_with_sidecars(vec![
            (
                "main".into(),
                "A".into(),
                package_imports_with_roots("main", "A", &[1; 24], vec![]),
            ),
            (
                "main".into(),
                "B".into(),
                package_imports_with_roots("main", "B", &[2; 256], vec![]),
            ),
        ]);
        let req = crate::prepared_artifact::production_requirements().unwrap();
        let limits = InventoryDecodeLimits::default();
        let offer = |count: usize| {
            let seed_manifest = world_module_manifest(&rows[..count]);
            let seed_pack =
                world_module_pack(&rows[..count].iter().map(|r| r.2).collect::<Vec<_>>());
            let previous = ModuleProductOffer::default()
                .resolve(
                    &seed_manifest,
                    &seed_pack,
                    &req,
                    Arc::new(InventoryOperation::new(limits)),
                    FinalStage,
                )
                .unwrap();
            let cache = ModuleProductBodyCache::default();
            cache.publish(&previous).unwrap();
            let pin = cache.offer(&req, limits, 2).unwrap();
            assert_eq!(pin.offered_fragments().len(), count);
            pin
        };
        let cases = [(offer(0), &full), (offer(1), &partial), (offer(2), &empty)];
        let dir = WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
        let stage = dir.owner.path().join("stage-0");
        std::fs::create_dir(&stage).unwrap();
        let name = Path::new("stage-0/module-product-manifest.cbor");
        std::fs::write(dir.owner.path().join(name), &manifest).unwrap();
        let run = |pin: &ModuleProductOffer,
                   wire: &[u8],
                   available: usize|
         -> Result<(usize, usize), CompileError> {
            let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
            let operation = Arc::clone(&validation.inventory);
            assert_eq!(operation.limits(), limits);
            operation.charge(limits.max_work - available)?;
            let mut files = BTreeMap::new();
            capture_world_output(
                &dir,
                name.into(),
                world_digest(&manifest),
                None,
                &mut files,
                &mut validation,
            )?;
            let pack = WorldStageFileRef {
                relative: "stage-0/module-product-pack.cbor".into(),
                sha256: world_digest(wire),
            };
            std::fs::write(dir.owner.path().join(&pack.relative), wire)?;
            let (rows, physical_bytes) = dir.resolve_stage_modules(
                &pack,
                files[name].bytes(),
                pin,
                &req,
                &operation,
                FinalStage,
            )?;
            assert_eq!(physical_bytes, wire.len());
            assert_eq!(rows.full_pack_len(), full.len());
            assert_eq!(rows.received_fragments() + pin.offered_fragments().len(), 2);
            assert!(Arc::ptr_eq(rows.operation(), &operation));
            let usage = available - operation.work_usage()?.1;
            let paired = crate::module_candidates::split_package_imports_with_operation(
                &packages,
                rows.products(),
                rows.operation(),
            )?;
            assert_eq!(paired.unwrap().len(), 2);
            Ok((usage, available - operation.work_usage()?.1))
        };
        let (before_packages, completed) = run(&cases[0].0, &full, limits.max_work).unwrap();
        assert!(before_packages < completed);
        for (pin, wire) in cases {
            assert_eq!(
                run(&pin, wire, completed).unwrap(),
                (before_packages, completed)
            );
            let err = run(&pin, wire, completed - 1).unwrap_err();
            assert!(
                matches!(
                    err,
                    CompileError::Prepared(ParseError::LimitExceeded("work"))
                ),
                "expected package receiver refusal after a verified stage, got {err:?}"
            );
        }
    }

    #[test]
    fn world_stage_pack_capture_requires_the_owned_regular_file_and_current_bytes() {
        use std::os::unix::fs::symlink;
        use tidepool_repr::execution_schema::InventoryOperation;
        let owner = WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
        let peer = tempfile::tempdir().unwrap();
        let name = "module-product-pack.cbor";
        let raw = b"bounded physical pack";
        let op = InventoryOperation::new(Default::default());
        let stage = owner.owner.path().join("stage-0");
        std::fs::create_dir(&stage).unwrap();
        std::fs::write(stage.join(name), raw).unwrap();
        std::fs::write(peer.path().join(name), raw).unwrap();
        let reference = WorldStageFileRef {
            relative: PathBuf::from("stage-0").join(name),
            sha256: world_digest(raw),
        };
        assert_eq!(owner.read_verified(&reference, &op).unwrap(), raw);
        assert!(
            matches!(owner.read(&reference.relative, (raw.len() - 1) as u64, &op),
            Err(CompileError::CompilerEvidence(error)) if matches!(*error,
                crate::certified_products::CertificationError::EvidenceRead { failure:
                    crate::certified_products::EvidenceReadFailure::SizeLimit { actual, .. }, ..} if actual == raw.len() as u64))
        );
        std::fs::write(stage.join(name), b"changed physical pack").unwrap();
        assert_response_rejection(
            owner.read_verified(&reference, &op),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        std::fs::remove_file(stage.join(name)).unwrap();
        symlink(peer.path().join(name), stage.join(name)).unwrap();
        let refused = |res: Result<Vec<u8>, CompileError>| {
            assert!(
                matches!(res, Err(CompileError::CompilerEndpoint(err)) if err.response_rejection()==Some(CompilerResponseRejection::UnreadableOutput))
            );
        };
        refused(owner.read_verified(&reference, &op));
        std::fs::remove_file(stage.join(name)).unwrap();
        std::fs::remove_dir(&stage).unwrap();
        symlink(peer.path(), &stage).unwrap();
        refused(owner.read_verified(&reference, &op));
        for path in [format!("stage-0/./{name}"), format!("stage-0//{name}")] {
            assert_response_rejection(
                world_output_relative(Path::new(&path)),
                CompilerResponseRejection::Malformed,
            );
        }
        let stop = tidepool_extract_cmd::CompilerTransactionCancellation::new();
        stop.cancel_host_admission();
        assert!(
            matches!(stop.host_admission_cancellation().run_sync(|| owner.read_verified(&reference, &op)),
            Err(CompileError::Io(error)) if error.kind() == std::io::ErrorKind::Interrupted)
        );
    }

    #[test]
    fn offered_world_output_requires_pinned_bytes_and_charges_the_full_capture() {
        let directory = WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
        let namespace = Path::new("stage-0");
        std::fs::create_dir(directory.owner.path().join(namespace)).unwrap();
        let original = b"compiler bytes";
        let size = original.len() as u64;
        let digest = world_digest(original);
        let relative = namespace.join(format!("{}.finalized.core", world_hex(&digest)));
        let path = directory.owner.path().join(&relative);
        std::fs::write(&path, original).unwrap();
        let run = |name: &Path, offered: Option<(&WorldFileOffer, u64)>| {
            let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
            let mut files = BTreeMap::new();
            capture_world_output(
                &directory,
                name.to_owned(),
                digest,
                offered,
                &mut files,
                &mut validation,
            )?;
            Ok::<_, CompileError>((files, validation.inventory.work_usage().unwrap()))
        };
        let (cold, work) = run(&relative, None).unwrap();
        let offer = WorldFileOffer::from_stage(namespace, &cold, &[], usize::MAX);
        let bare_relation = namespace.join(format!("{}.packages.cbor", world_hex(&digest)));
        assert_response_rejection(
            run(&bare_relation, Some((&offer, size))),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let cert = namespace.join(format!("{}.finalized.certificate.cbor", world_hex(&digest)));
        let cert_path = directory.owner.path().join(&cert);
        std::fs::write(&cert_path, original).unwrap();
        let (cert_files, cert_work) = run(&cert, None).unwrap();
        let cert_offer = WorldFileOffer::from_stage(namespace, &cert_files, &[], usize::MAX);
        std::fs::remove_file(cert_path).unwrap();
        let (held, cost) = run(&cert, Some((&cert_offer, size))).unwrap();
        assert!(Arc::ptr_eq(held[&cert].bytes(), cert_files[&cert].bytes()));
        assert_eq!(cert_work, cost);
        let wrong = namespace.join("incorrect.finalized.certificate.cbor");
        assert_response_rejection(
            run(&wrong, Some((&offer, size))),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        let limited = WorldFileOffer::from_stage(namespace, &cold, &[], original.len());
        let other = WorldFileOffer::from_stage(Path::new("stage-1"), &cold, &[], usize::MAX);
        // Missing pins cannot fall through to matching physical files.
        for (pin, len) in [(&limited, size), (&other, size), (&offer, size + 1)] {
            assert_response_rejection(
                run(&relative, Some((pin, len))),
                CompilerResponseRejection::ProvenanceMismatch,
            );
        }
        assert_response_rejection(
            run(Path::new("stage-0/world-source.cbor"), Some((&offer, size))),
            CompilerResponseRejection::ProvenanceMismatch,
        );
        std::fs::remove_file(&path).unwrap();
        let (hot, charged) = run(&relative, Some((&offer, size))).unwrap();
        assert_eq!(work, charged);
        assert!(Arc::ptr_eq(cold[&relative].bytes(), hot[&relative].bytes()));

        let manifest = world_array(vec![world_array(vec![
            world_text(relative.to_str().unwrap()),
            world_blob(digest),
            size.into(),
        ])]);
        let inventory =
            tidepool_repr::execution_schema::InventoryOperation::new(Default::default());
        let mut omitted = BTreeMap::new();
        assert_eq!(
            world_output_manifest(&manifest, &inventory, Some(&mut omitted)).unwrap()[&relative],
            digest
        );
        assert_eq!(omitted[relative.as_path()], size);
        assert_response_rejection(
            world_output_manifest(&manifest, &inventory, None),
            CompilerResponseRejection::Malformed,
        );
    }

    #[test]
    fn world_output_capture_retains_authenticated_bytes_and_refuses_changed_products() {
        let directory = WorldOutputDirectory::open(Arc::new(tempfile::tempdir().unwrap())).unwrap();
        let path = directory.owner.path().join("product.cbor");
        let original = b"actual compiler product";
        std::fs::write(&path, original).unwrap();
        let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
        let mut files = BTreeMap::new();
        capture_world_output(
            &directory,
            "product.cbor".into(),
            world_digest(original),
            None,
            &mut files,
            &mut validation,
        )
        .unwrap();
        std::fs::write(&path, b"changed after capture").unwrap();
        assert_eq!(&**files[Path::new("product.cbor")].bytes(), original);
        assert_eq!(
            *files[Path::new("product.cbor")].sha256(),
            world_digest(original)
        );
        assert!(capture_world_output(
            &directory,
            "product.cbor".into(),
            world_digest(original),
            None,
            &mut files,
            &mut validation
        )
        .is_err());
        assert!(capture_world_output(
            &directory,
            "product.cbor".into(),
            world_digest(original),
            None,
            &mut BTreeMap::new(),
            &mut validation
        )
        .is_err());
        assert!(capture_world_output(
            &directory,
            "../product.cbor".into(),
            world_digest(original),
            None,
            &mut BTreeMap::new(),
            &mut validation
        )
        .is_err());
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use crate::exact_context::{FrontierWork, Materializer, ReachableBlocks};
    use fvm_ipld_blockstore::MemoryBlockstore;

    #[test]
    fn world_answer_rejection_retains_the_structural_decode_cause() {
        use tidepool_extract_report::world_query::WorldAnswerDecodeError as E;

        for cause in [
            E::Malformed("unknown answer tag".into()),
            E::ProvenanceMismatch("question fingerprint"),
        ] {
            let message = cause.to_string();
            let CompileError::CompilerEndpoint(rejection) = world_answer_decode_error(cause) else {
                panic!("accepted response rejection must retain endpoint settlement");
            };
            let failure = rejection
                .response_failure()
                .expect("the response boundary reason");
            let retained = failure
                .cause()
                .get_ref()
                .and_then(|error| error.downcast_ref::<E>())
                .expect("the original typed decoder cause");
            assert_eq!(
                failure.reason(),
                match retained {
                    E::Malformed(_) => CompilerResponseRejection::Malformed,
                    E::ProvenanceMismatch(_) => CompilerResponseRejection::ProvenanceMismatch,
                }
            );
            assert_eq!(retained.to_string(), message);
            assert!(rejection.to_string().contains(&message));
        }
    }

    #[test]
    fn source_selection_names_the_captured_namespace_and_refuses_missing_identity() {
        let original = WorldSourceSelection::new([7; 32], "captured-source").unwrap();
        let target = WorldSourceSelection::new([7; 32], "captured-source").unwrap();
        assert_eq!(original, target);
        assert!(WorldSourceSelection::new([0; 32], "captured-source").is_err());
        assert!(WorldSourceSelection::new([7; 32], "").is_err());
        assert!(WorldSourceSelection::new([7; 32], "x".repeat(65537)).is_err());
    }

    #[test]
    #[ignore = "requires the matched Haskell worker and frontend"]
    fn recovered_authored_facade_keeps_its_issuing_primary_product() {
        use crate::declaration_join::{
            ExactLexicalNode, ExactModuleIdentity, RecoveryDeclarationOrigin,
            RecoveryDeclarationSelection,
        };
        use tidepool_repr::{Generation, SessionModule};
        let module = SessionModule::lib(Generation(61));
        let mut branches = Vec::new();
        for body in ["-- source revision A", "-- source revision B"] {
            let root = tempfile::tempdir().unwrap();
            let source = format!(
                "module {} (answer) where\nanswer :: Int\nanswer = 41\n{body}\n",
                module.module_name()
            );
            let path = root.path().join(module.relative_hs_path());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &source).unwrap();
            let certificate = Arc::new(
                crate::artifacts::test_support::certify_authored_declaration(
                    module,
                    &path,
                    &source,
                    &[root.path().to_path_buf()],
                    root.path(),
                )
                .unwrap(),
            );
            let owner = ExactModuleIdentity {
                unit: certificate.product().owner().unit.clone(),
                module: module.module_name(),
            };
            let context = Arc::new(
                ExactDeclarationContext::new(
                    &[certificate.clone()],
                    &[],
                    vec![ExactLexicalNode {
                        owner: owner.clone(),
                        imports: Vec::new(),
                    }],
                )
                .unwrap(),
            );
            let artifact = context
                .compiler_input_projection()
                .snapshot_roles()
                .get(&owner)
                .unwrap()
                .interface();
            branches.push((root, certificate, owner, context, artifact));
        }
        let (_, first, owner, primary, artifact) = &branches[0];
        let (_, second, _, foreign, foreign_artifact) = &branches[1];
        assert_eq!(
            first.lexical_exports(),
            second.lexical_exports(),
            "both actual products publish the same exported names and types"
        );
        assert_ne!(first.source_sha256(), second.source_sha256());
        assert_ne!(
            artifact, foreign_artifact,
            "different original source certificates exercise distinct canonical products"
        );
        let recovered = crate::artifacts::test_support::with_settlement(|settlement| {
            crate::declaration_join::certify_recovered_declaration_tip_in_context(
                primary.clone(),
                RecoveryDeclarationSelection {
                    origin: RecoveryDeclarationOrigin::Authored {
                        generation: module.gen().0,
                        introduced_exports: first.introduced_exports().to_vec(),
                    },
                    root: owner.clone(),
                    lexical: primary.lexical_graph().to_vec(),
                    exports: first.lexical_exports().to_vec(),
                    instances: first.instances().clone(),
                    family_closure: first.family_closure().to_vec(),
                },
                &[],
                settlement,
            )
        })
        .unwrap();
        let lexical = crate::compiler_world::CompilerWorldLexicalSurface::from_import_lines(
            Vec::new(),
            Some(crate::compiler_world::WorldDeclarationSelection::Recovered(
                Arc::new(recovered),
            )),
        )
        .unwrap();
        let store = MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        lexical.materialize(primary, &mut materializer).unwrap();
        assert!(
            matches!(
                lexical.materialize(foreign, &mut materializer),
                Err(CompileError::ExtractFailed(_))
            ),
            "a distinct actual product must fail the writer's source validation"
        );
    }

    #[test]
    fn unavailable_value_winners_commit_to_one_lexical_root_until_superseded() {
        let primary = ExactDeclarationContext::new(&[], &[], Vec::new()).unwrap();
        let lexical = CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None).unwrap();
        let root = |surface: &CompilerWorldLexicalSurface| {
            let store = MemoryBlockstore::new();
            let mut materializer = Materializer::new(&store);
            surface.materialize(&primary, &mut materializer).unwrap()
        };
        let lost = |names: &[&str]| {
            lexical
                .clone()
                .with_unavailable_values(names.iter().map(|name| (*name).to_owned()))
        };
        let inherited = lost(&["id", "answer"]).unwrap();
        assert_eq!(root(&lexical), root(&lost(&[]).unwrap()));
        assert_ne!(root(&lexical), root(&inherited));
        assert_eq!(root(&inherited), root(&lost(&["answer", "id"]).unwrap()));
        assert!(lost(&["answer", "answer"]).is_err());
        assert!(lost(&[""]).is_err());
        assert!(lost(&["a\0b"]).is_err());

        let mut next = inherited.clone();
        assert!(!next.unavailable.supersede(["other"]));
        assert_eq!(root(&next), root(&inherited));
        assert!(next.unavailable.supersede(["answer"]));
        assert_eq!(root(&next), root(&lost(&["id"]).unwrap()));
        assert!(next.unavailable.supersede(["id"]));
        assert_eq!(root(&next), root(&lexical));
        assert_eq!(next.unavailable.metadata_bytes, 0);
        assert_ne!(root(&next), root(&inherited));
    }

    #[test]
    fn lexical_surface_preserves_order_qualification_and_explicit_empty_imports() {
        let primary = ExactDeclarationContext::new(&[], &[], Vec::new()).unwrap();
        let root = |imports: &[&str]| {
            let store = MemoryBlockstore::new();
            let mut materializer = Materializer::new(&store);
            CompilerWorldLexicalSurface::from_import_lines(
                imports.iter().map(|spec| (*spec).to_owned()).collect(),
                None,
            )
            .unwrap()
            .materialize(&primary, &mut materializer)
            .unwrap()
        };
        assert_eq!(
            root(&["import Data.List ()"]),
            root(&["import Data.List ()"])
        );
        assert_ne!(root(&[]), root(&["import Data.List ()"]));
        assert_ne!(
            root(&["import Data.List"]),
            root(&["import qualified Data.List as L"])
        );
        assert_ne!(
            root(&["import Data.List hiding (map)"]),
            root(&["import Data.List"])
        );
        assert_ne!(
            root(&["import Data.List", "import Data.Maybe"]),
            root(&["import Data.Maybe", "import Data.List"])
        );
        for raw_spec in [
            "Data.List",
            "qualified Data.List as L",
            "imported Data.List",
        ] {
            assert!(CompilerWorldLexicalSurface::from_import_lines(
                vec![raw_spec.to_owned()],
                None,
            )
            .is_err());
        }
    }

    #[test]
    fn observation_lexical_fact_binds_profile_fragment_and_ordered_imports() {
        let primary = ExactDeclarationContext::new(&[], &[], Vec::new()).unwrap();
        let root = |observation: Option<Arc<WorldObservationScaffold>>| {
            let store = MemoryBlockstore::new();
            let mut materializer = Materializer::new(&store);
            CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None)
                .unwrap()
                .with_observation(observation)
                .unwrap()
                .materialize(&primary, &mut materializer)
                .unwrap()
        };
        let fact = |profile, fragment: &str, imports: &[&str]| {
            Arc::new(
                WorldObservationScaffold::new(
                    profile,
                    Arc::from(fragment),
                    imports.iter().map(|spec| (*spec).to_owned()).collect(),
                    None,
                    None,
                )
                .unwrap(),
            )
        };
        let workbench = || {
            fact(
                WorldObservationProfile::Workbench,
                "type ActorEffects = '[]",
                &["Data.List", "Data.Maybe"],
            )
        };
        let original = root(Some(workbench()));
        assert_eq!(original, root(Some(workbench())));
        assert_ne!(original, root(None));
        assert_ne!(
            original,
            root(Some(fact(
                WorldObservationProfile::HostCarrier,
                "type ActorEffects = '[]",
                &["Data.List", "Data.Maybe"]
            )))
        );
        assert_ne!(
            original,
            root(Some(fact(
                WorldObservationProfile::Workbench,
                "type ActorEffects = '[Introspection]",
                &["Data.List", "Data.Maybe"]
            )))
        );
        assert_ne!(
            original,
            root(Some(fact(
                WorldObservationProfile::Workbench,
                "type ActorEffects = '[]",
                &["Data.Maybe", "Data.List"]
            )))
        );
    }

    #[test]
    fn observation_lexical_fact_rejects_malformed_protected_source_fields() {
        for (fragment, imports) in [
            ("", vec![]),
            ("a\0b", vec![]),
            (
                "type R = '[]",
                vec!["Data.List\nimport Data.Maybe".to_owned()],
            ),
        ] {
            assert!(WorldObservationScaffold::new(
                WorldObservationProfile::Workbench,
                Arc::from(fragment),
                imports,
                None,
                None,
            )
            .is_err());
        }
    }

    fn captured_sources(body: &[u8], origin: &[u8]) -> CapturedCompilerSources {
        let root = CapturedCompilerSourceRoot {
            manifest: SourceRootManifest::from_file_digests([(
                PathBuf::from("Module.hs"),
                blake3::hash(body).to_hex().to_string(),
            )])
            .unwrap(),
            bodies: BTreeMap::from([(PathBuf::from("Module.hs"), Arc::<[u8]>::from(body))]),
        };
        CapturedCompilerSources::from_captured_roots(vec![root], Arc::from(origin), Arc::new(()))
            .unwrap()
    }

    fn identity(
        history: &ReachableBlocks,
        sources: &CapturedCompilerSources,
        producer: &[u8; 32],
        profile: &[u8; 32],
        query_scope: u64,
    ) -> [u8; 32] {
        let roots = history.roots();
        assert_eq!(roots.len(), 4);
        world_digest(
            &world_restoration_product(
                &SemanticRoots {
                    primary: roots[0],
                    associations: roots[1],
                    bindings: roots[2],
                    lexical: roots[3],
                },
                sources.seal(),
                producer,
                profile,
                query_scope,
            )
            .unwrap(),
        )
    }

    #[test]
    fn semantic_world_identity_ignores_restoration_work_counters() {
        let store = MemoryBlockstore::new();
        let mut materializer = Materializer::new(&store);
        let leaf = materializer.materialize_value(&("leaf", 0u64)).unwrap();
        let context = materializer
            .materialize_value(&("context", vec![leaf]))
            .unwrap();
        let associations = materializer
            .materialize_value(&("associations", vec![leaf, leaf]))
            .unwrap();
        let bindings = materializer
            .materialize_value(&("bindings", vec![leaf]))
            .unwrap();
        let lexical = materializer
            .materialize_value(&("lexical", vec![leaf]))
            .unwrap();
        let extra = materializer.materialize_value(&("extra", 1u64)).unwrap();
        let transient = materializer
            .materialize_value(&(
                "transient",
                vec![context, associations, bindings, lexical, extra],
            ))
            .unwrap();
        let staged = materializer.finish().unwrap();
        let roots = vec![context, associations, bindings, lexical];

        // Same final semantic roots, three materially different restoration
        // histories.
        let cold = ReachableBlocks::default()
            .replace_roots(&staged, roots.clone())
            .unwrap();
        // Identical roots on a no-op replacement reset the work counters.
        let reused = cold.replace_roots(&staged, roots.clone()).unwrap();
        // Linking a superset closure first means the final replacement verifies
        // no bytes and unlinks the transient root.
        let reordered = ReachableBlocks::default()
            .replace_roots(&staged, vec![transient])
            .unwrap()
            .replace_roots(&staged, roots.clone())
            .unwrap();

        assert_eq!(cold.roots(), roots.as_slice());
        assert_eq!(reused.roots(), roots.as_slice());
        assert_eq!(reordered.roots(), roots.as_slice());

        let cold_work = cold.work();
        let reused_work = reused.work();
        let reordered_work = reordered.work();
        assert_eq!(reused_work, FrontierWork::default());
        assert_eq!((cold_work.link_visits, cold_work.unlink_visits), (9, 0));
        assert_eq!(
            (reordered_work.link_visits, reordered_work.unlink_visits),
            (4, 6)
        );
        assert!(cold_work.verified_bytes > 0 && cold_work.decoded_bytes > 0);
        assert_eq!(
            (reordered_work.verified_bytes, reordered_work.decoded_bytes),
            (0, 0)
        );
        assert_ne!(cold_work, reused_work);
        assert_ne!(cold_work, reordered_work);

        let source = captured_sources(b"module Module where\nx = 1\n", b"origin-a");
        let producer = [7; 32];
        let profile = [8; 32];
        let query_scope = 11;
        let cold_identity = identity(&cold, &source, &producer, &profile, query_scope);
        assert_eq!(
            identity(&reused, &source, &producer, &profile, query_scope),
            cold_identity
        );
        assert_eq!(
            identity(&reordered, &source, &producer, &profile, query_scope),
            cold_identity
        );

        let changed_root = cold
            .replace_roots(&staged, vec![context, associations, extra, lexical])
            .unwrap();
        assert_ne!(
            identity(&changed_root, &source, &producer, &profile, query_scope),
            cold_identity
        );
        let changed_lexical = cold
            .replace_roots(&staged, vec![context, associations, bindings, extra])
            .unwrap();
        assert_ne!(
            identity(&changed_lexical, &source, &producer, &profile, query_scope),
            cold_identity
        );
        let changed_source = captured_sources(b"module Module where\nx = 2\n", b"origin-a");
        assert_ne!(
            identity(&cold, &changed_source, &producer, &profile, query_scope),
            cold_identity
        );
        assert_ne!(
            identity(&cold, &source, &producer, &[9; 32], query_scope),
            cold_identity
        );
        assert_ne!(
            identity(&cold, &source, &[10; 32], &profile, query_scope),
            cold_identity
        );
        assert_ne!(
            identity(&cold, &source, &producer, &profile, query_scope + 1),
            cold_identity
        );
    }
}
