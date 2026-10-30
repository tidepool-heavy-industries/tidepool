use super::*;
use crate::request::{RequestId, ResponseFailure};
use crate::{ActorExitKind, ActorId, ActorRef, ActorTerminal, Incarnation, RetainedActorExit};
use std::task::Poll;
use std::time::Duration;

struct Fixture {
    registry: Arc<RequestRegistry>,
    owner: ActorRef,
    target: ActorRef,
    request: RequestId,
    watch: WatchId,
    control: Arc<crate::WorkbenchExecutionControl>,
    retirement: RetainedActorExit,
}

impl Fixture {
    fn new() -> Self {
        Self::build(false, true, false)
    }

    fn new_native() -> Self {
        Self::with_native_watch(false, true)
    }

    fn with_native_watch(transient: bool, notify_owner: bool) -> Self {
        Self::build(transient, notify_owner, true)
    }

    fn build(transient: bool, notify_owner: bool, native: bool) -> Self {
        let registry = Arc::new(RequestRegistry::default());
        let owner = ActorRef::first(ActorId(41));
        let target = ActorRef::first(ActorId(42));
        let request = if native {
            registry.reserve_native_labeled_with_reporting(
                owner,
                target,
                "request".into(),
                notify_owner,
            )
        } else {
            registry.reserve_labeled_with_reporting(owner, target, "request".into(), notify_owner)
        };
        registry.mark_queued(owner, target, request).unwrap();
        registry.present(target, request).unwrap();
        let watch = if transient {
            registry
                .register_transient_watch(
                    owner,
                    crate::request::readiness::Plan::checked(
                        vec![crate::request::readiness::Node::Leaf(
                            crate::request::ReadinessDependency::Request(
                                request,
                                crate::request::WatchRequirement::Response {
                                    allow_failure: false,
                                },
                            ),
                        )],
                        0,
                    )
                    .unwrap(),
                )
                .unwrap()
        } else {
            let (watch, notices) = registry.register_watch(owner, vec![request]).unwrap();
            assert!(notices.is_empty());
            watch
        };
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        Self {
            registry,
            owner,
            target,
            request,
            watch,
            control,
            retirement: RetainedActorExit::new(),
        }
    }

    fn complete(&self) {
        let claim = self
            .registry
            .begin_reply(self.target, self.request)
            .unwrap();
        crate::request::test_support::complete_reply(&self.registry, claim, None);
    }

    async fn wait(&self) -> WatchWaitEvent {
        tokio::time::timeout(
            Duration::from_secs(2),
            wait_watch_event(
                &self.registry,
                self.owner,
                self.watch,
                &self.control,
                &self.retirement,
            ),
        )
        .await
        .expect("watch selector must observe the retained transition")
    }
}

#[tokio::test]
async fn either_finishes_with_one_request_and_all_waits_for_both() {
    for any_of in [false, true] {
        let fixture = Fixture::new_native();
        let unrelated = ActorRef::first(ActorId(43));
        let request = fixture.registry.reserve_native(fixture.owner, unrelated);
        fixture
            .registry
            .mark_queued(fixture.owner, unrelated, request)
            .unwrap();
        fixture.registry.present(unrelated, request).unwrap();
        let requirement = crate::request::WatchRequirement::Response {
            allow_failure: false,
        };
        use crate::request::readiness::{Node, Plan};
        let dependencies = Plan::checked(
            vec![
                Node::Leaf(crate::request::ReadinessDependency::Request(
                    fixture.request,
                    requirement,
                )),
                Node::Leaf(crate::request::ReadinessDependency::Request(
                    request,
                    requirement,
                )),
                if any_of {
                    Node::Either(0, 1)
                } else {
                    Node::All(0, 1)
                },
            ],
            2,
        )
        .unwrap();
        let watch = fixture
            .registry
            .register_transient_watch(fixture.owner, dependencies)
            .unwrap();
        let mut waiting = Box::pin(wait_watch_event(
            &fixture.registry,
            fixture.owner,
            watch,
            &fixture.control,
            &fixture.retirement,
        ));
        if any_of {
            assert!(matches!(futures_util::poll!(&mut waiting), Poll::Pending));
            let claim = fixture.registry.begin_reply(unrelated, request).unwrap();
            crate::request::test_support::complete_reply(&fixture.registry, claim, None);
            assert!(matches!(
                waiting.await,
                WatchWaitEvent::Resume(Ok(WatchObservation::Ready(_)))
            ));
        } else {
            assert!(matches!(futures_util::poll!(&mut waiting), Poll::Pending));
            let claim = fixture.registry.begin_reply(unrelated, request).unwrap();
            crate::request::test_support::complete_reply(&fixture.registry, claim, None);
            assert!(matches!(futures_util::poll!(&mut waiting), Poll::Pending));
            fixture.complete();
            assert!(matches!(
                waiting.await,
                WatchWaitEvent::Resume(Ok(WatchObservation::Ready(_)))
            ));
        }
    }
}

#[tokio::test]
async fn settlement_before_or_after_subscription_claims_the_original_control() {
    for subscribe_first in [false, true] {
        let fixture = Fixture::new_native();
        if !subscribe_first {
            fixture.complete();
        }
        let mut wait = Box::pin(fixture.wait());
        if subscribe_first {
            assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
            fixture.complete();
        }
        assert!(matches!(
            wait.await,
            WatchWaitEvent::Resume(Ok(WatchObservation::Ready(_)))
        ));
        assert!(
            !fixture.control.claim_expiry(),
            "the original control is claimed only once"
        );
        assert!(
            fixture.control.request_cancellation(),
            "readiness does not settle the still-active invocation"
        );
        assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));
    }
}

#[tokio::test]
async fn unavailable_observation_keeps_its_exact_request_and_failure() {
    let fixture = Fixture::new();
    let mut wait = Box::pin(fixture.wait());
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    fixture
        .registry
        .abandon_response(fixture.owner, fixture.request)
        .unwrap();
    assert!(matches!(
        wait.await,
        WatchWaitEvent::Resume(Ok(WatchObservation::Unavailable { request, failure: ResponseFailure::Abandoned }))
            if request == fixture.request
    ));
}

#[tokio::test]
async fn cancellation_does_not_acknowledge_cleanup_or_cancel_the_target_request() {
    let fixture = Fixture::new_native();
    let mut wait = Box::pin(fixture.wait());
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    assert!(fixture.control.request_cancellation());
    assert!(matches!(wait.await, WatchWaitEvent::Cancelled));
    assert!(
        fixture.control.cancellation_requested(),
        "only consumed native abort may acknowledge cancellation"
    );
    assert!(matches!(
        fixture.registry.observe_watch(fixture.owner, fixture.watch),
        Ok(WatchObservation::Pending(_))
    ));
    fixture.complete();
    assert!(matches!(
        fixture.registry.observe_watch(fixture.owner, fixture.watch),
        Ok(WatchObservation::Ready(_))
    ));
}

#[tokio::test]
async fn cancellation_before_ready_never_resumes_even_when_both_wakes_are_ready() {
    let fixture = Fixture::new_native();
    assert!(fixture.control.request_cancellation());
    fixture.complete();
    assert!(matches!(fixture.wait().await, WatchWaitEvent::Cancelled));
    assert!(fixture.control.cancellation_requested());
    assert!(matches!(
        fixture.registry.observe_watch(fixture.owner, fixture.watch),
        Ok(WatchObservation::Ready(_))
    ));
}

#[tokio::test]
async fn prior_retirement_wins_when_watch_settlement_is_also_ready() {
    let fixture = Fixture::new_native();
    let terminal = ActorTerminal {
        kind: ActorExitKind::Cancelled,
        summary: "owner retirement before ready watch".into(),
        diagnostic: None,
    };
    fixture.retirement.request_shutdown(terminal.clone());
    fixture.complete();
    assert!(
        matches!(fixture.wait().await, WatchWaitEvent::Retired(observed) if observed == terminal)
    );
    assert!(!fixture.control.cancellation_requested());
    assert!(matches!(
        fixture.registry.observe_watch(fixture.owner, fixture.watch),
        Ok(WatchObservation::Ready(_))
    ));
}

#[tokio::test]
async fn issued_sibling_retirement_beats_ready_watch_in_both_cleanup_orders() {
    for target_first in [true, false] {
        let fixture = crate::resident_actor::invocation_work::tests::Fixture::start().await;
        let target = fixture.spawn_request_child().await;
        let waiting = fixture.spawn_request_child().await;
        let registry = &fixture.environment.requests;
        let owner = waiting.identity();
        let request = registry.reserve_labeled_with_reporting(
            owner,
            target.identity(),
            "watched sibling".into(),
            false,
        );
        registry
            .mark_queued(owner, target.identity(), request)
            .unwrap();
        registry.present(target.identity(), request).unwrap();
        let (watch, notices) = registry
            .register_watch_labeled(owner, "sibling settlement".into(), vec![(request, true)])
            .unwrap();
        assert!(notices.is_empty());
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let mut wait = Box::pin(wait_watch_event(
            registry,
            owner,
            watch,
            &control,
            waiting.terminal(),
        ));
        assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
        let terminal = ActorTerminal::new(ActorExitKind::Cancelled, "selected sibling retirement");
        let selected = if target_first {
            vec![target.clone(), waiting.clone()]
        } else {
            vec![waiting.clone(), target.clone()]
        };
        let batch = crate::kernel::RetirementBatch::issue(
            selected
                .into_iter()
                .map(|child| (child, terminal.clone()))
                .collect(),
        )
        .await;
        assert_eq!(
            target.terminal().requested_shutdown(),
            Some(terminal.clone())
        );
        assert_eq!(
            waiting.terminal().requested_shutdown(),
            Some(terminal.clone())
        );
        assert!(target.terminal().get().is_none());
        assert!(waiting.terminal().get().is_none());
        assert!(target.terminal().cleanup().is_none());
        assert!(waiting.terminal().cleanup().is_none());
        let mut children = batch.into_actors().into_iter();
        let (first, intent) = children.next().unwrap();
        let shutdown =
            tokio::time::timeout(Duration::from_secs(2), first.shutdown_with_cleanup(intent))
                .await
                .expect("responsive sibling must run its actual shutdown hook")
                .unwrap();
        assert!(shutdown.cleanup.is_confirmed());
        assert_eq!(shutdown.terminal, terminal);
        // The actual actor_stopped hook, rather than an injected reply or exit,
        // made the parked watch ready before it is polled again.
        assert!(matches!(
            registry.observe_watch(owner, watch),
            Ok(WatchObservation::Ready(_))
        ));
        let event = tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap();
        assert!(matches!(event, WatchWaitEvent::Retired(observed) if observed == terminal));
        assert!(!control.cancellation_requested());
        assert!(
            control.claim_expiry(),
            "retirement must not claim ready native work"
        );
        for (child, intent) in children {
            let shutdown =
                tokio::time::timeout(Duration::from_secs(2), child.shutdown_with_cleanup(intent))
                    .await
                    .unwrap()
                    .unwrap();
            assert!(shutdown.cleanup.is_confirmed());
            assert_eq!(shutdown.terminal, terminal);
        }
        assert!(target.terminal().cleanup().unwrap().is_confirmed());
        assert!(waiting.terminal().cleanup().unwrap().is_confirmed());
        fixture.finish().await;
    }
}

#[tokio::test]
async fn retirement_preserves_the_owner_terminal_without_claiming_or_acknowledging() {
    let fixture = Fixture::new();
    let retirement = RetainedActorExit::new();
    let mut wait = Box::pin(wait_watch_event(
        &fixture.registry,
        fixture.owner,
        fixture.watch,
        &fixture.control,
        &retirement,
    ));
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    let terminal = ActorTerminal {
        kind: ActorExitKind::Cancelled,
        summary: "exact owning retirement".into(),
        diagnostic: None,
    };
    retirement.request_shutdown(terminal.clone());
    let event = tokio::time::timeout(Duration::from_secs(2), wait)
        .await
        .unwrap();
    assert!(matches!(event, WatchWaitEvent::Retired(observed) if observed == terminal));
    assert!(!fixture.control.cancellation_requested());
    assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));
}

#[tokio::test]
async fn dropping_the_wait_preserves_watch_and_later_target_settlement() {
    let fixture = Fixture::new_native();
    let mut wait = Box::pin(fixture.wait());
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    drop(wait);
    assert!(!fixture.control.cancellation_requested());
    assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));
    fixture.complete();
    assert!(matches!(
        fixture.wait().await,
        WatchWaitEvent::Resume(Ok(WatchObservation::Ready(_)))
    ));
    let weak = Arc::downgrade(&fixture.registry);
    drop(fixture);
    assert!(
        weak.upgrade().is_none(),
        "dropped subscription creates no independent registry owner"
    );
}

#[tokio::test]
async fn stale_watch_and_replacement_incarnation_remain_typed_refusals() {
    let fixture = Fixture::new_native();
    let replacement = ActorRef {
        id: fixture.owner.id,
        incarnation: Incarnation(fixture.owner.incarnation.0 + 1),
    };
    let replacement_control = crate::WorkbenchExecutionControl::untracked();
    replacement_control.arm_sleep();
    let refused = wait_watch_event(
        &fixture.registry,
        replacement,
        fixture.watch,
        &replacement_control,
        &fixture.retirement,
    )
    .await;
    assert!(matches!(
        refused,
        WatchWaitEvent::Resume(Err(ReplyError::WrongIncarnation))
    ));
    assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));

    let mut wait = Box::pin(fixture.wait());
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    fixture.complete();
    fixture
        .registry
        .forget_terminal_actor_metadata(fixture.owner)
        .unwrap();
    assert!(matches!(
        wait.await,
        WatchWaitEvent::Resume(Err(ReplyError::Stale))
    ));
}

#[tokio::test]
async fn dropping_a_direct_wait_releases_only_its_subscription() {
    let fixture = Fixture::new_native();
    let transient = fixture
        .registry
        .register_transient_watch(
            fixture.owner,
            crate::request::test_readiness_groups(vec![vec![(
                fixture.request,
                crate::request::WatchRequirement::Response {
                    allow_failure: false,
                },
            )]]),
        )
        .unwrap();
    let lease = TransientWatchLease::new(&fixture.registry, fixture.owner, transient);
    let mut waiting = Box::pin(fixture.registry.await_watch(fixture.owner, transient));
    assert!(matches!(futures_util::poll!(&mut waiting), Poll::Pending));
    drop(lease);
    assert!(matches!(waiting.await, Err(ReplyError::Stale)));
    assert!(!fixture.registry.retains_watch(fixture.owner, transient));
    assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));
    fixture.complete();
    assert!(matches!(
        fixture.registry.observe_watch(fixture.owner, fixture.watch),
        Ok(WatchObservation::Ready(_))
    ));
}

#[tokio::test]
async fn direct_readiness_wakes_without_a_named_watch_notice_and_preserves_typed_failure() {
    let registry = Arc::new(RequestRegistry::default());
    let owner = ActorRef::first(ActorId(81));
    let target = ActorRef::first(ActorId(82));
    let request = registry.reserve(owner, target);
    registry.mark_queued(owner, target, request).unwrap();
    registry.present(target, request).unwrap();
    let watch = registry
        .register_transient_watch(
            owner,
            crate::request::test_readiness_groups(vec![vec![(
                request,
                crate::request::WatchRequirement::Response {
                    allow_failure: false,
                },
            )]]),
        )
        .unwrap();
    let control = crate::WorkbenchExecutionControl::untracked();
    control.arm_sleep();
    let retirement = RetainedActorExit::new();
    let mut waiting = Box::pin(wait_watch_event(
        &registry,
        owner,
        watch,
        &control,
        &retirement,
    ));
    assert!(matches!(futures_util::poll!(&mut waiting), Poll::Pending));
    let (_, notices) = registry.abandon_response(owner, request).unwrap();
    assert!(notices.is_empty());
    assert!(matches!(waiting.await,
        WatchWaitEvent::Resume(Ok(WatchObservation::Unavailable {
            request: observed, failure: ResponseFailure::Abandoned,
        })) if observed == request));
    registry.release_transient_watch(owner, watch).unwrap();
    assert_eq!(
        registry.release_transient_watch(owner, watch),
        Err(ReplyError::Stale)
    );
}

#[test]
fn transient_release_checks_exact_owner_and_never_removes_named_watch() {
    let fixture = Fixture::new();
    let transient = fixture
        .registry
        .register_transient_watch(fixture.owner, crate::request::test_readiness_groups(vec![]))
        .unwrap();
    let replacement = ActorRef {
        id: fixture.owner.id,
        incarnation: Incarnation(fixture.owner.incarnation.0 + 1),
    };
    assert_eq!(
        fixture
            .registry
            .release_transient_watch(replacement, transient),
        Err(ReplyError::WrongIncarnation)
    );
    assert_eq!(
        fixture
            .registry
            .release_transient_watch(fixture.owner, fixture.watch),
        Err(ReplyError::Unauthorized)
    );
    assert!(fixture.registry.retains_watch(fixture.owner, fixture.watch));
    fixture
        .registry
        .release_transient_watch(fixture.owner, transient)
        .unwrap();
}

#[tokio::test]
async fn direct_wait_success_and_cancellation_preserve_independent_owner_notice() {
    for complete_first in [false, true] {
        for cancelled in [false, true] {
            let fixture = Fixture::with_native_watch(true, true);
            let lease = TransientWatchLease::new(&fixture.registry, fixture.owner, fixture.watch);
            if complete_first {
                fixture.complete();
            }
            if cancelled {
                assert!(fixture.control.request_cancellation());
            }
            if !complete_first {
                fixture.complete();
            }
            let result = fixture.wait().await;
            if cancelled {
                assert!(matches!(result, WatchWaitEvent::Cancelled));
            } else {
                assert!(matches!(
                    result,
                    WatchWaitEvent::Resume(Ok(WatchObservation::Ready(_)))
                ));
            }
            drop(lease);
            let notices = fixture.registry.take_settlement_notifications();
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].request, fixture.request);
            assert!(fixture.registry.take_settlement_notifications().is_empty());
        }
    }
}

#[tokio::test]
async fn overlapping_waits_and_named_watch_do_not_take_over_owner_notice() {
    let fixture = Fixture::with_native_watch(true, true);
    let second = fixture
        .registry
        .register_transient_watch(
            fixture.owner,
            crate::request::test_readiness_groups(vec![vec![(
                fixture.request,
                crate::request::WatchRequirement::Response {
                    allow_failure: false,
                },
            )]]),
        )
        .unwrap();
    let (named, _) = fixture
        .registry
        .register_watch(fixture.owner, vec![fixture.request])
        .unwrap();
    fixture.complete();
    fixture
        .registry
        .observe_watch(fixture.owner, named)
        .unwrap();
    fixture
        .registry
        .release_transient_watch(fixture.owner, fixture.watch)
        .unwrap();
    fixture
        .registry
        .release_transient_watch(fixture.owner, second)
        .unwrap();
    let notices = fixture.registry.take_settlement_notifications();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].request, fixture.request);
    let offer = fixture.registry.next_model_notice_delivery().unwrap();
    assert!(matches!(offer.notice(), crate::ModelNotice::Watch(notice) if notice.watch == named));

    let silent = Fixture::with_native_watch(true, false);
    silent.complete();
    silent
        .registry
        .release_transient_watch(silent.owner, silent.watch)
        .unwrap();
    assert!(silent.registry.next_model_notice_delivery().is_none());
}

fn queue_command_notice(
    registry: &Arc<RequestRegistry>,
    owner: ActorRef,
    job: &str,
    notify_owner: bool,
) -> RequestId {
    let request = registry.reserve_command_settlement(owner, job.into(), notify_owner);
    registry.settle_command(
        request,
        format!("{job}: exit 0"),
        Some("revision".into()),
        crate::request::test_support::command_completion(job),
    );
    request
}

fn channel_filler(owner: ActorRef) -> LocalResidentDeployment {
    LocalResidentDeployment::Retired {
        actor: owner,
        terminal: ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "fill deployment channel".into(),
            diagnostic: None,
        },
    }
}

fn settlement_offer(event: LocalResidentDeployment) -> crate::ModelNoticeDelivery {
    let LocalResidentDeployment::ModelNotice(delivery) = event else {
        panic!("expected model notice offer")
    };
    assert!(matches!(
        delivery.notice(),
        crate::ModelNotice::Settlement(_)
    ));
    delivery
}

#[tokio::test]
async fn cancelled_full_channel_publisher_retains_one_offer_until_inbox_acceptance() {
    let registry = Arc::new(RequestRegistry::default());
    let owner = ActorRef::first(ActorId(92));
    let request = queue_command_notice(&registry, owner, "retained-job", true);
    let (deployments, mut receive) = mpsc::channel(1);
    deployments.try_send(channel_filler(owner)).unwrap();
    let mut publication = Box::pin(publish_request_notifications(&registry, &deployments));
    assert!(matches!(
        futures_util::poll!(&mut publication),
        Poll::Pending
    ));
    drop(publication);
    assert!(registry.has_pending_model_notices());
    assert!(matches!(
        receive.recv().await,
        Some(LocalResidentDeployment::Retired { .. })
    ));
    tokio::time::timeout(
        Duration::from_secs(2),
        publish_request_notifications(&registry, &deployments),
    )
    .await
    .unwrap();
    let delivery = settlement_offer(receive.recv().await.unwrap());
    assert!(
        matches!(delivery.notice(), crate::ModelNotice::Settlement(notice)
        if notice.request == request && notice.command_job.as_deref() == Some("retained-job"))
    );
    assert_eq!(delivery.outcome(), crate::ModelNoticeOutcome::Offered);
    assert!(registry.next_model_notice_delivery().is_none());
    delivery
        .admit_to_inbox("exact-inbox".into(), || Ok(1))
        .unwrap();
    assert!(matches!(
        delivery.outcome(),
        crate::ModelNoticeOutcome::Accepted(_)
    ));
    assert!(registry.next_model_notice_delivery().is_none());
    assert!(receive.try_recv().is_err());
    queue_command_notice(&registry, owner, "silent-job", false);
    deployments.try_send(channel_filler(owner)).unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        publish_request_notifications(&registry, &deployments),
    )
    .await
    .unwrap();
    assert!(matches!(
        receive.try_recv(),
        Ok(LocalResidentDeployment::Retired { .. })
    ));
    assert!(receive.try_recv().is_err());
}

#[tokio::test]
async fn concurrent_publishers_offer_each_subscription_once_under_backpressure() {
    let registry = Arc::new(RequestRegistry::default());
    let owner = ActorRef::first(ActorId(93));
    let first = queue_command_notice(&registry, owner, "first-job", true);
    let second = queue_command_notice(&registry, owner, "second-job", true);
    let (deployments, mut receive) = mpsc::channel(1);
    deployments.try_send(channel_filler(owner)).unwrap();
    let first_publish = publish_request_notifications(&registry, &deployments);
    let second_publish = publish_request_notifications(&registry, &deployments);
    let drain = async {
        assert!(matches!(
            receive.recv().await,
            Some(LocalResidentDeployment::Retired { .. })
        ));
        (
            settlement_offer(receive.recv().await.unwrap()),
            settlement_offer(receive.recv().await.unwrap()),
        )
    };
    let (_, _, (left, right)) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(first_publish, second_publish, drain)
    })
    .await
    .unwrap();
    assert!(
        matches!(left.notice(), crate::ModelNotice::Settlement(notice) if notice.request == first)
    );
    assert!(
        matches!(right.notice(), crate::ModelNotice::Settlement(notice) if notice.request == second)
    );
    assert_ne!(left.key(), right.key());
    left.admit_to_inbox("inbox".into(), || Ok(1)).unwrap();
    right.admit_to_inbox("inbox".into(), || Ok(2)).unwrap();
    assert!(receive.try_recv().is_err());
    assert!(registry.next_model_notice_delivery().is_none());
}

#[tokio::test]
async fn closed_channel_preserves_pending_notice_and_dropped_offer_is_unconfirmed() {
    let registry = Arc::new(RequestRegistry::default());
    let owner = ActorRef::first(ActorId(94));
    queue_command_notice(&registry, owner, "retained-job", true);
    let (closed, receive) = mpsc::channel(1);
    drop(receive);
    publish_request_notifications(&registry, &closed).await;
    assert!(registry.has_pending_model_notices());
    let (deployments, mut receive) = mpsc::channel(1);
    publish_request_notifications(&registry, &deployments).await;
    let delivery = settlement_offer(receive.recv().await.unwrap());
    drop(delivery);
    assert!(registry.next_model_notice_delivery().is_none());
    assert!(receive.try_recv().is_err());
}

#[tokio::test]
async fn an_unselected_wake_without_cancellation_does_not_invent_a_cause() {
    let fixture = Fixture::new_native();
    assert!(fixture.control.claim_expiry());
    fixture.complete();
    assert!(matches!(
        fixture.wait().await,
        WatchWaitEvent::UnselectedWake
    ));
    assert_eq!(fixture.control.cancellation_cause(), None);
    assert!(!fixture
        .control
        .native_cancel()
        .load(std::sync::atomic::Ordering::Acquire));
}
