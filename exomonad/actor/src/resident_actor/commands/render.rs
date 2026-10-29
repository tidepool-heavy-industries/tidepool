//! Bounded command views. Byte positions and terminal facts come from the job
//! owner; decoded text never issues a stream cursor.
use super::*;
use serde::Serialize;
use tidepool_bridge_effects::{
    CommandCleanup, CommandOutcome, CommandPage, CommandRenderRequest, CommandStatus,
    CommandStream, RenderedCommand,
};

#[derive(Serialize)]
enum State {
    Queued,
    Starting,
    Running,
    Stopping,
    Finished,
}
#[derive(Serialize)]
#[serde(tag = "tag", content = "contents")]
enum Outcome {
    OutcomeExited(i64),
    OutcomeSignalled(i64),
    OutcomeOutOfMemory(i64),
    OutcomeCancelled,
    OutcomeFailed,
    OutcomeUnconfirmed,
}
#[derive(Serialize)]
enum Cleanup {
    CleanupClean,
    CleanupRetained,
    CleanupUnknown,
}
#[derive(Serialize)]
enum Stream {
    OutputStdout,
    OutputStderr,
}
#[derive(Serialize)]
#[serde(tag = "tag")]
enum Facts<'a> {
    ObservedCommand {
        session_id: &'a str,
        state: State,
        successful: Option<bool>,
        outcome: Option<Outcome>,
        cleanup: Option<Cleanup>,
        stdout_end: Option<i64>,
        stderr_end: Option<i64>,
        payload_lines: usize,
        complete: bool,
    },
    OutputPage {
        session_id: &'a str,
        stream: Stream,
        start_offset: i64,
        end_offset: i64,
        next_offset: i64,
        retained_start: i64,
        available_end: i64,
        shown_text_bytes: usize,
        omitted_text_bytes: usize,
        finished: bool,
        lost_bytes: i64,
        lossy: bool,
        payload_lines: usize,
        complete: bool,
    },
}

pub(super) async fn render(
    jobs: &crate::command_jobs::CommandJobs,
    owner: ActorRef,
    key: &str,
    request: CommandRenderRequest,
) -> Result<RenderedCommand, CommandError> {
    match request {
        CommandRenderRequest::RenderCommandObservation(milliseconds, bytes) => {
            let budget = budget(bytes)?;
            let status = jobs.wait(owner, key, milliseconds).await?;
            let output = jobs.output(owner, key, budget.min(16 * 1024)).await;
            Ok(observation(key, &status, output, budget))
        }
        CommandRenderRequest::RenderCommandPage(stream, offset, bytes) => {
            let budget = budget(bytes)?;
            let mut page = jobs
                .read(
                    owner,
                    key,
                    stream.clone(),
                    tidepool_bridge_effects::CommandPosition::OutputSlice(
                        offset,
                        (budget - 512) as i64,
                    ),
                )
                .await?;
            // Invalid UTF-8 can expand in the decoded representation. Re-read
            // through the byte owner instead of inventing an intermediate offset.
            if page.text.len() > budget - 512 {
                page = jobs
                    .read(
                        owner,
                        key,
                        stream.clone(),
                        tidepool_bridge_effects::CommandPosition::OutputSlice(
                            offset,
                            ((budget - 512) / 3) as i64,
                        ),
                    )
                    .await?;
            }
            Ok(output_page(key, stream, &page, budget))
        }
    }
}

fn budget(bytes: i64) -> Result<usize, CommandError> {
    if bytes <= 0 {
        return Err(CommandError::CommandInvalid(
            "output byte budget must be positive".into(),
        ));
    }
    Ok(bytes.clamp(1024, 32768) as usize)
}

fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
fn lines(text: &str) -> usize {
    text.lines().count()
}
fn complete(page: &CommandPage) -> bool {
    page.finished
        && page.start == 0
        && page.retained_start == 0
        && page.end == page.available_end
        && page.lost_bytes == 0
        && !page.lossy
}
fn stream_name(stream: &CommandStream) -> &'static str {
    match stream {
        CommandStream::Stdout => "stdout",
        CommandStream::Stderr => "stderr",
    }
}
fn stream_argument(stream: &CommandStream) -> &'static str {
    match stream {
        CommandStream::Stdout => "Stdout",
        CommandStream::Stderr => "Stderr",
    }
}
fn recovery(key: &str, stream: &CommandStream, offset: i64) -> String {
    format!(
        "\nContinue with read_output(session_id={key:?}, stream={:?}, offset={offset}).",
        stream_argument(stream)
    )
}
fn page_header(stream: &CommandStream, page: &CommandPage) -> String {
    let mut text = format!(
        "{} · bytes {}..{} of {}",
        stream_name(stream),
        page.start,
        page.end,
        page.available_end
    );
    text.push_str(if page.finished && page.end == page.available_end {
        " · EOF"
    } else if page.end < page.available_end {
        " · more available"
    } else {
        " · current end"
    });
    if page.retained_start > 0 {
        text.push_str(&format!(" · retained from {}", page.retained_start));
    }
    if page.lost_bytes > 0 {
        text.push_str(&format!(" · lost {} bytes", page.lost_bytes));
    }
    if page.lossy {
        text.push_str(" · lossy UTF-8");
    }
    text
}
fn status_facts(status: &CommandStatus) -> (State, Option<bool>, Option<Outcome>, Option<Cleanup>) {
    match status {
        CommandStatus::CommandQueued => (State::Queued, None, None, None),
        CommandStatus::CommandStarting => (State::Starting, None, None, None),
        CommandStatus::CommandRunning => (State::Running, None, None, None),
        CommandStatus::CommandStopping => (State::Stopping, None, None, None),
        CommandStatus::CommandFinished(result) => (
            State::Finished,
            Some(matches!(result.outcome, CommandOutcome::CommandExited(0))),
            Some(match &result.outcome {
                CommandOutcome::CommandExited(n) => Outcome::OutcomeExited(*n),
                CommandOutcome::CommandSignalled(n) => Outcome::OutcomeSignalled(*n),
                CommandOutcome::CommandOutOfMemory(n) => Outcome::OutcomeOutOfMemory(*n),
                CommandOutcome::CommandCancelled => Outcome::OutcomeCancelled,
                CommandOutcome::CommandFailed(_) => Outcome::OutcomeFailed,
                CommandOutcome::CommandUnconfirmed(_) => Outcome::OutcomeUnconfirmed,
            }),
            Some(match &result.cleanup {
                CommandCleanup::CommandClean => Cleanup::CleanupClean,
                CommandCleanup::CommandRetained => Cleanup::CleanupRetained,
                CommandCleanup::CommandCleanupUnknown(_) => Cleanup::CleanupUnknown,
            }),
        ),
    }
}
fn status_text(status: &CommandStatus) -> String {
    match status {
        CommandStatus::CommandQueued => "terminal: no · queued".into(),
        CommandStatus::CommandStarting => "terminal: no · starting".into(),
        CommandStatus::CommandRunning => "terminal: no · running".into(),
        CommandStatus::CommandStopping => {
            "terminal: no · stopping; cancellation not confirmed".into()
        }
        CommandStatus::CommandFinished(result) => {
            let outcome = match &result.outcome {
                CommandOutcome::CommandExited(code) => format!("OutcomeExited {code}"),
                CommandOutcome::CommandSignalled(signal) => format!("killed by signal {signal}"),
                CommandOutcome::CommandOutOfMemory(limit) => {
                    format!("out of memory · memory_mib={limit} exceeded")
                }
                CommandOutcome::CommandCancelled => "cancelled".into(),
                CommandOutcome::CommandFailed(detail) => format!("failed: {}", prefix(detail, 96)),
                CommandOutcome::CommandUnconfirmed(detail) => {
                    format!("unconfirmed: {}", prefix(detail, 96))
                }
            };
            let cleanup = match &result.cleanup {
                CommandCleanup::CommandClean => "CleanupClean".into(),
                CommandCleanup::CommandRetained => "CleanupRetained".into(),
                CommandCleanup::CommandCleanupUnknown(detail) => {
                    format!("CleanupUnknown: {}", prefix(detail, 96))
                }
            };
            format!("terminal: yes · {outcome} · cleanup: {cleanup}")
        }
    }
}
fn encoded(facts: Facts<'_>, text: String) -> RenderedCommand {
    RenderedCommand {
        facts: serde_json::to_value(facts).expect("command facts serialize"),
        text,
    }
}
fn observation(
    key: &str,
    status: &CommandStatus,
    output: Result<tidepool_bridge_effects::CommandOutput, CommandError>,
    budget: usize,
) -> RenderedCommand {
    let heading = format!("session_id: {key}\n{}\n", status_text(status));
    let (state, successful, outcome, cleanup) = status_facts(status);
    let mut facts = Facts::ObservedCommand {
        session_id: key,
        state,
        successful,
        outcome,
        cleanup,
        stdout_end: None,
        stderr_end: None,
        payload_lines: 0,
        complete: false,
    };
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            let recovery = recovery(key, &CommandStream::Stdout, 0);
            let detail = format!("Output unavailable: {error:?}");
            let text = format!(
                "{heading}{}{recovery}",
                prefix(
                    &detail,
                    budget.saturating_sub(heading.len() + recovery.len())
                )
            );
            return encoded(facts, text);
        }
    };
    let pages = [
        (CommandStream::Stdout, &output.stdout),
        (CommandStream::Stderr, &output.stderr),
    ];
    let included = pages
        .iter()
        .filter(|(_, p)| p.available_end > 0 || !p.text.is_empty() || !p.finished)
        .collect::<Vec<_>>();
    let headers = included
        .iter()
        .map(|(s, p)| page_header(s, p))
        .collect::<Vec<_>>();
    let metadata: usize = headers.iter().map(|h| h.len() + 2).sum();
    let total: usize = included.iter().map(|(_, p)| p.text.len()).sum();
    let maximum_recovery: String = included
        .iter()
        .map(|(s, p)| recovery(key, s, p.start))
        .collect();
    let clip = total > budget.saturating_sub(heading.len() + metadata + maximum_recovery.len());
    let recovery: String = included
        .iter()
        .filter(|(_, p)| clip || !complete(p))
        .map(|(s, p)| recovery(key, s, if clip { p.start } else { p.end }))
        .collect();
    let marker = "\n[payload clipped by max_output_bytes]";
    let mut remaining = budget.saturating_sub(
        heading.len() + metadata + recovery.len() + if clip { marker.len() } else { 0 },
    );
    let mut text = heading;
    let mut payload_lines = 0;
    for (index, ((_, page), header)) in included.iter().zip(headers).enumerate() {
        let later_bytes: usize = included[index + 1..]
            .iter()
            .map(|(_, p)| p.text.len())
            .sum();
        let later_share = remaining * (included.len() - index - 1) / (included.len() - index);
        let share = remaining - later_bytes.min(later_share);
        let shown = prefix(&page.text, share);
        payload_lines += lines(shown);
        text.push_str(&header);
        text.push('\n');
        text.push_str(shown);
        text.push('\n');
        remaining -= shown.len();
    }
    if clip {
        text.push_str(marker);
    }
    text.push_str(&recovery);
    if let Facts::ObservedCommand {
        stdout_end,
        stderr_end,
        payload_lines: count,
        complete: all,
        ..
    } = &mut facts
    {
        *stdout_end = Some(output.stdout.available_end);
        *stderr_end = Some(output.stderr.available_end);
        *count = payload_lines;
        *all = pages.iter().all(|(_, p)| complete(p)) && !clip;
    }
    encoded(facts, text)
}
fn output_page(
    key: &str,
    stream: CommandStream,
    page: &CommandPage,
    budget: usize,
) -> RenderedCommand {
    let heading = format!("session_id: {key}\n{}\n", page_header(&stream, page));
    let marker = "\n[payload clipped by max_output_bytes]";
    let next_line = |offset| format!("\nnext_offset: {offset}{}", recovery(key, &stream, offset));
    let full_tail = if page.end < page.available_end || !page.finished {
        next_line(page.end)
    } else {
        String::new()
    };
    let clipped = heading.len() + page.text.len() + full_tail.len() > budget;
    let tail = if clipped {
        next_line(page.start)
    } else {
        full_tail
    };
    let available =
        budget.saturating_sub(heading.len() + tail.len() + if clipped { marker.len() } else { 0 });
    let shown = prefix(&page.text, available);
    encoded(
        Facts::OutputPage {
            session_id: key,
            stream: match stream {
                CommandStream::Stdout => Stream::OutputStdout,
                CommandStream::Stderr => Stream::OutputStderr,
            },
            start_offset: page.start,
            end_offset: page.end,
            next_offset: if clipped { page.start } else { page.end },
            retained_start: page.retained_start,
            available_end: page.available_end,
            shown_text_bytes: shown.len(),
            omitted_text_bytes: page.text.len() - shown.len(),
            finished: page.finished,
            lost_bytes: page.lost_bytes,
            lossy: page.lossy,
            payload_lines: lines(shown),
            complete: complete(page) && !clipped,
        },
        format!(
            "{heading}{shown}{}{tail}",
            if clipped { marker } else { "" }
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tidepool_bridge_effects::{CommandOutput, CommandResult};

    fn page(text: &str, end: i64, finished: bool) -> CommandPage {
        CommandPage {
            text: text.into(),
            start: 0,
            end: text.len() as i64,
            available_end: end,
            retained_start: 0,
            lost_bytes: 0,
            finished,
            lossy: false,
            leading_fragment: false,
            trailing_fragment: false,
        }
    }
    #[test]
    fn bounded_unicode_observation_preserves_frozen_ends_and_terminal_facts() {
        let text = "λ🙂\n".repeat(2000);
        let output = CommandOutput {
            stdout: page(&text, 90000, true),
            stderr: page("diagnostic\n", 11, true),
        };
        let status = CommandStatus::CommandFinished(CommandResult {
            outcome: CommandOutcome::CommandExited(7),
            cleanup: CommandCleanup::CommandRetained,
        });
        let view = observation("job-issued", &status, Ok(output), 1024);
        assert!(view.text.len() <= 1024, "{}", view.text.len());
        assert_eq!(view.facts["stdout_end"], 90000);
        assert_eq!(view.facts["stderr_end"], 11);
        assert_eq!(view.facts["successful"], false);
        assert_eq!(
            view.facts["outcome"],
            serde_json::json!({"tag":"OutcomeExited","contents":7})
        );
        assert_eq!(view.facts["cleanup"], "CleanupRetained");
        assert_eq!(view.facts["complete"], false);
        assert!(view.text.contains("stream=\"Stdout\", offset=0"));
        assert!(view.text.contains("diagnostic"));
    }
    #[test]
    fn terminal_output_failure_does_not_reclassify_process_success_or_cleanup() {
        let status = CommandStatus::CommandFinished(CommandResult {
            outcome: CommandOutcome::CommandExited(0),
            cleanup: CommandCleanup::CommandCleanupUnknown("λ".repeat(10000)),
        });
        let view = observation(
            "job-issued",
            &status,
            Err(CommandError::CommandUnavailable(
                "large detail".repeat(10000),
            )),
            1024,
        );
        assert!(view.text.len() <= 1024);
        assert_eq!(view.facts["successful"], true);
        assert_eq!(view.facts["cleanup"], "CleanupUnknown");
        assert!(view.facts["stdout_end"].is_null());
        assert_eq!(view.facts["complete"], false);
        assert!(view.text.contains("read_output"));
    }
    #[test]
    fn clipped_page_repeats_original_byte_cursor_instead_of_guessing_from_unicode() {
        let mut raw = page(&"🙂λ".repeat(1000), 12000, false);
        raw.start = 17;
        raw.end += 17;
        raw.retained_start = 8;
        raw.lost_bytes = 8;
        raw.lossy = true;
        let view = output_page("job-issued", CommandStream::Stderr, &raw, 1024);
        assert!(view.text.len() <= 1024);
        assert_eq!(view.facts["next_offset"], 17);
        assert_eq!(view.facts["start_offset"], 17);
        assert_eq!(view.facts["available_end"], 12000);
        assert_eq!(view.facts["lost_bytes"], 8);
        assert_eq!(view.facts["lossy"], true);
        assert_eq!(view.facts["complete"], false);
        assert!(view.text.contains("next_offset: 17"));
        assert!(view.facts["omitted_text_bytes"].as_u64().unwrap() > 0);
    }
    #[test]
    fn complete_page_and_running_observation_keep_distinct_completeness() {
        let view = output_page(
            "job-issued",
            CommandStream::Stdout,
            &page("λ\n", 3, true),
            1024,
        );
        assert_eq!(view.facts["complete"], true);
        assert_eq!(view.facts["next_offset"], 3);
        let view = observation(
            "job-issued",
            &CommandStatus::CommandRunning,
            Ok(CommandOutput {
                stdout: page("λ\n", 3, false),
                stderr: page("", 0, false),
            }),
            1024,
        );
        assert_eq!(view.facts["state"], "Running");
        assert!(view.facts["successful"].is_null());
        assert_eq!(view.facts["complete"], false);
    }
    #[tokio::test]
    async fn renderer_preserves_job_lookup_refusal_and_rejects_invalid_budget() {
        let jobs = crate::command_jobs::CommandJobs::default();
        let owner = ActorRef::first(crate::ActorId(1));
        assert_eq!(
            render(
                &jobs,
                owner,
                "not-issued",
                CommandRenderRequest::RenderCommandObservation(0, 1024)
            )
            .await,
            Err(CommandError::CommandJobNotFound)
        );
        assert!(matches!(
            render(
                &jobs,
                owner,
                "not-issued",
                CommandRenderRequest::RenderCommandObservation(0, 0)
            )
            .await,
            Err(CommandError::CommandInvalid(_))
        ));
    }
}
