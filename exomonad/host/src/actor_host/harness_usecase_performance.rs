//! Bounded real HTTP/Engine/Store/notebook workload; only provider replies are scripted.
//!
//! Run alone against an owned matched compiler daemon with `TIDEPOOL_TEST_TRACE`
//! and its daemon JSONL retained. Rows measure reply-to-successor wall time and
//! logical submissions. Every successor contains the final call result; this
//! workload does not measure provider progress while a notebook cell is pending.
//! Physical service/queue time belongs to the daemon trace.

use super::super::test_campaign::{prepare_performance_traces, record_phase};
use super::*;
use std::time::Instant;

#[derive(Clone, Copy)]
enum NotebookHistory {
    OrderedUsecase,
    AABA,
    Persona,
}

impl NotebookHistory {
    fn cohort(self) -> &'static str {
        match self {
            Self::OrderedUsecase => "notebook-final-results",
            Self::AABA => "notebook-a-a-b-a",
            Self::Persona => "persona-workbench",
        }
    }
}

struct Phase {
    name: &'static str,
    source: &'static str,
    expected: &'static str,
    endpoint: &'static str,
}

fn issue(round: RequestedRound, phase: &Phase, call_id: &str) {
    if phase.name == "persona-setup" {
        // Real recorded assistant messages, not tool-output strings supplied
        // with an assumed context reference. The context owner issues targets.
        let mut items = (1..=5)
            .map(|index| {
                Item(json!({
                    "type": "message", "role": "assistant", "phase": "commentary",
                    "content": [{"type": "output_text",
                        "text": format!("persona-original-{index}")}],
                }))
            })
            .collect::<Vec<_>>();
        items.push(Item(json!({
            "type": "function_call", "call_id": call_id,
            "name": phase.endpoint,
            "arguments": json!({"source": phase.source}).to_string(),
        })));
        round
            .reply
            .send(ResponsesTurn {
                response_id: format!("response-{call_id}"),
                items,
                usage: Default::default(),
            })
            .expect("resident Engine still awaits its scripted reply");
        return;
    }
    round.cell_named(phase.endpoint, call_id, phase.source);
}

#[tokio::test]
#[ignore = "requires exclusive matched compiler daemon and retained host/daemon traces"]
async fn production_harness_persona_workbench_history() {
    let display = include_str!("fixtures/harness_usecase_persona_display.hs");
    let read = include_str!("fixtures/harness_usecase_persona_read.hs");
    notebook_phases(
        NotebookHistory::Persona,
        &[
            Phase {
                name: "persona-setup",
                source: include_str!("fixtures/harness_usecase_persona_setup.hs"),
                expected: "persona-ready",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "fresh-source-display",
                source: display,
                expected: "module Tidepool.Agent.Context",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "fresh-context-read",
                source: read,
                expected: "True",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "accumulate-one",
                source: include_str!("fixtures/harness_usecase_persona_accumulate_one.hs"),
                expected: "36",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "accumulate-two",
                source: include_str!("fixtures/harness_usecase_persona_accumulate_two.hs"),
                expected: "100",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "accumulate-three",
                source: include_str!("fixtures/harness_usecase_persona_accumulate_three.hs"),
                expected: "164",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "accumulate-four",
                source: include_str!("fixtures/harness_usecase_persona_accumulate_four.hs"),
                expected: "228",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "warm-source-display-first",
                source: display,
                expected: "module Tidepool.Agent.Context",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "warm-source-display-repeat",
                source: display,
                expected: "module Tidepool.Agent.Context",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "warm-context-read-first",
                source: read,
                expected: "True",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "warm-context-read-repeat",
                source: read,
                expected: "True",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "context-edit-five",
                source: include_str!("fixtures/harness_usecase_persona_edit.hs"),
                expected: "staged-five",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "context-edit-readback",
                source: include_str!("fixtures/harness_usecase_persona_readback.hs"),
                expected: "True",
                endpoint: "haskell_sync",
            },
        ],
    )
    .await;
}

fn has_output(round: &RequestedRound, call_id: &str) -> bool {
    round
        .request
        .input
        .iter()
        .any(|item| item.0["type"] == "function_call_output" && item.0["call_id"] == call_id)
}

#[tokio::test]
#[ignore = "requires exclusive matched compiler daemon and retained host/daemon traces"]
async fn production_harness_notebook_usecase_phases() {
    notebook_phases(
        NotebookHistory::OrderedUsecase,
        &[
            Phase {
                name: "first-arithmetic",
                source: "_ <- display (40 + 2 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "publish-retained",
                source: include_str!("fixtures/harness_usecase_publish.hs"),
                expected: "6",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "reuse-retained",
                source: "value <- perfAction\n_ <- display (value + 36 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "repeat-retained",
                source: "value <- perfAction\n_ <- display (value + 36 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "concurrent-endpoint-final-result",
                source: include_str!("fixtures/harness_usecase_async.hs"),
                expected: "42",
                endpoint: "haskell",
            },
            Phase {
                name: "reuse-delayed-action",
                source: "value <- perfDelayed\n_ <- display value",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "repeat-arithmetic",
                source: "_ <- display (40 + 2 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
        ],
    )
    .await;
}

#[tokio::test]
#[ignore = "requires exclusive matched compiler daemon and retained host/daemon traces"]
async fn production_harness_notebook_a_a_b_a() {
    notebook_phases(
        NotebookHistory::AABA,
        &[
            Phase {
                name: "first-a",
                source: "_ <- display (40 + 2 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "repeat-a",
                source: "_ <- display (40 + 2 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "changed-b",
                source: "_ <- display (40 + 3 :: Int)",
                expected: "43",
                endpoint: "haskell_sync",
            },
            Phase {
                name: "return-a",
                source: "_ <- display (40 + 2 :: Int)",
                expected: "42",
                endpoint: "haskell_sync",
            },
        ],
    )
    .await;
}

async fn notebook_phases(history: NotebookHistory, phases: &[Phase]) {
    let case_started = Instant::now();
    let cohort = history.cohort();
    let prepared_workspace = matches!(history, NotebookHistory::AABA | NotebookHistory::Persona);
    let (host_trace, compiler_trace, phase_trace, compiler_lifecycle, trace_capture) =
        prepare_performance_traces();
    assert!(
        std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV).is_some(),
        "measure resident production compilation, not per-request worker spawning"
    );
    assert!(
        std::env::var_os("TIDEPOOL_TEST_TRACE").is_some(),
        "retain complete host scope and request correlation evidence"
    );
    assert!(
        std::env::var_os("TIDEPOOL_PERFORMANCE_COMPILER_TRACE").is_some(),
        "retain owning daemon queue/service evidence; host durations alone cannot establish it"
    );
    let deployment: BTreeMap<_, _> = [
        "TIDEPOOL_TEST_ARTIFACT_ROOT",
        "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT",
        "TIDEPOOL_TEST_TRACE",
        "TIDEPOOL_PREPARED_ROOT_ENTRY",
        "TIDEPOOL_COMPILER_DEPLOYMENT",
        "TIDEPOOL_COMPILER_MODULES",
        "TIDEPOOL_EXTRACT_WORKER",
        "TIDEPOOL_PERFORMANCE_COMPILER_TRACE",
        "TIDEPOOL_TEST_TRACE",
        "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID",
        "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER",
        "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH",
    ]
    .into_iter()
    .map(|key| {
        (
            key,
            std::env::var_os(key).map(|value| value.to_string_lossy().into_owned()),
        )
    })
    .collect();
    record_phase(
        &phase_trace,
        json!({
            "schema": 1,
            "phase": "environment",
            "workload_cohort": cohort,
            "workspace_route": if prepared_workspace { "prepared-workspace" } else { "unprepared-workspace" },
            "campaign_trace_profile": super::super::test_campaign::campaign_trace_profile(),
            "campaign_trace_capture": trace_capture,
            "workload_roster": phases.iter().map(|phase| phase.name).collect::<Vec<_>>(),
            "prepared_root_entry_supplied": deployment["TIDEPOOL_PREPARED_ROOT_ENTRY"].is_some(),
            "host_trace": host_trace,
            "compiler_trace": compiler_trace,
            "phase_trace": phase_trace,
            "owned_compiler_lifecycle": compiler_lifecycle,
            "deployment": deployment,
        }),
    );
    let activation_start_ns = case_started.elapsed().as_nanos();
    let activation_requests = tidepool_extract_cmd::extract_spawn_count();
    let (_files, fixture, mut rounds) = if prepared_workspace {
        let (files, settings) = settings();
        let (requests, rounds) = mpsc::unbounded_channel();
        let transport: Arc<dyn ResponsesTransport> = Arc::new(ScriptedProvider {
            requests,
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let fixture = HostedTestRuntime::start_configured(&settings, &transport, |config| {
            crate::exomonad::write_fixture_project_config(
                &config.workspace.join(".exomonad"),
                "test-model",
                |project| {
                    project.launch.embedded = Some(settings.clone());
                },
            );
            super::super::test_campaign::commit_workspace(&config.workspace);
        })
        .await
        .unwrap();
        fixture
            .http_input("Exercise the prepared notebook history.")
            .await
            .unwrap();
        (files, fixture, rounds)
    } else {
        start_with_spec(None).await
    };
    let mut round = next_round(&mut rounds, &fixture.context).await;
    let actor = fixture.context.actor.identity();
    let session = round.request.session_id.clone();
    let activation_end_ns = case_started.elapsed().as_nanos();
    let verification_start_ns = case_started.elapsed().as_nanos();
    let prepared_selection = if prepared_workspace {
        Some(
            fixture
                .assert_source_workspace_installation()
                .await
                .selection(),
        )
    } else {
        None
    };
    let verification_end_ns = case_started.elapsed().as_nanos();
    record_phase(
        &phase_trace,
        json!({
            "schema": 1, "phase": "activation", "completed": true,
            "wall_ns": activation_end_ns - activation_start_ns,
            "start_ns": activation_start_ns, "end_ns": activation_end_ns,
            "prepared_workspace_selection": prepared_selection,
            "installation_verification_start_ns": verification_start_ns,
            "installation_verification_end_ns": verification_end_ns,
            "installation_verification_ns": verification_end_ns - verification_start_ns,
            "logical_compiler_requests": tidepool_extract_cmd::extract_spawn_count() - activation_requests,
            "provider_calls": round.provider_calls.load(Ordering::SeqCst),
            "context_items": round.request.input.len(),
            "context_json_bytes": serde_json::to_vec(&round.request.input).unwrap().len(),
            "host_start_readiness_ns": fixture.startup_readiness_elapsed_ns(),
            "cold_scope": "fresh host/session; daemon and artifact cache history recorded externally",
        }),
    );
    for (index, phase) in phases.iter().enumerate() {
        let call_id = format!("usecase-{index}-{}", phase.name);
        let before = tidepool_extract_cmd::extract_spawn_count();
        let images_before =
            tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
        let provider_before = round.provider_calls.load(Ordering::SeqCst);
        let start_ns = case_started.elapsed().as_nanos();
        issue(round, phase, &call_id);
        round = next_round(&mut rounds, &fixture.context).await;
        assert!(
            has_output(&round, &call_id),
            "the first successor must contain the actual final result for {call_id}"
        );
        let end_ns = case_started.elapsed().as_nanos();
        let completed_ns = end_ns - start_ns;
        let output = successful_output(&round.request, &call_id);
        let displayed = test_campaign::retained_committed_display_text(
            &fixture.runtime.store(),
            &test_campaign::actor_output_origin(fixture.runtime.run_identity(), actor),
            &output,
        );
        assert_eq!(displayed, phase.expected, "{output}");
        assert_eq!(round.request.session_id, session);
        assert_eq!(fixture.context.actor.identity(), actor);
        let logical_compiler_requests = tidepool_extract_cmd::extract_spawn_count() - before;
        record_phase(
            &phase_trace,
            json!({
                "schema": 1, "phase": phase.name, "sequence": index, "call_id": call_id,
                "actor_id": actor.to_string(),
                "completed": true, "wall_ns": completed_ns,
                "start_ns": start_ns, "end_ns": end_ns,
                "logical_compiler_requests": logical_compiler_requests,
                "successful_native_image_constructions": tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations() - images_before,
                "provider_calls": round.provider_calls.load(Ordering::SeqCst) - provider_before,
                "context_items": round.request.input.len(),
                "context_json_bytes": serde_json::to_vec(&round.request.input).unwrap().len(),
                "tool_endpoint": phase.endpoint,
                "result_delivery": "final-before-inference",
                "source": phase.source, "expected": phase.expected, "displayed": displayed,
                "history": if index == 0 { "first authored cell in fresh session" } else { "ordered prior phases in same session" },
            }),
        );
    }
    let shutdown_start_ns = case_started.elapsed().as_nanos();
    let shutdown_requests = tidepool_extract_cmd::extract_spawn_count();
    round.finish();
    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .unwrap();
    let shutdown_end_ns = case_started.elapsed().as_nanos();
    record_phase(
        &phase_trace,
        json!({"schema": 1, "phase": "measurement-summary", "completed": true,
            "wall_ns": shutdown_end_ns - shutdown_start_ns,
            "start_ns": shutdown_start_ns, "end_ns": shutdown_end_ns,
            "case_wall_ns": shutdown_end_ns,
            "logical_compiler_requests": tidepool_extract_cmd::extract_spawn_count() - shutdown_requests}),
    );
}
