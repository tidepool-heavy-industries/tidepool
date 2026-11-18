//! Timed waits retain the original execution control and native continuation.

use super::*;
use std::time::Duration;

type SleepWaitEvent = Result<(), crate::resident_tools::ParkedWaitStop>;

/// Selecting a wake claims its original control boundary, never native cleanup.
async fn wait_sleep_event(
    control: &Arc<crate::WorkbenchExecutionControl>,
    duration: Duration,
    retirement: &crate::RetainedActorExit,
) -> SleepWaitEvent {
    control
        .wait_parked(retirement, tokio::time::sleep(duration))
        .await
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
        Ok(()) => {
            let outcome = environment.runner.resume_unit(context, continuation).await;
            control.finish_sleep();
            outcome
        }
        Err(stop) => Err(environment
            .runner
            .abort_parked_wait(context, continuation, &control, stop, "sleep")
            .await),
    }
}

#[cfg(test)]
#[path = "clock_wait_tests.rs"]
mod tests;
