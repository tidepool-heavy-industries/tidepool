//! Session declaration accumulation.
//!
//! A [`SessionLib`] accumulates user declarations as **source text** across
//! turns. Each `define` turn:
//!   1. extracts the declaration's binder names **from GHC** (never a Rust-side
//!      Haskell parser) — see [`turn::run_turn`]'s `Decl` verdict;
//!   2. appends a [`render::DeclTurn`] to the ordered log and bumps the
//!      [`Generation`];
//!   3. regenerates the whole `Tidepool.Session.Lib.G<g>` module as a pure
//!      function of the log (selective re-export) and writes it atomically
//!      into the session include tree.
//!
//! Later turns see prior declarations by importing `Tidepool.Session.Lib.G<g>`
//! through the batch-compile pipeline ([`crate::compile_haskell`]) with the
//! session dir on the include path at highest precedence. The value and type
//! persistent stores are handled elsewhere; this module is a standalone, usable
//! declaration REPL on its own.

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
    DeclarationPlaneCommit, DurablePublicBootstrap, MachineLease, MaterializationSetCommit,
    PersistentSession, ScopeRetirement, ValuePlaneCommit,
};

pub use admission::{
    CapturedCheckpointScope, CellAdmissionWork, DiscardedPrivateBinding, DiscardedPrivateWrites,
    HostCarrierAdmissionFailure, PendingHostValueWrite, PrivateCellPreparation,
    PrivateExecutionAdmission, PrivateExecutionCleanup, PrivateExecutionCleanupProgress,
    PrivateHostCarrierPreparation, PrivatePreparationSnapshot, PrivatePreparationWork,
    ReservedNotebookScope, ResidentSessionWork, RuntimeBindingInterfaceReservation,
    RuntimeCellAdmission, RuntimeCheckedItemAdmission, RuntimeCheckedPrefix,
    RuntimeCheckedPrefixSnapshot, RuntimeCheckedReturnOwner, RuntimeDurablePublicReadiness,
    RuntimeHostBindingAdmission, RuntimeLexicalScopeLease, RuntimeOriginalSource,
    RuntimeScopeDisposal, RuntimeWorldCellOperand, SupersededCompilerProgress,
    SupersededPrivateExecution, UnpublishedNotebookScope,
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

pub use facade::{
    ExactExportError, ExactExportSurface, ExactFacadeError, FacadeIdentity, MaterializedFacade,
};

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

use tidepool_codegen::binding_table::SourceLeaseKeys;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::{Generation, SessionId, SessionModule, SessionVarId};

pub use render::{
    subtract_import_list_names, DeclLog, DeclTurn, DeclarationKind, DeclarationRetraction,
    ExportItem, ModuleEnv, RenderedModule,
};

/// The stdlib include dir a candidate gen module needs at validation time, or
/// `None` when the caller's include path already carries one.
///
/// The candidate module imports stdlib sources (`Tidepool.Data.Text`, …), so a
/// stdlib root must be on the GHC search path or validation fails with a bare
/// "Could not find module" that reads like the user's declaration is wrong.
/// Production callers pass the server's stdlib dir through
/// [`SessionLib::with_validation_include`]; when they haven't, fall back to the
/// one locator ([`crate::toolchain::locate_stdlib`]).
///
/// A missing stdlib is a CONFIGURATION error and says so, instead of
/// surfacing as a downstream GHC scope error.
fn stdlib_include_for_validation(
    include: &[PathBuf],
) -> Result<Option<PathBuf>, crate::toolchain::ToolchainError> {
    if include.iter().any(|d| crate::toolchain::is_stdlib_root(d)) {
        return Ok(None);
    }
    crate::toolchain::locate_stdlib(&crate::toolchain::StdlibFallbacks::default())
        .map(|loc| Some(loc.dir))
}

/// Errors from the declaration-accumulation path.
#[derive(Debug)]
pub struct DeclarationValidationFailure {
    diagnostics: Vec<crate::diag::ExtractDiag>,
    anchor: String,
    line_offset: usize,
    source: String,
}

impl DeclarationValidationFailure {
    /// Render the structured GHC diagnostics for one frontend-owned location.
    #[must_use]
    pub fn render(&self, label: &str) -> String {
        self.render_with_offset(label, self.line_offset)
    }

    /// Render against the exact input unit a frontend submitted. Declaration
    /// modules may hoist trusted imports ahead of that unit, so the module's
    /// generic body offset can be intentionally unavailable. Matching the
    /// compiler-highlighted source line back to this one unit restores local
    /// coordinates without parsing Haskell or relabeling foreign diagnostics.
    #[must_use]
    pub fn render_for_input(&self, label: &str, input: &str) -> String {
        self.rejection_for_input(label, input).output
    }

    /// [`Self::render_for_input`]'s text plus the same GHC diagnostics as
    /// data, in the coordinates the text shows. The declaration path and the
    /// cell path converge on one receipt type, so they converge on one
    /// rejection shape too.
    #[must_use]
    pub fn rejection_for_input(
        &self,
        label: &str,
        input: &str,
    ) -> crate::session::CompileRejection {
        let matched = self
            .diagnostics
            .iter()
            .filter_map(|diagnostic| diagnostic.span.as_ref())
            .find_map(|span| {
                if !span.file.ends_with(&self.anchor) {
                    return None;
                }
                let generated_line = (span.start_line as usize).checked_sub(1)?;
                let generated = self.source.lines().nth(generated_line)?;
                input
                    .lines()
                    .position(|line| line == generated)
                    .and_then(|local| (span.start_line as usize).checked_sub(local + 1))
            });
        let offset = matched.unwrap_or(self.line_offset);
        let mut rejection = self.rejection_with_offset(label, offset);
        if matched.is_none() {
            // No GHC diagnostic span matched this anchor, or the generated line
            // it pointed at could not be found in the caller's own submitted
            // text. `self.line_offset` is a plausible but unverified fallback —
            // say so, rather than rendering a precise-looking line number that
            // may not correspond to anything the caller actually wrote.
            rejection.output.push_str(
                "\n\n(line numbers refer to the generated module; they could not be matched to \
                 your submitted text)",
            );
        }
        rejection
    }

    fn render_with_offset(&self, label: &str, line_offset: usize) -> String {
        self.rejection_with_offset(label, line_offset).output
    }

    fn rejection_with_offset(
        &self,
        label: &str,
        line_offset: usize,
    ) -> crate::session::CompileRejection {
        // Generated session modules belong to main; warning selection uses the
        // compiler's exact logical coordinate, separately from snippet suffixes.
        let warning_coordinate = format!("main/{}", self.anchor);
        let rendered = crate::diag::render_diagnostics_structured(
            &self.diagnostics,
            &crate::diag::RenderOpts {
                anchor: &self.anchor,
                label,
                user_lines: None,
                line_offset,
                col_indent: 0,
                generated_warnings: crate::diag::GeneratedWarningPolicy::KeepOnly(
                    &warning_coordinate,
                ),
                source: &self.source,
            },
        );
        crate::session::CompileRejection {
            output: rendered.text,
            diagnostics: rendered.diagnostics,
        }
    }
}

impl std::fmt::Display for DeclarationValidationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.render("<decl>").fmt(formatter)
    }
}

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
    #[error("declaration in scope {scope:?} requires certification against its published sources")]
    PublishedSourceRequiresCertification { scope: ScopeId },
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
    /// The candidate gen module failed to type-check via GHC. The declaration
    /// log has been rolled back; the session remains usable.
    #[error("declaration type-check failed: {0}")]
    ValidationFailed(DeclarationValidationFailure),
    /// The toolchain itself is misconfigured — no extract, no stdlib, or a
    /// skewed extract/stdlib pair. Never caused by the user's declaration.
    #[error("toolchain: {0}")]
    Toolchain(#[from] crate::toolchain::ToolchainError),
    /// A scope-taking mutation (a mount, a scoped define/retract, a scope
    /// assignment) targeted a [`ScopeId`] that is not live — never minted, or
    /// already retired. A dead scope's lookup chain is empty, so anything
    /// written under it would be permanently unreachable and, for a mounted
    /// root, a permanent GC root by construction. Never the user's
    /// declaration — a stale or forged `ScopeId`.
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
    #[error("compiler world cannot capture generic source binding {id:?} in {module:?} (scope={scope:?})")]
    UnsupportedCompilerWorldBinding {
        binding: tidepool_repr::BindingName,
        identity: tidepool_repr::execution_schema::SymbolIdentity,
        id: tidepool_repr::SessionVarId,
        scope: ScopeId,
        module: SessionModule,
    },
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
    #[error("compiler input witness {revision} cannot retain up to {possible_retirements} pending stub retirements")]
    CompilerInputWitnessExhausted {
        revision: u64,
        possible_retirements: usize,
    },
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

/// Exact public lexical view captured under one resident-machine checkout.
/// The epoch is persistent-session owned and distinct from compiler allocation
/// generations; the declaration tip and full binding identities also permit
/// exact stale checks while concurrent publication is being introduced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicVisibilitySnapshot {
    pub scope: ScopeId,
    pub epoch: u64,
    pub declaration_tip: Generation,
    pub machine_incarnation: Option<SessionId>,
    pub bindings: Vec<(String, SessionVarId)>,
    pub source_instances: SourceLeaseKeys,
    pub source_selection: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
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

/// Exact relevant visibility and scoped compiler commitments. An execution
/// already owns its private snapshot and view, even across metadata retries.
#[derive(Clone)]
pub struct PublicationSemanticBase {
    library: uuid::Uuid,
    expected_public: PublicVisibilitySnapshot,
    public_view: PublicationViewWitness,
    intent: PublicationIntent,
}

impl PublicationSemanticBase {
    fn expected_private(&self) -> &PublicVisibilitySnapshot {
        match &self.intent {
            PublicationIntent::Final(intent) => intent.private_snapshot(),
            PublicationIntent::HostBindings { snapshot, .. } => snapshot,
        }
    }

    fn private_view(&self) -> &PublicationViewWitness {
        match &self.intent {
            PublicationIntent::Final(intent) => intent.private_view(),
            PublicationIntent::HostBindings { view, .. } => view,
        }
    }
}

#[derive(Clone)]
pub(super) enum PublicationViewWitness {
    Finite([u8; 32]),
    World {
        key: persistent::CompileViewKey,
        binding_snapshot: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
        logical: [u8; 32],
    },
}

impl PartialEq for PublicationViewWitness {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Finite(a), Self::Finite(b)) => a == b,
            (
                Self::World {
                    key: a,
                    binding_snapshot: issued,
                    logical: x,
                },
                Self::World {
                    key: b,
                    binding_snapshot: observed,
                    logical: y,
                },
            ) => {
                x == y
                    && (a == b
                        || a.matches_revalidated_bindings(b, issued, || {
                            Ok::<_, std::convert::Infallible>(observed.as_ref())
                        })
                        .unwrap_or_else(|never| match never {}))
            }
            _ => false,
        }
    }
}
impl Eq for PublicationViewWitness {}

impl PublicationViewWitness {
    fn is_current(
        &self,
        session: &PersistentSession,
        scope: ScopeId,
    ) -> Result<bool, SessionError> {
        match self {
            Self::Finite(digest) => Ok(session.compile_view_digest_in(scope) == Some(*digest)),
            Self::World {
                key,
                binding_snapshot,
                logical,
            } => Ok(
                session.retained_world_key_is_current(scope, key, binding_snapshot)?
                    && session.has_lib()
                    && session
                        .lib()
                        .tips
                        .get(&scope)
                        .and_then(|tip| tip.inspection_world.live())
                        .is_some_and(|association| association.world.logical_id() == logical),
            ),
        }
    }

    fn version_fact(&self) -> serde_json::Value {
        match self {
            Self::Finite(digest) => serde_json::json!(digest),
            Self::World { logical, .. } => serde_json::json!({ "world": logical }),
        }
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
    binding_writes: Vec<(String, SessionVarId)>,
    final_source_instances: recovery::RecoverySourceInstances,
}

impl DurableWriteBase {
    /// The observed frame is already complete and ordered. Replay just the
    /// winning writes last so a binding with the same name replaces it.
    fn binding_updates<'a>(
        &'a self,
        public: &'a PublicVisibilitySnapshot,
    ) -> impl Iterator<Item = &'a (String, SessionVarId)> + Clone {
        public.bindings.iter().chain(&self.binding_writes)
    }
}

#[derive(Clone)]
enum PublicationIntent {
    Final(Arc<FrozenWorldExecution>),
    HostBindings {
        snapshot: PublicVisibilitySnapshot,
        view: PublicationViewWitness,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingPublicationPolicy {
    ExactPromotion,
    ActivationInput,
}

/// Immutable exact visibility and the durable write base captured by the owner.
#[derive(Clone)]
pub struct PublicManifestBase {
    owner_stamp: OwnerStamp,
    semantic: PublicationSemanticBase,
    session: SessionId,
    path: PathBuf,
    target: PublicPublicationBaseline,
    public_scope: ScopeId,
    private_scope: ScopeId,
    write_ids: Vec<SessionVarId>,
    source_keys: SourceLeaseKeys,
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

    fn into_certified(self) -> CertifiedPublication {
        match self.0 {
            StagedPublication::Bindings { base, .. } => CertifiedPublication::Bindings(base),
            StagedPublication::Declarations { accepted, .. } => {
                CertifiedPublication::Declarations(accepted)
            }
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
                        base.binding_updates(&self.semantic.expected_public),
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
    env: ModuleEnv,
    /// Extra `--include` dirs for decl binder-extraction + candidate validation,
    /// beyond `root` and the auto-derived stdlib `lib/`. When `env` imports
    /// modules that live outside the stdlib tree — notably the generated
    /// `Tidepool.Effects` (so a `session_def` helper can use `Member` constraints and call
    /// effect verbs) — those dirs must be here or validation fails to resolve
    /// the import. Empty by default (the pure `standalone_default` surface needs
    /// only the stdlib). Set via [`with_validation_include`](Self::with_validation_include).
    extra_include: Vec<PathBuf>,
    /// Each scope's current persistent declaration environment tip: the generation a new turn in that
    /// scope chains its [`DeclTurn::parent`] from. `SessionLib`
    /// does not own the [`tidepool_codegen::scope::ScopeTree`] itself (that
    /// lives on `PersistentSession`) — it only keys this map by whatever
    /// [`ScopeId`] a caller passes to an `_in` method.
    ///
    /// ROOT is seeded at [`Self::open`] and every other scope is seeded from
    /// its PARENT's tip at mint time ([`Self::seed_scope`], called by
    /// `PersistentSession::mint_scope`, which owns the tree). That seeding is
    /// load-bearing, not bookkeeping: a scope absent from this map resolves to
    /// `Generation(0)` — the empty environment — and NEVER to the log's global
    /// tip. Falling back to the global tip would hand a scope whatever turn
    /// happened to be pushed last in ANY scope, so a sibling defining between
    /// a scope's mint and its first use would leak into it, and a child
    /// defining before its parent's next turn would leak UPWARD. Both would
    /// violate the rule that a scope's lookups are visible only to itself and
    /// its descendants, never sideways or upward; the regression is pinned by
    /// `session_decl_scope_tree.rs`.
    tips: HashMap<ScopeId, ScopeDeclarationState>,
    durable_graph: Option<DurableDeclarationGraph>,
    /// Actor incarnations in one session have distinct process-local lexical
    /// scopes, including inherited-context children.
    durable_public_scopes: BTreeMap<RecoveryPublicOwner, ScopeId>,
}

/// One scoped declaration baseline and its privately issued source custody.
#[derive(Clone, Default)]
pub(crate) struct ScopeDeclarationState {
    pub(crate) tip: Generation,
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

/// Exact declaration module prepared for cell compilation without advancing
/// the live declaration log or scope tip.
#[derive(Clone, Debug)]
pub struct StagedDeclaration {
    generation: Generation,
    reserved: bool,
    persistence: DeclarationPersistence,
    module: SessionModule,
    receipt: DeclarationReceipt,
    exact_context:
        Option<std::sync::Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
    session_id: SessionId,
    root: PathBuf,
    scope: ScopeId,
    base_generation: Generation,
    base_tip: Generation,
    turn: DeclTurn,
    visible_values: Vec<(SessionVarId, String)>,
    /// The exact bytes GHC validated. Installing this candidate ([`SessionLib::
    /// adopt_staged_batch_with_receipt_and_vals_in`]) writes precisely these
    /// bytes into the shared session root — never a re-render — so what lands
    /// in the include tree is provably what GHC already checked, whether that
    /// validation ran under this session's checkout (the single-checkout path)
    /// or off it, against a private candidate directory (a split cell
    /// preparation).
    rendered: RenderedModule,
    certified_authored: Option<Arc<lexical_projection::PreparedAuthoredDeclaration>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeclarationPersistence {
    Durable,
    Ephemeral,
}

impl StagedDeclaration {
    fn replaced_value_names(&self) -> Vec<String> {
        use tidepool_toolchain::declaration_join::ExportNamespace;
        let mut names = match &self.certified_authored {
            Some(certificate) => certificate
                .evidence
                .introduced_exports()
                .iter()
                .flat_map(|export| std::iter::once(&export.head).chain(export.children.iter()))
                .filter(|identity| {
                    matches!(
                        identity.namespace,
                        ExportNamespace::Value
                            | ExportNamespace::Constructor
                            | ExportNamespace::Field
                    )
                })
                .map(|identity| identity.occurrence.clone())
                .collect::<Vec<_>>(),
            None => self
                .items()
                .iter()
                .flat_map(ExportItem::value_names)
                .map(str::to_owned)
                .collect(),
        };
        names.sort();
        names.dedup();
        names
    }

    #[must_use]
    pub fn generation(&self) -> Generation {
        self.generation
    }
    #[must_use]
    pub fn module(&self) -> SessionModule {
        self.module
    }
    #[must_use]
    pub fn receipt(&self) -> &DeclarationReceipt {
        &self.receipt
    }
    #[must_use]
    pub fn scope(&self) -> ScopeId {
        self.scope
    }
    #[must_use]
    pub fn items(&self) -> &[ExportItem] {
        &self.turn.items
    }
    /// Attach the live-value environment a candidate was rendered against, so
    /// [`SessionLib::adopt_staged_batch_with_receipt_and_vals_in`] can detect
    /// a binding change since. A split cell preparation calls this itself,
    /// off-checkout, after [`validate_declaration_candidate`] returns —
    /// [`PersistentSession::stage_declarations_in`] does the equivalent for
    /// the single-checkout path.
    #[must_use]
    pub fn with_visible_values(mut self, values: Vec<(SessionVarId, String)>) -> Self {
        self.visible_values = values;
        self
    }
}

/// A pure render of the next declaration candidate for `scope`: the exact
/// generation, module identity, rendered `.hs` text, and the log/binding
/// baseline it was rendered against — everything [`validate_declaration_candidate`]
/// needs to write and GHC-validate the candidate **off** the machine
/// checkout, and everything [`SessionLib::adopt_staged_batch_with_receipt_and_vals_in`]
/// needs to detect that baseline moving before installing it. Building this
/// touches no disk and runs no compiler; it is a pure function of
/// [`SessionLib`]'s in-memory log, so it is cheap enough to compute under a
/// checkout that is released immediately after.
#[derive(Clone, Debug)]
pub struct DeclarationCandidateRender {
    projection_basis: Option<lexical_projection::CapturedDeclarationBasis>,
    exact_context:
        Option<std::sync::Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
    session_id: SessionId,
    root: PathBuf,
    extra_include: Vec<PathBuf>,
    pragmas: String,
    scope: ScopeId,
    base_generation: Generation,
    base_tip: Generation,
    generation: Generation,
    reserved: bool,
    rendered: RenderedModule,
    turn: DeclTurn,
    receipt: DeclarationReceipt,
    inject_modules: Vec<String>,
}

impl DeclarationCandidateRender {
    /// Use the actor's source layer when validating a declaration import.
    /// The layer precedes shared roots, as it does for whole-cell checks.
    #[must_use]
    pub fn with_source_layer(mut self, roots: &[PathBuf]) -> Self {
        let mut include = roots.to_vec();
        include.extend(self.extra_include);
        self.extra_include = include;
        self
    }

    #[must_use]
    pub fn generation(&self) -> Generation {
        self.generation
    }
    #[must_use]
    pub fn module(&self) -> SessionModule {
        self.rendered.module
    }
    #[must_use]
    pub fn scope(&self) -> ScopeId {
        self.scope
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

    /// Open a session rooted at `root` (created if absent). `env` controls the
    /// generated modules' pragma/import surface; pass
    /// [`ModuleEnv::standalone_default`] for the pure Lane-A surface.
    pub fn open(
        id: SessionId,
        root: impl Into<PathBuf>,
        env: ModuleEnv,
    ) -> Result<SessionLib, SessionError> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        // Nothing but `ResidentSession::mount_carrier_in`'s hand-written
        // stub writes a `.hs` source under `Tidepool/Session/Val` (an
        // ordinary compiled bind is injected from its `.hi`, never a source
        // file at this path). Hand-written stubs belong to the old heap and
        // must not remain on GHC's include path after restart. Original `.hi`
        // files stay immutable; the recovery allocation fence burns their
        // issued identities before either namespace can mint another module.
        if let Some(val_dir) = SessionModule::val(Generation(0))
            .relative_hs_path()
            .rsplit_once('/')
            .map(|(dir, _)| root.join(dir))
        {
            match std::fs::read_dir(&val_dir) {
                Ok(entries) => {
                    for entry in entries {
                        let path = entry?.path();
                        if path.extension().is_some_and(|extension| extension == "hs") {
                            std::fs::remove_file(&path)?;
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(SessionLib {
            id,
            compile_view_identity: uuid::Uuid::new_v4(),
            root,
            log: DeclLog::new(),
            value_generation: Generation(0),
            allocation_floor: Generation(0),
            generation_lease: None,
            local_generation_issued: false,
            env,
            extra_include: Vec::new(),
            // ROOT starts at the empty environment. Seeding it explicitly is
            // what keeps `scope_tip`'s miss case meaning "empty" rather than
            // "whatever was pushed last anywhere" — see the field docs.
            tips: HashMap::from([(ScopeId::ROOT, ScopeDeclarationState::default())]),
            durable_graph: None,
            durable_public_scopes: BTreeMap::new(),
        })
    }

    /// Bind one actor incarnation to its public lexical scope in this process.
    /// Another actor may share the manifest but cannot claim this scope.
    fn bind_durable_public_scope(
        &mut self,
        owner: RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        if self.durable_graph.is_none()
            || self
                .durable_public_scopes
                .get(&owner)
                .is_some_and(|bound| *bound != scope)
            || self
                .durable_public_scopes
                .iter()
                .any(|(bound_owner, bound_scope)| bound_owner != &owner && *bound_scope == scope)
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
        owner: RecoveryPublicOwner,
        owner_stamp: OwnerStamp,
        semantic: PublicationSemanticBase,
        public_scope: ScopeId,
        private_scope: ScopeId,
        write_ids: Vec<SessionVarId>,
        source_keys: SourceLeaseKeys,
        binding_writes: Vec<(String, SessionVarId)>,
        final_source_instances: recovery::RecoverySourceInstances,
    ) -> Result<PublicManifestBase, SessionError> {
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
        if self.durable_public_scopes.get(&owner) != Some(&public_scope) {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(PublicManifestBase {
            owner_stamp,
            semantic,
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
                binding_writes,
                final_source_instances,
            }),
            public_scope,
            private_scope,
            write_ids,
            source_keys,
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
                .any(|scope| *scope == ticket.public_scope)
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
            || self.durable_public_scopes.get(&captured.owner) != Some(&ticket.public_scope)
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

    /// Add include dirs used when extracting binders and validating candidate
    /// gen modules (e.g. the `Tidepool.Effects` dir + stdlib `lib/` when `env`
    /// is the full-eval [`session_decl_module_env`](crate) surface). Without
    /// these, a decl importing `Tidepool.Effects` fails validation with
    /// "Could not find module `Tidepool.Effects'". Chainable on `open`.
    #[must_use]
    pub fn with_validation_include(mut self, dirs: Vec<PathBuf>) -> Self {
        self.extra_include = dirs;
        self
    }

    /// Stable identity of the session whose exact gen modules this library
    /// renders. A [`SessionModule`] is only unique together with this id.
    #[must_use]
    pub fn session_id(&self) -> SessionId {
        self.id
    }

    /// The include directory to place on the GHC search path (highest precedence).
    #[must_use]
    pub fn include_dir(&self) -> &Path {
        &self.root
    }

    /// The current generation (`Generation(0)` until the first `define`).
    #[must_use]
    pub fn generation(&self) -> Generation {
        self.log.generation()
    }

    /// The generation `scope`'s persistent declaration environment currently stands at — the
    /// [`DeclTurn::parent`] a new turn in `scope` chains from. `Generation(0)`
    /// means `scope` has never had a turn pushed (nor inherited one): the same
    /// meaning as an empty session at ROOT. There is NO fallback to the log's
    /// global tip — see the `tips` field docs for why that is load-bearing, and
    /// why a scope minted outside `PersistentSession::mint_scope` therefore
    /// starts empty rather than inheriting anything.
    #[must_use]
    pub fn scope_tip(&self, scope: ScopeId) -> Generation {
        self.tips
            .get(&scope)
            .map_or(Generation(0), |state| state.tip)
    }

    /// Seed `scope`'s decl tip with the generation it INHERITS — its parent's
    /// tip at mint time. Called by `PersistentSession::mint_scope`, which owns
    /// the [`ScopeTree`](tidepool_codegen::scope::ScopeTree) and is therefore
    /// the only place that knows a scope's parent.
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
                published_sources: Vec::new(),
                native_sources: Default::default(),
                inspection_world: Default::default(),
                initial_facades: None,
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
        if let Some(state) = self.tips.get(&parent).cloned() {
            self.tips.insert(child, state);
        }
    }

    pub(crate) fn set_scope_tip_in(&mut self, scope: ScopeId, tip: Generation) {
        let context = self.log.joined_context_at(tip);
        let state = self.tips.entry(scope).or_default();
        state.tip = tip;
        state.exact_context = context.map(recovery::ScopedCompilerContext::new);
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

    /// The replayable decl half of a `:program` notebook repaint: turn source
    /// texts in log order, with fully-superseded turns dropped so a name
    /// redefined across separate turns emits only its LATEST definition
    /// instead of overlapping clauses GHC would reject. See
    /// [`DeclLog::replayable_sources`] for the exact latest-wins rule (it mirrors
    /// the eval-time module scoping).
    #[must_use]
    pub fn decl_sources(&self) -> Vec<&str> {
        self.log.replayable_sources()
    }

    /// Names of every value/function binder introduced across all declaration
    /// turns (all generations, not just the current one). Used by the eval
    /// assembler to hide session-defined names from the Prelude import so a
    /// user function named `over`/`view`/etc. resolves unambiguously to the
    /// session decl rather than the Prelude re-export.
    /// `decl_value_names() == decl_value_names_in(ScopeId::ROOT)`.
    #[must_use]
    pub fn decl_value_names(&self) -> Vec<&str> {
        self.decl_value_names_in(ScopeId::ROOT)
    }

    /// [`Self::decl_value_names`], but walking only `scope`'s own parent
    /// chain — a sibling scope's same-named value never shadows this one.
    #[must_use]
    pub fn decl_value_names_in(&self, scope: ScopeId) -> Vec<&str> {
        // Latest-wins with retraction: a name removed by a later retraction turn
        // (its binding migrated to the persistent binding store) is no longer a persistent declaration environment
        // value, so it drops out.
        let mut live: Vec<&str> = Vec::new();
        for g in self.log.chain_from_root(self.scope_tip(scope)) {
            let turn = self.log.turn(g).expect("scope tip is committed");
            for r in &turn.retracts {
                live.retain(|n| {
                    !r.selects(
                        tidepool_toolchain::declaration_join::ExportNamespace::Value,
                        n,
                    )
                });
            }
            for item in &turn.items {
                if let ExportItem::Value { name } = item {
                    live.retain(|n| *n != name.as_str());
                    live.push(name.as_str());
                }
            }
        }
        live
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
        self.log.current_heads_at(self.scope_tip(scope))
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
        self.log.current_items_at(self.scope_tip(scope))
    }

    /// A declaration value's compiler-rendered type, retained with its exact
    /// defining generation.
    #[must_use]
    pub fn declaration_value_type(&self, generation: u64, name: &str) -> Option<&str> {
        self.log.value_type_at(Generation(generation), name)
    }

    /// Cache one compatibility inspection batch against the exact visible
    /// generations it described. Stale entries are ignored.
    pub fn retain_declaration_value_types_in(
        &mut self,
        scope: ScopeId,
        types: &[(String, u64, String)],
    ) {
        let tip = self.scope_tip(scope);
        self.log.retain_value_types_at(tip, types);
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
        let available = self.log.exports_at(self.scope_tip(scope));
        let mut selected = Vec::new();
        for head in heads
            .iter()
            .map(|head| head.trim())
            .filter(|head| !head.is_empty())
        {
            let matching = available
                .iter()
                .filter(|item| {
                    item.head_name() == head
                        && namespace.is_none_or(|namespace| namespace == item.head_namespace())
                })
                .collect::<Vec<_>>();
            if matching.is_empty() {
                return Err(ExactExportError::UnknownExport {
                    scope,
                    name: head.to_string(),
                });
            }
            // A spelling selects all its declaration namespaces, never an arbitrary first match.
            for item in matching {
                if !selected.iter().any(|prior: &ExportItem| {
                    prior.head_namespace() == item.head_namespace()
                        && prior.head_name() == item.head_name()
                }) {
                    selected.push(item.clone());
                }
            }
        }
        let declarations = if selected.is_empty() {
            Some(Vec::new())
        } else {
            self.log
                .certified_exports_at(self.scope_tip(scope))
                .and_then(|exports| {
                    selected
                        .iter()
                        .map(|item| {
                            exports
                                .iter()
                                .find(|export| {
                                    export.head.namespace == item.head_namespace()
                                        && export.head.occurrence == item.head_name()
                                })
                                .cloned()
                        })
                        .collect::<Option<Vec<_>>>()
                })
        };
        if let Some(exports) = declarations.filter(|exports| !exports.is_empty()) {
            let baseline =
                lexical_projection::CapturedDeclarationBasis::capture_private(self, scope)
                    .map_err(|_| ExactExportError::UncertifiedExports)?;
            ExactExportSurface::certified(
                self.id,
                self.current_module_in(scope),
                baseline,
                exports,
                self.extra_include.clone(),
            )
        } else {
            Ok(ExactExportSurface::legacy(
                self.id,
                self.current_module_in(scope),
                selected,
            ))
        }
    }

    /// Append a declaration turn. Extracts binder names from GHC, regenerates the
    /// gen-versioned module, writes it atomically, validates it type-checks via GHC,
    /// and returns the new generation.
    ///
    /// `decl_text` may contain several top-level declarations; their binders are
    /// classified together as this turn's introduced names.
    ///
    /// Empty / whitespace-only `decl_text` is a **no-op**: returns the current
    /// generation without bumping it.
    ///
    /// Syntactically-invalid declarations are rejected here as structured GHC
    /// diagnostics (`SessionError::Compile(CompileError::Diagnostics(_))`) and
    /// the log is left untouched.
    ///
    /// Declarations that parse but fail to type-check are also rejected: the
    /// candidate gen module is compiled via a thin wrapper; on failure the log is
    /// rolled back and the gen module file deleted so subsequent turns cannot pick
    /// up a stale poisoned module (`SessionError::ValidationFailed`). This covers
    /// ALL declaration kinds — `data`, `class`, `instance`, `type`, and values.
    pub fn define(
        &mut self,
        decl_text: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_batch(&[decl_text], settlement)
    }

    /// [`Self::define`], but against `scope`'s own persistent declaration environment rather than
    /// ROOT's — see [`Self::define_batch_with_vals_in`].
    pub fn define_scoped_in(
        &mut self,
        scope: ScopeId,
        decl_text: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_batch_with_vals_in(scope, &[decl_text], &[], &[], settlement)
    }

    /// [`Self::define`] plus scoping the declaration against live session
    /// values: `import_modules` (current `Val.G<g>` per still-live name) are
    /// imported unqualified into the rendered decl module; `inject_modules`
    /// (every still-live `Val.G<g>`, including shadowed gens) are passed to the
    /// extract as `--inject-val` so their `.hi` ifaces resolve at validation
    /// time. Lets a decl (`f x = … g …`) reference a prior session value `g`
    /// the way a genuine GHCi top-level definition would.
    pub fn define_with_vals(
        &mut self,
        decl_text: &str,
        import_modules: &[String],
        inject_modules: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_batch_with_vals(&[decl_text], import_modules, inject_modules, settlement)
    }

    /// Define SEVERAL declarations as ONE generation — they land in one module
    /// and GHC typechecks them together, so a type signature and its binding,
    /// or a mutual-recursion SCC, split across separate block items still work
    /// (whole-block decl elaboration). `define` is the single-decl case.
    ///
    /// Binders are extracted from the concatenation (one parse), the sources
    /// ride as one `DeclTurn` (`render_module` already emits every source of a
    /// turn into one module), and validation/rollback are identical to
    /// `define`. Empty/whitespace sources are dropped; an all-empty batch is a
    /// no-op.
    ///
    /// Always shadows wildcard-imported names (`Library`, `Tidepool.Prelude`,
    /// …) with this session's own decl heads — GHCi parity for ANY session
    /// decl, pure or genuine: `f x = …` at the prompt always shadows an
    /// imported `f`, and a pure `let`/`<-` bind promoted into a decl
    /// (`tidepool-repl`'s `try_pure_bind_as_decl`) shadows exactly the same
    /// way, so pure and effectful binds stay interchangeable.
    pub fn define_batch(
        &mut self,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_batch_with_vals(decl_texts, &[], &[], settlement)
    }

    /// [`Self::define_batch`] plus session-value scoping — see
    /// [`Self::define_with_vals`] for what `import_modules`/`inject_modules` do.
    /// `define_batch_with_vals(...) == define_batch_with_vals_in(ScopeId::ROOT, ...)`.
    pub fn define_batch_with_vals(
        &mut self,
        decl_texts: &[&str],
        import_modules: &[String],
        inject_modules: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_batch_with_vals_in(
            ScopeId::ROOT,
            decl_texts,
            import_modules,
            inject_modules,
            settlement,
        )
    }

    /// [`Self::define_batch_with_vals`], but the new turn chains from
    /// `scope`'s own tip instead of ROOT's — the ONE real define
    /// implementation; every other `define*` funnels into this one. On
    /// failure (write or GHC validation), `scope`'s tip is restored to
    /// exactly what it was before this call, and every OTHER scope's tip is
    /// left untouched — a failed define in a child scope never disturbs a
    /// sibling or the parent.
    pub fn define_batch_with_vals_in(
        &mut self,
        scope: ScopeId,
        decl_texts: &[&str],
        import_modules: &[String],
        inject_modules: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        let Some(receipt) = self.declaration_receipt(decl_texts, settlement)? else {
            return Ok(self.scope_tip(scope));
        };
        self.define_batch_with_receipt_and_vals_in(
            scope,
            &SourceImports::new(),
            &receipt,
            import_modules,
            inject_modules,
            settlement,
        )
    }

    /// Ask GHC for the declaration facts that will authorize a commit. This is
    /// parse-only and mutates neither the log nor the generated module tree.
    /// The returned receipt must be passed unchanged to
    /// [`Self::define_batch_with_receipt_and_vals_in`].
    pub(crate) fn declaration_receipt(
        &self,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<DeclarationReceipt>, SessionError> {
        let sources: Vec<String> = decl_texts
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| (*s).to_string())
            .collect();
        if sources.is_empty() {
            return Ok(None);
        }

        let combined = sources.join("\n\n");
        let mut binder_include: Vec<&Path> = vec![self.root.as_path()];
        binder_include.extend(self.extra_include.iter().map(PathBuf::as_path));

        let decl_template = TurnTemplate {
            kind: TemplateSelector::Decl,
            source: format!(
                "{}\nmodule SessionDecls where\n{{{{CELL_IMPORTS}}}}\n{{{{TURN}}}}\n",
                self.env.pragmas
            ),
        };
        let turn_result = run_turn(
            TurnRequest {
                exact_context: None,
                session_id: Some(self.session_id()),
                turn_text: &combined,
                templates: std::slice::from_ref(&decl_template),
                include: &binder_include,
                session_root: self.root.as_path(),
                inject_modules: &[],
                gen: 0,
                verdict: Some(TurnClassification {
                    kind: TurnKind::Decl,
                    binders: Vec::new(),
                    items: Vec::new(),
                }),
                retained_imports: &[],
            },
            settlement,
        )
        .map_err(|failure| SessionError::Compile(failure.error))?;
        let receipt = match turn_result {
            TurnResult::Decl(receipt) => receipt,
            other => {
                return Err(SessionError::Compile(crate::CompileError::ExtractFailed(
                    format!("decl verdict produced an unexpected TurnResult variant: {other:?}"),
                )))
            }
        };
        Ok(Some(receipt))
    }

    /// Commit normalized source using the exact GHC receipt returned by
    /// [`Self::declaration_receipt`]. Keeping receipt acquisition separate from
    /// mutation lets [`PersistentSession`] derive binding-store eviction and
    /// validation imports from the same facts before this atomic commit.
    pub(crate) fn define_batch_with_receipt_and_vals_in(
        &mut self,
        scope: ScopeId,
        external: &SourceImports,
        receipt: &DeclarationReceipt,
        import_modules: &[String],
        inject_modules: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        if self.durable_graph.is_some() {
            let candidate = self.render_admitted_candidate_in(
                scope,
                external,
                receipt,
                import_modules,
                inject_modules,
            )?;
            let staged = validate_declaration_candidate(candidate, &self.root, settlement)?;
            return self.adopt_staged_batch_with_receipt_and_vals_in(staged, &[]);
        }
        let sources = vec![receipt.source.replay_source(external)];
        let workbench_imports = receipt.source.prologue.workbench_imports();

        let tip_before = self.tips.get(&scope).cloned();
        let gen = self.push_turn_in(
            scope,
            DeclTurn {
                normalized: receipt.source.clone(),
                external_imports: external.clone(),
                sources: sources.clone(),
                workbench_imports,
                items: receipt.items.clone(),
                value_types: BTreeMap::new(),
                retracts: Vec::new(),
                parent: None, // set inside push_turn_in from scope's tip
            },
        )?;
        let rendered = render::render_module_with_vals(&self.log, gen, &self.env, import_modules);
        // Roll the just-pushed turn back on a write failure, exactly as the
        // validation-failure path below does — a bare `?` here would bump the
        // generation permanently while leaving no on-disk module, poisoning
        // every later turn that imports the (missing) gen module.
        if let Err(e) = self.write_module(&rendered) {
            assert!(self.log.pop_latest_committed(gen));
            self.restore_tip(scope, tip_before);
            return Err(e);
        }

        // Validate ALL turns via GHC. On failure, roll back the log and delete
        // the gen module file so later turns don't import a poisoned module.
        let value_types =
            match self.validate_candidate(&rendered, &receipt.items, inject_modules, settlement) {
                Ok(types) => types,
                Err(error) => {
                    assert!(self.log.pop_latest_committed(gen));
                    let gen_path = self.root.join(rendered.module.relative_hs_path());
                    if let Err(err) = std::fs::remove_file(&gen_path) {
                        tracing::warn!(
                            ?err,
                            path = %gen_path.display(),
                            "failed to delete poisoned generated module after validation failure"
                        );
                    }
                    self.restore_tip(scope, tip_before);
                    return Err(error);
                }
            };
        self.log
            .turn_mut(gen)
            .expect("just committed declaration")
            .value_types = value_types;

        Ok(gen)
    }

    /// The pure half of declaration staging: render the next candidate
    /// module against a cloned log, without writing it to disk or invoking
    /// GHC. Cheap enough to run under a checkout that is released
    /// immediately after — see [`DeclarationCandidateRender`].
    pub(crate) fn render_candidate_in(
        &self,
        scope: ScopeId,
        external: &SourceImports,
        receipt: &DeclarationReceipt,
        import_modules: &[String],
        inject_modules: &[String],
    ) -> DeclarationCandidateRender {
        let sources = vec![receipt.source.replay_source(external)];
        let workbench_imports = receipt.source.prologue.workbench_imports();
        let mut log = self.log.clone();
        let turn = DeclTurn {
            normalized: receipt.source.clone(),
            external_imports: external.clone(),
            sources,
            workbench_imports,
            items: receipt.items.clone(),
            value_types: BTreeMap::new(),
            retracts: Vec::new(),
            parent: (self.scope_tip(scope).0 > 0).then_some(self.scope_tip(scope)),
        };
        let generation = log.push(turn.clone());
        let rendered = render::render_module_with_vals(&log, generation, &self.env, import_modules);
        DeclarationCandidateRender {
            projection_basis: None,
            exact_context: self.current_exact_context_in(scope),
            session_id: self.id,
            root: self.root.clone(),
            extra_include: self.extra_include.clone(),
            pragmas: self.env.pragmas.clone(),
            scope,
            base_generation: self.log.generation(),
            base_tip: self.scope_tip(scope),
            generation,
            reserved: false,
            rendered,
            turn,
            receipt: receipt.clone(),
            inject_modules: inject_modules.to_vec(),
        }
    }

    /// In attached v2, burn the rendered candidate's identity durably before
    /// it leaves the checkout for compiler validation. Unattached sessions
    /// keep the existing sequential candidate path.
    pub(crate) fn render_admitted_candidate_in(
        &mut self,
        scope: ScopeId,
        external: &SourceImports,
        receipt: &DeclarationReceipt,
        import_modules: &[String],
        inject_modules: &[String],
    ) -> Result<DeclarationCandidateRender, SessionError> {
        self.next_module()?;
        let mut candidate =
            self.render_candidate_in(scope, external, receipt, import_modules, inject_modules);
        if self.durable_graph.is_some() {
            let reserved = self.reserve_declaration_generation_durable()?;
            assert_eq!(candidate.generation, reserved);
            candidate.base_generation = reserved;
            candidate.reserved = true;
            candidate.projection_basis =
                Some(lexical_projection::CapturedDeclarationBasis::capture_private(self, scope)?);
        }
        Ok(candidate)
    }

    pub(crate) fn adopt_staged_batch_with_receipt_and_vals_in(
        &mut self,
        staged: StagedDeclaration,
        visible_values: &[(SessionVarId, String)],
    ) -> Result<Generation, SessionError> {
        self.admit_staged_declaration_in(staged, visible_values, |_, generation| generation)
    }

    fn admit_staged_declaration_in<T>(
        &mut self,
        staged: StagedDeclaration,
        visible_values: &[(SessionVarId, String)],
        activate: impl FnOnce(&mut Self, Generation) -> T,
    ) -> Result<T, SessionError> {
        let mut timing = tidepool_toolchain::timing::InvocationTiming::start_scoped(
            "runtime.declaration_adoption.persistence",
            "validate",
        );
        let result = (|| {
            let slot_matches = if staged.reserved {
                staged.certified_authored.is_some()
                    && staged.base_generation == staged.generation
                    && self.log.is_reserved(staged.generation)
                    && staged.module == SessionModule::lib(staged.generation)
            } else {
                self.durable_graph.is_none()
                    && generation_lease::requested_end(self.log.generation(), 1)?
                        == staged.generation
                    && self.next_module()? == staged.module
            };
            if staged.session_id != self.id || staged.root != self.root {
                return Err(SessionTransitionReason::OwnerChanged.into());
            }
            if (!staged.reserved && staged.base_generation != self.log.generation())
                || staged.base_tip != self.scope_tip(staged.scope)
                || !match (
                    &staged.exact_context,
                    self.current_exact_context_in(staged.scope).as_ref(),
                ) {
                    (Some(staged), Some(current)) => staged.same_authenticated_context(current),
                    (None, None) => true,
                    _ => false,
                }
            {
                return Err(SessionTransitionReason::PublicBaselineChanged.into());
            }
            if !slot_matches {
                return Err(SessionTransitionReason::WrongPhase.into());
            }
            if staged.visible_values != visible_values {
                return Err(SessionTransitionReason::PreparedValueChanged.into());
            }
            if let Some(prepared) = &staged.certified_authored {
                if prepared.generation != staged.generation {
                    return Err(DeclarationFactsFailure::AuthoredGeneration {
                        expected: staged.generation,
                        actual: prepared.generation,
                    }
                    .into());
                }
                if prepared.parent != staged.base_tip {
                    return Err(DeclarationFactsFailure::AuthoredParent {
                        generation: staged.generation,
                        expected: staged.base_tip,
                        actual: prepared.parent,
                    }
                    .into());
                }
            }
            if !self.source_selections_preserved(
                staged.scope,
                staged
                    .certified_authored
                    .as_ref()
                    .map(|prepared| prepared.projection.context()),
            ) {
                return Err(DeclarationFactsFailure::PublishedSourceSelectionMissing {
                    scope: staged.scope,
                }
                .into());
            }
            timing.advance("stage_recovery_graph");
            let staged_graph = if staged.reserved
                && staged.persistence == DeclarationPersistence::Durable
                && self.durable_graph.is_some()
            {
                let prepared = staged
                    .certified_authored
                    .as_ref()
                    .ok_or(SessionTransitionReason::WrongPhase)?;
                Some(self.stage_private_authored_graph(&staged, prepared.projection.context())?)
            } else {
                None
            };
            // Install exactly the bytes GHC already validated — never a
            // re-render — into the shared session root. For the single-checkout
            // caller this rewrites the same bytes already written there at stage
            // time; for a split cell preparation this is the FIRST time the
            // candidate touches the shared root, moving it out of the private
            // directory it was validated against.
            timing.advance("write_source");
            self.write_module(&staged.rendered)?;
            timing.advance("prepare_commit");
            if let Some(staged_graph) = staged_graph {
                let generation = staged.generation;
                let evidence = staged
                    .certified_authored
                    .expect("authored evidence preflight");
                let next_context = Some(recovery::ScopedCompilerContext::new(
                    evidence.projection.context().clone(),
                ));
                let prepared = self.log.prepare_certified_authored_commit(
                    generation,
                    staged.turn,
                    evidence,
                )?;
                let mut tip = self
                    .tips
                    .get(&staged.scope)
                    .cloned()
                    .ok_or(SessionTransitionReason::ScopeRevoked)?;
                tip.tip = generation;
                tip.exact_context = next_context;
                let scope = staged.scope;
                timing.advance("commit_recovery_store");
                return match staged_graph.commit() {
                    recovery_store::StoreDisposition::Committed((graph, receipt)) => {
                        timing.advance("activate_committed");
                        self.install_committed_recovery_graph(graph, receipt.state().clone());
                        self.log.activate_prepared_commit(prepared);
                        *self.tips.get_mut(&scope).expect("prepared authored tip") = tip;
                        let value = activate(self, generation);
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
            if staged.reserved {
                let evidence = staged
                    .certified_authored
                    .expect("authored evidence preflight");
                let next_context = Some(recovery::ScopedCompilerContext::new(
                    evidence.projection.context().clone(),
                ));
                let prepared = self.log.prepare_certified_authored_commit(
                    staged.generation,
                    staged.turn,
                    evidence,
                )?;
                let mut tip = self
                    .tips
                    .get(&staged.scope)
                    .cloned()
                    .ok_or(SessionTransitionReason::ScopeRevoked)?;
                tip.tip = staged.generation;
                tip.exact_context = next_context;
                let store = self.held_recovery_store()?;
                let admission = store
                    .as_ref()
                    .map(|store| store.begin_native_transition())
                    .transpose()
                    .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
                self.log.activate_prepared_commit(prepared);
                *self
                    .tips
                    .get_mut(&staged.scope)
                    .expect("prepared authored tip") = tip;
                let activated = activate(self, staged.generation);
                complete_native_transition(admission)?;
                return Ok(activated);
            }
            let generation = self.push_turn_in(staged.scope, staged.turn)?;
            Ok(activate(self, generation))
        })();
        timing.finish(result.is_ok());
        result
    }

    fn stage_private_authored_graph(
        &self,
        staged: &StagedDeclaration,
        context: &Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>,
    ) -> Result<recovery::StagedCompilerContextPublication, SessionError> {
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
        if state.allocation_ceiling < staged.generation {
            return Err(SessionTransitionReason::WrongPhase.into());
        }
        let prepared = staged
            .certified_authored
            .as_ref()
            .ok_or_else(|| invalid("reserved declaration has no certified authored product"))?;
        let certified = &prepared.evidence;
        if staged.turn.parent != (staged.base_tip.0 > 0).then_some(staged.base_tip)
            || staged.base_tip.0 > 0 && staged.exact_context.is_none()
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
            || certified.product().owner().module != staged.module.module_name()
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
        let previous = if staged.base_tip.0 > 0 {
            state
                .graph
                .node(staged.base_tip)
                .map_err(|error| recovery::graph_error(&state.path, error))?
                .map(|node| node.context_root.clone())
        } else {
            // The inherited initial context can already have committed
            // representation custody without a declaration parent.
            self.current_scoped_compiler_context_in(staged.scope)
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
        let certified_root = context.authored_native_root(staged.generation.0)?;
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
                id: staged.generation,
                parent: staged.turn.parent,
                kind: recovery::RecoveryNodeKind::Authored,
                implementation_refs: Vec::new(),
                artifact_refs: vec![authored_root],
                context_root,
                lexical_roots: vec![tidepool_toolchain::declaration_join::ExactModuleIdentity {
                    unit: prepared.projection.receipt().reserved().unit.clone(),
                    module: prepared.projection.module_name().to_owned(),
                }],
                exports,
                retracts: paired_publication::exact_retractions(
                    self,
                    staged.base_tip,
                    &staged.turn.retracts,
                )?
                .iter()
                .map(authored_identity)
                .collect(),
                workbench_imports: staged.turn.workbench_imports.specs().to_vec(),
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

    pub(crate) fn discard_staged(&self, staged: &StagedDeclaration) {
        if staged.session_id == self.id
            && staged.root == self.root
            && if staged.reserved {
                self.log.is_reserved(staged.generation)
            } else {
                staged.base_generation == self.log.generation()
                    && generation_lease::requested_end(self.log.generation(), 1)
                        == Ok(staged.generation)
            }
        {
            // A no-op when the candidate was validated off-checkout, against
            // a private directory this session root never received — there
            // is nothing here to remove; the caller owns that directory's
            // lifetime (e.g. a `tempfile::TempDir` cleaned up on drop).
            remove_module_artifacts(&self.root, staged.module);
        }
    }

    /// Append `turn` as `scope`'s next turn: chains its `parent` from
    /// [`Self::scope_tip`], pushes it to the shared log, and advances
    /// `scope`'s tip to the new generation. Returns the new generation.
    fn push_turn_in(
        &mut self,
        scope: ScopeId,
        mut turn: DeclTurn,
    ) -> Result<Generation, SessionError> {
        if !self.published_source_selections_in(scope).is_empty() {
            return Err(
                DeclarationFactsFailure::PublishedSourceRequiresCertification { scope }.into(),
            );
        }
        let tip = self.scope_tip(scope);
        turn.parent = (tip.0 > 0).then_some(tip);
        if self.durable_graph.is_some() {
            let generation = self.reserve_declaration_generation_durable()?;
            let store = self
                .held_recovery_store()?
                .expect("attached store preflighted");
            let admission = store
                .begin_native_transition()
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
            self.log.commit_reserved_authored(generation, turn)?;
            self.set_scope_tip_in(scope, generation);
            complete_native_transition(Some(admission))?;
            Ok(generation)
        } else {
            self.next_module()?;
            let generation = self.log.push(turn);
            self.set_scope_tip_in(scope, generation);
            Ok(generation)
        }
    }

    /// Undo [`Self::push_turn_in`]'s tip bump for `scope` — restores it to
    /// `tip_before` (the value read from `self.tips` immediately before the
    /// push), which may be `None` if `scope` had never been used yet. Paired
    /// with a reserved tombstone at the failed generation on every rollback
    /// path so its identity cannot be reused, and touches no other tip.
    fn restore_tip(&mut self, scope: ScopeId, tip_before: Option<ScopeDeclarationState>) {
        match tip_before {
            Some(g) => {
                self.tips.insert(scope, g);
            }
            None => {
                self.tips.remove(&scope);
            }
        }
    }

    /// Retract `name` from the persistent declaration environment: after its binding migrates to the
    /// persistent binding store, the declaration module must stop exporting it, or a later
    /// `let`/`def` would compile against the stale decl (a value bound
    /// `findings <- pure []` then rebound `findings <- pure (findings ++ xs)`
    /// otherwise leaves `findings = []` defined forever). The dual of
    /// `tidepool-repl`'s binding-store eviction — call it when a persistent declaration environment name is
    /// materialized.
    ///
    /// No-op when `name` is not a current decl head. Otherwise appends a
    /// pure-retraction turn and re-renders the current module as a re-export
    /// shell minus `name`. Unattached sessions skip compiler validation because
    /// the shell only subtracts exports. Durable sessions certify the shell as
    /// an authored product before committing its generation.
    /// `retract(name) == retract_in(ScopeId::ROOT, name)`.
    pub fn retract(
        &mut self,
        name: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_in(ScopeId::ROOT, name, settlement)
    }

    /// [`Self::retract`], but against `scope`'s own persistent declaration environment — a name
    /// retracted in a child scope never touches the parent's (or a sibling's)
    /// tip or heads.
    pub fn retract_in(
        &mut self,
        scope: ScopeId,
        name: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_many_in(scope, &[name.to_string()], settlement)
    }

    /// Retract all current declaration heads in `names` with ONE durable
    /// generation.  This is the declaration-side commit used by an atomic
    /// materialization set: either the rendered re-export shell removes every
    /// requested current head, or the log/tip stay exactly as they were.
    pub fn retract_many_in(
        &mut self,
        scope: ScopeId,
        names: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        if let Some(staged) = self.prepare_retraction_in(scope, names, None, settlement)? {
            self.adopt_staged_batch_with_receipt_and_vals_in(staged, &[])?;
        }
        Ok(())
    }

    /// Durable retractions carry authored certificates and must be adopted by
    /// the persistent session when it owns the source-instance environment.
    /// Unattached retractions commit their uncertified shell here.
    pub(crate) fn prepare_retraction_in(
        &mut self,
        scope: ScopeId,
        names: &[String],
        namespace: Option<tidepool_toolchain::declaration_join::ExportNamespace>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<StagedDeclaration>, SessionError> {
        let tip = self.scope_tip(scope);
        let heads = self.log.current_items_at(tip);
        let mut retracts: Vec<DeclarationRetraction> = names
            .iter()
            .filter(|name| {
                heads.iter().any(|(head, _)| {
                    head.head_name() == name.as_str()
                        && namespace.is_none_or(|namespace| namespace == head.head_namespace())
                })
            })
            .map(|name| match namespace {
                Some(namespace) => DeclarationRetraction::Head {
                    namespace,
                    occurrence: name.clone(),
                },
                None => DeclarationRetraction::Name(name.clone()),
            })
            .collect();
        retracts.sort();
        retracts.dedup();
        if retracts.is_empty() {
            return Ok(None);
        }
        if self.durable_graph.is_some() {
            paired_publication::exact_retractions(self, tip, &retracts)?;
            let receipt = DeclarationReceipt {
                source: DeclarationSource::default(),
                binders: Vec::new(),
                items: Vec::new(),
            };
            let mut candidate = self.render_admitted_candidate_in(
                scope,
                &SourceImports::new(),
                &receipt,
                &[],
                &[],
            )?;
            candidate.turn.retracts = retracts;
            let mut log = self.log.clone();
            log.commit_reserved_authored(candidate.generation, candidate.turn.clone())?;
            candidate.rendered = render::render_module(&log, candidate.generation, &self.env);
            let scratch = tempfile::tempdir()?;
            let staged = validate_declaration_candidate(candidate, scratch.path(), settlement)?;
            return Ok(Some(staged));
        }
        let tip_before = self.tips.get(&scope).cloned();
        let gen = self.push_turn_in(
            scope,
            DeclTurn {
                normalized: Default::default(),
                external_imports: SourceImports::new(),
                sources: Vec::new(),
                workbench_imports: SourceImports::new(),
                items: Vec::new(),
                value_types: BTreeMap::new(),
                retracts: retracts.clone(),
                parent: None, // set inside push_turn_in from scope's tip
            },
        )?;
        let rendered = render::render_module(&self.log, gen, &self.env);
        if let Err(e) = self.write_module(&rendered) {
            assert!(self.log.pop_latest_committed(gen)); // keep the log consistent with disk
            self.restore_tip(scope, tip_before);
            return Err(e);
        }
        Ok(None)
    }

    /// Validate one declaration generation and capture its visible value types
    /// from the same checked environment. Importing the candidate forces GHC to
    /// check the complete module; no executable target is produced.
    fn validate_candidate(
        &self,
        rendered: &RenderedModule,
        items: &[ExportItem],
        inject_modules: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<BTreeMap<String, String>, SessionError> {
        let stdlib_include = stdlib_include_for_validation(&self.extra_include)?;
        let mut includes = vec![self.root.clone()];
        includes.extend(self.extra_include.iter().cloned());
        if let Some(stdlib) = stdlib_include {
            includes.push(stdlib);
        }
        validate_rendered_module(
            rendered,
            items,
            inject_modules,
            &includes,
            &self.root,
            &self.env.pragmas,
            None,
            settlement,
        )
    }

    /// Atomically write a rendered module to its place in the include tree.
    /// Best-effort (no fsync): this is a regenerable compile artifact, not
    /// durable state — a write lost to a crash just recompiles on next use.
    fn write_module(&self, rendered: &RenderedModule) -> Result<(), SessionError> {
        write_module_at(&self.root, rendered)
    }
}

/// [`SessionLib::write_module`], generalized to an explicit root so a split
/// cell preparation can write a candidate into a private directory instead of
/// the shared session root.
fn write_module_at(root: &Path, rendered: &RenderedModule) -> Result<(), SessionError> {
    let rel = rendered.module.relative_hs_path();
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    tidepool_atomic_write::write_best_effort(&path, rendered.source.as_bytes())
        .map_err(|e| SessionError::Io(e.source))?;
    Ok(())
}

/// [`SessionLib`]'s unpublished-artifact cleanup, generalized to an explicit
/// root. Shared compiler caches own their own content-based invalidation;
/// this only removes the source and any session-local compiler products
/// written beside it.
fn remove_module_artifacts(root: &Path, module: SessionModule) {
    let source = root.join(module.relative_hs_path());
    for extension in ["hs", "hi", "dyn_hi", "o", "dyn_o", "hie"] {
        let path = source.with_extension(extension);
        if let Err(error) = std::fs::remove_file(&path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(path = %path.display(), %error, "could not remove unpublished declaration artifact");
            }
        }
    }
}

/// GHC-validate one already-rendered candidate module: importing it forces
/// GHC to check the complete module (no executable target is produced), and
/// this also captures each declared value's compiler-rendered type. `includes`
/// is the exact, ordered search path — callers assemble it (a private
/// candidate directory ahead of the session root and any extra include dirs,
/// or just the session root itself for the single-checkout caller) because
/// this function has no [`SessionLib`] of its own to derive one from.
/// `session_root` is separate from `includes`: it is where already-committed
/// `Tidepool.Session.Val.G<g>` interfaces live for `--inject-val` lookup, and
/// stays the session's real root even when `includes`' primary entry is a
/// private candidate directory — a candidate never has value interfaces of
/// its own.
fn validate_rendered_module(
    rendered: &RenderedModule,
    items: &[ExportItem],
    inject_modules: &[String],
    includes: &[PathBuf],
    session_root: &Path,
    pragmas: &str,
    exact_context: Option<
        &std::sync::Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>,
    >,
    settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<BTreeMap<String, String>, SessionError> {
    let mut values = Vec::new();
    for item in items {
        let term_names: &[String] = match item {
            ExportItem::Value { name } => std::slice::from_ref(name),
            ExportItem::Pattern { .. } => &[],
            ExportItem::Type { cons, .. } => cons,
            ExportItem::Class { methods, .. } => methods,
        };
        for name in term_names {
            if !values.contains(name) {
                values.push(name.clone());
            }
        }
    }
    let expressions = if values.is_empty() {
        vec!["()".to_owned()]
    } else {
        values
            .iter()
            .map(|name| {
                let occurrence = name
                    .strip_prefix('(')
                    .and_then(|name| name.strip_suffix(')'))
                    .unwrap_or(name);
                match occurrence.chars().next() {
                    Some(c) if c.is_alphanumeric() || c == '_' => {
                        format!("TidepoolCandidate.{occurrence}")
                    }
                    _ => format!("(TidepoolCandidate.{occurrence})"),
                }
            })
            .collect()
    };
    let queries = expressions
        .iter()
        .cloned()
        .map(InspectionQuery::TypeOf)
        .collect::<Vec<_>>();
    let imports = format!(
        "{}\nqualified {} as TidepoolCandidate\n",
        rendered.module.module_name(),
        rendered.module.module_name()
    );
    let preamble = format!("{pragmas}\nmodule TidepoolDeclarationTypes where\n");
    let include_refs = includes.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let results = match inspection::run_inspections_strict(
        InspectionRequest {
            exact_context: exact_context.map(|declarations| {
                std::sync::Arc::new(
                    tidepool_toolchain::declaration_join::ExactCompileContext::new(
                        std::sync::Arc::clone(declarations),
                    ),
                )
            }),
            preamble: &preamble,
            imports: &imports,
            include: &include_refs,
            session_root,
            inject_modules,
            queries: &queries,
            effects: None,
        },
        settlement,
    ) {
        Ok(results) => results,
        Err(crate::CompileError::Diagnostics(diagnostics)) => {
            let line_offset = if rendered.body_line > 0 && !rendered.hoisted_lines {
                rendered.body_line
            } else {
                0
            };
            return Err(SessionError::ValidationFailed(
                DeclarationValidationFailure {
                    diagnostics,
                    anchor: rendered.module.relative_hs_path(),
                    line_offset,
                    source: rendered.source.clone(),
                },
            ));
        }
        Err(error) => return Err(SessionError::Compile(error)),
    };

    let mut types = BTreeMap::new();
    for (index, result) in results.into_iter().enumerate() {
        match result {
            InspectionResult::Type { display, .. } if index < values.len() => {
                types.insert(values[index].clone(), display);
            }
            InspectionResult::Type { .. } => {}
            InspectionResult::Rejected { diagnostic } => {
                return Err(SessionError::Compile(crate::CompileError::ExtractFailed(
                    format!("strict declaration type capture was rejected: {diagnostic}"),
                )));
            }
            other => {
                return Err(SessionError::Compile(crate::CompileError::ExtractFailed(
                    format!("declaration type capture returned {}", other.render()),
                )));
            }
        }
    }
    Ok(types)
}

/// Write `candidate`'s rendered module into `primary_root` and GHC-validate
/// it there — with `candidate`'s own session root and extra include dirs
/// available afterward on the search path (in that order) so prior
/// generations and configured vocabulary still resolve. Runs no checkout and
/// needs none: everything it reads is already owned by `candidate`.
///
/// `primary_root` may be a private, per-attempt directory (a split cell
/// preparation validating off-checkout) or the session's own root (the
/// single-checkout caller, where this is the whole of staging). Either way,
/// nothing is written to the *session's* root unless `primary_root` already
/// **is** that root — a private candidate never touches the shared include
/// tree; installing it for real is
/// [`SessionLib::adopt_staged_batch_with_receipt_and_vals_in`]'s job, from the
/// exact bytes recorded on the returned [`StagedDeclaration`].
pub fn validate_declaration_candidate(
    candidate: DeclarationCandidateRender,
    primary_root: &Path,
    settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<StagedDeclaration, SessionError> {
    write_module_at(primary_root, &candidate.rendered)?;

    let mut includes = vec![primary_root.to_path_buf()];
    if primary_root != candidate.root {
        includes.push(candidate.root.clone());
    }
    includes.extend(candidate.extra_include.iter().cloned());
    if let Some(stdlib) = stdlib_include_for_validation(&candidate.extra_include)? {
        includes.push(stdlib);
    }

    let value_types = match validate_rendered_module(
        &candidate.rendered,
        &candidate.turn.items,
        &candidate.inject_modules,
        &includes,
        &candidate.root,
        &candidate.pragmas,
        candidate.exact_context.as_ref(),
        settlement,
    ) {
        Ok(types) => types,
        Err(error) => {
            remove_module_artifacts(primary_root, candidate.rendered.module);
            return Err(error);
        }
    };

    let certified_authored = if candidate.reserved {
        let source_path = primary_root.join(candidate.rendered.module.relative_hs_path());
        let certified = match &candidate.exact_context {
            Some(context) => {
                tidepool_toolchain::declaration_join::certify_authored_declaration_in_context(
                    candidate.rendered.module,
                    &source_path,
                    &candidate.rendered.source,
                    &includes,
                    &candidate.root,
                    context.clone(),
                    settlement,
                )
            }
            None => tidepool_toolchain::declaration_join::certify_authored_declaration(
                candidate.rendered.module,
                &source_path,
                &candidate.rendered.source,
                &includes,
                &candidate.root,
                settlement,
            ),
        };
        match certified {
            Ok(certified) => Some(lexical_projection::prepare_authored_projection(
                &candidate
                    .projection_basis
                    .as_ref()
                    .ok_or(SessionError::StaleStagedDeclaration)?
                    .resolve(&includes, settlement)?,
                candidate.generation,
                Arc::new(certified),
                &candidate.turn.retracts,
                &includes,
                &candidate.root,
                settlement,
            )?),
            Err(error) => {
                remove_module_artifacts(primary_root, candidate.rendered.module);
                return Err(SessionError::Compile(error));
            }
        }
    } else {
        None
    };

    let mut turn = candidate.turn;
    turn.value_types = value_types;
    Ok(StagedDeclaration {
        generation: candidate.generation,
        reserved: candidate.reserved,
        persistence: DeclarationPersistence::Durable,
        module: candidate.rendered.module,
        receipt: candidate.receipt,
        exact_context: candidate.exact_context,
        session_id: candidate.session_id,
        root: candidate.root,
        scope: candidate.scope,
        base_generation: candidate.base_generation,
        base_tip: candidate.base_tip,
        turn,
        visible_values: Vec::new(),
        rendered: candidate.rendered,
        certified_authored,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_warnings_keep_the_exact_logical_coordinate() {
        let diagnostic = |file: &str, message: &str| crate::diag::ExtractDiag {
            span: Some(crate::diag::DiagSpan {
                file: file.to_owned(),
                start_line: 1,
                start_col: 1,
                end_line: 1,
                end_col: 6,
            }),
            severity: crate::diag::DiagnosticSeverity::Warning,
            message: message.to_owned(),
        };
        let failure = DeclarationValidationFailure {
            diagnostics: vec![
                diagnostic("main/Tidepool/Session/Lib/G42.hs", "target warning"),
                diagnostic("main/Tidepool/Session/Lib/G41.hs", "other generation"),
                diagnostic("foreign/Tidepool/Session/Lib/G42.hs", "other unit"),
            ],
            anchor: "Tidepool/Session/Lib/G42.hs".to_owned(),
            line_offset: 0,
            source: "value = 1\n".to_owned(),
        };
        let rejection = failure.rejection_with_offset("<decl>", 0);
        assert_eq!(rejection.diagnostics.len(), 1);
        assert_eq!(rejection.diagnostics[0].message, "target warning");
        assert!(rejection.output.contains("<decl>"));
    }

    #[test]
    fn empty_session_has_no_module() {
        let dir = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(1), dir.path(), ModuleEnv::standalone_default()).unwrap();
        assert_eq!(lib.generation(), Generation(0));
        assert!(lib.current_module().is_none());
        assert!(lib.import_line().is_none());
    }

    /// An unseeded scope resolves to the EMPTY environment, never to the
    /// log's global tip. The global-tip fallback is the leak forbidden in
    /// both directions: a sibling pushing a turn between a scope's mint and
    /// its first use would leak into that scope, and a child defining before
    /// its parent's next turn would leak upward
    /// into the parent. (The GHC-validated end-to-end form of this lives in
    /// `tests/session_decl_scope_tree.rs`; this pins the pure tip algebra.)
    #[test]
    fn an_unseeded_scope_is_empty_not_the_global_tip() {
        let dir = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(1), dir.path(), ModuleEnv::standalone_default()).unwrap();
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
        let mut lib =
            SessionLib::open(SessionId(1), dir.path(), ModuleEnv::standalone_default()).unwrap();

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
        let dir = tempfile::tempdir().unwrap();
        let mut lib =
            SessionLib::open(SessionId(1), dir.path(), ModuleEnv::standalone_default()).unwrap();
        let root = lib
            .push_turn_in(
                ScopeId::ROOT,
                DeclTurn {
                    normalized: Default::default(),
                    external_imports: SourceImports::new(),
                    sources: vec!["import qualified Data.Set as Set".into()],
                    workbench_imports: SourceImports::from_specs(["qualified Data.Set as Set"]),
                    items: Vec::new(),
                    value_types: BTreeMap::new(),
                    retracts: Vec::new(),
                    parent: None,
                },
            )
            .unwrap();
        let child = ScopeId(1);
        lib.seed_scope(child, root);
        lib.push_turn_in(
            child,
            DeclTurn {
                normalized: Default::default(),
                external_imports: SourceImports::new(),
                sources: vec!["import Data.Proxy (Proxy (..))".into()],
                workbench_imports: SourceImports::from_specs(["Data.Proxy (Proxy (..))"]),
                items: Vec::new(),
                value_types: BTreeMap::new(),
                retracts: Vec::new(),
                parent: None,
            },
        )
        .unwrap();
        lib.push_turn_in(
            ScopeId::ROOT,
            DeclTurn {
                normalized: Default::default(),
                external_imports: SourceImports::new(),
                sources: vec!["import qualified Data.Map.Strict as Map".into()],
                workbench_imports: SourceImports::from_specs(["qualified Data.Map.Strict as Map"]),
                items: Vec::new(),
                value_types: BTreeMap::new(),
                retracts: Vec::new(),
                parent: None,
            },
        )
        .unwrap();

        assert_eq!(
            lib.workbench_imports_in(child).source_lines(),
            [
                "import qualified Data.Set as Set",
                "import Data.Proxy (Proxy (..))"
            ]
        );
        assert_eq!(
            lib.workbench_imports_in(ScopeId::ROOT).source_lines(),
            [
                "import qualified Data.Set as Set",
                "import qualified Data.Map.Strict as Map"
            ]
        );
    }

    fn validated_staged_declaration(lib: &SessionLib, source: &str) -> StagedDeclaration {
        let receipt = tidepool_testing::with_settlement(|settlement| {
            lib.declaration_receipt(&[source], settlement)
        })
        .expect("extract declaration receipt")
        .expect("non-empty declaration receipt");
        let candidate =
            lib.render_candidate_in(ScopeId::ROOT, &SourceImports::new(), &receipt, &[], &[]);
        tidepool_testing::with_settlement(|settlement| {
            validate_declaration_candidate(candidate, lib.include_dir(), settlement)
        })
        .expect("stage and validate declaration")
    }

    #[test]
    fn declaration_validation_uses_the_actor_source_layer() {
        let root = tempfile::tempdir().unwrap();
        let helper = tempfile::tempdir().unwrap();
        std::fs::write(
            helper.path().join("SessionHelpers.hs"),
            "module SessionHelpers where\nhelper :: Int\nhelper = 42\n",
        )
        .unwrap();
        let lib = staged_test_lib(&root);
        let receipt = tidepool_testing::with_settlement(|settlement| {
            lib.declaration_receipt(
                &["import SessionHelpers\nanswer :: Int\nanswer = helper"],
                settlement,
            )
        })
        .unwrap()
        .unwrap();
        let candidate =
            lib.render_candidate_in(ScopeId::ROOT, &SourceImports::new(), &receipt, &[], &[]);
        assert!(
            tidepool_testing::with_settlement(|settlement| validate_declaration_candidate(
                candidate.clone(),
                lib.include_dir(),
                settlement
            ))
            .is_err()
        );
        let staged = tidepool_testing::with_settlement(|settlement| {
            validate_declaration_candidate(
                candidate.with_source_layer(&[helper.path().to_path_buf()]),
                lib.include_dir(),
                settlement,
            )
        })
        .expect("actor helper import must resolve while staging the declaration");
        assert!(staged
            .items()
            .iter()
            .any(|item| item.head_name() == "answer"));
    }

    fn validated_staged_answer(lib: &SessionLib) -> StagedDeclaration {
        validated_staged_declaration(lib, "data Flag = On\nanswer :: Int\nanswer = 42")
    }

    fn staged_test_lib(root: &tempfile::TempDir) -> SessionLib {
        tidepool_testing::eval_harness::require_extract();
        SessionLib::open(SessionId(991), root.path(), ModuleEnv::standalone_default())
            .expect("open declaration library")
            .with_validation_include(vec![tidepool_testing::eval_harness::prelude_path()])
    }

    #[test]
    fn attached_domain_private_authored_commit_can_reserve_join_and_restart_without_reuse() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut lib = staged_test_lib(&root);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let private = ScopeId(2);
        lib.seed_scope(private, Generation(0));
        let receipt = tidepool_testing::with_settlement(|settlement| {
            lib.declaration_receipt(&["data PrivateFlag = PrivateFlag"], settlement)
        })
        .unwrap()
        .unwrap();
        let candidate = lib
            .render_admitted_candidate_in(private, &SourceImports::new(), &receipt, &[], &[])
            .unwrap();
        assert_eq!(candidate.generation, Generation(1));
        assert!(lib.log.is_reserved(Generation(1)));
        assert_eq!(lib.scope_tip(private), Generation(0));
        let reserved = recovery.state();
        assert!(reserved.allocation_ceiling >= Generation(1));
        let staged = tidepool_testing::with_settlement(|settlement| {
            validate_declaration_candidate(candidate, lib.include_dir(), settlement)
        })
        .unwrap();
        let exact_evidence = staged.certified_authored.clone().unwrap();
        let original_root = exact_evidence
            .projection
            .context()
            .authored_native_root(1)
            .unwrap();
        let committed_copy = staged.clone();
        assert_eq!(
            lib.reserve_join_generation_durable().unwrap(),
            Generation(2)
        );
        assert_eq!(lib.scope_tip(private), Generation(0));
        assert_eq!(
            lib.adopt_staged_batch_with_receipt_and_vals_in(staged, &[])
                .unwrap(),
            Generation(1)
        );
        assert_eq!(lib.scope_tip(private), Generation(1));
        assert!(lib
            .log
            .certified_authored_at(Generation(1))
            .expect("the actual staged certificate was published")
            .same_selected_acquisitions(exact_evidence.evidence.as_ref()));
        assert_eq!(lib.scope_tip(ScopeId::ROOT), Generation(0));
        assert!(matches!(
            lib.adopt_staged_batch_with_receipt_and_vals_in(committed_copy.clone(), &[]),
            Err(SessionError::TransitionRefused(
                SessionTransitionReason::PublicBaselineChanged
            ))
        ));
        lib.discard_staged(&committed_copy);
        assert!(root
            .path()
            .join(committed_copy.module().relative_hs_path())
            .exists());
        let retained = recovery_test_fixture::graph(&lib);
        let node = retained.node(Generation(1)).unwrap().unwrap();
        assert_eq!(node.kind, recovery::RecoveryNodeKind::Authored);
        assert_eq!(node.id, Generation(1));
        assert!(retained.public_surfaces().next().is_none());
        assert_eq!(
            lib.log
                .projection_at(Generation(1))
                .unwrap()
                .context()
                .authored_native_root(1)
                .unwrap(),
            original_root
        );
        assert_eq!(
            lib.reserve_join_generation_durable().unwrap(),
            Generation(3)
        );
        let ceiling = recovery.state().allocation_ceiling;
        drop(lib);

        let mut restarted = staged_test_lib(&root);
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

    #[test]
    fn attached_domain_direct_define_uses_certified_private_graph_admission() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut lib = staged_test_lib(&root);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        assert_eq!(
            tidepool_testing::with_settlement(
                |settlement| lib.define_batch(&["data DirectFlag = DirectFlag"], settlement)
            )
            .unwrap(),
            Generation(1)
        );
        let retained = recovery_test_fixture::graph(&lib);
        let node = retained.node(Generation(1)).unwrap().unwrap();
        assert_eq!(node.kind, recovery::RecoveryNodeKind::Authored);
        assert_eq!(node.id, Generation(1));
        assert!(retained.public_surfaces().next().is_none());
        assert_eq!(lib.scope_tip(ScopeId::ROOT), Generation(1));
        assert_eq!(lib.generation(), Generation(1));
        let projection = lib
            .current_declaration_projection_in(ScopeId::ROOT)
            .unwrap();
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
            &lib.current_recovered_declaration_in(ScopeId::ROOT).unwrap(),
            &recovered
        ));
        assert_eq!(
            lib.current_module_in(ScopeId::ROOT),
            Some(SessionModule::lib(Generation(1)))
        );
        assert_eq!(
            lib.import_line().unwrap(),
            format!("import {}", projection.module_name())
        );
    }

    #[test]
    fn attached_domain_certified_retraction_rolls_back_then_preserves_original_roots() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut lib = staged_test_lib(&root);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let original = tidepool_testing::with_settlement(|settlement| {
            lib.define_batch(&["data DirectFlag = DirectFlag"], settlement)
        })
        .unwrap();
        let original_node = recovery_test_fixture::graph(&lib)
            .node(original)
            .unwrap()
            .unwrap();
        let original_root = lib
            .log
            .projection_at(original)
            .unwrap()
            .context()
            .authored_native_root(original.0)
            .unwrap();
        let before = recovery.state();
        let declarations = lib.current_declarations();
        recovery
            .store
            .inject_fault(recovery_store::StoreFault::BeforeCommit);
        let refused =
            tidepool_testing::with_settlement(|settlement| lib.retract("DirectFlag", settlement));
        assert!(
            matches!(
                &refused,
                Err(SessionError::RecoveryStoreRefused(
                    recovery_store::StoreRefusal::Storage(_)
                ))
            ),
            "retraction must reach the injected storage refusal: {refused:?}"
        );
        assert!(recovery.store.ensure_ready().is_ok());
        assert_eq!(recovery.state(), before);
        assert_eq!(lib.scope_tip(ScopeId::ROOT), original);
        assert_eq!(lib.current_declarations(), declarations);
        let refused_identity = lib.generation();
        tidepool_testing::with_settlement(|settlement| lib.retract("DirectFlag", settlement))
            .unwrap();
        let tip = lib.scope_tip(ScopeId::ROOT);
        assert!(tip > refused_identity);
        assert!(lib.current_declarations().is_empty());
        let after = recovery.state();
        assert!(after.content_revision.0 > before.content_revision.0);
        assert_ne!(after.snapshot_root, before.snapshot_root);
        let graph = recovery_test_fixture::graph(&lib);
        assert_eq!(graph.node(original).unwrap().unwrap(), original_node);
        let retraction = graph.node(tip).unwrap().unwrap();
        assert_eq!(retraction.kind, recovery::RecoveryNodeKind::Authored);
        assert_eq!(retraction.parent, Some(original));
        assert!(!retraction.retracts.is_empty());
        assert!(retraction
            .retracts
            .iter()
            .all(|head| head.occurrence == "DirectFlag"));
        assert_eq!(
            lib.log
                .projection_at(original)
                .unwrap()
                .context()
                .authored_native_root(original.0)
                .unwrap(),
            original_root
        );
        let published = recovery.state();
        let hidden = tidepool_testing::with_settlement(|settlement| {
            lib.define("mustStayHidden = DirectFlag", settlement)
        });
        assert!(
            matches!(hidden, Err(SessionError::ValidationFailed(_))),
            "a retracted constructor must fail the actual typecheck: {hidden:?}"
        );
        assert_eq!(recovery.state(), published);
        assert_eq!(lib.scope_tip(ScopeId::ROOT), tip);
    }

    #[test]
    fn adopting_a_validated_candidate_commits_it_once_and_keeps_its_artifact() {
        let root = tempfile::tempdir().unwrap();
        let mut lib = staged_test_lib(&root);
        let staged = validated_staged_answer(&lib);
        assert_eq!(
            staged.turn.value_types.get("answer").map(String::as_str),
            Some("Int")
        );
        assert_eq!(
            staged.turn.value_types.get("On").map(String::as_str),
            Some("Flag")
        );
        let module_path = root.path().join(staged.module().relative_hs_path());
        assert!(
            module_path.exists(),
            "validation wrote the candidate module"
        );

        assert_eq!(
            lib.adopt_staged_batch_with_receipt_and_vals_in(staged.clone(), &[])
                .expect("adopt the validated candidate"),
            Generation(1)
        );
        assert_eq!(lib.generation(), Generation(1));
        assert_eq!(lib.declaration_value_type(1, "answer"), Some("Int"));

        lib.discard_staged(&staged);
        assert!(
            module_path.exists(),
            "a copied post-adoption token cannot delete a committed module"
        );
    }

    #[test]
    fn failed_staging_keeps_structured_diagnostics_and_publishes_no_types() {
        let root = tempfile::tempdir().unwrap();
        let lib = staged_test_lib(&root);
        let receipt = tidepool_testing::with_settlement(|settlement| {
            lib.declaration_receipt(&["bad :: Int\nbad = True"], settlement)
        })
        .expect("extract declaration receipt")
        .expect("non-empty declaration receipt");
        let candidate =
            lib.render_candidate_in(ScopeId::ROOT, &SourceImports::new(), &receipt, &[], &[]);
        let error = tidepool_testing::with_settlement(|settlement| {
            validate_declaration_candidate(candidate, lib.include_dir(), settlement)
        })
        .expect_err("ill-typed declaration must fail staging");
        let SessionError::ValidationFailed(failure) = error else {
            panic!("expected structured validation failure, got {error:?}");
        };
        assert!(!failure.diagnostics.is_empty());
        assert_eq!(lib.generation(), Generation(0));
        assert_eq!(lib.declaration_value_type(1, "bad"), None);
    }

    #[test]
    fn later_data_declaration_shadows_a_type_referenced_by_a_live_value() {
        let root = tempfile::tempdir().unwrap();
        let mut lib = staged_test_lib(&root);
        let first =
            validated_staged_declaration(&lib, "data Version = OldVersion Int deriving Show");
        lib.adopt_staged_batch_with_receipt_and_vals_in(first, &[])
            .expect("commit the original Version declaration");

        let bind_template = TurnTemplate {
            kind: TemplateSelector::Bind,
            source: assemble_bind_module(
                concat!(
                    "{-# LANGUAGE DataKinds, TypeOperators #-}\n",
                    "module SessionBind where\n",
                    "import Tidepool.Prelude\n",
                    "import Tidepool.Effects\n",
                    "import Control.Monad.Freer (Eff)\n",
                    "import Tidepool.Session.Lib.G1\n",
                ),
                "",
                "__result",
                "'[]",
                "{{TURN_STMT}}",
                "{{BINDERS}}",
            ),
        };
        let prelude = tidepool_testing::eval_harness::prelude_path();
        let effects = tidepool_testing::eval_harness::effects_include();
        let includes = [
            root.path(),
            prelude.as_path(),
            effects[0].as_path(),
            effects[1].as_path(),
        ];
        let bound = tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: "old <- pure (OldVersion 1)",
                    templates: std::slice::from_ref(&bind_template),
                    include: &includes,
                    session_root: root.path(),
                    inject_modules: &[],
                    gen: 1,
                    verdict: Some(TurnClassification {
                        kind: TurnKind::Bind,
                        binders: vec!["old".to_owned()],
                        items: Vec::new(),
                    }),
                    retained_imports: &[],
                },
                settlement,
            )
        })
        .expect("compile the value against the original type");
        let TurnResult::Bind { bound, .. } = bound else {
            panic!("the original value must compile as a bind")
        };
        let injected = vec![bound[0].module.clone()];
        let receipt = tidepool_testing::with_settlement(|settlement| {
            lib.declaration_receipt(
                &["data Version = NewVersion Bool deriving Show"],
                settlement,
            )
        })
        .expect("extract replacement declaration")
        .expect("non-empty replacement declaration");
        let candidate = lib.render_candidate_in(
            ScopeId::ROOT,
            &SourceImports::new(),
            &receipt,
            &injected,
            &injected,
        );
        tidepool_testing::with_settlement(|settlement| {
            validate_declaration_candidate(candidate, lib.include_dir(), settlement)
        })
        .expect("a replacement type may shadow the type of a live value");
    }

    #[test]
    fn stale_candidate_cannot_remove_a_sibling_committed_artifact() {
        let root = tempfile::tempdir().unwrap();
        let mut lib = staged_test_lib(&root);
        let stale = validated_staged_declaration(&lib, "stale :: Int\nstale = 1");
        // A second checkout prepares and commits the same next generation
        // before the first candidate can adopt. Its module supersedes the
        // provisional artifact at that generation.
        let sibling = validated_staged_declaration(&lib, "winner :: Int\nwinner = 7");
        let module_path = root.path().join(sibling.module().relative_hs_path());
        assert_eq!(
            lib.adopt_staged_batch_with_receipt_and_vals_in(sibling, &[])
                .expect("adopt sibling candidate"),
            Generation(1)
        );
        assert!(
            std::fs::read_to_string(&module_path)
                .expect("read sibling module")
                .contains("winner = 7"),
            "the sibling committed source owns G1"
        );
        assert!(matches!(
            lib.adopt_staged_batch_with_receipt_and_vals_in(stale.clone(), &[]),
            Err(SessionError::TransitionRefused(
                SessionTransitionReason::PublicBaselineChanged
            ))
        ));
        lib.discard_staged(&stale);
        assert!(
            std::fs::read_to_string(&module_path)
                .expect("read sibling module after stale discard")
                .contains("winner = 7"),
            "a stale candidate cannot delete its sibling's committed module"
        );
    }
}
