use super::command_test_support::{backend_request, TestCommands};
use super::test_campaign::{
    committed_display_text, dispatch_haskell_script, dispatch_structured_tool, TestCampaign,
};
use exomonad_tool::{ActorEffectKey, HostedTool, ToolImplementation, ToolScheduling};
use futures_util::FutureExt;

use super::hosted_test_context::HostedTestRuntime;
use super::test_campaign::{
    hosted_script_provider, hosted_test_settings, next_hosted_script_round,
    select_hosted_script_round, HostedScriptSelection,
};
use std::collections::VecDeque;

fn scaffold_files(config: &super::test_campaign::FixtureProject) {
    crate::exomonad::new(crate::exomonad::NewOptions {
        path: Some(config.workspace.clone()),
        lock: Box::new(crate::exomonad::NixLock),
    })
    .expect("the shipped project must scaffold successfully");
}

pub(super) fn scaffold(config: &mut super::test_campaign::FixtureProject) {
    scaffold_files(config);
}

pub(super) fn prepared_scaffold(config: &mut super::test_campaign::FixtureProject) {
    let embedded = config
        .embedded
        .clone()
        .expect("the hosted test owns its transport settings");
    let defaults = crate::exomonad::ExomonadAgentDefaults {
        model: config.model.clone(),
        reasoning: config.reasoning.clone(),
    };
    defaults
        .validate()
        .expect("the hosted test model and reasoning select the same backend");
    assert_eq!(
        embedded.provider,
        defaults.model.backend(),
        "the hosted test transport and model select the same backend"
    );
    scaffold_files(config);
    crate::exomonad::edit_fixture_project_config(&config.workspace.join(".exomonad"), |project| {
        // The shipped scaffold's aliases belong to its default provider. A
        // hosted fixture owns the replacement provider and its matching aliases.
        project
            .models
            .retain(|_, model| model.backend() == embedded.provider);
        project.launch.embedded = Some(embedded);
        project.defaults = defaults;
        assert!(
            project
                .resolved_catalog()
                .expect("the prepared hosted fixture must have one coherent inference selection")
                .is_some(),
            "the hosted transport must resolve an inference catalog"
        );
    });
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires the matched compiler and workspace bundle"]
async fn prepared_scaffolded_agent_spec_and_context_fork_execute_originals() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 2);
    let (provider, mut requests) = hosted_script_provider();
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        prepared_scaffold(config);
        config.jev = Some(std::sync::Arc::new(super::test_campaign::FixtureJev));
    })
    .await
    .expect("the shipped workspace must prepare and select its completed deployment");
    host.run_scenario(|host| {
        Box::pin(async move {
            host.assert_source_workspace_original_handoff().await;
            host.input("Inspect and fork the prepared default workspace.")
                .await
                .unwrap();
            let root = harness::model::AgentPath("/root".into());
            let output_origin = super::test_campaign::actor_output_origin(
                host.runtime.run_identity(),
                host.context.actor.identity(),
            );
            let mut pending = VecDeque::new();
            next_hosted_script_round(&mut requests, &mut pending, &root)
                .await
                .call(
                    "prepared-default-binding",
                    "let trialSeed = 41 :: Int\ndisplay trialSeed",
                );
            let round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            round.assert_authored_value(
                &host.runtime.store(),
                &output_origin,
                "prepared-default-binding",
                "41",
            );
            round.call(
                "prepared-default-child",
                &tidepool_testing::fixture_source(
                    "exomonad/host/src/actor_host/scaffold_prepared_child.hs",
                ),
            );
            let child_round = select_hosted_script_round(
                &mut requests,
                &mut pending,
                HostedScriptSelection::OtherThan(&root),
            )
            .await;
            assert_ne!(
                child_round.origin().actor(),
                &root,
                "the typed reply must come from the forked child"
            );
            let graph = host.context.forest.inspect_host_graph().await.unwrap();
            let expected_children = graph
                .iter()
                .filter(|node| node.label == "prepared-default-child")
                .collect::<Vec<_>>();
            assert_eq!(
                expected_children.len(),
                1,
                "one exact prepared context child"
            );
            let expected_child = expected_children[0];
            let root_actor = host.context.actor.identity();
            assert_eq!(expected_child.creator, Some(root_actor));
            assert_eq!(expected_child.supervisor_parent, Some(root_actor));
            assert_eq!(expected_child.context_parent, Some(root_actor));
            let attachment = host
                .context
                .binding(expected_child.actor)
                .expect("the expected child owns its production attachment");
            let conversation = attachment
                .conversation()
                .expect("the child owns its provider conversation");
            assert_eq!(
                conversation.identity(),
                &child_round.host_identity(),
                "the selected provider request belongs to the expected context child"
            );
            let child = child_round.origin().actor().clone();
            child_round.call("prepared-default-reply", "respond (trialSeed + 1 :: Int)");
            let child_round = next_hosted_script_round(&mut requests, &mut pending, &child).await;
            assert_eq!(
                child_round.settled_output("prepared-default-reply")["status"],
                "replied"
            );
            child_round.finish();
            let completed = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            completed.assert_authored_value(
                &host.runtime.store(),
                &output_origin,
                "prepared-default-child",
                "42",
            );
            completed.finish();
        })
    })
    .await;
}

/// Provider requests execute the package and pin delivered by `exomonad new`.
#[tokio::test(flavor = "multi_thread")]
async fn freshly_scaffolded_agent_spec_installs_notebook_and_workspace_tools() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let host = HostedTestRuntime::start_configured_with_command_resources(
        &settings,
        &provider,
        exomonad_node::command_resources::CommandResourcePolicy {
            general_bytes: 2 * exomonad_node::command_resources::GIB,
            protected_bytes: 0,
            swap_max_bytes: 0,
            ..Default::default()
        },
        |config| {
            super::test_campaign::configure_command_path(config);
            scaffold(config);
        },
    )
    .await
    .unwrap();
    host.run_scenario(|host| Box::pin(async move {
    let store = host.runtime.store();
    let origin = super::test_campaign::actor_output_origin(
        host.runtime.run_identity(), host.context.actor.identity());
    host.input("Exercise the scaffolded tool and retained shell contracts.")
        .await
        .unwrap();
    let mut pending = VecDeque::new();
    let root = harness::model::AgentPath("/root".into());
    let round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
    round.call("scaffold-reflect", "import qualified Tidepool.Effects.Core as Core\nreflected <- Core.reflect 1\ndisplay (case reflected of { Right _ -> True; _ -> False })");
    let round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
    round.assert_authored_value(&store, &origin, "scaffold-reflect", "True");
    round.call(
        "scaffold-facts",
        &tidepool_testing::fixture_source(
            "exomonad/host/src/actor_host/command_tool_facts_gate.hs",
        ),
    );
    let round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
    round.assert_authored_value(&store, &origin, "scaffold-facts", "(True,True,True,True,True)");
    let stdout = format!("{}stdout-tail\n", "λ".repeat(800));
    let stderr = format!("{}stderr-tail\n", "μ".repeat(800));
    // The marker independently checks that following the issued result reference
    // and frozen stream endpoints never executes the shell again.
    let shell_operation = round.operation("scaffold-shell");
    let shell_issuer = round.host_identity();
    round.function("scaffold-shell", "bash", serde_json::json!({
        "cmd": format!("printf x >> scaffold-shell-executions; printf '%s' '{}'; printf '%s' '{}' >&2", stdout, stderr),
        "workdir": null, "environment": null, "memory_mib": null, "tty": null,
        "stdin": null, "yield_time_ms": 30000, "max_output_bytes": 2048,
        "intent": "recover the retained streams without rerunning",
    }));
    let mut round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
    let response = round.settled_output("scaffold-shell");
    assert_eq!(response["status"], "committed", "{response}");
    let provider_item = &response["items"][0];
    assert!(provider_item["output"].as_str().unwrap().len() <= 2048);
    assert!(provider_item.get("value").is_none(), "semantic facts stay in the canonical receipt");
    let reference = &response["resultRef"];
    let field = |name: &str| reference[name].as_str().expect("issued result reference field").to_owned();
    let issuer = harness::embedding::HostIdentity {
        run: field("resultRun"),
        actor: harness::model::AgentPath(field("resultActor")),
        incarnation: field("resultIncarnation"),
    };
    let operation = harness::model::OperationId {
        origin: harness::model::ConversationIdentity::Embedded {
            run: issuer.run.clone(), actor: issuer.actor.clone(), incarnation: issuer.incarnation.clone(),
        },
        request: harness::model::RequestId(field("resultRequest")),
        call: harness::model::CallId(field("resultCall")),
    };
    assert_eq!(issuer, shell_issuer, "reference preserves the actual issuing host");
    assert_eq!(operation, shell_operation, "reference names the exact executed call");
    let retained = store.inspect_embedded_result(&issuer, &operation).unwrap()
        .expect("the issued reference resolves to canonical operation output");
    assert_eq!(retained.output_format, harness::provider::OutputFormat::NativeReceiptV1);
    let envelope: serde_json::Value = serde_json::from_str(retained.item.0["output"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["nativeResult"]["kind"], "workbench");
    let canonical = &envelope["nativeResult"]["body"];
    assert_eq!(canonical["status"], "committed");
    let snapshot = retained_snapshot(&canonical["items"][0], stdout.len(), stderr.len());
    for (section, tail) in [(1, "stdout-tail"), (2, "stderr-tail")] {
        let source = format!("{snapshot}\nrecovered <- Project.Shell.section snap (Project.Shell.SectionId {section})\ndisplay (show recovered)");
        let call_id = format!("scaffold-recover-{section}");
        round.call(&call_id, &source);
        round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
        let response = round.settled_output(&call_id);
        let recovered = super::test_campaign::retained_committed_display_text(&store, &origin, &response);
        assert!(
            recovered.starts_with("Right ") && recovered.contains(tail),
            "{response}"
        );
    }
    assert_eq!(
        std::fs::read(
            host.context
                .config
                .workspace
                .join("scaffold-shell-executions")
        )
        .unwrap(),
        b"x"
    );
    let tools = host
        .context
        .observer
        .installation(host.context.actor.identity())
        .await
        .tools;
    round.finish();

    for (name, schedule) in [
        ("haskell", ToolScheduling::Concurrent),
        ("haskell_sync", ToolScheduling::ContextOrdered),
    ] {
        let matching: Vec<_> = tools.iter().filter(|tool| tool.name() == name).collect();
        assert_eq!(matching.len(), 1, "expected one {name}: {tools:?}");
        let tool = matching[0];
        assert!(matches!(tool, HostedTool::Text(_)), "{tool:?}");
        assert_eq!(tool.implementation(), ToolImplementation::HaskellCell);
        assert_eq!(tool.scheduling(), schedule);
        for effect in [
            ActorEffectKey::Commands,
            ActorEffectKey::Replies,
            ActorEffectKey::AgentLaunch,
            ActorEffectKey::Watches,
            ActorEffectKey::Console,
        ] {
            assert!(
                tool.effect_keys().contains(&effect.into()),
                "{name} lacks {effect:?}"
            );
        }
    }
    // These authored record members distinguish the shipped workspace from
    // the built-in notebook fallback; descriptions and schema layout may evolve.
    for name in ["bash", "submit_review", "reload"] {
        let matching: Vec<_> = tools.iter().filter(|tool| tool.name() == name).collect();
        assert_eq!(matching.len(), 1, "expected one {name}: {tools:?}");
        assert_eq!(
            matching[0].implementation(),
            ToolImplementation::ResidentHandler
        );
    }
    let reload = tools.iter().find(|tool| tool.name() == "reload").unwrap();
    assert_eq!(reload.scheduling(), ToolScheduling::ContextOrdered);
    })).await;
}

/// A command-owner fault fixture checks a truncated retained slice. It does not
/// claim a provider attachment or production host shutdown.
#[tokio::test(flavor = "multi_thread")]
async fn pinned_shell_component_refuses_expired_retained_output_without_rerun() {
    let campaign = TestCampaign::start_with_config(|admission| admission, scaffold).await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let checked = std::panic::AssertUnwindSafe(assert_pinned_shell_recovery(campaign))
                    .catch_unwind()
                    .await;
                campaign.observe_shutdown().await.unwrap();
                if let Err(panic) = checked {
                    std::panic::resume_unwind(panic);
                }
            })
        })
        .await;
}

fn retained_snapshot(item: &serde_json::Value, stdout_bytes: usize, stderr_bytes: usize) -> String {
    let output = item["output"].as_str().expect("bounded command display");
    assert!(output.len() <= 2048, "complete UTF-8 envelope: {output}");
    assert!(output.contains('λ') && output.contains('μ'), "{output}");
    assert!(
        !output.contains('\u{fffd}'),
        "UTF-8 decoding loss: {output}"
    );
    let facts = &item["value"];
    let key = facts["session_id"].as_str().expect("issued job identity");
    assert_eq!(facts["stdout_end"], stdout_bytes);
    assert_eq!(facts["stderr_end"], stderr_bytes);
    assert_eq!(facts["complete"], false);
    format!("recoveryJob <- Cmd.lookupJob (pack {key:?})\nlet snap = Project.Shell.outputSnapshot recoveryJob {stdout_bytes} {stderr_bytes}")
}

async fn assert_pinned_shell_recovery(campaign: &mut TestCampaign) {
    let stdout = format!("{}stdout-tail\n", "λ".repeat(800));
    let stderr = format!("{}stderr-tail\n", "μ".repeat(800));
    let commands = TestCommands::completed_streams(&stdout, &stderr);
    let policy = std::sync::Arc::clone(&campaign.root_installation.policy);
    let invoked = dispatch_structured_tool(
        policy.as_ref(),
        "bash",
        serde_json::json!({
                "cmd": "printf retained-output",
                "workdir": null,
                "environment": null,
                "memory_mib": null,
                "tty": null,
                "stdin": null,
                "yield_time_ms": 30000,
                "max_output_bytes": 2048,
                "intent": "recover the retained streams without rerunning"
        }),
    );
    tokio::pin!(invoked);
    let request = tokio::select! {
        request = backend_request(campaign) => request,
        result = &mut invoked => panic!("pinned bash completed before requesting its command backend: {result:?}"),
    };
    request.supply(Ok(commands.clone()));
    let response = invoked.await;
    assert_eq!(response["status"], "committed", "{response}");
    let snapshot = retained_snapshot(&response["items"][0], stdout.len(), stderr.len());

    // Recover using the issued job identity and frozen stream endpoints;
    // lookup and section inspection must not execute the command again.
    let policy = std::sync::Arc::clone(&campaign.root_installation.policy);
    let store = super::display_output::open_run_store(campaign.session_root.path()).unwrap();
    for (section, tail) in [(1, "stdout-tail"), (2, "stderr-tail")] {
        let source = format!(
            "{snapshot}\nrecovered <- Project.Shell.section snap (Project.Shell.SectionId {section})\ndisplay (show recovered)"
        );
        let response = campaign
            .drive_actor_output(&store, dispatch_haskell_script(policy.as_ref(), &source))
            .await;
        let recovered = committed_display_text(&response);
        assert!(recovered.starts_with("Right "), "{response}");
        assert!(recovered.contains(tail), "{response}");
    }
    assert_eq!(commands.executions(), 1, "snapshot recovery must not rerun");

    commands.shorten_slice_read(3);
    let source = format!(
        "import qualified Tidepool.Command as Cmd\n{snapshot}\n{}",
        tidepool_testing::fixture_source("exomonad/host/src/actor_host/scaffold_expired_output.hs")
    );
    let expired = campaign
        .drive_actor_output(&store, dispatch_haskell_script(policy.as_ref(), &source))
        .await;
    assert_eq!(committed_display_text(&expired), "True", "{expired}");
    assert_eq!(commands.executions(), 1, "refused recovery must not rerun");
}
