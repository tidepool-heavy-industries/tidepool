//! Startup acceptance through the configured native host and its provider seam.

use super::hosted_test_context::HostedTestRuntime;
use super::test_campaign::{
    actor_output_origin, hosted_script_provider, hosted_test_settings, next_hosted_script_round,
    COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
};
use exomonad_actor::{InitialContextObservation, InitialContextState, JevCallFailure};
use harness::transport::ResponsesRequest;
use serde_json::Value;
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

struct HeldJudgment {
    packet: Value,
    answer: oneshot::Sender<bool>,
}

struct StartupJevGate(mpsc::UnboundedSender<HeldJudgment>);

impl exomonad_actor::JevBackend for StartupJevGate {
    fn ask(
        &self,
        packet: String,
    ) -> futures_util::future::BoxFuture<'_, Result<String, JevCallFailure>> {
        Box::pin(async move {
            let packet = serde_json::from_str(&packet)
                .map_err(|issue| JevCallFailure::JevMalformed(issue.to_string()))?;
            let (answer, waiting) = oneshot::channel();
            self.0
                .send(HeldJudgment { packet, answer })
                .map_err(|_| JevCallFailure::JevTransport("startup observer closed".into()))?;
            let answer = waiting
                .await
                .map_err(|_| JevCallFailure::JevTransport("startup gate abandoned".into()))?;
            Ok(serde_json::to_string(&answer).unwrap())
        })
    }
}

fn configure_startup(config: &mut super::ActorHostConfig, entry: &str, memory: &str) {
    let authored = config.workspace.join(".exomonad");
    std::fs::create_dir_all(authored.join("state")).unwrap();
    std::fs::write(
        authored.join("StartupSpec.hs"),
        include_str!("fixtures/startup_context_spec.hs"),
    )
    .unwrap();
    crate::exomonad::write_fixture_project_config(&authored, "test-model", |project| {
        project.launch.embedded = config.embedded.clone();
        project.haskell.source_roots = vec![".".into()];
        project.haskell.modules = vec!["StartupSpec".into()];
        project.haskell.spec = Some(format!("StartupSpec.{entry}"));
    });
    super::test_campaign::finalize_fixture_workspace(
        config,
        super::test_campaign::WorkspacePreparation::FreshScripted,
    )
    .unwrap();
    // State is a runtime input written after the selected source is frozen.
    std::fs::write(authored.join("state/startup-memory.txt"), memory).unwrap();
}

fn user_texts(input: &[harness::item::Item]) -> Vec<&str> {
    input
        .iter()
        .filter(|item| item.0["type"] == "message" && item.0["role"] == "user")
        .map(|item| {
            item.0["content"]
                .as_str()
                .expect("startup and activating input are ordinary text messages")
        })
        .collect()
}

pub(super) async fn assert_request_user_texts(
    host: &HostedTestRuntime,
    actor: exomonad_actor::ActorRef,
    request: &ResponsesRequest,
    expected_bodies: &[&str],
) {
    assert_input_user_texts(host, actor, &request.input, expected_bodies).await;
}

pub(super) async fn assert_input_user_texts(
    host: &HostedTestRuntime,
    actor: exomonad_actor::ActorRef,
    input: &[harness::item::Item],
    expected_bodies: &[&str],
) {
    let binding = host.context.binding(actor).unwrap();
    let store = host.context.runtime.store();
    let projected = store
        .embedded_conversation_history(binding.identity())
        .unwrap();
    let head = projected.head.as_ref().unwrap();
    let user_bodies = |items: &[(
        harness::model::RequestId,
        harness::item::ItemHash,
        harness::item::Item,
    )]| {
        items
            .iter()
            .filter(|(_, _, item)| item.0["type"] == "message" && item.0["role"] == "user")
            .map(|(_, _, item)| item.0["content"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(&user_texts(input)[1..], &expected_bodies[1..]);
    assert_eq!(user_texts(input), user_bodies(&projected.history));
    let retained = host
        .context
        .forest
        .initial_context_observation(actor)
        .await
        .unwrap();
    let reference = retained
        .publication
        .as_ref()
        .unwrap()
        .authored_reference
        .as_deref()
        .unwrap();
    let document = store.read_context(head).unwrap();
    assert!(document.blocks.iter().any(|block| matches!(block,
        harness::context::ContextBlock::Text { reference: Some(actual), role: harness::context::ContextRole::User, text, .. }
            if actual.as_str() == reference && text == expected_bodies[0])));
}

async fn observation(host: &HostedTestRuntime) -> InitialContextObservation {
    host.context
        .forest
        .initial_context_observation(host.context.actor.identity())
        .await
        .unwrap()
}

async fn exercise_durable_attachment(
    attachment: &super::provider_attachment::ProviderAttachment,
    retained: &InitialContextObservation,
) {
    let identity = retained.identity.as_ref().unwrap();
    let publication = retained.publication.as_ref().unwrap();
    let wire = attachment.initial_context_wire_observation().await.unwrap();
    assert_eq!(
        attachment
            .acknowledge_initial_context_publication(&identity.operation, publication.clone())
            .await
            .unwrap(),
        *retained
    );
    assert_eq!(
        attachment.initial_context_wire_observation().await.unwrap(),
        wire
    );
    let foreign_operation = tidepool_runtime::session::WorkbenchExecutionId::from_digest([0; 16]);
    assert_ne!(foreign_operation, identity.operation);
    assert!(attachment
        .acknowledge_initial_context_publication(&foreign_operation, publication.clone())
        .await
        .is_err());
    assert_eq!(
        attachment.initial_context_wire_observation().await.unwrap(),
        wire
    );

    let mut foreign_conversation = publication.clone();
    let exomonad_actor::ApplicationConversation::Embedded { agent_path, .. } =
        &mut foreign_conversation.conversation
    else {
        panic!("startup fixture uses the retained embedded conversation");
    };
    agent_path.push_str("/foreign");
    assert_ne!(foreign_conversation.conversation, publication.conversation);
    assert!(attachment
        .acknowledge_initial_context_publication(&identity.operation, foreign_conversation)
        .await
        .is_err());
    assert_eq!(
        attachment.initial_context_wire_observation().await.unwrap(),
        wire
    );
    assert_eq!(
        attachment
            .acknowledge_initial_context_publication(&identity.operation, publication.clone())
            .await
            .unwrap(),
        *retained
    );

    let transition = attachment
        .native_readiness()
        .expect("startup root has a durable native owner")
        .begin_provider_transition()
        .await
        .unwrap();
    let mut observed = Box::pin(attachment.initial_context_wire_observation());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut observed)
            .await
            .is_err()
    );
    transition.complete().await.unwrap();
    assert_eq!(observed.await.unwrap(), wire);
    assert_eq!(
        attachment
            .acknowledge_initial_context_publication(&identity.operation, publication.clone())
            .await
            .unwrap(),
        *retained
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn released_root_startup_already_owns_its_source_generation() {
    use exomonad_actor::ActorSourceLayers;

    enum StartupObservation<T> {
        Event(Option<T>),
        Ended(Result<HostedTestRuntime, super::hosted_test_context::HostedStartupError>),
    }

    async fn settled_startup(
        result: Result<HostedTestRuntime, super::hosted_test_context::HostedStartupError>,
    ) -> String {
        match result {
            Ok(host) => {
                let cleanup = host
                    .stop(&super::hosted_test_context::ScenarioOutcome::Unknown)
                    .await;
                format!("unexpected host readiness; cleanup: {cleanup:?}")
            }
            Err(error) => error.to_string(),
        }
    }

    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, _requests) = hosted_script_provider();
    let (entered, mut judgments) = mpsc::unbounded_channel();
    let (release_observer, mut released) = oneshot::channel();
    let mut starting = Box::pin(HostedTestRuntime::start_observing_startup_release(
        &settings,
        &provider,
        move |config| {
            configure_startup(config, "agentSpec", "startup-source-owner");
            config.jev = Some(Arc::new(StartupJevGate(entered)));
            super::test_campaign::WorkspacePreparation::Supplied
        },
        release_observer,
    ));
    let boundary = tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
        tokio::select! {
            boundary = &mut released => StartupObservation::Event(boundary.ok()),
            ready = &mut starting => StartupObservation::Ended(ready),
        }
    })
    .await;
    let boundary = match boundary {
        Ok(StartupObservation::Event(Some(boundary))) => boundary,
        Ok(StartupObservation::Ended(result)) => {
            drop(released);
            drop(judgments);
            panic!(
                "startup ended before release: {}",
                settled_startup(result).await
            );
        }
        unavailable => {
            let reason = if unavailable.is_err() {
                "timed out"
            } else {
                "closed"
            };
            drop(released);
            drop(judgments);
            panic!(
                "startup release observer {reason}: {}",
                settled_startup(starting.await).await
            );
        }
    };
    let actor = boundary.actor;
    let foreign = exomonad_actor::ActorRef {
        id: actor.id,
        incarnation: exomonad_actor::Incarnation(actor.incarnation.0 + 1),
    };
    let root_owns_run = boundary.source.is_registered_run_owner(actor.into());
    let foreign_owns_run = boundary.source.is_registered_run_owner(foreign.into());
    // Retain the verdict until startup completes, so even a rejected owner
    // is reported through ordinary hosted cleanup.
    let admission = boundary
        .source
        .freeze_toolset_layer(actor.into())
        .and_then(|selected| {
            let restored = boundary.source.fresh_toolset_layer_from(&selected)?;
            boundary.source.validate_source_authority(&restored)?;
            let same_reference = selected
                .generation_evidence()
                .ok_or("selected source has no generation evidence")?
                .reference
                == restored
                    .generation_evidence()
                    .ok_or("restored source has no generation evidence")?
                    .reference;
            let unchanged = boundary
                .source
                .freeze_toolset_layer(actor.into())?
                .same_revision(&selected);
            Ok((same_reference, unchanged))
        });
    eprintln!(
        "startup-source-admission {}",
        serde_json::json!({
            "actor": actor,
            "registered_run_owner": root_owns_run,
            "foreign_registered_run_owner": foreign_owns_run,
            "restoration": &admission,
        })
    );
    let source = boundary.source;
    if boundary.continue_host.send(()).is_err() {
        drop(source);
        drop(judgments);
        panic!(
            "startup continuation closed: {}",
            settled_startup(starting.await).await
        );
    }
    let held = tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
        tokio::select! {
            judgment = judgments.recv() => StartupObservation::Event(judgment),
            ready = &mut starting => StartupObservation::Ended(ready),
        }
    })
    .await;
    let held = match held {
        Ok(StartupObservation::Event(Some(held))) => held,
        Ok(StartupObservation::Ended(result)) => {
            drop(source);
            drop(judgments);
            panic!(
                "startup ended before initializer Jev: {}",
                settled_startup(result).await
            );
        }
        unavailable => {
            let reason = if unavailable.is_err() {
                "timed out"
            } else {
                "closed"
            };
            drop(source);
            drop(judgments);
            panic!(
                "initializer observer {reason}: {}",
                settled_startup(starting.await).await
            );
        }
    };
    // The authored initializer reaches Jev after the host installs its prompt
    // compositor. Stage through the retained owner at that actual boundary.
    let staged_admission = (|| -> Result<(bool, bool), String> {
        let selected = source.freeze_toolset_layer(actor.into())?;
        let foreign_refused = matches!(
            source.clone().stage_reload(foreign.into(), &selected, &[]),
            Err(exomonad_actor::SourceLayerReload::Unavailable(_))
        );
        let staged = source
            .clone()
            .stage_reload(actor.into(), &selected, &[])
            .map_err(|error| format!("root reload staging failed: {error:?}"))?;
        source.validate_source_authority(staged.source())?;
        let unchanged = source
            .freeze_toolset_layer(actor.into())?
            .same_revision(&selected);
        drop(staged);
        Ok((foreign_refused, unchanged))
    })();
    eprintln!(
        "startup-source-staging {}",
        serde_json::json!({ "actor": actor, "admission": &staged_admission })
    );
    drop(source);
    if held.answer.send(true).is_err() {
        drop(judgments);
        panic!(
            "initializer continuation closed: {}",
            settled_startup(starting.await).await
        );
    }
    let host = starting.await.unwrap();
    host.run_scenario(|host| {
        Box::pin(async move {
            assert_eq!(host.context.actor.identity(), actor);
            assert!(root_owns_run);
            assert!(!foreign_owns_run);
            assert_eq!(admission.unwrap(), (true, true));
            assert_eq!(staged_admission.unwrap(), (true, true));
            assert_eq!(held.packet["memory"], "startup-source-owner");
            let retained = observation(host).await;
            assert_eq!(retained.state, InitialContextState::Published);
            assert_eq!(retained.identity.as_ref().unwrap().actor, actor);
            assert_eq!(
                retained.result.as_ref().unwrap().sections[0].body,
                "startup-source-owner"
            );
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_gates_queued_input_and_refreshes_exact_reference() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let (entered, mut judgments) = mpsc::unbounded_channel();
    let (assembly, mut assembled) = oneshot::channel();
    let mut starting = Box::pin(HostedTestRuntime::start_observing_initialization(
        &settings,
        &provider,
        move |config| {
            configure_startup(config, "agentSpec", "runtime-memory-first");
            config.jev = Some(Arc::new(StartupJevGate(entered)));
            super::test_campaign::WorkspacePreparation::Supplied
        },
        assembly,
    ));
    let held = tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
        tokio::select! {
            judgment = judgments.recv() => judgment.expect("startup reaches the real Jev interpreter"),
            ready = &mut starting => match ready {
                Ok(_) => panic!("host became ready before its initializer settled"),
                Err(failure) => panic!("host failed before its initializer reached Jev: {failure}"),
            },
        }
    })
    .await
    .expect("startup fixture must compile and reach Jev");
    assert_eq!(held.packet["memory"], "runtime-memory-first");
    assert_eq!(held.packet["caller_seed_present"], false);
    assert_eq!(held.packet["caller_seed"], Value::Null);
    let context = assembled
        .try_recv()
        .expect("startup effects run after actual production assembly");
    assert_eq!(
        context
            .forest
            .initial_context_observation(context.actor.identity())
            .await
            .unwrap()
            .state,
        InitialContextState::Preparing
    );
    let target = context
        .binding(context.actor.identity())
        .expect("preparing root retains its exact pending binding")
        .identity()
        .clone();
    let input_operation = harness::embedding::ClientOperationId(uuid::Uuid::new_v4());
    context
        .while_root_live(
            "queue input during startup",
            context.http_command(
                input_operation,
                harness::server::HostCommand::Input {
                    target: target.clone(),
                    text: "startup-activation".into(),
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
    let store = context.runtime.store();
    let pending_input = store
        .embedded_command(&target.run, input_operation)
        .unwrap()
        .expect("HTTP input is retained by the real command owner");
    assert!(pending_input.receipt.is_none());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), requests.recv())
            .await
            .is_err()
    );
    assert!(store
        .embedded_command(&target.run, input_operation)
        .unwrap()
        .unwrap()
        .receipt
        .is_none());
    assert!(matches!(
        requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    held.answer.send(true).unwrap();
    let host = starting.await.unwrap();
    let attachment = super::provider_attachment::ProviderAttachment::admit(
        host.context.forest.clone(),
        host.context.actor.identity(),
    )
    .await
    .unwrap();
    let retained_after_startup = observation(&host).await;
    let scenario_attachment = attachment.clone();
    host.run_scenario(|host| {
        Box::pin(async move {
            let origin =
                actor_output_origin(host.runtime.run_identity(), host.context.actor.identity());
            let retained = observation(host).await;
            assert_eq!(retained.state, InitialContextState::Published);
            exercise_durable_attachment(&scenario_attachment, &retained).await;
            let identity = retained.identity.as_ref().unwrap();
            assert_eq!(identity.actor, host.context.actor.identity());
            assert_eq!(held.packet["operation"], identity.operation.as_str());
            assert_eq!(
                std::fs::read_to_string(
                    host.context
                        .config
                        .workspace
                        .join(".exomonad/state/startup-witness.txt")
                )
                .unwrap(),
                identity.operation.as_str()
            );
            let result = retained.result.as_ref().unwrap();
            assert_eq!(result.sections.len(), 2);
            assert_eq!(result.sections[0].body, "runtime-memory-first");
            assert_eq!(
                result.sections[0].source.as_deref(),
                Some("startup-memory.txt")
            );
            assert_eq!(result.sections[1].body, "included");
            let publication = retained.publication.as_ref().unwrap();
            assert!(publication.authored_reference.is_some());
            assert!(publication.caller_reference.is_none());
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            let first = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            assert_request_user_texts(
                host,
                host.context.actor.identity(),
                &first.request,
                &[result.rendered.as_str(), "startup-activation"],
            )
            .await;
            assert!(first
                .request
                .input
                .iter()
                .all(|item| item.tool_call().unwrap().is_none()));
            let instructions = first.request.instructions.clone();
            first.call(
                "startup-refresh",
                include_str!("fixtures/startup_context_refresh.hs"),
            );
            let refreshed = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            refreshed.assert_authored_value(
                &host.runtime.store(),
                &origin,
                "startup-refresh",
                "True",
            );
            assert_request_user_texts(
                host,
                host.context.actor.identity(),
                &refreshed.request,
                &["startup-refreshed", "startup-activation"],
            )
            .await;
            assert_eq!(refreshed.request.instructions, instructions);
            assert_eq!(observation(host).await, retained);
            refreshed.call(
                "startup-refresh-again",
                include_str!("fixtures/startup_context_refresh_again.hs"),
            );
            let repeated = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            repeated.assert_authored_value(
                &host.runtime.store(),
                &origin,
                "startup-refresh-again",
                "True",
            );
            assert_request_user_texts(
                host,
                host.context.actor.identity(),
                &repeated.request,
                &["startup-refreshed-again", "startup-activation"],
            )
            .await;
            assert_eq!(repeated.request.instructions, instructions);
            let failed_operation = repeated.operation("startup-refresh-failure");
            repeated.call(
                "startup-refresh-failure",
                include_str!("fixtures/startup_context_refresh_failure.hs"),
            );
            let staged = host
                .while_operation_succeeds(
                    &failed_operation,
                    tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, judgments.recv()),
                )
                .await
                .expect("refresh remains live until its post-edit effect")
                .expect("refresh reaches its post-edit effect")
                .expect("the real Jev observer remains available");
            assert_eq!(staged.packet["startup_refresh_staged"], true);
            staged.answer.send(true).unwrap();
            let failed = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            let failure = failed.settled_output("startup-refresh-failure");
            assert_ne!(failure["status"], "committed");
            assert_eq!(
                failure["failure"]["phase"],
                tidepool_toolchain::failclass::Phase::Run.tag(),
                "{failure}"
            );
            assert_request_user_texts(
                host,
                host.context.actor.identity(),
                &failed.request,
                &["startup-refreshed-again", "startup-activation"],
            )
            .await;
            assert_eq!(failed.request.instructions, instructions);
            assert_eq!(observation(host).await, retained);
            assert!(matches!(
                judgments.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            failed.finish();
            host.while_host_running(tokio::time::timeout(
                COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                async {
                    loop {
                        let binding = host.context.binding(host.context.actor.identity()).unwrap();
                        let conversation = binding.conversation().unwrap();
                        let frontier = host
                            .runtime
                            .store()
                            .embedded_round_frontier(conversation.identity())
                            .unwrap();
                        if frontier.pending_head.is_none() && conversation.active_round().is_none()
                        {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                },
            ))
            .await
            .unwrap()
            .expect("last provider round settles before close control");
            let lifecycle = host.context.actor.lifecycle();
            lifecycle.wait_transactions().await.unwrap();
            let open_phase = lifecycle.observation().phase;
            let native = scenario_attachment.native_readiness().unwrap();
            let held = native.begin_provider_transition().await.unwrap();
            let mut observer =
                Box::pin(scenario_attachment.acknowledge_initial_context_publication(
                    &identity.operation,
                    publication.clone(),
                ));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), &mut observer)
                    .await
                    .is_err()
            );
            tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
                while lifecycle.observation().transactions == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("provider ack reserves its actual owner before native grant");
            drop(observer);
            lifecycle.close().await.unwrap();
            let closed_phase = lifecycle.observation().phase;
            assert_ne!(closed_phase, open_phase);
            assert!(scenario_attachment
                .initial_context_wire_observation()
                .await
                .is_err());
            held.complete().await.unwrap();
            tokio::time::timeout(
                COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                lifecycle.wait_transactions(),
            )
            .await
            .expect("dropped observer cannot abandon admitted publication settlement")
            .unwrap();
            native.check_ready_async().await.unwrap();
            assert_eq!(lifecycle.observation().phase, closed_phase);
            assert_eq!(observation(host).await, retained);
        })
    })
    .await;
    assert!(attachment.initial_context_wire_observation().await.is_err());
    assert!(attachment
        .acknowledge_initial_context_publication(
            &retained_after_startup.identity.as_ref().unwrap().operation,
            retained_after_startup.publication.unwrap(),
        )
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_children_initialize_idle_and_captured_children_skip_the_hook() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let (entered, mut judgments) = mpsc::unbounded_channel();
    let host = HostedTestRuntime::start_configured(&settings, &provider, move |config| {
        configure_startup(config, "absentSpec", "child-runtime-memory");
        config.jev = Some(Arc::new(StartupJevGate(entered)));
        super::test_campaign::WorkspacePreparation::Supplied
    })
    .await
    .unwrap();
    host.run_scenario(|host| {
        Box::pin(async move {
            let origin =
                actor_output_origin(host.runtime.run_identity(), host.context.actor.identity());
            assert_eq!(
                observation(host).await.state,
                InitialContextState::AbsentHook
            );
            host.input("install-startup-children").await.unwrap();
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            let first = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            let operation = first.operation("startup-children-spawn");
            first.call(
                "startup-children-spawn",
                include_str!("fixtures/startup_children_spawn.hs"),
            );
            let mut operations = Vec::new();
            for caller in ["fresh-caller-seed", ""] {
                let held = host
                    .while_operation_succeeds(
                        &operation,
                        tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, judgments.recv()),
                    )
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                assert_eq!(held.packet["caller_seed_present"], true);
                assert_eq!(held.packet["caller_seed"], caller);
                assert_eq!(held.packet["memory"], "child-runtime-memory");
                operations.push(held.packet["operation"].as_str().unwrap().to_owned());
                let mut issuing_node = None;
                for node in host.context.forest.inspect_host_graph().await.unwrap() {
                    if host
                        .context
                        .forest
                        .initial_context_observation(node.actor)
                        .await
                        .ok()
                        .and_then(|observation| observation.identity)
                        .is_some_and(|identity| {
                            identity.operation.as_str() == operations.last().unwrap()
                        })
                    {
                        issuing_node = Some(node);
                        break;
                    }
                }
                let node = issuing_node.expect("operation was issued by the fresh child owner");
                assert_ne!(node.actor, host.context.actor.identity());
                assert_eq!(node.creator, Some(host.context.actor.identity()));
                assert!(host
                    .context
                    .binding(node.actor)
                    .unwrap()
                    .conversation()
                    .is_none());
                assert!(matches!(
                    requests.try_recv(),
                    Err(mpsc::error::TryRecvError::Empty)
                ));
                held.answer.send(true).unwrap();
            }
            assert_ne!(operations[0], operations[1]);
            let installed = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            installed.assert_authored_value(&host.runtime.store(), &origin, "startup-children-spawn", "True");
            assert!(pending.is_empty(), "initialized children remain idle");
            assert!(matches!(
                requests.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            assert!(matches!(
                judgments.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            let graph = host.context.forest.inspect_host_graph().await.unwrap();
            let child = |label: &str| graph.iter().find(|node| node.label == label).unwrap();
            for label in [
                "startup-fresh",
                "startup-empty-caller",
                "startup-captured",
                "startup-empty-result",
                "startup-absent",
            ] {
                let node = child(label);
                assert!(node.active_requests.is_empty());
                assert!(node.queued_requests.is_empty());
                assert!(node.terminal().is_none());
                assert!(host
                    .context
                    .binding(node.actor)
                    .unwrap()
                    .conversation()
                    .is_some());
            }
            let fresh = host
                .context
                .forest
                .initial_context_observation(child("startup-fresh").actor)
                .await
                .unwrap();
            let empty_caller = host
                .context
                .forest
                .initial_context_observation(child("startup-empty-caller").actor)
                .await
                .unwrap();
            assert_eq!(fresh.state, InitialContextState::Published);
            assert_eq!(fresh.caller_seed.as_deref(), Some("fresh-caller-seed"));
            assert_eq!(empty_caller.caller_seed.as_deref(), Some(""));
            assert!(empty_caller
                .publication
                .as_ref()
                .unwrap()
                .caller_reference
                .is_some());
            assert_eq!(
                host.context
                    .forest
                    .initial_context_observation(child("startup-captured").actor)
                    .await
                    .unwrap()
                    .state,
                InitialContextState::Captured
            );
            let empty = host
                .context
                .forest
                .initial_context_observation(child("startup-empty-result").actor)
                .await
                .unwrap();
            assert_eq!(empty.state, InitialContextState::Published);
            assert_eq!(empty.result.as_ref().unwrap().rendered, "");
            assert!(empty
                .publication
                .as_ref()
                .unwrap()
                .authored_reference
                .is_none());
            assert!(empty
                .publication
                .as_ref()
                .unwrap()
                .caller_reference
                .is_some());
            assert_eq!(
                host.context
                    .forest
                    .initial_context_observation(child("startup-absent").actor)
                    .await
                    .unwrap()
                    .state,
                InitialContextState::AbsentHook
            );
            let path = host
                .context
                .binding(child("startup-fresh").actor)
                .unwrap()
                .identity()
                .actor
                .clone();
            installed.call(
                "startup-child-activate",
                include_str!("fixtures/startup_child_activate.hs"),
            );
            let parent = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            parent.assert_authored_value(&host.runtime.store(), &origin, "startup-child-activate", "True");
            parent.finish();
            let activated = next_hosted_script_round(&mut requests, &mut pending, &path).await;
            let texts = user_texts(&activated.request.input);
            assert_eq!(texts[0], "fresh-caller-seed");
            let binding = host.context.binding(child("startup-fresh").actor).unwrap();
            let store = host.context.runtime.store();
            let projected = store.embedded_conversation_history(binding.identity()).unwrap();
            let projected_texts: Vec<_> = projected.history.iter()
                .filter(|(_, _, item)| item.0["type"] == "message" && item.0["role"] == "user")
                .map(|(_, _, item)| item.0["content"].as_str().unwrap())
                .collect();
            assert_eq!(texts, projected_texts);
            let document = store.read_context(projected.head.as_ref().unwrap()).unwrap();
            let reference = fresh.publication.as_ref().unwrap().authored_reference.as_deref().unwrap();
            assert!(document.blocks.iter().any(|block| matches!(block,
                harness::context::ContextBlock::Text { reference: Some(actual), role: harness::context::ContextRole::User, text, .. }
                    if actual.as_str() == reference && text == &fresh.result.as_ref().unwrap().rendered)));
            assert!(matches!(
                judgments.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            activated.call(
                "startup-child-reply",
                include_str!("fixtures/startup_child_reply.hs"),
            );
            let replied = next_hosted_script_round(&mut requests, &mut pending, &path).await;
            replied.finish();
        })
    })
    .await;
}

async fn startup_refusal(cancel: bool) {
    let files = Arc::new(tempfile::tempdir().unwrap());
    let repository = exomonad_worktree::testing::TestRepo::init().unwrap();
    repository
        .writer()
        .commit_file("README.md", "source\n", "seed")
        .unwrap();
    let workspace = repository.path().to_owned();
    let run = files.path().join("refused-startup-run");
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let (entered, mut judgments) = mpsc::unbounded_channel();
    let (assembly, mut assembled) = oneshot::channel();
    let mut starting = Box::pin(HostedTestRuntime::start_observing_initialization(
        &settings,
        &provider,
        move |config| {
            config.workspace = workspace;
            config.run_directory =
                tidepool_atomic_write::DirectoryAnchor::open_existing(run.parent().unwrap())
                    .unwrap()
                    .child(run.file_name().unwrap())
                    .unwrap();
            config.root_binding_path = run.join("root-binding.json");
            configure_startup(config, "agentSpec", "interrupted-startup-memory");
            config.jev = Some(Arc::new(StartupJevGate(entered)));
            super::test_campaign::WorkspacePreparation::Supplied
        },
        assembly,
    ));
    let held = tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
        tokio::select! {
            judgment = judgments.recv() => judgment.expect("startup reaches real effect dispatch"),
            result = &mut starting => match result {
                Ok(_) => panic!("startup bypassed held judgment"),
                Err(failure) => panic!("startup failed before controlled effect: {failure}"),
            },
        }
    })
    .await
    .unwrap();
    let context = assembled.try_recv().unwrap();
    let identity = context.actor.identity();
    let before = context
        .forest
        .initial_context_observation(identity)
        .await
        .unwrap();
    assert_eq!(before.state, InitialContextState::Preparing);
    assert!(context.binding(identity).unwrap().conversation().is_none());
    assert_eq!(
        std::fs::read_to_string(
            context
                .config
                .workspace
                .join(".exomonad/state/startup-witness.txt")
        )
        .unwrap(),
        before.identity.as_ref().unwrap().operation.as_str()
    );
    assert!(matches!(
        requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    if cancel {
        let mut shutdown = Box::pin(context.actor.shutdown_with_cleanup(
            exomonad_actor::ActorTerminal::new(
                exomonad_actor::ActorExitKind::Cancelled,
                "cancel held startup",
            ),
        ));
        tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, async {
            tokio::select! {
                biased;
                outcome = &mut shutdown => panic!(
                    "startup cleanup settled while its admitted Jev answer was held: {outcome:?}"
                ),
                () = async {
                    while context.actor.lifecycle().observation().phase
                        != exomonad_actor::LifecyclePhase::Closing
                    {
                        tokio::task::yield_now().await;
                    }
                } => {},
            }
        })
        .await
        .unwrap();
        held.answer.send(true).unwrap();
        let cleanup = tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, shutdown)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            cleanup.terminal.kind,
            exomonad_actor::ActorExitKind::Cancelled
        );
    } else {
        // Dropping the controlled backend answer makes the real interpreter fail.
        drop(held.answer);
    }
    let failure = match tokio::time::timeout(COLD_DEBUG_CELL_SETTLEMENT_BUDGET, starting)
        .await
        .unwrap()
    {
        Ok(host) => {
            host.stop(
                &crate::actor_host::hosted_test_context::ScenarioOutcome::Failed {
                    phase: crate::actor_host::hosted_test_context::ScenarioPhase::Startup,
                    message: "failed startup became ready".into(),
                },
            )
            .await
            .unwrap();
            panic!("failed startup became ready");
        }
        Err(failure) => failure,
    };
    assert!(failure.cleanup_confirmed(), "{failure}");
    let journal = exomonad_actor::ActorRecoveryJournal::open_existing(
        &context.config.run_directory,
        "actor-lifecycle.v2.jsonl",
        files.clone(),
    )
    .await
    .unwrap();
    let after = journal.initial_context(identity).await.unwrap().unwrap();
    if cancel {
        assert_eq!(after.state, InitialContextState::Cancelled);
    } else {
        assert!(matches!(after.state, InitialContextState::Failed { .. }));
    }
    assert_eq!(after.identity, before.identity);
    assert!(after.result.is_none());
    assert!(after.publication.is_none());
    assert!(context
        .binding(identity)
        .is_none_or(|binding| binding.conversation().is_none()));
    assert!(matches!(
        requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected)
    ));
    assert_eq!(
        std::fs::read_to_string(
            context
                .config
                .workspace
                .join(".exomonad/state/startup-witness.txt")
        )
        .unwrap(),
        before.identity.as_ref().unwrap().operation.as_str(),
    );
    drop(journal);
    drop(context);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_startup_effect_refuses_readiness_and_confirms_cleanup() {
    startup_refusal(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_startup_effect_refuses_readiness_and_confirms_cleanup() {
    startup_refusal(true).await;
}
