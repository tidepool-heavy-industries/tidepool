//! Resident notebook sessions. Authored declarations use the original bytes,
//! observations and reserved identity from a single checked World item.
//! Publication composes exact selections over those immutable originals.
//! Each scope has its own lexical tip in the library's declaration graph.

mod admission;
mod source_admission;
pub use source_admission::{
    ConfirmedSourcePublication, OwnSourceFenceReopened, RuntimeSourceAdmission,
    RuntimeSourceCompilerTransaction, RuntimeSourceFence, RuntimeSourceFenceTransition,
    RuntimeSourceLeaseClaim, RuntimeSourcePublicationPrerequisite, RuntimeSourcePublicationView,
    RuntimeSourceReopen, RuntimeSourceRetirementProof, SourceAdmissionError, SourceAdmissionHook,
    SourceAdmissionPhase, SourceFenceTransitionFailure,
};
mod binding_table;
mod dialect;
mod generation_lease;
pub use generation_lease::GenerationExhausted;
#[cfg(test)]
use resident::exact_recovery_acceptance_tests;
pub mod facade;
mod lexical_projection;
#[cfg(test)]
mod prepared_target_tests;
mod published_source;
#[cfg(test)]
mod recovery_test_fixture;
pub use lexical_projection::CertifiedDeclarationProjection;
pub use published_source::{
    finish_admitted_published_source_world, run_admitted_published_source_world,
    AdmittedPublishedSourceWorld, CompletedPublishedSourceWorld, InstalledSourcePublication,
    PendingPublishedSourceOriginals, PreparedPublishedSourceWorld, RuntimePublishedSource,
};
pub mod inspection;
mod paired_publication;
pub mod persistent;
mod planned_cell;
pub mod prepared;
mod publication;
mod recovery;
mod recovery_hydration;
pub mod recovery_store;
pub use recovery_hydration::{
    RecoveredDomainPresence, RecoveryRunAuthority, RecoverySuccessorAuthority,
};
pub use recovery_store::{
    DomainSnapshotRoot, NativeStoreStatus, ProviderTransition, PublicSurfaceRoot, RecoveryDomainId,
    RecoveryDomainState, RecoveryPublicOwnerState, RecoverySnapshotIdentity, RunRecoveryStore,
    StoreDisposition, StoreError, StoreErrorKind, StoreRefusal, StoreRevision,
};
fn complete_native_transition(
    ticket: Option<recovery_store::OwnedTransition>,
) -> Result<(), SessionError> {
    #[cfg(test)]
    check_native_transition_fault()?;
    ticket
        .map(recovery_store::OwnedTransition::complete_blocking)
        .transpose()
        .map(|_| ())
        .map_err(|error| SessionError::RecoveryStore(Box::new(error)))
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum NativeTransitionTestFault {
    Refuse,
    Panic,
}

#[cfg(test)]
thread_local! {
    static NATIVE_TRANSITION_FAULT: std::cell::RefCell<Option<(usize, NativeTransitionTestFault)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn check_native_transition_fault() -> Result<(), SessionError> {
    let fault = NATIVE_TRANSITION_FAULT.with(|slot| {
        let mut slot = slot.borrow_mut();
        match slot.as_mut() {
            Some((remaining, _)) if *remaining > 0 => {
                *remaining -= 1;
                None
            }
            Some(_) => slot.take().map(|(_, fault)| fault),
            None => None,
        }
    });
    match fault {
        Some(NativeTransitionTestFault::Panic) => panic!("native transition completion test panic"),
        Some(NativeTransitionTestFault::Refuse) => Err(SessionError::StaleStagedDeclaration),
        None => Ok(()),
    }
}

#[cfg(test)]
fn with_native_transition_fault<R>(
    skip: usize,
    fault: NativeTransitionTestFault,
    action: impl FnOnce() -> R,
) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            NATIVE_TRANSITION_FAULT.with(|slot| slot.borrow_mut().take());
        }
    }
    NATIVE_TRANSITION_FAULT.with(|slot| {
        assert!(slot.borrow_mut().replace((skip, fault)).is_none());
    });
    let _reset = Reset;
    action()
}

pub mod registry;
pub mod render;
pub mod resident;
#[cfg(test)]
pub(in crate::session) use resident::world_cell_test_support;
pub use resident::{
    CompiledActivationRenderer, RendererAccess, RendererProductionFailure, SharedActivationRenderer,
};
pub mod turn;
pub mod view;
pub mod workbench;

pub use dialect::{
    declaration_pragmas, generated_support_pragmas, standalone_declaration_pragmas, EVAL_PRAGMAS,
};

pub use inspection::{
    finish_admitted_compiler_world, finish_admitted_world_inspection, run_admitted_compiler_world,
    run_admitted_inspections, run_admitted_world_inspection, run_admitted_world_scope_inspection,
    run_inspections, AdmittedInspectionInputs, AdmittedInspectionWorld, ClassMethodInfo,
    CompletedCompilerWorld, CompletedInspectionWorld, ConstructorInfo, DeclarationInfo, FieldInfo,
    IdentifierInfo, IdentifierNamespace, IdentifierRef, InfoEntry, InspectionActorObservation,
    InspectionAvailability, InspectionQuery, InspectionRequest, InspectionRequestIdentity,
    InspectionResult, InspectionScopeSnapshot, NameNamespace, NameQuery, NameScope, QueryError,
    ScopeBindingsAnswer, ScopeProvenance, TypeExpression, TypeInfo, TypeMatch, TypeMatchQuality,
    WorldInspectionError, SCOPE_BINDING_LIMIT,
};

pub use persistent::{
    DeclarationPlaneCommit, DurablePublicBootstrap, MachineLease, PersistentSession,
    PublicVisibilitySnapshot, ScopeRetirement,
};

pub use admission::{
    CapturedCheckpointScope, CellAdmissionWork, DiscardedPrivateBinding, DiscardedPrivateWrites,
    HostCarrierAdmissionFailure, HostCellPreparation, HostInputVisibility, PendingHostValueWrite,
    PrivateCellPreparation, PrivateExecutionAdmission, PrivateExecutionCleanup,
    PrivateExecutionCleanupProgress, PrivateHostCarrierPreparation, PrivatePreparationSnapshot,
    PrivatePreparationWork, ReservedNotebookScope, ResidentSessionWork, RuntimeCellAdmission,
    RuntimeCheckedItemAdmission, RuntimeCheckedPrefix, RuntimeCheckedPrefixSnapshot,
    RuntimeCheckedReturnOwner, RuntimeDurablePublicReadiness, RuntimeHostBindingAdmission,
    RuntimeLexicalScopeLease, RuntimeOriginalSource, RuntimeScopeDisposal,
    SupersededCompilerProgress, SupersededPrivateExecution, UnpublishedNotebookScope,
};
pub use paired_publication::FrozenWorldExecution;
pub use paired_publication::{
    AcceptedDeclarationPublication, CertifiedDeclarationPublication, DeclarationPublicationBase,
    DeclarationPublicationRejection, ExecutionPublication, RejectedDeclarationPublication,
};
pub use planned_cell::{
    RuntimeCellPlanReservation, RuntimePlannedCellItem, RuntimePlannedCellItemKind,
    RuntimePlannedCellSlot,
};
pub use prepared::{
    AuthenticatedSiteTypes, CancelHandle, CertifiedTargetOwnershipRefusal, MajorCollectionOutcome,
    MissingHistoricalNativeSource, PreparedEngine, PreparedFailureKind, PreparedFailureStage,
    PreparedRequestDeclaration, PreparedRuntimeError, PreparedSettlement, PreparedSourceEntry,
    RealmId, RequestCompileAnnotations, RuntimeCompileInputs, SiteTypeEvidence,
};
pub use publication::{
    PublicationCancellation, PublicationClaim, PublicationDecision, PublicationPhase,
};
// Composition roots wire the sessions' shared immutable native image cache
// through [`resident::ResidentSession::unbootstrapped_with_images`].
pub use tidepool_codegen::prepared_program::ImageRegistry;

pub use recovery::{
    observe_declaration_domain, DeclarationDomainObservation, DeclarationObservation,
    DeclarationRecoveryReport, RecoveryArtifactClosure, RecoveryExport, RecoveryExportKind,
    RecoveryFormatRefusal, RecoveryInstanceEvidence, RecoveryInstanceInventory, RecoveryNodeKind,
    RecoveryPublicOwner, RecoverySymbolIdentity, RestoredDeclaration, UnavailableBinding,
};

pub use registry::{
    fresh_session_id, Checkout, CheckoutError, OwnedCheckout, SessionObservationError,
    SessionRegistry, SessionRemovalObserver, SessionRemovalWait, Slot, SlotKind,
};

/// The console-output buffer an effect handler writes into and a turn driver
/// drains when a turn yields. Abstracted so this crate stays below the server
/// crate that owns the concrete buffer (`tidepool_mcp::CapturedOutput`). The
/// buffer is `Clone` (Arc-backed) so the eval thread and the driver share one.
pub trait OutputSink: Clone + Send + 'static {
    /// Take all buffered lines, clearing the buffer.
    fn drain(&self) -> Vec<String>;
    /// Copy the buffered lines without clearing (a suspension keeps computing).
    fn snapshot(&self) -> Vec<String>;
}

pub use facade::{ExactExportError, ExactExportSurface, ExactFacadeError, MaterializedFacade};

pub use resident::{
    truncate_preview_at_line, ActivationDisplayOwners, ActivationInputRefusal,
    CompiledActivationPreview, HostBindingPrototype, HostBindingType, HostCarrier, HostPayload,
    MountedActivationInput, NotebookContinuationCleanup, PreparedHostCarrier,
    PreparedSourceStartupEntry, PreparedStartupEntry, ProgramProvenance, ProgramProvenanceError,
    RequestReceiverEntry, ResidentContinuationEvent, ResidentError, ResidentHole, ResidentOutcome,
    ResidentParcel, ResidentResumeError, ResidentSession, ResidentSessionResidency, RootCustody,
    RuntimeActivationInput, RuntimeActivationInputAdmission, RuntimeActivationPreviewAdmission,
    RuntimeProgressPublication, RuntimeResultParcel, RuntimeResultPublication, SessionRunContext,
    TerminalTransferCompletion,
};

pub use view::{hide_preamble_exports, HaskellTypeSource, SessionCompileView, SourceImports};

pub use workbench::WorkbenchPresentationOutcome;
pub use workbench::{
    classify_workbench_item, escape_workbench_haskell_string, normalize_workbench_input,
    resident_cell_check_template, resident_workbench_templates, resident_world_cell_environment,
    run_block_sequence, ActorOutputReference, BlockExecution, BlockSequenceOutcome, CommittedBlock,
    MetaCommandLine, ParsedBlock, WorkSequence, WorkbenchBinding, WorkbenchBindingKind,
    WorkbenchCellItemKind, WorkbenchCellSourceItem, WorkbenchDiscovery, WorkbenchDisplayOutput,
    WorkbenchDisplayPage, WorkbenchDisplayPublication, WorkbenchDisplayPublicationIdentity,
    WorkbenchExecutionId, WorkbenchFailureLayer, WorkbenchFailurePoint, WorkbenchItem,
    WorkbenchItemReceipt, WorkbenchItemStatus, WorkbenchNotPublishedReason,
    WorkbenchOperationDisposition, WorkbenchOperationId, WorkbenchOperationReceipt,
    WorkbenchPublicationOutcome, WorkbenchResponse, WorkbenchRunStatus, WorkbenchTerminalTransfer,
};

pub use turn::{
    ambiguous_type_advice, assemble_bind_module, assemble_expression_module,
    assemble_inspection_module, assemble_opaque_expression_module, classify_block,
    constructor_advice, enable_no_monomorphism_restriction, insert_preamble_imports,
    place_turn_stmt, prepared_scaffold_binding, render_cell_compile_error,
    render_cell_compile_rejection, render_template, render_turn_compile_error,
    render_turn_compile_rejection, resume_import_targets, run_turn, turn_user_code_line_range,
    turn_user_code_offset, with_resume_import, BoundBinder, CellAnalysisItem,
    CellAnalysisSourceItem, CellCheck, CellCheckCause, CellCheckFailure, CellSourceSpan,
    CheckedBinderPin, CheckedExpressionPlan, CompileRejection, CompiledTurn, DeclarationReceipt,
    DeclarationSource, ExpressionLift, HostBindingAuthority, LocatedImport, LocatedPragma,
    PragmaKind, SettledCellProgram, SourcePrologue, TemplateSelector, TurnClassification, TurnCode,
    TurnFailure, TurnKind, TurnRequest, TurnResult, TurnTemplate, ValueTier, AMBIGUOUS_TYPE_ADVICE,
    CELL_PURE_DISPATCH_ADVICE, DECL_TEMPLATE_SOURCE, PREAMBLE_DEFAULT_DECL, PREAMBLE_IMPORT_MARKER,
    PREPARED_SCAFFOLD_TARGET,
};

/// Host-visible reentry state for one resident session.
///
/// This is an observation, not admission authority: the next operation must
/// still acquire the registry checkout and pass the machine's own reuse guard.
/// Source-only recovery is a separate declaration-environment transition and never
/// changes an unavailable machine into a reusable one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidentSessionState {
    /// No machine has been bootstrapped yet; a first admitted entry may create it.
    Uninitialized,
    /// The existing machine can safely accept another explicitly submitted entry.
    Reusable,
    /// A checkout currently owns the machine, so reentry must not overtake it.
    Running,
    /// Heap or code integrity is uncertain, or the registry retained a terminal slot.
    Unavailable,
    /// The registry no longer owns this session incarnation.
    Gone,
}

mod notebook_generation;
pub use notebook_generation::{
    ActiveNotebookGeneration, ComposedPromptSnapshot, DurableGenerationReferences,
    GenerationArtifactReference, NotebookGenerationError, NotebookGenerationId,
    PreparedNotebookGeneration, PreparedNotebookGenerationWithWorld,
};

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tidepool_codegen::scope::ScopeId;
use tidepool_repr::{Generation, SessionId, SessionModule, SessionVarId};

pub use render::{
    subtract_import_list_names, DeclLog, DeclTurn, DeclarationKind, ExportItem, ModuleEnv,
};

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum DurablePublicAdmissionFailure {
    #[error("durable graph is absent")]
    MissingGraph,
    #[error("durable run owner is absent")]
    MissingRunOwner,
    #[error("canonical owner surface is absent")]
    MissingSurface,
    #[error("bootstrap seal belongs to a different runtime, scope, or machine")]
    BootstrapIdentity,
    #[error("canonical surface changed after bootstrap admission")]
    BootstrapSurface,
    #[error("publication is not durably confirmed")]
    Unconfirmed,
    #[error("canonical scope differs: mapped={mapped:?}")]
    Scope { mapped: Option<ScopeId> },
    #[error("declaration tip differs: published={published:?}, current={current:?}")]
    DeclarationTip {
        published: Option<Generation>,
        current: Option<Generation>,
    },
    #[error("public visibility epoch differs: published={published}, current={current}")]
    Epoch { published: u64, current: u64 },
    #[error("published manifest is not recognized")]
    UnrecognizedManifest,
    #[error("published manifest has {count} unavailable artifacts")]
    ArtifactLoss { count: usize },
    #[error("published manifest checksum differs: published={published:?}, current={current:?}")]
    ManifestChecksum { published: String, current: String },
}

/// Mutable runtime conditions checked by the owning transition on session re-entry.
/// Immutable fact and permission failures retain their own error types.
#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionTransitionReason {
    #[error("the runtime owner or its epoch changed")]
    OwnerChanged,
    #[error("the runtime scope was revoked")]
    ScopeRevoked,
    #[error("the execution is in the wrong phase")]
    WrongPhase,
    #[error("the retained source was revoked")]
    SourceRevoked,
    #[error("the retained runtime value is unavailable")]
    RetainedValueUnavailable,
    #[error("the prepared value or its checked row changed")]
    PreparedValueChanged,
    #[error("the public publication baseline changed")]
    PublicBaselineChanged,
}

/// Incompatible immutable facts at declaration projection and commit admission.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum DeclarationFactsFailure {
    #[error("authored declaration {generation:?} has incompatible original owner {actual:?}")]
    AuthoredOwner {
        generation: Generation,
        actual: tidepool_toolchain::declaration_join::ExactModuleIdentity,
    },
    #[error("declaration projection has no selected original interface for {original:?}")]
    MissingOriginalInterface {
        original: tidepool_toolchain::declaration_join::ExactModuleIdentity,
    },
    #[error("declaration context has no original artifact {original:?}")]
    MissingOriginalArtifact {
        original: tidepool_toolchain::artifact_inventory::ArtifactId,
    },
    #[error("declaration in scope {scope:?} omits selected published source facts")]
    PublishedSourceSelectionMissing { scope: ScopeId },
    #[error("authored declaration generation differs: expected={expected:?}, actual={actual:?}")]
    AuthoredGeneration {
        expected: Generation,
        actual: Generation,
    },
    #[error("authored declaration {generation:?} parent differs: expected={expected:?}, actual={actual:?}")]
    AuthoredParent {
        generation: Generation,
        expected: Generation,
        actual: Generation,
    },
    #[error("declaration {generation:?} has unavailable or non-preceding parent {parent:?}")]
    InvalidParent {
        generation: Generation,
        parent: Generation,
    },
    #[error("joined declaration does not certify reserved generation {generation:?}")]
    JoinedGeneration { generation: Generation },
}

#[derive(thiserror::Error, Debug)]
pub enum SessionError {
    #[error("work residency belongs to a different resident session")]
    ForeignSessionResidency,
    #[error("initial notebook facade selection changed or was adopted after World publication")]
    InitialNotebookFacadesChanged,
    #[error(transparent)]
    DeclarationFacts(#[from] DeclarationFactsFailure),
    #[error(transparent)]
    TransitionRefused(#[from] SessionTransitionReason),
    #[error(transparent)]
    SourceAdmission(#[from] SourceAdmissionError),
    #[error(transparent)]
    NotebookGeneration(#[from] NotebookGenerationError),
    #[error(transparent)]
    GenerationExhausted(#[from] GenerationExhausted),
    #[error(transparent)]
    InvalidBindingIdentity(#[from] tidepool_codegen::binding_table::BindingIdentityError),
    /// Filesystem I/O failure (creating the session root, writing/reading a
    /// gen module, etc.).
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The compiler/extractor boundary rejected the declaration turn. Keep
    /// the original variant intact: callers must be able to distinguish real
    /// GHC diagnostics from missing, malformed, or unreadable artifacts.
    #[error(transparent)]
    Compile(#[from] crate::CompileError),
    /// The toolchain itself is misconfigured — no extract, no stdlib, or a
    /// skewed extract/stdlib pair. Never caused by the user's declaration.
    #[error("toolchain: {0}")]
    Toolchain(#[from] crate::toolchain::ToolchainError),
    /// A scoped mutation targeted an unissued or retired scope.
    #[error("scope {0:?} is not live (never minted, or already retired)")]
    DeadScope(ScopeId),
    #[error("host binding {binding} conflicts with a visible value in scope {scope:?}")]
    HostBindingNameCollision { scope: ScopeId, binding: String },
    #[error("session has no persistent declaration library")]
    MissingDeclarationLibrary,
    #[error("scope {0:?} has no current published compiler world")]
    MissingPublishedCompilerWorld(ScopeId),
    #[error("scope {0:?} has no certified selected declaration facade for its compiler world")]
    UncertifiedCompilerWorldDeclaration(ScopeId),
    #[error("world-owned execution requires service cell preparation")]
    WorldCellRequiresServicePreparation,
    #[error("world execution requires a SAME-certified checked World CellProgram capability")]
    WorldCellCheckedProgramCapabilityMissing,
    #[error("world cell item {ordinal} requires a SAME-certified per-item successor capability")]
    WorldCellSuccessorCapabilityMissing { ordinal: usize },
    #[error("world execution public semantic base changed before atomic installation")]
    WorldCellPublicationBaseStale,
    #[error("private publication has no completed checked cell or unchanged compiler basis")]
    WorldCellPublicationIncomplete,
    #[error("live value module {0:?} has no retained compiler-certified interface")]
    MissingRetainedValueInterface(SessionModule),
    #[error("staged public manifest belongs to a different session, actor, or manifest")]
    WrongPublicManifestTicket,
    #[error("durable public admission owner={owner:?}, scope={scope:?}: {reason}")]
    InvalidDurablePublicAdmission {
        owner: RecoveryPublicOwner,
        scope: ScopeId,
        reason: DurablePublicAdmissionFailure,
    },
    #[error("recovery initialization for scope {scope:?}: {reason}")]
    InvalidRecoveryInitialization {
        scope: ScopeId,
        reason: RecoveryInitializationFailure,
    },
    #[error(
        "host carrier admission owner={owner}, epoch={owner_epoch}, scope={scope:?}: {reason}"
    )]
    InvalidHostCarrierAdmission {
        owner: uuid::Uuid,
        owner_epoch: u64,
        scope: ScopeId,
        reason: HostCarrierAdmissionFailure,
    },
    #[error("private value replacement requires a certified lexical overlay")]
    UnsupportedPrivateValueReplacement,
    #[error("public binding promotion failed preflight: {0:?}")]
    InvalidPublicBindingPromotion(tidepool_codegen::binding_table::BindingPromotionError),
    #[error(
        "staged declaration no longer matches this session's live declaration or value environment"
    )]
    StaleStagedDeclaration,
    #[error(transparent)]
    RecoveryStore(Box<recovery_store::StoreError>),
    #[error(transparent)]
    RecoveryStoreRefused(recovery_store::StoreRefusal),
    #[error(transparent)]
    RecoverySnapshot(Box<tidepool_toolchain::exact_context::SnapshotError>),
    #[error(transparent)]
    RecoveryArtifacts(Box<tidepool_toolchain::declaration_join::RecoveryInventoryError>),
    /// A durable source-recovery manifest was unreadable, from a future or
    /// retired schema, corrupt, or could not be published. This artifact is
    /// never silently reset: it is the authoritative record of which source
    /// may be replayed without repeating effects.
    #[error("declaration recovery manifest {}: {detail}", path.display())]
    RecoveryManifest { path: PathBuf, detail: String },
    #[error("recovery manifest {} has unsupported format: {refusal:?}", path.display())]
    RecoveryFormatRefused {
        path: PathBuf,
        refusal: RecoveryFormatRefusal,
    },
    #[error("recovery inventory admission at {} refused: {cause}", path.display())]
    RecoveryInventoryRefused {
        path: PathBuf,
        cause: tidepool_toolchain::recovery_artifacts::RecoveryAdmissionFailure,
    },
}

impl From<tidepool_codegen::binding_table::BindingPromotionError> for SessionError {
    fn from(error: tidepool_codegen::binding_table::BindingPromotionError) -> Self {
        match error {
            tidepool_codegen::binding_table::BindingPromotionError::DeadScope(scope) => {
                Self::DeadScope(scope)
            }
            error => Self::InvalidPublicBindingPromotion(error),
        }
    }
}

impl From<tidepool_codegen::binding_table::BindingScopeMutationError> for SessionError {
    fn from(error: tidepool_codegen::binding_table::BindingScopeMutationError) -> Self {
        use tidepool_codegen::binding_table::BindingScopeMutationError;
        match error {
            BindingScopeMutationError::Identity(error) => Self::InvalidBindingIdentity(error),
            BindingScopeMutationError::Selection(error) => error.into(),
        }
    }
}

#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryInitializationFailure {
    #[error("the root scope cannot be a fresh actor placement")]
    RootScope,
    #[error("the fresh placement already has declarations at {0:?}")]
    DeclarationTip(Generation),
    #[error("the fresh placement already exposes {0} value bindings")]
    ValueBindings(usize),
    #[error("the fresh placement still retains {0} heap value bindings")]
    RetainedValueBindings(usize),
    #[error("native dependencies have no owning initialization seal")]
    MissingSeal,
    #[error("native dependencies differ from the original initialization")]
    ChangedNativeDependencies,
    #[error("an initialization dependency is unavailable in the owning native machine")]
    UnavailableNativeDependency,
    #[error("the initialization belongs to a different library, manifest owner, scope, or runtime epoch")]
    ForeignSeal,
    #[error("the manifest has an unconfirmed publication")]
    UnconfirmedPublication,
    #[error("a durable public owner is already mapped in this runtime")]
    ExistingPublicOwner,
    #[error("the successor incarnation is already published")]
    ExistingSuccessor,
    #[error("the successor repeats the predecessor incarnation")]
    RepeatedIncarnation,
}

/// Exact runtime issuing owner and incarnation. Epoch changes fence all held work.
#[derive(Clone)]
pub struct OwnerStamp {
    owner: Arc<admission::RuntimeAdmissionOwner>,
    epoch: u64,
}
impl OwnerStamp {
    fn capture(owner: &Arc<admission::RuntimeAdmissionOwner>) -> Self {
        Self {
            owner: owner.clone(),
            epoch: owner.epoch(),
        }
    }
    fn matches(&self, owner: &Arc<admission::RuntimeAdmissionOwner>) -> bool {
        Arc::ptr_eq(&self.owner, owner) && self.epoch == owner.epoch()
    }

    fn same_identity(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.owner, &other.owner) && self.epoch == other.epoch
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PublicationViewWitness {
    key: persistent::ScopeVersion,
    logical: [u8; 32],
}

impl PublicationViewWitness {
    fn is_current(&self, session: &PersistentSession, scope: ScopeId) -> bool {
        session.scope_version(scope).as_ref() == Some(&self.key)
            && session.has_lib()
            && session
                .lib()
                .tips
                .get(&scope)
                .and_then(|tip| tip.inspection_world.live())
                .is_some_and(|association| association.world.logical_id() == &self.logical)
    }

    fn version_fact(&self) -> serde_json::Value {
        serde_json::json!({ "world": self.logical })
    }
}

/// One coherent durable graph, compare-and-swap revision and reserved ceiling.
#[derive(Clone)]
pub struct DurableWriteBase {
    owner: RecoveryPublicOwner,
    manifest_owner: Arc<recovery_hydration::OwnedRecoveryManifest>,
    domain: recovery_store::RecoveryDomainId,
    graph: recovery::RecoveryGraph,
    store_revision: StoreRevision,
    allocation_ceiling: Generation,
    artifact_root: PathBuf,
    final_source_instances: recovery::RecoverySourceInstances,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingPublicationPolicy {
    ExactPromotion,
    ActivationInput(SessionVarId),
}

/// Each attempt observes a public predecessor and write base for one frozen
/// private execution. A retry never reselects its writes, leases or caller.
#[derive(Clone)]
pub struct PublicManifestBase {
    intent: Arc<FrozenWorldExecution>,
    expected_public: PublicVisibilitySnapshot,
    public_view: PublicationViewWitness,
    session: SessionId,
    path: PathBuf,
    target: PublicPublicationBaseline,
}

#[derive(Clone)]
enum PublicPublicationBaseline {
    Durable(DurableWriteBase),
    Ephemeral,
}

/// Affine certificate retained across storage-only contention.
pub enum CertifiedPublication {
    Bindings(PublicManifestBase),
    Declarations(AcceptedDeclarationPublication),
}
impl CertifiedPublication {
    fn base(&self) -> &PublicManifestBase {
        match self {
            Self::Bindings(base) => base,
            Self::Declarations(accepted) => &accepted.base.public,
        }
    }
    fn base_mut(&mut self) -> &mut PublicManifestBase {
        match self {
            Self::Bindings(base) => base,
            Self::Declarations(accepted) => &mut accepted.base.public,
        }
    }
    pub fn stage(self) -> Result<StagedPublicManifest, SessionError> {
        match self {
            Self::Bindings(base) => base.stage(),
            Self::Declarations(accepted) => accepted.stage(),
        }
    }
}

pub enum PublicationAttempt {
    Settled(PublicManifestCommit),
    Rebase(Arc<FrozenWorldExecution>),
    RestageMetadata(CertifiedPublication),
}

static_assertions::assert_not_impl_any!(CertifiedPublication: Clone, Copy);
static_assertions::assert_not_impl_any!(StagedPublicManifest: Clone, Copy, std::ops::Deref);

enum PublicationTarget<T> {
    Durable(T),
    Ephemeral,
}

/// A durable ticket can only refresh against an installed graph whose
/// revision and contents still match the physical store.
enum PublicationStorage<'a> {
    Ephemeral,
    Durable {
        captured: &'a DurableWriteBase,
        live: &'a DurableDeclarationGraph,
    },
}

type ReadyPublicationTarget = PublicationTarget<recovery::StagedCompilerContextPublication>;

/// Work performed by the immutable metadata block materializers for this
/// publication. Compiler work and raw artifact materialization are separate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct RecoveryPublicationWork {
    pub changed_entries: u64,
    pub staged_blocks: u64,
    pub staged_bytes: u64,
    pub offered_bytes: u64,
    /// `materialize_value` output; upstream HAMT/key encoding is excluded.
    pub serialized_bytes: u64,
    pub cid_validation_bytes: u64,
}

/// Immutable blocks prepared outside checkout. Only the issuing session
/// can compare their predecessors and commit the resulting transaction.
pub struct StagedPublicManifest(StagedPublication);

// Keep the certificate and its exact staged product together. A join also
// owns the resident declaration, even on a session without recovery storage.
enum StagedPublication {
    Bindings {
        base: PublicManifestBase,
        target: PublicationTarget<recovery::StagedBindingSurface>,
    },
    Declarations {
        accepted: AcceptedDeclarationPublication,
        target: ReadyPublicationTarget,
        declaration: paired_publication::PreparedDeclarationPublication,
    },
}

impl StagedPublicManifest {
    fn base(&self) -> &PublicManifestBase {
        match &self.0 {
            StagedPublication::Bindings { base, .. } => base,
            StagedPublication::Declarations { accepted, .. } => &accepted.base.public,
        }
    }

    pub fn reserved_generation(&self) -> Option<Generation> {
        match &self.0 {
            StagedPublication::Bindings { .. } => None,
            StagedPublication::Declarations { accepted, .. } => {
                Some(accepted.reserved_generation())
            }
        }
    }
    /// Per-ticket durable work; ephemeral staging performs no recovery I/O.
    pub fn recovery_work(&self) -> RecoveryPublicationWork {
        match &self.0 {
            StagedPublication::Bindings {
                target: PublicationTarget::Durable(staged),
                ..
            } => staged.work(),
            StagedPublication::Declarations {
                target: PublicationTarget::Durable(staged),
                ..
            } => staged.work(),
            StagedPublication::Bindings {
                target: PublicationTarget::Ephemeral,
                ..
            }
            | StagedPublication::Declarations {
                target: PublicationTarget::Ephemeral,
                ..
            } => RecoveryPublicationWork::default(),
        }
    }
}

/// Terminal publication settlement. Retryable work is retained by PublicationAttempt.
#[derive(Debug)]
pub enum PublicManifestCommit {
    Cancelled,
    Refused { error: Box<SessionError> },
    RecoveryRequired { error: Box<SessionError> },
    Durable,
    Ephemeral,
}

#[cfg(test)]
pub(super) fn settled_manifest_attempt(attempt: PublicationAttempt) -> PublicManifestCommit {
    match attempt {
        PublicationAttempt::Settled(commit) => commit,
        PublicationAttempt::Rebase(_) => {
            panic!("expected terminal publication, received semantic rebase")
        }
        PublicationAttempt::RestageMetadata(_) => {
            panic!("expected terminal publication, received metadata restage")
        }
    }
}

/// The capability issued with a confirmed durable owner publication.
pub enum DurablePublicOwnerPublication {
    Committed(Arc<RuntimeDurablePublicReadiness>),
    CommittedContinuing {
        readiness: Arc<RuntimeDurablePublicReadiness>,
        cancellation_pending: bool,
    },
    Refused {
        error: Box<SessionError>,
    },
    RecoveryRequired {
        error: Box<SessionError>,
    },
}

impl DurablePublicOwnerPublication {
    fn into_manifest_commit(self) -> PublicManifestCommit {
        match self {
            Self::Committed(_) | Self::CommittedContinuing { .. } => PublicManifestCommit::Durable,
            Self::Refused { error } => PublicManifestCommit::Refused { error },
            Self::RecoveryRequired { error } => PublicManifestCommit::RecoveryRequired { error },
        }
    }
}

fn durable_owner_disposition(
    outcome: recovery_store::StoreDisposition<Arc<RuntimeDurablePublicReadiness>>,
) -> DurablePublicOwnerPublication {
    match outcome {
        recovery_store::StoreDisposition::Committed(readiness) => {
            DurablePublicOwnerPublication::Committed(readiness)
        }
        recovery_store::StoreDisposition::Refused(reason) => {
            DurablePublicOwnerPublication::Refused {
                error: Box::new(SessionError::RecoveryStoreRefused(reason)),
            }
        }
        recovery_store::StoreDisposition::RecoveryRequired(error) => {
            DurablePublicOwnerPublication::RecoveryRequired {
                error: Box::new(SessionError::RecoveryStore(Box::new(error))),
            }
        }
    }
}

fn publication_disposition<T>(
    outcome: recovery_store::StoreDisposition<T>,
) -> Result<T, PublicManifestCommit> {
    match outcome {
        recovery_store::StoreDisposition::Committed(value) => Ok(value),
        recovery_store::StoreDisposition::Refused(reason) => Err(PublicManifestCommit::Refused {
            error: Box::new(SessionError::RecoveryStoreRefused(reason)),
        }),
        recovery_store::StoreDisposition::RecoveryRequired(error) => {
            Err(PublicManifestCommit::RecoveryRequired {
                error: Box::new(SessionError::RecoveryStore(Box::new(error))),
            })
        }
    }
}

impl PublicManifestBase {
    /// Replay only the winning private writes after the observed public frame.
    fn binding_updates(&self) -> impl Iterator<Item = &(String, SessionVarId)> + Clone {
        self.expected_public
            .bindings()
            .iter()
            .chain(self.intent.native_writes())
    }

    /// Stage the exact binding and native source-instance winners captured by
    /// the session owner. This encodes bytes without borrowing the machine.
    pub fn stage(self) -> Result<StagedPublicManifest, SessionError> {
        let target = match &self.target {
            PublicPublicationBaseline::Ephemeral => PublicationTarget::Ephemeral,
            PublicPublicationBaseline::Durable(base) => PublicationTarget::Durable(
                base.graph
                    .stage_binding_surface(
                        &base.owner,
                        self.session,
                        self.binding_updates(),
                        base.final_source_instances.clone(),
                    )
                    .map_err(|error| recovery::graph_error(&self.path, error))?,
            ),
        };
        Ok(StagedPublicManifest(StagedPublication::Bindings {
            base: self,
            target,
        }))
    }
}

/// Retaining an authored body preserves its exact live bindings even when the
/// lexical projection offers only its interface and selects no executable groups.
fn authored_native_dependencies(
    context: &tidepool_toolchain::declaration_join::ExactDeclarationContext,
    original: tidepool_toolchain::artifact_inventory::ArtifactId,
) -> Result<Vec<recovery::RecoveryLiveDependency>, SessionError> {
    let owner = context
        .artifact_view()
        .descriptors()
        .into_iter()
        .find(|descriptor| descriptor.id == original)
        .ok_or(DeclarationFactsFailure::MissingOriginalArtifact { original })?
        .owner;
    Ok(native_binding_dependencies(
        context.authored_native_binding_custody_requirements(&std::collections::BTreeSet::from(
            [owner],
        ))?,
    ))
}

fn native_binding_dependencies(
    requirements: impl IntoIterator<
        Item = tidepool_toolchain::artifact_inventory::NativeBindingRequirement,
    >,
) -> Vec<recovery::RecoveryLiveDependency> {
    requirements
        .into_iter()
        .map(
            |requirement| recovery::RecoveryLiveDependency::NativeBinding {
                artifact_id: requirement.artifact_id,
                binding: recovery::RecoverySourceIdentity {
                    unit: requirement.identity.unit,
                    module: requirement.identity.module,
                    namespace: requirement.identity.namespace,
                    occurrence: requirement.identity.occurrence,
                    record_parent: requirement.identity.record_parent,
                },
                generation: requirement.generation,
            },
        )
        .collect()
}

fn authored_identity(
    identity: &tidepool_toolchain::declaration_join::ExportIdentity,
) -> recovery::RecoverySymbolIdentity {
    use tidepool_toolchain::declaration_join::ExportNamespace;

    let namespace = match identity.namespace {
        ExportNamespace::Value => "value",
        ExportNamespace::Type => "type",
        ExportNamespace::Constructor => "constructor",
        ExportNamespace::Field => "field",
    };
    recovery::RecoverySymbolIdentity {
        unit: identity.unit.clone(),
        module: identity.module.clone(),
        namespace: namespace.into(),
        occurrence: identity.occurrence.clone(),
        record_parent: identity.record_parent.as_ref().map(|parent| {
            Box::new(recovery::RecoverySymbolIdentity {
                unit: identity.unit.clone(),
                module: identity.module.clone(),
                namespace: "type".into(),
                occurrence: parent.clone(),
                record_parent: None,
            })
        }),
    }
}

fn certified_recovery_export(
    export: &tidepool_toolchain::declaration_join::DeclarationExport,
) -> recovery::RecoveryExport {
    use tidepool_toolchain::declaration_join::DeclarationKind;

    recovery::RecoveryExport {
        identity: authored_identity(&export.head),
        kind: match export.kind {
            DeclarationKind::Value => recovery::RecoveryExportKind::Value,
            DeclarationKind::Type => recovery::RecoveryExportKind::Type,
            DeclarationKind::Class => recovery::RecoveryExportKind::Class,
        },
        children: export.children.iter().map(authored_identity).collect(),
    }
}

/// A resident session's declaration library. Owns the ordered declaration log,
/// both module-generation counters, their reservation fence, and the include tree.
pub struct SessionLib {
    id: SessionId,
    /// Local cache identity; replacing a library cannot reuse its old view.
    compile_view_identity: uuid::Uuid,
    /// Root of the session include tree: gen modules live at
    /// `<root>/Tidepool/Session/Lib/G<g>.hs`. Placed on the GHC include path at
    /// highest precedence so they shadow any same-named module.
    root: PathBuf,
    log: DeclLog,
    /// Consumed Val identities share this library's durable reservation fence,
    /// independently of its declaration log and lexical projection.
    value_generation: Generation,
    allocation_floor: Generation,
    generation_lease: Option<generation_lease::GenerationRangeLease>,
    local_generation_issued: bool,
    /// Compiler search path shared by checked projection, publication and recovery.
    extra_include: Vec<PathBuf>,
    /// Declaration tip frozen on each fork and advanced by that scope's own
    /// turns. An absent entry resolves to the empty environment, never to the
    /// log's global tip, which could belong to an unrelated scope.
    /// The binding table owns issuance and liveness of the scope IDs.
    tips: HashMap<ScopeId, ScopeDeclarationState>,
    durable_graph: Option<DurableDeclarationGraph>,
    /// Each durable owner, including each generation of the same actor, has
    /// its own process-local lexical scope.
    durable_public_scopes: BTreeMap<RecoveryPublicOwner, ScopeId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DurableScopeBinding {
    Vacant,
    Bound,
    Conflict,
}

/// One scoped declaration baseline and its privately issued source custody.
#[derive(Clone, Default)]
pub(crate) struct ScopeDeclarationState {
    pub(crate) tip: Generation,
    unavailable_bindings: lexical_projection::UnavailableBindings,
    /// Authenticated scope selection. A checked World may also carry
    /// request-only imports and completion, neither of which chooses this
    /// declaration projection or grants a stored receipt.
    pub(crate) exact_context: Option<recovery::ScopedCompilerContext>,
    pub(crate) published_sources:
        Vec<Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>>,
    pub(crate) native_sources: resident::HistoricalNativeSources,
    inspection_world: inspection::ScopeWorld,
    pub(crate) initial_facades: Option<lexical_projection::InitialDeclarationFacades>,
}

impl ScopeDeclarationState {
    /// Cold attachment and ownership transfer both restore the scope's winners
    /// independently of the shared declaration evidence and physical custody.
    fn recovered(
        surface: &recovery::RecoveryPublicSurface,
        exact_context: Option<recovery::ScopedCompilerContext>,
    ) -> Result<Self, SessionError> {
        let initial_facades = surface
            .initial_facades
            .clone()
            .map(|references| {
                lexical_projection::InitialDeclarationFacades::recover(
                    exact_context.as_ref().map(|context| context.exact()),
                    references,
                )
            })
            .transpose()?;
        let published_sources = exact_context
            .as_ref()
            .map(|context| context.exact().published_source_original_selections())
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            tip: surface.declaration_root.unwrap_or(Generation(0)),
            unavailable_bindings: lexical_projection::UnavailableBindings::restored(surface),
            exact_context,
            published_sources,
            initial_facades,
            ..Self::default()
        })
    }

    /// A fork can share lexical facts and completed native work. A live
    /// World also observes its original target lease, which belongs to the
    /// parent alone. The destination installs its own association.
    fn fork(&self) -> Self {
        Self {
            tip: self.tip,
            unavailable_bindings: self.unavailable_bindings.clone(),
            exact_context: self.exact_context.clone(),
            published_sources: self.published_sources.clone(),
            native_sources: self.native_sources.clone(),
            inspection_world: self.inspection_world.evicted(),
            initial_facades: self.initial_facades.clone(),
        }
    }
}

struct DurableDeclarationGraph {
    owner: Option<Arc<recovery_hydration::OwnedRecoveryManifest>>,
    readiness_lifetime: Arc<()>,
    store: Arc<RunRecoveryStore>,
    domain_id: RecoveryDomainId,
    store_revision: StoreRevision,
    allocation_ceiling: Generation,
    artifact_root: PathBuf,
    attach_origin: recovery::DomainAttachOrigin,
    path: PathBuf,
    graph: recovery::RecoveryGraph,
}

impl DurableDeclarationGraph {
    fn matches_domain(&self, current: &RecoveryDomainState) -> bool {
        current.revision == self.store_revision
            && current.revision == self.graph.store_revision()
            && current.content_revision == self.graph.content_revision()
            && current.lineage == self.graph.lineage()
            && current.allocation_ceiling == self.allocation_ceiling
            && current.allocation_ceiling == self.graph.high_water()
            && Some(&current.snapshot_root) == self.graph.domain_root()
    }
}

/// The original source and the selected projection travel together for the
/// duration of one checked adoption. Only the preparation owns the reserved
/// generation and parent.
struct CheckedDeclaration<'a> {
    scope: ScopeId,
    persistence: DeclarationPersistence,
    prepared: Arc<lexical_projection::PreparedAuthoredDeclaration>,
    source: &'a str,
    turn: DeclTurn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeclarationPersistence {
    Durable,
    Ephemeral,
}

impl CheckedDeclaration<'_> {
    fn replaced_value_names(&self) -> Vec<String> {
        use tidepool_toolchain::declaration_join::ExportNamespace;
        let mut names = self
            .prepared
            .evidence
            .introduced_exports()
            .iter()
            .flat_map(|export| std::iter::once(&export.head).chain(export.children.iter()))
            .filter(|identity| {
                matches!(
                    identity.namespace,
                    ExportNamespace::Value | ExportNamespace::Constructor | ExportNamespace::Field
                )
            })
            .map(|identity| identity.occurrence.clone())
            .collect::<Vec<_>>();
        names.sort();
        names.dedup();
        names
    }
}

impl SessionLib {
    #[must_use]
    pub fn next_module(&self) -> Result<SessionModule, SessionError> {
        self.durable_allocation_ceiling()?;
        Ok(SessionModule::lib(generation_lease::requested_end(
            self.log.generation(),
            1,
        )?))
    }

    /// Retain the run store after validating the native host lease and paths.
    /// Preparation precedes the caller's short final activation guard.
    pub(super) fn held_recovery_store(
        &self,
    ) -> Result<Option<recovery_store::RunRecoveryStore>, SessionError> {
        self.durable_graph
            .as_ref()
            .map(|state| {
                state
                    .owner
                    .as_ref()
                    .ok_or(SessionError::WrongPublicManifestTicket)?
                    .validate_owner()?;
                let store: &recovery_store::RunRecoveryStore = &state.store;
                Ok(store.clone())
            })
            .transpose()
    }

    /// Conservative inherited identity floor, checked against the run fence.
    /// The lease itself stays with this library, never a child's context.
    pub fn durable_allocation_ceiling(&self) -> Result<Generation, SessionError> {
        self.held_recovery_store()?;
        match &self.durable_graph {
            Some(state) => {
                state
                    .store
                    .ensure_ready()
                    .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
                Ok(state.allocation_ceiling)
            }
            None => Ok(self.log.generation()),
        }
    }

    /// Open the session include tree, creating its root if needed.
    pub fn open(id: SessionId, root: impl Into<PathBuf>) -> Result<SessionLib, SessionError> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(SessionLib {
            id,
            compile_view_identity: uuid::Uuid::new_v4(),
            root,
            log: DeclLog::new(),
            value_generation: Generation(0),
            allocation_floor: Generation(0),
            generation_lease: None,
            local_generation_issued: false,
            extra_include: Vec::new(),
            // ROOT starts at the empty environment. Seeding it explicitly is
            // what keeps `scope_tip`'s miss case meaning "empty" rather than
            // "whatever was pushed last anywhere" — see the field docs.
            tips: HashMap::from([(ScopeId::ROOT, ScopeDeclarationState::default())]),
            durable_graph: None,
            durable_public_scopes: BTreeMap::new(),
        })
    }

    /// A binding is vacant only when both the owner and the scope are free.
    fn durable_scope_binding(
        &self,
        owner: &RecoveryPublicOwner,
        scope: ScopeId,
    ) -> DurableScopeBinding {
        let current = self.durable_public_scopes.get(owner);
        if current.is_some_and(|bound| *bound != scope)
            || self
                .durable_public_scopes
                .iter()
                .any(|(other, bound)| other != owner && *bound == scope)
        {
            DurableScopeBinding::Conflict
        } else if current.is_some() {
            DurableScopeBinding::Bound
        } else {
            DurableScopeBinding::Vacant
        }
    }

    fn bind_durable_public_scope(
        &mut self,
        owner: RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        if self.durable_graph.is_none()
            || self.durable_scope_binding(&owner, scope) == DurableScopeBinding::Conflict
        {
            return Err(SessionError::RecoveryManifest {
                path: self
                    .durable_graph
                    .as_ref()
                    .map_or_else(|| self.root.clone(), |state| state.path.clone()),
                detail: "declaration manifest has a conflicting public scope owner".into(),
            });
        }
        self.durable_public_scopes.insert(owner, scope);
        Ok(())
    }

    fn snapshot_public_manifest(
        &self,
        intent: Arc<FrozenWorldExecution>,
        expected_public: PublicVisibilitySnapshot,
        public_view: PublicationViewWitness,
        final_source_instances: recovery::RecoverySourceInstances,
    ) -> Result<PublicManifestBase, SessionError> {
        let owner = intent
            .durable_owner()
            .cloned()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let state = self
            .durable_graph
            .as_ref()
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: self.root.clone(),
                detail: "recovery domain is not attached".into(),
            })?;
        state
            .store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if self.durable_public_scopes.get(&owner) != Some(&intent.admitted_scope()) {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(PublicManifestBase {
            intent,
            expected_public,
            public_view,
            session: self.id,
            path: state.path.clone(),
            target: PublicPublicationBaseline::Durable(DurableWriteBase {
                owner,
                manifest_owner: state
                    .owner
                    .clone()
                    .ok_or(SessionError::WrongPublicManifestTicket)?,
                domain: state.domain_id,
                graph: state.graph.clone(),
                store_revision: state.store_revision,
                allocation_ceiling: state.allocation_ceiling,
                artifact_root: state.artifact_root.clone(),
                final_source_instances,
            }),
        })
    }

    fn publication_storage<'a>(
        &'a self,
        ticket: &'a PublicManifestBase,
    ) -> Result<PublicationStorage<'a>, SessionError> {
        if ticket.session != self.id {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let PublicPublicationBaseline::Durable(captured) = &ticket.target else {
            if self
                .durable_public_scopes
                .values()
                .any(|scope| *scope == ticket.intent.admitted_scope())
            {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            return Ok(PublicationStorage::Ephemeral);
        };
        let live = self
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let owner = live
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if ticket.path != live.path
            || self.durable_public_scopes.get(&captured.owner)
                != Some(&ticket.intent.admitted_scope())
            || captured.domain != live.domain_id
            || !Arc::ptr_eq(owner, &captured.manifest_owner)
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        owner.validate_owner()?;
        // Restaging snapshots the installed graph. Drift between that
        // graph and storage cannot be repaired by restaging it again.
        let current = live
            .store
            .read_domain(live.domain_id)
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?
            .ok_or(SessionError::RecoveryStoreRefused(
                StoreRefusal::DomainMissing,
            ))?;
        if !live.matches_domain(&current) {
            return Err(SessionError::RecoveryStoreRefused(
                StoreRefusal::StaleRevision,
            ));
        }
        Ok(PublicationStorage::Durable { captured, live })
    }

    fn prepare_public_manifest_target<T>(
        &self,
        ticket: &PublicManifestBase,
        staged: PublicationTarget<T>,
        materialize: impl FnOnce(
            T,
            &DurableWriteBase,
            &DurableDeclarationGraph,
        ) -> Result<
            Option<recovery::StagedCompilerContextPublication>,
            SessionError,
        >,
    ) -> Result<Option<ReadyPublicationTarget>, SessionError> {
        let (captured, live, staged) = match (self.publication_storage(ticket)?, staged) {
            (PublicationStorage::Ephemeral, PublicationTarget::Ephemeral) => {
                return Ok(Some(ReadyPublicationTarget::Ephemeral))
            }
            (
                PublicationStorage::Durable { captured, live },
                PublicationTarget::Durable(staged),
            ) => (captured, live, staged),
            _ => return Err(SessionError::WrongPublicManifestTicket),
        };
        let durable = materialize(staged, captured, live)?;
        match durable {
            Some(target) => Ok(Some(ReadyPublicationTarget::Durable(target))),
            // The captured ticket alone is stale. A fresh snapshot can
            // carry forward the intervening local changes.
            None if captured.store_revision.0 < live.store_revision.0 => Ok(None),
            None => Err(SessionError::WrongPublicManifestTicket),
        }
    }

    /// Reserve the join after capturing its causal predecessors. This runs
    /// under the same exclusive checkout, so only allocation metadata changes;
    /// original declarations, bindings and the captured visibility stay fixed.
    fn reserve_join_for_publication(
        &mut self,
        base: &mut PublicManifestBase,
    ) -> Result<Generation, SessionError> {
        if let PublicationStorage::Durable { captured, live } = self.publication_storage(base)? {
            if captured.store_revision != live.store_revision {
                return Err(SessionTransitionReason::PublicBaselineChanged.into());
            }
        }
        let reserved = if self.durable_graph.is_some() {
            self.reserve_join_generation_durable()?
        } else {
            self.log.reserve()
        };
        if let PublicPublicationBaseline::Durable(write_base) = &mut base.target {
            let state = self
                .durable_graph
                .as_ref()
                .expect("validated publication attachment");
            write_base.graph = state.graph.clone();
            write_base.store_revision = state.store_revision;
            write_base.allocation_ceiling = state.allocation_ceiling;
        }
        Ok(reserved)
    }

    fn install_committed_recovery_graph(
        &mut self,
        graph: recovery::RecoveryGraph,
        state: RecoveryDomainState,
    ) {
        let attached = self
            .durable_graph
            .as_mut()
            .expect("prepared recovery attachment");
        attached.graph = graph;
        attached.store_revision = state.revision;
        attached.allocation_ceiling = state.allocation_ceiling;
    }

    fn publish_staged_public_manifest_unchecked(
        &mut self,
        scope: ScopeId,
        target: ReadyPublicationTarget,
        declaration: Option<paired_publication::PreparedResidentDeclaration>,
        activate: impl FnOnce(&mut Self),
    ) -> PublicManifestCommit {
        let install = |this: &mut Self| {
            if let Some(declaration) = declaration {
                this.commit_prepared_declaration(declaration);
            }
            activate(this);
        };
        let ReadyPublicationTarget::Durable(staged) = target else {
            install(self);
            return PublicManifestCommit::Ephemeral;
        };
        match publication_disposition(staged.commit()) {
            Ok((graph, receipt)) => {
                self.install_committed_recovery_graph(graph, receipt.state().clone());
                install(self);
                match receipt.installed_blocking() {
                    Ok(context) => {
                        if let Some(context) = context {
                            self.tips
                                .get_mut(&scope)
                                .expect("installed public declaration")
                                .exact_context = Some(context);
                        }
                        PublicManifestCommit::Durable
                    }
                    Err(error) => PublicManifestCommit::RecoveryRequired {
                        error: Box::new(SessionError::RecoveryStore(Box::new(error))),
                    },
                }
            }
            Err(outcome) => outcome,
        }
    }

    /// Consume a unique authored or Join identity from this library's confirmed range.
    pub fn reserve_declaration_generation_durable(&mut self) -> Result<Generation, SessionError> {
        Ok(self.reserve_declaration_generations_durable(1)?[0])
    }

    /// Prepare only requested slots. Consumption within a confirmed range has
    /// no durable writes; a refill reserves a bounded ceiling transaction first.
    pub fn reserve_declaration_generations_durable(
        &mut self,
        count: usize,
    ) -> Result<Vec<Generation>, SessionError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let requested = u64::try_from(count).map_err(|_| GenerationExhausted {
            consumed: self.log.generation(),
            requested: u64::MAX,
        })?;
        let consumed = self.log.generation();
        let end = generation_lease::requested_end(consumed, requested)?;
        let state = self
            .durable_graph
            .as_ref()
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: self.root.clone(),
                detail: "run recovery domain is not attached".into(),
            })?;
        let prepared =
            self.log
                .prepare_reservations(count)
                .ok_or_else(|| SessionError::RecoveryManifest {
                    path: state.path.clone(),
                    detail: "could not prepare declaration reservation slots".into(),
                })?;
        self.reserve_generation_range(consumed, end, |lib| lib.log.commit_reservations(prepared))
    }

    /// Burn a complete value request before exposing its compiler authority.
    /// This does not add declarations or change a lexical context.
    fn reserve_value_generations(
        &mut self,
        count: u64,
    ) -> Result<(Generation, Generation), SessionError> {
        let consumed = self.value_generation;
        let first = generation_lease::requested_end(consumed, 1)?;
        let end = generation_lease::requested_end(consumed, count)?;
        generation_lease::requested_end(end, 1)?;
        if count > 0 {
            self.reserve_generation_range(consumed, end, |lib| {
                lib.value_generation = end;
            })?;
        }
        Ok((first, end))
    }

    /// One owner confirms ranges for both namespaces. A later refill cannot
    /// authorize a counter below the incarnation's burned lower bound.
    fn reserve_generation_range<T>(
        &mut self,
        consumed: Generation,
        end: Generation,
        consume: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, SessionError> {
        if let Err(error) = self.held_recovery_store() {
            self.generation_lease = None;
            return Err(error);
        }
        if consumed < self.allocation_floor || end <= consumed {
            return Err(SessionError::RecoveryManifest {
                path: self.root.clone(),
                detail: "unowned allocation tail must be burned before issuance".into(),
            });
        }
        let Some(state) = self.durable_graph.as_ref() else {
            self.local_generation_issued = true;
            return Ok(consume(self));
        };
        if let Err(error) = state.store.ensure_ready() {
            self.generation_lease = None;
            return Err(SessionError::RecoveryStore(Box::new(error)));
        }
        if self
            .generation_lease
            .as_ref()
            .is_some_and(|lease| lease.covers(consumed, end))
        {
            let admission = match state.store.begin_native_transition() {
                Ok(admission) => admission,
                Err(error) => {
                    self.generation_lease = None;
                    return Err(SessionError::RecoveryStore(Box::new(error)));
                }
            };
            self.local_generation_issued = true;
            let result = consume(self);
            if let Err(error) = complete_native_transition(Some(admission)) {
                self.generation_lease = None;
                return Err(error);
            }
            return Ok(result);
        }
        let ceiling = state.allocation_ceiling;
        if consumed > ceiling {
            return Err(SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "consumed generation exceeds durable allocation ceiling".into(),
            });
        }
        // Recovered tails are burned before admission; they never grant a lease.
        if end <= ceiling {
            return Err(SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "unowned allocation tail must be burned before issuance".into(),
            });
        }
        let target = generation_lease::refill_ceiling(ceiling, end);
        let ceiling = self.extend_generation_ceiling(target)?;
        let state = self
            .durable_graph
            .as_ref()
            .expect("attached store preflighted");
        let admission = match state.store.begin_native_transition() {
            Ok(admission) => admission,
            Err(error) => {
                self.generation_lease = None;
                return Err(SessionError::RecoveryStore(Box::new(error)));
            }
        };
        self.generation_lease = Some(generation_lease::GenerationRangeLease::confirmed(
            self.allocation_floor,
            ceiling,
        ));
        self.local_generation_issued = true;
        let result = consume(self);
        if let Err(error) = complete_native_transition(Some(admission)) {
            self.generation_lease = None;
            return Err(error);
        }
        Ok(result)
    }

    fn extend_generation_ceiling(
        &mut self,
        target: Generation,
    ) -> Result<Generation, SessionError> {
        let state = self
            .durable_graph
            .as_mut()
            .expect("attached store preflighted");
        match state
            .store
            .reserve_ceiling(state.domain_id, state.store_revision, target)
        {
            recovery_store::StoreDisposition::Committed(recovery_store::CeilingCommit {
                revision,
                content_revision,
                allocation_ceiling,
                ..
            }) => {
                assert!(allocation_ceiling >= target);
                state.store_revision = revision;
                state.allocation_ceiling = allocation_ceiling;
                state.graph.install_ceiling_revision(
                    revision,
                    content_revision,
                    allocation_ceiling,
                );
                Ok(allocation_ceiling)
            }
            recovery_store::StoreDisposition::Refused(error) => {
                Err(SessionError::RecoveryStoreRefused(error))
            }
            recovery_store::StoreDisposition::RecoveryRequired(error) => {
                self.generation_lease = None;
                Err(SessionError::RecoveryStore(Box::new(error)))
            }
        }
    }

    /// Burn both inherited namespace floors before this incarnation exposes a
    /// local identity. A child receives a durable floor, never a parent's lease.
    pub fn initialize_captured_declaration_high_water(
        &mut self,
        high_water: Generation,
    ) -> Result<(), SessionError> {
        self.held_recovery_store()?;
        let state = self
            .durable_graph
            .as_ref()
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: self.root.clone(),
                detail: "run recovery domain is not attached".into(),
            })?;
        state
            .store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if self.local_generation_issued {
            return Err(SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "captured identities require an allocator with no exposed local identities"
                    .into(),
            });
        }
        if high_water <= state.allocation_ceiling {
            self.generation_lease = None;
            self.log.burn_to(state.allocation_ceiling);
            self.value_generation = self.value_generation.max(state.allocation_ceiling);
            self.allocation_floor = state.allocation_ceiling;
            return Ok(());
        }
        let ceiling = self.extend_generation_ceiling(high_water)?;
        self.generation_lease = None;
        self.log.burn_to(ceiling);
        self.value_generation = self.value_generation.max(ceiling);
        self.allocation_floor = ceiling;
        Ok(())
    }

    /// Reserve a Join through the same durable allocator used by authored
    /// declarations. A Join consumes its reserved slot only after publication.
    pub fn reserve_join_generation_durable(&mut self) -> Result<Generation, SessionError> {
        self.reserve_declaration_generation_durable()
    }

    /// Report exact restored public tips and native binding winners unavailable
    /// in this session incarnation. Authored source is never replayed.
    #[must_use]
    pub fn declaration_recovery_report(&self) -> Option<DeclarationRecoveryReport> {
        let state = self.durable_graph.as_ref()?;
        let restored = state
            .graph
            .node_ids()
            .filter(|id| self.log.recovered_at(*id).is_some())
            .filter_map(|id| state.graph.node(id).ok().flatten())
            .flat_map(|node| {
                node.lexical_roots
                    .clone()
                    .into_iter()
                    .map(move |root| RestoredDeclaration {
                        generation: node.id.0,
                        module: root.module.clone(),
                    })
            })
            .collect();
        let mut unavailable_bindings = state
            .graph
            .public_surfaces()
            .flat_map(|surface| {
                surface
                    .bindings
                    .iter()
                    .map(|(name, owner)| (name.clone(), *owner))
                    .collect::<Vec<_>>()
            })
            .filter(|(_, owner)| owner.session != self.id.0)
            .map(|(name, owner)| UnavailableBinding {
                name,
                session: owner.session,
                variable: owner.variable,
            })
            .collect::<Vec<_>>();
        unavailable_bindings.sort_by(|a, b| {
            (&a.name, a.session, a.variable).cmp(&(&b.name, b.session, b.variable))
        });
        unavailable_bindings.dedup();
        Some(DeclarationRecoveryReport {
            source_session: state.graph.source_session(),
            successor_session: self.id.0,
            restored,
            unavailable_bindings,
            durability_unconfirmed: state.store.is_recovery_required(),
        })
    }

    /// Supply the search path for compiler-issued projections and recovered interfaces.
    #[must_use]
    pub fn with_validation_include(mut self, dirs: Vec<PathBuf>) -> Self {
        self.extra_include = dirs;
        self
    }

    /// A session module identity is unique only within this library.
    #[must_use]
    pub fn session_id(&self) -> SessionId {
        self.id
    }

    /// The include directory to place on the GHC search path (highest precedence).
    #[must_use]
    pub fn include_dir(&self) -> &Path {
        &self.root
    }

    /// Highest consumed declaration identity, including abandoned reservations.
    #[must_use]
    pub fn generation(&self) -> Generation {
        self.log.generation()
    }

    /// Declaration tip for this scope. An isolated or absent scope always
    /// starts at the empty generation, regardless of other scopes' progress.
    #[must_use]
    pub fn scope_tip(&self, scope: ScopeId) -> Generation {
        self.tips
            .get(&scope)
            .map_or(Generation(0), |state| state.tip)
    }

    fn unavailable_bindings_in(&self, scope: ScopeId) -> lexical_projection::UnavailableBindings {
        self.tips
            .get(&scope)
            .map(|state| state.unavailable_bindings.clone())
            .unwrap_or_default()
    }

    /// Freeze the source's declaration tip on fork or start an isolated scope
    /// at the empty generation.
    ///
    /// A no-op once `scope` has a tip of its own: seeding must never rewind a
    /// scope that has already pushed turns, and re-seeding a live scope would
    /// silently drop its declarations.
    pub fn seed_scope(&mut self, scope: ScopeId, inherited: Generation) {
        let context = self.log.joined_context_at(inherited);
        self.tips
            .entry(scope)
            .or_insert_with(|| ScopeDeclarationState {
                tip: inherited,
                exact_context: context.map(recovery::ScopedCompilerContext::new),
                ..Default::default()
            });
    }

    /// Read the semantic current context, including an issued source original
    /// published while the declaration generation was still zero.
    pub(crate) fn current_exact_context_in(
        &self,
        scope: ScopeId,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>> {
        self.tips
            .get(&scope)
            .and_then(|state| state.exact_context.as_ref())
            .map(|context| context.exact().clone())
    }

    fn current_scoped_compiler_context_in(
        &self,
        scope: ScopeId,
    ) -> Option<recovery::ScopedCompilerContext> {
        self.tips
            .get(&scope)
            .and_then(|state| state.exact_context.clone())
    }

    pub(crate) fn published_source_selections_in(
        &self,
        scope: ScopeId,
    ) -> &[Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>] {
        self.tips
            .get(&scope)
            .map_or(&[], |state| state.published_sources.as_slice())
    }

    pub(crate) fn initial_facades_in(
        &self,
        scope: ScopeId,
    ) -> Option<&lexical_projection::InitialDeclarationFacades> {
        self.tips
            .get(&scope)
            .and_then(|state| state.initial_facades.as_ref())
    }

    pub(crate) fn source_selections_preserved(
        &self,
        scope: ScopeId,
        context: Option<&Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
    ) -> bool {
        if self.initial_facades_in(scope).is_some_and(|selected| {
            selected.references().iter().any(|reference| {
                context.is_none_or(|context| reference.validate_in(context).is_err())
            })
        }) {
            return false;
        }
        let sources = self.published_source_selections_in(scope);
        if sources.is_empty() {
            return true;
        }
        let Some(context) = context else {
            return false;
        };
        let roles = context.compiler_input_roles();
        sources.iter().all(|source| source.context().compiler_input_roles().iter()
            .filter(|role| matches!(role, tidepool_toolchain::artifact_inventory::CompilerInputRole::PublishedSourceOriginal { .. }))
            .all(|role| roles.contains(role)))
    }

    pub(crate) fn inherit_source_context(&mut self, parent: ScopeId, child: ScopeId) {
        if let Some(state) = self.tips.get(&parent).map(ScopeDeclarationState::fork) {
            self.tips.insert(child, state);
        }
    }

    /// The current session-library module, or `None` before any declaration.
    /// `current_module() == current_module_in(ScopeId::ROOT)`.
    #[must_use]
    pub fn current_module(&self) -> Option<SessionModule> {
        self.current_module_in(ScopeId::ROOT)
    }

    /// [`Self::current_module`], but for `scope`'s own tip.
    #[must_use]
    pub fn current_module_in(&self, scope: ScopeId) -> Option<SessionModule> {
        let g = self.scope_tip(scope);
        (g.0 > 0).then(|| SessionModule::lib(g))
    }

    pub(crate) fn current_declaration_projection_in(
        &self,
        scope: ScopeId,
    ) -> Option<Arc<CertifiedDeclarationProjection>> {
        self.log.projection_at(self.scope_tip(scope)).cloned()
    }

    pub(crate) fn current_joined_declaration_in(
        &self,
        scope: ScopeId,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::AcceptedJoin>> {
        self.log.joined_evidence_at(self.scope_tip(scope))
    }

    /// The retained compiler proof of a cold-restored lexical interface.
    #[must_use]
    pub fn current_recovered_declaration_in(
        &self,
        scope: ScopeId,
    ) -> Option<Arc<tidepool_toolchain::declaration_join::RecoveredDeclarationTip>> {
        self.log
            .recovered_at(self.scope_tip(scope))
            .map(|recovered| recovered.evidence.clone())
    }

    /// Persistent imports visible at `scope`, derived from the same ordered
    /// declaration chain that is transferred during session recovery.
    #[must_use]
    pub fn workbench_imports_in(&self, scope: ScopeId) -> SourceImports {
        let mut imports = self
            .tips
            .get(&scope)
            .and_then(|state| state.initial_facades.as_ref())
            .map_or_else(
                SourceImports::new,
                lexical_projection::InitialDeclarationFacades::imports,
            );
        for generation in self.log.chain_from_root(self.scope_tip(scope)) {
            let turn = self.log.turn(generation).expect("scope tip is committed");
            imports.extend(&turn.workbench_imports);
        }
        imports
    }

    /// The import a turn should prepend to see its accumulated declarations.
    /// Certified authored tips import their cumulative lexical projection.
    /// `import_line() == import_line_in(ScopeId::ROOT)`.
    #[must_use]
    pub fn import_line(&self) -> Option<String> {
        self.import_line_in(ScopeId::ROOT)
    }

    /// [`Self::import_line`], but for `scope`'s own tip.
    #[must_use]
    pub fn import_line_in(&self, scope: ScopeId) -> Option<String> {
        self.current_declaration_projection_in(scope)
            .map(|projection| format!("import {}", projection.module_name()))
            .or_else(|| {
                self.current_recovered_declaration_in(scope)
                    .map(|evidence| format!("import {}", evidence.root().module))
            })
            .or_else(|| {
                self.current_module_in(scope)
                    .map(|module| format!("import {}", module.module_name()))
            })
    }

    /// The currently in-scope declaration heads paired with the generation of
    /// their latest defining turn — the persistent declaration environment half of the live
    /// `tidepool://session/bindings` resource snapshot. Latest-wins across turns.
    /// `current_decl_heads() == current_decl_heads_in(ScopeId::ROOT)`.
    #[must_use]
    pub fn current_decl_heads(&self) -> Vec<(String, u64)> {
        self.current_decl_heads_in(ScopeId::ROOT)
    }

    /// [`Self::current_decl_heads`], but for `scope`'s own parent chain.
    #[must_use]
    pub fn current_decl_heads_in(&self, scope: ScopeId) -> Vec<(String, u64)> {
        self.current_declarations_in(scope)
            .into_iter()
            .map(|(item, generation)| (item.head_name().to_owned(), generation))
            .collect()
    }

    /// Current GHC declaration exports with their exact defining generations.
    /// Unlike [`Self::current_decl_heads`], this preserves value/type/class kind
    /// and constructor/method metadata.
    #[must_use]
    pub fn current_declarations(&self) -> Vec<(ExportItem, u64)> {
        self.current_declarations_in(ScopeId::ROOT)
    }

    /// Scoped [`Self::current_declarations`].
    #[must_use]
    pub fn current_declarations_in(&self, scope: ScopeId) -> Vec<(ExportItem, u64)> {
        let mut items = self.log.current_items_at(self.scope_tip(scope));
        let unavailable = self.unavailable_bindings_in(scope);
        if !unavailable.is_empty() {
            items.retain(|(item, _)| {
                unavailable.permits_head(item.head_namespace(), item.head_name())
            });
        }
        items
    }

    /// Select a model-visible export membrane from the exact declaration
    /// module currently visible in `scope`. Names are declaration heads; a
    /// selected data type or class carries all GHC-reported constructors or
    /// methods through [`ExportItem`].
    pub fn exact_exports_in(
        &self,
        scope: ScopeId,
        heads: &[&str],
    ) -> Result<ExactExportSurface, ExactExportError> {
        self.select_exact_exports_in(scope, None, heads)
    }

    pub fn exact_exports_in_namespace(
        &self,
        scope: ScopeId,
        namespace: tidepool_toolchain::declaration_join::ExportNamespace,
        heads: &[&str],
    ) -> Result<ExactExportSurface, ExactExportError> {
        self.select_exact_exports_in(scope, Some(namespace), heads)
    }

    fn select_exact_exports_in(
        &self,
        scope: ScopeId,
        namespace: Option<tidepool_toolchain::declaration_join::ExportNamespace>,
        heads: &[&str],
    ) -> Result<ExactExportSurface, ExactExportError> {
        let available = self.current_declarations_in(scope);
        let mut selected = std::collections::BTreeSet::new();
        for head in heads
            .iter()
            .map(|head| head.trim())
            .filter(|head| !head.is_empty())
        {
            let mut matching = available
                .iter()
                .map(|(item, _)| item)
                .filter(|item| {
                    item.head_name() == head
                        && namespace.is_none_or(|namespace| namespace == item.head_namespace())
                })
                .peekable();
            if matching.peek().is_none() {
                return Err(ExactExportError::UnknownExport {
                    scope,
                    name: head.to_owned(),
                });
            }
            // Without an explicit namespace a spelling selects every visible
            // declaration head with that spelling.
            selected.extend(matching.map(|item| (item.head_namespace(), item.head_name())));
        }
        ExactExportSurface::capture(self, scope, selected)
    }

    fn install_checked_declaration<T>(
        &mut self,
        declaration: CheckedDeclaration<'_>,
        activate: impl FnOnce(&mut Self, Generation) -> T,
    ) -> Result<T, SessionError> {
        let mut timing = tidepool_toolchain::timing::InvocationTiming::start_scoped(
            "runtime.declaration_adoption.persistence",
            "validate",
        );
        let result = (|| {
            let scope = declaration.scope;
            let generation = declaration.prepared.generation;
            if declaration.prepared.parent != self.scope_tip(scope) {
                return Err(SessionTransitionReason::PublicBaselineChanged.into());
            }
            let context = declaration.prepared.projection.context();
            if !self.source_selections_preserved(scope, Some(context)) {
                return Err(
                    DeclarationFactsFailure::PublishedSourceSelectionMissing { scope }.into(),
                );
            }
            timing.advance("stage_recovery_graph");
            let staged_graph = match declaration.persistence {
                DeclarationPersistence::Durable => {
                    Some(self.stage_private_authored_graph(&declaration)?)
                }
                DeclarationPersistence::Ephemeral => None,
            };
            timing.advance("prepare_commit");
            let mut tip = self
                .tips
                .get(&scope)
                .cloned()
                .ok_or(SessionTransitionReason::ScopeRevoked)?;
            tip.tip = generation;
            tip.exact_context = Some(recovery::ScopedCompilerContext::new(context.clone()));
            let prepared = self.log.prepare_certified_authored_commit(
                generation,
                declaration.turn,
                declaration.prepared,
            )?;
            timing.advance("write_source");
            let path = self
                .root
                .join(SessionModule::lib(generation).relative_hs_path());
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            tidepool_atomic_write::write_best_effort(&path, declaration.source.as_bytes())
                .map_err(|error| SessionError::Io(error.source))?;

            // Both persistence modes activate the prevalidated slot, binding
            // changes and World successor before acknowledging installation.
            let install = |lib: &mut Self| {
                lib.log.activate_prepared_commit(prepared);
                *lib.tips.get_mut(&scope).expect("prepared authored tip") = tip;
                activate(lib, generation)
            };
            if let Some(staged_graph) = staged_graph {
                timing.advance("commit_recovery_store");
                return match staged_graph.commit() {
                    recovery_store::StoreDisposition::Committed((graph, receipt)) => {
                        timing.advance("activate_committed");
                        self.install_committed_recovery_graph(graph, receipt.state().clone());
                        let value = install(self);
                        timing.advance("acknowledge_installation");
                        let context = receipt
                            .installed_blocking()
                            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
                        self.tips
                            .get_mut(&scope)
                            .expect("installed authored tip")
                            .exact_context = context;
                        Ok(value)
                    }
                    recovery_store::StoreDisposition::Refused(reason) => {
                        Err(SessionError::RecoveryStoreRefused(reason))
                    }
                    recovery_store::StoreDisposition::RecoveryRequired(error) => {
                        Err(SessionError::RecoveryStore(Box::new(error)))
                    }
                };
            }
            let store = self.held_recovery_store()?;
            let admission = store
                .as_ref()
                .map(|store| store.begin_native_transition())
                .transpose()
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
            let activated = install(self);
            complete_native_transition(admission)?;
            Ok(activated)
        })();
        timing.finish(result.is_ok());
        result
    }

    fn stage_private_authored_graph(
        &self,
        declaration: &CheckedDeclaration<'_>,
    ) -> Result<recovery::StagedCompilerContextPublication, SessionError> {
        let prepared = &declaration.prepared;
        let context = prepared.projection.context();
        let state = self
            .durable_graph
            .as_ref()
            .ok_or(SessionTransitionReason::OwnerChanged)?;
        let invalid = |detail: &str| SessionError::RecoveryManifest {
            path: state.path.clone(),
            detail: detail.into(),
        };
        state
            .store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if state.allocation_ceiling < prepared.generation {
            return Err(SessionTransitionReason::WrongPhase.into());
        }
        let certified = &prepared.evidence;
        if declaration.turn.parent != (prepared.parent.0 > 0).then_some(prepared.parent)
            || prepared.parent.0 > 0 && self.current_exact_context_in(declaration.scope).is_none()
        {
            return Err(invalid(
                "authored ancestry lacks its admitted exact context",
            ));
        }
        if !certified
            .product()
            .source_admission()
            .is_some_and(|admission| {
                admission.admits_source(certified.product().owner(), &certified.source_sha256())
            })
            || certified.product().owner().module
                != SessionModule::lib(prepared.generation).module_name()
        {
            return Err(invalid(
                "authored recovery product does not match validated source",
            ));
        }
        let root = &state.artifact_root;
        let own = certified.product().owner();
        if certified.introduced_exports().iter().any(|export| {
            export.head.unit != own.unit
                || export.head.module != own.module
                || export
                    .children
                    .iter()
                    .any(|child| child.unit != own.unit || child.module != own.module)
        }) {
            return Err(invalid(
                "authored inventory includes nonlocal export identities",
            ));
        }
        let previous = if prepared.parent.0 > 0 {
            state
                .graph
                .node(prepared.parent)
                .map_err(|error| recovery::graph_error(&state.path, error))?
                .map(|node| node.context_root.clone())
        } else {
            // The inherited initial context can already have committed
            // representation custody without a declaration parent.
            self.current_scoped_compiler_context_in(declaration.scope)
                .and_then(|context| state.graph.stored_context_baseline(&context))
        };
        let (graph, prepared_context) = state.graph.stage_compiler_context(
            root,
            &recovery::ScopedCompilerContext::new(context.clone()),
            previous.as_ref(),
        )?;
        let exports = certified
            .introduced_exports()
            .iter()
            .map(certified_recovery_export)
            .collect();
        let certified_root = context.authored_native_root(prepared.generation.0)?;
        if !graph.contains_artifact(certified_root) {
            return Err(invalid(
                "authored native root is absent from its staged exact closure",
            ));
        }
        let authored_root = certified_root;
        let live_dependencies = authored_native_dependencies(context, certified_root)?;
        let context_root = prepared_context.root().clone();
        let mut graph = graph.candidate();
        graph
            .insert_node(recovery::RecoveryNode {
                id: prepared.generation,
                parent: declaration.turn.parent,
                kind: recovery::RecoveryNodeKind::Authored,
                implementation_refs: Vec::new(),
                artifact_refs: vec![authored_root],
                context_root,
                lexical_roots: vec![tidepool_toolchain::declaration_join::ExactModuleIdentity {
                    unit: prepared.projection.receipt().reserved().unit.clone(),
                    module: prepared.projection.module_name().to_owned(),
                }],
                exports,
                retracts: Vec::new(),
                workbench_imports: declaration.turn.workbench_imports.specs().to_vec(),
                instances: paired_publication::recovery_instances(
                    prepared.projection.receipt().instances(),
                    prepared.projection.receipt().family_closure(),
                ),
                state: if live_dependencies.is_empty() {
                    recovery::RecoveryNodeState::ExactArtifactClosure
                } else {
                    recovery::RecoveryNodeState::LiveValueDependency {
                        reason: "authored declaration retains exact live bindings".into(),
                    }
                },
                live_dependencies,
            })
            .map_err(|error| recovery::graph_error(&state.path, error))?;
        graph
            .prepare(state.store_revision, state.allocation_ceiling)
            .and_then(|staged| staged.with_compiler_context(Some(prepared_context)))
            .map_err(|e| recovery::graph_error(&state.path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use world_cell_test_support::{
        begin_state_fixture_execution, check_state_fixture_cell, declare_state_fixture_cell,
        execute_fixture_cell_for, state_source_action, FixtureOutput, InputRecipe,
    };

    #[test]
    fn empty_session_has_no_module() {
        let dir = tempfile::tempdir().unwrap();
        let lib = SessionLib::open(SessionId(1), dir.path()).unwrap();
        assert_eq!(lib.generation(), Generation(0));
        assert!(lib.current_module().is_none());
        assert!(lib.import_line().is_none());
    }

    #[test]
    fn an_unseeded_scope_is_empty_not_the_global_tip() {
        let dir = tempfile::tempdir().unwrap();
        let lib = SessionLib::open(SessionId(1), dir.path()).unwrap();
        assert_eq!(lib.scope_tip(ScopeId::ROOT), Generation(0));
        assert_eq!(
            lib.scope_tip(ScopeId(42)),
            Generation(0),
            "a scope nobody seeded sees nothing, not the last turn pushed anywhere"
        );
    }

    /// Seeding carries the PARENT's environment down and is idempotent — it
    /// must never rewind a scope that has already pushed turns, which would
    /// silently drop that scope's own declarations.
    #[test]
    fn seed_scope_inherits_once_and_never_rewinds() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = SessionLib::open(SessionId(1), dir.path()).unwrap();

        lib.seed_scope(ScopeId(1), Generation(3));
        assert_eq!(lib.scope_tip(ScopeId(1)), Generation(3));

        lib.seed_scope(ScopeId(1), Generation(9));
        assert_eq!(
            lib.scope_tip(ScopeId(1)),
            Generation(3),
            "re-seeding a live scope is a no-op, not a rewind"
        );

        // Siblings seeded from one parent tip start identical and independent.
        lib.seed_scope(ScopeId(2), Generation(3));
        assert_eq!(lib.scope_tip(ScopeId(2)), lib.scope_tip(ScopeId(1)));
    }

    #[test]
    fn workbench_imports_follow_the_scoped_declaration_chain() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let (mut state, source, recipe) = checked_session(&root, &recovery, &[]);
        let parent = begin_state_fixture_execution(&mut state, &source, &recipe);
        let first = declare_state_fixture_cell(
            &mut state,
            &parent,
            &recipe,
            "import qualified Data.Set as Set\nanswer :: Int\nanswer = 1",
        );
        let fork = state.fork_scope(parent.private_scope()).unwrap();
        let child_source = state.adopt_initial_notebook_scope(fork).unwrap();
        let child = begin_state_fixture_execution(&mut state, &child_source, &recipe);
        declare_state_fixture_cell(
            &mut state,
            &child,
            &recipe,
            "import qualified Data.Proxy as Proxy",
        );
        let next = declare_state_fixture_cell(
            &mut state,
            &parent,
            &recipe,
            "import qualified Data.Map.Strict as Map\nanswer :: Bool\nanswer = True",
        );
        let lib = state.lib();
        assert_eq!(
            lib.workbench_imports_in(child.private_scope())
                .source_lines(),
            [
                "import qualified Data.Set as Set",
                "import qualified Data.Proxy as Proxy"
            ]
        );
        assert_eq!(
            lib.workbench_imports_in(parent.private_scope())
                .source_lines(),
            [
                "import qualified Data.Set as Set",
                "import qualified Data.Map.Strict as Map"
            ]
        );
        let child_tip = lib.scope_tip(child.private_scope());
        assert_eq!(lib.log.suffix_after(child_tip, next).unwrap(), None);
        assert!(lib
            .log
            .suffix_after(first, next)
            .unwrap()
            .unwrap()
            .iter()
            .all(|tip| *tip != child_tip));
        assert_eq!(
            lib.current_decl_heads_in(child.private_scope()),
            [("answer".to_owned(), first.0)]
        );
        assert_eq!(
            lib.current_decl_heads_in(parent.private_scope()),
            [("answer".to_owned(), next.0)]
        );
    }

    fn checked_session(
        root: &tempfile::TempDir,
        recovery: &recovery_test_fixture::RecoveryFixture,
        extra: &[PathBuf],
    ) -> (
        PersistentSession,
        Arc<RuntimeLexicalScopeLease>,
        InputRecipe,
    ) {
        tidepool_testing::eval_harness::require_extract();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut include = effects.include_paths().to_vec();
        include.extend_from_slice(extra);
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            include,
        );
        let mut lib = SessionLib::open(SessionId(991), root.path())
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut state = PersistentSession::new(Some(lib), crate::DEFAULT_NURSERY_SIZE);
        let public = state.fork_scope(ScopeId::ROOT).unwrap();
        let owner = RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/authored").unwrap(),
            1,
        )
        .unwrap();
        state
            .initialize_durable_public_scope(owner, public)
            .unwrap();
        let source = state.adopt_initial_notebook_scope(public).unwrap();
        (state, source, recipe)
    }

    #[test]
    fn declaration_validation_uses_the_actor_source_layer() {
        let helper = tempfile::tempdir().unwrap();
        std::fs::write(
            helper.path().join("SessionHelpers.hs"),
            "module SessionHelpers where\nhelper :: Int\nhelper = 42\n",
        )
        .unwrap();
        let cell = "import SessionHelpers\nanswer :: Int\nanswer = helper";
        for include in [vec![], vec![helper.path().to_path_buf()]] {
            let root = tempfile::tempdir().unwrap();
            let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
            let (mut state, source, recipe) = checked_session(&root, &recovery, &include);
            let execution = begin_state_fixture_execution(&mut state, &source, &recipe);
            let private = execution.private_scope();
            if include.is_empty() {
                let result = check_state_fixture_cell(&mut state, &execution, &recipe, cell);
                assert!(
                    matches!(result, Err(crate::CompileError::Diagnostics(ref diagnostics))
                    if diagnostics.iter().any(|diagnostic| diagnostic.message.contains("SessionHelpers")))
                );
                assert!(state.lib().current_declarations_in(private).is_empty());
            } else {
                declare_state_fixture_cell(&mut state, &execution, &recipe, cell);
                assert!(state
                    .lib()
                    .current_declarations_in(private)
                    .iter()
                    .any(|(item, _)| item.head_name() == "answer"));
            }
            assert_eq!(state.lib().scope_tip(source.scope()), Generation(0));
        }
    }

    #[test]
    fn attached_domain_private_authored_commit_can_reserve_join_and_restart_without_reuse() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let (mut state, source, recipe) = checked_session(&root, &recovery, &[]);
        let execution = begin_state_fixture_execution(&mut state, &source, &recipe);
        let private = execution.private_scope();
        let program = check_state_fixture_cell(
            &mut state,
            &execution,
            &recipe,
            "data PrivateFlag = PrivateFlag",
        )
        .unwrap();
        let [item] = program.items() else {
            panic!("one declaration required")
        };
        let item = item.checked_item().clone();
        let prefix = state.begin_cell_program(program).unwrap().unwrap();
        let original = execution.original_source().unwrap();
        let reservation = state_source_action(&mut state, original.clone(), |state| {
            state.admit_checked_item(prefix.clone(), item)
        })
        .unwrap();
        assert!(state.lib().log.is_reserved(Generation(1)));
        assert_eq!(state.lib().scope_tip(private), Generation(0));
        assert!(recovery.state().allocation_ceiling >= Generation(1));
        let exact_evidence = prefix
            .admission()
            .prepared_declaration(reservation.item())
            .unwrap();
        let original_root = exact_evidence
            .projection
            .context()
            .authored_native_root(1)
            .unwrap();
        assert_eq!(
            state.lib_mut().reserve_join_generation_durable().unwrap(),
            Generation(2)
        );
        let adopt = |state: &mut PersistentSession| {
            state_source_action(state, original.clone(), |state| {
                state.adopt_checked_declaration(reservation.clone())
            })
        };
        let committed = adopt(&mut state).unwrap();
        assert_eq!(committed.generation, Generation(1));
        assert_eq!(state.lib().scope_tip(private), Generation(1));
        assert_eq!(state.lib().scope_tip(source.scope()), Generation(0));
        assert!(state
            .lib()
            .log
            .certified_authored_at(Generation(1))
            .unwrap()
            .same_selected_acquisitions(exact_evidence.evidence.as_ref()));
        let module_path = root.path().join(committed.module.relative_hs_path());
        let bytes = std::fs::read(&module_path).unwrap();
        assert_eq!(
            bytes,
            reservation
                .item()
                .planned_declaration_source()
                .unwrap()
                .as_bytes()
        );
        assert!(matches!(
            adopt(&mut state),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert_eq!(std::fs::read(&module_path).unwrap(), bytes);
        assert!(matches!(
            state
                .lib()
                .log
                .suffix_after(Generation(2), committed.generation),
            Err(SessionError::StaleStagedDeclaration)
        ));
        exercise_log_refusals(
            state.lib().log.turn(committed.generation).unwrap(),
            &exact_evidence,
        );
        let graph = recovery_test_fixture::graph(state.lib());
        let node = graph.node(Generation(1)).unwrap().unwrap();
        assert_eq!(node.kind, recovery::RecoveryNodeKind::Authored);
        assert_eq!(node.id, Generation(1));
        assert_eq!(
            state
                .lib()
                .log
                .projection_at(Generation(1))
                .unwrap()
                .context()
                .authored_native_root(1)
                .unwrap(),
            original_root
        );
        assert_eq!(
            state.lib_mut().reserve_join_generation_durable().unwrap(),
            Generation(3)
        );
        let ceiling = recovery.state().allocation_ceiling;
        drop(state);
        let mut restarted = SessionLib::open(SessionId(991), root.path()).unwrap();
        tidepool_testing::with_settlement(|settlement| {
            recovery.attach_root(&mut restarted, settlement)
        })
        .unwrap();
        assert_eq!(restarted.generation(), ceiling);
        assert_eq!(
            restarted.reserve_join_generation_durable().unwrap(),
            Generation(ceiling.0 + 1)
        );
        assert!(restarted.current_declarations().is_empty());
    }

    fn exercise_log_refusals(
        turn: &DeclTurn,
        exact: &Arc<lexical_projection::PreparedAuthoredDeclaration>,
    ) {
        let mut log = DeclLog::new();
        let generation = log.reserve();
        assert_eq!(generation, exact.generation);
        let revision = log.publication_revision();
        let prepare = |log: &DeclLog| {
            log.prepare_certified_authored_commit(generation, turn.clone(), exact.clone())
        };
        drop(prepare(&log).unwrap());
        assert!(log.is_reserved(generation));
        assert_eq!(log.publication_revision(), revision);
        let mut invalid = turn.clone();
        invalid.parent = Some(generation);
        let mut invalid_owner = exact.clone();
        Arc::make_mut(&mut invalid_owner).parent = generation;
        for level in [
            tracing::level_filters::LevelFilter::OFF,
            tracing::level_filters::LevelFilter::TRACE,
        ] {
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(level)
                .with_writer(std::io::sink)
                .finish();
            tracing::subscriber::with_default(subscriber, || {
                assert!(matches!(
                    log.prepare_certified_authored_commit(generation, invalid.clone(), invalid_owner.clone()),
                    Err(SessionError::DeclarationFacts(DeclarationFactsFailure::InvalidParent { generation: actual, parent }))
                        if actual == generation && parent == generation
                ));
            });
        }
        assert!(log.is_reserved(generation));
        assert_eq!(log.publication_revision(), revision);
        let prepared = prepare(&log).unwrap();
        log.activate_prepared_commit(prepared);
        assert_ne!(log.publication_revision(), revision);
        let revision = log.publication_revision();
        assert!(matches!(
            prepare(&log),
            Err(SessionError::TransitionRefused(
                SessionTransitionReason::WrongPhase
            ))
        ));
        assert_eq!(log.turn(generation), Some(turn));
        assert_eq!(log.publication_revision(), revision);
    }

    #[test]
    fn checked_authored_recovery_requires_matching_origin_kind_and_generation() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let (mut state, source, recipe) = checked_session(&root, &recovery, &[]);
        let execution = begin_state_fixture_execution(&mut state, &source, &recipe);
        let private = execution.private_scope();
        assert_eq!(
            declare_state_fixture_cell(
                &mut state,
                &execution,
                &recipe,
                "data DirectFlag = DirectFlag",
            ),
            Generation(1)
        );
        let lib = state.lib_mut();
        let projection = lib.current_declaration_projection_in(private).unwrap();
        let recovered = Arc::new(
            tidepool_testing::with_settlement(|settlement| {
                tidepool_toolchain::declaration_join::certify_recovered_declaration_tip_in_context(
                projection.context().clone(),
                tidepool_toolchain::declaration_join::RecoveryDeclarationSelection {
                    origin:
                        tidepool_toolchain::declaration_join::RecoveryDeclarationOrigin::Authored {
                            generation: 1,
                            introduced_exports: lib
                                .log
                                .certified_authored_at(Generation(1))
                                .unwrap()
                                .introduced_exports()
                                .to_vec(),
                        },
                    root: tidepool_toolchain::declaration_join::ExactModuleIdentity {
                        unit: projection.receipt().reserved().unit.clone(),
                        module: projection.module_name().to_owned(),
                    },
                    lexical: projection.context().lexical_graph().to_vec(),
                    exports: projection.receipt().exports().to_vec(),
                    instances: projection.receipt().instances().clone(),
                    family_closure: projection.receipt().family_closure().to_vec(),
                },
                &lib.extra_include,
             settlement)
            })
            .unwrap(),
        );
        let restored = render::RecoveredDeclaration {
            turn: lib.log.turn(Generation(1)).unwrap().clone(),
            evidence: recovered.clone(),
            surface: lib.log.admitted_surface_at(Generation(1)).unwrap().clone(),
        };
        assert_eq!(
            lib.reserve_join_generation_durable().unwrap(),
            Generation(2)
        );
        let mut recovered_log = DeclLog::new();
        assert!(recovered_log.restore_high_water(Generation(2)));
        assert!(!recovered_log.restore_recovered(
            Generation(2),
            recovery::RecoveryNodeKind::Authored,
            restored.clone()
        ));
        assert!(!recovered_log.restore_recovered(
            Generation(1),
            recovery::RecoveryNodeKind::Join,
            restored.clone()
        ));
        assert!(recovered_log.restore_recovered(
            Generation(1),
            recovery::RecoveryNodeKind::Authored,
            restored
        ));
        lib.log = recovered_log;
        assert!(Arc::ptr_eq(
            &lib.current_recovered_declaration_in(private).unwrap(),
            &recovered
        ));
        assert_eq!(
            lib.current_module_in(private),
            Some(SessionModule::lib(Generation(1)))
        );
        assert_eq!(
            lib.import_line_in(private).unwrap(),
            format!("import {}", projection.module_name())
        );
    }

    #[test]
    fn later_data_declaration_shadows_a_type_referenced_by_a_live_value() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let (mut state, source, recipe) = checked_session(&root, &recovery, &[]);
        let execution = begin_state_fixture_execution(&mut state, &source, &recipe);
        let mut resident =
            ResidentSession::from_persistent_for_test(frunk::HNil, FixtureOutput, state);
        let private = execution.private_scope();
        let (before, _, _) = execute_fixture_cell_for(
            &mut resident,
            &source,
            &recipe,
            &execution,
            "data Version = OldVersion Int deriving Show\nold <- pure (OldVersion 1)",
        );
        let original = resident.public_visibility_snapshot_in(private).unwrap();
        assert!(original.bindings().iter().any(|(name, _)| name == "old"));
        let (after, _, _) = execute_fixture_cell_for(
            &mut resident,
            &source,
            &recipe,
            &execution,
            "data Version = NewVersion Bool deriving Show",
        );
        assert!(after > before);
        assert_eq!(
            resident
                .public_visibility_snapshot_in(private)
                .unwrap()
                .bindings(),
            original.bindings()
        );
        execute_fixture_cell_for(
            &mut resident, &source, &recipe, &execution,
            "if show old == \"OldVersion 1\" && show (NewVersion True) == \"NewVersion True\" then pure () else error \"wrong Version\"",
        );
    }
}
