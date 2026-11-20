//! The final resident result precedes inference and survives history compaction.

use super::*;
use async_trait::async_trait;
use harness::{
    engine::ResponsesTransport,
    item::Item,
    model::{AgentPath, CallId, ConversationIdentity, OperationId, RequestId},
    store::ClaimState,
    transport::{ResponsesRequest, ResponsesTurn, TransportError, Usage},
    turn::JobOutput,
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{mpsc, oneshot};

const CELL_CALL_ID: &str = "m1-final-output-cell";

struct IssuedRequest {
    id: RequestId,
    request: ResponsesRequest,
    reply: oneshot::Sender<ResponsesTurn>,
}

struct FinalCellTransport {
    requests: mpsc::UnboundedSender<IssuedRequest>,
    normal_rounds: AtomicUsize,
}

pub(super) fn final_turn(response_id: &str, text: &str) -> ResponsesTurn {
    ResponsesTurn {
        response_id: response_id.into(),
        items: vec![Item(json!({
            "type":"message", "role":"assistant", "phase":"final_answer",
            "content":[{"type":"output_text","text":text}]
        }))],
        usage: Usage::default(),
    }
}

pub(super) fn compaction_turn(
    request: &ResponsesRequest,
    response_id: &str,
    continuation: Item,
) -> ResponsesTurn {
    let input_bytes = serde_json::to_vec(&request.input)
        .expect("serialize issued input")
        .len();
    let bytes = input_bytes.checked_mul(2).unwrap().max(4096);
    assert!(bytes <= 1024 * 1024, "fixture history exceeds its bound");
    let mut turn = final_turn(response_id, &"x".repeat(bytes));
    turn.items[0].0["phase"] = json!("commentary");
    turn.items.push(continuation);
    turn.usage.input_tokens = Some(100_001);
    turn
}

pub(super) fn assert_applied_compaction(host: &HostedTestRuntime, operation: &OperationId) {
    let store = host.runtime.store();
    let events = store.events(None).expect("read compaction evidence");
    assert!(
        events.iter().any(|event| {
            event.kind == "compaction_attempt"
                && serde_json::from_str::<serde_json::Value>(&event.payload).unwrap()["outcome"]
                    == "applied"
        }),
        "fixture must apply compaction rather than merely request a summary"
    );
    assert!(events.iter().any(|event| event.kind == "compaction"));
    let claims = store.claims_for_operation(operation).unwrap();
    assert!(
        claims
            .iter()
            .any(|claim| claim.request == operation.request),
        "compaction must retain the original qualified operation"
    );
    assert!(
        claims
            .iter()
            .all(|claim| { claim.operation == *operation && claim.state == ClaimState::Settled }),
        "compaction must not turn a final result into pending work"
    );
    assert!(
        store.replay_output_operation(operation).unwrap().is_some(),
        "compaction must retain the original final result independently of provider history"
    );
}

fn outputs(request: &ResponsesRequest) -> impl Iterator<Item = &Item> {
    request.input.iter().filter(|item| {
        item.0["type"] == "function_call_output" && item.0["call_id"] == CELL_CALL_ID
    })
}

#[async_trait]
impl ResponsesTransport for FinalCellTransport {
    fn response_contract(
        &self,
    ) -> Result<
        (
            harness::transport::ResponsesRoute,
            harness::transport::ResponsesProtocol,
        ),
        TransportError,
    > {
        Ok((
            harness::transport::ResponsesRoute::ChatGptPlan,
            harness::transport::ResponsesProtocol::Standard,
        ))
    }

    async fn create(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        let request = prepared.request().clone();
        let normal_round = (!request.tools_allowed.as_ref().is_some_and(Vec::is_empty))
            .then(|| self.normal_rounds.fetch_add(1, Ordering::SeqCst) + 1);
        if normal_round == Some(1) {
            assert!(request.tools.iter().any(|tool| tool["name"] == "haskell"));
            return Ok(ResponsesTurn {
                response_id: "m1-final-cell-start".into(),
                items: vec![haskell_call(
                    CELL_CALL_ID,
                    include_str!("fixtures/final_result_command_gate.hs"),
                )],
                usage: Usage::default(),
            });
        }
        let (reply, response) = oneshot::channel();
        self.requests
            .send(IssuedRequest {
                id: prepared.request_id().clone(),
                request,
                reply,
            })
            .map_err(|_| TransportError::Stream("test closed issued requests".into()))?;
        response
            .await
            .map_err(|_| TransportError::Stream("test dropped issued response".into()))
    }
}

async fn issued(receiver: &mut mpsc::UnboundedReceiver<IssuedRequest>) -> IssuedRequest {
    tokio::time::timeout(Duration::from_secs(90), receiver.recv())
        .await
        .expect("Engine did not issue the next request")
        .expect("transport closed")
}

async fn armed_operation(
    host: &HostedTestRuntime,
    target: &harness::embedding::HostIdentity,
) -> OperationId {
    host.while_host_running(tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let claims = host
                .runtime
                .store()
                .claims(&CallId(CELL_CALL_ID.into()))
                .unwrap();
            assert!(claims.len() <= 1, "no successor may inherit the unanswered operation");
            if let [claim] = claims.as_slice() {
                let operation = claim.operation.clone();
                let context = exomonad_tool::ToolInvocationContext {
                    origin: exomonad_tool::ToolInvocationOrigin::Model(
                        embedded_harness::original_operation(target, &operation).unwrap(),
                    ),
                    call_id: CELL_CALL_ID.into(),
                    namespace: None,
                };
                if let Some(output) = host.runtime.scheduler().output(&operation).await.unwrap() {
                    panic!("resident operation settled before the command gate was released: {output:?}");
                }
                if host.context.config.workspace.join(".exomonad/state/final-result-ready").exists()
                    && host.context.actor.hosted_workbench_waiting(&context).is_some()
                {
                    assert_eq!(claim.state, ClaimState::Pending);
                    assert!(host
                        .runtime
                        .scheduler()
                        .output(&operation)
                        .await
                        .unwrap()
                        .is_none());
                    assert!(host
                        .runtime
                        .store()
                        .replay_output_operation(&operation)
                        .unwrap()
                        .is_none());
                    assert_eq!(
                        operation.origin,
                        ConversationIdentity::Embedded {
                            run: target.run.clone(),
                            actor: target.actor.clone(),
                            incarnation: target.incarnation.clone(),
                        }
                    );
                    return operation;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }))
    .await
    .expect("the host remains live while the native command gate arms")
    .expect("resident Haskell must arm its native command wait before the final result")
}

fn retained_result(host: &HostedTestRuntime, operation: &OperationId, expected: &str) -> Value {
    let store = host.runtime.store();
    let projection = host.retained_success_projection(host.context.actor.identity(), operation);
    let origin = actor_output_origin(host.runtime.run_identity(), host.context.actor.identity());
    assert_eq!(
        retained_committed_display_text(&store, &origin, &projection),
        expected
    );
    let claims = store.claims_for_operation(operation).unwrap();
    assert!(claims
        .iter()
        .any(|claim| claim.request == operation.request));
    assert!(claims
        .iter()
        .all(|claim| { claim.operation == *operation && claim.state == ClaimState::Settled }));
    projection
}

pub(super) async fn submit_host_input(
    client: &reqwest::Client,
    address: std::net::SocketAddr,
    origin: &str,
    cookie: &str,
    target: &harness::embedding::HostIdentity,
    text: &str,
) {
    let response = client
        .post(format!("http://{address}/api/commands"))
        .header("Origin", origin)
        .header(reqwest::header::COOKIE, cookie)
        .json(&browser_input(target, text))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::ACCEPTED);
}

#[tokio::test]
async fn real_host_retains_final_haskell_result_across_compaction() {
    let files = tempfile::tempdir().unwrap();
    let secret = "m1-final-output-secret-is-long-enough";
    let secret_file = files.path().join("browser-secret");
    std::fs::write(&secret_file, secret).unwrap();
    let auth_file = files.path().join("unused-auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = crate::exomonad::EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: super::test_campaign::hosted_browser_assets(),
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 100_000,
        concurrent_jobs: 1,
    };
    let (requests, mut receiver) = mpsc::unbounded_channel();
    let transport: Arc<dyn ResponsesTransport> = Arc::new(FinalCellTransport {
        requests,
        normal_rounds: AtomicUsize::new(0),
    });
    let host = HostedTestRuntime::start_configured_with_command_resources(
        &settings,
        &transport,
        exomonad_node::command_resources::CommandResourcePolicy {
            general_bytes: 2 * exomonad_node::command_resources::GIB,
            protected_bytes: 0,
            swap_max_bytes: 0,
            ..Default::default()
        },
        super::test_campaign::configure_command_path,
    )
    .await
    .expect("production embedded host with admitted command resources should start");
    host.run_scenario(|host| {
        Box::pin(async move {
            let client = reqwest::Client::new();
            let origin = format!("https://{}", host.address);
            let login = client
                .post(format!("http://{}/api/session", host.address))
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
            let target = browser_target(&host.context);
            let state = host.context.config.workspace.join(".exomonad/state");
            std::fs::create_dir_all(&state).unwrap();
            let release = state.join("final-result-release");
            assert!(!release.exists());
            submit_host_input(
                &client,
                host.address,
                &origin,
                &cookie,
                &target,
                "Start the resident Haskell operation.",
            )
            .await;
            let operation = armed_operation(host, &target).await;
            assert!(!release.exists(), "the native command is still held");
            std::fs::write(&release, "release").unwrap();
            let before_compaction = host
                .while_operation_succeeds(&operation, issued(&mut receiver))
                .await
                .expect("the command and resident cell succeed before successor inference");
            assert!(matches!(
                host.runtime.scheduler().output(&operation).await.unwrap(),
                Some(JobOutput::Completed(Ok(_)))
            ));
            let retained = retained_result(host, &operation, "42");
            let store = host.runtime.store();
            let canonical = store
                .replay_output_operation(&operation)
                .unwrap()
                .expect("committed original output before compaction");
            let output = outputs(&before_compaction.request).collect::<Vec<_>>();
            assert_eq!(
                output.len(),
                1,
                "the next inference receives exactly one final result"
            );
            let display = explicit_cell_display_response(output[0], CELL_CALL_ID)
                .expect("first successor inference contains the final display");
            assert_eq!(
                display, retained,
                "provider must present the original operation’s certified projection"
            );
            let declared_tools = before_compaction.request.tools.clone();
            let continuation = OperationId {
                origin: operation.origin.clone(),
                request: before_compaction.id,
                call: CallId("m1-continue-to-compaction".into()),
            };
            let trigger = compaction_turn(
                &before_compaction.request,
                "m1-final-cell-trigger-compaction",
                haskell_call(&continuation.call.0, "_ <- display (43 :: Int)"),
            );
            before_compaction.reply.send(trigger).unwrap();
            let compact = host
                .while_operation_succeeds(&continuation, issued(&mut receiver))
                .await
                .expect("the issued continuation settles before compaction");
            retained_result(host, &continuation, "43");
            assert!(compact
                .request
                .tools_allowed
                .as_ref()
                .is_some_and(Vec::is_empty));
            assert_eq!(retained_result(host, &operation, "42"), retained);
            compact
                .reply
                .send(final_turn(
                    "m1-final-cell-summary",
                    "The resident Haskell operation completed with the value 42.",
                ))
                .unwrap();
            let successor = issued(&mut receiver).await;
            assert_eq!(successor.request.tools, declared_tools);
            assert_applied_compaction(host, &operation);
            assert_eq!(outputs(&successor.request).count(), 0);
            assert!(
                matches!(
                    store.inspect_embedded_result(&target, &operation),
                    Err(harness::store::StoreError::OperationOriginMismatch)
                ),
                "the replacement summary omits the original call from the actor's current context"
            );
            assert_eq!(
                store.replay_output_operation(&operation).unwrap(),
                Some(canonical),
                "the original operation retains its complete canonical output after compaction"
            );
            successor
                .reply
                .send(final_turn(
                    "m1-final-cell-finished",
                    "The final result is retained.",
                ))
                .unwrap();
            let (mut socket, _) = browser_snapshot_until(host.address, &cookie, "waiting").await;
            socket.close(None).await.unwrap();
            assert!(
                receiver.try_recv().is_err(),
                "a final result must not trigger another inference"
            );
            assert_eq!(target.actor, AgentPath("/root".into()));
        })
    })
    .await;
}
