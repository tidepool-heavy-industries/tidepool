use super::*;
use crate::command_jobs::CommandControl;
use crate::generated::commands::CommandsReq;
use crate::request::ResourceCleanupOwner;
use tidepool_bridge_effects::CommandError;

pub(super) mod render;

/// Effects retain owner settlement separately from their Haskell continuation.
pub(super) struct CommandResolution {
    pub supersession: Option<Arc<crate::local_actor::run_control::CommittedGenerationSupersession>>,
    pub disposition: WorkbenchOperationDisposition,
    pub outcome: Result<ResidentOutcome, ResidentActorWorkbenchError>,
}

impl CommandResolution {
    /// Ordinary effects classify response delivery through the existing native
    /// error boundary. Owners with an independent settlement supply it directly.
    pub(super) fn from_outcome(
        outcome: Result<ResidentOutcome, ResidentActorWorkbenchError>,
    ) -> Self {
        let disposition = match &outcome {
            Ok(_) => WorkbenchOperationDisposition::Committed,
            Err(error) => disposition_for_non_command_failure(error),
        };
        Self::settled(disposition, outcome)
    }

    pub(super) fn settled(
        disposition: WorkbenchOperationDisposition,
        outcome: Result<ResidentOutcome, ResidentActorWorkbenchError>,
    ) -> Self {
        Self {
            disposition,
            outcome,
            supersession: None,
        }
    }

    pub(super) fn ordinary(
        operation: futures_util::future::BoxFuture<
            'static,
            Result<ResidentOutcome, ResidentActorWorkbenchError>,
        >,
    ) -> futures_util::future::BoxFuture<'static, Self> {
        Box::pin(async move { Self::from_outcome(operation.await) })
    }
}

pub(super) fn disposition<T>(result: &Result<T, CommandError>) -> WorkbenchOperationDisposition {
    match result {
        Ok(_) | Err(CommandError::CommandOutputPending) => WorkbenchOperationDisposition::Committed,
        Err(
            CommandError::CommandInvalid(_)
            | CommandError::CommandUnauthorized
            | CommandError::CommandInputRejected(_)
            | CommandError::CommandStreamsUnavailable(_),
        ) => WorkbenchOperationDisposition::Rejected,
        Err(_) => WorkbenchOperationDisposition::Unknown,
    }
}

struct CommandRetention {
    kernel: KernelContext,
    jobs: crate::command_jobs::CommandJobs,
    caller: ActorRef,
    id: String,
    marker: ResourceCleanupOwner,
    source: Option<Arc<InvocationWork>>,
    destination: Option<Arc<InvocationWork>>,
    destination_run: bool,
}

async fn commit_cleanup_transfer(
    jobs: &crate::command_jobs::CommandJobs,
    kernel: &KernelContext,
    caller: ActorRef,
    id: &str,
    expected: &ResourceCleanupOwner,
    destination: ResourceCleanupOwner,
) -> Result<(), CommandError> {
    let transfer = jobs
        .reserve_cleanup_owner_transfer(kernel, caller, id, expected, destination)
        .await?;
    let ((), completion) = transfer.publish(|_| ())?;
    completion.await
}

impl CommandRetention {
    async fn commit(self) -> Result<(), CommandError> {
        let Self {
            kernel,
            jobs,
            caller,
            id,
            marker,
            source,
            destination,
            destination_run,
        } = self;
        if destination_run {
            // Backend supply captures the original principal and filesystem
            // grants. Until then, retirement still belongs to the old owner.
            jobs.supplied(&id).await?;
            return match source {
                Some(source) => {
                    source
                        .transfer_command_to_run(&jobs, &kernel, caller, &id)
                        .await
                }
                None => {
                    commit_cleanup_transfer(
                        &jobs,
                        &kernel,
                        caller,
                        &id,
                        &marker,
                        ResourceCleanupOwner::Run,
                    )
                    .await
                }
            };
        }
        match (source, destination) {
            (Some(source), Some(destination)) => {
                source.transfer_command_to_owner(&destination, &jobs, caller, &id)
            }
            (Some(source), None) => source.transfer_command_to_actor(&jobs, caller, &id),
            (None, Some(destination)) if marker == ResourceCleanupOwner::Run => {
                destination
                    .adopt_run_command(&jobs, &kernel, caller, &id)
                    .await
            }
            (None, Some(destination)) => destination.adopt_actor_command(&jobs, caller, &id),
            (None, None) => {
                commit_cleanup_transfer(
                    &jobs,
                    &kernel,
                    caller,
                    &id,
                    &marker,
                    ResourceCleanupOwner::Actor,
                )
                .await
            }
        }
    }
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    pub(super) fn prepare_command_ownership(
        &self,
        kernel: &KernelContext,
        context: &ActorSessionContext,
        effect_owner: &CurrentEffectOwner<'_>,
        continuation: ResidentHole,
        request: CommandsReq,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<ResidentOutcome, ResidentActorWorkbenchError>,
    > {
        let permitted = self
            .descriptor
            .capabilities()
            .effect_keys()
            .contains(&crate::ActorEffectKey::Commands);
        let environment = self.environment.clone();
        let context = context.clone();
        let kernel = kernel.clone();
        match request {
            CommandsReq::CommandRetainWith(id, lifetime) => {
                let result = if permitted {
                    self.retain_command(
                        &kernel,
                        context.actor,
                        &context,
                        effect_owner,
                        &id,
                        lifetime,
                    )
                } else {
                    Err(CommandError::CommandUnauthorized)
                };
                Box::pin(async move {
                    let result = match result {
                        Ok(prepared) => prepared.commit().await,
                        Err(error) => Err(error),
                    };
                    environment
                        .runner
                        .resume_value(context, continuation, result)
                        .await
                })
            }
            CommandsReq::CommandStartOwnedWith(spec, lifetime) => {
                let selected = if permitted {
                    self.command_resource_owner(&context, effect_owner, lifetime)
                } else {
                    Err(CommandError::CommandUnauthorized)
                };
                Box::pin(async move {
                    let owner = match selected {
                        Ok(owner) => owner,
                        Err(error) => {
                            return environment
                                .runner
                                .resume_value(context, continuation, Err::<String, _>(error))
                                .await;
                        }
                    };
                    if lifetime == crate::WorkerLifetime::RunOwned {
                        let mut result =
                            super::command_settlement::CommandSettlements::new(&environment)
                                .start(&kernel, spec, false, None)
                                .await;
                        if let Ok(id) = &result {
                            let transfer = match environment.commands.supplied(id).await {
                                Ok(()) => {
                                    commit_cleanup_transfer(
                                        &environment.commands,
                                        &kernel,
                                        context.actor,
                                        id,
                                        &ResourceCleanupOwner::Actor,
                                        ResourceCleanupOwner::Run,
                                    )
                                    .await
                                }
                                Err(error) => Err(error),
                            };
                            if let Err(error) = transfer {
                                drop(
                                    environment
                                        .commands
                                        .control(context.actor, id, CommandControl::Cancel)
                                        .await,
                                );
                                result = Err(error);
                            }
                        }
                        return environment
                            .runner
                            .resume_value(context, continuation, result)
                            .await;
                    }
                    resolve_command(
                        &environment,
                        &kernel,
                        &context,
                        continuation,
                        CommandsReq::CommandStartWith(spec),
                        permitted,
                        None,
                        owner.as_deref(),
                    )
                    .await
                    .outcome
                })
            }
            _ => unreachable!("command ownership operation"),
        }
    }

    fn command_resource_owner(
        &self,
        context: &ActorSessionContext,
        effect_owner: &CurrentEffectOwner<'_>,
        lifetime: crate::WorkerLifetime,
    ) -> Result<Option<Arc<InvocationWork>>, CommandError> {
        self.resolve_resource_owner(context, effect_owner, lifetime)
            .map_err(|error| CommandError::CommandUnavailable(error.to_string()))
    }

    fn retain_command(
        &self,
        kernel: &KernelContext,
        caller: ActorRef,
        context: &ActorSessionContext,
        effect_owner: &CurrentEffectOwner<'_>,
        id: &str,
        lifetime: crate::WorkerLifetime,
    ) -> Result<CommandRetention, CommandError> {
        let jobs = &self.environment.commands;
        let marker = jobs.cleanup_owner(caller, id)?;
        let destination = self.command_resource_owner(context, effect_owner, lifetime)?;
        let source = match &marker {
            ResourceCleanupOwner::Actor | ResourceCleanupOwner::Run => None,
            marker => Some(
                self.retained_scope_roots()
                    .into_iter()
                    .find_map(|root| root.find_command_owner(marker))
                    .ok_or_else(|| {
                        CommandError::CommandUnavailable(
                            "command cleanup owner is no longer retained".into(),
                        )
                    })?,
            ),
        };
        Ok(CommandRetention {
            kernel: kernel.clone(),
            jobs: jobs.clone(),
            caller,
            id: id.into(),
            marker,
            source,
            destination,
            destination_run: lifetime == crate::WorkerLifetime::RunOwned,
        })
    }

    pub(super) async fn resolve_command(
        &mut self,
        kernel: &KernelContext,
        context: &ActorSessionContext,
        continuation: ResidentHole,
        request: CommandsReq,
        invocation: Option<&super::invocation_work::InvocationWork>,
    ) -> CommandResolution {
        let permitted = self
            .descriptor
            .capabilities()
            .effect_keys()
            .contains(&crate::ActorEffectKey::Commands);
        resolve_command(
            &self.environment,
            kernel,
            context,
            continuation,
            request,
            permitted,
            None,
            invocation,
        )
        .await
    }
}

pub(super) async fn resolve_command<H, O>(
    environment: &ResidentEnvironment<H, O>,
    kernel: &KernelContext,
    context: &ActorSessionContext,
    continuation: ResidentHole,
    request: CommandsReq,
    permitted: bool,
    control: Option<&crate::WorkbenchExecutionControl>,
    invocation: Option<&super::invocation_work::InvocationWork>,
) -> CommandResolution
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let jobs = environment.commands.clone();
    let owner = context.actor;
    let mut settled = WorkbenchOperationDisposition::Unknown;
    // The job remains owned by CommandJobs. Cancelling this read-only wait
    // abandons only the cell's observation, before its native input is used.
    macro_rules! observe {
        ($waiting:expr) => {{
            match wait_for_observation(kernel, control, $waiting).await {
                Ok(observation) => observation,
                Err((control, stop)) => {
                    let error = environment
                        .runner
                        .abort_parked_wait(
                            context.clone(),
                            continuation,
                            control,
                            stop,
                            "command observation",
                        )
                        .await;
                    settled = disposition_for_non_command_failure(&error);
                    return Err(error);
                }
            }
        }};
    }
    macro_rules! answer {
        ($action:expr) => {{
            let result = if permitted {
                $action
            } else {
                Err(CommandError::CommandUnauthorized)
            };
            settled = disposition(&result);
            environment
                .runner
                .resume_value(context.clone(), continuation, result)
                .await
        }};
    }
    let notify_owner = matches!(&request, CommandsReq::CommandBackgroundWith(..));
    let outcome = async {
        match request {
            // An inspection-only actor runs commands in its read-only
            // project view; the mount, not this handler, prevents writes.
            CommandsReq::CommandStartWith(spec) | CommandsReq::CommandBackgroundWith(spec) => {
                answer!({
                    let started = super::command_settlement::CommandSettlements::new(environment)
                        .start(
                            kernel,
                            spec,
                            notify_owner,
                            if notify_owner { None } else { invocation },
                        )
                        .await;
                    started
                })
            }
            CommandsReq::CommandStartOwnedWith(..) | CommandsReq::CommandRetainWith(..) => {
                answer!(Err::<String, _>(CommandError::CommandUnavailable(
                    "command ownership requires its admitted resource owner".into(),
                )))
            }
            CommandsReq::CommandStatusWith(id) => answer!(jobs.status(owner, &id).await),
            CommandsReq::CommandAwaitWith(id, milliseconds) => {
                answer!(observe!(jobs.wait(owner, &id, milliseconds)))
            }
            CommandsReq::CommandAwaitAndNotifyWith(id, milliseconds) => answer!({
                let settlements = super::command_settlement::CommandSettlements::new(environment);
                let observed = observe!(async {
                    if jobs.owner(&id)? != owner {
                        return Err(CommandError::CommandUnauthorized);
                    }
                    jobs.wait(owner, &id, milliseconds).await
                });
                match observed {
                    Ok(observed) => {
                        settlements
                            .notify_after_observation(owner, &id, observed)
                            .await
                    }
                    Err(error) => Err(error),
                }
            }),
            CommandsReq::CommandCaptureReportWith(id) => answer!({
                let settlements = super::command_settlement::CommandSettlements::new(environment);
                observe!(settlements.capture_report(&id))
            }),
            CommandsReq::CommandRenderWith(id, request) => {
                answer!(observe!(render::render(&jobs, owner, &id, request)))
            }
            CommandsReq::CommandPresentWith(_, _) => {
                if !permitted {
                    settled = WorkbenchOperationDisposition::Rejected;
                    return Err(ResidentActorWorkbenchError::ActorProtocol(
                        "command presentation is not authorized".into(),
                    ));
                }
                settled = WorkbenchOperationDisposition::Committed;
                environment
                    .runner
                    .resume_unit(context.clone(), continuation)
                    .await
            }
            CommandsReq::CommandOutputWith(id, bytes) => answer!({
                match usize::try_from(bytes) {
                    Ok(bytes) => jobs.output(owner, &id, bytes).await,
                    Err(_) => Err(CommandError::CommandInvalid(
                        "output byte count must be nonnegative".into(),
                    )),
                }
            }),
            CommandsReq::CommandReadWith(id, stream, position) => {
                answer!(jobs.read(owner, &id, stream, position).await)
            }
            CommandsReq::CommandInputWith(id, text) => {
                answer!(jobs.control(owner, &id, CommandControl::Input(text)).await)
            }
            CommandsReq::CommandFinishInputWith(id, text) => {
                answer!(
                    jobs.control(owner, &id, CommandControl::InputAndClose(text))
                        .await
                )
            }
            CommandsReq::CommandCloseInputWith(id) => {
                answer!(jobs.control(owner, &id, CommandControl::CloseInput).await)
            }
            CommandsReq::CommandDetachWith(id) => answer!({
                match invocation {
                    Some(invocation) => invocation.detach_command(&jobs, owner, &id),
                    None => jobs.owner(&id).and_then(|actual| {
                        if actual == owner {
                            Ok(())
                        } else {
                            Err(CommandError::CommandUnauthorized)
                        }
                    }),
                }
            }),
            CommandsReq::CommandCancelWith(id) => {
                answer!(jobs.control(owner, &id, CommandControl::Cancel).await)
            }
            CommandsReq::CommandResizeWith(id, rows, columns) => answer!({
                match (u16::try_from(rows), u16::try_from(columns)) {
                    (Ok(rows), Ok(columns)) if rows > 0 && columns > 0 => {
                        jobs.control(owner, &id, CommandControl::Resize { rows, columns })
                            .await
                    }
                    _ => Err(CommandError::CommandInvalid(
                        "terminal dimensions must be 1..65535".into(),
                    )),
                }
            }),
        }
    }
    .await;
    if let Some(control) = control {
        control.finish_sleep();
    }
    CommandResolution {
        disposition: settled,
        outcome,
        supersession: None,
    }
}

pub(super) fn ownership_operation(request: &CommandsReq) -> bool {
    matches!(
        request,
        CommandsReq::CommandStartOwnedWith(..) | CommandsReq::CommandRetainWith(..)
    )
}

pub(super) fn waits_for_completion(request: &CommandsReq) -> bool {
    matches!(
        request,
        CommandsReq::CommandAwaitWith(..)
            | CommandsReq::CommandAwaitAndNotifyWith(..)
            | CommandsReq::CommandCaptureReportWith(..)
            | CommandsReq::CommandRenderWith(..)
    )
}

async fn wait_for_observation<'a, F: std::future::Future>(
    kernel: &KernelContext,
    control: Option<&'a crate::WorkbenchExecutionControl>,
    waiting: F,
) -> Result<
    F::Output,
    (
        &'a crate::WorkbenchExecutionControl,
        crate::resident_tools::ParkedWaitStop,
    ),
> {
    match control {
        Some(control) => control
            .wait_parked(&kernel.retained_exit(), waiting)
            .await
            .map_err(|stop| (control, stop)),
        None => Ok(waiting.await),
    }
}

#[cfg(test)]
mod retention_tests {
    #[test]
    fn permanently_unavailable_streams_are_a_refused_read_not_an_uncertain_effect() {
        use tidepool_bridge_effects::CommandError;
        assert_eq!(
            super::disposition::<()>(&Err(CommandError::CommandStreamsUnavailable(
                "never available".into()
            ))),
            WorkbenchOperationDisposition::Rejected
        );
        assert_eq!(
            super::disposition::<()>(&Err(CommandError::CommandUnavailable(
                "lost transport".into()
            ))),
            WorkbenchOperationDisposition::Unknown
        );
        assert_eq!(
            super::disposition::<()>(&Err(CommandError::CommandOutputPending)),
            WorkbenchOperationDisposition::Committed
        );
    }
    use super::*;
    use crate::resident_actor::invocation_work::tests::Fixture;
    use std::time::Duration;
    use tidepool_bridge_effects::{CommandInput, CommandSourceCapture, CommandSpec};

    #[tokio::test]
    async fn a_command_observation_ready_during_retirement_cannot_resume() {
        use crate::resident_tools::ParkedWaitStop;
        let fixture = Fixture::start().await;
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        assert!(matches!(
            wait_for_observation(&fixture.kernel, Some(&control), std::future::ready(17)).await,
            Ok(17)
        ));
        control.finish_sleep();
        control.arm_sleep();
        let cause = crate::WorkbenchCancellationCause::ExplicitCancellation;
        let cancelled = wait_for_observation(&fixture.kernel, Some(&control), async {
            assert!(control.request_cancellation_with_cause(cause));
        })
        .await;
        assert!(matches!(cancelled, Err((_, ParkedWaitStop::Cancelled))));
        assert_eq!(control.cancellation_cause(), Some(cause));

        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let terminal =
            crate::ActorTerminal::new(crate::ActorExitKind::Cancelled, "command owner retired");
        let result = wait_for_observation(&fixture.kernel, Some(&control), async {
            fixture
                .kernel
                .retained_exit()
                .request_shutdown(terminal.clone());
        })
        .await;
        assert!(
            matches!(result, Err((_, ParkedWaitStop::Retired(observed))) if observed == terminal)
        );
        assert_eq!(control.cancellation_cause(), None);
        assert!(
            control
                .claim_parked_wake(&crate::RetainedActorExit::new())
                .is_ok(),
            "retirement refused the observation's claim"
        );
        fixture.finish().await;
    }

    #[tokio::test]
    async fn native_abort_refusals_and_unselected_waits_keep_original_outcomes() {
        crate::resident_workbench::with_test_compiler_owner(|preparation| async move {
            let fixture = Fixture::start().await;
            let (mut session, mut context, source, mut parked, _root) =
                crate::resident_workbench::request_tests::activation_session_fixture_counted(|_| {}, true);
            context.actor = fixture.actor.identity();
            let (hole, input) = parked.remove(0);
            let id = hole.cont_id().to_owned();
            session.abort_continuation(&id).unwrap();
            let machines = Arc::new(ActorMachineRegistry::new());
            assert!(machines.insert_idle(context.placement.session, Box::new(session)).is_none());
            let runner = ResidentActorRunner::new(machines, source.bind_preparation(preparation));
            let mut unavailable = context.clone();
            unavailable.placement.session = tidepool_runtime::session::fresh_session_id();
            let unknown_session = unavailable.placement.session;
            let refusal_control = crate::WorkbenchExecutionControl::untracked();
            refusal_control.arm_sleep();
            assert!(refusal_control.request_cancellation_with_cause(crate::WorkbenchCancellationCause::ExplicitCancellation));
            let error = runner.abort_cancelled_live(unavailable, hole.clone(), &refusal_control).await;
            assert!(matches!(error,
                ResidentActorWorkbenchError::Checkout(tidepool_runtime::session::registry::CheckoutError::Unknown(actual))
                if actual == unknown_session));
            assert!(refusal_control.cancellation_requested());
            let error = runner.abort_cancelled_live(context.clone(), hole, &refusal_control).await;
            assert!(matches!(error, ResidentActorWorkbenchError::Resident(
                ResidentError::WrongContinuation { attempted, .. }) if attempted == id));
            assert!(refusal_control.cancellation_requested(), "refusal cannot acknowledge cancellation");
            drop(input);
            let (unclaimed_hole, unclaimed_input) = parked.remove(0);
            let unclaimed_control = crate::WorkbenchExecutionControl::untracked();
            unclaimed_control.arm_sleep();
            let error = runner.abort_cancelled_live(context.clone(), unclaimed_hole.clone(), &unclaimed_control).await;
            assert!(matches!(error, ResidentActorWorkbenchError::NoWinningCancellation));
            assert_eq!(unclaimed_control.cancellation_cause(), None);
            runner.abort_live(context.clone(), unclaimed_hole).await.unwrap();
            drop(unclaimed_input);
            let mut environment = fixture.environment.clone();
            environment.runner = runner;

            let (command_hole, command_input) = parked.remove(0);
            let command_control = crate::WorkbenchExecutionControl::untracked();
            command_control.arm_sleep();
            assert!(command_control.claim_parked_wake(&fixture.kernel.retained_exit()).is_ok());
            let resolution = resolve_command(
                &environment, &fixture.kernel, &context, command_hole,
                CommandsReq::CommandAwaitWith("unselected-observation".into(), 0),
                true, Some(&command_control), None,
            ).await;
            assert!(matches!(resolution.outcome, Err(ResidentActorWorkbenchError::ActorProtocol(_))));
            assert_eq!(command_control.cancellation_cause(), None);
            assert!(command_control.request_cancellation_with_cause(crate::WorkbenchCancellationCause::ExplicitCancellation));
            drop(command_input);

            let (drain_hole, drain_input) = parked.remove(0);
            let target = fixture.spawn_request_child().await;
            let drain_control = crate::WorkbenchExecutionControl::untracked();
            drain_control.arm_sleep();
            assert!(drain_control.claim_parked_wake(&fixture.kernel.retained_exit()).is_ok());
            let resolution = super::super::drain_wait::await_drain(
                environment.clone(), fixture.kernel.clone(), context.clone(),
                drain_control.clone(), drain_hole, target,
            ).await;
            // This fixture behavior rejects draining. Preserve that target
            // refusal independently of the caller's unselected wake.
            assert_eq!(resolution.disposition, WorkbenchOperationDisposition::Rejected);
            assert!(matches!(resolution.outcome, Err(ResidentActorWorkbenchError::ActorProtocol(_))));
            assert_eq!(drain_control.cancellation_cause(), None);
            assert!(drain_control.request_cancellation_with_cause(crate::WorkbenchCancellationCause::ExplicitCancellation));
            drop(drain_input);

            for already_aborted in [false, true] {
                let (hole, input) = parked.remove(0);
                let id = hole.cont_id().to_owned();
                if already_aborted {
                    environment.runner.abort_live(context.clone(), hole.clone()).await.unwrap();
                }
                let target = fixture.spawn_request_child().await;
                let expected = format!("actor {} rejected the invocation: actor does not support draining", target.identity());
                let control = crate::WorkbenchExecutionControl::untracked();
                control.arm_sleep();
                let resolution = super::super::drain_wait::await_drain(
                    environment.clone(), fixture.kernel.clone(), context.clone(), control,
                    hole.clone(), target,
                ).await;
                assert_eq!(resolution.disposition, WorkbenchOperationDisposition::Rejected);
                if already_aborted {
                    assert!(matches!(resolution.outcome,
                        Err(ResidentActorWorkbenchError::FinalizationAfterFailure { primary, secondary })
                            if matches!(*primary, ResidentActorWorkbenchError::ActorProtocol(ref detail) if detail == &expected)
                            && matches!(*secondary, ResidentActorWorkbenchError::Resident(
                                ResidentError::WrongContinuation { ref attempted, .. }) if attempted == &id)));
                } else {
                    assert!(matches!(resolution.outcome,
                        Err(ResidentActorWorkbenchError::ActorProtocol(detail)) if detail == expected));
                    assert!(matches!(environment.runner.abort_live(context.clone(), hole).await,
                        Err(ResidentActorWorkbenchError::Resident(ResidentError::WrongContinuation { attempted, .. }))
                            if attempted == id));
                }
                drop(input);
            }
            let (retired_hole, retired_input) = parked.remove(0);
            let (retired_command, command_input) = parked.remove(0);
            for (sibling, input) in parked {
                environment.runner.abort_live(context.clone(), sibling).await.unwrap();
                drop(input);
            }
            let retirement_control = crate::WorkbenchExecutionControl::untracked();
            retirement_control.arm_sleep();
            let claim = retirement_control.publication_decision().claim_commit().unwrap();
            let terminal = fixture.kernel.retained_exit().request_shutdown(crate::ActorTerminal::new(
                crate::ActorExitKind::Cancelled, "nonwinning retirement"));
            let command_control = crate::WorkbenchExecutionControl::untracked();
            command_control.arm_sleep();
            let command_claim = command_control.publication_decision().claim_commit().unwrap();
            let command_id = retired_command.cont_id().to_owned();
            let resolution = resolve_command(
                &environment, &fixture.kernel, &context, retired_command.clone(),
                CommandsReq::CommandAwaitWith("already-ready-refusal".into(), 0),
                true, Some(&command_control), None,
            ).await;
            assert!(matches!(resolution.outcome,
                Err(ResidentActorWorkbenchError::RetiredBeforeAdmission(actual)) if actual == terminal));
            assert!(matches!(environment.runner.abort_live(context.clone(), retired_command).await,
                Err(ResidentActorWorkbenchError::Resident(ResidentError::WrongContinuation { attempted, .. }))
                    if attempted == command_id));
            assert_eq!(command_control.cancellation_cause(), None);
            assert!(command_claim.before_rename_failure());
            drop(command_input);
            let outcome = tokio::time::timeout(Duration::from_secs(30), super::super::clock_wait::await_sleep(
                environment.clone(), fixture.kernel.clone(), context.clone(), retirement_control.clone(),
                retired_hole, Duration::from_secs(300),
            )).await.expect("retirement cannot resume a long timer as expired");
            assert!(matches!(outcome,
                Err(ResidentActorWorkbenchError::RetiredBeforeAdmission(actual)) if actual == terminal));
            assert_eq!(retirement_control.cancellation_cause(), None);
            assert!(claim.before_rename_failure());
            drop(retired_input);
            fixture.finish().await;
        }).await;
    }

    #[tokio::test]
    async fn run_retention_waits_for_original_backend_admission_before_publication() {
        let fixture = Fixture::start().await;
        let caller = fixture.actor.identity();
        let jobs = fixture.environment.commands.clone();
        let (id, backend) = jobs
            .start(
                &fixture.kernel,
                CommandSpec {
                    argv: vec!["admission-fixture".into()],
                    directory: None,
                    environment: vec![],
                    memory: 64 * 1024 * 1024,
                    input: CommandInput::ClosedInput,
                    source_capture: CommandSourceCapture::NoCapture,
                },
                None,
            )
            .await
            .unwrap();
        let prepared = CommandRetention {
            kernel: fixture.kernel.clone(),
            jobs: jobs.clone(),
            caller,
            id: id.clone(),
            marker: ResourceCleanupOwner::Actor,
            source: None,
            destination: None,
            destination_run: true,
        };
        let mut transfer = tokio::spawn(prepared.commit());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut transfer)
                .await
                .is_err()
        );
        assert_eq!(
            jobs.cleanup_owner(caller, &id).unwrap(),
            ResourceCleanupOwner::Actor
        );
        backend.supply(Err(CommandError::CommandUnavailable(
            "backend admission refused".into(),
        )));
        tokio::time::timeout(Duration::from_secs(1), transfer)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(jobs.owner(&id).unwrap(), caller);
        assert_eq!(
            jobs.cleanup_owner(caller, &id).unwrap(),
            ResourceCleanupOwner::Run
        );
        assert!(matches!(
            jobs.status(caller, &id).await.unwrap(),
            tidepool_bridge_effects::CommandStatus::CommandFinished(_)
        ));
        fixture.finish().await;
    }
}
