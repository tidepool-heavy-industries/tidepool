//! Timed waits retain the original execution control and native continuation.

use super::*;
use std::time::Duration;

enum SleepWaitEvent {
    Expired,
    Cancelled,
    UnselectedWake,
    Retired(crate::ActorTerminal),
}

/// Selecting a wake claims its original control boundary, never native cleanup.
async fn wait_sleep_event(
    control: &Arc<crate::WorkbenchExecutionControl>,
    duration: Duration,
    retirement: &crate::RetainedActorExit,
) -> SleepWaitEvent {
    let timer = tokio::time::sleep(duration);
    tokio::pin!(timer);
    tokio::select! {
        biased;
        terminal = retirement.wait_requested_shutdown() => SleepWaitEvent::Retired(terminal),
        _ = control.wait_for_cancellation() => SleepWaitEvent::Cancelled,
        () = &mut timer => {
            match retirement.claim_before_shutdown(|| control.claim_expiry()) {
                Ok(true) => SleepWaitEvent::Expired,
                Ok(false) => match control.cancellation_cause() {
                    Some(_) => SleepWaitEvent::Cancelled,
                    None => SleepWaitEvent::UnselectedWake,
                },
                Err(terminal) => SleepWaitEvent::Retired(terminal),
            }
        }
    }
}

pub(super) async fn await_sleep<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Arc<crate::WorkbenchExecutionControl>,
    continuation: ResidentHole,
    duration: Duration,
) -> Result<ResidentOutcome, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    match wait_sleep_event(&control, duration, &kernel.retained_exit()).await {
        SleepWaitEvent::Expired => {
            let outcome = environment.runner.resume_unit(context, continuation).await;
            control.finish_sleep();
            outcome
        }
        SleepWaitEvent::UnselectedWake => {
            let primary =
                ResidentActorWorkbenchError::ActorProtocol(control.interruption_detail("sleep"));
            let abort = environment.runner.abort_live(context, continuation).await;
            Err(primary.after_abort(abort))
        }
        SleepWaitEvent::Cancelled => Err(environment
            .runner
            .abort_cancelled_live(context, continuation, &control)
            .await),
        SleepWaitEvent::Retired(terminal) => Err(environment
            .runner
            .abort_retired_live(context, continuation, &control, terminal)
            .await),
    }
}

#[cfg(test)]
#[path = "clock_wait_tests.rs"]
mod tests;
