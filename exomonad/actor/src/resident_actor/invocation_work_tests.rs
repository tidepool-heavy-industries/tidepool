use super::*;
use crate::command_jobs::{CommandBackend, CommandControl};
use crate::request::{ResponseObservation, WatchRequirement, WorkbenchReservationAttempt};
use futures_util::future::BoxFuture;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tidepool_bridge_effects::{
    CommandCleanup, CommandError, CommandInput, CommandOutcome, CommandOutput, CommandPage,
    CommandPosition, CommandResult, CommandSpec, CommandStatus, CommandStream,
};

fn reservation() -> RequestReservationOwner {
    RequestReservationOwner::Workbench {
        execution: WorkbenchExecutionId::from_digest([7; 16]),
        attempt: WorkbenchReservationAttempt::fresh(),
    }
}

#[tokio::test]
async fn fenced_source_preserves_admitted_callback_cleanup_and_refuses_new_activation() {
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    use tidepool_runtime::session::PersistentSession;
    let fixture = Fixture::start().await;
    let actor = fixture.actor.identity();
    let mut session = PersistentSession::new(None, 1024);
    let scope = session.mint_notebook_scope_with_lease(None).unwrap();
    let world = BootstrapWorld::new(None);
    world.adopt_scope(scope.clone()).unwrap();
    let source = SourceDependency::World(world);
    let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
    let reservation = RequestReservationOwner::Route(crate::WatchId(1));
    let work = WorkbenchExecutions::admit_callback_root(
        &journal,
        actor,
        reservation.clone(),
        source.clone(),
    )
    .unwrap();
    let fence = scope.source_admission().fence().unwrap();
    let borrowed = journal
        .lock()
        .find_callback_root(actor, &reservation, &source)
        .unwrap();
    assert!(Arc::ptr_eq(&borrowed, &work));
    assert!(
        WorkbenchExecutions::admit_callback_root(&journal, actor, reservation, source.clone())
            .is_err()
    );
    assert!(WorkbenchExecutions::admit_callback_root(
        &journal,
        actor,
        RequestReservationOwner::Route(crate::WatchId(2)),
        source
    )
    .is_err());
    assert_eq!(journal.lock().invocation_work().len(), 1);
    fixture.cleanup(&work).await;
    assert!(work.cleanup_observation().unwrap().uncertainty().is_none());
    assert!(fixture.actor.terminal().get().is_none());
    fence
        .reopen_with(scope.original_source(), |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    fixture.finish().await;
}

#[test]
fn callback_registration_racing_source_fence_is_captured_or_refused() {
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    use tidepool_runtime::session::PersistentSession;
    for _ in 0..32 {
        let actor = ActorRef::first(crate::ActorId(1));
        let mut session = PersistentSession::new(None, 1024);
        let scope = session.mint_notebook_scope_with_lease(None).unwrap();
        let world = BootstrapWorld::new(None);
        world.adopt_scope(scope.clone()).unwrap();
        let source = SourceDependency::World(world);
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let start = std::sync::Barrier::new(2);
        let (admitted, (fence, captured)) = std::thread::scope(|threads| {
            let registration = threads.spawn(|| {
                start.wait();
                WorkbenchExecutions::admit_callback_root(&journal, actor, reservation(), source)
            });
            let capture = threads.spawn(|| {
                start.wait();
                let fence = scope.source_admission().fence().unwrap();
                let captured = journal.lock().invocation_work();
                (fence, captured)
            });
            (registration.join().unwrap(), capture.join().unwrap())
        });
        match admitted {
            Ok(work) => {
                assert_eq!(captured.len(), 1);
                assert!(Arc::ptr_eq(&captured[0], &work));
            }
            Err(_) => assert!(captured.is_empty()),
        }
        fence
            .reopen_with(scope.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
    }
}

#[test]
fn nested_scope_tokens_fence_exact_owner_and_closed_ancestry() {
    let owner = ActorRef::first(crate::ActorId(1));
    let root = InvocationWork::new_neutral(owner, reservation());
    let sibling_root = InvocationWork::new_neutral(owner, reservation());
    let child = root.new_scope().unwrap();
    let nested = child.new_scope().unwrap();
    let sibling = root.new_scope().unwrap();
    let token = nested.scope_token().unwrap();
    assert_ne!(token, child.scope_token().unwrap());
    assert_ne!(token, sibling.scope_token().unwrap());
    assert!(Arc::ptr_eq(
        &root.find_scope(owner, token).unwrap(),
        &nested
    ));
    assert!(sibling_root.find_scope(owner, token).is_err());
    assert!(root
        .find_scope(ActorRef::first(crate::ActorId(2)), token)
        .is_err());
    assert!(root
        .find_scope(
            ActorRef {
                incarnation: crate::Incarnation(2),
                ..owner
            },
            token
        )
        .is_err());
    child.close();
    assert!(root.find_scope(owner, token).is_err());
    assert!(nested.with_admission(|| ()).is_err());
    assert!(nested.new_scope().is_err());
    assert!(sibling.with_admission(|| ()).is_ok());
    assert_eq!(root.scopes().len(), 2, "closed scope remains inspectable");
    root.close();
    assert!(sibling.with_admission(|| ()).is_err());
}

#[test]
fn scope_construction_provenance_is_independent_of_cleanup_transfer() {
    let owner = ActorRef::first(crate::ActorId(1));
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let requests = RequestRegistry::default();
    let reserve = |work: &InvocationWork| {
        work.with_admission(|| {
            requests.reserve_for_cleanup_owner(
                owner,
                ActorRef::first(crate::ActorId(2)),
                "request".into(),
                true,
                Some(work.reservation_owner()),
                work.resource_cleanup_owner(),
            )
        })
        .unwrap()
    };
    let parent_request = reserve(&root);
    let child_request = reserve(&scope);
    scope
        .with_admission(|| {
            requests.transfer_request_cleanup_owner(
                owner,
                child_request,
                &scope.resource_cleanup_owner(),
                ResourceCleanupOwner::Actor,
            )
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        requests
            .abort_unsubmitted(owner, &scope.reservation_owner())
            .0,
        vec![child_request]
    );
    assert_eq!(
        requests
            .abort_unsubmitted(owner, &root.reservation_owner())
            .0,
        vec![parent_request]
    );
}

#[test]
fn escaped_scope_cannot_admit_after_parent_is_dropped_or_publishing() {
    let owner = ActorRef::first(crate::ActorId(1));
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    assert!(root.begin_publication());
    assert!(scope.with_admission(|| ()).is_err());
    drop(root);
    assert!(scope.with_admission(|| ()).is_err());
    assert!(scope.new_scope().is_err());
}

proptest::proptest! {
    #[test]
    fn scope_admission_matches_independent_ancestor_closure(
        parents in proptest::collection::vec(0usize..32, 1..24),
        close in 0usize..32,
    ) {
        let owner = ActorRef::first(crate::ActorId(1));
        let root = InvocationWork::new_neutral(owner, reservation());
        let mut nodes = vec![root.clone()];
        let mut parent_indices = vec![None];
        for selected in parents {
            let parent = selected % nodes.len();
            nodes.push(nodes[parent].new_scope().unwrap());
            parent_indices.push(Some(parent));
        }
        let closed = close % nodes.len();
        nodes[closed].close();
        for (index, node) in nodes.iter().enumerate() {
            let mut ancestor = Some(index);
            let mut expected_open = true;
            while let Some(current) = ancestor {
                if current == closed { expected_open = false; }
                ancestor = parent_indices[current];
            }
            proptest::prop_assert_eq!(node.with_admission(|| ()).is_ok(), expected_open);
            if let Some(token) = node.scope_token() {
                proptest::prop_assert_eq!(root.find_scope(owner, token).is_ok(), expected_open);
            }
        }
    }
}

#[test]
fn scope_transfer_gate_locks_shared_ancestry_once_and_refuses_closed_destination() {
    let owner = ActorRef::first(crate::ActorId(1));
    let root = InvocationWork::new_neutral(owner, reservation());
    let source = root.new_scope().unwrap();
    let target = root.new_scope().unwrap();
    let calls = AtomicUsize::new(0);
    source
        .with_transfer_admission(&target, || calls.fetch_add(1, Ordering::Relaxed))
        .unwrap();
    source
        .with_transfer_admission(&root, || calls.fetch_add(1, Ordering::Relaxed))
        .unwrap();
    source
        .with_transfer_admission(&source, || calls.fetch_add(1, Ordering::Relaxed))
        .unwrap();
    target.close();
    assert!(source
        .with_transfer_admission(&target, || calls.fetch_add(1, Ordering::Relaxed))
        .is_err());
    assert_eq!(calls.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn nested_scope_cleanup_is_local_and_parent_cleanup_retains_confirmed_children() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let nested = scope.new_scope().unwrap();
    let (parent_job, parent_backend) = fixture.pending_command().await;
    let (scope_job, scope_backend) = fixture.pending_command().await;
    let (nested_job, nested_backend) = fixture.pending_command().await;
    root.register_command_with_jobs(&fixture.environment.commands, &parent_job)
        .unwrap();
    root.register_command_with_jobs(&fixture.environment.commands, &scope_job)
        .unwrap();
    root.transfer_command_to_owner(&scope, &fixture.environment.commands, owner, &scope_job)
        .unwrap();
    nested
        .register_command_with_jobs(&fixture.environment.commands, &nested_job)
        .unwrap();
    fixture.cleanup(&scope).await;
    assert_eq!(scope_backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(nested_backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(parent_backend.cancellations.load(Ordering::Relaxed), 0);
    assert!(root.with_admission(|| ()).is_ok());
    assert!(scope.with_admission(|| ()).is_err());
    assert!(nested.with_admission(|| ()).is_err());
    fixture.cleanup(&root).await;
    assert_eq!(parent_backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(scope_backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(nested_backend.cancellations.load(Ordering::Relaxed), 1);
    let receipt = root.cleanup_observation().unwrap();
    assert_eq!(receipt.scopes.len(), 1);
    assert_eq!(receipt.scopes[0].1.scopes.len(), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn command_retention_moves_probe_cleanup_without_changing_actor_authority() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let target = InvocationWork::new_neutral(owner, reservation());
    let (job, backend) = fixture.pending_command().await;
    let (probe, probe_backend) = fixture.pending_command().await;
    jobs.set_source_probe(&job, probe.clone()).unwrap();
    root.adopt_actor_command(jobs, owner, &job).unwrap();
    root.transfer_command_to_owner(&scope, jobs, owner, &job)
        .unwrap();
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        scope.resource_cleanup_owner()
    );
    assert_eq!(
        jobs.cleanup_owner(owner, &probe).unwrap(),
        scope.resource_cleanup_owner()
    );
    scope
        .transfer_command_to_owner(&target, jobs, owner, &job)
        .unwrap();
    assert_eq!(jobs.owner(&job).unwrap(), owner);
    assert_eq!(jobs.owner(&probe).unwrap(), owner);
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        target.resource_cleanup_owner()
    );
    assert_eq!(
        jobs.cleanup_owner(owner, &probe).unwrap(),
        target.resource_cleanup_owner()
    );
    fixture.cleanup(&root).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    assert_eq!(probe_backend.cancellations.load(Ordering::Relaxed), 0);
    fixture.cleanup(&target).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(probe_backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn command_retention_refusal_preserves_cleanup_and_actor_retain_is_reversible() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let source = InvocationWork::new_neutral(owner, reservation());
    let closed = source.new_scope().unwrap();
    let target = source.new_scope().unwrap();
    let foreign = InvocationWork::new_neutral(ActorRef::first(crate::ActorId(999)), reservation());
    let (job, backend) = fixture.pending_command().await;
    source.register_command_with_jobs(jobs, &job).unwrap();
    closed.close();
    assert!(source
        .transfer_command_to_owner(&closed, jobs, owner, &job)
        .is_err());
    assert_eq!(
        source.transfer_command_to_owner(&foreign, jobs, owner, &job),
        Err(CommandError::CommandUnauthorized)
    );
    assert_eq!(
        source.transfer_command_to_actor(jobs, foreign.owner, &job),
        Err(CommandError::CommandUnauthorized)
    );
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        source.resource_cleanup_owner()
    );
    source.transfer_command_to_actor(jobs, owner, &job).unwrap();
    source.transfer_command_to_actor(jobs, owner, &job).unwrap();
    target.adopt_actor_command(jobs, owner, &job).unwrap();
    assert_eq!(
        source.transfer_command_to_actor(jobs, owner, &job),
        Err(CommandError::CommandUnauthorized)
    );
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        target.resource_cleanup_owner()
    );
    target
        .transfer_command_to_owner(&source, jobs, owner, &job)
        .unwrap();
    assert_eq!(jobs.owner(&job).unwrap(), owner);
    fixture.cleanup(&source).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn competing_command_retention_has_one_cleanup_owner() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let source = InvocationWork::new_neutral(owner, reservation());
    let left = source.new_scope().unwrap();
    let right = source.new_scope().unwrap();
    let (job, backend) = fixture.pending_command().await;
    source.register_command_with_jobs(jobs, &job).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let a = threads.spawn(|| {
            barrier.wait();
            source.transfer_command_to_owner(&left, jobs, owner, &job)
        });
        let b = threads.spawn(|| {
            barrier.wait();
            source.transfer_command_to_owner(&right, jobs, owner, &job)
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| **result == Err(CommandError::CommandUnauthorized))
            .count(),
        1
    );
    let winner = if results[0].is_ok() { &left } else { &right };
    let loser = if results[0].is_ok() { &right } else { &left };
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        winner.resource_cleanup_owner()
    );
    fixture.cleanup(loser).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    fixture.cleanup(winner).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.cleanup(&source).await;
    fixture.finish().await;
}

#[tokio::test]
async fn run_owned_command_and_probe_survive_actor_retirement_until_run_cleanup() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let work = InvocationWork::new_neutral(owner, reservation());
    let scope = work.new_scope().unwrap();
    let (job, backend) = fixture.pending_command().await;
    let (probe, probe_backend) = fixture.pending_command().await;
    jobs.set_source_probe(&job, probe.clone()).unwrap();
    scope.register_command_with_jobs(jobs, &job).unwrap();
    scope
        .transfer_command_to_run(jobs, &fixture.kernel, owner, &job)
        .await
        .unwrap();
    fixture.cleanup(&work).await;
    let retired = fixture
        .actor
        .shutdown_with_cleanup(ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "issuing actor retired".into(),
            diagnostic: None,
        })
        .await
        .unwrap();
    assert!(retired.cleanup.is_confirmed());
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    assert_eq!(probe_backend.cancellations.load(Ordering::Relaxed), 0);
    assert_eq!(jobs.owner(&job).unwrap(), owner);
    assert_eq!(jobs.owner(&probe).unwrap(), owner);
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        ResourceCleanupOwner::Run
    );
    assert_eq!(
        jobs.cleanup_owner(owner, &probe).unwrap(),
        ResourceCleanupOwner::Run
    );
    assert!(!matches!(
        jobs.status(owner, &job).await.unwrap(),
        CommandStatus::CommandFinished(_)
    ));
    backend.result.lock().cleanup = CommandCleanup::CommandRetained;
    let unknown = "external cleanup pending";
    *backend.cleanup_answer.lock() = CommandCleanup::CommandCleanupUnknown(unknown.into());
    assert_eq!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Unconfirmed(unknown.into())
    );
    let first_cancels = backend.cancellations.load(Ordering::Relaxed);
    let first_probes = backend.cleanup_probes.load(Ordering::Relaxed);
    let confirmed_cancels = probe_backend.cancellations.load(Ordering::Relaxed);
    let confirmed_probes = probe_backend.cleanup_probes.load(Ordering::Relaxed);
    assert!(first_cancels > 0 && first_probes > 0 && confirmed_cancels > 0);
    backend
        .cancel_entered
        .acquire_many(u32::try_from(first_cancels).unwrap())
        .await
        .unwrap()
        .forget();

    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *backend.cancel_gate.lock() = Some(gate.clone());
    let (one, two) = {
        let retry = fixture.directory.shutdown_run_resources();
        tokio::pin!(retry);
        tokio::select! {
            outcome = &mut retry => panic!("run retry skipped the pending cancellation: {outcome:?}"),
            entered = backend.cancel_entered.acquire() => entered.unwrap().forget(),
        }
        let concurrent = fixture.directory.shutdown_run_resources();
        tokio::pin!(concurrent);
        assert!(futures_util::poll!(&mut concurrent).is_pending());
        // The directory processes the second waiter before the backend can settle.
        fixture.directory.independent_roots().await.unwrap();
        *backend.cleanup_answer.lock() = CommandCleanup::CommandClean;
        gate.add_permits(2);
        tokio::join!(retry, concurrent)
    };
    assert_eq!(one, crate::CleanupComponentOutcome::Confirmed);
    assert_eq!(two, crate::CleanupComponentOutcome::Confirmed);
    assert_eq!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Confirmed
    );
    assert_eq!(
        backend.cancellations.load(Ordering::Relaxed),
        first_cancels + 1
    );
    assert_eq!(
        backend.cleanup_probes.load(Ordering::Relaxed),
        first_probes + 1
    );
    assert_eq!(
        probe_backend.cancellations.load(Ordering::Relaxed),
        confirmed_cancels
    );
    assert_eq!(
        probe_backend.cleanup_probes.load(Ordering::Relaxed),
        confirmed_probes
    );
    fixture.finish().await;
}

#[tokio::test]
async fn run_command_can_return_to_scope_and_refused_transfer_keeps_run_attachment() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let work = InvocationWork::new_neutral(owner, reservation());
    let closed = work.new_scope().unwrap();
    let target = work.new_scope().unwrap();
    let (job, backend) = fixture.pending_command().await;
    let (probe, probe_backend) = fixture.pending_command().await;
    jobs.set_source_probe(&job, probe.clone()).unwrap();
    target.register_command_with_jobs(jobs, &job).unwrap();
    target
        .transfer_command_to_run(jobs, &fixture.kernel, owner, &job)
        .await
        .unwrap();
    closed.close();
    assert!(closed
        .adopt_run_command(jobs, &fixture.kernel, owner, &job)
        .await
        .is_err());
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        ResourceCleanupOwner::Run
    );
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    target
        .adopt_run_command(jobs, &fixture.kernel, owner, &job)
        .await
        .unwrap();
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        target.resource_cleanup_owner()
    );
    assert!(!target.state.lock().detached_commands.contains(&job));
    assert!(!target.state.lock().detached_commands.contains(&probe));
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Confirmed
    );
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(probe_backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn closed_run_refuses_command_transfer_without_detaching_actor_cleanup() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let work = InvocationWork::new_neutral(owner, reservation());
    let (job, backend) = fixture.pending_command().await;
    work.register_command_with_jobs(jobs, &job).unwrap();
    fixture.directory.close_run_admission().await;
    assert!(work
        .transfer_command_to_run(jobs, &fixture.kernel, owner, &job)
        .await
        .is_err());
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        work.resource_cleanup_owner()
    );
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    assert_eq!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Confirmed
    );
    fixture.finish().await;
}

#[tokio::test]
async fn scope_worker_transfer_preserves_exact_identity_without_scope_retirement() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = fixture
        .kernel
        .spawn_worker(None, Owner::new(send), crate::WorkerLifetime::ActorOwned)
        .await
        .unwrap();
    let _worker_context = receive.await.unwrap();
    let child = worker.identity();
    scope.register_worker(worker.clone()).unwrap();
    assert!(scope
        .transfer_worker_to_actor(ActorRef::first(crate::ActorId(999)), child)
        .is_err());
    assert!(scope
        .transfer_worker_to_actor(
            owner,
            ActorRef {
                incarnation: crate::Incarnation(2),
                ..child
            }
        )
        .is_err());
    scope.transfer_worker_to_actor(owner, child).unwrap();
    scope.transfer_worker_to_actor(owner, child).unwrap();
    fixture.cleanup(&root).await;
    assert!(worker.terminal().get().is_none());
    assert!(!scope.owns_worker(child));
    worker
        .retire_by(
            owner,
            ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "test resource completed".into(),
                diagnostic: None,
            },
        )
        .await
        .unwrap();
    fixture.finish().await;
}

#[test]
fn scope_request_transfer_refuses_closed_parent_and_preserves_child_rollback() {
    let owner = ActorRef::first(crate::ActorId(1));
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let target = root.new_scope().unwrap();
    let requests = RequestRegistry::default();
    let request = requests.reserve_for_cleanup_owner(
        owner,
        ActorRef::first(crate::ActorId(2)),
        "scope request".into(),
        true,
        Some(scope.reservation_owner()),
        scope.resource_cleanup_owner(),
    );
    target.close();
    assert_eq!(
        scope.transfer_request_to_owner(&target, &requests, owner, request),
        Err(crate::ReplyError::CancellationRequested)
    );
    scope
        .transfer_request_to_owner(&root, &requests, owner, request)
        .unwrap();
    assert_eq!(
        requests.cleanup_owner_requests(owner, &root.resource_cleanup_owner()),
        vec![request]
    );
    assert_eq!(
        requests
            .abort_unsubmitted(owner, &scope.reservation_owner())
            .0,
        vec![request]
    );
}

#[tokio::test]
async fn scope_realm_cleanup_failure_is_retained_for_parent_retry() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let root = InvocationWork::new_neutral(owner, reservation());
    let scope = root.new_scope().unwrap();
    let realm = RealmId::fresh();
    let descriptor = ActorDescriptor::new(
        "scope realm",
        crate::ActorPlacement {
            session: tidepool_repr::SessionId(99),
            resource_scope: RealmId::ROOT,
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    );
    let context = descriptor.session_context(owner);
    assert!(root.register_scope_realm(context.clone(), realm).is_err());
    assert!(scope
        .register_scope_realm(
            descriptor.session_context(ActorRef::first(crate::ActorId(999))),
            realm
        )
        .is_err());
    scope.register_scope_realm(context.clone(), realm).unwrap();
    scope.register_scope_realm(context, realm).unwrap();
    let first = root.cleanup(&fixture.environment, &fixture.kernel).await;
    assert!(first.uncertainty().unwrap().contains("realm"));
    assert_eq!(scope.state.lock().realms.len(), 1);
    let retry = root.cleanup(&fixture.environment, &fixture.kernel).await;
    assert!(retry.uncertainty().unwrap().contains("realm"));
    assert_eq!(scope.state.lock().realms.len(), 1);
    fixture.finish().await;
}

#[test]
fn invocation_membership_fences_actor_incarnation_and_reservation_attempt() {
    let owner = ActorRef::first(crate::ActorId(1));
    let reservation = reservation();
    let work = InvocationWork::new_neutral(owner, reservation.clone());
    assert!(work.matches(owner, &reservation));
    assert!(!work.matches(ActorRef::first(crate::ActorId(2)), &reservation));
    assert!(!work.matches(
        ActorRef {
            incarnation: crate::Incarnation(owner.incarnation.0 + 1),
            ..owner
        },
        &reservation,
    ));
    assert!(!work.matches(owner, &self::reservation()));
    assert!(!work.matches(owner, &RequestReservationOwner::Route(crate::WatchId(7))));

    let route = RequestReservationOwner::Route(crate::WatchId(7));
    let route_work = InvocationWork::new_neutral(owner, route.clone());
    assert!(route_work.matches(owner, &route));
    assert!(!route_work.matches(owner, &RequestReservationOwner::Route(crate::WatchId(8))));
    assert!(!route_work.matches(owner, &reservation));
}

fn compiler_owner(
    services: &crate::capabilities::WorkbenchServices,
    work: &Arc<InvocationWork>,
) -> crate::capabilities::CompilerOwnerScope {
    services
        .with_compiler_owner(crate::resident_workbench::CompilerCloseOwner::Invocation {
            work: work.clone(),
            control: Some(crate::WorkbenchExecutionControl::untracked()),
        })
        .for_preparation()
}

#[test]
fn publication_phase_admits_two_stage_receipts_and_fences_user_work() {
    let services = crate::capabilities::WorkbenchServices::new();
    use crate::local_actor::WorkerStartupAdmission;
    let actor = ActorRef::first(crate::ActorId(1));
    let work = InvocationWork::new_neutral(actor, reservation());
    let owner = compiler_owner(&services, &work);
    assert!(owner.admit_publication().is_err());
    assert!(work.begin_publication());
    assert!(!work.is_closed(), "publication precedes cleanup");
    assert!(!work.begin_publication(), "phase cannot restart");

    for generation in 0..2 {
        assert!(owner.admit_work().is_err());
        assert!(work.register_command("late-command".into()).is_err());
        assert!(work.register_transient_watch(crate::WatchId(7)).is_err());
        assert!(work.reserve(ActorRef::first(crate::ActorId(2))).is_err());
        // A restaged generation owns its own close receipt. These lifecycle
        // controls perform no compiler command, so actual close is NotStarted.
        let ticket = owner.admit_publication().unwrap();
        assert_eq!(work.state.lock().compilers.len(), generation + 1);
        let action = ticket.run(|_settlement| generation);
        assert_eq!(action, generation);
    }
    let mut session = tidepool_runtime::session::ResidentSession::unbootstrapped(
        frunk::HNil,
        tidepool_mcp::CapturedOutput::new(),
        1024,
        None,
    );
    let scope = session.mint_isolated_scope();
    let dependency = crate::ActorDescriptor::new(
        "publication continuation",
        crate::ActorPlacement {
            session: tidepool_repr::SessionId(8891),
            resource_scope: tidepool_codegen::suspension::RealmId::ROOT,
            lexical_scope: scope,
        },
    )
    .admit_independent_world()
    .source_dependency()
    .clone();
    dependency.adopt_final_scope(&mut session, scope).unwrap();
    let source = dependency.source_lease().unwrap();
    let fence = source.source_admission().fence().unwrap();
    let source_owner = owner.clone().with_source_dependency(&dependency);
    assert!(
        source_owner.admit_continuation().is_err(),
        "Publishing never reopens Active work"
    );
    assert!(
        source_owner.admit_publication().is_err(),
        "the eager compiler publication path still refuses fenced source"
    );
    let ticket = source_owner
        .admit_continuation_for(crate::termination::CompilerWorkAdmission::Publication)
        .unwrap();
    crate::termination::CompilerWorkTicket::run_source_transaction(
        &mut session,
        ticket,
        &dependency,
        |_, _| (),
    )
    .unwrap();
    assert_eq!(
        fence.pending_claims(),
        0,
        "pure publication continuation earns no source claim"
    );
    let ticket = source_owner
        .admit_continuation_for(crate::termination::CompilerWorkAdmission::Publication)
        .unwrap();
    let refused = crate::termination::CompilerWorkTicket::run_source_transaction(
        &mut session,
        ticket,
        &dependency,
        |session, _| session.admit_source_mutation(scope),
    )
    .unwrap();
    assert!(matches!(
        refused,
        Err(tidepool_runtime::session::ResidentError::Session(
            tidepool_runtime::session::SessionError::SourceAdmission(
                tidepool_runtime::session::SourceAdmissionError::Closed { .. }
            )
        ))
    ));
    assert_eq!(fence.pending_claims(), 0);
    let state = work.state.lock();
    assert!(state.compilers.iter().all(|receipt| matches!(
        receipt.observation(),
        crate::termination::CompilerWorkClose::Settled(
            tidepool_runtime::CompilerTransactionClose::NotStarted
        )
    )));
    assert!(state.commands.is_empty());
    assert!(state.watches.is_empty());
    assert!(state.pending_workers.is_empty());
    drop(state);
    work.close();
    assert!(work.is_closed());
    assert!(owner.admit_publication().is_err());
    assert!(!work.begin_publication(), "closing never reopens admission");
}

#[test]
fn hosted_refusal_settles_the_invocations_partial_compiler_registration() {
    let services = crate::capabilities::WorkbenchServices::new();
    let work = InvocationWork::new_neutral(ActorRef::first(crate::ActorId(1)), reservation());
    let control = crate::WorkbenchExecutionControl::untracked();
    let response = Ok(crate::KernelStep::Continue(
        tidepool_runtime::session::WorkbenchResponse {
            publication: None,
            status: tidepool_runtime::session::WorkbenchRunStatus::Completed,
            summary: None,
            items: Vec::new(),
            next_index: 1,
            total: 1,
        },
    ));
    control.finish_cell(
        tidepool_runtime::session::WorkbenchExecutionId::from_digest([43; 16]),
        &response,
        true,
    );
    let owner = services
        .with_compiler_owner(crate::resident_workbench::CompilerCloseOwner::Invocation {
            work: work.clone(),
            control: Some(control.clone()),
        })
        .for_preparation();
    assert!(matches!(
        owner.admit_work(),
        Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
    ));
    let state = work.state.lock();
    assert_eq!(state.compilers.len(), 1);
    assert_eq!(
        state.compilers[0].observation(),
        crate::termination::CompilerWorkClose::Settled(
            tidepool_runtime::CompilerTransactionClose::NotStarted
        )
    );
    assert!(control.compiler_close_observations().is_empty());
}

#[tokio::test]
async fn publication_cleanup_retains_admitted_ticket_until_late_close_after_cancellation() {
    let services = crate::capabilities::WorkbenchServices::new();
    let fixture = Fixture::start().await;
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    let control = crate::WorkbenchExecutionControl::untracked();
    let owner = services
        .with_compiler_owner(crate::resident_workbench::CompilerCloseOwner::Invocation {
            work: work.clone(),
            control: Some(control.clone()),
        })
        .for_preparation();
    assert!(work.begin_publication());
    let ticket = owner.admit_publication().unwrap();
    control.request_cancellation();
    let cleanup = work.cleanup(&fixture.environment, &fixture.kernel).await;
    assert!(work.is_closed());
    assert!(cleanup.uncertainty().is_some());
    assert!(matches!(
        control.compiler_close_observations().as_slice(),
        [crate::termination::CompilerWorkClose::Pending]
    ));
    assert!(owner.admit_publication().is_err());
    assert!(owner.admit_work().is_err());
    assert!(!work.begin_publication());
    // Closing fences new work but never erases the already admitted ticket.
    let action = ticket.run(|_settlement| Err::<(), _>("original publication refusal"));
    assert_eq!(action, Err("original publication refusal"));
    assert!(cleanup.uncertainty().is_none());
    fixture.cleanup(&work).await;
    fixture.finish().await;
}

#[tokio::test]
async fn publication_failure_before_first_stage_closes_without_pending_obligation() {
    let services = crate::capabilities::WorkbenchServices::new();
    let fixture = Fixture::start().await;
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    let owner = compiler_owner(&services, &work);
    assert!(work.begin_publication());
    work.close();
    assert!(work.state.lock().compilers.is_empty());
    assert!(owner.admit_publication().is_err());
    fixture.cleanup(&work).await;
    fixture.finish().await;
}

pub(in crate::resident_actor) struct Owner {
    context: Option<tokio::sync::oneshot::Sender<KernelContext>>,
    startup_gate: Option<Arc<ShutdownGate>>,
    shutdown_gate: Option<Arc<ShutdownGate>>,
    requests: Option<Arc<crate::request::RequestRegistry>>,
}

impl Owner {
    pub(in crate::resident_actor) fn new(
        context: tokio::sync::oneshot::Sender<KernelContext>,
    ) -> Self {
        Self {
            context: Some(context),
            startup_gate: None,
            shutdown_gate: None,
            requests: None,
        }
    }
}

struct ShutdownGate {
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    calls: AtomicUsize,
}

impl Owner {
    fn workbench<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: crate::ActorWorkbenchInvocation,
        _: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> BoxFuture<'a, Result<crate::KernelStep<WorkbenchResponse>, crate::KernelInvocationFailure>>
    {
        Box::pin(async { panic!("fixture has no workbench") })
    }
}

impl crate::KernelBehavior for Owner {
    fn start<'a>(
        &'a mut self,
        context: &'a KernelContext,
    ) -> BoxFuture<'a, Result<crate::KernelStep<()>, crate::KernelBehaviorError>> {
        assert!(self.context.take().unwrap().send(context.clone()).is_ok());
        let gate = self.startup_gate.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.calls.fetch_add(1, Ordering::Relaxed);
                gate.entered.add_permits(1);
                gate.release.acquire().await.unwrap().forget();
            }
            Ok(crate::KernelStep::Continue(()))
        })
    }

    fn cast<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: ActorRef,
        _: crate::MailboxValue,
    ) -> BoxFuture<'a, Result<crate::KernelStep<()>, crate::KernelBehaviorError>> {
        Box::pin(async { panic!("fixture has no mailbox casts") })
    }

    fn call<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: ActorRef,
        _: crate::CallAncestry,
        _: crate::MailboxValue,
    ) -> BoxFuture<'a, Result<crate::KernelStep<crate::MailboxValue>, crate::KernelBehaviorError>>
    {
        Box::pin(async { panic!("fixture has no mailbox calls") })
    }

    fn tool<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: exomonad_tool::ToolInvocation,
        _: Option<Arc<dyn crate::HostedCheckpointCapture>>,
    ) -> BoxFuture<'a, Result<crate::KernelStep<serde_json::Value>, crate::KernelInvocationFailure>>
    {
        Box::pin(async { panic!("fixture has no tools") })
    }

    fn dispatch_workbench(
        &mut self,
        _context: &KernelContext,
        invocation: crate::ActorWorkbenchInvocation,
        control: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> crate::WorkbenchDispatch<Self> {
        crate::WorkbenchDispatch::Sequential {
            invocation,
            control,
            executor: |mut behavior, context, invocation, control| {
                Box::pin(async move {
                    let result = behavior.workbench(&context, invocation, control).await;
                    (behavior, crate::OwnedActorCompletion::new(move |_| result))
                })
            },
        }
    }

    fn external_application_failed<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: crate::ExternalApplicationFailure,
    ) -> BoxFuture<'a, crate::ExternalFailureDisposition> {
        Box::pin(async { panic!("fixture has no external application") })
    }

    fn shutdown<'a>(
        &'a mut self,
        context: &'a KernelContext,
        terminal: &'a ActorTerminal,
    ) -> BoxFuture<'a, Result<(), crate::KernelBehaviorError>> {
        let gate = self.shutdown_gate.clone();
        let requests = self.requests.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.calls.fetch_add(1, Ordering::Relaxed);
                gate.entered.add_permits(1);
                gate.release.acquire().await.unwrap().forget();
            }
            if let Some(requests) = requests {
                requests.actor_stopped(context.identity(), terminal);
            }
            Ok(())
        })
    }

    fn shutdown_components<'a>(
        &'a mut self,
        context: &'a KernelContext,
        terminal: &'a ActorTerminal,
        _: tokio::time::Instant,
    ) -> BoxFuture<
        'a,
        (
            crate::CleanupComponentOutcome,
            crate::CleanupComponentOutcome,
        ),
    > {
        Box::pin(async move {
            let hook = match self.shutdown(context, terminal).await {
                Ok(()) => crate::CleanupComponentOutcome::Confirmed,
                Err(error) => crate::CleanupComponentOutcome::Unconfirmed(error.to_string()),
            };
            // This fixture owns no resident machine, resource scope, or host
            // resources. Its real shutdown gate still controls hook evidence.
            (hook, crate::CleanupComponentOutcome::Confirmed)
        })
    }

    fn stopped<'a>(&'a mut self, _: &'a KernelContext, _: &'a ActorTerminal) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn child_exited(&mut self, _: crate::ChildExitNotice) {}
}

pub(in crate::resident_actor) struct Fixture {
    pub(in crate::resident_actor) actor: LocalActorRef,
    task: ractor::concurrency::JoinHandle<()>,
    directory: crate::LocalActorDirectory,
    directory_task: ractor::concurrency::JoinHandle<()>,
    pub(in crate::resident_actor) kernel: KernelContext,
    pub(in crate::resident_actor) environment:
        ResidentEnvironment<frunk::HNil, tidepool_mcp::CapturedOutput>,
    pub(in crate::resident_actor) deployments: mpsc::Receiver<LocalResidentDeployment>,
}

impl Fixture {
    pub(in crate::resident_actor) async fn context_for(
        &self,
        actor: ActorRef,
    ) -> Arc<KernelContext> {
        self.directory.context(actor).await.unwrap().unwrap()
    }

    pub(in crate::resident_actor) async fn assert_generation_compilers(
        &self,
        fence: &crate::resident_workbench::generation_admission::GenerationFence,
        expected: &[(usize, crate::termination::GenerationCompilerSource)],
    ) {
        let observed = self.directory.generation_population(fence).await.unwrap();
        assert_eq!(observed.compilers.len(), expected.len());
        for (registration, source) in expected {
            let compiler = observed
                .compilers
                .iter()
                .find(|observation| observation.compiler.registration == *registration)
                .unwrap();
            assert_eq!(
                compiler.owner,
                crate::local_actor::run_control::GenerationCompilerOwner::Actor(
                    self.actor.identity()
                )
            );
            assert_eq!(compiler.compiler.close, crate::CompilerWorkClose::Pending);
            assert_eq!(&compiler.compiler.source, source);
        }
    }

    pub(in crate::resident_actor) async fn seal_membership(&self) {
        self.directory.seal().await.unwrap();
    }

    pub(in crate::resident_actor) async fn start() -> Self {
        let (send, receive) = tokio::sync::oneshot::channel();
        let (directory, directory_task) = crate::LocalActorDirectory::start().await.unwrap();
        let (actor, task) = crate::local_actor::spawn_local_actor_in_directory(
            None,
            Owner::new(send),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let kernel = receive.await.unwrap();
        let (deployments, receiver) = mpsc::channel(DEPLOYMENT_CHANNEL_CAPACITY);
        let runner = ResidentActorRunner::new(
            Arc::new(ActorMachineRegistry::new()),
            ActorWorkbenchSource::new("", Vec::new())
                .bind_preparation(directory.preparation_client()),
        );
        let environment = ResidentEnvironment::new(runner, deployments, None);
        Self {
            actor,
            task,
            directory,
            directory_task,
            kernel,
            environment,
            deployments: receiver,
        }
    }

    pub(in crate::resident_actor) async fn spawn_request_child(&self) -> LocalActorRef {
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut behavior = Owner::new(send);
        behavior.requests = Some(self.environment.requests.clone());
        let child = self.kernel.spawn_child(None, behavior).await.unwrap();
        let context = receive.await.unwrap();
        assert_eq!(context.identity(), child.identity());
        child
    }

    pub(in crate::resident_actor) async fn cleanup(&self, work: &InvocationWork) {
        let cleanup = tokio::time::timeout(
            Duration::from_secs(1),
            work.cleanup(&self.environment, &self.kernel),
        )
        .await
        .expect("responsive owners must finish invocation cleanup");
        assert_eq!(cleanup.uncertainty(), None);
        assert_eq!(work.cleanup_observation().unwrap().uncertainty(), None);
    }

    async fn pending_command(&self) -> (String, Arc<PendingBackend>) {
        let (job, request) = self
            .environment
            .commands
            .start(
                &self.kernel,
                CommandSpec {
                    argv: vec!["fixture-command".into()],
                    directory: None,
                    environment: Vec::new(),
                    memory: 64 * 1024 * 1024,
                    input: CommandInput::ClosedInput,
                    source_capture: tidepool_bridge_effects::CommandSourceCapture::NoCapture,
                },
                None,
            )
            .await
            .unwrap();
        let backend = Arc::new(PendingBackend::default());
        request.supply(Ok(backend.clone()));
        tokio::time::timeout(
            Duration::from_secs(1),
            self.environment.commands.supplied(&job),
        )
        .await
        .unwrap()
        .unwrap();
        (job, backend)
    }

    pub(in crate::resident_actor) async fn finish_without_directory(self) {
        self.actor.address().stop(None);
        tokio::time::timeout(Duration::from_secs(1), self.task)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), self.directory_task)
            .await
            .unwrap()
            .unwrap();
    }

    pub(in crate::resident_actor) async fn stop_directory(&self) {
        self.directory.stop_owner_for_test().await;
    }

    pub(in crate::resident_actor) async fn finish(self) {
        assert_eq!(
            self.directory.shutdown_run_resources().await,
            crate::CleanupComponentOutcome::Confirmed
        );
        self.actor
            .retire_by(
                self.actor.identity(),
                ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "invocation fixture complete".into(),
                    diagnostic: None,
                },
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), self.task)
            .await
            .unwrap()
            .unwrap();
        self.directory.stop_owner_for_test().await;
        tokio::time::timeout(Duration::from_secs(1), self.directory_task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn closed_invocation_refuses_every_work_registration() {
    let fixture = Fixture::start().await;
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.close();
    assert!(matches!(
        work.register_command("late-command".into()),
        Err(CommandError::CommandUnavailable(_))
    ));
    assert_eq!(
        work.register_transient_watch(crate::WatchId(1)),
        Err(crate::ReplyError::CancellationRequested)
    );
    assert!(work.register_worker(fixture.actor.clone()).is_err());
    fixture.cleanup(&work).await;
    assert!(
        fixture.actor.terminal().get().is_none(),
        "refused worker registration must not retire it"
    );
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_cleanup_releases_transient_watch_without_cancelling_target() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let requests = &fixture.environment.requests;
    let request = requests.reserve_native(owner, target);
    requests.mark_queued(owner, target, request).unwrap();
    requests.present(target, request).unwrap();
    let watch = requests
        .register_transient_watch(
            owner,
            crate::request::test_readiness_groups(vec![vec![(
                request,
                WatchRequirement::Response {
                    allow_failure: false,
                },
            )]]),
        )
        .unwrap();
    let subscription = requests.subscribe_watch(owner, watch).unwrap();
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_transient_watch(watch).unwrap();

    fixture.cleanup(&work).await;

    assert!(!requests.retains_watch(owner, watch));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), subscription.wait())
            .await
            .unwrap(),
        Err(crate::ReplyError::Stale)
    );
    assert!(matches!(
        requests.observe_response(owner, request),
        Ok(ResponseObservation::Pending(_))
    ));
    let claim = requests
        .begin_reply(target, request)
        .expect("target remains able to reply");
    crate::request::test_support::complete_reply(requests, claim, None);
    assert_eq!(
        requests.observe_response(owner, request),
        Ok(ResponseObservation::Ready)
    );
    fixture.cleanup(&work).await;
    fixture.finish().await;
}

#[tokio::test]
async fn callback_without_snapshot_never_borrows_recipient_program_authority() {
    use crate::request::sources::CallbackExecution;
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    use crate::resident_workbench::{ActorRequestSnapshot, InstalledToolLease};
    use tidepool_runtime::session::{PersistentSession, SourceAdmissionError};
    let fixture = Fixture::start().await;
    let actor = fixture.actor.identity();
    let mut original = PersistentSession::new(None, 1024);
    let original_scope = original.mint_notebook_scope_with_lease(None).unwrap();
    let original_world = BootstrapWorld::new(None);
    original_world.adopt_scope(original_scope.clone()).unwrap();
    let placement = crate::ActorPlacement {
        session: tidepool_repr::SessionId(711),
        resource_scope: RealmId::ROOT,
        lexical_scope: original_scope.scope(),
    };
    let original_context = ActorDescriptor::new("captured source", placement)
        .with_source_dependency(SourceDependency::World(original_world))
        .session_context(actor);
    let mut recipient = PersistentSession::new(None, 1024);
    let recipient_scope = recipient.mint_notebook_scope_with_lease(None).unwrap();
    let recipient_world = BootstrapWorld::new(None);
    recipient_world.adopt_scope(recipient_scope).unwrap();
    let recipient_descriptor = ActorDescriptor::new("recipient", placement)
        .with_source_dependency(SourceDependency::World(recipient_world));
    let recipient_context = recipient_descriptor.session_context(actor);
    let mut behavior = ResidentKernelBehavior::with_boot(
        recipient_descriptor,
        fixture.environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    behavior.actor_program_snapshot = Some(ActorRequestSnapshot::SourceCallback(
        InstalledToolLease::source_callback_custody(
            actor,
            crate::CheckpointSourceLayer::default(),
            recipient_context.source_dependency().clone(),
        ),
    ));
    assert!(behavior
        .actor_effect_owner(actor)
        .unwrap()
        .issued_snapshot()
        .is_some());
    let callback = CallbackExecution::from_context(original_context);
    behavior.actor_callback_execution = Some(callback.relocated(recipient_context));
    let fence = original_scope.source_admission().fence().unwrap();
    let owner = behavior.actor_effect_owner(actor).unwrap();
    assert!(
        owner.issued_snapshot().is_none(),
        "metadata absence cannot select recipient source"
    );
    let nested = CallbackExecution::capture(
        behavior.context(actor),
        owner.issued_snapshot().cloned(),
        owner.callback_scope(),
    );
    assert!(matches!(
        nested.admit_activation(),
        Err(SourceAdmissionError::Closed { .. })
    ));
    assert_eq!(fence.pending_claims(), 0);
    behavior.actor_callback_execution = None;
    assert!(behavior
        .actor_effect_owner(actor)
        .unwrap()
        .issued_snapshot()
        .unwrap()
        .source_dependency()
        .with_open_admission(|| ())
        .is_ok());
    fixture.finish().await;
}

#[tokio::test]
async fn failed_actor_route_releases_transient_leases_before_next_callback() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let request = fixture.environment.requests.reserve(owner, target);
    fixture
        .environment
        .requests
        .mark_queued(owner, target, request)
        .unwrap();
    let descriptor = ActorDescriptor::new(
        "callback cleanup fixture",
        crate::ActorPlacement {
            session: tidepool_repr::SessionId(1),
            resource_scope: RealmId::fresh(),
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    );
    let mut behavior = ResidentKernelBehavior::with_boot(
        descriptor,
        fixture.environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    for (ordinal, result) in [
        Err("callback evaluation failed".to_string()),
        Err("callback cancelled".to_string()),
        Ok(()),
    ]
    .into_iter()
    .enumerate()
    {
        let provenance = RequestReservationOwner::Route(crate::WatchId(700 + ordinal as u64));
        behavior.active_route_reservation_owner = Some(provenance.clone());
        let effects = behavior.actor_effect_owner(owner).unwrap();
        assert!(
            effects.invocation_work().is_none(),
            "callback leases do not alter request defaults"
        );
        let work = effects
            .ephemeral_work()
            .expect("actor callback lease owner");
        assert!(work.matches(owner, &provenance));
        assert_eq!(behavior.retained_scope_roots().len(), ordinal + 1);
        let watch = fixture
            .environment
            .requests
            .register_transient_watch(
                owner,
                crate::request::test_readiness_groups(vec![vec![(
                    request,
                    WatchRequirement::Response {
                        allow_failure: false,
                    },
                )]]),
            )
            .unwrap();
        work.register_transient_watch(watch).unwrap();
        let subscription = fixture
            .environment
            .requests
            .subscribe_watch(owner, watch)
            .unwrap();
        assert_eq!(work.state.lock().watches.len(), 1);
        let expected = result.clone();
        assert_eq!(
            behavior
                .finish_callback_resources(&fixture.kernel, &work, result)
                .await,
            expected
        );
        assert!(work.is_closed());
        assert!(work.state.lock().watches.is_empty());
        assert!(!fixture.environment.requests.retains_watch(owner, watch));
        assert!(fixture
            .environment
            .requests
            .watches_overview(owner)
            .watches
            .is_empty());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), subscription.wait())
                .await
                .unwrap(),
            Err(crate::ReplyError::Stale)
        );
        assert!(matches!(
            fixture
                .environment
                .requests
                .observe_response(owner, request),
            Ok(ResponseObservation::Pending(_))
        ));
    }
    behavior.active_route_reservation_owner = None;
    let actor_root = behavior
        .actor_effect_owner(owner)
        .unwrap()
        .ephemeral_work()
        .unwrap();
    let same_root = behavior
        .actor_effect_owner(owner)
        .unwrap()
        .ephemeral_work()
        .unwrap();
    assert!(Arc::ptr_eq(&actor_root, &same_root));
    assert_eq!(behavior.retained_scope_roots().len(), 4);
    assert!(
        !actor_root.is_closed(),
        "failed route does not close later actor callbacks"
    );
    fixture.cleanup(&actor_root).await;
    fixture.finish().await;
}

#[tokio::test]
async fn explicit_projection_release_removes_actor_callback_membership() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let request = fixture.environment.requests.reserve(owner, target);
    fixture
        .environment
        .requests
        .mark_queued(owner, target, request)
        .unwrap();
    let mut journal = workbench_ledger::WorkbenchExecutions::default();
    let work = journal.actor_scope_root(owner);
    for _ in 0..8 {
        let watch = fixture
            .environment
            .requests
            .register_transient_watch(
                owner,
                crate::request::test_readiness_groups(vec![vec![(
                    request,
                    WatchRequirement::Response {
                        allow_failure: false,
                    },
                )]]),
            )
            .unwrap();
        work.register_transient_watch(watch).unwrap();
        fixture
            .environment
            .requests
            .release_transient_watch(owner, watch)
            .unwrap();
        work.release_transient_watch_membership(watch);
        assert!(work.state.lock().watches.is_empty());
        assert!(!fixture.environment.requests.retains_watch(owner, watch));
        assert_eq!(journal.invocation_work().len(), 1);
    }
    fixture.cleanup(&work).await;
    fixture.finish().await;
}

struct PendingBackend {
    cancellations: AtomicUsize,
    cleanup_probes: AtomicUsize,
    result: Mutex<CommandResult>,
    cleanup_answer: Mutex<CommandCleanup>,
    finish: tokio::sync::Semaphore,
    cancel_entered: tokio::sync::Semaphore,
    cancel_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    cancel_answer: Mutex<Result<(), CommandError>>,
}

impl Default for PendingBackend {
    fn default() -> Self {
        Self {
            cancellations: AtomicUsize::new(0),
            cleanup_probes: AtomicUsize::new(0),
            result: Mutex::new(CommandResult {
                outcome: CommandOutcome::CommandExited(0),
                cleanup: CommandCleanup::CommandClean,
            }),
            cleanup_answer: Mutex::new(CommandCleanup::CommandClean),
            finish: tokio::sync::Semaphore::new(0),
            cancel_entered: tokio::sync::Semaphore::new(0),
            cancel_gate: Mutex::new(None),
            cancel_answer: Mutex::new(Ok(())),
        }
    }
}

impl CommandBackend for PendingBackend {
    fn execute<'a>(
        &'a self,
        _: &'a str,
        _: CommandSpec,
        _: tokio::sync::watch::Sender<CommandStatus>,
    ) -> BoxFuture<'a, CommandResult> {
        Box::pin(async move {
            self.finish.acquire().await.unwrap().forget();
            self.result.lock().clone()
        })
    }

    fn control<'a>(
        &'a self,
        _: &'a str,
        operation: CommandControl,
    ) -> BoxFuture<'a, Result<(), CommandError>> {
        Box::pin(async move {
            assert!(matches!(operation, CommandControl::Cancel));
            self.cancellations.fetch_add(1, Ordering::Relaxed);
            self.cancel_entered.add_permits(1);
            let gate = self.cancel_gate.lock().clone();
            if let Some(gate) = gate {
                gate.acquire().await.unwrap().forget();
            }
            let answer = self.cancel_answer.lock().clone();
            if answer.is_ok() {
                self.finish.add_permits(1);
            }
            answer
        })
    }

    fn output<'a>(
        &'a self,
        _: &'a str,
        _: usize,
    ) -> BoxFuture<'a, Result<CommandOutput, CommandError>> {
        Box::pin(async { panic!("fixture has no output") })
    }

    fn read<'a>(
        &'a self,
        _: &'a str,
        _: CommandStream,
        _: CommandPosition,
    ) -> BoxFuture<'a, Result<CommandPage, CommandError>> {
        Box::pin(async { panic!("fixture has no output pages") })
    }

    fn cleanup<'a>(&'a self, _: &'a str) -> BoxFuture<'a, CommandCleanup> {
        Box::pin(async {
            self.cleanup_probes.fetch_add(1, Ordering::SeqCst);
            self.cleanup_answer.lock().clone()
        })
    }
}

#[tokio::test]
async fn invocation_cleanup_observation_owner_probe_can_avoid_cancellation() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    backend.result.lock().cleanup = CommandCleanup::CommandRetained;
    let unconfirmed = CommandCleanup::CommandCleanupUnknown("external cleanup pending".into());
    *backend.cleanup_answer.lock() = unconfirmed.clone();
    backend.finish.add_permits(1);
    let observer = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if matches!(jobs.status(observer, &job).await.unwrap(),
                CommandStatus::CommandFinished(result) if result.cleanup == unconfirmed)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("resource cleanup publishes its first probe");
    let probes = backend.cleanup_probes.load(Ordering::SeqCst);
    *backend.cleanup_answer.lock() = CommandCleanup::CommandClean;

    let observed = jobs
        .observe_invocation_cleanup(owner, &job, Duration::from_secs(1), Duration::from_secs(2))
        .await;

    assert!(matches!(observed,
        InvocationCommandCleanupObservation::CleanAtEntry(result)
            if result.cleanup == CommandCleanup::CommandClean));
    assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), probes + 1);
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn invocation_cleanup_observation_preserves_foreign_control_refusal() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let foreign = ActorRef {
        incarnation: crate::Incarnation(owner.incarnation.0 + 1),
        ..owner
    };

    let observed = jobs
        .observe_invocation_cleanup(
            foreign,
            &job,
            Duration::from_millis(1),
            Duration::from_secs(1),
        )
        .await;

    assert!(matches!(
        observed,
        InvocationCommandCleanupObservation::AfterCancellation {
            cancellation: Err(CommandError::CommandUnauthorized),
            terminal: None,
        }
    ));
    assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 0);
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    backend.finish.add_permits(1);
    jobs.finished(owner, &job).await.unwrap();
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_cleanup_keeps_cancellation_failure_beside_clean_result() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    let refusal = CommandError::CommandUnavailable("controlled cancellation refusal".into());
    *backend.cancel_answer.lock() = Err(refusal.clone());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *backend.cancel_gate.lock() = Some(gate.clone());

    let (cleanup, ()) = tokio::join!(work.cleanup(&fixture.environment, &fixture.kernel), async {
        backend.cancel_entered.acquire().await.unwrap().forget();
        backend.finish.add_permits(1);
        gate.add_permits(1);
    },);

    assert_eq!(cleanup.commands.len(), 1);
    assert_eq!(cleanup.commands[0].failure, Some(refusal));
    assert_eq!(
        cleanup.commands[0].result.as_ref().unwrap().cleanup,
        CommandCleanup::CommandClean
    );
    assert!(cleanup.uncertainty().is_some());
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn invocation_cleanup_observation_timeout_retains_admitted_cancellation_for_retry() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(jobs, &job).unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *backend.cancel_gate.lock() = Some(gate.clone());

    let (observed, ()) = tokio::join!(
        jobs.observe_invocation_cleanup(
            owner,
            &job,
            Duration::from_secs(1),
            Duration::from_millis(10),
        ),
        async {
            backend.cancel_entered.acquire().await.unwrap().forget();
            tokio::time::advance(Duration::from_millis(10)).await;
        },
    );

    assert!(matches!(
        observed,
        InvocationCommandCleanupObservation::ObservationTimedOut
    ));
    assert!(work.state.lock().commands.contains(&job));
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    gate.add_permits(1);
    jobs.finished(owner, &job).await.unwrap();
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn dropped_invocation_cleanup_waiter_retains_admitted_cancellation_for_retry() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(jobs, &job).unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *backend.cancel_gate.lock() = Some(gate.clone());
    {
        let cleanup = work.cleanup(&fixture.environment, &fixture.kernel);
        tokio::pin!(cleanup);
        tokio::select! {
            entered = backend.cancel_entered.acquire() => entered.unwrap().forget(),
            _ = &mut cleanup => panic!("cleanup must await the admitted cancellation"),
        }
    }

    assert!(work.cleanup_observation().is_none());
    assert!(work.state.lock().commands.contains(&job));
    gate.add_permits(1);
    jobs.finished(owner, &job).await.unwrap();
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn owned_command_detach_survives_cleanup_and_borrowed_detach_is_unauthorized() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    let borrower = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    assert_eq!(
        jobs.control(borrower, &job, CommandControl::Cancel).await,
        Err(CommandError::CommandUnauthorized)
    );
    assert_eq!(
        work.detach_command(jobs, borrower, &job),
        Err(CommandError::CommandUnauthorized)
    );
    assert_eq!(
        work.detach_command(
            jobs,
            ActorRef {
                incarnation: crate::Incarnation(owner.incarnation.0 + 1),
                ..owner
            },
            &job
        ),
        Err(CommandError::CommandUnauthorized)
    );
    let borrowed_work = InvocationWork::new_neutral(borrower, reservation());
    assert_eq!(
        borrowed_work.detach_command(jobs, borrower, &job),
        Err(CommandError::CommandUnauthorized)
    );
    work.detach_command(jobs, owner, &job).unwrap();

    fixture.cleanup(&work).await;

    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    assert_eq!(jobs.owner(&job), Ok(owner));
    assert!(!matches!(
        jobs.status(owner, &job).await.unwrap(),
        CommandStatus::CommandFinished(_)
    ));
    backend.finish.add_permits(1);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), jobs.finished(owner, &job))
            .await
            .unwrap()
            .unwrap()
            .cleanup,
        CommandCleanup::CommandClean
    );
    fixture.finish().await;
}

#[tokio::test]
async fn foreign_await_reads_retained_result_without_cleanup_or_control_authority() {
    for initial_cleanup in [
        CommandCleanup::CommandRetained,
        CommandCleanup::CommandCleanupUnknown("execution cleanup unknown".into()),
    ] {
        let fixture = Fixture::start().await;
        let owner = fixture.actor.identity();
        let jobs = &fixture.environment.commands;
        let (job, backend) = fixture.pending_command().await;
        let original = CommandResult {
            outcome: CommandOutcome::CommandExited(17),
            cleanup: initial_cleanup,
        };
        *backend.result.lock() = original.clone();
        *backend.cleanup_answer.lock() =
            CommandCleanup::CommandCleanupUnknown("owner probe unknown".into());
        let cleanup_owner = jobs.cleanup_owner(owner, &job).unwrap();
        let foreigners = [
            ActorRef::first(crate::ActorId(owner.id.0 + 100)),
            ActorRef {
                incarnation: crate::Incarnation(owner.incarnation.0 + 1),
                ..owner
            },
        ];
        for foreign in foreigners {
            let awaiting = jobs.finished(foreign, &job);
            tokio::pin!(awaiting);
            assert!(matches!(
                futures_util::poll!(awaiting.as_mut()),
                std::task::Poll::Pending
            ));
            assert_eq!(
                jobs.control(foreign, &job, CommandControl::Cancel).await,
                Err(CommandError::CommandUnauthorized)
            );
            for operation in [
                CommandControl::Input("unaccepted".into()),
                CommandControl::InputAndClose("unaccepted".into()),
                CommandControl::CloseInput,
            ] {
                assert!(matches!(
                    jobs.control(foreign, &job, operation).await,
                    Err(CommandError::CommandInputRejected(_))
                ));
            }
        }
        assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 0);
        assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
        backend.finish.add_permits(1);
        // JobActor termination lets the resource owner observe cleanup before
        // collectors read the retained result. Wait for that published evidence.
        let settled = CommandResult {
            outcome: original.outcome.clone(),
            cleanup: backend.cleanup_answer.lock().clone(),
        };
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if jobs.status(foreigners[0], &job).await.unwrap()
                    == CommandStatus::CommandFinished(settled.clone())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("resource owner publishes its cleanup observation");
        assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 1);
        for foreign in foreigners {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(1), jobs.finished(foreign, &job))
                    .await
                    .unwrap()
                    .unwrap(),
                settled
            );
        }
        assert_eq!(
            backend.cleanup_probes.load(Ordering::SeqCst),
            1,
            "foreign completion reads never add cleanup probes"
        );
        let uncertain = jobs.finished(owner, &job).await.unwrap();
        assert_eq!(uncertain.outcome, original.outcome);
        assert_eq!(uncertain.cleanup, *backend.cleanup_answer.lock());
        assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 2);
        for foreign in foreigners {
            assert_eq!(jobs.finished(foreign, &job).await.unwrap(), uncertain);
        }
        assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 2);
        *backend.cleanup_answer.lock() = CommandCleanup::CommandClean;
        let confirmed = jobs.finished(owner, &job).await.unwrap();
        assert_eq!(confirmed.outcome, original.outcome);
        assert_eq!(confirmed.cleanup, CommandCleanup::CommandClean);
        assert_eq!(backend.cleanup_probes.load(Ordering::SeqCst), 3);
        for foreign in foreigners {
            assert_eq!(jobs.finished(foreign, &job).await.unwrap(), confirmed);
        }
        assert_eq!(jobs.finished(owner, &job).await.unwrap(), confirmed);
        assert_eq!(
            backend.cleanup_probes.load(Ordering::SeqCst),
            3,
            "confirmed cleanup is retained proof"
        );
        assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
        assert_eq!(jobs.owner(&job).unwrap(), owner);
        assert_eq!(jobs.cleanup_owner(owner, &job).unwrap(), cleanup_owner);
        fixture.finish().await;
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_settlement_notice_does_not_prevent_invocation_cancellation() {
    let mut fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();

    let notice = fixture.environment.requests.reserve_command_settlement(
        owner,
        "retained-report".into(),
        true,
    );
    fixture.environment.requests.settle_command(
        notice,
        "completed".into(),
        None,
        crate::request::test_support::command_completion("retained-report"),
    );
    assert!(fixture.environment.requests.has_pending_model_notices());

    for index in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        fixture
            .environment
            .deployments
            .try_send(LocalResidentDeployment::Retired {
                actor: ActorRef::first(crate::ActorId(10_000 + index as u64)),
                terminal: ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "test channel filler".into(),
                    diagnostic: None,
                },
            })
            .unwrap();
    }

    let release = async {
        backend.cancel_entered.acquire().await.unwrap().forget();
        assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
        backend.finish.add_permits(1);
    };
    let (cleanup, ()) = tokio::join!(work.cleanup(&fixture.environment, &fixture.kernel), release);
    assert_eq!(
        cleanup.uncertainty(),
        None,
        "attention debt does not retain physical cleanup"
    );
    assert_eq!(work.cleanup_observation().unwrap().uncertainty(), None);
    assert!(fixture.environment.requests.has_pending_model_notices());
    for _ in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        fixture.deployments.recv().await.unwrap();
    }
    let LocalResidentDeployment::ModelNotice(delivery) = fixture.deployments.recv().await.unwrap()
    else {
        panic!("retained notice")
    };
    assert_eq!(delivery.outcome(), crate::ModelNoticeOutcome::Offered);
    assert_eq!(
        work.cleanup(&fixture.environment, &fixture.kernel)
            .await
            .uncertainty(),
        None
    );
    fixture.finish().await;
}

#[tokio::test]
async fn sibling_invocation_cannot_detach_same_actor_command() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let first = InvocationWork::new_neutral(owner, reservation());
    let sibling = InvocationWork::new_neutral(owner, reservation());
    sibling
        .register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();

    assert_eq!(
        first.detach_command(jobs, owner, &job),
        Err(CommandError::CommandUnauthorized)
    );
    sibling.detach_command(jobs, owner, &job).unwrap();
    sibling
        .detach_command(jobs, owner, &job)
        .expect("own detach is idempotent");
    fixture.cleanup(&first).await;
    fixture.cleanup(&sibling).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    backend.finish.add_permits(1);
    tokio::time::timeout(Duration::from_secs(1), jobs.finished(owner, &job))
        .await
        .unwrap()
        .unwrap();
    fixture.finish().await;
}

#[tokio::test]
async fn concurrent_invocation_cleanup_cancels_owned_command_once() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *backend.cancel_gate.lock() = Some(gate.clone());

    tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(fixture.cleanup(&work), fixture.cleanup(&work), async {
            backend.cancel_entered.acquire().await.unwrap().forget();
            tokio::task::yield_now().await;
            gate.add_permits(1);
        },);
    })
    .await
    .expect("concurrent cleanup must share the completed observation");

    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    *backend.cancel_gate.lock() = None;
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_cleanup_preserves_completed_worker_terminal() {
    let fixture = Fixture::start().await;
    let (send, receive) = tokio::sync::oneshot::channel();
    let (worker, task) = crate::spawn_local_actor(None, Owner::new(send))
        .await
        .unwrap();
    let _worker_context = receive.await.unwrap();
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.register_worker(worker.clone()).unwrap();
    let completed = ActorTerminal {
        kind: ActorExitKind::Completed,
        summary: "worker result retained".into(),
        diagnostic: None,
    };
    let shutdown = worker
        .shutdown_with_cleanup(completed.clone())
        .await
        .unwrap();
    assert_eq!(shutdown.terminal, completed);
    assert!(shutdown.cleanup.is_confirmed());
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();

    fixture.cleanup(&work).await;

    assert_eq!(worker.terminal().get(), Some(completed));
    assert!(worker.terminal().cleanup().unwrap().is_confirmed());
    fixture.finish().await;
}

#[test]
fn unconfirmed_invocation_cleanup_preserves_committed_reply_and_receipts() {
    let cleanup = InvocationCleanup {
        commands: vec![InvocationCommandCleanup {
            job: "retained-command".into(),
            result: Some(CommandResult {
                outcome: CommandOutcome::CommandExited(0),
                cleanup: CommandCleanup::CommandRetained,
            }),
            failure: None,
        }],
        ..Default::default()
    };
    let receipt = WorkbenchItemReceipt {
        after_tool: None,
        presentation: None,
        index: 0,
        kind: None,
        span: None,
        source_items: Vec::new(),
        status: WorkbenchItemStatus::Committed,
        output: "committed reply".into(),
        value: None,
        diagnostics: Vec::new(),
        failure_layer: None,
        warnings: Vec::new(),
        installed_bindings: vec!["answer".into()],
        operations: Vec::new(),
        terminal_transfer: None,
    };
    let response = WorkbenchResponse {
        status: WorkbenchRunStatus::Committed,
        summary: Some("reply accepted".into()),
        items: vec![receipt.clone()],
        next_index: 1,
        total: 1,
        publication: None,
    };
    let terminal = ActorTerminal {
        kind: ActorExitKind::Completed,
        summary: "reply complete".into(),
        diagnostic: None,
    };
    for (expected_variant, step) in [
        (0, KernelStep::Continue(response.clone())),
        (1, KernelStep::ContinueLater(response.clone())),
        (
            2,
            KernelStep::Stop {
                output: response.clone(),
                terminal: terminal.clone(),
            },
        ),
    ] {
        let result = retain_invocation_cleanup_summary(Ok(step), cleanup.uncertainty());
        let Ok(step) = result else {
            panic!("committed reply remains successful")
        };
        let (variant, response) = match step {
            KernelStep::Continue(response) => (0, response),
            KernelStep::ContinueLater(response) => (1, response),
            KernelStep::Stop {
                output,
                terminal: actual_terminal,
            } => {
                assert_eq!(actual_terminal, terminal);
                (2, output)
            }
        };
        assert_eq!(variant, expected_variant);
        assert_eq!(response.status, WorkbenchRunStatus::Committed);
        assert_eq!(response.items, vec![receipt.clone()]);
        assert_eq!((response.next_index, response.total), (1, 1));
        let summary = response.summary.unwrap();
        assert!(summary.starts_with("reply accepted\n"));
        assert!(summary.contains("retained-command"));
    }
    assert!(
        cleanup.uncertainty().is_some(),
        "presenting uncertainty cannot settle the typed cleanup observation"
    );
    assert!(matches!(
        &cleanup.commands[0].result,
        Some(CommandResult {
            cleanup: CommandCleanup::CommandRetained,
            ..
        })
    ));
}

#[tokio::test]
async fn invocation_cleanup_cancels_owned_command_once_and_closes_detach() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    work.close();
    assert!(matches!(
        work.detach_command(jobs, owner, &job),
        Err(CommandError::CommandUnavailable(_))
    ));

    fixture.cleanup(&work).await;

    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    assert!(matches!(
        jobs.status(owner, &job).await.unwrap(),
        CommandStatus::CommandFinished(CommandResult {
            cleanup: CommandCleanup::CommandClean,
            ..
        })
    ));
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn interrupted_failed_admission_cleanup_retains_worker_for_retry() {
    let fixture = Fixture::start().await;
    let gate = Arc::new(ShutdownGate {
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        calls: AtomicUsize::new(0),
    });
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = fixture
        .kernel
        .spawn_worker(
            None,
            Owner {
                context: Some(send),
                startup_gate: None,
                shutdown_gate: Some(gate.clone()),
                requests: None,
            },
            crate::WorkerLifetime::ActorOwned,
        )
        .await
        .unwrap();
    let _worker_context = receive.await.unwrap();
    let child = worker.identity();
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.retain_aborted_children(&fixture.kernel, &[child])
        .await;
    assert!(work.owns_worker(child));

    let mut first_cleanup = Box::pin(work.cleanup(&fixture.environment, &fixture.kernel));
    tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            _ = &mut first_cleanup => panic!("worker shutdown is still held"),
            permit = gate.entered.acquire() => permit.unwrap().forget(),
        }
    })
    .await
    .unwrap();
    assert!(work
        .state
        .lock()
        .workers
        .iter()
        .any(|worker| worker.identity() == child));
    assert!(work.cleanup_observation().is_none());
    drop(first_cleanup);
    gate.release.add_permits(1);

    fixture.cleanup(&work).await;

    let cleanup = work.cleanup_observation().unwrap();
    assert_eq!(cleanup.workers.len(), 1);
    assert_eq!(cleanup.workers[0].actor, child);
    assert_eq!(
        cleanup.workers[0].kernel,
        Ok(worker.terminal().cleanup().unwrap())
    );
    assert_eq!(
        worker.terminal().get().unwrap().kind,
        ActorExitKind::Cancelled
    );
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn unresolved_failed_admission_worker_remains_uncertain_across_cleanup_retries() {
    let fixture = Fixture::start().await;
    let missing = ActorRef {
        id: crate::ActorId(fixture.actor.identity().id.0 + 1_000_000),
        incarnation: crate::Incarnation(2),
    };
    assert!(fixture.kernel.resolve(missing).await.unwrap().is_none());
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.retain_aborted_children(&fixture.kernel, &[missing])
        .await;
    for _ in 0..2 {
        let cleanup = tokio::time::timeout(
            Duration::from_secs(1),
            work.cleanup(&fixture.environment, &fixture.kernel),
        )
        .await
        .unwrap();
        assert!(
            cleanup.uncertainty().is_some(),
            "missing worker must remain unconfirmed while its lifecycle owner is unavailable"
        );
        assert!(work.state.lock().unresolved_workers.contains(&missing));
        assert!(work.cleanup_observation().unwrap().uncertainty().is_some());
    }
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_request_cleanup_retains_target_acknowledgment_without_retiring_worker() {
    let mut fixture = Fixture::start().await;
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = fixture
        .kernel
        .spawn_child(None, Owner::new(send))
        .await
        .unwrap();
    let _worker_context = receive.await.unwrap();
    let owner = fixture.actor.identity();
    let target = worker.identity();
    let work = InvocationWork::new_neutral(owner, reservation());
    let requests = &fixture.environment.requests;
    let request = requests.reserve_for_operation(
        owner,
        target,
        "borrowed worker request".into(),
        false,
        Some(work.reservation.clone()),
    );
    crate::request::test_support::admit_destination(requests, owner, request);
    requests.mark_queued(owner, target, request).unwrap();
    requests.present(target, request).unwrap();

    let cleanup = tokio::time::timeout(
        Duration::from_secs(1),
        work.cleanup(&fixture.environment, &fixture.kernel),
    )
    .await
    .unwrap();

    assert!(worker.terminal().get().is_none());
    assert_eq!(cleanup.requests.len(), 1);
    assert_eq!(cleanup.requests[0].request, request);
    assert_eq!(
        cleanup.requests[0].cancellation,
        Ok(crate::CancelRequestOutcome::Requested)
    );
    assert_eq!(
        cleanup.requests[0].target,
        Ok(crate::request::RequestCleanupState::CancellationRequested {
            reason: crate::CancellationReason::RequesterCancelled,
            presented: true,
        })
    );
    assert!(cleanup.uncertainty().is_some());
    assert!(matches!(
        fixture.deployments.try_recv(),
        Ok(LocalResidentDeployment::RequestCancellation { .. })
    ));
    let claim = requests
        .begin_cancellation_acknowledgement(target, request)
        .unwrap();
    requests.finish_cancellation_acknowledgement(claim);

    fixture.cleanup(&work).await;

    assert_eq!(
        work.cleanup_observation().unwrap().requests[0].target,
        Ok(crate::request::RequestCleanupState::TargetClosed)
    );
    assert!(worker.terminal().get().is_none());
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_cleanup_observes_request_closure_after_owned_workers_retire() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let work = InvocationWork::new_neutral(owner, reservation());
    let gate = Arc::new(ShutdownGate {
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        calls: AtomicUsize::new(0),
    });
    let requests = &fixture.environment.requests;
    let mut children = Vec::new();
    let mut pending = Vec::new();
    for index in 0..2 {
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut behavior = Owner::new(send);
        behavior.requests = Some(requests.clone());
        if index == 1 {
            behavior.shutdown_gate = Some(gate.clone());
        }
        let child = fixture
            .kernel
            .spawn_worker_scoped(
                None,
                behavior,
                crate::WorkerLifetime::InvocationOwned,
                work.clone(),
            )
            .await
            .unwrap();
        let _context = receive.await.unwrap();
        let target = child.identity();
        let request = requests.reserve_for_operation(
            owner,
            target,
            "owned worker request".into(),
            false,
            Some(work.reservation.clone()),
        );
        crate::request::test_support::admit_destination(requests, owner, request);
        requests.mark_queued(owner, target, request).unwrap();
        requests.present(target, request).unwrap();
        pending.push(request);
        children.push(child);
    }

    let mut cleanup = Box::pin(work.cleanup(&fixture.environment, &fixture.kernel));
    tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut cleanup => panic!("worker retirement is still held: {result:?}"),
            permit = gate.entered.acquire() => permit.unwrap().forget(),
        }
    })
    .await
    .unwrap();
    assert!(work.cleanup_observation().is_none());
    assert_eq!(
        requests.request_cleanup_state(owner, pending[1]),
        Ok(crate::request::RequestCleanupState::CancellationRequested {
            reason: crate::CancellationReason::RequesterCancelled,
            presented: true,
        })
    );
    gate.release.add_permits(1);
    let cleanup = tokio::time::timeout(Duration::from_secs(1), cleanup)
        .await
        .expect("responsive owned workers finish cleanup");
    assert_eq!(cleanup.requests.len(), 2);
    assert_eq!(cleanup.workers.len(), 2);
    for request in &cleanup.requests {
        assert_eq!(
            request.cancellation,
            Ok(crate::CancelRequestOutcome::Requested)
        );
        assert_eq!(
            request.target,
            Ok(crate::request::RequestCleanupState::TargetClosed)
        );
    }
    assert_eq!(cleanup.uncertainty(), None);
    assert_eq!(work.cleanup_observation().unwrap().uncertainty(), None);
    for child in children {
        assert!(child.terminal().cleanup().unwrap().is_confirmed());
    }
    fixture.finish().await;
}

#[tokio::test]
async fn detached_invocation_request_survives_scope_cleanup_until_target_replies() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let work = InvocationWork::new_neutral(owner, reservation());
    let requests = &fixture.environment.requests;
    let request = requests.reserve_for_operation(
        owner,
        target,
        "detached request".into(),
        false,
        Some(work.reservation.clone()),
    );
    crate::request::test_support::admit_destination(requests, owner, request);
    requests.mark_queued(owner, target, request).unwrap();
    requests.present(target, request).unwrap();
    work.detach_request(requests, owner, request).unwrap();

    fixture.cleanup(&work).await;

    assert!(work.cleanup_observation().unwrap().requests.is_empty());
    assert!(matches!(
        requests.observe_response(owner, request),
        Ok(ResponseObservation::Pending(_))
    ));
    let claim = requests.begin_reply(target, request).unwrap();
    crate::request::test_support::complete_reply(requests, claim, None);
    assert_eq!(
        requests.observe_response(owner, request),
        Ok(ResponseObservation::Ready)
    );
    fixture.finish().await;
}

#[tokio::test]
async fn command_detach_preserves_linked_source_probe_after_invocation_cleanup() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let (probe, probe_backend) = fixture.pending_command().await;
    jobs.set_source_probe(&job, probe.clone()).unwrap();
    let work = InvocationWork::new_neutral(owner, reservation());
    work.register_command_with_jobs(&fixture.environment.commands, &job)
        .unwrap();
    work.register_command_with_jobs(&fixture.environment.commands, &probe)
        .unwrap();
    work.detach_command(jobs, owner, &job).unwrap();

    fixture.cleanup(&work).await;

    for (id, backend) in [(&job, backend), (&probe, probe_backend)] {
        assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
        assert!(!matches!(
            jobs.status(owner, id).await.unwrap(),
            CommandStatus::CommandFinished(_)
        ));
        backend.finish.add_permits(1);
        tokio::time::timeout(Duration::from_secs(1), jobs.finished(owner, id))
            .await
            .unwrap()
            .unwrap();
    }
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn dropped_scoped_worker_start_retains_exact_kernel_and_host_cleanup_uncertainty() {
    let mut fixture = Fixture::start().await;
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    let gate = Arc::new(ShutdownGate {
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        calls: AtomicUsize::new(0),
    });
    let (send, receive) = tokio::sync::oneshot::channel();
    let mut spawning = Box::pin(fixture.kernel.spawn_worker_scoped(
        None,
        Owner {
            context: Some(send),
            startup_gate: Some(gate.clone()),
            shutdown_gate: None,
            requests: None,
        },
        crate::WorkerLifetime::InvocationOwned,
        work.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut spawning => panic!("startup remains held: {result:?}"),
            permit = gate.entered.acquire() => permit.unwrap().forget(),
        }
    })
    .await
    .unwrap();
    let worker_context = receive.await.unwrap();
    let child = worker_context.identity();
    let worker = {
        let state = work.state.lock();
        assert!(state.pending_workers.is_empty());
        assert_eq!(state.workers.len(), 1);
        assert_eq!(state.workers[0].identity(), child);
        state.workers[0].clone()
    };
    work.close();
    drop(spawning);
    // Ractor cancels inline pre_start with the spawn future. A retained handle
    // permits observation; it cannot certify the interrupted startup's cleanup.
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    fixture
        .environment
        .release_tracked
        .store(true, Ordering::Release);
    let cleanup = tokio::time::timeout(
        crate::local_actor::SHUTDOWN_BUDGET + RELEASE_WAIT + Duration::from_secs(1),
        async {
            let (cleanup, ()) =
                tokio::join!(work.cleanup(&fixture.environment, &fixture.kernel), async {
                    let Some(LocalResidentDeployment::Retired { actor, terminal }) =
                        fixture.deployments.recv().await
                    else {
                        panic!("original worker retirement must precede host cleanup")
                    };
                    assert_eq!(actor, child);
                    assert_eq!(terminal.kind, ActorExitKind::Failed);
                    let Some(LocalResidentDeployment::ReleaseAwait(request)) =
                        fixture.deployments.recv().await
                    else {
                        panic!("exact worker cleanup must ask the host for its retained outcome")
                    };
                    assert_eq!(request.actor, child);
                    assert!(request.answer(ResourceRelease::Retained(
                        "startup resource release remains unconfirmed".into()
                    )));
                },);
            cleanup
        },
    )
    .await
    .unwrap();

    assert_eq!(cleanup.workers.len(), 1);
    assert_eq!(cleanup.workers[0].actor, child);
    assert!(!matches!(&cleanup.workers[0].kernel, Ok(outcome) if outcome.is_confirmed()));
    assert_eq!(
        cleanup.workers[0].host,
        Ok(ResourceRelease::Retained(
            "startup resource release remains unconfirmed".into()
        ))
    );
    assert!(cleanup.uncertainty().is_some());
    assert!(work.cleanup_observation().unwrap().uncertainty().is_some());
    assert!(work.owns_worker(worker.identity()));
    fixture.finish().await;
}

#[tokio::test]
async fn closed_invocation_refuses_real_scoped_spawn_before_worker_initialization() {
    let fixture = Fixture::start().await;
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.close();
    let gate = Arc::new(ShutdownGate {
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        calls: AtomicUsize::new(0),
    });
    let (send, receive) = tokio::sync::oneshot::channel();
    let result = fixture
        .kernel
        .spawn_worker_scoped(
            None,
            Owner {
                context: Some(send),
                startup_gate: Some(gate.clone()),
                shutdown_gate: None,
                requests: None,
            },
            crate::WorkerLifetime::InvocationOwned,
            work.clone(),
        )
        .await;

    assert!(result.is_err());
    assert_eq!(gate.calls.load(Ordering::Relaxed), 0);
    assert!(
        receive.await.is_err(),
        "worker start never receives its kernel context"
    );
    assert!(work.state.lock().pending_workers.is_empty());
    assert!(work.state.lock().workers.is_empty());
    fixture.cleanup(&work).await;
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn interrupted_scope_retirement_admission_retries_original_terminal_once() {
    let mut fixture = Fixture::start().await;
    let (send, receive) = tokio::sync::oneshot::channel();
    let (worker, task) = crate::spawn_local_actor(None, Owner::new(send))
        .await
        .unwrap();
    let _worker_context = receive.await.unwrap();
    let child = worker.identity();
    let completed = ActorTerminal {
        kind: ActorExitKind::Completed,
        summary: "original successful worker outcome".into(),
        diagnostic: None,
    };
    let shutdown = worker
        .shutdown_with_cleanup(completed.clone())
        .await
        .unwrap();
    assert!(shutdown.cleanup.is_confirmed());
    task.await.unwrap();
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    work.register_worker(worker.clone()).unwrap();
    fixture
        .environment
        .release_tracked
        .store(true, Ordering::Release);
    let filler = LocalResidentDeployment::Retired {
        actor: fixture.actor.identity(),
        terminal: ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "channel filler".into(),
            diagnostic: None,
        },
    };
    for _ in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        assert!(fixture
            .environment
            .deployments
            .try_send(filler.clone())
            .is_ok());
    }
    assert_eq!(fixture.environment.deployments.capacity(), 0);
    let mut first_cleanup = Box::pin(work.cleanup(&fixture.environment, &fixture.kernel));
    assert!(
        tokio::time::timeout(Duration::from_millis(1), &mut first_cleanup)
            .await
            .is_err(),
        "full retirement admission must wait"
    );
    assert!(!fixture.environment.retired.lock().contains(&child));
    assert!(work.cleanup_observation().is_none());
    assert!(work.owns_worker(child));
    assert_eq!(worker.terminal().get(), Some(completed.clone()));
    drop(first_cleanup);
    for _ in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        let LocalResidentDeployment::Retired { actor, .. } =
            fixture.deployments.try_recv().unwrap()
        else {
            panic!("only filler events are queued")
        };
        assert_eq!(actor, fixture.actor.identity());
    }

    let cleanup = tokio::time::timeout(Duration::from_secs(1), async {
        let (cleanup, ()) =
            tokio::join!(work.cleanup(&fixture.environment, &fixture.kernel), async {
                let Some(LocalResidentDeployment::Retired { actor, terminal }) =
                    fixture.deployments.recv().await
                else {
                    panic!("retry must publish original retirement")
                };
                assert_eq!(actor, child);
                assert_eq!(terminal, completed);
                let Some(LocalResidentDeployment::ReleaseAwait(request)) =
                    fixture.deployments.recv().await
                else {
                    panic!("host cleanup follows retirement admission")
                };
                assert_eq!(request.actor, child);
                assert!(request.answer(ResourceRelease::Released));
            });
        cleanup
    })
    .await
    .unwrap();

    assert_eq!(cleanup.uncertainty(), None);
    assert_eq!(cleanup.workers.len(), 1);
    assert_eq!(cleanup.workers[0].kernel, Ok(shutdown.cleanup));
    assert_eq!(cleanup.workers[0].host, Ok(ResourceRelease::Released));
    assert!(fixture.environment.retired.lock().contains(&child));
    assert!(matches!(
        fixture.deployments.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    fixture.cleanup(&work).await;
    assert!(
        matches!(
            fixture.deployments.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "confirmed cleanup retry must not publish duplicate retirement or host cleanup"
    );
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_cleanup_rolls_back_unsubmitted_and_detached_original_reservations() {
    let mut fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let work = InvocationWork::new_neutral(owner, reservation());
    let sibling = InvocationWork::new_neutral(owner, reservation());
    let requests = &fixture.environment.requests;
    let reserve = |scope: &InvocationWork| {
        requests.reserve_for_operation(
            owner,
            target,
            "unsubmitted reservation".into(),
            false,
            Some(scope.reservation.clone()),
        )
    };
    let original = reserve(&work);
    let detached = reserve(&work);
    let sibling_request = reserve(&sibling);
    work.detach_request(requests, owner, detached).unwrap();
    let (watch, _) = requests
        .register_watch(owner, vec![original, detached])
        .unwrap();
    let subscription = requests.subscribe_watch(owner, watch).unwrap();

    fixture.cleanup(&work).await;

    for request in [original, detached] {
        assert_eq!(
            requests.observe_response(owner, request),
            Err(crate::ReplyError::Stale)
        );
    }
    assert!(matches!(
        requests.observe_response(owner, sibling_request),
        Ok(ResponseObservation::Pending(_))
    ));
    crate::request::test_support::admit_destination(requests, owner, sibling_request);
    requests
        .mark_queued(owner, target, sibling_request)
        .expect("sibling reservation can still be published");
    assert!(work.cleanup_observation().unwrap().requests.is_empty());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), subscription.wait())
            .await
            .unwrap(),
        Ok(crate::request::WatchObservation::Unavailable {
            request: original,
            failure: crate::ResponseFailure::Released,
        })
    );
    let LocalResidentDeployment::ModelNotice(delivery) = fixture.deployments.try_recv().unwrap()
    else {
        panic!("rollback publishes the original named watch's unavailable transition")
    };
    let crate::ModelNotice::Watch(notification) = delivery.notice() else {
        panic!("watch transition")
    };
    assert_eq!(notification.owner, owner);
    assert_eq!(notification.watch, watch);
    assert!(
        matches!(
            fixture.deployments.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "never-published requests must not emit cancellation events"
    );
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn blocked_rollback_notice_survives_confirmed_invocation_cleanup() {
    let mut fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let target = ActorRef::first(crate::ActorId(owner.id.0 + 100));
    let work = InvocationWork::new_neutral(owner, reservation());
    let requests = &fixture.environment.requests;
    let request = requests.reserve_for_operation(
        owner,
        target,
        "unsubmitted request".into(),
        false,
        Some(work.reservation.clone()),
    );
    let (watch, _) = requests.register_watch(owner, vec![request]).unwrap();
    let subscription = requests.subscribe_watch(owner, watch).unwrap();
    let filler = LocalResidentDeployment::Retired {
        actor: owner,
        terminal: ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "channel filler".into(),
            diagnostic: None,
        },
    };
    for _ in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        assert!(fixture
            .environment
            .deployments
            .try_send(filler.clone())
            .is_ok());
    }
    fixture.cleanup(&work).await;
    assert_eq!(
        requests.observe_response(owner, request),
        Err(crate::ReplyError::Stale)
    );
    assert!(requests.has_pending_model_notices());
    assert_eq!(work.cleanup_observation().unwrap().uncertainty(), None);
    assert_eq!(
        subscription.wait().await,
        Ok(crate::request::WatchObservation::Unavailable {
            request,
            failure: crate::ResponseFailure::Released,
        })
    );
    for _ in 0..DEPLOYMENT_CHANNEL_CAPACITY {
        let LocalResidentDeployment::Retired { actor, .. } =
            fixture.deployments.try_recv().unwrap()
        else {
            panic!("only filler events were admitted")
        };
        assert_eq!(actor, owner);
    }

    fixture.cleanup(&work).await;

    let LocalResidentDeployment::ModelNotice(delivery) = fixture.deployments.recv().await.unwrap()
    else {
        panic!("retained publisher must offer the original rollback notice")
    };
    let crate::ModelNotice::Watch(notification) = delivery.notice() else {
        panic!("watch transition")
    };
    assert_eq!(notification.watch, watch);
    assert_eq!(notification.owner, owner);
    assert_eq!(
        notification.transition,
        crate::WatchTransition::Unavailable {
            request,
            failure: crate::ResponseFailure::Released,
        }
    );
    assert_eq!(delivery.outcome(), crate::ModelNoticeOutcome::Offered);
    assert!(work.cleanup_observation().unwrap().requests.is_empty());
    assert!(
        matches!(
            fixture.deployments.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "no duplicate watch notice or never-published request cancellation is queued"
    );
    fixture.cleanup(&work).await;
    assert!(matches!(
        fixture.deployments.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    fixture.finish().await;
}

#[tokio::test]
async fn worker_lifetime_transfer_changes_supervision_and_scope_membership_once() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let root = InvocationWork::new_neutral(owner, reservation());
    let source = root.new_scope().unwrap();
    let destination = root.new_scope().unwrap();
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = fixture
        .kernel
        .spawn_child(None, Owner::new(send))
        .await
        .unwrap();
    let child_context = receive.await.unwrap();
    fixture.environment.actors.lock().insert(
        worker.identity(),
        ResidentActorRecord {
            installed_tools: Arc::default(),
            lifecycle: child_context.lifecycle().clone(),
            fresh_context_seed: None,
            workbench_executions: Arc::default(),
            source_slots: source_slots::SourceSlots::default(),
            interactive_policy_installed: false,
            descriptor: ActorDescriptor::new(
                "retention worker",
                crate::ActorPlacement {
                    session: tidepool_repr::SessionId(71),
                    resource_scope: RealmId::fresh(),
                    lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
                },
            )
            .with_supervisor_parent(owner),
            bound_worktree: None,
            runtime_observation: Default::default(),
            scheduler_root: false,
            displays: Default::default(),
        },
    );
    source.register_worker(worker.clone()).unwrap();
    assert_eq!(
        child_context.supervisor_identity().await.unwrap(),
        Some(owner)
    );
    let transfer = fixture
        .kernel
        .reserve_worker_lifetime_transfer(&worker, true)
        .await
        .unwrap();
    transfer
        .publish(WorkerRetentionPublication::new(
            Some(source.clone()),
            None,
            fixture.environment.actors.clone(),
            owner,
            worker.clone(),
            true,
        ))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(child_context.supervisor_identity().await.unwrap(), None);
    assert!(!source.owns_worker(worker.identity()));
    source.close();
    fixture.cleanup(&source).await;
    assert!(
        worker.terminal().get().is_none(),
        "released worker outlives its source scope"
    );
    let transfer = fixture
        .kernel
        .reserve_worker_lifetime_transfer(&worker, false)
        .await
        .unwrap();
    transfer
        .publish(WorkerRetentionPublication::new(
            None,
            Some(destination.clone()),
            fixture.environment.actors.clone(),
            owner,
            worker.clone(),
            false,
        ))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(
        child_context.supervisor_identity().await.unwrap(),
        Some(owner)
    );
    assert!(destination.owns_worker(worker.identity()));
    let closed = root.new_scope().unwrap();
    closed.close();
    assert_eq!(
        InvocationWork::publish_worker_retention(
            Some(&destination),
            Some(&closed),
            owner,
            worker.clone(),
            || Ok(()),
            |_| {}
        ),
        Err(super::super::agent_retention::AgentRetentionError::AgentRetainOwnerClosed)
    );
    assert!(
        destination.owns_worker(worker.identity()),
        "refused transfer retains original custody"
    );
    fixture.cleanup(&root).await;
    assert!(worker.terminal().get().is_some());
    fixture.finish().await;
}

#[tokio::test]
async fn borrowed_worker_transfer_refuses_before_membership_callback() {
    let fixture = Fixture::start().await;
    let other = Fixture::start().await;
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = fixture
        .kernel
        .spawn_child(None, Owner::new(send))
        .await
        .unwrap();
    let context = receive.await.unwrap();
    let transfer = other
        .kernel
        .reserve_worker_lifetime_transfer(&worker, true)
        .await;
    assert!(matches!(
        transfer,
        Err(crate::local_actor::LifetimeTransferError::Unauthorized)
    ));
    assert_eq!(
        context.supervisor_identity().await.unwrap(),
        Some(fixture.actor.identity())
    );
    other.finish().await;
    fixture.finish().await;
}

#[tokio::test]
async fn abandoned_command_transfer_reservation_preserves_actor_cleanup() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let work = InvocationWork::new_neutral(owner, reservation());
    let (job, backend) = fixture.pending_command().await;
    work.register_command_with_jobs(jobs, &job).unwrap();
    let transfer = jobs
        .reserve_cleanup_owner_transfer(
            &fixture.kernel,
            owner,
            &job,
            &work.resource_cleanup_owner(),
            ResourceCleanupOwner::Run,
        )
        .await
        .unwrap();
    drop(transfer);
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        work.resource_cleanup_owner()
    );
    fixture.cleanup(&work).await;
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn submitted_command_transfer_survives_unpolled_completion_drop() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let (job, backend) = fixture.pending_command().await;
    let transfer = jobs
        .reserve_cleanup_owner_transfer(
            &fixture.kernel,
            owner,
            &job,
            &ResourceCleanupOwner::Actor,
            ResourceCleanupOwner::Run,
        )
        .await
        .unwrap();
    let ((), completion) = transfer.publish(|_| ()).unwrap();
    drop(completion);
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        ResourceCleanupOwner::Run
    );
    let retired = fixture
        .actor
        .shutdown_with_cleanup(ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "command transfer observer dropped".into(),
            diagnostic: None,
        })
        .await
        .unwrap();
    assert!(retired.cleanup.is_confirmed());
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    assert_eq!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Confirmed
    );
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.finish().await;
}

#[tokio::test]
async fn command_transfer_send_refusal_preserves_source_cleanup_before_observer_drop() {
    let fixture = Fixture::start().await;
    let owner = fixture.actor.identity();
    let jobs = &fixture.environment.commands;
    let work = InvocationWork::new_neutral(owner, reservation());
    let (job, backend) = fixture.pending_command().await;
    work.register_command_with_jobs(jobs, &job).unwrap();
    let original = {
        let state = work.state.lock();
        (state.commands.clone(), state.detached_commands.clone())
    };
    let transfer = jobs
        .reserve_cleanup_owner_transfer(
            &fixture.kernel,
            owner,
            &job,
            &work.resource_cleanup_owner(),
            ResourceCleanupOwner::Run,
        )
        .await
        .unwrap();
    fixture.directory.stop_owner_for_test().await;
    let result = work
        .with_admission_state(|state| {
            state.publish_command_transfer(transfer, &job, CommandMembershipChange::Detach)
        })
        .unwrap();
    assert!(matches!(result, Err(CommandError::CommandUnavailable(_))));
    drop(result);
    assert_eq!(
        jobs.cleanup_owner(owner, &job).unwrap(),
        work.resource_cleanup_owner()
    );
    {
        let state = work.state.lock();
        assert_eq!(
            (&state.commands, &state.detached_commands),
            (&original.0, &original.1)
        );
    }
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 0);
    assert!(matches!(
        fixture.directory.shutdown_run_resources().await,
        crate::CleanupComponentOutcome::Unconfirmed(_)
    ));
    jobs.control(owner, &job, crate::command_jobs::CommandControl::Cancel)
        .await
        .unwrap();
    assert_eq!(backend.cancellations.load(Ordering::Relaxed), 1);
    fixture.actor.address().stop(None);
    tokio::time::timeout(Duration::from_secs(1), fixture.task)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), fixture.directory_task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn worker_transfer_refuses_another_parent_in_the_same_run() {
    let fixture = Fixture::start().await;
    let (send, receive) = tokio::sync::oneshot::channel();
    let parent = fixture
        .kernel
        .spawn_child(None, Owner::new(send))
        .await
        .unwrap();
    let parent_context = receive.await.unwrap();
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker = parent_context
        .spawn_child(None, Owner::new(send))
        .await
        .unwrap();
    let worker_context = receive.await.unwrap();
    let result = fixture
        .kernel
        .reserve_worker_lifetime_transfer(&worker, true)
        .await;
    assert!(matches!(
        result,
        Err(crate::local_actor::LifetimeTransferError::Unauthorized)
    ));
    assert_eq!(
        worker_context.supervisor_identity().await.unwrap(),
        Some(parent.identity())
    );
    assert!(worker.terminal().get().is_none());
    fixture.finish().await;
}

#[derive(Default)]
struct InvocationModel {
    prepared: Mutex<Vec<(&'static str, tidepool_repr::PrincipalId)>>,
    started: Arc<AtomicUsize>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    settling: AtomicUsize,
    request_budgets: AtomicUsize,
    settlement_entered: tokio::sync::Notify,
    settlement_gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
    settlement_failure: std::sync::atomic::AtomicBool,
}

impl crate::CellModelBinding for InvocationModel {
    fn begin_request_budget(&self) {
        self.request_budgets.fetch_add(1, Ordering::SeqCst);
    }

    fn prepare(
        &self,
        request: crate::ModelReq,
        principal: tidepool_repr::PrincipalId,
        table: tidepool_repr::DataConTable,
    ) -> tidepool_effect::DeferredEffect {
        assert_eq!(
            table.field_labels_of(tidepool_repr::DataConId(73)),
            Some(["original table".to_owned()].as_slice())
        );
        let verb = match request {
            crate::ModelReq::ModelStartWith(..) => "start",
            crate::ModelReq::ModelResumeWith(..) => "resume",
            crate::ModelReq::ModelAnnotateWith(..) => "annotate",
            crate::ModelReq::ModelCloseWith(..) => "close",
        };
        self.prepared.lock().push((verb, principal));
        let started = self.started.clone();
        let cancelled = self.cancelled.clone();
        tidepool_effect::DeferredEffect::blocking(move || {
            if cancelled.load(Ordering::SeqCst) {
                return Err(tidepool_effect::error::EffectError::Handler(
                    "model invocation is closed".into(),
                ));
            }
            started.fetch_add(1, Ordering::SeqCst);
            Ok(tidepool_effect::Response::new(()))
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn settle(&self) -> BoxFuture<'_, Result<(), tidepool_effect::error::EffectError>> {
        Box::pin(async move {
            self.settling.fetch_add(1, Ordering::SeqCst);
            self.settlement_entered.notify_one();
            let gate = self.settlement_gate.lock().clone();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if self.settlement_failure.swap(false, Ordering::SeqCst) {
                return Err(tidepool_effect::error::EffectError::Handler(
                    "controlled model settlement failure".into(),
                ));
            }
            Ok(())
        })
    }
}

#[derive(Default)]
struct InvocationModelFactory {
    binding: Arc<InvocationModel>,
    bound: Mutex<Vec<(WorkbenchExecutionId, tidepool_repr::PrincipalId)>>,
}

impl crate::CellModelFactory for InvocationModelFactory {
    fn bind(
        &self,
        execution: &WorkbenchExecutionId,
        principal: tidepool_repr::PrincipalId,
        _: &crate::ActorDescriptor,
        context: Option<Arc<dyn crate::HostedContextBinding>>,
    ) -> Arc<dyn crate::CellModelBinding> {
        assert!(
            context.is_none(),
            "ordinary invocations acquire no hosted context mutation authority"
        );
        self.bound.lock().push((execution.clone(), principal));
        self.binding.clone()
    }
}

fn model_descriptor(operation: exomonad_tool::ModelOperation) -> crate::ActorDescriptor {
    let identity = crate::AdmittedModelIdentity::new(
        "catalog".into(),
        "deepseek".into(),
        "provider".into(),
        crate::Model::DeepSeekFlash,
    )
    .unwrap();
    let grant = crate::ModelGrant::new(
        crate::ModelPermission {
            operation,
            family: crate::ModelFamily::DeepSeek,
        },
        identity,
        vec![crate::Reasoning::DeepSeekReasoning(
            crate::DeepSeekReasoning::DeepSeekHigh,
        )],
    )
    .unwrap();
    crate::ActorDescriptor::new(
        "ordinary model invocation",
        crate::ActorPlacement {
            session: tidepool_repr::SessionId(17),
            resource_scope: RealmId::ROOT,
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    )
    .with_capabilities(
        crate::ActorCapabilities::default()
            .with_model_permissions(crate::ModelPermissions::new(vec![grant]).unwrap()),
    )
}

#[test]
fn ordinary_model_binding_requires_grant_and_original_active_owner() {
    let actor = ActorRef::first(crate::ActorId(17));
    let factory = InvocationModelFactory::default();
    let work = InvocationWork::new_neutral(actor, reservation());
    assert!(work
        .bind_model(
            Some(&factory),
            &model_descriptor(exomonad_tool::ModelOperation::SpawnAgent)
        )
        .is_none());
    assert!(factory.bound.lock().is_empty());
    let descriptor = model_descriptor(exomonad_tool::ModelOperation::ModelCall);
    let first = work.bind_model(Some(&factory), &descriptor).unwrap();
    assert!(Arc::ptr_eq(
        &first,
        &work.bind_model(Some(&factory), &descriptor).unwrap()
    ));
    assert_eq!(
        *factory.bound.lock(),
        [(WorkbenchExecutionId::from_digest([7; 16]), actor.into())]
    );
    work.close();
    assert!(factory.binding.cancelled.load(Ordering::SeqCst));
    assert!(work.bind_model(Some(&factory), &descriptor).is_none());
    assert_eq!(factory.bound.lock().len(), 1);
    assert!(Arc::strong_count(&first) > 1);
    drop(work);
    assert!(factory.binding.cancelled.load(Ordering::SeqCst));
}

#[tokio::test]
async fn actor_and_record_model_steps_borrow_one_invocation_binding() {
    let fixture = Fixture::start().await;
    let actor = fixture.actor.identity();
    let descriptor = model_descriptor(exomonad_tool::ModelOperation::ModelCall);
    let context = descriptor.session_context(actor);
    for tool in [false, true] {
        let factory = InvocationModelFactory::default();
        let work = InvocationWork::new_neutral(actor, RequestReservationOwner::Scope(0));
        let retained = work.bind_model(Some(&factory), &descriptor).unwrap();
        let base = if tool {
            CurrentEffectOwner::Tool {
                issued_snapshot: None,
                work: work.clone(),
                publication: CheckpointPublication::Resident,
                control: crate::WorkbenchExecutionControl::untracked(),
            }
        } else {
            CurrentEffectOwner::Actor {
                callback_scope: None,
                issued_snapshot: None,
                ephemeral_work: work.clone(),
                publication: CheckpointPublication::Resident,
                reservation_owner: None,
                control: None,
            }
        };
        let scope = work.new_scope().unwrap();
        assert!(scope.bind_model(Some(&factory), &descriptor).is_none());
        let owner = CurrentEffectOwner::Scoped {
            base: Box::new(base),
            scope: scope.clone(),
            wait_control: None,
        };
        let value = || tidepool_bridge::HaskellValue::Con(tidepool_repr::DataConId(73), Vec::new());
        let family = tidepool_bridge_effects::ModelFamilyWitness::DeepSeekWitness;
        for request in [
            crate::ModelReq::ModelStartWith(family, value()),
            crate::ModelReq::ModelResumeWith(family, "invocation".into(), "call".into(), value()),
            crate::ModelReq::ModelAnnotateWith(
                family,
                "invocation".into(),
                "operation".into(),
                value(),
            ),
            crate::ModelReq::ModelCloseWith(family, "invocation".into()),
        ] {
            let mut table = tidepool_repr::DataConTable::new();
            table.set_field_labels(tidepool_repr::DataConId(73), vec!["original table".into()]);
            let ResidentActorBoundary::External { work: effect, .. } = prepare_execution_effect(
                &context,
                &owner,
                ResidentActorBoundary::Model {
                    continuation: ResidentHole::plain("model"),
                    request,
                    table,
                },
            ) else {
                panic!("ordinary model operations use the existing continuation route")
            };
            let tidepool_effect::DeferredEffect::Blocking(effect) = effect else {
                panic!("controlled model operation")
            };
            effect.into_inner().unwrap()().unwrap();
        }
        assert_eq!(
            *factory.binding.prepared.lock(),
            ["start", "resume", "annotate", "close"].map(|verb| (verb, actor.into()))
        );
        assert_eq!(factory.binding.started.load(Ordering::SeqCst), 4);
        assert_eq!(factory.bound.lock().len(), 1);
        fixture.cleanup(&scope).await;
        assert!(
            !factory.binding.cancelled.load(Ordering::SeqCst),
            "nested scope cleanup does not end its outer invocation's model"
        );
        fixture.cleanup(&work).await;
        assert!(factory.binding.cancelled.load(Ordering::SeqCst));
        assert_eq!(factory.binding.settling.load(Ordering::SeqCst), 1);
        let mut table = tidepool_repr::DataConTable::new();
        table.set_field_labels(tidepool_repr::DataConId(73), vec!["original table".into()]);
        let ResidentActorBoundary::External { work: refused, .. } = prepare_execution_effect(
            &context,
            &owner,
            ResidentActorBoundary::Model {
                continuation: ResidentHole::plain("closed-model"),
                request: crate::ModelReq::ModelStartWith(family, value()),
                table,
            },
        ) else {
            panic!("closed model refusal uses the ordinary continuation route")
        };
        let tidepool_effect::DeferredEffect::Blocking(refused) = refused else {
            panic!("controlled closed model operation")
        };
        assert!(refused.into_inner().unwrap()().is_err());
        assert_eq!(
            factory.binding.started.load(Ordering::SeqCst),
            4,
            "a retained closed binding cannot start another provider operation"
        );

        assert!(Arc::strong_count(&retained) > 1);
    }
    fixture.finish().await;
}

#[tokio::test]
async fn invocation_model_cleanup_awaits_retained_binding_and_preserves_uncertainty() {
    let fixture = Fixture::start().await;
    let factory = InvocationModelFactory::default();
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    let retained = work
        .bind_model(
            Some(&factory),
            &model_descriptor(exomonad_tool::ModelOperation::ModelCall),
        )
        .unwrap();
    let gate = Arc::new(tokio::sync::Notify::new());
    *factory.binding.settlement_gate.lock() = Some(gate.clone());
    factory
        .binding
        .settlement_failure
        .store(true, Ordering::SeqCst);
    let refused = {
        let settling = work.cleanup(&fixture.environment, &fixture.kernel);
        tokio::pin!(settling);
        tokio::select! {
            _ = factory.binding.settlement_entered.notified() => {}
            completed = &mut settling => panic!("cleanup completed before held model settlement: {completed:?}"),
        }
        assert!(futures_util::poll!(&mut settling).is_pending());
        assert!(factory.binding.cancelled.load(Ordering::SeqCst));
        assert_eq!(factory.binding.settling.load(Ordering::SeqCst), 1);
        assert!(
            work.cleanup_observation().is_none(),
            "cancellation has not established settlement"
        );
        *factory.binding.settlement_gate.lock() = None;
        gate.notify_waiters();
        settling.await
    };
    assert!(refused
        .uncertainty()
        .unwrap()
        .contains("controlled model settlement failure"));
    assert!(work.cleanup_observation().unwrap().uncertainty().is_some());
    fixture.cleanup(&work).await;
    assert_eq!(factory.binding.settling.load(Ordering::SeqCst), 2);
    fixture.cleanup(&work).await;
    assert_eq!(
        factory.binding.settling.load(Ordering::SeqCst),
        2,
        "confirmed owner cleanup is reused"
    );
    assert!(Arc::strong_count(&retained) > 1);
    fixture.finish().await;
}

#[tokio::test(start_paused = true)]
async fn invocation_model_settlement_timeout_retains_its_original_owner() {
    let fixture = Fixture::start().await;
    let factory = InvocationModelFactory::default();
    let work = InvocationWork::new_neutral(fixture.actor.identity(), reservation());
    let retained = work
        .bind_model(
            Some(&factory),
            &model_descriptor(exomonad_tool::ModelOperation::ModelCall),
        )
        .unwrap();
    *factory.binding.settlement_gate.lock() = Some(Arc::new(tokio::sync::Notify::new()));
    let cleanup = {
        let cleanup = work.cleanup(&fixture.environment, &fixture.kernel);
        tokio::pin!(cleanup);
        tokio::select! {
            _ = factory.binding.settlement_entered.notified() => {}
            completed = &mut cleanup => panic!("cleanup completed before held model settlement: {completed:?}"),
        }
        assert!(futures_util::poll!(&mut cleanup).is_pending());
        assert!(work.cleanup_observation().is_none());
        tokio::time::advance(RELEASE_WAIT).await;
        cleanup.await
    };
    assert!(cleanup
        .uncertainty()
        .unwrap()
        .contains("model cleanup remains unconfirmed after 20s observation budget"));
    assert!(factory.binding.cancelled.load(Ordering::SeqCst));
    assert!(Arc::ptr_eq(&retained, &work.model().unwrap()));
    assert_eq!(factory.bound.lock().len(), 1);
    *factory.binding.settlement_gate.lock() = None;
    fixture.cleanup(&work).await;
    assert_eq!(factory.binding.settling.load(Ordering::SeqCst), 2);
    assert_eq!(
        factory.bound.lock().len(),
        1,
        "settlement retry cannot rebind or renew the invocation allowance"
    );
    fixture.finish().await;
}

#[tokio::test]
async fn native_rpc_model_budget_ingress_preserves_existing_execution_allowances() {
    let fixture = Fixture::start().await;
    let actor = fixture.actor.identity();
    let factory = Arc::new(InvocationModelFactory::default());
    let mut environment = fixture.environment.clone();
    environment.cell_model_factory = Some(factory.clone());
    let descriptor = model_descriptor(exomonad_tool::ModelOperation::ModelCall);
    let mut behavior = ResidentKernelBehavior::with_boot(
        descriptor.clone(),
        environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    behavior.begin_native_request_model_budget(actor);
    assert_eq!(factory.binding.request_budgets.load(Ordering::SeqCst), 1);
    assert_eq!(factory.bound.lock().len(), 1);
    crate::resident_workbench::with_execution_control(
        crate::WorkbenchExecutionControl::untracked(),
        async {
            behavior.begin_native_request_model_budget(actor);
        },
    )
    .await;
    assert_eq!(factory.binding.request_budgets.load(Ordering::SeqCst), 1);
    behavior.active_route_reservation_owner =
        Some(RequestReservationOwner::Route(crate::WatchId(701)));
    behavior.begin_native_request_model_budget(actor);
    assert_eq!(factory.binding.request_budgets.load(Ordering::SeqCst), 1);
    assert_eq!(
        factory.bound.lock().len(),
        1,
        "borrowed execution boundaries cannot allocate another model binding"
    );
    behavior.active_route_reservation_owner = None;
    behavior.begin_native_request_model_budget(actor);
    assert_eq!(factory.binding.request_budgets.load(Ordering::SeqCst), 2);
    assert_eq!(
        factory.bound.lock().len(),
        1,
        "the next RPC refreshes its allowance on the retained service"
    );
    let denied = ResidentKernelBehavior::with_boot(
        descriptor.with_capabilities(crate::ActorCapabilities::default()),
        environment,
        ResidentBoot::Workbench,
        Vec::new(),
    );
    denied.begin_native_request_model_budget(actor);
    assert_eq!(factory.binding.request_budgets.load(Ordering::SeqCst), 2);
    assert_eq!(
        factory.bound.lock().len(),
        1,
        "an ungranted native request cannot bind a model service"
    );
    fixture.finish().await;
}

mod form_source_admission {
    use super::*;
    use crate::forms::{FormAdmissionError, FormCleanup, FormHost, FormPublication};
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    use tidepool_bridge_effects::{FormAttempt, FormCause, FormTransition};
    use tidepool_runtime::session::{
        PersistentSession, RuntimeLexicalScopeLease, SourceAdmissionError,
    };

    #[derive(Default)]
    struct Host {
        opens: AtomicUsize,
        closes: AtomicUsize,
        fail_open: AtomicUsize,
        panic_open: AtomicUsize,
        work: Mutex<Option<std::sync::Weak<InvocationWork>>>,
    }
    impl FormHost for Host {
        fn changed(&self) -> BoxFuture<'static, Result<(), FormCause>> {
            Box::pin(std::future::pending())
        }
        fn open(
            &self,
            _: &FormPublication,
            mount: &str,
            _: &serde_json::Value,
        ) -> Result<(), FormCause> {
            let work = self
                .work
                .lock()
                .as_ref()
                .and_then(std::sync::Weak::upgrade)
                .unwrap();
            let state = work
                .state
                .try_lock()
                .expect("invocation guard must be released before host IO");
            assert!(
                state.forms.iter().any(|form| form.mount == mount),
                "pending membership precedes the host effect"
            );
            drop(state);
            self.opens.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                self.panic_open.load(Ordering::SeqCst),
                0,
                "host panics after effect"
            );
            if self.fail_open.load(Ordering::SeqCst) != 0 {
                return Err(FormCause::FormTransportFailed(
                    "effect recorded before failure".into(),
                ));
            }
            Ok(())
        }
        fn attempt(&self, _: ActorRef, _: &str) -> Result<Option<FormAttempt>, FormCause> {
            Ok(None)
        }
        fn reject(
            &self,
            _: ActorRef,
            _: &str,
            _: &str,
            _: &serde_json::Value,
        ) -> Result<FormTransition, FormCause> {
            Ok(FormTransition::FormApplied)
        }
        fn commit(
            &self,
            _: ActorRef,
            _: &str,
            _: &str,
            _: &serde_json::Value,
        ) -> Result<FormTransition, FormCause> {
            Ok(FormTransition::FormApplied)
        }
        fn close(&self, _: ActorRef, _: &str) -> Result<(), FormCause> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn display(
            &self,
            _: &FormPublication,
            _: u64,
            _: &serde_json::Value,
        ) -> Result<(), FormCause> {
            Ok(())
        }
    }
    fn source(
        parent: Option<Arc<RuntimeLexicalScopeLease>>,
    ) -> (PersistentSession, SourceDependency) {
        let mut session = PersistentSession::new(None, 1024);
        let scope = session.mint_notebook_scope_with_lease(parent).unwrap();
        let world = BootstrapWorld::new(None);
        world.adopt_scope(scope).unwrap();
        (session, SourceDependency::World(world))
    }

    #[test]
    fn form_registration_uses_original_source_before_effects_and_retains_attempts() {
        let actor = ActorRef::first(crate::ActorId(811));
        let work = InvocationWork::new_neutral(actor, reservation());
        let publication = FormPublication {
            actor,
            operation: None,
        };
        let descriptor = serde_json::json!({});
        let (original, source_a) = source(None);
        let (_recipient, source_b) = source(None);
        let host = Arc::new(Host::default());
        *host.work.lock() = Some(Arc::downgrade(&work));
        let first =
            FormCleanup::new(actor, "first".into(), host.clone(), source_a.clone()).unwrap();
        work.admit_form(first.clone(), &publication, &descriptor, None)
            .unwrap();
        assert_eq!(host.opens.load(Ordering::SeqCst), 1);
        assert_eq!(work.state.lock().forms.len(), 1);
        let scope = source_a.source_lease().unwrap();
        let late = FormCleanup::new(actor, "late".into(), host.clone(), source_a.clone()).unwrap();
        let fence = scope.source_admission().fence().unwrap();
        assert!(matches!(
            work.admit_form(late, &publication, &descriptor, None),
            Err(FormAdmissionError::Source(
                SourceAdmissionError::Closed { .. }
            ))
        ));
        assert_eq!(host.opens.load(Ordering::SeqCst), 1);
        assert_eq!(work.state.lock().forms.len(), 1);
        first.close().unwrap();
        assert!(first.is_closed());
        assert_eq!(host.closes.load(Ordering::SeqCst), 1);
        assert_eq!(fence.pending_claims(), 0);
        // B remains independently authorized; it cannot refresh A's authority.
        let second =
            FormCleanup::new(actor, "independent".into(), host.clone(), source_b.clone()).unwrap();
        work.admit_form(second.clone(), &publication, &descriptor, None)
            .unwrap();
        assert_eq!(host.opens.load(Ordering::SeqCst), 2);
        second.close().unwrap();
        fence
            .reopen_with(scope.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        let (_child, child) = source(Some(scope.clone()));
        let pending =
            FormCleanup::new(actor, "external-stale".into(), host.clone(), child).unwrap();
        drop(original);
        assert!(matches!(
            work.admit_form(pending, &publication, &descriptor, None),
            Err(FormAdmissionError::Source(
                SourceAdmissionError::StaleSourceLease
            ))
        ));
        assert_eq!(host.opens.load(Ordering::SeqCst), 2);
        assert_eq!(work.state.lock().forms.len(), 2);

        for panic in [false, true] {
            host.fail_open.store(usize::from(!panic), Ordering::SeqCst);
            host.panic_open.store(usize::from(panic), Ordering::SeqCst);
            let form = FormCleanup::new(
                actor,
                format!("attempted-{panic}"),
                host.clone(),
                source_b.clone(),
            )
            .unwrap();
            let before = work.state.lock().forms.len();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                work.admit_form(form.clone(), &publication, &descriptor, None)
            }));
            if panic {
                assert!(result.is_err());
            } else {
                assert!(matches!(
                    result.unwrap(),
                    Err(FormAdmissionError::Form(FormCause::FormTransportFailed(_)))
                ));
            }
            assert_eq!(
                work.state.lock().forms.len(),
                before + 1,
                "attempted host effect keeps exact membership"
            );
            assert!(Arc::ptr_eq(work.state.lock().forms.last().unwrap(), &form));
            assert!(!form.is_closed());
            form.close().unwrap();
            assert!(form.is_closed());
        }
        assert_eq!(host.opens.load(Ordering::SeqCst), 4);
        assert_eq!(host.closes.load(Ordering::SeqCst), 4);
        let cancelled = crate::WorkbenchExecutionControl::untracked();
        cancelled.request_cancellation();
        let before = work.state.lock().forms.len();
        let form = FormCleanup::new(actor, "cancelled".into(), host.clone(), source_b).unwrap();
        assert!(matches!(
            work.admit_form(form, &publication, &descriptor, Some(&cancelled)),
            Err(FormAdmissionError::Form(FormCause::FormClosed))
        ));
        assert_eq!(work.state.lock().forms.len(), before);
        assert_eq!(host.opens.load(Ordering::SeqCst), 4);
    }
}
#[test]
fn selecting_source_is_shared_with_scopes_and_cannot_change_issuer() {
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    let actor = ActorRef::first(crate::ActorId(1));
    let work = InvocationWork::new_selecting(actor, reservation());
    let scope = work.new_scope().unwrap();
    assert!(matches!(scope.source_observation(), None));
    let issued = SourceDependency::World(BootstrapWorld::new(None));
    work.bind_source(issued.clone()).unwrap();
    assert!(
        matches!(scope.source_observation(), Some(crate::termination::ExecutionSourceOrigin::Actor(source)) if source == &issued)
    );
    scope.bind_source(issued.clone()).unwrap();
    assert!(matches!(
        scope.bind_source(SourceDependency::World(BootstrapWorld::new(None))),
        Err(super::InvocationSourceBindingError::DifferentSource)
    ));
    assert!(
        matches!(work.source_observation(), Some(crate::termination::ExecutionSourceOrigin::Actor(source)) if source == &issued)
    );
}

#[test]
fn neutral_resource_custody_cannot_be_relabelled_as_source_execution() {
    use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
    let actor = ActorRef::first(crate::ActorId(1));
    let work = InvocationWork::new_neutral(actor, reservation());
    let scope = work.new_scope().unwrap();
    assert!(matches!(
        scope.bind_source(SourceDependency::World(BootstrapWorld::new(None))),
        Err(super::InvocationSourceBindingError::NeutralOwner)
    ));
    assert!(matches!(
        work.source_observation(),
        Some(crate::termination::ExecutionSourceOrigin::Neutral)
    ));
}

#[test]
fn original_execution_origin_binds_exact_issuer_and_keeps_cleanup_observable_after_fence() {
    use crate::termination::{ExecutionSourceBindingError, ExecutionSourceOrigin};
    let actor = ActorRef::first(crate::ActorId(1));
    let mut session = tidepool_runtime::session::PersistentSession::new(None, 1024);
    let original_scope = session.mint_notebook_scope_with_lease(None).unwrap();
    let original = original_scope.original_source().clone();
    let foreign_scope = session.mint_notebook_scope_with_lease(None).unwrap();
    let foreign = foreign_scope.original_source().clone();
    let work = InvocationWork::new_selecting(actor, reservation());
    let scope = work.new_scope().unwrap();
    work.bind_original_source(original.clone()).unwrap();
    scope.bind_original_source(original.clone()).unwrap();
    assert!(
        matches!(scope.source_observation(), Some(ExecutionSourceOrigin::Original(source)) if Arc::ptr_eq(source, &original))
    );
    assert!(matches!(
        work.bind_original_source(foreign),
        Err(ExecutionSourceBindingError::DifferentSource)
    ));
    let neutral = InvocationWork::new_neutral(actor, reservation());
    assert!(matches!(
        neutral.bind_original_source(original.clone()),
        Err(ExecutionSourceBindingError::NeutralOwner)
    ));
    let fence = original.source_admission().fence().unwrap();
    assert!(
        scope.source_observation().is_some(),
        "retained cleanup observation does not require fresh admission"
    );
    let late = InvocationWork::new_selecting(actor, reservation());
    assert!(matches!(
        late.bind_original_source(original),
        Err(ExecutionSourceBindingError::Admission(_))
    ));
    assert!(
        late.source_observation().is_none(),
        "refusal cannot publish guessed provenance"
    );
    drop(fence);
}
