//! Request-owned installed handlers across reload and the final-result barrier.

use super::test_campaign::dispatch_structured_tool;
use super::*;
use harness::{
    item::Item,
    model::{CallId, ConversationIdentity, OperationId, RequestId},
    store::ClaimState,
    transport::sse::StreamEvent,
    turn::JobOutput,
};
use tokio::sync::oneshot;

const OLD_CALL: &str = "reload-old-issued-call";
const RETIRED_CALL: &str = "reload-retired-request-call";
const NEW_CALL: &str = "reload-new-issued-call";
const CONTINUE_CALL: &str = "reload-continue-to-compaction";
fn request_reload_spec() -> String {
    tidepool_testing::fixture_source(
        "exomonad/host/src/actor_host/fixtures/request_reload_agent_spec.hs",
    )
}

struct IssuedRequest {
    id: Option<RequestId>,
    request: ResponsesRequest,
    reply: oneshot::Sender<ResponsesTurn>,
}

struct ReloadTransport(mpsc::UnboundedSender<IssuedRequest>);

impl ReloadTransport {
    async fn offer(
        &self,
        id: Option<RequestId>,
        request: ResponsesRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        let (reply, response) = oneshot::channel();
        self.0
            .send(IssuedRequest { id, request, reply })
            .map_err(|_| TransportError::Stream("reload test stopped receiving requests".into()))?;
        response
            .await
            .map_err(|_| TransportError::Stream("reload test abandoned the issued request".into()))
    }
}

#[async_trait]
impl ResponsesTransport for ReloadTransport {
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
        let request_id = request.request_id().clone();
        let request = request.request().clone();
        self.offer(Some(request_id), request).await
    }

    async fn create_streaming(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
        sink: mpsc::Sender<StreamEvent>,
    ) -> Result<ResponsesTurn, TransportError> {
        let id = prepared.request_id();
        let request = prepared.request().clone();
        let turn = self.offer(Some(id.clone()), request).await?;
        let mut assembly = harness::transport::sse::ResponseAssembly::default();
        for (index, item) in turn.items.iter().enumerate() {
            let event = assembly
                .accept(
                    &serde_json::json!({
                        "type": "response.output_item.done", "output_index": index, "item": item,
                    })
                    .to_string(),
                )?
                .expect("indexed done item emits its completed event");
            let _ = sink.send(event).await;
        }
        Ok(turn)
    }
}

async fn issued(receiver: &mut mpsc::UnboundedReceiver<IssuedRequest>) -> IssuedRequest {
    tokio::time::timeout(Duration::from_secs(90), receiver.recv())
        .await
        .expect("production Engine did not issue the next request")
        .expect("production Engine dropped the transport")
}

fn probe_call(call: &str) -> Item {
    Item(json!({
        "type":"function_call", "call_id":call, "name":"probe",
        "arguments":{"number":40}
    }))
}

fn probe_turn(id: &str, call: &str) -> ResponsesTurn {
    ResponsesTurn {
        response_id: id.into(),
        items: vec![probe_call(call)],
        usage: Usage::default(),
    }
}

fn outputs<'a>(request: &'a ResponsesRequest, call: &'a str) -> impl Iterator<Item = &'a Item> {
    request
        .input
        .iter()
        .filter(move |item| item.0["type"] == "function_call_output" && item.0["call_id"] == call)
}

fn assert_presented_output(item: &Item, call: &str, expected: i64) {
    assert_eq!(item.0["type"], "function_call_output");
    assert_eq!(item.0["call_id"], call);
    let response: Value = serde_json::from_str(item.0["output"].as_str().unwrap()).unwrap();
    assert_value(&response, expected);
}

fn assert_value(response: &Value, expected: i64) {
    use tidepool_runtime::session::{WorkbenchItemStatus, WorkbenchRunStatus};
    assert!(
        [WorkbenchRunStatus::Committed, WorkbenchRunStatus::Completed]
            .into_iter()
            .any(|status| response["status"] == serde_json::to_value(status).unwrap()),
        "typed tool failed: {response}",
    );
    assert_eq!(response["total"], 1);
    assert_eq!(response["nextIndex"], 1);
    let [receipt] = response["items"].as_array().unwrap().as_slice() else {
        panic!("typed call must retain one receipt: {response}");
    };
    assert_eq!(
        receipt["status"],
        serde_json::to_value(WorkbenchItemStatus::Committed).unwrap()
    );
    let presented: Value = serde_json::from_str(receipt["output"].as_str().unwrap())
        .expect("presentJson must retain a JSON value");
    assert_eq!(presented, json!(expected));
}

fn operation(host: &HostedTestRuntime, request: &RequestId, call: &str) -> OperationId {
    host.runtime
        .store()
        .recorded_operation_for_request(request, &CallId(call.into()))
        .unwrap()
        .expect("issued typed operation must have its original durable claim")
}

async fn completed(host: &HostedTestRuntime, operation: &OperationId, expected: i64) {
    let result = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match host.runtime.scheduler().output(operation).await.unwrap() {
                None => {}
                Some(JobOutput::Completed(Ok(_))) => {
                    let store = host.runtime.store();
                    if let Some(retained) = store.replay_tool_output_operation(operation).unwrap() {
                        let presented = super::super::embedded_policy::project_retained_result(
                            &retained, operation,
                        )
                        .unwrap()
                        .expect("the original typed operation retained its native receipt");
                        assert_value(&presented, expected);
                        let claims = store.claims_for_operation(operation).unwrap();
                        assert!(!claims.is_empty());
                        assert!(claims.iter().all(|claim| {
                            claim.operation == *operation && claim.state == ClaimState::Settled
                        }));
                        return;
                    }
                }
                Some(other) => panic!("typed operation failed: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "{}",
        host.cell_settlement_diagnostic(&operation.call.0).await
    );
}

#[tokio::test]
async fn real_host_pins_issued_typed_handler_across_reload_and_final_result_compaction() {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let secret = "request-reload-secret-is-long-enough";
    let secret_file = files.path().join("secret");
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
        concurrent_jobs: 2,
    };
    let (requests, mut receiver) = mpsc::unbounded_channel();
    let transport: Arc<dyn ResponsesTransport> = Arc::new(ReloadTransport(requests));
    let host = HostedTestRuntime::start_configured(&settings, &transport, |config| {
        let authored = config.workspace.join(".exomonad");
        std::fs::create_dir_all(&authored).unwrap();
        std::fs::write(authored.join("AgentSpec.hs"), request_reload_spec()).unwrap();
        crate::exomonad::write_fixture_project_config(&authored, "test-model", |project| {
            project.launch.embedded = Some(settings.clone());
            project.haskell.source_roots = vec![".".into()];
            project.haskell.spec = Some("AgentSpec.agentSpec".into());
        });
    })
    .await
    .unwrap();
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
            real_host_late_output_tests::submit_host_input(
                &client,
                host.address,
                &origin,
                &cookie,
                &target,
                "Run the old issued typed request.",
            )
            .await;

            let first = issued(&mut receiver).await;
            let original_request = first.id.clone().expect("normal Engine request identity");
            assert!(first
                .request
                .tools
                .iter()
                .any(|tool| tool["name"] == "probe"));
            let declared = first.request.tools.clone();
            let compiled_before_first_call = tidepool_extract_cmd::extract_spawn_count();
            first
                .reply
                .send(probe_turn("old-issued-handler", OLD_CALL))
                .unwrap();

            let held = issued(&mut receiver).await;
            let old = operation(host, &original_request, OLD_CALL);
            assert_eq!(old.request, original_request);
            assert_eq!(
                old.origin,
                ConversationIdentity::Embedded {
                    run: target.run.clone(),
                    actor: target.actor.clone(),
                    incarnation: target.incarnation.clone()
                }
            );
            completed(host, &old, 42).await;
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                compiled_before_first_call
            );
            assert_eq!(held.request.tools, declared);
            let retained = outputs(&held.request, OLD_CALL).collect::<Vec<_>>();
            assert_eq!(
                retained.len(),
                1,
                "the issued handler must finish before inference"
            );
            assert_presented_output(retained[0], OLD_CALL, 42);
            let actor = host.context.actor.identity();
            let original_placement = host
                .context
                .forest
                .root_recovery_placement(actor)
                .await
                .unwrap();
            let installed = host.context.observer.installation(actor).await;
            std::fs::write(
                host.context.config.workspace.join(".exomonad/AgentSpec.hs"),
                request_reload_spec().replace("offset = 2", "offset = 3"),
            )
            .unwrap();
            let reloaded =
                dispatch_structured_tool(installed.policy.as_ref(), "reload_spec", json!({})).await;
            super::test_campaign::settled_reload_candidate(&reloaded);
            let compiled_after_reload = tidepool_extract_cmd::extract_spawn_count();
            let successor = installed
                .policy
                .snapshot_for_request()
                .unwrap()
                .request_generation()
                .unwrap();
            let expected = tidepool_runtime::session::SourceAdmissionError::Closed {
                scope: original_placement.placement().lexical_scope,
                phase: tidepool_runtime::session::SourceAdmissionPhase::Retired { successor },
            };
            let held_request = held.id.expect("request pinned before the source retired");
            held.reply
                .send(probe_turn("held-request-after-reload", RETIRED_CALL))
                .unwrap();
            let before_compaction = issued(&mut receiver).await;
            let retired = operation(host, &held_request, RETIRED_CALL);
            let Some(JobOutput::Completed(Err(failure))) =
                host.runtime.scheduler().output(&retired).await.unwrap()
            else {
                panic!("fresh probe through the issued A request must fail after retirement")
            };
            let message = format!("tool failed: {expected}\nActor {actor} invocation failed");
            assert_eq!(failure.message(), message);
            let metadata = failure.metadata().unwrap();
            assert_eq!(metadata["items"], json!([]));
            assert_eq!(
                metadata["originalOperation"],
                serde_json::to_value(&retired).unwrap()
            );
            let refusal = outputs(&before_compaction.request, RETIRED_CALL)
                .next()
                .unwrap();
            let body: Value = serde_json::from_str(refusal.0["output"].as_str().unwrap()).unwrap();
            assert_eq!(body["error"], message);
            completed(host, &old, 42).await;
            let continuation = OperationId {
                origin: old.origin.clone(),
                request: before_compaction
                    .id
                    .expect("request that issues the compaction continuation"),
                call: CallId(CONTINUE_CALL.into()),
            };
            let trigger = real_host_late_output_tests::compaction_turn(
                &before_compaction.request,
                "compact-final-typed-result",
                probe_call(CONTINUE_CALL),
            );
            before_compaction.reply.send(trigger).unwrap();
            let compact = host
                .while_operation_succeeds(&continuation, issued(&mut receiver))
                .await
                .expect("the reloaded handler completes the issued continuation before compaction");
            completed(host, &continuation, 43).await;
            assert!(compact
                .request
                .tools_allowed
                .as_ref()
                .is_some_and(Vec::is_empty));
            completed(host, &old, 42).await;
            compact
                .reply
                .send(real_host_late_output_tests::final_turn(
                    "final-typed-summary",
                    "The original typed handler returned 42.",
                ))
                .unwrap();
            let successor = issued(&mut receiver).await;
            let successor_request = successor.id.clone().expect("compacted successor identity");
            assert_ne!(successor_request, original_request);
            assert_eq!(successor.request.tools, declared);
            real_host_late_output_tests::assert_applied_compaction(host, &old);
            // The old output remains durable under its issuing operation even
            // when the provider history has been replaced by a summary.
            completed(host, &old, 42).await;
            successor
                .reply
                .send(probe_turn("new-installed-handler", NEW_CALL))
                .unwrap();

            let after_new_call = issued(&mut receiver).await;
            let new = operation(host, &successor_request, NEW_CALL);
            assert_eq!(new.request, successor_request);
            assert_eq!(new.origin, old.origin);
            completed(host, &new, 43).await;
            let retained = outputs(&after_new_call.request, NEW_CALL).collect::<Vec<_>>();
            assert_eq!(
                retained.len(),
                1,
                "new handler must return one final result"
            );
            assert_presented_output(retained[0], NEW_CALL, 43);
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                compiled_after_reload,
                "old and new installed typed handlers must issue no compiler requests"
            );
            after_new_call
                .reply
                .send(real_host_late_output_tests::final_turn(
                    "both-original-results-once",
                    "The reloaded handler returned 43.",
                ))
                .unwrap();
            let (mut socket, _) = browser_snapshot_until(host.address, &cookie, "waiting").await;
            socket.close(None).await.unwrap();
            assert!(
                receiver.try_recv().is_err(),
                "completed operations must not replay"
            );
        })
    })
    .await;
}
