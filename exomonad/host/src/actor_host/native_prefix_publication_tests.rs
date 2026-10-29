//! Failed native cells retain receipts without publishing their private bindings.

use super::test_campaign::{dispatch_haskell_script, dispatch_haskell_script_result, TestCampaign};

async fn committed(
    policy: &dyn exomonad_actor::ResidentToolEndpoint,
    source: &str,
) -> serde_json::Value {
    let result = dispatch_haskell_script(policy, source).await;
    assert_eq!(result["status"], "committed", "{result}");
    result
}

#[tokio::test]
async fn notebook_failed_cells_preserve_public_state_and_receipts() {
    let campaign = TestCampaign::start_with_config(|admission| admission, |_| {}).await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let policy = campaign.root_installation.policy.as_ref();
                // A failed private execution must preserve the existing public declaration.
                committed(
                    policy,
                    &tidepool_testing::fixture_source(
                        "exomonad/host/src/actor_host/notebook_prefix_baseline.hs",
                    ),
                )
                .await;
                let failed = dispatch_haskell_script_result(
                    policy,
                    &tidepool_testing::fixture_source(
                        "exomonad/host/src/actor_host/notebook_prefix_failure.hs",
                    ),
                )
                .await
                .expect_err("the pattern match fails after completed native bindings");
                let exomonad_actor::ResidentToolError::Invocation(
                    exomonad_actor::KernelInvocationFailure::Workbench(failure),
                ) = failed
                else {
                    panic!("native failure classification required: {failed}");
                };
                assert_eq!(
                    failure
                        .diagnostic
                        .as_ref()
                        .expect("native failure diagnostic")
                        .phase,
                    tidepool_toolchain::failclass::Phase::Run,
                );
                assert!(
                    matches!(
                        &failure.publication,
                        Some(
                            tidepool_runtime::session::WorkbenchPublicationOutcome::NotPublished {
                                reason:
                                    tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
                            }
                        )
                    ),
                    "failed private execution must report nonpublication: {failure:?}"
                );
                let effects = failure
                    .receipts
                    .iter()
                    .flat_map(|receipt| &receipt.operations)
                    .filter(|operation| operation.effect == "listAgents")
                    .collect::<Vec<_>>();
                assert_eq!(
                    effects.len(),
                    1,
                    "the issued effect receipt is retained once: {failure:?}"
                );
                assert_eq!(
                    effects[0].disposition,
                    tidepool_runtime::session::WorkbenchOperationDisposition::Committed
                );
                // Receipts describe completed execution in the private scope;
                // they do not claim that its bindings or declarations became public.
                assert!(
                    failure.receipts.iter().any(|receipt| receipt.kind
                        == Some(tidepool_runtime::session::WorkbenchCellItemKind::Declaration)),
                    "error receipts must retain checked declaration metadata: {failure}"
                );
                for binding in ["actorsBeforeFailure", "prefixGetter", "prefixValue"] {
                    assert!(
                        failure.receipts.iter().any(|receipt| receipt
                            .installed_bindings
                            .iter()
                            .any(|name| name == binding)),
                        "{failure}"
                    );
                }
                assert!(
                    failure
                        .receipts
                        .iter()
                        .any(|receipt| receipt.output.contains("[bound prefixValue]")),
                    "completed output must survive the failure: {failure:?}"
                );
                assert!(
                    !failure.receipts.iter().any(|receipt| receipt
                        .installed_bindings
                        .iter()
                        .any(|name| name == "tailValue")),
                    "the trailing native item must not execute: {failure:?}"
                );
                let retained = committed(policy, "prefixGetter 41").await;
                assert_eq!(
                    retained["items"][0]["output"], "141",
                    "the prior public declaration is unchanged: {retained}"
                );
                let next = committed(policy, "40 + 2 :: Int").await;
                assert_eq!(
                    next["items"][0]["output"], "42",
                    "the next independent cell executes: {next}"
                );
                for binding in [
                    "actorsBeforeFailure",
                    "prefixValue",
                    "privatePrefixHelper",
                    "impossible",
                    "tailValue",
                ] {
                    let missing = dispatch_haskell_script(policy, binding).await;
                    assert_eq!(missing["status"], "rejected", "{missing}");
                    assert!(missing.to_string().contains("not in scope"), "{missing}");
                }
            })
        })
        .await;
}
