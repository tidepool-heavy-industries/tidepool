//! Notebook presentation around the common native Green invocation cursor.
use super::green::{Completion, GreenAdvance};
use super::*;

pub(super) struct EffectReceipt {
    display: Option<WorkbenchDisplayOutput>,
    success_disposition: WorkbenchOperationDisposition,
    ordinal: usize,
    effect: String,
    started: std::time::Instant,
    observed_child: Option<ActorRef>,
}

pub(super) struct EffectCompletion {
    supersession: Option<Arc<crate::local_actor::run_control::CommittedGenerationSupersession>>,
    receipt: EffectReceipt,
    disposition: WorkbenchOperationDisposition,
}

impl EffectReceipt {
    pub(super) fn split(pending: ParkedWorkbenchEffect) -> (OwnedWorkbenchWait, Self) {
        let observed_child = pending.wait.observe_after_resume();
        (
            pending.wait,
            Self {
                display: pending.display,
                success_disposition: pending.success_disposition,
                ordinal: pending.ordinal,
                effect: pending.effect,
                started: pending.started,
                observed_child,
            },
        )
    }
}

impl EffectReceipt {
    pub(super) fn attach(
        self,
        result: commands::CommandResolution,
    ) -> (
        Result<ResidentOutcome, ResidentActorWorkbenchError>,
        EffectCompletion,
    ) {
        (
            result.outcome,
            EffectCompletion {
                supersession: result.supersession,
                receipt: self,
                disposition: result.disposition,
            },
        )
    }
}

pub(super) enum GreenProgress {
    Resume(Result<ResidentOutcome, ResidentActorWorkbenchError>),
    Wait,
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    pub(super) fn prepare_green_boundary(
        &mut self,
        kernel: &KernelContext,
        context: &ActorSessionContext,
        owner: &CurrentEffectOwner<'_>,
        current: &mut WorkbenchFragmentExecution,
        fragment: ResidentWorkbenchFragment,
        boundary: green::GreenBoundary,
    ) -> Result<FragmentAdvance, ResidentActorWorkbenchError> {
        let advance = current.execution.prepare(
            self,
            kernel,
            context,
            owner,
            &mut current.scopes,
            boundary,
        )?;
        match advance {
            GreenAdvance::Start {
                callback,
                realm,
                token,
                work,
            } => Ok(FragmentAdvance::native(
                owned_workbench::WorkbenchFragmentRequest::ScopeStart {
                    fragment,
                    callback,
                    realm,
                    token,
                    work,
                },
            )),
            GreenAdvance::Wait => Ok(FragmentAdvance::Park(Box::new(FragmentWait::Green(
                fragment,
            )))),
        }
    }

    pub(super) fn apply_green_completion(
        &mut self,
        state: &mut WorkbenchExecutionState,
        current: &mut WorkbenchFragmentExecution,
        completion: Completion<EffectCompletion>,
    ) -> Result<GreenProgress, ResidentActorWorkbenchError> {
        let Some(mut completion) =
            current
                .execution
                .apply(self, &state.effects.context, completion)?
        else {
            return Ok(GreenProgress::Wait);
        };
        let mut outcome = completion.result.take().expect("ready native frontier");
        current.scopes = completion.scopes;
        if let Some(attachment) = completion.attachment {
            outcome = self.apply_workbench_effect(state, attachment, outcome);
        }
        Ok(GreenProgress::Resume(outcome))
    }

    /// Serial and Green waiters record the same operation exactly once, after
    /// the scheduler accepts their completion for this invocation.
    pub(super) fn apply_workbench_effect(
        &mut self,
        state: &mut WorkbenchExecutionState,
        mut attachment: EffectCompletion,
        mut outcome: Result<ResidentOutcome, ResidentActorWorkbenchError>,
    ) -> Result<ResidentOutcome, ResidentActorWorkbenchError> {
        let receipt = attachment.receipt;
        if let Some(supersession) = attachment.supersession.take() {
            if supersession.matches(
                state.effects.context.actor,
                state
                    .effects
                    .control
                    .as_ref()
                    .expect("admitted execution control"),
            ) {
                state.effects.supersession = Some(supersession);
            } else {
                outcome = Err(ResidentActorWorkbenchError::ActorProtocol(
                    "generation supersession belongs to another execution".into(),
                ));
            }
        }
        record_workbench_operation(
            &mut state.cursor.unit.operations,
            state.request.execution_id(),
            state.cursor.index,
            receipt.ordinal,
            &receipt.effect,
            receipt.display,
            receipt.started.elapsed(),
            scoped_operation_disposition(receipt.success_disposition, attachment.disposition),
        );
        if outcome.is_ok() {
            if let Some(child) = receipt.observed_child {
                self.record_child_observation(child);
            }
        }
        outcome
    }
}
