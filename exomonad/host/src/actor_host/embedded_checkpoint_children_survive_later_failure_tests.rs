use super::hosted_test_context::HostedTestRuntime;
use super::test_campaign::{
    actor_output_origin, hosted_script_provider, hosted_test_settings, next_hosted_script_round,
    HostedScriptRound,
};
use harness::model::AgentPath;
use std::collections::VecDeque;
use tokio::sync::mpsc;

async fn completed_cell(
    host: &HostedTestRuntime,
    requests: &mut mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: &mut VecDeque<HostedScriptRound>,
    round: HostedScriptRound,
    call: &str,
    source: &str,
) -> HostedScriptRound {
    let operation = round.operation(call);
    round.sync_call_named(call, "haskell", source);
    host.while_operation_succeeds(
        &operation,
        next_hosted_script_round(requests, pending, operation.origin.actor()),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn embedded_checkpoint_children_survive_a_later_parent_cell_failure() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 3);
    let (provider, requests) = hosted_script_provider();
    let host = HostedTestRuntime::start(&settings, &provider)
        .await
        .unwrap();
    host.run_scenario(|host| Box::pin(exercise_captured_children(host, requests)))
        .await;
}

async fn exercise_captured_children(
    host: &HostedTestRuntime,
    mut requests: mpsc::UnboundedReceiver<HostedScriptRound>,
) {
    let mut pending = VecDeque::new();
    let root = AgentPath("/root".into());
    let actor = host.context.actor.identity();
    let root_origin = actor_output_origin(host.runtime.run_identity(), actor);
    let store = host.runtime.store();
    host.input("Capture child contexts before the later parent failure.")
        .await
        .unwrap();
    let first = next_hosted_script_round(&mut requests, &mut pending, &root).await;
    let setup = completed_cell(
        host,
        &mut requests,
        &mut pending,
        first,
        "scope-setup",
        &tidepool_testing::fixture_source(
            "exomonad/host/src/actor_host/embedded_later_failure_scope_setup.hs",
        ),
    )
    .await;
    setup.assert_authored_value(&store, &root_origin, "scope-setup", "True");
    let parent = completed_cell(
        host,
        &mut requests,
        &mut pending,
        setup,
        "capture-and-unfold",
        &tidepool_testing::fixture_source(
            "exomonad/host/src/actor_host/embedded_later_failure_capture_and_unfold.hs",
        ),
    )
    .await;
    parent.assert_authored_value(&store, &root_origin, "capture-and-unfold", "True");

    let children = host
        .context
        .observer
        .installations()
        .into_iter()
        .filter(|child| child.checkpoint)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    let mut held = Vec::new();
    for child in &children {
        assert_eq!(child.context_parent, Some(actor));
        let id = child.actor.identity();
        let path = AgentPath(format!("/root/a{}_i{}", id.id.0, id.incarnation.0));
        let first = next_hosted_script_round(&mut requests, &mut pending, &path).await;
        let before = completed_cell(
            host,
            &mut requests,
            &mut pending,
            first,
            "read-before",
            "display (show (x, getX))",
        )
        .await;
        let origin = actor_output_origin(host.runtime.run_identity(), id);
        before.assert_authored_value(&store, &origin, "read-before", "(41,42)");
        held.push((origin, before));
    }

    let failure = parent.operation("later-parent-cell-failure");
    parent.sync_call_named(
        "later-parent-cell-failure",
        "haskell",
        &tidepool_testing::fixture_source(
            "exomonad/host/src/actor_host/embedded_later_failure_parent_error.hs",
        ),
    );
    let parent = host
        .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
        .await
        .unwrap();
    parent.assert_failure(
        "later-parent-cell-failure",
        "intentional later parent Haskell execution failure",
    );
    let failed = parent.settled_output("later-parent-cell-failure");
    assert_eq!(failed["failure"]["class"], "runtime", "{failed}");
    assert_eq!(failed["failure"]["phase"], "run", "{failed}");
    assert_eq!(
        failed["failure"]["originalOperation"],
        serde_json::to_value(&failure).unwrap(),
        "{failed}"
    );

    for (origin, before) in held {
        let after = completed_cell(
            host,
            &mut requests,
            &mut pending,
            before,
            "read-after",
            "display (show (x, getX))",
        )
        .await;
        after.assert_authored_value(&store, &origin, "read-after", "(41,42)");
        let replied = completed_cell(
            host,
            &mut requests,
            &mut pending,
            after,
            "reply",
            "respond (getX + sessionInput :: Int)",
        )
        .await;
        assert_eq!(
            replied.settled_output("reply")["items"][0]["terminalTransfer"],
            "replyAccepted"
        );
        replied.finish();
    }

    let joined = completed_cell(
        host,
        &mut requests,
        &mut pending,
        parent,
        "join-original-requests",
        "Right (Right a, Right b) <- await (observed replies)\ndisplay ((a, b) == (52, 62))",
    )
    .await;
    joined.assert_authored_value(&store, &root_origin, "join-original-requests", "True");
    for child in children {
        assert!(
            child.actor.terminal().get().is_none(),
            "captured owner remains live after both reads"
        );
    }
    joined.finish();
}
