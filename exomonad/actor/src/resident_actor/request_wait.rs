//! Request watches park with the original execution control and native hole.

use super::*;
use crate::request::{ReplyError, RequestRegistry, WatchId, WatchObservation};

/// A dropped or cancelled direct wait releases its subscription, never the
/// producing request. Ready capture transfers release to the invocation and
/// Haskell's forget operation because progress still reads this snapshot.
struct TransientWatchLease {
    requests: Arc<RequestRegistry>,
    actor: crate::ActorRef,
    watch: WatchId,
    armed: bool,
    deployments: Option<mpsc::Sender<LocalResidentDeployment>>,
}

impl TransientWatchLease {
    fn new(requests: &Arc<RequestRegistry>, actor: crate::ActorRef, watch: WatchId) -> Self {
        Self {
            requests: Arc::clone(requests),
            actor,
            watch,
            armed: requests.is_transient_watch(actor, watch),
            deployments: None,
        }
    }
}

impl Drop for TransientWatchLease {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self
            .requests
            .release_transient_watch(self.actor, self.watch)
            .is_ok()
        {
            if let Some(deployments) = &self.deployments {
                drop(publish_request_notifications(&self.requests, deployments));
            }
        }
    }
}

type WatchWaitEvent =
    Result<Result<WatchObservation, ReplyError>, crate::resident_tools::ParkedWaitStop>;

/// The request registry owns subscription and exact-incarnation validation.
/// Selecting cancellation never acknowledges native continuation cleanup.
async fn wait_watch_event(
    requests: &Arc<RequestRegistry>,
    actor: crate::ActorRef,
    watch: WatchId,
    control: &Arc<crate::WorkbenchExecutionControl>,
    retirement: &crate::RetainedActorExit,
) -> WatchWaitEvent {
    control
        .wait_parked(retirement, async {
            let observation = requests.await_watch(actor, watch).await;
            tracing::debug!(
                ?actor,
                ?watch,
                ?observation,
                "owned watch received settlement"
            );
            observation
        })
        .await
}

pub(super) async fn await_watch<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Arc<crate::WorkbenchExecutionControl>,
    poll: crate::request_effect::WatchPoll,
) -> Result<ResidentOutcome, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    tracing::debug!(actor = ?context.actor, watch = ?poll.watch, "owned watch awaiting settlement");
    let mut transient = TransientWatchLease::new(&environment.requests, context.actor, poll.watch);
    transient.deployments = Some(environment.deployments.clone());
    match wait_watch_event(
        &environment.requests,
        context.actor,
        poll.watch,
        &control,
        &kernel.retained_exit(),
    )
    .await
    {
        Ok(observation) => {
            transient.armed = false;
            let observation = observation.map(|observation| {
                watch_pending_observation(&environment, poll.watch, observation)
            });
            let outcome = environment
                .runner
                .resume_watch_observation(context, poll.continuation, observation)
                .await;
            control.finish_sleep();
            outcome
        }
        Err(stop) => Err(environment
            .runner
            .abort_parked_wait(context, poll.continuation, &control, stop, "awaitWatch")
            .await),
    }
}

#[cfg(test)]
#[path = "request_wait_tests.rs"]
mod tests;
