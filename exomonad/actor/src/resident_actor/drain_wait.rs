//! Drain acknowledgement belongs to the exact target after RPC admission.

use super::*;

pub(crate) enum DrainWaitEvent {
    Settled {
        result: Result<(), KernelInvocationFailure>,
        claim: Result<(), crate::resident_tools::ParkedWaitStop>,
    },
    Cancelled,
    Retired(ActorTerminal),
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
            DrainWaitEvent::Settled { result, claim: control.claim_parked_wake(retirement) }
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
        DrainWaitEvent::Settled { result, claim } => {
            disposition = drain_disposition(&result);
            let outcome = match claim {
                Ok(()) => {
                    let outcome = match result {
                        Ok(()) => environment.runner.resume_unit(context, continuation).await,
                        Err(error) => {
                            let failure =
                                ResidentActorWorkbenchError::ActorProtocol(error.to_string());
                            let abort = environment.runner.abort_live(context, continuation).await;
                            Err(failure.after_abort(abort))
                        }
                    };
                    control.finish_sleep();
                    outcome
                }
                Err(stop) => Err(environment
                    .runner
                    .abort_parked_wait(context, continuation, &control, stop, "drainActor")
                    .await),
            };
            commands::CommandResolution::settled(disposition, outcome)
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
    }
}
