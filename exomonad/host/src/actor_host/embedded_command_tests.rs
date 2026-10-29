use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use exomonad_actor::{ActorGraphNode, ActorId, ActorRef, ActorWorkbenchPosture, Incarnation};
use harness::{
    embedding::{
        AdmissionGuard, ClientOperationId, Conversation, EmbeddedError, EmbeddedRoundId, HostActor,
        HostControl, HostControlError, HostIdentity,
    },
    model::AgentPath,
    server::{ClientCommand, CommandControl, CommandReceiptOutcome, HostCommand},
    store::Store,
};
use serde_json::Value;

use super::*;

struct TestLease;

impl AdmissionGuard for TestLease {}

struct TestHost {
    identity: HostIdentity,
    wakes: AtomicUsize,
    admissions: AtomicUsize,
    uncertain_retire: std::sync::atomic::AtomicBool,
    controls: std::sync::Mutex<Vec<HostControl>>,
    fail_retire: std::sync::atomic::AtomicBool,
    retire_entered: tokio::sync::Notify,
    retire_ack: std::sync::Mutex<Option<oneshot::Receiver<()>>>,
}

#[async_trait::async_trait]
impl HostActor for TestHost {
    fn identity(&self) -> &HostIdentity {
        &self.identity
    }

    async fn admit(&self) -> Result<Box<dyn AdmissionGuard>, EmbeddedError> {
        self.admissions.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(TestLease))
    }

    async fn tool_surface(&self) -> Result<Arc<harness::embedding::ToolSurface>, EmbeddedError> {
        Err(EmbeddedError::Surface("not used in routing test".into()))
    }

    async fn wake(&self, _envelope_id: i64) -> Result<(), String> {
        self.wakes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn control(&self, control: HostControl) -> Result<Value, HostControlError> {
        let refuse_retire =
            matches!(&control, HostControl::Retire) && self.fail_retire.load(Ordering::Relaxed);
        let retiring = matches!(&control, HostControl::Retire);
        self.controls
            .lock()
            .expect("test host control mutex")
            .push(control);
        if retiring {
            self.retire_entered.notify_one();
            let acknowledgment = self.retire_ack.lock().unwrap().take();
            if let Some(acknowledgment) = acknowledgment {
                acknowledgment
                    .await
                    .map_err(|_| HostControlError::Unconfirmed("retirement owner lost".into()))?;
            }
        }
        if self.uncertain_retire.load(Ordering::Relaxed) {
            Err(HostControlError::Unconfirmed(
                "retirement acknowledgment lost".into(),
            ))
        } else if refuse_retire {
            Err(HostControlError::Refused("retirement refused".into()))
        } else {
            Ok(serde_json::json!({ "requested": true }))
        }
    }
}

struct RoutingFixture {
    store: Arc<Store>,
    projection: embedded_projection::EmbeddedProjection,
    nodes: Vec<ActorGraphNode>,
    live: BTreeSet<ActorRef>,
    conversations: HashMap<ActorRef, Arc<Conversation>>,
    hosts: HashMap<ActorRef, Arc<TestHost>>,
    lifecycle: embedded_projection::LifecycleSender,
    lifecycle_rx: tokio::sync::watch::Receiver<embedded_projection::LifecycleState>,
}

impl RoutingFixture {
    async fn new() -> Self {
        let store = Arc::new(Store::memory().expect("memory store"));
        let root_actor = actor(99);
        let first = actor(1);
        let second = actor(2);
        let root_identity = identity("run", "/root", root_actor);
        let first_identity = identity("run", "/root/1", first);
        let second_identity = identity("run", "/root/2", second);
        let root_host = Arc::new(TestHost {
            identity: root_identity.clone(),
            wakes: AtomicUsize::new(0),
            admissions: AtomicUsize::new(0),
            uncertain_retire: std::sync::atomic::AtomicBool::new(false),
            controls: std::sync::Mutex::new(Vec::new()),
            fail_retire: std::sync::atomic::AtomicBool::new(false),
            retire_entered: tokio::sync::Notify::new(),
            retire_ack: std::sync::Mutex::new(None),
        });
        let first_host = Arc::new(TestHost {
            identity: first_identity.clone(),
            wakes: AtomicUsize::new(0),
            admissions: AtomicUsize::new(0),
            uncertain_retire: std::sync::atomic::AtomicBool::new(false),
            controls: std::sync::Mutex::new(Vec::new()),
            fail_retire: std::sync::atomic::AtomicBool::new(false),
            retire_entered: tokio::sync::Notify::new(),
            retire_ack: std::sync::Mutex::new(None),
        });
        let second_host = Arc::new(TestHost {
            identity: second_identity.clone(),
            wakes: AtomicUsize::new(0),
            admissions: AtomicUsize::new(0),
            uncertain_retire: std::sync::atomic::AtomicBool::new(false),
            controls: std::sync::Mutex::new(Vec::new()),
            fail_retire: std::sync::atomic::AtomicBool::new(false),
            retire_entered: tokio::sync::Notify::new(),
            retire_ack: std::sync::Mutex::new(None),
        });
        let root = AgentPath("/root".into());
        let root_conversation = Arc::new(
            Conversation::attach(store.clone(), root_host.clone(), None)
                .await
                .expect("attach root host"),
        );
        let first_conversation = Arc::new(
            Conversation::attach(store.clone(), first_host.clone(), Some(&root))
                .await
                .expect("attach first host"),
        );
        let second_conversation = Arc::new(
            Conversation::attach(store.clone(), second_host.clone(), Some(&root))
                .await
                .expect("attach second host"),
        );
        let mut projection = embedded_projection::EmbeddedProjection::default();
        projection.attached(root_actor, &root_identity);
        projection.attached(first, &first_identity);
        projection.attached(second, &second_identity);
        let (lifecycle, lifecycle_rx) = embedded_projection::LifecycleSender::channel();

        Self {
            store,
            projection,
            nodes: vec![
                model_node(root_actor),
                model_node(first),
                model_node(second),
            ],
            live: BTreeSet::from([root_actor, first, second]),
            conversations: HashMap::from([
                (root_actor, root_conversation),
                (first, first_conversation),
                (second, second_conversation),
            ]),
            hosts: HashMap::from([
                (root_actor, root_host),
                (first, first_host),
                (second, second_host),
            ]),
            lifecycle,
            lifecycle_rx,
        }
    }

    async fn dispatch(&self, _description: &str, command: ClientCommand) -> CommandReceiptOutcome {
        let ClientCommand::Host {
            operation_id,
            command,
        } = command
        else {
            panic!("routing fixtures require exact embedded host commands");
        };
        self.store
            .enqueue_embedded_command(operation_id, &command)
            .unwrap();
        dispatch_embedded_browser_command(
            operation_id,
            &command,
            &self.store,
            "run",
            &self.nodes,
            &self.live,
            &self.projection,
            |actor| self.conversations.get(&actor).cloned(),
            &self.lifecycle,
        )
        .await
        .unwrap()
        .expect("command settled")
        .outcome
    }
}

fn actor(id: u64) -> ActorRef {
    ActorRef {
        id: ActorId(id),
        incarnation: Incarnation::FIRST,
    }
}

fn new_operation() -> ClientOperationId {
    ClientOperationId(uuid::Uuid::new_v4())
}

fn identity(run: &str, path: &str, actor: ActorRef) -> HostIdentity {
    HostIdentity {
        run: run.into(),
        actor: AgentPath(path.into()),
        incarnation: actor.incarnation.0.to_string(),
    }
}

fn model_node(actor: ActorRef) -> ActorGraphNode {
    ActorGraphNode {
        actor,
        label: format!("actor-{}", actor.id.0),
        model_actor: true,
        creator: None,
        supervisor_parent: None,
        context_parent: None,
        lifecycle: Some(exomonad_actor::ActorLifecycle::Live),
        workbench: ActorWorkbenchPosture::Idle,
        form_waits: vec![],
        provider_thread: None,
        provider_turn: None,
        provider_observation_stale: false,
        bound_worktree: None,
        active_requests: Vec::new(),
        queued_requests: Vec::new(),
    }
}

#[tokio::test]
async fn production_dispatch_admits_input_only_to_the_exact_actor() {
    let fixture = RoutingFixture::new().await;
    let first = actor(1);
    let second = actor(2);
    let target = fixture.hosts[&second].identity.clone();

    let outcome = fixture
        .dispatch(
            "input-1",
            ClientCommand::Host {
                operation_id: new_operation(),
                command: HostCommand::Input {
                    target: target.clone(),
                    text: "hello child".into(),
                },
            },
        )
        .await;

    assert!(matches!(
        outcome,
        CommandReceiptOutcome::Admitted {
            target: Some(actual),
            envelope_id,
            wake_error: None,
            continuation: Some(harness::embedding::InputContinuation::Queued),
        } if actual == target && envelope_id.get() > 0
    ));
    assert_eq!(fixture.hosts[&first].wakes.load(Ordering::Relaxed), 0);
    assert_eq!(fixture.hosts[&second].wakes.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn production_dispatch_refuses_wrong_run_and_incarnation_before_admission() {
    let fixture = RoutingFixture::new().await;
    let host = &fixture.hosts[&actor(2)];
    let identity = host.identity.clone();
    let mut wrong_run = identity.clone();
    wrong_run.run = "other-run".into();
    let mut wrong_incarnation = identity.clone();
    wrong_incarnation.incarnation = "2".into();

    for target in [wrong_run, wrong_incarnation] {
        let outcome = fixture
            .dispatch(
                "invalid-target",
                ClientCommand::Host {
                    operation_id: new_operation(),
                    command: HostCommand::Input {
                        target: target.clone(),
                        text: "must not wake".into(),
                    },
                },
            )
            .await;
        assert!(matches!(
            outcome,
            CommandReceiptOutcome::Refused {
                target: Some(actual),
                ..
            } if actual == target
        ));
    }
    assert_eq!(host.wakes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn production_dispatch_routes_interrupt_and_retire_to_their_exact_actors() {
    let fixture = RoutingFixture::new().await;
    let first = actor(1);
    let second = actor(2);
    let first_identity = fixture.hosts[&first].identity.clone();
    let second_identity = fixture.hosts[&second].identity.clone();

    let interrupted = fixture
        .dispatch(
            "interrupt-2",
            ClientCommand::Host {
                operation_id: new_operation(),
                command: HostCommand::Interrupt {
                    expected_round: EmbeddedRoundId(uuid::Uuid::new_v4()),
                    target: second_identity.clone(),
                },
            },
        )
        .await;
    assert!(matches!(
        interrupted,
        CommandReceiptOutcome::ControlRequested {
            target,
            control: CommandControl::Interrupt,
        } if target == second_identity
    ));

    let retired = fixture
        .dispatch(
            "retire-1",
            ClientCommand::Host {
                operation_id: new_operation(),
                command: HostCommand::Retire {
                    target: first_identity.clone(),
                },
            },
        )
        .await;
    assert!(matches!(
        retired,
        CommandReceiptOutcome::ControlRequested {
            target,
            control: CommandControl::Retire,
        } if target == first_identity
    ));
    assert!(matches!(
        fixture.hosts[&first]
            .controls
            .lock()
            .expect("first controls")
            .as_slice(),
        [HostControl::Retire]
    ));
    assert!(matches!(
        fixture.hosts[&second]
            .controls
            .lock()
            .expect("second controls")
            .as_slice(),
        [HostControl::Interrupt { .. }]
    ));
    assert_eq!(
        fixture.lifecycle_rx.borrow()[&first],
        harness::server::HostActorLifecycle::Retiring
    );
    assert!(!fixture.lifecycle_rx.borrow().contains_key(&second));
}

#[tokio::test]
async fn refused_retirement_does_not_publish_retiring_lifecycle() {
    let fixture = RoutingFixture::new().await;
    let actor = actor(1);
    let target = fixture.hosts[&actor].identity.clone();
    fixture.hosts[&actor]
        .fail_retire
        .store(true, Ordering::Relaxed);

    let outcome = fixture
        .dispatch(
            "retire-refused",
            ClientCommand::Host {
                operation_id: new_operation(),
                command: HostCommand::Retire {
                    target: target.clone(),
                },
            },
        )
        .await;

    let CommandReceiptOutcome::Refused {
        target: Some(actual),
        reason,
    } = outcome
    else {
        panic!("expected a targeted retirement refusal");
    };
    assert_eq!(actual, target);
    assert!(
        reason == "retirement refused",
        "refusal should retain host error context: {reason}"
    );
    assert!(!fixture.lifecycle_rx.borrow().contains_key(&actor));
}

#[tokio::test]
async fn admitted_retry_after_retirement_does_not_resolve_admit_or_wake() {
    let mut fixture = RoutingFixture::new().await;
    let actor = actor(1);
    let operation_id = new_operation();
    let command = HostCommand::Input {
        target: fixture.hosts[&actor].identity.clone(),
        text: "retain this exact input".into(),
    };
    let first = fixture
        .dispatch(
            "first input",
            ClientCommand::Host {
                operation_id,
                command: command.clone(),
            },
        )
        .await;
    assert!(matches!(first, CommandReceiptOutcome::Admitted { .. }));
    let admissions = fixture.hosts[&actor].admissions.load(Ordering::Relaxed);
    assert_eq!(fixture.hosts[&actor].wakes.load(Ordering::Relaxed), 1);
    fixture.nodes.clear();
    fixture.live.clear();
    let duplicate = dispatch_embedded_browser_command(
        operation_id,
        &command,
        &fixture.store,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        |_| panic!("retained retry must not resolve a live actor"),
        &fixture.lifecycle,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(duplicate.outcome, first);
    assert_eq!(
        fixture.hosts[&actor].admissions.load(Ordering::Relaxed),
        admissions
    );
    assert_eq!(fixture.hosts[&actor].wakes.load(Ordering::Relaxed), 1);
    let conflicting = HostCommand::Input {
        target: command.target().clone(),
        text: "changed payload".into(),
    };
    assert!(fixture
        .store
        .enqueue_embedded_command(operation_id, &conflicting)
        .is_err());
    assert_eq!(fixture.hosts[&actor].wakes.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn claimed_control_and_retained_uncertainty_never_redispatch() {
    let fixture = RoutingFixture::new().await;
    let actor = actor(1);
    let operation_id = new_operation();
    let command = HostCommand::Retire {
        target: fixture.hosts[&actor].identity.clone(),
    };
    fixture
        .store
        .enqueue_embedded_command(operation_id, &command)
        .unwrap();
    fixture
        .store
        .claim_embedded_command("run", operation_id)
        .unwrap()
        .unwrap();
    let dispatch = || {
        dispatch_embedded_browser_command(
            operation_id,
            &command,
            &fixture.store,
            "run",
            &fixture.nodes,
            &fixture.live,
            &fixture.projection,
            |_| panic!("claimed control must not resolve a live actor"),
            &fixture.lifecycle,
        )
    };
    assert!(dispatch().await.unwrap().is_none());
    let retained = fixture
        .store
        .settle_embedded_command(
            "run",
            operation_id,
            CommandReceiptOutcome::Unconfirmed {
                target: command.target().clone(),
                reason: "previous host lost after claim".into(),
            },
        )
        .unwrap();
    assert_eq!(dispatch().await.unwrap(), Some(retained));
    assert!(fixture.hosts[&actor].controls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_control_acknowledgment_is_retained_as_unconfirmed() {
    let fixture = RoutingFixture::new().await;
    let actor = actor(1);
    fixture.hosts[&actor]
        .uncertain_retire
        .store(true, Ordering::Relaxed);
    let operation_id = new_operation();
    let command = HostCommand::Retire {
        target: fixture.hosts[&actor].identity.clone(),
    };
    let first = fixture
        .dispatch(
            "uncertain retire",
            ClientCommand::Host {
                operation_id,
                command: command.clone(),
            },
        )
        .await;
    assert!(matches!(&first, CommandReceiptOutcome::Unconfirmed { .. }));
    assert_eq!(
        fixture
            .dispatch(
                "retry uncertain retire",
                ClientCommand::Host {
                    operation_id,
                    command,
                }
            )
            .await,
        first
    );
    assert_eq!(fixture.hosts[&actor].controls.lock().unwrap().len(), 1);
    assert!(!fixture.lifecycle_rx.borrow().contains_key(&actor));
}

#[tokio::test]
async fn pending_retirement_keeps_command_admission_live_and_never_reclaims_its_operation() {
    for acknowledge_before_join in [false, true] {
        let fixture = RoutingFixture::new().await;
        let scratch = tempfile::tempdir().unwrap();
        let bindings = command_bindings(&fixture, scratch.path());
        let (_, control, _channel) = harness::server::server(scratch.path().into());
        let mut tasks = BrowserCommandTasks::new();
        let retiring = actor(1);
        let accepting = actor(2);
        let operation = new_operation();
        let (acknowledge, acknowledged) = oneshot::channel();
        *fixture.hosts[&retiring].retire_ack.lock().unwrap() = Some(acknowledged);
        fixture
            .store
            .enqueue_embedded_command(
                operation,
                &HostCommand::Retire {
                    target: fixture.hosts[&retiring].identity.clone(),
                },
            )
            .unwrap();
        let drain = |tasks: &mut BrowserCommandTasks| {
            drain_embedded_browser_commands(
                &fixture.store,
                &control,
                "run",
                &fixture.nodes,
                &fixture.live,
                &fixture.projection,
                &bindings,
                &fixture.lifecycle,
                tasks,
                None,
            )
            .unwrap();
        };
        drain(&mut tasks);
        fixture.hosts[&retiring].retire_entered.notified().await;
        let retained = fixture
            .store
            .embedded_command("run", operation)
            .unwrap()
            .unwrap();
        assert_eq!(
            retained.state,
            harness::store::EmbeddedCommandState::Dispatching
        );
        assert!(retained.receipt.is_none());
        drain(&mut tasks);
        assert_eq!(
            tasks.len(),
            1,
            "health/wake retries cannot spawn another claimed control"
        );

        let input = new_operation();
        fixture
            .store
            .enqueue_embedded_command(
                input,
                &HostCommand::Input {
                    target: fixture.hosts[&accepting].identity.clone(),
                    text: "independent input".into(),
                },
            )
            .unwrap();
        drain(&mut tasks);
        let receipt = tokio::time::timeout(Duration::from_secs(1), tasks.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(
            receipt.outcome,
            CommandReceiptOutcome::Admitted { .. }
        ));
        assert_eq!(fixture.hosts[&accepting].wakes.load(Ordering::Relaxed), 1);
        assert_eq!(
            tasks.len(),
            1,
            "retirement still awaits the independent release owner"
        );
        let join = application_supervisor::drain_browser_command_tasks(
            &mut tasks,
            &control,
            Duration::from_secs(1),
        );
        tokio::pin!(join);
        if !acknowledge_before_join {
            assert!(futures_util::poll!(&mut join).is_pending());
        }
        acknowledge.send(()).unwrap();
        assert_eq!(join.await, None);
        let retained = fixture
            .store
            .embedded_command("run", operation)
            .unwrap()
            .unwrap();
        assert!(matches!(
            retained.receipt.unwrap().outcome,
            CommandReceiptOutcome::ControlRequested {
                control: CommandControl::Retire,
                ..
            }
        ));
        assert_eq!(fixture.hosts[&retiring].controls.lock().unwrap().len(), 1);
    }
}

fn command_bindings(
    fixture: &RoutingFixture,
    root: &Path,
) -> HashMap<ActorRef, embedded_harness::EmbeddedActorBinding> {
    fixture
        .conversations
        .iter()
        .map(|(actor, conversation)| {
            let directory = root.join(actor.id.0.to_string());
            std::fs::create_dir(&directory).unwrap();
            let inbox = Arc::new(
                ActorInbox::open(
                    &tidepool_atomic_write::DirectoryAnchor::open_existing(&directory).unwrap(),
                    "inbox.jsonl",
                    "cursor.json",
                )
                .unwrap(),
            );
            (
                *actor,
                embedded_harness::EmbeddedActorBinding::new(
                    fixture.hosts[actor].identity.clone(),
                    inbox,
                    "test-command-drain".into(),
                    Some(conversation.clone()),
                ),
            )
        })
        .collect()
}

#[tokio::test]
async fn pending_browser_retirement_allows_exact_release_during_resident_shutdown() {
    use exomonad_actor::{ReleaseAwait, ResourceRelease};

    for cleanup_failed in [false, true] {
        let fixture = RoutingFixture::new().await;
        let scratch = tempfile::tempdir().unwrap();
        let bindings = command_bindings(&fixture, scratch.path());
        let (_, control, _channel) = harness::server::server(scratch.path().into());
        let retiring = actor(1);
        let operation = new_operation();
        let (acknowledge, acknowledged) = oneshot::channel();
        *fixture.hosts[&retiring].retire_ack.lock().unwrap() = Some(acknowledged);
        fixture
            .store
            .enqueue_embedded_command(
                operation,
                &HostCommand::Retire {
                    target: fixture.hosts[&retiring].identity.clone(),
                },
            )
            .unwrap();
        let mut commands = BrowserCommandTasks::new();
        drain_embedded_browser_commands(
            &fixture.store,
            &control,
            "run",
            &fixture.nodes,
            &fixture.live,
            &fixture.projection,
            &bindings,
            &fixture.lifecycle,
            &mut commands,
            None,
        )
        .unwrap();
        fixture.hosts[&retiring].retire_entered.notified().await;
        assert_eq!(fixture.hosts[&retiring].controls.lock().unwrap().len(), 1);
        assert!(fixture
            .store
            .embedded_command("run", operation)
            .unwrap()
            .unwrap()
            .receipt
            .is_none());

        let (complete_engine, engine_completion) = oneshot::channel();
        let mut drivers = JoinSet::new();
        let driver = drivers.spawn(async move {
            engine_completion.await.unwrap();
            let outcome = if cleanup_failed {
                Err(embedded_service::round_fixture::failure(
                    embedded_service::round_fixture::Outcome::UnstartedClaimRefusal {
                        reopen: false,
                    },
                )
                .await)
            } else {
                Ok(())
            };
            (retiring, (), outcome)
        });
        let mut owner = InteractiveApplicationOwner::embedded();
        owner.embedded.live = true;
        owner.embedded.task_id = Some(driver.id());
        let owners = Arc::new(Mutex::new(HashMap::from([(retiring, owner)])));
        let anchor = tidepool_atomic_write::DirectoryAnchor::open_existing(scratch.path()).unwrap();
        let table = Arc::new(Mutex::new(BindingTable::open(&anchor, "bindings").unwrap()));
        let authority = ActorWorktreeAuthority::new("browser-shutdown-control", table);
        let (events, mut lifecycle) = mpsc::channel(1);
        let (request, release) = ReleaseAwait::channel(retiring);
        events
            .send(LocalResidentDeployment::ReleaseAwait(request))
            .await
            .unwrap();
        let (forest, shutdown) = watch::channel(ApplicationShutdown::Draining);
        let mut waiters = HashMap::new();
        let mut notifications = JoinSet::new();

        let cleanup = application_supervisor::drain_resident_shutdown(
            &mut lifecycle,
            &mut drivers,
            &owners,
            &authority,
            &mut notifications,
            &fixture.lifecycle,
            None,
            &mut waiters,
            shutdown,
        );
        let forest_progress = async {
            // The sole production lifecycle consumer must answer this native
            // release before the browser control can finish its acknowledgment.
            complete_engine.send(()).unwrap();
            let release = release.await.unwrap();
            if cleanup_failed {
                assert!(matches!(release, ResourceRelease::Retained(ref detail)
                    if detail.contains("policy recording refused")));
                drop(acknowledge);
            } else {
                assert_eq!(release, ResourceRelease::Released);
                acknowledge.send(()).unwrap();
            }
            forest.send_replace(ApplicationShutdown::ForestSettled);
        };
        let (cleanup, ()) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(cleanup, forest_progress)
        })
        .await
        .expect(
            "shutdown must consume exact native release while browser acknowledgment is pending",
        );
        assert_eq!(cleanup.cleanup_failure.is_some(), cleanup_failed);
        assert!(drivers.is_empty());
        assert!(waiters.is_empty());
        assert_eq!(
            application_supervisor::drain_browser_command_tasks(
                &mut commands,
                &control,
                Duration::from_secs(1),
            )
            .await,
            None
        );
        assert!(commands.is_empty());
        let receipt = fixture
            .store
            .embedded_command("run", operation)
            .unwrap()
            .unwrap()
            .receipt
            .unwrap();
        if cleanup_failed {
            assert!(matches!(
                receipt.outcome,
                CommandReceiptOutcome::Unconfirmed { .. }
            ));
        } else {
            assert!(matches!(
                receipt.outcome,
                CommandReceiptOutcome::ControlRequested {
                    control: CommandControl::Retire,
                    ..
                }
            ));
        }
        assert_eq!(fixture.hosts[&retiring].controls.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn browser_command_join_failures_are_reported_after_observer_drain() {
    let scratch = tempfile::tempdir().unwrap();
    let (_, control, _channel) = harness::server::server(scratch.path().into());
    let mut tasks = BrowserCommandTasks::new();
    tasks.spawn(async { Err("command store settlement failed".into()) });
    tasks.spawn(async { panic!("command observer panic") });
    let failure = application_supervisor::drain_browser_command_tasks(
        &mut tasks,
        &control,
        Duration::from_secs(1),
    )
    .await
    .expect("lost or failed observer cannot establish successful cleanup");
    assert!(failure.contains("command store settlement failed"));
    assert!(failure.contains("command observer panic"));
    assert!(tasks.is_empty());
}

#[tokio::test]
async fn observer_timeout_preserves_already_observed_failure_and_joins_remaining_tasks() {
    let scratch = tempfile::tempdir().unwrap();
    let (_, control, _channel) = harness::server::server(scratch.path().into());
    let mut tasks = BrowserCommandTasks::new();
    tasks.spawn(async { Err("command store settlement failed".into()) });
    let (completed, completion) = oneshot::channel();
    tasks.spawn(async move {
        completion.await.unwrap();
        Ok(None)
    });
    let failure = application_supervisor::drain_browser_command_tasks(
        &mut tasks,
        &control,
        Duration::from_millis(20),
    )
    .await
    .unwrap();
    assert!(failure.contains("command store settlement failed"));
    assert!(failure.contains("observation cleanup timed out"));
    assert!(tasks.is_empty());
    assert!(completed.send(()).is_err());
}

#[tokio::test]
async fn retirement_owner_loss_retains_uncertainty_without_control_replay() {
    let fixture = RoutingFixture::new().await;
    let scratch = tempfile::tempdir().unwrap();
    let bindings = command_bindings(&fixture, scratch.path());
    let (_, control, _channel) = harness::server::server(scratch.path().into());
    let mut tasks = BrowserCommandTasks::new();
    let actor = actor(1);
    let operation = new_operation();
    let (acknowledge, acknowledged) = oneshot::channel();
    *fixture.hosts[&actor].retire_ack.lock().unwrap() = Some(acknowledged);
    fixture
        .store
        .enqueue_embedded_command(
            operation,
            &HostCommand::Retire {
                target: fixture.hosts[&actor].identity.clone(),
            },
        )
        .unwrap();
    drain_embedded_browser_commands(
        &fixture.store,
        &control,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        &bindings,
        &fixture.lifecycle,
        &mut tasks,
        None,
    )
    .unwrap();
    fixture.hosts[&actor].retire_entered.notified().await;
    drop(acknowledge);
    assert_eq!(
        application_supervisor::drain_browser_command_tasks(
            &mut tasks,
            &control,
            Duration::from_secs(1)
        )
        .await,
        None
    );
    let retained = fixture
        .store
        .embedded_command("run", operation)
        .unwrap()
        .unwrap();
    assert!(matches!(
        retained.receipt.unwrap().outcome,
        CommandReceiptOutcome::Unconfirmed { .. }
    ));
    assert!(!fixture.lifecycle_rx.borrow().contains_key(&actor));
    drain_embedded_browser_commands(
        &fixture.store,
        &control,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        &bindings,
        &fixture.lifecycle,
        &mut tasks,
        None,
    )
    .unwrap();
    assert!(tasks.is_empty());
    assert_eq!(fixture.hosts[&actor].controls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn timed_out_command_observation_is_joined_and_does_not_fabricate_a_receipt() {
    let fixture = RoutingFixture::new().await;
    let scratch = tempfile::tempdir().unwrap();
    let bindings = command_bindings(&fixture, scratch.path());
    let (_, control, _channel) = harness::server::server(scratch.path().into());
    let mut tasks = BrowserCommandTasks::new();
    let actor = actor(1);
    let operation = new_operation();
    let (acknowledge, acknowledged) = oneshot::channel();
    *fixture.hosts[&actor].retire_ack.lock().unwrap() = Some(acknowledged);
    fixture
        .store
        .enqueue_embedded_command(
            operation,
            &HostCommand::Retire {
                target: fixture.hosts[&actor].identity.clone(),
            },
        )
        .unwrap();
    drain_embedded_browser_commands(
        &fixture.store,
        &control,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        &bindings,
        &fixture.lifecycle,
        &mut tasks,
        None,
    )
    .unwrap();
    fixture.hosts[&actor].retire_entered.notified().await;
    assert!(application_supervisor::drain_browser_command_tasks(
        &mut tasks,
        &control,
        Duration::ZERO
    )
    .await
    .is_some());
    assert!(tasks.is_empty());
    assert!(
        acknowledge.send(()).is_err(),
        "cancelled observer was actually joined"
    );
    let retained = fixture
        .store
        .embedded_command("run", operation)
        .unwrap()
        .unwrap();
    assert_eq!(
        retained.state,
        harness::store::EmbeddedCommandState::Dispatching
    );
    assert!(retained.receipt.is_none());
    drain_embedded_browser_commands(
        &fixture.store,
        &control,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        &bindings,
        &fixture.lifecycle,
        &mut tasks,
        None,
    )
    .unwrap();
    assert!(
        tasks.is_empty(),
        "uncertain claimed control cannot be replayed"
    );
}

#[tokio::test]
async fn durable_command_drain_runs_without_a_channel_hint_and_skips_claimed_work() {
    let fixture = RoutingFixture::new().await;
    let actor = actor(1);
    let operation_id = new_operation();
    let command = HostCommand::Input {
        target: fixture.hosts[&actor].identity.clone(),
        text: "persisted before wake".into(),
    };
    fixture
        .store
        .enqueue_embedded_command(operation_id, &command)
        .unwrap();
    let claimed = new_operation();
    fixture
        .store
        .enqueue_embedded_command(
            claimed,
            &HostCommand::Retire {
                target: command.target().clone(),
            },
        )
        .unwrap();
    fixture
        .store
        .claim_embedded_command("run", claimed)
        .unwrap()
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let inbox = Arc::new(
        ActorInbox::open(
            &tidepool_atomic_write::DirectoryAnchor::open_existing(scratch.path()).unwrap(),
            "inbox.jsonl",
            "cursor.json",
        )
        .unwrap(),
    );
    let binding = embedded_harness::EmbeddedActorBinding::new(
        command.target().clone(),
        inbox,
        "test-drain".into(),
        Some(fixture.conversations[&actor].clone()),
    );
    let conversations = HashMap::from([(actor, binding)]);
    let (_, control, _channel) = harness::server::server(scratch.path().into());
    let mut tasks = BrowserCommandTasks::new();
    for _ in 0..2 {
        drain_embedded_browser_commands(
            &fixture.store,
            &control,
            "run",
            &fixture.nodes,
            &fixture.live,
            &fixture.projection,
            &conversations,
            &fixture.lifecycle,
            &mut tasks,
            None,
        )
        .unwrap();
        assert_eq!(
            application_supervisor::drain_browser_command_tasks(
                &mut tasks,
                &control,
                Duration::from_secs(1)
            )
            .await,
            None
        );
    }
    assert_eq!(
        fixture
            .store
            .embedded_command("run", operation_id)
            .unwrap()
            .unwrap()
            .state,
        harness::store::EmbeddedCommandState::InputAdmitted
    );
    assert_eq!(fixture.hosts[&actor].wakes.load(Ordering::Relaxed), 1);
    assert!(fixture.hosts[&actor].controls.lock().unwrap().is_empty());
}

use super::test_campaign::TestCampaign;

use exomonad_tool::{ToolArguments, ToolInvocation};

async fn execute_resident_shell(
    campaign: &mut TestCampaign,
    resources: std::sync::Arc<exomonad_node::command_resources::CommandResourceClient>,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let backend_count = if arguments["background"] == true {
        2
    } else {
        1
    };
    let policy = campaign.root_installation.policy.clone();
    let execution = tokio::spawn(async move {
        policy
            .dispatch_json_boxed(ToolInvocation {
                context: None,
                name: "bash".into(),
                arguments: ToolArguments::Structured(arguments),
            })
            .await
    });
    for _ in 0..backend_count {
        let request = campaign
            .next_deployment(
                "real command backend",
                super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                |event| match event {
                    LocalResidentDeployment::CommandBackend(request) => Ok(request),
                    other => Err(other),
                },
            )
            .await;
        let actor = request.owner;
        supply_resident_command_backend(
            request,
            &campaign.config,
            &campaign.authority,
            &campaign.worktrees,
            actor,
            Some(resources.clone()),
        );
    }
    let receipt = execution.await.unwrap().unwrap();
    assert_eq!(receipt["status"], "committed", "{receipt}");
    assert!(
        receipt["items"][0]["installedBindings"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{receipt}"
    );
    receipt
}

#[tokio::test]
#[ignore = "requires delegated cgroups and bubblewrap"]
async fn embedded_host_hands_out_and_executes_the_resident_command_backend() {
    let campaign = TestCampaign::start_with_config(
        |admission| admission,
        |config| {
            super::test_campaign::configure_command_path(config);
            let authored = config.workspace.join(".exomonad");
            std::fs::create_dir_all(&authored).unwrap();
            std::fs::write(
                authored.join("AgentSpec.hs"),
                tidepool_testing::fixture_source(
                    "exomonad/host/src/actor_host/fixtures/retained_shell_agent_spec.hs",
                ),
            )
            .unwrap();
            crate::exomonad::write_fixture_project_config(&authored, "test-model", |project| {
                project.haskell.source_roots = vec![".".into()];
                project.haskell.spec = Some("AgentSpec.agentSpec".into());
            });
            super::test_campaign::commit_workspace(&config.workspace);
            config.workspace_inputs = Some(
                crate::exomonad::workspace::FrozenWorkspace::capture(
                    &config.workspace,
                    &config.run_directory.path(),
                )
                .unwrap(),
            );
        },
    )
    .await;
    campaign.run_scenario(|campaign| Box::pin(async move {

    let owner = exomonad_node::command_resources::CommandResources::delegated(
        exomonad_node::command_resources::CommandResourcePolicy {
            general_bytes: 512 * 1024 * 1024,
            protected_bytes: 0,
            swap_max_bytes: 0,
            ..Default::default()
        },
    )
    .expect("the admitted test service delegates cgroups");
    let resources = exomonad_node::command_resources::CommandResourceClient::local(owner, exomonad_node::command_resources::CommandRunIdentity::new("isolated-test".into(), 1).unwrap()).unwrap();
    let output_store = super::display_output::open_run_store(campaign.session_root.path()).unwrap();
    let mut sessions = Vec::new();
    for text in ["embedded-host-command", "second-embedded-command"] {
        let policy = campaign.root_installation.policy.clone();
        let invocation = ToolInvocation {
            context: None,
            name: "bash".into(),
            arguments: ToolArguments::Structured(serde_json::json!({
                "cmd": format!("printf x >> command-reuse-executions; printf {text}"),
                "memory_mib": 256
            })),
        };
        let before = tidepool_toolchain::artifacts::host_binding_interface_request_count();
        let execution = tokio::spawn(async move { policy.dispatch_boxed(invocation).await });
        let request = campaign
            .next_deployment(
                "resident command backend",
                super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                |event| match event {
                    LocalResidentDeployment::CommandBackend(request) => Ok(request),
                    other => Err(other),
                },
            )
            .await;
        let actor = request.owner;
        supply_resident_command_backend(
            request,
            &campaign.config,
            &campaign.authority,
            &campaign.worktrees,
            actor,
            Some(resources.clone()),
        );

        let result = tokio::time::timeout(
            super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
            execution,
        )
        .await
        .expect("resident command settles")
        .expect("resident command task joins")
        .expect("resident command succeeds")
        .into_json()
        .expect("structured observer receives the typed workbench response");
        if !sessions.is_empty() {
            let requests = tidepool_toolchain::artifacts::host_binding_interface_request_count() - before;
            assert!(
                requests == 0,
                "command tools must not compile HOST interfaces; submitted {requests} compiler requests"
            );
        }
        assert_eq!(result["status"], "committed", "{result}");
        let output = result["items"][0]["output"]
            .as_str()
            .expect("command result is presented");
        let policy = campaign.root_installation.policy.clone();
        assert!(result["items"][0]["installedBindings"].as_array().unwrap().is_empty(), "{result}");
        let session = result["items"][0]["value"]["session_id"].as_str().unwrap();
        let diagnostic = format!("diagnosticJob <- Cmd.lookupJob (pack {session:?})\nCmd.await diagnosticJob >>= display");
        let terminal_evidence = campaign.drive_actor_output(
            &output_store,
            super::tests::dispatch_haskell_script_result(policy.as_ref(), &diagnostic),
        ).await;
        let facts = &result["items"][0]["value"];
        assert_eq!(facts["state"], "Finished", "{result}; retained terminal: {terminal_evidence:?}");
        assert_eq!(facts["successful"], true, "{result}; retained terminal: {terminal_evidence:?}");
        assert_eq!(facts["outcome"], serde_json::json!({"tag": "OutcomeExited", "contents": 0}), "{result}");
        assert_eq!(facts["cleanup"], "CleanupClean", "{result}");
        assert_eq!(terminal_evidence.expect("retained await succeeds")["status"], "committed");
        let terminal_source = format!("terminalJob <- Cmd.lookupJob (pack {session:?})\nterminal <- Cmd.await terminalJob\ndisplay (Cmd.commandOutcome (Cmd.commandResult terminal) == Cmd.CommandExited 0 && Cmd.commandCleanup (Cmd.commandResult terminal) == Cmd.CommandClean)");
        let terminal = campaign.drive_actor_output(
            &output_store,
            super::tests::dispatch_haskell_script(policy.as_ref(), &terminal_source),
        ).await;
        assert_eq!(super::test_campaign::committed_display_text(&terminal), "True", "{terminal}");
        assert!(output.contains(text), "{output}");
        sessions.push(session.to_owned());
    }
    assert_ne!(sessions[0], sessions[1]);
    let policy = campaign.root_installation.policy.clone();
    let recovery_source = format!(
        "firstJob <- Cmd.lookupJob (pack {:?})\nsecondJob <- Cmd.lookupJob (pack {:?})\nretainedFirst <- Cmd.readStdout firstJob\nretainedSecond <- Cmd.readStdout secondJob\ndisplay (retainedFirst == Right \"embedded-host-command\" && retainedSecond == Right \"second-embedded-command\" && firstJob /= secondJob)",
        sessions[0], sessions[1],
    );
    let recovered = campaign.drive_actor_output(
        &output_store,
        super::tests::dispatch_haskell_script(policy.as_ref(), &recovery_source),
    ).await;
    assert_eq!(
        super::test_campaign::committed_display_text(&recovered),
        "True",
        "a later binding preserves both independently retained command outputs"
    );
    assert_eq!(
        std::fs::read(campaign.config.workspace.join("command-reuse-executions")).unwrap(),
        b"xx",
        "recovering the two jobs must not rerun either command"
    );
    let timed = execute_resident_shell(campaign, resources.clone(), serde_json::json!({
        "cmd":"cat; printf tail", "stdin":true, "yield_time_ms":0, "memory_mib":256
    })).await;
    let timed_id = timed["items"][0]["value"]["session_id"].as_str().unwrap();
    let input = policy.clone().dispatch_json_boxed(ToolInvocation {
        context: None, name: "write_stdin".into(), arguments: ToolArguments::Structured(serde_json::json!({
            "session_id":timed_id, "chars":"input-payload\n", "close_stdin":true
        })),
    }).await.unwrap();
    assert_eq!(input["status"], "committed", "{input}");
    let source = format!("timedJob <- Cmd.lookupJob (pack {timed_id:?})\n_ <- Cmd.await timedJob\ncaptured <- Cmd.readStdout timedJob\ndisplay (captured == Right \"input-payload\\ntail\")");
    let output = campaign.drive_actor_output(&output_store,
        super::tests::dispatch_haskell_script(policy.as_ref(), &source)).await;
    assert_eq!(super::test_campaign::committed_display_text(&output), "True", "{output}");
    let page = policy.clone().dispatch_json_boxed(ToolInvocation {
        context: None, name: "read_output".into(), arguments: ToolArguments::Structured(serde_json::json!({
            "session_id":timed_id, "offset":6
        })),
    }).await.unwrap();
    assert_eq!(page["items"][0]["value"]["start_offset"], 6, "{page}");
    assert!(page["items"][0]["output"].as_str().unwrap().contains("payload"), "{page}");

    let cancel = execute_resident_shell(campaign, resources.clone(), serde_json::json!({
        "cmd":"sleep 60", "yield_time_ms":0, "memory_mib":256
    })).await;
    let cancel_id = cancel["items"][0]["value"]["session_id"].as_str().unwrap();
    let stopped = policy.clone().dispatch_json_boxed(ToolInvocation {
        context: None, name: "cancel_command".into(), arguments: ToolArguments::Structured(serde_json::json!({
            "session_id":cancel_id, "yield_time_ms":1000
        })),
    }).await.unwrap();
    assert_eq!(stopped["status"], "committed", "{stopped}");
    let source = format!("cancelledJob <- Cmd.lookupJob (pack {cancel_id:?})\nterminal <- Cmd.await cancelledJob\ndisplay (Cmd.commandOutcome (Cmd.commandResult terminal) == Cmd.CommandCancelled)");
    let terminal = campaign.drive_actor_output(&output_store,
        super::tests::dispatch_haskell_script(policy.as_ref(), &source)).await;
    assert_eq!(super::test_campaign::committed_display_text(&terminal), "True", "{terminal}");

    let background = execute_resident_shell(campaign, resources, serde_json::json!({
        "cmd":"printf background-output", "background":true, "memory_mib":256
    })).await;
    let background_id = background["items"][0]["value"]["session_id"].as_str().unwrap();
    let source = format!("backgroundJob <- Cmd.lookupJob (pack {background_id:?})\n_ <- Cmd.await backgroundJob\ntext <- Cmd.readStdout backgroundJob\nmissing <- Cmd.tryLookupJob (pack \"unknown-command-id\")\ndisplay (text == Right \"background-output\" && missing == Left Cmd.CommandJobNotFound)");
    let result = campaign.drive_actor_output(&output_store,
        super::tests::dispatch_haskell_script(policy.as_ref(), &source)).await;
    assert_eq!(super::test_campaign::committed_display_text(&result), "True", "{result}");

})).await;
}

#[tokio::test]
async fn run_account_command_uses_exact_live_root_and_never_wakes_a_conversation() {
    use harness::transport::{
        auth::chatgpt::{RunAccountAuth, SavedAccounts},
        Auth,
    };
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut fixture = RoutingFixture::new().await;
    let root = actor(99);
    for node in &mut fixture.nodes {
        if node.actor != root {
            node.creator = Some(root);
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let launch = directory.path().join("first.json");
    let second = directory.path().join("second.json");
    let source = include_str!("fixtures/saved-account-test.json");
    for (path, bytes) in [
        (&launch, source.to_owned()),
        (
            &second,
            source
                .replace("test-account-a", "test-account-b")
                .replace("first@example.test", "second@example.test"),
        ),
    ] {
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes.as_bytes())
            .unwrap();
    }
    let auth = RunAccountAuth::new(
        fixture.store.clone(),
        "run".into(),
        SavedAccounts::beside(launch).unwrap(),
    )
    .unwrap();
    let existing_child = auth.clone();
    let notebook = auth.clone();
    let held = auth.access().unwrap();
    let selected = auth
        .selection()
        .unwrap()
        .accounts
        .into_iter()
        .find(|account| account.label == "second@example.test")
        .unwrap()
        .id;
    let (_, control, _) = harness::server::server(directory.path().into());
    let owner = Arc::new(
        HostIncarnationLease::claim(
            &tidepool_atomic_write::DirectoryAnchor::open_existing(directory.path()).unwrap(),
        )
        .unwrap(),
    );
    let root_target = fixture.hosts[&root].identity.clone();
    let before = fixture
        .store
        .embedded_inference_state(&root_target)
        .unwrap();
    let host_observations: BTreeMap<_, _> = fixture
        .hosts
        .iter()
        .map(|(actor, host)| {
            (
                *actor,
                (
                    host.wakes.load(Ordering::Relaxed),
                    host.admissions.load(Ordering::Relaxed),
                    host.controls.lock().unwrap().len(),
                ),
            )
        })
        .collect();
    let operation = new_operation();
    let command = HostCommand::SelectAccount {
        target: root_target.clone(),
        account_id: selected.clone(),
    };
    fixture
        .store
        .enqueue_embedded_command(operation, &command)
        .unwrap();
    let receipt = prepare_embedded_browser_command(
        operation,
        &command,
        &fixture.store,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        |_| panic!("account selection must not acquire conversation authority"),
        &fixture.lifecycle,
        Some((&auth, &control, &owner)),
    )
    .unwrap()
    .complete()
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(
        receipt.outcome,
        CommandReceiptOutcome::AccountSelected { .. }
    ));
    assert_eq!(held, "test-account-a");
    for consumer in [&auth, &existing_child, &notebook, &auth.clone()] {
        assert_eq!(consumer.access().unwrap(), "test-account-b");
    }
    assert_eq!(
        fixture
            .store
            .embedded_inference_state(&root_target)
            .unwrap(),
        before
    );
    for (actor, host) in &fixture.hosts {
        assert_eq!(
            (
                host.wakes.load(Ordering::Relaxed),
                host.admissions.load(Ordering::Relaxed),
                host.controls.lock().unwrap().len()
            ),
            host_observations[actor]
        );
    }
    let child_operation = new_operation();
    let child_command = HostCommand::SelectAccount {
        target: fixture.hosts[&actor(1)].identity.clone(),
        account_id: selected,
    };
    fixture
        .store
        .enqueue_embedded_command(child_operation, &child_command)
        .unwrap();
    let refused = prepare_embedded_browser_command(
        child_operation,
        &child_command,
        &fixture.store,
        "run",
        &fixture.nodes,
        &fixture.live,
        &fixture.projection,
        |_| panic!("child must refuse before conversation authority"),
        &fixture.lifecycle,
        Some((&auth, &control, &owner)),
    )
    .unwrap()
    .complete()
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(
        refused.outcome,
        CommandReceiptOutcome::Refused { .. }
    ));
    // Durable replay reads the exact receipt without consulting current actors.
    let replay = prepare_embedded_browser_command(
        operation,
        &command,
        &fixture.store,
        "run",
        &[],
        &BTreeSet::new(),
        &fixture.projection,
        |_| panic!("retained account receipt must not resolve actors"),
        &fixture.lifecycle,
        None,
    )
    .unwrap()
    .complete()
    .await
    .unwrap()
    .unwrap();
    assert_eq!(replay, receipt);
}
