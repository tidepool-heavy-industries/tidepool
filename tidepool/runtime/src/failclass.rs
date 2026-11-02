//! The session/JIT half of the eval failure-classification surface.
//!
//! [`FailureClass`], [`Phase`], [`FailureEnvelope`], and [`classify_compile`]
//! (the actual `CompileError` decision tree) live in
//! `tidepool_toolchain::failclass` and are re-exported here unchanged.
//! [`classify`] and [`classify_session`] stay in this crate because they
//! dispatch over [`RuntimeError`] and [`SessionError`] — types that wrap
//! JIT/session state and must not be visible to `tidepool-toolchain`, which
//! this crate depends on, not the reverse.

use crate::session::prepared::{PreparedFailureStage, PreparedRuntimeError};
use crate::session::SessionError;
use crate::{CompileError, RuntimeError};

pub use tidepool_toolchain::failclass::{classify_compile, FailureClass, FailureEnvelope, Phase};

/// Dispatch [`classify_compile`] over the unified [`RuntimeError`]: a JIT error
/// is a run-phase runtime failure, while a prepared error keeps the stage
/// recorded by its owning operation. Compile errors defer to the one
/// classifier above.
#[must_use]
pub fn classify(err: &RuntimeError) -> FailureEnvelope {
    err.failure_facts()
        .diagnostic
        .expect("runtime errors always own a diagnostic")
}

/// Retain the owning prepared operation's install/run stage at actor boundaries.
#[must_use]
pub fn classify_prepared(error: &PreparedRuntimeError) -> FailureEnvelope {
    let phase = match error.stage() {
        PreparedFailureStage::Install => Phase::Install,
        PreparedFailureStage::Run => Phase::Run,
    };
    let class = match error {
        PreparedRuntimeError::Run(tidepool_codegen::prepared_program::ExecutionError::Runtime(
            failure,
        ))
        | PreparedRuntimeError::Install(
            tidepool_codegen::prepared_program::ExecutionError::Runtime(failure),
        ) if matches!(
            failure.cause,
            tidepool_codegen::host_fns::RuntimeError::CpuAccounting(
                tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockUnavailable(_)
                    | tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockRegressed
            )
        ) =>
        {
            FailureClass::Infra
        }
        _ => FailureClass::Runtime,
    };
    FailureEnvelope::new(class, phase, error.to_string())
}

/// The repl's declaration-accumulation path fails with a [`SessionError`]; its
/// compiler arm retains the original [`CompileError`] and defers directly to
/// the ONE classifier so declaration and evaluation paths agree.
#[must_use]
pub fn classify_session(err: &SessionError) -> FailureEnvelope {
    match err {
        SessionError::Io(e) => classify_compile(&CompileError::Io(std::io::Error::new(
            e.kind(),
            e.to_string(),
        ))),
        SessionError::Compile(e) => classify_compile(e),
        SessionError::ValidationFailed(s) => {
            FailureEnvelope::new(FailureClass::UserHaskell, Phase::Compile, s.to_string())
        }
        // A located-but-skewed toolchain is the same failure as a wire-format
        // mismatch — the two sides were built apart — so it classifies as
        // VersionSkew and inherits the "redeploy/reconnect" advice. Every other
        // toolchain misconfiguration (no extract, no stdlib, unwritable stamp)
        // is an environment problem: Infra.
        SessionError::Toolchain(t) => {
            let class = match t {
                crate::toolchain::ToolchainError::Skew(_) => FailureClass::VersionSkew,
                _ => FailureClass::Infra,
            };
            FailureEnvelope::new(class, Phase::Compile, t.to_string())
        }
        // A stale/forged scope, absent declaration library, or stale staged
        // candidate at this admission point is a caller/session-state error,
        // not a user declaration or an environment failure.
        SessionError::NotebookGeneration(crate::session::NotebookGenerationError::Exhausted)
        | SessionError::SourceAdmission(_)
        | SessionError::GenerationExhausted(_)
        | SessionError::DeadScope(_)
        | SessionError::HostBindingNameCollision { .. }
        | SessionError::MissingDeclarationLibrary
        | SessionError::MissingRetainedValueInterface(_)
        | SessionError::UnsupportedCompilerWorldBinding { .. }
        | SessionError::MissingPublishedCompilerWorld(_)
        | SessionError::UncertifiedCompilerWorldDeclaration(_)
        | SessionError::WorldCellRequiresServicePreparation
        | SessionError::WorldCellCheckedProgramCapabilityMissing
        | SessionError::WorldCellSuccessorCapabilityMissing { .. }
        | SessionError::WorldCellPublicationBaseStale
        | SessionError::WorldCellPublicationIncomplete
        | SessionError::WrongPublicManifestTicket
        | SessionError::InvalidDurablePublicAdmission { .. }
        | SessionError::InvalidRecoveryInitialization { .. }
        | SessionError::InitialNotebookFacadesChanged
        | SessionError::ForeignSessionResidency
        | SessionError::InvalidHostCarrierAdmission { .. }
        | SessionError::UnsupportedPrivateValueReplacement
        | SessionError::InvalidPublicBindingPromotion(_)
        | SessionError::CompilerInputWitnessExhausted { .. }
        | SessionError::InvalidBindingIdentity(_)
        | SessionError::StaleStagedDeclaration
        | SessionError::TransitionRefused(_)
        | SessionError::DeclarationFacts(_) => {
            FailureEnvelope::new(FailureClass::Runtime, Phase::Run, err.to_string())
        }
        // The declaration source is valid; its durable recovery artifact is
        // missing, corrupt, or incompatible with this runtime.
        SessionError::NotebookGeneration(
            crate::session::NotebookGenerationError::DigestMismatch,
        )
        | SessionError::RecoveryManifest { .. }
        | SessionError::RecoveryFormatRefused { .. }
        | SessionError::RecoveryStore(_)
        | SessionError::RecoveryStoreRefused(_)
        | SessionError::RecoverySnapshot(_)
        | SessionError::RecoveryArtifacts(_) => {
            FailureEnvelope::new(FailureClass::Infra, Phase::Run, err.to_string())
        }
        // Admission resource refusal is distinct from immutable artifact loss.
        SessionError::RecoveryInventoryRefused { .. } => {
            FailureEnvelope::new(FailureClass::Infra, Phase::Run, err.to_string())
        }
    }
}

/// Which limited frontend fallback this failure actually permits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureFallback {
    Forbidden,
    /// Reusable authored error: eligible for presentation or unavailable preview.
    AuthoredRuntime,
    /// Other reusable native runtime failure: eligible for unavailable preview.
    ReusableRuntime,
    ObservationBudget,
    ResultObservation,
    CompileDiagnostic,
}

impl FailureFallback {
    pub fn is_observation_budget(self) -> bool {
        self == Self::ObservationBudget
    }
    pub fn permits_preview_unavailable(self) -> bool {
        matches!(self, Self::AuthoredRuntime | Self::ReusableRuntime)
    }

    pub fn permits_presentation(self) -> bool {
        matches!(
            self,
            Self::AuthoredRuntime | Self::ObservationBudget | Self::ResultObservation
        )
    }
}

/// Exact refusal facts issued by the runtime owner, independent of frontend context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeFailureRefusal {
    SourceAdmission(crate::session::SourceAdmissionError),
    Io(std::io::ErrorKind),
    RecoveryStore(crate::session::StoreErrorKind),
    RecoveryStoreRefused,
}

/// One projection of a runtime failure and its independent cleanup obligations.
/// Frontends may report these facts; they do not authorize retry or publication.
#[derive(Debug, Clone)]
pub struct RuntimeFailureFacts {
    kind: Option<crate::session::PreparedFailureKind>,
    layer: Option<crate::session::WorkbenchFailureLayer>,
    diagnostic: Option<FailureEnvelope>,
    refusal: Option<RuntimeFailureRefusal>,
    requires_recovery: bool,
    fallback: FailureFallback,
}

impl RuntimeFailureFacts {
    fn empty() -> Self {
        Self {
            kind: None,
            layer: None,
            diagnostic: None,
            refusal: None,
            requires_recovery: false,
            fallback: FailureFallback::Forbidden,
        }
    }

    pub fn kind(&self) -> Option<crate::session::PreparedFailureKind> {
        self.kind
    }
    pub fn layer(&self) -> Option<crate::session::WorkbenchFailureLayer> {
        self.layer
    }
    pub fn diagnostic(&self) -> Option<&FailureEnvelope> {
        self.diagnostic.as_ref()
    }
    pub fn refusal(&self) -> Option<&RuntimeFailureRefusal> {
        self.refusal.as_ref()
    }
    pub fn requires_recovery(&self) -> bool {
        self.requires_recovery
    }
    pub fn fallback(&self) -> FailureFallback {
        self.fallback
    }

    fn forbid_fallback(mut self) -> Self {
        self.fallback = FailureFallback::Forbidden;
        self
    }
}

/// Compile classification and fallback policy shared by runtime and frontend owners.
pub fn compile_failure_facts(error: &CompileError) -> RuntimeFailureFacts {
    let diagnostic = classify_compile(error);
    let mut facts = RuntimeFailureFacts {
        layer: Some(crate::session::WorkbenchFailureLayer::Compile),
        fallback: if diagnostic.class == FailureClass::UserHaskell {
            FailureFallback::CompileDiagnostic
        } else {
            FailureFallback::Forbidden
        },
        diagnostic: Some(diagnostic),
        ..RuntimeFailureFacts::empty()
    };
    match error {
        CompileError::CompilerCloseUnconfirmed(outcome)
        | CompileError::CompilerActionRetired(outcome) => {
            facts.requires_recovery = !outcome.close.resources_retired();
            facts.fallback = FailureFallback::Forbidden;
        }
        CompileError::CompilerPreparationCloseUnconfirmed(_) => {
            facts.requires_recovery = true;
            facts.fallback = FailureFallback::Forbidden;
        }
        CompileError::CompilerPreparationRetired(evidence) => {
            facts.requires_recovery =
                !crate::CompilerTransactionClose::Retired((**evidence).clone()).resources_retired();
            facts.fallback = FailureFallback::Forbidden;
        }
        CompileError::NativeDemandRefused { refusal, execution } => {
            let primary = compile_failure_facts(refusal);
            facts.requires_recovery = primary.requires_recovery;
            if primary.fallback == FailureFallback::Forbidden
                || matches!(
                    execution,
                    tidepool_toolchain::NativeDemandExecution::Failed(_)
                )
            {
                facts.fallback = FailureFallback::Forbidden;
            }
        }
        _ => {}
    }
    facts
}

impl SessionError {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        use crate::session::{StoreErrorKind, StoreRefusal};
        if let Self::Compile(error) = self {
            return compile_failure_facts(error);
        }
        let refusal = match self {
            Self::SourceAdmission(error) => {
                Some(RuntimeFailureRefusal::SourceAdmission(error.clone()))
            }
            Self::Io(error) => Some(RuntimeFailureRefusal::Io(error.kind())),
            Self::RecoveryStore(error) => Some(RuntimeFailureRefusal::RecoveryStore(error.kind)),
            Self::RecoveryStoreRefused(StoreRefusal::Storage(error)) => {
                Some(RuntimeFailureRefusal::RecoveryStore(error.kind))
            }
            Self::RecoveryStoreRefused(_) => Some(RuntimeFailureRefusal::RecoveryStoreRefused),
            _ => None,
        };
        RuntimeFailureFacts {
            requires_recovery: matches!(
                refusal,
                Some(RuntimeFailureRefusal::RecoveryStore(
                    StoreErrorKind::RecoveryRequired
                ))
            ),
            refusal,
            diagnostic: Some(classify_session(self)),
            ..RuntimeFailureFacts::empty()
        }
    }
}

impl PreparedRuntimeError {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        use crate::session::WorkbenchFailureLayer as Layer;
        use tidepool_codegen::prepared_program::ExecutionError;
        let mut facts = RuntimeFailureFacts {
            kind: Some(self.kind()),
            layer: match self.stage() {
                PreparedFailureStage::Install => Some(Layer::Install),
                PreparedFailureStage::Run => match self {
                    Self::Run(ExecutionError::Observation(_)) => Some(Layer::Observation),
                    Self::Handler { .. } => Some(Layer::Effect),
                    _ => None,
                },
            },
            diagnostic: Some(classify_prepared(self)),
            ..RuntimeFailureFacts::empty()
        };
        match self {
            Self::SourceAdmission(error) => {
                facts.refusal = Some(RuntimeFailureRefusal::SourceAdmission(error.clone()))
            }
            Self::NativeSourceEvidence(error) => {
                facts.requires_recovery = compile_failure_facts(error).requires_recovery;
            }
            Self::CheckedInputs(error) => {
                let nested = error.failure_facts();
                facts.refusal = nested.refusal;
                facts.requires_recovery = nested.requires_recovery;
            }
            Self::InstallCleanup { primary, cleanup } => {
                let primary = primary.failure_facts();
                let cleanup = cleanup.failure_facts();
                facts.refusal = primary.refusal;
                facts.requires_recovery = primary.requires_recovery || cleanup.requires_recovery;
                // The prepared owner keeps its Integrity/Install classification.
            }
            Self::Run(error) if error.is_observation_budget_exhausted() => {
                facts.fallback = FailureFallback::ObservationBudget;
            }
            Self::Run(ExecutionError::Runtime(failure))
                if self.kind() == crate::session::PreparedFailureKind::Language =>
            {
                facts.fallback = if matches!(
                    failure.cause,
                    tidepool_codegen::host_fns::RuntimeError::UserError
                        | tidepool_codegen::host_fns::RuntimeError::UserErrorMsg(_)
                        | tidepool_codegen::host_fns::RuntimeError::Undefined
                        | tidepool_codegen::host_fns::RuntimeError::RaisedException
                        | tidepool_codegen::host_fns::RuntimeError::RaisedExceptionMessage(_)
                        | tidepool_codegen::host_fns::RuntimeError::PatternMatchFailure(_)
                ) {
                    FailureFallback::AuthoredRuntime
                } else {
                    FailureFallback::ReusableRuntime
                };
            }
            _ => {}
        }
        facts
    }
}

impl RuntimeError {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        match self {
            Self::Session(error) => error.failure_facts(),
            Self::Prepared(error) => {
                let mut facts = error.failure_facts();
                facts
                    .diagnostic
                    .as_mut()
                    .expect("prepared diagnostic")
                    .message = self.to_string();
                facts
            }
            Self::CompilerClose { primary, close } => {
                let mut facts = primary
                    .as_ref()
                    .map_or_else(RuntimeFailureFacts::empty, |error| error.failure_facts());
                facts.requires_recovery |= !close.resources_retired();
                let message = facts.diagnostic.as_ref().map_or_else(
                    || self.to_string(),
                    |primary| close.failure_message(Some(&primary.message)),
                );
                let mut diagnostic =
                    FailureEnvelope::new(FailureClass::Runtime, Phase::Compile, message);
                diagnostic.cause = facts
                    .diagnostic
                    .as_ref()
                    .and_then(|primary| primary.cause.clone());
                diagnostic.compiler_close = Some(close.diagnostic());
                facts.diagnostic = Some(diagnostic);
                facts.forbid_fallback()
            }
            Self::SourceAdmission(error) => RuntimeFailureFacts {
                refusal: Some(RuntimeFailureRefusal::SourceAdmission(error.clone())),
                diagnostic: Some(FailureEnvelope::new(
                    FailureClass::Runtime,
                    Phase::Compile,
                    self.to_string(),
                )),
                ..RuntimeFailureFacts::empty()
            },
            Self::Compile(error) => compile_failure_facts(error),
            Self::Jit(_) => RuntimeFailureFacts {
                layer: Some(crate::session::WorkbenchFailureLayer::Effect),
                diagnostic: Some(FailureEnvelope::new(
                    FailureClass::Runtime,
                    Phase::Run,
                    self.to_string(),
                )),
                ..RuntimeFailureFacts::empty()
            },
        }
    }
}

impl crate::session::CellCheckFailure {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        use crate::session::CellCheckCause;
        let mut facts = match &self.cause {
            CellCheckCause::Compiler(error) => compile_failure_facts(error),
            CellCheckCause::SourceAdmission(error) => RuntimeFailureFacts {
                refusal: Some(RuntimeFailureRefusal::SourceAdmission(error.clone())),
                ..RuntimeFailureFacts::empty()
            },
            CellCheckCause::Session(error) => error.failure_facts(),
        };
        // The check owns its phase even when admission or native session state refused it.
        facts.layer = Some(crate::session::WorkbenchFailureLayer::Compile);
        if let Some(close) = &self.compiler_close {
            if let Some(diagnostic) = &mut facts.diagnostic {
                diagnostic.compiler_close = Some(close.diagnostic());
            }
            facts.requires_recovery |= !close.resources_retired();
            if !matches!(
                close,
                crate::CompilerTransactionClose::Clean
                    | crate::CompilerTransactionClose::NotStarted
            ) {
                facts = facts.forbid_fallback();
            }
        }
        facts
    }
}

impl crate::session::WorldInspectionError {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        match self {
            Self::Runtime(error) => error.failure_facts(),
            Self::CompilerClose { primary, close } => {
                let mut facts = primary
                    .as_ref()
                    .map_or_else(RuntimeFailureFacts::empty, |error| error.failure_facts());
                facts.requires_recovery |= !close.resources_retired();
                let message = facts.diagnostic.as_ref().map_or_else(
                    || self.to_string(),
                    |primary| close.failure_message(Some(&primary.message)),
                );
                let mut diagnostic =
                    FailureEnvelope::new(FailureClass::Infra, Phase::Compile, message);
                diagnostic.cause = facts
                    .diagnostic
                    .as_ref()
                    .and_then(|primary| primary.cause.clone());
                diagnostic.compiler_close = Some(close.diagnostic());
                facts.diagnostic = Some(diagnostic);
                facts.forbid_fallback()
            }
            Self::UnsupportedSource
            | Self::SourceUnavailable(_)
            | Self::SourceUnreadable(_)
            | Self::UnknownBindingNamespace(_) => RuntimeFailureFacts::empty(),
        }
    }
}

impl crate::session::ResidentError {
    pub fn failure_facts(&self) -> RuntimeFailureFacts {
        match self {
            Self::Session(error) => error.failure_facts(),
            Self::Run(error) => error.failure_facts(),
            Self::Prepared(error) => error.failure_facts(),
            Self::TurnFinalization { source, .. }
            | Self::ActivationInputConsumed { source, .. }
            | Self::ActivationMountCommitted { source, .. } => {
                source.failure_facts().forbid_fallback()
            }
            Self::ChildCallbackCleanup { rejection, cleanup } => {
                let mut facts = rejection.failure_facts().forbid_fallback();
                facts.requires_recovery |= cleanup.failure_facts().requires_recovery;
                facts
            }
            Self::UnauthenticatedChildCallback
            | Self::ProvenanceCodeOwnerMismatch
            | Self::UnsupportedCheckedTurn
            | Self::InvalidPresentationContinuation
            | Self::BindingAlias(_)
            | Self::ForeignCustody
            | Self::CleanupOwnerMismatch
            | Self::InvalidRequestReceiverSite { .. }
            | Self::RequestReceiverRealmMismatch { .. }
            | Self::UnissuedRequestReceiverSite { .. }
            | Self::MissingRequestReceiverEntry { .. }
            | Self::MissingOriginalSourceContinuation { .. }
            | Self::MissingOriginalSource { .. }
            | Self::AmbiguousOriginalSource { .. }
            | Self::InvalidActivationInput { .. }
            | Self::MissingActivationInputWitness { .. }
            | Self::AmbiguousActivationInputOriginalContext { .. }
            | Self::UnauthenticatedActivationInputWitness { .. }
            | Self::ActivationInputTypeMismatch { .. }
            | Self::ActivationPreviewRefused { .. }
            | Self::StaleStartupEntry
            | Self::UnsealedStartupEntry
            | Self::WrongContinuation { .. }
            | Self::EvalThread(_)
            | Self::TableCollision(_)
            | Self::ProgramProvenance(_) => RuntimeFailureFacts::empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::PreparedRuntimeError;
    use std::path::PathBuf;
    use tidepool_codegen::prepared_program::{
        CompileError as PreparedCompileError, ExecutionError,
    };
    use tidepool_repr::serial::ReadError;

    /// The session decl lane agrees with the eval lane: an unparseable
    /// diagnostics report is a stale/skewed extractor build — VersionSkew,
    /// never "rewrite your Haskell".
    #[test]
    fn session_malformed_diagnostics_is_version_skew_compile() {
        let env = classify_session(&SessionError::Compile(CompileError::MalformedDiagnostics(
            "stdout did not parse as a diagnostics report".into(),
        )));
        assert_eq!(env.class, FailureClass::VersionSkew);
        assert_eq!(env.phase, Phase::Compile);
    }

    /// The session decl lane agrees with the eval lane: a spawn failure
    /// (`SessionError::Io(NotFound)`) is Infra — "install/point at the
    /// extractor", never "rewrite your Haskell".
    #[test]
    fn session_spawn_io_is_infra_compile() {
        let env = classify_session(&SessionError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "tidepool-extract not found on PATH",
        )));
        assert_eq!(env.class, FailureClass::Infra);
        assert_eq!(env.phase, Phase::Compile);
    }

    /// Crossing into `SessionError` must not collapse extractor artifacts into
    /// a declaration string: each original variant remains matchable and keeps
    /// the owning compile classifier's failure class.
    #[test]
    fn session_compile_boundary_preserves_artifact_variants() {
        let missing =
            SessionError::from(CompileError::MissingOutput(PathBuf::from("turn-out.cbor")));
        assert!(matches!(
            &missing,
            SessionError::Compile(CompileError::MissingOutput(_))
        ));
        assert_eq!(classify_session(&missing).class, FailureClass::Infra);

        let unreadable = SessionError::from(CompileError::ReadError(ReadError::MissingHeader));
        assert!(matches!(
            &unreadable,
            SessionError::Compile(CompileError::ReadError(ReadError::MissingHeader))
        ));
        assert_eq!(
            classify_session(&unreadable).class,
            FailureClass::VersionSkew
        );

        let asks = SessionError::from(CompileError::Asks("not JSON".into()));
        assert!(matches!(
            &asks,
            SessionError::Compile(CompileError::Asks(_))
        ));
        assert_eq!(classify_session(&asks).class, FailureClass::VersionSkew);
    }

    #[test]
    fn failure_facts_keep_disposition_and_independent_fallback_permissions() {
        use crate::session::{PreparedFailureKind as Kind, ResidentError};
        use tidepool_codegen::{
            host_fns::RuntimeError as Cause,
            machine_state::{MachineDisposition, MachineFailure},
            prepared_program::{ExecutionError, ObservationFailure},
        };
        for (cause, disposition, kind, presentation, preview) in [
            (
                Cause::UserErrorMsg("ordinary".into()),
                MachineDisposition::Reusable,
                Kind::Language,
                true,
                true,
            ),
            (
                Cause::UserErrorMsg("unavailable".into()),
                MachineDisposition::Unavailable,
                Kind::Integrity,
                false,
                false,
            ),
            (
                Cause::DivisionByZero,
                MachineDisposition::Reusable,
                Kind::Language,
                false,
                true,
            ),
            (
                Cause::HeapOverflow,
                MachineDisposition::Reusable,
                Kind::Language,
                false,
                true,
            ),
            (
                Cause::Cancelled,
                MachineDisposition::Reusable,
                Kind::Cancelled,
                false,
                false,
            ),
            (
                Cause::CpuAccounting(
                    tidepool_codegen::execution_cpu::CpuAccountingFailure::Exceeded(
                        tidepool_codegen::execution_cpu::CpuBudgetSnapshot {
                            limit_ns: 1,
                            consumed_ns: 2,
                        },
                    ),
                ),
                MachineDisposition::Reusable,
                Kind::Cancelled,
                false,
                false,
            ),
            (
                Cause::CpuAccounting(
                    tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockUnavailable(5),
                ),
                MachineDisposition::Reusable,
                Kind::Rejected,
                false,
                false,
            ),
            (
                Cause::CpuAccounting(
                    tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockRegressed,
                ),
                MachineDisposition::Reusable,
                Kind::Rejected,
                false,
                false,
            ),
        ] {
            let clock_failure = matches!(
                cause,
                Cause::CpuAccounting(
                    tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockUnavailable(_)
                        | tidepool_codegen::execution_cpu::CpuAccountingFailure::ClockRegressed
                )
            );
            let error = ResidentError::Prepared(PreparedRuntimeError::Run(
                ExecutionError::Runtime(MachineFailure { cause, disposition }),
            ));
            let facts = error.failure_facts();
            assert_eq!(facts.kind(), Some(kind));
            if clock_failure {
                assert_eq!(facts.diagnostic().unwrap().class, FailureClass::Infra);
            }
            assert_eq!(facts.fallback().permits_presentation(), presentation);
            assert_eq!(facts.fallback().permits_preview_unavailable(), preview);
            assert!(!facts.requires_recovery());
            let wrapped = ResidentError::TurnFinalization {
                source: Box::new(error),
                output: vec!["retained".into()],
            };
            let wrapped = wrapped.failure_facts();
            assert_eq!(wrapped.kind(), Some(kind));
            assert_eq!(wrapped.fallback(), FailureFallback::Forbidden);
        }
        let budget = PreparedRuntimeError::Run(ExecutionError::Observation(
            ObservationFailure::BudgetExceeded { limit: 1 },
        ));
        let facts = budget.failure_facts();
        assert_eq!(facts.fallback(), FailureFallback::ObservationBudget);
        assert!(!facts.fallback().permits_preview_unavailable());
        let cleanup = PreparedRuntimeError::InstallCleanup {
            primary: Box::new(budget),
            cleanup: Box::new(PreparedRuntimeError::Run(ExecutionError::NotQuiescent)),
        };
        let facts = cleanup.failure_facts();
        assert_eq!(facts.kind(), Some(Kind::Integrity));
        assert_eq!(
            facts.layer(),
            Some(crate::session::WorkbenchFailureLayer::Install)
        );
        assert_eq!(facts.diagnostic().unwrap().phase, Phase::Install);
        assert_eq!(facts.fallback(), FailureFallback::Forbidden);
    }

    #[test]
    fn cell_check_causes_and_close_evidence_remain_independent() {
        use crate::session::{
            CellCheckCause, CellCheckFailure, SourceAdmissionError, WorldInspectionError,
        };
        use tidepool_extract_cmd::{
            CompilerTransactionClose as Close, CompilerTransactionCloseEvidence,
            CompilerTransactionCloseReason, CompilerTransactionRetirement,
        };
        let unconfirmed = Close::Unconfirmed(CompilerTransactionCloseEvidence::new(
            CompilerTransactionCloseReason::FailedRequest,
            CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
        ));
        for close in [Close::Clean, unconfirmed.clone()] {
            let mut failure: CellCheckFailure = CompileError::Diagnostics(vec![]).into();
            failure.compiler_close = Some(close.clone());
            let facts = failure.failure_facts();
            assert_eq!(facts.diagnostic().unwrap().class, FailureClass::UserHaskell);
            assert_eq!(facts.requires_recovery(), !close.resources_retired());
            assert_eq!(
                facts.fallback() == FailureFallback::CompileDiagnostic,
                close.is_clean()
            );
        }
        let compile = SessionError::Compile(CompileError::Diagnostics(vec![]));
        assert_eq!(
            compile.failure_facts().fallback(),
            FailureFallback::CompileDiagnostic
        );
        assert_eq!(
            compile.failure_facts().layer(),
            Some(crate::session::WorkbenchFailureLayer::Compile)
        );
        let source = SourceAdmissionError::StaleSourceLease;
        let failure: CellCheckFailure = source.clone().into();
        assert!(matches!(failure.cause, CellCheckCause::SourceAdmission(_)));
        assert_eq!(
            failure.failure_facts().layer(),
            Some(crate::session::WorkbenchFailureLayer::Compile)
        );
        assert_eq!(
            failure.failure_facts().refusal(),
            Some(&RuntimeFailureRefusal::SourceAdmission(source))
        );
        assert_eq!(
            failure.failure_facts().fallback(),
            FailureFallback::Forbidden
        );
        let failure: CellCheckFailure = SessionError::StaleStagedDeclaration.into();
        assert!(matches!(failure.cause, CellCheckCause::Session(_)));
        assert_eq!(
            failure.failure_facts().layer(),
            Some(crate::session::WorkbenchFailureLayer::Compile)
        );
        assert_eq!(
            failure.failure_facts().diagnostic().unwrap().class,
            FailureClass::Runtime
        );
        let Close::Unconfirmed(evidence) = &unconfirmed else {
            unreachable!()
        };
        let compiler_close =
            CompileError::CompilerPreparationCloseUnconfirmed(Box::new(evidence.clone()));
        assert!(compile_failure_facts(&compiler_close).requires_recovery());
        let native = PreparedRuntimeError::NativeSourceEvidence(Box::new(compiler_close));
        assert!(native.failure_facts().requires_recovery());
        assert_eq!(
            native.failure_facts().fallback(),
            FailureFallback::Forbidden
        );
        let error = WorldInspectionError::Runtime(RuntimeError::CompilerClose {
            primary: Some(Box::new(RuntimeError::Compile(CompileError::Diagnostics(
                vec![],
            )))),
            close: unconfirmed,
        });
        assert!(error.failure_facts().requires_recovery());
        assert_eq!(error.failure_facts().fallback(), FailureFallback::Forbidden);
    }

    #[test]
    fn world_close_retains_primary_diagnostic_without_relaxing_recovery_or_fallback() {
        use tidepool_extract_cmd::{
            CompilerTransactionClose as Close, CompilerTransactionCloseEvidence,
            CompilerTransactionCloseReason, CompilerTransactionRetirement,
        };
        for retired in [false, true] {
            let evidence = CompilerTransactionCloseEvidence::new(
                CompilerTransactionCloseReason::FailedRequest,
                CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
            );
            let close = if retired {
                Close::Retired(evidence)
            } else {
                Close::Unconfirmed(evidence)
            };
            for present in [false, true] {
                let primary = present.then(|| {
                    Box::new(crate::session::WorldInspectionError::from(
                        CompileError::Diagnostics(vec![tidepool_toolchain::diag::ExtractDiag {
                            span: None,
                            severity: tidepool_toolchain::diag::DiagnosticSeverity::Error,
                            message: "Couldn't match expected type Int with Bool".into(),
                        }]),
                    ))
                });
                let error = crate::session::WorldInspectionError::CompilerClose {
                    primary,
                    close: close.clone(),
                };
                let facts = error.failure_facts();
                assert_eq!(facts.fallback(), FailureFallback::Forbidden);
                assert!(facts.requires_recovery());
                let diagnostic = facts.diagnostic().unwrap();
                assert_eq!(diagnostic.class, FailureClass::Infra);
                assert_eq!(
                    diagnostic.cause,
                    present.then_some(
                        tidepool_toolchain::failclass::CompileFailureCause::SourceDiagnostics
                    )
                );
                assert_eq!(diagnostic.compiler_close, Some(close.diagnostic()));
                if present {
                    assert!(diagnostic
                        .message
                        .starts_with("Couldn't match expected type Int with Bool"));
                }
                assert!(diagnostic
                    .message
                    .ends_with("compiler close remains unconfirmed"));
            }
        }
    }

    #[test]
    fn runtime_close_preserves_the_primary_compiler_message() {
        let primary = RuntimeError::Compile(CompileError::Diagnostics(vec![
            tidepool_toolchain::diag::ExtractDiag {
                span: None,
                severity: tidepool_toolchain::diag::DiagnosticSeverity::Error,
                message: "Actual GHC refusal with λ and a source position".into(),
            },
        ]));
        let close = tidepool_extract_cmd::CompilerTransactionClose::Unconfirmed(
            tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
                tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                    disconnect: None,
                },
            ),
        );
        let error = RuntimeError::CompilerClose {
            primary: Some(Box::new(primary)),
            close,
        };
        let facts = error.failure_facts();
        let diagnostic = facts.diagnostic().unwrap();
        assert!(diagnostic
            .message
            .starts_with("Actual GHC refusal with λ and a source position"));
        assert_eq!(
            diagnostic.cause,
            Some(tidepool_toolchain::failclass::CompileFailureCause::SourceDiagnostics)
        );
        assert!(facts.requires_recovery());
        assert_eq!(facts.fallback(), FailureFallback::Forbidden);
    }

    #[test]
    fn session_transition_boundary_preserves_each_runtime_reason() {
        use crate::session::SessionTransitionReason as R;
        for expected in [
            R::OwnerChanged,
            R::ScopeRevoked,
            R::WrongPhase,
            R::SourceRevoked,
            R::RetainedValueUnavailable,
            R::PreparedValueChanged,
            R::PublicBaselineChanged,
        ] {
            let error = SessionError::from(expected);
            assert!(
                matches!(&error, SessionError::TransitionRefused(actual) if *actual == expected)
            );
            let classified = classify_session(&error);
            assert_eq!(classified.class, FailureClass::Runtime);
            assert_eq!(classified.phase, Phase::Run);
            assert_eq!(classified.message, error.to_string());
        }
    }

    #[test]
    fn prepared_install_failures_keep_install_phase() {
        let compile = RuntimeError::Prepared(PreparedRuntimeError::Compile(
            PreparedCompileError::RootBlock,
        ));
        let env = classify(&compile);
        assert_eq!(env.class, FailureClass::Runtime);
        assert_eq!(env.phase, Phase::Install);

        let install =
            RuntimeError::Prepared(PreparedRuntimeError::Install(ExecutionError::NotQuiescent));
        let env = classify(&install);
        assert_eq!(env.class, FailureClass::Runtime);
        assert_eq!(env.phase, Phase::Install);
    }

    #[test]
    fn prepared_execution_failures_keep_run_phase() {
        let err = RuntimeError::Prepared(PreparedRuntimeError::Run(ExecutionError::NotQuiescent));
        let env = classify(&err);
        assert_eq!(env.class, FailureClass::Runtime);
        assert_eq!(env.phase, Phase::Run);
    }
}
