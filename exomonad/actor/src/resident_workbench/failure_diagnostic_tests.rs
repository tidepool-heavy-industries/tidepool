use super::*;

#[test]
fn kernel_failure_roundtrip_keeps_compiler_diagnostic_and_plain_failure() {
    let compiler = ResidentActorWorkbenchError::Compile(CompileError::MissingOutput(
        PathBuf::from("captured-release.cbor"),
    ))
    .into_kernel_behavior_error();
    for original in [compiler, crate::KernelBehaviorError::new("scope released")] {
        let expected = original.clone();
        let retained = ResidentActorWorkbenchError::from(original);
        assert_eq!(retained.failure_facts().diagnostic, expected.diagnostic);
        assert_eq!(retained.into_kernel_behavior_error(), expected);
    }
}

#[test]
fn activation_committed_failure_preserves_compiler_infrastructure_diagnostic() {
    let binding = tidepool_repr::SessionVarId::from_extract(41);
    let error = ResidentActorWorkbenchError::ActivationBindingCommitted {
        binding,
        source: Box::new(ResidentActorWorkbenchError::InputCompilation {
            stage: ActivationCompileStage::Preview,
            error: CompileError::MissingOutput(PathBuf::from("preview-receipt.cbor")),
        }),
    };
    let diagnostic = error
        .failure_facts()
        .diagnostic
        .expect("committed diagnostic retained");
    assert_eq!(diagnostic.class, FailureClass::Infra);
    assert_eq!(
        diagnostic.cause,
        Some(tidepool_toolchain::failclass::CompileFailureCause::MissingOutput),
    );
    let ResidentActorWorkbenchError::ActivationBindingCommitted {
        binding: retained,
        source,
    } = error
    else {
        panic!("committed preview failure lost its disposition")
    };
    assert_eq!(retained, binding);
    assert!(source.to_string().contains("preview-receipt.cbor"));
}

#[test]
fn activation_suspension_keeps_primary_and_abort_failure() {
    let error = ResidentActorWorkbenchError::ActivationBindingCommitted {
        binding: tidepool_repr::SessionVarId::from_extract(42),
        source: Box::new(ResidentActorWorkbenchError::ActivationPreviewSuspended {
            cleanup: Some(ResidentError::InvalidActivationInput {
                site: 43,
                reason: tidepool_runtime::session::ActivationInputRefusal::ReleasedHandle,
            }),
        }),
    };
    let rendered = error.to_string();
    assert!(rendered.contains("pure activation preview suspended"));
    assert!(rendered.contains("InvalidActivationInput"));
    assert!(rendered.contains("43"));
}

#[test]
fn activation_compile_failure_keeps_stage_typed_diagnostics_and_bounded_text() {
    use tidepool_toolchain::diag::{DiagSpan, DiagnosticSeverity, ExtractDiag};
    for stage in [
        ActivationCompileStage::Interface,
        ActivationCompileStage::Preview,
    ] {
        let message = format!(
            "original compiler detail\n{}\nlast compiler detail",
            "λ".repeat(8192)
        );
        let error = ResidentActorWorkbenchError::InputCompilation {
            stage,
            error: CompileError::Diagnostics(vec![ExtractDiag {
                span: Some(DiagSpan {
                    file: "CellCheck.hs".into(),
                    start_line: 46,
                    start_col: 3,
                    end_line: 46,
                    end_col: 19,
                }),
                severity: DiagnosticSeverity::Error,
                message: message.clone(),
            }]),
        };
        let diagnostic = error.failure_facts().diagnostic.unwrap();
        assert_eq!(diagnostic.class, FailureClass::UserHaskell);
        assert_eq!(
            diagnostic.cause,
            Some(tidepool_toolchain::failclass::CompileFailureCause::SourceDiagnostics,)
        );
        assert!(diagnostic.message.len() <= WORKBENCH_COMPILE_DIAGNOSTIC_BYTES);
        assert!(diagnostic.message.contains("CellCheck.hs:46:3"));
        assert!(diagnostic.message.contains("original compiler detail"));
        assert!(diagnostic.message.contains("last compiler detail"));
        assert!(error.to_string().contains(&stage.to_string()));
        assert!(error.to_string().contains("original compiler detail"));
        let ResidentActorWorkbenchError::InputCompilation {
            stage: retained_stage,
            error: CompileError::Diagnostics(retained),
        } = error
        else {
            panic!("typed compiler failure lost")
        };
        assert_eq!(retained_stage, stage);
        assert_eq!(retained[0].message, message);
    }
}

#[test]
fn parser_failure_routes_source_only_and_preserves_non_source_classes() {
    use tidepool_runtime::session::WorldInspectionError;
    use tidepool_toolchain::diag::{DiagSpan, DiagnosticSeverity, ExtractDiag};
    let diagnostic = ExtractDiag {
        span: Some(DiagSpan {
            file: "<cell>".into(),
            start_line: 2,
            start_col: 3,
            end_line: 2,
            end_col: 4,
        }),
        severity: DiagnosticSeverity::Error,
        message: "parse error λ".into(),
    };
    let source = ResidentActorWorkbenchError::cell_plan_failure(
        CompileError::Diagnostics(vec![diagnostic.clone()]).into(),
    );
    let ResidentActorWorkbenchError::CellCheck(source) = source else {
        panic!("authored parse failure must use source-aware rejection")
    };
    assert!(
        source.items.is_none(),
        "a parser failure has no accepted source plan"
    );
    assert_eq!(
        source.failure_facts().fallback(),
        tidepool_runtime::failclass::FailureFallback::CompileDiagnostic
    );
    let tidepool_runtime::session::CellCheckCause::Compiler(CompileError::Diagnostics(retained)) =
        source.cause
    else {
        panic!("source diagnostic lost")
    };
    assert_eq!(retained, std::slice::from_ref(&diagnostic));

    let close = tidepool_runtime::CompilerTransactionClose::Unconfirmed(
        tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
            tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
            tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                disconnect: None,
            },
        ),
    );
    let failed_close =
        ResidentActorWorkbenchError::cell_plan_failure(WorldInspectionError::CompilerClose {
            primary: Some(Box::new(
                CompileError::Diagnostics(vec![diagnostic.clone()]).into(),
            )),
            close: close.clone(),
        });
    let facts = failed_close.failure_facts();
    assert!(facts.requires_recovery);
    let retained = facts
        .diagnostic
        .expect("compound failure keeps source and close");
    assert_eq!(retained.class, FailureClass::Infra);
    assert_eq!(retained.compiler_close, Some(close.diagnostic()));
    assert!(retained.message.contains(&diagnostic.message));

    for error in [
        CompileError::MissingOutput(PathBuf::from("missing-output")),
        CompileError::Io(std::io::Error::other("controlled IO failure")),
        CompileError::WorkerFailure(vec![diagnostic.clone()]),
        CompileError::InputRejected(vec![diagnostic]),
        CompileError::ExtractFailed("controlled contract failure".into()),
        CompileError::MalformedDiagnostics("controlled wire failure".into()),
    ] {
        let expected = classify_compile(&error);
        let mapped = ResidentActorWorkbenchError::cell_plan_failure(error.into());
        assert!(matches!(
            mapped,
            ResidentActorWorkbenchError::WorldInspection(_)
        ));
        let actual = mapped
            .failure_facts()
            .diagnostic
            .expect("classified failure");
        assert_eq!(actual.class, expected.class);
        assert_eq!(actual.phase, expected.phase);
        assert_eq!(actual.cause, expected.cause);
    }
}

#[test]
fn preflight_infrastructure_failure_keeps_compiler_class_and_cause() {
    let failure = CompileError::MissingOutput(std::path::PathBuf::from("missing-output")).into();
    let error = ResidentActorWorkbenchError::CellCheck(failure);
    let diagnostic = error
        .failure_facts()
        .diagnostic
        .expect("compile failure classified");
    assert_eq!(diagnostic.class, FailureClass::Infra);
    assert_eq!(
        diagnostic.phase,
        tidepool_toolchain::failclass::Phase::Compile
    );
    assert_eq!(
        diagnostic.cause,
        Some(tidepool_toolchain::failclass::CompileFailureCause::MissingOutput)
    );
    assert!(error.to_string().contains("missing-output"));
    assert!(error.to_string().contains("missing-output"));
}

#[test]
fn renderer_production_keeps_action_and_unconfirmed_close_together() {
    use tidepool_runtime::session::turn::ActivationRendererFailure;
    use tidepool_runtime::session::RendererProductionFailure;

    let close = tidepool_runtime::CompilerTransactionClose::Unconfirmed(
        tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
            tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
            tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                disconnect: None,
            },
        ),
    );
    let error = ResidentActorWorkbenchError::RendererProduction {
        failure: Arc::new(RendererProductionFailure::CloseUnconfirmed {
            close: close.clone(),
            action_error: Some(ActivationRendererFailure::from(
                CompileError::ExtractFailed("primary renderer action".into()),
            )),
        }),
        producer_join: None,
    };
    let ResidentActorWorkbenchError::RendererProduction { failure, .. } = &error else {
        panic!("renderer failure")
    };
    let RendererProductionFailure::CloseUnconfirmed {
        close: retained_close,
        action_error: Some(ActivationRendererFailure::Frontend(primary)),
    } = failure.as_ref()
    else {
        panic!("compound renderer failure lost its typed action and close facts")
    };
    assert_eq!(retained_close, &close);
    assert!(matches!(
        &primary.error,
        CompileError::ExtractFailed(detail) if detail == "primary renderer action"
    ));
    let diagnostic = error
        .failure_facts()
        .diagnostic
        .expect("compound renderer failure retains infrastructure evidence");
    assert_eq!(diagnostic.class, FailureClass::Infra);
    assert_eq!(
        diagnostic.cause,
        Some(tidepool_toolchain::failclass::CompileFailureCause::CompilerCloseUnconfirmed)
    );
    assert!(diagnostic.message.contains("primary renderer action"));
    assert!(diagnostic.message.contains("compiler close is unconfirmed"));
    assert!(error.to_string().contains("primary renderer action"));
    assert!(!error.failure_facts().fallback().permits_presentation());
    assert!(error.failure_facts().requires_recovery);
}

#[test]
fn renderer_production_keeps_action_and_publication_refusal_together() {
    use tidepool_runtime::session::turn::ActivationRendererFailure;
    use tidepool_runtime::session::RendererProductionFailure;

    let error = ResidentActorWorkbenchError::RendererProduction {
        failure: Arc::new(RendererProductionFailure::Publication {
            error: tidepool_runtime::CompilerTransactionPublicationError::DifferentOwner,
            close: tidepool_runtime::CompilerTransactionClose::NotStarted,
            action_error: Some(ActivationRendererFailure::from(
                CompileError::ExtractFailed("primary renderer action".into()),
            )),
        }),
        producer_join: None,
    };
    let diagnostic = error
        .failure_facts()
        .diagnostic
        .expect("compound renderer failure retains infrastructure evidence");
    assert_eq!(diagnostic.class, FailureClass::Infra);
    assert!(diagnostic.message.contains("primary renderer action"));
    assert!(diagnostic.message.contains("compiler publication failed"));
    assert!(error.to_string().contains("primary renderer action"));
    assert!(!error.failure_facts().fallback().permits_presentation());
    assert!(error.failure_facts().requires_recovery);
}

#[test]
fn renderer_clean_admission_failure_preserves_the_resident_recovery_requirement() {
    use tidepool_runtime::session::turn::ActivationRendererFailure;
    use tidepool_runtime::session::{
        RendererProductionFailure, SessionError, StoreError, StoreErrorKind,
    };
    for kind in [StoreErrorKind::RecoveryRequired, StoreErrorKind::Storage] {
        let cause = || {
            ResidentError::Session(SessionError::RecoveryStore(Box::new(StoreError {
                path: "renderer-recovery".into(),
                kind,
                detail: "typed resident failure".into(),
            })))
        };
        let original = ResidentActorWorkbenchError::Resident(cause());
        let renderer = ResidentActorWorkbenchError::RendererProduction {
            failure: Arc::new(RendererProductionFailure::Compile(
                ActivationRendererFailure::Admission(cause()),
            )),
            producer_join: None,
        };
        assert_eq!(
            renderer.failure_facts().requires_recovery,
            original.failure_facts().requires_recovery
        );
        assert_eq!(
            renderer.failure_facts().requires_recovery,
            kind == StoreErrorKind::RecoveryRequired
        );
        assert_eq!(
            renderer.failure_facts().diagnostic,
            original.failure_facts().diagnostic
        );
    }
}

#[test]
fn renderer_language_failure_keeps_primary_when_original_source_is_fenced() {
    use tidepool_toolchain::diag::{DiagnosticSeverity, ExtractDiag};
    let mut session = tidepool_runtime::session::PersistentSession::new(None, 1024);
    let original = session.mint_notebook_scope_with_lease(None).unwrap();
    let target = session.mint_notebook_scope_with_lease(None).unwrap();
    let _fence = original.source_admission().fence().unwrap();
    let refusal = original
        .with_open_source_admission(|| panic!("fenced source admitted"))
        .unwrap_err();
    assert!(target.admit_source().is_ok());
    let primary = Arc::new(
        tidepool_runtime::session::RendererProductionFailure::Compile(
            tidepool_runtime::session::turn::ActivationRendererFailure::from(
                CompileError::Diagnostics(vec![ExtractDiag {
                    span: None,
                    severity: DiagnosticSeverity::Error,
                    message: "retained renderer source diagnostic".into(),
                }]),
            ),
        ),
    );
    let error = ResidentActorWorkbenchError::RendererAdmission {
        failure: primary.clone(),
        producer_join: None,
        admission: Box::new(ResidentActorWorkbenchError::SourceAdmission(refusal)),
    };
    let diagnostic = error.failure_facts().diagnostic.unwrap();
    assert_eq!(diagnostic.class, FailureClass::UserHaskell);
    assert!(diagnostic
        .message
        .contains("retained renderer source diagnostic"));
    assert!(diagnostic.message.contains("Fenced"));
    assert!(!error.failure_facts().fallback().permits_presentation());
    assert!(!error.failure_facts().fallback().is_observation_budget());
    assert!(!error.failure_facts().requires_recovery);
    let ResidentActorWorkbenchError::RendererAdmission {
        failure, admission, ..
    } = error
    else {
        panic!("both causes must remain typed");
    };
    assert!(Arc::ptr_eq(&failure, &primary));
    assert!(matches!(
        *admission,
        ResidentActorWorkbenchError::SourceAdmission(
            tidepool_runtime::session::SourceAdmissionError::Closed { .. }
        )
    ));
}

#[test]
fn renderer_admission_failure_keeps_independent_recovery_requirement() {
    use tidepool_runtime::session::{SessionError, StoreError, StoreErrorKind};
    for kind in [StoreErrorKind::RecoveryRequired, StoreErrorKind::Storage] {
        let error = ResidentActorWorkbenchError::RendererAdmission {
            failure: Arc::new(
                tidepool_runtime::session::RendererProductionFailure::Compile(
                    tidepool_runtime::session::turn::ActivationRendererFailure::from(
                        CompileError::MissingOutput("retained-renderer-output".into()),
                    ),
                ),
            ),
            producer_join: None,
            admission: Box::new(ResidentActorWorkbenchError::Resident(
                ResidentError::Session(SessionError::RecoveryStore(Box::new(StoreError {
                    path: "fresh-admission-store".into(),
                    kind,
                    detail: "independent admission obligation".into(),
                }))),
            )),
        };
        assert_eq!(
            error.failure_facts().requires_recovery,
            kind == StoreErrorKind::RecoveryRequired
        );
        let diagnostic = error.failure_facts().diagnostic.unwrap();
        assert_eq!(
            diagnostic.cause,
            Some(tidepool_toolchain::failclass::CompileFailureCause::MissingOutput)
        );
        assert!(diagnostic.message.contains("retained-renderer-output"));
        assert!(diagnostic
            .message
            .contains("independent admission obligation"));
    }
}

#[test]
fn turn_finalization_preserves_native_and_session_failure_classification() {
    use tidepool_codegen::prepared_program::ExecutionError;
    use tidepool_runtime::session::{SessionError, StoreError, StoreErrorKind};
    for native in [false, true] {
        let cause = if native {
            ResidentError::Prepared(tidepool_runtime::session::PreparedRuntimeError::Run(
                ExecutionError::Invariant("collection refused"),
            ))
        } else {
            ResidentError::Session(SessionError::RecoveryStore(Box::new(StoreError {
                path: "finalization.db".into(),
                kind: StoreErrorKind::RecoveryRequired,
                detail: "publication uncertainty".into(),
            })))
        };
        let expected_diagnostic = cause.failure_facts().diagnostic().cloned();
        let expected_kind = cause.failure_facts().kind();
        let expected_layer = cause.failure_facts().layer();
        let expected_publication = runtime_publication_cause(
            &cause.failure_facts(),
            ActorPublicationFailureCause::Resident,
        );
        let error = ResidentActorWorkbenchError::Resident(ResidentError::TurnFinalization {
            source: Box::new(cause),
            output: vec!["produced output".into()],
        });
        assert_eq!(error.failure_facts().diagnostic, expected_diagnostic);
        assert_eq!(error.failure_facts().execution, expected_kind);
        assert_eq!(error.failure_facts().publication, expected_publication);
        assert_eq!(error.failure_facts().requires_recovery, !native);
        assert!(!error.failure_facts().fallback().permits_presentation());
        let ResidentActorWorkbenchError::Resident(inner) = error else {
            unreachable!()
        };
        assert_eq!(inner.failure_facts().layer(), expected_layer);
        assert!(
            inner.failure_facts().fallback()
                != tidepool_runtime::failclass::FailureFallback::AuthoredRuntime
        );
        assert!(!inner.failure_facts().fallback().is_observation_budget());
    }
}

#[test]
fn compound_facts_preserve_primary_evidence_and_veto_fallback() {
    use tidepool_codegen::{
        host_fns::RuntimeError as Cause,
        machine_state::{MachineDisposition, MachineFailure},
        prepared_program::{ExecutionError, ObservationFailure},
    };
    use tidepool_runtime::failclass::FailureFallback;
    use tidepool_runtime::session::{
        PreparedFailureKind, PreparedRuntimeError, SessionError, StoreError, StoreErrorKind,
    };
    let recovery = || {
        ResidentActorWorkbenchError::Resident(ResidentError::Session(SessionError::RecoveryStore(
            Box::new(StoreError {
                path: "compound-store".into(),
                kind: StoreErrorKind::RecoveryRequired,
                detail: "independent cleanup".into(),
            }),
        )))
    };
    let cases = [
        (
            ResidentActorWorkbenchError::Delivered(ResidentError::Prepared(
                PreparedRuntimeError::Run(ExecutionError::Runtime(MachineFailure {
                    cause: Cause::UserErrorMsg("ordinary".into()),
                    disposition: MachineDisposition::Reusable,
                })),
            )),
            Some(PreparedFailureKind::Language),
            true,
            FailureResponseDelivery::Consumed,
        ),
        (
            ResidentActorWorkbenchError::Resident(ResidentError::Prepared(
                PreparedRuntimeError::Run(ExecutionError::Observation(
                    ObservationFailure::BudgetExceeded { limit: 2 },
                )),
            )),
            Some(PreparedFailureKind::Language),
            true,
            FailureResponseDelivery::Unspecified,
        ),
        (
            ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::ExplicitCancellation,
            ),
            Some(PreparedFailureKind::Cancelled),
            false,
            FailureResponseDelivery::Unspecified,
        ),
        (
            ResidentActorWorkbenchError::Compile(CompileError::Diagnostics(vec![])),
            None,
            false,
            FailureResponseDelivery::Unspecified,
        ),
    ];
    for (primary, kind, presentation, delivery) in cases {
        let facts = primary.failure_facts();
        assert_eq!(facts.execution, kind);
        assert_eq!(facts.fallback().permits_presentation(), presentation);
        assert_eq!(facts.delivery, delivery);
        assert!(!facts.requires_recovery);
        let expected = (facts.layer, facts.diagnostic, facts.publication);
        let wrapped = ResidentActorWorkbenchError::FinalizationAfterFailure {
            primary: Box::new(primary),
            secondary: Box::new(recovery()),
        };
        let facts = wrapped.failure_facts();
        assert_eq!(facts.execution, kind);
        assert_eq!(
            (
                facts.layer,
                facts.diagnostic.clone(),
                facts.publication.clone()
            ),
            expected
        );
        assert_eq!(facts.delivery, delivery);
        assert!(facts.requires_recovery);
        assert_eq!(facts.fallback(), FailureFallback::Forbidden);
    }
    let request = crate::RequestId(71);
    let primary = ResidentActorWorkbenchError::RequestReplyRefused {
        request,
        refusal: crate::RequestReplyAdmissionError::Unavailable("exact refusal".into()),
    };
    let wrapped = ResidentActorWorkbenchError::FinalizationAfterFailure {
        primary: Box::new(primary),
        secondary: Box::new(ResidentActorWorkbenchError::InvocationCancelled(
            crate::WorkbenchCancellationCause::ExplicitCancellation,
        )),
    };
    let facts = wrapped.failure_facts();
    assert_eq!(
        facts.execution, None,
        "secondary cancellation must not replace primary kind"
    );
    assert!(
        matches!(facts.reply_refusal, Some((retained, crate::RequestReplyAdmissionError::Unavailable(ref detail))) if retained == request && detail == "exact refusal")
    );
    assert_eq!(facts.fallback(), FailureFallback::Forbidden);
    let binding = ResidentActorWorkbenchError::ActivationBindingCommitted {
        binding: tidepool_repr::SessionVarId::from_extract(72),
        source: Box::new(ResidentActorWorkbenchError::CompletedResultObservation {
            detail: "display".into(),
            recovered_bindings: vec!["retained".into()],
        }),
    };
    assert_eq!(binding.failure_facts().bindings, &["retained"]);
    assert_eq!(
        binding.failure_facts().fallback(),
        FailureFallback::Forbidden
    );
}

#[test]
fn nested_failure_history_retains_delivery_and_publication_envelope() {
    use tidepool_codegen::{
        host_fns::RuntimeError as Cause,
        machine_state::{MachineDisposition, MachineFailure},
        prepared_program::ExecutionError,
    };
    use tidepool_runtime::failclass::FailureFallback;
    use tidepool_runtime::session::{
        PreparedFailureKind, PreparedRuntimeError, SessionError, StoreError, StoreErrorKind,
        WorkbenchFailureLayer,
    };
    let native = ResidentError::Prepared(PreparedRuntimeError::Run(ExecutionError::Runtime(
        MachineFailure {
            cause: Cause::UserErrorMsg("ordinary cause".into()),
            disposition: MachineDisposition::Reusable,
        },
    )));
    let mut error = ResidentActorWorkbenchError::FinalizationAfterFailure {
        primary: Box::new(ResidentActorWorkbenchError::Delivered(
            ResidentError::TurnFinalization {
                source: Box::new(native),
                output: vec!["prior output".into()],
            },
        )),
        secondary: Box::new(ResidentActorWorkbenchError::Resident(
            ResidentError::Session(SessionError::RecoveryStore(Box::new(StoreError {
                path: "secondary".into(),
                kind: StoreErrorKind::RecoveryRequired,
                detail: "secondary cleanup".into(),
            }))),
        )),
    };
    let facts = error.failure_facts();
    assert_eq!(facts.execution, Some(PreparedFailureKind::Language));
    assert_eq!(facts.layer, Some(WorkbenchFailureLayer::Effect));
    assert_eq!(
        facts.diagnostic.unwrap().phase,
        tidepool_toolchain::failclass::Phase::Run
    );
    assert_eq!(facts.publication, ActorPublicationFailureCause::Delivered);
    assert_eq!(facts.delivery, FailureResponseDelivery::Consumed);
    assert!(facts.requires_recovery);
    assert_eq!(facts.fallback, FailureFallback::Forbidden);
    assert_eq!(error.take_finalization_output(), ["prior output"]);
    assert!(error.take_finalization_output().is_empty());
    let publication = ResidentActorWorkbenchError::PublicationSettlement {
        failure: Box::new(ActorPublicationSettlementFailure {
            outcome: Arc::new(Err(error)),
            settlement: PublicationSettlementError::ReopenAttempted,
        }),
    };
    let facts = publication.failure_facts();
    assert_eq!(facts.execution, Some(PreparedFailureKind::Language));
    assert_eq!(facts.layer, Some(WorkbenchFailureLayer::Effect));
    let diagnostic = facts.diagnostic.unwrap();
    assert_eq!(diagnostic.class, FailureClass::Infra);
    assert_eq!(
        diagnostic.phase,
        tidepool_toolchain::failclass::Phase::Install
    );
    assert_eq!(facts.publication, ActorPublicationFailureCause::Delivered);
    assert_eq!(facts.delivery, FailureResponseDelivery::Consumed);
    assert!(facts.requires_recovery);
    assert_eq!(facts.fallback, FailureFallback::Forbidden);
}

#[test]
fn worker_failure_reaches_the_actor_with_both_messages_and_its_original_class() {
    use tidepool_toolchain::diag::{DiagnosticSeverity, ExtractDiag};
    use tidepool_toolchain::failclass::CompileFailureCause;
    let failure = || {
        CompileError::WorkerFailure(
            [
                "missing original definition".into(),
                format!("{}last compiler detail", "λ".repeat(10_000)),
            ]
            .into_iter()
            .map(|message| ExtractDiag {
                span: None,
                severity: DiagnosticSeverity::Error,
                message,
            })
            .collect(),
        )
    };
    for source in [
        ResidentActorWorkbenchError::CellCheck(failure().into()),
        ResidentActorWorkbenchError::Compile(failure()),
    ] {
        let observed = source.into_kernel_behavior_error();
        assert!(
            observed.detail.contains("missing original definition"),
            "{}",
            observed.detail
        );
        assert!(observed.detail.contains("last compiler detail"));
        assert!(
            observed.detail.split_once('\n').unwrap().1.len() <= WORKBENCH_COMPILE_DIAGNOSTIC_BYTES
        );
        let retained = observed.diagnostic.unwrap();
        assert_eq!(retained.class, FailureClass::Infra);
        assert_eq!(retained.cause, Some(CompileFailureCause::WorkerFailure));
        assert_eq!(
            retained.phase,
            tidepool_toolchain::failclass::Phase::Compile
        );
        // Terminal records and model-visible text have different budgets.
        assert!(retained.message.contains("missing original definition"));
        assert!(retained.message.contains("last compiler detail"));
        assert!(retained.message.len() < 20_000);
    }
}
