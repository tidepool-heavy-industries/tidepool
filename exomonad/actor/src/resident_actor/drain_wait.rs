//! Drain acknowledgement belongs to the exact target after RPC admission.

use super::*;

pub(crate) enum DrainWaitEvent {
    Settled {
        result: Result<(), KernelInvocationFailure>,
        deliver: bool,
    },
    Cancelled,
    Retired(ActorTerminal),
    RetiredAfterSettlement {
        result: Result<(), KernelInvocationFailure>,
        terminal: ActorTerminal,
    },
}

pub(crate) async fn wait_drain_event(
    target: &LocalActorRef,
    control: &Arc<crate::WorkbenchExecutionControl>,
    retirement: &crate::RetainedActorExit,
) -> DrainWaitEvent {
    tokio::select! {
        biased;
        terminal = retirement.wait_requested_shutdown() => DrainWaitEvent::Retired(terminal),
        _ = control.wait_for_cancellation() => DrainWaitEvent::Cancelled,
        result = target.drain() => {
            match retirement.claim_before_shutdown(|| control.claim_expiry()) {
                Ok(deliver) => DrainWaitEvent::Settled { result, deliver },
                Err(terminal) => DrainWaitEvent::RetiredAfterSettlement { result, terminal },
            }
        }
    }
}

fn drain_disposition(
    result: &Result<(), KernelInvocationFailure>,
) -> WorkbenchOperationDisposition {
    match result {
        Ok(()) => WorkbenchOperationDisposition::Committed,
        Err(KernelInvocationFailure::Rejected { .. }) => WorkbenchOperationDisposition::Rejected,
        Err(_) => WorkbenchOperationDisposition::Unknown,
    }
}

pub(super) async fn await_drain<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Arc<crate::WorkbenchExecutionControl>,
    continuation: ResidentHole,
    target: LocalActorRef,
) -> commands::CommandResolution
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let mut disposition = WorkbenchOperationDisposition::Unknown;
    match wait_drain_event(&target, &control, &kernel.retained_exit()).await {
        DrainWaitEvent::Settled { result, deliver } => {
            disposition = drain_disposition(&result);
            if deliver {
                let outcome = match result {
                    Ok(()) => environment.runner.resume_unit(context, continuation).await,
                    Err(error) => Err(ResidentActorWorkbenchError::ActorProtocol(
                        error.to_string(),
                    )),
                };
                control.finish_sleep();
                return commands::CommandResolution {
                    disposition,
                    outcome,
                    started_job: None,
                    retained_job_binding: None,
                    supersession: None,
                };
            }
            let error = if control.cancellation_cause().is_some() {
                environment
                    .runner
                    .abort_cancelled_live(context, continuation, &control)
                    .await
            } else {
                let abort = environment.runner.abort_live(context, continuation).await;
                ResidentActorWorkbenchError::ActorProtocol(
                    control.interruption_detail("drainActor"),
                )
                .after_abort(abort)
            };
            commands::CommandResolution::settled(disposition, Err(error))
        }
        DrainWaitEvent::Cancelled => commands::CommandResolution::settled(
            disposition,
            Err(environment
                .runner
                .abort_cancelled_live(context, continuation, &control)
                .await),
        ),
        DrainWaitEvent::Retired(terminal) => commands::CommandResolution::settled(
            disposition,
            Err(environment
                .runner
                .abort_retired_live(context, continuation, &control, terminal)
                .await),
        ),
        DrainWaitEvent::RetiredAfterSettlement { result, terminal } => {
            commands::CommandResolution::settled(
                drain_disposition(&result),
                Err(environment
                    .runner
                    .abort_retired_live(context, continuation, &control, terminal)
                    .await),
            )
        }
    }
}
