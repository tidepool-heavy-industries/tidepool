//! Exact actor terminal observation retains the original native continuation.

use super::*;

type ExitWaitEvent = Result<ActorTerminal, crate::resident_tools::ParkedWaitStop>;

async fn wait_exit_event(
    target: &crate::RetainedActorExit,
    control: &Arc<crate::WorkbenchExecutionControl>,
    retirement: &crate::RetainedActorExit,
) -> ExitWaitEvent {
    control.wait_parked(retirement, target.wait()).await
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
        Ok(_) => {
            let outcome = environment
                .runner
                .resume_terminal(context, continuation, terminal)
                .await;
            control.finish_sleep();
            outcome
        }
        Err(stop) => Err(environment
            .runner
            .abort_parked_wait(context, continuation, &control, stop, "awaitExit")
            .await),
    }
}

#[cfg(test)]
#[path = "terminal_wait_tests.rs"]
mod tests;
