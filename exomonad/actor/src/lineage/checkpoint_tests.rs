use super::test_support::RuntimeCheckpointFixture;
use super::*;
use crate::{ActorId, ActorRef};
use std::sync::atomic::{AtomicUsize, Ordering};

struct AttachmentDrop(Arc<AtomicUsize>);
impl Drop for AttachmentDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn boundary(name: &str) -> ContextCheckpointBoundary {
    ContextCheckpointBoundary::external("thread".into(), name.into(), name.into())
}

fn capture(
    registry: &ActorAdmissionRegistry,
    runtime: &mut RuntimeCheckpointFixture,
    issuer: ActorRef,
    boundary: ContextCheckpointBoundary,
    attachment: Option<HostedCheckpointAttachment>,
) -> CheckpointToken {
    let captured = runtime
        .session
        .capture_checkpoint_scope(ScopeId::ROOT)
        .unwrap();
    registry
        .capture_checkpoint(CheckpointCapture {
            metadata: CheckpointCaptureMetadata {
                session: runtime.id,
                name: "capture".into(),
                issuer,
                issuer_capabilities: crate::ActorCapabilities::default(),
                issuer_model: None,
                issuer_reasoning: None,
                issuer_source_layer: crate::CheckpointSourceLayer::default(),
                boundary,
                issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
            },
            host_attachment: attachment,
            captured,
        })
        .expect("fixture checkpoint issuer is open")
}

fn capture_with_attachment(
    registry: &ActorAdmissionRegistry,
    runtime: &mut RuntimeCheckpointFixture,
    issuer: ActorRef,
    boundary: ContextCheckpointBoundary,
) -> (CheckpointToken, Arc<AtomicUsize>) {
    let drops = Arc::new(AtomicUsize::new(0));
    let attachment = HostedCheckpointAttachment::new(Arc::new(AttachmentDrop(drops.clone())));
    let token = capture(registry, runtime, issuer, boundary, Some(attachment));
    (token, drops)
}

#[test]
fn undelivered_checkpoint_drops_opaque_host_attachment() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let (token, drops) = capture_with_attachment(&registry, &mut runtime, issuer, boundary("call"));
    let retained_waiter = registry.checkpoint(&token, SessionId(7)).unwrap();
    let cleanup = registry
        .settle_checkpoint(&token, SessionId(7), false)
        .unwrap()
        .unwrap();
    assert!(retained_waiter
        .host_attachment::<AttachmentDrop>()
        .is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(
        registry.settle_checkpoint(&token, SessionId(7), false),
        Ok(Some(cleanup.clone()))
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    cleanup.retire_in(&mut runtime.session).unwrap();
    assert_eq!(
        registry.settle_checkpoint(&token, SessionId(7), false),
        Ok(None)
    );
    assert!(matches!(
        registry.checkpoint(&token, SessionId(7)),
        Err(CheckpointRefusal::CaptureFailed)
    ));
}

#[test]
fn failed_workbench_boundary_drops_only_its_pending_host_attachments() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let (failed, failed_drops) =
        capture_with_attachment(&registry, &mut runtime, issuer, boundary("failed"));
    let (live, live_drops) =
        capture_with_attachment(&registry, &mut runtime, issuer, boundary("live"));
    let failed_scope = registry.checkpoint(&failed, SessionId(7)).unwrap().scope;
    let cleanup = registry.settle_checkpoints(issuer, &boundary("failed"), false);
    assert_eq!(cleanup.len(), 1);
    assert_eq!(cleanup[0].scope(), failed_scope);
    assert_eq!(failed_drops.load(Ordering::SeqCst), 1);
    assert_eq!(live_drops.load(Ordering::SeqCst), 0);
    registry.settle_checkpoints(issuer, &boundary("live"), true);
    let live_cleanup = registry
        .release_checkpoint(&live, SessionId(7))
        .unwrap()
        .unwrap();
    assert_eq!(live_drops.load(Ordering::SeqCst), 1);
    cleanup[0].retire_in(&mut runtime.session).unwrap();
    live_cleanup.retire_in(&mut runtime.session).unwrap();
}

#[test]
fn issuer_failure_drops_only_pending_host_attachments() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let other = ActorRef::first(ActorId(2));
    let (_, failed_drops) =
        capture_with_attachment(&registry, &mut runtime, issuer, boundary("pending"));
    let (published, published_drops) =
        capture_with_attachment(&registry, &mut runtime, issuer, boundary("published"));
    let (unrelated, unrelated_drops) =
        capture_with_attachment(&registry, &mut runtime, other, boundary("other"));
    registry
        .settle_checkpoint(&published, SessionId(7), true)
        .unwrap();
    registry.fail_issuer_checkpoints(issuer);
    registry.fail_issuer_checkpoints(issuer);
    assert_eq!(failed_drops.load(Ordering::SeqCst), 1);
    assert_eq!(published_drops.load(Ordering::SeqCst), 0);
    assert_eq!(unrelated_drops.load(Ordering::SeqCst), 0);
    assert_eq!(registry.failed_checkpoint_cleanup(issuer).len(), 1);
    registry
        .release_checkpoint(&published, SessionId(7))
        .unwrap()
        .unwrap()
        .retire_in(&mut runtime.session)
        .unwrap();
    registry
        .release_checkpoint(&unrelated, SessionId(7))
        .unwrap()
        .unwrap()
        .retire_in(&mut runtime.session)
        .unwrap();
    assert_eq!(published_drops.load(Ordering::SeqCst), 1);
    assert_eq!(unrelated_drops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn checkpoint_waits_for_exact_boundary_and_survives_issuer_retirement() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let token = capture(&registry, &mut runtime, issuer, boundary("call"), None);
    let lease = registry.checkpoint(&token, SessionId(7)).unwrap();
    assert!(matches!(
        registry.checkpoint(&token, SessionId(8)),
        Err(CheckpointRefusal::WrongSession)
    ));
    assert_eq!(*lease.phase.borrow(), CheckpointPhase::Pending);
    assert!(
        !registry.retains_session(SessionId(7)),
        "pending publication keeps its existing admission semantics"
    );
    assert!(registry
        .settle_checkpoints(issuer, &boundary("other"), true)
        .is_empty());
    assert_eq!(*lease.phase.borrow(), CheckpointPhase::Pending);
    registry.settle_checkpoints(issuer, &boundary("call"), true);
    registry.retire_actor(issuer);
    lease.wait_published().await.unwrap();
    assert_eq!(
        registry.checkpoint(&token, SessionId(7)).unwrap().scope,
        lease.scope
    );
}

#[tokio::test]
async fn failed_checkpoint_refuses_delegation_and_restart_namespace() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let token = capture(&registry, &mut runtime, issuer, boundary("call"), None);
    let lease = registry.checkpoint(&token, SessionId(7)).unwrap();
    let cleanup = registry.settle_checkpoints(issuer, &boundary("call"), false);
    assert_eq!(cleanup.len(), 1);
    assert_eq!(cleanup[0].scope(), lease.scope);
    assert_eq!(
        lease.wait_published().await,
        Err(CheckpointRefusal::CaptureFailed)
    );
    assert!(matches!(
        registry.checkpoint(&token, SessionId(7)),
        Err(CheckpointRefusal::CaptureFailed)
    ));
    assert!(matches!(
        ActorAdmissionRegistry::new().checkpoint(&token, SessionId(7)),
        Err(CheckpointRefusal::ProcessRestartUnsupported)
    ));
}

#[tokio::test]
async fn delivered_checkpoint_survives_later_failure_of_its_workbench_boundary() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let delivered = capture(&registry, &mut runtime, issuer, boundary("call"), None);
    let incomplete = capture(&registry, &mut runtime, issuer, boundary("call"), None);
    let lease = registry.checkpoint(&delivered, SessionId(7)).unwrap();
    let incomplete_scope = registry
        .checkpoint(&incomplete, SessionId(7))
        .unwrap()
        .scope;
    registry
        .settle_checkpoint(&delivered, SessionId(7), true)
        .unwrap();
    lease.wait_published().await.unwrap();
    let cleanup = registry.settle_checkpoints(issuer, &boundary("call"), false);
    assert_eq!(cleanup.len(), 1);
    assert_eq!(cleanup[0].scope(), incomplete_scope);
    cleanup[0].retire_in(&mut runtime.session).unwrap();
    assert!(registry.checkpoint(&delivered, SessionId(7)).is_ok());
    assert_eq!(
        registry.checkpoint(&incomplete, SessionId(7)).err(),
        Some(CheckpointRefusal::CaptureFailed)
    );
    registry
        .release_checkpoint(&delivered, SessionId(7))
        .unwrap()
        .unwrap()
        .retire_in(&mut runtime.session)
        .unwrap();
    assert!(
        !registry.retains_session(SessionId(7)),
        "a metadata observer cannot retain the native capsule"
    );
    drop(lease);
    runtime.session.outstanding_custody();
    assert!(!registry.retains_session(SessionId(7)));
}

#[tokio::test]
async fn release_is_idempotent_and_revokes_pending_or_published_lease() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    for published in [false, true] {
        let token = capture(&registry, &mut runtime, issuer, boundary("call"), None);
        let lease = registry.checkpoint(&token, SessionId(7)).unwrap();
        if published {
            registry
                .settle_checkpoint(&token, SessionId(7), true)
                .unwrap();
        }
        assert_eq!(
            registry.release_checkpoint(&token, SessionId(8)),
            Err(CheckpointRefusal::WrongSession)
        );
        let cleanup = registry
            .release_checkpoint(&token, SessionId(7))
            .unwrap()
            .unwrap();
        assert_eq!(
            registry.release_checkpoint(&token, SessionId(7)),
            Ok(Some(cleanup.clone()))
        );
        cleanup.retire_in(&mut runtime.session).unwrap();
        cleanup.retire_in(&mut runtime.session).unwrap();
        assert_eq!(registry.release_checkpoint(&token, SessionId(7)), Ok(None));
        registry.settle_checkpoints(issuer, &boundary("call"), true);
        assert_eq!(
            lease.wait_published().await,
            if published {
                Ok(())
            } else {
                Err(CheckpointRefusal::ReleasedCheckpoint)
            }
        );
        assert!(matches!(
            registry.checkpoint(&token, SessionId(7)),
            Err(CheckpointRefusal::ReleasedCheckpoint)
        ));
        assert_eq!(
            ActorAdmissionRegistry::new().release_checkpoint(&token, SessionId(7)),
            Err(CheckpointRefusal::ProcessRestartUnsupported)
        );
    }
}

#[test]
fn failed_checkpoint_release_retains_scope_until_retry_is_confirmed() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    let token = capture(&registry, &mut runtime, issuer, boundary("call"), None);
    let cleanup = registry
        .settle_checkpoint(&token, SessionId(7), false)
        .unwrap()
        .unwrap();
    assert_eq!(
        registry.failed_checkpoint_cleanup(issuer),
        vec![cleanup.clone()]
    );
    assert_eq!(
        registry.release_checkpoint(&token, SessionId(7)),
        Ok(Some(cleanup.clone()))
    );
    assert!(registry.failed_checkpoint_cleanup(issuer).is_empty());
    assert_eq!(
        registry.pending_checkpoint_releases(SessionId(7)),
        vec![cleanup.clone()]
    );
    let claim = cleanup.try_claim().unwrap().unwrap();
    assert_eq!(
        claim.confirm(),
        Err(CheckpointCleanupError::MissingRetirementReceipt)
    );
    assert_eq!(
        registry.release_checkpoint(&token, SessionId(7)),
        Ok(Some(cleanup.clone()))
    );
    cleanup.retire_in(&mut runtime.session).unwrap();
    assert!(registry
        .pending_checkpoint_releases(SessionId(7))
        .is_empty());
    assert!(!registry.retains_session(SessionId(7)));
    assert_eq!(registry.release_checkpoint(&token, SessionId(7)), Ok(None));
}

#[test]
fn checkpoint_cleanup_refuses_foreign_owner_and_preserves_unwind_retry() {
    use crate::resident_workbench::ResidentActorWorkbenchError;
    use tidepool_runtime::session::ResidentError;
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let mut foreign = RuntimeCheckpointFixture::new(SessionId(7));
    let token = capture(
        &registry,
        &mut runtime,
        ActorRef::first(ActorId(1)),
        boundary("call"),
        None,
    );
    let cleanup = registry
        .release_checkpoint(&token, SessionId(7))
        .unwrap()
        .unwrap();
    assert!(matches!(
        cleanup.retire_in(&mut foreign.session),
        Err(ResidentActorWorkbenchError::Resident(
            ResidentError::CleanupOwnerMismatch
        ))
    ));
    assert!(runtime.session.compile_view_in(cleanup.scope()).is_some());
    assert_eq!(
        registry.pending_checkpoint_releases(SessionId(7)),
        vec![cleanup.clone()]
    );
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _claim = cleanup.try_claim().unwrap().unwrap();
        panic!("claimed checkpoint operation unwinds before retirement");
    }));
    assert!(unwind.is_err());
    assert_eq!(
        registry.pending_checkpoint_releases(SessionId(7)),
        vec![cleanup.clone()]
    );
    cleanup.retire_in(&mut runtime.session).unwrap();
    assert!(runtime.session.compile_view_in(cleanup.scope()).is_none());
}

#[test]
fn checkpoint_cleanup_receipt_survives_unwind_without_duplicate_retirement() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let token = capture(
        &registry,
        &mut runtime,
        ActorRef::first(ActorId(1)),
        boundary("call"),
        None,
    );
    let cleanup = registry
        .release_checkpoint(&token, SessionId(7))
        .unwrap()
        .unwrap();
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut claim = cleanup.try_claim().unwrap().unwrap();
        let stamp = claim.disposal_mut().owner_stamp().clone();
        runtime
            .session
            .with_cleanup_owner(SessionId(7), &stamp, |access| {
                let receipt = access
                    .retire_checkpoint_scope(claim.disposal_mut())
                    .unwrap();
                assert_eq!(receipt.scopes_retired, 1);
                panic!("physical retirement finished before registry acknowledgement");
            })
            .unwrap();
    }));
    assert!(unwind.is_err());
    assert_eq!(
        registry.pending_checkpoint_releases(SessionId(7)),
        vec![cleanup.clone()]
    );
    assert!(runtime.session.compile_view_in(cleanup.scope()).is_none());
    cleanup.retire_in(&mut runtime.session).unwrap();
    assert!(registry
        .pending_checkpoint_releases(SessionId(7))
        .is_empty());
}

#[test]
fn dead_checkpoint_scope_without_its_receipt_stays_unconfirmed() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let token = capture(
        &registry,
        &mut runtime,
        ActorRef::first(ActorId(1)),
        boundary("call"),
        None,
    );
    let cleanup = registry
        .release_checkpoint(&token, SessionId(7))
        .unwrap()
        .unwrap();
    runtime.session.retire_scope(cleanup.scope());
    assert!(cleanup.retire_in(&mut runtime.session).is_err());
    assert_eq!(
        registry.pending_checkpoint_releases(SessionId(7)),
        vec![cleanup.clone()]
    );
    let claim = cleanup.try_claim().unwrap().unwrap();
    assert_eq!(
        claim.confirm(),
        Err(CheckpointCleanupError::MissingRetirementReceipt)
    );
    assert!(registry.retains_session(SessionId(7)));
}

#[test]
fn checkpoint_token_parser_preserves_canonical_spelling_and_refusal_order() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let token = capture(
        &registry,
        &mut runtime,
        ActorRef::first(ActorId(1)),
        boundary("call"),
        None,
    );
    let emitted = token.to_string();
    assert_eq!(registry.parse_checkpoint_token(&emitted), Ok(token));
    assert_eq!(
        registry.parse_checkpoint_token("missing-separator"),
        Err(CheckpointRefusal::UnavailableCheckpoint)
    );
    assert_eq!(
        registry.parse_checkpoint_token(&format!("{}:not-a-uuid", registry.checkpoint_namespace)),
        Err(CheckpointRefusal::UnavailableCheckpoint)
    );
    assert_eq!(
        registry.parse_checkpoint_token("foreign:invalid"),
        Err(CheckpointRefusal::ProcessRestartUnsupported)
    );
    for local in [
        token.id.0.simple().to_string(),
        token.id.0.hyphenated().to_string().to_uppercase(),
        format!("{{{}}}", token.id.0),
    ] {
        if local != token.id.0.to_string() {
            assert_eq!(
                registry
                    .parse_checkpoint_token(&format!("{}:{local}", registry.checkpoint_namespace)),
                Err(CheckpointRefusal::UnavailableCheckpoint)
            );
        }
    }
    let unknown = format!("{}:{}", registry.checkpoint_namespace, uuid::Uuid::nil());
    let unknown = registry.parse_checkpoint_token(&unknown).unwrap();
    assert!(matches!(
        registry.checkpoint(&unknown, SessionId(8)),
        Err(CheckpointRefusal::UnavailableCheckpoint)
    ));
    assert!(matches!(
        registry.checkpoint(&token, SessionId(8)),
        Err(CheckpointRefusal::WrongSession)
    ));
    registry.release_checkpoint(&token, SessionId(7)).unwrap();
    assert!(matches!(
        registry.checkpoint(&token, SessionId(8)),
        Err(CheckpointRefusal::WrongSession)
    ));
    assert!(matches!(
        registry.checkpoint(&token, SessionId(7)),
        Err(CheckpointRefusal::ReleasedCheckpoint)
    ));
}

#[derive(Clone, Debug)]
enum RetirementOperation {
    Release {
        key: usize,
        wrong_session: bool,
    },
    Drain {
        key: usize,
        foreign_owner: bool,
        without_receipt: bool,
    },
}

struct RetirementFacts {
    token: CheckpointToken,
    session: SessionId,
    scope: ScopeId,
    failed: bool,
    published: bool,
    released: bool,
    confirmed: bool,
    request: Option<CheckpointCleanup>,
}

fn retirement_history(
    operations: &[RetirementOperation],
) -> Result<(), proptest::test_runner::TestCaseError> {
    use proptest::prelude::*;
    let registry = ActorAdmissionRegistry::new();
    let issuer = ActorRef::first(ActorId(1));
    let mut owners = [
        RuntimeCheckpointFixture::new(SessionId(7)),
        RuntimeCheckpointFixture::new(SessionId(8)),
    ];
    let mut foreign = [
        RuntimeCheckpointFixture::new(SessionId(7)),
        RuntimeCheckpointFixture::new(SessionId(8)),
    ];
    let mut facts = Vec::new();
    for key in 0..6 {
        let index = key / 3;
        let session = SessionId(7 + index as u64);
        let token = capture(
            &registry,
            &mut owners[index],
            issuer,
            boundary("history"),
            None,
        );
        let scope = registry.checkpoint(&token, session).unwrap().scope;
        let failed = key % 3 == 2;
        let request = if failed || key % 3 == 1 {
            registry
                .settle_checkpoint(&token, session, !failed)
                .unwrap()
        } else {
            None
        };
        facts.push(RetirementFacts {
            token,
            session,
            scope,
            failed,
            published: key % 3 == 1,
            released: false,
            confirmed: false,
            request,
        });
    }
    for operation in operations {
        let key = match operation {
            RetirementOperation::Release { key, .. } | RetirementOperation::Drain { key, .. } => {
                *key
            }
        };
        let fact = &mut facts[key];
        match operation {
            RetirementOperation::Release { wrong_session, .. } => {
                if *wrong_session {
                    prop_assert_eq!(
                        registry.release_checkpoint(&fact.token, SessionId(99)),
                        Err(CheckpointRefusal::WrongSession)
                    );
                } else {
                    let request = registry
                        .release_checkpoint(&fact.token, fact.session)
                        .unwrap();
                    prop_assert_eq!(
                        request.as_ref().map(CheckpointCleanup::scope),
                        (!fact.confirmed).then_some(fact.scope)
                    );
                    fact.released = true;
                    if request.is_some() {
                        fact.request = request;
                    }
                }
            }
            RetirementOperation::Drain {
                foreign_owner,
                without_receipt,
                ..
            } => {
                if let Some(request) = &fact.request {
                    if *without_receipt {
                        if let Some(claim) = request.try_claim().unwrap() {
                            prop_assert_eq!(
                                claim.confirm(),
                                Err(CheckpointCleanupError::MissingRetirementReceipt)
                            );
                        }
                    } else {
                        let index = (fact.session.0 - 7) as usize;
                        let owner = if *foreign_owner {
                            &mut foreign[index]
                        } else {
                            &mut owners[index]
                        };
                        let result = request.retire_in(&mut owner.session);
                        prop_assert_eq!(result.is_ok(), fact.confirmed || !*foreign_owner);
                        if result.is_ok() {
                            fact.confirmed = true;
                        }
                    }
                }
            }
        }
        for (index, session) in [SessionId(7), SessionId(8)].into_iter().enumerate() {
            let mut expected = facts
                .iter()
                .filter(|fact| fact.session == session && fact.released && !fact.confirmed)
                .map(|fact| fact.scope)
                .collect::<Vec<_>>();
            let mut actual = registry
                .pending_checkpoint_releases(session)
                .iter()
                .map(CheckpointCleanup::scope)
                .collect::<Vec<_>>();
            expected.sort();
            actual.sort();
            prop_assert_eq!(actual, expected, "operation={:?}", operation);
            prop_assert_eq!(
                registry.retains_session(session),
                facts.iter().any(|fact| fact.session == session
                    && if fact.released || fact.failed {
                        !fact.confirmed
                    } else {
                        fact.published
                    })
            );
            for fact in facts.iter().filter(|fact| fact.session == session) {
                prop_assert_eq!(
                    owners[index].session.compile_view_in(fact.scope).is_some(),
                    !fact.confirmed
                );
                let expected = if fact.released {
                    Some(CheckpointRefusal::ReleasedCheckpoint)
                } else if fact.failed {
                    Some(CheckpointRefusal::CaptureFailed)
                } else {
                    None
                };
                prop_assert_eq!(registry.checkpoint(&fact.token, session).err(), expected);
            }
        }
    }
    Ok(())
}

#[test]
fn retirement_history_covers_refusal_retry_and_duplicate_confirmation() {
    let mut operations = Vec::new();
    for key in 0..6 {
        operations.extend([
            RetirementOperation::Release {
                key,
                wrong_session: true,
            },
            RetirementOperation::Release {
                key,
                wrong_session: false,
            },
            RetirementOperation::Drain {
                key,
                foreign_owner: false,
                without_receipt: true,
            },
            RetirementOperation::Drain {
                key,
                foreign_owner: true,
                without_receipt: false,
            },
            RetirementOperation::Drain {
                key,
                foreign_owner: false,
                without_receipt: false,
            },
            RetirementOperation::Drain {
                key,
                foreign_owner: false,
                without_receipt: false,
            },
        ]);
    }
    retirement_history(&operations).unwrap();
}

fn retirement_operation() -> impl proptest::strategy::Strategy<Value = RetirementOperation> {
    use proptest::prelude::*;
    prop_oneof![
        (0usize..6, any::<bool>())
            .prop_map(|(key, wrong_session)| RetirementOperation::Release { key, wrong_session }),
        (0usize..6, any::<bool>(), any::<bool>()).prop_map(
            |(key, foreign_owner, without_receipt)| RetirementOperation::Drain {
                key,
                foreign_owner,
                without_receipt
            }
        ),
    ]
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 64, ..proptest::test_runner::Config::default() })]
    #[test]
    fn checkpoint_retirement_histories_preserve_exact_pending_obligations(
        operations in proptest::collection::vec(retirement_operation(), 0..96)
    ) {
        retirement_history(&operations)?;
    }
}

#[tokio::test]
async fn cancelled_capture_waiter_leaves_pending_disposal_in_its_registry_owner() {
    cancelled_native_capture(false).await;
}

#[tokio::test]
async fn cancelled_capture_after_issuer_cutoff_drains_its_late_disposal() {
    cancelled_native_capture(true).await;
}

async fn cancelled_native_capture(close_before_capture: bool) {
    crate::resident_workbench::with_test_compiler_owner(move |client| async move {
        use crate::resident_workbench::{ActorWorkbenchSource, ResidentActorRunner};
        use tidepool_runtime::session::registry::SlotKind;
        let registry = ActorAdmissionRegistry::new();
        let runtime = RuntimeCheckpointFixture::new(SessionId(7));
        let machines = Arc::new(crate::resident_workbench::ActorMachineRegistry::new());
        machines.insert_idle(runtime.id, Box::new(runtime.session));
        let runner = ResidentActorRunner::new(
            machines.clone(),
            ActorWorkbenchSource::new("", Vec::new()).bind_preparation(client),
        );
        let issuer = ActorRef::first(ActorId(1));
        let context = crate::ActorDescriptor::new(
            "cancelled capture",
            crate::ActorPlacement {
                session: runtime.id,
                lexical_scope: ScopeId::ROOT,
                resource_scope: tidepool_codegen::suspension::RealmId::fresh(),
            },
        )
        .session_context(issuer);
        // The real registry lock delays insertion after the native capture owns
        // the machine. Dropping the async observer must not discard its A/B pair.
        if close_before_capture {
            registry.fail_issuer_checkpoints(issuer);
            assert!(registry.failed_checkpoint_cleanup(issuer).is_empty(), "shutdown sweep precedes the native insert");
        }
        let state = registry.state.lock();
        let mut capture = Box::pin(runner.capture_checkpoint(
            context,
            registry.clone(),
            CheckpointCaptureMetadata {
                session: runtime.id,
                name: "cancelled capture".into(),
                issuer,
                issuer_capabilities: crate::ActorCapabilities::default(),
                issuer_model: None,
                issuer_reasoning: None,
                issuer_source_layer: crate::CheckpointSourceLayer::default(),
                boundary: boundary("cancelled"),
                issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
            },
        ));
        assert!(futures_util::poll!(&mut capture).is_pending());
        assert_eq!(machines.kind(runtime.id), Some(SlotKind::Running));
        drop(capture);
        drop(state);
        let token = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let token = registry.state.lock().checkpoints.keys().next().copied();
                if let Some(token) = token {
                    if machines.kind(runtime.id) == Some(SlotKind::Idle) {
                        break token;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("native capture registers even when its async result is lost");
        assert!(
            !registry.retains_session(runtime.id),
            "pending publication remains distinct from published retention"
        );
        registry.fail_issuer_checkpoints(issuer);
        let cleanup = registry.failed_checkpoint_cleanup(issuer);
        assert_eq!(cleanup.len(), 1);
        assert_eq!(
            registry.checkpoint(&token, runtime.id).err(),
            Some(CheckpointRefusal::CaptureFailed)
        );
        runner.retire_checkpoint_cleanup(cleanup).await.unwrap();
        assert!(!registry.retains_session(runtime.id), "pending publication is distinct from published retention; late rejected capture has already drained");
        if close_before_capture {
            assert_eq!(registry.checkpoint(&token, runtime.id).err(), Some(CheckpointRefusal::CaptureFailed));
            assert!(registry.failed_checkpoint_cleanup(issuer).is_empty(), "late native owner confirms its own disposal without the lost observer");
            let scope = registry.state.lock().checkpoints[&token].cleanup.scope();
            let mut checkout = machines.checkout_run(runtime.id).unwrap();
            assert!(checkout.machine().compile_view_in(scope).is_none(), "A was physically disposed before this observation checkout");
            checkout.restore_suspended(Vec::new());
        } else {
            registry.fail_issuer_checkpoints(issuer);
            let cleanup = registry.failed_checkpoint_cleanup(issuer);
            assert_eq!(cleanup.len(), 1);
            assert_eq!(registry.checkpoint(&token, runtime.id).err(), Some(CheckpointRefusal::CaptureFailed));
            runner.retire_checkpoint_cleanup(cleanup).await.unwrap();
            assert!(!registry.retains_session(runtime.id));
        }
    })
    .await;
}

#[test]
fn late_capture_refusal_retains_disposal_until_its_exact_owner_drains() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let mut foreign = RuntimeCheckpointFixture::new(SessionId(7));
    let issuer = ActorRef::first(ActorId(1));
    registry.fail_issuer_checkpoints(issuer);
    let captured = runtime
        .session
        .capture_checkpoint_scope(ScopeId::ROOT)
        .unwrap();
    let scope = captured.captured_scope();
    let rejected = registry
        .capture_checkpoint(CheckpointCapture {
            metadata: CheckpointCaptureMetadata {
                session: runtime.id,
                name: "late".into(),
                issuer,
                issuer_capabilities: crate::ActorCapabilities::default(),
                issuer_model: None,
                issuer_reasoning: None,
                issuer_source_layer: crate::CheckpointSourceLayer::default(),
                boundary: boundary("late"),
                issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
            },
            host_attachment: None,
            captured,
        })
        .unwrap_err();
    assert!(registry.retains_session(runtime.id));
    assert!(matches!(
        rejected.cleanup.retire_in(&mut foreign.session),
        Err(
            crate::resident_workbench::ResidentActorWorkbenchError::Resident(
                tidepool_runtime::session::ResidentError::CleanupOwnerMismatch
            )
        )
    ));
    assert_eq!(
        registry.failed_checkpoint_cleanup(issuer),
        vec![rejected.cleanup.clone()]
    );
    assert!(runtime.session.compile_view_in(scope).is_some());
    rejected.cleanup.retire_in(&mut runtime.session).unwrap();
    assert!(runtime.session.compile_view_in(scope).is_none());
    assert!(registry.failed_checkpoint_cleanup(issuer).is_empty());
    assert!(!registry.retains_session(runtime.id));
}
