use super::*;
use crate::exomonad::EmbeddedLaunchConfig;
use async_trait::async_trait;
use futures_util::StreamExt;
use harness::{
    engine::ResponsesTransport,
    model::AgentPath,
    transport::{ResponsesRequest, ResponsesTurn, TransportError, Usage},
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::hosted_test_context::{explicit_cell_display_response, HostedTestRuntime};
use super::test_campaign::{actor_output_origin, haskell_call, retained_committed_display_text};

#[path = "m1_browser_process.rs"]
mod browser_process;

#[path = "m1_browser_runner.rs"]
mod browser_runner;

#[path = "m1_warm_cell_performance.rs"]
mod warm_cell_performance;

#[path = "m1_cancel_performance.rs"]
mod cancel_performance;
#[path = "m1_eight_actor_performance.rs"]
mod eight_actor_performance;

#[path = "m1_real_host_late_output_tests.rs"]
mod real_host_late_output_tests;

#[path = "m1_request_reload_tests.rs"]
mod request_reload_tests;

#[path = "m1_chat_projection_tests.rs"]
mod chat_projection_tests;

mod browser_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires declared matched web, Node, Playwright and resident compiler inputs"]
    async fn production_browser_executes_resident_haskell_retries_and_controls_root() {
        browser_runner::production_browser_journey().await;
    }
}

fn browser_target(
    campaign: &super::hosted_test_context::HostedActorContext,
) -> harness::embedding::HostIdentity {
    harness::embedding::HostIdentity {
        run: runtime_namespace(&campaign.config.run_directory.path()),
        actor: AgentPath("/root".into()),
        incarnation: campaign.actor.identity().incarnation.0.to_string(),
    }
}

fn browser_input(
    target: &harness::embedding::HostIdentity,
    text: &str,
) -> harness::server::ClientCommand {
    harness::server::ClientCommand::Host {
        operation_id: harness::embedding::ClientOperationId(uuid::Uuid::new_v4()),
        command: harness::server::HostCommand::Input {
            target: target.clone(),
            text: text.to_owned(),
        },
    }
}

#[derive(Clone)]
struct HostCellTransport {
    requests: Arc<Mutex<Vec<ResponsesRequest>>>,
    second_request: mpsc::UnboundedSender<ResponsesRequest>,
    calls: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct CancelRunningCellTransport {
    requests: Arc<AtomicUsize>,
}

#[async_trait]
impl ResponsesTransport for CancelRunningCellTransport {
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
        let round = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let items = match round {
            1 => vec![haskell_call(
                "host-cancel-cell",
                "do { sleep (seconds 30); pure (99 :: Int) }",
            )],
            other => panic!("unexpected model request after cancellation scenario: {other}"),
        };
        Ok(ResponsesTurn {
            response_id: format!("cancel-host-{round}"),
            items,
            usage: Usage::default(),
        })
    }
}

#[async_trait]
impl ResponsesTransport for HostCellTransport {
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
        let round = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.requests.lock().push(request.clone());
        match round {
            1 => Ok(ResponsesTurn {
                response_id: "host-cell".into(),
                items: vec![haskell_call(
                    "host-real-cell",
                    "_ <- display (40 + 2 :: Int)",
                )],
                usage: Usage::default(),
            }),
            2 => {
                assert!(
                    request.input.iter().any(|item| {
                        item.0["type"] == "function_call_output"
                            && item.0["call_id"] == "host-real-cell"
                    }),
                    "the first successor must contain the actual final result"
                );
                self.second_request.send(request).unwrap();
                Ok(ResponsesTurn {
                    response_id: format!("host-cell-observation-{round}"),
                    items: vec![harness::item::Item(json!({
                        "type":"message",
                        "role":"assistant",
                        "phase":"final_answer",
                        "content":[{"type":"output_text","text":"The resident cell settled."}]
                    }))],
                    usage: Usage::default(),
                })
            }
            other => panic!("unexpected post-completion model request {other}"),
        }
    }
}

async fn browser_socket(
    address: std::net::SocketAddr,
    cookie: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let origin = format!("https://{address}");
    let mut request = format!("ws://{address}/api/ws")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", origin.parse().unwrap());
    request
        .headers_mut()
        .insert("Cookie", cookie.parse().unwrap());
    tokio_tungstenite::connect_async(request).await.unwrap().0
}

pub(super) async fn next_browser_event(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    kind: &str,
) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let event: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if event["type"] == "event" && event["event"]["event"]["kind"] == kind {
                return event;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for browser event {kind}"))
}

pub(super) async fn browser_snapshot(
    address: std::net::SocketAddr,
    cookie: &str,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Value,
) {
    let mut socket = browser_socket(address, cookie).await;
    let frame = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .expect("browser did not receive its initial snapshot")
        .unwrap()
        .unwrap();
    let snapshot: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    (socket, snapshot)
}

async fn browser_snapshot_until(
    address: std::net::SocketAddr,
    cookie: &str,
    lifecycle: &str,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Value,
) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (mut socket, snapshot) = browser_snapshot(address, cookie).await;
            if snapshot["snapshot"]["actors"][0]["lifecycle"] == lifecycle {
                return (socket, snapshot);
            }
            socket.close(None).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("host did not publish {lifecycle} snapshot"))
}

#[tokio::test]
async fn production_host_retains_http_haskell_commands_and_reconnects_without_replay() {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let secret_file = files.path().join("browser-secret");
    let secret = "offline-host-cell-test-secret-is-long-enough";
    std::fs::write(&secret_file, secret).unwrap();
    let auth_file = files.path().join("chatgpt-auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 1_000_000,
        concurrent_jobs: 1,
    };
    let (second_tx, mut second_rx) = mpsc::unbounded_channel();
    let transport = Arc::new(HostCellTransport {
        requests: Arc::new(Mutex::new(Vec::new())),
        second_request: second_tx,
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let host_transport: Arc<dyn ResponsesTransport> = transport.clone();
    let fixture = HostedTestRuntime::start(&settings, &host_transport)
        .await
        .unwrap();
    let campaign = &fixture.context;
    let target = browser_target(campaign);
    let embedded_runtime = Arc::clone(&fixture.runtime);
    let address = fixture.address;
    let origin = format!("https://{address}");
    let api = format!("http://{address}/api");
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{api}/session"))
        .header("Origin", &origin)
        .json(&json!({"secret": secret}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), reqwest::StatusCode::OK);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (mut socket, ready_snapshot) = browser_snapshot(address, &cookie).await;
    assert_eq!(
        ready_snapshot["snapshot"]["actors"][0]["lifecycle"],
        "waiting"
    );

    let command = "run one Haskell cell and retain its result";
    let submission = browser_input(&target, command);
    let accepted = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&submission)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);
    let accepted: Value = accepted.json().await.unwrap();
    let command_id = accepted["command_id"].as_str().unwrap().to_owned();
    let admitted = next_browser_event(&mut socket, "command.receipt").await;
    assert_eq!(admitted["event"]["event"]["value"]["commandId"], command_id);
    assert_eq!(admitted["event"]["event"]["value"]["outcome"], "admitted");
    let envelope_id: harness::server::WireI64 =
        serde_json::from_value(admitted["event"]["event"]["value"]["envelopeId"].clone()).unwrap();

    let request_after_cell = tokio::time::timeout(Duration::from_secs(300), second_rx.recv()).await;
    let diagnostic = if request_after_cell.is_err() {
        fixture.cell_settlement_diagnostic("host-real-cell").await
    } else {
        String::new()
    };
    let request_after_cell = request_after_cell
        .unwrap_or_else(|_| {
            panic!(
                "host Engine did not request a successor turn after the Haskell cell; transport requests={}, {diagnostic}",
                transport.calls.load(Ordering::SeqCst),
            )
        })
        .expect("scripted transport dropped its successor request");
    let completed_provider_turns = transport.calls.load(Ordering::SeqCst);
    assert_eq!(completed_provider_turns, 2);
    assert_eq!(
        request_after_cell
            .input
            .iter()
            .filter(|item| item.0["content"] == command)
            .count(),
        1,
        "browser command must be included exactly once"
    );
    let provider_display = request_after_cell
        .input
        .iter()
        .find_map(|item| explicit_cell_display_response(item, "host-real-cell"))
        .expect("the successor must present the actual resident output");
    let store = embedded_runtime.store();
    let root_origin =
        actor_output_origin(embedded_runtime.run_identity(), campaign.actor.identity());
    assert_eq!(
        retained_committed_display_text(&store, &root_origin, &provider_display),
        "42"
    );

    // Even when feedback names a different value, the published reference
    // still selects the original actor's page.
    let mut misleading = provider_display.clone();
    let [item] = misleading["items"].as_array_mut().unwrap().as_mut_slice() else {
        panic!("one submitted display cell");
    };
    let operation = item["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|operation| operation.get("display").is_some())
        .unwrap();
    let display = operation["display"].as_object_mut().unwrap();
    display.remove("text");
    display.insert("textSource".into(), json!("/items/0/output"));
    item["output"] = json!("41");
    super::hosted_test_context::committed_explicit_display_reference(&misleading).unwrap();
    let published = retained_committed_display_text(&store, &root_origin, &misleading);
    assert_ne!(
        published, "41",
        "matching a committed presentation does not certify its claimed value"
    );
    assert_eq!(published, "42");

    let duplicate = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&submission)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), reqwest::StatusCode::ACCEPTED);
    let observation: harness::server::browser_contract::EmbeddedCommandRecord = client
        .get(format!("{api}/commands/{command_id}"))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(observation.operation_id.0.to_string(), command_id);
    assert_eq!(observation.envelope_id, Some(envelope_id));

    socket.close(None).await.unwrap();
    let (mut reconnected, idle_snapshot) =
        browser_snapshot_until(address, &cookie, "waiting").await;
    assert_eq!(
        idle_snapshot["snapshot"]["conversations"][0]["state"],
        "idle"
    );

    let mut request = store
        .agent(&target.actor)
        .unwrap()
        .unwrap()
        .head_request
        .unwrap();
    let mut retained_items = Vec::new();
    for _ in 0..64 {
        let history = client
            .get(format!("{api}/history/{}", request.0))
            .header(reqwest::header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(history.status(), reqwest::StatusCode::OK);
        let history: Value = history.json().await.unwrap();
        retained_items.extend(history["items"].as_array().unwrap().iter().cloned());
        let Some(parent) = history["parentId"].as_str() else {
            break;
        };
        request = harness::model::RequestId(parent.to_owned());
    }
    assert!(
        !retained_items.is_empty(),
        "retained request chain was empty"
    );
    assert_eq!(
        retained_items
            .iter()
            .filter(|row| row["item"]["content"] == command)
            .count(),
        1,
        "reconnected history must retain one copy of the browser command"
    );
    assert_eq!(
        retained_items
            .iter()
            .map(|row| harness::item::Item(row["item"].clone()))
            .filter_map(|item| item.tool_call().expect("valid retained call"))
            .filter(|call| call.call_id.0 == "host-real-cell"
                && call.name == "haskell"
                && call.input
                    == harness::item::ToolInput::Function(
                        json!({"source":"_ <- display (40 + 2 :: Int)"})
                    ))
            .count(),
        1,
        "reconnect/replay must not re-execute the Haskell call"
    );
    assert_eq!(
        transport.calls.load(Ordering::SeqCst),
        completed_provider_turns
    );
    let history_output = retained_items
        .iter()
        .find(|row| {
            row["item"]["type"] == "function_call_output"
                && row["item"]["call_id"] == "host-real-cell"
        })
        .expect("browser history retains the real cell result");
    let history_projection = explicit_cell_display_response(
        &harness::item::Item(history_output["modelItem"].clone()),
        "host-real-cell",
    )
    .expect("protected history carries the certified model item for the native result");
    assert_eq!(history_projection, provider_display);
    reconnected.close(None).await.unwrap();

    let retire_operation = harness::embedding::ClientOperationId(uuid::Uuid::new_v4());
    let retire = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&harness::server::ClientCommand::Host {
            operation_id: retire_operation,
            command: harness::server::HostCommand::Retire {
                target: target.clone(),
            },
        })
        .send()
        .await
        .unwrap();
    assert_eq!(retire.status(), reqwest::StatusCode::ACCEPTED);
    fixture
        .while_host_running(tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(receipt) = store
                    .embedded_command(&target.run, retire_operation)
                    .unwrap()
                    .and_then(|operation| operation.receipt)
                {
                    assert_eq!(
                        receipt.outcome,
                        harness::server::CommandReceiptOutcome::ControlRequested {
                            target: target.clone(),
                            control: harness::server::CommandControl::Retire,
                        },
                        "native retirement must acknowledge cleanup through the supervisor"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }))
        .await
        .expect("host exited before the retirement receipt")
        .expect("native retirement did not settle its exact command receipt");
    let (mut retired_socket, retired_snapshot) =
        browser_snapshot_until(address, &cookie, "retired").await;
    assert_eq!(
        retired_snapshot["snapshot"]["actors"][0]["lifecycle"],
        "retired"
    );
    assert_eq!(
        retired_snapshot["snapshot"]["conversations"][0]["state"],
        "cancelled"
    );
    let rejected = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&browser_input(&target, "must not reach a retired actor"))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), reqwest::StatusCode::ACCEPTED);
    let rejection = next_browser_event(&mut retired_socket, "command.receipt").await;
    assert_eq!(rejection["event"]["event"]["value"]["outcome"], "refused");
    retired_socket.close(None).await.unwrap();

    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .unwrap();
}

#[tokio::test]
async fn host_cancellation_stops_a_real_running_haskell_cell() {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let secret_file = files.path().join("browser-secret");
    std::fs::write(
        &secret_file,
        "offline-cancellation-test-secret-is-long-enough",
    )
    .unwrap();
    let auth_file = files.path().join("chatgpt-auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 1_000_000,
        concurrent_jobs: 1,
    };
    let transport = CancelRunningCellTransport {
        requests: Arc::new(AtomicUsize::new(0)),
    };
    let provider: Arc<dyn ResponsesTransport> = Arc::new(transport.clone());
    let host = HostedTestRuntime::start(&settings, &provider)
        .await
        .unwrap();
    host.input("Run the resident Sleep cell before cancellation.")
        .await
        .unwrap();
    let operation = host
        .while_host_running(tokio::time::timeout(Duration::from_secs(300), async {
            loop {
                let claims = host
                    .runtime
                    .store()
                    .claims(&harness::model::CallId("host-cancel-cell".into()))
                    .unwrap();
                if let [claim] = claims.as_slice() {
                    assert_eq!(claim.state, harness::store::ClaimState::Pending);
                    let context = exomonad_tool::ToolInvocationContext {
                        origin: exomonad_tool::ToolInvocationOrigin::Model(
                            embedded_harness::original_operation(
                                &browser_target(&host.context),
                                &claim.operation,
                            )
                            .unwrap(),
                        ),
                        call_id: claim.operation.call.0.clone(),
                        namespace: None,
                    };
                    if host
                        .context
                        .actor
                        .hosted_workbench_waiting(&context)
                        .is_some()
                    {
                        assert!(host
                            .runtime
                            .scheduler()
                            .output(&claim.operation)
                            .await
                            .unwrap()
                            .is_none());
                        break claim.operation.clone();
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }))
        .await
        .expect("host exited before native admission")
        .expect("the admitted resident Haskell cell must reach its actual Sleep suspension");
    assert_eq!(
        transport.requests.load(Ordering::SeqCst),
        1,
        "an unanswered cell cannot issue a successor inference"
    );
    let store = host.runtime.store();
    tokio::time::timeout(
        Duration::from_secs(8),
        host.stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed),
    )
    .await
    .expect("host cancellation failed to stop the 30-second resident Haskell cell")
    .unwrap();
    assert_eq!(transport.requests.load(Ordering::SeqCst), 1);
    let retained = store
        .replay_tool_output_operation(&operation)
        .unwrap()
        .expect("cancelling the admitted cell retains its exact terminal");
    assert!(
        matches!(
            retained.terminal,
            harness::store::TerminalOutcome::Cancelled
                | harness::store::TerminalOutcome::CancelledWithReceipt(_)
                | harness::store::TerminalOutcome::CancelledWithValueReceipt
        ),
        "host shutdown must cancel the original native operation: {retained:?}"
    );
}

struct RejectFirstRequest {
    authentication: bool,
    tool_before_rejection: bool,
    requests: Mutex<Vec<ResponsesRequest>>,
    successor_stalled: tokio::sync::Notify,
    reject_successor: tokio::sync::Notify,
}

#[async_trait]
impl ResponsesTransport for RejectFirstRequest {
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
        let round = {
            let mut requests = self.requests.lock();
            requests.push(request);
            requests.len()
        };
        if self.tool_before_rejection && round == 1 {
            return Ok(ResponsesTurn {
                response_id: "before-rejection-tool".into(),
                items: vec![haskell_call(
                    "before-rejection-cell",
                    include_str!("m1_rejected_ancestor_cell.hs"),
                )],
                usage: Usage::default(),
            });
        }
        if round == if self.tool_before_rejection { 2 } else { 1 } {
            if self.tool_before_rejection {
                self.successor_stalled.notify_one();
                self.reject_successor.notified().await;
            }
            return Err(if self.authentication {
                TransportError::Authentication
            } else {
                TransportError::Http {
                    status: 400,
                    diagnostic: Some(harness::transport::HttpDiagnostic {
                        code: Some("invalid_function_parameters".into()),
                        error_type: Some("invalid_request_error".into()),
                        param: Some("tools[0].parameters".into()),
                        message: Some("required must contain view".into()),
                    }),
                }
            });
        }
        if self.tool_before_rejection && round == 3 {
            return Ok(ResponsesTurn {
                response_id: "observe-recovered-job".into(),
                items: vec![haskell_call(
                    "recovered-command-observation",
                    include_str!("m1_recovered_ancestor_job.hs"),
                )],
                usage: Usage::default(),
            });
        }
        assert_eq!(
            round,
            if self.tool_before_rejection { 4 } else { 2 },
            "recovery must not create an unrequested extra model turn"
        );
        Ok(ResponsesTurn {
            response_id: "explicit-successor".into(),
            items: vec![harness::item::Item(json!({
                "type":"message", "role":"assistant", "phase":"final_answer",
                "content":[{"type":"output_text","text":"explicit recovery completed"}]
            }))],
            usage: Usage::default(),
        })
    }
}

#[tokio::test]
async fn production_host_preserves_rejected_request_until_explicit_recovery() {
    for authentication in [false, true] {
        rejected_request_host_case(authentication, false).await;
    }
}

#[tokio::test]
async fn production_host_recovers_ancestor_tool_output_after_request_rejection() {
    for authentication in [false, true] {
        rejected_request_host_case(authentication, true).await;
    }
}

async fn rejected_request_host_case(authentication: bool, tool_before_rejection: bool) {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let secret = "offline-host-rejection-secret-is-long-enough";
    let secret_file = files.path().join("browser-secret");
    std::fs::write(&secret_file, secret).unwrap();
    let auth_file = files.path().join("unused-auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 100_000,
        concurrent_jobs: 1,
    };
    let transport = Arc::new(RejectFirstRequest {
        authentication,
        tool_before_rejection,
        requests: Mutex::new(Vec::new()),
        successor_stalled: tokio::sync::Notify::new(),
        reject_successor: tokio::sync::Notify::new(),
    });
    let host_transport: Arc<dyn ResponsesTransport> = transport.clone();
    let fixture = if tool_before_rejection {
        HostedTestRuntime::start_configured_with_command_resources(
            &settings,
            &host_transport,
            exomonad_node::command_resources::CommandResourcePolicy {
                general_bytes: 2 * exomonad_node::command_resources::GIB,
                protected_bytes: 0,
                swap_max_bytes: 0,
                ..Default::default()
            },
            super::test_campaign::configure_command_path,
        )
        .await
        .unwrap()
    } else {
        HostedTestRuntime::start(&settings, &host_transport)
            .await
            .unwrap()
    };
    let release_path = fixture
        .context
        .config
        .workspace
        .join("ancestor-output-release");
    assert!(!release_path.exists());
    let target = browser_target(&fixture.context);
    let actor = fixture.context.actor.identity();
    let api = format!("http://{}/api", fixture.address);
    let origin = format!("https://{}", fixture.address);
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{api}/session"))
        .header("Origin", &origin)
        .json(&json!({"secret":secret}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), reqwest::StatusCode::OK);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let first = browser_input(&target, "retain rejected user input");
    let accepted = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&first)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);
    let store = fixture.runtime.store();
    let output_origin = test_campaign::actor_output_origin(fixture.runtime.run_identity(), actor);
    let retained_ancestor_matches = |item: &harness::item::Item| {
        if item.0["type"] != "function_call_output" || item.0["call_id"] != "before-rejection-cell"
        {
            return false;
        }
        let response: Value = serde_json::from_str(
            item.0["output"]
                .as_str()
                .expect("the retained ancestor output is a Workbench response"),
        )
        .unwrap();
        let response = response.pointer("/nativeResult/body").unwrap_or(&response);
        super::hosted_test_context::committed_explicit_display_reference(response)
            .expect("the ancestor display retains its issued publication reference");
        assert_eq!(
            test_campaign::retained_committed_display_text(&store, &output_origin, response).trim(),
            "42"
        );
        true
    };
    if tool_before_rejection {
        let operation = fixture
            .while_host_running(tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let claims = store
                        .claims(&harness::model::CallId("before-rejection-cell".into()))
                        .unwrap();
                    if let [claim] = claims.as_slice() {
                        return claim.operation.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }))
            .await
            .expect("host exited before admitting the original cell")
            .expect("the original cell was not admitted");
        fixture
            .while_operation_succeeds(
                &operation,
                tokio::time::timeout(
                    Duration::from_secs(30),
                    transport.successor_stalled.notified(),
                ),
            )
            .await
            .expect("the launch failed before successor preparation")
            .expect("the completed Job launch must admit a successor request");
        let requests = transport.requests.lock();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1]
                .input
                .iter()
                .filter(|item| retained_ancestor_matches(item))
                .count(),
            1,
            "the successor must contain the actual final launch result"
        );
        drop(requests);
        let retained = store.replay_output_operation(&operation).unwrap().unwrap();
        assert!(retained_ancestor_matches(&retained));
        let envelope: Value = serde_json::from_str(retained.0["output"].as_str().unwrap()).unwrap();
        let launch = envelope.pointer("/nativeResult/body").unwrap_or(&envelope);
        assert!(
            launch["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["installedBindings"]
                    .as_array()
                    .is_some_and(|names| names.contains(&json!("ancestorJob")))),
            "the completed invocation must publish its actual Job binding: {launch}"
        );
        let resources = fixture.context.config.command_resources.as_ref().unwrap();
        fixture
            .while_host_running(tokio::time::timeout(Duration::from_secs(30), async {
                while !fixture
                    .context
                    .config
                    .workspace
                    .join("ancestor-command-ready")
                    .exists()
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(resources.observation().await.unwrap().active, 1);
            }))
            .await
            .expect("host exited before command admission")
            .expect("the independent command never started");
        assert!(!fixture
            .context
            .config
            .workspace
            .join("ancestor-command-effects")
            .exists());
        std::fs::write(&release_path, "release").unwrap();
        fixture
            .while_host_running(tokio::time::timeout(Duration::from_secs(30), async {
                while resources.observation().await.unwrap().active != 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }))
            .await
            .expect("host exited before command settlement")
            .expect("the command did not settle before rejection");
        assert_eq!(resources.observation().await.unwrap().historical, 1);
        assert_eq!(
            std::fs::read_to_string(
                fixture
                    .context
                    .config
                    .workspace
                    .join("ancestor-command-effects")
            )
            .unwrap(),
            "once\n"
        );
        assert_eq!(
            store.replay_output_operation(&operation).unwrap().unwrap(),
            retained,
            "domain completion must not publish a second launch result"
        );
        let binding = fixture
            .context
            .binding(actor)
            .expect("the actual root retains its inbox");
        fixture.while_host_running(tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(envelope) = binding.inbox.front_pending().unwrap() {
                    let DurableActorEvent::Text(text) = envelope.payload;
                    assert!(text.contains("ancestor-command-complete"),
                        "the only late actor notification must be the original Job completion: {text}");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })).await.expect("host exited before completion notice admission")
            .expect("the original Job must retain its separate notice before rejection");
        transport.reject_successor.notify_one();
    }
    let failed_head = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let head = store.agent(&target.actor).unwrap().unwrap().head_request;
            if let Some(head) = head {
                if store
                    .events(Some(&head))
                    .unwrap()
                    .iter()
                    .any(|event| event.kind == "request_failed")
                {
                    break head;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("provider failure never advanced the exact durable head");
    assert_eq!(
        transport.requests.lock().len(),
        if tool_before_rejection { 2 } else { 1 },
        "provider rejection retried without explicit recovery"
    );
    assert!(fixture.context.actor.terminal().get().is_none());
    assert_eq!(fixture.context.actor.identity(), actor);
    let (mut socket, snapshot) = browser_snapshot_until(fixture.address, &cookie, "waiting").await;
    assert_eq!(snapshot["snapshot"]["conversations"][0]["state"], "idle");
    let failed = snapshot["snapshot"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|request| request["id"] == failed_head.0)
        .expect("failed request absent after reconnect");
    assert_eq!(failed["state"], "failed");
    assert_eq!(
        failed["failure"]["kind"],
        if authentication {
            "authentication"
        } else {
            "http"
        }
    );
    if !authentication {
        assert_eq!(
            failed["failure"]["diagnostic"]["code"],
            "invalid_function_parameters"
        );
        assert_eq!(
            failed["failure"]["diagnostic"]["message"],
            "required must contain view"
        );
    }
    // Replaying the same browser operation does not create another envelope or request.
    let duplicate = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&first)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), reqwest::StatusCode::ACCEPTED);
    let harness::embedding::HostInferenceState::Blocked { block } =
        store.embedded_inference_state(&target).unwrap()
    else {
        panic!("the rejected provider request must retain its exact block");
    };
    assert_eq!(block.request, failed_head);
    let followup_operation = harness::embedding::ClientOperationId(uuid::Uuid::new_v4());
    let followup = harness::server::ClientCommand::Host {
        operation_id: followup_operation,
        command: harness::server::HostCommand::Input {
            target: target.clone(),
            text: "explicit corrected followup".into(),
        },
    };
    let accepted = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&followup)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);
    let admission = fixture
        .command_receipt(&target.run, followup_operation)
        .await
        .unwrap();
    assert!(
        matches!(
            &admission,
            harness::server::CommandReceiptOutcome::Admitted {
                target: Some(admitted_target),
                continuation: Some(harness::embedding::InputContinuation::Granted { block: granted }),
                wake_error: None,
                ..
            } if admitted_target == &target && granted == &block
        ),
        "{admission:?}"
    );
    let successor = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let head = store.agent(&target.actor).unwrap().unwrap().head_request;
            if let Some(head) = head.filter(|head| head != &failed_head) {
                break head;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("authorized recovery did not complete");
    assert_eq!(
        store.request(&successor).unwrap().unwrap().parent,
        Some(failed_head)
    );
    let expected_requests = if tool_before_rejection { 4 } else { 2 };
    fixture
        .while_host_running(tokio::time::timeout(
            super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
            async {
                loop {
                    if transport.requests.lock().len() >= expected_requests {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
        ))
        .await
        .expect("host exited before the authorized final-result request")
        .expect("the recovered Job observation did not reach its final-result successor");
    let requests = transport.requests.lock();
    assert_eq!(requests.len(), expected_requests);
    let followup_request = &requests[expected_requests - 1];
    if tool_before_rejection {
        assert_eq!(
            followup_request
                .input
                .iter()
                .filter(|item| retained_ancestor_matches(item))
                .count(),
            1,
            "settled ancestor output was not recovered exactly once"
        );
        assert_eq!(
            followup_request
                .input
                .iter()
                .filter(|item| {
                    item.0["type"] == "function_call"
                        && item.0["call_id"] == "before-rejection-cell"
                })
                .count(),
            1
        );
        assert!(
            followup_request.input.iter().any(|item| {
                if item.0["type"] != "function_call_output"
                    || item.0["call_id"] != "recovered-command-observation"
                {
                    return false;
                }
                let envelope: Value =
                    serde_json::from_str(item.0["output"].as_str().unwrap()).unwrap();
                let receipt = envelope.pointer("/nativeResult/body").unwrap_or(&envelope);
                test_campaign::retained_committed_display_text(&store, &output_origin, receipt)
                    .trim()
                    == "True"
            }),
            "recovery must observe the original Job's successful clean terminal"
        );
        assert_eq!(
            followup_request
                .input
                .iter()
                .filter(|item| {
                    item.0["type"] == "message"
                        && item.0.to_string().contains("ancestor-command-complete")
                })
                .count(),
            1,
            "explicit recovery must include the separate Job completion notice once"
        );
        assert_eq!(
            store
                .claims(&harness::model::CallId("before-rejection-cell".into()))
                .unwrap()
                .len(),
            1
        );
    }
    for text in ["retain rejected user input", "explicit corrected followup"] {
        assert_eq!(
            followup_request
                .input
                .iter()
                .filter(|item| item.0["content"] == text)
                .count(),
            1
        );
    }
    drop(requests);
    assert!(fixture.context.actor.terminal().get().is_none());
    socket.close(None).await.unwrap();
    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .unwrap();
}
