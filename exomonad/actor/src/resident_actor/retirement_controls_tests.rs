//! Ordinary terminal delivery and cancellation cleanup retain exact ownership.
use super::source_slots_tests::{Behavior, Fixture};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tidepool_bridge_effects::{
    WtBranchName, WtGitOid, WtWorktreeHandle, WtWorktreeId, WtWorktreeReceipt,
};

#[derive(Default)]
struct WorkspaceObservation {
    binding_owner: Mutex<Option<ActorRef>>,
    terminals: Mutex<Vec<(ActorRef, ActorTerminal)>>,
    settlements: Mutex<Vec<(ActorRef, bool)>>,
    terminal_notifications: AtomicUsize,
}

struct ObservedWorkspaceCustody {
    actor: ActorRef,
    observation: Arc<WorkspaceObservation>,
    terminal: Mutex<Option<ActorTerminal>>,
}

impl crate::WorkspaceCustody for ObservedWorkspaceCustody {
    fn actor_stopped(&self, terminal: &ActorTerminal) {
        self.observation
            .terminal_notifications
            .fetch_add(1, Ordering::Relaxed);
        let mut observed = self.terminal.lock();
        if observed.is_none() {
            *observed = Some(terminal.clone());
            self.observation
                .terminals
                .lock()
                .push((self.actor, terminal.clone()));
        }
    }

    fn process_may_exist(&self) {
        panic!("terminal workspace fixture has no native process");
    }
}

impl Drop for ObservedWorkspaceCustody {
    fn drop(&mut self) {
        let mut owner = self.observation.binding_owner.lock();
        if *owner == Some(self.actor) {
            let completed = self
                .terminal
                .lock()
                .as_ref()
                .is_some_and(|terminal| terminal.kind == ActorExitKind::Completed);
            self.observation
                .settlements
                .lock()
                .push((self.actor, completed));
            *owner = None;
        }
    }
}

async fn issue_workspace(
    behavior: &mut Behavior,
    actor: ActorRef,
    exit: crate::RetainedActorExit,
    project_existing_exit: bool,
) -> Arc<WorkspaceObservation> {
    let observation = Arc::new(WorkspaceObservation {
        ..Default::default()
    });
    behavior.worktree_custody.bind_exit(actor, exit.clone());
    if let Some(terminal) = project_existing_exit.then(|| exit.get()).flatten() {
        behavior.worktree_custody.observe_terminal(actor, &terminal);
    }
    let installed = observation.clone();
    behavior.prepared_workspace = Some(crate::PreparedWorkspaceAttachment::new(
        WtWorktreeHandle {
            handle_receipt: WtWorktreeReceipt {
                tree_id: WtWorktreeId {
                    raw: "terminal-workspace".into(),
                },
                cwd: "/fixture-terminal-workspace".into(),
                branch: Some(WtBranchName {
                    raw: "terminal-owner".into(),
                }),
                source_head: WtGitOid {
                    raw: "0123456789012345678901234567890123456789".into(),
                },
                snapshot_ref: None,
                created_at: 0,
            },
        },
        move |owner| {
            *installed.binding_owner.lock() = Some(owner);
            Ok(Arc::new(ObservedWorkspaceCustody {
                actor: owner,
                observation: installed.clone(),
                terminal: Mutex::new(None),
            }))
        },
    ));
    behavior
        .install_prepared_workspace(actor)
        .await
        .expect("issued workspace uses ordinary resident installation owner");
    observation
}

#[tokio::test]
async fn late_workspace_install_observes_retained_exact_terminal() {
    let fixture = Fixture::compile();
    for project_before_install in [false, true] {
        let (mut behavior, owner) = fixture.behavior().await;
        let actor = owner.actor.identity();
        owner.actor.address().get_cell().kill();
        owner
            .actor
            .address()
            .get_cell()
            .wait(Some(std::time::Duration::from_secs(5)))
            .await
            .unwrap();
        let exact = owner.kernel.retained_exit().get().unwrap();
        assert_eq!(exact.kind, ActorExitKind::Failed);
        let observation = issue_workspace(
            &mut behavior,
            actor,
            owner.kernel.retained_exit(),
            project_before_install,
        )
        .await;
        if !project_before_install {
            assert!(observation.terminals.lock().is_empty());
            behavior.worktree_custody.observe_terminal(actor, &exact);
        }
        let custody = behavior.worktree_custody.take().unwrap();
        behavior.worktree_custody.replace(None);
        behavior.worktree_custody.replace(Some(custody));
        assert!(matches!(
            observation.terminals.lock().as_slice(),
            [(observed, terminal)] if *observed == actor && terminal.kind == ActorExitKind::Failed
        ));
        assert_eq!(
            observation.terminal_notifications.load(Ordering::Relaxed),
            1
        );
        drop(behavior);
        assert_eq!(observation.settlements.lock().as_slice(), &[(actor, false)]);
        owner.finish().await;
    }
}

#[tokio::test]
async fn cancellation_cleanup_refusal_rolls_back_claim_and_retirement_keeps_uncertainty() {
    use crate::request::{RequestCleanupState, ResponseFailure, ResponseObservation};
    let fixture = Fixture::compile();
    let (mut behavior, owner) = fixture.behavior().await;
    let target = owner.actor.identity();
    let ResidentStanding::Receiving(receiver) =
        std::mem::replace(&mut behavior.standing, ResidentStanding::Boot)
    else {
        panic!("ordinary fixture has an installed receiver")
    };
    behavior.boot = None;
    let requests = Arc::clone(&behavior.environment.requests);
    let requester = ActorRef::first(crate::ActorId(target.id.0 + 100));
    let request = requests.reserve(requester, target);
    requests.mark_queued(requester, target, request).unwrap();
    requests.present(target, request).unwrap();
    requests
        .cancel_request(
            requester,
            request,
            crate::CancellationReason::RequesterCancelled,
        )
        .unwrap();
    let claim = requests
        .begin_cancellation_acknowledgement(target, request)
        .unwrap();
    behavior.accepted_settlement = Some(AcceptedRequestSettlement {
        transfer: None,
        kind: AcceptedRequestKind::Cancellation(claim),
    });
    // Cleanup may not retire the receiver's own realm as a message realm.
    behavior.pending_program = Some(PendingActorProgram {
        transfer: None,
        resumption: ActorResumption::ReceiveAgain(SuspendedCast {
            receiver,
            handler_realm: behavior.descriptor.placement().resource_scope,
            cleanup: None,
        }),
    });
    behavior
        .begin_drain()
        .expect("pending cancellation retains its stateful receiver");
    let error = behavior.resume(&owner.kernel).await.unwrap_err();
    assert!(error
        .detail
        .contains("cancelled message lost its actor-owned receiver"));
    assert!(
        behavior.suspended_cast.is_some(),
        "refused cleanup remains owned for shutdown"
    );
    assert_eq!(
        requests.request_cleanup_state(requester, request),
        Ok(RequestCleanupState::CancellationRequested {
            reason: crate::CancellationReason::RequesterCancelled,
            presented: true,
        })
    );
    behavior
        .begin_drain()
        .expect("refused cleanup retains its stateful receiver");
    let machines = Arc::clone(behavior.environment.runner.machines_for_test());
    let checkout = machines
        .checkout_run(behavior.descriptor.placement().session)
        .unwrap();
    let terminal = ActorTerminal::new(ActorExitKind::Failed, "cancellation cleanup refused");
    let (_, realm) = behavior
        .shutdown_components(
            &owner.kernel,
            &terminal,
            tokio::time::Instant::now() + std::time::Duration::from_millis(1),
        )
        .await;
    assert!(matches!(
        realm,
        crate::CleanupComponentOutcome::Unconfirmed(_)
    ));
    assert_eq!(
        requests.observe_response(requester, request),
        Ok(ResponseObservation::Unavailable(
            ResponseFailure::TargetFailed(terminal.summary)
        ))
    );
    drop(checkout);
    drop(behavior);
    owner.finish().await;
}
