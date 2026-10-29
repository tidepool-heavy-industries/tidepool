//! Native reply settlement through the hosted workspace and provider boundary.

use super::*;
use test_campaign::{dispatch_haskell_script, dispatch_haskell_script_response, TestCampaign};
use tidepool_runtime::session::{WorkbenchRunStatus, WorkbenchTerminalTransfer};

#[tokio::test]
async fn selected_parent_launches_exact_subset_and_refuses_wider_or_duplicate_rows() {
    TestCampaign::start()
        .await
        .run_scenario(|campaign| {
            Box::pin(async move {
                let root = campaign.root_installation.policy.clone();
                let installed = dispatch_haskell_script(
                    root.as_ref(),
                    include_str!("fixtures/selected_parent_spawn.hs"),
                )
                .await;
                assert_eq!(installed["status"], "committed", "{installed}");
                let (setup, child) = campaign
                    .dispatch_native_spawn_setup(
                        "selected parent native subset admission",
                        "Actor.call selectedOwner (const ())",
                        Duration::from_secs(240),
                    )
                    .await;
                assert_eq!(setup["status"], "committed", "{setup}");
                let activation = campaign
                    .await_native_activation(
                        child.actor.identity(),
                        "selected parent's exact request",
                        Duration::from_secs(240),
                    )
                    .await;
                assert_eq!(
                    campaign
                        .forest
                        .open_request_without_reply(child.actor.identity()),
                    Some(activation.request)
                );
                let reply =
                    dispatch_haskell_script(child.policy.as_ref(), "respond (42 :: Int)").await;
                assert_eq!(reply["status"], "replied", "{reply}");
                let store = display_output::open_run_store(campaign.session_root.path()).unwrap();
                let observed = campaign
                    .drive_actor_output(
                        &store,
                        dispatch_haskell_script(
                            root.as_ref(),
                            "observed <- Actor.call selectedOwner fst\ndisplay observed",
                        ),
                    )
                    .await;
                assert_eq!(test_campaign::committed_display_text(&observed), "True");
            })
        })
        .await;
}

#[tokio::test]
async fn request_local_reply_helper_settles_exact_request_and_keeps_actor_live() {
    TestCampaign::start()
        .await
        .run_scenario(|campaign| {
            Box::pin(async move {
                let root = campaign.root_installation.policy.clone();
                let (setup, child) = campaign
                    .dispatch_native_spawn_setup(
                        "terminal reply target installation",
                        include_str!("fixtures/terminal_transfer_setup.hs"),
                        Duration::from_secs(240),
                    )
                    .await;
                assert_eq!(setup["status"], "committed", "{setup}");
                assert!(child.worktree_custody.is_some());
                assert!(!child.launch_worktrees.is_empty());

                // The startup cell has committed and cleaned up before a new
                // cell submits and retains the request through the installed driver.
                let submitted = dispatch_haskell_script(
                    root.as_ref(),
                    include_str!("fixtures/terminal_transfer_request.hs"),
                )
                .await;
                assert_eq!(submitted["status"], "committed", "{submitted}");
                let activation = campaign
                    .await_native_activation(
                        child.actor.identity(),
                        "terminal reply request activation",
                        Duration::from_secs(240),
                    )
                    .await;
                assert_eq!(
                    campaign.forest.open_request_without_reply(child.actor.identity()),
                    Some(activation.request)
                );
                let watched = dispatch_haskell_script(
                    root.as_ref(),
                    "terminalWatch <- watch Nothing (result response)",
                )
                .await;
                assert_eq!(watched["status"], "committed", "{watched}");

                let exomonad_actor::ResidentToolResponse::Workbench(reply) =
                    dispatch_haskell_script_response(child.policy.as_ref(), "respond (sessionInput + 32 :: Int)")
                        .await
                        .expect("request-local helper settles its actual typed request")
                else {
                    panic!("native reply must retain its typed workbench receipt");
                };
                assert_eq!(reply.status, WorkbenchRunStatus::Replied, "{reply:?}");
                assert_eq!(
                    reply.items.iter().filter(|receipt| {
                        receipt.terminal_transfer == Some(WorkbenchTerminalTransfer::ReplyAccepted)
                    }).count(),
                    1,
                    "exactly one native terminal transfer"
                );
                campaign.await_watch_ready().await;
                assert_eq!(
                    campaign.forest.open_request_without_reply(child.actor.identity()),
                    None
                );
                let store = display_output::open_run_store(campaign.session_root.path()).unwrap();
                let observed = campaign.drive_actor_output(&store, dispatch_haskell_script(
                    root.as_ref(),
                    "settled <- pollResponse response\ndisplay (case settled of { ResponseReady answer -> responseValue answer == 42; _ -> False })",
                )).await;
                assert_eq!(test_campaign::committed_display_text(&observed), "True");
                assert!(child.actor.terminal().get().is_none(), "reply keeps receiver live");
                assert!(campaign.actor.terminal().get().is_none(), "requester remains live");

                // The helper has awaited the first reply's complete_boxed before
                // issuing another request. Its notebook cleanup cannot own the
                // standing receiver or the next handler's native successors.
                let second_submitted = dispatch_haskell_script(
                    root.as_ref(),
                    "secondResponse <- terminalRequest (20 :: Int)\npure True",
                )
                .await;
                assert_eq!(second_submitted["status"], "committed", "{second_submitted}");
                let second_activation = campaign
                    .await_native_activation(
                        child.actor.identity(),
                        "second terminal reply request activation",
                        Duration::from_secs(240),
                    )
                    .await;
                assert_ne!(second_activation.request, activation.request);
                assert_eq!(
                    campaign.forest.open_request_without_reply(child.actor.identity()),
                    Some(second_activation.request)
                );
                let exomonad_actor::ResidentToolResponse::Workbench(second_reply) =
                    dispatch_haskell_script_response(
                        child.policy.as_ref(),
                        "respond (sessionInput + 32 :: Int)",
                    )
                    .await
                    .expect("the standing actor accepts its second actual typed request")
                else {
                    panic!("second native reply must retain its typed workbench receipt");
                };
                assert_eq!(second_reply.status, WorkbenchRunStatus::Replied, "{second_reply:?}");
                assert_eq!(
                    second_reply.items.iter().filter(|receipt| {
                        receipt.terminal_transfer == Some(WorkbenchTerminalTransfer::ReplyAccepted)
                    }).count(),
                    1,
                    "the second request has exactly one native terminal transfer"
                );
                let both_observed = campaign.drive_actor_output(&store, dispatch_haskell_script(
                    root.as_ref(),
                    "firstAgain <- pollResponse response\nsecondSettled <- await (result secondResponse)\ndisplay (case (firstAgain, secondSettled) of { (ResponseReady first, Right second) -> responseValue first == (42 :: Int) && second == (52 :: Int); _ -> False })",
                )).await;
                assert_eq!(test_campaign::committed_display_text(&both_observed), "True");
                assert_eq!(
                    campaign.forest.open_request_without_reply(child.actor.identity()),
                    None
                );
                let graph = campaign.forest.inspect_host_graph().await.unwrap();
                let receiver = graph.iter().find(|node| node.actor == child.actor.identity())
                    .expect("the same admitted actor remains in the forest");
                assert!(receiver.terminal().is_none(), "{receiver:?}");
                assert!(receiver.active_requests.is_empty(), "{receiver:?}");
                assert!(receiver.queued_requests.is_empty(), "{receiver:?}");
                assert!(child.actor.terminal().get().is_none(), "the second reply keeps the same receiver live");
                let continued = dispatch_haskell_script(child.policy.as_ref(), "pure True").await;
                assert_eq!(continued["status"], "committed", "{continued}");
                let outcomes = campaign.observe_forest_shutdown().await;
                assert!(!outcomes.is_empty());
                assert!(outcomes.iter().all(exomonad_actor::ForestRootShutdown::is_confirmed), "{outcomes:?}");
                assert!(child.actor.terminal().cleanup().expect("retained child cleanup").is_confirmed());
            })
        })
        .await;
}
