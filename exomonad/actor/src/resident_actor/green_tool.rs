//! Exclusive tool protocol around the shared native invocation cursor.
use super::green::{GreenAdvance, InvocationExecution};
use super::*;
use tidepool_bridge_effects::{CleanupError, ScopeFailure};

#[derive(Default)]
pub(super) struct ToolEffectCompletion {
    observed_child: Option<ActorRef>,
}

pub(super) struct ToolCursor {
    execution: InvocationExecution<ToolEffectCompletion>,
    scopes: Vec<scopes::ScopeFrame>,
    work: Arc<InvocationWork>,
    control: Arc<crate::WorkbenchExecutionControl>,
    publication: CheckpointPublication,
    issued_snapshot: Option<crate::resident_workbench::ActorRequestSnapshot>,
}

impl ToolCursor {
    pub(super) fn new(
        work: Arc<InvocationWork>,
        control: Arc<crate::WorkbenchExecutionControl>,
        publication: CheckpointPublication,
        issued_snapshot: Option<crate::resident_workbench::ActorRequestSnapshot>,
    ) -> Self {
        Self {
            execution: Default::default(),
            scopes: Vec::new(),
            work,
            control,
            publication,
            issued_snapshot,
        }
    }

    pub(super) fn native<'a, H, O>(
        &'a mut self,
        environment: &'a ResidentEnvironment<H, O>,
        context: &ActorSessionContext,
    ) -> super::green::NativeExecution<'a, H, O, ToolEffectCompletion> {
        self.execution.native(environment, context)
    }
    pub(super) fn realm(&self, actor_realm: RealmId) -> RealmId {
        self.scopes
            .last()
            .map(|frame| frame.realm)
            .or_else(|| self.execution.active_realm())
            .unwrap_or(actor_realm)
    }

    pub(super) fn is_main_terminal(&self) -> bool {
        self.scopes.is_empty() && self.execution.active_work().is_none()
    }

    pub(super) fn check_admission(
        &mut self,
        kernel: &KernelContext,
    ) -> Result<(), ResidentActorWorkbenchError> {
        let error = match kernel.requested_shutdown() {
            Some(terminal) => Some(ResidentActorWorkbenchError::RetiredBeforeAdmission(
                terminal,
            )),
            None => self
                .control
                .cancellation_cause()
                .map(ResidentActorWorkbenchError::InvocationCancelled),
        };
        if let Some(error) = error {
            self.work.close();
            self.execution.cancel_parent();
            return Err(error);
        }
        Ok(())
    }

    fn owner(&self) -> CurrentEffectOwner<'static> {
        let base = CurrentEffectOwner::Tool {
            issued_snapshot: self.issued_snapshot.clone(),
            work: self.work.clone(),
            publication: self.publication.clone(),
            control: self.control.clone(),
        };
        let scope = self
            .scopes
            .last()
            .map(|frame| frame.work.clone())
            .or_else(|| self.execution.active_work());
        match scope {
            Some(scope) => CurrentEffectOwner::Scoped {
                base: Box::new(base),
                scope,
                wait_control: self.execution.active_wait_control(),
            },
            None => base,
        }
    }
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    pub(super) async fn advance_tool_frontier(
        &mut self,
        kernel: &KernelContext,
        context: &ActorSessionContext,
        cursor: &mut ToolCursor,
        boundary: ResidentActorBoundary,
    ) -> Result<ResidentOutcome, ResidentActorWorkbenchError> {
        cursor.check_admission(kernel)?;
        let owner = cursor.owner();
        match boundary {
            ResidentActorBoundary::Green(boundary) => {
                match cursor.execution.prepare(
                    self,
                    kernel,
                    context,
                    &owner,
                    &mut cursor.scopes,
                    boundary,
                )? {
                    GreenAdvance::Start {
                        callback,
                        realm,
                        token,
                        work,
                    } => {
                        return cursor
                            .execution
                            .native(&self.environment, context)
                            .run_scope_callback(callback, realm, token, work)
                            .await;
                    }
                    GreenAdvance::Wait => {}
                }
            }
            ResidentActorBoundary::ScopeRun {
                continuation,
                callback,
            } => {
                let (work, realm) = match self.register_resource_scope(context, &owner) {
                    Ok(scope) => scope,
                    Err(detail) => {
                        return cursor
                            .execution
                            .native(&self.environment, context)
                            .resume_value(
                                continuation,
                                (
                                    Err::<(), _>(ScopeFailure::ScopeRejected(detail)),
                                    Ok::<(), CleanupError>(()),
                                ),
                            )
                            .await
                    }
                };
                let token = work.scope_token().expect("native lexical scope identity");
                cursor.scopes.push(scopes::ScopeFrame {
                    continuation,
                    work: work.clone(),
                    realm,
                });
                return cursor
                    .execution
                    .native(&self.environment, context)
                    .run_scope_callback(callback, realm, token, work)
                    .await;
            }
            ResidentActorBoundary::ScopeDone {
                token,
                continuation,
            } => {
                let Some(frame) = cursor.scopes.pop() else {
                    return Err(ResidentActorWorkbenchError::ActorProtocol(
                        "scope completion outside its owning tool delimiter".into(),
                    ));
                };
                let body = if frame.work.scope_token() == Some(token) {
                    Ok(())
                } else {
                    Err(ScopeFailure::ScopeEvaluationFailed(
                        "scope completion belongs to a different tool delimiter".into(),
                    ))
                };
                drop(continuation);
                if !cursor.execution.has_green() {
                    return cursor
                        .execution
                        .native(&self.environment, context)
                        .finish_scope(kernel, frame, body)
                        .await;
                }
                let operation = scopes::finish_scope(
                    self.environment.clone(),
                    kernel.clone(),
                    context.clone(),
                    frame,
                    body,
                );
                cursor.execution.enqueue_frontier(
                    std::mem::take(&mut cursor.scopes),
                    Box::pin(async move { (operation.await, ToolEffectCompletion::default()) }),
                );
            }
            boundary if !cursor.execution.has_green() => {
                let environment = self.environment.clone();
                return cursor
                    .execution
                    .native(&environment, context)
                    .resolve_effect(
                        self,
                        kernel,
                        owner,
                        &crate::CallAncestry::begin(context.actor),
                        boundary,
                    )
                    .await
                    .outcome;
            }
            boundary => {
                let boundary = prepare_execution_effect(context, &owner, boundary);
                let (boundary, _) = cursor
                    .execution
                    .native(&self.environment, context)
                    .prepare_display(
                        boundary,
                        DEFAULT_DISPLAY_CHARACTER_ALLOWANCE,
                        None,
                        None,
                        crate::request::sources::CallbackExecution {
                            context: context.clone(),
                            snapshot: owner.issued_snapshot().cloned(),
                            scope: owner.callback_scope(),
                        },
                    )
                    .await?;
                match self
                    .prepare_invocation_wait(kernel, context, &owner, boundary, None)
                    .await?
                {
                    Ok(wait) => {
                        let observed_child = wait.observe_after_resume();
                        let control = owner.control().expect("tool frontier wait owner");
                        control.arm_sleep();
                        let work = owner
                            .ephemeral_work()
                            .expect("tool frontier resource owner");
                        let commands_permitted = self
                            .descriptor
                            .capabilities()
                            .effect_keys()
                            .contains(&crate::ActorEffectKey::Commands);
                        let operation = owned_workbench::await_effect(
                            self.environment.clone(),
                            kernel.clone(),
                            context.clone(),
                            control,
                            wait,
                            commands_permitted,
                            work,
                            owner.model(),
                        );
                        cursor.execution.enqueue_frontier(
                            std::mem::take(&mut cursor.scopes),
                            Box::pin(async move {
                                let result = operation.await;
                                let outcome = if result.retained_job_binding.is_some() {
                                    Err(ResidentActorWorkbenchError::ActorProtocol(
                                        "notebook command binding reached the tool frontier".into(),
                                    ))
                                } else {
                                    result.outcome
                                };
                                (outcome, ToolEffectCompletion { observed_child })
                            }),
                        );
                    }
                    Err(boundary) => {
                        // Actor protocol transitions stay under the original exclusive tool owner.
                        let environment = self.environment.clone();
                        return cursor
                            .execution
                            .native(&environment, context)
                            .resolve_effect(
                                self,
                                kernel,
                                owner,
                                &crate::CallAncestry::begin(context.actor),
                                boundary,
                            )
                            .await
                            .outcome;
                    }
                }
            }
        }
        self.next_tool_frontier(kernel, context, cursor).await
    }

    async fn next_tool_frontier(
        &mut self,
        kernel: &KernelContext,
        context: &ActorSessionContext,
        cursor: &mut ToolCursor,
    ) -> Result<ResidentOutcome, ResidentActorWorkbenchError> {
        loop {
            cursor.check_admission(kernel)?;
            let retirement = kernel.retained_exit();
            let execution = &mut cursor.execution;
            let completion = tokio::select! {
                biased;
                cause = cursor.control.wait_for_cancellation() => {
                    cursor.work.close(); execution.cancel_parent();
                    return Err(ResidentActorWorkbenchError::InvocationCancelled(cause));
                }
                terminal = retirement.wait_requested_shutdown() => {
                    cursor.work.close(); execution.cancel_parent();
                    return Err(ResidentActorWorkbenchError::RetiredBeforeAdmission(terminal));
                }
                completion = execution.next() => completion?,
            };
            if let Some(mut frontier) = execution.apply(self, context, completion)? {
                cursor.scopes = frontier.scopes;
                let result = frontier.result.take().expect("ready native tool frontier");
                if result.is_ok()
                    || matches!(&result, Err(ResidentActorWorkbenchError::Delivered(_)))
                {
                    if let Some(child) = frontier
                        .attachment
                        .and_then(|attachment| attachment.observed_child)
                    {
                        self.record_child_observation(child);
                    }
                }
                return result;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_owner_retains_original_invocation_and_interaction_control() {
        let actor = ActorRef {
            id: crate::ActorId(145),
            incarnation: crate::Incarnation::FIRST,
        };
        let control = crate::WorkbenchExecutionControl::untracked();
        let work = InvocationWork::new_neutral(actor, control.reservation_owner(actor).unwrap());
        let cursor = ToolCursor::new(
            work.clone(),
            control.clone(),
            CheckpointPublication::Resident,
            None,
        );
        let owner = cursor.owner();
        assert!(Arc::ptr_eq(&owner.invocation_work().unwrap(), &work));
        assert!(Arc::ptr_eq(&owner.ephemeral_work().unwrap(), &work));
        assert!(Arc::ptr_eq(&owner.interaction_control().unwrap(), &control));
        assert!(cursor.is_main_terminal());
        let child = work.new_scope().unwrap();
        let wait_control = crate::WorkbenchExecutionControl::untracked();
        let child_owner = CurrentEffectOwner::Scoped {
            base: Box::new(owner),
            scope: child.clone(),
            wait_control: Some(wait_control.clone()),
        };
        assert!(Arc::ptr_eq(&child_owner.control().unwrap(), &wait_control));
        assert!(Arc::ptr_eq(
            &child_owner.interaction_control().unwrap(),
            &control
        ));
        assert!(Arc::ptr_eq(&child_owner.invocation_work().unwrap(), &work));
        assert!(Arc::ptr_eq(&child_owner.ephemeral_work().unwrap(), &child));
        control.request_cancellation();
        assert!(child_owner
            .interaction_control()
            .unwrap()
            .cancellation_requested());
        assert!(!child_owner.control().unwrap().cancellation_requested());
    }
    #[tokio::test]
    async fn main_tool_reply_progress_polls_retained_fifo_frontier() {
        use tidepool_runtime::session::registry::{CheckoutRequest, SessionRegistry};
        let actor = ActorRef {
            id: crate::ActorId(146),
            incarnation: crate::Incarnation::FIRST,
        };
        let control = crate::WorkbenchExecutionControl::untracked();
        let work = InvocationWork::new_neutral(actor, control.reservation_owner(actor).unwrap());
        let mut cursor = ToolCursor::new(work, control, CheckpointPublication::Resident, None);
        let session = tidepool_repr::SessionId(993);
        let machines = Arc::new(SessionRegistry::<(), u8>::new());
        assert!(machines.insert_idle(session, Box::new(())).is_none());
        let held = machines.checkout_run(session).unwrap().detach();

        let queued_machines = machines.clone();
        let mut green = super::green::GreenInvocation::default();
        green.enqueue_frontier(
            Vec::new(),
            Box::pin(async move {
                let checkout = queued_machines
                    .checkout_queued(session, CheckoutRequest::Run)
                    .await
                    .unwrap()
                    .detach();

                checkout.restore_suspended(Vec::new());
                (
                    Err(ResidentActorWorkbenchError::InvocationCancelled(
                        crate::WorkbenchCancellationCause::Unknown,
                    )),
                    ToolEffectCompletion::default(),
                )
            }),
        );
        assert!(matches!(
            futures_util::poll!(Box::pin(green.next())),
            std::task::Poll::Pending
        ));
        cursor.execution = super::green::InvocationExecution::from_green(green);
        assert!(
            cursor.is_main_terminal(),
            "main terminal does not release retained frontiers"
        );
        let resume = machines.checkout_queued(session, CheckoutRequest::Run);
        tokio::pin!(resume);
        assert!(matches!(
            futures_util::poll!(&mut resume),
            std::task::Poll::Pending
        ));
        held.restore_suspended(Vec::new());
        let checkout = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            cursor.execution.test_drive(resume),
        )
        .await
        .expect("retained frontier releases FIFO before main reply continuation")
        .unwrap();
        let checkout = checkout.detach();

        checkout.restore_suspended(Vec::new());
        let completion = cursor.execution.next().await.unwrap();
        assert!(matches!(
            completion.result,
            Some(Err(ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::Unknown
            )))
        ));
        assert!(completion.attachment.is_some());
    }
}

#[cfg(test)]
mod cancellation_receipt_tests {
    use super::*;

    #[tokio::test]
    async fn parked_cancellation_retains_current_unit_evidence_and_winning_cause() {
        use crate::WorkbenchCancellationCause as Cause;
        use WorkbenchOperationDisposition as Disposition;
        let fixture = super::super::invocation_work::tests::Fixture::start().await;
        for cause in [
            Cause::DeliveredInput,
            Cause::ProviderFailureCleanup,
            Cause::RoundFailureCleanup,
            Cause::ExplicitCancellation,
            Cause::Retirement,
            Cause::Unknown,
        ] {
            for evidence in 0..3 {
                let context = ActorDescriptor::new(
                    "cancellation evidence",
                    crate::ActorPlacement {
                        session: tidepool_repr::SessionId(913),
                        resource_scope: RealmId::ROOT,
                        lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
                    },
                )
                .session_context(fixture.actor.identity());
                let mut behavior = ResidentKernelBehavior::with_boot(
                    ActorDescriptor::new("cancellation evidence", context.placement),
                    fixture.environment.clone(),
                    ResidentBoot::Workbench,
                    Vec::new(),
                );
                let control = crate::WorkbenchExecutionControl::untracked();
                let execution = control.execution_id(context.actor);
                let reservation_owner = control.reservation_owner(context.actor).unwrap();
                let request = WorkbenchRequest::from_cell_input("earlier\ncurrent\ntrailing")
                    .with_execution_id(execution.clone());
                let work = behavior
                    .workbench_executions
                    .lock()
                    .begin_selecting_invocation(
                        context.actor,
                        &execution,
                        &request,
                        None,
                        &control,
                    );
                let mut tool = ToolCursor::new(
                    work.clone(),
                    control.clone(),
                    CheckpointPublication::Resident,
                    None,
                );
                let mut green = super::super::green::GreenInvocation::default();
                let (held, dropped) = tokio::sync::oneshot::channel::<()>();
                green.enqueue_frontier(
                    Vec::new(),
                    Box::pin(async move {
                        let _held = held;
                        std::future::pending().await
                    }),
                );
                tool.execution = InvocationExecution::from_green(green);
                let source = {
                    let waiting = behavior.next_tool_frontier(&fixture.kernel, &context, &mut tool);
                    tokio::pin!(waiting);
                    assert!(futures_util::poll!(&mut waiting).is_pending());
                    assert!(control.request_cancellation_with_cause(cause));
                    // A later cleanup request cannot replace the winning attribution.
                    assert!(!control.request_cancellation_with_cause(Cause::Unknown));
                    waiting
                        .await
                        .expect_err("real parked owner observes cancellation")
                };
                assert!(
                    matches!(&source, ResidentActorWorkbenchError::InvocationCancelled(actual) if *actual == cause)
                );
                assert_eq!(
                    source.to_string(),
                    format!("resident invocation cancelled: {cause}")
                );
                assert!(
                    dropped.await.is_err(),
                    "cancellation drops the actual retained frontier"
                );

                let prior = WorkbenchItemReceipt {
                    presentation: None,
                    diagnostics: Vec::new(),
                    index: 0,
                    kind: None,
                    span: None,
                    source_items: Vec::new(),
                    status: WorkbenchItemStatus::Committed,
                    output: "earlier committed output".into(),
                    value: None,
                    warnings: Vec::new(),
                    installed_bindings: vec!["earlier".into()],
                    operations: Vec::new(),
                    terminal_transfer: None,
                    failure_layer: None,
                };
                let mut cursor = WorkbenchCursor::default();
                cursor.index = 1;
                cursor.receipts.push(prior.clone());
                // Seed the production buffer state after output is captured and before
                // the parked effect settles. This is an evidence-retention component
                // control, not an authored Console execution.
                if evidence != 0 {
                    cursor
                        .unit
                        .effect_output
                        .push(WorkbenchEffectOutput::Explicit(
                            "current output witness".into(),
                        ));
                }
                if evidence == 2 {
                    cursor.unit.recovered_bindings = vec!["retained".into(), "retained".into()];
                    cursor.unit.operations = [
                        Disposition::Committed,
                        Disposition::Read,
                        Disposition::Staged,
                        Disposition::Unknown,
                        Disposition::Prepared,
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(ordinal, disposition)| WorkbenchOperationReceipt {
                        display_publication: None,
                        display: None,
                        id: WorkbenchOperationId {
                            execution: execution.clone(),
                            input_unit_index: 1,
                            effect_ordinal: ordinal,
                        },
                        effect: format!("operation {ordinal}"),
                        disposition,
                    })
                    .collect();
                }
                let mut expected_operations = cursor.unit.operations.clone();
                for operation in &mut expected_operations {
                    if operation.disposition == Disposition::Prepared {
                        operation.disposition = Disposition::Unknown;
                    }
                }
                let failure = workbench_failure_from_active_unit(&mut cursor, 3, source);
                assert!(cursor.unit.operations.is_empty());
                assert!(cursor.unit.effect_output.is_empty());
                assert!(cursor.unit.recovered_bindings.is_empty());
                assert_eq!(failure.receipts.len(), 2);
                assert_eq!(failure.receipts[0], prior);
                let current = &failure.receipts[1];
                assert_eq!(current.status, WorkbenchItemStatus::Stopped);
                assert_eq!(current.failure_layer, None);
                assert_eq!(current.operations, expected_operations);
                assert_eq!(
                    current.output.matches("current output witness").count(),
                    usize::from(evidence != 0)
                );
                if evidence == 2 {
                    assert_eq!(current.installed_bindings, ["retained"]);
                    assert_eq!(
                        current
                            .operations
                            .iter()
                            .map(|operation| operation.disposition)
                            .collect::<Vec<_>>(),
                        [
                            Disposition::Committed,
                            Disposition::Read,
                            Disposition::Staged,
                            Disposition::Unknown,
                            Disposition::Unknown
                        ]
                    );
                } else {
                    assert!(current.operations.is_empty() && current.installed_bindings.is_empty());
                    assert_eq!(
                        current.output,
                        if evidence == 1 {
                            "current output witness"
                        } else {
                            ""
                        }
                    );
                }
                let expected = failure.receipts.clone();
                let mut state = WorkbenchExecutionState {
                    cell_span: cell_execution_span(&context, &request),
                    request,
                    replay_request: None,
                    invocation: None,
                    cursor,
                    effects: WorkbenchEffectState {
                        context,
                        control: Some(control.clone()),
                        invocation_work: work,
                        reservation_owner,
                        supersession: None,
                        issued_snapshot: None,
                        callback_scope: None,
                        lifecycle: None,
                        initial_context: false,
                        display_receipt_owner: None,
                        public_visibility: None,
                        model: None,
                        context_binding: None,
                        operation: crate::kernel::WorkbenchToolOperation::Unbound(None),
                        admitted_source: Default::default(),
                        publication: CheckpointPublication::Resident,
                        after_tool_active: false,
                        terminal_transfer: None,
                    },
                };
                let finalization =
                    behavior.begin_workbench_finalization(&state, &fixture.kernel, Err(failure));
                let finalized =
                    settle_workbench_finalization(fixture.environment.clone(), finalization).await;
                assert!(finalized.cleanup_confirmed);
                let (result, notifications) =
                    behavior.complete_workbench_finalization(&mut state, finalized);
                assert!(notifications.is_empty());
                let error = result.expect_err("cancelled unit cannot commit");
                assert!(error.is_cancelled());
                assert_eq!(error.receipts(), expected);
                assert!(error
                    .to_string()
                    .contains(&format!("resident invocation cancelled: {cause}")));
                assert!(state.cursor.after_tool.is_none() && behavior.after_tool.rows().is_empty());
                assert!(
                    state.effects.supersession.is_none()
                        && control.generation_supersession().is_none()
                );
                let response = workbench_response(
                    WorkbenchRunStatus::RequestCancelled,
                    error.receipts().to_vec(),
                    1,
                    3,
                    None,
                );
                assert_eq!(response.items[0], prior);
                assert_eq!(response.items[1].status, WorkbenchItemStatus::Stopped);
                assert_eq!(response.items[2].status, WorkbenchItemStatus::NotRun);
                assert!(
                    response.items[2].output.is_empty() && response.items[2].operations.is_empty()
                );
            }
        }
        fixture.finish().await;
    }
}
