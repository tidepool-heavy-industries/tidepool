use super::*;

fn operation(request: &str, actor: &str) -> OperationId {
    OperationId {
        origin: ConversationIdentity::Embedded {
            run: "run".into(),
            actor: AgentPath(actor.into()),
            incarnation: "incarnation".into(),
        },
        request: RequestId(request.into()),
        call: CallId("reused-call".into()),
    }
}

fn dispatched(operation: &OperationId, execution: &str) {
    tracing::info!(target: "exomonad_actor::resident_tools", turn_id = %operation.request.0, context_call_id = %operation.call.0,
        execution = %execution, "workbench cell dispatched to its actor");
}

fn identified(admission_id: u64, request_ordinal: u64) {
    tracing::info!(target: "tidepool_extract_cmd::endpoint",
        daemon_epoch = %"a".repeat(64), admission_id, request_ordinal,
        compile_request = "0123456789abcdef", transport = "daemon",
        "compiler request identified");
}

fn preflight(elapsed_ms: u64) {
    tracing::info!(target:"tidepool_extract_cmd::daemon", phase="compiler_preflight",
        elapsed_ms, "compiler phase finished");
}

fn admitted(elapsed_ms: u64) {
    tracing::info!(target:"tidepool_extract_cmd::endpoint", phase="compiler_transaction_admission",
        transport="daemon", elapsed_ms, "compiler transaction admitted");
}

fn invocation(admission_id: u64, request_ordinal: u64) -> CompilerInvocation {
    CompilerInvocation {
        daemon_epoch: "a".repeat(64),
        admission_id,
        request_ordinal,
        compile_request: "0123456789abcdef".into(),
    }
}

#[test]
fn preparation_classification_requires_the_exact_opt_in_value() {
    assert!(!preparation_opt_in_value(None));
    assert!(preparation_opt_in_value(Some("1")));
    assert!(std::panic::catch_unwind(|| preparation_opt_in_value(Some("true"))).is_err());
}

fn request_row(request: &CompilerInvocation, message: &str, workload: &str) -> Value {
    let mut fields = serde_json::to_value(request).unwrap();
    fields["message"] = json!(message);
    fields["compiler_workload"] = json!(workload);
    fields["daemon_pid"] = json!(123);
    fields["transport"] = json!("daemon");
    fields["exit_code"] = json!(0);
    fields["worker_pid"] = json!(456);
    fields["worker"] = json!(1);
    fields["worker_lane"] = json!(0);
    fields["compiler_jobs"] = json!(2);
    fields["compiler_capabilities"] = json!(3);
    fields["served"] = json!(2);
    fields["elapsed_ms"] = json!(17);
    fields["followed_rotation"] = json!(false);
    fields
}

fn trace_with_rows(rows: &[Value]) -> (tempfile::NamedTempFile, DaemonTrace) {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut text = String::new();
    for row in rows {
        text.push_str(&serde_json::to_string(&json!({"fields": row})).unwrap());
        text.push('\n');
    }
    std::fs::write(file.path(), text).unwrap();
    let mut trace = DaemonTrace::open(file.path());
    trace.completion_timeout = std::time::Duration::from_millis(20);
    (file, trace)
}

fn append_rows(file: &tempfile::NamedTempFile, rows: &[Value]) {
    use std::io::Write;
    let mut output = std::fs::OpenOptions::new()
        .append(true)
        .open(file.path())
        .unwrap();
    for row in rows {
        writeln!(
            output,
            "{}",
            serde_json::to_string(&json!({"fields": row})).unwrap()
        )
        .unwrap();
    }
}

#[test]
fn compiler_attribution_keeps_interleaved_duplicate_content_invocations_exact() {
    let clients = ClientRequests::default();
    let first = operation("request-one", "/root/first");
    let second = operation("request-two", "/root/second");
    clients.issue(&first);
    clients.issue(&second);
    tracing::subscriber::with_default(clients.subscriber(false), || {
        dispatched(&first, "execution-one");
        dispatched(&second, "execution-two");
        let first_cell = tracing::info_span!(target: "exomonad_actor::resident_actor", "cell", execution = "execution-one");
        let second_cell = tracing::info_span!(target: "exomonad_actor::resident_actor", "cell", execution = "execution-two");
        second_cell.in_scope(|| identified(8, 1));
        first_cell.in_scope(|| identified(7, 1));
        second_cell.in_scope(|| identified(8, 2));
    });
    assert_eq!(clients.requests(&first), [invocation(7, 1)]);
    assert_eq!(
        clients.requests(&second),
        [invocation(8, 1), invocation(8, 2)]
    );
    assert_eq!(clients.0.lock().owners.len(), 3);
}

#[test]
fn compiler_attribution_requires_the_endpoint_identified_event_in_an_actual_cell() {
    let clients = ClientRequests::default();
    let operation = operation("request", "/root");
    clients.issue(&operation);
    tracing::subscriber::with_default(clients.subscriber(false), || {
        dispatched(&operation, "execution");
        identified(1, 1); // No active cell cannot acquire operation ownership.
        let cell = tracing::info_span!(target: "exomonad_actor::resident_actor", "cell", execution = "execution");
        cell.in_scope(|| {
            let digest = tracing::info_span!(target: "tidepool_extract_cmd::endpoint",
                "compile_request", compile_request = "0123456789abcdef");
            digest.in_scope(|| {
                tracing::info!(target: "other", daemon_epoch = %"a".repeat(64),
                    admission_id = 1_u64, request_ordinal = 1_u64,
                    compile_request = "0123456789abcdef", transport = "daemon",
                    "compiler request identified");
                tracing::info!(target: "tidepool_extract_cmd::endpoint", daemon_epoch = %"a".repeat(64),
                    admission_id = 1_u64, request_ordinal = 1_u64,
                    compile_request = "0123456789abcdef", transport = "direct",
                    "compiler request identified");
            });
        });
        assert!(clients.requests(&operation).is_empty());
        cell.in_scope(|| identified(1, 1));
    });
    assert_eq!(clients.requests(&operation), [invocation(1, 1)]);
}

#[test]
fn compiler_attribution_refuses_cross_operation_reuse_without_changing_the_owner() {
    let clients = ClientRequests::default();
    let first = operation("request-one", "/root/first");
    let second = operation("request-two", "/root/second");
    clients.issue(&first);
    clients.issue(&second);
    tracing::subscriber::with_default(clients.subscriber(false), || {
        dispatched(&first, "execution-one");
        dispatched(&second, "execution-two");
        let first_cell = tracing::info_span!(target: "exomonad_actor::resident_actor", "cell", execution = "execution-one");
        let second_cell = tracing::info_span!(target: "exomonad_actor::resident_actor", "cell", execution = "execution-two");
        first_cell.in_scope(|| identified(7, 1));
        for cell in [&second_cell, &first_cell] {
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                cell.in_scope(|| identified(7, 1));
            }))
            .is_err());
            assert_eq!(clients.requests(&first), [invocation(7, 1)]);
            assert!(clients.requests(&second).is_empty());
            assert_eq!(clients.0.lock().owners[&invocation(7, 1).key()], first);
        }
    });
}

#[tokio::test]
async fn compiler_completion_joins_duplicate_content_by_exact_invocation() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let first = invocation(7, 1);
    let second = invocation(8, 1);
    let rows = [
        (&second, "compiler request started"),
        (&first, "compiler request started"),
        (&first, "compiler request finished"),
        (&second, "compiler request finished"),
    ];
    let mut text = String::new();
    for (request, message) in rows {
        let fields = request_row(request, message, "foreground");
        text.push_str(&serde_json::to_string(&json!({"fields": fields})).unwrap());
        text.push('\n');
    }
    std::fs::write(file.path(), text).unwrap();
    let mut trace = DaemonTrace::open(file.path());
    let finished = trace
        .completion(
            &BTreeSet::from([first.clone(), second.clone()]),
            &"a".repeat(64),
            &json!(123),
            false,
        )
        .await;
    assert_eq!(finished.len(), 2);
    assert_eq!(
        finished
            .iter()
            .map(CompilerInvocation::from_trace)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([first, second])
    );
}

#[tokio::test]
async fn measured_trace_opt_in_separates_qualified_preparation_from_cell_requests() {
    let foreground = invocation(7, 1);
    let preparation = invocation(8, 1);
    let rows = [
        request_row(&preparation, "compiler request started", "preparation"),
        request_row(&foreground, "compiler request started", "foreground"),
        request_row(&preparation, "compiler request finished", "preparation"),
        request_row(&foreground, "compiler request finished", "foreground"),
    ];
    let (_file, mut trace) = trace_with_rows(&rows);
    let evidence = trace
        .completion_with_preparation(
            &BTreeSet::from([foreground.clone()]),
            &"a".repeat(64),
            &json!(123),
            true,
            Some(0),
            true,
        )
        .await;
    assert_eq!(
        evidence
            .foreground
            .iter()
            .map(CompilerInvocation::from_trace)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([foreground])
    );
    assert_eq!(evidence.preparation_background.len(), 1);
    let background = &evidence.preparation_background[0];
    assert_eq!(background.invocation, preparation);
    assert_eq!(background.started["message"], "compiler request started");
    assert_eq!(background.finished["message"], "compiler request finished");
    assert_eq!(background.finished["worker_pid"], 456);
    assert_eq!(background.report()["service_evidence"]["worker_lane"], 0);
}

#[test]
fn preparation_refusal_controls_preserve_default_and_reject_foreign_classes() {
    let expected = invocation(7, 1);
    let preparation = invocation(8, 1);
    let foreground = invocation(9, 1);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for (mut rows, allow_background) in [
        (
            vec![request_row(
                &preparation,
                "compiler request started",
                "preparation",
            )],
            false,
        ),
        (
            vec![request_row(
                &preparation,
                "compiler request started",
                "mystery",
            )],
            true,
        ),
        (
            vec![request_row(
                &foreground,
                "compiler request started",
                "foreground",
            )],
            true,
        ),
        (
            vec![
                request_row(&preparation, "compiler request started", "preparation"),
                {
                    let mut terminal =
                        request_row(&preparation, "compiler request finished", "preparation");
                    terminal["exit_code"] = json!(1);
                    terminal
                },
            ],
            true,
        ),
        (
            vec![request_row(
                &preparation,
                "compiler request abandoned by client",
                "preparation",
            )],
            true,
        ),
        (
            vec![request_row(
                &preparation,
                "compiler request failed",
                "preparation",
            )],
            true,
        ),
        (
            vec![
                request_row(&preparation, "compiler request started", "preparation"),
                {
                    let mut terminal =
                        request_row(&preparation, "compiler request finished", "preparation");
                    terminal["daemon_epoch"] = json!("b".repeat(64));
                    terminal
                },
            ],
            true,
        ),
        (
            vec![
                request_row(&preparation, "compiler request started", "preparation"),
                {
                    let mut terminal =
                        request_row(&preparation, "compiler request finished", "preparation");
                    terminal["compiler_jobs"] = json!(0);
                    terminal
                },
            ],
            true,
        ),
        (
            vec![
                request_row(&preparation, "compiler request started", "preparation"),
                {
                    let mut terminal =
                        request_row(&preparation, "compiler request finished", "preparation");
                    terminal["worker"] = json!(2);
                    terminal
                },
            ],
            true,
        ),
        (
            vec![
                request_row(&preparation, "compiler request started", "preparation"),
                {
                    let mut terminal =
                        request_row(&preparation, "compiler request finished", "preparation");
                    terminal["worker_lane"] = json!(1);
                    terminal
                },
            ],
            true,
        ),
    ] {
        // Keep a valid foreground completion so a timeout cannot mask a missed refusal.
        rows.push(request_row(
            &expected,
            "compiler request started",
            "foreground",
        ));
        rows.push(request_row(
            &expected,
            "compiler request finished",
            "foreground",
        ));
        let (_file, mut trace) = trace_with_rows(&rows);
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if allow_background {
                runtime.block_on(trace.completion_with_preparation(
                    &BTreeSet::from([expected.clone()]),
                    &"a".repeat(64),
                    &json!(123),
                    false,
                    Some(0),
                    true,
                ));
            } else {
                runtime.block_on(trace.completion(
                    &BTreeSet::from([expected.clone()]),
                    &"a".repeat(64),
                    &json!(123),
                    false,
                ));
            }
        }));
        assert!(attempt.is_err());
    }
}

#[test]
fn preparation_background_can_finish_in_a_later_cell_without_entering_foreground_history() {
    let expected = invocation(7, 1);
    let preparation = invocation(8, 1);
    let next_foreground = invocation(9, 1);
    let first_rows = [
        request_row(&expected, "compiler request started", "foreground"),
        request_row(&preparation, "compiler request started", "preparation"),
        request_row(&expected, "compiler request finished", "foreground"),
    ];
    let (file, mut trace) = trace_with_rows(&first_rows);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let first = runtime.block_on(trace.completion_with_preparation(
        &BTreeSet::from([expected]),
        &"a".repeat(64),
        &json!(123),
        false,
        Some(0),
        true,
    ));
    assert!(first.preparation_background.is_empty());
    assert_eq!(trace.preparation_pending.len(), 1);
    let mut cold_background_terminal =
        request_row(&preparation, "compiler request finished", "preparation");
    cold_background_terminal["served"] = json!(0);
    append_rows(
        &file,
        &[
            cold_background_terminal,
            request_row(&next_foreground, "compiler request started", "foreground"),
            request_row(&next_foreground, "compiler request finished", "foreground"),
        ],
    );
    let second = runtime.block_on(trace.completion_with_preparation(
        &BTreeSet::from([next_foreground]),
        &"a".repeat(64),
        &json!(123),
        true,
        Some(1),
        true,
    ));
    assert_eq!(second.foreground.len(), 1);
    assert_eq!(second.preparation_background.len(), 1);
    assert_eq!(second.preparation_background[0].start_index, 0);
    assert_eq!(second.preparation_background[0].terminal_index, 1);
    assert_eq!(second.preparation_background[0].finished["served"], 0);
    assert!(trace.preparation_pending.is_empty());
    assert!(runtime
        .block_on(trace.final_preparation_drain(&"a".repeat(64), &json!(123), 1))
        .is_empty());
}

#[test]
fn final_preparation_drain_rejects_a_missing_terminal() {
    let expected = invocation(7, 1);
    let preparation = invocation(8, 1);
    let rows = [
        request_row(&expected, "compiler request started", "foreground"),
        request_row(&preparation, "compiler request started", "preparation"),
        request_row(&expected, "compiler request finished", "foreground"),
    ];
    let (_file, mut trace) = trace_with_rows(&rows);
    trace.completion_timeout = std::time::Duration::from_millis(100);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(trace.completion_with_preparation(
        &BTreeSet::from([expected]),
        &"a".repeat(64),
        &json!(123),
        false,
        Some(0),
        true,
    ));
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(trace.final_preparation_drain(&"a".repeat(64), &json!(123), 1))
    }));
    assert!(attempt.is_err());
}

#[test]
fn fixed_startup_compilations_are_validated_then_discarded() {
    let startup = invocation(1, 1);
    let rows = [
        request_row(&startup, "compiler request started", "preparation"),
        request_row(&startup, "compiler request finished", "preparation"),
    ];
    let (_file, mut trace) = trace_with_rows(&rows);
    trace.completion_timeout = std::time::Duration::from_millis(100);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(trace.startup_drain(&"a".repeat(64), &json!(123)));
    assert!(trace.preparation_pending.is_empty());
}

#[test]
fn preparation_background_observations_have_a_hard_bound() {
    let expected = invocation(1, 1);
    let mut rows = vec![request_row(
        &expected,
        "compiler request started",
        "foreground",
    )];
    for admission in 2..=MAX_PENDING_PREPARATION as u64 + 2 {
        rows.push(request_row(
            &invocation(admission, 1),
            "compiler request started",
            "preparation",
        ));
    }
    rows.push(request_row(
        &expected,
        "compiler request finished",
        "foreground",
    ));
    let (_file, mut trace) = trace_with_rows(&rows);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(trace.completion_with_preparation(
            &BTreeSet::from([expected]),
            &"a".repeat(64),
            &json!(123),
            false,
            Some(0),
            true,
        ));
    }));
    assert!(attempt.is_err());
}

#[test]
fn display_measurement_rejects_unpaired_crossed_and_mistyped_compiler_timings() {
    let clients = ClientRequests::for_profile(MeasurementProfile::Host);
    let first = operation("one", "/root/A");
    let second = operation("two", "/root/B");
    clients.issue_display(&first, true);
    clients.issue_display(&second, true);
    let rejected = |f: &dyn Fn()| {
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err());
    };
    tracing::subscriber::with_default(clients.subscriber(false), || {
        dispatched(&first, "A");
        dispatched(&second, "B");
        let a = tracing::info_span!(target:"exomonad_actor::resident_actor", "cell", execution="A");
        let b = tracing::info_span!(target:"exomonad_actor::resident_actor", "cell", execution="B");
        preflight(42); // Unscoped events cannot supply either operation.
        a.in_scope(|| {
            rejected(&|| admitted(3));
            rejected(&|| {
                tracing::info!(target:"tidepool_extract_cmd::daemon",
                phase="compiler_preflight", elapsed_ns=5_u64)
            });
            preflight(0);
            rejected(&|| preflight(2));
            rejected(&|| identified(7, 1));
        });
        b.in_scope(|| {
            rejected(&|| admitted(7));
            preflight(3);
            admitted(7);
            identified(8, 1);
        });
        a.in_scope(|| {
            admitted(8);
            rejected(&|| admitted(2));
            identified(7, 1);
            rejected(&|| identified(8, 2));
            identified(7, 2);
        });
        b.in_scope(|| identified(8, 2));
    });
    assert_eq!(
        clients.requests(&first),
        [invocation(7, 1), invocation(7, 2)]
    );
    assert_eq!(
        clients.requests(&second),
        [invocation(8, 1), invocation(8, 2)]
    );
}

#[test]
fn display_measurement_filter_preserves_exact_native_and_host_owners() {
    use tidepool_toolchain::timing::InvocationTiming;
    fn expensive_value() -> u64 {
        panic!("filtered field evaluated")
    }
    fn image_decision(registry: u64) {
        tracing::info!(target:"tidepool_codegen::image_registry", schema=1,
            process_id=std::process::id(), image_registry=registry, operation="get_or_compile",
            key_domain="literal_group", disposition="live_hit", outcome="ready",
            wall_ns=17_u64, shared_wait_ns=0_u64, shared_wait_count=0_u64, "native image registry decision");
    }
    let first = operation("request-A", "/root/A");
    let second = operation("request-B", "/root/B");
    let setup = operation("setup", "/root");
    for profile in [
        MeasurementProfile::Minimal,
        MeasurementProfile::Host,
        MeasurementProfile::Full,
    ] {
        let clients = ClientRequests::for_profile(profile);
        clients.issue_display(&first, true);
        clients.issue_display(&second, true);
        clients.issue(&setup);
        tracing::subscriber::with_default(
            clients.subscriber(profile == MeasurementProfile::Full),
            || {
                assert!(!tracing::enabled!(target:"foreign", tracing::Level::DEBUG));
                assert_eq!(
                    tracing::enabled!(target:"exomonad_harness::timing", tracing::Level::DEBUG),
                    profile.host_timings()
                );
                dispatched(&first, "exec-A");
                dispatched(&second, "exec-B");
                dispatched(&setup, "exec-setup");
                for (id, n) in [("exec-B", 42), ("exec-setup", 43), ("exec-A", 41)] {
                    let span = tracing::info_span!(target:"exomonad_actor::resident_actor", "cell", execution=id);
                    span.in_scope(|| {
                    InvocationTiming::start_diagnostic_summary("runtime.resident_checkout", "before").finish(true);
                    tracing::info!(target:"exomonad_actor::workbench_phase", phase="cell_prepare_started","workbench phase");
                    // Production moves just the current cell_prepare span to
                    // the blocking pool, which must retain its cell ancestor.
                    let prepare = tracing::info_span!(target:"exomonad_actor::workbench_phase", "cell_prepare", source_bytes=5);
                    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
                    prepare.in_scope(|| runtime.block_on(async {
                        tidepool_runtime::spawn_blocking_in_span(move || {
                            preflight(n);
                            admitted(n + 1);
                            identified(n, 1);
                            identified(n, 2);
                        }).await.unwrap();
                    }));
                    tracing::debug!(target:"exomonad_harness::timing", output_certificate=?[0_u8;32],
                        compile_request=%"0123456789abcdef", "checked World cell output admitted");
                    tracing::info!(target:"exomonad_actor::workbench_phase", phase="cell_prepare_completed","workbench phase");
                    image_decision(n);
                    tracing::info!(target:"exomonad_actor::workbench_phase", phase="native_item_bootstrap_started","workbench phase");
                    InvocationTiming::start_summary("cell.prepare", "products").finish(true);
                    InvocationTiming::start_summary("cell.seal", "seal").finish(true);
                    let checkout = InvocationTiming::start_diagnostic_summary("runtime.resident_checkout", "run");
                    InvocationTiming::start_diagnostic_summary("runtime.native_turn", "resolve").finish(true);
                    checkout.finish(true);
                    image_decision(n);
                    image_decision(n);
                    tracing::info!(target:"exomonad_actor::workbench_phase", phase="native_item_bootstrap_completed","workbench phase");
                    for phase in ["allowance", "display"] {
                        InvocationTiming::start_diagnostic_summary("runtime.resident_checkout", phase).finish(true);
                    }
                    image_decision(n);
                    tracing::debug!(target:"foreign", ignored=%expensive_value(), "ignored");
                });
                }
            },
        );
        assert_eq!(
            clients.requests(&first),
            [invocation(41, 1), invocation(41, 2)]
        );
        assert_eq!(
            clients.requests(&second),
            [invocation(42, 1), invocation(42, 2)]
        );
        assert!(!clients.0.lock().timings.contains_key(&setup));
        if profile == MeasurementProfile::Minimal {
            assert!(clients.0.lock().timings.is_empty());
            continue;
        }
        let path = tempfile::NamedTempFile::new().unwrap();
        let mut output = TimingFile(Some(path.reopen().unwrap()));
        output.retain(&clients, &first);
        output.retain(&clients, &second);
        let bytes = std::fs::read_to_string(path.path()).unwrap();
        let rows = bytes
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        for (row, op, execution, registry) in [
            (&rows[0], &first, "exec-A", 41),
            (&rows[1], &second, "exec-B", 42),
        ] {
            assert_eq!(row["operation_id"], serde_json::to_value(op).unwrap());
            let timing = &row["timing"];
            assert_eq!(
                timing["checked_world_request"],
                serde_json::to_value(invocation(registry, 2)).unwrap()
            );
            assert_eq!(
                timing["compiler_admissions"],
                json!([{
                    "first_request":invocation(registry, 1),
                    "preflight_ms":registry, "admission_ms":registry + 1,
                }])
            );
            let checkouts = timing["resident_checkouts"].as_array().unwrap();
            assert_eq!(checkouts.len(), 3);
            for (checkout, phase) in checkouts.iter().zip(["before", "allowance", "display"]) {
                assert_eq!(checkout["execution"], execution);
                assert_eq!(checkout["phases"][0]["phase"], phase);
            }
            for owner in ["prepare", "seal", "native"] {
                assert_eq!(timing[owner]["execution"], execution);
            }
            assert_eq!(timing["native"]["sequence"], "runtime.resident_checkout");
            let buckets = timing["image_registry"].as_array().unwrap();
            assert_eq!(buckets.len(), 2);
            for (bucket, during_bootstrap) in buckets.iter().zip([false, true]) {
                assert_eq!(bucket["image_registry"], registry);
                assert_eq!(bucket["during_bootstrap"], during_bootstrap);
                assert_eq!(bucket["count"], 2);
                assert_eq!(bucket["wall_ns"], 34);
            }
        }
    }
}
