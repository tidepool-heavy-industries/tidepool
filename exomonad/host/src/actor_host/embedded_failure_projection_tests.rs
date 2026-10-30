//! Bounded presentation preserves typed publication and effect outcomes.

use super::*;
use proptest::prelude::*;
use tidepool_runtime::session::{
    WorkbenchExecutionId, WorkbenchFailurePoint, WorkbenchItemReceipt, WorkbenchItemStatus,
    WorkbenchOperationDisposition as Disposition, WorkbenchOperationId, WorkbenchOperationReceipt,
    WorkbenchPublicationOutcome as Publication,
};

fn origin() -> OperationId {
    OperationId {
        origin: ConversationIdentity::Embedded {
            run: "projection-run".into(),
            actor: AgentPath("/root".into()),
            incarnation: "7".into(),
        },
        request: harness::model::RequestId("original-request".into()),
        call: harness::model::CallId("original-call".into()),
    }
}

fn receipt(index: usize, output: String, dispositions: &[Disposition]) -> WorkbenchItemReceipt {
    WorkbenchItemReceipt {
        after_tool: None,
        presentation: None,
        index,
        kind: None,
        span: None,
        source_items: Vec::new(),
        status: WorkbenchItemStatus::Stopped,
        output,
        value: Some(json!({"Left": "application refused after a completed effect"})),
        diagnostics: Vec::new(),
        failure_layer: None,
        warnings: Vec::new(),
        installed_bindings: Vec::new(),
        operations: dispositions
            .iter()
            .enumerate()
            .map(|(ordinal, disposition)| WorkbenchOperationReceipt {
                id: WorkbenchOperationId {
                    execution: WorkbenchExecutionId::from_digest([7; 16]),
                    input_unit_index: index,
                    effect_ordinal: ordinal,
                },
                effect: "record_send".into(),
                disposition: *disposition,
                display: None,
                display_publication: None,
            })
            .collect(),
        terminal_transfer: None,
    }
}

fn error(
    receipts: Vec<WorkbenchItemReceipt>,
    detail: String,
    publication: Publication,
) -> ResidentToolError {
    ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(
        exomonad_actor::KernelWorkbenchFailure {
            execution_failure_kind: None,
            actor: ActorRef::first(exomonad_actor::ActorId(7)),
            point: WorkbenchFailurePoint::InputUnit {
                index: receipts.len(),
            },
            total: receipts.len() + 1,
            receipts,
            publication: Some(publication),
            detail: detail.clone(),
            diagnostic: Some(tidepool_toolchain::failclass::classify_compile(
                &tidepool_toolchain::CompileError::ExtractFailed(detail),
            )),
        },
    ))
}

fn check_failure(failure: &ToolFailure, operation: &OperationId) {
    assert!(failure.message().len() <= TOOL_ERROR_MESSAGE_BYTE_BUDGET);
    let metadata = failure.metadata().expect("bounded recovery metadata");
    assert!(serde_json::to_vec(metadata).unwrap().len() <= 8192);
    assert_eq!(metadata["originalOperation"], json!(operation));
    assert_eq!(
        metadata["retainedEvidence"]["owner"],
        "native hosted operation settlement"
    );
    assert_eq!(
        metadata["retainedEvidence"]["inspection"],
        "ResidentToolEndpoint::retained_operation(exact ToolInvocationContext).reply()"
    );
    assert_eq!(metadata["retainedEvidence"]["modelTool"], false);
}

fn config() -> proptest::test_runner::Config {
    let mut config = proptest::test_runner::Config::default();
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(
            proptest::test_runner::FileFailurePersistence::Direct(path),
        ));
    }
    config
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn unicode_and_receipt_size_never_expand_the_model_error(
        characters in prop::collection::vec(any::<char>(), 0..4096),
        repetition in 1usize..5,
        output_repetition in 1usize..257,
        disposition in prop_oneof![
            Just(Disposition::Prepared), Just(Disposition::Read), Just(Disposition::Staged),
            Just(Disposition::Committed), Just(Disposition::Rejected), Just(Disposition::Unknown),
        ],
        depth in 0usize..20,
        has_receipt in any::<bool>(),
    ) {
        let detail: String = characters.into_iter().collect();
        let mut item = receipt(0, "receipt payload must not be formatted into the message".repeat(output_repetition), &[disposition]);
        let mut value = json!({"Left": "application failed"});
        for _ in 0..depth { value = json!({"diagnostic": value}); }
        item.value = Some(value);
        let operation = origin();
        let receipts = if has_receipt { vec![item] } else { Vec::new() };
        let error = error(receipts, detail.repeat(repetition), Publication::NotPublished {
            reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
        });
        let raw_bytes = bounded_tool_error_message(&error, Some(&operation)).len();
        let failure = provider_tool_error(error, Some(&operation)).into_tool_failure();
        if failure.message().len() > TOOL_ERROR_MESSAGE_BYTE_BUDGET {
            eprintln!("message budget witness: has_receipt={has_receipt} raw_bytes={raw_bytes} projected_bytes={} detail_bytes={} repetition={repetition}", failure.message().len(), detail.len());
        }
        check_failure(&failure, &operation);
        let metadata = failure.metadata().unwrap();
        prop_assert_eq!(&metadata["class"], &json!("version-skew"));
        prop_assert_eq!(&metadata["phase"], &json!("compile"));
        prop_assert_eq!(&metadata["cause"]["kind"], &json!("extractor_contract"));
        if has_receipt {
            prop_assert_eq!(&metadata["items"][0]["operations"][0]["disposition"], &json!(disposition));
        } else {
            prop_assert_eq!(&metadata["items"], &json!([]));
        }
        prop_assert_eq!(&metadata["publication"]["status"], &json!("notPublished"));
    }
}

#[test]
fn saturated_compile_failure_messages_obey_the_final_provider_budget() {
    let operation = origin();
    let mut lengths = Vec::new();
    for has_receipt in [false, true] {
        let receipts = if has_receipt {
            vec![receipt(
                0,
                "retained output".into(),
                &[Disposition::Committed],
            )]
        } else {
            Vec::new()
        };
        let error = error(
            receipts,
            "λ".repeat(10000),
            Publication::NotPublished {
                reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
            },
        );
        let raw = bounded_tool_error_message(&error, Some(&operation));
        let projected = provider_tool_error(error, Some(&operation)).into_tool_failure();
        eprintln!(
            "saturated provider budget: has_receipt={has_receipt} raw_bytes={} projected_bytes={}",
            raw.len(),
            projected.message().len()
        );
        lengths.push(projected.message().len());
        assert_eq!(projected.metadata().unwrap()["class"], "version-skew");
    }
    assert!(
        lengths
            .iter()
            .all(|length| *length <= TOOL_ERROR_MESSAGE_BYTE_BUDGET),
        "projected bytes={lengths:?}"
    );
}

#[test]
fn many_operations_and_diagnostics_keep_recovery_and_distinct_effect_outcomes() {
    let dispositions = [
        Disposition::Prepared,
        Disposition::Read,
        Disposition::Staged,
        Disposition::Committed,
        Disposition::Rejected,
        Disposition::Unknown,
    ]
    .repeat(32);
    let receipts = (0..32)
        .map(|index| receipt(index, "large retained output".repeat(2048), &dispositions))
        .collect();
    let operation = origin();
    let failure = provider_tool_error(
        error(
            receipts,
            "λ".repeat(8192),
            Publication::RecoveryRequired {
                detail: "publication detail".repeat(1000),
            },
        ),
        Some(&operation),
    )
    .into_tool_failure();
    check_failure(&failure, &operation);
    let metadata = failure.metadata().unwrap();
    assert_eq!(metadata["publication"]["status"], "recoveryRequired");
    assert!(metadata["publication"].get("bindingsOmitted").is_none());
    assert!(metadata["publication"].get("bindings").is_none());
    assert_eq!(metadata["itemsOmitted"], 32);
    assert_eq!(metadata["diagnosticOmitted"], true);
    assert_eq!(metadata["class"], "version-skew");
    assert_eq!(metadata["phase"], "compile");
    assert_eq!(metadata["applicationValuesOmitted"], true);
    for disposition in [
        "prepared",
        "read",
        "staged",
        "committed",
        "rejected",
        "unknown",
    ] {
        assert_eq!(metadata["operationOutcomes"][disposition], 1024);
    }
    assert!(failure
        .message()
        .contains("database commit outcome requires authenticated recovery"));
}

#[test]
fn committed_effect_does_not_erase_an_application_left_or_failure() {
    let operation = origin();
    let failure = provider_tool_error(
        error(
            vec![receipt(
                0,
                "Left application-failed".into(),
                &[Disposition::Committed],
            )],
            "later notebook unit failed".into(),
            Publication::Published {
                bindings: vec!["earlierBinding".into()],
            },
        ),
        Some(&operation),
    )
    .into_tool_failure();
    check_failure(&failure, &operation);
    let metadata = failure.metadata().unwrap();
    assert_eq!(metadata["publication"]["status"], "published");
    assert_eq!(
        metadata["items"][0]["operations"][0]["disposition"],
        "committed"
    );
    assert_eq!(
        metadata["items"][0]["value"]["Left"],
        "application refused after a completed effect"
    );
    assert!(failure.message().contains("later notebook unit failed"));
    assert!(failure.output_value().get("error").is_some());
}

#[test]
fn deeply_nested_receipt_value_is_reduced_without_losing_effect_identity() {
    let mut item = receipt(0, "prefix effect completed".into(), &[Disposition::Unknown]);
    let mut value = json!("diagnostic leaf");
    for _ in 0..32 {
        value = json!({"diagnostic": value});
    }
    item.value = Some(value);
    let operation = origin();
    let failure = provider_tool_error(
        error(
            vec![item],
            "observation failed".into(),
            Publication::Rejected {
                detail: "public bindings rejected".into(),
            },
        ),
        Some(&operation),
    )
    .into_tool_failure();
    check_failure(&failure, &operation);
    let metadata = failure.metadata().unwrap();
    assert_eq!(metadata["itemsReduced"], true);
    assert_eq!(
        metadata["items"][0]["operations"][0]["id"]["effectOrdinal"],
        0
    );
    assert_eq!(
        metadata["items"][0]["operations"][0]["disposition"],
        "unknown"
    );
    assert_eq!(metadata["class"], "version-skew");
    assert_eq!(metadata["publication"]["status"], "rejected");
}

#[test]
fn oversized_original_identity_is_explicitly_omitted_with_the_native_inspection_reference() {
    let mut operation = origin();
    operation.request.0 = "λ".repeat(8192);
    let failure = provider_tool_error(
        error(
            Vec::new(),
            "admission failed".into(),
            Publication::NotPublished {
                reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Rejected,
            },
        ),
        Some(&operation),
    )
    .into_tool_failure();
    assert!(failure.message().len() <= TOOL_ERROR_MESSAGE_BYTE_BUDGET);
    assert!(failure.message().contains("admission failed"));
    let metadata = failure.metadata().expect("recovery fields must still fit");
    assert_eq!(metadata["originalOperationOmitted"], true);
    assert!(metadata.get("originalOperation").is_none());
    assert_eq!(
        metadata["retainedEvidence"]["inspection"],
        FAILURE_INSPECTION
    );
    assert_eq!(metadata["publication"]["reason"], "rejected");
}

#[test]
fn unconfirmed_cancellation_keeps_its_kind_and_bounds_retained_error_output() {
    let operation = origin();
    let canonical = super::super::embedded_policy::encode_native_result(
        exomonad_actor::ResidentToolResponse::Value(
            json!({"application":"already returned","semantic":"λ".repeat(50000)}),
        ),
        super::super::embedded_policy::native_original(&operation).unwrap(),
    )
    .unwrap();
    let output = native_terminal_output(
        Ok(canonical.clone()),
        Err(error(
            vec![receipt(
                0,
                "retained prefix payload".repeat(2048),
                &[Disposition::Committed],
            )],
            "native cleanup remains unconfirmed".into(),
            Publication::Published {
                bindings: vec!["completedBinding".into()],
            },
        )),
        Some(&operation),
    );
    let JobOutput::CancellationUnconfirmed(message) = output else {
        panic!("projection must preserve unconfirmed cancellation");
    };
    assert_eq!(
        message.result_receipt(),
        Some(&canonical),
        "cleanup uncertainty must retain the completed value"
    );
    assert_eq!(
        message.metadata().unwrap()["originalOperation"],
        json!(operation)
    );
    assert_eq!(
        message.metadata().unwrap()["cause"]["kind"],
        "extractor_contract"
    );
    let message = message.message();
    assert!(message.len() <= TOOL_ERROR_MESSAGE_BYTE_BUDGET);
    assert!(message.contains("native cleanup remains unconfirmed"));
    assert!(!message.contains("Original operation:"));
    assert!(message.contains("bindings were published"));
    assert!(!message.contains("retained prefix payload"));
}

fn without_publication(mut error: ResidentToolError) -> ResidentToolError {
    let ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(
        ref mut failure,
    )) = error
    else {
        unreachable!()
    };
    failure.publication = None;
    error
}

fn recorded_failure(
    output: &JobOutput,
    operation: &OperationId,
) -> harness::store::RecordedToolOutput {
    let terminal = harness::store::TerminalOutcome::from(output);
    harness::store::RecordedToolOutput {
        item: harness::item::Item::tool_output(
            &operation.call,
            harness::item::ToolKind::Function,
            output,
        ),
        terminal,
        output_format: native_output_format(output),
    }
}

#[test]
fn valueless_native_failure_evidence_survives_recording_and_exact_decoding() {
    let operation = origin();
    let mut committed = receipt(0, "effect completed".into(), &[Disposition::Committed]);
    committed.value = None;
    let mut unknown = receipt(0, "effect unresolved".into(), &[Disposition::Unknown]);
    unknown.value = None;
    let mut binding = receipt(0, "binding installed".into(), &[]);
    binding.value = None;
    binding.installed_bindings = vec!["installedValue".into()];
    let mut stopped = receipt(0, "unit stopped before returning a value".into(), &[]);
    stopped.value = None;
    for item in [committed, unknown, binding, stopped] {
        let expected = serde_json::to_value(&item).unwrap();
        let failure = provider_tool_error(
            without_publication(error(
                vec![item],
                "later failure".into(),
                Publication::NotPublished {
                    reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
                },
            )),
            Some(&operation),
        )
        .into_tool_failure();
        check_failure(&failure, &operation);
        let canonical = failure
            .result_receipt()
            .expect("typed receipt must retain native format");
        assert_eq!(canonical["nativeResult"]["body"]["items"][0], expected);
        let output = JobOutput::Completed(Err(failure));
        let recorded = recorded_failure(&output, &operation);
        assert_eq!(
            recorded.output_format,
            harness::provider::OutputFormat::NativeReceiptV1
        );
        assert!(
            super::super::embedded_policy::project_retained_result(&recorded, &operation)
                .unwrap()
                .is_some()
        );
        let mut other = operation.clone();
        other.call.0.push_str("-other");
        assert!(super::super::embedded_policy::project_retained_result(&recorded, &other).is_err());
    }
}

#[test]
fn publication_only_is_native_but_empty_or_unowned_failures_are_opaque() {
    let operation = origin();
    for publication in [
        Publication::NotPublished {
            reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
        },
        Publication::Published {
            bindings: vec!["publishedValue".into()],
        },
        Publication::Rejected {
            detail: "rejected".into(),
        },
        Publication::RecoveryRequired {
            detail: "uncertain".into(),
        },
    ] {
        let failure = provider_tool_error(
            error(vec![], "publication failure".into(), publication.clone()),
            Some(&operation),
        )
        .into_tool_failure();
        check_failure(&failure, &operation);
        let output = JobOutput::Completed(Err(failure));
        let recorded = recorded_failure(&output, &operation);
        assert_eq!(
            recorded.output_format,
            harness::provider::OutputFormat::NativeReceiptV1
        );
        assert!(
            super::super::embedded_policy::project_retained_result(&recorded, &operation)
                .unwrap()
                .is_some()
        );
        let mut foreign = operation.clone();
        foreign.origin = ConversationIdentity::Standalone {
            store: "foreign-store".into(),
            actor: AgentPath("/root".into()),
        };
        for original in [None, Some(&foreign)] {
            let unowned = provider_tool_error(
                error(vec![], "unowned".into(), publication.clone()),
                original,
            )
            .into_tool_failure();
            let output = JobOutput::Completed(Err(unowned));
            assert_eq!(
                native_output_format(&output),
                harness::provider::OutputFormat::LegacyOpaque
            );
        }
    }
    let empty = without_publication(error(
        vec![],
        "no execution evidence".into(),
        Publication::NotPublished {
            reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
        },
    ));
    let output = JobOutput::Completed(Err(
        provider_tool_error(empty, Some(&operation)).into_tool_failure()
    ));
    let recorded = recorded_failure(&output, &operation);
    assert_eq!(
        recorded.output_format,
        harness::provider::OutputFormat::LegacyOpaque
    );
    assert!(
        super::super::embedded_policy::project_retained_result(&recorded, &operation)
            .unwrap()
            .is_none()
    );
}

#[test]
fn unconfirmed_cancellation_preserves_valueless_native_failure() {
    let operation = origin();
    let mut item = receipt(0, "prefix".into(), &[Disposition::Unknown]);
    item.value = None;
    let failure = provider_tool_error(
        without_publication(error(
            vec![item],
            "operation outcome uncertain".into(),
            Publication::NotPublished {
                reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Cancelled,
            },
        )),
        Some(&operation),
    )
    .into_tool_failure();
    let canonical = failure
        .result_receipt()
        .cloned()
        .expect("native effect evidence");
    let output = native_terminal_output(
        Err(failure),
        Err(ResidentToolError::Unavailable("cleanup unconfirmed".into())),
        Some(&operation),
    );
    let JobOutput::CancellationUnconfirmed(ref failure) = output else {
        panic!("lost cancellation kind")
    };
    check_failure(failure, &operation);
    assert_eq!(failure.result_receipt(), Some(&canonical));
    let recorded = recorded_failure(&output, &operation);
    assert_eq!(
        recorded.output_format,
        harness::provider::OutputFormat::NativeReceiptV1
    );
    assert!(
        super::super::embedded_policy::project_retained_result(&recorded, &operation)
            .unwrap()
            .is_some()
    );
}

#[test]
fn primary_close_and_cancellation_survive_every_receipt_projection() {
    use tidepool_extract_cmd::{
        CompilerTransactionClose, CompilerTransactionCloseEvidence, CompilerTransactionCloseReason,
        CompilerTransactionRetirement,
    };
    let operation = origin();
    for (items, output_bytes, operations) in [(1, 0, 1), (1, 10_000, 1), (20, 10_000, 20)] {
        let receipts = (0..items)
            .map(|index| {
                receipt(
                    index,
                    "x".repeat(output_bytes),
                    &vec![Disposition::Committed; operations],
                )
            })
            .collect();
        let mut error = error(
            receipts,
            "primary λ refusal".into(),
            Publication::NotPublished {
                reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
            },
        );
        let ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(
            failure,
        )) = &mut error
        else {
            unreachable!()
        };
        let diagnostic = failure.diagnostic.as_mut().unwrap();
        diagnostic.message = "primary λ refusal".into();
        let close = CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence::new(
            CompilerTransactionCloseReason::FailedRequest,
            CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
        ));
        diagnostic.compiler_close = Some(close.diagnostic());
        let ResidentToolError::Invocation(source) = error else {
            unreachable!()
        };
        let error = ResidentToolError::Invocation(
            exomonad_actor::KernelInvocationFailure::WithCancellation {
                source: Box::new(source),
                cause: exomonad_actor::WorkbenchCancellationCause::DeliveredInput,
            },
        );
        let failure = provider_tool_error(error, Some(&operation)).into_tool_failure();
        check_failure(&failure, &operation);
        assert!(failure.message().contains("primary λ refusal"));
        assert!(!failure.message().contains("Original operation:"));
        let metadata = failure.metadata().unwrap();
        assert_eq!(metadata["cause"]["kind"], "extractor_contract");
        assert_eq!(metadata["compilerClose"]["kind"], "unconfirmed");
        assert_eq!(metadata["compilerClose"]["resources_retired"], false);
        assert_eq!(metadata["cancellationCause"], "delivered_input");
        assert_eq!(metadata["publication"]["status"], "notPublished");
        if items == 20 {
            assert_eq!(metadata["itemsOmitted"], 20);
            assert!(metadata.get("items").is_none());
        } else if output_bytes > 0 {
            assert_eq!(metadata["itemsReduced"], true);
        } else {
            assert!(metadata.get("itemsReduced").is_none());
        }
    }
}

#[test]
fn oversized_primary_details_keep_category_and_close_without_guessing_cancellation() {
    use tidepool_toolchain::failclass::CompileFailureCause;
    let mut operation = origin();
    operation.request = harness::model::RequestId("unbounded".repeat(4096));
    let mut error = error(
        vec![],
        "refusal".into(),
        Publication::Published {
            bindings: vec!["large".repeat(4096)],
        },
    );
    let ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(failure)) =
        &mut error
    else {
        unreachable!()
    };
    let diagnostic = failure.diagnostic.as_mut().unwrap();
    diagnostic.cause = Some(CompileFailureCause::IncompleteOriginalExecution {
        target: tidepool_toolchain::declaration_join::ExactModuleIdentity {
            unit: "unit".into(),
            module: "Module".repeat(4096),
        },
        missing_owners: Vec::new(),
    });
    diagnostic.compiler_close =
        Some(tidepool_extract_cmd::CompilerTransactionClose::Clean.diagnostic());
    diagnostic.message = "λ".repeat(10_000);
    let failure = provider_tool_error(error, Some(&operation)).into_tool_failure();
    assert!(failure.message().len() <= TOOL_ERROR_MESSAGE_BYTE_BUDGET);
    let metadata = failure
        .metadata()
        .expect("mandatory diagnostic survives omitted optional data");
    assert_eq!(metadata["cause"]["kind"], "incomplete_original_execution");
    assert_eq!(metadata["cause"]["detailOmitted"], true);
    assert_eq!(metadata["compilerClose"]["kind"], "clean");
    assert_eq!(metadata["originalOperationOmitted"], true);
    assert!(metadata.get("cancellationCause").is_none());
    assert_eq!(metadata["publication"]["status"], "published");
}

#[test]
fn combined_escaped_details_cannot_evict_the_mandatory_failure_core() {
    use tidepool_extract_cmd::*;
    use tidepool_toolchain::failclass::CompileFailureCause;
    for io_kind in ["Interrupted".to_owned(), "\0".repeat(5000)] {
        let operation = origin();
        let mut error = error(
            (0..20)
                .map(|index| {
                    receipt(
                        index,
                        "output".repeat(2000),
                        &vec![Disposition::Committed; 20],
                    )
                })
                .collect(),
            "primary refusal".into(),
            Publication::RecoveryRequired {
                detail: "\0".repeat(512),
            },
        );
        let ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(
            failure,
        )) = &mut error
        else {
            unreachable!()
        };
        let diagnostic = failure.diagnostic.as_mut().unwrap();
        diagnostic.cause = Some(CompileFailureCause::IncompleteOriginalExecution {
            target: tidepool_toolchain::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: "M".repeat(3800),
            },
            missing_owners: Vec::new(),
        });
        let io = CompilerIoDiagnostic {
            kind: io_kind.clone(),
            raw_os_error: Some(4),
        };
        diagnostic.compiler_close = Some(CompilerCloseDiagnostic {
            kind: CompilerCloseKind::Retired,
            resources_retired: true,
            reason: Some(CompilerCloseReasonDiagnostic::FailedRequest),
            retirement: Some(CompilerRetirementDiagnostic::DaemonObserved {
                epoch: [255; 32],
                admission_id: u64::MAX,
                worker_slot: u32::MAX,
                worker: CompilerWorkerDiagnostic::Reaped {
                    exit_code: None,
                    signal: Some(9),
                },
                termination_error: Some(io.clone()),
                failure: io,
            }),
            earlier_closes: usize::MAX,
            earlier_unconfirmed: 0,
        });
        let ResidentToolError::Invocation(source) = error else {
            unreachable!()
        };
        let failure = provider_tool_error(
            ResidentToolError::Invocation(
                exomonad_actor::KernelInvocationFailure::WithCancellation {
                    source: Box::new(source),
                    cause: exomonad_actor::WorkbenchCancellationCause::Unknown,
                },
            ),
            Some(&operation),
        )
        .into_tool_failure();
        check_failure(&failure, &operation);
        let metadata = failure.metadata().unwrap();
        assert_eq!(metadata["cause"]["kind"], "incomplete_original_execution");
        assert_eq!(
            metadata["cause"]["target"]["module"]
                .as_str()
                .unwrap()
                .len(),
            3800
        );
        assert_eq!(metadata["compilerClose"]["kind"], "retired");
        assert_eq!(metadata["compilerClose"]["resources_retired"], true);
        assert_eq!(
            metadata["compilerClose"]["reason"]["kind"],
            "failed_request"
        );
        assert_eq!(metadata["cancellationCause"], "unknown");
        assert_eq!(metadata["publication"]["status"], "recoveryRequired");
        assert_eq!(metadata["publication"]["detailOmitted"], true);
        assert_eq!(metadata["itemsOmitted"], 20);
        assert_eq!(
            metadata["compilerClose"]["detailOmitted"]
                .as_bool()
                .unwrap_or(false),
            io_kind.len() > 100
        );
    }
}

#[test]
fn failure_trace_uses_the_same_core_and_exact_correlation_without_private_detail() {
    #[derive(Clone)]
    struct Writer(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let writer = Writer(Arc::clone(&bytes));
    let subscriber = tracing_subscriber::fmt()
        .json()
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    let operation = origin();
    tracing::subscriber::with_default(subscriber, || {
        let failure = provider_tool_error(
            error(
                Vec::new(),
                "PRIVATE_SOURCE_SECRET".into(),
                Publication::NotPublished {
                    reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
                },
            ),
            Some(&operation),
        )
        .into_tool_failure();
        assert_eq!(
            failure.metadata().unwrap()["cause"]["kind"],
            "extractor_contract"
        );
    });
    let bytes = bytes.lock().unwrap();
    let event: Value = serde_json::from_slice(&bytes).unwrap();
    let fields = &event["fields"];
    assert_eq!(fields["failure_schema"], 1);
    assert_eq!(fields["observation_stage"], "provider_failure_projection");
    assert_eq!(fields["request_id"], "original-request");
    assert_eq!(fields["call_id"], "original-call");
    assert_eq!(fields["run_id"], "projection-run");
    assert_eq!(fields["cause_kind"], "extractor_contract");
    assert_eq!(fields["failure_class"], "version-skew");
    assert!(fields.get("cancellation_cause").is_none());
    assert!(!std::str::from_utf8(&bytes)
        .unwrap()
        .contains("PRIVATE_SOURCE_SECRET"));
}

#[test]
fn native_conflict_evidence_survives_wrapper_depth_and_receipt_overflow() {
    use tidepool_toolchain::artifact_inventory::{
        ArtifactBinding, ArtifactId, ArtifactInventoryFailure, ArtifactSelectionId,
        NativeOccurrenceConflict, NativeOccurrenceConflictSite, NativeOccurrenceOrigin,
        NativeOccurrenceWitness, NativeSlotDifference, NativeSlotEvidence,
    };
    use tidepool_toolchain::failclass::{CompileFailureCause, NativeDemandExecutionCause};
    use tidepool_toolchain::linked_native::NativeOccurrenceId;
    let package = NativeOccurrenceId::Package {
        stage_id: [255; 32],
        occurrence: u32::MAX,
    };
    let witness = NativeOccurrenceWitness {
        origin: NativeOccurrenceOrigin::CurrentPackage {
            occurrence: u32::MAX,
        },
        code: [255; 32],
        slots: u64::MAX,
    };
    let conflict = NativeOccurrenceConflict {
        site: NativeOccurrenceConflictSite::SelectedHomeHistory,
        occurrence: package,
        manifest_stage: [254; 32],
        producer: [253; 32],
        profile: [252; 32],
        existing: witness.clone(),
        incoming: witness,
        first_slot_difference: NativeSlotDifference::At {
            index: u64::MAX,
            existing: NativeSlotEvidence::Code {
                occurrence: package,
                value: u32::MAX,
            },
            incoming: NativeSlotEvidence::Retained {
                binding: ArtifactBinding {
                    artifact: ArtifactId([251; 32]),
                    selection: ArtifactSelectionId([250; 32]),
                },
                generation: u64::MAX,
                type_artifact: Some([249; 32]),
                identity_sha256: [248; 32],
            },
        },
    };
    let expected = json!(conflict.compact_evidence());
    for wrappers in 0..=3 {
        let mut cause = CompileFailureCause::ArtifactInventory {
            failure: ArtifactInventoryFailure::NativeOccurrenceConflict {
                conflict: Box::new(conflict.clone()),
            },
            native_refusal: None,
        };
        for _ in 0..wrappers {
            cause = CompileFailureCause::NativeDemandRefused {
                semantic: Box::new(cause),
                execution: NativeDemandExecutionCause::Received { success: false },
            };
        }
        let operation = origin();
        let mut error = error(
            (0..20)
                .map(|index| {
                    receipt(
                        index,
                        "large output".repeat(2000),
                        &vec![Disposition::Committed; 20],
                    )
                })
                .collect(),
            "native occurrence conflict".into(),
            Publication::RecoveryRequired {
                detail: "\0".repeat(512),
            },
        );
        let ResidentToolError::Invocation(exomonad_actor::KernelInvocationFailure::Workbench(
            failure,
        )) = &mut error
        else {
            unreachable!()
        };
        let diagnostic = failure.diagnostic.as_mut().unwrap();
        diagnostic.cause = Some(cause);
        diagnostic.compiler_close =
            Some(tidepool_extract_cmd::CompilerTransactionClose::Clean.diagnostic());
        let failure = provider_tool_error(error, Some(&operation)).into_tool_failure();
        check_failure(&failure, &operation);
        let metadata = failure.metadata().unwrap();
        assert_eq!(metadata["nativeConflict"], expected);
        assert_eq!(metadata["class"], "version-skew");
        assert_eq!(metadata["phase"], "compile");
        assert_eq!(metadata["compilerClose"]["kind"], "clean");
        assert_eq!(metadata["itemsOmitted"], 20);
        assert!(metadata.get("items").is_none());
        if wrappers > 0 {
            assert_eq!(metadata["nativeDemandExecution"]["success"], false);
        }
    }
}
