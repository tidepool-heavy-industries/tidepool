use super::super::test_campaign::{
    commit_workspace, committed_display_text, dispatch_haskell_script,
    dispatch_haskell_script_result, TestCampaign,
};
use super::*;
use exomonad_actor::{Model, Reasoning};
use harness::{
    item::Item,
    transport::{ResponsesRequest, ResponsesTurn, TransportError, Usage},
};
use serde_json::json;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Mutex,
};
use tokio::sync::Notify;

struct Offline;
impl Auth for Offline {
    fn admission(
        &self,
    ) -> Result<harness::transport::NativeTransportAdmission, harness::transport::TransportError>
    {
        Err(harness::transport::TransportError::InvalidAdmission)
    }

    fn access(&self) -> Result<String, TransportError> {
        panic!("offline fixture must not read credentials")
    }
}

#[derive(Default)]
struct ScriptState {
    requests: Mutex<Vec<ResponsesRequest>>,
    parked: Notify,
    release: Notify,
    dropped: AtomicUsize,
    hold_nested: AtomicBool,
    record_bindings: AtomicUsize,
    record_cancellations: AtomicUsize,
    record_settlements: AtomicUsize,
}
#[derive(Clone)]
struct Script(Arc<ScriptState>);
struct ParkedRequest(Arc<ScriptState>);
impl Drop for ParkedRequest {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
fn turn(items: Vec<Item>) -> ResponsesTurn {
    ResponsesTurn {
        response_id: uuid::Uuid::new_v4().to_string(),
        items,
        usage: Usage {
            input_tokens: Some(1),
            output_tokens: Some(1),
            ..Usage::default()
        },
    }
}
fn final_turn(answer: &str) -> ResponsesTurn {
    turn(vec![Item(
        json!({"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":answer}]}),
    )])
}
#[async_trait::async_trait]
impl ResponsesTransport for Script {
    fn response_contract(
        &self,
    ) -> Result<
        (
            harness::transport::ResponsesRoute,
            harness::transport::ResponsesProtocol,
        ),
        harness::transport::TransportError,
    > {
        Ok((
            harness::transport::ResponsesRoute::ChatGptPlan,
            harness::transport::ResponsesProtocol::Standard,
        ))
    }

    async fn create(
        &self,
        request: harness::transport::PreparedProviderRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        let request = request.request().clone();
        let instructions = request.instructions.clone();
        let resumed = request
            .input
            .iter()
            .any(|item| item.0["type"] == "function_call_output");
        self.0.requests.lock().unwrap().push(request);
        if instructions == "parked"
            || (instructions == "nested" && self.0.hold_nested.load(Ordering::Acquire))
        {
            let _owner = ParkedRequest(self.0.clone());
            self.0.parked.notify_one();
            self.0.release.notified().await;
            return Ok(final_turn("released"));
        }
        Ok(match (instructions.as_str(), resumed) {
            ("callback" | "nested-outer", false) => turn(vec![Item(
                json!({"type":"function_call","call_id":"echo-1","name":"echo","arguments":"{\"message\":\"hello\"}"}),
            )]),
            ("nested", _) => final_turn("nested answer"),
            ("callback" | "nested-outer", _) => final_turn("done"),
            ("budget", _) => final_turn("allowed"),
            ("record-typed", false) => turn(vec![Item(json!({
                "type":"function_call", "name":"echo", "call_id":"record-echo",
                "arguments":"{\"message\":\"record callback\"}",
            }))]),
            ("record-typed", true) => turn(vec![Item(json!({
                "type":"function_call", "name":"finalize", "call_id":"record-final",
                "arguments":serde_json::to_string(&json!({"result":{"answer":42}})).unwrap(),
            }))]),
            _ => panic!("unexpected fixture instructions {instructions}"),
        })
    }
}
fn fixture_catalog() -> crate::exomonad::model_catalog::InferenceConfig {
    use crate::exomonad::model_catalog::{
        InferenceConfig, ModelConfig, ProfileConfig, ProviderConfig,
    };
    use std::collections::BTreeMap;
    InferenceConfig {
        profile: "offline".into(),
        providers: BTreeMap::from([(
            "offline".into(),
            ProviderConfig {
                backend: exomonad_actor::Backend::OpenAIPlan,
                credential_file: Some("/tmp/tidepool-offline-unread-credential".into()),
                credential_env: None,
                endpoint: None,
                inference_limits: Default::default(),
            },
        )]),
        models: BTreeMap::from([(
            "primary".into(),
            ModelConfig {
                provider: "offline".into(),
                model: "test-model".into(),
                effort: "low".into(),
                allowed_efforts: Vec::new(),
            },
        )]),
        profiles: BTreeMap::from([(
            "offline".into(),
            ProfileConfig {
                default: "primary".into(),
                allowed: vec!["primary".into()],
            },
        )]),
    }
}

fn configure_models(config: &mut ActorHostConfig, record: bool) {
    let authored = config.workspace.join(".exomonad");
    std::fs::create_dir_all(&authored).unwrap();
    std::fs::write(
        authored.join("ModelFixture.hs"),
        tidepool_testing::fixture_source("exomonad/host/src/actor_host/fixtures/cell_model.hs"),
    )
    .unwrap();
    if record {
        std::fs::write(
            authored.join("RecordModelFixture.hs"),
            tidepool_testing::fixture_source(
                "exomonad/host/src/actor_host/fixtures/record_model.hs",
            ),
        )
        .unwrap();
    }
    crate::exomonad::write_fixture_project_config(&authored, "test-model", |project| {
        project.haskell.source_roots = vec![".".into()];
        project.haskell.modules = vec!["ModelFixture".into()];
        if record {
            project.haskell.modules.push("RecordModelFixture".into());
        }
        project.inference = Some(fixture_catalog());
    });
    commit_workspace(&config.workspace);
    config.workspace_inputs = Some(
        crate::exomonad::workspace::FrozenWorkspace::capture(
            &config.workspace,
            &config.run_directory.path(),
        )
        .unwrap(),
    );
}
type HeldBinding = Arc<Mutex<Option<Arc<dyn CellModelBinding>>>>;
struct HoldingFactory {
    inner: EmbeddedCellModelFactory<Offline, Script>,
    retained: HeldBinding,
    script: Arc<ScriptState>,
}
impl CellModelFactory for HoldingFactory {
    fn bind(
        &self,
        execution: &WorkbenchExecutionId,
        principal: PrincipalId,
        descriptor: &ActorDescriptor,
        context: Option<Arc<dyn exomonad_actor::HostedContextBinding>>,
    ) -> Arc<dyn CellModelBinding> {
        let record = descriptor.authored_label() == Some("record-model-probe");
        let mut binding: Arc<dyn CellModelBinding> = if record {
            Arc::new(EmbeddedCellModelBinding(Arc::new(CellModelService::<
                Offline,
                Script,
            >::new(
                self.inner.runtime.clone(),
                principal,
                execution.as_str().to_owned(),
                self.inner.store.clone(),
                self.inner.scheduler.clone(),
                ModelPolicy {
                    limits: Limits {
                        requests: 2,
                        ..Limits::default()
                    },
                },
                self.inner
                    .selected_transport(descriptor)
                    .expect("record fixture has exact admitted transport"),
            ))))
        } else {
            self.inner.bind(execution, principal, descriptor, context)
        };
        if record {
            self.script.record_bindings.fetch_add(1, Ordering::SeqCst);
            binding = Arc::new(ObservedRecordBinding {
                inner: binding,
                script: self.script.clone(),
            });
        }
        let mut retained = self.retained.lock().unwrap();
        if retained.is_none() {
            *retained = Some(binding.clone());
        }
        binding
    }
}
struct ObservedRecordBinding {
    inner: Arc<dyn CellModelBinding>,
    script: Arc<ScriptState>,
}
impl CellModelBinding for ObservedRecordBinding {
    fn begin_request_budget(&self) {
        self.inner.begin_request_budget();
    }
    fn prepare(
        &self,
        request: ModelReq,
        principal: PrincipalId,
        table: DataConTable,
    ) -> DeferredEffect {
        self.inner.prepare(request, principal, table)
    }
    fn cancel(&self) {
        self.script
            .record_cancellations
            .fetch_add(1, Ordering::SeqCst);
        self.inner.cancel();
    }
    fn settle(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<(), tidepool_effect::error::EffectError>> {
        Box::pin(async move {
            self.inner.settle().await?;
            self.script
                .record_settlements
                .fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

async fn campaign() -> (TestCampaign, Arc<Store>, Arc<ScriptState>, HeldBinding) {
    campaign_configured(false).await
}

async fn campaign_configured(
    record: bool,
) -> (TestCampaign, Arc<Store>, Arc<ScriptState>, HeldBinding) {
    let store = Arc::new(Store::memory().unwrap());
    let script = Arc::new(ScriptState::default());
    let retained = Arc::new(Mutex::new(None));
    let catalog = fixture_catalog().resolve().unwrap();
    let selected_transport = script.clone();
    let mut inner = EmbeddedCellModelFactory::<Offline, _>::new(
        store.clone(),
        Arc::new(JobScheduler::new(4).unwrap()),
        Arc::new(move |choice| {
            let selected = catalog_model(&catalog, choice)?;
            Ok((
                Script(selected_transport.clone()),
                selected.model.value().to_owned(),
                super::super::reasoning_effort(&choice.reasoning),
            ))
        }),
    );
    let (_storage, mut factory_config) = policy_config();
    factory_config
        .workspace_inputs
        .as_mut()
        .unwrap()
        .model_catalog = Some(fixture_catalog().resolve().unwrap());
    inner.launch_config = Some(Arc::new(factory_config));
    let factory = Arc::new(HoldingFactory {
        inner,
        retained: retained.clone(),
        script: script.clone(),
    });
    let campaign = TestCampaign::start_with_model_factory(
        |admission| admission,
        |config| configure_models(config, record),
        None,
        Some(factory),
    )
    .await;
    (campaign, store, script, retained)
}
async fn displayed(
    campaign: &mut TestCampaign,
    endpoint: &dyn exomonad_actor::ResidentToolEndpoint,
    source: &str,
) -> serde_json::Value {
    let store = super::super::display_output::open_run_store(campaign.session_root.path()).unwrap();
    campaign
        .drive_actor_output(&store, dispatch_haskell_script(endpoint, source))
        .await
}

fn same_terminal_reply(
    owner: &exomonad_actor::KernelWorkbenchReply,
    dispatch: &Result<exomonad_actor::ResidentToolResponse, exomonad_actor::ResidentToolError>,
) -> bool {
    use exomonad_actor::{ResidentToolError, ResidentToolResponse};
    match (owner, dispatch) {
        (Ok(expected), Ok(ResidentToolResponse::Workbench(actual))) => expected == actual,
        (Ok(expected), Ok(ResidentToolResponse::Value(actual))) => {
            serde_json::to_value(expected).unwrap() == *actual
        }
        (Err(expected), Err(ResidentToolError::Invocation(actual))) => expected == actual,
        _ => false,
    }
}

#[test]
fn cancellation_terminal_comparison_refuses_mismatched_owner_results() {
    use exomonad_actor::{
        ActorId, ActorRef, KernelInvocationFailure, ResidentToolError, ResidentToolResponse,
    };
    use tidepool_runtime::session::{WorkbenchResponse, WorkbenchRunStatus};
    let response = WorkbenchResponse {
        status: WorkbenchRunStatus::Committed,
        summary: None,
        items: Vec::new(),
        next_index: 1,
        total: 1,
        publication: None,
    };
    let failure = KernelInvocationFailure::Cancelled {
        actor: ActorRef::first(ActorId(42)),
    };
    let successful_owner = Ok(response.clone());
    let failed_owner = Err(failure.clone());
    let typed = Ok(ResidentToolResponse::Workbench(response.clone()));
    let projected = Ok(ResidentToolResponse::Value(
        serde_json::to_value(&response).unwrap(),
    ));
    let failed = Err(ResidentToolError::Invocation(failure));
    assert!(same_terminal_reply(&successful_owner, &typed));
    assert!(same_terminal_reply(&successful_owner, &projected));
    assert!(same_terminal_reply(&failed_owner, &failed));
    assert!(!same_terminal_reply(&successful_owner, &failed));
    assert!(!same_terminal_reply(&failed_owner, &typed));
    let mut changed = response;
    changed.status = WorkbenchRunStatus::Completed;
    assert!(!same_terminal_reply(
        &successful_owner,
        &Ok(ResidentToolResponse::Workbench(changed)),
    ));
    assert!(!same_terminal_reply(
        &failed_owner,
        &Err(ResidentToolError::Invocation(
            KernelInvocationFailure::Cancelled {
                actor: ActorRef::first(ActorId(43)),
            }
        )),
    ));
}

#[tokio::test]
async fn record_actor_model_calls_retain_one_binding_and_retire_it_after_typed_replies() {
    let (campaign, store, script, _) = campaign_configured(true).await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let endpoint = campaign.root_installation.policy.clone();
                let first = displayed(
                    campaign,
                    endpoint.as_ref(),
                    include_str!("../fixtures/record_model_first.hs"),
                )
                .await;
                assert_eq!(committed_display_text(&first), "True");
                assert_eq!(script.record_bindings.load(Ordering::SeqCst), 1);
                assert_eq!(script.record_cancellations.load(Ordering::SeqCst), 0);
                assert_eq!(script.record_settlements.load(Ordering::SeqCst), 0);

                let second = displayed(
                    campaign,
                    endpoint.as_ref(),
                    include_str!("../fixtures/record_model_second.hs"),
                )
                .await;
                assert_eq!(committed_display_text(&second), "True");
                assert_eq!(script.record_bindings.load(Ordering::SeqCst), 1);
                assert_eq!(script.record_cancellations.load(Ordering::SeqCst), 0);
                assert_eq!(script.record_settlements.load(Ordering::SeqCst), 0);
                let requests = script.requests.lock().unwrap().clone();
                assert_eq!(requests.len(), 4);
                for (request, expected) in
                    requests.iter().zip(["first", "first", "second", "second"])
                {
                    let inputs = request
                        .input
                        .iter()
                        .filter(|item| item.0["role"] == "user")
                        .map(|item| item.0["content"].clone())
                        .collect::<Vec<_>>();
                    assert_eq!(inputs, vec![json!([{"type":"input_text","text":expected}])]);
                }
                for request in [&requests[1], &requests[3]] {
                    let outputs = request
                        .input
                        .iter()
                        .filter(|item| item.0["type"] == "function_call_output")
                        .map(|item| {
                            serde_json::from_str::<serde_json::Value>(
                                item.0["output"].as_str().unwrap(),
                            )
                            .unwrap()
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(outputs, vec![json!("record callback")]);
                }
                assert!(requests
                    .iter()
                    .all(|request| request.model == "test-model"
                        && request.pinned_effort == Effort::Low));
                assert_eq!(
                    store
                        .events(None)
                        .unwrap()
                        .iter()
                        .filter(|event| event.kind == "model_invocation_receipt")
                        .count(),
                    4
                );

                let retired = displayed(
                    campaign,
                    endpoint.as_ref(),
                    include_str!("../fixtures/record_model_retire.hs"),
                )
                .await;
                assert_eq!(committed_display_text(&retired), "True");
                assert_eq!(script.record_bindings.load(Ordering::SeqCst), 1);
                assert!(script.record_cancellations.load(Ordering::SeqCst) >= 1);
                assert_eq!(script.record_settlements.load(Ordering::SeqCst), 1);
                let before_refusal = campaign
                    .forest
                    .inspect_host_graph()
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|node| node.actor)
                    .collect::<Vec<_>>();
                let refused = dispatch_haskell_script_result(
                    endpoint.as_ref(),
                    include_str!("../fixtures/record_model_denied.hs"),
                )
                .await
                .expect_err("omitting the explicit grant must refuse actor admission");
                let exomonad_actor::ResidentToolError::Invocation(failure) = refused else {
                    panic!("actor admission must retain its typed execution refusal: {refused:?}");
                };
                let exomonad_actor::KernelInvocationFailure::Workbench(failure) = failure else {
                    panic!("actor admission must reject its workbench input: {failure:?}");
                };
                assert_eq!(
                    failure.point,
                    tidepool_runtime::session::WorkbenchFailurePoint::InputUnit { index: 0 }
                );
                assert_eq!(failure.total, 1);
                assert_eq!(
                    failure.detail,
                    "actor protocol violation: declared model effects differ from model permissions"
                );
                let receipt = failure
                    .receipts
                    .last()
                    .expect("admission failure retains the input receipt");
                assert_eq!(
                    receipt.status,
                    tidepool_runtime::session::WorkbenchItemStatus::Rejected
                );
                assert_eq!(script.record_bindings.load(Ordering::SeqCst), 1);
                assert_eq!(script.requests.lock().unwrap().len(), 4);
                assert_eq!(
                    before_refusal,
                    campaign
                        .forest
                        .inspect_host_graph()
                        .await
                        .unwrap()
                        .into_iter()
                        .map(|node| node.actor)
                        .collect::<Vec<_>>()
                );
            })
        })
        .await;
}

#[tokio::test]
async fn resident_model_callback_and_hook_keep_caller_effects_and_retained_result() {
    let (campaign, store, script, _) = campaign().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let endpoint = campaign.root_installation.policy.clone();
                let capability = displayed(
                    campaign,
                    endpoint.as_ref(),
                    "display (case ModelFixture.modelCapabilityKeys of { [Tidepool.Effects.Core.EffectModelCallOpenAI] -> True; _ -> False })",
                )
                .await;
                assert_eq!(committed_display_text(&capability), "True");
                let result = displayed(
                    campaign,
                    endpoint.as_ref(),
                    "modelCallbackResult <- ModelFixture.callbackCell\ndisplay (case fst modelCallbackResult of { Right answer -> answer == \"done\"; _ -> False })",
                )
                .await;
                assert_eq!(committed_display_text(&result), "True");
                let output_lines = result["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|item| item["output"].as_str().unwrap().lines())
                    .collect::<Vec<_>>();
                for expected in ["model callback", "model hook"] {
                    assert_eq!(
                        output_lines.iter().filter(|line| **line == expected).count(),
                        1,
                        "the real caller Console effect must run once: {result}"
                    );
                }
                let invalid = dispatch_haskell_script(
                    endpoint.as_ref(),
                    "import qualified Exomonad.Models as Models\nlet invalidChoice = Models.openAI \"catalog\" \"primary\" (Models.ArgonOptions Models.EffortLow)",
                ).await;
                assert_eq!(invalid["status"], "rejected", "{invalid}");
                assert_eq!(invalid["items"][0]["failureLayer"], "compile", "{invalid}");
                let diagnostic = invalid.to_string();
                assert!(diagnostic.contains("OpenAIOptions") && diagnostic.contains("ArgonOptions"),
                    "expected an options type mismatch, got: {diagnostic}");
                let requests = script.requests.lock().unwrap();
                assert_eq!(requests.len(), 2);
                assert!(requests
                    .iter()
                    .all(|request| request.model == "test-model"
                        && request.pinned_effort == Effort::Low));
                drop(requests);
                let events = store.events(None).unwrap();
                let retained = events
                    .iter()
                    .filter(|event| event.kind == "model_tool_result")
                    .collect::<Vec<_>>();
                assert_eq!(retained.len(), 1);
                let payload: serde_json::Value =
                    serde_json::from_str(&retained[0].payload).unwrap();
                assert_eq!(payload["output"]["type"], "function_call_output");
                assert!(payload["output"]["output"]
                    .as_str()
                    .unwrap()
                    .contains("hello"));
            })
        })
        .await;
}
#[tokio::test]
async fn resident_nested_model_and_separate_cell_budget_use_original_execution_owner() {
    let (campaign, _, script, _) = campaign().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let endpoint = campaign.root_installation.policy.clone();
                let nested = displayed(
                    campaign,
                    endpoint.as_ref(),
                    "import qualified Tidepool.Model as ModelApi\nnestedModelOutcome <- ModelFixture.nestedCell\ndisplay (case nestedModelOutcome of { Right answer -> answer == \"done\"; _ -> False })",
                )
                .await;
                assert_eq!(committed_display_text(&nested), "True");
                assert_eq!(script.requests.lock().unwrap().len(), 3);
                let limited = displayed(
                    campaign,
                    endpoint.as_ref(),
                    "limitedNestedModelOutcome <- ModelFixture.nestedBudgetCell\ndisplay (case limitedNestedModelOutcome of { Left (ModelApi.ModelBudgetExceeded ModelApi.ProviderRequests) -> True; _ -> False })",
                )
                .await;
                assert_eq!(committed_display_text(&limited), "True");
                assert_eq!(
                    script.requests.lock().unwrap().len(),
                    5,
                    "outer invocation exhaustion latches the shared cell allowance"
                );
                for _ in 0..2 {
                    let receipt = displayed(
                        campaign,
                        endpoint.as_ref(),
                        "modelBudgetResult <- ModelFixture.budgetCell\ndisplay (case modelBudgetResult of { (16, Left (ModelApi.ModelBudgetExceeded ModelApi.ProviderRequests)) -> True; _ -> False })",
                    )
                    .await;
                    assert_eq!(committed_display_text(&receipt), "True");
                }
                assert_eq!(
                    script.requests.lock().unwrap().len(),
                    37,
                    "second cell receives its own sixteen-request host allowance"
                );
            })
        })
        .await;
}
#[tokio::test]
async fn resident_parked_model_allows_another_cell_and_cancels_without_late_provider_work() {
    use exomonad_tool::{ToolArguments, ToolInvocation, ToolInvocationContext};
    let (campaign, store, script, retained) = campaign().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                script.hold_nested.store(true, Ordering::Release);
                let endpoint = campaign.root_installation.policy.clone();
                let context = ToolInvocationContext::external(
                    "model-test".into(),
                    "parked-turn".into(),
                    "parked-call".into(),
                    Some("parked-call".into()),
                    None,
                );
                let mut task = tokio::spawn(endpoint.dispatch_boxed(ToolInvocation {
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw("ModelFixture.nestedCell".into()),
                    context: Some(context.clone()),
                }));
                tokio::time::timeout(
                    std::time::Duration::from_secs(180),
                    async {
                        tokio::select! {
                            biased;
                            result = &mut task => panic!(
                                "model dispatch terminated before the provider parked: {result:?}"
                            ),
                            _ = script.parked.notified() => {}
                        }
                    },
                )
                .await
                .expect("model provider did not park before the progress deadline");
                let receipt = tokio::time::timeout(
                    std::time::Duration::from_secs(180),
                    displayed(campaign, endpoint.as_ref(), "display (42 :: Int)"),
                )
                .await
                .unwrap();
                assert_eq!(committed_display_text(&receipt), "42");
                assert!(!task.is_finished(), "the original dispatch remains pending");
                assert_eq!(script.dropped.load(Ordering::SeqCst), 0);
                let cancelled = tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    endpoint.cancel_workbench_boxed(context, exomonad_actor::WorkbenchCancellationCause::Unknown),
                )
                .await
                .unwrap()
                .unwrap();
                let exomonad_actor::WorkbenchCancellationOutcome::Cancelled {
                    execution,
                    reply: owner_reply,
                } = cancelled
                else {
                    panic!("the actual parked model cell must cancel: {cancelled:?}");
                };
                let native_items = match &owner_reply {
                    Ok(response) => response.items.as_slice(),
                    Err(failure) => failure.receipts(),
                };
                assert!(native_items
                    .iter()
                    .flat_map(|item| &item.operations)
                    .all(|operation| operation.id.execution == execution));
                let held = retained
                    .lock()
                    .unwrap()
                    .clone()
                    .expect("original binding retained");
                assert!(Arc::strong_count(&held) >= 2);
                let receipts = store
                    .events(None)
                    .unwrap()
                    .into_iter()
                    .filter(|event| event.kind == "model_invocation_receipt")
                    .map(|event| serde_json::from_str::<serde_json::Value>(&event.payload).unwrap())
                    .collect::<Vec<_>>();
                assert_eq!(
                    receipts.len(),
                    2,
                    "outer callback and nested model must settle before cancellation reply"
                );
                assert!(receipts
                    .iter()
                    .all(|receipt| receipt["outcome"]["kind"] == "cancelled"));
                let actual = tokio::time::timeout(std::time::Duration::from_secs(30), task)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    same_terminal_reply(&owner_reply, &actual),
                    "dispatch must return the exact cancellation owner's terminal reply: owner={owner_reply:?}, dispatch={actual:?}"
                );
                script.release.notify_waiters();
                assert_eq!(script.requests.lock().unwrap().len(), 2);
                assert_eq!(script.dropped.load(Ordering::SeqCst), 1);
            })
        })
        .await;
}

fn policy_config() -> (tempfile::TempDir, ActorHostConfig) {
    let storage = tempfile::tempdir().unwrap();
    let workspace = serde_json::from_value(json!({
        "include": [], "modules": [], "prompts": {}, "models": {
            "fast":"admitted-model", "luna":"configured-luna",
            "sol":"configured-sol", "astra":"configured-astra",
            "sol-twin":"configured-sol", "unrelated":"unadmitted-model"
        },
        "files": {}, "config": "", "library_identity": "", "runtime_orchestration": ""
    }))
    .unwrap();
    let config = ActorHostConfig {
        run_id: "model-policy-test".into(),
        systemd_slice: None,
        source_exclude: vec![],
        source_import: Default::default(),
        command_resources: None,
        exomonad_executable: Default::default(),
        workspace_inputs: Some(workspace),
        workspace: Default::default(),
        haskell_root: Default::default(),
        run_directory: tidepool_atomic_write::DirectoryAnchor::open_existing(storage.path())
            .unwrap(),
        root_binding_path: Default::default(),

        embedded: None,
        inference_auth: None,
        tmux_session: String::new(),
        model: Model::for_backend(exomonad_actor::Backend::OpenAIPlan, "default-model"),
        reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
            exomonad_actor::OpenAIReasoning::OpenAIMedium,
        ),

        pane_environment: Default::default(),
        jev: None,
    };
    (storage, config)
}

#[tokio::test]
async fn typed_cell_model_selection_checks_actor_grants_before_provider_work() {
    use exomonad_actor::{ActorCapabilities, ActorPlacement, ModelGrant, ModelPermissions};
    use exomonad_tool::{ModelFamily, ModelOperation, ModelPermission};
    let (_storage, mut config) = policy_config();
    let catalog = fixture_catalog().resolve().unwrap();
    config.workspace_inputs.as_mut().unwrap().model_catalog = Some(catalog.clone());
    let choice = tidepool_bridge_effects::ModelSelectionEnvelope {
        catalog_identity: catalog.identity.clone(),
        key: catalog.primary.clone(),
        reasoning: catalog.models[&catalog.primary].reasoning,
    };
    let selected = &catalog.models[&catalog.primary];
    let identity = AdmittedModelIdentity::new(
        catalog.identity.clone(),
        catalog.primary.clone(),
        selected.provider.clone(),
        selected.model.clone(),
    )
    .unwrap();
    let permission = ModelPermission {
        operation: ModelOperation::ModelCall,
        family: ModelFamily::OpenAI,
    };
    let permissions = ModelPermissions::new(vec![ModelGrant::new(
        permission,
        identity,
        vec![choice.reasoning],
    )
    .unwrap()])
    .unwrap();
    let descriptor = ActorDescriptor::new(
        "selected-cell",
        ActorPlacement {
            session: tidepool_repr::SessionId(1),
            resource_scope: tidepool_codegen::suspension::RealmId(1),
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    )
    .with_capabilities(ActorCapabilities::default().with_model_permissions(permissions));
    let script = Arc::new(ScriptState::default());
    let transport = script.clone();
    let factory = EmbeddedCellModelFactory::<Offline, Script>::new(
        Arc::new(Store::memory().unwrap()),
        Arc::new(JobScheduler::new(1).unwrap()),
        Arc::new(move |choice| {
            Ok((
                Script(transport.clone()),
                "test-model".into(),
                super::super::reasoning_effort(&choice.reasoning),
            ))
        }),
    )
    .with_launch_config(&config);
    let selection = factory.selected_transport(&descriptor).unwrap();
    let denied = factory
        .selected_transport(
            &descriptor
                .clone()
                .with_capabilities(ActorCapabilities::default()),
        )
        .unwrap();
    let store = factory.store.clone();
    let requests = script.clone();
    tokio::task::spawn_blocking(move || {
        let caller = PrincipalId::new(1, 1);
        let service = CellModelService::<Offline, Script>::new(
            tokio::runtime::Handle::current(),
            caller,
            "selected-cell".into(),
            store.clone(),
            Arc::new(JobScheduler::new(1).unwrap()),
            ModelPolicy {
                limits: Limits::default(),
            },
            selection,
        );
        let request = |selection: serde_json::Value| {
            json!({"instructions":"budget","input":"explicit input",
            "selection":selection,"limits":{},"tools":[],"result_schema":null,"after_tool":false})
        };
        for invalid in [serde_json::Value::Null, json!({}), {
            let mut stale = json!(choice);
            stale["catalog_identity"] = json!("stale");
            stale
        }] {
            assert!(service
                .start(caller, ModelFamily::OpenAI, request(invalid))
                .is_err());
        }
        let mut extra_effort = choice.clone();
        extra_effort.reasoning =
            Reasoning::for_backend(exomonad_actor::Backend::OpenAIPlan, "high").unwrap();
        assert!(service
            .start(caller, ModelFamily::OpenAI, request(json!(extra_effort)))
            .is_err());
        assert!(denied(&choice).is_err());
        assert!(requests.requests.lock().unwrap().is_empty());
        assert!(store.events(None).unwrap().is_empty());
        let receipt = service
            .start(caller, ModelFamily::OpenAI, request(json!(choice)))
            .unwrap();
        assert_eq!(receipt["receipt"]["outcome"]["value"], "allowed");
        assert_eq!(receipt["receipt"]["counts"]["requests"], 1);
    })
    .await
    .unwrap();
    let requests = script.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "test-model");
    assert_eq!(requests[0].pinned_effort, Effort::Low);
    assert_eq!(
        factory
            .store
            .events(None)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "model_invocation_receipt")
            .count(),
        1
    );
}

#[test]
fn catalog_transport_binds_selected_provider_and_rejects_foreign_choices() {
    use crate::exomonad::model_catalog::{ProviderConfig, ResolvedCatalog, ResolvedModel};
    use exomonad_actor::{ArgonEffort, Backend, DeepSeekReasoning};
    use harness::transport::{ResponsesProtocol, ResponsesRoute};
    use std::collections::BTreeMap;
    use tidepool_bridge_effects::ModelSelectionEnvelope;
    let store = Arc::new(Store::memory().unwrap());
    let provider = |backend| ProviderConfig {
        backend,
        credential_file: None,
        credential_env: Some("TIDEPOOL_OFFLINE_UNREAD_CREDENTIAL".into()),
        endpoint: None,
        inference_limits: Default::default(),
    };
    let configurations: BTreeMap<String, ProviderConfig> = BTreeMap::from([
        ("deepseek".into(), provider(Backend::DeepSeek)),
        ("argon".into(), provider(Backend::GeminiInteractions)),
    ]);
    let providers = configurations
        .iter()
        .map(|(name, config)| {
            (
                name.clone(),
                RunAuth::from_provider(config, store.clone(), "offline".into()).unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let catalog = ResolvedCatalog {
        identity: "frozen-identity".into(),
        primary: "flash".into(),
        providers: configurations,
        models: BTreeMap::from([
            (
                "flash".into(),
                ResolvedModel {
                    provider: "deepseek".into(),
                    model: Model::DeepSeekFlash,
                    reasoning: Reasoning::DeepSeekReasoning(DeepSeekReasoning::DeepSeekLow),
                    allowed_efforts: vec![Reasoning::DeepSeekReasoning(
                        DeepSeekReasoning::DeepSeekLow,
                    )],
                },
            ),
            (
                "argon".into(),
                ResolvedModel {
                    provider: "argon".into(),
                    model: Model::GeminiArgon,
                    reasoning: Reasoning::ArgonReasoning(ArgonEffort::EffortLow),
                    allowed_efforts: vec![
                        Reasoning::ArgonReasoning(ArgonEffort::EffortLow),
                        Reasoning::ArgonReasoning(ArgonEffort::EffortHigh),
                    ],
                },
            ),
        ]),
    };
    let choice = ModelSelectionEnvelope {
        catalog_identity: catalog.identity.clone(),
        key: "argon".into(),
        reasoning: Reasoning::ArgonReasoning(ArgonEffort::EffortHigh),
    };
    // The primary is DeepSeek; an explicit Argon selection must create Gemini's client.
    let (client, model, effort) = catalog_transport(&catalog, &providers, &choice).unwrap();
    assert_eq!(
        client.response_contract().unwrap(),
        (
            ResponsesRoute::GeminiInteractions,
            ResponsesProtocol::Interactions
        )
    );
    assert_eq!(model, "gemini-4-argon");
    assert_eq!(effort, Effort::High);
    let flash = ModelSelectionEnvelope {
        key: "flash".into(),
        reasoning: Reasoning::DeepSeekReasoning(DeepSeekReasoning::DeepSeekLow),
        ..choice.clone()
    };
    assert_eq!(
        catalog_transport(&catalog, &providers, &flash)
            .unwrap()
            .0
            .response_contract()
            .unwrap(),
        (ResponsesRoute::DeepSeek, ResponsesProtocol::Standard)
    );
    for invalid in [
        ModelSelectionEnvelope {
            catalog_identity: "stale".into(),
            ..choice.clone()
        },
        ModelSelectionEnvelope {
            key: "unknown".into(),
            ..choice.clone()
        },
        ModelSelectionEnvelope {
            reasoning: flash.reasoning,
            ..choice.clone()
        },
    ] {
        assert!(catalog_transport(&catalog, &providers, &invalid).is_err());
    }
    assert!(catalog_transport(&catalog, &BTreeMap::new(), &choice).is_err());
    let run = tempfile::tempdir().unwrap();
    let runtime =
        super::super::embedded_harness::EmbeddedHarnessRuntime::open(run.path(), 1).unwrap();
    runtime
        .configure_inference(providers["deepseek"].clone())
        .unwrap();
    runtime.configure_providers(providers).unwrap();
    let (_storage, mut config) = policy_config();
    config.model = Model::DeepSeekFlash;
    config.reasoning = flash.reasoning;
    config.workspace_inputs.as_mut().unwrap().model_catalog = Some(catalog.clone());
    runtime.configure_context_models(&config).unwrap();
    let permission = exomonad_actor::ConversationPermission::new(
        AdmittedModelIdentity::new(
            catalog.identity.clone(),
            "argon".into(),
            "argon".into(),
            Model::GeminiArgon,
        )
        .unwrap(),
        vec![choice.reasoning],
    )
    .unwrap();
    let medium = Reasoning::ArgonReasoning(ArgonEffort::EffortMedium);
    for efforts in [vec![medium], vec![choice.reasoning, medium]] {
        let excluded_effort =
            exomonad_actor::ConversationPermission::new(permission.model().clone(), efforts)
                .unwrap();
        assert!(runtime.conversation_auth(&excluded_effort).is_err());
    }
    let actor_auth = runtime.conversation_auth(&permission).unwrap();
    assert_eq!(
        harness::transport::ResponsesClient::new(actor_auth)
            .response_contract()
            .unwrap(),
        (
            ResponsesRoute::GeminiInteractions,
            ResponsesProtocol::Interactions
        )
    );
    for identity in [
        AdmittedModelIdentity::new(
            "stale".into(),
            "argon".into(),
            "argon".into(),
            Model::GeminiArgon,
        )
        .unwrap(),
        AdmittedModelIdentity::new(
            catalog.identity.clone(),
            "argon".into(),
            "deepseek".into(),
            Model::GeminiArgon,
        )
        .unwrap(),
        AdmittedModelIdentity::new(
            catalog.identity.clone(),
            "flash".into(),
            "argon".into(),
            Model::GeminiArgon,
        )
        .unwrap(),
    ] {
        let forged =
            exomonad_actor::ConversationPermission::new(identity, vec![choice.reasoning]).unwrap();
        assert!(runtime.conversation_auth(&forged).is_err());
    }
    assert!(
        store.events(None).unwrap().is_empty(),
        "selection checks must not issue provider work"
    );
}

#[tokio::test]
async fn catalog_selected_model_calls_use_distinct_provider_http_and_refuse_ungranted_work() {
    use crate::exomonad::model_catalog::{
        InferenceConfig, ModelConfig, ProfileConfig, ProviderConfig,
    };
    use exomonad_actor::{
        ActorCapabilities, ActorPlacement, Backend, ModelGrant, ModelPermissions,
    };
    use exomonad_tool::{ModelFamily, ModelOperation, ModelPermission};
    use std::{collections::BTreeMap, io::Write, os::unix::fs::OpenOptionsExt};
    use tidepool_bridge_effects::ModelSelectionEnvelope;

    let files = tempfile::tempdir().unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut providers = BTreeMap::new();
    let mut models = BTreeMap::new();
    let mut servers = Vec::new();
    for (key, model, marker) in [
        ("executor", "deepseek-flash", "offline-executor-key"),
        ("planner", "deepseek-v4-pro", "offline-planner-key"),
    ] {
        let key_file = files.path().join(key);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&key_file)
            .unwrap();
        writeln!(file, "{marker}").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let captured = observed.clone();
        let app = axum::Router::new().route("/responses", axum::routing::post(
            move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<serde_json::Value>| {
                let captured = captured.clone();
                async move {
                    assert_eq!(headers["authorization"].to_str().unwrap(), format!("Bearer {marker}"));
                    assert_eq!(body["model"], model);
                    assert_eq!(body["reasoning"], json!({"effort":"high"}));
                    assert!(body.get("prompt_cache_key").is_none());
                    captured.lock().unwrap().push((key, body));
                    let response = json!({"id":format!("response-{key}"),"status":"completed",
                        "model":model,"output":[{"type":"message","id":format!("message-{key}"),
                        "role":"assistant","status":"completed","content":[{"type":"output_text",
                        "text":format!("{key} λ 🪼")}]}],"usage":{"input_tokens":9,"output_tokens":3,
                        "input_tokens_details":{"cached_tokens":0}}});
                    let wire = format!("event: response.completed\ndata: {}\n\n",
                        json!({"type":"response.completed","response":response}));
                    let chunks = wire.as_bytes().chunks(3).map(|part|
                        Ok::<_, std::convert::Infallible>(axum::body::Bytes::copy_from_slice(part)))
                        .collect::<Vec<_>>();
                    axum::response::Response::builder().header("content-type", "text/event-stream")
                        .body(axum::body::Body::from_stream(futures_util::stream::iter(chunks))).unwrap()
                }
            }
        ));
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
        });
        servers.push((stop, task));
        providers.insert(
            key.into(),
            ProviderConfig {
                backend: Backend::DeepSeek,
                credential_file: Some(key_file),
                credential_env: None,
                endpoint: Some(format!("http://{address}/responses")),
                inference_limits: Default::default(),
            },
        );
        models.insert(
            key.into(),
            ModelConfig {
                provider: key.into(),
                model: model.into(),
                effort: "high".into(),
                allowed_efforts: vec!["high".into()],
            },
        );
    }
    let catalog = InferenceConfig {
        profile: "offline".into(),
        providers,
        models,
        profiles: BTreeMap::from([(
            "offline".into(),
            ProfileConfig {
                default: "executor".into(),
                allowed: vec!["executor".into(), "planner".into()],
            },
        )]),
    }
    .resolve()
    .unwrap();
    let runtime =
        super::super::embedded_harness::EmbeddedHarnessRuntime::open(files.path(), 1).unwrap();
    let auth = catalog
        .providers
        .iter()
        .map(|(key, provider)| {
            (
                key.clone(),
                RunAuth::from_provider(provider, runtime.store(), runtime.run_identity().into())
                    .unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let expected_contracts = auth
        .iter()
        .map(|(key, auth)| (key.clone(), auth.admission().unwrap().contract().clone()))
        .collect::<BTreeMap<_, _>>();
    runtime
        .configure_inference(auth["executor"].clone())
        .unwrap();
    runtime.configure_providers(auth).unwrap();
    let (_storage, mut config) = policy_config();
    config.model = Model::DeepSeekFlash;
    config.reasoning = catalog.models["executor"].reasoning;
    config.workspace_inputs.as_mut().unwrap().model_catalog = Some(catalog.clone());
    let settings = toml::from_str(
        "provider='deepseek'\nlisten='127.0.0.1:0'\ncompaction_input_tokens=2_048\n",
    )
    .unwrap();
    let factory = admitted_runtime_factory(&runtime, &settings, &config);
    let permissions = ModelPermissions::new(
        catalog
            .models
            .iter()
            .map(|(key, model)| {
                ModelGrant::new(
                    ModelPermission {
                        operation: ModelOperation::ModelCall,
                        family: ModelFamily::DeepSeek,
                    },
                    AdmittedModelIdentity::new(
                        catalog.identity.clone(),
                        key.clone(),
                        model.provider.clone(),
                        model.model.clone(),
                    )
                    .unwrap(),
                    vec![model.reasoning],
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let descriptor = ActorDescriptor::new(
        "http-selected",
        ActorPlacement {
            session: tidepool_repr::SessionId(1),
            resource_scope: tidepool_codegen::suspension::RealmId(1),
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    )
    .with_capabilities(ActorCapabilities::default().with_model_permissions(permissions));
    let selected = factory.selected_transport(&descriptor).unwrap();
    let denied = factory
        .selected_transport(
            &descriptor
                .clone()
                .with_capabilities(ActorCapabilities::default()),
        )
        .unwrap();
    let store = runtime.store();
    let work_store = store.clone();
    let observed_before_work = observed.clone();
    tokio::task::spawn_blocking(move || {
        let caller = PrincipalId::new(1, 1);
        let service = CellModelService::<RunAuth, _>::new(
            tokio::runtime::Handle::current(),
            caller,
            "catalog-http".into(),
            work_store.clone(),
            Arc::new(JobScheduler::new(1).unwrap()),
            ModelPolicy {
                limits: Limits::default(),
            },
            selected,
        );
        let choice = |key: &str| ModelSelectionEnvelope {
            catalog_identity: catalog.identity.clone(),
            key: key.into(),
            reasoning: catalog.models[key].reasoning,
        };
        let request = |selection| {
            json!({"instructions":"offline routing","input":"Unicode λ 🪼",
            "selection":selection,"limits":{},"tools":[],"result_schema":null,"after_tool":false})
        };
        let mut wrong_catalog = choice("planner");
        wrong_catalog.catalog_identity = "foreign-catalog".into();
        let mut wrong_effort = choice("planner");
        wrong_effort.reasoning = Reasoning::for_backend(Backend::DeepSeek, "low").unwrap();
        let mut wrong_key = choice("planner");
        wrong_key.key = "unadmitted".into();
        for invalid in [wrong_catalog, wrong_effort, wrong_key] {
            assert!(service
                .start(caller, ModelFamily::DeepSeek, request(json!(invalid)))
                .is_err());
        }
        assert!(service
            .start(
                caller,
                ModelFamily::OpenAI,
                request(json!(choice("planner")))
            )
            .is_err());
        let denied_service = CellModelService::<RunAuth, _>::new(
            tokio::runtime::Handle::current(),
            caller,
            "catalog-http-denied".into(),
            work_store.clone(),
            Arc::new(JobScheduler::new(1).unwrap()),
            ModelPolicy {
                limits: Limits::default(),
            },
            denied,
        );
        assert!(denied_service
            .start(
                caller,
                ModelFamily::DeepSeek,
                request(json!(choice("planner")))
            )
            .is_err());
        assert!(observed_before_work.lock().unwrap().is_empty());
        assert!(
            work_store.events(None).unwrap().is_empty(),
            "refusal must precede provider claims"
        );
        for key in ["planner", "executor"] {
            let receipt = service
                .start(caller, ModelFamily::DeepSeek, request(json!(choice(key))))
                .unwrap();
            assert_eq!(
                receipt["receipt"]["outcome"]["value"],
                format!("{key} λ 🪼")
            );
            assert_eq!(receipt["receipt"]["counts"]["requests"], 1);
        }
    })
    .await
    .unwrap();
    assert_eq!(
        observed
            .lock()
            .unwrap()
            .iter()
            .map(|(key, _)| *key)
            .collect::<Vec<_>>(),
        ["planner", "executor"]
    );
    let events = store.events(None).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "model_invocation_receipt")
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "responses_transport")
            .count(),
        2
    );
    let mut issued_models = std::collections::BTreeSet::new();
    let mut issued_requests = std::collections::BTreeSet::new();
    for event in events
        .iter()
        .filter(|event| event.kind == "responses_transport")
    {
        let observation: harness::transport::TransportObservation =
            serde_json::from_str(&event.payload).unwrap();
        assert_eq!(
            observation.backend,
            Some(harness::transport::ResponsesRoute::DeepSeek)
        );
        assert_eq!(observation.returned_model, observation.requested_model);
        let usage = observation.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(9));
        assert_eq!(usage.output_tokens, Some(3));
        assert_eq!(usage.cached_tokens, Some(0));
        assert!(issued_requests.insert(event.request.as_ref().unwrap().0.clone()));
        assert!(issued_models.insert(observation.requested_model.clone().unwrap()));
        let contract = store
            .native_transport_contract(event.request.as_ref().unwrap())
            .unwrap()
            .unwrap();
        let key = match observation.requested_model.as_deref().unwrap() {
            "deepseek-flash" => "executor",
            "deepseek-v4-pro" => "planner",
            other => panic!("unselected model: {other}"),
        };
        assert_eq!(contract, expected_contracts[key]);
    }
    assert_eq!(
        issued_models,
        std::collections::BTreeSet::from([
            "deepseek-flash".to_owned(),
            "deepseek-v4-pro".to_owned()
        ])
    );
    for (stop, task) in servers {
        stop.send(()).unwrap();
        task.await.unwrap();
    }
}
