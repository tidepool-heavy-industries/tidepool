//! Real recursive model actors and native captures; only provider replies are scripted.

use super::hosted_test_context::HostedTestRuntime;
use super::test_campaign::{
    actor_output_origin, hosted_script_provider_with_envelopes, hosted_test_settings,
    next_hosted_script_round, require_ghc_compile_rejection, retained_committed_display_text,
    retained_replied_display_text, transcript_tool_operation, HostedScriptRound,
    COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
};
use super::*;
use harness::embedding::HostIdentity;
use harness::model::{AgentPath, CallId, OperationId, RequestId};
use serde_json::json;
use std::collections::VecDeque;

const SETUP: &str = include_str!("fixtures/m3_recursive_setup.hs");
const ROOT: &str = include_str!("fixtures/m3_recursive_root.hs");
const CHILD: &str = include_str!("fixtures/m3_recursive_child.hs");
const REFUSAL: &str = include_str!("fixtures/m3_recursive_grandchild_refusal.hs");
const GRANDCHILD_REPLY: &str = include_str!("fixtures/m3_recursive_grandchild_reply.hs");
const CHILD_REPLY: &str = include_str!("fixtures/m3_recursive_child_reply.hs");
const CLEANUP: &str = include_str!("fixtures/m3_recursive_cleanup.hs");
const FRESH_REQUEST: &str = include_str!("fixtures/m3_fresh_default_request.hs");
const FRESH_CLEANUP: &str = include_str!("fixtures/m3_fresh_default_cleanup.hs");
const ROOT_CALL: &str = "recursive-root-await";
const CHILD_CALL: &str = "recursive-child-await";

fn identity(round: &HostedScriptRound) -> HostIdentity {
    round.host_identity()
}

fn operation(host: &HostedTestRuntime, round: &HostedScriptRound, call: &str) -> OperationId {
    OperationId {
        origin: round.origin(),
        request: host
            .runtime
            .store()
            .embedded_round_frontier(&identity(round))
            .unwrap()
            .pending_head
            .expect("held provider request has an exact pending frontier"),
        call: CallId(call.into()),
    }
}

fn model_tool_receipt(round: &HostedScriptRound, call: &str) -> serde_json::Value {
    round.settled_output(call)
}

// Provider history intentionally omits semantic values. Inspect the exact
// retained native operation, and separately check its model projection.
fn canonical_tool_receipt(
    host: &HostedTestRuntime,
    issuer: &HostIdentity,
    original: &OperationId,
    model_round: &HostedScriptRound,
) -> serde_json::Value {
    let recorded = host
        .runtime
        .store()
        .inspect_embedded_result(issuer, original)
        .unwrap()
        .expect("the issuing operation retains its canonical result");
    assert_eq!(recorded.terminal, harness::store::TerminalOutcome::Success);
    assert_eq!(
        recorded.output_format,
        harness::provider::OutputFormat::NativeReceiptV1
    );
    let projected = super::embedded_policy::project_retained_result(&recorded, original)
        .unwrap()
        .expect("the native envelope owner validates its version and exact operation");
    assert_eq!(model_tool_receipt(model_round, &original.call.0), projected);
    let envelope: serde_json::Value =
        serde_json::from_str(recorded.item.0["output"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["nativeResult"]["kind"], "workbench");
    let canonical = envelope["nativeResult"]["body"].clone();
    assert_eq!(canonical["status"], "committed", "{canonical}");
    assert_eq!(
        canonical["publication"]["status"], "published",
        "{canonical}"
    );
    let items = canonical["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{canonical}");
    assert_eq!(items[0]["status"], "committed", "{canonical}");
    assert_eq!(
        items[0]["presentation"]["status"], "published",
        "{canonical}"
    );
    assert!(items[0].get("value").is_some(), "{canonical}");
    assert!(projected["items"][0].get("value").is_none(), "{projected}");
    canonical
}

fn assert_canonical_command_success(
    host: &HostedTestRuntime,
    issuer: &HostIdentity,
    original: &OperationId,
    model_round: &HostedScriptRound,
) -> String {
    let canonical = canonical_tool_receipt(host, issuer, original, model_round);
    let item = &canonical["items"][0];
    let bindings = item["installedBindings"].as_array().unwrap();
    assert!(bindings.is_empty(), "{canonical}");
    assert_eq!(canonical["publication"]["bindings"], json!([]));
    let facts = &item["value"];
    assert_eq!(facts["state"], "Finished", "{canonical}");
    assert_eq!(facts["successful"], true, "{canonical}");
    assert_eq!(
        facts["outcome"],
        json!({"tag": "OutcomeExited", "contents": 0}),
        "{canonical}"
    );
    assert_eq!(facts["cleanup"], "CleanupClean", "{canonical}");
    facts["session_id"].as_str().unwrap().to_owned()
}

async fn next(
    host: &HostedTestRuntime,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: &mut VecDeque<HostedScriptRound>,
    actor: &AgentPath,
) -> HostedScriptRound {
    host.context
        .while_root_live(
            "recursive provider barrier",
            next_hosted_script_round(requests, pending, actor),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn next_descendant(
    host: &HostedTestRuntime,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: &mut VecDeque<HostedScriptRound>,
    parent: ActorRef,
    context_parent: Option<ActorRef>,
    expected_model: &str,
    parent_operation: &OperationId,
) -> (ActorRef, HostedScriptRound) {
    pending_claim(host, parent_operation);
    let round = match pending.pop_front() {
        Some(round) => round,
        None => host
            .context
            .while_root_live(
                "recursive descendant provider barrier",
                tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
                    let mut poll = tokio::time::interval(Duration::from_millis(10));
                    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            round = requests.recv() => break round,
                            _ = poll.tick() => {
                                pending_claim(host, parent_operation);
                                for node in host.context.forest.inspect_host_graph().await.unwrap() {
                                    if node.creator == Some(parent) && node.context_parent == context_parent {
                                        let installation = host.context.observer.installation(node.actor).await;
                                        if let Some(terminal) = installation.actor.terminal().get() {
                                            panic!("captured descendant {} retired before its provider turn: {:?}: {}",
                                                node.actor, terminal.kind, terminal.summary);
                                        }
                                    }
                                }
                            },
                        }
                    }
                }),
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .expect("admitted descendant requests the provider")
            .expect("provider observer is live"),
    };
    let origin = identity(&round);
    let graph = host.context.forest.inspect_host_graph().await.unwrap();
    let node = graph
        .iter()
        .find(|node| {
            host.context
                .binding(node.actor)
                .and_then(|binding| binding.conversation())
                .is_some_and(|conversation| conversation.identity() == &origin)
        })
        .expect("provider origin belongs to one actual hosted actor");
    assert_eq!(node.creator, Some(parent));
    assert_eq!(node.supervisor_parent, Some(parent));
    assert_eq!(node.context_parent, context_parent);
    assert!(node.model_actor);
    assert!(node.bound_worktree.is_some());
    assert_eq!(
        round.request.model, expected_model,
        "the descendant request uses its authored model selection"
    );
    (node.actor, round)
}

fn transcript(round: &HostedScriptRound) -> Vec<harness::item::Item> {
    round
        .request
        .input
        .iter()
        .filter(|item| !item.is_configuration_update())
        .cloned()
        .collect()
}

fn captured(
    round: &HostedScriptRound,
    expected_model: &str,
    prefix: &[harness::item::Item],
    excluded_call: &str,
) {
    assert_eq!(
        round.request.model, expected_model,
        "captured history projects into the selected descendant model"
    );
    let retained = transcript(round);
    let text = serde_json::to_string(&retained).unwrap();
    let cross_model = prefix
        .iter()
        .any(|item| item.0["encrypted_content"] == "synthetic-opaque-gpt-6.1-sol");
    if cross_model {
        let parent_users = prefix
            .iter()
            .filter(|item| item.0["role"] == "user")
            .collect::<Vec<_>>();
        let child_users = retained
            .iter()
            .filter(|item| item.0["role"] == "user")
            .collect::<Vec<_>>();
        assert!(
            child_users.starts_with(&parent_users),
            "original user history survives capture"
        );
        assert!(text.contains("Store-generated model portability note"));
        assert!(text.contains("Source origin/hash"));
        assert!(text.contains("visible-provider-history-gpt-6.1-sol"));
        assert!(!text.contains("synthetic-opaque-gpt-6.1-sol"));
        assert!(!text.contains("encrypted_content"));
        assert!(!text.contains("logprobs"));
    } else {
        assert!(
            retained.starts_with(prefix),
            "same-model native parent prefix survives capture"
        );
    }
    assert!(
        transcript_tool_operation(&retained, excluded_call).is_none(),
        "BeforeCall excludes the unfinished invocation"
    );
    assert!(text.contains("recursive-setup"));
    assert!(text.contains("recursiveSeed"));
}

fn pending_claim(host: &HostedTestRuntime, operation: &OperationId) {
    let claims = host.runtime.store().claims(&operation.call).unwrap();
    let exact = claims
        .iter()
        .filter(|claim| claim.operation == *operation && claim.request == operation.request)
        .collect::<Vec<_>>();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].state, harness::store::ClaimState::Pending);
}

fn unsettled(round: &HostedScriptRound, call: &str) {
    assert!(!round.request.input.iter().any(|item| {
        item.0["call_id"] == call
            && matches!(
                item.0["type"].as_str(),
                Some("custom_tool_call_output" | "function_call_output")
            )
    }));
}

async fn parked(
    host: &HostedTestRuntime,
    actor: &exomonad_actor::LocalActorRef,
    operation: &OperationId,
) {
    let harness::model::ConversationIdentity::Embedded {
        run,
        actor: path,
        incarnation,
    } = &operation.origin
    else {
        panic!("embedded pending operation required")
    };
    let context = exomonad_tool::ToolInvocationContext {
        origin: exomonad_tool::ToolInvocationOrigin::Model(
            embedded_harness::original_operation(
                &HostIdentity {
                    run: run.clone(),
                    actor: path.clone(),
                    incarnation: incarnation.clone(),
                },
                operation,
            )
            .unwrap(),
        ),
        call_id: operation.call.0.clone(),
        namespace: None,
    };
    host.context
        .while_root_live(
            "recursive typed settlement is parked",
            tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
                let mut poll = tokio::time::interval(Duration::from_millis(10));
                poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    poll.tick().await;
                    pending_claim(host, operation);
                    if actor.hosted_workbench_waiting(&context).is_some() {
                        break;
                    }
                }
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .expect("held descendant response keeps its ancestor's native Watch parked");
}

async fn yield_pending(
    host: &HostedTestRuntime,
    round: HostedScriptRound,
    call: &str,
    operation: &OperationId,
) {
    let request = issuing_request(host, &round);
    let yield_operation = OperationId {
        origin: round.origin(),
        request: request.clone(),
        call: CallId(call.into()),
    };
    round.function(call, "yield", json!({"until": null}));
    host.context
        .while_root_live(
            "recursive Engine yield is persisted",
            tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
                let mut poll = tokio::time::interval(Duration::from_millis(10));
                poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    poll.tick().await;
                    pending_claim(host, operation);
                    let claims = host.runtime.store().claims(&yield_operation.call).unwrap();
                    if !claims
                        .iter()
                        .any(|claim| claim.operation == yield_operation && claim.request == request)
                    {
                        continue;
                    }
                    pending_claim(host, &yield_operation);
                    if host
                        .runtime
                        .store()
                        .replay_turns(&request)
                        .unwrap()
                        .iter()
                        .any(|turn| {
                            turn.request == request
                                && turn.model_response.items.iter().any(|item| {
                                    item.0["type"] == "function_call"
                                        && item.0["name"] == "yield"
                                        && item.0["call_id"] == call
                                })
                        })
                    {
                        break;
                    }
                }
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .expect("yield is recorded before a scripted descendant response is released");
}

fn issuing_request(host: &HostedTestRuntime, round: &HostedScriptRound) -> RequestId {
    host.runtime
        .store()
        .embedded_round_frontier(&identity(round))
        .unwrap()
        .pending_head
        .expect("provider request has its issuing frontier")
}

fn worktree_registry(host: &HostedTestRuntime) -> exomonad_worktree::WorktreeRegistry {
    let root = actor_worktree_storage_root(
        &host.context.config.workspace,
        host.context.config.run_directory.path(),
    )
    .unwrap();
    let anchor = tidepool_atomic_write::DirectoryAnchor::open_existing(root).unwrap();
    exomonad_worktree::WorktreeRegistry::open(&anchor, "registry").unwrap()
}

fn workspace_provenance(host: &HostedTestRuntime, child: &str, grandchild: &str) {
    let registry = worktree_registry(host);
    let child_id = exomonad_worktree::WorktreeId::from_raw(child.to_owned());
    let child = registry.get(&child_id).unwrap().unwrap();
    let grandchild = registry
        .get(&exomonad_worktree::WorktreeId::from_raw(
            grandchild.to_owned(),
        ))
        .unwrap()
        .unwrap();
    assert_eq!(
        child.origin,
        exomonad_worktree::WorktreeOrigin::CurrentRepository
    );
    assert_eq!(
        child.source_repository,
        std::fs::canonicalize(&host.context.config.workspace).unwrap()
    );
    assert_eq!(
        grandchild.origin,
        exomonad_worktree::WorktreeOrigin::Worktree(child_id)
    );
    assert_eq!(grandchild.source_repository, child.cwd);
}

fn replied(round: &HostedScriptRound, call: &str) {
    let receipt = round.settled_output(call);
    assert_eq!(receipt["status"], "replied", "{receipt}");
    assert_eq!(receipt["publication"]["status"], "published", "{receipt}");
    let items = receipt["items"].as_array().unwrap();
    assert!(
        items.iter().all(|item| item["status"] == "committed"),
        "{receipt}"
    );
    assert_eq!(
        items.last().unwrap()["terminalTransfer"],
        "replyAccepted",
        "{receipt}"
    );
}

async fn stopped(host: &HostedTestRuntime, actor: ActorRef, parent: ActorRef) {
    let installation = host.context.observer.installation(actor).await;
    assert!(installation.checkpoint);
    assert_eq!(installation.context_parent, Some(parent));
    let terminal = installation.actor.terminal();
    tokio::time::timeout(Duration::from_secs(30), terminal.wait())
        .await
        .expect("explicit stop retires the exact descendant");
    let cleanup = terminal
        .cleanup()
        .expect("retirement retains cleanup evidence");
    assert_eq!(cleanup.actor(), actor);
    assert!(cleanup.is_confirmed(), "{cleanup:?}");
}

async fn command_cleanup(host: &HostedTestRuntime, actor: ActorRef) {
    host.context
        .config
        .command_resources
        .as_ref()
        .unwrap()
        .seal_producer(
            &exomonad_node::command_resources::CommandActorIdentity::new(
                actor.id.0,
                actor.incarnation.0,
            ),
        )
        .await
        .expect("the exact actor has no active commands or retained resource allocations");
}

fn prepared_default_sol_workspace(config: &mut super::test_campaign::FixtureProject) {
    super::scaffold_admission_tests::prepared_scaffold(config);
    super::test_campaign::configure_command_path(config);
    let owner = exomonad_node::command_resources::CommandResources::delegated(
        exomonad_node::command_resources::CommandResourcePolicy {
            general_bytes: 2 * exomonad_node::command_resources::GIB,
            protected_bytes: 0,
            swap_max_bytes: 0,
            ..Default::default()
        },
    )
    .expect("the isolated test cgroup delegates production command resources");
    config.command_resources = Some(
        exomonad_node::command_resources::CommandResourceClient::local(
            owner,
            exomonad_node::command_resources::CommandRunIdentity::new("isolated-test".into(), 1)
                .unwrap(),
        )
        .unwrap(),
    );
    config.model =
        exomonad_actor::Model::for_backend(exomonad_actor::Backend::OpenAIPlan, "gpt-6.1-sol");
    config.jev = Some(std::sync::Arc::new(super::test_campaign::FixtureJev));
    crate::exomonad::edit_fixture_project_config(&config.workspace.join(".exomonad"), |project| {
        project.defaults.model =
            exomonad_actor::Model::for_backend(exomonad_actor::Backend::OpenAIPlan, "gpt-6.1-sol");
        project.models.insert(
            "luna".into(),
            exomonad_actor::Model::for_backend(exomonad_actor::Backend::OpenAIPlan, "gpt-6-luna"),
        );
        project.defaults.reasoning =
            exomonad_actor::Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAILow);
    });
}

#[tokio::test]
#[ignore = "requires production hosted compiler and prepared runtime inputs"]
async fn production_harness_recursive_captured_helper_and_typed_replies() {
    let files = tempfile::TempDir::new().unwrap();
    let settings = hosted_test_settings(&files, 3);
    let (provider, mut requests) = hosted_script_provider_with_envelopes();
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        prepared_default_sol_workspace(config);
    })
    .await
    .expect("production preparation and host startup succeed");
    host.run_scenario(|host| {
        Box::pin(async move {
            host.assert_source_workspace_original_handoff().await;
            let root_actor = host.context.actor.identity();
            let root_path = AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.http_input("Run the recursive captured-helper scenario.")
                .await
                .unwrap();
            let mut root = next(host, &mut requests, &mut pending, &root_path).await;
            assert_eq!(root.request.model, "gpt-6.1-sol");
            root.call("recursive-setup", SETUP);
            root = next(host, &mut requests, &mut pending, &root_path).await;
            root.assert_authored_value(
                &host.runtime.store(),
                &actor_output_origin(host.runtime.run_identity(), root_actor),
                "recursive-setup",
                "True",
            );
            let root_prefix = transcript(&root);
            let root_operation = operation(host, &root, ROOT_CALL);
            root.concurrent_call(ROOT_CALL, ROOT);
            let root_wait = next(host, &mut requests, &mut pending, &root_path).await;
            unsettled(&root_wait, ROOT_CALL);
            let (child_actor, mut child) = next_descendant(
                host,
                &mut requests,
                &mut pending,
                root_actor,
                Some(root_actor),
                "gpt-6-luna",
                &root_operation,
            )
            .await;
            captured(&child, "gpt-6-luna", &root_prefix, ROOT_CALL);
            assert_eq!(transcript(&root_wait)[..root_prefix.len()], root_prefix);
            let native_turns = host
                .runtime
                .store()
                .replay_turns(&root_operation.request)
                .unwrap();
            assert!(
                native_turns
                    .iter()
                    .flat_map(|turn| &turn.model_response.items)
                    .any(|item| item.0["encrypted_content"] == "synthetic-opaque-gpt-6.1-sol"),
                "portability leaves the original native response envelope in Store"
            );
            let child_path = identity(&child).actor;
            let shell_issuer = identity(&child);
            let shell_operation = operation(host, &child, "recursive-default-bash");
            child.function(
                "recursive-default-bash",
                "bash",
                json!({
                    "cmd": "printf captured-default-shell", "workdir": null,
                    "environment": null, "memory_mib": null, "tty": null, "stdin": null,
                    "yield_time_ms": 30000, "max_output_bytes": 2048,
                    "intent": "exercise the shipped workspace shell before the typed reply",
                }),
            );
            child = next(host, &mut requests, &mut pending, &child_path).await;
            let binding = assert_canonical_command_success(host, &shell_issuer, &shell_operation, &child);
            let shell = model_tool_receipt(&child, "recursive-default-bash");
            assert!(
                shell.to_string().contains("captured-default-shell"),
                "{shell}"
            );
            child.call("recursive-default-command-proof", &format!(
                "lookedUpJob <- Cmd.lookupJob (pack {binding:?})\nterminal <- Cmd.await lookedUpJob\ndisplay (Cmd.commandOutcome (Cmd.commandResult terminal) == Cmd.CommandExited 0 && Cmd.commandCleanup (Cmd.commandResult terminal) == Cmd.CommandClean)"
            ));
            child = next(host, &mut requests, &mut pending, &child_path).await;
            child.assert_authored_value(
                &host.runtime.store(),
                &actor_output_origin(host.runtime.run_identity(), child_actor),
                "recursive-default-command-proof",
                "True",
            );
            let child_prefix = transcript(&child);
            let child_operation = operation(host, &child, CHILD_CALL);
            child.concurrent_call(CHILD_CALL, CHILD);
            let child_wait = next(host, &mut requests, &mut pending, &child_path).await;
            unsettled(&child_wait, CHILD_CALL);
            let (grandchild_actor, mut grandchild) = next_descendant(
                host,
                &mut requests,
                &mut pending,
                child_actor,
                Some(child_actor),
                "gpt-6-luna",
                &child_operation,
            )
            .await;
            captured(&grandchild, "gpt-6-luna", &child_prefix, CHILD_CALL);
            let grandchild_path = identity(&grandchild).actor;
            let graph = host.context.forest.inspect_host_graph().await.unwrap();
            assert_eq!(graph.len(), 3);
            assert!(graph.iter().all(|node| node.model_actor));
            let child_worktree = &graph
                .iter()
                .find(|node| node.actor == child_actor)
                .unwrap()
                .bound_worktree;
            let grandchild_worktree = &graph
                .iter()
                .find(|node| node.actor == grandchild_actor)
                .unwrap()
                .bound_worktree;
            assert!(child_worktree.is_some());
            assert!(grandchild_worktree.is_some());
            assert_ne!(
                child_worktree, grandchild_worktree,
                "distinct actual fork worktrees"
            );
            workspace_provenance(
                host,
                child_worktree.as_deref().unwrap(),
                grandchild_worktree.as_deref().unwrap(),
            );
            let child_installation = host.context.observer.installation(child_actor).await;
            parked(host, &host.context.actor, &root_operation).await;
            parked(host, &child_installation.actor, &child_operation).await;
            yield_pending(host, root_wait, "recursive-root-yield", &root_operation).await;
            yield_pending(host, child_wait, "recursive-child-yield", &child_operation).await;

            grandchild.call("recursive-leaf-refusal", REFUSAL);
            grandchild = next(host, &mut requests, &mut pending, &grandchild_path).await;
            let refusal = grandchild.settled_output("recursive-leaf-refusal");
            require_ghc_compile_rejection(
                &refusal,
                &["ForkAgent OpenAI", "is not a member of the type-level list"],
            )
            .expect("leaf's narrow effect row refuses checkpoint before any launch");
            assert_eq!(refusal["status"], "rejected", "{refusal}");
            assert_eq!(
                refusal["publication"],
                json!({"status": "notPublished", "reason": "rejected"}),
                "{refusal}"
            );
            assert_eq!(refusal["items"].as_array().unwrap().len(), 1, "{refusal}");
            assert_eq!(
                host.context
                    .forest
                    .inspect_host_graph()
                    .await
                    .unwrap()
                    .len(),
                3
            );
            pending_claim(host, &root_operation);
            pending_claim(host, &child_operation);
            grandchild.call("recursive-leaf-reply", GRANDCHILD_REPLY);
            grandchild = next(host, &mut requests, &mut pending, &grandchild_path).await;
            replied(&grandchild, "recursive-leaf-reply");
            assert_eq!(
                retained_replied_display_text(
                    &host.runtime.store(),
                    &actor_output_origin(host.runtime.run_identity(), grandchild_actor),
                    &grandchild.settled_output("recursive-leaf-reply")
                ),
                "True",
                "the leaf forces both nominal request inputs and the captured native helper"
            );
            grandchild.finish();

            let mut child = next(host, &mut requests, &mut pending, &child_path).await;
            assert_eq!(
                child.settled_output("recursive-child-yield"),
                json!({"reason": "tool_result", "ready_results": [&child_operation]})
            );
            child.assert_authored_value(
                &host.runtime.store(),
                &actor_output_origin(host.runtime.run_identity(), child_actor),
                CHILD_CALL,
                "True",
            );
            pending_claim(host, &root_operation);
            child.call("recursive-child-reply", CHILD_REPLY);
            child = next(host, &mut requests, &mut pending, &child_path).await;
            replied(&child, "recursive-child-reply");
            assert_eq!(
                retained_replied_display_text(
                    &host.runtime.store(),
                    &actor_output_origin(host.runtime.run_identity(), child_actor),
                    &child.settled_output("recursive-child-reply")
                ),
                "True"
            );
            stopped(host, grandchild_actor, child_actor).await;
            child.finish();

            root = next(host, &mut requests, &mut pending, &root_path).await;
            assert_eq!(
                root.settled_output("recursive-root-yield"),
                json!({"reason": "tool_result", "ready_results": [&root_operation]})
            );
            root.assert_authored_value(
                &host.runtime.store(),
                &actor_output_origin(host.runtime.run_identity(), root_actor),
                ROOT_CALL,
                "True",
            );
            assert_eq!(root.request.model, "gpt-6.1-sol");
            root.call("recursive-cleanup", CLEANUP);
            root = next(host, &mut requests, &mut pending, &root_path).await;
            root.assert_authored_value(
                &host.runtime.store(),
                &actor_output_origin(host.runtime.run_identity(), root_actor),
                "recursive-cleanup",
                "True",
            );
            stopped(host, child_actor, root_actor).await;
            command_cleanup(host, child_actor).await;
            root.finish();
        })
    })
    .await;
}

/// FreshCtx exercises the shipped original toolset without model portability.
#[tokio::test]
#[ignore = "requires production hosted compiler and prepared runtime inputs"]
async fn production_harness_fresh_default_workspace_shell_and_typed_text_reply() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 2);
    let (provider, mut requests) = hosted_script_provider_with_envelopes();
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        prepared_default_sol_workspace(config)
    })
    .await
    .expect("the shipped workspace prepares its exact original");
    host.run_scenario(|host| { Box::pin(async move {
        host.assert_source_workspace_original_handoff().await;
        host.http_input("Exercise a fresh full-default child and its typed Text reply.").await.unwrap();
        let root_actor = host.context.actor.identity();
        let root_path = AgentPath("/root".into());
        let mut pending = VecDeque::new();
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        assert_eq!(root.request.model, "gpt-6.1-sol");
        let operation = operation(host, &root, "fresh-default-request");
        root.concurrent_call("fresh-default-request", FRESH_REQUEST);
        let root_wait = next(host, &mut requests, &mut pending, &root_path).await;
        unsettled(&root_wait, "fresh-default-request");
        let (child_actor, child) = next_descendant(
            host, &mut requests, &mut pending, root_actor, None, "gpt-6-luna", &operation,
        ).await;
        let child_path = identity(&child).actor;
        assert!(!serde_json::to_string(&child.request.input).unwrap()
            .contains("visible-provider-history-gpt-6.1-sol"), "FreshCtx excludes parent history");
        let installation = host.context.observer.installation(child_actor).await;
        assert!(!installation.checkpoint);
        for name in ["bash", "haskell_sync", "haskell", "submit_review"] {
            assert!(installation.tools.iter().any(|tool| tool.name() == name),
                "the actual default workspace installs {name}");
        }
        let graph = host.context.forest.inspect_host_graph().await.unwrap();
        let child_node = graph.iter().find(|node| node.actor == child_actor).unwrap();
        assert!(child_node.bound_worktree.is_some());
        let worktree = worktree_registry(host).get(&exomonad_worktree::WorktreeId::from_raw(
            child_node.bound_worktree.as_ref().unwrap().clone(),
        )).unwrap().unwrap();
        assert_eq!(worktree.origin, exomonad_worktree::WorktreeOrigin::CurrentRepository);
        assert_ne!(worktree.cwd, host.context.config.workspace);
        assert_eq!(worktree.source_repository, std::fs::canonicalize(&host.context.config.workspace).unwrap());
        yield_pending(host, root_wait, "fresh-default-yield", &operation).await;
        let terminal = installation.actor.terminal();
        child.call("fresh-default-input", "let inputText = sessionInput :: Text\ndisplay (inputText == \"return fresh-default-native-reply\")");
        let child = tokio::select! {
            biased;
            terminal = terminal.wait() => panic!("fresh default child retired while binding its request input: {:?}: {}", terminal.kind, terminal.summary),
            child = next(host, &mut requests, &mut pending, &child_path) => child,
        };
        child.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), child_actor), "fresh-default-input", "True");
        let shell_issuer = identity(&child);
        let shell_operation = self::operation(host, &child, "fresh-default-bash");
        child.function("fresh-default-bash", "bash", json!({
            "cmd": "printf fresh-default-shell", "workdir": null, "environment": null,
            "memory_mib": null, "tty": null, "stdin": null, "yield_time_ms": 30000,
            "max_output_bytes": 2048, "intent": "execute the full default workspace command closure",
        }));
        let child = tokio::select! {
            biased;
            terminal = terminal.wait() => panic!("fresh default child retired after bash: {:?}: {}", terminal.kind, terminal.summary),
            child = next(host, &mut requests, &mut pending, &child_path) => child,
        };
        assert_canonical_command_success(host, &shell_issuer, &shell_operation, &child);
        let shell = model_tool_receipt(&child, "fresh-default-bash");
        assert!(shell.to_string().contains("fresh-default-shell"), "{shell}");
        child.call("fresh-default-reply", "respond (\"fresh-default-native-reply\" :: Text)");
        let child = tokio::select! {
            biased;
            terminal = terminal.wait() => panic!("fresh default child retired before its typed reply: {:?}: {}", terminal.kind, terminal.summary),
            child = next(host, &mut requests, &mut pending, &child_path) => child,
        };
        replied(&child, "fresh-default-reply");
        child.finish();
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), "fresh-default-request", "True");
        assert_eq!(root.settled_output("fresh-default-yield"),
            json!({"reason": "tool_result", "ready_results": [&operation]}));
        root.call("fresh-default-cleanup", FRESH_CLEANUP);
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), "fresh-default-cleanup", "True");
        let terminal = installation.actor.terminal();
        tokio::time::timeout(Duration::from_secs(30), terminal.wait()).await.unwrap();
        assert!(terminal.cleanup().unwrap().is_confirmed());
        command_cleanup(host, child_actor).await;
        root.finish();
    }) }).await;
}

/// Guarded review acceptance uses the installed named tool, not its opaque presenter.
#[tokio::test]
async fn production_review_tool_retains_request_scope_and_fresh_consumer() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 3);
    let (provider, mut requests) = hosted_script_provider_with_envelopes();
    let mut authored = Vec::new();
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        prepared_default_sol_workspace(config);
        super::test_campaign::commit_workspace(&config.workspace);
        let git = exomonad_worktree::GitCli::new();
        authored.push(
            git.try_read(&config.workspace, &["rev-parse", "HEAD"])
                .unwrap()
                .trimmed()
                .to_owned(),
        );
        for body in ["original review\n", "revised review\n"] {
            std::fs::write(config.workspace.join("review-fixture.txt"), body).unwrap();
            super::test_campaign::commit_workspace(&config.workspace);
            authored.push(
                git.try_read(&config.workspace, &["rev-parse", "HEAD"])
                    .unwrap()
                    .trimmed()
                    .to_owned(),
            );
        }
    })
    .await
    .expect("the shipped workspace and real command resources prepare");
    let [base, first, revised]: [String; 3] = authored.try_into().unwrap();
    assert_ne!(base, first);
    assert_ne!(first, revised);
    assert_ne!(base, revised);
    host.run_scenario(|host| Box::pin(async move {
        host.http_input("Exercise exact review, request reuse, and a fresh bound grandchild.").await.unwrap();
        let root_actor = host.context.actor.identity();
        let root_path = AgentPath("/root".into());
        let mut pending = VecDeque::new();
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        root.call("review-setup", &format!(
            "import qualified Tidepool.Agent.Reply as Reply\nlet baseOid = GitOid {base:?}\nlet firstOid = GitOid {first:?}\nlet revisedOid = GitOid {revised:?}\n{}",
            include_str!("fixtures/review_named_setup.hs"),
        ));
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        let first_id: i64 = retained_committed_display_text(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), &root.settled_output("review-setup")).parse().unwrap();
        let graph = host.context.forest.inspect_host_graph().await.unwrap();
        let reviewer = graph.iter().find(|node| node.creator == Some(root_actor) && node.model_actor).unwrap();
        let reviewer_actor = reviewer.actor;
        assert_eq!(reviewer.supervisor_parent, Some(root_actor));
        assert_eq!(reviewer.context_parent, None);
        let reviewer_path = host.context.binding(reviewer_actor).unwrap().conversation().unwrap().identity().actor.clone();
        let child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        assert!(child.request.input.iter().all(|item| !item.0.to_string().contains("let baseOid")), "FreshCtx excludes root notebook history");
        child.function("review-exact", "submit_review", json!({
            "expectedRequestId": first_id, "expectedCandidateOid": first,
            "submittedChecks": ["native inspection"], "submittedRationale": "native exact acceptance",
        }));
        let child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        replied(&child, "review-exact");
        child.finish();
        root.call("review-first-proof", include_str!("fixtures/review_named_first_acceptance.hs"));
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), "review-first-proof", "True");
        root.call("review-reuse", include_str!("fixtures/review_named_reuse.hs"));
        let mut root = next(host, &mut requests, &mut pending, &root_path).await;
        let assigned_id: i64 = retained_committed_display_text(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), &root.settled_output("review-reuse")).parse().unwrap();
        assert_ne!(first_id, assigned_id);
        let mut child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        for (call, request_id, candidate, refusal) in [
            ("review-stale-id", first_id, revised.as_str(), json!({"tag":"RequestIdMismatch", "contents":assigned_id})),
            ("review-wrong-oid", assigned_id, first.as_str(), json!({"tag":"CandidateOidMismatch", "contents":revised})),
        ] {
            let refusal_issuer = identity(&child);
            let refusal_operation = operation(host, &child, call);
            child.function(call, "submit_review", json!({
                "expectedRequestId": request_id, "expectedCandidateOid": candidate,
                "submittedChecks": ["native revised inspection"], "submittedRationale": "native assigned acceptance",
            }));
            child = next(host, &mut requests, &mut pending, &reviewer_path).await;
            let result = canonical_tool_receipt(host, &refusal_issuer, &refusal_operation, &child);
            assert_eq!(result["items"][0]["value"], refusal, "{result}");
            let pending_call = format!("{call}-pending");
            root.call(&pending_call, "state <- pollResponse assignedReview\ndisplay (case state of { ResponsePending _ -> True; _ -> False })");
            root = next(host, &mut requests, &mut pending, &root_path).await;
            root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), &pending_call, "True");
        }
        let advance_issuer = identity(&child);
        let advance_operation = operation(host, &child, "review-advance");
        child.function("review-advance", "bash", json!({
            "cmd": format!("git merge --ff-only {revised} && printf dirty > review-fixture.txt"),
            "workdir": null, "environment": null, "memory_mib": null, "tty": null,
            "stdin": null, "yield_time_ms": 30000, "max_output_bytes": 2048,
            "intent": "advance the exact retained reviewer and introduce a dirty working file",
        }));
        child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        assert_canonical_command_success(host, &advance_issuer, &advance_operation, &child);
        let dirty_issuer = identity(&child);
        let dirty_operation = operation(host, &child, "review-dirty");
        child.function("review-dirty", "submit_review", json!({
            "expectedRequestId": assigned_id, "expectedCandidateOid": revised,
            "submittedChecks": ["native revised inspection"], "submittedRationale": "native assigned acceptance",
        }));
        child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        let dirty = canonical_tool_receipt(host, &dirty_issuer, &dirty_operation, &child);
        assert_eq!(dirty["items"][0]["value"], json!({"tag":"ReviewCheckoutDirty"}), "{dirty}");
        root.call("review-dirty-pending", "state <- pollResponse assignedReview\ndisplay (case state of { ResponsePending _ -> True; _ -> False })");
        root = next(host, &mut requests, &mut pending, &root_path).await;
        root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), "review-dirty-pending", "True");
        let restore_issuer = identity(&child);
        let restore_operation = operation(host, &child, "review-restore");
        child.function("review-restore", "bash", json!({
            "cmd": "git restore -- review-fixture.txt", "workdir": null, "environment": null,
            "memory_mib": null, "tty": null, "stdin": null, "yield_time_ms": 30000,
            "max_output_bytes": 2048, "intent": "restore the exact committed reviewer checkout",
        }));
        child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        assert_canonical_command_success(host, &restore_issuer, &restore_operation, &child);
        let operation = child.operation("review-fresh-consumer");
        child.concurrent_call("review-fresh-consumer", include_str!("fixtures/review_fresh_consumer.hs"));
        let child_wait = next(host, &mut requests, &mut pending, &reviewer_path).await;
        unsettled(&child_wait, "review-fresh-consumer");
        let (consumer_actor, consumer) = host.while_operation_succeeds(&operation,
            next_descendant(host, &mut requests, &mut pending, reviewer_actor, None, "gpt-6-luna", &operation),
        ).await.unwrap();
        let consumer_path = identity(&consumer).actor;
        let graph = host.context.forest.inspect_host_graph().await.unwrap();
        let node = graph.iter().find(|node| node.actor == consumer_actor).unwrap();
        assert_eq!(node.creator, Some(reviewer_actor));
        assert_eq!(node.supervisor_parent, Some(reviewer_actor));
        assert_eq!(node.context_parent, None);
        let seed = serde_json::to_string(&consumer.request.input).unwrap();
        assert!(seed.contains("Read the assigned Task in a fresh independent context."));
        assert!(!seed.contains("reviewer-private-history"));
        let registry = worktree_registry(host);
        let consumer_tree = registry.get(&exomonad_worktree::WorktreeId::from_raw(node.bound_worktree.clone().unwrap())).unwrap().unwrap();
        let reviewer_tree = registry.get(&exomonad_worktree::WorktreeId::from_raw(reviewer.bound_worktree.clone().unwrap())).unwrap().unwrap();
        assert_eq!(consumer_tree.origin, exomonad_worktree::WorktreeOrigin::Worktree(reviewer_tree.worktree_id.clone()));
        assert_eq!(consumer_tree.source_repository, reviewer_tree.cwd);
        yield_pending(host, child_wait, "review-consumer-yield", &operation).await;
        consumer.call("review-task-proof", &format!("let expectedSource = GitOid {base:?}\n{}", include_str!("fixtures/review_fresh_consumer_reply.hs")));
        let consumer = next(host, &mut requests, &mut pending, &consumer_path).await;
        replied(&consumer, "review-task-proof");
        assert_eq!(retained_replied_display_text(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), consumer_actor), &consumer.settled_output("review-task-proof")), "True");
        consumer.finish();
        let child = host.while_operation_succeeds(&operation,
            next(host, &mut requests, &mut pending, &reviewer_path),
        ).await.unwrap();
        child.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), reviewer_actor), "review-fresh-consumer", "True");
        child.call("review-consumer-cleanup", "stopped <- stopAgent consumer\ndisplay (case stopped of { StoppedNow -> True; AlreadyStopped -> True; _ -> False })");
        let child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        child.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), reviewer_actor), "review-consumer-cleanup", "True");
        let consumer_installation = host.context.observer.installation(consumer_actor).await;
        let terminal = consumer_installation.actor.terminal();
        tokio::time::timeout(Duration::from_secs(30), terminal.wait()).await.unwrap();
        assert!(terminal.cleanup().unwrap().is_confirmed());
        child.function("review-assigned", "submit_review", json!({
            "expectedRequestId": assigned_id, "expectedCandidateOid": revised,
            "submittedChecks": ["native revised inspection"], "submittedRationale": "native assigned acceptance",
        }));
        let child = next(host, &mut requests, &mut pending, &reviewer_path).await;
        replied(&child, "review-assigned");
        child.finish();
        root.call("review-final-proof", include_str!("fixtures/review_named_final_acceptance.hs"));
        let root = next(host, &mut requests, &mut pending, &root_path).await;
        root.assert_authored_value(&host.runtime.store(), &actor_output_origin(host.runtime.run_identity(), root_actor), "review-final-proof", "True");
        let reviewer_installation = host.context.observer.installation(reviewer_actor).await;
        let terminal = reviewer_installation.actor.terminal();
        tokio::time::timeout(Duration::from_secs(30), terminal.wait()).await.unwrap();
        assert!(terminal.cleanup().unwrap().is_confirmed());
        command_cleanup(host, reviewer_actor).await;
        command_cleanup(host, consumer_actor).await;
        root.finish();
    })).await;
}

/// Holds each provider round until the issuing actor's request has been observed.
struct SharedWorkerScript<'a> {
    host: &'a HostedTestRuntime,
    requests: tokio::sync::mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: VecDeque<HostedScriptRound>,
}

impl SharedWorkerScript<'_> {
    async fn round(&mut self, path: &AgentPath) -> HostedScriptRound {
        next(self.host, &mut self.requests, &mut self.pending, path).await
    }

    async fn display(
        &mut self,
        round: HostedScriptRound,
        actor: ActorRef,
        call: &str,
        source: &str,
    ) -> (HostedScriptRound, String) {
        let path = identity(&round).actor;
        round.call(call, source);
        let round = self.round(&path).await;
        let value = retained_committed_display_text(
            &self.host.runtime.store(),
            &actor_output_origin(self.host.runtime.run_identity(), actor),
            &round.settled_output(call),
        );
        (round, value)
    }

    async fn reply(&mut self, round: HostedScriptRound, call: &str, source: &str) {
        let path = identity(&round).actor;
        round.call(call, source);
        let round = self.round(&path).await;
        replied(&round, call);
        round.finish();
    }
}

struct WorkerForms {
    client: reqwest::Client,
    endpoint: String,
    secret: String,
    origin: harness::server::browser_contract::ActorOutputOrigin,
    query: Vec<(&'static str, String)>,
}

impl WorkerForms {
    fn new(host: &HostedTestRuntime, worker: ActorRef) -> Self {
        let settings = host.context.config.embedded.as_ref().unwrap();
        let secret =
            std::fs::read_to_string(settings.session_secret_file.as_ref().unwrap()).unwrap();
        let origin = actor_output_origin(host.runtime.run_identity(), worker);
        Self {
            client: reqwest::Client::builder()
                .timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET)
                .build()
                .unwrap(),
            endpoint: format!("http://{}/api/actor-form", host.context.service_address),
            secret,
            query: vec![
                ("run", origin.run.clone()),
                ("actor", origin.native_actor.to_string()),
                ("incarnation", origin.incarnation.to_string()),
            ],
            origin: (&origin).into(),
        }
    }

    async fn get(&self, suffix: &str, mount: Option<&str>) -> serde_json::Value {
        let mut url = reqwest::Url::parse(&format!("{}{suffix}", self.endpoint)).unwrap();
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in &self.query {
                query.append_pair(key, value);
            }
            if let Some(mount) = mount {
                query.append_pair("mount", mount);
            }
        }
        self.client.get(url).bearer_auth(self.secret.trim())
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn open(
        &self,
        host: &HostedTestRuntime,
        round: HostedScriptRound,
        call: &str,
        source: &str,
        label: &str,
    ) -> String {
        let operation = round.operation(call);
        round.call(call, source);
        host.while_operation_succeeds(
            &operation,
            tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
                loop {
                    let page = self.get("/pending", None).await;
                    let forms: Vec<_> = page["forms"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|form| form["state"] == "open")
                        .collect();
                    if let [form] = forms.as_slice() {
                        let mount = form["mountId"].as_str().unwrap();
                        let stored = self.get("", Some(mount)).await;
                        assert_eq!(stored["opening"]["origin"], json!(self.origin));
                        assert_eq!(stored["opening"]["form"]["root"]["label"], label);
                        return mount.to_owned();
                    }
                    assert!(forms.is_empty(), "worker has competing open forms: {page}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }),
        )
        .await
        .unwrap()
        .expect("requested worker form opened")
    }

    async fn submit(&self, mount: &str, answer: &str) {
        let response: serde_json::Value = self.client.post(format!("{}/submit", self.endpoint))
            .bearer_auth(self.secret.trim())
            .json(&json!({"origin": self.origin, "mountId": mount, "operationId": mount, "draft": {"f0": answer}}))
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(response["opening"]["mountId"], mount);
        assert_eq!(response["state"], "submitted");
    }
}

#[tokio::test]
async fn production_shared_worker_isolates_simultaneous_request_owners_and_replay() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 3);
    let (provider, requests) = hosted_script_provider_with_envelopes();
    let host =
        HostedTestRuntime::start_configured(&settings, &provider, prepared_default_sol_workspace)
            .await
            .unwrap();
    host.run_scenario(|host| Box::pin(async move {
        host.http_input("Exercise two request owners sharing a single worker.").await.unwrap();
        let root_actor = host.context.actor.identity();
        let root_path = AgentPath("/root".into());
        let mut script = SharedWorkerScript { host, requests, pending: VecDeque::new() };
        let root = script.round(&root_path).await;
        let (root, first) = script.display(root, root_actor, "shared-launch", include_str!("fixtures/shared_worker_setup.hs")).await;
        let first = exomonad_actor::RequestId(first.parse().unwrap());

        let graph = host.context.forest.inspect_host_graph().await.unwrap();
        let child = |label| {
            let node = graph.iter().find(|node| node.creator == Some(root_actor) && node.label == label).unwrap();
            assert!(node.model_actor);
            assert_eq!(node.supervisor_parent, Some(root_actor));
            let binding = host.context.binding(node.actor).unwrap();
            (node.actor, binding.conversation().unwrap().identity().actor.clone())
        };
        let (worker_actor, worker_path) = child("shared-worker");
        let (relay_actor, relay_path) = child("shared-relay");
        assert_ne!(worker_actor, relay_actor);
        let worker = script.round(&worker_path).await;
        let (worker, target_first) = script.display(worker, worker_actor, "shared-first-input",
            "import qualified Tidepool.Agent.Reply as Reply\nReply.RequestActive firstReply firstInput <- Reply.currentRequest @Int @Int\ndisplay (Reply.requestIdNumber (Reply.replyRequestId firstReply))").await;
        assert_eq!(target_first, first.0.to_string());
        let forms = WorkerForms::new(host, worker_actor);
        let first_gate = forms.open(host, worker, "shared-first-reply",
            "import qualified Tidepool.Form as F\nF.Submitted answer <- F.askUser (F.textInput \"First worker request\" Nothing)\nReply.reply firstReply (if answer == \"release first\" then firstInput + 1 else 0)", "First worker request").await;
        let relay = script.round(&relay_path).await;
        let (relay, forwarded) = script.display(relay, relay_actor, "shared-forward",
            include_str!("fixtures/shared_worker_forward.hs")).await;
        let forwarded = exomonad_actor::RequestId(forwarded.parse().unwrap());
        assert_ne!(first, forwarded);

        let graph = host.context.forest.inspect_host_graph().await.unwrap();
        let worker_node = graph.iter().find(|node| node.actor == worker_actor).unwrap();
        let mut admitted = worker_node.active_requests.clone();
        admitted.extend(&worker_node.queued_requests);
        admitted.sort();
        let mut expected = [first, forwarded];
        expected.sort();
        assert_eq!(admitted, expected);
        let (root, refused) = script.display(root, root_actor, "shared-first-pending",
            "outcome <- forgetResponse original\ndisplay (outcome == ResponseForgetPending)").await;
        assert_eq!(refused, "True");
        let (relay, refused) = script.display(relay, relay_actor, "shared-foreign",
            "denied <- forgetResponse foreignRequest\nown <- forgetResponse forwarded\ndisplay (denied == ResponseForgetRejected ReplyUnauthorized && own == ResponseForgetPending)").await;
        assert_eq!(refused, "True");

        forms.submit(&first_gate, "release first").await;
        let first_receipt = script.round(&worker_path).await;
        replied(&first_receipt, "shared-first-reply");
        let (root, released) = script.display(root, root_actor, "shared-first-forget",
            include_str!("fixtures/shared_worker_forget.hs")).await;
        assert_eq!(released, "True");
        let (relay, survivor) = script.display(relay, relay_actor, "shared-survivor",
            "stillLive <- forgetResponse forwarded\ndisplay (stillLive == ResponseForgetPending)").await;
        assert_eq!(survivor, "True");

        // A queued activation can be incorporated into the same provider
        // request as the previous tool result. Release only an older round.
        let installation = host.context.observer.installation(worker_actor).await;
        let included = match installation.runtime_observation.snapshot().activation_kind {
            exomonad_actor::ActorActivationKind::RequestActivated { request, activation_sequence }
                if request == forwarded => {
                    let conversation = host.context.binding(worker_actor).unwrap().conversation().unwrap();
                    matches!(
                        conversation.input_observation_by_operation(&format!("session:{}:{activation_sequence}", request.0)).unwrap(),
                        Some(harness::embedding::InputObservation::Included(_))
                    )
                }
            _ => false,
        };
        let worker = if included {
            first_receipt
        } else {
            first_receipt.finish();
            script.round(&worker_path).await
        };
        let (worker, second) = script.display(worker, worker_actor, "shared-survivor-input",
            "Reply.RequestActive survivingReply survivingInput <- Reply.currentRequest @Int @Int\ndisplay (Reply.requestIdNumber (Reply.replyRequestId survivingReply))").await;
        assert_eq!(second, forwarded.0.to_string());
        let survivor_gate = forms.open(host, worker, "shared-survivor-reply",
            "F.Submitted answer <- F.askUser (F.textInput \"Surviving worker request\" Nothing)\nReply.reply survivingReply (if answer == \"release survivor\" then survivingInput + 1 else 0)", "Surviving worker request").await;
        assert_ne!(survivor_gate, first_gate);
        forms.submit(&survivor_gate, "release survivor").await;
        let worker = script.round(&worker_path).await;
        replied(&worker, "shared-survivor-reply");
        worker.finish();
        let (relay, answer) = script.display(relay, relay_actor, "shared-survivor-result",
            include_str!("fixtures/shared_worker_survivor.hs")).await;
        assert_eq!(answer, "True");
        script.reply(relay, "shared-relay-reply", "respond answer").await;

        let (root, replay) = script.display(root, root_actor, "shared-replay",
            "Right replayed <- request @Int sharedWorker originalInput defaultRequestOptions\ndisplay (Reply.requestIdNumber (Reply.requestId replayed))").await;
        let replay = exomonad_actor::RequestId(replay.parse().unwrap());
        assert_ne!(replay, first);
        assert_ne!(replay, forwarded);
        let worker = script.round(&worker_path).await;
        let (worker, current) = script.display(worker, worker_actor, "shared-replay-input",
            "Reply.RequestActive replayReply replayInput <- Reply.currentRequest @Int @Int\ndisplay (Reply.requestIdNumber (Reply.replyRequestId replayReply))").await;
        assert_eq!(current, replay.0.to_string());
        script.reply(worker, "shared-replay-reply", "Reply.reply replayReply (replayInput + 1)").await;
        let (root, released) = script.display(root, root_actor, "shared-cleanup",
            include_str!("fixtures/shared_worker_cleanup.hs")).await;
        assert_eq!(released, "True");
        for actor in [relay_actor, worker_actor] {
            let installation = host.context.observer.installation(actor).await;
            let terminal = installation.actor.terminal();
            tokio::time::timeout(Duration::from_secs(30), terminal.wait()).await.unwrap();
            assert!(terminal.cleanup().unwrap().is_confirmed());
            command_cleanup(host, actor).await;
        }
        root.finish();
    })).await;
}
