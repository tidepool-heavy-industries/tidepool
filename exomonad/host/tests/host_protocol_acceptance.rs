//! Acceptance through the delivered CLI, provider HTTP and protected operator HTTP.
//! This executable imports no host implementation or test-only admission API.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::disallowed_methods)]

#[path = "support/host_protocol/operator_client.rs"]
mod operator_client;
#[path = "support/host_protocol/provider_http.rs"]
mod provider_http;
#[path = "support/host_protocol/startup_failure.rs"]
mod startup_failure;
#[path = "support/host_protocol/workspace_inputs.rs"]
mod workspace_inputs;

use futures_util::FutureExt;
use provider_http::{Provider, Round};
use serde_json::{json, Value};
use std::{panic::AssertUnwindSafe, path::Path, time::Duration};
use workspace_inputs::Workspace;

fn text(value: &Value) -> String {
    value["items"]
        .as_array()
        .expect("provider-visible presented items")
        .iter()
        .filter_map(|item| item["output"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn completion_notice_keys<'a>(
    request: &'a Value,
    job: &str,
    owner: &str,
    expected_terminal: &str,
) -> Vec<&'a str> {
    let prefix = format!("Command completion\njob: {job}\nowner: {owner}\nnotice: ");
    request["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| {
            if item["type"] != "message" || item["role"] != "user" {
                return None;
            }
            let notice = item["content"].as_str()?.strip_prefix(&prefix)?;
            let (key, terminal) = notice.split_once('\n').expect("notice has a terminal body");
            assert!(!key.is_empty(), "notice retains its opaque identity");
            assert_eq!(terminal, expected_terminal, "exact completion payload");
            Some(key)
        })
        .collect()
}

fn check_notice_parser() {
    let terminal = "the exact terminal preview";
    let content =
        format!("Command completion\njob: job-1\nowner: 7:3\nnotice: notice-1\n{terminal}");
    let request = json!({"input":[
        {"type":"function_call_output","call_id":"launch","output":content},
        {"type":"message","role":"assistant","content":content},
        {"type":"message","role":"user","content":"Discuss job-1 and public-command-complete."},
        {"type":"message","role":"user","content":content.replace("owner: 7:3", "owner: 7:4")},
        {"type":"message","role":"user","content":content.replace("job: job-1", "job: job-2")},
        {"type":"message","role":"user","content":content}
    ]});
    assert_eq!(
        completion_notice_keys(&request, "job-1", "7:3", terminal),
        ["notice-1"]
    );
    let repeated = json!({"input":[
        {"type":"message","role":"user","content":content},
        {"type":"message","role":"user","content":content}
    ]});
    assert_eq!(
        completion_notice_keys(&repeated, "job-1", "7:3", terminal),
        ["notice-1", "notice-1"],
        "duplicate delivery remains visible to the multiplicity assertion"
    );
}

// Files.writeFile creates the marker before finishing its direct write.
// Keep observing the provider while the file is absent or incomplete.
async fn await_entry_marker(path: &Path) {
    const EXPECTED: &[u8] = b"waiting";
    loop {
        match std::fs::read(path) {
            Ok(bytes) if bytes == EXPECTED => return,
            Ok(bytes) if EXPECTED.starts_with(&bytes) => {}
            Ok(bytes) => panic!("invalid await marker at {}: {bytes:?}", path.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("cannot read await marker at {}: {error}", path.display()),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn check_entry_marker() {
    let marker = tempfile::NamedTempFile::new().unwrap();
    for partial in ["", "wait"] {
        std::fs::write(marker.path(), partial).unwrap();
        assert!(
            await_entry_marker(marker.path()).now_or_never().is_none(),
            "the entry signal is incomplete at {partial:?}"
        );
    }
    std::fs::write(marker.path(), "waiting").unwrap();
    assert_eq!(await_entry_marker(marker.path()).now_or_never(), Some(()));
}

async fn history(workspace: &Workspace, provider: &mut Provider, started: &Value) {
    let operator = operator_client::Operator::from_started(started).await;
    let operation = operator
        .input("Exercise public Persona command progress and refusal recovery.")
        .await;
    let round = provider.next().await;
    let advertised = round.body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        advertised,
        std::collections::HashSet::from([
            "bash",
            "cancel_command",
            "edit_file",
            "haskell",
            "preview_edit",
            "read_file",
            "read_output",
            "reload",
            "write_file",
            "write_stdin",
            // Native policy and Engine append these to the authored Persona row.
            "status",
            "yield",
        ])
    );
    for memory in [
        "public-protocol-persona-memory",
        "public-protocol-human-memory",
        "public-protocol-curiosity-memory",
    ] {
        let occurrences = round.body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "message" && item["role"] == "user")
            .filter_map(|item| item["content"].as_str())
            .flat_map(str::lines)
            .filter(|line| *line == memory)
            .count();
        assert_eq!(
            occurrences, 1,
            "the authored memory appears once as a complete arrival-text line: {}",
            round.body
        );
    }
    let gate = workspace.path.join("release-command");
    let effect = workspace.path.join("command-effect");
    // Paths originate in tempfile's fixed ASCII prefix, with no shell metacharacters.
    let command = format!("printf started > command-started; while ! test -f '{}'; do sleep 0.05; done; printf '%s\\n' public-command-complete >> '{}'; printf '%s\\n' public-command-complete", gate.display(), effect.display());
    assert!(
        command.len() <= 400,
        "fixture command fits the public preview"
    );
    let revision = workspace.revision();
    let source_dirty = workspace.has_uncommitted_changes();
    round.call(
        "public-launch",
        "bash",
        json!({
            "cmd":command,"workdir":null,"environment":null,"memory_mib":128,
            "tty":false,"stdin":false,"yield_time_ms":null,"max_output_bytes":null,
            "focus":null,"background":true,"intent":"retain a gated background job while continuing"
        }),
    );
    let round = provider.next().await;
    let launch = round.output("public-launch");
    assert_eq!(launch["status"], "committed", "{launch}");
    assert_eq!(launch["publication"]["status"], "published", "{launch}");
    let items = launch["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "one named operation result: {launch}");
    assert_eq!(items[0]["status"], "committed", "{launch}");
    assert_eq!(items[0]["presentation"]["status"], "published", "{launch}");
    let effects = items[0]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|operation| {
            assert_eq!(operation["disposition"], "committed", "{launch}");
            operation["effect"].as_str().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(effects, ["command start", "command job"], "{launch}");
    let rendered = text(&launch);
    let job = rendered
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("session_id: "))
        .expect("real native presentation carries its job identifier")
        .to_owned();
    assert!(!job.is_empty(), "the retained job identifier is nonempty");
    let owner = operator.notice_owner();
    let terminal = format!("command: {command}\nexit 0 · process and cleanup terminal\nstarted in {} at {revision}{}\nOutput: read_output session_id={job}; nothing reruns. The checkout was not guarded while it ran; a pass covers this source only, not a later revision.", workspace.path.display(), if source_dirty { " with uncommitted changes" } else { "" });
    // Named background bash presents a handoff, not a native status observation.
    // The filesystem gate and independent notebook progress prove it remains live.
    assert!(
        completion_notice_keys(&round.body, &job, &owner, &terminal).is_empty(),
        "{}",
        round.body
    );
    let command_started = workspace.path.join("command-started");
    tokio::time::timeout(Duration::from_secs(30), async {
        while !command_started.try_exists().unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual command starts before independent progress is tested");
    assert!(!effect.try_exists().unwrap());
    round.call(
        "public-progress",
        "haskell",
        json!({"source":"publicProtocolValue <- pure (41 :: Int)\ndisplay publicProtocolValue"}),
    );
    let round = provider.next().await;
    let progress = round.output("public-progress");
    assert!(
        operator
            .display_text(
                &progress,
                &std::fs::read_to_string(workspace.root.join("browser-secret")).unwrap()
            )
            .await
            == "41",
        "the real notebook result reaches the next provider request: {progress}"
    );
    assert!(
        !effect.try_exists().unwrap(),
        "independent notebook progress precedes command release"
    );
    assert!(
        completion_notice_keys(&round.body, &job, &owner, &terminal).is_empty(),
        "{}",
        round.body
    );
    assert_eq!(
        round.output("public-launch"),
        launch,
        "completed launch is never replayed or replaced"
    );
    round.raw_call("public-invalid", "bash", "[]".into());
    let round = provider.next().await;
    let refusal = round.output("public-invalid");
    assert!(
        refusal["error"].is_string(),
        "malformed arguments complete with a provider-visible failure: {refusal}"
    );
    assert!(!effect.try_exists().unwrap());
    round.call(
        "public-after-refusal",
        "haskell",
        json!({"source":"display (publicProtocolValue + 1 == (42 :: Int))"}),
    );
    let round = provider.next().await;
    let recovered = round.output("public-after-refusal");
    assert!(
        operator
            .display_text(
                &recovered,
                &std::fs::read_to_string(workspace.root.join("browser-secret")).unwrap()
            )
            .await
            == "True",
        "the same retained notebook survives refusal: {recovered}"
    );
    assert_eq!(round.output("public-launch"), launch);
    assert!(!effect.try_exists().unwrap());
    assert!(
        completion_notice_keys(&round.body, &job, &owner, &terminal).is_empty(),
        "{}",
        round.body
    );
    let entered = workspace.path.join(".exomonad/state/public-await-entered");
    let completed = workspace
        .path
        .join(".exomonad/state/public-await-completed");
    round.call(
        "public-await-failure",
        "haskell",
        json!({"source":format!(
            "{}\npublicAwaitThenFail (pack {job:?}) (pack {:?}) (pack {:?})",
            include_str!("support/host_protocol/await_then_fail.hs"),
            entered.to_string_lossy(), completed.to_string_lossy()
        )}),
    );
    tokio::select! {
        biased;
        round = provider.next() => {
            panic!(
                "provider continued before the command was released: {:?}",
                round.optional_output("public-await-failure")
            );
        }
        observed = tokio::time::timeout(Duration::from_secs(60), await_entry_marker(&entered)) => {
            observed.expect("the real await invocation reaches its authored entry effect");
        }
    }
    assert!(!effect.try_exists().unwrap());
    std::fs::write(&gate, "release").unwrap();
    // The inbox wake may be batched with native failure or arrive on another
    // provider request. Neither delivery is another launch result.
    let round = loop {
        let round = provider.next().await;
        assert_eq!(round.output("public-launch"), launch);
        let keys = completion_notice_keys(&round.body, &job, &owner, &terminal);
        assert!(keys.len() <= 1, "one explicit notice: {}", round.body);
        if let Some(failure) = round.optional_output("public-await-failure") {
            assert!(
                failure["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("public-protocol-after-await")),
                "the real cell fails after Await: {failure}"
            );
            assert_eq!(
                std::fs::read_to_string(&completed).unwrap(),
                "awaited-clean"
            );
            if keys.len() == 1 {
                break round;
            }
        }
        round.finish();
    };
    let notice = completion_notice_keys(&round.body, &job, &owner, &terminal)[0].to_owned();
    assert_eq!(round.output("public-launch"), launch);
    round.call(
        "public-read",
        "read_output",
        json!({"session_id":job,"stream":"Stdout","offset":0,"max_output_bytes":4096}),
    );
    let round = provider.next().await;
    assert_eq!(round.output("public-launch"), launch);
    assert_eq!(
        completion_notice_keys(&round.body, &job, &owner, &terminal),
        [notice.as_str()],
        "same explicit notice remains once: {}",
        round.body
    );
    let page = text(&round.output("public-read"));
    let expected = "public-command-complete\n";
    assert_eq!(page, format!("session_id: {job}\nstdout · bytes 0..{} of {} · EOF\n{expected}\nDecoded payload: {} bytes shown · 0 omitted", expected.len(), expected.len(), expected.len()), "the exact job retains its own complete stdout");
    assert_eq!(
        std::fs::read_to_string(&effect).unwrap(),
        "public-command-complete\n",
        "command effect occurs exactly once"
    );
    let status = operator.input_status(operation).await;
    assert_eq!(
        status["operationId"],
        operation.to_string(),
        "exact admission remains inspectable: {status}"
    );
    assert_eq!(status["state"], "input_admitted", "{status}");
    assert_eq!(status["receipt"]["outcome"], "admitted", "{status}");
    assert_eq!(
        status["inputObservation"]["state"], "included",
        "the actual provider request consumed this exact admitted input: {status}"
    );
    round.finish();
}

#[derive(Clone, Copy)]
enum ReplySpec {
    Helper,
    Persona,
}

#[derive(Clone, Copy)]
enum ReplyBinding {
    SameCell,
    CommittedCell,
}

#[derive(Clone, Copy)]
enum History {
    Commands,
    Reply(ReplySpec, ReplyBinding),
}

fn assert_committed(output: &Value) {
    assert_eq!(output["status"], "committed", "{output}");
    assert_eq!(output["publication"]["status"], "published", "{output}");
}

fn has_user_marker(round: &Round, marker: &str) -> bool {
    round.body["input"].as_array().unwrap().iter().any(|item| {
        if item["type"] != "message" || item["role"] != "user" {
            return false;
        }
        match &item["content"] {
            Value::String(text) => text.contains(marker),
            Value::Array(parts) => parts.iter().any(|part| {
                part["type"] == "input_text"
                    && part["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(marker))
            }),
            _ => false,
        }
    })
}

fn retain_reply_output(workspace: &Workspace, name: &str, output: &Value) {
    let bytes = serde_json::to_vec_pretty(output).unwrap();
    std::fs::write(workspace.root.join(name), &bytes).unwrap();
    if let Some(artifact) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        std::fs::write(std::path::PathBuf::from(artifact).join(name), bytes).unwrap();
    }
}

fn assert_child_reply(workspace: &Workspace, output: &Value) {
    // Retain the actual typed receipt before asserting: a decoder failure must
    // terminate the parent progress barrier rather than becoming a timeout.
    retain_reply_output(workspace, "public-child-reply.json", output);
    assert_eq!(output["status"], "replied", "child did not reply: {output}");
    assert!(
        output["items"].as_array().unwrap().iter().any(|item| {
            item["status"] == "committed" && item["terminalTransfer"] == "replyAccepted"
        }),
        "the real child operation accepted its terminal reply: {output}"
    );
}

async fn reply_history(
    workspace: &Workspace,
    provider: &mut Provider,
    started: &Value,
    spec: ReplySpec,
    binding: ReplyBinding,
) {
    let operator = operator_client::Operator::from_started(started).await;
    operator
        .input("Exercise public-reply-root typed Text settlement.")
        .await;
    let round = provider.next().await;
    assert!(
        has_user_marker(&round, "public-reply-root"),
        "{}",
        round.body
    );
    let source = match spec {
        ReplySpec::Helper => include_str!("support/host_protocol/reply_spawn_helper.hs"),
        ReplySpec::Persona => include_str!("support/host_protocol/reply_spawn_persona.hs"),
    };
    round.call("reply-spawn", "haskell", json!({"source":source}));

    // Child admission and the root's completed tool response may reach the
    // provider in either order. Keep both real requests live until identified.
    let mut parent = None;
    let mut child = None;
    while parent.is_none() || child.is_none() {
        let round = provider.next().await;
        if let Some(output) = round.optional_output("reply-spawn") {
            retain_reply_output(workspace, "public-reply-spawn.json", &output);
            assert_committed(&output);
            assert!(
                parent.replace(round).is_none(),
                "one parent spawn continuation"
            );
        } else {
            assert!(
                has_user_marker(&round, "public-reply-child-input"),
                "{}",
                round.body
            );
            assert!(
                child.replace(round).is_none(),
                "one child request admission"
            );
        }
    }
    let child = child.unwrap();
    let advertised = child.body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    let expected = match spec {
        ReplySpec::Helper => std::collections::HashSet::from(["haskell", "status", "yield"]),
        ReplySpec::Persona => std::collections::HashSet::from([
            "bash",
            "cancel_command",
            "edit_file",
            "haskell",
            "preview_edit",
            "read_file",
            "read_output",
            "reload",
            "write_file",
            "write_stdin",
            "status",
            "yield",
        ]),
    };
    assert_eq!(advertised, expected, "actual child spec: {}", child.body);

    let child = match binding {
        ReplyBinding::SameCell => child,
        ReplyBinding::CommittedCell => {
            child.call(
                "reply-bind",
                "haskell",
                json!({"source":include_str!("support/host_protocol/reply_bind.hs")}),
            );
            let round = provider.next().await;
            let output = round.output("reply-bind");
            retain_reply_output(workspace, "public-reply-bind.json", &output);
            assert_committed(&output);
            assert!(
                output["publication"]["bindings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|name| name == "reply"),
                "prior cell published its exact binding: {output}"
            );
            round
        }
    };
    let entered = workspace
        .path
        .join(".exomonad/state/public-reply-await-entered");
    parent.unwrap().call(
        "reply-await",
        "haskell",
        json!({"source":format!(
            "import qualified Tidepool.Effects.Authored as Files\nlet publicReplyEntered = pack {:?}\n{}",
            entered.to_string_lossy(), include_str!("support/host_protocol/reply_parent_await.hs")
        )}),
    );
    tokio::select! {
        biased;
        round = provider.next() => {
            if let Some(output) = round.optional_output("reply-await") {
                retain_reply_output(workspace, "public-parent-await-before-marker.json", &output);
                panic!("parent await settled before its pre-await marker: {output}");
            }
            panic!("unexpected continuation before the held child reply: {}", round.body);
        }
        observed = tokio::time::timeout(Duration::from_secs(60), await_entry_marker(&entered)) => {
            observed.expect("parent executes its pre-await effect before the child is released");
        }
    }
    let source = match binding {
        ReplyBinding::SameCell => include_str!("support/host_protocol/reply_same_cell.hs"),
        ReplyBinding::CommittedCell => include_str!("support/host_protocol/reply_retained.hs"),
    };
    child.call("reply-child", "haskell", json!({"source":source}));
    let mut child_replied = false;
    let mut parent_received = false;
    while !child_replied || !parent_received {
        let round = provider.next().await;
        if let Some(output) = round.optional_output("reply-child") {
            assert!(!child_replied, "one child reply settlement: {output}");
            assert_child_reply(workspace, &output);
            child_replied = true;
            round.finish();
        } else if let Some(output) = round.optional_output("reply-await") {
            assert!(!parent_received, "one parent reply observation: {output}");
            retain_reply_output(workspace, "public-parent-reply.json", &output);
            assert_eq!(
                operator
                    .display_text(
                        &output,
                        &std::fs::read_to_string(workspace.root.join("browser-secret")).unwrap()
                    )
                    .await,
                include_str!("support/host_protocol/reply_expected.text"),
                "the actual typed parent result: {output}"
            );
            parent_received = true;
            round.finish();
        } else {
            panic!("unexpected reply history continuation: {}", round.body);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_persona_command_progress_and_refusal_recovery() {
    check_notice_parser();
    check_entry_marker();
    run_public_history(History::Commands).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_helper_same_cell_text_reply_reaches_parent() {
    run_public_history(History::Reply(ReplySpec::Helper, ReplyBinding::SameCell)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_persona_same_cell_text_reply_reaches_parent() {
    run_public_history(History::Reply(ReplySpec::Persona, ReplyBinding::SameCell)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_helper_committed_text_reply_reaches_parent() {
    run_public_history(History::Reply(
        ReplySpec::Helper,
        ReplyBinding::CommittedCell,
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_persona_committed_text_reply_reaches_parent() {
    run_public_history(History::Reply(
        ReplySpec::Persona,
        ReplyBinding::CommittedCell,
    ))
    .await;
}

async fn run_public_history(selected: History) {
    let mut provider = Provider::start().await;
    let workspace = match selected {
        History::Commands => Workspace::prepare_commands(&provider.endpoint).await,
        History::Reply(_, _) => Workspace::prepare_reply(&provider.endpoint).await,
    };
    let start_report = workspace.root.join("started.json");
    let session = format!("protocol-{}", uuid::Uuid::new_v4());
    let init = workspace
        .command(
            &["init", "--session", &session, "--no-attach"],
            Some(&start_report),
        )
        .await;
    // This file is issued by public init before launch. It reconciles startup
    // even if decoding or asserting the separate CLI report fails.
    let issued_run = std::fs::read_to_string(
        workspace
            .path
            .join(".exomonad/sessions")
            .join(&session)
            .join("run-id"),
    );
    let mut expected_run_root = None;
    let scenario = AssertUnwindSafe(async {
        let report = Workspace::report(&init, &start_report);
        let started = &report["result"]["value"];
        expected_run_root = Some(started["run_root"].clone());
        assert_eq!(started["kind"], "started");
        assert_eq!(
            started["status"]["phase"]["state"], "embedded_ready",
            "{started}"
        );
        assert_eq!(
            issued_run.as_ref().unwrap().trim(),
            started["run_id"].as_str().unwrap()
        );
        tokio::time::timeout(Duration::from_secs(240), async {
            match selected {
                History::Commands => history(&workspace, &mut provider, started).await,
                History::Reply(spec, binding) => {
                    reply_history(&workspace, &mut provider, started, spec, binding).await
                }
            }
        })
        .await
        .expect("bounded protocol history leaves time for public cleanup");
    })
    .catch_unwind()
    .await;
    let start_report_retention = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
        .map(|artifact| {
            std::fs::copy(
                &start_report,
                std::path::PathBuf::from(artifact).join("public-started.json"),
            )
        })
        .transpose();
    if let Err(error) = &start_report_retention {
        eprintln!(
            "init report remains at {}: artifact retention failed: {error}",
            start_report.display()
        );
    }
    let run = match issued_run {
        Ok(run) => run,
        Err(error) => {
            eprintln!(
                "issued run coordinate could not be observed: {error}; cleanup ownership is unconfirmed; workspace and init report retained at {}",
                workspace.root.display()
            );
            if let Err(panic) = scenario {
                std::panic::resume_unwind(panic);
            }
            panic!("successful init did not expose its issued run coordinate: {error}");
        }
    };
    let run = run.trim();
    let stop_report = workspace.root.join("stopped.json");
    let stop_arguments = ["stop", "--run-id", run];
    let stopping = workspace.cli(&stop_arguments, Some(&stop_report));
    tokio::pin!(stopping);
    let mut late_replies = Vec::new();
    let mut late_failure = None;
    let stopped = if matches!(selected, History::Reply(_, _)) {
        // Finish buffered child continuations while public stop runs, rather
        // than holding an unanswered provider request across host retirement.
        // Defer any assertion until the independently owned stop has settled.
        let settling = AssertUnwindSafe(async {
            loop {
                let round = provider.next().await;
                late_replies.push(round.optional_output("reply-child"));
                round.finish_while_stopping();
            }
        })
        .catch_unwind();
        tokio::pin!(settling);
        tokio::select! {
            stopped = &mut stopping => stopped.unwrap(),
            failure = &mut settling => {
                late_failure = failure.err();
                stopping.await.unwrap()
            }
        }
    } else {
        stopping.await.unwrap()
    };
    let stopped = &stopped["result"]["value"];
    assert_eq!(stopped["kind"], "stopped");
    assert_eq!(stopped["run_id"], run);
    if let Some(expected_root) = expected_run_root {
        assert_eq!(stopped["run_root"], expected_root);
    }
    for stage in [
        "host_service_stopped",
        "host_lease_released",
        "compiler_retired",
        "tmux_removed",
    ] {
        assert_eq!(
            stopped["cleanup"][stage], true,
            "exact public stop confirms {stage}: {stopped}"
        );
    }
    assert!(stopped["cleanup"]["compiler_owner"].as_str().is_some());
    if matches!(selected, History::Reply(_, _)) {
        for round in provider.after_stop() {
            if scenario.is_ok() {
                assert_child_reply(&workspace, &round.output("reply-child"));
            }
            // On failure, after_stop still retains the queued provider body;
            // preserve the original scenario failure after confirmed cleanup.
        }
    }
    provider.finish().await;
    if let Some(artifact) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        let artifact = std::path::PathBuf::from(artifact);
        std::fs::copy(&stop_report, artifact.join("public-stopped.json")).unwrap();
    }
    if let Err(panic) = scenario {
        std::panic::resume_unwind(panic);
    }
    if let Some(panic) = late_failure {
        std::panic::resume_unwind(panic);
    }
    for output in late_replies {
        assert_child_reply(
            &workspace,
            &output.expect("only the terminal child's continuation races with stop"),
        );
    }
    start_report_retention.expect("retain init report after confirmed public cleanup");
    if matches!(selected, History::Commands) {
        retain_shared_compiler_evidence(&workspace, run, stopped);
    }
    std::fs::remove_dir_all(&workspace.root).unwrap();
}

// Read the closed trace only after public stop confirms retirement. A configured
// lane count is insufficient: join actual notebook compilations to that owner.
// The history is serial, so its requests can all use one lane.
fn retain_shared_compiler_evidence(workspace: &Workspace, run: &str, stopped: &Value) {
    use std::{collections::BTreeMap, fs, io::BufRead};

    let owner = Path::new(stopped["cleanup"]["compiler_owner"].as_str().unwrap());
    let service: Value =
        serde_json::from_slice(&fs::read(owner.join("owned-service.json")).unwrap()).unwrap();
    assert_eq!(
        service["owner_directory"],
        stopped["cleanup"]["compiler_owner"]
    );
    assert_eq!(service["complete"], true);
    assert_eq!(service["service_terminal"]["workers_retired"], true);
    assert_eq!(service["service_terminal"]["socket_retired"], true);
    let epoch = service["daemon_epoch"].as_str().unwrap();
    let daemon = service["daemon_pid"].as_u64().unwrap();

    let check_owner = |record: &Value| {
        assert_eq!(record["run_id"], run);
        assert_eq!(record["daemon_epoch"], epoch);
        assert_eq!(record["daemon_pid"], daemon);
    };
    let trace = workspace
        .path
        .join(".exomonad/logs")
        .join(format!("{run}-compiler.jsonl"));
    let mut boot = None;
    let mut initial_worker = None;
    let mut requests = BTreeMap::new();
    for line in std::io::BufReader::new(fs::File::open(trace).unwrap()).lines() {
        let event: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let fields = &event["fields"];
        match fields["message"].as_str() {
            Some("compiler daemon ready") => {
                check_owner(fields);
                assert_eq!(fields["producer"], service["producer"]);
                let workers = fields["workers"].as_u64().unwrap();
                let lanes = fields["lanes"].as_u64().unwrap();
                let cpus = fields["available_cpus"].as_u64().unwrap();
                assert_eq!(workers, 1);
                assert_eq!(lanes, cpus.clamp(1, 4));
                assert!(boot.replace((workers, lanes)).is_none());
            }
            Some("compiler worker ready") => {
                check_owner(fields);
                assert_eq!(fields["worker_slot"], 0);
                let lanes = fields["lanes"].as_u64().unwrap();
                let pid = fields["worker_pid"].as_u64().unwrap();
                assert!(pid > 0 && initial_worker.replace((pid, lanes)).is_none());
            }
            Some("compiler request finished")
                if event["span"]["request_mode"] == "world_cell_prepare"
                    && fields["exit_code"] == 0 =>
            {
                let span = &event["span"];
                check_owner(span);
                assert_eq!(span["worker"], 0);
                assert_eq!(span["execution_layer"], "physical");
                let lane = span["worker_lane"].as_u64().unwrap();
                let worker = span["worker_pid"].as_u64().unwrap();
                let (pid, lanes) = initial_worker.expect("worker precedes admissions");
                assert_eq!(worker, pid);
                assert!(lane < lanes);
                let admission = span["admission_id"].as_u64().unwrap();
                let ordinal = span["request_ordinal"].as_u64().unwrap();
                let receipt = json!({
                    "admission_id": admission, "request_ordinal": ordinal,
                    "worker_pid": worker, "worker_lane": lane,
                });
                assert!(requests.insert((admission, ordinal), receipt).is_none());
            }
            _ => {}
        }
    }
    let (workers, lanes) = boot.expect("one compiler daemon started for this run");
    let (pid, worker_lanes) = initial_worker.expect("a shared compiler worker started");
    assert_eq!(lanes, worker_lanes);
    assert!(
        requests.len() >= 2,
        "expected two distinct notebook preparations"
    );
    if let Some(artifact) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        let receipt = json!({
            "schema": 1, "run_id": run, "daemon_epoch": epoch, "daemon_pid": daemon,
            "workers": workers, "lanes": lanes, "initial_worker_pid": pid,
            "successful_cell_preparations": requests.into_values().collect::<Vec<_>>(),
        });
        fs::write(
            Path::new(&artifact).join("public-compiler.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_missing_startup_module_retains_terminal_and_cleanup() {
    startup_failure::missing_module().await;
}
