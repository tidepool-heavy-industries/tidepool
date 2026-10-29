//! Exact actor terminal observation retains the original native continuation.

use super::*;

enum ExitWaitEvent {
    Observed(ActorTerminal),
    Cancelled,
    UnselectedWake,
    Retired(ActorTerminal),
}

async fn wait_exit_event(
    target: &crate::RetainedActorExit,
    control: &Arc<crate::WorkbenchExecutionControl>,
    retirement: &crate::RetainedActorExit,
) -> ExitWaitEvent {
    tokio::select! {
        biased;
        terminal = retirement.wait_requested_shutdown() => ExitWaitEvent::Retired(terminal),
        _ = control.wait_for_cancellation() => ExitWaitEvent::Cancelled,
        terminal = target.wait() => {
            match retirement.claim_before_shutdown(|| control.claim_expiry()) {
                Ok(true) => ExitWaitEvent::Observed(terminal),
                Ok(false) => match control.cancellation_cause() {
                    Some(_) => ExitWaitEvent::Cancelled,
                    None => ExitWaitEvent::UnselectedWake,
                },
                Err(terminal) => ExitWaitEvent::Retired(terminal),
            }
        }
    }
}

pub(super) async fn await_exit<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Arc<crate::WorkbenchExecutionControl>,
    continuation: ResidentHole,
    terminal: crate::RetainedActorExit,
) -> Result<ResidentOutcome, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    match wait_exit_event(&terminal, &control, &kernel.retained_exit()).await {
        ExitWaitEvent::Observed(_) => {
            let outcome = environment
                .runner
                .resume_terminal(context, continuation, terminal)
                .await;
            control.finish_sleep();
            return outcome;
        }
        ExitWaitEvent::UnselectedWake => {
            let primary = ResidentActorWorkbenchError::ActorProtocol(
                control.interruption_detail("awaitExit"),
            );
            let abort = environment.runner.abort_live(context, continuation).await;
            return Err(primary.after_abort(abort));
        }
        ExitWaitEvent::Cancelled => Err(environment
            .runner
            .abort_cancelled_live(context, continuation, &control)
            .await),
        ExitWaitEvent::Retired(terminal) => Err(environment
            .runner
            .abort_retired_live(context, continuation, &control, terminal)
            .await),
    }
}

#[cfg(test)]
#[path = "terminal_wait_tests.rs"]
mod tests;
