use super::*;
use tidepool_bridge_effects::{CommandError, CommandPage, CommandStream};

pub(super) struct CommandPresentationRequest {
    pub job: String,
    pub presentation: CommandPresentation,
    pub summarize: bool,
    pub named_tool: bool,
    pub display_remaining: usize,
}

pub(super) struct PreparedCommandPresentation {
    job: String,
    presentation: CommandPresentation,
    displayed_pages: Option<Vec<(CommandStream, CommandPage)>>,
}

impl PreparedCommandPresentation {
    /// Runs only after the original owned-step fence, on its same fragment.
    pub(super) fn apply(
        self,
        jobs: &crate::command_jobs::CommandJobs,
        actor: ActorRef,
        fragment: &mut ResidentWorkbenchFragment,
        remaining: &mut usize,
        output: &mut Vec<WorkbenchEffectOutput>,
        recovered_bindings: &mut Vec<String>,
    ) -> Result<(), ResidentActorWorkbenchError> {
        let rendered = fragment.present_command(self.job.clone(), self.presentation, remaining);
        if !rendered.is_empty() {
            output.push(WorkbenchEffectOutput::AutomaticCommand(rendered));
        }
        if let Some(pages) = self.displayed_pages {
            jobs.mark_displayed(actor, &self.job, &pages)
                .map_err(
                    |error| ResidentActorWorkbenchError::CompletedResultObservation {
                        detail: format!("command observation receipt: {error:?}"),
                        recovered_bindings: recovered_bindings.clone(),
                    },
                )?;
        }
        Ok(())
    }
}

pub(super) async fn prepare(
    jobs: &crate::command_jobs::CommandJobs,
    context: &ActorSessionContext,
    request: CommandPresentationRequest,
    permitted: bool,
) -> Result<PreparedCommandPresentation, ResidentActorWorkbenchError> {
    if !permitted {
        return Err(ResidentActorWorkbenchError::ActorProtocol(
            "command presentation is not authorized".into(),
        ));
    }
    let CommandPresentationRequest {
        job,
        mut presentation,
        summarize,
        named_tool,
        display_remaining,
    } = request;
    if let CommandPresentation::CommandCompleted(completion, bytes) = presentation {
        if completion.job != job {
            return Err(ResidentActorWorkbenchError::ActorProtocol(
                "command completion belongs to another job".into(),
            ));
        }
        if bytes == 0 {
            return Ok(PreparedCommandPresentation {
                job,
                presentation: CommandPresentation::CommandQuiet,
                displayed_pages: None,
            });
        }
        let rendered = super::commands::render::render(
            jobs,
            context.actor,
            &job,
            tidepool_bridge_effects::CommandRenderRequest::RenderCommandCompletion(
                completion, bytes,
            ),
        )
        .await
        .map_err(|error| {
            ResidentActorWorkbenchError::ActorProtocol(format!(
                "command presentation rejected: {error:?}"
            ))
        })?;
        let tidepool_bridge_effects::RenderedCommand::RenderedObservation(view) = rendered else {
            unreachable!("terminal renderer returns an observation");
        };
        return Ok(PreparedCommandPresentation {
            job,
            presentation: CommandPresentation::CommandVisible(
                crate::workbench_display::bounded_output(
                    &view.text,
                    usize::try_from(bytes).unwrap_or(0).min(display_remaining),
                ),
                bytes,
            ),
            displayed_pages: None,
        });
    }
    if summarize && matches!(presentation, CommandPresentation::CommandVisible(_, _)) {
        let status = jobs.status(context.actor, &job).await;
        let output = jobs.output(context.actor, &job, 0).await;
        let exit = match status {
            Ok(tidepool_bridge_effects::CommandStatus::CommandFinished(result)) => {
                match result.outcome {
                    tidepool_bridge_effects::CommandOutcome::CommandExited(code) => {
                        format!("exit {code}")
                    }
                    other => format!("{other:?}"),
                }
            }
            Ok(tidepool_bridge_effects::CommandStatus::CommandQueued) => "queued".into(),
            Ok(tidepool_bridge_effects::CommandStatus::CommandStarting) => "starting".into(),
            Ok(tidepool_bridge_effects::CommandStatus::CommandRunning) => "running".into(),
            Ok(tidepool_bridge_effects::CommandStatus::CommandStopping) => "stopping".into(),
            Err(error) => format!("status unavailable: {error:?}"),
        };
        let counts = match output {
            Ok(output) => format!(
                "stdout {} bytes · stderr {} bytes",
                output.stdout.available_end, output.stderr.available_end
            ),
            Err(error) => format!("stdout/stderr byte counts unavailable: {error:?}"),
        };
        presentation =
            CommandPresentation::CommandVisible(format!("command {job}: {exit} · {counts}"), 512);
    }
    let limit = match &presentation {
        CommandPresentation::CommandVisible(_, bytes) => usize::try_from(*bytes)
            .unwrap_or(0)
            .min(65536)
            .min(display_remaining),
        CommandPresentation::CommandQuiet => 0,
        CommandPresentation::CommandCompleted(_, _) => {
            unreachable!("terminal presentation handled above")
        }
    };
    let pages =
        if matches!(presentation, CommandPresentation::CommandVisible(_, _)) && limit >= 1024 {
            Some(jobs.observation(context.actor, &job).await)
        } else {
            None
        };
    if let CommandPresentation::CommandVisible(text, _) = &mut presentation {
        *text = crate::workbench_display::bounded_output(text, 512);
        match &pages {
            Some(Ok(pages)) => text.push_str(&crate::workbench_display::command_pages(pages)),
            Some(Err(CommandError::CommandOutputPending)) => {
                text.push_str("\nNo output yet; streams are starting.")
            }
            Some(Err(error)) => text.push_str(&format!(
                "\nOutput observation unavailable: {error:?}. Inspect the same job; do not rerun for output."
            )),
            None => {}
        }
    }
    let mut shortened = false;
    if named_tool {
        if let CommandPresentation::CommandVisible(text, _) = &mut presentation {
            let incomplete = pages.as_ref().is_some_and(|pages| match pages {
                Ok(pages) => pages
                    .iter()
                    .any(|(_, page)| page.lost_bytes > 0 || page.end < page.available_end),
                Err(CommandError::CommandOutputPending) => false,
                Err(_) => true,
            });
            let oversized = text.len() > limit || incomplete;
            shortened = oversized;
            if oversized {
                shortened |= text.len() > (8 * 1024).min(limit).saturating_sub(512);
                *text = crate::workbench_display::bounded_output(
                    text,
                    (8 * 1024).min(limit).saturating_sub(512),
                );
                *text = format!(
                    "session_id: {job}\nnext: read_output session_id={job}, stream=Stdout (or Stderr), offset=0. Do not rerun.\n{text}"
                );
            } else {
                *text = format!("session_id: {job}\nrecover: read_output session_id={job}, stream=Stdout (or Stderr), offset=0. Do not rerun.\n{text}");
            }
        }
    }
    if let CommandPresentation::CommandVisible(text, _) = &mut presentation {
        shortened |= text.len() > limit;
        *text = crate::workbench_display::bounded_output(text, limit);
    }
    Ok(PreparedCommandPresentation {
        job,
        presentation,
        displayed_pages: pages.filter(|_| !shortened).and_then(Result::ok),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displayed_receipt_failure_is_post_execution_observation() {
        let jobs = crate::command_jobs::CommandJobs::default();
        let mut fragment = ResidentWorkbenchFragment::empty_for_test();
        let prepared = PreparedCommandPresentation {
            job: "fault-injected-missing-job".into(),
            presentation: CommandPresentation::CommandVisible("already executed".into(), 1024),
            displayed_pages: Some(Vec::new()),
        };
        let mut recovered_bindings = vec!["retained-by-prior-effect".into()];
        let mut remaining = 1024;
        let mut output = Vec::new();
        let error = prepared
            .apply(
                &jobs,
                ActorRef::first(crate::ActorId(1)),
                &mut fragment,
                &mut remaining,
                &mut output,
                &mut recovered_bindings,
            )
            .expect_err("unknown job makes the displayed receipt fail");

        let ResidentActorWorkbenchError::CompletedResultObservation {
            detail,
            recovered_bindings: retained,
        } = error
        else {
            panic!("display receipt failure must remain a post-execution observation")
        };
        assert!(detail.contains("command observation receipt"));
        assert_eq!(
            output,
            [WorkbenchEffectOutput::AutomaticCommand(
                "already executed".into()
            )]
        );
        assert_eq!(retained, ["retained-by-prior-effect"]);
        assert_eq!(recovered_bindings, ["retained-by-prior-effect"]);
    }
}
