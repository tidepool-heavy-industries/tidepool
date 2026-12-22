use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tidepool_runtime::session::ParsedBlock;
use tidepool_runtime::session::PublicationDecision;

#[derive(Default)]
struct ModelOwner {
    prepared: Mutex<Vec<(&'static str, tidepool_repr::PrincipalId)>>,
    started: Arc<AtomicUsize>,
    cancelled: AtomicUsize,
    settling: AtomicUsize,
    settled: AtomicUsize,
    settlement: Mutex<
        Option<tokio::sync::oneshot::Receiver<Result<(), tidepool_effect::error::EffectError>>>,
    >,
}

impl crate::CellModelBinding for ModelOwner {
    fn begin_request_budget(&self) {}

    fn prepare(
        &self,
        request: crate::ModelReq,
        principal: tidepool_repr::PrincipalId,
        table: tidepool_repr::DataConTable,
    ) -> tidepool_effect::DeferredEffect {
        assert_eq!(
            table.field_labels_of(tidepool_repr::DataConId(73)),
            Some(["original request table".to_owned()].as_slice())
        );
        let kind = match request {
            crate::ModelReq::ModelStartWith(..) => "start",
            crate::ModelReq::ModelResumeWith(..) => "resume",
            crate::ModelReq::ModelAnnotateWith(..) => "annotate",
            crate::ModelReq::ModelCloseWith(..) => "close",
        };
        self.prepared.lock().push((kind, principal));
        let started = self.started.clone();
        tidepool_effect::DeferredEffect::blocking(move || {
            started.fetch_add(1, Ordering::SeqCst);
            Ok(tidepool_effect::Response::new(()))
        })
    }

    fn cancel(&self) {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
    }

    fn settle(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<(), tidepool_effect::error::EffectError>> {
        Box::pin(async move {
            self.settling.fetch_add(1, Ordering::SeqCst);
            let settlement = self.settlement.lock().take();
            if let Some(settlement) = settlement {
                settlement.await.map_err(|_| {
                    tidepool_effect::error::EffectError::Handler(
                        "controlled settlement owner disappeared".into(),
                    )
                })??;
            }
            self.settled.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

fn execution(
    source: crate::BoundActorWorkbenchSource,
    model: Arc<ModelOwner>,
) -> OwnedExecution<frunk::HNil, tidepool_mcp::CapturedOutput> {
    execution_with_id(source, model, [17; 16])
}

fn execution_with_id(
    source: crate::BoundActorWorkbenchSource,
    model: Arc<ModelOwner>,
    digest: [u8; 16],
) -> OwnedExecution<frunk::HNil, tidepool_mcp::CapturedOutput> {
    let descriptor = crate::ActorDescriptor::new(
        "model ownership",
        crate::ActorPlacement {
            session: tidepool_repr::SessionId(17),
            resource_scope: RealmId::ROOT,
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        },
    );
    let context = descriptor.session_context(crate::ActorRef::first(crate::ActorId(9)));
    let public = WorkbenchPublicOwner::issue(&context, &descriptor, None).unwrap();
    let resources = ExecutionResourceOwners::for_inspection(public);
    let machines = Arc::new(crate::ActorMachineRegistry::new());
    machines.insert_idle(
        context.placement.session,
        Box::new(ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            None,
        )),
    );
    let runner = crate::ResidentActorRunner::new(machines.clone(), source.clone());
    let workbench = crate::ResidentActorWorkbench::new(machines, source, None);
    let request = WorkbenchRequest::from_cell_input("pure ()")
        .with_execution_id(WorkbenchExecutionId::from_digest(digest));
    let reservation_owner = RequestReservationOwner::Workbench {
        execution: request.execution_id().unwrap().clone(),
        attempt: crate::request::WorkbenchReservationAttempt::fresh(),
    };
    let invocation_work = InvocationWork::new_neutral(context.actor, reservation_owner.clone());
    let control = crate::WorkbenchExecutionControl::untracked();
    let actor = context.actor;
    let runtime = tokio::runtime::Handle::current();
    let cleanup = workbench
        .notebook_cleanup_owner(
            &context,
            control.publication_decision(),
            invocation_work.clone(),
            resources.clone(),
            workbench.compiler_scope(crate::resident_workbench::CompilerCloseOwner::Invocation {
                work: invocation_work.clone(),
                control: Some(control.clone()),
            }),
            Arc::new(move || {
                let runner = runner.clone();
                runtime.spawn(async move {
                    runner
                        .settle_actor_notebooks(
                            actor,
                            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                        )
                        .await;
                });
            }),
        )
        .unwrap();
    OwnedExecution {
        state: Box::new(WorkbenchExecutionState {
            cell_span: cell_execution_span(&context, &request),
            effects: WorkbenchEffectState {
                supersession: None,
                issued_snapshot: None,
                callback_scope: None,
                lifecycle: None,
                initial_context: false,
                display_receipt_owner: None,
                context,
                public_visibility: None,
                control: Some(control),
                model: Some(model),
                context_binding: None,
                operation: crate::kernel::WorkbenchToolOperation::Unbound(None),
                admitted_source: Default::default(),
                reservation_owner,
                invocation_work,
                publication: CheckpointPublication::Resident,
                terminal_transfer: None,
            },
            request,
            replay_request: None,
            invocation: None,
            cursor: WorkbenchCursor::default(),
        }),
        workbench: Some(workbench),
        private: None,
        timing: Some(crate::call_timing::CallScope::new("model test", 9, 1)),
        cleanup,
        resources,
        observation: Default::default(),
        retirement: crate::RetainedActorExit::new(),
    }
}

#[tokio::test]
async fn closed_notebook_realm_cleanup_preserves_forward_and_entry_fences() {
    crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
        let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
        let mut owned = execution(source, Arc::new(ModelOwner::default()));
        let context = owned.state.effects.context.clone();
        let workbench = owned.workbench.as_ref().unwrap();
        let runner = workbench.boundary_runner();
        let machines = runner.machines_for_test().clone();
        let registration = owned.cleanup.registration();
        let realm = RealmId::fresh();
        owned.state.effects.invocation_work.close();

        for after_cleanup in [false, true] {
            let refused = registration
                .scope(runner.public_visibility_snapshot(context.clone()))
                .await;
            assert!(matches!(
                refused,
                Err(crate::ResidentActorWorkbenchError::ExecutionOwnerClosed(
                    crate::resident_workbench::ExecutionOwnerKind::Notebook
                ))
            ));
            if !after_cleanup {
                registration
                    .scope(runner.close_realm_wait(context.clone(), realm, Duration::from_secs(1)))
                    .await
                    .expect("owned realm cleanup remains admitted after forward work closes");
            }
        }
        owned.cleanup.disarm_if_native_confirmed();

        let id = context.placement.session;
        let original = machines.checkout_run(id).unwrap().detach();
        let original_entry = original.entry_identity().clone();
        machines.insert_idle(
            id,
            Box::new(ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                tidepool_runtime::DEFAULT_NURSERY_SIZE,
                None,
            )),
        );
        assert!(matches!(
            original.restore_suspended(Vec::new()),
            tidepool_runtime::session::registry::CheckoutSettlement::Stale(entry)
                if entry.same_entry(&original_entry)
        ));
        let replacement = machines.checkout_run(id).unwrap().detach();
        let replacement_entry = replacement.entry_identity().clone();
        replacement.restore_suspended(Vec::new());
        assert!(!replacement_entry.same_entry(&original_entry));
        assert!(matches!(
            registration.scope(runner.close_realm(context, realm)).await,
            Err(crate::ResidentActorWorkbenchError::ActorProtocol(_))
        ));
        let replacement = machines.checkout_run(id).unwrap().detach();
        assert!(replacement.entry_identity().same_entry(&replacement_entry));
        replacement.restore_suspended(Vec::new());
        assert_eq!(
            machines.kind(id),
            Some(tidepool_runtime::session::SlotKind::Idle)
        );
    })
    .await;
}

#[tokio::test]
async fn blocking_source_check_keeps_exact_execution_owner_on_error_and_unwind() {
    crate::resident_workbench::with_test_compiler_owner(
        blocking_source_check_keeps_exact_execution_owner_on_error_and_unwind_with_preparation,
    )
    .await;
}

async fn blocking_source_check_keeps_exact_execution_owner_on_error_and_unwind_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    use crate::resident_workbench::CompilerCloseOwner;
    use crate::termination::CompilerWorkClose;

    let services = crate::capabilities::WorkbenchServices::new();
    for unwind in [false, true] {
        let owned = execution(source.clone(), Arc::new(ModelOwner::default()));
        let original_work = owned.state.effects.invocation_work.clone();
        let original_control = owned.state.effects.control.clone().unwrap();
        let unrelated = crate::WorkbenchExecutionControl::untracked();
        let expected_control = original_control.clone();
        let running = services
            .with_compiler_owner(CompilerCloseOwner::Hosted(unrelated.clone()))
            .for_preparation()
            .scope(async {
                owned.spawn_blocking(move || {
                    crate::ActorCompilerCloseOwner::current()
                        .unwrap()
                        .run(|_| {
                            assert!(matches!(
                                expected_control.compiler_close_observations().as_slice(),
                                [CompilerWorkClose::Pending]
                            ));
                            assert!(original_work.begin_publication());
                            assert!(matches!(
                                crate::ActorCompilerCloseOwner::current()
                                    .unwrap()
                                    .run(|_| ()),
                                Err(ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
                            ));
                            if unwind {
                                panic!("source checker unwind")
                            }
                            Err::<(), _>("source checker rejection")
                        })
                        .unwrap()
                })
            })
            .await;
        match running.await {
            Err(error) if unwind => assert!(error.is_panic()),
            Ok(outcome) if !unwind => {
                assert_eq!(outcome.action, Err("source checker rejection"));
                assert_eq!(
                    outcome.close,
                    tidepool_runtime::CompilerTransactionClose::NotStarted
                );
            }
            _ => panic!("source action must retain its error or unwind"),
        }
        assert_eq!(
            original_control.compiler_close_observations(),
            vec![CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        );
        assert!(unrelated.compiler_close_observations().is_empty());
        assert!(crate::ActorCompilerCloseOwner::current().is_err());
    }
}

#[tokio::test]
async fn blocking_source_check_keeps_cancellation_and_close_after_waiter_disposal() {
    crate::resident_workbench::with_test_compiler_owner(
        blocking_source_check_keeps_cancellation_and_close_after_waiter_disposal_with_preparation,
    )
    .await;
}

async fn blocking_source_check_keeps_cancellation_and_close_after_waiter_disposal_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    use crate::termination::CompilerWorkClose;

    let owned = execution(source.clone(), Arc::new(ModelOwner::default()));
    let control = owned.state.effects.control.clone().unwrap();
    let (entered, observed) = tokio::sync::oneshot::channel();
    let (release, proceed) = std::sync::mpsc::channel();
    let (settled, settlement) = tokio::sync::oneshot::channel();
    let running = owned.spawn_blocking(move || {
        let outcome = crate::ActorCompilerCloseOwner::current()
            .unwrap()
            .run(|_| {
                entered.send(()).unwrap();
                proceed
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                tidepool_extract_cmd::compiler_host_checkpoint()
            })
            .unwrap();
        settled.send(outcome).unwrap();
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), observed)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        control.compiler_close_observations(),
        vec![CompilerWorkClose::Pending]
    );
    drop(running);
    drop(owned);
    assert!(control.request_cancellation());
    release.send(()).unwrap();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), settlement)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        outcome.action.unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
    assert_eq!(
        outcome.close,
        tidepool_runtime::CompilerTransactionClose::NotStarted
    );
    assert_eq!(
        control.compiler_close_observations(),
        vec![CompilerWorkClose::Settled(
            tidepool_runtime::CompilerTransactionClose::NotStarted
        )]
    );
}

#[tokio::test]
async fn blocking_source_check_refuses_closed_execution_before_native_admission() {
    crate::resident_workbench::with_test_compiler_owner(
        blocking_source_check_refuses_closed_execution_before_native_admission_with_preparation,
    )
    .await;
}

async fn blocking_source_check_refuses_closed_execution_before_native_admission_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let owned = execution(source.clone(), Arc::new(ModelOwner::default()));
    let control = owned.state.effects.control.clone().unwrap();
    assert!(control.request_cancellation());
    owned.state.effects.invocation_work.close();
    let attempted = Arc::new(AtomicUsize::new(0));
    let native = attempted.clone();
    let result = owned
        .spawn_blocking(move || {
            crate::ActorCompilerCloseOwner::current().unwrap().run(|_| {
                native.fetch_add(1, Ordering::SeqCst);
            })
        })
        .await
        .unwrap();
    assert!(matches!(
        result,
        Err(ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
    ));
    assert_eq!(attempted.load(Ordering::SeqCst), 0);
    assert_eq!(control.compiler_close_observations(), Vec::new());
}

/// The first owned step prepares cells before `execute_workbench` is called.
/// Exercise that scheduling boundary with overlapping futures and the real
/// blocking helper; a compiler probe inside the serial execution wrapper would
/// miss a dropped preparation ancestor.
#[tokio::test(flavor = "current_thread")]
async fn owned_preparation_keeps_execution_ancestry_across_yields_and_blocking() {
    crate::resident_workbench::with_test_compiler_owner(
        owned_preparation_keeps_execution_ancestry_across_yields_and_blocking_with_preparation,
    )
    .await;
}

async fn owned_preparation_keeps_execution_ancestry_across_yields_and_blocking_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    use crate::resident_actor::tests::CapturedWriter;

    let trace = CapturedWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_current_span(true)
        .with_span_list(true)
        .with_ansi(false)
        .with_writer(trace.clone())
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let first = execution_with_id(source.clone(), Arc::new(ModelOwner::default()), [17; 16]);
    let second = execution_with_id(source.clone(), Arc::new(ModelOwner::default()), [18; 16]);
    let expected = [
        first.state.request.execution_id().unwrap().to_string(),
        second.state.request.execution_id().unwrap().to_string(),
    ];
    type Behavior = ResidentKernelBehavior<frunk::HNil, tidepool_mcp::CapturedOutput>;
    let step = |owned, probe: u64| {
        Behavior::run_owned_step(
            owned,
            tracing::Span::none(),
            move |_owned| {
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    tracing::info!(probe, boundary = "preparation", "trace probe");
                    async move {
                        tokio::task::yield_now().await;
                        tidepool_runtime::spawn_blocking_in_span(move || {
                            let request =
                                tracing::info_span!("compile_request", compile_request = probe,);
                            request.in_scope(|| {
                                tracing::info!(probe, boundary = "blocking", "trace probe");
                            });
                        })
                        .await
                        .unwrap();
                    }
                    .instrument(tracing::info_span!("cell_prepare"))
                    .await;
                })
            },
            |_behavior, _kernel, _owned, ()| {
                unreachable!("this test observes the owned step before actor application")
            },
        )
    };
    let (first, second) = tokio::join!(step(first, 0), step(second, 1));
    drop((first, second));

    let lines: Vec<serde_json::Value> = String::from_utf8(trace.0.lock().unwrap().clone())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (probe, execution) in expected.iter().enumerate() {
        for boundary in ["preparation", "blocking"] {
            let event = lines
                .iter()
                .find(|event| {
                    event["fields"]["probe"] == probe && event["fields"]["boundary"] == boundary
                })
                .expect("each owned step reaches both tracing boundaries");
            let spans = event["spans"].as_array().unwrap();
            let cell = spans
                .iter()
                .find(|span| span["name"] == "cell")
                .expect("initial preparation retains its admitted cell ancestor");
            assert_eq!(cell["execution"], execution.as_str());
            assert_eq!(cell["actor"], "9@1");
            if boundary == "blocking" {
                assert!(spans.iter().any(|span| span["name"] == "cell_prepare"));
                let request = spans
                    .iter()
                    .find(|span| span["name"] == "compile_request")
                    .expect("blocking compiler request retains the full ancestor chain");
                assert_eq!(request["compile_request"], probe);
            }
        }
    }
}

#[tokio::test]
async fn execution_disposal_cancels_model_with_parked_binding_references() {
    crate::resident_workbench::with_test_compiler_owner(
        execution_disposal_cancels_model_with_parked_binding_references_with_preparation,
    )
    .await;
}

async fn execution_disposal_cancels_model_with_parked_binding_references_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let model = Arc::new(ModelOwner::default());
    let execution = execution(source.clone(), model.clone());
    let parked = execution.state.effects.model.clone().unwrap();
    assert_eq!(model.cancelled.load(Ordering::SeqCst), 0);
    drop(execution);
    assert_eq!(model.cancelled.load(Ordering::SeqCst), 1);
    assert!(
        Arc::strong_count(&parked) > 1,
        "service disposal is not the signal"
    );
    assert_eq!(model.started.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn terminal_fence_awaits_model_with_retained_binding_after_native_acknowledgement() {
    crate::resident_workbench::with_test_compiler_owner(terminal_fence_awaits_model_with_retained_binding_after_native_acknowledgement_with_preparation).await;
}

async fn terminal_fence_awaits_model_with_retained_binding_after_native_acknowledgement_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    for native_cancelled in [false, true] {
        let model = Arc::new(ModelOwner::default());
        let mut owned = execution(source.clone(), model.clone());
        let retained = owned.state.effects.model.clone().unwrap();
        let control = owned.state.effects.control.clone().unwrap();
        if native_cancelled {
            assert!(control.request_cancellation());
            control.acknowledge_cancellation();
        }
        let (release, settlement) = tokio::sync::oneshot::channel();
        *model.settlement.lock() = Some(settlement);
        {
            let settling = settle_execution_owners(&mut owned);
            tokio::pin!(settling);
            assert!(futures_util::poll!(&mut settling).is_pending());
            assert_eq!(model.settling.load(Ordering::SeqCst), 1);
            assert_eq!(model.settled.load(Ordering::SeqCst), 0);
            assert!(Arc::strong_count(&retained) > 1);
            release.send(Ok(())).unwrap();
            settling.await.unwrap();
        }
        assert_eq!(model.settled.load(Ordering::SeqCst), 1);
        drop(owned);
        assert_eq!(model.settled.load(Ordering::SeqCst), 1);
        assert!(Arc::strong_count(&retained) > 1);
    }
}

#[tokio::test]
async fn native_cleanup_failure_still_awaits_model_and_retains_both_failures() {
    crate::resident_workbench::with_test_compiler_owner(
        native_cleanup_failure_still_awaits_model_and_retains_both_failures_with_preparation,
    )
    .await;
}

async fn native_cleanup_failure_still_awaits_model_and_retains_both_failures_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let model = Arc::new(ModelOwner::default());
    // The fixture has no mounted machine, so native cleanup really refuses.
    let mut owned = execution(source.clone(), model.clone());
    let control = owned.state.effects.control.clone().unwrap();
    assert!(control.request_cancellation());
    let (release, settlement) = tokio::sync::oneshot::channel();
    *model.settlement.lock() = Some(settlement);
    let settling = settle_execution_owners(&mut owned);
    tokio::pin!(settling);
    assert!(futures_util::poll!(&mut settling).is_pending());
    assert_eq!(model.settling.load(Ordering::SeqCst), 1);
    release
        .send(Err(tidepool_effect::error::EffectError::Handler(
            "model terminal receipt unavailable".into(),
        )))
        .unwrap();
    let KernelInvocationFailure::CleanupUnconfirmed { detail, .. } = settling.await.unwrap_err()
    else {
        panic!("cleanup uncertainty must refuse successful cell settlement")
    };
    assert!(detail.contains("native cleanup unconfirmed"), "{detail}");
    assert!(detail.contains("model cleanup unconfirmed"), "{detail}");
    assert_eq!(model.settled.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn model_terminal_failure_is_unconfirmed_after_native_cancellation_was_acknowledged() {
    crate::resident_workbench::with_test_compiler_owner(model_terminal_failure_is_unconfirmed_after_native_cancellation_was_acknowledged_with_preparation).await;
}

async fn model_terminal_failure_is_unconfirmed_after_native_cancellation_was_acknowledged_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let model = Arc::new(ModelOwner::default());
    let mut owned = execution(source.clone(), model.clone());
    let control = owned.state.effects.control.clone().unwrap();
    assert!(control.request_cancellation());
    control.acknowledge_cancellation();
    let (release, settlement) = tokio::sync::oneshot::channel();
    *model.settlement.lock() = Some(settlement);
    release
        .send(Err(tidepool_effect::error::EffectError::Handler(
            "terminal model receipt missing".into(),
        )))
        .unwrap();
    let result = settle_execution_owners(&mut owned).await;
    assert!(matches!(
        &result,
        Err(KernelInvocationFailure::CleanupUnconfirmed { .. })
    ));
    control.settle(result.map(|_| unreachable!("cleanup failed")));
    assert!(matches!(
        control.cancellation_outcome(
            WorkbenchExecutionId::from_digest([17; 16]),
            control.terminal_reply().unwrap(),
        ),
        crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
    ));
}

#[tokio::test]
async fn terminal_finalization_releases_invocation_reservations_after_model_cleanup_failure() {
    crate::resident_workbench::with_test_compiler_owner(terminal_finalization_releases_invocation_reservations_after_model_cleanup_failure_with_preparation).await;
}

async fn terminal_finalization_releases_invocation_reservations_after_model_cleanup_failure_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let fixture = crate::resident_actor::invocation_work::tests::Fixture::start().await;
    let model = Arc::new(ModelOwner::default());
    let mut owned = execution(source.clone(), model.clone());
    let context = owned.state.effects.context.clone();
    let reservation_owner = owned.state.effects.reservation_owner.clone();
    let invocation = owned.state.effects.invocation_work.clone();
    let request = fixture.environment.requests.reserve_for_operation(
        context.actor,
        fixture.actor.identity(),
        "unsubmitted callback request".into(),
        false,
        Some(reservation_owner.clone()),
    );
    let (release, settlement) = tokio::sync::oneshot::channel();
    *model.settlement.lock() = Some(settlement);
    release
        .send(Err(tidepool_effect::error::EffectError::Handler(
            "model terminal receipt unavailable".into(),
        )))
        .unwrap();
    let finalization = WorkbenchFinalization {
        context: context.clone(),
        reservation_owner,
        invocation_work: invocation.clone(),
        kernel: fixture.kernel.clone(),
        result: Err(workbench_failure(
            &[],
            0,
            1,
            ResidentActorWorkbenchError::ActorProtocol("authored callback failed".into()),
        )),
        rejected: true,
        checkpoint_cleanup: None,
        context_boundary: None,
        control: None,
    };
    invocation.close();
    assert!(invocation.cleanup_observation().is_none());
    assert!(fixture
        .environment
        .requests
        .observe_response(context.actor, request)
        .is_ok());
    let result =
        settle_execution_finalization(&mut owned, fixture.environment.clone(), finalization).await;
    let Err(KernelInvocationFailure::CleanupUnconfirmed { detail, .. }) = result.result else {
        panic!("model cleanup uncertainty must survive terminal finalization")
    };
    assert!(
        detail.contains("model terminal receipt unavailable"),
        "{detail}"
    );
    assert!(detail.contains("authored callback failed"), "{detail}");
    assert_eq!(
        invocation.cleanup_observation().unwrap().uncertainty(),
        None
    );
    assert_eq!(
        fixture
            .environment
            .requests
            .observe_response(context.actor, request),
        Err(crate::ReplyError::Stale),
        "the actual finalizer must release the unpublished reservation"
    );
    fixture.finish().await;
}

#[tokio::test]
async fn items_callbacks_and_after_tool_prepare_on_the_original_model_binding() {
    crate::resident_workbench::with_test_compiler_owner(
        items_callbacks_and_after_tool_prepare_on_the_original_model_binding_with_preparation,
    )
    .await;
}

async fn items_callbacks_and_after_tool_prepare_on_the_original_model_binding_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let model = Arc::new(ModelOwner::default());
    let mut execution = execution(source.clone(), model.clone());
    let principal = tidepool_repr::PrincipalId::from(execution.state.effects.context.actor);
    let value = || tidepool_bridge::HaskellValue::Con(tidepool_repr::DataConId(73), Vec::new());
    let requests = [
        crate::ModelReq::ModelStartWith(
            tidepool_bridge_effects::ModelFamilyWitness::OpenAIWitness,
            value(),
        ),
        crate::ModelReq::ModelResumeWith(
            tidepool_bridge_effects::ModelFamilyWitness::OpenAIWitness,
            "invocation".into(),
            "call".into(),
            value(),
        ),
        crate::ModelReq::ModelAnnotateWith(
            tidepool_bridge_effects::ModelFamilyWitness::OpenAIWitness,
            "invocation".into(),
            "operation".into(),
            value(),
        ),
        crate::ModelReq::ModelCloseWith(
            tidepool_bridge_effects::ModelFamilyWitness::OpenAIWitness,
            "invocation".into(),
        ),
    ];
    let mut work = Vec::new();
    for (index, request) in requests.into_iter().enumerate() {
        execution.state.cursor.index = index;
        let slot = if index == 2 {
            WorkbenchSlot::AfterTool
        } else {
            WorkbenchSlot::Unit
        };
        let mut table = tidepool_repr::DataConTable::new();
        table.set_field_labels(
            tidepool_repr::DataConId(73),
            vec!["original request table".into()],
        );
        let boundary = prepare_execution_effect(
            &execution.state.effects.context,
            &CurrentEffectOwner::Workbench(
                &execution.state.effects,
                execution.private.as_ref(),
                slot,
            ),
            ResidentActorBoundary::Model {
                continuation: ResidentHole::plain(format!("model-{index}")),
                request,
                table,
            },
        );
        let ResidentActorBoundary::External {
            continuation,
            work: deferred,
        } = boundary
        else {
            panic!("model work uses the existing external continuation route")
        };
        assert_eq!(continuation.cont_id(), format!("model-{index}"));
        work.push(deferred);
    }
    assert_eq!(
        *model.prepared.lock(),
        vec![
            ("start", principal),
            ("resume", principal),
            ("annotate", principal),
            ("close", principal)
        ]
    );
    assert_eq!(
        model.started.load(Ordering::SeqCst),
        0,
        "preparation starts no provider work"
    );
    for deferred in work {
        let tidepool_effect::DeferredEffect::Blocking(work) = deferred else {
            panic!("controlled work")
        };
        work.into_inner().unwrap()().unwrap();
    }
    assert_eq!(model.started.load(Ordering::SeqCst), 4);
    drop(execution);
    assert_eq!(model.cancelled.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancellation_closes_model_while_non_model_callback_wait_remains_parked() {
    crate::resident_workbench::with_test_compiler_owner(
        cancellation_closes_model_while_non_model_callback_wait_remains_parked_with_preparation,
    )
    .await;
}

async fn cancellation_closes_model_while_non_model_callback_wait_remains_parked_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    for retiring in [false, true] {
        let model = Arc::new(ModelOwner::default());
        let execution = execution(source.clone(), model.clone());
        let control = execution.state.effects.control.clone().unwrap();
        let retirement = execution.retirement.clone();
        let binding = execution.state.effects.model.clone().unwrap();
        let mut table = tidepool_repr::DataConTable::new();
        table.set_field_labels(
            tidepool_repr::DataConId(73),
            vec!["original request table".into()],
        );
        let tidepool_effect::DeferredEffect::Blocking(start) = binding.prepare(
            crate::ModelReq::ModelStartWith(
                tidepool_bridge_effects::ModelFamilyWitness::OpenAIWitness,
                tidepool_bridge::HaskellValue::Con(tidepool_repr::DataConId(73), Vec::new()),
            ),
            tidepool_repr::PrincipalId::from(execution.state.effects.context.actor),
            table,
        ) else {
            panic!("controlled model start")
        };
        start.into_inner().unwrap()().unwrap();
        assert_eq!(model.started.load(Ordering::SeqCst), 1);

        // A callback's Sleep/Request wait has its own settlement. Model
        // cancellation must close the parent while this wait is still parked.
        let (release, parked) = tokio::sync::oneshot::channel();
        let waiting = join_execution_step(
            async {
                parked.await.unwrap();
                42
            },
            control.clone(),
            retirement.clone(),
            Some(binding),
        );
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
        if retiring {
            retirement.request_shutdown(crate::ActorTerminal {
                kind: crate::ActorExitKind::Cancelled,
                summary: "model test retirement".into(),
                diagnostic: None,
            });
        } else {
            control.request_cancellation();
        }
        assert!(
            futures_util::poll!(&mut waiting).is_pending(),
            "cancellation still joins the callback's real wait"
        );
        assert_eq!(
            model.cancelled.load(Ordering::SeqCst),
            1,
            "model closes before parked wait or execution disposal"
        );
        assert!(control.cancellation_requested());
        release.send(()).unwrap();
        assert_eq!(waiting.await, 42);
        assert_eq!(model.cancelled.load(Ordering::SeqCst), 1);
        drop(execution);
    }
}

#[derive(Default)]
struct ContextOwner {
    prepared: AtomicUsize,
    cancelled: AtomicUsize,
}

impl crate::HostedContextBinding for ContextOwner {
    fn admit(
        &self,
        _: &WorkbenchExecutionId,
        _: &exomonad_tool::ToolInvocationContext,
        _: tidepool_repr::PrincipalId,
    ) -> Result<(), tidepool_effect::error::EffectError> {
        Ok(())
    }
    fn prepare(
        &self,
        _: crate::ContextReq,
        _: tidepool_repr::PrincipalId,
        _: tidepool_repr::DataConTable,
    ) -> tidepool_effect::DeferredEffect {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        tidepool_effect::DeferredEffect::blocking(|| Ok(tidepool_effect::Response::new(())))
    }
    fn cancel(&self) {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
    }
    fn finish(&self, _: crate::CellExit) {}
}

#[tokio::test]
async fn context_authority_cannot_escape_to_after_tool_or_actor_callbacks() {
    crate::resident_workbench::with_test_compiler_owner(
        context_authority_cannot_escape_to_after_tool_or_actor_callbacks_with_preparation,
    )
    .await;
}

async fn context_authority_cannot_escape_to_after_tool_or_actor_callbacks_with_preparation(
    preparation: crate::CompilerPreparationClient,
) {
    let source = crate::ActorWorkbenchSource::new("", Vec::new()).bind_preparation(preparation);
    let binding = Arc::new(ContextOwner::default());
    let mut execution = execution(source.clone(), Arc::new(ModelOwner::default()));
    execution.state.effects.context_binding = Some(binding.clone());
    let boundary = || ResidentActorBoundary::Context {
        continuation: ResidentHole::plain("context-owned"),
        request: crate::ContextReq::GetContextWith,
        table: tidepool_repr::DataConTable::new(),
    };
    let routed = prepare_execution_effect(
        &execution.state.effects.context,
        &CurrentEffectOwner::Workbench(
            &execution.state.effects,
            execution.private.as_ref(),
            WorkbenchSlot::Unit,
        ),
        boundary(),
    );
    assert!(matches!(routed, ResidentActorBoundary::External { .. }));
    assert_eq!(binding.prepared.load(Ordering::SeqCst), 1);
    let owners = [
        CurrentEffectOwner::Workbench(
            &execution.state.effects,
            execution.private.as_ref(),
            WorkbenchSlot::AfterTool,
        ),
        CurrentEffectOwner::Actor {
            issued_snapshot: None,
            callback_scope: None,
            ephemeral_work: execution.state.effects.invocation_work.clone(),
            publication: CheckpointPublication::Resident,
            reservation_owner: None,
            control: None,
        },
    ];
    for owner in owners {
        let ResidentActorBoundary::External { work, .. } =
            prepare_execution_effect(&execution.state.effects.context, &owner, boundary())
        else {
            panic!("context authority refusal is resumed through the normal effect route")
        };
        let tidepool_effect::DeferredEffect::Blocking(start) = work else {
            panic!("context authority denial must not start asynchronous work")
        };
        assert!(start.into_inner().unwrap()().is_err());
    }
    assert_eq!(binding.prepared.load(Ordering::SeqCst), 1);
    drop(execution);
    assert_eq!(binding.cancelled.load(Ordering::SeqCst), 1);
}

/// Native ownership is issued through the same notebook guard and final
/// compiler-world checkout as a cell. The surrounding model/effect owner is
/// intentionally empty; these controls isolate private admission and native
/// continuation transfer from external effect cleanup.
#[tokio::test]
async fn notebook_zero_hole_task_loss_closes_private_stage_on_idle_and_busy_machine() {
    crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
        for busy in [false, true] {
            let (mut fixture, settled) = NotebookLifecycleFixture::start(preparation.clone()).await;
            let admission = fixture.private.admission.clone();
            let mut checkout = busy.then(|| {
                fixture
                    .machines
                    .checkout_run(fixture.context.placement.session)
                    .unwrap()
                    .detach()
            });
            let guard = fixture.guard.take().unwrap();
            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(async move {
                let _guard = guard;
                ready_tx.send(()).unwrap();
                std::future::pending::<()>().await;
            });
            ready_rx.await.unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert!(fixture.work.admit_native_checkout().is_err());
            assert!(fixture
                .work
                .enroll_notebook_private_execution(|| {
                    panic!("closing must refuse before invoking the actual scope issuer")
                })
                .is_err());
            if let Some(checkout) = checkout.take() {
                assert!(fixture
                    .runner
                    .has_unconfirmed_notebook_cleanup(fixture.context.actor));
                checkout.restore_suspended(Vec::new());
            }
            let failures = tokio::time::timeout(Duration::from_secs(10), settled)
                .await
                .unwrap()
                .unwrap();
            assert!(failures.is_empty(), "{failures:?}");
            assert!(!fixture
                .runner
                .has_unconfirmed_notebook_cleanup(fixture.context.actor));
            // No observer checkout establishes closure: the autonomous owner
            // driver acknowledged it before this refusal oracle runs.
            let mut checkout = fixture
                .machines
                .checkout_run(fixture.context.placement.session)
                .unwrap()
                .detach();
            assert!(checkout
                .machine()
                .freeze_private_execution(&admission)
                .is_err());
            assert!(checkout.machine().parked_holes().is_empty());
            checkout.restore_suspended(Vec::new());
            // Retained facts do not reopen installation, and the shared native
            // machine remains available to independent work.
            let (_next, next_guard) = fixture
                .runner
                .begin_activation_private_execution(
                    fixture.public.clone(),
                    fixture.owner.clone(),
                    PublicationDecision::new(),
                    None,
                    crate::RetainedActorExit::new(),
                )
                .await
                .unwrap();
            fixture
                .runner
                .settle_activation_private_execution(&next_guard)
                .await
                .unwrap();
        }
    })
    .await;
}

#[tokio::test]
async fn notebook_handoff_transfers_exact_successor_before_private_terminal_cleanup() {
    crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
        let (mut fixture, settled) = NotebookLifecycleFixture::start(preparation.clone()).await;
        let registration = fixture.guard.as_ref().unwrap().registration();
        let (checked, prepared) = registration
            .scope(fixture.workbench.prepare_cell(
                fixture.context.clone(),
                include_str!("../../fixtures/scope-live-result.hs").into(),
            ))
            .await
            .unwrap();
        let crate::resident_workbench::PreparedCell {
            mut items,
            dependencies,
        } = prepared;
        assert_eq!(items.len(), 1);
        let step = registration
            .scope(fixture.workbench.begin_prepared_cell_item(
                fixture.context.clone(),
                ParsedBlock {
                    ordinal: 1,
                    total: 1,
                    source: checked.items[0].source.clone(),
                },
                items.pop().unwrap(),
            ))
            .await
            .unwrap();
        let crate::resident_workbench::ResidentWorkbenchStep::Running { outcome, .. } = step else {
            panic!("scope delimiter parks");
        };
        let boundary = registration
            .scope(fixture.runner.capture_boundary(
                fixture.context.clone(),
                (*outcome).into(),
                fixture.context.placement.resource_scope,
            ))
            .await
            .unwrap();
        let crate::resident_workbench::ResidentActorBoundary::ScopeRun {
            continuation,
            callback,
        } = boundary
        else {
            panic!("scope callback");
        };
        let parent_id = continuation.cont_id().to_owned();
        // This is the same returned-frame handoff used after a request reply;
        // the original parent remains a separate notebook obligation.
        let successor = registration
            .scope(fixture.runner.run_owned_scope_callback(
                fixture.context.clone(),
                callback,
                RealmId::fresh(),
                0,
                fixture.work.clone(),
            ))
            .await
            .unwrap();
        let successor_id = match &successor {
            tidepool_runtime::session::ResidentOutcome::Suspended { hole, .. } => {
                hole.cont_id().to_owned()
            }
            _ => panic!("scope child suspends"),
        };
        let actor_guard = registration
            .scope(
                fixture
                    .runner
                    .handoff_actor_continuation(fixture.context.clone(), &successor),
            )
            .await
            .unwrap()
            .expect("standing successor has exact custody");
        assert!(
            registration
                .scope(
                    fixture
                        .runner
                        .handoff_actor_continuation(fixture.context.clone(), &successor,)
                )
                .await
                .is_err(),
            "an already transferred frame cannot be claimed again"
        );
        drop(dependencies);
        drop(fixture.guard.take());
        let failures = tokio::time::timeout(Duration::from_secs(10), settled)
            .await
            .unwrap()
            .unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        let parked = fixture
            .machines
            .peek(fixture.context.placement.session, |session| {
                session
                    .parked_holes()
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap();
        assert!(!parked.contains(&parent_id));
        assert!(parked.contains(&successor_id));
        let abandoned = actor_guard.registration();
        drop(actor_guard);
        // The retained scope registration must not reopen a transferred owner
        // after abandonment. Use the real native resume entry; if the gate is
        // missing, the parked program consumes another answer or retires.
        let hole = match &successor {
            tidepool_runtime::session::ResidentOutcome::Suspended { hole, .. } => hole.clone(),
            _ => unreachable!(),
        };
        assert!(matches!(
            abandoned
                .scope(
                    fixture
                        .runner
                        .resume_value(fixture.public.clone(), hole, (),)
                )
                .await,
            Err(crate::ResidentActorWorkbenchError::ExecutionOwnerClosed(
                crate::resident_workbench::ExecutionOwnerKind::TransferredContinuation
            ))
        ));
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if fixture
                    .machines
                    .peek(fixture.context.placement.session, |session| {
                        !session.parked_holes().contains(&successor_id.as_str())
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    })
    .await;
}

struct NotebookLifecycleFixture {
    machines: Arc<crate::ActorMachineRegistry<frunk::HNil, tidepool_mcp::CapturedOutput>>,
    runner: crate::ResidentActorRunner<frunk::HNil, tidepool_mcp::CapturedOutput>,
    workbench: crate::ResidentActorWorkbench<frunk::HNil, tidepool_mcp::CapturedOutput>,
    public: ActorSessionContext,
    context: ActorSessionContext,
    private: Arc<crate::resident_workbench::ExecutionPrivateScope>,
    owner: Arc<WorkbenchPublicOwner>,
    work: Arc<InvocationWork>,
    guard: Option<crate::resident_workbench::NotebookExecutionGuard>,
    _root: tempfile::TempDir,
}

impl NotebookLifecycleFixture {
    async fn start(
        preparation: crate::CompilerPreparationClient,
    ) -> (Self, tokio::sync::oneshot::Receiver<Vec<String>>) {
        let (session, public, mut source, root) =
            crate::resident_workbench::request_tests::host_mount_fixture_with_effects(
                |_| {},
                &[tidepool_mcp::resource_scopes_decl()],
                "'[ResourceScopes]",
            );
        source = source.with_imports("qualified Tidepool.Scope as Scope");
        let machines = Arc::new(crate::ActorMachineRegistry::new());
        machines.insert_idle(public.placement.session, Box::new(session));
        let runner =
            crate::ResidentActorRunner::new(machines.clone(), source.bind_preparation(preparation));
        let descriptor = crate::ActorDescriptor::new("notebook lifecycle", public.placement);
        let owner = WorkbenchPublicOwner::issue(&public, &descriptor, None).unwrap();
        let authority = WorkbenchCompilationAuthority::for_test(public.clone());
        let resources = ExecutionResourceOwners::new(authority.clone(), owner.clone());
        let work = InvocationWork::new_source(
            public.actor,
            RequestReservationOwner::Workbench {
                execution: WorkbenchExecutionId::from_digest([72; 16]),
                attempt: crate::request::WorkbenchReservationAttempt::fresh(),
            },
            public.source_dependency().clone(),
        );
        let decision = PublicationDecision::new();
        let workbench = runner
            .application_workbench()
            .with_compilation_authority(authority);
        let (settled_tx, settled_rx) = tokio::sync::oneshot::channel();
        let settled_tx = Arc::new(parking_lot::Mutex::new(Some(settled_tx)));
        let driver = runner.clone();
        let actor = public.actor;
        let runtime = tokio::runtime::Handle::current();
        let guard = workbench
            .notebook_cleanup_owner(
                &public,
                decision.clone(),
                work.clone(),
                resources.clone(),
                workbench.compiler_scope(
                    crate::resident_workbench::CompilerCloseOwner::Invocation {
                        work: work.clone(),
                        control: None,
                    },
                ),
                Arc::new(move || {
                    let driver = driver.clone();
                    let settled_tx = settled_tx.clone();
                    runtime.spawn(async move {
                        let failures = driver
                            .settle_actor_notebooks(
                                actor,
                                tokio::time::Instant::now() + Duration::from_secs(10),
                            )
                            .await;
                        if let Some(tx) = settled_tx.lock().take() {
                            let _ = tx.send(failures);
                        }
                    });
                }),
            )
            .unwrap();
        let private = Arc::new(
            guard
                .registration()
                .scope(runner.begin_private_execution(
                    public.clone(),
                    owner.clone(),
                    decision,
                    None,
                ))
                .await
                .unwrap(),
        );
        resources.retain_private(private.admission.clone()).unwrap();
        let mut context = public.clone();
        context.placement.lexical_scope = private.private_scope;
        let workbench = workbench.with_private_execution(private.clone());
        (
            Self {
                machines,
                runner,
                workbench,
                public,
                context,
                private,
                owner,
                work,
                guard: Some(guard),
                _root: root,
            },
            settled_rx,
        )
    }
}

/// Exercise the invocation cleanup policy with a real parked notebook frame,
/// after its public suspension observation has been discarded.
async fn notebook_cleanup_behind_sibling_checkout(retiring: bool) {
    crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
        let mut actor = invocation_work::tests::Fixture::start().await;
        let (mut notebook, _abandoned) = NotebookLifecycleFixture::start(preparation).await;
        assert_eq!(actor.actor.identity(), notebook.context.actor);
        actor.environment.runner = notebook.runner.clone();
        let registration = notebook.guard.as_ref().unwrap().registration();
        let (checked, prepared) = registration
            .scope(notebook.workbench.prepare_cell(
                notebook.context.clone(),
                include_str!("../../fixtures/scope-live-result.hs").into(),
            ))
            .await
            .unwrap();
        let crate::resident_workbench::PreparedCell {
            mut items,
            dependencies,
        } = prepared;
        assert_eq!(items.len(), 1);
        let step = registration
            .scope(notebook.workbench.begin_prepared_cell_item(
                notebook.context.clone(),
                ParsedBlock {
                    ordinal: 1,
                    total: 1,
                    source: checked.items[0].source.clone(),
                },
                items.pop().unwrap(),
            ))
            .await
            .unwrap();
        let crate::resident_workbench::ResidentWorkbenchStep::Running { outcome, .. } = step else {
            panic!("the actual scope request must park");
        };
        let outcome: tidepool_runtime::session::ResidentOutcome = (*outcome).into();
        let hole = match &outcome {
            tidepool_runtime::session::ResidentOutcome::Suspended { hole, .. } => {
                hole.cont_id().to_owned()
            }
            _ => panic!("the actual scope request must suspend"),
        };
        // Decode failure can discard this observation before an actor boundary
        // guard exists. The runtime frame retains its original notebook owner.
        drop(outcome);
        drop(dependencies);
        assert!(notebook.private.decision.terminate());
        let id = notebook.context.placement.session;
        let mut sibling = notebook.machines.checkout_run(id).unwrap().detach();
        assert!(sibling.machine().parked_holes().contains(&hole.as_str()));
        let holes = sibling
            .machine()
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let admission = Arc::downgrade(&notebook.private.admission);
        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        tokio::time::pause();
        if retiring {
            let deadline = tokio::time::Instant::now() + crate::local_actor::SHUTDOWN_BUDGET;
            let cleanup = crate::resident_workbench::NOTEBOOK_NATIVE_SETTLEMENT_ENTERED.scope(
                entered.clone(),
                invocation_work::cleanup_actor_invocations(
                    vec![notebook.work.clone()],
                    &actor.environment,
                    &actor.kernel,
                    deadline,
                ),
            );
            tokio::pin!(cleanup);
            assert!(futures_util::poll!(&mut cleanup).is_pending());
            assert!(
                entered.load(Ordering::SeqCst),
                "native settlement must reach its exact checkout before the clock advances"
            );
            tokio::time::advance(crate::local_actor::SHUTDOWN_BUDGET).await;
            let failures = cleanup.await;
            assert_eq!(
                failures,
                vec![Some(
                    "invocation cleanup remains pending at actor retirement".into()
                )]
            );
            assert!(notebook
                .runner
                .has_unconfirmed_notebook_cleanup(notebook.context.actor));
            assert!(
                admission.upgrade().is_some(),
                "deadline expiry retains exact native debt"
            );
            assert!(sibling.machine().parked_holes().contains(&hole.as_str()));
            assert!(
                notebook.work.cleanup_observation().is_none(),
                "an interrupted observation cannot certify cleanup"
            );
            tokio::time::resume();
            sibling.restore_suspended(holes);
            let retry = notebook
                .work
                .cleanup(&actor.environment, &actor.kernel)
                .await;
            assert_eq!(retry.uncertainty(), None);
        } else {
            let cleanup = crate::resident_workbench::NOTEBOOK_NATIVE_SETTLEMENT_ENTERED.scope(
                entered.clone(),
                notebook.work.cleanup(&actor.environment, &actor.kernel),
            );
            tokio::pin!(cleanup);
            assert!(futures_util::poll!(&mut cleanup).is_pending());
            assert!(
                entered.load(Ordering::SeqCst),
                "native settlement must reach its exact checkout before the clock advances"
            );
            tokio::time::advance(RELEASE_WAIT + Duration::from_secs(1)).await;
            assert!(
                futures_util::poll!(&mut cleanup).is_pending(),
                "ordinary shared checkout contention must not consume an external cleanup budget"
            );
            assert!(notebook
                .runner
                .has_unconfirmed_notebook_cleanup(notebook.context.actor));
            assert!(actor.kernel.requested_shutdown().is_none());
            tokio::time::resume();
            sibling.restore_suspended(holes);
            assert_eq!(cleanup.await.uncertainty(), None);
        }
        assert!(!notebook
            .runner
            .has_unconfirmed_notebook_cleanup(notebook.context.actor));
        assert!(notebook
            .machines
            .peek(id, |session| session.parked_holes().is_empty())
            .unwrap());
        assert!(actor.kernel.requested_shutdown().is_none());
        let child = actor.spawn_request_child().await;
        assert!(
            child.terminal().get().is_none(),
            "ordinary actor admission remains open after confirmed cleanup"
        );
        notebook
            .guard
            .as_mut()
            .unwrap()
            .disarm_if_native_confirmed();
        drop(notebook);
        actor.finish().await;
    })
    .await;
}

#[tokio::test]
async fn notebook_cleanup_waits_for_sibling_checkout_without_spending_external_budget() {
    notebook_cleanup_behind_sibling_checkout(false).await;
}

#[tokio::test]
async fn notebook_shutdown_deadline_retains_queued_native_debt_for_retry() {
    notebook_cleanup_behind_sibling_checkout(true).await;
}

#[tokio::test]
async fn notebook_lost_entry_retains_original_private_payload_and_preserves_successor() {
    crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
        let (mut original, settled) = NotebookLifecycleFixture::start(preparation.clone()).await;
        let id = original.context.placement.session;
        let old = original.machines.checkout_run(id).unwrap().detach();
        let old_entry = old.entry_identity().clone();
        let (successor, _, _, _successor_root) = crate::resident_workbench::request_tests::host_mount_fixture_with_effects(
            |_| {}, &[tidepool_mcp::resource_scopes_decl()], "'[ResourceScopes]",
        );
        original.machines.insert_idle(id, Box::new(successor));
        assert!(matches!(old.restore_suspended(Vec::new()), tidepool_runtime::session::registry::CheckoutSettlement::Stale(entry) if entry.same_entry(&old_entry)));
        drop(original.guard.take());
        let failures = tokio::time::timeout(Duration::from_secs(10), settled).await.unwrap().unwrap();
        assert!(!failures.is_empty(), "loss is not a successful cleanup acknowledgement");
        assert!(original.runner.has_unconfirmed_notebook_cleanup(original.context.actor));
        assert!(original.machines.peek(id, |session| session.parked_holes().is_empty()).unwrap());
        let successor = original.machines.checkout_run(id).unwrap().detach();
        assert!(!successor.entry_identity().same_entry(&old_entry));
        successor.restore_suspended(Vec::new());
        // The exact original cap remains a root, rather than being replaced by
        // a success bit inferred from disappearance of the old machine.
        let retained_admission = Arc::downgrade(&original.private.admission);
        let retained_registry = original.machines.clone();
        drop(original);
        assert!(retained_admission.upgrade().is_some());
        drop(retained_registry);
    }).await;
}

#[tokio::test]
async fn abandoned_notebook_cleanup_fences_only_uncertain_actor() {
    for uncertain in [false, true] {
        let mut fixture = invocation_work::tests::Fixture::start().await;
        let descriptor = crate::ActorDescriptor::new(
            "abandoned cleanup",
            crate::ActorPlacement {
                session: tidepool_repr::SessionId(0xC105),
                resource_scope: RealmId::ROOT,
                lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
            },
        );
        let context = descriptor.session_context(fixture.actor.identity());
        let machines = Arc::new(crate::ActorMachineRegistry::new());
        machines.insert_idle(
            context.placement.session,
            Box::new(ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                tidepool_runtime::DEFAULT_NURSERY_SIZE,
                None,
            )),
        );
        fixture.environment.runner = crate::ResidentActorRunner::new(
            machines.clone(),
            fixture.environment.runner.preparation_source().clone(),
        );
        let work = InvocationWork::new_neutral(
            context.actor,
            RequestReservationOwner::Workbench {
                execution: WorkbenchExecutionId::from_digest([83; 16]),
                attempt: crate::request::WorkbenchReservationAttempt::fresh(),
            },
        );
        if uncertain {
            let mut missing = context.clone();
            missing.placement.session = tidepool_repr::SessionId(0xC106);
            work.new_scope()
                .unwrap()
                .register_scope_realm(missing, RealmId::fresh())
                .unwrap();
        }
        let public = WorkbenchPublicOwner::issue(&context, &descriptor, None).unwrap();
        let resources = ExecutionResourceOwners::for_inspection(public);
        let workbench = fixture.environment.runner.application_workbench();
        let environment = fixture.environment.clone();
        let kernel = fixture.kernel.clone();
        let abandoned = work.clone();
        let runtime = tokio::runtime::Handle::current();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let done_tx = Arc::new(parking_lot::Mutex::new(Some(done_tx)));
        let guard = workbench
            .notebook_cleanup_owner(
                &context,
                PublicationDecision::new(),
                work.clone(),
                resources,
                workbench.compiler_scope(
                    crate::resident_workbench::CompilerCloseOwner::Invocation {
                        work: work.clone(),
                        control: None,
                    },
                ),
                Arc::new(move || {
                    let abandoned = abandoned.clone();
                    let environment = environment.clone();
                    let kernel = kernel.clone();
                    let done_tx = done_tx.clone();
                    runtime.spawn(async move {
                        abandoned.cleanup_abandoned(&environment, &kernel).await;
                        if let Some(tx) = done_tx.lock().take() {
                            let _ = tx.send(());
                        }
                    });
                }),
            )
            .unwrap();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = guard;
            ready_tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready_rx.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(10), done_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            work.cleanup_observation().unwrap().uncertainty().is_some(),
            uncertain
        );
        assert_eq!(fixture.kernel.requested_shutdown().is_some(), uncertain);
        if uncertain {
            assert_eq!(
                fixture.actor.terminal().get().unwrap().kind,
                ActorExitKind::Failed
            );
        } else {
            let child = fixture.spawn_request_child().await;
            assert!(
                child.terminal().get().is_none(),
                "confirmed cleanup keeps ordinary actor admission open"
            );
        }
        assert!(
            machines.kind(context.placement.session).is_some(),
            "actor-local cleanup refusal does not retire the shared machine"
        );
        fixture.finish().await;
    }
}
