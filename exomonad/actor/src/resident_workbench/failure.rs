use super::*;
use tidepool_runtime::failclass::{FailureFallback, RuntimeFailureFacts, RuntimeFailureRefusal};
use tidepool_runtime::session::WorkbenchFailureLayer;

/// A failure can prove delivery; absence of that evidence proves neither rejection nor delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureResponseDelivery {
    Unspecified,
    Consumed,
}

/// Transient projections of one owned failure, never cached publication or retry authority.
pub(crate) struct WorkbenchFailureFacts<'a> {
    pub(crate) execution: Option<tidepool_runtime::session::PreparedFailureKind>,
    pub(crate) layer: Option<WorkbenchFailureLayer>,
    pub(crate) diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
    pub(crate) requires_recovery: bool,
    pub(crate) publication: ActorPublicationFailureCause,
    pub(crate) reply_refusal: Option<(crate::RequestId, crate::RequestReplyAdmissionError)>,
    pub(crate) bindings: &'a [String],
    pub(crate) fallback: FailureFallback,
    pub(crate) delivery: FailureResponseDelivery,
}

impl<'a> WorkbenchFailureFacts<'a> {
    pub(crate) fn fallback(&self) -> FailureFallback {
        self.fallback
    }

    fn new(publication: ActorPublicationFailureCause) -> Self {
        Self {
            execution: None,
            layer: None,
            diagnostic: None,
            requires_recovery: false,
            publication,
            reply_refusal: None,
            bindings: &[],
            fallback: FailureFallback::Forbidden,
            delivery: FailureResponseDelivery::Unspecified,
        }
    }

    fn runtime(facts: RuntimeFailureFacts, fallback: ActorPublicationFailureCause) -> Self {
        Self {
            execution: facts.kind(),
            layer: facts.layer(),
            diagnostic: facts.diagnostic().cloned(),
            requires_recovery: facts.requires_recovery(),
            fallback: facts.fallback(),
            ..Self::new(runtime_publication_cause(&facts, fallback))
        }
    }

    fn forbid_fallback(mut self) -> Self {
        self.fallback = FailureFallback::Forbidden;
        self
    }
}

pub(super) fn runtime_publication_cause(
    facts: &RuntimeFailureFacts,
    fallback: ActorPublicationFailureCause,
) -> ActorPublicationFailureCause {
    use ActorPublicationFailureCause as Cause;
    match facts.refusal() {
        Some(RuntimeFailureRefusal::SourceAdmission(source)) => {
            Cause::SourceAdmission(source.clone())
        }
        Some(RuntimeFailureRefusal::Io(kind)) => Cause::Io(*kind),
        Some(RuntimeFailureRefusal::RecoveryStore(kind)) => Cause::RecoveryStore(*kind),
        Some(RuntimeFailureRefusal::RecoveryStoreRefused) => Cause::RecoveryStoreRefused,
        None => fallback,
    }
}

fn compile_facts(
    error: &CompileError,
    cause: ActorPublicationFailureCause,
) -> WorkbenchFailureFacts<'_> {
    let mut facts = WorkbenchFailureFacts::runtime(
        tidepool_runtime::failclass::compile_failure_facts(error),
        cause,
    );
    facts.diagnostic = Some(activation_compile_diagnostic(error));
    facts
}

fn renderer_action_facts(
    failure: &tidepool_runtime::session::turn::ActivationRendererFailure,
) -> WorkbenchFailureFacts<'_> {
    use tidepool_runtime::session::turn::ActivationRendererFailure;
    let cause = ActorPublicationFailureCause::RendererProduction;
    match failure {
        ActivationRendererFailure::Frontend(failure) => {
            let mut facts = compile_facts(&failure.error, cause);
            if facts.fallback == FailureFallback::CompileDiagnostic {
                facts.fallback = FailureFallback::ResultObservation;
            }
            facts
        }
        ActivationRendererFailure::Admission(error) => {
            WorkbenchFailureFacts::runtime(error.failure_facts(), cause)
        }
        ActivationRendererFailure::Native(error) => {
            WorkbenchFailureFacts::runtime(error.failure_facts(), cause).forbid_fallback()
        }
    }
}

fn renderer_facts(
    failure: &tidepool_runtime::session::RendererProductionFailure<
        tidepool_runtime::session::turn::ActivationRendererFailure,
    >,
) -> WorkbenchFailureFacts<'_> {
    use tidepool_runtime::session::RendererProductionFailure;
    use tidepool_toolchain::failclass::{FailureEnvelope, Phase};
    let (mut facts, mut diagnostic) = match failure {
        RendererProductionFailure::Compile(error) => return renderer_action_facts(error),
        RendererProductionFailure::ProducerLost { .. } => (
            WorkbenchFailureFacts::new(ActorPublicationFailureCause::RendererProduction),
            FailureEnvelope::new(FailureClass::Infra, Phase::Compile, failure.to_string()),
        ),
        RendererProductionFailure::CloseUnconfirmed {
            action_error,
            close,
            ..
        } => {
            let mut diagnostic = FailureEnvelope::new(
                FailureClass::Infra,
                Phase::Compile,
                format!("compiler close is unconfirmed: {close:?}"),
            );
            diagnostic.cause =
                Some(tidepool_toolchain::failclass::CompileFailureCause::CompilerCloseUnconfirmed);
            (
                action_error.as_ref().map_or_else(
                    || WorkbenchFailureFacts::new(ActorPublicationFailureCause::RendererProduction),
                    renderer_action_facts,
                ),
                diagnostic,
            )
        }
        RendererProductionFailure::Publication {
            action_error,
            error,
            close,
        } => {
            let mut diagnostic = classify_compile(&CompileError::from(*error));
            diagnostic.message = format!("compiler publication failed: {error}; close: {close:?}");
            (
                action_error.as_ref().map_or_else(
                    || WorkbenchFailureFacts::new(ActorPublicationFailureCause::RendererProduction),
                    renderer_action_facts,
                ),
                diagnostic,
            )
        }
    };
    if let Some(primary) = facts.diagnostic {
        diagnostic.message = format!(
            "primary action failed: {}\n{}",
            primary.message, diagnostic.message
        );
    }
    facts.diagnostic = Some(diagnostic);
    facts.requires_recovery = true;
    facts.forbid_fallback()
}

impl ResidentActorWorkbenchError {
    pub(crate) fn failure_facts(&self) -> WorkbenchFailureFacts<'_> {
        use ActorPublicationFailureCause as Cause;
        match self {
            Self::FinalizationAfterFailure { primary, secondary } => {
                let mut facts = primary.failure_facts().forbid_fallback();
                facts.requires_recovery |= secondary.failure_facts().requires_recovery;
                facts
            }
            Self::PrivatePublication { source, .. }
            | Self::ActivationBindingCommitted { source, .. } => {
                source.failure_facts().forbid_fallback()
            }
            Self::PreparationAdmission(source) => source.failure_facts().forbid_fallback(),
            Self::Resident(error) => {
                WorkbenchFailureFacts::runtime(error.failure_facts(), Cause::Resident)
            }
            Self::Delivered(error) => {
                let mut facts =
                    WorkbenchFailureFacts::runtime(error.failure_facts(), Cause::Delivered);
                facts.delivery = FailureResponseDelivery::Consumed;
                facts.layer = Some(facts.layer.unwrap_or(WorkbenchFailureLayer::Effect));
                facts
            }
            Self::PublicationSettlement { failure } => {
                let mut facts = match failure.outcome.as_ref() {
                    Err(primary) => primary.failure_facts(),
                    Ok(
                        ActorGenerationCommit::Refused(ActorGenerationPublicationIssue::Durable(
                            error,
                        ))
                        | ActorGenerationCommit::Unconfirmed(
                            ActorGenerationPublicationIssue::Durable(error),
                        ),
                    ) => WorkbenchFailureFacts::runtime(
                        error.failure_facts(),
                        Cause::PublicationSettlement,
                    ),
                    Ok(_) => WorkbenchFailureFacts::new(Cause::PublicationSettlement),
                };
                facts.diagnostic = Some(tidepool_toolchain::failclass::FailureEnvelope::new(
                    FailureClass::Infra,
                    tidepool_toolchain::failclass::Phase::Install,
                    failure.to_string(),
                ));
                facts.requires_recovery = true;
                facts.forbid_fallback()
            }
            Self::RendererProduction { failure, .. } => {
                let mut facts = renderer_facts(failure);
                facts.publication = Cause::RendererProduction;
                facts
            }
            Self::RendererAdmission {
                failure, admission, ..
            } => {
                let mut facts = renderer_facts(failure).forbid_fallback();
                facts.publication = Cause::RendererAdmission;
                facts.requires_recovery |= admission.failure_facts().requires_recovery;
                if let Some(diagnostic) = &mut facts.diagnostic {
                    diagnostic.message = format!(
                        "{}\nfresh preview admission failed: {}",
                        diagnostic.message, admission
                    );
                }
                facts
            }
            Self::ActivationPreviewSuspended { cleanup } => match cleanup {
                Some(cleanup) => {
                    let mut facts = WorkbenchFailureFacts::runtime(
                        cleanup.failure_facts(),
                        Cause::ActivationPreviewSuspended,
                    )
                    .forbid_fallback();
                    facts.publication = Cause::ActivationPreviewSuspended;
                    facts
                }
                None => WorkbenchFailureFacts::new(Cause::ActivationPreviewSuspended),
            },
            Self::Compile(error) => compile_facts(error, Cause::Compilation),
            Self::InputCompilation { error, .. } => compile_facts(error, Cause::InputCompilation),
            Self::CellCheck(failure) => {
                WorkbenchFailureFacts::runtime(failure.failure_facts(), Cause::CellCheck)
            }
            Self::WorldInspection(error) => {
                WorkbenchFailureFacts::runtime(error.failure_facts(), Cause::WorldInspection)
            }
            Self::PreparedCompilation { facts, diagnostic } => {
                let mut facts =
                    WorkbenchFailureFacts::runtime(facts.as_ref().clone(), Cause::Compilation);
                facts.diagnostic = Some(diagnostic.clone());
                facts
            }
            Self::CompileInfrastructure(diagnostic) => WorkbenchFailureFacts {
                layer: Some(WorkbenchFailureLayer::Compile),
                diagnostic: Some(diagnostic.clone()),
                ..WorkbenchFailureFacts::new(Cause::CompileInfrastructure)
            },
            Self::Kernel(error) => WorkbenchFailureFacts {
                diagnostic: error.diagnostic.clone(),
                ..WorkbenchFailureFacts::new(Cause::Kernel)
            },
            Self::InitialPublication { source } => WorkbenchFailureFacts {
                requires_recovery: source.requires_recovery(),
                ..WorkbenchFailureFacts::new(Cause::PublicationSettlement)
            },
            Self::CompletedResultObservation {
                recovered_bindings, ..
            } => WorkbenchFailureFacts {
                layer: Some(WorkbenchFailureLayer::Observation),
                bindings: recovered_bindings,
                fallback: FailureFallback::ResultObservation,
                ..WorkbenchFailureFacts::new(Cause::CompletedResultObservation)
            },
            Self::RequestReplyRefused { request, refusal } => WorkbenchFailureFacts {
                reply_refusal: Some((*request, refusal.clone())),
                ..WorkbenchFailureFacts::new(Cause::RequestAdmission)
            },
            Self::CpuBudgetAdmission(error) => {
                WorkbenchFailureFacts::new(Cause::CpuBudgetAdmission(*error))
            }
            Self::InvocationCancelled(_) => WorkbenchFailureFacts {
                execution: Some(tidepool_runtime::session::PreparedFailureKind::Cancelled),
                ..WorkbenchFailureFacts::new(Cause::InvocationCancelled)
            },
            Self::Checkpoint(error) => WorkbenchFailureFacts::new(Cause::Checkpoint(*error)),
            Self::CheckpointCleanup(error) => {
                WorkbenchFailureFacts::new(Cause::CheckpointCleanup(*error))
            }
            Self::SpawnAdmission(error) => {
                WorkbenchFailureFacts::new(Cause::SpawnAdmission(error.clone()))
            }
            Self::SourceAdmission(error) => {
                WorkbenchFailureFacts::new(Cause::SourceAdmission(error.clone()))
            }
            Self::OperationDiagnostic(error) => {
                WorkbenchFailureFacts::new(Cause::OperationDiagnostic(*error))
            }
            Self::UnsupportedToolSurface { .. } => WorkbenchFailureFacts::new(Cause::ToolSurface),
            Self::Directory(_) => WorkbenchFailureFacts::new(Cause::Directory),
            Self::CompilerCleanupOwnerUnavailable => {
                WorkbenchFailureFacts::new(Cause::CleanupOwnerUnavailable)
            }
            Self::CompilerCleanupAdmissionClosed | Self::ExecutionOwnerClosed(_) => {
                WorkbenchFailureFacts::new(Cause::CleanupAdmissionClosed)
            }
            Self::ContinuationHandoff { .. } => {
                WorkbenchFailureFacts::new(Cause::ContinuationHandoff)
            }
            Self::RetiredBeforeAdmission(_) => WorkbenchFailureFacts::new(Cause::ActorRetired),
            Self::CompileView(_) => WorkbenchFailureFacts::new(Cause::CompileView),
            Self::Checkout(_) => WorkbenchFailureFacts::new(Cause::Checkout),
            Self::PreparedEntryAbsent { .. } => {
                WorkbenchFailureFacts::new(Cause::PreparedEntryAbsent)
            }
            Self::MachineLost => WorkbenchFailureFacts::new(Cause::MachineLost),
            Self::Join(error) => WorkbenchFailureFacts::new(if error.is_cancelled() {
                Cause::NativeTaskCancelled
            } else {
                Cause::NativeTaskPanicked
            }),
            Self::InputMount(_) => WorkbenchFailureFacts::new(Cause::InputMount),
            Self::Inspection(_) => WorkbenchFailureFacts::new(Cause::Inspection),
            Self::InspectionScopeChanged { .. } => {
                WorkbenchFailureFacts::new(Cause::InspectionScopeChanged)
            }
            Self::InspectionWorldUnavailable(_) => {
                WorkbenchFailureFacts::new(Cause::InspectionWorldUnavailable)
            }
            Self::InspectionWorldRejected(reason) => {
                WorkbenchFailureFacts::new(Cause::InspectionWorldRejected(*reason))
            }
            Self::UnavailableInterpreterSupport { .. } => {
                WorkbenchFailureFacts::new(Cause::InterpreterSupport)
            }
            Self::ActorProtocol(_)
            | Self::NoWinningCancellation
            | Self::NotebookNativeCustodyUnavailable(_) => {
                WorkbenchFailureFacts::new(Cause::ActorProtocol)
            }
            Self::PublicOwner(_) => WorkbenchFailureFacts::new(Cause::PublicOwner),
            Self::ToolDeclaration(_) => WorkbenchFailureFacts::new(Cause::ToolDeclaration),
            Self::UnsupportedRequest { .. } => {
                WorkbenchFailureFacts::new(Cause::UnsupportedRequest)
            }
            Self::RequestDecode { .. } => WorkbenchFailureFacts::new(Cause::RequestDecode),
            Self::Bridge(_) => WorkbenchFailureFacts::new(Cause::Bridge),
            Self::InteractiveSessionCapture(_) => {
                WorkbenchFailureFacts::new(Cause::InteractiveSessionCapture)
            }
            Self::StartCapture(_) => WorkbenchFailureFacts::new(Cause::StartCapture),
            Self::WaitCapture(_) => WorkbenchFailureFacts::new(Cause::WaitCapture),
            Self::ToolDispatch(_) => WorkbenchFailureFacts::new(Cause::ToolDispatch),
            Self::ToolDeclarations(_) => WorkbenchFailureFacts::new(Cause::ToolDeclarations),
        }
    }
}
