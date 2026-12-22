//! Source slots retain independently issued callback worlds and exact queued input.

use super::*;
use std::path::PathBuf;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::{Generation, SessionId};
use tidepool_runtime::session::turn::{run_turn, BoundBinder, TurnRequest, TurnResult};
use tidepool_runtime::session::{
    resident_workbench_templates, CompiledTurn, ModuleEnv, SessionLib,
};
use tidepool_testing::effect_surface::TestEffectSurface;

pub(super) type Behavior = ResidentKernelBehavior<frunk::HNil, tidepool_mcp::CapturedOutput>;
type Session = ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>;

pub(super) struct Fixture {
    _root: tempfile::TempDir,
    surface: TestEffectSurface,
    compiled: Arc<CompiledTurn>,
    bound: Vec<BoundBinder>,
    roots: Arc<Mutex<Vec<tempfile::TempDir>>>,
}

impl Fixture {
    pub(super) fn compile() -> Self {
        tidepool_testing::eval_harness::require_extract();
        let declarations = [
            tidepool_mcp::actor_kernel_decl(),
            tidepool_mcp::actor_local_decl(),
        ];
        let surface = TestEffectSurface::with_options(
            &declarations,
            tidepool_testing::effect_surface::TestEffectSurfaceOptions {
                row_args: tidepool_mcp::RowArgs::default()
                    .importing(["Tidepool.Effects.Core (ActorKernel(..), ActorLocal(..))"]),
                ..Default::default()
            },
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let templates = resident_workbench_templates(surface.preamble(), surface.row(), "");
        let include = surface
            .include_paths()
            .iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>();
        let TurnResult::Bind {
            compiled, bound, ..
        } = tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: include_str!("source_slots_inputs.hs"),
                    templates: &templates,
                    include: &include,
                    session_root: root.path(),
                    inject_modules: &[],
                    gen: 1,
                    verdict: None,
                    retained_imports: &[],
                },
                settlement,
            )
        })
        .unwrap()
        else {
            panic!("native source-slot inputs bind");
        };
        Self {
            _root: root,
            surface,
            compiled: Arc::new(compiled),
            bound,
            roots: Default::default(),
        }
    }

    pub(super) fn machine(
        &self,
        id: SessionId,
    ) -> (
        Session,
        crate::resident_workbench::generation_admission::SourceDependency,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(id, root.path(), ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(self.surface.include_paths().to_vec());
        let mut session = Session::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        let scope = session.mint_isolated_scope();
        let dependency = ActorDescriptor::new(
            "source-slot fixture source",
            crate::ActorPlacement {
                session: id,
                resource_scope: RealmId::ROOT,
                lexical_scope: scope,
            },
        )
        .admit_independent_world()
        .source_dependency()
        .clone();
        dependency.adopt_final_scope(&mut session, scope).unwrap();
        let owner = crate::capabilities::CompilerOwnerScope::current()
            .unwrap()
            .with_source_dependency(&dependency);
        // Shared compiled fixture bindings keep their original ROOT domain;
        // the actual transaction retains this machine's canonical source.
        let bound = crate::termination::CompilerWorkTicket::run_source_transaction(
            &mut session,
            owner.admit_continuation().unwrap(),
            &dependency,
            |session, settlement| {
                session.run_projected_bind_with_sites(
                    "source-slot-inputs",
                    self.compiled.code(),
                    &self.bound,
                    Generation(1),
                    settlement,
                )
            },
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            bound,
            ResidentOutcome::CompletedWithoutResult { .. }
        ));
        self.roots.lock().push(root);
        (session, dependency)
    }

    pub(super) async fn behavior(&self) -> (Behavior, super::invocation_work::tests::Fixture) {
        let mut owner = super::invocation_work::tests::Fixture::start().await;
        let id = SessionId(0xE201);
        let (session, dependency) = owner
            .environment
            .compiler_lifecycle_scope(&owner.kernel)
            .scope(async { self.machine(id) })
            .await;
        let machines = Arc::new(ActorMachineRegistry::new());
        machines.insert_idle(id, Box::new(session));
        owner.environment.runner = ResidentActorRunner::new(
            machines,
            owner
                .environment
                .runner
                .preparation_source()
                .with_config(|_| {
                    ActorWorkbenchSource::new(
                        self.surface.preamble(),
                        self.surface.include_paths().to_vec(),
                    )
                }),
        );
        let descriptor = ActorDescriptor::new(
            "source-slot-owner",
            crate::ActorPlacement {
                session: id,
                resource_scope: RealmId::fresh(),
                lexical_scope: dependency.source_lease().unwrap().scope(),
            },
        )
        .with_source_dependency(dependency);
        let mut behavior = Behavior::with_boot(
            descriptor,
            owner.environment.clone(),
            ResidentBoot::Workbench,
            Vec::new(),
        );
        let actor = owner.actor.identity();
        let context = behavior.context(actor);
        let entry = retain(&behavior.environment.runner, id, "statefulEntry").await;
        let initial = Arc::new(retain(&behavior.environment.runner, id, "initialState").await);
        let outcome = behavior
            .environment
            .compiler_lifecycle_scope(&owner.kernel)
            .scope(behavior.environment.runner.run_rooted_application(
                context.clone(),
                entry,
                initial,
                context.placement.resource_scope,
            ))
            .await
            .unwrap();
        behavior
            .environment
            .compiler_lifecycle_scope(&owner.kernel)
            .scope(behavior.stabilize_program(
                &owner.kernel,
                &context,
                &crate::CallAncestry::begin(actor),
                outcome,
                None,
            ))
            .await
            .unwrap();
        assert!(matches!(behavior.standing, ResidentStanding::Receiving(_)));
        (behavior, owner)
    }
}

async fn retain(
    runner: &ResidentActorRunner<frunk::HNil, tidepool_mcp::CapturedOutput>,
    id: SessionId,
    name: &str,
) -> RootCustody {
    let mut checkout = runner.machines_for_test().checkout_run(id).unwrap();
    let mut context = checkout.machine().run_context();
    context.lexical_scope = ScopeId::ROOT;
    checkout.machine().set_run_context(context).unwrap();
    let value = checkout
        .machine()
        .retain_binding_custody(name)
        .unwrap()
        .unwrap();
    checkout.restore_suspended(Vec::new());
    value
}

#[tokio::test]
async fn source_registration_slots_preserve_independent_callbacks_and_deferred_input() {
    use crate::request::sources::tests::{receive, DirectoryFixture};
    use crate::request::sources::{CallbackExecution, SourceBinding, SourceEvent};
    use crate::resident_actor::source_slots::{
        SourceDeliveryAdmission, SourceRedispatchOutcome, SourceRegistrationFailure,
        SourceRegistrationState, SourceSlots,
    };

    // Both executable mappings come from this one actual compiled fixture;
    // each installation retains its independently issued source scope.
    let fixture = Fixture::compile();
    let (behavior, owner) = fixture.behavior().await;
    let recipient_fixture = DirectoryFixture::start().await;
    let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
    let (recipient, address, task) = recipient_fixture.spawn(send).await;
    let actor = recipient.identity();
    let context_a = behavior.context(actor);
    let session_b = SessionId(0xE211);
    let (machine_b, source_b) = behavior
        .environment
        .compiler_lifecycle_scope(&owner.kernel)
        .scope(async { fixture.machine(session_b) })
        .await;
    let context_b = ActorDescriptor::new(
        "independent source callback",
        crate::ActorPlacement {
            session: session_b,
            resource_scope: RealmId::ROOT,
            lexical_scope: source_b.source_lease().unwrap().scope(),
        },
    )
    .with_source_dependency(source_b)
    .session_context(actor);
    behavior
        .environment
        .runner
        .machines_for_test()
        .insert_idle(session_b, Box::new(machine_b));
    let source_a = context_a.source_dependency().source_lease().unwrap();
    let source_b = context_b.source_dependency().source_lease().unwrap();
    let entry_a = Arc::new(
        retain(
            &behavior.environment.runner,
            context_a.placement.session,
            "lifecycleMapper",
        )
        .await,
    );
    let entry_b =
        Arc::new(retain(&behavior.environment.runner, session_b, "lifecycleMapper").await);
    let weak_a = Arc::downgrade(&entry_a);
    let weak_b = Arc::downgrade(&entry_b);
    let target = crate::request::sources::SourceTarget::Lifecycle(actor);
    let slots = SourceSlots::default();
    slots.bind_owner(actor);
    slots.install_connections(
        behavior
            .environment
            .requests
            .attach_sources(actor, recipient.clone(), &[])
            .unwrap(),
    );
    for (entry, context) in [(entry_a, context_a.clone()), (entry_b, context_b.clone())] {
        slots
            .attach(
                SourceBinding {
                    target,
                    entry,
                    execution: CallbackExecution::from_context(context),
                },
                |connections, slot| {
                    connections.attach_lifecycle(slot, &recipient);
                    Ok(())
                },
            )
            .unwrap();
    }
    let initial_a = receive(&mut events).await;
    let initial_b = receive(&mut events).await;
    assert_eq!((initial_a.slot, initial_b.slot), (0, 1));
    // Another real recipient owns a registration of the same B executable.
    // Capturing its slot cannot keep it executable after its namespace drops.
    let (drop_send, mut drop_events) = tokio::sync::mpsc::unbounded_channel();
    let (drop_recipient, drop_address, drop_task) = recipient_fixture.spawn(drop_send).await;
    let drop_slots = SourceSlots::default();
    drop_slots.bind_owner(drop_recipient.identity());
    drop_slots.install_connections(
        behavior
            .environment
            .requests
            .attach_sources(drop_recipient.identity(), drop_recipient.clone(), &[])
            .unwrap(),
    );
    let attach_claim = context_b.source_dependency().claim().unwrap();
    drop_slots
        .attach(slots.bindings()[1].clone().unwrap(), |connections, slot| {
            connections.attach_lifecycle(slot, &recipient);
            Ok(())
        })
        .unwrap();
    drop(attach_claim);
    let drop_initial = receive(&mut drop_events).await;
    let drop_fence = source_b.source_admission().fence().unwrap();
    assert!(matches!(
        drop_slots.admit_delivery(drop_initial),
        SourceDeliveryAdmission::Deferred(_)
    ));
    let dropped_capture = drop_slots.capture_source(source_b.source_admission());
    assert_eq!(
        dropped_capture[0].resume_deferred(),
        SourceRedispatchOutcome::NotAttempted
    );
    drop_recipient.lifecycle().stop_owner_for_test().await;
    drop_fence
        .reopen_with(source_b.original_source(), |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    assert!(
        matches!(dropped_capture[0].resume_deferred(), SourceRedispatchOutcome::Refused {
        identity, delivery: 1, failure: SourceRegistrationFailure::Dispatch(_),
    } if identity.actor == drop_recipient.identity() && identity.slot == 0)
    );
    assert!(
        matches!(
            dropped_capture[0].observation().state,
            SourceRegistrationState::Open { deferred: 1, .. }
        ),
        "a refused native handoff retains the same original input"
    );
    assert!(drop_events.try_recv().is_err());
    drop(drop_slots);
    assert!(matches!(
        dropped_capture[0].observation().state,
        SourceRegistrationState::Closed { rejected: 1 }
    ));
    crate::local_actor::run_control::assert_source_registration_retirement_projection(
        dropped_capture.clone(),
        &[],
    );
    let first = match slots.admit_delivery(initial_a.clone()) {
        SourceDeliveryAdmission::Admitted(delivery) => delivery,
        _ => panic!("A admits before fence"),
    };
    let fence = source_a.source_admission().fence().unwrap();
    assert_eq!(
        fence.pending_claims(),
        1,
        "the real callback admission keeps its source claim through the body"
    );
    let captured_a = slots.capture_source(source_a.source_admission());
    assert_eq!(captured_a.len(), 1);
    assert_eq!(captured_a[0].observation().identity.actor, actor);
    assert_eq!(captured_a[0].observation().identity.slot, 0);
    crate::local_actor::run_control::assert_source_registration_retirement_projection(
        captured_a.clone(),
        &[(actor, 0)],
    );
    drop(first);
    assert_eq!(fence.pending_claims(), 0);
    let independent = match slots.admit_delivery(initial_b) {
        SourceDeliveryAdmission::Admitted(delivery) => delivery,
        _ => panic!("independent B stays admitted"),
    };
    behavior
        .environment
        .compiler_lifecycle_scope(&owner.kernel)
        .scope(behavior.environment.runner.map_source(
            independent.binding.execution.activation_context(),
            independent.binding.entry.clone(),
            independent.delivery.event.clone(),
        ))
        .await
        .unwrap();
    drop(independent);
    assert!(matches!(
        slots.admit_delivery(initial_a.clone()),
        SourceDeliveryAdmission::Deferred(_)
    ));
    assert!(matches!(
        captured_a[0].observation().state,
        SourceRegistrationState::Open { deferred: 1, .. }
    ));
    assert_eq!(
        captured_a[0].resume_deferred(),
        SourceRedispatchOutcome::NotAttempted
    );
    assert!(
        events.try_recv().is_err(),
        "fenced input never reaches the mapper"
    );
    fence
        .reopen_with(source_a.original_source(), |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    assert!(
        matches!(captured_a[0].resume_deferred(), SourceRedispatchOutcome::Accepted {
        identity, delivery: 1,
    } if identity.actor == actor && identity.slot == 0)
    );
    assert!(matches!(captured_a[0].observation().state, SourceRegistrationState::Open { deferred: 1, .. }),
        "native handoff is accepted while the original is retained for deduplication, before mapper execution");
    let marked_first = receive(&mut events).await;
    assert!(marked_first.slot_delivery.is_some());
    let mut wrong_slot = marked_first.clone();
    wrong_slot.slot = 1;
    assert!(
        matches!(
            slots.admit_delivery(wrong_slot),
            SourceDeliveryAdmission::Rejected(_)
        ),
        "the ordinal is authenticated to the actual issuing slot, not just a number"
    );
    // New mailbox input may arrive before the marked old head. It queues
    // behind the exact old event instead of overtaking it.
    let mut next = initial_a.clone();
    next.event = SourceEvent::Lifecycle(crate::ActorLifecycle::Exited(ActorTerminal::new(
        ActorExitKind::Completed,
        "newer input",
    )));
    assert!(matches!(
        slots.admit_delivery(next),
        SourceDeliveryAdmission::Deferred(_)
    ));
    assert_eq!(
        captured_a[0].resume_deferred(),
        SourceRedispatchOutcome::NotAttempted
    );
    assert!(
        events.try_recv().is_err(),
        "repeated resume does not resend the marked head"
    );
    let mut mapped = 0;
    for delivery in [Some(marked_first.clone()), None] {
        let delivery = match delivery {
            Some(delivery) => delivery,
            None => receive(&mut events).await,
        };
        let admitted = match slots.admit_delivery(delivery) {
            SourceDeliveryAdmission::Admitted(delivery) => delivery,
            _ => panic!("marked head admits once"),
        };
        if mapped == 0 {
            assert!(matches!(
                &admitted.delivery.event,
                SourceEvent::Lifecycle(crate::ActorLifecycle::Live)
            ));
        } else {
            assert!(
                matches!(&admitted.delivery.event, SourceEvent::Lifecycle(crate::ActorLifecycle::Exited(terminal)) if terminal.summary == "newer input")
            );
        }
        behavior
            .environment
            .compiler_lifecycle_scope(&owner.kernel)
            .scope(behavior.environment.runner.map_source(
                admitted.binding.execution.activation_context(),
                admitted.binding.entry.clone(),
                admitted.delivery.event.clone(),
            ))
            .await
            .unwrap();
        mapped += 1;
        drop(admitted);
    }
    assert_eq!(mapped, 2, "each accepted original is mapped exactly once");
    assert!(matches!(
        slots.admit_delivery(marked_first),
        SourceDeliveryAdmission::Rejected(_)
    ));
    assert!(events.try_recv().is_err());
    assert!(matches!(
        captured_a[0].observation().state,
        SourceRegistrationState::Open {
            deferred: 0,
            resume_failure: None
        }
    ));
    let race_fence = source_a.source_admission().fence().unwrap();
    assert!(matches!(
        slots.admit_delivery_after_source_observation(initial_a.clone(), || {
            race_fence
                .reopen_with(source_a.original_source(), |reopen| {
                    reopen.commit();
                    Ok::<_, ()>(())
                })
                .unwrap()
                .unwrap();
        }),
        SourceDeliveryAdmission::Deferred(_)
    ));
    // No driver resume runs after queue insertion in this interleaving. The
    // owning post-store gate check must redispatch the same original itself.
    let race_marked = receive(&mut events).await;
    let admitted = match slots.admit_delivery(race_marked) {
        SourceDeliveryAdmission::Admitted(delivery) => delivery,
        _ => panic!("reopen race retains its original input"),
    };
    behavior
        .environment
        .compiler_lifecycle_scope(&owner.kernel)
        .scope(behavior.environment.runner.map_source(
            admitted.binding.execution.activation_context(),
            admitted.binding.entry.clone(),
            admitted.delivery.event.clone(),
        ))
        .await
        .unwrap();
    mapped += 1;
    drop(admitted);
    assert_eq!(mapped, 3);

    let fence = source_a.source_admission().fence().unwrap();
    assert!(matches!(
        slots.admit_delivery(initial_a.clone()),
        SourceDeliveryAdmission::Deferred(_)
    ));
    fence
        .reopen_with(source_a.original_source(), |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    captured_a[0].resume_deferred();
    let closing_marked = receive(&mut events).await;
    let fence = source_a.source_admission().fence().unwrap();
    let closing = slots.capture_source(source_a.source_admission());
    assert!(matches!(
        closing[0].close().state,
        SourceRegistrationState::Closed { rejected: 1 }
    ));
    assert!(matches!(
        slots.admit_delivery(closing_marked),
        SourceDeliveryAdmission::Closed(_)
    ));
    assert!(
        matches!(
            closing[0].observation().state,
            SourceRegistrationState::Closed { rejected: 1 }
        ),
        "late marked input was already settled by close and is not counted twice"
    );
    assert!(
        weak_a.upgrade().is_none(),
        "closing the actual slot releases A executable custody"
    );
    assert!(
        weak_b.upgrade().is_some(),
        "B executable custody remains with B's slot"
    );
    assert!(matches!(
        slots.admit_delivery(initial_a),
        SourceDeliveryAdmission::Closed(_)
    ));
    assert!(matches!(
        captured_a[0].observation().state,
        SourceRegistrationState::Closed { rejected: 2 }
    ));
    assert_eq!(slots.len(), 2, "closed ordinal remains a tombstone");
    assert!(slots.capture_source(source_a.source_admission()).is_empty());
    assert_eq!(slots.capture_source(source_b.source_admission()).len(), 1);
    recipient
        .terminal()
        .publish(ActorTerminal::new(
            ActorExitKind::Completed,
            "independent callback still connected",
        ))
        .unwrap();
    let independent = receive(&mut events).await;
    assert_eq!(
        independent.slot, 1,
        "only A's native subscription was detached"
    );
    assert!(events.try_recv().is_err());
    assert!(recipient.terminal().requested_shutdown().is_none());
    // Retirement is a permanent producer refusal, distinct from temporary
    // fencing. The same real owner retains the original without retrying it.
    source_b
        .source_admission()
        .fence()
        .unwrap()
        .retire(tidepool_runtime::session::NotebookGenerationId::INITIAL)
        .unwrap_or_else(|(_, cause)| panic!("retire callback source: {cause}"));
    let refused_b = slots.capture_source(source_b.source_admission());
    assert!(matches!(
        slots.admit_delivery(independent.clone()),
        SourceDeliveryAdmission::Refused(
            _,
            crate::resident_workbench::generation_admission::GenerationAdmissionError::Closed {
                phase: tidepool_runtime::session::SourceAdmissionPhase::Retired { .. },
                ..
            }
        )
    ));
    for _ in 0..2 {
        assert_eq!(
            refused_b[0].resume_deferred(),
            SourceRedispatchOutcome::NotAttempted,
            "preexisting service refusal creates no new restoration dispatch obligation"
        );
        assert!(matches!(refused_b[0].observation().state,
            SourceRegistrationState::Open { deferred: 1, resume_failure: Some(SourceRegistrationFailure::Admission(
                crate::resident_workbench::generation_admission::GenerationAdmissionError::Closed {
                    phase: tidepool_runtime::session::SourceAdmissionPhase::Retired { .. }, ..
                }
            )) }));
        assert!(
            events.try_recv().is_err(),
            "retired source input is not automatically retried"
        );
    }
    assert!(matches!(
        slots.admit_delivery(independent),
        SourceDeliveryAdmission::Refused(_, _)
    ));
    assert!(matches!(
        refused_b[0].observation().state,
        SourceRegistrationState::Open { deferred: 2, .. }
    ));
    slots.clear();
    assert!(matches!(
        refused_b[0].observation().state,
        SourceRegistrationState::Closed { rejected: 2 }
    ));
    assert!(
        weak_b.upgrade().is_none(),
        "terminal clear releases B even while its capture is retained"
    );
    assert!(recipient.terminal().requested_shutdown().is_none());
    fence
        .reopen_with(source_a.original_source(), |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    drop(slots);
    drop(captured_a);
    drop(behavior);
    address.stop(None);
    drop_address.stop(None);
    task.await.unwrap();
    drop_task.await.unwrap();
    owner.finish().await;
}
