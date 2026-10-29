//! Engine component tests use a gated tool endpoint to isolate scheduler and
//! final-result and compaction behavior. Hosted lifetime coverage uses production assembly.

use super::embedded_service::{attach_actor, drive_conversation_with_transport};
use super::test_campaign::TestCampaign;
use async_trait::async_trait;
use exomonad_actor::{ResidentToolDispatchFuture, ResidentToolEndpoint, ResidentToolError};
use exomonad_tool::{
    HostedTool, TextToolDeclaration, ToolArguments, ToolDeclaration, ToolInvocation, ToolKind,
};
use harness::{
    engine::ResponsesTransport,
    model::{AgentPath, CallId, Effort},
    store::ClaimState,
    transport::{Auth, ResponsesRequest, ResponsesTurn, TransportError},
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

struct Offline;

impl Auth for Offline {
    fn admission(
        &self,
    ) -> Result<harness::transport::NativeTransportAdmission, harness::transport::TransportError>
    {
        Err(harness::transport::TransportError::InvalidAdmission)
    }

    fn access(&self) -> Result<String, TransportError> {
        panic!("the scripted transport must not request credentials")
    }
}

#[derive(Clone)]
struct InterruptibleRoundTransport {
    requests: Arc<AtomicU64>,
    first_started: Arc<tokio::sync::Notify>,
    resumed: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ResponsesTransport for InterruptibleRoundTransport {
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
        _request: harness::transport::PreparedProviderRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        match self.requests.fetch_add(1, Ordering::SeqCst) + 1 {
            1 => {
                self.first_started.notify_one();
                std::future::pending::<Result<ResponsesTurn, TransportError>>().await
            }
            2 => {
                self.resumed.notify_one();
                Ok(ResponsesTurn {
                    response_id: "after-browser-interrupt".into(),
                    items: vec![harness::item::Item(json!({
                        "type":"message",
                        "role":"assistant",
                        "phase":"final_answer",
                        "content":[{"type":"output_text","text":"continued after interrupt"}]
                    }))],
                    usage: Default::default(),
                })
            }
            other => panic!("unexpected Engine request after interrupt: {other}"),
        }
    }
}

struct GatedEndpoint {
    tools: Vec<HostedTool>,
    releases: Arc<Mutex<HashMap<String, oneshot::Receiver<()>>>>,
    started: mpsc::UnboundedSender<String>,
    settled: mpsc::UnboundedSender<String>,
}

impl ResidentToolEndpoint for GatedEndpoint {
    fn snapshot_for_request(&self) -> Result<Arc<dyn ResidentToolEndpoint>, ResidentToolError> {
        Ok(Arc::new(Self {
            tools: self.tools.clone(),
            releases: self.releases.clone(),
            started: self.started.clone(),
            settled: self.settled.clone(),
        }))
    }

    fn tools(&self) -> &[HostedTool] {
        &self.tools
    }

    fn instructions(&self) -> Option<&str> {
        None
    }

    fn dispatch_boxed(&self, invocation: ToolInvocation) -> ResidentToolDispatchFuture {
        let Some(context) = invocation.context else {
            return Box::pin(async {
                Err(ResidentToolError::Unavailable(
                    "test invocation has no exact call context".into(),
                ))
            });
        };
        let call_id = context.call_id;
        let release = self.releases.lock().unwrap().remove(&call_id);
        let Some(release) = release else {
            return Box::pin(async move {
                Err(ResidentToolError::Unavailable(format!(
                    "no held call registered for {call_id}"
                )))
            });
        };
        let started = self.started.clone();
        let settled = self.settled.clone();
        Box::pin(async move {
            started
                .send(call_id.clone())
                .map_err(|_| ResidentToolError::Unavailable("test observer closed".into()))?;
            release.await.map_err(|_| {
                ResidentToolError::Unavailable("test call release was dropped".into())
            })?;
            let result = match invocation.arguments {
                ToolArguments::Raw(_) => json!("raw final output"),
                ToolArguments::Structured(_) => json!({"result":"typed final output"}),
                ToolArguments::InvalidFunction(_) => panic!("malformed input reached handler"),
            };
            settled
                .send(call_id)
                .map_err(|_| ResidentToolError::Unavailable("test observer closed".into()))?;
            Ok(exomonad_actor::ResidentToolResponse::Value(result))
        })
    }
}

#[derive(Clone)]
struct CompactionTransport {
    model_requests: Arc<Mutex<Vec<ResponsesRequest>>>,
    successor_seen: mpsc::UnboundedSender<()>,
    final_outputs_seen: mpsc::UnboundedSender<()>,
    compactions: Arc<AtomicU64>,
}

#[async_trait]
impl ResponsesTransport for CompactionTransport {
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
        if request.tools_allowed.as_ref().is_some_and(Vec::is_empty) {
            assert!(request.tools.is_empty());
            self.compactions.fetch_add(1, Ordering::Relaxed);
            return Ok(message_turn(
                "plain-text-compaction",
                "Both the raw and typed operations completed successfully.",
            ));
        }

        let round = {
            let mut requests = self.model_requests.lock().unwrap();
            requests.push(request.clone());
            requests.len()
        };
        match round {
            1 => Ok(ResponsesTurn {
                response_id: "held-calls".into(),
                items: vec![
                    harness::item::Item(json!({
                        "type":"function_call", "call_id":"raw-held-call",
                        "name":"raw_hold", "arguments":{"text":"opaque raw input"}
                    })),
                    harness::item::Item(json!({
                        "type":"function_call", "call_id":"typed-held-call",
                        "name":"typed_hold", "arguments":{"value":7}
                    })),
                ],
                usage: Default::default(),
            }),
            2 => {
                for (call_id, expected) in [
                    ("raw-held-call", "raw final output"),
                    ("typed-held-call", "typed final output"),
                ] {
                    let outputs = request
                        .input
                        .iter()
                        .filter(|item| {
                            item.0["type"] == "function_call_output" && item.0["call_id"] == call_id
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(outputs.len(), 1, "one final result for {call_id}");
                    assert!(
                        outputs[0].0.to_string().contains(expected),
                        "final output for {call_id}: {:?}",
                        outputs[0]
                    );
                }
                let _ = self.final_outputs_seen.send(());
                let mut turn = message_turn("compact-final-results", &"x".repeat(8192));
                turn.items[0].0["phase"] = json!("commentary");
                turn.usage.input_tokens = Some(100_001);
                Ok(turn)
            }
            3 => {
                let _ = self.successor_seen.send(());
                Ok(message_turn(
                    "finished",
                    "Both final results were retained.",
                ))
            }
            4 => Ok(ResponsesTurn {
                response_id: "held-before-cancel".into(),
                items: vec![harness::item::Item(json!({
                    "type":"function_call", "call_id":"cancel-held-call",
                    "name":"raw_hold", "arguments":{"text":"hold until Engine cancellation"}
                }))],
                usage: Default::default(),
            }),
            other => panic!("unexpected model request {other}"),
        }
    }
}

fn message_turn(response_id: &str, text: &str) -> ResponsesTurn {
    ResponsesTurn {
        response_id: response_id.into(),
        items: vec![harness::item::Item(json!({
            "type":"message",
            "role":"assistant",
            "phase":"final_answer",
            "content":[{"type":"output_text","text":text}]
        }))],
        usage: Default::default(),
    }
}

#[tokio::test]
async fn engine_component_waits_for_raw_and_typed_final_results_before_compaction() {
    let campaign = TestCampaign::start().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let (started_tx, mut started_rx) = mpsc::unbounded_channel();
                let (settled_tx, mut settled_rx) = mpsc::unbounded_channel();
                let (raw_release_tx, raw_release_rx) = oneshot::channel();
                let (typed_release_tx, typed_release_rx) = oneshot::channel();
                let (cancel_release_tx, cancel_release_rx) = oneshot::channel();
                let endpoint = GatedEndpoint {
                    tools: vec![
                        HostedTool::Text(TextToolDeclaration {
                            input_field: "text".into(),
                            name: "raw_hold".into(),
                            description: "Hold a raw call until the test releases it.".into(),
                            schedule: exomonad_tool::ToolScheduling::Concurrent,
                            implementation: exomonad_tool::ToolImplementation::default(),
                            effect_keys: Vec::new(),
                        }),
                        HostedTool::Function(ToolDeclaration {
                            name: "typed_hold".into(),
                            description: "Hold a typed call until the test releases it.".into(),
                            input_schema: json!({
                                "type":"object",
                                "properties":{"value":{"type":"integer"}},
                                "required":["value"],
                                "additionalProperties":false
                            }),
                            output_schema: None,
                            kind: ToolKind::Call,
                            schedule: exomonad_tool::ToolScheduling::Concurrent,
                            implementation: exomonad_tool::ToolImplementation::default(),
                            effect_keys: Vec::new(),
                        }),
                    ],
                    releases: Arc::new(Mutex::new(HashMap::from([
                        ("raw-held-call".into(), raw_release_rx),
                        ("typed-held-call".into(), typed_release_rx),
                        ("cancel-held-call".into(), cancel_release_rx),
                    ]))),
                    started: started_tx,
                    settled: settled_tx,
                };
                let actor = campaign.actor.identity();
                let mut installation = campaign.root_installation.clone();
                installation.policy = Arc::new(endpoint);

                let files = tempfile::tempdir().unwrap();
                let assets = super::test_campaign::hosted_browser_assets();
                let session_secret_file = files.path().join("session-secret");
                std::fs::write(
                    &session_secret_file,
                    "embedded-compaction-secret-is-long-enough",
                )
                .unwrap();
                let credential_file = files.path().join("chatgpt-auth.json");
                std::fs::write(&credential_file, "{}").unwrap();
                let settings = crate::exomonad::EmbeddedLaunchConfig {
                    listen: "127.0.0.1:0".parse().unwrap(),
                    public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
                    public_origin: None,
                    asset_root: assets,
                    browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
                    session_secret_file: Some(session_secret_file),
                    provider: exomonad_actor::Backend::OpenAIPlan,
                    inference_limits: Default::default(),
                    credential_file,
                    compaction_input_tokens: 100_000,
                    concurrent_jobs: 2,
                };
                let mut service = campaign
                    .prepare_engine_component_service(&settings)
                    .await
                    .unwrap();
                let embedded = attach_actor(
                    &service,
                    super::provider_attachment::ProviderAttachment::admit(
                        campaign.forest.clone(),
                        actor,
                    )
                    .await
                    .unwrap(),
                    campaign.session_root.path(),
                    AgentPath("/root".into()),
                    None,
                    installation,
                    Some("exercise final-result compaction".into()),
                )
                .await
                .unwrap();
                let (lifecycle, _lifecycle_rx) =
                    watch::channel((Some(actor), harness::server::HostActorLifecycle::Waiting));
                let (successor_tx, mut successor_rx) = mpsc::unbounded_channel();
                let (final_outputs_tx, mut final_outputs_rx) = mpsc::unbounded_channel();
                let transport = CompactionTransport {
                    model_requests: Arc::new(Mutex::new(Vec::new())),
                    successor_seen: successor_tx,
                    final_outputs_seen: final_outputs_tx,
                    compactions: Arc::new(AtomicU64::new(0)),
                };
                let settings_for_engine = settings.clone();
                let runtime = Arc::clone(&service.runtime);
                let engine_transport = transport.clone();
                let conversation = Arc::clone(&embedded.conversation);
                let stop_driver = embedded.cancellation.clone();
                let mut running = tokio::spawn(async move {
                    drive_conversation_with_transport::<Offline, _>(
                        embedded.driver,
                        runtime,
                        &settings_for_engine,
                        "offline-compaction".into(),
                        Effort::Medium,
                        "production final-result test".into(),
                        embedded.cancellation_rx,
                        lifecycle,
                        actor,
                        engine_transport,
                    )
                    .await
                });

                let first = tokio::time::timeout(Duration::from_secs(10), started_rx.recv())
                    .await
                    .expect("raw call did not start")
                    .unwrap();
                let second = tokio::time::timeout(Duration::from_secs(10), started_rx.recv())
                    .await
                    .expect("typed call did not start")
                    .unwrap();
                assert_eq!(
                    [first.as_str(), second.as_str()]
                        .into_iter()
                        .collect::<std::collections::HashSet<_>>(),
                    ["raw-held-call", "typed-held-call"].into_iter().collect()
                );
                assert_eq!(transport.model_requests.lock().unwrap().len(), 1);
                assert_eq!(transport.compactions.load(Ordering::Relaxed), 0);
                raw_release_tx.send(()).unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), settled_rx.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                    "raw-held-call"
                );
                assert!(
                    tokio::time::timeout(Duration::from_millis(100), final_outputs_rx.recv())
                        .await
                        .is_err(),
                    "one final result cannot bypass the other held handler"
                );
                assert_eq!(transport.model_requests.lock().unwrap().len(), 1);
                assert_eq!(transport.compactions.load(Ordering::Relaxed), 0);
                typed_release_tx.send(()).unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), settled_rx.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                    "typed-held-call"
                );
                tokio::time::timeout(Duration::from_secs(10), final_outputs_rx.recv())
                    .await
                    .expect("Engine did not deliver both final outputs")
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(10), successor_rx.recv())
                    .await
                    .expect("Engine did not continue after compaction")
                    .unwrap();
                for call in ["raw-held-call", "typed-held-call"] {
                    let claims = service
                        .runtime
                        .store()
                        .claims(&CallId(call.into()))
                        .unwrap();
                    assert!(!claims.is_empty());
                    let original = claims[0].operation.clone();
                    assert_eq!(original.call.0, call);
                    assert!(claims.iter().any(|claim| claim.request == original.request));
                    assert!(claims.iter().all(|claim| {
                        claim.operation == original && claim.state == ClaimState::Settled
                    }));
                    assert!(
                        service
                            .runtime
                            .store()
                            .replay_output_operation(&original)
                            .unwrap()
                            .is_some(),
                        "compaction must retain the original final output for {call}"
                    );
                }
                conversation
                    .input(
                        "begin-pending-cancel",
                        "operator",
                        "Start a held invocation so the Engine can cancel it.",
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(10), started_rx.recv())
                        .await
                        .expect("cancellable operation did not start")
                        .expect("test endpoint dropped start observer"),
                    "cancel-held-call"
                );
                stop_driver.send_replace(true);
                tokio::time::timeout(Duration::from_secs(10), &mut running)
                    .await
                    .expect("pending Engine cancellation did not finish")
                    .unwrap()
                    .expect("cancelling a pending Engine must confirm cleanup");
                cancel_release_tx.send(()).unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), settled_rx.recv())
                        .await
                        .expect("cancelled test future did not exit after release")
                        .expect("test endpoint dropped settlement observer"),
                    "cancel-held-call"
                );
                let requests = transport.model_requests.lock().unwrap();
                assert_eq!(requests.len(), 4);
                for (call_id, output) in [
                    ("raw-held-call", "raw final output"),
                    ("typed-held-call", "typed final output"),
                ] {
                    assert!(requests[1].input.iter().any(|item| {
                        item.0["call_id"] == call_id && item.0.to_string().contains(output)
                    }));
                }
                drop(requests);
                assert_eq!(transport.compactions.load(Ordering::Relaxed), 1);
                let cancellation_claim = service
                    .runtime
                    .store()
                    .claims(&CallId("cancel-held-call".into()))
                    .unwrap();
                assert_eq!(cancellation_claim.len(), 1);
                assert_eq!(cancellation_claim[0].state, ClaimState::Settled);
                service.shutdown().await.unwrap();
            })
        })
        .await;
}

#[derive(Clone)]
struct FailedCompactionTransport {
    normal_requests: Arc<AtomicU64>,
    compaction_seen: mpsc::UnboundedSender<()>,
    resumed_after_failure: mpsc::UnboundedSender<()>,
}

#[async_trait]
impl ResponsesTransport for FailedCompactionTransport {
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
        if request.tools_allowed.as_ref().is_some_and(Vec::is_empty) {
            assert!(request.tools.is_empty());
            let _ = self.compaction_seen.send(());
            return Ok(message_turn("empty-summary", "   "));
        }

        let round = self.normal_requests.fetch_add(1, Ordering::Relaxed);
        match round {
            0 => Ok(ResponsesTurn {
                response_id: "held-before-failed-compaction".into(),
                items: vec![harness::item::Item(json!({
                    "type":"function_call", "call_id":"final-before-failed-compaction",
                    "name":"raw_hold", "arguments":{"text":"hold before final result"}
                }))],
                usage: Default::default(),
            }),
            1 => {
                let outputs = request
                    .input
                    .iter()
                    .filter(|item| {
                        item.0["type"] == "function_call_output"
                            && item.0["call_id"] == "final-before-failed-compaction"
                    })
                    .collect::<Vec<_>>();
                assert_eq!(outputs.len(), 1);
                assert!(outputs[0].0.to_string().contains("raw final output"));
                let mut turn = message_turn("trigger-failed-compaction", &"x".repeat(8192));
                turn.items[0].0["phase"] = json!("commentary");
                turn.usage.input_tokens = Some(100_001);
                Ok(turn)
            }
            2 => {
                let outputs = request
                    .input
                    .iter()
                    .filter(|item| {
                        item.0["type"] == "function_call_output"
                            && item.0["call_id"] == "final-before-failed-compaction"
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    outputs.len(),
                    1,
                    "failed compaction must keep the original history"
                );
                assert!(outputs[0].0.to_string().contains("raw final output"));
                let _ = self.resumed_after_failure.send(());
                Ok(ResponsesTurn {
                    response_id: "held-after-failed-compaction".into(),
                    items: vec![harness::item::Item(json!({
                        "type":"function_call", "call_id":"cleanup-after-failed-compaction",
                        "name":"raw_hold", "arguments":{"text":"hold until Engine cancellation"}
                    }))],
                    usage: Default::default(),
                })
            }
            other => panic!("unexpected unbounded normal request {other}"),
        }
    }
}

#[tokio::test]
async fn engine_component_failed_compaction_preserves_final_result_and_cleans_next_invocation() {
    let campaign = TestCampaign::start().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let (started_tx, mut started_rx) = mpsc::unbounded_channel();
                let (settled_tx, mut settled_rx) = mpsc::unbounded_channel();
                let (release_tx, release_rx) = oneshot::channel();
                let (initial_release_tx, initial_release_rx) = oneshot::channel();
                let endpoint = GatedEndpoint {
                    tools: vec![HostedTool::Text(TextToolDeclaration {
                        input_field: "text".into(),
                        name: "raw_hold".into(),
                        description: "Hold a raw call until the test releases it.".into(),
                        schedule: exomonad_tool::ToolScheduling::Concurrent,
                        implementation: exomonad_tool::ToolImplementation::default(),
                        effect_keys: Vec::new(),
                    })],
                    releases: Arc::new(Mutex::new(HashMap::from([
                        ("final-before-failed-compaction".into(), initial_release_rx),
                        ("cleanup-after-failed-compaction".into(), release_rx),
                    ]))),
                    started: started_tx,
                    settled: settled_tx,
                };
                let actor = campaign.actor.identity();
                let mut installation = campaign.root_installation.clone();
                installation.policy = Arc::new(endpoint);

                let files = tempfile::tempdir().unwrap();
                let assets = super::test_campaign::hosted_browser_assets();
                let session_secret_file = files.path().join("session-secret");
                std::fs::write(
                    &session_secret_file,
                    "embedded-compaction-secret-is-long-enough",
                )
                .unwrap();
                let credential_file = files.path().join("chatgpt-auth.json");
                std::fs::write(&credential_file, "{}").unwrap();
                let settings = crate::exomonad::EmbeddedLaunchConfig {
                    listen: "127.0.0.1:0".parse().unwrap(),
                    public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
                    public_origin: None,
                    asset_root: assets,
                    browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
                    session_secret_file: Some(session_secret_file),
                    provider: exomonad_actor::Backend::OpenAIPlan,
                    inference_limits: Default::default(),
                    credential_file,
                    compaction_input_tokens: 100_000,
                    concurrent_jobs: 2,
                };
                let mut service = campaign
                    .prepare_engine_component_service(&settings)
                    .await
                    .unwrap();
                let embedded = attach_actor(
                    &service,
                    super::provider_attachment::ProviderAttachment::admit(
                        campaign.forest.clone(),
                        actor,
                    )
                    .await
                    .unwrap(),
                    campaign.session_root.path(),
                    AgentPath("/root".into()),
                    None,
                    installation,
                    Some("exercise failed compaction cleanup".into()),
                )
                .await
                .unwrap();
                let (lifecycle, _lifecycle_rx) =
                    watch::channel((Some(actor), harness::server::HostActorLifecycle::Waiting));
                let (compaction_tx, mut compaction_rx) = mpsc::unbounded_channel();
                let (resumed_tx, mut resumed_rx) = mpsc::unbounded_channel();
                let transport = FailedCompactionTransport {
                    normal_requests: Arc::new(AtomicU64::new(0)),
                    compaction_seen: compaction_tx,
                    resumed_after_failure: resumed_tx,
                };
                let runtime = Arc::clone(&service.runtime);
                let engine_transport = transport.clone();
                let stop_driver = embedded.cancellation.clone();
                let mut running = tokio::spawn(async move {
                    drive_conversation_with_transport::<Offline, _>(
                        embedded.driver,
                        runtime,
                        &settings,
                        "offline-compaction-failure".into(),
                        Effort::Medium,
                        "production compaction failure test".into(),
                        embedded.cancellation_rx,
                        lifecycle,
                        actor,
                        engine_transport,
                    )
                    .await
                });

                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(10), started_rx.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                    "final-before-failed-compaction"
                );
                assert!(
                    tokio::time::timeout(Duration::from_millis(100), compaction_rx.recv())
                        .await
                        .is_err(),
                    "compaction cannot bypass the held final result"
                );
                assert_eq!(transport.normal_requests.load(Ordering::Relaxed), 1);
                initial_release_tx.send(()).unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), settled_rx.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                    "final-before-failed-compaction"
                );
                tokio::time::timeout(Duration::from_secs(10), compaction_rx.recv())
                    .await
                    .expect("failed compaction was not attempted")
                    .expect("transport dropped compaction signal");
                tokio::time::timeout(Duration::from_secs(10), resumed_rx.recv())
                    .await
                    .expect("Engine did not continue on the original history")
                    .expect("transport dropped post-failure signal");
                assert_eq!(transport.normal_requests.load(Ordering::Relaxed), 3);
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(10), started_rx.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                    "cleanup-after-failed-compaction"
                );
                stop_driver.send_replace(true);
                tokio::time::timeout(Duration::from_secs(10), &mut running)
                    .await
                    .expect("Engine cancellation did not clean the pending call")
                    .unwrap()
                    .expect("cancelling the pending Engine must confirm cleanup");
                release_tx.send(()).unwrap();
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), settled_rx.recv())
                        .await
                        .expect("cancelled test future did not exit after release")
                        .expect("test endpoint dropped settlement observer"),
                    "cleanup-after-failed-compaction"
                );
                let attempts = service
                    .runtime
                    .store()
                    .events(None)
                    .unwrap()
                    .into_iter()
                    .filter(|event| event.kind == "compaction_attempt")
                    .collect::<Vec<_>>();
                assert_eq!(attempts.len(), 1);
                let attempt: serde_json::Value =
                    serde_json::from_str(&attempts[0].payload).unwrap();
                assert_eq!(attempt["outcome"], "failed");
                let original_claims = service
                    .runtime
                    .store()
                    .claims(&CallId("final-before-failed-compaction".into()))
                    .unwrap();
                assert_eq!(
                    original_claims.len(),
                    1,
                    "failed compaction creates no inherited claimant"
                );
                let original = &original_claims[0];
                assert_eq!(original.request, original.operation.request);
                assert_eq!(original.state, ClaimState::Settled);
                let retained = service
                    .runtime
                    .store()
                    .replay_output_operation(&original.operation)
                    .unwrap()
                    .expect("failed compaction retains the original final result");
                assert!(retained.0.to_string().contains("raw final output"));
                let claim = service
                    .runtime
                    .store()
                    .claims(&CallId("cleanup-after-failed-compaction".into()))
                    .unwrap();
                assert_eq!(claim.len(), 1);
                assert_eq!(claim[0].state, ClaimState::Settled);
                service.shutdown().await.unwrap();
            })
        })
        .await;
}

#[tokio::test]
async fn attached_round_interrupt_preserves_host_and_accepts_later_input() {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let secret = files.path().join("session-secret");
    std::fs::write(&secret, "interrupt-test-secret-is-long-enough").unwrap();
    let auth = files.path().join("chatgpt-auth.json");
    std::fs::write(&auth, "{}").unwrap();
    let settings = crate::exomonad::EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth,
        compaction_input_tokens: 100_000,
        concurrent_jobs: 1,
    };
    let transport = InterruptibleRoundTransport {
        requests: Arc::new(AtomicU64::new(0)),
        first_started: Arc::new(tokio::sync::Notify::new()),
        resumed: Arc::new(tokio::sync::Notify::new()),
    };
    let provider: Arc<dyn ResponsesTransport> = Arc::new(transport.clone());
    let host = super::hosted_test_context::HostedTestRuntime::start(&settings, &provider)
        .await
        .expect("production interrupt host starts");
    host.input("Begin the provider round to interrupt.")
        .await
        .unwrap();
    let actor = host.context.actor.identity();
    let binding = host
        .context
        .binding(actor)
        .expect("actual root binding attached");
    let conversation = binding.conversation().unwrap();
    tokio::time::timeout(Duration::from_secs(30), transport.first_started.notified())
        .await
        .expect("Engine enters the first actual provider round");
    let inactive_round = harness::embedding::EmbeddedRoundId(uuid::Uuid::new_v4());
    assert!(conversation
        .control(harness::embedding::HostControl::Interrupt {
            expected_round: inactive_round,
        })
        .await
        .is_err());
    let first_round = conversation
        .active_round()
        .expect("running provider round identity");
    assert_eq!(
        conversation
            .control(harness::embedding::HostControl::Interrupt {
                expected_round: first_round,
            })
            .await
            .unwrap()["requested"],
        true
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        while conversation.active_round().is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("interrupted Engine returns its real attachment to idle");
    assert!(
        host.context.actor.terminal().get().is_none(),
        "round interruption preserves the actor"
    );
    let interrupted_head = host
        .runtime
        .store()
        .agent(&AgentPath("/root".into()))
        .unwrap()
        .unwrap()
        .head_request;
    assert!(
        interrupted_head.is_some(),
        "interrupted durable head was not retained"
    );
    assert!(conversation
        .control(harness::embedding::HostControl::Interrupt {
            expected_round: first_round,
        })
        .await
        .is_err());

    conversation
        .input("after-interrupt", "browser", "continue after the interrupt")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), transport.resumed.notified())
        .await
        .expect("later input did not start a fresh Engine round");
    tokio::time::timeout(Duration::from_secs(30), async {
        while conversation.active_round().is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("resumed actual provider round completes");
    let resumed_head = host
        .runtime
        .store()
        .agent(&AgentPath("/root".into()))
        .unwrap()
        .unwrap()
        .head_request;
    assert_ne!(resumed_head, interrupted_head);

    assert_eq!(transport.requests.load(Ordering::SeqCst), 2);
    host.stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .expect("production interrupt host acknowledges cleanup");
}
