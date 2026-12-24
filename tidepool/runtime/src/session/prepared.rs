//! Runtime ownership for validated prepared-STG execution artifacts.
//!
//! Here `prepared` refers to the GHC prepared-STG handoff. It is distinct from
//! cell preparation in `workbench.rs` and `resident_workbench.rs`.
//!
//! Parsing, linking, compiled-owner construction, execution, cancellation,
//! disposition, and retained-program reuse cross this boundary in that order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{atomic::AtomicBool, Arc, OnceLock};

use tidepool_bridge::{BridgeError, HaskellValue, HaskellVisitor};
use tidepool_codegen::binding_table::{BindingEntry, BindingTable, BoundValue};

#[path = "prepared/closed.rs"]
mod closed;
pub(super) use closed::{
    ClosedInstantiationPlan, ClosedNativeDefinition, ClosedPackageDefinition,
    NativeInstallationSource, NativeInstallationSources, NativeInstantiation,
    NativeInstantiationPlan, RetainedNativeRequirement, SelectedHistoricalNativeSources,
};

use super::binding_table::BindingIndex;
use super::resident::NativeSourceCustody;
use tidepool_codegen::machine_state::MachineFailure;
use tidepool_codegen::prepared_program::{
    BatchImport, BatchLeaseRequest, BatchProgram, CollectionPressure, CompileError,
    CompiledProgram, DefinitionFacts, DemandError, ExecutionError, ImageRegistry, ImportBindings,
    ManagedBuilder, ManagedField, ManagedNode, NativeInstanceAttachment, NativeInstanceLease,
    Parcel, ParkRequest, PreparedCallOptions, PreparedFrameEvidence, PreparedHandle, PreparedInput,
    PreparedMachine, PreparedMachineOptions, PreparedOuter as CodegenPreparedOuter,
    PreparedReplyEvidence, PreparedResult, PreparedResultBatch, ProgramId, RunOptions,
    SourceBinder, MAX_ANSWER_DEPTH,
};
// Re-exported: callers of this module's resource-scope cancellation API
// (`open_realm`/`cancel_handle`/`close_realm`) need both types without a
// separate `tidepool_codegen` dependency of their own.
pub use tidepool_codegen::machine::CancelHandle;
pub use tidepool_codegen::machine::MachineDisposition;
use tidepool_codegen::suspension::ContinuationId;
pub use tidepool_codegen::suspension::{RealmId, ValueHandle};
use tidepool_repr::execution_schema::{
    link_program, CachedHomeOwner, ConstructorIdentity, ConstructorReply, DefinitionsView, Group,
    HeapRhs, ImportOwner, ImportedValue, JsonLayout, LinkError, MachineImports, ParseError,
    PreparedProgram, RuntimeRep, Signature, SiteDelivery, SiteRow, SymbolIdentity, TypeIdentity,
    TypeNodeId, TypeVersion, ValueId,
};
use tidepool_repr::type_graph::{
    DataView, DeclarationForm as GraphDeclarationForm, GraphLimits, TypeCursor, TypeEdge,
    TypeGraph, TypeGraphError, TypeLiteral as GraphTypeLiteral, TypeNode as GraphTypeNode,
    TypeNodeId as GraphTypeNodeId, TypeView, TypeWorkBudget,
};
use tidepool_repr::{DataConId, DataConTable, Literal, PrincipalId, SessionVarId};

use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};

use super::turn::{
    PREPARED_APPLY_ENTRY_TARGET, PREPARED_APPLY_VALUE_TARGET, PREPARED_RESUME_TARGET,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedFailureKind {
    Rejected,
    Language,
    Cancelled,
    Integrity,
}

/// The owning prepared operation that failed, before or during execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedFailureStage {
    Install,
    Run,
}

/// Bounded reply roots observed at a refused installation. These diagnostics
/// neither establish type equality nor authorize an alternate reply owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConstructorReplyConflictEvidence {
    pub constructor: Option<ConstructorIdentity>,
    pub existing: ConstructorReplyObservation,
    pub incoming: ConstructorReplyObservation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConstructorReplyObservation {
    AtSite,
    Static {
        node: TypeNodeId,
        shape: ReplyTypeObservation,
        input_site: Option<(u32, u32, Option<u32>)>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReplyTypeObservation {
    Refused(TypeGraphError),
    Data {
        family: TypeIdentity,
        argument_count: usize,
        constructor_count: usize,
    },
    Text,
    Integer,
    Natural,
    Scalar(RuntimeRep),
    Unconstructible {
        reason: String,
        rendered: String,
    },
}

/// The first refused comparison, in the site's normal admission order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SiteConflictBoundary {
    Delivery,
    InputArity,
    Wire,
    Input { ordinal: usize },
}

/// Bounded observations of a refused site admission, never compatibility or
/// authority evidence. Root summaries need not expose a nested difference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiteConflictEvidence {
    pub boundary: SiteConflictBoundary,
    pub existing: SiteRowObservation,
    pub incoming: SiteRowObservation,
    pub graph: Option<SiteGraphComparison>,
}

/// Finite syntax observations supplement root summaries; even no observed
/// difference does not establish normalized compatibility.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SiteGraphComparison {
    Refused(TypeGraphError),
    NoDifferenceObserved,
    Difference {
        path: Vec<TypeEdge>,
        path_truncated: bool,
        edges: Option<(Option<TypeEdge>, Option<TypeEdge>)>,
        existing: SiteGraphNodeObservation,
        incoming: SiteGraphNodeObservation,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiteGraphNodeObservation {
    pub node: usize,
    pub metadata: GraphTypeNode,
    /// Original binder/parameter count when its diagnostic prefix is capped.
    pub sequence_length: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiteRowObservation {
    pub origin: String,
    pub ordinal: u64,
    pub delivery: SiteDelivery,
    pub input_arity: usize,
    /// Present only for the wire or ordered input comparison that refused.
    pub compared_type: Option<SiteTypeObservation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiteTypeObservation {
    pub node: TypeNodeId,
    pub shape: ReplyTypeObservation,
}

/// The package evidence observed when a sealed package owner cannot be
/// resolved. These facts explain the refusal; they never authorize a fallback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CertifiedPackageOwnerEvidence {
    RetainedExport {
        interface_digest: Option<[u8; 32]>,
    },
    TargetDefinition {
        present: bool,
        interfaces_match: bool,
        interface_digest: Option<[u8; 32]>,
        diagnostic: Option<Box<CertifiedPackageOwnerDiagnostic>>,
    },
    DeclarationMismatch {
        declaration: SymbolIdentity,
    },
    ConflictingPackageProof {
        previous_interface_digest: [u8; 32],
    },
    ConflictingTargetDefinition {
        previous_binding: ValueId,
        requested_binding: ValueId,
        previous_interface_digest: [u8; 32],
        requested_interface_digest: [u8; 32],
    },
}

/// Bounded source facts captured when a package owner is not exportable from
/// either retained machine state or the sealed target. This is diagnostic
/// evidence only; none of these facts authorize an alternate owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CertifiedPackageOwnerDiagnostic {
    pub target_globals: Vec<PackageTargetGlobalFact>,
    pub target_globals_omitted: usize,
    pub target_global_count: usize,
    pub target_owner_count: usize,
    pub demanded_groups: Vec<PackageDemandedGroupFact>,
    pub demanded_groups_omitted: usize,
    pub demanded_group_count: usize,
    pub target_top: PackageTargetTopFact,
    pub retained_export: PackageRetainedExportFact,
    pub target_interfaces_match: bool,
    pub target_interface_digest: Option<[u8; 32]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageTargetGlobalFact {
    pub identity: SymbolIdentity,
    pub required_generation: Option<u64>,
    pub owner: Option<ImportOwner>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageDemandedGroupFact {
    pub owner: CachedHomeOwner,
    pub original_ordinal: u32,
    pub imports: Vec<PackageDemandedImportFact>,
    pub imports_omitted: usize,
    pub import_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageDemandedImportFact {
    pub position: usize,
    pub owner: ImportOwner,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageTargetTopKind {
    Absent,
    Bytes,
    Constructor,
    Function,
    Thunk,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageTargetTopExportability {
    Exportable,
    Absent,
    NotValueNamespace,
    HomeUnit,
    ByteLiteralNotAdmitted,
    ConstructorNotLifted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageTargetTopFact {
    pub kind: PackageTargetTopKind,
    pub exportability: PackageTargetTopExportability,
    pub literal_admitted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageRetainedExportFact {
    Missing,
    Present {
        interface_digest: Option<[u8; 32]>,
        protected_interface_matches: bool,
    },
}

const PACKAGE_DIAGNOSTIC_TARGET_GLOBAL_LIMIT: usize = 256;
const PACKAGE_DIAGNOSTIC_GROUP_LIMIT: usize = 128;
const PACKAGE_DIAGNOSTIC_IMPORT_LIMIT: usize = 2048;

#[derive(Clone, Copy)]
struct PackageOwnerDiagnosticLimits {
    target_globals: usize,
    groups: usize,
    imports: usize,
}

impl Default for PackageOwnerDiagnosticLimits {
    fn default() -> Self {
        Self {
            target_globals: PACKAGE_DIAGNOSTIC_TARGET_GLOBAL_LIMIT,
            groups: PACKAGE_DIAGNOSTIC_GROUP_LIMIT,
            imports: PACKAGE_DIAGNOSTIC_IMPORT_LIMIT,
        }
    }
}

/// Diagnostic facts from the exact selected occurrence whose source is absent.
/// Counts and one site identify the refusal without retaining a whole site table.
#[derive(Debug)]
pub struct MissingHistoricalNativeSource {
    pub acquired: tidepool_toolchain::linked_native::NativeOccurrenceId,
    pub code: tidepool_repr::native_code::NativeCodeId,
    pub owner: Option<CachedHomeOwner>,
    pub site_count: usize,
    pub first_site: Option<u64>,
}

#[derive(Debug)]
pub enum CertifiedTargetOwnershipRefusal {
    Unspecified,
    MissingHistoricalSource(Box<MissingHistoricalNativeSource>),
}

impl std::fmt::Display for CertifiedTargetOwnershipRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unspecified => Ok(()),
            Self::MissingHistoricalSource(detail) => write!(
                f,
                ": missing historical source; acquired={:?}; code={:?}; owner={:?}; site_count={}; first_site={:?}",
                detail.acquired, detail.code, detail.owner, detail.site_count, detail.first_site
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PreparedRuntimeError {
    #[error(transparent)]
    SourceAdmission(#[from] super::SourceAdmissionError),
    #[error("checked runtime inputs refused: {0}")]
    CheckedInputs(#[source] Box<super::SessionError>),
    #[error(transparent)]
    ConstructorMetadata(#[from] tidepool_repr::datacon_table::ConstructorMetadataMismatch),
    #[error(transparent)]
    ConstructorMetadataCollision(#[from] tidepool_repr::datacon_table::DataConCollision),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Link(Box<LinkError>),
    #[error("prepared execution cancelled")]
    Cancelled,
    #[error("prepared compilation rejected: {0}")]
    Compile(CompileError),
    #[error("native source evidence refused: {0}")]
    NativeSourceEvidence(#[source] Box<tidepool_toolchain::CompileError>),
    #[error("prepared installation failed: {0}")]
    Install(ExecutionError),
    #[error("prepared installation refused: {primary}; cleanup unconfirmed: {cleanup}")]
    InstallCleanup {
        #[source]
        primary: Box<PreparedRuntimeError>,
        cleanup: Box<PreparedRuntimeError>,
    },
    #[error(transparent)]
    Demand(DemandError),
    #[error("installation lacks the exact prepared native image")]
    MissingPreparedNativeImage,
    #[error("prepared type evidence refused: {0}")]
    TypeEvidence(#[from] TypeGraphError),
    #[error("request access site {site} type evidence refused: {source}")]
    RequestScopeTypeEvidence {
        site: u64,
        #[source]
        source: TypeGraphError,
    },
    #[error("no exact live owner for certified import {0:?}")]
    MissingCertifiedOwner(ImportOwner),
    #[error("retained input {id:?} has no paired runtime source provenance")]
    MissingRetainedSource { id: SessionVarId },
    #[error("certified package owner {owner:?} has no exact source: {evidence:?}")]
    CertifiedPackageOwnerUnavailable {
        owner: ImportOwner,
        evidence: CertifiedPackageOwnerEvidence,
    },
    #[error(
        "no exact live owner for certified retained import {identity:?} at generation {generation}"
    )]
    MissingRetainedCertifiedOwner {
        identity: SymbolIdentity,
        generation: u64,
    },
    #[error("certified target ownership refused at {site}{reason}")]
    CertifiedTargetOwners {
        site: &'static std::panic::Location<'static>,
        reason: CertifiedTargetOwnershipRefusal,
    },
    #[error("certified programs disagree on the resident Settled constructor identities")]
    ConflictingSettledConstructors,
    #[error("certified install includes a source group unreachable from its target")]
    UnreachableCertifiedGroup,
    #[error("certified source installation targeted a closed or conflicting lexical scope")]
    SourceScopeAdmission,
    #[error("lexical scope has multiple mutable instances for certified source {0:?}")]
    AmbiguousSourceInstance(SourceBinder),
    #[error("lexical scope has multiple mutable instances for certified group {owner:?} ordinal {ordinal}")]
    AmbiguousSourceGroup {
        owner: tidepool_repr::execution_schema::CachedHomeOwner,
        ordinal: u32,
    },
    #[error("certified source owner differs from the selected original group for {0:?}")]
    InvalidCertifiedSourceOwner(SourceBinder),
    #[error("prepared execution failed: {0}")]
    Run(#[from] ExecutionError),
    #[error("session binding {0:?} is not a live prepared binding")]
    UnknownBinding(SessionVarId),
    #[error(
        "a managed argument's handle is not live under realm {realm:?}: it was minted under a \
         different runtime resource scope (or already released)"
    )]
    CrossRealmArgument { realm: RealmId },
    /// A turn program whose entry is not the settled scaffold
    /// (`Tidepool.Internal.Resume.Settled`), or whose settled layer did not
    /// have the declared shape. Every turn template defines `__prepared`,
    /// so this is a stale or foreign artifact, never a user error.
    #[error("prepared program {program:?} has no settled entry layer: {detail}")]
    UnsettledEntry {
        program: ProgramId,
        detail: &'static str,
    },
    /// An operation requires the prepared machine before its first program
    /// has installed it.
    #[error("the prepared machine is not installed")]
    MachineNotInstalled,
    /// One artifact declares the same typed site twice with different
    /// evidence: a projection defect, refused before anything installs.
    #[error("the artifact declares typed site {site} twice with different evidence: {evidence:?}")]
    DuplicateSite {
        site: u64,
        evidence: Box<SiteConflictEvidence>,
    },
    /// A pattern bind's settled value did not carry one managed field per
    /// GHC binder. The extractor projects the binders as one tuple, so this
    /// is a stale or foreign artifact, never a user error.
    #[error("pattern bind produced {fields} fields for {binders} GHC binders")]
    ProjectionShape { binders: usize, fields: usize },
    /// A program being installed declares a typed site another installed
    /// program already declares with different evidence (delivery, wire or
    /// input types). Installation is refused before anything is published;
    /// the existing owner stays canonical.
    #[error("typed site {site} is already installed by program {owner:?} with different evidence: {evidence:?}")]
    SiteConflict {
        site: u64,
        owner: ProgramId,
        evidence: Box<SiteConflictEvidence>,
    },
    /// A suspended request named a typed site no installed program declares.
    /// The request and continuation were released; nothing was parked.
    #[error("the suspended request names typed site {site}, which no installed program declares")]
    UnknownSite { site: u64 },
    /// A suspended request is not a constructor, so it names no site and no
    /// verb. The request and continuation were released; nothing was parked.
    #[error("the suspended request {constructor} names no typed site or verb")]
    UntypedRequest { constructor: String },
    #[error("request constructor {constructor:?} has no compiler-issued reply evidence")]
    MissingReplyEvidence { constructor: DataConId },
    #[error("request constructor {constructor:?} has a malformed first RequestSite carrier")]
    MalformedRequestSite { constructor: DataConId },
    #[error(
        "reply evidence for constructor {constructor:?} conflicts with installed program {owner:?}: {evidence:?}"
    )]
    ConstructorReplyConflict {
        constructor: DataConId,
        owner: ProgramId,
        evidence: Box<ConstructorReplyConflictEvidence>,
    },
    #[error("duplicate reply evidence for constructor {constructor:?}: {evidence:?}")]
    DuplicateConstructorReply {
        constructor: DataConId,
        evidence: Box<ConstructorReplyConflictEvidence>,
    },
    #[error("program {owner:?} has no reply site row {row}")]
    MissingReplySiteRow { owner: ProgramId, row: usize },
    /// The turn suspended under `HandleOrError`. The prepared route parks
    /// nothing under that policy: handled effects are answered from the
    /// parked frame ([`crate::session::ResidentSession`] offers every parked
    /// request to the session's handler stack), so a run that must not park
    /// cannot be handled either.
    #[error("the turn requested an effect under HandleOrError; the prepared route parks nothing under that policy")]
    UnhandledRequest,
    /// A one-shot synchronous driver reached async work and has no executor
    /// or retained completion channel to run it.
    #[error("deferred effect requires an async host")]
    DeferredRequiresAsyncHost,
    /// The session's effect handler stack claimed a parked request and then
    /// failed. The frame was aborted; nothing stays parked.
    #[error("effect handler for `{constructor}` failed: {detail}")]
    Handler { constructor: String, detail: String },
    /// The program that produced a suspension admits no resume entry, so its
    /// continuation could never be re-entered. Every turn template defines
    /// the entry; this is a stale or foreign artifact, never a user error.
    #[error("program {program:?} admits no `{entry}` entry, so its suspension cannot be parked")]
    NoResumeEntry {
        program: ProgramId,
        entry: &'static str,
    },
    /// A host-built answer was offered to a site whose delivery is not a host
    /// answer (a live re-entry, an exit-cell fill or a terminal capture).
    /// The frame stays parked.
    #[error("typed site {site} is delivered by {delivery:?}, not by a host-built answer")]
    AnswerDelivery { site: u64, delivery: SiteDelivery },
    /// The answer names a constructor outside the site's declared family
    /// closure (the wrong family, or a constructor the type's rows do not
    /// admit). The frame stays parked.
    #[error("reply {site} does not admit constructor {host_id:?} in its answer")]
    AnswerConstructor {
        site: ReplyTarget,
        host_id: DataConId,
    },
    /// The answer's shape does not match the site's type evidence (a literal
    /// where a constructor is required, a field count or scalar width
    /// mismatch, a byte array, or excessive nesting). The frame stays parked.
    #[error("reply {site} rejects the answer: {detail}")]
    AnswerShape {
        site: ReplyTarget,
        detail: &'static str,
    },
    /// The answer reaches a type the host cannot construct. The frame stays
    /// parked.
    #[error("reply {site} has an unconstructible answer type: {reason}")]
    AnswerUnconstructible { site: ReplyTarget, reason: String },
    #[error("reply {site} type evidence refused: {source}")]
    AnswerTypeEvidence {
        site: ReplyTarget,
        #[source]
        source: TypeGraphError,
    },
    /// Structural conversion failed at the dispatch/resume boundary. The
    /// frame stays parked and no answer root is published.
    #[error("reply {site} rejects its structural answer: {source}")]
    AnswerRejected {
        site: ReplyTarget,
        #[source]
        source: tidepool_bridge::BridgeError,
    },
    /// A resumed handle (bare or framed) is not live in this engine's
    /// ledger: unknown, released, or minted under a different engine. The
    /// frame stays parked.
    #[error("resume delivered a handle that is not live in this engine's ledger")]
    UnknownHandle,
    #[error("resume requires a lifted answer, received {actual:?}")]
    AnswerRepresentation { actual: RuntimeRep },
    /// A host value could not be streamed into the authenticated managed
    /// builder. No binding root is published on this path.
    #[error("host value mount rejected: {detail}")]
    HostMount { detail: String },
    /// [`PreparedEngine::run_rooted_entry`]/[`PreparedEngine::run_rooted_application`]
    /// found no installed program that both owns the rooted closure's object
    /// and admits the generic apply roots, and no OTHER installed program
    /// admits them either. Every executable template emits
    /// `__applyEntry`/`__applyValue` beside its settled scaffold, so this is
    /// only reachable before any program is installed.
    #[error(
        "no installed program admits `{}`/`{}`, so a rooted apply has nowhere to run",
        PREPARED_APPLY_ENTRY_TARGET,
        PREPARED_APPLY_VALUE_TARGET
    )]
    NoHostingProgram,
    /// The program hosting a rooted apply admits no `__applyEntry` entry.
    /// Every executable template defines it beside its settled scaffold;
    /// this is a stale or foreign artifact, never a user error.
    #[error("program {program:?} admits no `{entry}` entry, so a rooted apply cannot run")]
    NoApplyEntryEntry {
        program: ProgramId,
        entry: &'static str,
    },
    /// The program hosting a rooted apply admits no `__applyValue` entry. See
    /// [`Self::NoApplyEntryEntry`].
    #[error("program {program:?} admits no `{entry}` entry, so a rooted apply cannot run")]
    NoApplyValueEntry {
        program: ProgramId,
        entry: &'static str,
    },
}

impl From<DemandError> for PreparedRuntimeError {
    fn from(error: DemandError) -> Self {
        match error {
            DemandError::MissingPreparedNativeImage => Self::MissingPreparedNativeImage,
            error => Self::Demand(error),
        }
    }
}

impl PreparedRuntimeError {
    // Preserve the originating guard even when a higher layer retains only
    // this error. Diagnostics never decide authority or recovery behavior.
    #[track_caller]
    pub(in crate::session) fn certified_target_owners() -> Self {
        Self::CertifiedTargetOwners {
            site: std::panic::Location::caller(),
            reason: CertifiedTargetOwnershipRefusal::Unspecified,
        }
    }

    #[track_caller]
    fn missing_historical_source(
        acquired: tidepool_toolchain::linked_native::NativeOccurrenceId,
        code: tidepool_repr::native_code::NativeCodeId,
        owner: Option<CachedHomeOwner>,
        sites: &[SiteRow],
    ) -> Self {
        Self::CertifiedTargetOwners {
            site: std::panic::Location::caller(),
            reason: CertifiedTargetOwnershipRefusal::MissingHistoricalSource(Box::new(
                MissingHistoricalNativeSource {
                    acquired,
                    code,
                    owner,
                    site_count: sites.len(),
                    first_site: sites.first().map(|site| site.site),
                },
            )),
        }
    }

    pub(in crate::session) fn after_install_abort(self, cleanup: Result<(), Self>) -> Self {
        match cleanup {
            Ok(()) => self,
            Err(cleanup) => Self::InstallCleanup {
                primary: Box::new(self),
                cleanup: Box::new(cleanup),
            },
        }
    }

    #[must_use]
    pub fn stage(&self) -> PreparedFailureStage {
        match self {
            Self::SourceAdmission(_)
            | Self::CheckedInputs(_)
            | Self::Parse(_)
            | Self::ConstructorMetadata(_)
            | Self::ConstructorMetadataCollision(_)
            | Self::Link(_)
            | Self::Compile(_)
            | Self::NativeSourceEvidence(_)
            | Self::Install(_)
            | Self::InstallCleanup { .. }
            | Self::Demand(_)
            | Self::MissingPreparedNativeImage
            | Self::TypeEvidence(_)
            | Self::MissingCertifiedOwner(_)
            | Self::MissingRetainedSource { .. }
            | Self::CertifiedPackageOwnerUnavailable { .. }
            | Self::MissingRetainedCertifiedOwner { .. }
            | Self::CertifiedTargetOwners { .. }
            | Self::ConflictingSettledConstructors
            | Self::UnreachableCertifiedGroup
            | Self::SourceScopeAdmission
            | Self::AmbiguousSourceInstance(_)
            | Self::AmbiguousSourceGroup { .. }
            | Self::InvalidCertifiedSourceOwner(_)
            | Self::DuplicateSite { .. }
            | Self::SiteConflict { .. }
            | Self::ConstructorReplyConflict { .. }
            | Self::DuplicateConstructorReply { .. } => PreparedFailureStage::Install,
            Self::Cancelled
            | Self::Run(_)
            | Self::UnknownBinding(_)
            | Self::CrossRealmArgument { .. }
            | Self::UnsettledEntry { .. }
            | Self::MachineNotInstalled
            | Self::ProjectionShape { .. }
            | Self::UnknownSite { .. }
            | Self::UntypedRequest { .. }
            | Self::MissingReplyEvidence { .. }
            | Self::MalformedRequestSite { .. }
            | Self::MissingReplySiteRow { .. }
            | Self::UnhandledRequest
            | Self::DeferredRequiresAsyncHost
            | Self::Handler { .. }
            | Self::NoResumeEntry { .. }
            | Self::AnswerDelivery { .. }
            | Self::AnswerConstructor { .. }
            | Self::AnswerShape { .. }
            | Self::AnswerUnconstructible { .. }
            | Self::AnswerTypeEvidence { .. }
            | Self::RequestScopeTypeEvidence { .. }
            | Self::AnswerRejected { .. }
            | Self::UnknownHandle
            | Self::AnswerRepresentation { .. }
            | Self::HostMount { .. }
            | Self::NoHostingProgram
            | Self::NoApplyEntryEntry { .. }
            | Self::NoApplyValueEntry { .. } => PreparedFailureStage::Run,
        }
    }

    #[must_use]
    pub fn kind(&self) -> PreparedFailureKind {
        match self {
            Self::Parse(_)
            | Self::ConstructorMetadata(_)
            | Self::ConstructorMetadataCollision(_)
            | Self::Link(_)
            | Self::Demand(_)
            | Self::MissingCertifiedOwner(_)
            | Self::MissingRetainedSource { .. }
            | Self::CertifiedPackageOwnerUnavailable { .. }
            | Self::MissingRetainedCertifiedOwner { .. }
            | Self::CertifiedTargetOwners { .. }
            | Self::ConflictingSettledConstructors
            | Self::UnreachableCertifiedGroup
            | Self::SourceScopeAdmission
            | Self::AmbiguousSourceInstance(_)
            | Self::AmbiguousSourceGroup { .. }
            | Self::InvalidCertifiedSourceOwner(_)
            | Self::UnknownBinding(_)
            | Self::UnsettledEntry { .. }
            | Self::MachineNotInstalled
            | Self::DuplicateSite { .. }
            | Self::ProjectionShape { .. }
            | Self::SiteConflict { .. }
            | Self::ConstructorReplyConflict { .. }
            | Self::DuplicateConstructorReply { .. }
            | Self::UnknownSite { .. }
            | Self::UntypedRequest { .. }
            | Self::MissingReplyEvidence { .. }
            | Self::MalformedRequestSite { .. }
            | Self::MissingReplySiteRow { .. }
            | Self::UnhandledRequest
            | Self::DeferredRequiresAsyncHost
            | Self::NoResumeEntry { .. }
            | Self::AnswerDelivery { .. }
            | Self::AnswerConstructor { .. }
            | Self::AnswerShape { .. }
            | Self::AnswerUnconstructible { .. }
            | Self::AnswerRejected { .. }
            | Self::UnknownHandle
            | Self::AnswerRepresentation { .. }
            | Self::HostMount { .. }
            | Self::NoHostingProgram
            | Self::NoApplyEntryEntry { .. }
            | Self::NoApplyValueEntry { .. }
            | Self::CrossRealmArgument { .. } => PreparedFailureKind::Rejected,
            Self::TypeEvidence(source)
            | Self::AnswerTypeEvidence { source, .. }
            | Self::RequestScopeTypeEvidence { source, .. } => match source {
                TypeGraphError::TraversalWork | TypeGraphError::Limit(_) => {
                    PreparedFailureKind::Rejected
                }
                _ => PreparedFailureKind::Integrity,
            },
            Self::MissingPreparedNativeImage | Self::InstallCleanup { .. } => {
                PreparedFailureKind::Integrity
            }
            Self::Cancelled => PreparedFailureKind::Cancelled,
            Self::Compile(_)
            | Self::NativeSourceEvidence(_)
            | Self::SourceAdmission(_)
            | Self::CheckedInputs(_) => PreparedFailureKind::Rejected,
            // A handler fault is this turn's own failure, so the machine stays reusable.
            Self::Handler { .. } => PreparedFailureKind::Language,
            Self::Install(error) | Self::Run(error) => match error {
                ExecutionError::MissingEntry(_)
                | ExecutionError::Unsupported(_)
                | ExecutionError::Arguments { .. }
                | ExecutionError::ArgumentRepresentation { .. }
                | ExecutionError::UnknownPreparedHandle
                | ExecutionError::ImportShape { .. }
                | ExecutionError::BatchSourceContract(_)
                | ExecutionError::BatchImportContract(_)
                | ExecutionError::DescriptorShape { .. }
                | ExecutionError::HostIdConflict { .. }
                | ExecutionError::ForeignExternals
                | ExecutionError::BorrowedParcelCode
                | ExecutionError::NonTransferableAddress
                // An evacuation refusal leaves both machines as they were.
                | ExecutionError::Evacuation(_)
                | ExecutionError::UnknownProgram(_)
                | ExecutionError::DetachedProgram(_)
                | ExecutionError::UnknownContinuation(_)
                | ExecutionError::Answer(_)
                | ExecutionError::Invariant(_)
                | ExecutionError::NotQuiescent => PreparedFailureKind::Rejected,
                ExecutionError::Runtime(failure) => {
                    if failure.disposition == MachineDisposition::Unavailable {
                        PreparedFailureKind::Integrity
                    } else if matches!(
                        failure.cause,
                        tidepool_codegen::host_fns::RuntimeError::Cancelled
                            | tidepool_codegen::host_fns::RuntimeError::CpuAccounting(
                                tidepool_codegen::execution_cpu::CpuAccountingFailure::Exceeded(_)
                            )
                    ) {
                        PreparedFailureKind::Cancelled
                    } else if matches!(failure.cause,
                        tidepool_codegen::host_fns::RuntimeError::CpuAccounting(_)
                    ) {
                        PreparedFailureKind::Rejected
                    } else {
                        PreparedFailureKind::Language
                    }
                }
                ExecutionError::Observation(_) | ExecutionError::Static(_) => {
                    PreparedFailureKind::Language
                }
            },
        }
    }
}

impl From<LinkError> for PreparedRuntimeError {
    fn from(error: LinkError) -> Self {
        Self::Link(Box::new(error))
    }
}

/// The facts about an installed program the session still needs after the
/// machine has taken its code: the declared entry and, per top-level binding,
/// the identity and entry signature an importer links against.
enum NativeProgramCode {
    Dependency {
        code: Arc<tidepool_codegen::prepared_program::PreparedNativeCode>,
    },
    Invocation {
        _target: Arc<tidepool_toolchain::linked_native::LinkedNativeTarget>,
    },
}

impl std::fmt::Debug for NativeProgramCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dependency { code } => {
                let home = match code.code().body() {
                    tidepool_repr::native_code::NativeCodeBody::Home(home) => {
                        Some((home.owner(), home.original_ordinal(), home.binders()))
                    }
                    tidepool_repr::native_code::NativeCodeBody::Package(_) => None,
                };
                formatter
                    .debug_struct("Dependency")
                    .field("code", &code.code().id())
                    .field("member", &code.code().member())
                    .field("home", &home)
                    .finish()
            }
            Self::Invocation { _target: target } => formatter
                .debug_struct("Invocation")
                .field("closure", target.closure().identity())
                .field("entry", &target.entry())
                .finish(),
        }
    }
}

struct ProgramFacts {
    native_sources: NativeSourceCustody,
    code_owner: Option<NativeProgramCode>,
    entry: Option<ValueId>,
    definitions: Arc<DefinitionFacts>,
    /// The `Tidepool.Internal.Resume.Settled` constructors this program
    /// declares, when its entry is a turn's settled scaffold.
    settled: Option<SettledIds>,
    /// The turn's admitted resume entry (`__resume q x = settle (resumeLifted
    /// q x)`, beside the entry in its module), when the artifact retained it.
    /// A suspension of a program without one is refused before parking.
    resume: Option<ValueId>,
    /// The turn's admitted generic apply entries (`__applyEntry f n = settle
    /// (f (I# n))`, `__applyValue f x = settle (f x)`, beside the entry in
    /// its module), when the artifact retained them. Looked up by
    /// [`PreparedEngine::run_rooted_entry`]/
    /// [`PreparedEngine::run_rooted_application`] to apply a rooted closure
    /// without compiling a fresh fragment for it.
    apply_entry: Option<ValueId>,
    apply_value: Option<ValueId>,
}

impl std::ops::Deref for ProgramFacts {
    type Target = DefinitionFacts;

    fn deref(&self) -> &Self::Target {
        &self.definitions
    }
}

/// What installing one program adds to the machine-owned evidence indexes.
struct EvidencePlan {
    sites: Vec<(u64, usize)>,
    constructor_replies: Vec<(DataConId, usize)>,
}

struct AdmittedProgramFacts {
    facts: ProgramFacts,
    plan: EvidencePlan,
}

/// One installed program paired with the evidence admitted for its exact image.
struct AdmittedInstalledProgram {
    program: ProgramId,
    admitted: AdmittedProgramFacts,
}

/// Immutable input to Cranelift for one executable checked item. No live
/// machine, admission, cursor reservation, or heap handle crosses this boundary.
#[derive(Clone)]
pub struct CheckedImageRequest {
    linked: Arc<tidepool_toolchain::linked_native::LinkedNativeTarget>,
    registry: Arc<ImageRegistry>,
    preparation: closed::ImagePreparation,
}

/// The exact prepared images for a checked cell. Execution still requires a
/// separately admitted item and a valid predecessor at machine checkout.
pub struct CheckedItemImages(pub(super) NativeImageBundle);

impl CheckedImageRequest {
    pub(super) fn new(
        item: &tidepool_toolchain::checked_cell::ExecutableCellItem,
        registry: Arc<ImageRegistry>,
        engine: Option<&PreparedEngine>,
    ) -> Result<Self, PreparedRuntimeError> {
        let linked = item
            .products()
            .linked_native_target()
            .ok_or_else(PreparedRuntimeError::certified_target_owners)?;
        let execution = item.native();
        if !Arc::ptr_eq(linked.prepared(), &execution.target_owned()) {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        Ok(Self {
            linked: linked.clone(),
            registry,
            preparation: closed::ImagePreparation::Checked {
                apply_pinned: engine.is_some_and(|e| e.apply_host.is_some()),
            },
        })
    }

    pub(super) fn for_prototype(&self) -> Self {
        Self {
            preparation: closed::ImagePreparation::Closed,
            ..self.clone()
        }
    }

    pub(super) fn is_checked_for(&self, code: &super::turn::TurnCode<'_>) -> bool {
        matches!(self.preparation, closed::ImagePreparation::Checked { .. })
            && code
                .certification()
                .and_then(|cert| cert.linked_target())
                .is_some_and(|linked| Arc::ptr_eq(linked, &self.linked))
            && Arc::ptr_eq(self.linked.prepared(), code.prepared_owner())
    }

    pub fn prepare(self) -> Result<CheckedItemImages, PreparedRuntimeError> {
        let timing = crate::timing::InvocationTiming::start_diagnostic_summary(
            "runtime.checked_images",
            "prepare",
        );
        let plan =
            NativeInstantiationPlan::prepare_linked(&self.linked, &self.registry, self.preparation)
                .and_then(NativeImageBundle::from_plan);
        timing.finish(plan.is_ok());
        plan.map(CheckedItemImages)
    }
}

/// A ready bundle holds either a checked plan requiring live slot resolution
/// or a pure, closed plan already validated for a preview or host prototype.
pub(super) struct NativeImageBundle(NativeImagePlan);

#[derive(Clone)]
pub(super) enum NativeImagePlan {
    Checked(Arc<NativeInstantiationPlan>),
    Closed(Arc<ClosedInstantiationPlan>),
}

impl std::fmt::Debug for NativeImageBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeImageBundle")
            .field("images", &self.plan().images().count())
            .field("target", &self.plan().target_image().image_instance_id())
            .finish()
    }
}

impl NativeImagePlan {
    pub(super) fn new(plan: NativeInstantiationPlan) -> Result<Self, PreparedRuntimeError> {
        let plan = Arc::new(plan);
        if plan.is_checked() {
            Ok(Self::Checked(plan))
        } else {
            Ok(Self::Closed(Arc::new(ClosedInstantiationPlan::restrict(
                plan,
            )?)))
        }
    }
}

impl NativeImageBundle {
    fn from_plan(plan: NativeInstantiationPlan) -> Result<Self, PreparedRuntimeError> {
        if !plan.can_bundle() {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        Ok(Self(NativeImagePlan::new(plan)?))
    }

    fn plan(&self) -> &Arc<NativeInstantiationPlan> {
        match &self.0 {
            NativeImagePlan::Checked(plan) => plan,
            NativeImagePlan::Closed(plan) => plan.native(),
        }
    }

    pub(crate) fn prepare_activation_renderer(
        compiled: &super::turn::CompiledTurn,
        registry: &Arc<ImageRegistry>,
    ) -> Result<Self, PreparedRuntimeError> {
        let certification = compiled
            .certification
            .as_ref()
            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
        let proof = certification
            .checked_activation_preview()
            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
        if !proof.matches_target(compiled.prepared()) {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        proof
            .validate_table(compiled.table())
            .map_err(|_| PreparedRuntimeError::certified_target_owners())?;
        proof
            .validate_yield_sites(&compiled.asks)
            .map_err(|_| PreparedRuntimeError::certified_target_owners())?;
        Self::from_plan(NativeInstantiationPlan::prepare_code(
            &compiled.code(),
            registry,
        )?)
    }

    pub(super) fn native_plan(
        &self,
        code: &super::turn::TurnCode<'_>,
    ) -> Result<&NativeImagePlan, PreparedRuntimeError> {
        use super::turn::TurnPurpose;
        let purpose = code.certification().map(|cert| cert.purpose());
        if !matches!(
            (&self.0, purpose),
            (
                NativeImagePlan::Checked(_),
                Some(TurnPurpose::Execution { .. })
            ) | (
                NativeImagePlan::Closed(_),
                Some(TurnPurpose::ActivationPreview(_) | TurnPurpose::HostPrototype(_))
            )
        ) || !self.plan().matches_code(code)
        {
            return Err(PreparedRuntimeError::MissingPreparedNativeImage);
        }
        Ok(&self.0)
    }

    #[cfg(test)]
    pub(super) fn image_owners(&self) -> impl Iterator<Item = &Arc<CompiledProgram>> {
        self.plan().images()
    }

    pub(super) fn image_instances(&self) -> impl Iterator<Item = u64> + '_ {
        self.plan().images().map(|image| image.image_instance_id())
    }

    pub(super) fn target_image_instance(&self) -> Option<u64> {
        Some(self.plan().target_image().image_instance_id())
    }
}

/// An immutable source-produced entry and the native images needed to install it.
/// This owns no heap, lexical scope, dispatcher, or actor resource grants.
pub struct PreparedSourceEntry {
    compiled: Arc<super::turn::CompiledTurn>,
    registry: Arc<ImageRegistry>,
    pub(super) native: Arc<ClosedInstantiationPlan>,
}

impl PreparedSourceEntry {
    /// Validate original compiler custody and prepare its entire executable closure.
    /// Each consumer subsequently installs these definitions into fresh actor state.
    pub fn prepare(
        compiled: Arc<super::turn::CompiledTurn>,
        registry: Arc<ImageRegistry>,
    ) -> Result<Self, super::resident::ResidentError> {
        if !compiled.code().has_valid_ordinary_original() {
            return Err(super::resident::ResidentError::UnsealedStartupEntry);
        }
        let native = Arc::new(ClosedInstantiationPlan::prepare(&compiled, &registry)?);
        Ok(Self {
            compiled,
            registry,
            native,
        })
    }

    pub(super) fn compiled(&self) -> &Arc<super::turn::CompiledTurn> {
        &self.compiled
    }

    pub fn warnings(&self) -> &tidepool_repr::serial::MetaWarnings {
        &self.compiled.warnings
    }

    pub fn ordinary_original_compile_input(
        &self,
    ) -> &Arc<tidepool_toolchain::artifacts::SealedOriginalCompileInput> {
        self.compiled
            .ordinary_original_compile_input()
            .expect("prepared source entry retains its validated original input")
    }

    pub fn published_source_original_selection(
        &self,
        revision: &str,
        public_root: &tidepool_toolchain::declaration_join::ExactModuleIdentity,
    ) -> Result<
        Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>,
        crate::CompileError,
    > {
        self.compiled
            .published_source_original_selection(revision, public_root)
    }

    /// Compare immutable code without exposing an ordinary installation path.
    pub fn has_same_prepared_code(&self, other: &Self) -> bool {
        self.compiled.prepared() == other.compiled.prepared()
    }

    pub fn image_registry(&self) -> &Arc<ImageRegistry> {
        &self.registry
    }
}

fn target_owners_match(prepared: &PreparedProgram, owners: &[ImportOwner]) -> bool {
    prepared.globals().len() == owners.len()
        && prepared
            .globals()
            .iter()
            .zip(owners)
            .all(|(declaration, owner)| match owner {
                ImportOwner::Source { binder, .. } => {
                    binder == &declaration.identity && declaration.required_generation.is_none()
                }
                ImportOwner::Retained { generation, .. } => {
                    declaration.required_generation == Some(*generation)
                }
                ImportOwner::Package {
                    unit,
                    module,
                    binder,
                    ..
                } => {
                    binder == &declaration.identity
                        && &binder.unit == unit
                        && &binder.module == module
                        && declaration.required_generation.is_none()
                }
            })
}

pub(crate) struct CertifiedTurnInstall {
    target: AdmittedInstalledProgram,
    groups: Vec<AdmittedInstalledProgram>,
    leases: Vec<NativeInstanceLease>,
    domain_leases: Vec<NativeInstanceAttachment>,
    native_slots: Vec<(
        tidepool_codegen::binding_table::WorldNativeSlotPermit,
        tidepool_codegen::prepared_program::GroupInstanceId,
    )>,
    apply_support: Option<AdmittedInstalledProgram>,
}

impl CertifiedTurnInstall {
    #[cfg(test)]
    pub(in crate::session) fn domain_leases(&self) -> &[NativeInstanceAttachment] {
        &self.domain_leases
    }

    pub(in crate::session) fn native_sources(&self) -> &NativeSourceCustody {
        &self.target.admitted.facts.native_sources
    }

    fn programs(&self) -> impl Iterator<Item = &AdmittedInstalledProgram> {
        self.groups
            .iter()
            .chain(std::iter::once(&self.target))
            .chain(self.apply_support.iter())
    }
}

/// Which installed program's site table is authoritative for one site id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SiteWitness {
    owner: ProgramId,
    row: usize,
}

/// Canonical compiler type graph for one request's input and complete reply.
/// This travels with the activation because its originating site belongs to
/// the requesting machine session, not the recipient's machine session.
#[derive(Clone, Debug)]
pub struct SiteTypeEvidence {
    commitment: OnceLock<[u8; 32]>,
    types: Arc<TypeGraph>,
    constructors: Arc<[(ConstructorIdentity, DataConId)]>,
    input: TypeNodeId,
    answer: TypeNodeId,
}

/// The installed graph for the request selected by the original compiler.
/// Constructed by the machine from the checked site ID, never a supplied graph.
#[derive(Debug)]
pub struct AuthenticatedSiteTypes {
    graph: Arc<SiteTypeEvidence>,
    request: Arc<tidepool_toolchain::declaration_join::AuthenticatedRequestTypes>,
    commitment: OnceLock<[u8; 32]>,
}

impl AuthenticatedSiteTypes {
    pub fn site_graph(&self) -> &Arc<SiteTypeEvidence> {
        &self.graph
    }

    pub fn request_types(
        &self,
    ) -> &Arc<tidepool_toolchain::declaration_join::AuthenticatedRequestTypes> {
        &self.request
    }

    pub fn annotations(
        self: &Arc<Self>,
        helper_recipe: tidepool_toolchain::declaration_join::RequestHelperRecipe,
    ) -> RequestCompileAnnotations {
        RequestCompileAnnotations {
            evidence: self.clone(),
            helper_recipe,
        }
    }

    pub(crate) fn commitment(&self) -> [u8; 32] {
        *self.commitment.get_or_init(|| {
            let mut hash = blake3::Hasher::new();
            hash.update(b"Tidepool.AuthenticatedSiteTypes.v1");
            hash.update(&self.graph.commitment());
            hash.update(&self.request.commitment());
            *hash.finalize().as_bytes()
        })
    }
}

/// Authenticated request types and the helper mode for one compiler admission.
/// Keeping these together preserves authored reply authority when an admission
/// reconstructs its compile view from a retained request snapshot.
#[derive(Clone, Debug)]
pub struct RequestCompileAnnotations {
    evidence: Arc<AuthenticatedSiteTypes>,
    helper_recipe: tidepool_toolchain::declaration_join::RequestHelperRecipe,
}

/// Exact compiler inputs retained by the runtime admission owner. A selected
/// projection is independent of request type signatures; neither substitutes
/// for the other.
#[derive(Clone, Debug, Default)]
pub struct RuntimeCompileInputs {
    annotations: Option<RequestCompileAnnotations>,
    projections: Vec<Arc<super::CertifiedDeclarationProjection>>,
}

impl RuntimeCompileInputs {
    pub fn new(
        annotations: Option<RequestCompileAnnotations>,
        mut projections: Vec<Arc<super::CertifiedDeclarationProjection>>,
    ) -> Result<Self, crate::CompileError> {
        projections.sort_by(|left, right| left.module_name().cmp(right.module_name()));
        for pair in projections.windows(2) {
            if pair[0].module_name() == pair[1].module_name()
                && pair[0].context().semantic_sha256() != pair[1].context().semantic_sha256()
            {
                return Err(crate::CompileError::ExtractFailed(
                    "conflicting certified declaration projections".into(),
                ));
            }
        }
        projections.dedup_by(|left, right| left.module_name() == right.module_name());
        Ok(Self {
            annotations,
            projections,
        })
    }

    pub fn annotations(&self) -> Option<&RequestCompileAnnotations> {
        self.annotations.as_ref()
    }
    pub fn projections(&self) -> &[Arc<super::CertifiedDeclarationProjection>] {
        &self.projections
    }

    pub(super) fn frame_authorization(&self, frame: &mut impl FnMut(&[u8])) {
        frame(b"TidepoolRuntimeCompileInputs1");
        match &self.annotations {
            Some(annotations) => {
                frame(b"request");
                annotations.frame_authorization(frame);
            }
            None => frame(b"no-request"),
        }
        frame(&(self.projections.len() as u64).to_le_bytes());
        for projection in &self.projections {
            frame(projection.module_name().as_bytes());
            frame(&projection.context().semantic_sha256());
        }
    }
}

impl From<RequestCompileAnnotations> for RuntimeCompileInputs {
    fn from(annotations: RequestCompileAnnotations) -> Self {
        Self {
            annotations: Some(annotations),
            projections: Vec::new(),
        }
    }
}

impl RequestCompileAnnotations {
    pub fn evidence(&self) -> &Arc<AuthenticatedSiteTypes> {
        &self.evidence
    }

    pub fn compiler_annotations(&self) -> tidepool_toolchain::declaration_join::RequestAnnotations {
        tidepool_toolchain::declaration_join::RequestAnnotations::new(
            self.evidence.request_types().clone(),
            self.helper_recipe,
        )
    }

    pub(super) fn compile_context(
        &self,
        declarations: Option<&Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
    ) -> Result<Arc<tidepool_toolchain::declaration_join::ExactCompileContext>, crate::CompileError>
    {
        let base = declarations.map_or_else(
            tidepool_toolchain::declaration_join::ExactDeclarationContext::empty,
            |declarations| (**declarations).clone(),
        );
        Ok(Arc::new(
            tidepool_toolchain::declaration_join::ExactCompileContext::for_request(
                base,
                self.compiler_annotations(),
            )?,
        ))
    }

    pub fn helper_recipe(&self) -> tidepool_toolchain::declaration_join::RequestHelperRecipe {
        self.helper_recipe
    }

    pub(super) fn frame_authorization(&self, frame: &mut impl FnMut(&[u8])) {
        frame(&self.evidence.commitment());
        frame(self.helper_recipe.as_str().as_bytes());
    }
}

impl SiteTypeEvidence {
    /// Commit to the complete canonical site type graph with explicit framing
    /// and a versioned domain. This is evidence identity, not a type renderer.
    pub(crate) fn commitment(&self) -> [u8; 32] {
        *self.commitment.get_or_init(|| self.compute_commitment())
    }

    fn compute_commitment(&self) -> [u8; 32] {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::SemanticEncoding,
            1,
        );
        fn frame(hash: &mut blake3::Hasher, bytes: &[u8]) {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }

        fn count(hash: &mut blake3::Hasher, value: usize) {
            frame(hash, &(value as u64).to_le_bytes());
        }

        fn type_node_id(hash: &mut blake3::Hasher, id: TypeNodeId) {
            frame(hash, &id.0.to_le_bytes());
        }

        fn identity(hash: &mut blake3::Hasher, identity: &SymbolIdentity) {
            frame(hash, identity.unit.as_bytes());
            frame(hash, identity.module.as_bytes());
            frame(hash, identity.namespace.as_bytes());
            frame(hash, identity.occurrence.as_bytes());
            match identity.record_parent.as_deref() {
                Some(parent) => {
                    frame(hash, &[1]);
                    frame(hash, parent.as_bytes());
                }
                None => frame(hash, &[0]),
            }
        }

        let mut hash = blake3::Hasher::new();
        frame(&mut hash, b"Tidepool.SiteTypeEvidence");
        frame(&mut hash, b"v5");
        self.types.write_evidence(|bytes| {
            hash.update(bytes);
        });
        count(&mut hash, self.constructors.len());
        for (constructor, _) in self.constructors.iter() {
            identity(&mut hash, &constructor.symbol);
            identity(&mut hash, &constructor.family.symbol);
            match constructor.family.version {
                TypeVersion::WiredIn => frame(&mut hash, &[0]),
                TypeVersion::GhcAbi(bytes) => {
                    frame(&mut hash, &[1]);
                    frame(&mut hash, &bytes);
                }
            }
        }
        type_node_id(&mut hash, self.input);
        type_node_id(&mut hash, self.answer);
        frame(&mut hash, &[0]);
        *hash.finalize().as_bytes()
    }
}

/// The two constructors a turn's settled layer is read by (`host_id` is the
/// bridge `DataConId`). A reduced target may inherit these exact identities
/// from an already installed source program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SettledIds {
    done: tidepool_repr::DataConId,
    suspended: tidepool_repr::DataConId,
}

impl SettledIds {
    const MODULE: &'static str = "Tidepool.Internal.Resume";

    /// Recover the settled constructor pair from exact admitted constructor
    /// declarations. A reduced entry can import the two constructors from
    /// separate source owners, so requiring one `ProgramFacts` value to carry
    /// both declarations loses valid evidence. Conflicting declarations for
    /// either qualified identity remain a refusal.
    fn from_facts<'a>(
        facts: impl IntoIterator<Item = &'a ProgramFacts>,
    ) -> Result<Option<Self>, PreparedRuntimeError> {
        Self::from_constructor_facts(facts.into_iter().flat_map(|facts| {
            ["Done", "Suspended"]
                .into_iter()
                .flat_map(move |occurrence| {
                    facts
                        .by_identity
                        .get(Self::MODULE)
                        .and_then(|module| module.get(occurrence))
                        .into_iter()
                        .flatten()
                        .map(move |index| &facts.constructors[*index])
                })
        }))
    }

    fn from_constructor_facts<'a>(
        constructors: impl IntoIterator<Item = &'a (ConstructorIdentity, DataConId)>,
    ) -> Result<Option<Self>, PreparedRuntimeError> {
        let mut done = None;
        let mut suspended = None;
        for (constructor, host_id) in constructors {
            let identity = &constructor.symbol;
            let family = &constructor.family.symbol;
            if identity.module != Self::MODULE {
                continue;
            }
            let slot = match identity.occurrence.as_str() {
                "Done" => &mut done,
                "Suspended" => &mut suspended,
                _ => continue,
            };
            if identity.namespace != "constructor"
                || identity.record_parent.is_some()
                || family.module != Self::MODULE
                || family.namespace != "type"
                || family.occurrence != "Settled"
                || family.record_parent.is_some()
                || family.unit != identity.unit
            {
                return Err(PreparedRuntimeError::ConflictingSettledConstructors);
            }
            let current = (constructor, *host_id, &constructor.family);
            if slot.is_some_and(|known| known != current) {
                return Err(PreparedRuntimeError::ConflictingSettledConstructors);
            }
            *slot = Some(current);
        }
        match (done, suspended) {
            (
                Some((done_identity, done, done_family)),
                Some((suspended_identity, suspended, suspended_family)),
            ) if done != suspended
                && done_identity != suspended_identity
                && done_family == suspended_family =>
            {
                Ok(Some(Self { done, suspended }))
            }
            (Some(_), Some(_)) => Err(PreparedRuntimeError::ConflictingSettledConstructors),
            _ => Ok(None),
        }
    }
}

impl ProgramFacts {
    fn of(prepared: &PreparedProgram) -> Self {
        Self::of_definitions(prepared.definitions(), Some(prepared.entry()))
    }

    fn of_definitions(prepared: DefinitionsView<'_>, entry: Option<ValueId>) -> Self {
        Self::from_definitions(Arc::new(DefinitionFacts::new(prepared)), entry)
    }

    fn from_image(image: &CompiledProgram, entry: Option<ValueId>) -> Self {
        Self::from_definitions(Arc::clone(image.definition_facts()), entry)
    }

    fn from_definitions(definitions: Arc<DefinitionFacts>, entry: Option<ValueId>) -> Self {
        let entry_identity = entry
            .as_ref()
            .and_then(|entry| definitions.tops.get(entry))
            .map(|(identity, _)| identity);
        let helper = |occurrence: &str| {
            let mut expected = entry_identity?.clone();
            expected.occurrence = occurrence.into();
            definitions
                .tops
                .iter()
                .find_map(|(id, (identity, _))| (identity == &expected).then_some(*id))
        };
        let resume = helper(PREPARED_RESUME_TARGET);
        let apply_entry = helper(PREPARED_APPLY_ENTRY_TARGET);
        let apply_value = helper(PREPARED_APPLY_VALUE_TARGET);
        let mut facts = Self {
            native_sources: NativeSourceCustody::unknown(
                definitions.sites.iter().map(|site| site.site),
            ),
            code_owner: None,
            entry,
            settled: None,
            definitions,
            resume,
            apply_entry,
            apply_value,
        };
        facts.settled = SettledIds::from_facts([&facts]).ok().flatten();
        facts
    }

    fn json_layout(&self) -> Option<JsonLayout<DataConId>> {
        self.json_layout
    }

    fn is_json_value(
        &self,
        data: &DataView,
        budget: &mut TypeWorkBudget,
    ) -> Result<bool, TypeGraphError> {
        let Some(layout) = self.json_layout() else {
            return Ok(false);
        };
        let expected = [
            layout.object,
            layout.array,
            layout.string,
            layout.number,
            layout.bool_,
            layout.null,
        ];
        let mut matched = [false; 6];
        let mut count = 0;
        for constructor in data.constructors(budget) {
            let constructor = constructor?;
            let Some(index) = expected
                .iter()
                .position(|host| self.constructor_host_id(constructor) == Some(*host))
            else {
                return Ok(false);
            };
            if matched[index] {
                return Ok(false);
            }
            matched[index] = true;
            count += 1;
        }
        Ok(count == 6)
    }

    fn selected_constructor(
        &self,
        data: &DataView,
        host_id: DataConId,
        budget: &mut TypeWorkBudget,
    ) -> Result<Option<tidepool_repr::execution_schema::ConstructorId>, TypeGraphError> {
        for constructor in data.constructors(budget) {
            let constructor = constructor?;
            if self.constructor_host_id(constructor) == Some(host_id) {
                return Ok(Some(constructor));
            }
        }
        Ok(None)
    }

    fn constructor_host_id(
        &self,
        id: tidepool_repr::execution_schema::ConstructorId,
    ) -> Option<DataConId> {
        self.constructors
            .get(id.0 as usize)
            .map(|(_, host_id)| *host_id)
    }

    fn is_json_list_constructor(&self, host_id: DataConId) -> bool {
        self.json_layout()
            .is_some_and(|layout| host_id == layout.cons || host_id == layout.nil)
    }

    /// A builtin leaf requires one unambiguous full constructor identity.
    /// The spelling index selects candidates; differing units or bridge ids
    /// cannot acquire authority by their order in the declaration table.
    fn constructor_named(&self, module: &str, occurrence: &str) -> Option<DataConId> {
        let indices = self.by_identity.get(module)?.get(occurrence)?;
        let selected = self.constructors.get(*indices.first()?)?;
        indices
            .iter()
            .all(|index| self.constructors.get(*index) == Some(selected))
            .then_some(selected.1)
    }

    fn selected_fields(
        &self,
        cursor: &TypeCursor,
        host_id: DataConId,
        budget: &mut TypeWorkBudget,
    ) -> Result<Option<Vec<TypeCursor>>, TypeGraphError> {
        let TypeView::Data(data) = cursor.view(budget)? else {
            return Ok(None);
        };
        let Some(constructor) = self.selected_constructor(&data, host_id, budget)? else {
            return Ok(None);
        };
        data.fields(constructor, budget)
    }
}

const TEXT_MODULE: &str = "Data.Text.Internal";
const INTEGER_MODULE: &str = "GHC.Num.Integer";
const NATURAL_MODULE: &str = "GHC.Num.Natural";

/// Target-encode `literal` for a field of representation `rep`: the value's
/// native bytes, of which the builder writes only the field's declared width.
/// `None` when the literal's kind does not match the representation.
fn scalar_bits(rep: RuntimeRep, literal: &Literal) -> Option<[u8; 16]> {
    let word: u128 = match (rep, literal) {
        (RuntimeRep::Int(bits), Literal::LitInt(value)) => {
            // Refuse a value the field cannot hold rather than truncating.
            if bits < 64 && (*value < -(1_i64 << (bits - 1)) || *value >= (1_i64 << (bits - 1))) {
                return None;
            }
            *value as u128
        }
        (RuntimeRep::Word(bits), Literal::LitWord(value)) => {
            if bits < 64 && *value >= (1_u64 << bits) {
                return None;
            }
            u128::from(*value)
        }
        (RuntimeRep::Word(bits), Literal::LitChar(value)) if bits >= 32 => {
            u128::from(*value as u32)
        }
        (RuntimeRep::Float(64), Literal::LitDouble(bits))
        | (RuntimeRep::Float(32), Literal::LitFloat(bits)) => u128::from(*bits),
        _ => return None,
    };
    Some(word.to_ne_bytes())
}

#[derive(Clone)]
enum StructuralExpected {
    Node(TypeCursor),
    Bytes,
    Scalar(RuntimeRep),
    JsonValue,
    JsonMap,
    JsonList,
    JsonText,
    JsonScientific,
    JsonInteger,
    JsonBool,
    JsonBoxedInt,
}

struct StructuralFrame<'build> {
    host_id: DataConId,
    expected: Vec<StructuralExpected>,
    fields: Vec<ManagedField<'build, 'build>>,
    counts_depth: bool,
}

/// Reply origin used by structural refusal diagnostics; static replies have no site ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyTarget {
    Static(DataConId),
    AtSite(u64),
}

impl std::fmt::Display for ReplyTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static(constructor) => write!(f, "constructor {constructor:?}"),
            Self::AtSite(site) => write!(f, "site {site}"),
        }
    }
}

struct StructuralAnswerVisitor<'build, 'facts, 'builder, 'machine, 'code> {
    site: ReplyTarget,
    root: TypeCursor,
    budget: TypeWorkBudget,
    facts: &'facts ProgramFacts,
    builder: &'builder mut ManagedBuilder<'build, 'machine, 'code>,
    frames: Vec<StructuralFrame<'build>>,
    result: Option<ManagedNode<'build>>,
    failure: Option<PreparedRuntimeError>,
    depth: usize,
}

impl<'build> StructuralAnswerVisitor<'build, '_, '_, '_, '_> {
    fn json_value_shape(
        &mut self,
        host_id: DataConId,
    ) -> Result<Vec<StructuralExpected>, BridgeError> {
        let Some(layout) = self.facts.json_layout() else {
            return Err(self.shape("the program has no authenticated JSON layout"));
        };
        if host_id == layout.object {
            Ok(vec![StructuralExpected::JsonMap])
        } else if host_id == layout.array {
            Ok(vec![StructuralExpected::JsonList])
        } else if host_id == layout.string {
            Ok(vec![StructuralExpected::JsonText])
        } else if host_id == layout.number {
            Ok(vec![StructuralExpected::JsonScientific])
        } else if host_id == layout.bool_ {
            Ok(vec![StructuralExpected::JsonBool])
        } else if host_id == layout.null {
            Ok(Vec::new())
        } else {
            Err(self
                .shape("the JSON value constructor is absent from authenticated layout evidence"))
        }
    }

    fn bridge_abort(&mut self, error: PreparedRuntimeError) -> BridgeError {
        self.failure = Some(error);
        BridgeError::TypeMismatch {
            expected: "the parked site's answer type".into(),
            got: "structural response mismatch".into(),
        }
    }

    fn shape(&mut self, detail: &'static str) -> BridgeError {
        self.bridge_abort(PreparedRuntimeError::AnswerShape {
            site: self.site,
            detail,
        })
    }

    fn expected(&mut self) -> Result<StructuralExpected, BridgeError> {
        if let Some(frame) = self.frames.last() {
            frame
                .expected
                .get(frame.fields.len())
                .cloned()
                .ok_or_else(|| self.shape("the response emits too many constructor fields"))
        } else if self.result.is_none() {
            Ok(StructuralExpected::Node(self.root.clone()))
        } else {
            Err(self.shape("the response emits more than one root"))
        }
    }

    fn attach(&mut self, field: ManagedField<'build, 'build>) -> Result<(), BridgeError> {
        if let Some(frame) = self.frames.last_mut() {
            frame.fields.push(field);
            Ok(())
        } else if let ManagedField::Node(root) = field {
            self.result = Some(root);
            Ok(())
        } else {
            Err(self.shape("a host answer root must be a constructor"))
        }
    }

    fn constructor_shape(
        &mut self,
        expected: StructuralExpected,
        host_id: DataConId,
    ) -> Result<Vec<StructuralExpected>, BridgeError> {
        let StructuralExpected::Node(node) = expected else {
            return match expected {
                StructuralExpected::JsonMap => {
                    let Some(layout) = self.facts.json_layout() else {
                        return Err(self.shape("the program has no authenticated JSON layout"));
                    };
                    if host_id == layout.map_tip {
                        Ok(Vec::new())
                    } else if host_id == layout.map_bin {
                        let representation = self
                            .builder
                            .constructor_field_rep(host_id, 0)
                            .map_err(|error| self.bridge_abort(PreparedRuntimeError::Run(error)))?;
                        let size = match representation {
                            Some(RuntimeRep::Int(64)) => {
                                StructuralExpected::Scalar(RuntimeRep::Int(64))
                            }
                            Some(RuntimeRep::LiftedRef) => StructuralExpected::JsonBoxedInt,
                            _ => {
                                return Err(
                                    self.shape("a JSON map size has an invalid representation")
                                )
                            }
                        };
                        Ok(vec![
                            size,
                            StructuralExpected::JsonText,
                            StructuralExpected::JsonValue,
                            StructuralExpected::JsonMap,
                            StructuralExpected::JsonMap,
                        ])
                    } else {
                        Err(self.shape("a JSON object requires Data.Map Bin or Tip"))
                    }
                }
                StructuralExpected::JsonList => {
                    let Some(layout) = self.facts.json_layout() else {
                        return Err(self.shape("the program has no authenticated JSON layout"));
                    };
                    if host_id == layout.nil {
                        Ok(Vec::new())
                    } else if host_id == layout.cons {
                        Ok(vec![
                            StructuralExpected::JsonValue,
                            StructuralExpected::JsonList,
                        ])
                    } else {
                        Err(self.shape("a JSON array requires list constructors"))
                    }
                }
                StructuralExpected::JsonText => {
                    if self
                        .facts
                        .json_layout()
                        .is_some_and(|layout| host_id == layout.text)
                    {
                        Ok(vec![
                            StructuralExpected::Bytes,
                            StructuralExpected::Scalar(RuntimeRep::Int(64)),
                            StructuralExpected::Scalar(RuntimeRep::Int(64)),
                        ])
                    } else {
                        Err(self.shape("a JSON string requires the Text constructor"))
                    }
                }
                StructuralExpected::JsonScientific => {
                    if self
                        .facts
                        .json_layout()
                        .is_some_and(|layout| host_id == layout.scientific)
                    {
                        Ok(vec![
                            StructuralExpected::JsonInteger,
                            StructuralExpected::Scalar(RuntimeRep::Int(64)),
                        ])
                    } else {
                        Err(self.shape("a JSON number requires the Scientific constructor"))
                    }
                }
                StructuralExpected::JsonInteger => {
                    if self
                        .facts
                        .json_layout()
                        .is_some_and(|layout| host_id == layout.integer_small)
                    {
                        Ok(vec![StructuralExpected::Scalar(RuntimeRep::Int(64))])
                    } else if self.facts.json_layout().is_some_and(|layout| {
                        host_id == layout.integer_positive || host_id == layout.integer_negative
                    }) {
                        Ok(vec![StructuralExpected::Bytes])
                    } else {
                        Err(self.shape("a JSON coefficient requires IS, IP or IN"))
                    }
                }
                StructuralExpected::JsonBool => {
                    if self
                        .facts
                        .json_layout()
                        .is_some_and(|layout| host_id == layout.true_ || host_id == layout.false_)
                    {
                        Ok(Vec::new())
                    } else {
                        Err(self.shape("a JSON boolean requires True or False"))
                    }
                }
                StructuralExpected::JsonBoxedInt => {
                    if self
                        .facts
                        .json_layout()
                        .is_some_and(|layout| host_id == layout.int)
                    {
                        Ok(vec![StructuralExpected::Scalar(RuntimeRep::Int(64))])
                    } else {
                        Err(self.shape("a JSON map size requires I#"))
                    }
                }
                StructuralExpected::JsonValue => self.json_value_shape(host_id),
                StructuralExpected::Bytes | StructuralExpected::Scalar(_) => {
                    Err(self.shape("a constructor was emitted for a scalar or byte field"))
                }
                StructuralExpected::Node(_) => unreachable!(),
            };
        };
        let view = node.view(&mut self.budget).map_err(|source| {
            self.bridge_abort(PreparedRuntimeError::AnswerTypeEvidence {
                site: self.site,
                source,
            })
        })?;
        match view {
            TypeView::Data(data) => {
                let constructor = self
                    .facts
                    .selected_constructor(&data, host_id, &mut self.budget)
                    .map_err(|source| {
                        self.bridge_abort(PreparedRuntimeError::AnswerTypeEvidence {
                            site: self.site,
                            source,
                        })
                    })?
                    .ok_or_else(|| {
                        self.bridge_abort(PreparedRuntimeError::AnswerConstructor {
                            site: self.site,
                            host_id,
                        })
                    })?;
                if self
                    .facts
                    .is_json_value(&data, &mut self.budget)
                    .map_err(|source| {
                        self.bridge_abort(PreparedRuntimeError::AnswerTypeEvidence {
                            site: self.site,
                            source,
                        })
                    })?
                {
                    return self.json_value_shape(host_id);
                }
                let fields = data
                    .fields(constructor, &mut self.budget)
                    .map_err(|source| {
                        self.bridge_abort(PreparedRuntimeError::AnswerTypeEvidence {
                            site: self.site,
                            source,
                        })
                    })?
                    .ok_or_else(|| {
                        self.bridge_abort(PreparedRuntimeError::AnswerConstructor {
                            site: self.site,
                            host_id,
                        })
                    })?;
                Ok(fields.into_iter().map(StructuralExpected::Node).collect())
            }
            TypeView::Text => {
                let text = self.facts.constructor_named(TEXT_MODULE, "Text");
                if text != Some(host_id) {
                    return Err(self.shape("a Text answer requires the Text constructor"));
                }
                Ok(vec![
                    StructuralExpected::Bytes,
                    StructuralExpected::Scalar(RuntimeRep::Int(64)),
                    StructuralExpected::Scalar(RuntimeRep::Int(64)),
                ])
            }
            TypeView::Integer => {
                let is = self.facts.constructor_named(INTEGER_MODULE, "IS");
                let ip = self.facts.constructor_named(INTEGER_MODULE, "IP");
                let in_ = self.facts.constructor_named(INTEGER_MODULE, "IN");
                if is == Some(host_id) {
                    Ok(vec![StructuralExpected::Scalar(RuntimeRep::Int(64))])
                } else if ip == Some(host_id) || in_ == Some(host_id) {
                    Ok(vec![StructuralExpected::Bytes])
                } else {
                    Err(self.shape("an Integer answer requires IS, IP or IN"))
                }
            }
            TypeView::Natural => {
                let ns = self.facts.constructor_named(NATURAL_MODULE, "NS");
                let nb = self.facts.constructor_named(NATURAL_MODULE, "NB");
                if ns == Some(host_id) {
                    Ok(vec![StructuralExpected::Scalar(RuntimeRep::Word(64))])
                } else if nb == Some(host_id) {
                    Ok(vec![StructuralExpected::Bytes])
                } else {
                    Err(self.shape("a Natural answer requires NS or NB"))
                }
            }
            TypeView::Scalar(_) => Err(self.shape("a scalar field requires a literal")),
            TypeView::Unconstructible(reason) => Err(self.bridge_abort(
                PreparedRuntimeError::AnswerUnconstructible {
                    site: self.site,
                    reason: reason.to_string(),
                },
            )),
        }
    }
}

impl<'build> HaskellVisitor for StructuralAnswerVisitor<'build, '_, '_, '_, '_> {
    fn expected_field_rep(&self) -> Option<RuntimeRep> {
        let frame = self.frames.last()?;
        self.builder
            .constructor_field_rep(frame.host_id, frame.fields.len())
            .ok()
            .flatten()
    }

    fn begin_constructor(&mut self, id: DataConId, fields: usize) -> Result<(), BridgeError> {
        let expected = self.expected()?;
        // Representation spines do not add semantic nesting: a flat 100k
        // element list or a large Map may have that many cons/tree nodes.
        // Their elements and JSON Value wrappers still pass through this
        // bound, as do ordinary nested constructors.
        let counts_depth = !matches!(
            expected,
            StructuralExpected::JsonList
                | StructuralExpected::JsonMap
                | StructuralExpected::JsonText
                | StructuralExpected::JsonScientific
                | StructuralExpected::JsonInteger
                | StructuralExpected::JsonBool
                | StructuralExpected::JsonBoxedInt
        ) && !self.facts.is_json_list_constructor(id);
        if counts_depth && self.depth >= MAX_ANSWER_DEPTH {
            return Err(self.shape("the response exceeds the maximum constructor nesting depth"));
        }
        let shape = self.constructor_shape(expected, id)?;
        if shape.len() != fields {
            return Err(self.shape("the constructor's field count does not match its declaration"));
        }
        self.frames.push(StructuralFrame {
            host_id: id,
            expected: shape,
            fields: Vec::with_capacity(fields),
            counts_depth,
        });
        self.depth += usize::from(counts_depth);
        Ok(())
    }

    fn end_constructor(&mut self) -> Result<(), BridgeError> {
        let frame = self
            .frames
            .pop()
            .ok_or_else(|| self.shape("a constructor ended without a matching begin"))?;
        self.depth -= usize::from(frame.counts_depth);
        if frame.fields.len() != frame.expected.len() {
            return Err(self.shape("a constructor ended before all fields were emitted"));
        }
        let node = self
            .builder
            .constructor(frame.host_id, frame.fields)
            .map_err(|error| self.bridge_abort(PreparedRuntimeError::Run(error)))?;
        self.attach(ManagedField::Node(node))
    }

    fn literal(&mut self, literal: Literal) -> Result<(), BridgeError> {
        let rep = match self.expected()? {
            StructuralExpected::Node(node) => {
                match node.view(&mut self.budget).map_err(|source| {
                    self.bridge_abort(PreparedRuntimeError::AnswerTypeEvidence {
                        site: self.site,
                        source,
                    })
                })? {
                    TypeView::Scalar(rep) => rep,
                    _ => return Err(self.shape("a literal was emitted for a constructor field")),
                }
            }
            StructuralExpected::Scalar(rep) => rep,
            StructuralExpected::Bytes => {
                return Err(self.shape("a literal was emitted for a byte-array field"))
            }
            StructuralExpected::JsonValue
            | StructuralExpected::JsonMap
            | StructuralExpected::JsonList
            | StructuralExpected::JsonText
            | StructuralExpected::JsonScientific
            | StructuralExpected::JsonInteger
            | StructuralExpected::JsonBool
            | StructuralExpected::JsonBoxedInt => {
                return Err(self.shape("a literal was emitted for a JSON constructor field"))
            }
        };
        let bits = scalar_bits(rep, &literal).ok_or_else(|| {
            self.shape("the literal does not fit the field's scalar representation")
        })?;
        self.attach(ManagedField::Scalar(bits))
    }

    fn byte_array(&mut self, bytes: Vec<u8>) -> Result<(), BridgeError> {
        if !matches!(self.expected()?, StructuralExpected::Bytes) {
            return Err(self.shape("a byte array was emitted for a non-byte field"));
        }
        let node = self
            .builder
            .bytes(&bytes)
            .map_err(|error| self.bridge_abort(PreparedRuntimeError::Run(error)))?;
        self.attach(ManagedField::Node(node))
    }
}

fn build_structural_node<'build>(
    response: &dyn tidepool_bridge::ToHaskell,
    table: &DataConTable,
    site: ReplyTarget,
    root: TypeNodeId,
    facts: &ProgramFacts,
    builder: &mut ManagedBuilder<'build, '_, '_>,
) -> Result<ManagedNode<'build>, PreparedRuntimeError> {
    // A structural reply belongs to the parked site's owner, not to the
    // accumulated session table. Attach that owner's admitted JSON roles for
    // this visit only: `serde_json::Value` then cannot borrow another
    // program's layout, and ordinary JSON effect replies work even when the
    // session table was assembled before this program installed.
    let response_table = table.with_json_layout(facts.json_layout());
    let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
    let root = facts
        .types
        .open_root(root, &mut budget)
        .map_err(|source| PreparedRuntimeError::AnswerTypeEvidence { site, source })?;
    let mut visitor = StructuralAnswerVisitor {
        site,
        root,
        budget,
        facts,
        builder,
        frames: Vec::new(),
        result: None,
        failure: None,
        depth: 0,
    };
    let visited = response.visit(&response_table, &mut visitor);
    if let Some(error) = visitor.failure.take() {
        return Err(error);
    }
    visited.map_err(|source| PreparedRuntimeError::AnswerRejected { site, source })?;
    if !visitor.frames.is_empty() {
        return Err(PreparedRuntimeError::AnswerShape {
            site,
            detail: "the response left a constructor unfinished",
        });
    }
    visitor.result.ok_or(PreparedRuntimeError::AnswerShape {
        site,
        detail: "the response emitted no managed answer root",
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal helper with one call site; the parameters are the disjoint framed-answer \
              build context (payload, target constructor, and lookup tables), not a natural struct"
)]
fn build_framed_structural_node<'build>(
    prefix: &[Box<dyn tidepool_bridge::ToHaskell + Send>],
    handle: PreparedHandle,
    constructor: DataConId,
    field_cursors: Vec<TypeCursor>,
    table: &DataConTable,
    site: ReplyTarget,
    root: TypeCursor,
    budget: TypeWorkBudget,
    facts: &ProgramFacts,
    builder: &mut ManagedBuilder<'build, '_, '_>,
) -> Result<ManagedNode<'build>, PreparedRuntimeError> {
    let response_table = table.with_json_layout(facts.json_layout());
    let fields = Vec::with_capacity(field_cursors.len());
    let mut visitor = StructuralAnswerVisitor {
        site,
        root,
        budget,
        facts,
        builder,
        frames: vec![StructuralFrame {
            host_id: constructor,
            expected: field_cursors
                .into_iter()
                .map(StructuralExpected::Node)
                .collect(),
            fields,
            counts_depth: true,
        }],
        result: None,
        failure: None,
        depth: 1,
    };
    for field in prefix {
        let visited = field.visit(&response_table, &mut visitor);
        if let Some(error) = visitor.failure.take() {
            return Err(error);
        }
        visited.map_err(|source| PreparedRuntimeError::AnswerRejected { site, source })?;
    }
    if visitor.frames.len() != 1 {
        return Err(PreparedRuntimeError::AnswerShape {
            site,
            detail: "a framed prefix left a constructor unfinished",
        });
    }
    #[allow(clippy::expect_used, reason = "checked above: frames.len() == 1")]
    visitor
        .frames
        .last_mut()
        .expect("the outer framed constructor remains open")
        .fields
        .push(ManagedField::Handle(handle));
    let ended = visitor.end_constructor();
    if let Some(error) = visitor.failure.take() {
        return Err(error);
    }
    ended.map_err(|source| PreparedRuntimeError::AnswerRejected { site, source })?;
    visitor.result.ok_or(PreparedRuntimeError::AnswerShape {
        site,
        detail: "the framed response emitted no managed answer root",
    })
}

/// A deliberately small structural sink for values whose Haskell type is
/// fixed by a compiler-produced binding interface. It does not make a
/// `HaskellValue` tree: every completed child is immediately handed to the
/// machine's one managed builder. The builder authenticates constructor
/// descriptors and field representations before it allocates.
struct ManagedMountVisitor<'build, 'builder, 'machine, 'code> {
    builder: &'builder mut ManagedBuilder<'build, 'machine, 'code>,
    frames: Vec<MountFrame<'build>>,
    root: Option<ManagedNode<'build>>,
}

struct MountFrame<'build> {
    host_id: DataConId,
    expected: usize,
    fields: Vec<ManagedField<'build, 'build>>,
}

impl<'build> ManagedMountVisitor<'build, '_, '_, '_> {
    fn rejected(expected: impl Into<String>, got: impl Into<String>) -> BridgeError {
        BridgeError::TypeMismatch {
            expected: expected.into(),
            got: got.into(),
        }
    }

    fn attach(&mut self, field: ManagedField<'build, 'build>) -> Result<(), BridgeError> {
        if let Some(frame) = self.frames.last_mut() {
            if frame.fields.len() == frame.expected {
                return Err(Self::rejected(
                    format!("constructor with {} fields", frame.expected),
                    "too many visitor fields",
                ));
            }
            frame.fields.push(field);
            return Ok(());
        }
        let ManagedField::Node(node) = field else {
            return Err(Self::rejected("one managed value root", "a scalar field"));
        };
        if self.root.replace(node).is_some() {
            return Err(Self::rejected("one visitor root", "multiple visitor roots"));
        }
        Ok(())
    }

    fn scalar(literal: Literal) -> Result<[u8; 16], BridgeError> {
        let word = match literal {
            Literal::LitInt(value) => value as u128,
            Literal::LitWord(value) => u128::from(value),
            Literal::LitChar(value) => u128::from(value as u32),
            Literal::LitFloat(bits) | Literal::LitDouble(bits) => u128::from(bits),
            literal => {
                return Err(Self::rejected(
                    "a scalar literal supported by managed construction",
                    format!("{literal:?}"),
                ))
            }
        };
        Ok(word.to_ne_bytes())
    }

    fn finish(self) -> Result<ManagedNode<'build>, BridgeError> {
        if !self.frames.is_empty() {
            return Err(Self::rejected(
                "closed visitor constructors",
                "unfinished constructor",
            ));
        }
        self.root
            .ok_or_else(|| Self::rejected("one visitor root", "no visitor root"))
    }
}

impl<'build> HaskellVisitor for ManagedMountVisitor<'build, '_, '_, '_> {
    fn begin_constructor(&mut self, id: DataConId, fields: usize) -> Result<(), BridgeError> {
        self.frames.push(MountFrame {
            host_id: id,
            expected: fields,
            fields: Vec::with_capacity(fields),
        });
        Ok(())
    }

    fn end_constructor(&mut self) -> Result<(), BridgeError> {
        let frame = self.frames.pop().ok_or_else(|| {
            Self::rejected(
                "an open visitor constructor",
                "constructor end without begin",
            )
        })?;
        if frame.fields.len() != frame.expected {
            return Err(BridgeError::ArityMismatch {
                con: frame.host_id,
                expected: frame.expected,
                got: frame.fields.len(),
            });
        }
        let node = self
            .builder
            .constructor(frame.host_id, frame.fields)
            .map_err(|error| BridgeError::InternalError(error.to_string()))?;
        self.attach(ManagedField::Node(node))
    }

    fn literal(&mut self, literal: Literal) -> Result<(), BridgeError> {
        if let Literal::LitByteArray(bytes) = literal {
            let node = self
                .builder
                .bytes(&bytes)
                .map_err(|error| BridgeError::InternalError(error.to_string()))?;
            return self.attach(ManagedField::Node(node));
        }
        self.attach(ManagedField::Scalar(Self::scalar(literal)?))
    }

    fn byte_array(&mut self, bytes: Vec<u8>) -> Result<(), BridgeError> {
        let node = self
            .builder
            .bytes(&bytes)
            .map_err(|error| BridgeError::InternalError(error.to_string()))?;
        self.attach(ManagedField::Node(node))
    }

    fn expected_field_rep(&self) -> Option<RuntimeRep> {
        let frame = self.frames.last()?;
        self.builder
            .constructor_field_rep(frame.host_id, frame.fields.len())
            .ok()
            .flatten()
    }
}

fn constructor_replies_equivalent(
    a: &ProgramFacts,
    x: ConstructorReply,
    b: &ProgramFacts,
    y: ConstructorReply,
) -> Result<bool, TypeGraphError> {
    match (x, y) {
        (ConstructorReply::AtSite, ConstructorReply::AtSite) => Ok(true),
        (
            ConstructorReply::StaticWithSite {
                reply: x,
                field: xf,
                payload_field: xp,
                capture_input: xc,
            },
            ConstructorReply::StaticWithSite {
                reply: y,
                field: yf,
                payload_field: yp,
                capture_input: yc,
            },
        ) if (xf, xp, xc) == (yf, yp, yc) => {
            let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
            a.types.rooted_compatible(x, &b.types, y, &mut budget)
        }
        (ConstructorReply::Static(x), ConstructorReply::Static(y)) => {
            let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
            a.types.rooted_compatible(x, &b.types, y, &mut budget)
        }
        _ => Ok(false),
    }
}

fn conflict_text(value: &str) -> String {
    const MAX_CHARS: usize = 256;
    let mut chars = value.chars();
    let mut bounded: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        bounded.push('…');
    }
    bounded
}

fn conflict_identity(value: &SymbolIdentity) -> SymbolIdentity {
    SymbolIdentity {
        unit: conflict_text(&value.unit),
        module: conflict_text(&value.module),
        namespace: conflict_text(&value.namespace),
        occurrence: conflict_text(&value.occurrence),
        record_parent: value.record_parent.as_deref().map(conflict_text),
    }
}

fn reply_type_observation(facts: &ProgramFacts, node: TypeNodeId) -> ReplyTypeObservation {
    let mut budget = TypeWorkBudget::new(256);
    match facts.types.open_root(node, &mut budget) {
        Err(source) => ReplyTypeObservation::Refused(source),
        Ok(cursor) => match cursor.view(&mut budget) {
            Err(source) => ReplyTypeObservation::Refused(source),
            Ok(TypeView::Data(data)) => {
                let constructor_count = data
                    .constructors(&mut budget)
                    .try_fold(0, |count, member| member.map(|_| count + 1));
                match constructor_count {
                    Ok(constructor_count) => ReplyTypeObservation::Data {
                        family: TypeIdentity {
                            symbol: conflict_identity(&data.family().symbol),
                            version: data.family().version.clone(),
                        },
                        argument_count: data.argument_count(),
                        constructor_count,
                    },
                    Err(source) => ReplyTypeObservation::Refused(source),
                }
            }
            Ok(TypeView::Text) => ReplyTypeObservation::Text,
            Ok(TypeView::Integer) => ReplyTypeObservation::Integer,
            Ok(TypeView::Natural) => ReplyTypeObservation::Natural,
            Ok(TypeView::Scalar(rep)) => ReplyTypeObservation::Scalar(rep),
            Ok(TypeView::Unconstructible(reason)) => ReplyTypeObservation::Unconstructible {
                reason: conflict_text(&reason.to_string()),
                rendered: conflict_text(cursor.rendered()),
            },
        },
    }
}

fn reply_conflict_evidence(
    constructor: DataConId,
    existing: &ProgramFacts,
    existing_reply: ConstructorReply,
    incoming: &ProgramFacts,
    incoming_reply: ConstructorReply,
) -> Box<ConstructorReplyConflictEvidence> {
    fn observe(facts: &ProgramFacts, reply: ConstructorReply) -> ConstructorReplyObservation {
        match reply {
            ConstructorReply::AtSite => ConstructorReplyObservation::AtSite,
            ConstructorReply::Static(node)
            | ConstructorReply::StaticWithSite { reply: node, .. } => {
                let input_site = match reply {
                    ConstructorReply::StaticWithSite {
                        field,
                        payload_field,
                        capture_input,
                        ..
                    } => Some((field, payload_field, capture_input)),
                    _ => None,
                };
                ConstructorReplyObservation::Static {
                    node,
                    shape: reply_type_observation(facts, node),
                    input_site,
                }
            }
        }
    }

    Box::new(ConstructorReplyConflictEvidence {
        constructor: existing
            .constructors
            .iter()
            .find_map(|(constructor_identity, host)| {
                (*host == constructor).then(|| ConstructorIdentity {
                    symbol: conflict_identity(&constructor_identity.symbol),
                    family: TypeIdentity {
                        symbol: conflict_identity(&constructor_identity.family.symbol),
                        version: constructor_identity.family.version.clone(),
                    },
                })
            }),
        existing: observe(existing, existing_reply),
        incoming: observe(incoming, incoming_reply),
    })
}

fn site_conflict_boundary(
    a: &ProgramFacts,
    a_row: &SiteRow,
    b: &ProgramFacts,
    b_row: &SiteRow,
) -> Result<Option<SiteConflictBoundary>, TypeGraphError> {
    if a_row.delivery != b_row.delivery {
        return Ok(Some(SiteConflictBoundary::Delivery));
    }
    if a_row.inputs.len() != b_row.inputs.len() {
        return Ok(Some(SiteConflictBoundary::InputArity));
    }
    let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
    if !a
        .types
        .rooted_compatible(a_row.wire, &b.types, b_row.wire, &mut budget)?
    {
        return Ok(Some(SiteConflictBoundary::Wire));
    }
    for (ordinal, (x, y)) in a_row.inputs.iter().zip(&b_row.inputs).enumerate() {
        if !a.types.rooted_compatible(*x, &b.types, *y, &mut budget)? {
            return Ok(Some(SiteConflictBoundary::Input { ordinal }));
        }
    }
    Ok(None)
}

fn site_conflict_evidence(
    boundary: SiteConflictBoundary,
    existing: &ProgramFacts,
    existing_row: &SiteRow,
    incoming: &ProgramFacts,
    incoming_row: &SiteRow,
) -> Box<SiteConflictEvidence> {
    let compared_node = |row: &SiteRow| match boundary {
        SiteConflictBoundary::Wire => Some(row.wire),
        SiteConflictBoundary::Input { ordinal } => Some(row.inputs[ordinal]),
        SiteConflictBoundary::Delivery | SiteConflictBoundary::InputArity => None,
    };
    let observe = |facts: &ProgramFacts, row: &SiteRow| {
        let node = compared_node(row);
        SiteRowObservation {
            origin: conflict_text(&row.origin),
            ordinal: row.ordinal,
            delivery: row.delivery,
            input_arity: row.inputs.len(),
            compared_type: node.map(|node| SiteTypeObservation {
                node,
                shape: reply_type_observation(facts, node),
            }),
        }
    };
    Box::new(SiteConflictEvidence {
        boundary,
        existing: observe(existing, existing_row),
        incoming: observe(incoming, incoming_row),
        graph: compared_node(existing_row)
            .zip(compared_node(incoming_row))
            .map(|(first, second)| {
                // A separate observational budget: cap failure diagnostics at one
                // million units of metadata, edge/path work, independent of admission.
                let mut budget = TypeWorkBudget::new(1_048_576);
                match existing.types.first_evidence_difference(
                    GraphTypeNodeId::new(first.0 as usize),
                    &incoming.types,
                    GraphTypeNodeId::new(second.0 as usize),
                    &mut budget,
                ) {
                    Err(error) => SiteGraphComparison::Refused(error),
                    Ok(None) => SiteGraphComparison::NoDifferenceObserved,
                    Ok(Some(difference)) => SiteGraphComparison::Difference {
                        path: difference.path,
                        path_truncated: difference.path_truncated,
                        edges: difference.edges,
                        existing: conflict_graph_node(&existing.types, difference.existing),
                        incoming: conflict_graph_node(&incoming.types, difference.incoming),
                    },
                }
            }),
    })
}

fn conflict_graph_node(graph: &TypeGraph, node: GraphTypeNodeId) -> SiteGraphNodeObservation {
    let mut sequence_length = None;
    let metadata = match &graph.graph()[node] {
        GraphTypeNode::Root {
            domain,
            binders,
            rendered,
        } => {
            sequence_length = Some(binders.len());
            GraphTypeNode::Root {
                domain: *domain,
                binders: binders.iter().copied().take(16).collect(),
                rendered: conflict_text(rendered),
            }
        }
        GraphTypeNode::Declaration {
            identity,
            parameters,
            form,
            restriction,
        } => {
            sequence_length = Some(parameters.len());
            let form = match form {
                GraphDeclarationForm::Opaque { head_kind, reason } => {
                    GraphDeclarationForm::Opaque {
                        head_kind: *head_kind,
                        reason: conflict_text(reason),
                    }
                }
                other => other.clone(),
            };
            GraphTypeNode::Declaration {
                identity: TypeIdentity {
                    symbol: conflict_identity(&identity.symbol),
                    version: identity.version.clone(),
                },
                parameters: parameters.iter().copied().take(16).collect(),
                form,
                restriction: *restriction,
            }
        }
        GraphTypeNode::ConstructorTemplate {
            constructor,
            identity,
        } => GraphTypeNode::ConstructorTemplate {
            constructor: *constructor,
            identity: ConstructorIdentity {
                symbol: conflict_identity(&identity.symbol),
                family: TypeIdentity {
                    symbol: conflict_identity(&identity.family.symbol),
                    version: identity.family.version.clone(),
                },
            },
        },
        GraphTypeNode::Literal(GraphTypeLiteral::Natural(value)) => {
            GraphTypeNode::Literal(GraphTypeLiteral::Natural(conflict_text(value)))
        }
        GraphTypeNode::Literal(GraphTypeLiteral::Symbol(value)) => {
            GraphTypeNode::Literal(GraphTypeLiteral::Symbol(conflict_text(value)))
        }
        other => other.clone(),
    };
    SiteGraphNodeObservation {
        node: node.index(),
        metadata,
        sequence_length,
    }
}

/// A boxed or unboxed non-negative `Int` field: the leading site argument of
/// an extractor-sited kernel request.
fn site_field(field: &HaskellValue, table: &DataConTable) -> Option<u64> {
    match field {
        HaskellValue::Lit(Literal::LitInt(n)) => u64::try_from(*n).ok(),
        HaskellValue::Con(id, inner)
            if table.get_by_qualified_name("GHC.Types.I#") == Some(*id) =>
        {
            match inner.as_slice() {
                [HaskellValue::Lit(Literal::LitInt(n))] => u64::try_from(*n).ok(),
                _ => None,
            }
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// PreparedEngine — the prepared half of a resident session's engine
// ---------------------------------------------------------------------------

/// The result of observing a between-turn collection opportunity.
/// A skipped collection does not establish quiescence or reset its policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MajorCollectionOutcome {
    NotDue,
    NotQuiescent,
    Collected,
}

/// The prepared-STG half of a resident session's engine: one machine shared
/// by every program the session's turns install, plus what the session keeps
/// about each program once the machine owns its code. Bindings, generations,
/// scopes and leases stay in `PersistentSession`; this owns only code and heap.
///
/// A session on the prepared route bootstraps its machine from its first
/// turn's program ([`Self::bootstrap`]) and installs every later one against
/// the session's live prepared bindings ([`Self::install`]). A turn runs as
/// its settled scaffold ([`Self::run_settled`]): the host reads completion or
/// suspension from one constructor layer and never walks freer data.
pub struct PreparedEngine {
    machine: PreparedMachine<'static>,
    programs: BTreeMap<ProgramId, ProgramFacts>,
    /// Closed compiler helpers whose pin belongs to the engine, not a turn.
    apply_host: Option<ProgramId>,
    /// The machine-owned site index: which installed program's site table is
    /// authoritative for each typed site id. Extended in the install
    /// transaction before any code is compiled; a conflicting duplicate
    /// refuses the install (see [`Self::install`]).
    sites: BTreeMap<u64, SiteWitness>,
    /// Canonical evidence for exact request constructors. Each witness indexes
    /// the owner's immutable constructor reply table; static replies never
    /// manufacture a site row.
    constructor_replies: BTreeMap<DataConId, SiteWitness>,
    last_major: CollectionBaseline,
    /// Persistent sessions supply their image owner at bootstrap. Standalone
    /// engines can also compile directly into their own machine.
    registry: Option<Arc<ImageRegistry>>,
}

/// One snapshot per successful collection. A refused or skipped collection
/// leaves the original pressure visible at the next quiescent point.
#[derive(Clone, Copy, Default)]
struct CollectionBaseline {
    completed: u64,
    survivors: CollectionPressure,
}

#[derive(Debug, PartialEq, Eq)]
enum CollectionTrigger {
    Storage,
    ArenaCount,
    ProgramCount,
    DescriptorCount,
}

/// The decision and its measured inputs belong to one pressure sample.
struct CollectionCheck {
    trigger: Option<CollectionTrigger>,
    arenas: usize,
    programs: usize,
    descriptors: usize,
    arena_bytes: usize,
    external_bytes: usize,
    instance_bytes: usize,
}

impl CollectionBaseline {
    fn live_bytes(self) -> Option<usize> {
        (self.completed != 0).then_some(self.survivors.used_arena_bytes)
    }

    /// Amortize a scan over up to 1/16 of the surviving library. A small
    /// session still collects every four installations. A large one can
    /// accumulate at most four waves of eight single-program displays.
    /// Parcel imports may add arenas without installing a single image.
    fn check(self, current: CollectionPressure) -> CollectionCheck {
        const MIN_INSTALLS: usize = 4;
        const MAX_GROWTH: usize = 32;
        const GROWTH_BYTES: usize = 1024 * 1024;
        let live = self.survivors;
        let added = current.programs - live.programs;
        let descriptors = current.descriptor_rows - live.descriptor_rows;
        // Compaction can release arenas before the last nursery collection
        // refuses retirement. Program metadata is only released on success.
        let arenas = current.old_arenas.saturating_sub(live.old_arenas);

        // Charge a MiB of combined growth, including before the first
        // collection. A percentage of a few live words is too small to
        // justify scanning thousands of programs after one tiny promotion.
        let arena_bytes = current.arena_bytes.saturating_sub(live.arena_bytes);
        let external_bytes = current.external_bytes.saturating_sub(live.external_bytes);
        let instance_bytes = current.instance_bytes - live.instance_bytes;
        let trigger = if arena_bytes + external_bytes + instance_bytes >= GROWTH_BYTES {
            Some(CollectionTrigger::Storage)
        } else if arenas >= MAX_GROWTH {
            Some(CollectionTrigger::ArenaCount)
        } else if added >= MAX_GROWTH
            || (added >= MIN_INSTALLS && added >= live.programs.div_ceil(16))
        {
            Some(CollectionTrigger::ProgramCount)
        } else if added >= MIN_INSTALLS && descriptors >= live.descriptor_rows.div_ceil(16).max(1) {
            Some(CollectionTrigger::DescriptorCount)
        } else {
            None
        };
        CollectionCheck {
            trigger,
            arenas,
            programs: added,
            descriptors,
            arena_bytes,
            external_bytes,
            instance_bytes,
        }
    }
}

/// The run's parking policy, carried onto the eval thread beside the settle
/// plan: what a suspension is parked with. `pub` alongside
/// [`PreparedEngine::park_suspension`], which takes it.
#[derive(Clone, Copy)]
pub struct ParkPolicy {
    pub principal: PrincipalId,
    pub effect_policy: EffectRunPolicy,
    pub live_payload: LivePayloadPolicy,
}

/// How a settled entry (the scaffold or a resume) is called: nothing is
/// observed by the call itself, and no collection is forced before the
/// layer is read.
const SETTLE_CALL: PreparedCallOptions = PreparedCallOptions {
    observation_budget: 0,
    collect_before_observation: false,
};

/// Immutable declarations issued for one actual observed request. The request
/// constructor's declaring image is independent of the reply type's owner and
/// the program whose resume entry runs the continuation. This proof is not a
/// complete request ADT schema or a dictionary for decoding nested fields.
#[derive(Clone)]
pub struct PreparedRequestDeclaration {
    declarations: Arc<DefinitionFacts>,
    constructor: DataConId,
    declaration: usize,
    fields: usize,
}

impl std::fmt::Debug for PreparedRequestDeclaration {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedRequestDeclaration")
            .field("constructor", &self.constructor)
            .field("identity", &self.constructor_identity())
            .field("fields", &self.fields)
            .finish_non_exhaustive()
    }
}

impl PreparedRequestDeclaration {
    pub fn constructor_id(&self) -> DataConId {
        self.constructor
    }

    pub fn constructor_identity(&self) -> &ConstructorIdentity {
        &self.declarations.constructors[self.declaration].0
    }

    pub fn observed_fields(&self) -> usize {
        self.fields
    }
}

/// One suspension parked by [`PreparedEngine::park_suspension`]: the frame's
/// id and the observed request.
pub struct PreparedParked {
    pub id: ContinuationId,
    pub request: HaskellValue,
    pub(crate) context: Arc<PreparedRequestDeclaration>,
}

/// A parked frame re-entered by [`PreparedEngine::resume_parked`]: the
/// settled layer the resume produced, under the frame's resource scope, by the runner
/// program whose entry re-entered it (the program a further suspension is
/// parked against).
pub struct PreparedResumed {
    pub settlement: PreparedSettlement,
    pub realm: RealmId,
    pub runner: ProgramId,
}

// SAFETY: the machine is the only non-auto-`Send` field, and `PersistentSession`
// moves the engine
// between exactly one owning thread at a time (stowed XOR running).
unsafe impl Send for PreparedEngine {}

static_assertions::assert_impl_all!(PreparedEngine: Send);

/// One turn's settled computation, read from the `Settled` layer its
/// `__prepared` scaffold produced. Every handle is retained under the run's
/// resource scope until the caller adopts or releases it.
#[derive(Debug)]
pub enum PreparedSettlement {
    /// The computation completed; `value` is in weak head normal form.
    Done { value: PreparedHandle },
    /// The computation requested an effect and retained its continuation.
    Suspended {
        request: PreparedHandle,
        continuation: PreparedHandle,
    },
}

/// The live binding an artifact's declared import resolves to by identity:
/// the newest prepared binding whose recorded identity is `identity`, or the
/// one at `generation` when the artifact pins one.
///
/// `index` answers the "which id" question in O(1) (amortized) instead of
/// scanning every live binding -- see [`super::binding_table`] -- and `get`
/// on the resolved id is an ordinary `BindingTable` id lookup.
fn resolve_prepared_import<'a>(
    bindings: &'a BindingTable,
    index: &BindingIndex,
    identity: &SymbolIdentity,
    generation: Option<u64>,
) -> Option<&'a BindingEntry> {
    let id = index.resolve_prepared(identity, generation)?;
    bindings.get(id)
}

fn build_host_text_node<'build>(
    builder: &mut ManagedBuilder<'build, '_, '_>,
    text: &str,
    text_id: DataConId,
) -> Result<ManagedNode<'build>, PreparedRuntimeError> {
    let length = i64::try_from(text.len()).map_err(|_| PreparedRuntimeError::HostMount {
        detail: "host Text exceeds the worker Int length range".into(),
    })?;
    let bytes = builder
        .bytes(text.as_bytes())
        .map_err(PreparedRuntimeError::Run)?;
    let mut zero = [0_u8; 16];
    zero[..8].copy_from_slice(&0_i64.to_ne_bytes());
    let mut len = [0_u8; 16];
    len[..8].copy_from_slice(&length.to_ne_bytes());
    builder
        .constructor(
            text_id,
            [
                ManagedField::Node(bytes),
                ManagedField::Scalar(zero),
                ManagedField::Scalar(len),
            ],
        )
        .map_err(PreparedRuntimeError::Run)
}

impl PreparedEngine {
    pub(super) fn authenticated_request_types(
        &self,
        request: &Arc<tidepool_toolchain::declaration_join::AuthenticatedRequestTypes>,
    ) -> Option<Arc<AuthenticatedSiteTypes>> {
        let graph = self.request_site_type_evidence(request.site())?;
        Some(Arc::new(AuthenticatedSiteTypes {
            graph: Arc::new(graph),
            request: request.clone(),
            commitment: OnceLock::new(),
        }))
    }

    /// Observe the installed graph for request-scope compatibility checks.
    pub fn request_site_type_evidence(&self, site: u64) -> Option<SiteTypeEvidence> {
        let witness = self.sites.get(&site)?;
        let facts = self.programs.get(&witness.owner)?;
        let row = facts.sites.get(witness.row)?;
        Some(SiteTypeEvidence {
            commitment: OnceLock::new(),
            types: Arc::clone(&facts.types),
            constructors: Arc::clone(&facts.constructors),
            input: *row.inputs.first()?,
            answer: row.wire,
        })
    }

    /// Compare the original request graph with the access site installed in
    /// this machine. Its raw reply is independent of the final canonical
    /// response input retained for result observation.
    pub fn request_scope_types_match(
        &self,
        request: &SiteTypeEvidence,
        access_site: u64,
    ) -> Result<bool, TypeGraphError> {
        let Some(witness) = self.sites.get(&access_site) else {
            return Ok(false);
        };
        let Some(facts) = self.programs.get(&witness.owner) else {
            return Ok(false);
        };
        let Some(row) = facts.sites.get(witness.row) else {
            return Ok(false);
        };
        let [input, raw_reply, _canonical_response] = row.inputs.as_slice() else {
            return Ok(false);
        };
        let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
        Ok(request
            .types
            .rooted_compatible(request.input, &facts.types, *input, &mut budget)?
            && request.types.rooted_compatible(
                request.answer,
                &facts.types,
                *raw_reply,
                &mut budget,
            )?)
    }
    /// Stream a structurally encoded host value into the resident heap. The
    /// caller supplies the compiler-authenticated constructor table for the
    /// typed binding it will mount; no source-text representation is involved.
    pub fn build_host_value(
        &mut self,
        realm: RealmId,
        value: &dyn tidepool_bridge::ToHaskell,
        table: &DataConTable,
    ) -> Result<PreparedHandle, PreparedRuntimeError> {
        self.machine.managed_builder(|mut builder| {
            let root = {
                let mut visitor = ManagedMountVisitor {
                    builder: &mut builder,
                    frames: Vec::new(),
                    root: None,
                };
                value.visit(table, &mut visitor).map_err(|error| {
                    PreparedRuntimeError::HostMount {
                        detail: error.to_string(),
                    }
                })?;
                visitor
                    .finish()
                    .map_err(|error| PreparedRuntimeError::HostMount {
                        detail: error.to_string(),
                    })?
            };
            builder
                .finish(realm, root)
                .map_err(PreparedRuntimeError::Run)
        })
    }

    /// Stream a host JSON document into the resident heap. The caller supplies
    /// the compiler-authenticated table for the binding it will mount; this
    /// method deliberately has no source-text representation or parser path.
    pub fn build_host_json(
        &mut self,
        realm: RealmId,
        value: &serde_json::Value,
        layout: &JsonLayout<DataConId>,
    ) -> Result<PreparedHandle, PreparedRuntimeError> {
        self.machine.managed_builder(|mut builder| {
            let root = {
                let mut visitor = ManagedMountVisitor {
                    builder: &mut builder,
                    frames: Vec::new(),
                    root: None,
                };
                tidepool_bridge::json_builder::visit_json(value, layout, &mut visitor).map_err(
                    |error| PreparedRuntimeError::HostMount {
                        detail: error.to_string(),
                    },
                )?;
                visitor
                    .finish()
                    .map_err(|error| PreparedRuntimeError::HostMount {
                        detail: error.to_string(),
                    })?
            };
            builder
                .finish(realm, root)
                .map_err(PreparedRuntimeError::Run)
        })
    }

    /// Build Text with the physical constructor already admitted by HostCarrier.
    pub(super) fn build_host_text_exact(
        &mut self,
        realm: RealmId,
        text: &str,
        text_id: DataConId,
    ) -> Result<PreparedHandle, PreparedRuntimeError> {
        self.machine.managed_builder(|mut builder| {
            let root = build_host_text_node(&mut builder, text, text_id)?;
            builder
                .finish(realm, root)
                .map_err(PreparedRuntimeError::Run)
        })
    }

    /// Compile `linked` (or reuse an already-compiled image) and install it,
    /// consulting [`Self::registry`] when this engine has one. Shared by
    /// [`Self::install`]'s single-checkout path.
    fn compile_and_install(
        &mut self,
        linked: tidepool_repr::execution_schema::LinkedProgram,
        imports: ImportBindings,
    ) -> Result<(ProgramId, Arc<DefinitionFacts>), PreparedRuntimeError> {
        let Some(registry) = self.registry.clone() else {
            let compiled = self
                .machine
                .compile_for_install(&linked)
                .map_err(PreparedRuntimeError::Compile)?;
            let definitions = Arc::clone(compiled.definition_facts());
            let program = self
                .machine
                .install_program(compiled, imports)
                .map_err(PreparedRuntimeError::Install)?;
            return Ok((program, definitions));
        };
        let image = match registry.lookup(&linked) {
            Some(image) => image,
            None => {
                let compiled = self
                    .machine
                    .compile_for_install(&linked)
                    .map_err(PreparedRuntimeError::Compile)?;
                registry.insert(linked, Arc::new(compiled))
            }
        };
        let definitions = Arc::clone(image.definition_facts());
        let program = self
            .machine
            .install_shared(image, imports)
            .map_err(PreparedRuntimeError::Install)?;
        Ok((program, definitions))
    }

    /// Create the session's machine from its first turn's program and
    /// install that program. The first turn can import nothing: no prepared
    /// binding exists before the machine does. Uses the default nursery
    /// size; see [`Self::bootstrap_with_nursery_bytes`] for a caller-chosen
    /// size (e.g. a session's configured `nursery_size`, or a one-shot
    /// caller that wants a small nursery to force collections).
    pub fn bootstrap(prepared: PreparedProgram) -> Result<(Self, ProgramId), PreparedRuntimeError> {
        Self::bootstrap_with_nursery_bytes(prepared, RunOptions::default().nursery_bytes)
    }

    /// As [`Self::bootstrap`], with an explicit nursery size instead of the
    /// default.
    pub fn bootstrap_with_nursery_bytes(
        prepared: PreparedProgram,
        nursery_bytes: usize,
    ) -> Result<(Self, ProgramId), PreparedRuntimeError> {
        Self::bootstrap_shared(prepared, nursery_bytes, None)
    }

    /// As [`Self::bootstrap_with_nursery_bytes`], installing the first
    /// program through `registry` when one is given: a machine bootstrapped
    /// from a program another machine already compiled installs that same
    /// image, so the two never hold two copies of one program's descriptors
    /// and statics. The engine keeps the registry for every later install.
    pub fn bootstrap_shared(
        prepared: PreparedProgram,
        nursery_bytes: usize,
        registry: Option<Arc<ImageRegistry>>,
    ) -> Result<(Self, ProgramId), PreparedRuntimeError> {
        let entry = prepared.entry();
        let linked = link_program(prepared, &MachineImports::default())?;
        let image = match &registry {
            Some(registry) => match registry.lookup(&linked) {
                Some(image) => image,
                None => {
                    let compiled =
                        CompiledProgram::compile(&linked).map_err(PreparedRuntimeError::Compile)?;
                    registry.insert(linked, Arc::new(compiled))
                }
            },
            None => {
                Arc::new(CompiledProgram::compile(&linked).map_err(PreparedRuntimeError::Compile)?)
            }
        };
        let facts = ProgramFacts::from_image(&image, Some(entry));
        let (machine, program) =
            PreparedMachine::new_shared(image, PreparedMachineOptions { nursery_bytes })
                .map_err(PreparedRuntimeError::Install)?;
        let mut engine = Self::from_machine(machine, registry);
        // The first program can conflict only with itself.
        let admitted = engine.admit_program_facts(facts)?;
        engine.finish_program_install(program, admitted)?;
        Ok((engine, program))
    }

    fn from_machine(
        machine: PreparedMachine<'static>,
        registry: Option<Arc<ImageRegistry>>,
    ) -> Self {
        Self {
            machine,
            programs: BTreeMap::new(),
            apply_host: None,
            sites: BTreeMap::new(),
            constructor_replies: BTreeMap::new(),
            last_major: CollectionBaseline::default(),
            registry,
        }
    }

    /// Bootstrap an empty native machine for a certified target plus its
    /// demanded source groups. The batch installer publishes them together;
    /// no provisional legacy program or metadata becomes visible first.
    pub(crate) fn empty_certified(
        nursery_bytes: usize,
        registry: Arc<ImageRegistry>,
    ) -> Result<Self, PreparedRuntimeError> {
        let machine = PreparedMachine::empty(PreparedMachineOptions { nursery_bytes })
            .map_err(PreparedRuntimeError::Install)?;
        Ok(Self::from_machine(machine, Some(registry)))
    }

    /// The rows of `facts` that installing it would make canonical: every
    /// site no installed program declares yet. A site already installed (by
    /// an earlier program, or earlier in `facts` itself) is accepted only when
    /// the two rows carry the same evidence ([`site_conflict_boundary`]); the
    /// existing owner stays canonical and nothing is added for it. A
    /// conflicting duplicate is [`PreparedRuntimeError::SiteConflict`] and the
    /// caller installs nothing.
    fn plan_sites(&self, facts: &ProgramFacts) -> Result<Vec<(u64, usize)>, PreparedRuntimeError> {
        let mut planned: Vec<(u64, usize)> = Vec::new();
        for (row, site) in facts.sites.iter().enumerate() {
            let (owner, owner_facts, owner_row) = if let Some(witness) = self.sites.get(&site.site)
            {
                let owner =
                    self.programs
                        .get(&witness.owner)
                        .ok_or(PreparedRuntimeError::Install(
                            ExecutionError::UnknownProgram(witness.owner),
                        ))?;
                (Some(witness.owner), owner, &owner.sites[witness.row])
            } else if let Some((_, earlier)) = planned.iter().find(|(id, _)| *id == site.site) {
                (None, facts, &facts.sites[*earlier])
            } else {
                planned.push((site.site, row));
                continue;
            };
            if let Some(boundary) = site_conflict_boundary(owner_facts, owner_row, facts, site)? {
                let evidence =
                    site_conflict_evidence(boundary, owner_facts, owner_row, facts, site);
                tracing::warn!(
                    target: "tidepool_runtime::prepared_install",
                    site = site.site,
                    ?owner,
                    ?evidence,
                    "typed site admission refused"
                );
                return Err(match owner {
                    Some(owner) => PreparedRuntimeError::SiteConflict {
                        site: site.site,
                        owner,
                        evidence,
                    },
                    None => PreparedRuntimeError::DuplicateSite {
                        site: site.site,
                        evidence,
                    },
                });
            }
        }
        Ok(planned)
    }

    fn plan_constructor_replies(
        &self,
        facts: &ProgramFacts,
    ) -> Result<Vec<(DataConId, usize)>, PreparedRuntimeError> {
        let mut planned: Vec<(DataConId, usize)> = Vec::new();
        for (row, &(host_id, reply)) in facts.constructor_replies.iter().enumerate() {
            let (owner, owner_facts, owner_reply) =
                if let Some(witness) = self.constructor_replies.get(&host_id) {
                    let owner =
                        self.programs
                            .get(&witness.owner)
                            .ok_or(PreparedRuntimeError::Install(
                                ExecutionError::UnknownProgram(witness.owner),
                            ))?;
                    (
                        Some(witness.owner),
                        owner,
                        owner.constructor_replies[witness.row].1,
                    )
                } else if let Some((_, earlier)) = planned.iter().find(|(id, _)| *id == host_id) {
                    (None, facts, facts.constructor_replies[*earlier].1)
                } else {
                    planned.push((host_id, row));
                    continue;
                };
            let equivalent =
                constructor_replies_equivalent(owner_facts, owner_reply, facts, reply)?;
            if !equivalent || owner_facts.json_layout() != facts.json_layout() {
                tracing::debug!(
                    target: "tidepool_runtime::reply_evidence",
                    constructor = ?host_id,
                    existing_owner = ?owner,
                    existing_native = ?owner_facts.code_owner,
                    existing_reply = ?owner_reply,
                    existing_json = ?owner_facts.json_layout(),
                    incoming_native = ?facts.code_owner,
                    incoming_reply = ?reply,
                    incoming_json = ?facts.json_layout(),
                    equivalent,
                    "canonical constructor reply compared"
                );
            }
            if !equivalent {
                return Err(match owner {
                    Some(owner) => PreparedRuntimeError::ConstructorReplyConflict {
                        constructor: host_id,
                        owner,
                        evidence: reply_conflict_evidence(
                            host_id,
                            owner_facts,
                            owner_reply,
                            facts,
                            reply,
                        ),
                    },
                    None => PreparedRuntimeError::DuplicateConstructorReply {
                        constructor: host_id,
                        evidence: reply_conflict_evidence(
                            host_id,
                            owner_facts,
                            owner_reply,
                            facts,
                            reply,
                        ),
                    },
                });
            }
        }
        Ok(planned)
    }

    /// Both indexes' plans for installing `facts`, checked before anything
    /// is compiled or published.
    fn plan_evidence(&self, facts: &ProgramFacts) -> Result<EvidencePlan, PreparedRuntimeError> {
        Ok(EvidencePlan {
            sites: self.plan_sites(facts)?,
            constructor_replies: self.plan_constructor_replies(facts)?,
        })
    }

    fn admit_program_facts(
        &self,
        facts: ProgramFacts,
    ) -> Result<AdmittedProgramFacts, PreparedRuntimeError> {
        let plan = self.plan_evidence(&facts)?;
        Ok(AdmittedProgramFacts { facts, plan })
    }

    /// Check duplicate site and verb ownership across a batch before any
    /// machine mutation. Equal evidence keeps its first planned owner.
    fn plan_batch_evidence(
        &self,
        facts: Vec<ProgramFacts>,
    ) -> Result<Vec<AdmittedProgramFacts>, PreparedRuntimeError> {
        let mut sites = BTreeMap::<u64, (usize, usize)>::new();
        let mut verbs = BTreeMap::<DataConId, (usize, usize)>::new();
        let mut plans = Vec::with_capacity(facts.len());
        for (group, group_facts) in facts.iter().enumerate() {
            let mut plan = self.plan_evidence(group_facts)?;
            let mut accepted_sites = Vec::new();
            for (site, row) in plan.sites.drain(..) {
                if let Some(&(prior_group, prior_row)) = sites.get(&site) {
                    if let Some(boundary) = site_conflict_boundary(
                        &facts[prior_group],
                        &facts[prior_group].sites[prior_row],
                        group_facts,
                        &group_facts.sites[row],
                    )? {
                        return Err(PreparedRuntimeError::DuplicateSite {
                            site,
                            evidence: site_conflict_evidence(
                                boundary,
                                &facts[prior_group],
                                &facts[prior_group].sites[prior_row],
                                group_facts,
                                &group_facts.sites[row],
                            ),
                        });
                    }
                } else {
                    sites.insert(site, (group, row));
                    accepted_sites.push((site, row));
                }
            }
            plan.sites = accepted_sites;
            let mut accepted_verbs = Vec::new();
            for (host_id, row) in plan.constructor_replies.drain(..) {
                if let Some(&(prior_group, prior_row)) = verbs.get(&host_id) {
                    let equivalent = constructor_replies_equivalent(
                        &facts[prior_group],
                        facts[prior_group].constructor_replies[prior_row].1,
                        group_facts,
                        group_facts.constructor_replies[row].1,
                    )?;
                    if !equivalent || facts[prior_group].json_layout() != group_facts.json_layout()
                    {
                        tracing::debug!(
                            target: "tidepool_runtime::reply_evidence",
                            constructor = ?host_id,
                            existing_batch_group = prior_group,
                            existing_native = ?facts[prior_group].code_owner,
                            existing_reply = ?facts[prior_group].constructor_replies[prior_row].1,
                            existing_json = ?facts[prior_group].json_layout(),
                            incoming_batch_group = group,
                            incoming_native = ?group_facts.code_owner,
                            incoming_reply = ?group_facts.constructor_replies[row].1,
                            incoming_json = ?group_facts.json_layout(),
                            equivalent,
                            "batch constructor reply compared"
                        );
                    }
                    if !equivalent {
                        return Err(PreparedRuntimeError::DuplicateConstructorReply {
                            constructor: host_id,
                            evidence: reply_conflict_evidence(
                                host_id,
                                &facts[prior_group],
                                facts[prior_group].constructor_replies[prior_row].1,
                                group_facts,
                                group_facts.constructor_replies[row].1,
                            ),
                        });
                    }
                } else {
                    verbs.insert(host_id, (group, row));
                    accepted_verbs.push((host_id, row));
                }
            }
            plan.constructor_replies = accepted_verbs;
            plans.push(plan);
        }
        Ok(facts
            .into_iter()
            .zip(plans)
            .map(|(facts, plan)| AdmittedProgramFacts { facts, plan })
            .collect())
    }

    /// Retain exports before any session metadata or source custody publishes.
    /// An existing export keeps its root. Optional absence is benign only on a
    /// reusable machine; retention failures release this stage's earlier roots
    /// and return the original error without publishing a partial export map.
    fn finish_program_install(
        &mut self,
        program: ProgramId,
        admitted: AdmittedProgramFacts,
    ) -> Result<(), PreparedRuntimeError> {
        self.machine
            .pin(program)
            .map_err(PreparedRuntimeError::Install)?;
        self.publish_admitted_program(program, admitted);
        Ok(())
    }

    fn publish_admitted_program(&mut self, program: ProgramId, admitted: AdmittedProgramFacts) {
        self.programs.entry(program).or_insert(admitted.facts);
        self.publish_evidence(program, admitted.plan);
    }

    /// Publish canonical site and constructor reply ownership together.
    fn publish_evidence(&mut self, program: ProgramId, plan: EvidencePlan) {
        if tracing::enabled!(target: "tidepool_runtime::reply_evidence", tracing::Level::DEBUG) {
            let facts = &self.programs[&program];
            for (constructor, row) in &plan.constructor_replies {
                tracing::debug!(
                    target: "tidepool_runtime::reply_evidence",
                    ?program,
                    native = ?facts.code_owner,
                    ?constructor,
                    reply = ?facts.constructor_replies[*row].1,
                    json_layout = ?facts.json_layout(),
                    "canonical constructor reply published"
                );
            }
        }
        let witness = |row| SiteWitness {
            owner: program,
            row,
        };
        self.sites.extend(
            plan.sites
                .into_iter()
                .map(|(site, row)| (site, witness(row))),
        );
        self.constructor_replies.extend(
            plan.constructor_replies
                .into_iter()
                .map(|(host_id, row)| (host_id, witness(row))),
        );
    }

    pub(super) fn installed_program_sources(&self, program: ProgramId) -> &NativeSourceCustody {
        &self
            .programs
            .get(&program)
            .expect("successful installation owns program facts")
            .native_sources
    }

    /// Install a later turn's program. Every global it declares is resolved
    /// to a live prepared binding in `bindings` by the identity recorded at
    /// bind time (at the declared `required_generation`, or the newest), and
    /// the artifact is linked against those bindings' live shape before
    /// anything is compiled, so a stale generation or an unresolvable
    /// identity is a typed link error with no machine side effect.
    pub(crate) fn install(
        &mut self,
        prepared: PreparedProgram,
        bindings: &BindingTable,
        index: &BindingIndex,
        retained_sources: &dyn Fn(&BindingEntry) -> Option<NativeSourceCustody>,
    ) -> Result<ProgramId, PreparedRuntimeError> {
        let mut clock = std::time::Instant::now();
        let mut lap = || {
            let now = std::time::Instant::now();
            let elapsed = now.duration_since(clock);
            clock = now;
            elapsed.as_millis() as u64
        };
        let (values, imports, imported_sources) =
            self.resolve_imports(&prepared, bindings, index, retained_sources)?;
        let resolve_imports_ms = lap();
        let import_count = imports.len();
        let mut facts = ProgramFacts::of(&prepared);
        facts.native_sources.merge(&imported_sources);
        // Site evidence is checked before anything is compiled or published:
        // a conflicting duplicate leaves the machine, its programs and the
        // site index exactly as they were.
        let mut admitted = self.admit_program_facts(facts)?;
        let evidence_ms = lap();
        let linked = link_program(prepared, &values)?;
        let link_ms = lap();
        // `compile_and_install` consults `self.registry` (when this engine
        // has one) before compiling: a hit installs the already-compiled
        // image through `install_shared` and compiles nothing, so
        // `compile_ms` below also covers a registry lookup on the hit path.
        let (program, definitions) = self.compile_and_install(linked, imports)?;
        admitted.facts.definitions = definitions;
        let compile_install_ms = lap();
        tracing::info!(
            target: "tidepool_runtime::prepared_install",
            resolve_imports_ms,
            evidence_ms,
            link_ms,
            compile_install_ms,
            imports = import_count,
            "prepared install"
        );
        self.finish_program_install(program, admitted)?;
        Ok(program)
    }

    /// Resolve `prepared`'s declared globals against `bindings`/`index` (and
    /// the exact scoped value owner), one live-handle fact snapshot
    /// per import, including its paired runtime source contribution.
    fn resolve_imports(
        &self,
        prepared: &PreparedProgram,
        bindings: &BindingTable,
        index: &BindingIndex,
        retained_sources: &dyn Fn(&BindingEntry) -> Option<NativeSourceCustody>,
    ) -> Result<(MachineImports, ImportBindings, NativeSourceCustody), PreparedRuntimeError> {
        let mut values = MachineImports::default();
        let mut imports = ImportBindings::new();
        let mut sources = NativeSourceCustody::default();
        for declaration in prepared.globals() {
            let identity = &declaration.identity;
            let Some(entry) =
                resolve_prepared_import(bindings, index, identity, declaration.required_generation)
            else {
                continue;
            };
            let BoundValue { handle, .. } = &entry.value;
            let handle = *handle;
            let evaluated = self
                .machine
                .handle_is_evaluated(handle)
                .map_err(PreparedRuntimeError::Install)?;
            let source = retained_sources(entry)
                .ok_or(PreparedRuntimeError::MissingRetainedSource { id: entry.id })?;
            sources.merge(&source);
            values.values.insert(
                identity.clone(),
                ImportedValue {
                    identity: identity.clone(),
                    rep: handle.rep(),
                    entry_signature: None,
                    evaluated,
                    generation: entry.module.gen().0,
                },
            );
            imports.insert(identity.clone(), handle);
        }
        Ok((values, imports, sources))
    }

    fn admit_source_instances(
        &mut self,
        bindings: &mut BindingTable,
        scope: tidepool_codegen::scope::ScopeId,
        staged: &mut CertifiedTurnInstall,
    ) -> Result<tidepool_codegen::binding_table::SourceScopeAdmission, PreparedRuntimeError> {
        self.machine
            .prepare_world_native_slot_publication(std::mem::take(&mut staged.native_slots))
            .map_err(PreparedRuntimeError::Install)?
            .admit(bindings, scope, std::mem::take(&mut staged.domain_leases))
            .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)
    }

    pub(in crate::session) fn lookup_world_native_slot(
        &self,
        permit: &tidepool_codegen::binding_table::WorldNativeSlotPermit,
        selected: Option<&NativeInstanceLease>,
    ) -> Result<
        Option<tidepool_codegen::prepared_program::WorldNativeInstanceWitness>,
        PreparedRuntimeError,
    > {
        self.machine
            .lookup_world_native_slot(permit, selected)
            .map_err(PreparedRuntimeError::Install)
    }

    pub(in crate::session) fn retire_world_native_domains(
        &mut self,
        retired: impl IntoIterator<Item = tidepool_codegen::binding_table::WorldNativeDomainRetirement>,
    ) {
        self.machine.retire_world_native_domains(retired);
    }

    /// Consume one pinned batch. Failed slot or source admission releases
    /// exactly its provisional roots. A successful admission leaves no
    /// fallible step before the installed programs become visible.
    pub(in crate::session) fn commit_certified_turn(
        &mut self,
        bindings: &mut BindingTable,
        scope: tidepool_codegen::scope::ScopeId,
        mut staged: CertifiedTurnInstall,
    ) -> Result<
        (
            ProgramId,
            tidepool_codegen::binding_table::SourceScopeAdmission,
        ),
        PreparedRuntimeError,
    > {
        let keys = match self.admit_source_instances(bindings, scope, &mut staged) {
            Ok(keys) => keys,
            Err(primary) => {
                return Err(primary.after_install_abort(self.abort_certified_turn(staged)))
            }
        };
        let groups = staged
            .groups
            .into_iter()
            .map(|group| {
                self.publish_admitted_program(group.program, group.admitted);
                group.program
            })
            .collect::<Vec<_>>();
        self.publish_admitted_program(staged.target.program, staged.target.admitted);
        if let Some(support) = staged.apply_support {
            if self.apply_host.is_none() {
                self.publish_admitted_program(support.program, support.admitted);
                self.apply_host = Some(support.program);
            } else {
                // Another staged turn may have committed support first. Its
                // engine pin already owns the capability; this batch's unused
                // projection can retire without replacing that owner.
                assert!(
                    self.unpin(support.program),
                    "unused support retains its install pin"
                );
            }
        }
        for group in groups {
            assert!(self.unpin(group), "scoped source root replaces install pin");
        }
        Ok((staged.target.program, keys))
    }

    /// Discard an unpublished native batch after scope admission refuses its
    /// tokens. No session metadata or native choices were committed, so once
    /// these exact machine handles/pins release, collection retires the batch.
    fn abort_certified_turn(
        &mut self,
        staged: CertifiedTurnInstall,
    ) -> Result<(), PreparedRuntimeError> {
        for token in &staged.leases {
            assert!(
                self.release(token.handle()),
                "rejected source token remains rooted"
            );
        }
        for installed in staged.programs() {
            assert!(
                self.unpin(installed.program),
                "unpublished program retains its install pin"
            );
        }
        self.quiesce_and_collect_now().map(|_| ())
    }

    /// Run `program`'s settled scaffold under `realm` and read its one
    /// constructor layer. The scaffold value itself is released here; the
    /// layer's fields come back as retained handles.
    pub fn run_settled(
        &mut self,
        program: ProgramId,
        realm: RealmId,
    ) -> Result<PreparedSettlement, PreparedRuntimeError> {
        self.run_settled_with_inputs(program, realm, &[])
    }

    /// Invoke a compiled inspection entry against an already mounted value.
    pub(crate) fn run_settled_with_inputs(
        &mut self,
        program: ProgramId,
        realm: RealmId,
        inputs: &[PreparedInput],
    ) -> Result<PreparedSettlement, PreparedRuntimeError> {
        let facts = self
            .programs
            .get(&program)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                program,
            )))?;
        let entry = facts.entry.ok_or(PreparedRuntimeError::UnsettledEntry {
            program,
            detail: "the installed definitions have no executable entry",
        })?;
        // The decoder needs the settled constructors; refuse before running
        // an entry whose layer could never be read.
        if facts.settled.is_none() {
            return Err(PreparedRuntimeError::UnsettledEntry {
                program,
                detail: "the program declares no Tidepool.Internal.Resume.Settled constructors",
            });
        }
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let batch = self
            .machine
            .run_entry_retained(program, entry, inputs, SETTLE_CALL, realm)
            .map_err(PreparedRuntimeError::Run)?;
        self.settle_batch(program, realm, batch)
    }

    /// Read the settled layer an entry of `program` returned: the batch's one
    /// managed value is the `Settled` constructor (any other managed value is
    /// released), decoded through the shared decoder.
    fn settle_batch(
        &mut self,
        program: ProgramId,
        realm: RealmId,
        batch: PreparedResultBatch,
    ) -> Result<PreparedSettlement, PreparedRuntimeError> {
        let outer =
            self.take_first_managed(batch.values)
                .ok_or(PreparedRuntimeError::UnsettledEntry {
                    program,
                    detail: "the entry returned no managed settled value",
                })?;
        self.decode_settled(program, outer, realm)
    }

    /// The one settled-layer decoder: read `outer` (a `Settled` value some
    /// entry of `program` returned) as `Done`/`Suspended`, releasing `outer`
    /// and retaining its fields under the given resource scope. Initial runs
    /// ([`Self::run_settled`]) and resumed runs ([`Self::resume_parked`]) both
    /// pass through here.
    fn decode_settled(
        &mut self,
        program: ProgramId,
        outer: PreparedHandle,
        realm: RealmId,
    ) -> Result<PreparedSettlement, PreparedRuntimeError> {
        let settled = self
            .programs
            .get(&program)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                program,
            )))?
            .settled
            .ok_or(PreparedRuntimeError::UnsettledEntry {
                program,
                detail: "the program declares no Tidepool.Internal.Resume.Settled constructors",
            })?;
        let layer = self.machine.inspect_outer(outer, realm);
        self.machine.release(outer);
        let CodegenPreparedOuter::Constructor { identity, fields } =
            layer.map_err(PreparedRuntimeError::Run)?;
        let managed: Vec<PreparedHandle> = fields
            .into_iter()
            .filter_map(|field| match field {
                PreparedResult::Managed(handle) => Some(handle),
                PreparedResult::Void | PreparedResult::Scalar(_) => None,
            })
            .collect();
        let mut shape = |detail| {
            self.release_all(managed.iter().copied());
            Err(PreparedRuntimeError::UnsettledEntry { program, detail })
        };
        if identity == settled.done {
            match managed.as_slice() {
                [value] => Ok(PreparedSettlement::Done { value: *value }),
                _ => shape("Done carried other than one managed field"),
            }
        } else if identity == settled.suspended {
            match managed.as_slice() {
                [request, continuation] => Ok(PreparedSettlement::Suspended {
                    request: *request,
                    continuation: *continuation,
                }),
                _ => shape("Suspended carried other than two managed fields"),
            }
        } else {
            shape("the settled layer is neither Done nor Suspended")
        }
    }

    /// The admitted resume entry of `program`, read without holding a borrow
    /// past this call so callers remain free to release handles afterward.
    fn resume_entry_of(&self, program: ProgramId) -> Result<ValueId, PreparedRuntimeError> {
        self.programs
            .get(&program)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                program,
            )))?
            .resume
            .ok_or(PreparedRuntimeError::NoResumeEntry {
                program,
                entry: PREPARED_RESUME_TARGET,
            })
    }

    /// The admitted generic apply-entry entry (`__applyEntry`) of `program`.
    fn apply_entry_of(&self, program: ProgramId) -> Result<ValueId, PreparedRuntimeError> {
        self.programs
            .get(&program)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                program,
            )))?
            .apply_entry
            .ok_or(PreparedRuntimeError::NoApplyEntryEntry {
                program,
                entry: PREPARED_APPLY_ENTRY_TARGET,
            })
    }

    /// The admitted generic apply-value entry (`__applyValue`) of `program`.
    fn apply_value_of(&self, program: ProgramId) -> Result<ValueId, PreparedRuntimeError> {
        self.programs
            .get(&program)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                program,
            )))?
            .apply_value
            .ok_or(PreparedRuntimeError::NoApplyValueEntry {
                program,
                entry: PREPARED_APPLY_VALUE_TARGET,
            })
    }

    /// The live installed program whose descriptor owns this handle.
    pub(crate) fn owner_of_handle(&self, handle: PreparedHandle) -> Option<ProgramId> {
        let owner = self.machine.owner_of_handle(handle)?;
        self.programs.contains_key(&owner).then_some(owner)
    }

    /// Use the live defining program's helpers or the engine's closed support.
    /// An unrelated turn never supplies the lifetime of a rooted application.
    pub(crate) fn hosting_program(&self, handle: PreparedHandle) -> Option<ProgramId> {
        fn admits_apply_roots(facts: &ProgramFacts) -> bool {
            facts.apply_entry.is_some() && facts.apply_value.is_some()
        }
        let owner = self.owner_of_handle(handle)?;
        if self.programs.get(&owner).is_some_and(admits_apply_roots) {
            return Some(owner);
        }
        self.apply_host
            .filter(|host| self.programs.get(host).is_some_and(admits_apply_roots))
    }

    /// Apply a rooted `Int -> Eff effects a` closure `f` to `argument` through the
    /// hosting program's `__applyEntry` root and finish the settled layer as
    /// far as reading its `Done`/`Suspended` shape — the caller
    /// ([`crate::session::resident::ResidentSession::run_rooted_entry_borrowed`])
    /// finishes a `Done` value or parks a `Suspended` one exactly as an
    /// ordinary prepared turn does. `f` is BORROWED: never released here,
    /// whatever the outcome. `argument` crosses as a bare unboxed scalar,
    /// matching `__applyEntry`'s `Int#` parameter.
    pub(crate) fn run_rooted_entry(
        &mut self,
        f: PreparedHandle,
        argument: i64,
        realm: RealmId,
    ) -> Result<(ProgramId, PreparedSettlement), PreparedRuntimeError> {
        let program = self
            .hosting_program(f)
            .ok_or(PreparedRuntimeError::NoHostingProgram)?;
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let entry = self.apply_entry_of(program)?;
        let batch = self
            .machine
            .run_entry_retained(
                program,
                entry,
                &[
                    PreparedInput::Managed(f),
                    PreparedInput::Scalar(argument as u64),
                ],
                SETTLE_CALL,
                realm,
            )
            .map_err(PreparedRuntimeError::Run)?;
        let settlement = self.settle_batch(program, realm, batch)?;
        Ok((program, settlement))
    }

    /// Apply one rooted Haskell function `f` to one rooted Haskell value `x`
    /// through the hosting program's `__applyValue` root. Both handles are
    /// BORROWED: neither is released here, whatever the outcome. See
    /// [`Self::run_rooted_entry`] for the shared hosting-program and
    /// finishing contract
    /// ([`crate::session::resident::ResidentSession::run_rooted_application`]
    /// is the caller).
    pub(crate) fn run_rooted_application(
        &mut self,
        f: PreparedHandle,
        x: PreparedHandle,
        realm: RealmId,
    ) -> Result<(ProgramId, PreparedSettlement), PreparedRuntimeError> {
        let program = self
            .hosting_program(f)
            .ok_or(PreparedRuntimeError::NoHostingProgram)?;
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let entry = self.apply_value_of(program)?;
        let batch = self
            .machine
            .run_entry_retained(
                program,
                entry,
                &[PreparedInput::Managed(f), PreparedInput::Managed(x)],
                SETTLE_CALL,
                realm,
            )
            .map_err(PreparedRuntimeError::Run)?;
        let settlement = self.settle_batch(program, realm, batch)?;
        Ok((program, settlement))
    }

    #[cfg(test)]
    fn classify_reply(
        &self,
        request: &HaskellValue,
        table: &DataConTable,
    ) -> Result<PreparedReplyEvidence, PreparedRuntimeError> {
        self.classify_request(request, table)
            .map(|(_, reply)| reply)
    }

    fn classify_request(
        &self,
        request: &HaskellValue,
        table: &DataConTable,
    ) -> Result<(Arc<PreparedRequestDeclaration>, PreparedReplyEvidence), PreparedRuntimeError>
    {
        let HaskellValue::Con(constructor, fields) = request else {
            return Err(PreparedRuntimeError::UntypedRequest {
                constructor: "a non-constructor value".into(),
            });
        };
        let witness = self.constructor_replies.get(constructor).ok_or(
            PreparedRuntimeError::MissingReplyEvidence {
                constructor: *constructor,
            },
        )?;
        let facts = self
            .programs
            .get(&witness.owner)
            .ok_or(PreparedRuntimeError::Run(ExecutionError::UnknownProgram(
                witness.owner,
            )))?;
        let declarations = Arc::clone(&facts.definitions);
        let declaration = declarations
            .constructors
            .iter()
            .position(|(_, id)| id == constructor)
            .ok_or(PreparedRuntimeError::MissingReplyEvidence {
                constructor: *constructor,
            })?;
        let reply: Result<PreparedReplyEvidence, PreparedRuntimeError> =
            match facts.constructor_replies[witness.row].1 {
                ConstructorReply::Static(node) => Ok(PreparedReplyEvidence::Static {
                    owner: witness.owner,
                    constructor: *constructor,
                    node,
                }),
                ConstructorReply::StaticWithSite {
                    reply: node,
                    field,
                    payload_field,
                    capture_input,
                } => {
                    let site = fields
                        .get(field as usize)
                        .and_then(|field| site_field(field, table))
                        .ok_or(PreparedRuntimeError::MalformedRequestSite {
                            constructor: *constructor,
                        })?;
                    let selected = self
                        .sites
                        .get(&site)
                        .ok_or(PreparedRuntimeError::UnknownSite { site })?;
                    let row = &self.programs[&selected.owner].sites[selected.row];
                    if capture_input.is_some_and(|input| row.inputs.len() != input as usize + 1) {
                        return Err(PreparedRuntimeError::MalformedRequestSite {
                            constructor: *constructor,
                        });
                    }
                    Ok(PreparedReplyEvidence::StaticWithSite {
                        owner: witness.owner,
                        constructor: *constructor,
                        node,
                        site_owner: selected.owner,
                        site_row: selected.row,
                        payload_field,
                        capture_input,
                    })
                }
                ConstructorReply::AtSite => {
                    let site = fields
                        .first()
                        .and_then(|field| site_field(field, table))
                        .ok_or(PreparedRuntimeError::MalformedRequestSite {
                            constructor: *constructor,
                        })?;
                    let witness = self
                        .sites
                        .get(&site)
                        .ok_or(PreparedRuntimeError::UnknownSite { site })?;
                    Ok(PreparedReplyEvidence::AtSite {
                        owner: witness.owner,
                        row: witness.row,
                    })
                }
            };
        let reply = reply?;
        Ok((
            Arc::new(PreparedRequestDeclaration {
                declarations,
                constructor: *constructor,
                declaration,
                fields: fields.len(),
            }),
            reply,
        ))
    }

    fn structural_reply(
        &self,
        reply: PreparedReplyEvidence,
    ) -> Result<(ProgramId, TypeNodeId, ReplyTarget), PreparedRuntimeError> {
        let owner = reply.owner();
        let facts = self.programs.get(&owner).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownProgram(owner),
        ))?;
        match reply {
            PreparedReplyEvidence::Static {
                constructor, node, ..
            }
            | PreparedReplyEvidence::StaticWithSite {
                constructor, node, ..
            } => Ok((owner, node, ReplyTarget::Static(constructor))),
            PreparedReplyEvidence::AtSite { row, .. } => {
                let row = facts
                    .sites
                    .get(row)
                    .ok_or(PreparedRuntimeError::MissingReplySiteRow { owner, row })?;
                if row.delivery != SiteDelivery::HostAnswer {
                    return Err(PreparedRuntimeError::AnswerDelivery {
                        site: row.site,
                        delivery: row.delivery,
                    });
                }
                Ok((owner, row.wire, ReplyTarget::AtSite(row.site)))
            }
        }
    }

    /// Dynamic request site, if this frame carries compiler-attested AtSite evidence.
    pub fn parked_site(&self, id: ContinuationId) -> Option<u64> {
        let (_, evidence) = self.machine.parked(id)?;
        let (owner, row) = match evidence.reply {
            PreparedReplyEvidence::AtSite { owner, row } => (owner, row),
            PreparedReplyEvidence::StaticWithSite {
                site_owner,
                site_row,
                ..
            } => (site_owner, site_row),
            PreparedReplyEvidence::Static { .. } => return None,
        };
        Some(self.programs.get(&owner)?.sites.get(row)?.site)
    }

    /// Result capture requires the actual parked constructor's compiler proof
    /// that its retained payload has the final input's type.
    pub fn parked_capture_site(&self, id: ContinuationId) -> Option<(u64, usize)> {
        let (_, evidence) = self.machine.parked(id)?;
        let PreparedReplyEvidence::StaticWithSite {
            site_owner,
            site_row,
            capture_input: Some(input),
            ..
        } = evidence.reply
        else {
            return None;
        };
        let row = self.programs.get(&site_owner)?.sites.get(site_row)?;
        (row.inputs.len() == input as usize + 1).then_some((row.site, input as usize))
    }

    /// Observe and classify a suspension by its exact request constructor.
    /// Only AtSite evidence admits the first erased RequestSite field. Every
    /// refusal releases both handles before parking; a successful frame roots
    /// the reply evidence owner independently of the runner and continuation.
    pub fn park_suspension(
        &mut self,
        program: ProgramId,
        realm: RealmId,
        park: ParkPolicy,
        request: PreparedHandle,
        continuation: PreparedHandle,
        table: &DataConTable,
    ) -> Result<PreparedParked, PreparedRuntimeError> {
        let resume_entry = match self.resume_entry_of(program) {
            Ok(resume_entry) => resume_entry,
            Err(error) => {
                self.release_all([request, continuation]);
                return Err(error);
            }
        };
        if park.effect_policy == EffectRunPolicy::HandleOrError {
            self.release_all([request, continuation]);
            return Err(PreparedRuntimeError::UnhandledRequest);
        }
        // The `Union` layer: an unpacked tag word and the lazy payload.
        let outer = self.machine.inspect_outer(request, realm);
        self.machine.release(request);
        let CodegenPreparedOuter::Constructor { fields, .. } = match outer {
            Ok(outer) => outer,
            Err(error) => {
                self.machine.release(continuation);
                return Err(PreparedRuntimeError::Run(error));
            }
        };
        let payload = match self.take_first_managed(fields) {
            Some(payload) => payload,
            None => {
                self.machine.release(continuation);
                return Err(PreparedRuntimeError::UnsettledEntry {
                    program,
                    detail: "the suspended Union carried no managed payload",
                });
            }
        };
        // The request is observed (forced) through the existing observe
        // path, producing the value reported for a suspension. This runs
        // AFTER any prior effect in the same turn already committed (the
        // continuation being parked here is its own committed answer's
        // continuation), so an exhausted budget here must not fail the turn
        // outright the way it would for a fresh, uncommitted observation --
        // that would report a hard failure for effects that already ran.
        //
        // Unlike model-facing display, this observation feeds a TYPED
        // decode: `handlers.dispatch` below reconstructs a concrete Rust
        // request type (e.g. `JevAskWith`) from the value, field by field.
        // `BudgetPolicy::Bounded` is the wrong tool here -- a cut can land on
        // ANY field, swapping in `OVERSIZE_SENTINEL` in place of whatever
        // that field's own type was (an `Int`, a `Map` entry, not only a
        // `Text`), which decode then rejects with a confusing type mismatch
        // instead of a clean, budget-attributed failure. `100_000` is a
        // DISPLAY-sized ceiling; the request already exists in full on the
        // heap, so the real constraint on rematerializing it here is memory,
        // not that ceiling. Retry under `Complete` with no such ceiling
        // instead of degrading the shape.
        let observed = match self.machine.observe_handle(
            program,
            payload,
            RunOptions::default().observation_budget,
        ) {
            Ok(request) => Ok(request),
            Err(error) if error.is_observation_budget_exhausted() => {
                self.machine.observe_handle(program, payload, usize::MAX)
            }
            Err(error) => Err(error),
        };
        let request = match observed {
            Ok(request) => request,
            Err(error) => {
                self.machine.release(payload);
                self.machine.release(continuation);
                return Err(PreparedRuntimeError::Run(error));
            }
        };
        let classified = self.classify_request(&request, table);
        let (context, reply) = match classified {
            Ok(classified) => classified,
            Err(error) => {
                self.machine.release(payload);
                self.machine.release(continuation);
                return Err(error);
            }
        };
        tracing::debug!(
            target: "tidepool_runtime::reply_evidence",
            runner = ?program,
            ?reply,
            owner_native = ?self.programs[&reply.owner()].code_owner,
            owner_json = ?self.programs[&reply.owner()].json_layout(),
            "parked reply owner selected"
        );
        // A live-payload policy names one field of THIS request Con (the
        // convention's field 1) as the value crossing the runtime boundary
        // by reference. Classify first so a rejected request cannot strand a
        // newly tenured handle without a frame to own it; then mirror the field
        // before releasing `payload`. `PreparedMachine::park` consumes the
        // handle on both success and refusal.
        let live_payload = match (park.live_payload, reply) {
            (
                LivePayloadPolicy::ValueField(_),
                PreparedReplyEvidence::StaticWithSite { payload_field, .. },
            ) => LivePayloadPolicy::ValueField(payload_field as usize),
            (
                LivePayloadPolicy::ClosureField(_),
                PreparedReplyEvidence::StaticWithSite { payload_field, .. },
            ) => LivePayloadPolicy::ClosureField(payload_field as usize),
            (policy, _) => policy,
        };
        let live_payload_root =
            match self.tenure_live_payload(payload, realm, live_payload, &request) {
                Ok(root) => root,
                Err(error) => {
                    self.machine.release(payload);
                    self.machine.release(continuation);
                    return Err(PreparedRuntimeError::Run(error));
                }
            };
        self.machine.release(payload);
        let reply = match reply {
            PreparedReplyEvidence::StaticWithSite {
                owner,
                constructor,
                node,
                site_owner,
                site_row,
                payload_field,
                capture_input: _,
            } if live_payload != LivePayloadPolicy::ValueField(payload_field as usize) => {
                PreparedReplyEvidence::StaticWithSite {
                    owner,
                    constructor,
                    node,
                    site_owner,
                    site_row,
                    payload_field,
                    capture_input: None,
                }
            }
            reply => reply,
        };
        let evidence = PreparedFrameEvidence {
            reply,
            runner: program,
            resume_entry,
            continuation_rep: continuation.rep(),
        };
        let id = self
            .machine
            .park(
                continuation,
                realm,
                live_payload_root,
                ParkRequest {
                    principal: park.principal,
                    effect_policy: park.effect_policy,
                    live_payload: park.live_payload,
                    evidence,
                },
            )
            .map_err(PreparedRuntimeError::Run)?;
        Ok(PreparedParked {
            id,
            request,
            context,
        })
    }

    /// Retain one field of `payload` (the request Con `park_suspension` just
    /// observed) as a persistent root, per `policy` -- the prepared route's
    /// analogue of `PreparedEngine`'s `tenure_live_payload`, built from the
    /// primitives this layer actually has above the JIT boundary:
    /// `payload`'s OWN fields are read through `PreparedMachine::inspect_outer`
    /// (which mints a fresh handle per managed field), the policy's chosen
    /// field's handle stays ledger-owned until atomic parking, and every other
    /// minted field handle is released immediately (`inspect_outer` is non-consuming and
    /// re-mints on every call, so nothing here is `payload`'s own retained
    /// registration).
    ///
    /// `LivePayloadPolicy::ValueField(field)` retains `field` whenever the
    /// bridged `request` has that many fields, whatever its shape;
    /// `ClosureField(field)` retains it only when the bridge found the
    /// closure sentinel there -- both read `request`, exactly as
    /// `PreparedEngine`'s own `request_has_field`/
    /// `request_field_carries_closure_sentinel` do. `None` when the
    /// policy names no field, the constructor doesn't have it, or (rare: a
    /// nullary/scalar-only request) the field is not itself managed.
    fn tenure_live_payload(
        &mut self,
        payload: PreparedHandle,
        realm: RealmId,
        policy: LivePayloadPolicy,
        request: &HaskellValue,
    ) -> Result<Option<PreparedHandle>, ExecutionError> {
        let field = match policy {
            LivePayloadPolicy::None => None,
            LivePayloadPolicy::ClosureField(field) => {
                matches!(request, HaskellValue::Con(_, fields)
                    if fields.get(field).is_some_and(tidepool_codegen::observation::contains_closure_sentinel))
                .then_some(field)
            }
            LivePayloadPolicy::ValueField(field) => {
                matches!(request, HaskellValue::Con(_, fields) if field < fields.len()).then_some(field)
            }
        };
        let Some(field) = field else {
            return Ok(None);
        };
        let CodegenPreparedOuter::Constructor { fields, .. } =
            self.machine.inspect_outer(payload, realm)?;
        let mut root = None;
        for (index, value) in fields.into_iter().enumerate() {
            match value {
                PreparedResult::Managed(handle) if index == field => {
                    root = Some(handle);
                }
                PreparedResult::Managed(handle) => {
                    self.machine.release(handle);
                }
                PreparedResult::Void | PreparedResult::Scalar(_) => {}
            }
        }
        Ok(root)
    }

    /// Peek at a parked frame's evidence and resource-scope id without consuming it.
    #[must_use]
    pub fn parked(&self, id: ContinuationId) -> Option<(RealmId, PreparedFrameEvidence)> {
        self.machine
            .parked(id)
            .map(|(realm, evidence)| (realm, *evidence))
    }

    /// The runtime resource scope owning the frame parked under `id`.
    #[must_use]
    pub fn parked_realm(&self, id: ContinuationId) -> Option<RealmId> {
        self.machine.parked_realm(id)
    }

    /// The ids currently parked on this engine's machine, ascending.
    #[must_use]
    pub fn parked_ids(&self) -> Vec<ContinuationId> {
        self.machine.parked_ids()
    }

    /// Mint a [`ValueHandle`] over the declared live payload of the frame
    /// parked under `id` (`PreparedMachine::take_live_payload_handle`). The
    /// frame stays parked; `None` when `id` is not parked or its frame holds
    /// no untaken live payload.
    pub fn live_payload_handle(
        &mut self,
        id: ContinuationId,
    ) -> Result<Option<ValueHandle>, PreparedRuntimeError> {
        self.machine
            .take_live_payload_handle(id)
            .map_err(PreparedRuntimeError::Run)
    }

    /// [`Self::live_payload_handle`] with the handle owned by the given resource scope rather
    /// than the frame's own resource scope (see `PreparedMachine::take_live_payload_handle_owned_by`).
    pub fn live_payload_handle_owned_by(
        &mut self,
        id: ContinuationId,
        realm: RealmId,
    ) -> Result<Option<ValueHandle>, PreparedRuntimeError> {
        self.machine
            .take_live_payload_handle_owned_by(id, Some(realm))
            .map_err(PreparedRuntimeError::Run)
    }

    /// Re-enter the frame parked under `id` with `answer`, a handle the
    /// caller has already validated against the frame's site evidence and
    /// retained under the frame's resource scope: take the frame, enter the runner's
    /// resume entry with the continuation and the answer, and read the
    /// settled layer through the shared settlement reader. `answer` is consumed on
    /// every path. Every failure before the take (unknown id, an answer from
    /// another resource scope, cancellation) leaves the frame parked and rooted; a
    /// failure after the take is a run failure.
    pub fn resume_parked(
        &mut self,
        id: ContinuationId,
        answer: PreparedHandle,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        if let Err(error) = self.validate_owned_resume(id, answer) {
            self.machine.release(answer);
            return Err(error);
        }
        let resumed = self
            .machine
            .run_parked_entry_retained(id, answer, SETTLE_CALL);
        self.machine.release(answer);
        let (realm, evidence, batch) = resumed.map_err(PreparedRuntimeError::Run)?;
        let settlement = self.settle_batch(evidence.runner, realm, batch)?;
        Ok(PreparedResumed {
            settlement,
            realm,
            runner: evidence.runner,
        })
    }

    /// Deliver the current heap pointer of a borrowed answer to the parked
    /// entry. Its owner retains the root. A [`ValueHandle`] may move between
    /// parked continuations across resource scopes.
    fn resume_parked_borrowed(
        &mut self,
        id: ContinuationId,
        answer: PreparedHandle,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let (realm, _) = self.machine.parked(id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownContinuation(id),
        ))?;
        if answer.rep() != RuntimeRep::LiftedRef {
            return Err(PreparedRuntimeError::AnswerRepresentation {
                actual: answer.rep(),
            });
        }
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let (realm, evidence, batch) = self
            .machine
            .run_parked_entry_retained(id, answer, SETTLE_CALL)
            .map_err(PreparedRuntimeError::Run)?;
        let settlement = self.settle_batch(evidence.runner, realm, batch)?;
        Ok(PreparedResumed {
            settlement,
            realm,
            runner: evidence.runner,
        })
    }

    /// Re-enter the frame parked under `id` by delivering an
    /// already-retained value verbatim — no materialization, closures
    /// included, the same shape borrowed-handle delivery accepts. `raw`
    /// must be live in this engine's ledger and carry a lifted representation.
    /// This trusted delivery operation does not prove Haskell type equality.
    /// The handle's root is borrowed and stays retained after this call.
    pub fn resume_with_handle(
        &mut self,
        id: ContinuationId,
        raw: ValueHandle,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let handle = self
            .machine
            .prepared_handle_of(raw)
            .ok_or(PreparedRuntimeError::UnknownHandle)?;
        self.resume_parked_borrowed(id, handle)
    }

    /// Re-enter the frame parked under `id` with a constructor whose final
    /// field borrows `raw` verbatim. Prefix fields stream through the same
    /// typed structural visitor as ordinary host answers; the borrowed field
    /// must already have the declared source type. The builder checks its
    /// physical representation. After the resume entry reads the constructor,
    /// the engine releases the constructor and the caller retains `raw`'s root.
    pub fn resume_with_framed_handle(
        &mut self,
        id: ContinuationId,
        raw: ValueHandle,
        constructor: DataConId,
        prefix: Vec<HaskellValue>,
        table: &DataConTable,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let prefix = prefix
            .into_iter()
            .map(|field| Box::new(field) as Box<dyn tidepool_bridge::ToHaskell + Send>)
            .collect::<Vec<_>>();
        self.resume_with_framed_handle_sources(id, raw, constructor, &prefix, table)
    }

    /// [`Self::resume_with_framed_handle`] with each prefix field supplied as
    /// an owned structural source. The borrowed final field remains outside
    /// normal structural construction, under the framed-delivery contract.
    pub fn resume_with_framed_handle_sources(
        &mut self,
        id: ContinuationId,
        raw: ValueHandle,
        constructor: DataConId,
        prefix: &[Box<dyn tidepool_bridge::ToHaskell + Send>],
        table: &DataConTable,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let handle = self
            .machine
            .prepared_handle_of(raw)
            .ok_or(PreparedRuntimeError::UnknownHandle)?;
        let (realm, evidence) = self.machine.parked(id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownContinuation(id),
        ))?;
        let evidence = *evidence;
        let (owner_id, wire, site) = self.structural_reply(evidence.reply)?;
        let (programs, machine) = (&self.programs, &mut self.machine);
        let owner = programs.get(&owner_id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownProgram(owner_id),
        ))?;
        tracing::debug!(
            target: "tidepool_runtime::reply_evidence",
            ?owner_id,
            owner_native = ?owner.code_owner,
            ?site,
            ?wire,
            owner_json = ?owner.json_layout(),
            "framed structural answer owner selected"
        );
        let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
        let root = owner
            .types
            .open_root(wire, &mut budget)
            .map_err(|source| PreparedRuntimeError::AnswerTypeEvidence { site, source })?;
        let fields = owner
            .selected_fields(&root, constructor, &mut budget)
            .map_err(|source| PreparedRuntimeError::AnswerTypeEvidence { site, source })?
            .ok_or(PreparedRuntimeError::AnswerConstructor {
                site,
                host_id: constructor,
            })?;
        if fields.len() != prefix.len() + 1 {
            return Err(PreparedRuntimeError::AnswerShape {
                site,
                detail: "the framed constructor's declared field count does not match the supplied prefix plus the borrowed handle field",
            });
        }
        if machine.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let built = machine.managed_builder(|mut builder| {
            let root = build_framed_structural_node(
                prefix,
                handle,
                constructor,
                fields,
                table,
                site,
                root,
                budget,
                owner,
                &mut builder,
            )?;
            builder
                .finish(realm, root)
                .map_err(PreparedRuntimeError::Run)
        })?;
        self.resume_parked(id, built)
    }

    /// Borrow a live result under compiler-checked single-field wrappers.
    /// Construction is transactional; a refused wrapper keeps both the root
    /// and parked continuation live.
    pub fn resume_with_nested_handle(
        &mut self,
        id: ContinuationId,
        raw: ValueHandle,
        constructors: &[DataConId],
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let handle = self
            .machine
            .prepared_handle_of(raw)
            .ok_or(PreparedRuntimeError::UnknownHandle)?;
        let (realm, evidence) = self.machine.parked(id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownContinuation(id),
        ))?;
        let (owner_id, wire, site) = self.structural_reply(evidence.reply)?;
        if constructors.is_empty() || constructors.len() > MAX_ANSWER_DEPTH {
            return Err(PreparedRuntimeError::AnswerShape {
                site,
                detail: "nested borrowed framing requires a bounded nonempty constructor path",
            });
        }
        let owner = &self.programs[&owner_id];
        let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
        let mut cursor = owner
            .types
            .open_root(wire, &mut budget)
            .map_err(|source| PreparedRuntimeError::AnswerTypeEvidence { site, source })?;
        for &constructor in constructors.iter().rev() {
            let fields = owner
                .selected_fields(&cursor, constructor, &mut budget)
                .map_err(|source| PreparedRuntimeError::AnswerTypeEvidence { site, source })?
                .ok_or(PreparedRuntimeError::AnswerConstructor {
                    site,
                    host_id: constructor,
                })?;
            let [field] = fields.as_slice() else {
                return Err(PreparedRuntimeError::AnswerShape {
                    site,
                    detail: "nested borrowed framing requires one field per constructor",
                });
            };
            cursor = field.clone();
        }
        if self.machine.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let built = self.machine.managed_builder(|mut builder| {
            let mut field = ManagedField::Handle(handle);
            for &constructor in constructors {
                let node = builder
                    .constructor(constructor, [field])
                    .map_err(PreparedRuntimeError::Run)?;
                field = ManagedField::Node(node);
            }
            builder
                .finish(
                    realm,
                    match field {
                        ManagedField::Node(root) => root,
                        _ => {
                            return Err(PreparedRuntimeError::AnswerShape {
                                site,
                                detail: "the nested constructor path produced no root",
                            })
                        }
                    },
                )
                .map_err(PreparedRuntimeError::Run)
        })?;
        self.resume_parked(id, built)
    }

    /// Validate the owned answer before current-thread admission and frame transfer.
    /// The frame exists,
    /// `answer` is live under its resource scope, the scope is not cancelled.
    fn validate_owned_resume(
        &mut self,
        id: ContinuationId,
        answer: PreparedHandle,
    ) -> Result<(), PreparedRuntimeError> {
        let (realm, _) = self.machine.parked(id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownContinuation(id),
        ))?;
        if answer.rep() != RuntimeRep::LiftedRef {
            return Err(PreparedRuntimeError::AnswerRepresentation {
                actual: answer.rep(),
            });
        }
        if self.machine.handle_realm(answer) != Some(realm) {
            return Err(PreparedRuntimeError::CrossRealmArgument { realm });
        }
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        Ok(())
    }

    /// Validate and construct an owned response directly from structural
    /// visitor events. Completed children enter the shared incremental
    /// builder immediately, so no intermediate `HaskellValue` tree exists.
    pub fn resume_with_structural_answer(
        &mut self,
        id: ContinuationId,
        response: &dyn tidepool_bridge::ToHaskell,
        table: &DataConTable,
    ) -> Result<PreparedResumed, PreparedRuntimeError> {
        let (realm, evidence) = self.machine.parked(id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownContinuation(id),
        ))?;
        let evidence = *evidence;
        if self.cancellation_requested(realm) {
            return Err(PreparedRuntimeError::Cancelled);
        }
        let (owner_id, wire, site) = self.structural_reply(evidence.reply)?;
        let (programs, machine) = (&self.programs, &mut self.machine);
        let owner = programs.get(&owner_id).ok_or(PreparedRuntimeError::Run(
            ExecutionError::UnknownProgram(owner_id),
        ))?;
        let answer = machine.managed_builder(|mut builder| {
            tracing::debug!(
                target: "tidepool_runtime::reply_evidence",
                ?owner_id,
                owner_native = ?owner.code_owner,
                ?site,
                ?wire,
                owner_json = ?owner.json_layout(),
                "structural answer owner selected"
            );
            let root = build_structural_node(response, table, site, wire, owner, &mut builder)?;
            builder
                .finish(realm, root)
                .map_err(PreparedRuntimeError::Run)
        })?;
        self.resume_parked(id, answer)
    }

    /// Consume the frame parked under `id` without entering it: the
    /// continuation is released and nothing runs. An unknown id is a typed
    /// error with nothing changed.
    pub fn abort_parked(&mut self, id: ContinuationId) -> Result<(), PreparedRuntimeError> {
        let (continuation, _) = self
            .machine
            .take_parked(id)
            .map_err(PreparedRuntimeError::Run)?;
        self.machine.release(continuation);
        Ok(())
    }

    /// Materialize a retained value as a bridge `HaskellValue`, forcing its lazy
    /// fields through `program`'s force adapter. The handle stays retained.
    pub fn observe(
        &mut self,
        program: ProgramId,
        handle: PreparedHandle,
    ) -> Result<HaskellValue, PreparedRuntimeError> {
        self.machine
            .observe_handle(program, handle, RunOptions::default().observation_budget)
            .map_err(PreparedRuntimeError::Run)
    }

    /// [`Self::observe`] under the same budget, but a budget that runs out
    /// CUTS the walk instead of failing it: the result is a bounded SELECTION
    /// carrying `tidepool_codegen::observation::OVERSIZE_SENTINEL` wherever a
    /// subtree was left unread. Use it where a display-sized limit must not
    /// discard work that already ran; the handle stays retained, so the part
    /// the cut omitted is still reachable through the binding.
    pub fn observe_bounded(
        &mut self,
        program: ProgramId,
        handle: PreparedHandle,
    ) -> Result<HaskellValue, PreparedRuntimeError> {
        self.machine
            .observe_handle_bounded(program, handle, RunOptions::default().observation_budget)
            .map_err(PreparedRuntimeError::Run)
    }

    /// Materialize an internal protocol value without a display-sized cut.
    /// Its decoder requires the complete shape; execution cancellation and
    /// machine resource ownership remain unchanged.
    pub fn observe_protocol(
        &mut self,
        program: ProgramId,
        handle: PreparedHandle,
    ) -> Result<HaskellValue, PreparedRuntimeError> {
        self.machine
            .observe_handle(program, handle, usize::MAX)
            .map_err(PreparedRuntimeError::Run)
    }

    /// The managed fields of one constructor layer of a retained value,
    /// each retained as its own handle under the given resource scope, without forcing. The
    /// pattern-bind lane reads a settled tuple this way: the extractor
    /// projects `(x, y) <- ...` as one tuple entry, so the tuple's fields ARE
    /// the binders, in order. `handle` itself stays retained; the caller
    /// releases it.
    pub fn fields(
        &mut self,
        handle: PreparedHandle,
        realm: RealmId,
        binders: usize,
    ) -> Result<Vec<PreparedHandle>, PreparedRuntimeError> {
        let CodegenPreparedOuter::Constructor { fields, .. } = self
            .machine
            .inspect_outer(handle, realm)
            .map_err(PreparedRuntimeError::Run)?;
        let produced = fields.len();
        let managed: Vec<PreparedHandle> = fields
            .into_iter()
            .filter_map(|field| match field {
                PreparedResult::Managed(handle) => Some(handle),
                PreparedResult::Void | PreparedResult::Scalar(_) => None,
            })
            .collect();
        if managed.len() != binders || produced != binders {
            self.release_all(managed);
            return Err(PreparedRuntimeError::ProjectionShape {
                binders,
                fields: produced,
            });
        }
        Ok(managed)
    }

    /// Move a live handle into ROOT so resource-scope closure cannot release
    /// a value published in the session binding store.
    pub fn adopt(&mut self, handle: PreparedHandle) -> bool {
        self.machine.adopt_handle(handle)
    }

    /// Duplicate a live root into independent custody of the same heap object.
    pub fn retain_handle_value(
        &mut self,
        handle: PreparedHandle,
        owner: RealmId,
    ) -> Result<PreparedHandle, PreparedRuntimeError> {
        self.machine
            .retain_handle_value(handle, owner)
            .map_err(PreparedRuntimeError::Run)
    }

    /// Release one retained handle and deregister its root.
    pub fn release(&mut self, handle: PreparedHandle) -> bool {
        self.machine.release(handle)
    }

    /// [`tidepool_codegen::prepared_program::PreparedMachine::inspect_retained`]:
    /// a non-forcing structural read of one constructor layer of an
    /// arbitrary retained root by its bare cross-engine [`ValueHandle`] id
    /// (a `RootCustody`'s, typically) -- no Haskell compiles, no thunk
    /// forces. Managed fields come back as fresh handles owned by the
    /// handle's own resource scope; the caller releases every one it does
    /// not keep.
    pub fn inspect_retained(
        &mut self,
        handle: ValueHandle,
    ) -> Result<CodegenPreparedOuter, PreparedRuntimeError> {
        self.machine
            .inspect_retained(handle)
            .map_err(PreparedRuntimeError::Run)
    }

    /// [`Self::release`] by the bare cross-engine [`ValueHandle`] id --
    /// `ResidentSession::settle_dropped_custody`'s deferred-cleanup path,
    /// which only ever recovers a dropped [`crate::session::RootCustody`]'s
    /// raw id (see `PreparedMachine::discard_handle`'s doc).
    pub fn discard_handle(&mut self, handle: ValueHandle) -> bool {
        self.machine.discard_handle(handle)
    }

    /// Move a live handle to another runtime resource scope
    /// (`PreparedMachine::rehome_handle`).
    pub fn rehome_handle(&mut self, handle: ValueHandle, owner: RealmId) -> bool {
        self.machine.rehome_handle(handle, owner)
    }

    /// Export the graph the bare cross-engine [`ValueHandle`] roots into a
    /// detached [`Parcel`] (`PreparedMachine::export_parcel`). Like
    /// [`Self::inspect_retained`], this is a non-consuming read: the handle
    /// stays exactly as live afterward, so the caller (`ResidentSession::export_custody`)
    /// releases it itself once the parcel is safely out.
    pub fn export_parcel(&mut self, handle: ValueHandle) -> Result<Parcel, PreparedRuntimeError> {
        let prepared = self
            .machine
            .prepared_handle_of(handle)
            .ok_or(PreparedRuntimeError::Run(
                ExecutionError::UnknownPreparedHandle,
            ))?;
        self.machine
            .export_parcel(prepared)
            .map_err(PreparedRuntimeError::Run)
    }

    /// Import a single value into the requested realm. The exact native
    /// installations own their import slots and the evidence they carry.
    pub fn import_parcel(
        &mut self,
        parcel: Parcel,
        realm: RealmId,
    ) -> Result<ValueHandle, PreparedRuntimeError> {
        // Import may add only heap storage. Drain earlier imports before
        // selecting existing instances and the evidence they own.
        self.quiesce_and_collect()?;
        // Native code and its typed delivery evidence cross as one owner.
        // All site conflicts are refused before the machine imports any roots.
        let facts = parcel
            .images()
            .iter()
            .map(|image| ProgramFacts::from_image(&image.image, None))
            .collect::<Vec<_>>();
        let admitted = self.plan_batch_evidence(facts)?;
        let imported = self
            .machine
            .import_parcel(parcel, realm)
            .map_err(PreparedRuntimeError::Run)?;
        assert_eq!(
            imported.programs.len(),
            admitted.len(),
            "exact parcel image report"
        );
        for ((program, image), admitted) in imported.programs.into_iter().zip(admitted) {
            assert!(
                Arc::ptr_eq(image.definition_facts(), &admitted.facts.definitions),
                "parcel metadata retains the same native image"
            );
            self.publish_admitted_program(program, admitted);
        }
        Ok(imported.value.raw())
    }

    /// The persistent root slot behind a retained handle, by its bare
    /// cross-engine [`ValueHandle`] id -- `ResidentSession::run_rooted_entry`'s
    /// slot lookup, which only ever holds a `RootCustody`'s raw id (see
    /// [`Self::discard_handle`]'s doc for the same shape).
    #[must_use]
    pub fn handle_slot(
        &self,
        handle: ValueHandle,
    ) -> Option<tidepool_codegen::old_space::RootRef<'_>> {
        self.machine.handle_slot(handle)
    }

    /// Look up a bare cross-engine [`ValueHandle`] (a [`crate::session::RootCustody`]'s
    /// raw id) as this engine's own [`PreparedHandle`], when it is live in
    /// this machine's ledger -- `settle_rooted_entry`/`settle_rooted_application`'s
    /// resolution of a rooted apply's borrowed argument handles.
    #[must_use]
    pub fn prepared_handle_of(&self, handle: ValueHandle) -> Option<PreparedHandle> {
        self.machine.prepared_handle_of(handle)
    }

    /// Release every handle in `handles`.
    pub fn release_all(&mut self, handles: impl IntoIterator<Item = PreparedHandle>) {
        for handle in handles {
            self.machine.release(handle);
        }
    }

    /// Take the first managed value out of a batch of call results, releasing
    /// every other managed value the batch carried. Non-managed results
    /// (`Void`, `Scalar`) are ignored.
    fn take_first_managed(
        &mut self,
        values: impl IntoIterator<Item = PreparedResult>,
    ) -> Option<PreparedHandle> {
        let mut first = None;
        for value in values {
            match (value, &first) {
                (PreparedResult::Managed(handle), None) => first = Some(handle),
                (PreparedResult::Managed(handle), Some(_)) => {
                    self.machine.release(handle);
                }
                (PreparedResult::Void | PreparedResult::Scalar(_), _) => {}
            }
        }
        first
    }

    /// Close a runtime resource scope: `(frames, handles_released)`.
    pub fn close_realm(&mut self, realm: RealmId) -> (usize, usize) {
        self.machine.close_realm(realm)
    }

    pub(crate) fn cancellation_requested(&mut self, realm: RealmId) -> bool {
        self.machine.cancellation_requested(realm)
    }

    pub(crate) fn set_invocation_cancel(&mut self, cancel: Option<Arc<AtomicBool>>) {
        self.machine.set_invocation_cancel(cancel);
    }

    pub(crate) fn set_invocation_cpu_budget(
        &mut self,
        budget: Option<Arc<tidepool_codegen::execution_cpu::ExecutionCpuBudget>>,
    ) {
        self.machine.set_invocation_cpu_budget(budget);
    }

    pub fn cancel_handle(&mut self, realm: RealmId) -> CancelHandle {
        self.machine.realm_cancel_handle(realm)
    }

    #[must_use]
    pub fn disposition(&self) -> MachineDisposition {
        self.machine.disposition()
    }

    #[must_use]
    pub fn failure(&self) -> Option<MachineFailure> {
        self.machine.failure()
    }

    #[must_use]
    pub fn handle_count(&self) -> usize {
        self.machine.handle_count()
    }

    #[must_use]
    pub fn persistent_roots_count(&self) -> usize {
        self.machine.total_persistent_roots()
    }

    /// The stowed roots of parked frames (accounting class 1, root half).
    #[must_use]
    pub fn stowed_roots_count(&self) -> usize {
        self.machine.stowed_roots_count()
    }

    /// The parked continuations (accounting class 1, frame half).
    #[must_use]
    pub fn parked_count(&self) -> usize {
        self.machine.parked_count()
    }

    /// The machine's residency counters at this point (only meaningful
    /// right after [`Self::quiesce_and_collect`] has run; otherwise an
    /// ordinary live snapshot).
    #[must_use]
    pub fn residency(&self) -> tidepool_codegen::prepared_program::ResidencyCounts {
        self.machine.residency()
    }

    /// Lifetime Cranelift work this session's installs have paid for:
    /// `(functions, code_bytes)`. Diff it across one turn to see how much
    /// code generation that turn caused.
    #[must_use]
    pub fn codegen_totals(&self) -> (u64, u64) {
        (
            self.machine.compiled_functions(),
            self.machine.compiled_code_bytes(),
        )
    }

    /// Release a pin taken at install time ([`Self::install`],
    /// [`Self::bootstrap`]). `false` if it was not held (already unpinned,
    /// or an unknown program). Engine-owned apply support is not a turn pin.
    pub fn unpin(&mut self, program: ProgramId) -> bool {
        self.apply_host != Some(program) && self.machine.unpin(program)
    }

    /// A busy machine retains pressure until the next quiescent point.
    /// A failed collection can leave the old and new arenas partially
    /// retired. Surface the machine's latched failure before sampling it.
    pub fn quiesce_and_collect(&mut self) -> Result<MajorCollectionOutcome, PreparedRuntimeError> {
        if self.disposition() != MachineDisposition::Reusable {
            return self.quiesce_and_collect_now();
        }
        let before = self.last_major;
        let current = self.machine.collection_pressure();
        let check = before.check(current);
        let result = match check.trigger {
            Some(_) => self.quiesce_and_collect_now(),
            None => Ok(MajorCollectionOutcome::NotDue),
        };
        // Admission, parcel import and turn completion all come through here.
        // A refused collection may leave the machine unreadable.
        tracing::debug!(target: "exomonad_harness::timing",
            timing_kind = "collection_pressure",
            completed = before.completed,
            trigger = ?check.trigger,
            new_arenas = check.arenas,
            new_programs = check.programs,
            new_descriptors = check.descriptors,
            new_arena_bytes = check.arena_bytes,
            new_external_bytes = check.external_bytes,
            new_instance_bytes = check.instance_bytes,
            current_old_bytes = current.used_arena_bytes,
            previous_live_bytes = before.live_bytes(),
            outcome = ?result.as_ref().ok(),
            failed = result.is_err(),
            major_collections = self.last_major.completed,
            last_major_live_old_bytes = self.last_major.live_bytes(),
            "native collection decision and outcome");
        result
    }

    /// Force the between-turn quiescent point regardless of
    /// current pressure. Prove the machine is quiescent
    /// (`PreparedMachine::quiesce`) and, if so, run a major collection and
    /// drain its retirement receipt -- removing each retired program's
    /// [`ProgramFacts`] and re-homing or dropping the site witnesses it
    /// canonically owned ([`Self::retire_site_witnesses`]). A `quiesce`
    /// refusal ([`ExecutionError::NotQuiescent`]) returns `NotQuiescent` and resets
    /// nothing (see [`Self::quiesce_and_collect`]'s doc); every other
    /// failure of the gate or the collection is returned. The machine
    /// retains any detached metadata needed by surviving heap objects.
    pub fn quiesce_and_collect_now(
        &mut self,
    ) -> Result<MajorCollectionOutcome, PreparedRuntimeError> {
        let token = match self.machine.quiesce() {
            Ok(token) => token,
            Err(ExecutionError::NotQuiescent) => return Ok(MajorCollectionOutcome::NotQuiescent),
            Err(error) => return Err(PreparedRuntimeError::Run(error)),
        };
        let receipt = match self.machine.collect_major(token) {
            Ok(receipt) => receipt,
            Err(ExecutionError::NotQuiescent) => return Ok(MajorCollectionOutcome::NotQuiescent),
            Err(error) => return Err(PreparedRuntimeError::Run(error)),
        };
        for program in &receipt.programs {
            self.programs.remove(program);
        }
        for program in &receipt.programs {
            self.retire_site_witnesses(*program);
        }
        self.last_major = CollectionBaseline {
            completed: self.last_major.completed + 1,
            survivors: self.machine.collection_pressure(),
        };
        Ok(MajorCollectionOutcome::Collected)
    }

    /// Current old-space allocation, including objects not yet reclaimed by a
    /// major collection. This does not establish that every byte is reachable.
    #[must_use]
    pub fn current_old_bytes(&self) -> usize {
        self.machine.old_bytes_live()
    }

    /// Read-only heap/GC snapshot. Field mapping onto the prepared machine's
    /// own accounting:
    ///
    /// - `fragments` ↔ installed programs ([`Self::residency`]'s
    ///   `programs`) -- bounded by [`Self::quiesce_and_collect_now`]'s
    ///   retirement, so this count can fall as programs retire;
    /// - `live_bytes` ↔ prepared old-space bytes as of the last successful
    ///   major collection ([`Self::old_bytes`]);
    /// - `gc_count` ↔ major collections actually run
    ///   successfully -- there is no nursery-collection
    ///   counter exposed at this boundary;
    /// - `nursery_bytes` ↔ `0`: `PreparedMachine` does not expose its
    ///   nursery capacity today, and no consumer of this snapshot reads it.
    #[must_use]
    pub fn heap_stats(&self) -> tidepool_codegen::machine::HeapStats {
        tidepool_codegen::machine::HeapStats {
            nursery_bytes: 0,
            live_bytes: self.last_major.survivors.used_arena_bytes,
            gc_count: self.last_major.completed,
            fragments: self.machine.collection_pressure().programs as u64,
        }
    }

    /// Prepared old-space bytes as of the last successful
    /// [`Self::quiesce_and_collect`] -- the compacted figure
    /// `RetirementReceipt::old_bytes` reported, not a live recount.
    #[must_use]
    pub fn old_bytes(&self) -> usize {
        self.last_major.survivors.used_arena_bytes
    }

    /// Transfer immutable admitted evidence to a surviving member of its
    /// compatibility class. Installation checked every duplicate before
    /// publication; retirement cannot introduce another declaration.
    fn retire_site_witnesses(&mut self, retired: ProgramId) {
        let owned: Vec<u64> = self
            .sites
            .iter()
            .filter(|(_, witness)| witness.owner == retired)
            .map(|(site, _)| *site)
            .collect();
        for site in owned {
            let successor = self.programs.iter().find_map(|(owner, facts)| {
                facts
                    .sites
                    .iter()
                    .position(|row| row.site == site)
                    .map(|row| SiteWitness { owner: *owner, row })
            });
            match successor {
                Some(witness) => {
                    self.sites.insert(site, witness);
                }
                None => {
                    self.sites.remove(&site);
                }
            }
        }
        let owned: Vec<DataConId> = self
            .constructor_replies
            .iter()
            .filter(|(_, witness)| witness.owner == retired)
            .map(|(host, _)| *host)
            .collect();
        for host in owned {
            let successor = self.programs.iter().find_map(|(owner, facts)| {
                facts
                    .constructor_replies
                    .iter()
                    .position(|(candidate, _)| *candidate == host)
                    .map(|row| SiteWitness { owner: *owner, row })
            });
            match successor {
                Some(witness) => {
                    self.constructor_replies.insert(host, witness);
                }
                None => {
                    self.constructor_replies.remove(&host);
                }
            }
        }
    }

    #[cfg(test)]
    pub(in crate::session) fn native_source_for_site_for_test(
        &self,
        code_id: tidepool_repr::native_code::NativeCodeId,
        site: u64,
    ) -> Result<Vec<Arc<super::RuntimeOriginalSource>>, super::resident::ResidentError> {
        self.programs
            .values()
            .filter(|facts| {
                matches!(
                    &facts.code_owner,
                    Some(NativeProgramCode::Dependency { code }) if code.code().id() == code_id
                )
            })
            .map(|facts| facts.native_sources.require_unique(site))
            .collect()
    }
}

/// Assert receiver-owned evidence without treating a group as a closed program.
#[cfg(test)]
pub(crate) fn assert_parked_receive_schema(
    engine: &PreparedEngine,
    parked: &PreparedParked,
    payload_layout: &JsonLayout<DataConId>,
) {
    let (_, frame) = engine.machine.parked(parked.id).expect("live parked frame");
    let PreparedReplyEvidence::AtSite { owner, row } = frame.reply else {
        panic!("the actual receive request must select AtSite reply evidence")
    };
    let facts = engine.programs.get(&owner).expect("installed reply owner");
    assert_eq!(facts.sites[row].delivery, SiteDelivery::LiveReentry);
    assert_eq!(facts.json_layout().as_ref(), Some(payload_layout));
    let HaskellValue::Con(constructor, _) = &parked.request else {
        panic!("the actual request has an admitted constructor")
    };
    let witness = engine
        .constructor_replies
        .get(constructor)
        .expect("installed constructor reply");
    let constructor_owner = engine
        .programs
        .get(&witness.owner)
        .expect("installed constructor owner");
    assert_eq!(
        constructor_owner.constructor_replies[witness.row].1,
        ConstructorReply::AtSite
    );
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use tidepool_codegen::prepared_program::DemandedImage;
    use tidepool_repr::execution_schema::CertifiedGroup;

    pub(in crate::session) fn staged_apply_support(staged: &CertifiedTurnInstall) -> ProgramId {
        staged
            .apply_support
            .as_ref()
            .expect("unpublished turn stages its own apply support")
            .program
    }

    pub(in crate::session) fn staged_program_ids(staged: &CertifiedTurnInstall) -> Vec<ProgramId> {
        staged
            .programs()
            .map(|installed| installed.program)
            .collect()
    }

    pub(in crate::session) fn staged_source_program_ids(
        staged: &CertifiedTurnInstall,
    ) -> Vec<ProgramId> {
        staged
            .programs()
            .filter(|installed| match &installed.admitted.facts.code_owner {
                Some(NativeProgramCode::Invocation { .. }) => true,
                Some(NativeProgramCode::Dependency { code }) => matches!(
                    code.code().body(),
                    tidepool_repr::native_code::NativeCodeBody::Home(_)
                ),
                None => false,
            })
            .map(|installed| installed.program)
            .collect()
    }

    pub(in crate::session) fn assert_only_engine_support_remains(engine: &mut PreparedEngine) {
        assert_eq!(engine.residency().programs, engine.programs.len());
        let programs = engine.programs.keys().copied().collect::<Vec<_>>();
        for program in programs {
            let facts = &engine.programs[&program];
            if Some(program) != engine.apply_host {
                assert!(
                    matches!(&facts.code_owner,
                    Some(NativeProgramCode::Dependency { code })
                        if matches!(code.code().body(), tidepool_repr::native_code::NativeCodeBody::Package(_))),
                    "a surviving dependency must belong to the engine support's package closure"
                );
            }
            assert!(facts
                .native_sources
                .same_selected_acquisitions(&NativeSourceCustody::default()));
            assert!(
                !engine.unpin(program),
                "only the engine-owned support pin may survive publication"
            );
        }
    }

    pub(in crate::session) fn assert_program_retired(
        engine: &mut PreparedEngine,
        program: ProgramId,
    ) {
        assert!(!engine.programs.contains_key(&program));
        assert!(matches!(
            engine.machine.pin(program),
            Err(ExecutionError::UnknownProgram(missing)) if missing == program
        ));
    }

    /// Inspect the real installed owner, without issuing a substitute program.
    pub(in crate::session) fn assert_isolated_apply_support(
        engine: &mut PreparedEngine,
    ) -> ProgramId {
        let host = engine
            .apply_host
            .expect("certified turn installed engine support");
        let facts = &engine.programs[&host];
        assert_eq!(facts.tops.len(), 3);
        assert_eq!(
            facts
                .tops
                .values()
                .map(|(identity, _)| identity.occurrence.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                PREPARED_RESUME_TARGET,
                PREPARED_APPLY_ENTRY_TARGET,
                PREPARED_APPLY_VALUE_TARGET
            ]),
        );
        assert!(facts.sites.is_empty());
        assert!(facts.constructor_replies.is_empty());
        assert_eq!(facts.types.graph().node_count(), 0);
        assert!(facts
            .native_sources
            .same_selected_acquisitions(&NativeSourceCustody::default()));
        assert!(facts.code_owner.is_none());
        assert!(facts.settled.is_some());
        assert!(
            !engine.unpin(host),
            "a turn cannot release the engine's support pin"
        );
        host
    }

    pub(in crate::session) fn assert_no_turn_scaffolds(engine: &PreparedEngine) {
        assert!(
            engine.programs.values().all(|facts| !matches!(
                facts.code_owner,
                Some(NativeProgramCode::Invocation { .. })
            )),
            "apply support must not keep completed turn scaffolds alive"
        );
    }

    #[test]
    fn checked_input_refusal_preserves_its_typed_transition_cause() {
        use super::super::{SessionError, SessionTransitionReason};
        use std::error::Error;
        let error = PreparedRuntimeError::CheckedInputs(Box::new(
            SessionTransitionReason::PreparedValueChanged.into(),
        ));
        assert_eq!(error.stage(), PreparedFailureStage::Install);
        assert_eq!(error.kind(), PreparedFailureKind::Rejected);
        assert!(matches!(
            error
                .source()
                .and_then(|source| source.downcast_ref::<SessionError>()),
            Some(SessionError::TransitionRefused(
                SessionTransitionReason::PreparedValueChanged
            ))
        ));
    }

    #[test]
    fn physical_current_source_requires_its_actual_runtime_output_owner() {
        tidepool_testing::eval_harness::require_extract();
        let surface = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[
            tidepool_mcp::actor_local_decl(),
        ])
        .unwrap();
        let files = tempfile::tempdir().unwrap();
        std::fs::write(
            files.path().join("RetainedReceiveOwner.hs"),
            include_str!("../../tests/fixtures/RetainedReceiveOwner.hs"),
        )
        .unwrap();
        std::fs::write(
            files.path().join("RetainedReceiveSupport.hs"),
            include_str!("../../tests/fixtures/RetainedReceiveSupport.hs"),
        )
        .unwrap();
        let mut include = vec![files.path().to_path_buf()];
        include.extend(
            surface
                .include_path_refs()
                .into_iter()
                .map(|path| path.to_path_buf()),
        );
        let products = tidepool_testing::with_settlement(|settlement| {
            crate::compile_runtime_targets(
                &tidepool_toolchain::artifacts::CompileInvocation {
                    source: include_str!("../../tests/fixtures/RetainedReceiveConsumer.hs"),
                    targets: &["__prepared"],
                    include: &include,
                    fallback_module_name: "RetainedReceiveConsumer",
                },
                |_, _, _| {},
                settlement,
            )
        })
        .unwrap();
        let site = products.artifacts.targets["__prepared"]
            .asks
            .sites()
            .into_iter()
            .find(|site| site.origin == "RetainedReceiveOwner.result")
            .expect("actual emitted receive site")
            .site;
        let expected = products.source.clone();
        let mut actual = super::super::PersistentSession::new(None, 4096);
        let (program, _placement) = products.install_in(&mut actual, "__prepared").unwrap();
        let source = actual.prepared().unwrap().programs[&program]
            .native_sources
            .require_unique(site)
            .unwrap();
        assert!(
            Arc::ptr_eq(&source, &expected),
            "the physical producer supplies its exact source token"
        );

        // Equal compiler products inside another live transaction cannot issue
        // a runtime origin without their actual completed runtime owner.
        let mut raw = super::super::PersistentSession::new(None, 4096);
        let lexical = raw.mint_isolated_scope_with_lease().unwrap();
        let scope = lexical.scope();
        let settled = raw
            .with_source_compiler_transaction(
                lexical.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |raw, _| {
                    let compiled = super::super::turn::CompiledTurn::from_runtime_target(
                        &products,
                        "__prepared",
                    )
                    .unwrap();
                    let code = compiled.code();
                    let plan = Arc::new(
                        NativeInstantiationPlan::prepare_code(
                            &code,
                            &raw.certified_image_registry(),
                        )
                        .unwrap(),
                    );
                    let before = raw.residency();
                    assert!(
                        matches!(
                            raw.resolve_native_turn_in(scope, &code, plan),
                            Err(PreparedRuntimeError::CertifiedTargetOwners { .. })
                        ),
                        "raw compiler products carry no checked runtime source owner"
                    );
                    assert_eq!(raw.residency(), before);
                },
            )
            .unwrap()
            .into_outcome();
        assert!(matches!(
            settled.close,
            crate::CompilerTransactionClose::Clean | crate::CompilerTransactionClose::NotStarted
        ));
    }
    use tidepool_bridge::ToHaskell;
    use tidepool_codegen::host_fns::RuntimeError;
    use tidepool_codegen::machine_state::MachineFailure;
    use tidepool_repr::execution_schema::{
        testing, Atom, CheckedLayout, ConstructorDecl, ConstructorId, ExprFrame, FieldLayout,
        GlobalDecl, GlobalId, HeapBinding, ResultContract, ScalarLiteral, Signature, SignatureId,
        StorageLayout, TopBinding, UpdatePolicy, ValueRef,
    };
    use tidepool_repr::type_graph::{
        DeclarationForm, ForAllFlag, NominalHeadKind, ParameterFlag, RootDomain, SourceBinderFlag,
        SyntaxRestriction, TypeEdge, TypeLiteral, TypeNode,
    };
    use tidepool_repr::DataCon;
    use tidepool_repr::SessionModule;
    use tidepool_test_data::prepared as prepared_data;

    #[test]
    fn scientific_plain_and_quasiquoted_programs_share_one_representation() {
        use tidepool_repr::freer_names::find_declared;
        use tidepool_toolchain::artifacts::CompileInvocation;

        fn observed_int(value: &HaskellValue) -> i64 {
            match value {
                HaskellValue::Lit(Literal::LitInt(value)) => *value,
                HaskellValue::Con(_, fields) if fields.len() == 1 => observed_int(&fields[0]),
                other => panic!("expected an observed integer: {other:?}"),
            }
        }

        tidepool_testing::eval_harness::require_extract();
        let include = [tidepool_testing::eval_harness::prelude_path()];
        // Keep every compiler-issued group and import owner: at O0 the target
        // still calls Scientific helpers from its certified source closure.
        let artifacts = [
            include_str!("../../tests/fixtures/ScientificPlain.hs"),
            include_str!("../../tests/fixtures/ScientificQuoted.hs"),
        ]
        .map(|source| {
            tidepool_testing::with_settlement(|settlement| {
                crate::compile_runtime_targets(
                    &CompileInvocation {
                        source,
                        targets: &["result"],
                        include: &include,
                        fallback_module_name: "Input",
                    },
                    |_, _, _| {},
                    settlement,
                )
            })
            .expect("compile Scientific fixture with its certified closure")
        });
        let programs = artifacts
            .each_ref()
            .map(|artifact| artifact.artifacts().targets["result"].prepared.prepared());
        let declarations = programs.map(|program| {
            find_declared(
                program.constructors(),
                "Tidepool.Aeson.Scientific",
                "Scientific",
            )
            .expect("Scientific declaration before execution")
        });
        assert_eq!(declarations[0], declarations[1]);
        assert_eq!(
            declarations[0].field_reps,
            [RuntimeRep::LiftedRef, RuntimeRep::Int(64)]
        );
        let scientific_id = declarations[0].host_id;
        for order in [[0, 1], [1, 0]] {
            let mut state = super::super::PersistentSession::new(None, 4096);
            let (first, _first_scope) = artifacts[order[0]]
                .install_in(&mut state, "result")
                .expect("install first Scientific certified closure");
            let (second, _second_scope) = artifacts[order[1]]
                .install_in(&mut state, "result")
                .expect("second certified closure shares constructor interning");
            let engine = state.require_prepared().expect("shared prepared machine");
            for (index, program) in [(order[0], first), (order[1], second), (order[0], first)] {
                let result = engine
                    .machine
                    .run_entry_with_raw_cancel(
                        program,
                        programs[index].entry(),
                        &[],
                        PreparedCallOptions {
                            collect_before_observation: true,
                            observation_budget: RunOptions::default().observation_budget,
                        },
                        Arc::new(AtomicBool::new(false)),
                    )
                    .expect("Scientific program executes after shared installation");
                let value = &result.values[0];
                let scientific = if index == 1 {
                    let HaskellValue::Con(_, fields) = value else {
                        panic!("expected Number: {value:?}")
                    };
                    assert_eq!(fields.len(), 1);
                    &fields[0]
                } else {
                    value
                };
                let HaskellValue::Con(id, fields) = scientific else {
                    panic!("expected Scientific: {scientific:?}")
                };
                assert_eq!(*id, scientific_id);
                assert_eq!(fields.len(), 2);
                assert_eq!(observed_int(&fields[0]), 42);
                assert_eq!(observed_int(&fields[1]), 0);
            }
            assert!(engine.unpin(first));
            assert!(engine.unpin(second));
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(16))]
        #[test]
        fn native_code_custody_is_independent_of_retained_binding_ids(ids in proptest::collection::vec(1u64..10000, 1..8), generation in 1u64..128) {
            use tidepool_repr::execution_schema::{testing, CertifiedGroupCode, GlobalDecl, HomeCertificate, HomeCodeOwner};
            let mut wire = testing::wire_program();
            wire.globals.push(GlobalDecl { identity: testing::identity("Fixture", "retained"), rep: RuntimeRep::LiftedRef, entry_signature: None, required_evaluated: false, required_generation: Some(generation) });
            let owner = HomeCodeOwner { unit: "fixture".into(), module: "Fixture".into(), certificate: HomeCertificate([1; 32]) };
            let group = testing::projected_group(wire, 9).unwrap();
            let code = CertifiedGroupCode::admit(owner.clone(), group.clone()).unwrap();
            let registry = ImageRegistry::new();
            use tidepool_repr::native_code::{NativeCodeBody, NativeCodeComponent, NativeCodePlan, NativeCodePlanImport, NativeRetainedRequirement};
            let plan = NativeCodePlan {
                body: NativeCodeBody::Home(code),
                imports: vec![NativeCodePlanImport::Retained(NativeRetainedRequirement::new(
                    testing::identity("Fixture", "retained"), generation, None,
                ))],
            };
            let linked = NativeCodeComponent::link(
                &[plan], &[0], &tidepool_repr::execution_schema::InventoryOperation::new(Default::default())
            ).unwrap().remove(0);
            let image = tidepool_codegen::prepared_program::PreparedNativeCode::prepare(linked, &BTreeMap::new(), &registry).unwrap();
            let weak = Arc::downgrade(image.image());
            for id in ids {
                let scoped = CertifiedGroup::admit(owner.clone(), group.clone(), vec![ImportOwner::Retained { id: SessionVarId::from_extract(id), generation }]).unwrap();
                let selected = DemandedImage::lookup_source_with_literals(scoped, &registry, &BTreeMap::new(), &BTreeMap::new()).unwrap();
                proptest::prop_assert!(Arc::ptr_eq(image.image(), selected.image()));
            }
            drop(image);
            proptest::prop_assert!(weak.upgrade().is_none(), "registry alone retains no executable or literal owner");
        }
    }

    #[test]
    fn prepared_helpers_require_the_entry_symbol_owner() {
        for include_owned in [false, true] {
            for owned_first in [false, true] {
                let mut wire = testing::wire_program();
                let template = wire.bindings[0].clone();
                let mut expected = Vec::new();
                for occurrence in [
                    PREPARED_RESUME_TARGET,
                    PREPARED_APPLY_ENTRY_TARGET,
                    PREPARED_APPLY_VALUE_TARGET,
                ] {
                    let mut owned_id = None;
                    for owned in [owned_first, !owned_first] {
                        if owned && !include_owned {
                            continue;
                        }
                        let Group::NonRecursive(mut top) = template.clone() else {
                            unreachable!()
                        };
                        top.identity.occurrence = occurrence.into();
                        if !owned {
                            top.identity.unit = "foreign-unit".into();
                        }
                        top.binding.id = ValueId(wire.bindings.len() as u32);
                        let HeapRhs::Function { body, .. } = &mut top.binding.rhs else {
                            unreachable!()
                        };
                        *body = wire.expressions.nodes.len();
                        wire.expressions
                            .nodes
                            .push(wire.expressions.nodes[0].clone());
                        if owned {
                            owned_id = Some(top.binding.id);
                        }
                        wire.bindings.push(Group::NonRecursive(top));
                    }
                    expected.push(owned_id);
                }
                let prepared = testing::prepare(wire).unwrap();
                let facts = ProgramFacts::of(&prepared);
                assert_eq!(
                    [facts.resume, facts.apply_entry, facts.apply_value],
                    expected.as_slice(),
                );
            }
        }
    }

    fn settled_test_facts(declarations: &[(&str, &str, DataConId)]) -> ProgramFacts {
        constructor_test_facts("Tidepool.Internal.Resume", "Settled", declarations)
    }

    fn constructor_test_facts(
        module: &str,
        family: &str,
        declarations: &[(&str, &str, DataConId)],
    ) -> ProgramFacts {
        let constructors = declarations
            .iter()
            .map(|(unit, occurrence, host_id)| {
                let mut identity = testing::identity(module, occurrence);
                identity.unit = (*unit).into();
                identity.namespace = "constructor".into();
                let mut family = testing::identity(module, family);
                family.unit = (*unit).into();
                family.namespace = "type".into();
                (testing::constructor_identity(identity, family), *host_id)
            })
            .collect::<Vec<_>>();
        let mut by_identity = BTreeMap::<_, BTreeMap<_, Vec<usize>>>::new();
        for (index, (constructor, _)) in constructors.iter().enumerate() {
            let identity = &constructor.symbol;
            by_identity
                .entry(identity.module.clone())
                .or_default()
                .entry(identity.occurrence.clone())
                .or_default()
                .push(index);
        }
        ProgramFacts::from_definitions(
            Arc::new(DefinitionFacts {
                tops: BTreeMap::new(),
                sites: Vec::new(),
                types: Arc::default(),
                constructor_replies: Vec::new(),
                constructors: constructors.into(),
                json_layout: None,
                by_identity,
            }),
            None,
        )
    }

    #[test]
    fn builtin_constructor_lookup_rejects_same_spelling_from_different_units() {
        for (module, family, occurrence) in [
            (TEXT_MODULE, "Text", "Text"),
            (INTEGER_MODULE, "Integer", "IS"),
            (NATURAL_MODULE, "Natural", "NS"),
        ] {
            let canonical = ("selected-package", occurrence, DataConId(1));
            let original = constructor_test_facts(module, family, &[canonical]);
            assert_eq!(
                original.constructor_named(module, occurrence),
                Some(DataConId(1))
            );
            for shadow in [
                ("foreign-unit", occurrence, DataConId(2)),
                ("foreign-unit", occurrence, DataConId(1)),
                ("selected-package", occurrence, DataConId(2)),
            ] {
                for declarations in [[canonical, shadow], [shadow, canonical]] {
                    let mixed = constructor_test_facts(module, family, &declarations);
                    assert_eq!(mixed.constructor_named(module, occurrence), None);
                }
            }
        }
    }

    #[test]
    fn builtin_constructor_lookup_refuses_different_versions_even_with_the_same_numeric_id() {
        let original = constructor_test_facts(
            TEXT_MODULE,
            "Text",
            &[("selected-package", "Text", DataConId(1))],
        );
        let source = &original.definitions;
        let mut definitions = DefinitionFacts {
            tops: source.tops.clone(),
            sites: source.sites.clone(),
            types: source.types.clone(),
            constructor_replies: source.constructor_replies.clone(),
            constructors: source.constructors.clone(),
            json_layout: source.json_layout,
            by_identity: source.by_identity.clone(),
        };
        let mut constructors = definitions.constructors.to_vec();
        let mut other = constructors[0].clone();
        other.0.family.version = TypeVersion::GhcAbi([1; 16]);
        constructors.push(other);
        definitions.constructors = constructors.into();
        definitions
            .by_identity
            .get_mut(TEXT_MODULE)
            .unwrap()
            .get_mut("Text")
            .unwrap()
            .push(1);
        let ambiguous = ProgramFacts::from_definitions(Arc::new(definitions), None);
        assert_eq!(ambiguous.constructor_named(TEXT_MODULE, "Text"), None);
    }

    #[test]
    fn certified_settled_pair_joins_exact_constructors_across_live_owners() {
        let done = settled_test_facts(&[("fixture", "Done", DataConId(1))]);
        let suspended = settled_test_facts(&[("fixture", "Suspended", DataConId(2))]);
        let target = settled_test_facts(&[]);

        assert_eq!(done.settled, None);
        assert_eq!(suspended.settled, None);
        assert_eq!(
            SettledIds::from_facts([&done, &suspended, &target]).unwrap(),
            Some(SettledIds {
                done: DataConId(1),
                suspended: DataConId(2),
            })
        );

        let conflicting_done = settled_test_facts(&[("other-unit", "Done", DataConId(1))]);
        assert!(matches!(
            SettledIds::from_facts([&done, &suspended, &conflicting_done]),
            Err(PreparedRuntimeError::ConflictingSettledConstructors)
        ));

        let duplicate_done = settled_test_facts(&[
            ("fixture", "Done", DataConId(1)),
            ("fixture", "Done", DataConId(3)),
        ]);
        assert!(matches!(
            SettledIds::from_facts([&duplicate_done, &suspended]),
            Err(PreparedRuntimeError::ConflictingSettledConstructors)
        ));

        let split_units = settled_test_facts(&[("other-unit", "Suspended", DataConId(2))]);
        assert!(matches!(
            SettledIds::from_facts([&done, &split_units]),
            Err(PreparedRuntimeError::ConflictingSettledConstructors)
        ));
    }

    #[test]
    fn certified_target_and_reachable_groups_install_with_source_leases() {
        let targets = compile_source_publication_fixture();
        let mut session = super::super::PersistentSession::new(None, 1024 * 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let scope = source.scope();
        let (program, keys, _placement) = install_source_publication_fixture(&mut session, scope);
        let original = session.bindings().source_instances_in(scope);
        let installed = keys.selected_keys();
        assert_eq!(original.len(), installed.len());
        let engine = session.prepared_mut().unwrap();
        let entry = engine.programs[&program]
            .entry
            .expect("actual target is callable");
        let result = engine
            .machine
            .run_entry_retained(
                program,
                entry,
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                tidepool_codegen::suspension::RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned)] = result.values.as_slice() else {
            panic!("real target must return its native source value");
        };
        assert!(engine.machine.release(*returned));
        let (reused, added, _reused_placement) =
            install_runtime_fixture_in(&mut session, scope, targets, "result");
        assert!(added.is_empty());
        let after = session.bindings().source_instances_in(scope);
        assert_eq!(after.len(), original.len());
        for lease in &original {
            assert!(after
                .iter()
                .any(|other| other.instance() == lease.instance()
                    && other.value() == lease.value()
                    && other.handle() == lease.handle()));
        }
        let capture = session.fork_scope(scope).unwrap();
        let _capture_placement = session.prepared_lexical_scope_lease(capture).unwrap();
        assert_eq!(
            session.bindings().source_instance_keys_in(capture),
            session.bindings().source_instance_keys_in(scope)
        );
        assert!(session.prepared_mut().unwrap().unpin(program));
        assert!(session.prepared_mut().unwrap().unpin(reused));
        assert_eq!(session.retire_scope(scope).roots_released, 0);
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        for lease in &original {
            assert_eq!(
                session
                    .prepared()
                    .unwrap()
                    .prepared_handle_of(lease.handle().raw()),
                Some(lease.handle())
            );
        }
        assert_eq!(
            session.retire_scope(capture).roots_released,
            installed.len()
        );
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
        assert_eq!(session.persistent_roots_count(), 0);
    }

    pub(in crate::session) fn authored_domain_fixture() -> &'static crate::RuntimePreparedTargets {
        static FIXTURE: std::sync::OnceLock<(tempfile::TempDir, crate::RuntimePreparedTargets)> =
            std::sync::OnceLock::new();
        &FIXTURE
            .get_or_init(|| {
                tidepool_testing::eval_harness::require_extract();
                let source = tempfile::tempdir().unwrap();
                for (name, body) in [
                    (
                        "SourceDomainSupport.hs",
                        include_str!("../../tests/fixtures/SourceDomainSupport.hs"),
                    ),
                    (
                        "SourceDomainD.hs",
                        include_str!("../../tests/fixtures/SourceDomainD.hs"),
                    ),
                    (
                        "SourceDomainE.hs",
                        include_str!("../../tests/fixtures/SourceDomainE.hs"),
                    ),
                ] {
                    std::fs::write(source.path().join(name), body).unwrap();
                }
                let targets = tidepool_testing::with_settlement(|settlement| {
                    crate::compile_runtime_targets(
                        &tidepool_toolchain::artifacts::CompileInvocation {
                            source: include_str!("../../tests/fixtures/SourceDomainEntry.hs"),
                            targets: &["dFirst", "dLater", "eFirst", "eLater"],
                            include: &[
                                source.path().to_path_buf(),
                                tidepool_testing::eval_harness::prelude_path(),
                            ],
                            fallback_module_name: "SourceDomainEntry",
                        },
                        |_, _, _| {},
                        settlement,
                    )
                })
                .expect("compile the actual independent authored-domain producer");
                (source, targets)
            })
            .1
    }

    pub(in crate::session) fn authored_domain_owner(
        module: &str,
    ) -> tidepool_repr::execution_schema::HomeCodeOwner {
        let compiled = super::super::turn::CompiledTurn::from_runtime_target(
            authored_domain_fixture(),
            "eLater",
        )
        .unwrap();
        let code = compiled.code();
        let target = code.certification().unwrap().linked_target().unwrap();
        let owners = target
            .acquired()
            .filter_map(|acquired| acquired.home_code_owner().cloned())
            .filter(|owner| owner.module == module)
            .collect::<Vec<_>>();
        let owner = owners
            .first()
            .expect("real producer must retain the requested authored owner")
            .clone();
        assert!(owners.iter().all(|candidate| candidate == &owner));
        owner
    }

    pub(in crate::session) fn compile_source_publication_fixture(
    ) -> &'static crate::RuntimePreparedTargets {
        static FIXTURE: std::sync::OnceLock<(tempfile::TempDir, crate::RuntimePreparedTargets)> =
            std::sync::OnceLock::new();
        &FIXTURE
            .get_or_init(|| {
                tidepool_testing::eval_harness::require_extract();
                let source = tempfile::tempdir().unwrap();
                std::fs::write(
                    source.path().join("SourcePublicationHome.hs"),
                    include_str!("../../tests/fixtures/SourcePublicationHome.hs"),
                )
                .unwrap();
                let targets = tidepool_testing::with_settlement(|settlement| {
                    crate::compile_runtime_targets(
                        &tidepool_toolchain::artifacts::CompileInvocation {
                            source: include_str!("../../tests/fixtures/SourcePublication.hs"),
                            targets: &["result", "first", "second"],
                            include: &[
                                source.path().to_path_buf(),
                                tidepool_testing::eval_harness::prelude_path(),
                            ],
                            fallback_module_name: "SourcePublication",
                        },
                        |_, _, _| {},
                        settlement,
                    )
                })
                .expect("compile the actual source publication producer");
                (source, targets)
            })
            .1
    }

    pub(in crate::session) fn install_source_publication_fixture(
        session: &mut super::super::PersistentSession,
        scope: tidepool_codegen::scope::ScopeId,
    ) -> (
        ProgramId,
        super::super::persistent::NativeTurnRegistration,
        Option<Arc<super::super::RuntimeLexicalScopeLease>>,
    ) {
        let installed = install_runtime_fixture_in(
            session,
            scope,
            compile_source_publication_fixture(),
            "result",
        );
        assert!(
            !installed.1.is_empty(),
            "the producer must select native source custody"
        );
        installed
    }

    pub(in crate::session) fn install_runtime_fixture_in(
        session: &mut super::super::PersistentSession,
        scope: tidepool_codegen::scope::ScopeId,
        targets: &crate::RuntimePreparedTargets,
        target: &str,
    ) -> (
        ProgramId,
        super::super::persistent::NativeTurnRegistration,
        Option<Arc<super::super::RuntimeLexicalScopeLease>>,
    ) {
        let placement = (scope != tidepool_codegen::scope::ScopeId::ROOT)
            .then(|| session.prepared_lexical_scope_lease(scope).unwrap());
        if session.source_transaction.is_some() {
            // The production installer validates the ambient owner against targets.source.
            let (program, admission, _) = session
                .install_runtime_target_in(scope, targets, target)
                .expect("ambient transaction must own the actual compiled source")
                .into_parts();
            return (program, admission, placement);
        }
        let settled = session
            .with_source_compiler_transaction(
                targets.source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    if let Some(placement) = &placement {
                        session.admit_source_lease(placement.clone()).unwrap();
                    }
                    session.install_runtime_target_in(scope, targets, target)
                },
            )
            .expect("admit the actual compiled source owner");
        let outcome = settled.into_outcome();
        assert!(matches!(
            outcome.close,
            crate::CompilerTransactionClose::Clean | crate::CompilerTransactionClose::NotStarted
        ));
        let (program, admission, _) = outcome
            .action
            .expect("install the same complete producer in its actual target scope")
            .into_parts();
        (program, admission, placement)
    }

    #[test]
    fn closed_turns_reuse_pinned_apply_support_only_for_immediate_installation() {
        use crate::session::{resident::CapturedSourceOrigin, turn, PersistentSession};
        use tidepool_codegen::scope::ScopeId;
        use tidepool_toolchain::timing::{HostWorkCounter as C, HostWorkObservation};

        tidepool_testing::eval_harness::require_extract();
        let source = turn::assemble_expression_module(
            "{-# LANGUAGE DataKinds #-}\nmodule ApplySupport where\nimport Control.Monad.Freer (Eff)\n",
            "result", "'[]", "pure (42 :: Int)", turn::ExpressionLift::Effectful,
        );
        let target = turn::PREPARED_SCAFFOLD_TARGET;
        let targets = tidepool_testing::with_settlement(|report| {
            crate::compile_runtime_targets(
                &tidepool_toolchain::artifacts::CompileInvocation {
                    source: &source,
                    targets: &[target],
                    include: &[tidepool_testing::eval_harness::prelude_path()],
                    fallback_module_name: "ApplySupport",
                },
                |_, _, _| {},
                report,
            )
        })
        .unwrap();
        let compiled = turn::CompiledTurn::from_runtime_target(&targets, target).unwrap();
        let mut warm = PersistentSession::new(None, crate::DEFAULT_NURSERY_SIZE);
        let registry = warm.certified_image_registry();
        let install = |machine: &mut PersistentSession| {
            let (program, _placement) = targets.install_in(machine, target).unwrap();
            let engine = machine.require_prepared().unwrap();
            assert!(engine.unpin(program));
            assert_isolated_apply_support(engine)
        };
        let original = install(&mut warm);
        let work = HostWorkObservation::new();
        assert_eq!(work.scope(|| install(&mut warm)), original);
        assert_eq!(work.snapshot().get(C::NativeApplySupportPrepared), 0);
        assert_eq!(work.snapshot().get(C::NativeApplySupportPinned), 1);

        let prepare = |engine| {
            NativeInstantiationPlan::prepare_for_engine(&compiled.code(), &registry, engine)
                .unwrap()
        };
        assert!(matches!(
            NativeImageBundle::from_plan(prepare(warm.prepared())),
            Err(PreparedRuntimeError::CertifiedTargetOwners { .. })
        ));
        let NativeImagePlan::Closed(portable) =
            NativeImageBundle::from_plan(prepare(None)).unwrap().0
        else {
            panic!("portable code must retain its own support");
        };
        let pinned =
            ClosedInstantiationPlan::prepare_for_engine(&compiled, &registry, warm.prepared())
                .unwrap();
        let origin = CapturedSourceOrigin::from_runtime_targets(&targets);
        let mut cold = PersistentSession::new(None, crate::DEFAULT_NURSERY_SIZE);
        let settled = cold
            .with_source_compiler_transaction(
                targets.source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    assert!(matches!(
                        session.install_closed_turn_in(
                            ScopeId::ROOT,
                            compiled.table(),
                            &pinned,
                            &origin
                        ),
                        Err(PreparedRuntimeError::SourceScopeAdmission)
                    ));
                    assert!(!session.is_bootstrapped());
                    let (program, _, _) = session
                        .install_closed_turn_in(ScopeId::ROOT, compiled.table(), &portable, &origin)
                        .unwrap()
                        .into_parts();
                    let engine = session.require_prepared().unwrap();
                    assert!(engine.unpin(program));
                    assert_isolated_apply_support(engine);
                },
            )
            .unwrap();
        assert!(matches!(
            settled.close(),
            crate::CompilerTransactionClose::NotStarted
        ));
    }

    #[test]
    fn certified_target_registration_uses_exact_persistent_scope_custody() {
        let targets = compile_source_publication_fixture();
        let compiled =
            super::super::turn::CompiledTurn::from_runtime_target(targets, "result").unwrap();
        let code = compiled.code();
        let mut session = super::super::persistent::PersistentSession::new(None, 1024 * 1024);
        // Portable startup code may have been prepared outside this session.
        let plan =
            Arc::new(NativeInstantiationPlan::prepare_code(&code, &ImageRegistry::new()).unwrap());
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let foreign = session.mint_isolated_scope_with_lease().unwrap();
        let scope = source.scope();
        let foreign_scope = foreign.scope();
        let settled = session.with_source_compiler_transaction(
            targets.source.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(), None, |_| {},
            |session, _| {
                let (installed, source_keys, _placement) = install_source_publication_fixture(session, scope);
                assert_eq!(session.bindings().source_instances_in(scope).len(),
                    source_keys.selected_keys().len());
                let before = session.residency().unwrap();
                let invalid = session.resolve_closed_turn_in(scope,
                    &ClosedInstantiationPlan::restrict(plan.clone()).unwrap(),
                    &super::super::resident::CapturedSourceOrigin::from_runtime_targets(targets)).unwrap();
                let invalid_scope = tidepool_codegen::scope::ScopeId(u64::MAX);
                assert!(matches!(session.install_native_turn_in(invalid_scope, compiled.table(), invalid),
                    Err(PreparedRuntimeError::SourceAdmission(
                        super::super::SourceAdmissionError::MissingTargetLease { scope }
                    )) if scope == invalid_scope));
                assert_ne!(session.bindings().scope_snapshot(foreign_scope).unwrap(),
                    session.bindings().scope_snapshot(scope).unwrap());
                let crossed = session.resolve_closed_turn_in(scope,
                    &ClosedInstantiationPlan::restrict(plan.clone()).unwrap(),
                    &super::super::resident::CapturedSourceOrigin::from_runtime_targets(targets)).unwrap();
                assert!(matches!(session.install_native_turn_in(foreign_scope, compiled.table(), crossed),
                    Err(PreparedRuntimeError::SourceScopeAdmission)));
                assert_eq!(session.residency().unwrap(), before);
                let newly_rooted = session.bindings().source_instances_in(scope);
                let (repeated, added, _) = session.install_closed_turn_in(scope, compiled.table(),
                    &ClosedInstantiationPlan::restrict(plan).unwrap(),
                    &super::super::resident::CapturedSourceOrigin::from_runtime_targets(targets)
                ).unwrap().into_parts();
                assert!(added.is_empty(), "the independent registry must reuse each selected root");
                assert!(session.prepared_mut().unwrap().unpin(repeated));
                assert!(session.retire_failed_turn_source_instances(scope, &source_keys));
                assert!(session.bindings().source_instances_in(scope).is_empty());
                assert!(session.prepared_mut().unwrap().unpin(installed));
                session.prepared_mut().unwrap().quiesce_and_collect_now().unwrap();
                assert_eq!(session.residency().unwrap().programs, 0);
                for lease in newly_rooted {
                    assert!(!session.prepared_mut().unwrap().release(lease.handle()));
                }
            },
        ).unwrap();
        assert!(matches!(
            settled.close(),
            crate::CompilerTransactionClose::NotStarted
        ));
    }

    #[test]
    fn source_publication_preserves_original_instances_after_durable_commit() {
        use super::super::{
            PersistentSession, PublicManifestCommit, PublicationDecision, PublicationPhase,
            RecoveryPublicOwner, SessionLib,
        };
        use crate::session::world_cell_test_support::{DurableBindingWorld, InputRecipe};
        use tidepool_codegen::binding_table::BindingPromotionError;

        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        std::fs::write(
            source.path().join("SourcePublicationHome.hs"),
            include_str!("../../tests/fixtures/SourcePublicationHome.hs"),
        )
        .unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut include = effects.include_paths().to_vec();
        include.insert(0, source.path().to_owned());
        let recipe = InputRecipe::capture(
            crate::session::insert_preamble_imports(
                effects.preamble(),
                "qualified SourcePublicationHome as Home",
            ),
            effects.row().to_owned(),
            include,
        );
        let mut lib = SessionLib::open(tidepool_repr::SessionId(773), root.path().join("include"))
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let public = source.scope();
        let owner =
            RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/source").unwrap(), 1)
                .unwrap();
        let world = DurableBindingWorld::install(&mut session, &owner, source, recipe);
        let execution = world.execute(&mut session, "let publishedNode = Home.first");
        let private = execution.private_scope();
        let snapshot = session.public_visibility_snapshot_in(private).unwrap();
        let keys = snapshot.source_instances();
        assert!(!keys.is_empty());
        let incarnation = snapshot.machine_incarnation().unwrap();

        // A foreign scope cannot consume the execution's native selection.
        // There is no way to substitute a hand-picked inventory at publication.
        let foreign = session.fork_scope(public).unwrap();
        let other = session.bindings().scope_snapshot(foreign).unwrap();
        assert!(matches!(
            session
                .bindings()
                .freeze_world_bindings(&other, snapshot.binding_snapshot(), &[]),
            Err(BindingPromotionError::ConflictingSourceOrigin)
        ));
        session.retire_scope(foreign);

        let base = world.binding_base(&mut session, &execution);
        assert_eq!(base.intent.private_snapshot().source_instances(), keys);
        let before = crate::session::recovery_test_fixture::domain_state(session.lib());
        let cancel_stage = base.clone().stage().unwrap();
        let cancelled = PublicationDecision::new();
        cancelled.request_cancellation();
        assert!(matches!(
            session
                .attempt_public_manifest(cancel_stage, &cancelled)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Cancelled
        ));
        assert!(session
            .public_visibility_snapshot_in(public)
            .unwrap()
            .source_instances()
            .is_empty());
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.lib()),
            before
        );

        let stage = base.clone().stage().unwrap();
        let old_stage = base.stage().unwrap();
        let decision = PublicationDecision::new();
        assert!(matches!(
            session
                .attempt_public_manifest(stage, &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert_eq!(decision.phase(), PublicationPhase::Published);
        let published = session.public_visibility_snapshot_in(public).unwrap();
        assert_eq!(published.epoch(), 2);
        assert_eq!(published.machine_incarnation(), Some(incarnation));
        assert_eq!(published.source_instances(), keys);
        let graph = crate::session::recovery_test_fixture::graph(session.lib());
        let surface = graph
            .public_surfaces()
            .find(|surface| surface.owner == owner)
            .unwrap();
        assert_eq!(surface.source_instances.len(), keys.len());
        let mut saw_home = false;
        for key in keys.iter() {
            let source = surface
                .source_instances
                .keys()
                .find(|source| source.instance == key.instance.raw() && source.value == key.value.0)
                .unwrap();
            assert_eq!(source.machine_incarnation, incarnation.0);
            let lease = session.bindings().native_instance(key).unwrap();
            use super::super::recovery::RecoveryNativeBinding;
            let (code_id, binder) = match (&source.binding, lease) {
                (
                    RecoveryNativeBinding::Home {
                        code_id,
                        original_ordinal,
                        certificate,
                        binder,
                    },
                    NativeInstanceLease::Home(home),
                ) => {
                    assert_eq!(*original_ordinal, home.original_ordinal());
                    assert_eq!(*certificate, home.binder().certificate);
                    saw_home |=
                        binder.module == "SourcePublicationHome" && binder.occurrence == "first";
                    (code_id, binder)
                }
                (
                    RecoveryNativeBinding::Package { code_id, binder },
                    NativeInstanceLease::Package(_),
                ) => (code_id, binder),
                _ => panic!("recovered source kind differs from its native lease"),
            };
            assert_eq!(code_id, lease.binding_key().as_bytes());
            assert_eq!(binder.unit, lease.export().unit);
            assert_eq!(binder.module, lease.export().module);
            assert_eq!(binder.namespace, lease.export().namespace);
            assert_eq!(binder.occurrence, lease.export().occurrence);
            assert_eq!(binder.record_parent, lease.export().record_parent);
        }
        assert!(
            saw_home,
            "the published cell must retain the original Home.first"
        );
        let stale = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(old_stage, &stale).unwrap(),
            crate::session::PublicationAttempt::Rebase(intent) if Arc::ptr_eq(&intent, &execution.frozen_intent().unwrap())
        ));
        assert_eq!(stale.phase(), PublicationPhase::Running);
        assert_eq!(
            recovery.state().revision,
            session.lib().durable_graph.as_ref().unwrap().store_revision
        );
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap(),
            published
        );

        assert_eq!(session.retire_scope(private).roots_released, 0);
        assert_eq!(
            session
                .public_visibility_snapshot_in(public)
                .unwrap()
                .source_instances(),
            keys
        );
        let retired = session.retire_scope(public);
        assert_eq!(retired.bindings_retired, 1);
        assert_eq!(retired.roots_released, keys.len() + 1);
        // A real cell installs a pinned apply host. Nothing from the cell
        // may survive collection alongside that engine-owned package closure.
        let engine = session.prepared_mut().unwrap();
        engine.quiesce_and_collect_now().unwrap();
        assert_eq!(engine.handle_count(), 0);
        assert_only_engine_support_remains(engine);
        let host = assert_isolated_apply_support(engine);
        // At teardown, remove the one engine pin and prove it accounted for
        // every remaining program and persistent root.
        assert_eq!(engine.apply_host.take(), Some(host));
        assert!(engine.unpin(host));
        engine.quiesce_and_collect_now().unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
        assert_eq!(session.persistent_roots_count(), 0);
    }

    #[test]
    fn later_sibling_binder_reuses_exact_scoped_group_instance() {
        let targets = compile_source_publication_fixture();
        let mut session = super::super::PersistentSession::new(None, 1024 * 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let scope = source.scope();
        let (first, first_keys, _first_placement) =
            install_runtime_fixture_in(&mut session, scope, targets, "first");
        let first_lease = session
            .bindings()
            .source_instances_in(scope)
            .into_iter()
            .find(|lease| lease.export().occurrence == "first")
            .expect("actual producer must expose first native export");
        assert!(
            !session
                .bindings()
                .source_instances_in(scope)
                .iter()
                .any(|lease| lease.export().occurrence == "second"),
            "first target must not request its recursive sibling export"
        );
        assert!(!first_keys.is_empty());
        let (second, delta, _second_placement) =
            install_runtime_fixture_in(&mut session, scope, targets, "second");
        let sibling = session
            .bindings()
            .source_instances_in(scope)
            .into_iter()
            .find(|lease| lease.export().occurrence == "second")
            .expect("actual producer must expose second native export");
        assert_eq!(
            sibling.binding_key(),
            first_lease.binding_key(),
            "genuine recursive group premise"
        );
        assert_eq!(sibling.instance(), first_lease.instance());
        assert_ne!(sibling.value(), first_lease.value());
        assert!(delta
            .selected_keys()
            .iter()
            .any(|key| key.instance == sibling.instance() && key.value == sibling.value()));
        assert!(session.prepared_mut().unwrap().unpin(first));
        assert!(session.prepared_mut().unwrap().unpin(second));
        session.retire_scope(scope);
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
        assert_eq!(session.persistent_roots_count(), 0);
    }

    #[test]
    fn missing_historical_source_retains_occurrence_owner_and_install_classification() {
        use tidepool_toolchain::linked_native::NativeOccurrenceId;

        // Decoded coordinates are diagnostic observations, never installation grants.
        let binding = serde_json::from_value(serde_json::json!({
            "binding": { "artifact": vec![1u8; 32], "selection": vec![2u8; 32] },
            "original_ordinal": 17
        }))
        .unwrap();
        let acquired = NativeOccurrenceId::Home(binding);
        let code = tidepool_repr::native_code::NativeCodeId::from_bytes([3; 32]);
        let sites = [
            SiteRow {
                site: 44,
                origin: "diagnostic".into(),
                ordinal: 0,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![],
            },
            SiteRow {
                site: 45,
                origin: "diagnostic".into(),
                ordinal: 1,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![],
            },
        ];
        for module in ["Tidepool.Session.Lib.G31", "Tidepool.Core"] {
            let owner = CachedHomeOwner {
                unit: "main".into(),
                module: module.into(),
                module_version: tidepool_repr::execution_schema::ModuleVersion([19; 32]),
                skinny_iface_sha256: [4; 32],
                product_sha256: [5; 32],
            };
            let error = PreparedRuntimeError::missing_historical_source(
                acquired,
                code,
                Some(owner.clone()),
                &sites,
            );
            assert_eq!(error.stage(), PreparedFailureStage::Install);
            assert_eq!(error.kind(), PreparedFailureKind::Rejected);
            let PreparedRuntimeError::CertifiedTargetOwners {
                reason: CertifiedTargetOwnershipRefusal::MissingHistoricalSource(detail),
                ..
            } = &error
            else {
                panic!("missing-source refusal lost its typed detail")
            };
            assert_eq!(detail.acquired, acquired);
            assert_eq!(detail.code, code);
            assert_eq!(detail.owner.as_ref(), Some(&owner));
            assert_eq!(detail.site_count, 2);
            assert_eq!(detail.first_site, Some(44));
            let rendered = error.to_string();
            assert!(rendered.contains("missing historical source"));
            assert!(rendered.contains(module));
            assert!(rendered.contains("original_ordinal: 17"));
            assert!(rendered.contains("site_count=2; first_site=Some(44)"));
        }
        assert!(!PreparedRuntimeError::certified_target_owners()
            .to_string()
            .contains("missing historical source"));
    }

    #[test]
    fn parcel_address_refusal_preserves_machine_reuse() {
        let error = PreparedRuntimeError::Run(ExecutionError::NonTransferableAddress);
        let facts = error.failure_facts();
        assert_eq!(error.stage(), PreparedFailureStage::Run);
        assert_eq!(facts.kind(), Some(PreparedFailureKind::Rejected));
        assert!(!facts.requires_recovery());
    }

    #[test]
    fn integrity_failure_is_typed_independently_from_its_cause() {
        let failure = MachineFailure {
            cause: RuntimeError::Cancelled,
            disposition: MachineDisposition::Unavailable,
        };
        let error = PreparedRuntimeError::Run(ExecutionError::Runtime(failure.clone()));
        assert_eq!(error.kind(), PreparedFailureKind::Integrity);
        assert!(matches!(
            error,
            PreparedRuntimeError::Run(ExecutionError::Runtime(retained)) if retained == failure
        ));
    }

    #[test]
    fn compiled_language_and_cancellation_are_not_integrity_failures() {
        for (cause, expected) in [
            (RuntimeError::Cancelled, PreparedFailureKind::Cancelled),
            (RuntimeError::HeapOverflow, PreparedFailureKind::Language),
            (RuntimeError::DivisionByZero, PreparedFailureKind::Language),
        ] {
            let error = PreparedRuntimeError::Run(ExecutionError::Runtime(MachineFailure {
                cause,
                disposition: MachineDisposition::Reusable,
            }));
            assert_eq!(error.kind(), expected);
        }
    }

    // ---- S4/G2: `link_program`'s identity/generation-linked import
    // contract and `PreparedMachine::install_program` verification.
    //
    // `PreparedEngine` only ever runs a turn's settled
    // scaffold (`run_settled`); it exposes no general-purpose entry call, so
    // it cannot force an arbitrary CAF the way these tests need to flip a
    // binding from unevaluated to evaluated. What is under test here is
    // `link_program`'s contract check itself (stale generation, missing
    // import, `required_evaluated` against live handle state) plus
    // `PreparedMachine::install_program`'s import verification --
    // exactly the mechanism `PreparedEngine::install` owns one layer up (and
    // which `tidepool/runtime/tests/prepared_turn.rs`'s `notebook_turns`
    // exercises end to end on the happy path). Driving `PreparedMachine`
    // directly here isolates the contract from turn orchestration.
    //
    fn producer_identity() -> SymbolIdentity {
        testing::identity("S4Session", "producer")
    }

    /// A memoized CAF returning `Field(99)`: unevaluated until first run,
    /// then an updated indirection to an evaluated constructor.
    fn producer_program() -> PreparedProgram {
        testing::prepare(producer_wire()).expect("producer fixture")
    }

    #[test]
    fn pressure_tracks_storage_and_scan_costs_independently() {
        // A small retained value can sit on top of a large support library.
        let live = CollectionPressure {
            programs: 3200,
            descriptor_rows: 8885,
            old_arenas: 1,
            arena_bytes: 64,
            used_arena_bytes: 64,
            external_bytes: 100,
            instance_bytes: 2 * 1024 * 1024,
        };
        let baseline = CollectionBaseline {
            completed: 1,
            survivors: live,
        };
        assert_eq!(CollectionBaseline::default().live_bytes(), None);
        assert_eq!(baseline.live_bytes(), Some(live.used_arena_bytes));
        let trigger = |current| baseline.check(current).trigger;
        // Compaction can finish before the final nursery collection is
        // interrupted. Smaller arenas are not new pressure, and the previous
        // successful baseline still applies to the other resources.
        let compacted = CollectionPressure {
            old_arenas: 0,
            arena_bytes: 0,
            used_arena_bytes: 0,
            ..live
        };
        assert_eq!(trigger(compacted), None);
        assert_eq!(
            trigger(CollectionPressure {
                programs: live.programs + 32,
                ..compacted
            }),
            Some(CollectionTrigger::ProgramCount)
        );
        for n in 0..=32 {
            let tiny = CollectionPressure {
                programs: live.programs + n,
                descriptor_rows: live.descriptor_rows + n * 7,
                arena_bytes: live.arena_bytes + n * 16,
                instance_bytes: live.instance_bytes + n * 128,
                ..live
            };
            assert_eq!(
                trigger(tiny),
                (n == 32).then_some(CollectionTrigger::ProgramCount)
            );
            assert_eq!(
                trigger(CollectionPressure {
                    old_arenas: 1 + n,
                    ..live
                }),
                (n == 32).then_some(CollectionTrigger::ArenaCount)
            );
        }
        assert_eq!(
            trigger(CollectionPressure {
                programs: 3204,
                descriptor_rows: 8885 + 555,
                ..live
            }),
            None
        );
        assert_eq!(
            trigger(CollectionPressure {
                programs: 3204,
                descriptor_rows: 8885 + 556,
                ..live
            }),
            Some(CollectionTrigger::DescriptorCount)
        );
        let almost = CollectionPressure {
            instance_bytes: live.instance_bytes + 512 * 1024,
            external_bytes: live.external_bytes + 512 * 1024 - 1,
            ..live
        };
        assert_eq!(trigger(almost), None);
        assert_eq!(
            trigger(CollectionPressure {
                arena_bytes: 65,
                ..almost
            }),
            Some(CollectionTrigger::Storage)
        );
        assert_eq!(
            CollectionBaseline::default()
                .check(CollectionPressure {
                    arena_bytes: 1024 * 1024,
                    ..Default::default()
                })
                .trigger,
            Some(CollectionTrigger::Storage)
        );
    }

    #[test]
    fn parcel_pressure_collects_released_storage_without_new_installations() {
        let (mut sender, _) = PreparedEngine::bootstrap(producer_program()).unwrap();
        let large = sender
            .machine
            .managed_builder(|mut builder| {
                let bytes = builder.bytes(&vec![37; 1024 * 1024])?;
                builder.finish(RealmId::ROOT, bytes)
            })
            .unwrap();
        let mut send = || sender.export_parcel(large.raw()).unwrap();
        let (mut receiver, _) = PreparedEngine::bootstrap(producer_program()).unwrap();
        let initial = receiver.machine.collection_pressure();
        let first = receiver.import_parcel(send(), RealmId::ROOT).unwrap();
        let pressure = receiver.machine.collection_pressure();
        assert_eq!(pressure.programs, initial.programs);
        assert!(pressure.external_bytes >= 1024 * 1024);
        assert!(pressure.arena_bytes < 1024);
        assert_eq!(receiver.heap_stats().gc_count, 0);
        assert!(receiver.discard_handle(first));

        let second = receiver.import_parcel(send(), RealmId::ROOT).unwrap();
        assert_eq!(receiver.heap_stats().gc_count, 1);
        assert_eq!(receiver.machine.collection_pressure(), pressure);
        assert!(receiver.export_parcel(second).is_ok());
        assert!(receiver.discard_handle(second));
        receiver.quiesce_and_collect_now().unwrap();
        assert_eq!(receiver.machine.collection_pressure(), initial);
    }

    #[test]
    fn shared_image_instances_collect_against_surviving_installations() {
        let source = producer_program();
        let (mut engine, first) = PreparedEngine::bootstrap_shared(
            source.clone(),
            RunOptions::default().nursery_bytes,
            Some(Arc::new(ImageRegistry::new())),
        )
        .unwrap();
        let install = |engine: &mut PreparedEngine| {
            engine
                .install(
                    source.clone(),
                    &BindingTable::new(),
                    &BindingIndex::new(),
                    &|_| None,
                )
                .unwrap()
        };

        let mut live = vec![first];
        for _ in 1..128 {
            live.push(install(&mut engine));
        }
        assert_eq!(engine.residency().programs, live.len());
        assert_eq!(
            engine.quiesce_and_collect().unwrap(),
            MajorCollectionOutcome::Collected
        );
        let retained = engine.residency();
        assert_eq!(retained.programs, live.len());
        for n in 1..=32 {
            let temporary = install(&mut engine);
            assert!(engine.unpin(temporary));
            assert_eq!(engine.residency().programs, retained.programs + n);
            match engine.quiesce_and_collect().unwrap() {
                MajorCollectionOutcome::Collected => {
                    assert!(
                        n > 4,
                        "four small instances should not rescan 128 survivors"
                    );
                    break;
                }
                MajorCollectionOutcome::NotDue => assert!(n < 32),
                MajorCollectionOutcome::NotQuiescent => panic!("no execution in progress"),
            }
        }
        assert_eq!(engine.residency(), retained);
        assert_eq!(engine.heap_stats().gc_count, 2);

        for id in live {
            assert!(engine.unpin(id));
        }
        engine.quiesce_and_collect_now().unwrap();
        assert_eq!(engine.residency().programs, 0);
        for n in 1..=4 {
            let temporary = install(&mut engine);
            assert!(engine.unpin(temporary));
            let expected = if n < 4 {
                MajorCollectionOutcome::NotDue
            } else {
                MajorCollectionOutcome::Collected
            };
            assert_eq!(engine.quiesce_and_collect().unwrap(), expected);
        }
        assert_eq!(engine.residency().programs, 0);
    }

    #[test]
    fn current_heap_observation_distinguishes_uncollected_growth_and_collection() {
        let (mut engine, program) = PreparedEngine::bootstrap(producer_program()).unwrap();
        assert_eq!(engine.current_old_bytes(), 0);
        assert_eq!(engine.heap_stats().gc_count, 0);
        assert_eq!(
            engine.quiesce_and_collect().unwrap(),
            MajorCollectionOutcome::NotDue
        );
        let handle = engine
            .machine
            .managed_builder(|mut builder| {
                let root = builder.constructor(
                    DataConId(980),
                    [ManagedField::Scalar(99_u128.to_le_bytes())],
                )?;
                builder.finish(RealmId::ROOT, root)
            })
            .unwrap();
        assert!(engine.current_old_bytes() > 0);
        assert_eq!(
            engine.old_bytes(),
            0,
            "no collection has measured reachability yet"
        );
        assert_eq!(engine.heap_stats().gc_count, 0);
        assert_eq!(
            engine.quiesce_and_collect_now().unwrap(),
            MajorCollectionOutcome::Collected
        );
        assert_eq!(engine.current_old_bytes(), engine.old_bytes());
        assert_eq!(engine.heap_stats().gc_count, 1);
        assert!(engine.release(handle));
        assert!(engine.unpin(program));
        assert_eq!(
            engine.quiesce_and_collect_now().unwrap(),
            MajorCollectionOutcome::Collected
        );
        assert_eq!(engine.current_old_bytes(), 0);
        assert_eq!(engine.old_bytes(), 0);
        assert_eq!(engine.heap_stats().gc_count, 2);
    }

    pub(in crate::session) fn producer_wire() -> tidepool_repr::execution_schema::WireProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(mount_constructor(
            "S4Session",
            "Field",
            "S4Session",
            "Field",
            980,
            1,
            1,
            vec![RuntimeRep::Int(64)],
        ));
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 99_i64.to_be_bytes().to_vec(),
            })],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = producer_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        wire
    }

    pub(in crate::session) fn rooted_publication_fixture(
        state: &mut super::super::PersistentSession,
        name: &str,
        generation: u64,
    ) -> BindingEntry {
        rooted_program_fixture(state, name, generation, producer_program())
    }

    pub(in crate::session) fn evaluated_publication_fixture(
        state: &mut super::super::PersistentSession,
        name: &str,
        generation: u64,
    ) -> BindingEntry {
        let mut binding = rooted_publication_fixture(state, name, generation);
        let engine = state.prepared_mut().unwrap();
        let program = engine
            .machine
            .owner_of_handle(binding.value.handle)
            .unwrap();
        let result = engine
            .machine
            .run_entry_retained(program, ValueId(0), &[], SETTLE_CALL, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(handle)] = result.values.as_slice() else {
            panic!("computed managed result")
        };
        let handle = *handle;
        assert!(engine.release(binding.value.handle));
        assert!(engine.adopt(handle));
        binding.value = BoundValue {
            handle,
            identity: binding.value.identity,
        };
        binding
    }

    pub(in crate::session) fn retain_fixture_top(
        state: &mut super::super::PersistentSession,
        program: ProgramId,
        top: ValueId,
    ) -> PreparedHandle {
        state
            .require_prepared()
            .unwrap()
            .machine
            .retain_top(program, top)
            .unwrap()
    }

    pub(in crate::session) fn rooted_program_fixture(
        state: &mut super::super::PersistentSession,
        name: &str,
        generation: u64,
        producer: PreparedProgram,
    ) -> BindingEntry {
        let top = producer.entry();
        let program = state
            .install_prepared(producer, None)
            .expect("install fixed producer");
        let engine = state.prepared_mut().expect("installed fixture machine");
        let handle = engine
            .machine
            .retain_top(program, top)
            .expect("retain fixture top");
        assert!(engine.adopt(handle));
        BindingEntry {
            name: tidepool_repr::BindingName(name.into()),
            id: SessionVarId::from_extract(generation),
            module: SessionModule::val(tidepool_repr::Generation(generation)),
            value: BoundValue {
                handle,
                identity: producer_identity(),
            },
            type_display: None,
            defining_expr: None,
            scope: tidepool_codegen::scope::ScopeId::ROOT,
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn small_stack_resume_preserves_frame_and_answer_custody_for_normal_thread_retry() {
        for borrowed in [false, true] {
            let (mut engine, program, parked) = park_json_fixture_request(
                Some(ConstructorReply::Static(TypeNodeId(0))),
                8,
                serde_json::Value::Null,
            );
            let id = parked.unwrap().id;
            let answer = engine
                .build_host_value(
                    RealmId::ROOT,
                    &HaskellValue::Con(DataConId(105), vec![]),
                    &json_mount_table(),
                )
                .unwrap();
            let before_roots = engine.persistent_roots_count();
            engine.machine.quiesce().unwrap();
            let mut engine = std::thread::Builder::new()
                .stack_size(64 * 1024)
                .spawn(move || {
                    let refused = if borrowed {
                        engine.resume_with_handle(id, answer.raw())
                    } else {
                        engine.resume_parked(id, answer)
                    };
                    assert!(matches!(
                        refused,
                        Err(PreparedRuntimeError::Run(ExecutionError::Runtime(
                            tidepool_codegen::machine_state::MachineFailure {
                                cause: tidepool_codegen::host_fns::RuntimeError::StackOverflow,
                                disposition:
                                    tidepool_codegen::machine_state::MachineDisposition::Reusable,
                            }
                        )))
                    ));
                    assert_eq!(engine.parked_count(), 1);
                    assert_eq!(engine.prepared_handle_of(answer.raw()).is_some(), borrowed);
                    assert_eq!(
                        engine.persistent_roots_count(),
                        before_roots - usize::from(!borrowed)
                    );
                    engine.machine.quiesce().unwrap();
                    engine
                })
                .unwrap()
                .join()
                .unwrap();
            let retry = if borrowed {
                answer
            } else {
                engine
                    .build_host_value(
                        RealmId::ROOT,
                        &HaskellValue::Con(DataConId(105), vec![]),
                        &json_mount_table(),
                    )
                    .unwrap()
            };
            let resumed = if borrowed {
                engine.resume_with_handle(id, retry.raw())
            } else {
                engine.resume_parked(id, retry)
            }
            .unwrap();
            let PreparedSettlement::Done { value } = resumed.settlement else {
                panic!("resume returns Done answer")
            };
            let HaskellValue::Con(identity, ref fields) =
                engine.machine.observe_handle(program, value, 100).unwrap()
            else {
                panic!("resumed answer is a Null constructor")
            };
            assert_eq!(identity, DataConId(105));
            assert!(fields.is_empty());
            assert_eq!(engine.parked_count(), 0);
            if borrowed {
                assert!(engine.release(answer));
            }
            assert!(engine.release(value));
            assert_eq!(engine.handle_count(), 0);
            assert_eq!(engine.stowed_roots_count(), 0);
            assert_eq!(engine.residency().root_cells, 0);
            assert!(engine.unpin(program));
            engine.quiesce_and_collect_now().unwrap();
            assert_eq!(engine.residency().root_cells, 0);
            assert_eq!(engine.residency().programs, 0);
        }
    }

    #[test]
    fn root_views_are_reborrowed_after_quiescent_engine_thread_transfer() {
        let prepared = producer_program();
        let top = prepared.entry();
        let (mut engine, program) = PreparedEngine::bootstrap(prepared).unwrap();
        let handle = engine.machine.retain_top(program, top).unwrap();
        let address = engine.handle_slot(handle.raw()).unwrap().addr() as usize;
        engine.machine.quiesce().unwrap();
        // PreparedEngine owns the production quiescent transfer boundary;
        // no readable RootRef or separate MachineState owner crosses it.
        let mut engine = std::thread::spawn(move || {
            assert_eq!(
                engine.handle_slot(handle.raw()).unwrap().addr() as usize,
                address
            );
            engine.quiesce_and_collect_now().unwrap();
            assert_eq!(
                engine.handle_slot(handle.raw()).unwrap().addr() as usize,
                address
            );
            let result = engine
                .machine
                .run_entry_retained(
                    program,
                    top,
                    &[],
                    PreparedCallOptions {
                        observation_budget: 100,
                        collect_before_observation: true,
                    },
                    RealmId::ROOT,
                )
                .unwrap();
            let [PreparedResult::Managed(returned)] = result.values.as_slice() else {
                panic!("native producer returns one managed Field value")
            };
            assert_eq!(
                engine.handle_slot(handle.raw()).unwrap().addr() as usize,
                address
            );
            let CodegenPreparedOuter::Constructor { identity, fields } = engine
                .machine
                .inspect_outer(*returned, RealmId::ROOT)
                .unwrap();
            assert_eq!(identity, tidepool_repr::DataConId(980));
            assert!(matches!(fields.as_slice(), [PreparedResult::Scalar(99)]));
            assert!(engine.release(*returned));
            assert!(engine.release(handle));
            assert!(engine.handle_slot(handle.raw()).is_none());
            engine.machine.quiesce().unwrap();
            engine
        })
        .join()
        .unwrap();
        assert_eq!(engine.handle_count(), 0);
        assert_eq!(engine.parked_count(), 0);
        assert_eq!(engine.stowed_roots_count(), 0);
        assert_eq!(engine.residency().root_cells, 0);
        assert!(engine.handle_slot(handle.raw()).is_none());
        assert!(!engine.release(handle));
        assert!(engine.unpin(program));
        engine.quiesce_and_collect_now().unwrap();
        assert_eq!(engine.residency().root_cells, 0);
        assert_eq!(engine.residency().programs, 0);
    }

    #[test]
    fn shared_handle_custody_survives_capture_and_distinct_handle_retirement() {
        use tidepool_repr::{BindingName, Generation, SessionModule};

        for capture_first in [false, true] {
            let mut state = super::super::PersistentSession::new(None, 64 * 1024);
            let original_owner = state.mint_isolated_scope_with_lease().unwrap();
            let sibling_owner = state.mint_isolated_scope_with_lease().unwrap();
            let distinct_owner = state.mint_isolated_scope_with_lease().unwrap();
            let original_scope = original_owner.scope();
            let sibling_scope = sibling_owner.scope();
            let distinct_scope = distinct_owner.scope();
            let (original_id, handle, distinct) = super::super::admission::native_source_action(
                &mut state,
                &original_owner,
                |state| {
                    let original = evaluated_publication_fixture(state, "original", 901);
                    let original_id = original.id;
                    let handle = original.value.handle;
                    let shared_value = original.value.clone();
                    let distinct = state
                        .prepared_mut()
                        .unwrap()
                        .retain_handle_value(handle, RealmId::ROOT)
                        .unwrap();
                    assert_ne!(handle.raw(), distinct.raw());
                    {
                        let engine = state.prepared_mut().unwrap();
                        // Independent handles keep independent cells for one object.
                        let first = engine.handle_slot(handle.raw()).unwrap();
                        let second = engine.handle_slot(distinct.raw()).unwrap();
                        assert_ne!(first.addr(), second.addr());
                        assert_eq!(first.current(), second.current());
                    }
                    state.bind_in(original_scope, original).unwrap();
                    state
                        .bind_in(
                            distinct_scope,
                            BindingEntry {
                                name: BindingName("distinct".into()),
                                id: SessionVarId::from_extract(902),
                                module: SessionModule::val(Generation(902)),
                                value: BoundValue {
                                    handle: distinct,
                                    identity: shared_value.identity.clone(),
                                },
                                type_display: None,
                                defining_expr: None,
                                scope: distinct_scope,
                            },
                        )
                        .unwrap();
                    let mut sibling_value = shared_value;
                    sibling_value.identity.occurrence = "sibling".into();
                    state
                        .bind_in(
                            sibling_scope,
                            BindingEntry {
                                name: BindingName("sibling".into()),
                                id: SessionVarId::from_extract(905),
                                module: SessionModule::val(Generation(905)),
                                value: sibling_value,
                                type_display: None,
                                defining_expr: None,
                                scope: sibling_scope,
                            },
                        )
                        .unwrap();
                    (original_id, handle, distinct)
                },
            );
            let capture = state.fork_scope(original_scope).unwrap();
            let roots = state.persistent_roots_count();
            assert_eq!(state.value_handle_count(), 2);
            assert_eq!(state.retire_scope(original_scope).roots_released, 0);
            assert_eq!(
                state.resolve_in(capture, "original").unwrap().id,
                original_id
            );
            assert_eq!(state.retire_scope(distinct_scope).roots_released, 1);
            assert!(state
                .prepared()
                .unwrap()
                .prepared_handle_of(distinct.raw())
                .is_none());
            assert_eq!(state.persistent_roots_count(), roots - 1);
            let order = if capture_first {
                [capture, sibling_scope]
            } else {
                [sibling_scope, capture]
            };
            assert_eq!(state.retire_scope(order[0]).roots_released, 0);
            {
                let engine = state.prepared_mut().unwrap();
                engine.quiesce_and_collect_now().unwrap();
                let CodegenPreparedOuter::Constructor { identity, fields } = engine
                    .machine
                    .inspect_outer(handle, RealmId::ROOT)
                    .expect("surviving binding or frozen capture retains the original value");
                assert_eq!(identity, tidepool_repr::DataConId(980));
                assert!(matches!(fields.as_slice(), [PreparedResult::Scalar(99)]));
            }
            assert_eq!(state.value_handle_count(), 1);
            // Major collection may independently retire the producer's root
            // block once only its shared constructor remains reachable.
            let roots_after_collection = state.persistent_roots_count();
            assert_eq!(state.retire_scope(order[1]).roots_released, 1);
            assert_eq!(state.value_handle_count(), 0);
            assert_eq!(state.persistent_roots_count(), roots_after_collection - 1);
            let engine = state.prepared_mut().unwrap();
            assert!(engine.prepared_handle_of(handle.raw()).is_none());
            assert!(matches!(
                engine.retain_handle_value(handle, RealmId::ROOT),
                Err(PreparedRuntimeError::Run(
                    ExecutionError::UnknownPreparedHandle
                ))
            ));
            // A later admission cannot revive the stale handle identity.
            let fresh_owner = state.mint_isolated_scope_with_lease().unwrap();
            let fresh_scope = fresh_owner.scope();
            super::super::admission::native_source_action(&mut state, &fresh_owner, |state| {
                let fresh = evaluated_publication_fixture(state, "fresh", 904);
                assert_ne!(fresh.value.handle.raw(), handle.raw());
                state.bind_in(fresh_scope, fresh).unwrap();
            });
            assert!(state
                .prepared()
                .unwrap()
                .prepared_handle_of(handle.raw())
                .is_none());
            assert_eq!(state.retire_scope(fresh_scope).roots_released, 1);
            assert_eq!(state.value_handle_count(), 0);
        }
    }

    /// A program whose only entry returns its one imported global. The
    /// declaration carries the producer top's own `[] -> LiftedRef` entry
    /// signature, so linking also exercises the exported-signature check.
    fn consumer_program(
        required_evaluated: bool,
        required_generation: Option<u64>,
    ) -> PreparedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = vec![GlobalDecl {
            identity: producer_identity(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: Some(SignatureId(0)),
            required_evaluated,
            required_generation,
        }];
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 0,
        };
        testing::prepare(wire).expect("consumer fixture")
    }

    /// Bootstrap a machine from `producer_program()`, returning it alongside
    /// the producer's own program id and its one top's [`ValueId`] -- the
    /// same shape [`PreparedEngine::bootstrap`] returns, minus the
    /// [`ProgramFacts`] bookkeeping this test module drives by hand.
    fn producer_machine() -> (PreparedMachine<'static>, ProgramId, ValueId) {
        let prepared = producer_program();
        let top = prepared.entry();
        let linked = link_program(prepared, &MachineImports::default()).expect("producer links");
        let compiled = CompiledProgram::compile(&linked).expect("producer compiles");
        let (machine, program) = PreparedMachine::new(
            compiled,
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("producer installs");
        (machine, program, top)
    }

    /// Link and install `prepared` against exactly the imports named,
    /// exactly [`PreparedEngine::install`]'s own link-then-compile-then-
    /// install sequence, minus the identity-resolution and [`ProgramFacts`]
    /// bookkeeping this test module either drives by hand or does not need.
    fn install_importing(
        machine: &mut PreparedMachine<'static>,
        prepared: PreparedProgram,
        imports: &[(SymbolIdentity, PreparedHandle, ImportedValue)],
    ) -> Result<ProgramId, PreparedRuntimeError> {
        let mut values = MachineImports::default();
        let mut bindings = ImportBindings::new();
        for (identity, handle, imported) in imports {
            values.values.insert(identity.clone(), imported.clone());
            bindings.insert(identity.clone(), *handle);
        }
        let linked = link_program(prepared, &values)?;
        let compiled = machine
            .compile_for_install(&linked)
            .map_err(PreparedRuntimeError::Compile)?;
        machine
            .install_program(compiled, bindings)
            .map_err(PreparedRuntimeError::Install)
    }

    /// The [`ImportedValue`] `link_program` checks a declared import
    /// against, read from `handle`'s live state under `generation` -- the
    /// same facts [`PreparedEngine::install`] assembles per import before
    /// linking.
    fn imported_value_of(
        machine: &PreparedMachine<'static>,
        identity: &SymbolIdentity,
        handle: PreparedHandle,
        generation: u64,
    ) -> ImportedValue {
        ImportedValue {
            identity: identity.clone(),
            rep: handle.rep(),
            entry_signature: Some(Signature {
                arguments: vec![],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            }),
            evaluated: machine.handle_is_evaluated(handle).expect("handle is live"),
            generation,
        }
    }

    /// [`consumer_program`] declares its import with `entry_signature:
    /// Some(_)`, matching how [`install_importing`]'s hand-built
    /// [`ImportedValue`]s model a callable import. A real session
    /// value resolved through [`resolve_prepared_import`] never carries an
    /// entry signature (see [`PreparedEngine::resolve_imports`]), so a
    /// split-install test exercising that real path needs its own
    /// plain-import consumer, otherwise every install (single-checkout
    /// included) is refused by `link_program`'s `wrong_entry` check.
    fn plain_import_consumer_program(
        required_evaluated: bool,
        required_generation: Option<u64>,
    ) -> PreparedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = vec![GlobalDecl {
            identity: producer_identity(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated,
            required_generation,
        }];
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 0,
        };
        testing::prepare(wire).expect("plain-import consumer fixture")
    }

    /// A bootstrapped [`PreparedEngine`] whose producer top is bound into a
    /// real `BindingTable`/`BindingIndex` pair under `producer_identity()`
    /// at generation 1 -- the same shape [`PreparedEngine::install`]'s
    /// `resolve_imports` reads through [`resolve_prepared_import`], built
    /// the way `ResidentSession::bind_prepared` builds one (`adopt` then a
    /// `BindingEntry`), so an install against it exercises the same
    /// import-resolution path a live turn does, not the hand-assembled
    /// `MachineImports` `install_importing` uses.
    fn engine_with_bound_producer(
        registry: Option<Arc<ImageRegistry>>,
    ) -> (
        PreparedEngine,
        ProgramId,
        ValueId,
        BindingTable,
        BindingIndex,
    ) {
        let prepared = producer_program();
        let top = prepared.entry();
        let (mut engine, first) = PreparedEngine::bootstrap_shared(
            prepared,
            RunOptions::default().nursery_bytes,
            registry,
        )
        .expect("producer bootstraps");
        let handle = engine
            .machine
            .retain_top(first, top)
            .expect("producer top binds");
        assert!(engine.adopt(handle));
        let entry = BindingEntry {
            name: tidepool_repr::BindingName("producer".into()),
            id: SessionVarId::from_extract(1),
            module: SessionModule::val(tidepool_repr::Generation(1)),
            value: BoundValue {
                handle,
                identity: producer_identity(),
            },
            type_display: None,
            defining_expr: None,
            scope: tidepool_codegen::scope::ScopeId::ROOT,
        };
        let mut index = BindingIndex::new();
        index.on_bind(&entry);
        let mut bindings = BindingTable::new();
        bindings.bind(entry).unwrap();
        (engine, first, top, bindings, index)
    }

    #[test]
    fn raw_install_preserves_imported_unknown_and_refuses_unpaired_bindings() {
        use tidepool_repr::{BindingName, Generation, SessionModule};
        let mut wire = producer_wire();
        wire.types = testing::closed_type_graph(
            testing::identity("RawSource", "Reply"),
            tidepool_repr::type_graph::DeclarationForm::Text,
        );
        wire.sites.push(SiteRow {
            site: 17,
            origin: "RawSource.hs:1".into(),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(0),
            inputs: vec![],
        });
        {
            let (mut engine, producer) = PreparedEngine::bootstrap_shared(
                testing::prepare(wire.clone()).unwrap(),
                64 * 1024,
                None,
            )
            .unwrap();
            let expected = engine.installed_program_sources(producer).clone();
            let handle = engine.machine.retain_top(producer, ValueId(0)).unwrap();
            assert!(engine.adopt(handle));
            let entry = BindingEntry {
                name: BindingName("producer".into()),
                id: SessionVarId::from_extract(1),
                module: SessionModule::val(Generation(1)),
                value: BoundValue {
                    handle,
                    identity: producer_identity(),
                },
                type_display: None,
                defining_expr: None,
                scope: tidepool_codegen::scope::ScopeId::ROOT,
            };
            let mut index = BindingIndex::new();
            index.on_bind(&entry);
            let mut bindings = BindingTable::new();
            bindings.bind(entry).unwrap();
            let target = plain_import_consumer_program(false, Some(1));
            assert!(target.sites().is_empty());
            let wrapper = engine
                .install(target, &bindings, &index, &|entry| {
                    (entry.id == SessionVarId::from_extract(1) && entry.value.handle == handle)
                        .then(|| expected.clone())
                })
                .unwrap();
            assert!(!expected.same_selected_acquisitions(&NativeSourceCustody::default()));
            assert!(
                engine
                    .installed_program_sources(wrapper)
                    .same_selected_acquisitions(&expected),
                "site-free wrapper retains the actual producer's Unknown contribution"
            );
        }
        let mut state = super::super::PersistentSession::new(None, 64 * 1024);
        let source = state.mint_isolated_scope_with_lease().unwrap();
        let settled = state.with_source_compiler_transaction(
            source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |state, _| {
                let producer = state
                    .install_prepared(testing::prepare(wire).unwrap(), None)
                    .unwrap();
                let engine = state.prepared_mut().unwrap();
                let expected = engine.installed_program_sources(producer).clone();
                assert!(
                    !expected.same_selected_acquisitions(&NativeSourceCustody::default()),
                    "actual producer contributes an unknown site"
                );
                let handle = engine.machine.retain_top(producer, ValueId(0)).unwrap();
                assert!(engine.adopt(handle));
                let binding = |id, generation, handle| BindingEntry {
                    name: BindingName("producer".into()),
                    id: SessionVarId::from_extract(id),
                    module: SessionModule::val(Generation(generation)),
                    value: BoundValue {
                        handle,
                        identity: producer_identity(),
                    },
                    type_display: None,
                    defining_expr: None,
                    scope: tidepool_codegen::scope::ScopeId::ROOT,
                };
                state.bind(binding(1, 1, handle)).unwrap();
                let before = state.prepared().unwrap().residency();
                assert!(matches!(
                    state.install_prepared(plain_import_consumer_program(false, Some(1)), None),
                    Err(PreparedRuntimeError::MissingRetainedSource { id }) if id == SessionVarId::from_extract(1)
                ));
                assert_eq!(state.prepared().unwrap().residency(), before);
                let engine = state.prepared_mut().unwrap();
                let alias = engine.retain_handle_value(handle, RealmId::ROOT).unwrap();
                assert!(engine.adopt(alias));
                state.bind(binding(2, 2, alias)).unwrap();
                let before = state.prepared().unwrap().residency();
                assert!(
                    matches!(
                        state.install_prepared_with_sources(
                            plain_import_consumer_program(false, Some(2)), None,
                        ),
                        Err(PreparedRuntimeError::MissingRetainedSource { id }) if id == SessionVarId::from_extract(2)
                    ),
                    "new binding cannot borrow another binding's retained source pair"
                );
                assert_eq!(state.prepared().unwrap().residency(), before);
            },
        )
        .unwrap();
        assert!(matches!(
            settled.close(),
            crate::CompilerTransactionClose::NotStarted
        ));
    }

    #[test]
    fn native_install_refusal_retains_stage_on_shared_and_owned_images() {
        for shared in [false, true] {
            let (mut engine, first, _, bindings, index) =
                engine_with_bound_producer(shared.then(Arc::default));
            let (mut foreign, foreign_program, foreign_top) = producer_machine();
            let foreign_handle = foreign.retain_top(foreign_program, foreign_top).unwrap();
            let source = engine.installed_program_sources(first).clone();
            let prepared = plain_import_consumer_program(false, Some(1));
            let (values, mut imports, _) = engine
                .resolve_imports(&prepared, &bindings, &index, &|_| Some(source.clone()))
                .unwrap();
            imports.insert(producer_identity(), foreign_handle);
            let linked = link_program(prepared, &values).unwrap();
            let before = engine.residency();
            let error = engine.compile_and_install(linked, imports).err().unwrap();
            assert!(matches!(
                error,
                PreparedRuntimeError::Install(ExecutionError::UnknownPreparedHandle)
            ));
            assert_eq!(error.stage(), PreparedFailureStage::Install);
            assert_eq!(error.kind(), PreparedFailureKind::Rejected);
            assert_eq!(engine.residency(), before);

            let run_error = engine
                .run_settled(first, RealmId::ROOT)
                .err()
                .expect("ordinary producer has no settled scaffold");
            assert!(matches!(
                run_error,
                PreparedRuntimeError::UnsettledEntry { program, .. } if program == first
            ));
            assert_eq!(run_error.stage(), PreparedFailureStage::Run);
            assert_eq!(engine.residency(), before);
            engine
                .install(
                    plain_import_consumer_program(false, Some(1)),
                    &bindings,
                    &index,
                    &|_| Some(source.clone()),
                )
                .unwrap();
            assert!(foreign.release(foreign_handle));
        }
    }

    #[test]
    fn bind_install_run_reads_the_bound_top_by_generation() {
        let (mut machine, first, top) = producer_machine();
        // Force the CAF once so it is an evaluated (updated) constructor.
        machine
            .run_entry(
                first,
                top,
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("producer entry runs");
        let handle = machine.retain_top(first, top).expect("producer top binds");
        let identity = producer_identity();
        let imported = imported_value_of(&machine, &identity, handle, 1);
        let consumer = install_importing(
            &mut machine,
            consumer_program(true, Some(1)),
            &[(identity, handle, imported)],
        )
        .expect("consumer links against generation 1 and installs");
        assert_ne!(consumer, first);

        let read = machine
            .run_entry_retained(
                consumer,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("consumer reads its import through the slot");
        let mut values = read.values;
        let PreparedResult::Managed(value) = values.remove(0) else {
            panic!("consumer must return the imported managed value");
        };
        let CodegenPreparedOuter::Constructor { identity, fields } = machine
            .inspect_outer(value, RealmId::ROOT)
            .expect("imported value inspects through the shared machine");
        assert_eq!(identity, tidepool_repr::DataConId(980));
        assert!(matches!(fields.as_slice(), [PreparedResult::Scalar(99)]));
        assert!(machine.release(value));
    }

    #[test]
    fn stale_generation_is_refused_by_link_before_any_install_side_effect() {
        let (mut machine, first, top) = producer_machine();
        let handle = machine
            .retain_top(first, top)
            .expect("producer top binds unevaluated");
        let identity = producer_identity();
        let imported = imported_value_of(&machine, &identity, handle, 1);
        let handles_before = machine.handle_count();
        let error = install_importing(
            &mut machine,
            consumer_program(false, Some(7)),
            &[(identity.clone(), handle, imported.clone())],
        )
        .expect_err("a consumer linked against generation 7 must not install");
        assert!(
            matches!(&error, PreparedRuntimeError::Link(link) if matches!(**link, LinkError::ImportContract(_))),
            "expected ImportContract, got {error:?}"
        );
        assert_eq!(error.kind(), PreparedFailureKind::Rejected);
        assert_eq!(machine.handle_count(), handles_before);
        // The same producer binding still installs a correctly-linked
        // consumer -- the refused link left the machine installable.
        let mut imported_at_1 = imported;
        imported_at_1.generation = 1;
        install_importing(
            &mut machine,
            consumer_program(false, Some(1)),
            &[(identity, handle, imported_at_1)],
        )
        .expect("the refused link left the machine installable");
    }

    #[test]
    fn missing_import_is_refused_by_link() {
        let (mut machine, _first, _top) = producer_machine();
        let error = install_importing(&mut machine, consumer_program(false, None), &[])
            .expect_err("a declared global with no binding must not install");
        assert!(
            matches!(&error, PreparedRuntimeError::Link(link) if matches!(**link, LinkError::MissingImport(_))),
            "expected MissingImport, got {error:?}"
        );
    }

    #[test]
    fn required_evaluated_is_checked_against_the_live_value() {
        let (mut machine, first, top) = producer_machine();
        let handle = machine
            .retain_top(first, top)
            .expect("the unforced CAF binds");
        let identity = producer_identity();
        let unforced = imported_value_of(&machine, &identity, handle, 1);
        assert!(!unforced.evaluated, "the CAF has not been forced yet");
        let error = install_importing(
            &mut machine,
            consumer_program(true, Some(1)),
            &[(identity.clone(), handle, unforced)],
        )
        .expect_err("an unforced thunk does not satisfy required_evaluated");
        assert!(
            matches!(&error, PreparedRuntimeError::Link(link) if matches!(**link, LinkError::ImportContract(_))),
            "expected ImportContract, got {error:?}"
        );
        machine
            .run_entry(
                first,
                top,
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("forcing the CAF updates the bound top in place");
        let forced = imported_value_of(&machine, &identity, handle, 1);
        assert!(forced.evaluated, "the CAF is now forced");
        install_importing(
            &mut machine,
            consumer_program(true, Some(1)),
            &[(identity, handle, forced)],
        )
        .expect("the same binding now satisfies required_evaluated");
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "test fixture builder; each argument is an independent field of the constructor \
                  under test, not a natural grouping"
    )]
    fn mount_constructor(
        module: &str,
        occurrence: &str,
        family_module: &str,
        family_occurrence: &str,
        id: u64,
        tag: u32,
        family_size: u32,
        fields: Vec<RuntimeRep>,
    ) -> ConstructorDecl {
        let layout = StorageLayout::for_reps(&testing::target(), &fields)
            .expect("mount fixture field layout");
        let mut identity = testing::identity(module, occurrence);
        identity.namespace = "constructor".into();
        let mut family = testing::identity(family_module, family_occurrence);
        family.namespace = "type".into();
        ConstructorDecl {
            identity: testing::constructor_identity(identity, family),
            host_id: DataConId(id),
            result_rep: RuntimeRep::LiftedRef,
            tag,
            family_size,
            strict_fields: vec![true; fields.len()],
            field_reps: fields,
            layout: CheckedLayout {
                fields: layout
                    .fields()
                    .iter()
                    .map(|field| FieldLayout {
                        rep: field.rep(),
                        offset: field.offset(),
                    })
                    .collect(),
                alignment: layout.alignment(),
                payload_size: layout.payload_size(),
                root_mask: layout
                    .fields()
                    .iter()
                    .map(|field| {
                        matches!(field.rep(), RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef)
                    })
                    .collect(),
            },
        }
    }

    fn mount_table_row(constructor: &ConstructorDecl) -> DataCon {
        DataCon {
            identity: constructor.identity.clone(),
            id: constructor.host_id,
            name: constructor.identity.symbol.occurrence.clone(),
            tag: constructor.tag,
            rep_arity: constructor.field_reps.len() as u32,
            field_bangs: Vec::new(),
            qualified_name: Some(format!(
                "{}.{}",
                constructor.identity.symbol.module, constructor.identity.symbol.occurrence
            )),
            type_name: constructor.identity.family.symbol.occurrence.clone(),
        }
    }

    fn canonical_mount_value(value: &HaskellValue, output: &mut String) {
        match value {
            HaskellValue::Lit(Literal::LitByteArray(bytes)) => {
                output.push_str(&format!("B{bytes:?};"));
            }
            HaskellValue::Lit(literal) => output.push_str(&format!("L{literal:?};")),
            HaskellValue::ByteArray(bytes) => {
                output.push_str(&format!("B{:?};", *bytes.lock().expect("byte array lock")));
            }
            HaskellValue::Con(id, fields) => {
                output.push_str(&format!("C{}(", id.0));
                for field in fields {
                    canonical_mount_value(field, output);
                }
                output.push_str(");");
            }
        }
    }

    /// The whole family the JSON bridge emits, plus `BadText`: it deliberately
    /// has three scalar fields so its table row passes name/arity lookup but
    /// descriptor validation rejects it after the byte array was built.
    fn json_mount_program() -> PreparedProgram {
        json_mount_program_with_verb(false)
    }

    fn json_mount_program_with_verb(include_verb: bool) -> PreparedProgram {
        json_mount_program_with_replies(if include_verb {
            vec![(ConstructorId(0), ConstructorReply::Static(TypeNodeId(0)))]
        } else {
            vec![]
        })
    }

    fn json_mount_program_with_replies(
        replies: Vec<(ConstructorId, ConstructorReply)>,
    ) -> PreparedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors = vec![
            mount_constructor(
                "Fixture.Mount",
                "Unit",
                "Fixture.Mount",
                "Unit",
                1,
                1,
                1,
                vec![],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "Object",
                "Tidepool.Aeson.Value",
                "Value",
                100,
                1,
                6,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "Array",
                "Tidepool.Aeson.Value",
                "Value",
                101,
                2,
                6,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "String",
                "Tidepool.Aeson.Value",
                "Value",
                102,
                3,
                6,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "Number",
                "Tidepool.Aeson.Value",
                "Value",
                103,
                4,
                6,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "Bool",
                "Tidepool.Aeson.Value",
                "Value",
                104,
                5,
                6,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Aeson.Value",
                "Null",
                "Tidepool.Aeson.Value",
                "Value",
                105,
                6,
                6,
                vec![],
            ),
            mount_constructor(
                "Tidepool.Aeson.Scientific",
                "Scientific",
                "Tidepool.Aeson.Scientific",
                "Scientific",
                110,
                1,
                1,
                vec![RuntimeRep::LiftedRef, RuntimeRep::Int(64)],
            ),
            mount_constructor(
                "GHC.Num.Integer",
                "IS",
                "GHC.Num.Integer",
                "Integer",
                120,
                1,
                3,
                vec![RuntimeRep::Int(64)],
            ),
            mount_constructor(
                "GHC.Num.Integer",
                "IP",
                "GHC.Num.Integer",
                "Integer",
                121,
                2,
                3,
                vec![RuntimeRep::UnliftedRef],
            ),
            mount_constructor(
                "GHC.Num.Integer",
                "IN",
                "GHC.Num.Integer",
                "Integer",
                122,
                3,
                3,
                vec![RuntimeRep::UnliftedRef],
            ),
            mount_constructor("GHC.Types", "True", "GHC.Types", "Bool", 130, 2, 2, vec![]),
            mount_constructor("GHC.Types", "False", "GHC.Types", "Bool", 131, 1, 2, vec![]),
            mount_constructor(
                "Data.Map.Internal",
                "Bin",
                "Data.Map.Internal",
                "Map",
                140,
                1,
                2,
                vec![RuntimeRep::LiftedRef; 5],
            ),
            mount_constructor(
                "Data.Map.Internal",
                "Tip",
                "Data.Map.Internal",
                "Map",
                141,
                2,
                2,
                vec![],
            ),
            mount_constructor(
                "GHC.Types",
                "I#",
                "GHC.Types",
                "Int",
                150,
                1,
                1,
                vec![RuntimeRep::Int(64)],
            ),
            mount_constructor(
                "Data.Text.Internal",
                "Text",
                "Data.Text.Internal",
                "Text",
                160,
                1,
                1,
                vec![
                    RuntimeRep::UnliftedRef,
                    RuntimeRep::Int(64),
                    RuntimeRep::Int(64),
                ],
            ),
            mount_constructor(
                "GHC.Types",
                ":",
                "GHC.Types",
                "List",
                170,
                2,
                2,
                vec![RuntimeRep::LiftedRef; 2],
            ),
            mount_constructor("GHC.Types", "[]", "GHC.Types", "List", 171, 1, 2, vec![]),
            mount_constructor(
                "Fixture.Mount",
                "BadText",
                "Fixture.Mount",
                "BadText",
                900,
                1,
                1,
                vec![RuntimeRep::Int(64); 3],
            ),
            mount_constructor(
                "Tidepool.Internal.Resume",
                "Done",
                "Tidepool.Internal.Resume",
                "Settled",
                901,
                1,
                2,
                vec![RuntimeRep::LiftedRef],
            ),
            mount_constructor(
                "Tidepool.Internal.Resume",
                "Suspended",
                "Tidepool.Internal.Resume",
                "Settled",
                902,
                2,
                2,
                vec![RuntimeRep::LiftedRef; 2],
            ),
            mount_constructor(
                "Fixture.Mount",
                "Framed",
                "Fixture.Mount",
                "Framed",
                903,
                1,
                1,
                vec![RuntimeRep::Int(64), RuntimeRep::LiftedRef],
            ),
        ];
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        wire.signatures.push(Signature {
            arguments: vec![RuntimeRep::LiftedRef; 2],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.expressions.nodes.push(ExprFrame::Construct {
            constructor: ConstructorId(20),
            fields: vec![Atom::Ref(ValueRef::Local(ValueId(3)))],
        });
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", PREPARED_RESUME_TARGET),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Function {
                    signature: SignatureId(1),
                    parameters: vec![ValueId(2), ValueId(3)],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        let mut json_value_family = testing::identity("Tidepool.Aeson.Value", "Value");
        json_value_family.namespace = "type".into();
        let mut scalar_family = testing::identity("Fixture.Mount", "Int64");
        scalar_family.namespace = "type".into();
        let mut framed_family = testing::identity("Fixture.Mount", "Framed");
        framed_family.namespace = "type".into();
        let declaration = |identity, form| TypeNode::Declaration {
            identity: testing::type_identity(identity),
            parameters: vec![],
            form,
            restriction: SyntaxRestriction::None,
        };
        let mut nodes = vec![
            TypeNode::Root {
                domain: RootDomain::Closed,
                binders: vec![],
                rendered: "Value".into(),
            },
            TypeNode::Root {
                domain: RootDomain::Closed,
                binders: vec![],
                rendered: "Int#".into(),
            },
            TypeNode::Root {
                domain: RootDomain::Closed,
                binders: vec![],
                rendered: "Framed".into(),
            },
            declaration(json_value_family, DeclarationForm::Data),
            declaration(scalar_family, DeclarationForm::Scalar(RuntimeRep::Int(64))),
            declaration(framed_family, DeclarationForm::Data),
            TypeNode::NominalApplication,
            TypeNode::NominalApplication,
            TypeNode::NominalApplication,
        ];
        let mut edges = vec![
            (0, 6, TypeEdge::Body),
            (1, 7, TypeEdge::Body),
            (2, 8, TypeEdge::Body),
            (6, 3, TypeEdge::Head),
            (7, 4, TypeEdge::Head),
            (8, 5, TypeEdge::Head),
        ];
        for constructor in 1..=6 {
            let template = nodes.len() as u32;
            nodes.push(TypeNode::ConstructorTemplate {
                constructor: ConstructorId(constructor),
                identity: wire.constructors[constructor as usize].identity.clone(),
            });
            edges.push((
                3,
                template,
                TypeEdge::Constructor(wire.constructors[constructor as usize].tag),
            ));
            if constructor != 6 {
                edges.push((
                    template,
                    6,
                    TypeEdge::Field {
                        ordinal: 0,
                        source_rep: RuntimeRep::LiftedRef,
                    },
                ));
            }
        }
        let framed = nodes.len() as u32;
        nodes.push(TypeNode::ConstructorTemplate {
            constructor: ConstructorId(22),
            identity: wire.constructors[22].identity.clone(),
        });
        edges.extend([
            (5, framed, TypeEdge::Constructor(wire.constructors[22].tag)),
            (
                framed,
                7,
                TypeEdge::Field {
                    ordinal: 0,
                    source_rep: RuntimeRep::Int(64),
                },
            ),
            (
                framed,
                6,
                TypeEdge::Field {
                    ordinal: 1,
                    source_rep: RuntimeRep::LiftedRef,
                },
            ),
        ]);
        wire.types = prepared_data::type_graph(nodes, &edges, &wire.constructors)
            .expect("JSON and framed templates");
        wire.sites = vec![
            SiteRow {
                site: 7,
                origin: "Fixture.Mount.json_reply".into(),
                ordinal: 0,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![],
            },
            SiteRow {
                site: 8,
                origin: "Fixture.Mount.framed_reply".into(),
                ordinal: 1,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(2),
                inputs: vec![],
            },
        ];
        wire.json_layout = Some(JsonLayout {
            object: ConstructorId(1),
            array: ConstructorId(2),
            string: ConstructorId(3),
            number: ConstructorId(4),
            bool_: ConstructorId(5),
            null: ConstructorId(6),
            map_bin: ConstructorId(13),
            map_tip: ConstructorId(14),
            true_: ConstructorId(11),
            false_: ConstructorId(12),
            cons: ConstructorId(17),
            nil: ConstructorId(18),
            scientific: ConstructorId(7),
            integer_small: ConstructorId(8),
            integer_positive: ConstructorId(9),
            integer_negative: ConstructorId(10),
            text: ConstructorId(16),
            int: ConstructorId(15),
        });
        wire.constructor_replies = replies;
        testing::prepare(wire).expect("JSON mount fixture")
    }

    fn json_mount_table() -> DataConTable {
        let mut table = DataConTable::new();
        table
            .extend_checked(
                json_mount_program()
                    .constructors()
                    .iter()
                    .map(mount_table_row),
            )
            .unwrap();
        table
    }

    fn park_json_fixture_request(
        reply: Option<ConstructorReply>,
        first_field: i64,
        payload: serde_json::Value,
    ) -> (
        PreparedEngine,
        ProgramId,
        Result<PreparedParked, PreparedRuntimeError>,
    ) {
        let prepared = json_mount_program_with_replies(
            reply
                .map(|reply| (ConstructorId(22), reply))
                .into_iter()
                .collect(),
        );
        let layout = prepared
            .json_layout()
            .unwrap()
            .try_map(|constructor| {
                prepared
                    .constructors()
                    .get(constructor.0 as usize)
                    .map(|declaration| declaration.host_id)
                    .ok_or(())
            })
            .unwrap();
        let table = json_mount_table().with_json_layout(Some(layout));
        let (mut engine, program) = PreparedEngine::bootstrap(prepared).unwrap();
        let payload = payload.to_value(&table).unwrap();
        let request = HaskellValue::Con(
            DataConId(901),
            vec![HaskellValue::Con(
                DataConId(903),
                vec![HaskellValue::Lit(Literal::LitInt(first_field)), payload],
            )],
        );
        let request = engine
            .build_host_value(RealmId::ROOT, &request, &table)
            .unwrap();
        let continuation = engine
            .build_host_value(
                RealmId::ROOT,
                &HaskellValue::Con(DataConId(105), vec![]),
                &table,
            )
            .unwrap();
        let parked = engine.park_suspension(
            program,
            RealmId::ROOT,
            ParkPolicy {
                principal: PrincipalId::SYSTEM,
                effect_policy: EffectRunPolicy::SuspendAll,
                live_payload: LivePayloadPolicy::None,
            },
            request,
            continuation,
            &table,
        );
        (engine, program, parked)
    }

    #[test]
    fn nested_user_typed_site_cannot_override_static_reply_evidence() {
        let (mut engine, owner, parked) = park_json_fixture_request(
            Some(ConstructorReply::Static(TypeNodeId(0))),
            8,
            serde_json::json!({"user": {"typedSite": 8}}),
        );
        let parked = parked.unwrap();
        let (realm, evidence) = engine.parked(parked.id).unwrap();
        assert_eq!(realm, RealmId::ROOT);
        assert_eq!(
            evidence.reply,
            PreparedReplyEvidence::Static {
                owner,
                constructor: DataConId(903),
                node: TypeNodeId(0)
            }
        );
        assert_eq!(engine.parked_site(parked.id), None);
        engine.abort_parked(parked.id).unwrap();
        assert_eq!(engine.parked_count(), 0);
        assert_eq!(engine.handle_count(), 0);
    }

    #[test]
    fn unattested_request_refuses_unrelated_int_without_parking_or_leaking_roots() {
        let (engine, _, parked) = park_json_fixture_request(None, 8, serde_json::Value::Null);
        assert!(matches!(
            parked,
            Err(PreparedRuntimeError::MissingReplyEvidence {
                constructor: DataConId(903)
            })
        ));
        assert_eq!(engine.parked_count(), 0);
        assert_eq!(engine.handle_count(), 0);
        assert_eq!(engine.stowed_roots_count(), 0);
    }

    #[test]
    fn host_json_and_text_mount_stream_through_tiny_nursery_and_recover_after_rejection() {
        let prepared = json_mount_program();
        let layout = prepared
            .json_layout()
            .expect("JSON mount program carries layout")
            .try_map(|constructor| {
                prepared
                    .constructors()
                    .get(constructor.0 as usize)
                    .map(|declaration| declaration.host_id)
                    .ok_or(())
            })
            .expect("JSON layout IDs are declared");
        let (mut engine, program) = PreparedEngine::bootstrap_with_nursery_bytes(prepared, 64)
            .expect("bootstrap JSON mount fixture");
        let table = json_mount_table();
        let table = table.with_json_layout(Some(layout));
        let payload = serde_json::json!({
            "nested": [[{"key": "value", "n": serde_json::Value::Number("1000000000000000000000000000001".parse().expect("large JSON number"))}], [true, null]],
            "large": (0..1024).map(|index| serde_json::json!({"index": index, "text": "x".repeat(32)})).collect::<Vec<_>>(),
        });

        let initial_handles = engine.handle_count();
        let initial_roots = engine.persistent_roots_count();
        let json = engine
            .build_host_json(RealmId::ROOT, &payload, &layout)
            .expect("large nested JSON mounts under a tiny nursery");
        let observed = engine.observe(program, json).expect("observe mounted JSON");
        let expected = payload.to_value(&table).expect("reference JSON value");
        let mut observed_shape = String::new();
        canonical_mount_value(&observed, &mut observed_shape);
        let mut expected_shape = String::new();
        canonical_mount_value(&expected, &mut expected_shape);
        assert_eq!(observed_shape, expected_shape);
        assert!(engine.release(json));

        struct FailsAfterBytes;
        impl tidepool_bridge::sealed::ToHaskellSealed for FailsAfterBytes {}
        impl tidepool_bridge::ToHaskell for FailsAfterBytes {
            fn visit(
                &self,
                _table: &DataConTable,
                visitor: &mut dyn tidepool_bridge::HaskellVisitor,
            ) -> Result<(), tidepool_bridge::BridgeError> {
                visitor.literal(Literal::LitByteArray(vec![1; 256]))?;
                Err(tidepool_bridge::BridgeError::UnknownDataConName(
                    "unresolved".into(),
                ))
            }
        }
        assert!(matches!(
            engine.build_host_value(RealmId::ROOT, &FailsAfterBytes, &table),
            Err(PreparedRuntimeError::HostMount { .. })
        ));
        assert_eq!(engine.handle_count(), initial_handles);
        assert_eq!(engine.persistent_roots_count(), initial_roots);

        let text = engine
            .build_host_text_exact(RealmId::ROOT, "reusable after rejection", DataConId(160))
            .expect("a later Text mount succeeds");
        assert!(matches!(
            engine.observe(program, text).expect("observe mounted Text"),
            HaskellValue::Con(id, ref fields)
                if id == DataConId(160)
                    && matches!(fields.as_slice(), [HaskellValue::Lit(Literal::LitByteArray(bytes)), HaskellValue::Lit(Literal::LitInt(0)), HaskellValue::Lit(Literal::LitInt(24))] if bytes == b"reusable after rejection")
        ));
        assert!(engine.release(text));
        assert_eq!(engine.handle_count(), initial_handles);
        assert_eq!(engine.persistent_roots_count(), initial_roots);
    }

    #[test]
    fn cancelled_invocation_keeps_parked_resume_and_same_realm_sibling_usable() {
        let (mut engine, program) = PreparedEngine::bootstrap(json_mount_program()).unwrap();
        let realm = RealmId::fresh();
        let mut parked = Vec::new();
        for _ in 0..2 {
            let continuation = engine
                .machine
                .managed_builder(|mut builder| {
                    let root = builder.constructor(DataConId(105), [])?;
                    builder.finish(realm, root)
                })
                .unwrap();
            parked.push(
                engine
                    .machine
                    .park(
                        continuation,
                        realm,
                        None,
                        ParkRequest {
                            principal: PrincipalId::SYSTEM,
                            effect_policy: EffectRunPolicy::SuspendAll,
                            live_payload: LivePayloadPolicy::None,
                            evidence: PreparedFrameEvidence {
                                reply: PreparedReplyEvidence::AtSite {
                                    owner: program,
                                    row: 0,
                                },
                                runner: program,
                                resume_entry: ValueId(1),
                                continuation_rep: RuntimeRep::LiftedRef,
                            },
                        },
                    )
                    .unwrap(),
            );
        }
        let table = json_mount_table();
        let response = serde_json::json!({"answer": 42});
        let handles = engine.handle_count();
        let roots = engine.persistent_roots_count();
        engine.set_invocation_cancel(Some(Arc::new(AtomicBool::new(true))));
        assert!(matches!(
            engine.resume_with_structural_answer(parked[0], &response, &table),
            Err(PreparedRuntimeError::Cancelled)
        ));
        assert_eq!(engine.parked_count(), 2);
        assert_eq!(engine.handle_count(), handles);
        assert_eq!(engine.persistent_roots_count(), roots);
        assert!(!engine.cancel_handle(realm).is_cancelled());

        engine.set_invocation_cancel(Some(Arc::new(AtomicBool::new(false))));
        let resumed = engine
            .resume_with_structural_answer(parked[1], &response, &table)
            .unwrap();
        let PreparedSettlement::Done { value } = resumed.settlement else {
            panic!("fixture resume returns Done");
        };
        engine.release(value);
        assert_eq!(engine.parked_count(), 1);
        engine.cancel_handle(realm).cancel();
        assert!(matches!(
            engine.resume_with_structural_answer(parked[0], &response, &table),
            Err(PreparedRuntimeError::Cancelled)
        ));
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(engine.close_realm(realm), (1, 0));
        assert_eq!(engine.parked_count(), 0);
    }

    #[test]
    fn structural_json_effect_reply_uses_parked_owner_layout() {
        let (mut engine, program) =
            PreparedEngine::bootstrap(json_mount_program()).expect("bootstrap JSON reply fixture");
        let table = json_mount_table();
        assert!(
            table.json_layout().is_none(),
            "the accumulated session table deliberately has no JSON authority"
        );

        let continuation = engine
            .machine
            .managed_builder(|mut builder| {
                let root = builder.constructor(DataConId(105), [])?;
                builder.finish(RealmId::ROOT, root)
            })
            .expect("fixture continuation is retained");
        let id = engine
            .machine
            .park(
                continuation,
                RealmId::ROOT,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply: PreparedReplyEvidence::AtSite {
                            owner: program,
                            row: 0,
                        },
                        runner: program,
                        resume_entry: ValueId(1),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .expect("fixture continuation parks");

        let response = serde_json::json!({"worked": [true, 3]});
        let resumed = engine
            .resume_with_structural_answer(id, &response, &table)
            .expect("JSON response derives its layout from the parked site owner");
        let PreparedSettlement::Done { value } = resumed.settlement else {
            panic!("resume fixture returns a settled Done value")
        };
        assert!(matches!(
            engine
                .observe(program, value)
                .expect("observe resumed JSON"),
            HaskellValue::Con(DataConId(100), _)
        ));
        assert!(engine.release(value));
        assert_eq!(engine.parked_count(), 0);
    }

    #[test]
    fn parcel_import_retains_typed_replies_across_instance_retirement() {
        fn park_json_reply(
            engine: &mut PreparedEngine,
            owner: ProgramId,
            site: u64,
        ) -> ContinuationId {
            let continuation = engine
                .machine
                .managed_builder(|mut builder| {
                    let root = builder.constructor(DataConId(105), [])?;
                    builder.finish(RealmId::ROOT, root)
                })
                .expect("rooted continuation");
            engine
                .machine
                .park(
                    continuation,
                    RealmId::ROOT,
                    None,
                    ParkRequest {
                        principal: PrincipalId::SYSTEM,
                        effect_policy: EffectRunPolicy::SuspendAll,
                        live_payload: LivePayloadPolicy::None,
                        evidence: PreparedFrameEvidence {
                            reply: PreparedReplyEvidence::AtSite {
                                owner,
                                row: engine.programs[&owner]
                                    .sites
                                    .iter()
                                    .position(|row| row.site == site)
                                    .expect("declared reply site"),
                            },
                            runner: owner,
                            resume_entry: ValueId(1),
                            continuation_rep: RuntimeRep::LiftedRef,
                        },
                    },
                )
                .expect("imported continuation parks")
        }
        fn answer_json(engine: &mut PreparedEngine, owner: ProgramId) {
            let id = park_json_reply(engine, owner, 7);
            let resumed = engine
                .resume_with_structural_answer(
                    id,
                    &serde_json::json!({"worked": [true, 3]}),
                    &json_mount_table(),
                )
                .expect("imported site's field-bearing answer remains typed");
            let PreparedSettlement::Done { value } = resumed.settlement else {
                panic!("imported resume returns Done")
            };
            assert!(matches!(
                engine.observe(owner, value).expect("typed JSON"),
                HaskellValue::Con(DataConId(100), _)
            ));
            assert!(engine.release(value));
        }

        let registry = Arc::new(ImageRegistry::new());
        let (mut first, first_program) = PreparedEngine::bootstrap_shared(
            json_mount_program_with_verb(true),
            RunOptions::default().nursery_bytes,
            Some(Arc::clone(&registry)),
        )
        .expect("first source instance");
        let (mut second, second_program) = PreparedEngine::bootstrap_shared(
            json_mount_program_with_verb(true),
            RunOptions::default().nursery_bytes,
            Some(registry),
        )
        .expect("second mutable instance of the same compiled image");
        assert!(Arc::ptr_eq(
            &first.programs[&first_program].definitions,
            &second.programs[&second_program].definitions
        ));
        let first_function = first
            .machine
            .retain_top(first_program, ValueId(1))
            .expect("first function");
        let second_function = second
            .machine
            .retain_top(second_program, ValueId(1))
            .expect("second function");
        let (mut receiver, _) = PreparedEngine::bootstrap(
            testing::prepare(testing::wire_program()).expect("receiver wire"),
        )
        .expect("unrelated receiver");
        let before = receiver.residency().programs;
        let before_installs = receiver.heap_stats().fragments;
        let first_root = receiver
            .import_parcel(
                first
                    .export_parcel(first_function.raw())
                    .expect("first parcel"),
                RealmId::ROOT,
            )
            .expect("first typed import");
        let first_owner = receiver
            .machine
            .owner_of_handle(
                receiver
                    .prepared_handle_of(first_root)
                    .expect("first handle"),
            )
            .expect("first exact installed instance");
        let repeated_root = receiver
            .import_parcel(
                first
                    .export_parcel(first_function.raw())
                    .expect("repeat parcel"),
                RealmId::ROOT,
            )
            .expect("repeated instance import");
        assert_eq!(receiver.residency().programs, before + 1);
        assert_eq!(
            receiver.heap_stats().fragments,
            before_installs + 1,
            "repeated exact instances do not count as installations"
        );
        let second_root = receiver
            .import_parcel(
                second
                    .export_parcel(second_function.raw())
                    .expect("second parcel"),
                RealmId::ROOT,
            )
            .expect("distinct mutable instance import");
        let second_owner = receiver
            .machine
            .owner_of_handle(
                receiver
                    .prepared_handle_of(second_root)
                    .expect("second handle"),
            )
            .expect("second exact installed instance");
        assert_ne!(first_owner, second_owner);
        assert_eq!(receiver.residency().programs, before + 2);
        assert_eq!(receiver.sites[&7].owner, first_owner);
        assert_eq!(
            receiver.constructor_replies[&DataConId(1)].owner,
            first_owner
        );
        assert_eq!(receiver.heap_stats().fragments, before_installs + 2);
        answer_json(&mut receiver, first_owner);
        assert!(receiver.discard_handle(first_root));
        assert!(receiver.discard_handle(repeated_root));
        receiver
            .quiesce_and_collect_now()
            .expect("retire only the first imported instance");
        assert!(!receiver.programs.contains_key(&first_owner));
        assert!(receiver.programs.contains_key(&second_owner));
        assert_eq!(receiver.sites[&7].owner, second_owner);
        assert_eq!(
            receiver.constructor_replies[&DataConId(1)].owner,
            second_owner
        );
        answer_json(&mut receiver, second_owner);

        assert!(receiver.discard_handle(second_root));

        let entry = first.programs[&first_program].entry;
        let self_parcel = first
            .export_parcel(first_function.raw())
            .expect("already installed parcel");
        let self_root = first
            .import_parcel(self_parcel, RealmId::ROOT)
            .expect("existing instance report");
        assert_eq!(
            first.programs[&first_program].entry, entry,
            "repeated import preserves the owner's admitted entry metadata"
        );
        assert!(first.discard_handle(self_root));

        let (mut conflicting, _) = PreparedEngine::bootstrap(typed_site_program(
            7,
            closed_reply_type(DeclarationForm::Integer),
            0,
            &[],
        ))
        .expect("different site owner");
        let before = conflicting.residency();
        assert!(matches!(
            conflicting.import_parcel(
                first
                    .export_parcel(first_function.raw())
                    .expect("conflicting parcel"),
                RealmId::ROOT,
            ),
            Err(PreparedRuntimeError::SiteConflict { site: 7, .. })
        ));
        assert_eq!(
            conflicting.residency(),
            before,
            "typed preflight precedes native mutation"
        );
    }

    #[test]
    fn framed_structural_prefix_rejects_without_consuming_then_retries() {
        struct RawInt(i64);
        impl tidepool_bridge::sealed::ToHaskellSealed for RawInt {}
        impl ToHaskell for RawInt {
            fn visit(
                &self,
                _table: &DataConTable,
                visitor: &mut dyn tidepool_bridge::HaskellVisitor,
            ) -> Result<(), BridgeError> {
                visitor.literal(Literal::LitInt(self.0))
            }
        }

        let (mut engine, program) =
            PreparedEngine::bootstrap(json_mount_program()).expect("bootstrap framed fixture");
        let table = json_mount_table();
        let make_null = |engine: &mut PreparedEngine| {
            engine
                .machine
                .managed_builder(|mut builder| {
                    let root = builder.constructor(DataConId(105), [])?;
                    builder.finish(RealmId::ROOT, root)
                })
                .expect("fixture value is retained")
        };
        let continuation = make_null(&mut engine);
        let held = make_null(&mut engine);
        let id = engine
            .machine
            .park(
                continuation,
                RealmId::ROOT,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply: PreparedReplyEvidence::AtSite {
                            owner: program,
                            row: 1,
                        },
                        runner: program,
                        resume_entry: ValueId(1),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .expect("fixture continuation parks");
        let roots_before = engine.persistent_roots_count();
        let handles_before = engine.handle_count();

        let error = match engine.resume_with_framed_handle_sources(
            id,
            held.raw(),
            DataConId(903),
            &[],
            &table,
        ) {
            Err(error) => error,
            Ok(_) => panic!("missing prefix must be rejected"),
        };
        assert!(matches!(error, PreparedRuntimeError::AnswerShape { .. }));
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(engine.persistent_roots_count(), roots_before);
        assert_eq!(engine.handle_count(), handles_before);

        let wrong: Vec<Box<dyn ToHaskell + Send>> = vec![Box::new("not an Int".to_owned())];
        let error = match engine.resume_with_framed_handle_sources(
            id,
            held.raw(),
            DataConId(903),
            &wrong,
            &table,
        ) {
            Err(error) => error,
            Ok(_) => panic!("wrong prefix shape must be rejected"),
        };
        assert!(matches!(error, PreparedRuntimeError::AnswerRejected { .. }));
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(engine.persistent_roots_count(), roots_before);
        assert_eq!(engine.handle_count(), handles_before);

        let prefix: Vec<Box<dyn ToHaskell + Send>> = vec![Box::new(RawInt(37))];
        let resumed = engine
            .resume_with_framed_handle_sources(id, held.raw(), DataConId(903), &prefix, &table)
            .expect("valid prefix retries the exact parked frame");
        let PreparedSettlement::Done { value } = resumed.settlement else {
            panic!("framed fixture returns a settled Done value")
        };
        assert!(matches!(
            engine.observe(program, value).expect("observe framed reply"),
            HaskellValue::Con(DataConId(903), ref fields)
                if matches!(fields.as_slice(), [HaskellValue::Lit(Literal::LitInt(37)), HaskellValue::Con(DataConId(105), nested)] if nested.is_empty())
        ));
        assert!(engine.release(value));
        assert!(engine.release(held));
        assert_eq!(engine.parked_count(), 0);
    }

    fn closed_reply_type(form: DeclarationForm) -> Arc<TypeGraph> {
        prepared_data::closed_type_graph(testing::identity("Fixture.Types", "Reply"), form)
    }

    fn polymorphic_reply_type(rendered: &str, body_is_bound: bool) -> Arc<TypeGraph> {
        let mut kind = testing::identity("Fixture.Types", "Type");
        kind.namespace = "type".into();
        let mut integer = testing::identity(INTEGER_MODULE, "Integer");
        integer.namespace = "type".into();
        let mut nodes = vec![
            TypeNode::Root {
                domain: RootDomain::Closed,
                binders: vec![],
                rendered: rendered.into(),
            },
            TypeNode::ForAll(ForAllFlag::Specified),
            TypeNode::Declaration {
                identity: testing::type_identity(kind),
                parameters: vec![],
                form: DeclarationForm::Opaque {
                    head_kind: NominalHeadKind::Constructor,
                    reason: "kind".into(),
                },
                restriction: SyntaxRestriction::None,
            },
            TypeNode::NominalApplication,
            TypeNode::Bound(0),
        ];
        let mut edges = vec![
            (0, 1, TypeEdge::Body),
            (1, 3, TypeEdge::Kind),
            (1, 4, TypeEdge::Body),
            (3, 2, TypeEdge::Head),
        ];
        if !body_is_bound {
            nodes[4] = TypeNode::NominalApplication;
            nodes.push(TypeNode::Declaration {
                identity: testing::type_identity(integer),
                parameters: vec![],
                form: DeclarationForm::Integer,
                restriction: SyntaxRestriction::None,
            });
            edges.push((4, 5, TypeEdge::Head));
        }
        prepared_data::type_graph(nodes, &edges, &[]).expect("finite polymorphic reply type")
    }

    fn response_result_types(
        forms: &[DeclarationForm],
        argument: usize,
        family: &SymbolIdentity,
    ) -> Arc<TypeGraph> {
        let mut nodes = (0..=forms.len())
            .map(|_| TypeNode::Root {
                domain: RootDomain::Closed,
                binders: vec![],
                rendered: "request fixture".into(),
            })
            .collect::<Vec<_>>();
        let mut edges = Vec::new();
        let mut expressions = Vec::new();
        for (root, form) in forms.iter().enumerate() {
            let name = match form {
                DeclarationForm::Text => "Text",
                DeclarationForm::Integer => "Integer",
                DeclarationForm::Natural => "Natural",
                _ => panic!("request fixture leaf"),
            };
            let mut identity = testing::identity("Fixture.Types", name);
            identity.namespace = "type".into();
            let declaration = nodes.len() as u32;
            nodes.push(TypeNode::Declaration {
                identity: testing::type_identity(identity),
                parameters: vec![],
                form: form.clone(),
                restriction: SyntaxRestriction::None,
            });
            let expression = nodes.len() as u32;
            nodes.push(TypeNode::NominalApplication);
            expressions.push(expression);
            edges.extend([
                (root as u32, expression, TypeEdge::Body),
                (expression, declaration, TypeEdge::Head),
            ]);
        }
        let declaration = nodes.len() as u32;
        nodes.push(TypeNode::Declaration {
            identity: testing::type_identity(family.clone()),
            parameters: vec![ParameterFlag::AnonymousVisible],
            form: DeclarationForm::Opaque {
                head_kind: NominalHeadKind::Constructor,
                reason: "abstract request result".into(),
            },
            restriction: SyntaxRestriction::None,
        });
        let kind = nodes.len() as u32;
        nodes.push(TypeNode::Literal(TypeLiteral::Symbol("kind".into())));
        let expression = nodes.len() as u32;
        nodes.push(TypeNode::NominalApplication);
        edges.extend([
            (declaration, kind, TypeEdge::BinderKind(0)),
            (forms.len() as u32, expression, TypeEdge::Body),
            (expression, declaration, TypeEdge::Head),
            (expression, expressions[argument], TypeEdge::Argument(0)),
        ]);
        prepared_data::type_graph(nodes, &edges, &[]).expect("finite request input and reply types")
    }

    /// An effect constructor with immutable static reply evidence. `revision`
    /// distinguishes native fixture images without manufacturing reply sites.
    fn verb_program(revision: u64, reply: Arc<TypeGraph>) -> PreparedProgram {
        let mut wire = testing::wire_program();
        wire.constructors = vec![ConstructorDecl {
            identity: testing::constructor_identity(
                testing::identity("Fixture.Effects", "Print"),
                testing::identity("Fixture.Effects", "Console"),
            ),
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
            tag: 1,
            family_size: 1,
            host_id: DataConId(77),
        }];
        wire.types = reply;
        if let Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity.occurrence = format!("entry_{revision}");
        }
        wire.constructor_replies =
            vec![(ConstructorId(0), ConstructorReply::Static(TypeNodeId(0)))];
        testing::prepare(wire).expect("verb fixture validates")
    }

    fn typed_site_program(
        site: u64,
        types: Arc<TypeGraph>,
        wire: u32,
        inputs: &[u32],
    ) -> PreparedProgram {
        let mut program = testing::wire_program();
        program.types = types;
        program.sites = vec![SiteRow {
            site,
            origin: "Fixture.Request".into(),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(wire),
            inputs: inputs.iter().copied().map(TypeNodeId).collect(),
        }];
        testing::prepare(program).expect("typed site fixture validates")
    }

    #[test]
    fn site_conflict_diagnostics_identify_the_refused_comparison() {
        let mut family = testing::identity("Fixture", "Result");
        family.namespace = "type".into();
        let types = response_result_types(
            &[
                DeclarationForm::Text,
                DeclarationForm::Integer,
                DeclarationForm::Natural,
            ],
            0,
            &family,
        );
        let program = |delivery, wire, inputs: &[u32], origin: &str, ordinal| {
            let prepared = typed_site_program(7, types.clone(), wire, inputs);
            let mut unpublished = prepared_data::wire_from_prepared(&prepared);
            unpublished.sites[0].delivery = delivery;
            unpublished.sites[0].origin = origin.into();
            unpublished.sites[0].ordinal = ordinal;
            testing::prepare(unpublished).unwrap()
        };
        let (engine, owner) = PreparedEngine::bootstrap(program(
            SiteDelivery::HostAnswer,
            0,
            &[0, 1],
            "Fixture.original",
            41,
        ))
        .unwrap();
        let control = program(SiteDelivery::HostAnswer, 0, &[0, 1], "Fixture.incoming", 91);
        assert!(engine
            .plan_sites(&ProgramFacts::of(&control))
            .unwrap()
            .is_empty());
        for (boundary, delivery, wire, inputs, shapes) in [
            (
                SiteConflictBoundary::Delivery,
                SiteDelivery::LiveReentry,
                1,
                vec![],
                None,
            ),
            (
                SiteConflictBoundary::InputArity,
                SiteDelivery::HostAnswer,
                1,
                vec![],
                None,
            ),
            (
                SiteConflictBoundary::Wire,
                SiteDelivery::HostAnswer,
                1,
                vec![0, 2],
                Some((ReplyTypeObservation::Text, ReplyTypeObservation::Integer)),
            ),
            (
                SiteConflictBoundary::Input { ordinal: 1 },
                SiteDelivery::HostAnswer,
                0,
                vec![0, 2],
                Some((ReplyTypeObservation::Integer, ReplyTypeObservation::Natural)),
            ),
        ] {
            let incoming = program(delivery, wire, &inputs, "Fixture.incoming", 91);
            let error = engine.plan_sites(&ProgramFacts::of(&incoming)).unwrap_err();
            assert!(error
                .to_string()
                .contains(&format!("boundary: {boundary:?}")));
            let PreparedRuntimeError::SiteConflict {
                site: 7,
                owner: actual_owner,
                evidence,
            } = error
            else {
                panic!("expected an observed site refusal")
            };
            assert_eq!(actual_owner, owner);
            assert_eq!(evidence.boundary, boundary);
            assert_eq!(
                (&*evidence.existing.origin, evidence.existing.ordinal),
                ("Fixture.original", 41)
            );
            assert_eq!(
                (&*evidence.incoming.origin, evidence.incoming.ordinal),
                ("Fixture.incoming", 91)
            );
            assert_eq!(evidence.existing.delivery, SiteDelivery::HostAnswer);
            assert_eq!(evidence.incoming.delivery, delivery);
            assert_eq!(evidence.existing.input_arity, 2);
            assert_eq!(evidence.incoming.input_arity, inputs.len());
            assert_eq!(
                evidence.existing.compared_type.map(|root| root.shape),
                shapes.as_ref().map(|pair| pair.0.clone())
            );
            assert_eq!(
                evidence.incoming.compared_type.map(|root| root.shape),
                shapes.map(|pair| pair.1)
            );
            assert_eq!(engine.sites[&7].owner, owner);
            assert_eq!(engine.programs.len(), 1);
        }
    }

    #[test]
    fn duplicate_site_diagnostics_retain_the_compared_roots() {
        let (engine, _) = PreparedEngine::bootstrap(typed_site_program(
            99,
            closed_reply_type(DeclarationForm::Text),
            0,
            &[],
        ))
        .unwrap();
        let first = typed_site_program(7, closed_reply_type(DeclarationForm::Text), 0, &[]);
        let second = typed_site_program(7, closed_reply_type(DeclarationForm::Integer), 0, &[]);
        let error = match engine
            .plan_batch_evidence(vec![ProgramFacts::of(&first), ProgramFacts::of(&second)])
        {
            Err(error) => error,
            Ok(_) => panic!("conflicting batch must refuse"),
        };
        let PreparedRuntimeError::DuplicateSite { site: 7, evidence } = error else {
            panic!("batch refusal must retain site evidence")
        };
        assert_eq!(evidence.boundary, SiteConflictBoundary::Wire);
        assert_eq!(
            evidence.existing.compared_type.unwrap().shape,
            ReplyTypeObservation::Text
        );
        assert_eq!(
            evidence.incoming.compared_type.unwrap().shape,
            ReplyTypeObservation::Integer
        );
    }

    #[test]
    fn site_conflict_diagnostics_bound_recursive_type_and_unicode_observations() {
        let (engine, owner) = PreparedEngine::bootstrap(typed_site_program(
            7,
            closed_reply_type(DeclarationForm::Text),
            0,
            &[],
        ))
        .unwrap();
        let mut unpublished = prepared_data::wire_from_prepared(&json_mount_program());
        unpublished.sites[0].origin = "雪".repeat(1000);
        let incoming = testing::prepare(unpublished).unwrap();
        let error = engine.plan_sites(&ProgramFacts::of(&incoming)).unwrap_err();
        let PreparedRuntimeError::SiteConflict { evidence, .. } = error else {
            panic!("recursive JSON root must refuse the installed Text root")
        };
        assert_eq!(evidence.boundary, SiteConflictBoundary::Wire);
        assert_eq!(evidence.incoming.origin, format!("{}…", "雪".repeat(256)));
        let ReplyTypeObservation::Data {
            family,
            argument_count,
            constructor_count,
        } = evidence.incoming.compared_type.unwrap().shape
        else {
            panic!("recursive data retains only its root observation")
        };
        assert_eq!(family.symbol.module, "Tidepool.Aeson.Value");
        assert_eq!(family.symbol.occurrence, "Value");
        assert_eq!((argument_count, constructor_count), (0, 6));
        assert_eq!(engine.sites[&7].owner, owner);
        assert_eq!(engine.programs.len(), 1);
    }

    #[test]
    fn site_conflict_limits_constructor_count_to_its_diagnostic_budget() {
        let text = typed_site_program(7, closed_reply_type(DeclarationForm::Text), 0, &[]);
        let (engine, owner) = PreparedEngine::bootstrap(text).unwrap();

        for size in [12_u32, 512] {
            let mut wire = testing::wire_program();
            wire.constructors = (1..=size)
                .map(|tag| {
                    mount_constructor(
                        "Fixture",
                        &format!("Choice{tag}"),
                        "Fixture",
                        "Choice",
                        u64::from(tag),
                        tag,
                        size,
                        vec![],
                    )
                })
                .collect();
            let family = wire.constructors[0].identity.family.clone();
            let mut nodes = vec![
                TypeNode::Root {
                    domain: RootDomain::Closed,
                    binders: vec![],
                    rendered: "Choice".into(),
                },
                TypeNode::NominalApplication,
                TypeNode::Declaration {
                    identity: family.clone(),
                    parameters: vec![],
                    form: DeclarationForm::Data,
                    restriction: SyntaxRestriction::None,
                },
            ];
            let mut edges = vec![(0, 1, TypeEdge::Body), (1, 2, TypeEdge::Head)];
            for (index, declaration) in wire.constructors.iter().enumerate() {
                edges.push((
                    2,
                    nodes.len() as u32,
                    TypeEdge::Constructor(declaration.tag),
                ));
                nodes.push(TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(index as u32),
                    identity: declaration.identity.clone(),
                });
            }
            wire.types = prepared_data::type_graph(nodes, &edges, &wire.constructors).unwrap();
            wire.sites.push(SiteRow {
                site: 7,
                origin: "Fixture.Choice".into(),
                ordinal: 0,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![],
            });
            let incoming = testing::prepare(wire).unwrap();
            let error = engine.plan_sites(&ProgramFacts::of(&incoming)).unwrap_err();
            let PreparedRuntimeError::SiteConflict { evidence, .. } = error else {
                panic!("different reply families must conflict");
            };
            assert_eq!(evidence.boundary, SiteConflictBoundary::Wire);
            assert_eq!(
                evidence.existing.compared_type.unwrap().shape,
                ReplyTypeObservation::Text
            );
            let expected = if size == 12 {
                ReplyTypeObservation::Data {
                    family,
                    argument_count: 0,
                    constructor_count: 12,
                }
            } else {
                ReplyTypeObservation::Refused(TypeGraphError::TraversalWork)
            };
            assert_eq!(evidence.incoming.compared_type.unwrap().shape, expected);
            assert_eq!(engine.sites[&7].owner, owner);
            assert_eq!(engine.programs.len(), 1);
        }
    }

    #[test]
    fn site_conflict_diagnostics_preserve_exact_nominal_versions() {
        let existing = versioned_reply_program(1, 1);
        let (engine, _) = PreparedEngine::bootstrap(existing).unwrap();
        let incoming = versioned_reply_program(2, 2);
        let mut unpublished = prepared_data::wire_from_prepared(&incoming);
        unpublished.sites[0].site = 101;
        let incoming = testing::prepare(unpublished).unwrap();
        let error = engine.plan_sites(&ProgramFacts::of(&incoming)).unwrap_err();
        let PreparedRuntimeError::SiteConflict { evidence, .. } = error else {
            panic!("versioned request must retain site evidence")
        };
        assert_eq!(evidence.boundary, SiteConflictBoundary::Wire);
        for (root, expected_version) in [
            (evidence.existing.compared_type.unwrap(), [1; 16]),
            (evidence.incoming.compared_type.unwrap(), [2; 16]),
        ] {
            assert_eq!(root.node, TypeNodeId(1));
            let ReplyTypeObservation::Data { family, .. } = root.shape else {
                panic!("versioned wrapper is a data root")
            };
            assert_eq!(family.symbol.module, "S4Session");
            assert_eq!(family.symbol.occurrence, "Nested");
            assert_eq!(family.version, TypeVersion::GhcAbi(expected_version));
        }
    }

    #[test]
    fn site_refusal_reports_the_graph_owner_difference() {
        let (engine, _) = PreparedEngine::bootstrap(typed_site_program(
            7,
            closed_reply_type(DeclarationForm::Text),
            0,
            &[],
        ))
        .unwrap();
        let incoming = typed_site_program(7, closed_reply_type(DeclarationForm::Integer), 0, &[]);
        let error = engine.plan_sites(&ProgramFacts::of(&incoming)).unwrap_err();
        let PreparedRuntimeError::SiteConflict { evidence, .. } = error else {
            panic!("site admission must refuse the changed graph")
        };
        let Some(SiteGraphComparison::Difference {
            path,
            path_truncated,
            edges,
            existing,
            incoming,
        }) = evidence.graph
        else {
            panic!("refusal must carry the graph owner's first difference")
        };
        assert_eq!(path, vec![TypeEdge::Body, TypeEdge::Head]);
        assert!(!path_truncated);
        assert_eq!(edges, None);
        assert!(matches!(
            existing.metadata,
            GraphTypeNode::Declaration {
                form: GraphDeclarationForm::Text,
                restriction: SyntaxRestriction::None,
                ..
            }
        ));
        assert!(matches!(
            incoming.metadata,
            GraphTypeNode::Declaration {
                form: GraphDeclarationForm::Integer,
                restriction: SyntaxRestriction::None,
                ..
            }
        ));
    }

    fn versioned_reply_program(revision: u8, image: u64) -> PreparedProgram {
        let mut wire = prepared_data::wire_from_prepared(&producer_program());
        let leaf = &mut wire.constructors[0];
        leaf.identity.symbol.namespace = "constructor".into();
        leaf.identity.family.symbol.namespace = "type".into();
        leaf.identity.family.version = TypeVersion::GhcAbi([revision; 16]);
        leaf.host_id = DataConId(980 + u64::from(revision) * 10);
        let mut sibling = leaf.clone();
        sibling.identity.symbol.occurrence = "UnchangedSibling".into();
        sibling.tag = 2;
        sibling.field_reps.clear();
        sibling.strict_fields.clear();
        sibling.layout = CheckedLayout {
            fields: vec![],
            alignment: 1,
            payload_size: 0,
            root_mask: vec![],
        };
        sibling.host_id = DataConId(981 + u64::from(revision) * 10);
        leaf.family_size = 2;
        sibling.family_size = 2;
        wire.constructors.push(sibling);
        if let Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity.occurrence = format!("producer_{image}");
        }
        // A nested wrapper changes with its dependency even though its erased
        // representation remains one lifted reference.
        let mut wrapper = mount_constructor(
            "S4Session",
            "Nested",
            "S4Session",
            "Nested",
            982 + u64::from(revision) * 10,
            1,
            1,
            vec![RuntimeRep::LiftedRef],
        );
        wrapper.identity.family.version = TypeVersion::GhcAbi([revision; 16]);
        wire.constructors.push(wrapper);
        let family = wire.constructors[0].identity.family.clone();
        let wrapper_family = wire.constructors[2].identity.family.clone();
        let mut int_prim = testing::identity("GHC.Prim", "Int#");
        int_prim.namespace = "type".into();
        wire.types = prepared_data::type_graph(
            vec![
                TypeNode::Root {
                    domain: RootDomain::Closed,
                    binders: vec![],
                    rendered: "Field".into(),
                },
                TypeNode::Root {
                    domain: RootDomain::Closed,
                    binders: vec![],
                    rendered: "Nested".into(),
                },
                TypeNode::Declaration {
                    identity: family,
                    parameters: vec![],
                    form: DeclarationForm::Data,
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::NominalApplication,
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(0),
                    identity: wire.constructors[0].identity.clone(),
                },
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(1),
                    identity: wire.constructors[1].identity.clone(),
                },
                TypeNode::Declaration {
                    identity: testing::type_identity(int_prim),
                    parameters: vec![],
                    form: DeclarationForm::Scalar(RuntimeRep::Int(64)),
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::Declaration {
                    identity: wrapper_family,
                    parameters: vec![],
                    form: DeclarationForm::Data,
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::NominalApplication,
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(2),
                    identity: wire.constructors[2].identity.clone(),
                },
                TypeNode::NominalApplication,
            ],
            &[
                (0, 3, TypeEdge::Body),
                (3, 2, TypeEdge::Head),
                (2, 4, TypeEdge::Constructor(1)),
                (2, 5, TypeEdge::Constructor(2)),
                (
                    4,
                    10,
                    TypeEdge::Field {
                        ordinal: 0,
                        source_rep: RuntimeRep::Int(64),
                    },
                ),
                (10, 6, TypeEdge::Head),
                (1, 8, TypeEdge::Body),
                (8, 7, TypeEdge::Head),
                (7, 9, TypeEdge::Constructor(1)),
                (
                    9,
                    3,
                    TypeEdge::Field {
                        ordinal: 0,
                        source_rep: RuntimeRep::LiftedRef,
                    },
                ),
            ],
            &wire.constructors,
        )
        .unwrap();
        wire.constructor_replies =
            vec![(ConstructorId(0), ConstructorReply::Static(TypeNodeId(1)))];
        wire.sites = vec![
            SiteRow {
                site: 100 + image,
                origin: "versioned reply".into(),
                ordinal: 0,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(1),
                inputs: vec![TypeNodeId(0)],
            },
            SiteRow {
                site: 200 + image,
                origin: "versioned access".into(),
                ordinal: 1,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![TypeNodeId(0), TypeNodeId(1), TypeNodeId(1)],
            },
        ];
        testing::prepare(wire).unwrap()
    }

    #[test]
    fn versioned_reply_history_preserves_old_nested_values_and_refuses_new_answers() {
        let a = versioned_reply_program(1, 1);
        let b = versioned_reply_program(2, 2);
        let (source_machine, _) = PreparedEngine::bootstrap(a.clone()).unwrap();
        let issued_a = source_machine.request_site_type_evidence(101).unwrap();
        let (same_revision_machine, _) = PreparedEngine::bootstrap(a.clone()).unwrap();
        assert!(same_revision_machine
            .request_scope_types_match(&issued_a, 201)
            .expect("bounded cross-machine request compatibility"));
        let (changed_revision_machine, _) = PreparedEngine::bootstrap(b.clone()).unwrap();
        assert!(!changed_revision_machine
            .request_scope_types_match(&issued_a, 202)
            .expect("bounded cross-machine request compatibility"));

        let mut table = DataConTable::new();
        table
            .extend_checked(
                a.constructors()
                    .iter()
                    .chain(b.constructors())
                    .map(mount_table_row),
            )
            .unwrap();
        let (mut engine, first) = PreparedEngine::bootstrap(a.clone()).unwrap();
        let bindings = BindingTable::new();
        let index = BindingIndex::new();
        let second = engine
            .install(b.clone(), &bindings, &index, &|_| None)
            .unwrap();
        let original_request = engine.request_site_type_evidence(101).unwrap();
        let new_request = engine.request_site_type_evidence(102).unwrap();
        assert!(!original_request.types.evidence_eq(&new_request.types));
        let observation = tidepool_toolchain::timing::HostWorkObservation::new();
        let original_commitment = observation.scope(|| original_request.commitment());
        observation.scope(|| {
            assert_eq!(original_commitment, original_request.commitment());
            assert_eq!(original_commitment, original_request.clone().commitment());
        });
        assert_eq!(
            observation
                .snapshot()
                .get(tidepool_toolchain::timing::HostWorkCounter::SemanticEncoding),
            1,
            "immutable site evidence encodes once across repeated observations and clones"
        );
        assert_ne!(original_commitment, new_request.commitment());
        assert!(engine
            .request_scope_types_match(&original_request, 201)
            .unwrap());
        assert!(!engine
            .request_scope_types_match(&original_request, 202)
            .unwrap());
        let old_reply = HaskellValue::Con(
            DataConId(992),
            vec![HaskellValue::Con(DataConId(991), vec![])],
        );
        let new_reply = HaskellValue::Con(
            DataConId(1002),
            vec![HaskellValue::Con(DataConId(1001), vec![])],
        );
        let old_nested = engine
            .build_host_value(RealmId::ROOT, &old_reply, &table)
            .unwrap();
        let new_nested = engine
            .build_host_value(RealmId::ROOT, &new_reply, &table)
            .unwrap();
        let resume_runner = engine
            .install(json_mount_program(), &bindings, &index, &|_| None)
            .expect("fixture with the prepared two-argument resume ABI installs");
        let continuation = engine
            .machine
            .managed_builder(|mut builder| {
                let root = builder.constructor(DataConId(105), [])?;
                builder.finish(RealmId::ROOT, root)
            })
            .expect("fixture continuation is retained in its issued construction scope");
        let parked = engine
            .machine
            .park(
                continuation,
                RealmId::ROOT,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply: PreparedReplyEvidence::Static {
                            owner: first,
                            constructor: DataConId(990),
                            node: TypeNodeId(1),
                        },
                        runner: resume_runner,
                        resume_entry: ValueId(1),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .expect("the typed reply frame parks with the real resume ABI");
        let roots = engine.persistent_roots_count();
        let handles = engine.handle_count();
        assert!(matches!(
            engine.resume_with_structural_answer(parked, &new_reply, &table),
            Err(PreparedRuntimeError::AnswerConstructor {
                host_id: DataConId(1002),
                ..
            })
        ));
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(engine.persistent_roots_count(), roots);
        assert_eq!(engine.handle_count(), handles);
        let resumed = engine
            .resume_with_structural_answer(parked, &old_reply, &table)
            .expect("the original A reply resumes after rejecting same-layout B");
        let PreparedSettlement::Done { value } = resumed.settlement else {
            panic!("valid A response settles the parked frame")
        };
        assert!(matches!(
            engine.observe(resume_runner, value).unwrap(),
            HaskellValue::Con(DataConId(992), ref fields)
                if matches!(fields.as_slice(), [HaskellValue::Con(DataConId(991), children)] if children.is_empty())
        ));
        assert!(engine.release(value));
        assert_eq!(engine.parked_count(), 0);
        // A conflicting declaration with A's identity and a new erased layout
        // must refuse before changing any of the installed evidence.
        let mut conflict = prepared_data::wire_from_prepared(&versioned_reply_program(1, 3));
        conflict.constructors[0].field_reps[0] = RuntimeRep::Word(64);
        conflict.constructors[0].layout.fields[0].rep = RuntimeRep::Word(64);
        conflict.types = Arc::default();
        conflict.constructor_replies.clear();
        conflict.sites.clear();
        conflict.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(1),
            fields: vec![],
        };
        let programs_before = engine.programs.len();
        assert!(engine
            .install(
                testing::prepare(conflict).unwrap(),
                &bindings,
                &index,
                &|_| None,
            )
            .is_err());
        assert_eq!(engine.programs.len(), programs_before);
        assert!(engine.unpin(first));
        engine.quiesce_and_collect_now().unwrap();
        assert!(
            !engine.programs.contains_key(&first),
            "old owner can retire while its data descriptors survive"
        );
        assert!(
            matches!(engine.observe(second,old_nested).unwrap(),HaskellValue::Con(DataConId(992),ref fields) if matches!(fields.as_slice(),[HaskellValue::Con(DataConId(991),inner)] if inner.is_empty()))
        );
        assert!(matches!(
            engine.observe(second, new_nested).unwrap(),
            HaskellValue::Con(DataConId(1002), _)
        ));
        let third = engine
            .install(versioned_reply_program(1, 4), &bindings, &index, &|_| None)
            .unwrap();
        assert!(
            matches!(
                engine.observe(third, old_nested).unwrap(),
                HaskellValue::Con(DataConId(992), _)
            ),
            "ABA reinstall preserves old A identity"
        );
        assert!(engine.release(old_nested));
        assert!(engine.release(new_nested));
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(48))]
        #[test]
        fn site_evidence_version_history_agrees_with_logical_revision_model(mut revisions in proptest::collection::vec(0u8..4,2..20)) {
            // Every history covers all 16 logical revision pairs; generated
            // repetitions add equal/ABA comparisons and shrink independently.
            revisions.extend(0..4);
            let facts = revisions.iter().map(|revision| ProgramFacts::of(&versioned_reply_program(*revision, 1))).collect::<Vec<_>>();
            let evidence = facts.iter().map(|facts| SiteTypeEvidence { commitment:OnceLock::new(),types:facts.types.clone(),constructors:facts.constructors.clone(),input:TypeNodeId(0),answer:TypeNodeId(1) }).collect::<Vec<_>>();
            // Logical revisions are the independent oracle; no hashes or
            // descriptor addresses enter the expected equality relation.
            for left in 0..revisions.len() { for right in 0..revisions.len() {
                let same_revision = revisions[left] == revisions[right];
                proptest::prop_assert_eq!(evidence[left].types.evidence_eq(&evidence[right].types),same_revision);
                proptest::prop_assert_eq!(evidence[left].commitment() == evidence[right].commitment(),same_revision);
                let mut budget = TypeWorkBudget::new(GraphLimits::default().max_work);
                proptest::prop_assert_eq!(evidence[left].types.rooted_compatible(TypeNodeId(1),&evidence[right].types,TypeNodeId(1),&mut budget).unwrap(),same_revision);
            }}
        }
    }

    #[test]
    fn site_type_evidence_commitment_covers_graph_and_endpoints() {
        let constructor = mount_constructor(
            "Fixture.Types",
            "ReplyValue",
            "Fixture.Types",
            "Reply",
            170,
            1,
            1,
            vec![RuntimeRep::LiftedRef],
        );
        let mut text = testing::identity("Fixture.Types", "Text");
        text.namespace = "type".into();
        let types = prepared_data::type_graph(
            vec![
                TypeNode::Root {
                    domain: RootDomain::Closed,
                    binders: vec![],
                    rendered: "Text".into(),
                },
                TypeNode::Root {
                    domain: RootDomain::Closed,
                    binders: vec![],
                    rendered: "Reply Text".into(),
                },
                TypeNode::Declaration {
                    identity: testing::type_identity(text),
                    parameters: vec![],
                    form: DeclarationForm::Text,
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::Declaration {
                    identity: constructor.identity.family.clone(),
                    parameters: vec![ParameterFlag::AnonymousVisible],
                    form: DeclarationForm::Data,
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::NominalApplication,
                TypeNode::NominalApplication,
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(0),
                    identity: constructor.identity.clone(),
                },
                TypeNode::Bound(0),
                TypeNode::Literal(TypeLiteral::Symbol("kind".into())),
            ],
            &[
                (3, 8, TypeEdge::BinderKind(0)),
                (0, 4, TypeEdge::Body),
                (1, 5, TypeEdge::Body),
                (4, 2, TypeEdge::Head),
                (5, 3, TypeEdge::Head),
                (5, 4, TypeEdge::Argument(0)),
                (3, 6, TypeEdge::Constructor(constructor.tag)),
                (
                    6,
                    7,
                    TypeEdge::Field {
                        ordinal: 0,
                        source_rep: RuntimeRep::LiftedRef,
                    },
                ),
            ],
            std::slice::from_ref(&constructor),
        )
        .expect("canonical site graph fixture");
        let evidence = SiteTypeEvidence {
            commitment: OnceLock::new(),
            types,
            constructors: vec![(constructor.identity.clone(), constructor.host_id)].into(),
            input: TypeNodeId(0),
            answer: TypeNodeId(1),
        };
        let commitment = evidence.commitment();
        assert_eq!(commitment, evidence.clone().commitment());
        static_assertions::assert_not_impl_any!(SiteTypeEvidence: Into<AuthenticatedSiteTypes>, Into<RequestCompileAnnotations>);

        let mut renamed = evidence.clone();
        renamed.commitment.take();
        let mut storage = renamed.types.graph().clone();
        let TypeNode::Root { rendered, .. } =
            &mut storage[tidepool_repr::type_graph::TypeNodeId::new(1)]
        else {
            panic!("fixture reply root");
        };
        *rendered = "diagnostic name changed".into();
        renamed.types = Arc::new(
            TypeGraph::validate(
                storage,
                std::slice::from_ref(&constructor),
                GraphLimits::default(),
            )
            .expect("renamed graph preserves structural evidence"),
        );
        assert!(evidence.types.evidence_eq(&renamed.types));
        assert_ne!(
            evidence.types, renamed.types,
            "artifact content retains diagnostic bytes"
        );
        assert_eq!(commitment, renamed.commitment());
        let mut relocated = evidence.clone();
        relocated.commitment.take();
        Arc::make_mut(&mut relocated.constructors)[0].1 = DataConId(999);
        assert!(evidence
            .constructors
            .iter()
            .map(|(identity, _)| identity)
            .eq(relocated.constructors.iter().map(|(identity, _)| identity)));
        assert_ne!(evidence.constructors[0].1, relocated.constructors[0].1);
        assert_eq!(commitment, relocated.commitment());

        let mut changed_template = evidence.clone();
        changed_template.commitment.take();
        let mut storage = changed_template.types.graph().clone();
        let field = tidepool_repr::type_graph::TypeNodeId::new(7);
        storage[field] = TypeNode::NominalApplication;
        let mut integer = testing::identity(INTEGER_MODULE, "Integer");
        integer.namespace = "type".into();
        let declaration = storage.add_node(TypeNode::Declaration {
            identity: testing::type_identity(integer),
            parameters: vec![],
            form: DeclarationForm::Integer,
            restriction: SyntaxRestriction::None,
        });
        storage.add_edge(field, declaration, TypeEdge::Head);
        changed_template.types = Arc::new(
            TypeGraph::validate(
                storage,
                std::slice::from_ref(&constructor),
                GraphLimits::default(),
            )
            .expect("changed finite field template"),
        );
        assert!(!evidence.types.evidence_eq(&changed_template.types));
        assert_ne!(commitment, changed_template.commitment());
        let mut changed_family = evidence.clone();
        changed_family.commitment.take();
        let mut storage = changed_family.types.graph().clone();
        let mut renamed_constructor = constructor.clone();
        renamed_constructor.identity.family.symbol.occurrence = "OtherReply".into();
        let TypeNode::Declaration { identity, .. } =
            &mut storage[tidepool_repr::type_graph::TypeNodeId::new(3)]
        else {
            panic!("fixture nominal declaration");
        };
        *identity = renamed_constructor.identity.family.clone();
        let TypeNode::ConstructorTemplate { identity, .. } =
            &mut storage[tidepool_repr::type_graph::TypeNodeId::new(6)]
        else {
            panic!("fixture constructor template");
        };
        *identity = renamed_constructor.identity.clone();
        changed_family.types = Arc::new(
            TypeGraph::validate(
                storage,
                std::slice::from_ref(&renamed_constructor),
                GraphLimits::default(),
            )
            .expect("changed nominal family"),
        );
        Arc::make_mut(&mut changed_family.constructors)[0].0 = renamed_constructor.identity;
        assert!(!evidence.types.evidence_eq(&changed_family.types));
        assert_ne!(evidence.constructors[0].0, changed_family.constructors[0].0);
        assert_ne!(commitment, changed_family.commitment());

        let mut changed_endpoint = evidence.clone();
        changed_endpoint.commitment.take();
        changed_endpoint.answer = TypeNodeId(0);
        assert_ne!(commitment, changed_endpoint.commitment());

        let mut changed_constructor = evidence;
        changed_constructor.commitment.take();
        Arc::make_mut(&mut changed_constructor.constructors)[0]
            .0
            .symbol
            .occurrence = "OtherReplyValue".into();
        assert_ne!(commitment, changed_constructor.commitment());
    }

    #[test]
    fn installed_sites_compare_request_input_and_reply_across_programs() {
        let mut response_family =
            testing::identity("Tidepool.Agent.Reply.Internal", "ResponseResult");
        response_family.namespace = "type".into();
        let (source, _) = PreparedEngine::bootstrap(typed_site_program(
            41,
            response_result_types(
                &[DeclarationForm::Text, DeclarationForm::Integer],
                1,
                &response_family,
            ),
            1,
            &[0],
        ))
        .expect("install request site");
        let evidence = source
            .request_site_type_evidence(41)
            .expect("capture source site before crossing sessions");
        let source_facts = &source.programs[&source.sites[&41].owner];
        assert!(Arc::ptr_eq(&evidence.types, &source_facts.types));
        assert!(Arc::ptr_eq(
            &evidence.constructors,
            &source_facts.constructors
        ));
        let (recipient, _) = PreparedEngine::bootstrap(typed_site_program(
            42,
            response_result_types(
                &[
                    DeclarationForm::Integer,
                    DeclarationForm::Natural,
                    DeclarationForm::Text,
                ],
                0,
                &response_family,
            ),
            1,
            &[2, 0, 3],
        ))
        .expect("install accessor in a different machine");

        assert!(recipient
            .request_scope_types_match(&evidence, 42)
            .expect("bounded request compatibility"));
        assert!(!recipient
            .request_scope_types_match(&evidence, 41)
            .expect("bounded request compatibility"));
        let (wrong_input, _) = PreparedEngine::bootstrap(typed_site_program(
            44,
            response_result_types(
                &[DeclarationForm::Integer, DeclarationForm::Text],
                0,
                &response_family,
            ),
            0,
            &[0, 0, 2],
        ))
        .expect("install wrong-input accessor");
        assert!(!wrong_input
            .request_scope_types_match(&evidence, 44)
            .expect("bounded request compatibility"));
        let (wrong, _) = PreparedEngine::bootstrap(typed_site_program(
            43,
            prepared_data::closed_type_roots(&[
                (
                    testing::identity("Fixture.Types", "Text"),
                    DeclarationForm::Text,
                ),
                (
                    testing::identity("Fixture.Types", "Integer"),
                    DeclarationForm::Integer,
                ),
            ]),
            1,
            &[0, 0, 1],
        ))
        .expect("install wrong accessor");
        assert!(!wrong
            .request_scope_types_match(&evidence, 43)
            .expect("bounded request compatibility"));
        let (wrapped_source, _) = PreparedEngine::bootstrap(typed_site_program(
            51,
            response_result_types(
                &[DeclarationForm::Text, DeclarationForm::Integer],
                1,
                &response_family,
            ),
            2,
            &[0],
        ))
        .unwrap();
        let wrapped_evidence = wrapped_source.request_site_type_evidence(51).unwrap();
        assert!(
            !recipient
                .request_scope_types_match(&wrapped_evidence, 42)
                .unwrap(),
            "the response wrapper cannot substitute for the original raw result"
        );
        for count in 0..=5 {
            let inputs = [0, 1, 2, 2, 2].into_iter().take(count).collect::<Vec<_>>();
            let (accessor, _) = PreparedEngine::bootstrap(typed_site_program(
                60 + count as u64,
                response_result_types(
                    &[DeclarationForm::Text, DeclarationForm::Integer],
                    1,
                    &response_family,
                ),
                0,
                &inputs,
            ))
            .unwrap();
            assert_eq!(
                accessor
                    .request_scope_types_match(&evidence, 60 + count as u64)
                    .unwrap(),
                count == 3,
                "only the exact input/raw reply/canonical response layout matches"
            );
        }
    }

    fn attested_request_program(reply: ConstructorReply) -> PreparedProgram {
        let mut wire = testing::wire_program();
        wire.constructors = vec![mount_constructor(
            "Fixture",
            "Request",
            "Fixture",
            "Effect",
            77,
            1,
            1,
            vec![RuntimeRep::Int(64)],
        )];
        wire.types = polymorphic_reply_type("forall a. a", true);
        wire.constructor_replies = vec![(ConstructorId(0), reply)];
        wire.sites = vec![SiteRow {
            site: 41,
            origin: "Fixture.site".into(),
            ordinal: 0,
            delivery: SiteDelivery::LiveReentry,
            wire: TypeNodeId(0),
            inputs: vec![],
        }];
        testing::prepare(wire).unwrap()
    }

    fn park_attested_fixture(
        engine: &mut PreparedEngine,
        program: ProgramId,
        reply: PreparedReplyEvidence,
    ) -> ContinuationId {
        let continuation = engine.machine.retain_top(program, ValueId(0)).unwrap();
        engine
            .machine
            .park(
                continuation,
                RealmId::ROOT,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply,
                        runner: program,
                        resume_entry: ValueId(0),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .unwrap()
    }

    #[test]
    fn static_reply_ignores_leading_int_and_nested_typed_site_payload() {
        for (leading, payload) in [
            (8, serde_json::Value::Null),
            (0, serde_json::json!({"payload": {"typedSite": 8}})),
        ] {
            let (mut engine, owner, parked) = park_json_fixture_request(
                Some(ConstructorReply::Static(TypeNodeId(0))),
                leading,
                payload,
            );
            let parked = parked.unwrap();
            assert_eq!(
                engine.parked(parked.id).unwrap().1.reply,
                PreparedReplyEvidence::Static {
                    owner,
                    constructor: DataConId(903),
                    node: TypeNodeId(0),
                }
            );
            assert_eq!(engine.parked_site(parked.id), None);
            assert!(matches!(
                engine.classify_reply(
                    &HaskellValue::Con(DataConId(999), vec![HaskellValue::Lit(Literal::LitInt(8))]),
                    &json_mount_table(),
                ),
                Err(PreparedRuntimeError::MissingReplyEvidence {
                    constructor: DataConId(999)
                })
            ));
            engine.abort_parked(parked.id).unwrap();
            assert_eq!(engine.parked_count(), 0);
            assert_eq!(engine.handle_count(), 0);
        }
    }

    fn nonleading_site_program(capture_input: Option<u32>) -> PreparedProgram {
        let prepared = attested_request_program(ConstructorReply::Static(TypeNodeId(0)));
        let mut wire = prepared_data::wire_from_prepared(&prepared);
        wire.constructors[0] = mount_constructor(
            "Fixture",
            "Request",
            "Fixture",
            "Effect",
            77,
            1,
            1,
            vec![
                RuntimeRep::Int(64),
                RuntimeRep::Int(64),
                RuntimeRep::LiftedRef,
            ],
        );
        wire.constructor_replies[0].1 = ConstructorReply::StaticWithSite {
            reply: TypeNodeId(0),
            field: 1,
            payload_field: 2,
            capture_input,
        };
        wire.sites[0].inputs = vec![TypeNodeId(0)];
        testing::prepare(wire).unwrap()
    }

    #[test]
    fn nonleading_site_preserves_closed_reply_and_requires_exact_capture_vector() {
        let (mut engine, owner) =
            PreparedEngine::bootstrap(nonleading_site_program(Some(0))).unwrap();
        let table = json_mount_table();
        let request = |site| {
            HaskellValue::Con(
                DataConId(77),
                vec![
                    HaskellValue::Lit(Literal::LitInt(999)),
                    site,
                    HaskellValue::Con(DataConId(105), vec![]),
                ],
            )
        };
        for malformed in [
            HaskellValue::Lit(Literal::LitInt(-1)),
            HaskellValue::Lit(Literal::LitWord(41)),
        ] {
            assert!(matches!(
                engine.classify_reply(&request(malformed), &table),
                Err(PreparedRuntimeError::MalformedRequestSite { .. })
            ));
        }
        assert!(matches!(
            engine.classify_reply(&request(HaskellValue::Lit(Literal::LitInt(42))), &table),
            Err(PreparedRuntimeError::UnknownSite { site: 42 })
        ));
        let valid = request(HaskellValue::Lit(Literal::LitInt(41)));
        let reply = engine.classify_reply(&valid, &table).unwrap();
        let (reply_owner, node, target) = engine.structural_reply(reply).unwrap();
        assert_eq!(reply_owner, owner);
        assert_eq!(node, TypeNodeId(0));
        assert!(matches!(target, ReplyTarget::Static(DataConId(77))));
        let id = park_attested_fixture(&mut engine, owner, reply);
        assert_eq!(engine.parked_site(id), Some(41));
        assert_eq!(engine.parked_capture_site(id), Some((41, 0)));
        engine.abort_parked(id).unwrap();
        let mut missing = prepared_data::wire_from_prepared(&nonleading_site_program(Some(0)));
        missing.sites[0].inputs.clear();
        let (engine, _) = PreparedEngine::bootstrap(testing::prepare(missing).unwrap()).unwrap();
        assert!(matches!(
            engine.classify_reply(&valid, &table),
            Err(PreparedRuntimeError::MalformedRequestSite { .. })
        ));
    }

    #[test]
    fn nonleading_original_site_without_typed_payload_never_issues_capture() {
        let (mut engine, owner) = PreparedEngine::bootstrap(nonleading_site_program(None)).unwrap();
        let request = HaskellValue::Con(
            DataConId(77),
            vec![
                HaskellValue::Lit(Literal::LitInt(999)),
                HaskellValue::Lit(Literal::LitInt(41)),
                HaskellValue::Con(DataConId(105), vec![]),
            ],
        );
        let reply = engine
            .classify_reply(&request, &json_mount_table())
            .unwrap();
        let id = park_attested_fixture(&mut engine, owner, reply);
        assert_eq!(engine.parked_site(id), Some(41));
        assert_eq!(engine.parked_capture_site(id), None);
        engine.abort_parked(id).unwrap();
    }

    #[test]
    fn request_declaration_context_is_distinct_from_the_at_site_reply_owner() {
        let first = attested_request_program(ConstructorReply::AtSite);
        let mut second = prepared_data::wire_from_prepared(&first);
        second.sites[0].site = 73;
        let (mut engine, declaration_owner) = PreparedEngine::bootstrap(first).unwrap();
        let reply_owner = engine
            .install(
                testing::prepare(second).unwrap(),
                &BindingTable::new(),
                &BindingIndex::new(),
                &|_| None,
            )
            .unwrap();
        assert_ne!(declaration_owner, reply_owner);
        let (context, reply) = engine
            .classify_request(
                &HaskellValue::Con(DataConId(77), vec![HaskellValue::Lit(Literal::LitInt(73))]),
                &DataConTable::new(),
            )
            .unwrap();
        assert_eq!(
            reply,
            PreparedReplyEvidence::AtSite {
                owner: reply_owner,
                row: 0
            }
        );
        assert!(Arc::ptr_eq(
            &context.declarations,
            &engine.programs[&declaration_owner].definitions
        ));
        assert!(!Arc::ptr_eq(
            &context.declarations,
            &engine.programs[&reply_owner].definitions
        ));
        assert_eq!(context.constructor_id(), DataConId(77));
        assert_eq!(context.constructor_identity().symbol.module, "Fixture");
        assert_eq!(context.observed_fields(), 1);
        let declarations = Arc::downgrade(&context.declarations);
        assert!(engine.unpin(declaration_owner));
        assert!(engine.unpin(reply_owner));
        engine.quiesce_and_collect_now().unwrap();
        assert!(!engine.programs.contains_key(&declaration_owner));
        assert!(!engine.programs.contains_key(&reply_owner));
        assert_eq!(context.constructor_identity().symbol.occurrence, "Request");
        assert!(declarations.upgrade().is_some());
        drop(context);
        assert!(declarations.upgrade().is_none());
    }

    #[test]
    fn at_site_requires_exact_first_carrier_and_checks_delivery() {
        let (mut engine, owner) =
            PreparedEngine::bootstrap(attested_request_program(ConstructorReply::AtSite)).unwrap();
        let json_fixture = json_mount_program();
        let json_layout = json_fixture
            .json_layout()
            .unwrap()
            .try_map(|constructor| {
                json_fixture
                    .constructors()
                    .get(constructor.0 as usize)
                    .map(|declaration| declaration.host_id)
                    .ok_or(())
            })
            .unwrap();
        let table = json_mount_table().with_json_layout(Some(json_layout));
        for fields in [
            vec![],
            vec![HaskellValue::Lit(Literal::LitInt(-1))],
            vec![HaskellValue::Lit(Literal::LitWord(41))],
            vec![serde_json::json!({"typedSite": 41})
                .to_value(&table)
                .unwrap()],
        ] {
            assert!(matches!(
                engine.classify_reply(&HaskellValue::Con(DataConId(77), fields), &table),
                Err(PreparedRuntimeError::MalformedRequestSite { .. })
            ));
        }
        assert!(matches!(
            engine.classify_reply(
                &HaskellValue::Con(DataConId(77), vec![HaskellValue::Lit(Literal::LitInt(42))]),
                &table
            ),
            Err(PreparedRuntimeError::UnknownSite { site: 42 })
        ));
        let reply = engine
            .classify_reply(
                &HaskellValue::Con(DataConId(77), vec![HaskellValue::Lit(Literal::LitInt(41))]),
                &table,
            )
            .unwrap();
        let id = park_attested_fixture(&mut engine, owner, reply);
        assert_eq!(engine.parked_site(id), Some(41));
        assert!(matches!(
            engine.resume_with_structural_answer(
                id,
                &HaskellValue::Con(DataConId(105), vec![]),
                &table
            ),
            Err(PreparedRuntimeError::AnswerDelivery {
                site: 41,
                delivery: SiteDelivery::LiveReentry
            })
        ));
        assert_eq!(engine.parked_count(), 1);
        engine.abort_parked(id).unwrap();
    }

    #[test]
    fn retained_handle_resume_rejects_unlifted_representation_before_consuming_frame() {
        let (mut engine, owner) = PreparedEngine::bootstrap(attested_request_program(
            ConstructorReply::Static(TypeNodeId(0)),
        ))
        .unwrap();
        let reply = PreparedReplyEvidence::Static {
            owner,
            constructor: DataConId(77),
            node: TypeNodeId(0),
        };
        let id = park_attested_fixture(&mut engine, owner, reply);
        let mut wire = testing::wire_program();
        let mut constructor = mount_constructor(
            "Fixture",
            "Unlifted",
            "Fixture",
            "Unlifted",
            80,
            1,
            1,
            vec![],
        );
        constructor.result_rep = RuntimeRep::UnliftedRef;
        wire.constructors = vec![constructor];
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::UnliftedRef]);
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let producer = engine
            .install(
                testing::prepare(wire).unwrap(),
                &BindingTable::new(),
                &BindingIndex::new(),
                &|_| None,
            )
            .unwrap();
        let batch = engine
            .machine
            .run_entry_retained(producer, ValueId(0), &[], SETTLE_CALL, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(answer)] = batch.values.as_slice() else {
            panic!("unlifted constructor returns one managed value")
        };
        let answer = *answer;
        assert_eq!(answer.rep(), RuntimeRep::UnliftedRef);
        assert!(matches!(
            engine.resume_with_handle(id, answer.raw()),
            Err(PreparedRuntimeError::AnswerRepresentation {
                actual: RuntimeRep::UnliftedRef
            })
        ));
        assert_eq!(engine.parked_count(), 1);
        assert!(
            engine.prepared_handle_of(answer.raw()).is_some(),
            "borrowed refusal keeps the caller's root"
        );
        assert!(matches!(
            engine.resume_parked(id, answer),
            Err(PreparedRuntimeError::AnswerRepresentation {
                actual: RuntimeRep::UnliftedRef
            })
        ));
        assert_eq!(engine.parked_count(), 1);
        assert!(
            engine.prepared_handle_of(answer.raw()).is_none(),
            "owned refusal releases the supplied answer"
        );
        engine.abort_parked(id).unwrap();
    }

    #[test]
    fn unconstructible_static_reply_rejects_nullary_and_structural_values_without_consuming_frame()
    {
        let (mut engine, owner) = PreparedEngine::bootstrap(attested_request_program(
            ConstructorReply::Static(TypeNodeId(0)),
        ))
        .unwrap();
        let reply = PreparedReplyEvidence::Static {
            owner,
            constructor: DataConId(77),
            node: TypeNodeId(0),
        };
        let id = park_attested_fixture(&mut engine, owner, reply);
        let roots = engine.persistent_roots_count();
        let table = json_mount_table();
        for value in [
            HaskellValue::Con(DataConId(105), vec![]),
            HaskellValue::Con(
                DataConId(103),
                vec![HaskellValue::Con(DataConId(130), vec![])],
            ),
            HaskellValue::Lit(Literal::LitInt(41)),
        ] {
            assert!(engine
                .resume_with_structural_answer(id, &value, &table)
                .is_err());
            assert_eq!(engine.parked_count(), 1);
            assert_eq!(engine.persistent_roots_count(), roots);
        }
        engine.abort_parked(id).unwrap();
    }

    #[test]
    fn polymorphic_static_maybe_graph_accepts_nothing_only() {
        let mut wire = testing::wire_program();
        wire.constructors = vec![
            mount_constructor("Fixture", "Request", "Fixture", "Effect", 77, 1, 1, vec![]),
            mount_constructor(
                "GHC.Maybe",
                "Nothing",
                "GHC.Maybe",
                "Maybe",
                78,
                1,
                2,
                vec![],
            ),
            mount_constructor(
                "GHC.Maybe",
                "Just",
                "GHC.Maybe",
                "Maybe",
                79,
                2,
                2,
                vec![RuntimeRep::LiftedRef],
            ),
        ];
        let mut kind = testing::identity("Fixture.Types", "Type");
        kind.namespace = "type".into();
        wire.types = prepared_data::type_graph(
            vec![
                TypeNode::Root {
                    domain: RootDomain::ConstructorScheme,
                    binders: vec![SourceBinderFlag::Specified],
                    rendered: "Maybe state".into(),
                },
                TypeNode::Declaration {
                    identity: wire.constructors[1].identity.family.clone(),
                    parameters: vec![ParameterFlag::AnonymousVisible],
                    form: DeclarationForm::Data,
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::Declaration {
                    identity: testing::type_identity(kind),
                    parameters: vec![],
                    form: DeclarationForm::Opaque {
                        head_kind: NominalHeadKind::Constructor,
                        reason: "kind".into(),
                    },
                    restriction: SyntaxRestriction::None,
                },
                TypeNode::NominalApplication,
                TypeNode::Bound(0),
                TypeNode::NominalApplication,
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(1),
                    identity: wire.constructors[1].identity.clone(),
                },
                TypeNode::ConstructorTemplate {
                    constructor: ConstructorId(2),
                    identity: wire.constructors[2].identity.clone(),
                },
            ],
            &[
                (0, 3, TypeEdge::Body),
                (1, 5, TypeEdge::BinderKind(0)),
                (3, 1, TypeEdge::Head),
                (3, 4, TypeEdge::Argument(0)),
                (5, 2, TypeEdge::Head),
                (1, 6, TypeEdge::Constructor(wire.constructors[1].tag)),
                (1, 7, TypeEdge::Constructor(wire.constructors[2].tag)),
                (
                    7,
                    4,
                    TypeEdge::Field {
                        ordinal: 0,
                        source_rep: RuntimeRep::LiftedRef,
                    },
                ),
            ],
            &wire.constructors,
        )
        .expect("polymorphic Maybe constructor templates");
        wire.constructor_replies =
            vec![(ConstructorId(0), ConstructorReply::Static(TypeNodeId(0)))];
        let mut table = DataConTable::new();
        table
            .extend_checked(wire.constructors[1..].iter().map(mount_table_row))
            .unwrap();
        let (mut engine, owner) =
            PreparedEngine::bootstrap(testing::prepare(wire).unwrap()).unwrap();
        let reply = PreparedReplyEvidence::Static {
            owner,
            constructor: DataConId(77),
            node: TypeNodeId(0),
        };
        let id = park_attested_fixture(&mut engine, owner, reply);
        let roots = engine.persistent_roots_count();
        let failure = match engine.resume_with_structural_answer(
            id,
            &HaskellValue::Con(
                DataConId(79),
                vec![HaskellValue::Con(DataConId(78), vec![])],
            ),
            &table,
        ) {
            Err(failure) => failure,
            Ok(_) => panic!("Just demands a value for its universally quantified field"),
        };
        assert!(
            matches!(
                &failure,
                PreparedRuntimeError::AnswerUnconstructible {
                    site: ReplyTarget::Static(DataConId(77)),
                    reason,
                } if reason == &tidepool_repr::type_graph::ConstructionRefusal::Polymorphic.to_string()
            ),
            "{failure:?}"
        );
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(engine.persistent_roots_count(), roots);
        let (programs, machine) = (&engine.programs, &mut engine.machine);
        let value = machine
            .managed_builder(|mut builder| {
                let node = build_structural_node(
                    &HaskellValue::Con(DataConId(78), vec![]),
                    &table,
                    ReplyTarget::Static(DataConId(77)),
                    TypeNodeId(0),
                    &programs[&owner],
                    &mut builder,
                )
                .unwrap();
                builder.finish(RealmId::ROOT, node)
            })
            .unwrap();
        assert!(engine.release(value));
        engine.abort_parked(id).unwrap();
    }

    #[test]
    fn programs_declaring_the_same_effect_constructor_share_one_constructor_reply_witness() {
        let site = 5;
        let (mut engine, first) =
            PreparedEngine::bootstrap(verb_program(site, closed_reply_type(DeclarationForm::Text)))
                .expect("bootstrap");
        let bindings = BindingTable::new();
        let index = BindingIndex::new();
        let second = engine
            .install(
                verb_program(site, closed_reply_type(DeclarationForm::Text)),
                &bindings,
                &index,
                &|_| None,
            )
            .expect("an equivalent duplicate is not a SiteConflict");
        assert_ne!(first, second);
        let witness = engine.constructor_replies[&DataConId(77)];
        assert_eq!(witness.owner, first, "the existing owner stays canonical");

        // Different static type evidence refuses before any native mutation.
        let error = engine
            .install(
                verb_program(6, closed_reply_type(DeclarationForm::Integer)),
                &bindings,
                &index,
                &|_| None,
            )
            .expect_err("a conflicting verb reply refuses the install");
        match error {
            PreparedRuntimeError::ConstructorReplyConflict {
                owner, evidence, ..
            } => {
                assert_eq!(owner, first);
                assert!(matches!(
                    evidence.existing,
                    ConstructorReplyObservation::Static {
                        shape: ReplyTypeObservation::Text,
                        ..
                    }
                ));
                assert!(matches!(
                    evidence.incoming,
                    ConstructorReplyObservation::Static {
                        shape: ReplyTypeObservation::Integer,
                        ..
                    }
                ));
            }
            other => panic!("expected ConstructorReplyConflict, got {other:?}"),
        }
        assert_eq!(engine.programs.len(), 2);
    }

    #[test]
    fn admitted_site_and_verb_survive_multiple_and_final_retirement() {
        let routing = |revision| {
            let prepared = verb_program(revision, closed_reply_type(DeclarationForm::Text));
            let mut wire = prepared_data::wire_from_prepared(&prepared);
            wire.sites = vec![SiteRow {
                site: 7,
                origin: "Fixture.Routing".into(),
                ordinal: 0,
                delivery: SiteDelivery::HostAnswer,
                wire: TypeNodeId(0),
                inputs: vec![],
            }];
            testing::prepare(wire).expect("admitted routing fixture")
        };
        let (mut engine, first) = PreparedEngine::bootstrap(routing(101)).unwrap();
        let bindings = BindingTable::new();
        let index = BindingIndex::new();
        let second = engine
            .install(routing(102), &bindings, &index, &|_| None)
            .unwrap();
        let third = engine
            .install(routing(103), &bindings, &index, &|_| None)
            .unwrap();
        assert_eq!(engine.sites[&7].owner, first);
        assert_eq!(engine.constructor_replies[&DataConId(77)].owner, first);
        assert!(engine.unpin(first));
        assert!(engine.unpin(second));
        engine.quiesce_and_collect_now().unwrap();
        assert!(!engine.programs.contains_key(&first));
        assert!(!engine.programs.contains_key(&second));
        assert_eq!(engine.sites[&7].owner, third);
        assert_eq!(engine.constructor_replies[&DataConId(77)].owner, third);
        assert!(engine.unpin(third));
        engine.quiesce_and_collect_now().unwrap();
        assert!(!engine.programs.contains_key(&third));
        assert!(!engine.sites.contains_key(&7));
        assert!(!engine.constructor_replies.contains_key(&DataConId(77)));
    }

    #[test]
    fn structural_graph_work_refusal_preserves_parked_frame_and_roots() {
        let (mut engine, owner, parked) = park_json_fixture_request(
            Some(ConstructorReply::Static(TypeNodeId(0))),
            0,
            serde_json::Value::Null,
        );
        let parked = parked.expect("fixture parks its authenticated request");
        let roots = engine.persistent_roots_count();
        let (programs, machine) = (&engine.programs, &mut engine.machine);
        let facts = &programs[&owner];
        let root = facts
            .types
            .open_root(
                TypeNodeId(0),
                &mut TypeWorkBudget::new(GraphLimits::default().max_work),
            )
            .unwrap();
        machine
            .managed_builder(|mut builder| {
                let mut visitor = StructuralAnswerVisitor {
                    site: ReplyTarget::Static(DataConId(903)),
                    root,
                    budget: TypeWorkBudget::new(0),
                    facts,
                    builder: &mut builder,
                    frames: vec![],
                    result: None,
                    failure: None,
                    depth: 0,
                };
                assert!(visitor.begin_constructor(DataConId(105), 0).is_err());
                assert!(matches!(
                    visitor.failure,
                    Some(PreparedRuntimeError::AnswerTypeEvidence {
                        source: TypeGraphError::TraversalWork,
                        ..
                    })
                ));
                assert!(visitor.result.is_none());
                let failure = visitor.failure.as_ref().unwrap();
                assert_eq!(failure.kind(), PreparedFailureKind::Rejected);
                assert_eq!(failure.stage(), PreparedFailureStage::Run);
                drop(visitor);
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert_eq!(engine.persistent_roots_count(), roots);
        assert_eq!(engine.parked_count(), 1);
        assert_eq!(
            engine.parked(parked.id).unwrap().1.reply,
            PreparedReplyEvidence::Static {
                owner,
                constructor: DataConId(903),
                node: TypeNodeId(0)
            }
        );
        engine.abort_parked(parked.id).unwrap();
    }

    #[test]
    fn retained_callable_and_parked_frame_preserve_static_evidence_across_collection() {
        let (mut engine, first) =
            PreparedEngine::bootstrap(verb_program(5, closed_reply_type(DeclarationForm::Text)))
                .unwrap();
        let function = engine.machine.retain_top(first, ValueId(0)).unwrap();
        let second = engine
            .install(
                verb_program(6, closed_reply_type(DeclarationForm::Text)),
                &BindingTable::new(),
                &BindingIndex::new(),
                &|_| None,
            )
            .unwrap();
        assert!(engine.unpin(first));
        assert!(engine.unpin(second));
        engine.quiesce_and_collect_now().unwrap();
        assert!(
            engine.programs.contains_key(&first),
            "the retained callable keeps its immutable facts alive"
        );
        assert!(!engine.programs.contains_key(&second));
        let reply = engine
            .classify_reply(
                &HaskellValue::Con(DataConId(77), vec![]),
                &DataConTable::new(),
            )
            .unwrap();
        assert_eq!(
            reply,
            PreparedReplyEvidence::Static {
                owner: first,
                constructor: DataConId(77),
                node: TypeNodeId(0)
            }
        );
        let realm = RealmId::fresh();
        let continuation = engine.machine.retain_handle_value(function, realm).unwrap();
        let id = engine
            .machine
            .park(
                continuation,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply,
                        runner: first,
                        resume_entry: ValueId(0),
                        continuation_rep: continuation.rep(),
                    },
                },
            )
            .unwrap();
        assert!(engine.release(function));
        engine.quiesce_and_collect_now().unwrap();
        assert!(
            engine.programs.contains_key(&first),
            "the parked frame retains its evidence owner separately"
        );
        let (frame_realm, evidence) = engine.parked(id).unwrap();
        assert_eq!(frame_realm, realm);
        assert_eq!(evidence.reply, reply);
        assert_eq!(engine.close_realm(realm), (1, 0));
        assert_eq!(engine.parked_count(), 0);
        assert_eq!(engine.stowed_roots_count(), 0);
        engine.quiesce_and_collect_now().unwrap();
        assert!(!engine.programs.contains_key(&first));
        assert!(!engine.constructor_replies.contains_key(&DataConId(77)));
    }

    #[test]
    fn alpha_stable_polymorphic_reply_evidence_installs_without_weakening_conflicts() {
        let site = 7;
        let stable = polymorphic_reply_type("forall a. a", true);
        let (mut engine, first) =
            PreparedEngine::bootstrap(verb_program(site, stable.clone())).expect("bootstrap");
        let bindings = BindingTable::new();
        let index = BindingIndex::new();
        let second = engine
            .install(
                verb_program(
                    site,
                    polymorphic_reply_type("forall renamed. renamed", true),
                ),
                &bindings,
                &index,
                &|_| None,
            )
            .expect("alpha-stable polymorphic evidence is equivalent");
        assert_ne!(first, second);

        let different = polymorphic_reply_type("forall a. a", false);
        let error = engine
            .install(verb_program(site, different), &bindings, &index, &|_| None)
            .expect_err("different type evidence must remain a conflict");
        assert!(
            matches!(error, PreparedRuntimeError::ConstructorReplyConflict { owner, .. } if owner == first),
            "expected SiteConflict, got {error:?}"
        );
        assert_eq!(engine.programs.len(), 2);
    }

    #[test]
    fn two_engines_sharing_one_registry_the_second_install_is_a_registry_hit() {
        let registry = Arc::new(ImageRegistry::new());
        let bootstrap_site = 30;
        let bootstrap = || {
            PreparedEngine::bootstrap_shared(
                verb_program(bootstrap_site, closed_reply_type(DeclarationForm::Text)),
                RunOptions::default().nursery_bytes,
                Some(Arc::clone(&registry)),
            )
            .expect("independent machine")
        };
        let (mut engine_a, _) = bootstrap();
        let (mut engine_b, _) = bootstrap();
        assert_eq!((registry.misses(), registry.hits()), (1, 1));

        let bindings = BindingTable::new();
        let index = BindingIndex::new();
        let shared_site = 31;

        engine_a
            .install(
                verb_program(shared_site, closed_reply_type(DeclarationForm::Text)),
                &bindings,
                &index,
                &|_| None,
            )
            .expect("engine a compiles and registers the image");
        assert_eq!(
            registry.misses(),
            2,
            "engine a's install is a registry miss"
        );
        assert_eq!(registry.hits(), 1);

        engine_b
            .install(
                verb_program(shared_site, closed_reply_type(DeclarationForm::Text)),
                &bindings,
                &index,
                &|_| None,
            )
            .expect("engine b installs the same content against its own machine");
        assert_eq!(
            registry.hits(),
            2,
            "engine b's install of the same linked program content is a registry hit"
        );
        assert_eq!(registry.misses(), 2, "no second compile happened");
    }
    #[test]
    fn staged_publications_preserve_real_binding_winners_after_private_retirement() {
        use crate::session::world_cell_test_support::DurableBindingWorld;

        let dir = tempfile::tempdir().unwrap();
        let mut lib = super::super::SessionLib::open(
            tidepool_repr::SessionId(81),
            dir.path().join("session"),
        )
        .unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut state = super::super::PersistentSession::new(Some(lib), 1024 * 1024);
        let actor_a = super::super::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/a").unwrap(),
            1,
        )
        .unwrap();
        let actor_b = super::super::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/b").unwrap(),
            1,
        )
        .unwrap();
        let a = DurableBindingWorld::new(&mut state, &actor_a);
        let b = DurableBindingWorld::new(&mut state, &actor_b);
        let public_a = a.source.scope();
        let public_b = b.source.scope();
        let execution_a = a.execute(&mut state, "let a = (99 :: Int)");
        let execution_b = b.execute(&mut state, "let b = (100 :: Int)");
        let private_a = execution_a.private_scope();
        let private_b = execution_b.private_scope();
        let id_a = state.resolve_in(private_a, "a").unwrap().id;
        let id_b = state.resolve_in(private_b, "b").unwrap().id;
        assert_ne!(id_a, id_b);
        let staged_a = a.binding_base(&mut state, &execution_a).stage().unwrap();
        let staged_b = b.binding_base(&mut state, &execution_b).stage().unwrap();
        assert!(matches!(
            state
                .attempt_public_manifest(staged_b, &super::super::PublicationDecision::new(),)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            super::super::PublicManifestCommit::Durable
        ));
        let decision_a = super::super::PublicationDecision::new();
        assert!(matches!(
            state
                .attempt_public_manifest(staged_a, &decision_a)
                .unwrap(),
            crate::session::PublicationAttempt::Settled(
                super::super::PublicManifestCommit::Durable
            )
        ));
        assert_eq!(state.retire_scope(private_a).roots_released, 0);
        assert_eq!(state.retire_scope(private_b).roots_released, 0);
        drop((execution_a, execution_b));
        state
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(state.resolve_in(public_a, "a").unwrap().id, id_a);
        assert_eq!(state.resolve_in(public_b, "b").unwrap().id, id_b);
        for (scope, name, expected) in [(public_a, "a", 99), (public_b, "b", 100)] {
            let handle = state.resolve_in(scope, name).unwrap().value.handle;
            let CodegenPreparedOuter::Constructor { fields, .. } = state
                .prepared_mut()
                .unwrap()
                .inspect_retained(handle.raw())
                .expect("published binding remains a live constructor after private retirement");
            assert!(
                matches!(fields.as_slice(), [PreparedResult::Scalar(value)] if *value == expected)
            );
        }

        let graph = crate::session::recovery_test_fixture::graph(state.lib());
        let a = graph.public_binding_tombstones(&actor_a).unwrap();
        let b = graph.public_binding_tombstones(&actor_b).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(b.len(), 1);
        assert_eq!(a[0].name, "a");
        assert_eq!(a[0].winner.variable, id_a.raw());
        assert_eq!(b[0].name, "b");
        assert_eq!(b[0].winner.variable, id_b.raw());
        let cold = crate::session::recovery::load_domain_graph(
            Arc::new(crate::session::RunRecoveryStore::open(recovery.store.path()).unwrap()),
            crate::session::RecoveryDomainId::Root,
        )
        .unwrap();
        assert_eq!(cold.public_binding_tombstones(&actor_a).unwrap(), a);
        assert_eq!(cold.public_binding_tombstones(&actor_b).unwrap(), b);
    }
    include!("prepared/package_original_caf_tests.rs");
}
