use super::delivery::deliver_embedded_notifications;
use super::test_campaign::{dispatch_haskell_script, TestCampaign};
use super::*;
use async_trait::async_trait;
use exomonad_node::{DeliveryPhase, ReceiptLookup};
use harness::{
    engine::ResponsesTransport,
    item::Item,
    transport::{ResponsesRequest, ResponsesTurn, TransportError},
};
use serde_json::json;

#[derive(Clone)]
struct HeldFirstRound {
    entered:
        tokio::sync::mpsc::UnboundedSender<(usize, harness::model::RequestId, ResponsesRequest)>,
    rounds: Arc<std::sync::atomic::AtomicUsize>,
    release_first: Arc<tokio::sync::Semaphore>,
    release_final: Arc<tokio::sync::Semaphore>,
}

#[async_trait]
impl ResponsesTransport for HeldFirstRound {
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
        let issued_request = request.request_id().clone();
        let request = request.request().clone();
        let round = self
            .rounds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        self.entered.send((round, issued_request, request)).unwrap();
        match round {
            1 => {
                self.release_first
                    .acquire()
                    .await
                    .expect("first model round release")
                    .forget();
                Ok(tool_turn("notification-test-1"))
            }
            2 => Ok(tool_turn("notification-test-2")),
            3 => {
                self.release_final
                    .acquire()
                    .await
                    .expect("final model round release")
                    .forget();
                Ok(ResponsesTurn {
                    response_id: "notification-test-final".into(),
                    items: vec![Item(json!({
                        "type":"message", "role":"assistant", "phase":"final_answer",
                        "content":[{"type":"output_text","text":"done"}]
                    }))],
                    usage: Default::default(),
                })
            }
            other => panic!("unexpected model request round {other}"),
        }
    }
}

fn tool_turn(response_id: &str) -> ResponsesTurn {
    ResponsesTurn {
        response_id: response_id.into(),
        items: vec![Item(json!({
            "type":"custom_tool_call", "call_id":response_id,
            "name":"haskell", "input":"40 + 2 :: Int"
        }))],
        usage: Default::default(),
    }
}

fn embedded_settings() -> (tempfile::TempDir, crate::exomonad::EmbeddedLaunchConfig) {
    let files = tempfile::tempdir().unwrap();
    let assets = super::test_campaign::hosted_browser_assets();
    let session_secret_file = files.path().join("session-secret");
    std::fs::write(
        &session_secret_file,
        "embedded-notification-test-secret-32-bytes",
    )
    .unwrap();
    let credential_file = files.path().join("chatgpt-auth.json");
    std::fs::write(&credential_file, "{}").unwrap();
    (
        files,
        crate::exomonad::EmbeddedLaunchConfig {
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
            concurrent_jobs: 1,
        },
    )
}

#[tokio::test]
async fn embedded_notification_handoff_retries_by_operation_and_waits_for_store_inclusion() {
    let campaign = TestCampaign::start().await;
    campaign
        .run_scenario(|campaign| {
            Box::pin(async move {
                let actor = campaign.actor.identity();
                let run_root = campaign.session_root.path();
                let runtime = embedded_harness::EmbeddedHarnessRuntime::open(run_root, 1).unwrap();
                let identity = harness::embedding::HostIdentity {
                    run: runtime_namespace(run_root),
                    actor: harness::model::AgentPath("/root".into()),
                    incarnation: actor.incarnation.0.to_string(),
                };
                let embedded = runtime
                    .attach(
                        provider_attachment::ProviderAttachment::admit(
                            campaign.forest.clone(),
                            actor,
                        )
                        .await
                        .unwrap(),
                        identity,
                        campaign.actor.clone(),
                        Arc::new(
                            embedded_policy::EmbeddedPolicyInstallation::from_installation(
                                &campaign.root_installation,
                            ),
                        ),
                        None,
                    )
                    .await
                    .unwrap();
                let conversation = Arc::clone(&embedded.conversation);
                let binding = open_embedded_actor_binding(
                    &tidepool_atomic_write::DirectoryAnchor::open_existing(run_root).unwrap(),
                    actor,
                    harness::model::AgentPath("/root".into()),
                )
                .unwrap();
                binding.set_conversation(conversation.clone()).unwrap();
                let context = DeliveryProvenance::Notification {
                    sender: actor,
                    target: actor,
                };
                let row = binding
                    .inbox
                    .publish_tracked(
                        DurableActorEvent::Text("replay-safe embedded notification".into()),
                        context.clone(),
                    )
                    .unwrap();

                deliver_embedded_notifications(actor, binding.clone())
                    .await
                    .unwrap();
                let first = binding.inbox.observe_receipt(row.sequence).unwrap();
                assert!(matches!(
                    first,
                    ReceiptLookup::Retained(ref evidence)
                        if evidence.context == context && evidence.phase == DeliveryPhase::Submitted
                ));
                let unread = runtime.store().unread("/root").unwrap();
                assert_eq!(unread.len(), 1);
                let item = runtime
                    .store()
                    .get_item(&unread[0].item_hash)
                    .unwrap()
                    .unwrap();
                assert_eq!(item.0["content"], "replay-safe embedded notification");
                assert!(matches!(
                    conversation.input_observation(unread[0].id).unwrap(),
                    harness::embedding::InputObservation::Admitted
                ));

                drop(binding);
                let reloaded = open_embedded_actor_binding(
                    &tidepool_atomic_write::DirectoryAnchor::open_existing(run_root).unwrap(),
                    actor,
                    harness::model::AgentPath("/root".into()),
                )
                .unwrap();
                reloaded.set_conversation(conversation.clone()).unwrap();
                deliver_embedded_notifications(actor, reloaded.clone())
                    .await
                    .unwrap();
                let after_retry = runtime.store().unread("/root").unwrap();
                assert_eq!(
                    after_retry.len(),
                    1,
                    "stable operation id deduplicates the retry"
                );
                assert_eq!(after_retry[0].item_hash, unread[0].item_hash);
                assert!(matches!(
                    reloaded.inbox.observe_receipt(row.sequence).unwrap(),
                    ReceiptLookup::Retained(ref evidence)
                        if evidence.context == context && evidence.phase == DeliveryPhase::Submitted
                ));
            })
        })
        .await;
}

#[tokio::test]
async fn production_engine_advances_queued_notifications_and_reconciles_inclusion() {
    let (_files, settings) = embedded_settings();
    let (entered, mut rounds) = tokio::sync::mpsc::unbounded_channel();
    let transport = HeldFirstRound {
        entered,
        rounds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        release_first: Arc::new(tokio::sync::Semaphore::new(0)),
        release_final: Arc::new(tokio::sync::Semaphore::new(0)),
    };
    let provider: Arc<dyn ResponsesTransport> = Arc::new(transport.clone());
    let mut host = hosted_test_context::HostedTestRuntime::start(&settings, &provider)
        .await
        .expect("production notification host starts");
    host.input("Begin the round that receives queued notifications.")
        .await
        .unwrap();
    let actor = host.context.actor.identity();
    let binding = host
        .context
        .binding(actor)
        .expect("production root binding attached");
    let conversation = binding.conversation().unwrap();
    assert_eq!(binding.set_conversation(Arc::clone(&conversation)), Ok(()));
    let mut wrong_identity = conversation.identity().clone();
    wrong_identity.actor = harness::model::AgentPath("/different".into());
    let wrong_binding = embedded_harness::EmbeddedActorBinding::new(
        actor,
        wrong_identity,
        Arc::clone(&binding.inbox),
        binding.inbox_key.clone(),
        None,
    );
    assert_eq!(
        wrong_binding.set_conversation(Arc::clone(&conversation)),
        Err(embedded_harness::ConversationAttachError::IdentityMismatch)
    );
    let (round, _, _) = tokio::time::timeout(Duration::from_secs(30), rounds.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(round, 1);
    let sender = exomonad_actor::ActorRef::first(exomonad_actor::ActorId(90));
    let context = DeliveryProvenance::Notification {
        sender,
        target: actor,
    };
    let first = binding
        .inbox
        .publish_tracked(
            DurableActorEvent::Text("first queued row".into()),
            context.clone(),
        )
        .unwrap();
    let second = binding
        .inbox
        .publish_tracked(DurableActorEvent::Text("second queued row".into()), context)
        .unwrap();

    deliver_embedded_notifications(actor, binding.clone())
        .await
        .unwrap();
    deliver_embedded_notifications(actor, binding.clone())
        .await
        .unwrap();
    assert!(matches!(
        binding.inbox.observe_receipt(first.sequence).unwrap(),
        ReceiptLookup::Retained(ref evidence) if evidence.phase == DeliveryPhase::Submitted
    ));
    assert!(matches!(
        binding.inbox.observe_receipt(second.sequence).unwrap(),
        ReceiptLookup::Retained(ref evidence) if evidence.phase == DeliveryPhase::Accepted
    ));

    let notification_positions = |items: &[Item], text: &str| {
        items
            .iter()
            .enumerate()
            .filter_map(|(position, item)| {
                (item.0["type"] == "message"
                    && item.0["role"] == "user"
                    && item.0["content"] == text)
                    .then_some(position)
            })
            .collect::<Vec<_>>()
    };
    transport.release_first.add_permits(1);
    let (round, second_request, request) =
        tokio::time::timeout(Duration::from_secs(60), rounds.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(round, 2);
    let first_positions = notification_positions(&request.input, "first queued row");
    let second_positions = notification_positions(&request.input, "second queued row");
    assert_eq!(
        first_positions.len(),
        1,
        "first input must occur exactly once"
    );
    assert!(
        second_positions.len() <= 1,
        "second input must not be duplicated"
    );
    // Reconciliation can advance the next row between the Engine's inbox
    // admissions while one provider request is being prepared.
    let second_in_round_two = if let Some(position) = second_positions.first() {
        assert!(
            first_positions[0] < *position,
            "queued input order must be FIFO"
        );
        true
    } else {
        false
    };

    let (round, third_request, request) =
        tokio::time::timeout(Duration::from_secs(60), rounds.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(round, 3);
    let first_positions = notification_positions(&request.input, "first queued row");
    let second_positions = notification_positions(&request.input, "second queued row");
    assert_eq!(
        first_positions.len(),
        1,
        "first input remains exactly once in history"
    );
    assert_eq!(
        second_positions.len(),
        1,
        "second input must progress exactly once"
    );
    assert!(
        first_positions[0] < second_positions[0],
        "queued input order must remain FIFO"
    );
    let store = host.runtime.store();
    let assert_inclusion = |operation: &str, issued: &harness::model::RequestId, text: &str| {
        let Some(harness::embedding::InputObservation::Included(included)) = conversation
            .input_observation_by_operation(operation)
            .unwrap()
        else {
            panic!("notification operation must have retained inclusion");
        };
        assert_eq!(
            notification_positions(&store.items(&included).unwrap(), text).len(),
            1,
            "issuing attachment head must contain the notification exactly once"
        );
        let mut cursor = issued.clone();
        let mut visited = std::collections::HashSet::new();
        while cursor != included {
            assert!(
                visited.insert(cursor.clone()),
                "request lineage must not cycle"
            );
            cursor = store
                .request(&cursor)
                .unwrap()
                .expect("issued request lineage must remain retained")
                .parent
                .expect("notification attachment head must precede its provider request");
        }
        included
    };
    let first_operation_id =
        embedded_notification_operation_id(&binding.inbox_key, first.sequence, sender, actor);
    assert_inclusion(&first_operation_id, &second_request, "first queued row");
    let second_issued_request = if second_in_round_two {
        second_request
    } else {
        third_request
    };
    let operation_id =
        embedded_notification_operation_id(&binding.inbox_key, second.sequence, sender, actor);
    let second_included_head =
        assert_inclusion(&operation_id, &second_issued_request, "second queued row");
    host.shutdown_execution()
        .await
        .expect("production notification executor acknowledges shutdown");
    let binding_alias = binding.clone();
    assert!(binding_alias.conversation().is_none());
    assert_eq!(
        binding_alias.set_conversation(Arc::clone(&conversation)),
        Err(embedded_harness::ConversationAttachError::Retired)
    );
    let observer = binding_alias
        .input_observer()
        .expect("retirement keeps read-only observer");
    // Conversation retains execution/boot authority; InputObserver retains only read facts.
    drop(conversation);
    host.stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .expect("production notification host acknowledges physical cleanup");
    assert!(matches!(
        observer
            .input_observation_by_operation(&operation_id)
            .unwrap(),
        Some(harness::embedding::InputObservation::Included(ref included)) if included == &second_included_head
    ));
    tokio::time::timeout(
        Duration::from_secs(5),
        deliver_embedded_notifications(actor, binding.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    for sequence in [first.sequence, second.sequence] {
        assert!(matches!(
            binding.inbox.observe_receipt(sequence).unwrap(),
            ReceiptLookup::Retained(ref evidence) if evidence.phase == DeliveryPhase::Presented
        ));
    }
}

#[test]
fn model_notice_provenance_is_explicitly_versioned_and_disjoint_from_legacy_notifications() {
    let owner = exomonad_actor::ActorRef::first(exomonad_actor::ActorId(71));
    let legacy = DeliveryProvenance::Notification {
        sender: owner,
        target: owner,
    };
    let legacy_json = serde_json::to_value(&legacy).unwrap();
    assert_eq!(
        serde_json::from_value::<DeliveryProvenance>(legacy_json.clone()).unwrap(),
        legacy
    );
    let model = DeliveryProvenance::ModelNotice {
        model_notice: ModelNoticeProvenance {
            schema: ModelNoticeProvenanceVersion::V1,
            owner,
            key: "one subscription:event".into(),
        },
    };
    let model_json = serde_json::to_value(&model).unwrap();
    assert_eq!(model_json["model_notice"]["schema"], "model_notice_v1");
    assert_eq!(
        serde_json::from_value::<DeliveryProvenance>(model_json.clone()).unwrap(),
        model
    );
    let mut ambiguous = legacy_json;
    ambiguous["model_notice"] = model_json["model_notice"].clone();
    assert!(serde_json::from_value::<DeliveryProvenance>(ambiguous).is_err());
    let mut unknown = model_json;
    unknown["model_notice"]["schema"] = serde_json::json!("model_notice_v2");
    assert!(serde_json::from_value::<DeliveryProvenance>(unknown).is_err());
}

#[tokio::test]
async fn registry_notices_enter_exact_inbox_once_and_retirement_refuses_new_custody() {
    let campaign = TestCampaign::start().await;
    campaign.run_scenario(|campaign| Box::pin(async move {
        let actor = campaign.actor.identity();
        let binding = open_embedded_actor_binding(
            &tidepool_atomic_write::DirectoryAnchor::open_existing(campaign.session_root.path()).unwrap(),
            actor, harness::model::AgentPath("/root".into()),
        ).unwrap();
        let result = dispatch_haskell_script(campaign.root_installation.policy.as_ref(),
            "first <- watch (Just \"first-notice\") (pure (42 :: Int))\nsecond <- watch (Just \"second-notice\") (pure (43 :: Int))\nthird <- watch (Just \"third-notice\") (pure (44 :: Int))").await;
        assert_eq!(result["status"], "committed", "{result}");
        let mut notices = Vec::new();
        for _ in 0..3 {
            notices.push(campaign.next_deployment("registry-issued model notice", Duration::from_secs(30), |event| {
                match event { LocalResidentDeployment::ModelNotice(delivery) => Ok(delivery), other => Err(other) }
            }).await);
        }
        let first = notices.remove(0);
        let delayed = first.clone();
        super::delivery::admit_model_notice(&first, &binding).unwrap();
        let exomonad_actor::ModelNoticeOutcome::Accepted(receipt) = first.outcome() else { panic!("durably accepted") };
        assert_eq!(receipt.owner, actor);
        assert_eq!(receipt.inbox, binding.inbox_key);
        assert_eq!(receipt.key, first.key());
        assert!(matches!(binding.inbox.observe_receipt(receipt.sequence).unwrap(), ReceiptLookup::Retained(ref evidence) if evidence.phase == DeliveryPhase::Accepted));
        // Accepting an inbox row does not claim native presentation. Compaction
        // and bounded receipt eviction may happen while offer clones survive.
        binding.inbox.begin_tracked_delivery(receipt.sequence).unwrap().submitted().unwrap();
        let context = match binding.inbox.observe_receipt(receipt.sequence).unwrap() {
            ReceiptLookup::Retained(evidence) => evidence.context,
            ReceiptLookup::Unavailable => panic!("receipt retained"),
        };
        binding.inbox.confirm_presented_exact(receipt.sequence, &context).unwrap();
        for n in 0..exomonad_node::MAX_RETAINED_RECEIPTS {
            let context = DeliveryProvenance::ModelNotice { model_notice: ModelNoticeProvenance {
                schema: ModelNoticeProvenanceVersion::V1, owner: actor, key: format!("other-subscription:{n}"),
            }};
            let row = binding.inbox.publish_tracked(DurableActorEvent::Text("other event".into()), context.clone()).unwrap();
            binding.inbox.begin_tracked_delivery(row.sequence).unwrap().submitted().unwrap();
            binding.inbox.confirm_presented_exact(row.sequence, &context).unwrap();
        }
        assert_eq!(binding.inbox.observe_receipt(receipt.sequence).unwrap(), ReceiptLookup::Unavailable);
        let next_before = binding.inbox.publish(DurableActorEvent::Text("before late clone".into())).unwrap().sequence;
        super::delivery::admit_model_notice(&delayed, &binding).unwrap();
        assert_eq!(delayed.outcome(), first.outcome());
        let next_after = binding.inbox.publish(DurableActorEvent::Text("after late clone".into())).unwrap().sequence;
        assert_eq!(next_after, next_before + 1, "late clone cannot append after receipt eviction");

        let wrong = notices.remove(0);
        let mut wrong_binding = binding.clone();
        wrong_binding.native_actor.incarnation.0 += 1;
        assert_eq!(super::delivery::admit_model_notice(&wrong, &wrong_binding), Err(exomonad_actor::ModelNoticeRefusal::WrongIncarnation));
        let retired = notices.remove(0);
        binding.mark_retired();
        assert_eq!(super::delivery::admit_model_notice(&retired, &binding), Err(exomonad_actor::ModelNoticeRefusal::Unavailable));
    })).await;
}
