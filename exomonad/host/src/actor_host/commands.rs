//! Join logical command jobs to a provider or the bounded host process owner.
use exomonad_actor::command_jobs::{CommandBackend, CommandControl};

use exomonad_node::command_resources::{
    CommandResourceClient, CommandResourceStatus as Resource, OomCleanup,
};
use exomonad_node::host_command::{
    HostCommand, HostCommandSpec, HostExit, HostPage, HostStdin, HostStream,
};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use tidepool_bridge_effects::{
    CommandCleanup, CommandError, CommandInput, CommandOutcome, CommandOutput, CommandPage,
    CommandPosition, CommandResult, CommandSpec, CommandStatus, CommandStream,
};
use tokio::sync::watch;

#[derive(Clone)]
enum OutputReadiness {
    Pending,
    Ready,
    Finished(CommandResult),
}

impl OutputReadiness {
    fn check(&self) -> Result<(), CommandError> {
        match self {
            Self::Pending => Err(CommandError::CommandOutputPending),
            Self::Ready => Ok(()),
            Self::Finished(result) => Err(CommandError::CommandStreamsUnavailable(format!(
                "command terminated before output streams became available: {:?}",
                result.outcome
            ))),
        }
    }
}

fn detail(error: impl std::fmt::Display) -> String {
    error.to_string()
}
/// The applied cap, in MiB, for the model-facing `CommandOutOfMemory` heading —
/// rounded up so a cap that isn't an exact MiB multiple never reads as smaller
/// than what was actually enforced.
fn memory_mib(bytes: i64) -> i64 {
    const MIB: i64 = 1024 * 1024;
    let bytes = bytes.max(0);
    (bytes + MIB - 1) / MIB
}
async fn wait_until_set(cancelled: &mut watch::Receiver<bool>) {
    while !*cancelled.borrow_and_update() {
        if cancelled.changed().await.is_err() {
            return;
        }
    }
}

// ---------------------------------------------------------------------------
// Commands raised by an actor that has no process of its own.
// ---------------------------------------------------------------------------

/// Default byte budget for one `read` when the caller did not name a count.
const PAGE_BYTES: u64 = 64 * 1024;

/// Runs resident commands through the host process owner, with the issuing
/// actor's resource admission and filesystem grants. An ancestor's terminal
/// or worktree does not supply authority to the issuing actor.
pub(super) struct HostCommandBackend {
    resources: Arc<CommandResourceClient>,
    actor: exomonad_node::command_resources::CommandActorIdentity,
    roots: super::ResidentCommandRoots,
    bubblewrap: std::path::PathBuf,
    running: parking_lot::Mutex<Option<Arc<HostCommand>>>,
    cancelled: watch::Sender<bool>,
    ready: watch::Sender<OutputReadiness>,
}

fn command_directory(base: &std::path::Path, requested: Option<&str>) -> std::path::PathBuf {
    requested.map_or_else(|| base.to_owned(), |path| base.join(path))
}

impl HostCommandBackend {
    pub(super) fn new(
        resources: Arc<CommandResourceClient>,
        actor: exomonad_actor::ActorRef,
        roots: super::ResidentCommandRoots,
        bubblewrap: std::path::PathBuf,
    ) -> Self {
        Self {
            resources,
            actor: exomonad_node::command_resources::CommandActorIdentity::new(
                actor.id.0,
                actor.incarnation.0,
            ),
            roots,
            bubblewrap,
            running: parking_lot::Mutex::new(None),
            cancelled: watch::channel(false).0,
            ready: watch::channel(OutputReadiness::Pending).0,
        }
    }

    fn live(&self) -> Result<Arc<HostCommand>, CommandError> {
        self.ready.borrow().check()?;
        self.running
            .lock()
            .clone()
            .ok_or(CommandError::CommandOutputPending)
    }

    async fn retire_failed_start(&self, id: &str, outcome: CommandOutcome) -> CommandResult {
        let cleanup = resource_cleanup(self.resources.cancel(&self.actor, id).await);
        CommandResult { outcome, cleanup }
    }

    async fn execute_inner(
        &self,
        id: &str,
        spec: CommandSpec,
        phase: watch::Sender<CommandStatus>,
    ) -> Result<CommandResult, String> {
        let stdin = match spec.input {
            CommandInput::ClosedInput => HostStdin::Closed,
            CommandInput::PipeInput => HostStdin::Piped,
            // A resident actor has no pane and no terminal to attach one to.
            CommandInput::TerminalInput => {
                return Ok(CommandResult {
                    outcome: CommandOutcome::CommandFailed(
                        "this actor has no terminal; run the command with piped or closed input"
                            .into(),
                    ),
                    cleanup: CommandCleanup::CommandClean,
                });
            }
        };
        let mut cancelled = self.cancelled.subscribe();
        if let Err(error) = self
            .resources
            .submit(&self.actor, id, spec.memory as u64)
            .await
        {
            return Ok(self
                .retire_failed_start(
                    id,
                    CommandOutcome::CommandFailed(format!(
                        "command resource submission failed: {error}"
                    )),
                )
                .await);
        }
        let resource = tokio::select! {
            biased;
            _ = wait_until_set(&mut cancelled) => return Ok(self.retire_failed_start(id, CommandOutcome::CommandCancelled).await),
            result = self.resources.wait(&self.actor, id) => match result {
                Ok(resource) => resource,
                Err(error) => return Ok(self.retire_failed_start(id, CommandOutcome::CommandFailed(format!("command resource admission failed: {error}"))).await),
            },
        };
        if let Some(outcome) = resource_outcome(&resource, spec.memory) {
            return Ok(CommandResult {
                outcome,
                cleanup: resource_cleanup(Ok(resource)),
            });
        }
        let Resource::Admitted { cgroup } = &resource else {
            return Ok(self
                .retire_failed_start(
                    id,
                    CommandOutcome::CommandFailed(format!("command admission: {resource:?}")),
                )
                .await);
        };
        phase.send_replace(CommandStatus::CommandStarting);
        // An explicitly requested directory wins; otherwise the command runs
        // in whatever custody this actor holds. The boundary is rebuilt around
        // that directory because the wrapper carries its own `--chdir`: a
        // boundary rooted elsewhere would silently run the command elsewhere.
        // Naming a directory never widens what may be written there, and one
        // outside the actor's reach is refused rather than quietly redirected.
        let directory = command_directory(&self.roots.directory, spec.directory.as_deref());
        let boundary = match exomonad_node::ProcessMountBoundary::new(
            &directory,
            self.roots.protected.clone(),
            self.roots.writable.clone(),
        ) {
            Ok(boundary) => boundary,
            Err(error) => {
                return Ok(self
                    .retire_failed_start(
                        id,
                        CommandOutcome::CommandFailed(format!(
                            "this actor cannot run a command in {}: {error}; it may run in {}{}",
                            directory.display(),
                            self.roots.directory.display(),
                            if !self.roots.writable.is_empty() {
                                " and write there"
                            } else {
                                ", and has no repository write authority"
                            },
                        )),
                    )
                    .await);
            }
        };
        tracing::debug!(actor = ?self.actor, ?directory, custody = self.roots.custody,
            argv = ?spec.argv, "resident actor command");
        let command = match HostCommand::spawn(HostCommandSpec {
            argv: &spec.argv,
            directory: &directory,
            environment: &spec.environment,
            stdin,
            cgroup: Some(cgroup),
            boundary: Some(&boundary),
            bubblewrap: Some(&self.bubblewrap),
        }) {
            Ok(command) => Arc::new(command),
            Err(error) => {
                return Ok(self
                    .retire_failed_start(
                        id,
                        CommandOutcome::CommandFailed(format!("command spawn failed: {error}")),
                    )
                    .await);
            }
        };
        *self.running.lock() = Some(Arc::clone(&command));
        if let Err(error) = self.resources.started(&self.actor, id).await {
            return Ok(self
                .retire_failed_start(
                    id,
                    CommandOutcome::CommandUnconfirmed(format!(
                        "command registration failed: {error}"
                    )),
                )
                .await);
        }
        self.ready.send_replace(OutputReadiness::Ready);
        phase.send_replace(CommandStatus::CommandRunning);

        let mut stop_sent = false;
        let exit = loop {
            tokio::select! {
                biased;
                _ = wait_until_set(&mut cancelled), if !stop_sent => {
                    stop_sent = true;
                    phase.send_replace(CommandStatus::CommandStopping);
                    // The resource owner fences joins and kills the complete
                    // cgroup. Retained output carries no separate signal authority.
                    self.resources.cancel(&self.actor, id).await.map_err(detail)?;
                }
                exit = command.wait() => break exit.map_err(detail)?,
            }
        };
        let resource = self
            .resources
            .status(&self.actor, id)
            .await
            .map_err(detail)?;
        let outcome = resource_outcome(&resource, spec.memory).unwrap_or_else(|| {
            if stop_sent {
                CommandOutcome::CommandCancelled
            } else {
                match exit {
                    HostExit::Exited(code) => CommandOutcome::CommandExited(i64::from(code)),
                    HostExit::Signalled(signal) => {
                        CommandOutcome::CommandSignalled(i64::from(signal))
                    }
                }
            }
        });
        Ok(CommandResult {
            outcome,
            cleanup: resource_cleanup(Ok(resource)),
        })
    }
}

/// A host-side capture retains a bounded tail, so a long stream's oldest bytes
/// are reported as lost ahead of `retained_start` rather than silently absent.
fn command_page(page: HostPage) -> CommandPage {
    CommandPage {
        text: page.text,
        start: page.start as i64,
        end: page.end as i64,
        available_end: page.available_end as i64,
        retained_start: page.retained_start as i64,
        lost_bytes: page.retained_start as i64,
        finished: page.finished,
        lossy: page.lossy,
        leading_fragment: page.leading_fragment,
        trailing_fragment: page.trailing_fragment,
    }
}

/// Byte window for one `read`. Positions are original-stream offsets, so a
/// caller paging forward passes the previous page's `end` back as an offset.
fn window(position: CommandPosition, available: u64) -> (u64, u64) {
    match position {
        CommandPosition::OutputBeginning => (0, PAGE_BYTES),
        CommandPosition::OutputTail => (available.saturating_sub(PAGE_BYTES), available),
        CommandPosition::OutputOffset(start) => {
            let start = start.max(0) as u64;
            (start, start.saturating_add(PAGE_BYTES))
        }
        CommandPosition::OutputSlice(offset, bytes) => {
            let start = offset.max(0) as u64;
            (start, start.saturating_add(bytes.max(0) as u64))
        }
    }
}

impl CommandBackend for HostCommandBackend {
    fn execute<'a>(
        &'a self,
        id: &'a str,
        spec: CommandSpec,
        phase: watch::Sender<CommandStatus>,
    ) -> BoxFuture<'a, CommandResult> {
        Box::pin(async move {
            let result = self
                .execute_inner(id, spec, phase)
                .await
                .unwrap_or_else(|detail| CommandResult {
                    outcome: CommandOutcome::CommandUnconfirmed(detail.clone()),
                    cleanup: CommandCleanup::CommandCleanupUnknown(detail),
                });
            self.ready.send_if_modified(|ready| {
                if matches!(ready, OutputReadiness::Pending) {
                    *ready = OutputReadiness::Finished(result.clone());
                    true
                } else {
                    false
                }
            });
            result
        })
    }

    fn control<'a>(
        &'a self,
        id: &'a str,
        operation: CommandControl,
    ) -> BoxFuture<'a, Result<(), CommandError>> {
        Box::pin(async move {
            if matches!(operation, CommandControl::Cancel) {
                self.cancelled.send_replace(true);
                self.resources
                    .cancel(&self.actor, id)
                    .await
                    .map_err(|error| CommandError::CommandUnavailable(error.to_string()))?;
                return Ok(());
            }
            let command = self.live()?;
            let write = |text: String| async move {
                command
                    .write_stdin(&text)
                    .await
                    .map_err(|error| CommandError::CommandInputRejected(error.to_string()))
            };
            match operation {
                CommandControl::Input(text) => write(text).await,
                CommandControl::InputAndClose(text) => {
                    let command = self.live()?;
                    write(text).await?;
                    command.close_stdin().await;
                    Ok(())
                }
                CommandControl::CloseInput => {
                    self.live()?.close_stdin().await;
                    Ok(())
                }
                CommandControl::Resize { .. } => Err(CommandError::CommandInvalid(
                    "this actor's commands have no terminal to resize".into(),
                )),
                CommandControl::Cancel => unreachable!("cancellation accepted above"),
            }
        })
    }

    fn output<'a>(
        &'a self,
        _id: &'a str,
        bytes: usize,
    ) -> BoxFuture<'a, Result<CommandOutput, CommandError>> {
        Box::pin(async move {
            let command = self.live()?;
            // The head of each stream: a command whose whole output fits is
            // then complete, and one that does not reports `end` short of
            // `available_end` so the caller knows to page.
            let bytes = bytes as u64;
            Ok(CommandOutput {
                stdout: command_page(command.page(HostStream::Stdout, 0, bytes)),
                stderr: command_page(command.page(HostStream::Stderr, 0, bytes)),
            })
        })
    }

    fn read<'a>(
        &'a self,
        _id: &'a str,
        stream: CommandStream,
        position: CommandPosition,
    ) -> BoxFuture<'a, Result<CommandPage, CommandError>> {
        Box::pin(async move {
            let command = self.live()?;
            let stream = match stream {
                CommandStream::Stdout => HostStream::Stdout,
                CommandStream::Stderr => HostStream::Stderr,
            };
            let (start, end) = window(position, command.available(stream));
            Ok(command_page(command.page(stream, start, end)))
        })
    }

    fn cleanup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, CommandCleanup> {
        Box::pin(async move { resource_cleanup(self.resources.status(&self.actor, id).await) })
    }
}

// The owner can know why execution ended before it knows that the last
// process has left. Report the outcome independently of cleanup.
fn resource_outcome(status: &Resource, memory: i64) -> Option<CommandOutcome> {
    match status {
        Resource::DrainingAfterOom | Resource::ResourceExhausted { .. } => {
            Some(CommandOutcome::CommandOutOfMemory(memory_mib(memory)))
        }
        Resource::CancelledBeforeStart | Resource::Cancelled => {
            Some(CommandOutcome::CommandCancelled)
        }
        _ => None,
    }
}

fn resource_cleanup(status: std::io::Result<Resource>) -> CommandCleanup {
    match status {
        Ok(
            Resource::Completed
            | Resource::ResourceExhausted {
                cleanup: OomCleanup::Released,
            }
            | Resource::CancelledBeforeStart
            | Resource::Cancelled,
        ) => CommandCleanup::CommandClean,
        Ok(Resource::CleanupUnconfirmed { detail }) => {
            CommandCleanup::CommandCleanupUnknown(detail)
        }
        Ok(Resource::ResourceExhausted {
            cleanup: OomCleanup::Unreported,
        }) => CommandCleanup::CommandCleanupUnknown(
            "resource owner reported OOM without allocation release evidence".into(),
        ),
        Ok(
            Resource::Queued
            | Resource::Admitted { .. }
            | Resource::Running
            | Resource::Retired
            | Resource::DrainingAfterOom,
        ) => CommandCleanup::CommandRetained,
        Err(error) => CommandCleanup::CommandCleanupUnknown(error.to_string()),
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::*;

    fn resource_owner() -> Arc<exomonad_node::command_resources::CommandResources> {
        exomonad_node::command_resources::CommandResources::delegated(
            exomonad_node::command_resources::CommandResourcePolicy {
                general_bytes: 64 * 1024 * 1024,
                protected_bytes: 0,
                swap_max_bytes: 0,
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn test_backend(
        resources: Arc<CommandResourceClient>,
        directory: &std::path::Path,
    ) -> HostCommandBackend {
        let roots = super::super::ResidentCommandRoots {
            directory: directory.to_owned(),
            protected: vec![directory.to_owned()],
            writable: Vec::new(),
            custody: false,
        };
        exomonad_node::ProcessMountBoundary::new(
            &roots.directory,
            roots.protected.clone(),
            roots.writable.clone(),
        )
        .expect("the existing fixture cwd has an actual read-only mount");
        HostCommandBackend::new(
            resources,
            exomonad_actor::ActorRef::first(exomonad_actor::ActorId(1)),
            roots,
            super::super::resolve_scope_bubblewrap(&crate::exomonad::pane_environment()).unwrap(),
        )
    }

    fn test_spec(directory: Option<&str>) -> CommandSpec {
        CommandSpec {
            argv: vec![
                std::env::var("TIDEPOOL_TEST_SLEEP").expect("declared sleep"),
                "30".into(),
            ],
            directory: directory.map(str::to_owned),
            environment: Vec::new(),
            memory: 32 * 1024 * 1024,
            input: CommandInput::ClosedInput,
            source_capture: tidepool_bridge_effects::CommandSourceCapture::NoCapture,
        }
    }

    #[tokio::test]
    async fn nonexistent_directory_is_failed_with_actual_clean_custody_and_no_streams() {
        use exomonad_node::command_resources::CommandRunIdentity;
        let directory = tempfile::tempdir().unwrap();
        let owner = resource_owner();
        let resources = CommandResourceClient::local(
            owner.clone(),
            CommandRunIdentity::new("directory-refusal".into(), 1).unwrap(),
        )
        .unwrap();
        let backend = test_backend(resources.clone(), directory.path());
        assert!(matches!(
            backend.output("missing-directory", 16).await,
            Err(CommandError::CommandOutputPending)
        ));
        let (phase, observed) = watch::channel(CommandStatus::CommandQueued);
        let result = backend
            .execute("missing-directory", test_spec(Some("nonexistent")), phase)
            .await;
        assert!(
            matches!(&result.outcome, CommandOutcome::CommandFailed(detail) if detail.contains("cannot resolve working directory")),
            "{result:?}"
        );
        assert_eq!(result.cleanup, CommandCleanup::CommandClean);
        assert_eq!(*observed.borrow(), CommandStatus::CommandStarting);
        assert!(
            backend.running.lock().is_none(),
            "no HostCommand was spawned"
        );
        assert!(matches!(
            resources
                .status(&backend.actor, "missing-directory")
                .await
                .unwrap(),
            Resource::CancelledBeforeStart | Resource::Cancelled
        ));
        assert_eq!(owner.observation().retained_allocations, 0);
        for _ in 0..2 {
            assert!(matches!(
                backend.output("missing-directory", 16).await,
                Err(CommandError::CommandStreamsUnavailable(_))
            ));
            assert!(matches!(
                backend
                    .read(
                        "missing-directory",
                        CommandStream::Stdout,
                        CommandPosition::OutputBeginning
                    )
                    .await,
                Err(CommandError::CommandStreamsUnavailable(_))
            ));
        }
    }

    #[tokio::test]
    async fn lost_registration_ack_after_real_spawn_stays_unconfirmed_with_actual_cleanup() {
        lost_acknowledgement("started", false).await;
    }

    #[tokio::test]
    async fn lost_submit_ack_is_failed_without_spawning_and_with_actual_cleanup() {
        lost_acknowledgement("submit", false).await;
    }

    #[tokio::test]
    async fn lost_admission_ack_is_failed_without_spawning_and_with_actual_cleanup() {
        lost_acknowledgement("wait", false).await;
    }

    #[tokio::test]
    async fn known_start_failure_does_not_confirm_a_lost_cleanup_ack() {
        lost_acknowledgement("submit", true).await;
    }

    #[tokio::test]
    async fn cancellation_before_spawn_stays_cancelled_with_actual_cleanup() {
        use exomonad_node::command_resources::CommandRunIdentity;
        let directory = tempfile::tempdir().unwrap();
        let owner = resource_owner();
        let resources = CommandResourceClient::local(
            owner.clone(),
            CommandRunIdentity::new("cancel-before-spawn".into(), 1).unwrap(),
        )
        .unwrap();
        let backend = test_backend(resources, directory.path());
        backend.cancelled.send_replace(true);
        let (phase, _) = watch::channel(CommandStatus::CommandQueued);
        let result = backend
            .execute("cancel-before-spawn", test_spec(None), phase)
            .await;
        assert_eq!(result.outcome, CommandOutcome::CommandCancelled);
        assert_eq!(result.cleanup, CommandCleanup::CommandClean);
        assert!(backend.running.lock().is_none());
        assert_eq!(owner.observation().retained_allocations, 0);
    }

    async fn lost_acknowledgement(operation: &'static str, lose_cleanup: bool) {
        use exomonad_node::command_resources::{service, CommandRunIdentity};
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::{UnixListener, UnixStream},
        };
        let directory = tempfile::tempdir().unwrap();
        let owner = resource_owner();
        let real_path = directory.path().join("owner.sock");
        let listener = UnixListener::bind(&real_path).unwrap();
        let service_task = tokio::spawn(service::serve(listener, owner.clone()));
        let proxy_path = directory.path().join("proxy.sock");
        let listener = UnixListener::bind(&proxy_path).unwrap();
        let affected = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = affected.clone();
        let cancellations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed_cancellations = cancellations.clone();
        let handled = Arc::new(tokio::sync::Notify::new());
        let observed_handled = handled.clone();
        let (release, released) = tokio::sync::oneshot::channel();
        let mut released = Some(released);
        let proxy = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut downstream = BufReader::new(stream);
                let mut request = String::new();
                downstream.read_line(&mut request).await.unwrap();
                let parsed: serde_json::Value = serde_json::from_str(&request).unwrap();
                let mut upstream = BufReader::new(UnixStream::connect(&real_path).await.unwrap());
                upstream
                    .get_mut()
                    .write_all(request.as_bytes())
                    .await
                    .unwrap();
                let mut response = String::new();
                upstream.read_line(&mut response).await.unwrap();
                if parsed["request"]["operation"] == operation {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if let Some(released) = released.take() {
                        observed_handled.notify_one();
                        let _ = released.await;
                    }
                    // The real owner performed the operation; only its reply is lost.
                    response = "invalid resource acknowledgement\n".into();
                }
                if parsed["request"]["operation"] == "cancel" {
                    observed_cancellations.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if lose_cleanup {
                        response = "invalid cleanup acknowledgement\n".into();
                    }
                }
                downstream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        let identity = CommandRunIdentity::new("registration-loss".into(), 1).unwrap();
        let observer = CommandResourceClient::local(owner.clone(), identity.clone()).unwrap();
        let resources = CommandResourceClient::connect(proxy_path, identity, owner.policy())
            .await
            .unwrap();
        let backend = Arc::new(test_backend(resources.clone(), directory.path()));
        let (phase, _) = watch::channel(CommandStatus::CommandQueued);
        let executing = backend.clone();
        let mut execution = tokio::spawn(async move {
            executing
                .execute("registration-loss", test_spec(None), phase)
                .await
        });
        tokio::select! {
            observed = tokio::time::timeout(std::time::Duration::from_secs(5), handled.notified()) => observed.expect("the selected operation reaches the resource owner"),
            early = &mut execution => panic!("backend settled before the selected acknowledgement: {early:?}"),
        }
        // Observe the authoritative typed state through an independent client;
        // the transport proxy does not interpret the private response envelope.
        let state = observer
            .status(&backend.actor, "registration-loss")
            .await
            .unwrap();
        match operation {
            "started" => assert_eq!(state, Resource::Running),
            "wait" => assert!(matches!(state, Resource::Admitted { .. }), "{state:?}"),
            "submit" => assert!(
                matches!(state, Resource::Queued | Resource::Admitted { .. }),
                "{state:?}"
            ),
            _ => panic!("unsupported fixture operation"),
        }
        release.send(()).unwrap();
        let result = execution.await.unwrap();
        assert_eq!(
            affected.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "{result:?}"
        );
        let command = backend.running.lock().clone();
        if operation == "started" {
            command
                .expect("the OS process actually started before registration")
                .wait()
                .await
                .unwrap();
            assert!(
                matches!(&result.outcome, CommandOutcome::CommandUnconfirmed(detail) if detail.contains("command registration failed")),
                "{result:?}"
            );
        } else {
            assert!(
                command.is_none(),
                "pre-start acknowledgement loss must not spawn a process"
            );
            assert!(
                matches!(&result.outcome, CommandOutcome::CommandFailed(detail) if detail.contains(if operation == "submit" { "submission failed" } else { "admission failed" })),
                "{result:?}"
            );
        }
        assert_eq!(
            cancellations.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "cleanup contacts the actual owner"
        );
        if lose_cleanup {
            assert!(
                matches!(&result.cleanup, CommandCleanup::CommandCleanupUnknown(detail) if !detail.is_empty()),
                "{result:?}"
            );
        } else {
            if operation == "started" {
                assert!(
                    matches!(
                        result.cleanup,
                        CommandCleanup::CommandClean | CommandCleanup::CommandRetained
                    ),
                    "{result:?}"
                );
            } else {
                assert_eq!(result.cleanup, CommandCleanup::CommandClean);
            }
        }
        // A later physical observation may confirm cleanup without rewriting
        // the outcome or the earlier cleanup fact returned above.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while backend.cleanup("registration-loss").await != CommandCleanup::CommandClean {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the exact cancelled allocation drains");
        let terminal = observer
            .status(&backend.actor, "registration-loss")
            .await
            .unwrap();
        assert!(
            matches!(
                terminal,
                Resource::CancelledBeforeStart
                    | Resource::Cancelled
                    | Resource::Completed
                    | Resource::ResourceExhausted {
                        cleanup: OomCleanup::Released
                    }
            ),
            "{terminal:?}"
        );
        let OutputReadiness::Finished(retained) = backend.ready.borrow().clone() else {
            panic!("terminal readiness retained")
        };
        assert_eq!(
            retained, result,
            "later cleanup cannot rewrite the completion"
        );
        assert_eq!(owner.observation().retained_allocations, 0);
        assert!(matches!(
            backend.output("registration-loss", 16).await,
            Err(CommandError::CommandStreamsUnavailable(_))
        ));
        proxy.abort();
        service_task.abort();
        assert!(proxy.await.unwrap_err().is_cancelled());
        assert!(service_task.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn oom_outcome_does_not_confirm_allocation_release() {
        let observation = |resource| {
            assert_eq!(
                resource_outcome(&resource, 64 * 1024 * 1024),
                Some(CommandOutcome::CommandOutOfMemory(64))
            );
            resource_cleanup(Ok(resource))
        };
        assert_eq!(
            observation(Resource::DrainingAfterOom),
            CommandCleanup::CommandRetained
        );
        assert_eq!(
            observation(Resource::ResourceExhausted {
                cleanup: OomCleanup::Released
            }),
            CommandCleanup::CommandClean
        );
        assert!(matches!(
            observation(Resource::ResourceExhausted {
                cleanup: OomCleanup::Unreported
            }),
            CommandCleanup::CommandCleanupUnknown(_)
        ));
    }

    #[test]
    fn cleanup_requires_owner_confirmation_for_active_retired_and_unknown_resources() {
        for status in [
            Resource::Queued,
            Resource::Admitted {
                cgroup: "/unobserved".into(),
            },
            Resource::Running,
            Resource::Retired,
        ] {
            assert_eq!(
                resource_cleanup(Ok(status)),
                CommandCleanup::CommandRetained
            );
        }
        for status in [
            Resource::CancelledBeforeStart,
            Resource::Cancelled,
            Resource::Completed,
            Resource::ResourceExhausted {
                cleanup: OomCleanup::Released,
            },
        ] {
            assert_eq!(resource_cleanup(Ok(status)), CommandCleanup::CommandClean);
        }
        assert_eq!(
            resource_cleanup(Ok(Resource::CleanupUnconfirmed {
                detail: "owner retains allocation".into()
            })),
            CommandCleanup::CommandCleanupUnknown("owner retains allocation".into())
        );
        assert!(
            matches!(resource_cleanup(Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "owner connection lost"))), CommandCleanup::CommandCleanupUnknown(detail) if detail.contains("owner connection lost"))
        );
    }

    #[tokio::test]
    async fn terminal_input_refusal_is_clean_before_resource_admission_or_output() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("resources.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let handshake = tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
            for response in [
                serde_json::json!({"result":"policy", "value": exomonad_node::command_resources::CommandResourcePolicy::default()}),
                serde_json::json!({"result":"acknowledged"}),
            ] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = tokio::io::BufReader::new(stream);
                let mut request = String::new();
                stream.read_line(&mut request).await.unwrap();
                let mut response = serde_json::to_vec(&response).unwrap();
                response.push(b'\n');
                stream.get_mut().write_all(&response).await.unwrap();
            }
            listener
        });
        let resources = CommandResourceClient::connect(
            socket,
            exomonad_node::command_resources::CommandRunIdentity::new("terminal-refusal".into(), 1)
                .unwrap(),
            &Default::default(),
        )
        .await
        .unwrap();
        let listener = handshake.await.unwrap();
        let backend = HostCommandBackend::new(
            resources,
            exomonad_actor::ActorRef::first(exomonad_actor::ActorId(1)),
            super::super::ResidentCommandRoots {
                directory: directory.path().to_owned(),
                protected: Vec::new(),
                writable: Vec::new(),
                custody: false,
            },
            directory.path().join("must-not-launch-bubblewrap"),
        );
        let (phase, observed_phase) = watch::channel(CommandStatus::CommandQueued);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            backend.execute(
                "terminal-refusal",
                CommandSpec {
                    argv: vec![directory
                        .path()
                        .join("must-not-launch-command")
                        .display()
                        .to_string()],
                    directory: None,
                    environment: Vec::new(),
                    memory: 1,
                    input: CommandInput::TerminalInput,
                    source_capture: tidepool_bridge_effects::CommandSourceCapture::NoCapture,
                },
                phase,
            ),
        )
        .await
        .expect("terminal refusal must not wait for resource admission");
        assert!(matches!(result.outcome, CommandOutcome::CommandFailed(_)));
        assert_eq!(result.cleanup, CommandCleanup::CommandClean);
        assert_eq!(*observed_phase.borrow(), CommandStatus::CommandQueued);
        assert!(backend.running.lock().is_none());
        assert!(matches!(
            backend.output("terminal-refusal", 16).await,
            Err(CommandError::CommandStreamsUnavailable(_))
        ));
        assert!(matches!(
            backend
                .read(
                    "terminal-refusal",
                    CommandStream::Stdout,
                    CommandPosition::OutputBeginning
                )
                .await,
            Err(CommandError::CommandStreamsUnavailable(_))
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), listener.accept(),)
                .await
                .is_err(),
            "refused commands must not contact the resource owner"
        );
    }

    #[tokio::test]
    async fn host_commands_resolve_relative_directories_in_the_executing_checkout() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().join("root");
        let child = workspace.path().join("child");
        let fixed = workspace.path().join("fixed");
        for directory in [
            root.clone(),
            child.clone(),
            fixed.clone(),
            root.join("src"),
            child.join("src"),
        ] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let fixed_text = fixed.to_str().unwrap();
        for (base, requested, expected) in [
            (&root, None, root.clone()),
            (&child, None, child.clone()),
            (&root, Some("src"), root.join("src")),
            (&child, Some("src"), child.join("src")),
            (&root, Some(fixed_text), fixed.clone()),
            (&child, Some(fixed_text), fixed.clone()),
        ] {
            let directory = command_directory(base, requested);
            assert_eq!(directory, expected);
            let command = HostCommand::spawn(HostCommandSpec {
                argv: &["pwd".into()],
                directory: &directory,
                environment: &[],
                stdin: HostStdin::Closed,
                cgroup: None,
                boundary: None,
                bubblewrap: None,
            })
            .unwrap();
            assert_eq!(command.wait().await.unwrap(), HostExit::Exited(0));
            assert_eq!(
                command.page(HostStream::Stdout, 0, u64::MAX).text.trim(),
                expected.canonicalize().unwrap().to_str().unwrap()
            );
        }
    }

    #[test]
    fn termination_before_stream_readiness_is_not_pending_or_fabricated_eof() {
        assert!(matches!(
            OutputReadiness::Pending.check(),
            Err(CommandError::CommandOutputPending)
        ));
        assert!(OutputReadiness::Ready.check().is_ok());
        for outcome in [
            CommandOutcome::CommandCancelled,
            CommandOutcome::CommandUnconfirmed("start acknowledgment lost".into()),
        ] {
            let state = OutputReadiness::Finished(CommandResult {
                outcome,
                cleanup: CommandCleanup::CommandRetained,
            });
            assert!(matches!(
                state.check(),
                Err(CommandError::CommandStreamsUnavailable(_))
            ));
        }
    }

    /// Positions are original-stream byte offsets, so paging forward is
    /// "pass the previous page's `end` back as an offset".
    #[test]
    fn a_read_window_follows_the_position_it_was_asked_for() {
        assert_eq!(
            window(CommandPosition::OutputBeginning, 10),
            (0, PAGE_BYTES)
        );
        assert_eq!(window(CommandPosition::OutputSlice(2, 5), 10), (2, 7));
        assert_eq!(
            window(CommandPosition::OutputOffset(4), 10),
            (4, 4 + PAGE_BYTES)
        );
        // A tail shorter than one page starts at the beginning, not below it.
        assert_eq!(window(CommandPosition::OutputTail, 10), (0, 10));
        assert_eq!(
            window(CommandPosition::OutputTail, PAGE_BYTES + 6),
            (6, PAGE_BYTES + 6)
        );
        // Negative offsets are a caller error, not a panic or a wrap.
        assert_eq!(
            window(CommandPosition::OutputOffset(-3), 10),
            (0, PAGE_BYTES)
        );
    }

    #[test]
    fn slice_windows_add_the_count_without_signed_overflow() {
        assert_eq!(
            window(CommandPosition::OutputSlice(i64::MAX, 65536), 10),
            (i64::MAX as u64, i64::MAX as u64 + 65536)
        );
        // CommandJobs rejects negatives before dispatch. Conversion still must
        // not wrap if a backend is called directly.
        assert_eq!(window(CommandPosition::OutputSlice(-3, 5), 10), (0, 5));
        assert_eq!(window(CommandPosition::OutputSlice(3, -5), 10), (3, 3));
    }

    proptest::proptest! {
        #[test]
        fn requested_output_slices_advance_in_original_bytes(
            offset in 0_i64..=i64::MAX,
            count in 1_i64..=65536,
            _available in proptest::prelude::any::<u64>(),
        ) {
            let (start, end) = window(CommandPosition::OutputSlice(offset, count), _available);
            proptest::prop_assert_eq!(start, offset as u64);
            proptest::prop_assert_eq!(end, start + count as u64);
            proptest::prop_assert!(end > start);
        }
    }

    #[tokio::test]
    async fn retained_slices_advance_beyond_the_page_budget_and_stop_at_eof() {
        let directory = tempfile::tempdir().unwrap();
        let output = "0123456789abcdefghijklmn";
        let command = HostCommand::spawn(HostCommandSpec {
            argv: &["printf".into(), "%s".into(), output.into()],
            directory: directory.path(),
            environment: &[],
            stdin: HostStdin::Closed,
            cgroup: None,
            boundary: None,
            bubblewrap: None,
        })
        .unwrap();
        assert_eq!(command.wait().await.unwrap(), HostExit::Exited(0));

        let mut offset = 0;
        let mut collected = String::new();
        for expected in ["01234", "56789", "abcde", "fghij", "klmn"] {
            let (start, end) = window(
                CommandPosition::OutputSlice(offset, 5),
                command.available(HostStream::Stdout),
            );
            let page = command_page(command.page(HostStream::Stdout, start, end));
            assert_eq!(page.text, expected);
            assert_eq!(page.start, offset);
            assert!(page.end > offset);
            assert_eq!(page.available_end, output.len() as i64);
            assert_eq!(page.retained_start, 0);
            collected.push_str(&page.text);
            offset = page.end;
        }
        assert_eq!(collected, output);
        let (start, end) = window(CommandPosition::OutputSlice(offset, 5), offset as u64);
        let page = command_page(command.page(HostStream::Stdout, start, end));
        assert!(page.text.is_empty());
        assert_eq!((page.start, page.end), (offset, offset));
        assert!(page.finished);
    }

    #[tokio::test]
    async fn retained_slice_count_preserves_utf8_boundary_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let command = HostCommand::spawn(HostCommandSpec {
            argv: &["printf".into(), "%s".into(), "abéz".into()],
            directory: directory.path(),
            environment: &[],
            stdin: HostStdin::Closed,
            cgroup: None,
            boundary: None,
            bubblewrap: None,
        })
        .unwrap();
        assert_eq!(command.wait().await.unwrap(), HostExit::Exited(0));
        let available = command.available(HostStream::Stdout);
        let (start, end) = window(CommandPosition::OutputSlice(2, 2), available);
        let page = command_page(command.page(HostStream::Stdout, start, end));
        assert_eq!(page.text, "é");
        assert_eq!((page.start, page.end), (2, 4));
        assert!(!page.lossy && !page.leading_fragment && !page.trailing_fragment);
        let (start, end) = window(CommandPosition::OutputSlice(3, 2), available);
        let page = command_page(command.page(HostStream::Stdout, start, end));
        assert_eq!((page.start, page.end), (4, 5));
        assert!(!page.lossy && page.leading_fragment);
        assert_eq!(page.text, "z");
    }

    #[test]
    fn a_host_page_reports_no_lost_history() {
        let page = command_page(HostPage {
            text: "out".into(),
            start: 1,
            end: 4,
            available_end: 9,
            retained_start: 0,
            finished: false,
            lossy: false,
            leading_fragment: true,
            trailing_fragment: false,
        });
        assert_eq!((page.start, page.end, page.available_end), (1, 4, 9));
        assert_eq!((page.retained_start, page.lost_bytes), (0, 0));
        assert!(page.leading_fragment && !page.finished);
    }
}
