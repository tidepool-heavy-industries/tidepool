//! Lightweight native-command actors. The backend retains ownership of OS processes.
use crate::local_actor::ResourceCleanup;
use crate::request::ResourceCleanupOwner;
use crate::{ActorRef, KernelContext};
use futures_util::future::BoxFuture;
use parking_lot::Mutex;
use ractor::{Actor, ActorProcessingErr, ActorRef as RactorRef};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
#[cfg(test)]
use tidepool_bridge_effects::CommandSourceCapture;
use tidepool_bridge_effects::{
    CommandCleanup, CommandCompletion, CommandError, CommandInput, CommandOutcome, CommandOutput,
    CommandPage, CommandPosition, CommandResult, CommandSpec, CommandStatus, CommandStream,
};
use tokio::sync::{oneshot, watch};

mod discard_hold;

/// Exact command/probe custody captured before run-owner admission.
pub(crate) struct CommandCleanupTransfer {
    command: Arc<Shared>,
    probe: Option<String>,
    owners: Vec<Arc<Shared>>,
    caller: ActorRef,
    expected: ResourceCleanupOwner,
    destination: ResourceCleanupOwner,
    reservation: Option<crate::local_actor::run_control::ResourceTransferReservation>,
}

impl CommandCleanupTransfer {
    /// Publish local membership and submit irreversible run-custody completion
    /// before returning. Known enqueue refusal restores cleanup markers while
    /// their guards remain held; callers restore their local membership on Err
    /// under the same admission guard. No guard survives the completion future.
    pub(crate) fn publish<T>(
        mut self,
        publish_membership: impl FnOnce(Option<&str>) -> T,
    ) -> Result<(T, BoxFuture<'static, Result<(), CommandError>>), CommandError> {
        let (result, completion) = {
            let probe = self.command.source_probe.lock();
            if *probe != self.probe {
                return Err(CommandError::CommandUnauthorized);
            }
            let mut membership = Vec::new();
            for owner in &self.owners {
                if owner.owner() != self.caller {
                    return Err(CommandError::CommandUnauthorized);
                }
                let marker = owner.cleanup_owner.lock();
                if *marker != self.expected {
                    return Err(CommandError::CommandUnauthorized);
                }
                membership.push(marker);
            }
            let result = publish_membership(probe.as_deref());
            for marker in &mut membership {
                **marker = self.destination.clone();
            }
            let completion: BoxFuture<'static, Result<(), CommandError>> =
                match self.reservation.take() {
                    Some(reservation) => match reservation.try_commit() {
                        Ok(completion) => Box::pin(async move {
                            completion.await.map_err(|error| {
                                CommandError::CommandUnavailable(error.to_string())
                            })
                        }),
                        Err(error) => {
                            for marker in &mut membership {
                                **marker = self.expected.clone();
                            }
                            return Err(CommandError::CommandUnavailable(error.to_string()));
                        }
                    },
                    None => Box::pin(async { Ok(()) }),
                };
            (result, completion)
        };
        Ok((result, completion))
    }
}

/// Bound on a single native-backend call reached from inside an actor's one
/// active turn: cancellation acknowledgement and cleanup confirmation both use
/// this so an unresponsive backend cannot freeze the actor indefinitely.
const BACKEND_CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// The signed wait API reserves -1 for an unbounded wait.
fn finite_wait_millis(wait: Duration) -> i64 {
    i64::try_from(wait.as_millis()).unwrap_or(i64::MAX)
}

type CompletionSink = dyn Fn(CommandResult) -> bool + Send + Sync;

/// Every backend call reachable from inside an actor's one active turn goes
/// through this wrapper, so a raw, unbounded call on the backend is not
/// expressible from `Shared` or `JobActor`: both hold only a `BoundedBackend`.
/// Calls are bounded by `BACKEND_CALL_TIMEOUT`. Cleanup preserves timeout as a
/// separate observation so its owner can retain stronger existing proof.
/// `execute` is the long-running command future and passes straight through.
struct BoundedBackend(Arc<dyn CommandBackend>);

impl BoundedBackend {
    fn execute<'a>(
        &'a self,
        id: &'a str,
        spec: CommandSpec,
        phase: watch::Sender<CommandStatus>,
    ) -> BoxFuture<'a, CommandResult> {
        self.0.execute(id, spec, phase)
    }

    async fn control(&self, id: &str, operation: CommandControl) -> Result<(), CommandError> {
        tokio::time::timeout(BACKEND_CALL_TIMEOUT, self.0.control(id, operation))
            .await
            .unwrap_or_else(|_| {
                Err(CommandError::CommandUnavailable(format!(
                    "command control was not confirmed within {BACKEND_CALL_TIMEOUT:?}"
                )))
            })
    }

    async fn output(&self, id: &str, bytes: usize) -> Result<CommandOutput, CommandError> {
        tokio::time::timeout(BACKEND_CALL_TIMEOUT, self.0.output(id, bytes))
            .await
            .unwrap_or_else(|_| {
                Err(CommandError::CommandUnavailable(format!(
                    "command output was not confirmed within {BACKEND_CALL_TIMEOUT:?}"
                )))
            })
    }

    async fn read(
        &self,
        id: &str,
        stream: CommandStream,
        position: CommandPosition,
    ) -> Result<CommandPage, CommandError> {
        tokio::time::timeout(BACKEND_CALL_TIMEOUT, self.0.read(id, stream, position))
            .await
            .unwrap_or_else(|_| {
                Err(CommandError::CommandUnavailable(format!(
                    "command read was not confirmed within {BACKEND_CALL_TIMEOUT:?}"
                )))
            })
    }

    /// A timeout does not publish unconfirmed state. The caller preserves any
    /// existing confirmation and can retry an unresolved backend observation.
    async fn cleanup(&self, id: &str) -> Result<CommandCleanup, tokio::time::error::Elapsed> {
        tokio::time::timeout(BACKEND_CALL_TIMEOUT, self.0.cleanup(id)).await
    }
}

/// Native execution remains in the owning TUI; these operations carry no shell launcher.
pub trait CommandBackend: Send + Sync + 'static {
    fn execute<'a>(
        &'a self,
        id: &'a str,
        spec: CommandSpec,
        phase: watch::Sender<CommandStatus>,
    ) -> BoxFuture<'a, CommandResult>;
    /// `CommandControl::Cancel` is issued outside the per-job control queue
    /// (`JobState::next_control`) so it can bypass stdin backpressure, and can
    /// therefore run concurrently with an in-flight `Input`/`Resize`/etc. call
    /// for the same `id`. Implementations must accept that: a `Cancel` must
    /// not race a concurrent non-cancel call in a way that corrupts state, and
    /// each call resolves to its own outcome (an in-flight write may simply
    /// fail once cancellation has torn the command down). The two facade
    /// implementations satisfy this because `Cancel` only touches process
    /// teardown and resource-registry bookkeeping, both internally
    /// synchronized, while other operations only touch the stdin/output path;
    /// they do not share mutable state.
    fn control<'a>(
        &'a self,
        id: &'a str,
        operation: CommandControl,
    ) -> BoxFuture<'a, Result<(), CommandError>>;
    fn output<'a>(
        &'a self,
        id: &'a str,
        bytes: usize,
    ) -> BoxFuture<'a, Result<CommandOutput, CommandError>>;
    fn read<'a>(
        &'a self,
        id: &'a str,
        stream: CommandStream,
        position: CommandPosition,
    ) -> BoxFuture<'a, Result<CommandPage, CommandError>>;
    fn cleanup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, CommandCleanup>;
}
#[derive(Clone, Debug)]
pub enum CommandControl {
    Input(String),
    InputAndClose(String),
    CloseInput,
    Resize { rows: u16, columns: u16 },
    Cancel,
}

type BackendResult = Result<Arc<dyn CommandBackend>, CommandError>;

/// Why the existing command owner requested a backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandBackendPurpose {
    Command,
    SourceProbe,
}

/// The deployment owner supplies a backend for this exact actor, never an ambient executor.
pub struct CommandBackendRequest {
    pub owner: ActorRef,
    pub purpose: CommandBackendPurpose,
    reply: Mutex<Option<oneshot::Sender<BackendResult>>>,
}
impl CommandBackendRequest {
    pub(crate) fn pending(&self) -> bool {
        self.reply
            .lock()
            .as_ref()
            .is_some_and(|reply| !reply.is_closed())
    }

    pub fn supply(&self, backend: BackendResult) {
        if let Some(reply) = self.reply.lock().take() {
            // best-effort: the caller awaiting the backend may have dropped
            // its receiver (cancelled or already gone) before supply landed.
            drop(reply.send(backend));
        }
    }
}

struct Shared {
    /// The exact actor that controls the command.
    owner: ActorRef,
    cleanup_owner: Mutex<ResourceCleanupOwner>,
    phase: watch::Sender<CommandStatus>,
    backend: Mutex<Option<Arc<BoundedBackend>>>,
    input: Mutex<CommandInput>,
    sinks: Mutex<Vec<std::sync::Weak<CompletionSink>>>,
    observers: Mutex<HashMap<ActorRef, usize>>,
    displayed: Mutex<HashMap<ActorRef, [i64; 2]>>,
    /// The argv as authored, before the discard hold wraps it.
    command: Vec<String>,
    /// Internal source capture shares this job's invocation lifetime.
    source_probe: Mutex<Option<String>>,
    /// The request that settles when this job finishes, once one is armed.
    settlement: Mutex<Option<crate::RequestId>>,
    /// Once true, this job has already arranged its owner's completion wake.
    /// A later observation must not create another notice from a released
    /// settlement record.
    owner_notice_armed: std::sync::atomic::AtomicBool,
    /// Immutable terminal facts, recorded once before readiness publication.
    completion: Mutex<Option<CommandCompletion>>,
    /// True once the deployment owner has supplied this job's backend.
    supplied: watch::Sender<bool>,
}
impl Shared {
    fn owner(&self) -> ActorRef {
        self.owner
    }

    // Checked again by the serialized control worker, since earlier queued EOF
    // may have closed input after this operation was admitted.
    fn input_control(&self, operation: &CommandControl) -> Result<bool, CommandError> {
        match (&*self.input.lock(), operation) {
            (
                CommandInput::TerminalInput,
                CommandControl::CloseInput | CommandControl::InputAndClose(_),
            ) => Err(CommandError::CommandInputRejected(
                "close_stdin requires piped input; PTYs use explicit terminal control characters"
                    .into(),
            )),
            (CommandInput::ClosedInput, CommandControl::CloseInput) => Ok(true),
            (
                CommandInput::ClosedInput,
                CommandControl::Input(_) | CommandControl::InputAndClose(_),
            ) => Err(CommandError::CommandInputRejected(
                "stdin is closed; input was not sent".into(),
            )),
            _ => Ok(false),
        }
    }
    /// A settled command with no supplied backend never opened output streams.
    fn unstarted_output(&self) -> Option<CommandPage> {
        let phase = self.phase.borrow();
        if !matches!(
            &*phase,
            CommandStatus::CommandFinished(CommandResult {
                outcome: CommandOutcome::CommandCancelled | CommandOutcome::CommandFailed(_),
                cleanup: CommandCleanup::CommandClean,
            })
        ) {
            return None;
        }
        Some(CommandPage {
            text: String::new(),
            start: 0,
            end: 0,
            available_end: 0,
            retained_start: 0,
            lost_bytes: 0,
            finished: true,
            lossy: false,
            leading_fragment: false,
            trailing_fragment: false,
        })
    }

    fn unavailable_output(&self) -> CommandError {
        match &*self.phase.borrow() {
            CommandStatus::CommandFinished(result) => {
                CommandError::CommandStreamsUnavailable(format!(
                    "command terminated without confirmed output streams: {:?}; cleanup: {:?}",
                    result.outcome, result.cleanup
                ))
            }
            _ => CommandError::CommandOutputPending,
        }
    }

    fn cleanup_is_confirmed(&self) -> bool {
        matches!(
            &*self.phase.borrow(),
            CommandStatus::CommandFinished(CommandResult {
                cleanup: CommandCleanup::CommandClean,
                ..
            })
        )
    }

    fn cleanup_at_timeout(&self, id: &str, budget: Duration) -> CommandCleanup {
        if self.cleanup_is_confirmed() {
            CommandCleanup::CommandClean
        } else {
            CommandCleanup::CommandCleanupUnknown(format!(
                "command {id} cleanup was not confirmed within {budget:?}"
            ))
        }
    }

    async fn cleanup(&self, id: &str) -> CommandCleanup {
        let current = self.phase.borrow().clone();
        let CommandStatus::CommandFinished(result) = current else {
            return CommandCleanup::CommandRetained;
        };
        if result.cleanup == CommandCleanup::CommandClean {
            return result.cleanup;
        }
        let backend = self.backend.lock().clone();
        let Some(backend) = backend else {
            return result.cleanup;
        };
        let mut cleanup = match backend.cleanup(id).await {
            Ok(cleanup) => cleanup,
            // Unconfirmed within the bound: leave phase untouched so the next
            // poll retries the backend instead of latching an unconfirmed
            // cleanup into settled state.
            Err(_) => return self.cleanup_at_timeout(id, BACKEND_CALL_TIMEOUT),
        };
        self.phase.send_modify(|phase| {
            if let CommandStatus::CommandFinished(result) = phase {
                // Settlement, owner status and retirement can probe concurrently.
                // Confirmation is retained proof; a slower unclean observation
                // must neither overwrite it nor return weaker evidence.
                if result.cleanup == CommandCleanup::CommandClean {
                    cleanup = CommandCleanup::CommandClean;
                } else {
                    result.cleanup = cleanup.clone();
                }
            }
        });
        cleanup
    }

    async fn retire(&self, id: &str) -> CommandCleanup {
        // Retirement follows JobActor::post_stop. Even a finished process can
        // leave descendants, and accepting cancellation does not prove release.
        if self.cleanup_is_confirmed() {
            return CommandCleanup::CommandClean;
        }
        let backend = self.backend.lock().clone();
        let Some(backend) = backend else {
            return self.cleanup(id).await;
        };
        self.settle_after_cancel(id, BACKEND_CALL_TIMEOUT, async {
            drop(backend.control(id, CommandControl::Cancel).await);
            self.cleanup(id).await
        })
        .await
    }

    // Retirement supplies the cancellation and first probe under one deadline.
    // Invocation cleanup already has the post-cancellation terminal observation.
    async fn settle_after_cancel(
        &self,
        id: &str,
        budget: Duration,
        first: impl std::future::Future<Output = CommandCleanup>,
    ) -> CommandCleanup {
        let settle = async {
            let mut observed = first.await;
            while observed == CommandCleanup::CommandRetained {
                // Match the command resource owner's observation cadence.
                tokio::time::sleep(Duration::from_millis(100)).await;
                observed = self.cleanup(id).await;
            }
            observed
        };
        tokio::time::timeout(budget, settle)
            .await
            .unwrap_or_else(|_| self.cleanup_at_timeout(id, budget))
    }

    async fn resource_cleanup(
        &self,
        id: &str,
        mode: ResourceCleanup,
    ) -> crate::CleanupComponentOutcome {
        let cleanup = match mode {
            ResourceCleanup::Observe => self.cleanup(id).await,
            ResourceCleanup::Retire => self.retire(id).await,
        };
        match cleanup {
            CommandCleanup::CommandClean => crate::CleanupComponentOutcome::Confirmed,
            CommandCleanup::CommandRetained => crate::CleanupComponentOutcome::Unconfirmed(
                format!("command {id} retains descendants"),
            ),
            CommandCleanup::CommandCleanupUnknown(detail) => {
                crate::CleanupComponentOutcome::Unconfirmed(detail)
            }
        }
    }

    async fn status(&self, caller: ActorRef, id: &str) -> CommandStatus {
        // Cleanup can contact and update the backend. An observer only reads
        // the phase already retained by the job owner.
        if caller == self.owner() {
            let _ = self.cleanup(id).await;
        }
        self.phase.borrow().clone()
    }

    fn complete(&self, result: CommandResult) {
        let mut sinks = self.sinks.lock();
        if matches!(*self.phase.borrow(), CommandStatus::CommandFinished(_)) {
            return;
        }
        self.phase
            .send_replace(CommandStatus::CommandFinished(result.clone()));
        sinks.retain(|sink| sink.upgrade().is_some_and(|sink| sink(result.clone())));
        sinks.clear();
    }
}

struct Entry {
    actor: RactorRef<JobMessage>,
    shared: Arc<Shared>,
}
#[derive(Clone, Default)]
pub struct CommandJobs {
    entries: Arc<Mutex<HashMap<String, Entry>>>,
}

/// Observational data; constructing it grants no control or cleanup authority.
pub(crate) enum InvocationCommandCleanupObservation {
    CleanAtEntry(CommandResult),
    AfterCancellation {
        cancellation: Result<(), CommandError>,
        terminal: Option<CommandResult>,
    },
    ObservationTimedOut,
}

/// A read-only projection of one retained job: who raised it, who observes
/// its completion ("collectors", in `Tidepool.Actor` usage), and whether it
/// has finished. Backs the status tool's what-is-live view; it is not a
/// second place jobs are tracked — every field is read straight off the
/// `Entry` `start`/`connect`/`status` already maintain.
#[derive(Clone, Debug)]
pub(crate) struct CommandJobSnapshot {
    pub id: String,
    pub owner: ActorRef,
    pub observers: Vec<ActorRef>,
    pub finished: bool,
}

pub struct CommandConnection {
    _sink: Arc<CompletionSink>,
    shared: Arc<Shared>,
    observer: ActorRef,
}
impl CommandConnection {
    fn release(observers: &mut HashMap<ActorRef, usize>, observer: ActorRef) {
        if let Some(count) = observers.get_mut(&observer) {
            *count -= 1;
            if *count == 0 {
                observers.remove(&observer);
            }
        }
    }
}
impl Drop for CommandConnection {
    fn drop(&mut self) {
        Self::release(&mut self.shared.observers.lock(), self.observer);
    }
}

fn validate_spec(spec: &CommandSpec) -> Result<(), CommandError> {
    let invalid = |detail: &str| CommandError::CommandInvalid(detail.into());
    let Some(program) = spec.argv.first() else {
        return Err(invalid(
            "argv is empty; supply an executable as the first argument",
        ));
    };
    if program.is_empty() {
        return Err(invalid("argv[0] is empty; supply an executable name"));
    }
    if spec.memory <= 0 {
        return Err(invalid("memory limit must be greater than zero bytes"));
    }
    if let Some(index) = spec.argv.iter().position(|arg| arg.contains('\0')) {
        return Err(invalid(&format!("argv[{index}] contains a NUL byte")));
    }
    if spec
        .directory
        .as_ref()
        .is_some_and(|path| path.contains('\0'))
    {
        return Err(invalid("working directory contains a NUL byte"));
    }
    for (index, (key, value)) in spec.environment.iter().enumerate() {
        if key.is_empty() {
            return Err(invalid(&format!(
                "environment[{index}] has an empty variable name"
            )));
        }
        if key.contains('=') {
            return Err(invalid(&format!(
                "environment[{index}] variable name contains '='"
            )));
        }
        if key.contains('\0') {
            return Err(invalid(&format!(
                "environment[{index}] variable name contains a NUL byte"
            )));
        }
        if value.contains('\0') {
            return Err(invalid(&format!(
                "environment[{index}] value contains a NUL byte"
            )));
        }
    }
    Ok(())
}

impl CommandJobs {
    /// The job is owned — started and controlled — by the exact actor
    /// that raised it. Where it then *runs* is the deployment owner's
    /// decision: an actor with a native application of its own runs it there,
    /// and one without runs it in the host, inside its own owned resources.
    /// Either way the command first gains the discard hold
    /// ([`discard_hold`]), which travels with it to wherever it runs.
    pub(crate) async fn start(
        &self,
        parent: &KernelContext,
        spec: CommandSpec,
        invocation: Option<&crate::resident_actor::invocation_work::InvocationWork>,
    ) -> Result<(String, Arc<CommandBackendRequest>), CommandError> {
        self.start_with_purpose(parent, spec, CommandBackendPurpose::Command, invocation)
            .await
    }

    pub(crate) async fn start_source_probe(
        &self,
        parent: &KernelContext,
        spec: CommandSpec,
        invocation: Option<&crate::resident_actor::invocation_work::InvocationWork>,
    ) -> Result<(String, Arc<CommandBackendRequest>), CommandError> {
        self.start_with_purpose(parent, spec, CommandBackendPurpose::SourceProbe, invocation)
            .await
    }

    async fn start_with_purpose(
        &self,
        parent: &KernelContext,
        spec: CommandSpec,
        purpose: CommandBackendPurpose,
        invocation: Option<&crate::resident_actor::invocation_work::InvocationWork>,
    ) -> Result<(String, Arc<CommandBackendRequest>), CommandError> {
        validate_spec(&spec).map_err(|error| match error {
            CommandError::CommandInvalid(detail) => CommandError::CommandInvalid(format!(
                "{detail}; no job created, no cleanup required"
            )),
            error => error,
        })?;
        let command = spec.argv.clone();
        let spec = discard_hold::install(spec);
        let id = uuid::Uuid::new_v4().to_string();
        let (reply, receive) = oneshot::channel();
        let request = Arc::new(CommandBackendRequest {
            owner: parent.identity(),
            purpose,
            reply: Mutex::new(Some(reply)),
        });
        let shared = Arc::new(Shared {
            cleanup_owner: Mutex::new(ResourceCleanupOwner::Actor),
            owner: parent.identity(),
            phase: watch::channel(CommandStatus::CommandQueued).0,
            backend: Mutex::new(None),
            input: Mutex::new(spec.input.clone()),
            sinks: Mutex::new(Vec::new()),
            observers: Mutex::new(Default::default()),
            displayed: Mutex::new(Default::default()),
            command,
            source_probe: Mutex::new(None),
            settlement: Mutex::new(None),
            owner_notice_armed: std::sync::atomic::AtomicBool::new(false),
            completion: Mutex::new(None),
            supplied: watch::channel(false).0,
        });
        let cleanup_shared = shared.clone();
        let cleanup_id = id.clone();
        let actor = parent
            .spawn_resource(
                Some(format!("command-{id}")),
                JobActor,
                JobArguments {
                    id: id.clone(),
                    spec,
                    shared: shared.clone(),
                    backend: receive,
                },
                move |mode| {
                    let shared = cleanup_shared.clone();
                    let id = cleanup_id.clone();
                    Box::pin(async move { shared.resource_cleanup(&id, mode).await })
                },
            )
            .await
            .map_err(|error| CommandError::CommandUnavailable(error.to_string()))?;
        self.entries
            .lock()
            .insert(id.clone(), Entry { actor, shared });
        if let Some(invocation) = invocation {
            if let Err(error) = invocation.register_command_with_jobs(self, &id) {
                // No backend has been dispatched. Close its supply channel before
                // cancelling the queued owner; the resource retains cleanup evidence.
                drop(request);
                drop(
                    self.control(parent.identity(), &id, CommandControl::Cancel)
                        .await,
                );
                return Err(error);
            }
        }
        Ok((id, request))
    }

    /// Every retained job, owner and observers included, for a what-is-live
    /// status render. No authorization filter: the caller (the status tool)
    /// restricts the result to jobs it may already observe in the actor
    /// roster before rendering anything.
    pub(crate) fn snapshot(&self) -> Vec<CommandJobSnapshot> {
        self.entries
            .lock()
            .iter()
            .map(|(id, entry)| {
                let finished = matches!(
                    *entry.shared.phase.borrow(),
                    CommandStatus::CommandFinished(_)
                );
                let mut observers: Vec<ActorRef> =
                    entry.shared.observers.lock().keys().copied().collect();
                observers.sort();
                CommandJobSnapshot {
                    id: id.clone(),
                    owner: entry.shared.owner(),
                    observers,
                    finished,
                }
            })
            .collect()
    }

    fn shared(&self, id: &str) -> Result<Arc<Shared>, CommandError> {
        let entries = self.entries.lock();
        let entry = entries.get(id).ok_or(CommandError::CommandJobNotFound)?;
        Ok(entry.shared.clone())
    }

    pub(crate) fn set_source_probe(&self, id: &str, probe: String) -> Result<(), CommandError> {
        let command = self.shared(id)?;
        let mut linked = command.source_probe.lock();
        let mut pair = vec![
            (id.to_owned(), command.clone()),
            (probe.clone(), self.shared(&probe)?),
        ];
        pair.sort_by(|(left, _), (right, _)| left.cmp(right));
        pair.dedup_by(|(left, _), (right, _)| left == right);
        let mut authority = Vec::new();
        let mut membership = Vec::new();
        for (_, shared) in &pair {
            authority.push(shared.owner());
            membership.push(shared.cleanup_owner.lock());
        }
        if authority.windows(2).any(|pair| pair[0] != pair[1])
            || membership.windows(2).any(|pair| *pair[0] != *pair[1])
        {
            return Err(CommandError::CommandUnauthorized);
        }
        if linked.as_ref().is_some_and(|existing| existing != &probe) {
            return Err(CommandError::CommandInvalid(
                "command source probe is already linked".into(),
            ));
        }
        *linked = Some(probe);
        Ok(())
    }

    pub(crate) fn source_probe(&self, id: &str) -> Result<Option<String>, CommandError> {
        Ok(self.shared(id)?.source_probe.lock().clone())
    }

    /// The request that settles when this job finishes. The first caller
    /// arms it with `reserve`; later callers receive the same request, so a
    /// job has at most one settlement however many watches depend on it.
    /// The boolean is true for the caller that armed it.
    pub(crate) fn settlement(
        &self,
        id: &str,
        reserve: impl FnOnce(ActorRef) -> crate::RequestId,
    ) -> Result<(crate::RequestId, bool), CommandError> {
        let shared = self.shared(id)?;
        let mut settlement = shared.settlement.lock();
        if let Some(request) = *settlement {
            return Ok((request, false));
        }
        let request = reserve(shared.owner());
        *settlement = Some(request);
        Ok((request, true))
    }

    pub(crate) fn claim_owner_notice(&self, id: &str) -> Result<bool, CommandError> {
        Ok(!self
            .shared(id)?
            .owner_notice_armed
            .swap(true, std::sync::atomic::Ordering::AcqRel))
    }

    /// The actor that controls a job.
    pub(crate) fn owner(&self, id: &str) -> Result<ActorRef, CommandError> {
        Ok(self.shared(id)?.owner())
    }

    pub(crate) fn cleanup_owner(
        &self,
        caller: ActorRef,
        id: &str,
    ) -> Result<ResourceCleanupOwner, CommandError> {
        let shared = self.shared(id)?;
        if shared.owner() != caller {
            return Err(CommandError::CommandUnauthorized);
        }
        let owner = shared.cleanup_owner.lock().clone();
        Ok(owner)
    }

    /// Move actor-local cleanup membership without run-custody changes.
    pub(crate) fn transfer_cleanup_owner<T>(
        &self,
        caller: ActorRef,
        id: &str,
        expected: &ResourceCleanupOwner,
        destination: ResourceCleanupOwner,
        publish_membership: impl FnOnce(Option<&str>) -> T,
    ) -> Result<T, CommandError> {
        if *expected == ResourceCleanupOwner::Run || destination == ResourceCleanupOwner::Run {
            return Err(CommandError::CommandUnavailable(
                "run transfer requires a resource-owner reservation".into(),
            ));
        }
        let (transfer, _) = self.capture_cleanup_transfer(caller, id, expected, destination)?;
        let (result, _) = transfer.publish(publish_membership)?;
        Ok(result)
    }

    pub(crate) async fn reserve_cleanup_owner_transfer(
        &self,
        kernel: &KernelContext,
        caller: ActorRef,
        id: &str,
        expected: &ResourceCleanupOwner,
        destination: ResourceCleanupOwner,
    ) -> Result<CommandCleanupTransfer, CommandError> {
        if kernel.identity() != caller {
            return Err(CommandError::CommandUnauthorized);
        }
        let (mut transfer, cells) =
            self.capture_cleanup_transfer(caller, id, expected, destination)?;
        let source_run = transfer.expected == ResourceCleanupOwner::Run;
        let destination_run = transfer.destination == ResourceCleanupOwner::Run;
        if source_run || destination_run {
            transfer.reservation = Some(
                kernel
                    .reserve_resource_lifetime_transfer(&cells, source_run, destination_run)
                    .await
                    .map_err(CommandError::CommandUnavailable)?,
            );
        }
        Ok(transfer)
    }

    fn capture_cleanup_transfer(
        &self,
        caller: ActorRef,
        id: &str,
        expected: &ResourceCleanupOwner,
        destination: ResourceCleanupOwner,
    ) -> Result<(CommandCleanupTransfer, Vec<ractor::ActorCell>), CommandError> {
        let command = self.shared(id)?;
        let probe = command.source_probe.lock().clone();
        let mut owners = vec![(id.to_owned(), command.clone())];
        if let Some(probe) = &probe {
            owners.push((probe.clone(), self.shared(probe)?));
        }
        owners.sort_by(|(left, _), (right, _)| left.cmp(right));
        owners.dedup_by(|(left, _), (right, _)| left == right);
        let cells = {
            let entries = self.entries.lock();
            owners
                .iter()
                .map(|(id, _)| {
                    entries
                        .get(id)
                        .map(|entry| entry.actor.get_cell())
                        .ok_or_else(|| {
                            CommandError::CommandUnavailable(
                                "command resource is no longer retained".into(),
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok((
            CommandCleanupTransfer {
                command,
                probe,
                owners: owners.into_iter().map(|(_, owner)| owner).collect(),
                caller,
                expected: expected.clone(),
                destination,
                reservation: None,
            },
            cells,
        ))
    }

    /// Replace a job's settlement with a newly reserved request, after the
    /// previous one was released.
    pub(crate) fn replace_settlement(
        &self,
        id: &str,
        reserve: impl FnOnce(ActorRef) -> crate::RequestId,
    ) -> Result<crate::RequestId, CommandError> {
        let shared = self.shared(id)?;
        let mut settlement = shared.settlement.lock();
        let request = reserve(shared.owner());
        *settlement = Some(request);
        Ok(request)
    }

    /// The authored argv of a job, as it was started.
    pub(crate) fn command(&self, id: &str) -> Result<Vec<String>, CommandError> {
        Ok(self.shared(id)?.command.clone())
    }

    /// Wait for terminal completion and return the retained result. Observers
    /// read retained cleanup; only the exact owner asks the backend to confirm
    /// it. A job without a terminal status reports an unconfirmed outcome.
    pub(crate) async fn finished(
        &self,
        caller: ActorRef,
        id: &str,
    ) -> Result<CommandResult, CommandError> {
        let shared = self.shared(id)?;
        let mut phase = shared.phase.subscribe();
        loop {
            if matches!(
                *phase.borrow_and_update(),
                CommandStatus::CommandFinished(_)
            ) {
                break;
            }
            if phase.changed().await.is_err() {
                break;
            }
        }
        match shared.status(caller, id).await {
            CommandStatus::CommandFinished(result) => Ok(result),
            other => Ok(unconfirmed(format!(
                "job ended without a terminal status: {other:?}"
            ))),
        }
    }

    /// Wait until the deployment owner has supplied the job's backend, or the
    /// job has finished without one. Resource admission comes after this.
    pub(crate) async fn supplied(&self, id: &str) -> Result<(), CommandError> {
        let shared = self.shared(id)?;
        let mut supplied = shared.supplied.subscribe();
        let mut phase = shared.phase.subscribe();
        loop {
            if *supplied.borrow_and_update()
                || matches!(
                    *phase.borrow_and_update(),
                    CommandStatus::CommandFinished(_)
                )
            {
                return Ok(());
            }
            tokio::select! {
                changed = supplied.changed() => if changed.is_err() { return Ok(()) },
                changed = phase.changed() => if changed.is_err() { return Ok(()) },
            }
        }
    }

    /// Wait until the job has left admission: it is running, stopping, or
    /// finished. A job still queued for memory or a backend keeps waiting.
    pub(crate) async fn admitted(&self, id: &str) -> Result<(), CommandError> {
        let shared = self.shared(id)?;
        let mut phase = shared.phase.subscribe();
        loop {
            if !matches!(
                *phase.borrow_and_update(),
                CommandStatus::CommandQueued | CommandStatus::CommandStarting
            ) {
                return Ok(());
            }
            if phase.changed().await.is_err() {
                return Ok(());
            }
        }
    }

    pub(crate) fn record_completion(
        &self,
        id: &str,
        completion: CommandCompletion,
    ) -> Result<(), CommandError> {
        let shared = self.shared(id)?;
        if completion.job != id {
            return Err(CommandError::CommandInvalid(
                "completion belongs to another job".into(),
            ));
        }
        let mut retained = shared.completion.lock();
        if retained.is_some() {
            return Err(CommandError::CommandInvalid(
                "command completion already published".into(),
            ));
        }
        *retained = Some(completion);
        Ok(())
    }

    /// The immutable completion, independent of later cleanup observations.
    pub(crate) fn completion(&self, id: &str) -> Result<Option<CommandCompletion>, CommandError> {
        Ok(self.shared(id)?.completion.lock().clone())
    }

    pub async fn status(&self, caller: ActorRef, id: &str) -> Result<CommandStatus, CommandError> {
        let shared = self.shared(id)?;
        Ok(shared.status(caller, id).await)
    }

    /// Observe invocation cleanup through the ordinary owner checks. A dropped
    /// observer leaves membership and admitted job work with their existing owners.
    pub(crate) async fn observe_invocation_cleanup(
        &self,
        caller: ActorRef,
        id: &str,
        terminal_wait: Duration,
        total_wait: Duration,
    ) -> InvocationCommandCleanupObservation {
        let cleanup = async {
            let shared = match self.shared(id) {
                Ok(shared) => shared,
                Err(error) => {
                    return InvocationCommandCleanupObservation::AfterCancellation {
                        cancellation: Err(error),
                        terminal: None,
                    };
                }
            };
            if let CommandStatus::CommandFinished(result) = shared.status(caller, id).await {
                if result.cleanup == CommandCleanup::CommandClean {
                    return InvocationCommandCleanupObservation::CleanAtEntry(result);
                }
            }
            let cancellation = self.control(caller, id, CommandControl::Cancel).await;
            let started = tokio::time::Instant::now();
            let terminal = match self
                .wait(caller, id, finite_wait_millis(terminal_wait))
                .await
            {
                Ok(CommandStatus::CommandFinished(mut result)) => {
                    // A refused control must not confer cleanup authority. Process
                    // completion and observing release share the terminal budget.
                    if cancellation.is_ok() && result.cleanup == CommandCleanup::CommandRetained {
                        let remaining = terminal_wait.saturating_sub(started.elapsed());
                        result.cleanup = shared
                            .settle_after_cancel(
                                id,
                                remaining.min(BACKEND_CALL_TIMEOUT),
                                std::future::ready(result.cleanup),
                            )
                            .await;
                    }
                    Some(result)
                }
                _ => None,
            };
            InvocationCommandCleanupObservation::AfterCancellation {
                cancellation,
                terminal,
            }
        };
        tokio::time::timeout(total_wait, cleanup)
            .await
            .unwrap_or(InvocationCommandCleanupObservation::ObservationTimedOut)
    }

    pub async fn wait(
        &self,
        _caller: ActorRef,
        id: &str,
        milliseconds: i64,
    ) -> Result<CommandStatus, CommandError> {
        if milliseconds < 0 {
            return Err(CommandError::CommandInvalid(
                "observation duration must be nonnegative milliseconds".into(),
            ));
        }
        let shared = self.shared(id)?;
        let mut phase = shared.phase.subscribe();
        let wait = async {
            loop {
                let value = phase.borrow_and_update().clone();
                if matches!(value, CommandStatus::CommandFinished(_)) {
                    return value;
                }
                if phase.changed().await.is_err() {
                    return shared.phase.borrow().clone();
                }
            }
        };
        Ok(
            tokio::time::timeout(Duration::from_millis(milliseconds as u64), wait)
                .await
                .unwrap_or_else(|_| shared.phase.borrow().clone()),
        )
    }

    pub async fn control(
        &self,
        owner: ActorRef,
        id: &str,
        operation: CommandControl,
    ) -> Result<(), CommandError> {
        let input = matches!(
            operation,
            CommandControl::Input(_)
                | CommandControl::InputAndClose(_)
                | CommandControl::CloseInput
        );
        let shared = self.shared(id).map_err(|error| {
            if input {
                CommandError::CommandInputRejected(format!("{error:?}"))
            } else {
                error
            }
        })?;
        if shared.owner() != owner {
            return Err(if input {
                CommandError::CommandInputRejected("input control is not authorized".into())
            } else {
                CommandError::CommandUnauthorized
            });
        }
        if shared.input_control(&operation)? {
            return Ok(());
        }
        let finished = matches!(*shared.phase.borrow(), CommandStatus::CommandFinished(_));
        if finished {
            if matches!(operation, CommandControl::CloseInput) && shared.cleanup_is_confirmed() {
                *shared.input.lock() = CommandInput::ClosedInput;
                return Ok(());
            }
            if matches!(operation, CommandControl::Cancel) {
                if shared.cleanup_is_confirmed() {
                    return Ok(());
                }
                let backend = shared.backend.lock().clone();
                if let Some(backend) = backend {
                    backend.control(id, operation).await?;
                }
                let _ = shared.cleanup(id).await;
                return Ok(());
            }
            return Err(if input {
                CommandError::CommandInputRejected("command has finished".into())
            } else {
                CommandError::CommandUnavailable("command has finished".into())
            });
        }
        let actor = self
            .entries
            .lock()
            .get(id)
            .map(|entry| entry.actor.clone())
            .ok_or_else(|| CommandError::CommandUnavailable("job retired".into()))?;
        let (reply, receive) = oneshot::channel();
        actor
            .cast(JobMessage::Control(operation, reply))
            .map_err(|error| CommandError::CommandUnavailable(error.to_string()))?;
        receive.await.map_err(|_| {
            CommandError::CommandUnavailable(
                "command control interrupted; inspect the existing job".into(),
            )
        })?
    }

    pub async fn output(
        &self,
        _caller: ActorRef,
        id: &str,
        bytes: usize,
    ) -> Result<CommandOutput, CommandError> {
        if bytes > 1024 * 1024 {
            return Err(CommandError::CommandInvalid(
                "read at most 1048576 output bytes per stream".into(),
            ));
        }
        let shared = self.shared(id)?;
        let Some(backend) = shared.backend.lock().clone() else {
            if let Some(page) = shared.unstarted_output() {
                return Ok(CommandOutput {
                    stdout: page.clone(),
                    stderr: page,
                });
            }
            return Err(shared.unavailable_output());
        };
        backend.output(id, bytes).await
    }

    pub async fn read(
        &self,
        _caller: ActorRef,
        id: &str,
        stream: CommandStream,
        position: CommandPosition,
    ) -> Result<CommandPage, CommandError> {
        if matches!(position, CommandPosition::OutputSlice(_, bytes) if !(1..=65536).contains(&bytes))
        {
            return Err(CommandError::CommandInvalid(
                "output slice size must be 1..65536 bytes".into(),
            ));
        }
        if matches!(position, CommandPosition::OutputOffset(n) | CommandPosition::OutputSlice(n, _) if n < 0)
        {
            return Err(CommandError::CommandInvalid(
                "output position must be nonnegative".into(),
            ));
        }
        let shared = self.shared(id)?;
        let Some(backend) = shared.backend.lock().clone() else {
            return shared
                .unstarted_output()
                .ok_or_else(|| shared.unavailable_output());
        };
        backend.read(id, stream, position).await
    }

    /// Read an observation without consuming explicit pages. The caller advances
    /// the display cursor only after attaching these pages to its response.
    pub(crate) async fn observation(
        &self,
        owner: ActorRef,
        id: &str,
    ) -> Result<Vec<(CommandStream, CommandPage)>, CommandError> {
        let shared = self.shared(id)?;
        let cursors = shared
            .displayed
            .lock()
            .get(&owner)
            .copied()
            .unwrap_or_default();
        let mut pages = Vec::new();
        for (stream, cursor) in [CommandStream::Stdout, CommandStream::Stderr]
            .into_iter()
            .zip(cursors)
        {
            let page = self
                .read(
                    owner,
                    id,
                    stream.clone(),
                    CommandPosition::OutputOffset(cursor),
                )
                .await?;
            let end = page.end;
            let available = page.available_end;
            if page.end > cursor || page.lost_bytes > 0 {
                pages.push((stream.clone(), page));
            }
            if end < available {
                let tail = self
                    .read(owner, id, stream.clone(), CommandPosition::OutputTail)
                    .await?;
                let tail = if tail.start < end {
                    self.read(
                        owner,
                        id,
                        stream.clone(),
                        CommandPosition::OutputOffset(end),
                    )
                    .await?
                } else {
                    tail
                };
                if tail.end > end {
                    pages.push((stream, tail));
                }
            }
        }
        Ok(pages)
    }

    pub(crate) fn mark_displayed(
        &self,
        owner: ActorRef,
        id: &str,
        pages: &[(CommandStream, CommandPage)],
    ) -> Result<(), CommandError> {
        let shared = self.shared(id)?;
        let mut displayed = shared.displayed.lock();
        let cursors = displayed.entry(owner).or_default();
        for (stream, page) in pages {
            let index = match stream {
                CommandStream::Stdout => 0,
                CommandStream::Stderr => 1,
            };
            cursors[index] = cursors[index].max(page.end);
        }
        Ok(())
    }

    pub(crate) fn connect(
        &self,
        _caller: ActorRef,
        observer: ActorRef,
        id: &str,
        sink: impl Fn(CommandResult) -> bool + Send + Sync + 'static,
    ) -> Result<CommandConnection, CommandError> {
        let shared = self.shared(id)?;
        *shared.observers.lock().entry(observer).or_default() += 1;
        let sink: Arc<CompletionSink> = Arc::new(sink);
        let mut sinks = shared.sinks.lock();
        if let CommandStatus::CommandFinished(result) = &*shared.phase.borrow() {
            sink(result.clone());
        } else {
            sinks.retain(|sink| sink.strong_count() > 0);
            sinks.push(Arc::downgrade(&sink));
        }
        drop(sinks);
        Ok(CommandConnection {
            _sink: sink,
            shared,
            observer,
        })
    }
}

struct JobActor;
struct JobArguments {
    id: String,
    spec: CommandSpec,
    shared: Arc<Shared>,
    backend: oneshot::Receiver<BackendResult>,
}
enum JobMessage {
    BackendReady(BackendResult),
    Finished,
    Control(CommandControl, oneshot::Sender<Result<(), CommandError>>),
    ControlFinished(
        oneshot::Sender<Result<(), CommandError>>,
        Result<(), CommandError>,
    ),
}
struct JobState {
    id: String,
    spec: Option<CommandSpec>,
    shared: Arc<Shared>,
    execution: tokio::task::JoinHandle<()>,
    controls: VecDeque<(CommandControl, oneshot::Sender<Result<(), CommandError>>)>,
    control: Option<tokio::task::JoinHandle<()>>,
}

fn unconfirmed(detail: String) -> CommandResult {
    CommandResult {
        outcome: CommandOutcome::CommandUnconfirmed(detail.clone()),
        cleanup: CommandCleanup::CommandCleanupUnknown(detail),
    }
}
impl JobState {
    fn next_control(&mut self, myself: &RactorRef<JobMessage>) {
        if self.control.is_some() {
            return;
        }
        let Some(backend) = self.shared.backend.lock().clone() else {
            return;
        };
        let Some((operation, reply)) = self.controls.pop_front() else {
            return;
        };
        let id = self.id.clone();
        let myself = myself.clone();
        let shared = self.shared.clone();
        self.control = Some(tokio::spawn(async move {
            let result = match shared.input_control(&operation) {
                Ok(true) => Ok(()),
                Err(error) => Err(error),
                Ok(false) => {
                    let close = matches!(
                        operation,
                        CommandControl::CloseInput | CommandControl::InputAndClose(_)
                    );
                    let result = match operation {
                        CommandControl::InputAndClose(text) => {
                            match backend.control(&id, CommandControl::Input(text)).await {
                                Err(error) => Err(error),
                                Ok(()) => backend
                                    .control(&id, CommandControl::CloseInput)
                                    .await
                                    .map_err(|error| {
                                        CommandError::CommandInputAcceptedCloseUnconfirmed(format!(
                                            "{error:?}"
                                        ))
                                    }),
                            }
                        }
                        operation => backend.control(&id, operation).await,
                    };
                    if close && result.is_ok() {
                        *shared.input.lock() = CommandInput::ClosedInput;
                    }
                    result
                }
            };
            // best-effort: the job actor may already have stopped (e.g. the
            // execution finished and retired it) before the control call
            // completed; there is no one left to deliver the result to.
            drop(myself.cast(JobMessage::ControlFinished(reply, result)));
        }));
    }
}
impl Actor for JobActor {
    type Msg = JobMessage;
    type State = JobState;
    type Arguments = JobArguments;

    async fn pre_start(
        &self,
        myself: RactorRef<Self::Msg>,
        args: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        let JobArguments {
            id,
            spec,
            shared,
            backend,
        } = args;
        let execution = tokio::spawn(async move {
            let backend = backend.await.unwrap_or_else(|_| {
                Err(CommandError::CommandUnavailable(
                    "native deployment owner unavailable".into(),
                ))
            });
            // best-effort: the job actor may have stopped while the backend
            // was resolving (cancellation, retirement); nothing to deliver to.
            drop(myself.cast(JobMessage::BackendReady(backend)));
        });
        Ok(JobState {
            id,
            spec: Some(spec),
            shared,
            execution,
            controls: VecDeque::new(),
            control: None,
        })
    }

    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            JobMessage::BackendReady(Ok(backend)) => {
                let backend = Arc::new(BoundedBackend(backend));
                *state.shared.backend.lock() = Some(backend.clone());
                state.shared.supplied.send_replace(true);
                #[expect(
                    clippy::expect_used,
                    reason = "BackendReady is sent once by the deployment receiver"
                )]
                let spec = state.spec.take().expect("backend supplied once");
                let id = state.id.clone();
                let shared = state.shared.clone();
                let execution_actor = myself.clone();
                state.execution = tokio::spawn(async move {
                    let result = backend.execute(&id, spec, shared.phase.clone()).await;
                    shared.complete(result);
                    // best-effort: the job actor may already be stopping
                    // (e.g. cancelled concurrently) and have no mailbox left.
                    drop(execution_actor.cast(JobMessage::Finished));
                });
                state.next_control(&myself);
            }
            JobMessage::BackendReady(Err(error)) => {
                state.shared.complete(CommandResult {
                    outcome: CommandOutcome::CommandFailed(format!("{error:?}")),
                    cleanup: CommandCleanup::CommandClean,
                });
                myself.stop(None);
            }
            JobMessage::Finished => myself.stop(None),
            JobMessage::ControlFinished(reply, result) => {
                state.control.take();
                // best-effort: the caller awaiting this control reply may
                // have already dropped its receiver (timed out, cancelled).
                drop(reply.send(result));
                state.next_control(&myself);
            }
            JobMessage::Control(operation, reply) => {
                let backend = state.shared.backend.lock().clone();
                if matches!(operation, CommandControl::Cancel) {
                    state.shared.phase.send_if_modified(|phase| {
                        if matches!(phase, CommandStatus::CommandFinished(_)) {
                            return false;
                        }
                        *phase = CommandStatus::CommandStopping;
                        true
                    });
                    if let Some(backend) = backend {
                        // Cancellation must bypass stdin backpressure. The backend
                        // accepts intent here; execution observes and settles it.
                        // `BoundedBackend::control` bounds and maps an unresponsive
                        // backend on its own.
                        let result = backend.control(&state.id, CommandControl::Cancel).await;
                        // best-effort: the caller awaiting this reply may
                        // have already dropped its receiver.
                        drop(reply.send(result));
                    } else {
                        state.execution.abort();
                        state.shared.complete(CommandResult {
                            outcome: CommandOutcome::CommandCancelled,
                            cleanup: CommandCleanup::CommandClean,
                        });
                        // best-effort: same as above.
                        drop(reply.send(Ok(())));
                        myself.stop(None);
                    }
                } else {
                    state.controls.push_back((operation, reply));
                    state.next_control(&myself);
                }
            }
        }
        Ok(())
    }

    async fn post_stop(
        &self,
        _myself: RactorRef<Self::Msg>,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        if let Some(control) = state.control.take() {
            control.abort();
        }
        if matches!(
            *state.shared.phase.borrow(),
            CommandStatus::CommandFinished(_)
        ) {
            return Ok(());
        }
        let backend = state.shared.backend.lock().clone();
        if let Some(backend) = backend {
            // best-effort: whether this lands or times out, the code below
            // force-aborts execution and marks the result unconfirmed either way.
            drop(
                tokio::time::timeout(BACKEND_CALL_TIMEOUT, async {
                    backend.control(&state.id, CommandControl::Cancel).await?;
                    (&mut state.execution)
                        .await
                        .map_err(|error| CommandError::CommandUnavailable(error.to_string()))
                })
                .await,
            );
            state.execution.abort();
            state.shared.complete(unconfirmed(
                "job owner retired before native cleanup was confirmed".into(),
            ));
        } else {
            state.execution.abort();
            state.shared.complete(CommandResult {
                outcome: CommandOutcome::CommandCancelled,
                cleanup: CommandCleanup::CommandClean,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod validation_tests {
    use super::*;

    #[tokio::test]
    async fn invocation_cleanup_observation_preserves_missing_job_refusal() {
        let jobs = CommandJobs::default();
        let caller = ActorRef::first(crate::ActorId(1));
        let observed = jobs
            .observe_invocation_cleanup(
                caller,
                "missing-job",
                Duration::from_millis(1),
                Duration::from_secs(1),
            )
            .await;
        assert!(matches!(
            observed,
            InvocationCommandCleanupObservation::AfterCancellation {
                cancellation: Err(CommandError::CommandJobNotFound),
                terminal: None,
            }
        ));
        assert!(jobs.entries.lock().is_empty());
    }

    #[test]
    fn finite_cleanup_wait_never_becomes_unbounded_or_negative() {
        let maximum = i64::MAX as u64;
        for (wait, expected) in [
            (Duration::ZERO, 0),
            (Duration::from_micros(999), 0),
            (Duration::from_millis(42), 42),
            (Duration::from_millis(maximum), i64::MAX),
            (Duration::from_millis(maximum + 1), i64::MAX),
            (Duration::from_millis(u64::MAX), i64::MAX),
            (Duration::MAX, i64::MAX),
        ] {
            assert_eq!(finite_wait_millis(wait), expected, "{wait:?}");
        }
    }

    #[test]
    fn invalid_command_names_the_rejected_field_without_echoing_values() {
        let valid = CommandSpec {
            argv: vec!["printf".into(), "".into()],
            directory: None,
            environment: vec![("EMPTY".into(), "".into())],
            memory: 256 * 1024 * 1024,
            input: CommandInput::ClosedInput,
            source_capture: CommandSourceCapture::NoCapture,
        };
        assert!(validate_spec(&valid).is_ok());
        let cases = [
            (
                CommandSpec {
                    argv: vec![],
                    ..valid.clone()
                },
                "argv is empty",
            ),
            (
                CommandSpec {
                    argv: vec!["".into()],
                    ..valid.clone()
                },
                "argv[0] is empty",
            ),
            (
                CommandSpec {
                    argv: vec!["printf".into(), "private\0value".into()],
                    ..valid.clone()
                },
                "argv[1] contains a NUL byte",
            ),
            (
                CommandSpec {
                    directory: Some("private\0path".into()),
                    ..valid.clone()
                },
                "working directory contains a NUL byte",
            ),
            (
                CommandSpec {
                    memory: 0,
                    ..valid.clone()
                },
                "memory limit must be greater than zero",
            ),
            (
                CommandSpec {
                    memory: -1,
                    ..valid.clone()
                },
                "memory limit must be greater than zero",
            ),
            (
                CommandSpec {
                    environment: vec![("".into(), "private".into())],
                    ..valid.clone()
                },
                "environment[0] has an empty variable name",
            ),
            (
                CommandSpec {
                    environment: vec![("private=name".into(), "private".into())],
                    ..valid.clone()
                },
                "environment[0] variable name contains '='",
            ),
            (
                CommandSpec {
                    environment: vec![("private\0name".into(), "private".into())],
                    ..valid.clone()
                },
                "environment[0] variable name contains a NUL byte",
            ),
            (
                CommandSpec {
                    environment: vec![("KEY".into(), "private\0value".into())],
                    ..valid
                },
                "environment[0] value contains a NUL byte",
            ),
        ];
        for (spec, expected) in cases {
            let CommandError::CommandInvalid(detail) = validate_spec(&spec).unwrap_err() else {
                panic!("expected an invalid command");
            };
            assert!(detail.starts_with(expected), "{detail}");
            assert!(
                !detail.contains("private"),
                "diagnostics must not echo command data"
            );
        }
    }
}

#[cfg(test)]
mod bounded_backend_tests {
    use super::*;
    use crate::ActorId;

    /// Every method but `execute` never resolves; `cleanup` is the one this
    /// test exercises, standing in for any backend that stops responding.
    struct HangingBackend;

    impl CommandBackend for HangingBackend {
        fn execute<'a>(
            &'a self,
            _id: &'a str,
            _spec: CommandSpec,
            _phase: watch::Sender<CommandStatus>,
        ) -> BoxFuture<'a, CommandResult> {
            Box::pin(std::future::pending())
        }
        fn control<'a>(
            &'a self,
            _id: &'a str,
            _operation: CommandControl,
        ) -> BoxFuture<'a, Result<(), CommandError>> {
            Box::pin(std::future::pending())
        }
        fn output<'a>(
            &'a self,
            _id: &'a str,
            _bytes: usize,
        ) -> BoxFuture<'a, Result<CommandOutput, CommandError>> {
            Box::pin(std::future::pending())
        }
        fn read<'a>(
            &'a self,
            _id: &'a str,
            _stream: CommandStream,
            _position: CommandPosition,
        ) -> BoxFuture<'a, Result<CommandPage, CommandError>> {
            Box::pin(std::future::pending())
        }
        fn cleanup<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, CommandCleanup> {
            Box::pin(std::future::pending())
        }
    }

    fn finished_shared_with_hanging_backend() -> Shared {
        test_shared(
            CommandStatus::CommandFinished(CommandResult {
                outcome: CommandOutcome::CommandExited(0),
                cleanup: CommandCleanup::CommandRetained,
            }),
            Some(Arc::new(HangingBackend)),
        )
    }

    fn test_shared(status: CommandStatus, backend: Option<Arc<dyn CommandBackend>>) -> Shared {
        Shared {
            cleanup_owner: Mutex::new(ResourceCleanupOwner::Actor),
            owner: ActorRef::first(ActorId(1)),
            phase: watch::channel(status).0,
            backend: Mutex::new(backend.map(|backend| Arc::new(BoundedBackend(backend)))),
            input: Mutex::new(CommandInput::ClosedInput),
            sinks: Mutex::new(Vec::new()),
            observers: Mutex::new(Default::default()),
            displayed: Mutex::new(Default::default()),
            command: vec!["true".into()],
            source_probe: Mutex::new(None),
            settlement: Mutex::new(None),
            owner_notice_armed: std::sync::atomic::AtomicBool::new(false),
            completion: Mutex::new(None),
            supplied: watch::channel(false).0,
        }
    }

    #[test]
    fn no_backend_terminal_output_is_permanently_unavailable_not_pending() {
        let shared = test_shared(CommandStatus::CommandStarting, None);
        assert_eq!(
            shared.unavailable_output(),
            CommandError::CommandOutputPending
        );
        shared.complete(CommandResult {
            outcome: CommandOutcome::CommandUnconfirmed("deployment owner lost".into()),
            cleanup: CommandCleanup::CommandRetained,
        });
        assert!(matches!(
            shared.unavailable_output(),
            CommandError::CommandStreamsUnavailable(_)
        ));
        assert!(
            shared.unstarted_output().is_none(),
            "uncertain start cannot fabricate empty EOF"
        );
    }

    struct RetirementBackend {
        started: tokio::sync::Semaphore,
        finished: watch::Sender<bool>,
        cleanup: watch::Sender<CommandCleanup>,
        cancellations: std::sync::atomic::AtomicUsize,
        probes: std::sync::atomic::AtomicUsize,
        queued_probes: Mutex<VecDeque<CleanupProbe>>,
    }

    struct CleanupProbe {
        entered: oneshot::Sender<()>,
        answer: oneshot::Receiver<CommandCleanup>,
    }

    impl RetirementBackend {
        fn new(cleanup: CommandCleanup) -> Arc<Self> {
            Arc::new(Self {
                started: tokio::sync::Semaphore::new(0),
                finished: watch::channel(false).0,
                cleanup: watch::channel(cleanup).0,
                cancellations: 0.into(),
                probes: 0.into(),
                queued_probes: Mutex::new(VecDeque::new()),
            })
        }

        fn cancellations(&self) -> usize {
            self.cancellations.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn probes(&self) -> usize {
            self.probes.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn queue_probe(&self) -> (oneshot::Receiver<()>, oneshot::Sender<CommandCleanup>) {
            let (entered, arrival) = oneshot::channel();
            let (answer, response) = oneshot::channel();
            self.queued_probes.lock().push_back(CleanupProbe {
                entered,
                answer: response,
            });
            (arrival, answer)
        }
    }

    impl CommandBackend for RetirementBackend {
        fn execute<'a>(
            &'a self,
            _id: &'a str,
            _spec: CommandSpec,
            _phase: watch::Sender<CommandStatus>,
        ) -> BoxFuture<'a, CommandResult> {
            Box::pin(async move {
                let mut finished = self.finished.subscribe();
                self.started.add_permits(1);
                while !*finished.borrow_and_update() {
                    finished.changed().await.unwrap();
                }
                CommandResult {
                    outcome: CommandOutcome::CommandExited(0),
                    cleanup: self.cleanup.borrow().clone(),
                }
            })
        }

        fn control<'a>(
            &'a self,
            _id: &'a str,
            operation: CommandControl,
        ) -> BoxFuture<'a, Result<(), CommandError>> {
            Box::pin(async move {
                assert!(matches!(operation, CommandControl::Cancel));
                self.cancellations
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.finished.send_replace(true);
                Ok(())
            })
        }

        fn cleanup<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, CommandCleanup> {
            Box::pin(async move {
                self.probes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let probe = self.queued_probes.lock().pop_front();
                if let Some(probe) = probe {
                    probe.entered.send(()).unwrap();
                    return probe.answer.await.unwrap();
                }
                self.cleanup.borrow().clone()
            })
        }

        fn output<'a>(
            &'a self,
            _id: &'a str,
            _bytes: usize,
        ) -> BoxFuture<'a, Result<CommandOutput, CommandError>> {
            Box::pin(std::future::pending())
        }

        fn read<'a>(
            &'a self,
            _id: &'a str,
            _stream: CommandStream,
            _position: CommandPosition,
        ) -> BoxFuture<'a, Result<CommandPage, CommandError>> {
            Box::pin(std::future::pending())
        }
    }

    async fn spawn_retirement_job(
        shared: Arc<Shared>,
        backend: oneshot::Receiver<BackendResult>,
    ) -> (RactorRef<JobMessage>, ractor::concurrency::JoinHandle<()>) {
        Actor::spawn(
            None,
            JobActor,
            JobArguments {
                id: "retirement-job".into(),
                spec: CommandSpec {
                    argv: vec!["true".into()],
                    directory: None,
                    environment: Vec::new(),
                    memory: 256 * 1024 * 1024,
                    input: CommandInput::ClosedInput,
                    source_capture: CommandSourceCapture::NoCapture,
                },
                shared,
                backend,
            },
        )
        .await
        .unwrap()
    }

    async fn admitted_retirement_job(
        backend: Arc<RetirementBackend>,
    ) -> (
        Arc<Shared>,
        RactorRef<JobMessage>,
        ractor::concurrency::JoinHandle<()>,
    ) {
        let shared = Arc::new(test_shared(CommandStatus::CommandQueued, None));
        let (supply, receive) = oneshot::channel();
        let (actor, task) = spawn_retirement_job(shared.clone(), receive).await;
        assert!(supply.send(Ok(backend.clone())).is_ok());
        tokio::time::timeout(Duration::from_secs(5), backend.started.acquire())
            .await
            .expect("execution is admitted before retirement")
            .unwrap()
            .forget();
        assert_eq!(backend.cancellations(), 0);
        (shared, actor, task)
    }

    #[tokio::test]
    async fn resource_retirement_does_not_recancel_confirmed_job() {
        let backend = RetirementBackend::new(CommandCleanup::CommandClean);
        let (shared, actor, task) = admitted_retirement_job(backend.clone()).await;
        actor.stop(None);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("job retirement completes")
            .unwrap();
        assert!(shared.cleanup_is_confirmed());
        assert_eq!(backend.cancellations(), 1, "post_stop cancels execution");
        for mode in [
            crate::local_actor::ResourceCleanup::Observe,
            crate::local_actor::ResourceCleanup::Retire,
            crate::local_actor::ResourceCleanup::Retire,
        ] {
            assert_eq!(
                shared.resource_cleanup("retirement-job", mode).await,
                crate::CleanupComponentOutcome::Confirmed
            );
        }
        assert_eq!(
            backend.cancellations(),
            1,
            "confirmed retirement sends no further cancellation"
        );
        assert_eq!(
            backend.probes(),
            0,
            "the completed execution supplied cleanup proof"
        );
    }

    async fn completed_invocation_job() -> (CommandJobs, Arc<RetirementBackend>, CommandCompletion)
    {
        let backend = RetirementBackend::new(CommandCleanup::CommandRetained);
        let (shared, actor, task) = admitted_retirement_job(backend.clone()).await;
        backend.finished.send_replace(true);
        task.await.unwrap();
        let CommandStatus::CommandFinished(result) = shared.phase.borrow().clone() else {
            panic!("the job must already be terminal");
        };
        let completion = CommandCompletion {
            job: "retirement-job".into(),
            command: shared.command.clone(),
            source: None,
            result,
        };
        let jobs = CommandJobs::default();
        jobs.entries
            .lock()
            .insert(completion.job.clone(), Entry { actor, shared });
        jobs.record_completion(&completion.job, completion.clone())
            .unwrap();
        (jobs, backend, completion)
    }

    #[tokio::test(start_paused = true)]
    async fn invocation_cleanup_waits_for_descendants_after_command_completion() {
        let (jobs, backend, completion) = completed_invocation_job().await;
        let id = &completion.job;
        let owner = jobs.owner(id).unwrap();
        let (entry, reply) = backend.queue_probe();
        reply.send(CommandCleanup::CommandRetained).unwrap();
        let (cancelled, reply) = backend.queue_probe();
        reply.send(CommandCleanup::CommandRetained).unwrap();
        backend.cleanup.send_replace(CommandCleanup::CommandClean);

        let start = tokio::time::Instant::now();
        let observed = jobs
            .observe_invocation_cleanup(owner, id, Duration::from_secs(1), Duration::from_secs(2))
            .await;

        assert!(matches!(
            observed,
            InvocationCommandCleanupObservation::AfterCancellation {
                cancellation: Ok(()),
                terminal: Some(CommandResult {
                    outcome: CommandOutcome::CommandExited(0),
                    cleanup: CommandCleanup::CommandClean,
                }),
            }
        ));
        assert!(start.elapsed() > Duration::ZERO && start.elapsed() < Duration::from_secs(1));
        entry.await.unwrap();
        cancelled.await.unwrap();
        assert_eq!(backend.probes(), 3);
        assert_eq!(backend.cancellations(), 1);
        assert_eq!(jobs.completion(id).unwrap(), Some(completion));
    }

    #[tokio::test(start_paused = true)]
    async fn invocation_cleanup_bounds_retained_descendants_and_preserves_unknowns() {
        for answer in [
            CommandCleanup::CommandRetained,
            CommandCleanup::CommandCleanupUnknown("resource owner unavailable".into()),
        ] {
            let (jobs, backend, completion) = completed_invocation_job().await;
            let id = &completion.job;
            let owner = jobs.owner(id).unwrap();
            backend.cleanup.send_replace(answer.clone());
            let terminal_wait = Duration::from_millis(250);
            let start = tokio::time::Instant::now();
            let observed = jobs
                .observe_invocation_cleanup(owner, id, terminal_wait, Duration::from_secs(2))
                .await;
            let InvocationCommandCleanupObservation::AfterCancellation {
                cancellation: Ok(()),
                terminal: Some(result),
            } = observed
            else {
                panic!("keep the command result and the cancellation acknowledgement");
            };
            assert_eq!(result.outcome, completion.result.outcome);
            assert_eq!(backend.cancellations(), 1);
            if answer == CommandCleanup::CommandRetained {
                assert_eq!(start.elapsed(), terminal_wait);
                assert!(backend.probes() > 2);
                assert_ne!(result.cleanup, CommandCleanup::CommandClean);
            } else {
                assert_eq!(start.elapsed(), Duration::ZERO);
                assert_eq!(backend.probes(), 2);
                assert_eq!(result.cleanup, answer);
            }
            assert_eq!(jobs.completion(id).unwrap(), Some(completion));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn invocation_cleanup_never_probes_for_foreign_callers_or_delays_normal_control() {
        let (jobs, backend, completion) = completed_invocation_job().await;
        let id = &completion.job;
        let owner = jobs.owner(id).unwrap();
        let foreign = ActorRef::first(ActorId(owner.id.0 + 1));
        let start = tokio::time::Instant::now();
        let observed = jobs
            .observe_invocation_cleanup(foreign, id, Duration::from_secs(1), Duration::from_secs(2))
            .await;
        assert!(matches!(
            observed,
            InvocationCommandCleanupObservation::AfterCancellation {
                cancellation: Err(CommandError::CommandUnauthorized),
                terminal: Some(result),
            } if result == completion.result
        ));
        assert_eq!(backend.cancellations(), 0);
        assert_eq!(backend.probes(), 0);

        jobs.control(owner, id, CommandControl::Cancel)
            .await
            .unwrap();
        assert_eq!(backend.cancellations(), 1);
        assert_eq!(backend.probes(), 1);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn one_retirement_waits_for_descendants_after_cancellation() {
        let backend = RetirementBackend::new(CommandCleanup::CommandRetained);
        let (shared, actor, task) = admitted_retirement_job(backend.clone()).await;
        actor.stop(None);
        task.await.unwrap();
        assert_eq!(backend.cancellations(), 1, "post_stop cancelled the job");
        assert!(!shared.cleanup_is_confirmed());

        // The owner observes a populated allocation immediately after cancellation.
        // Only a subsequent probe of the same job can confirm its release.
        let (entered, answer) = backend.queue_probe();
        let start = tokio::time::Instant::now();
        let (outcome, ()) = tokio::join!(
            shared.resource_cleanup("retirement-job", ResourceCleanup::Retire),
            async {
                entered.await.unwrap();
                backend.cleanup.send_replace(CommandCleanup::CommandClean);
                answer.send(CommandCleanup::CommandRetained).unwrap();
            }
        );
        assert_eq!(outcome, crate::CleanupComponentOutcome::Confirmed);
        assert!(start.elapsed() > Duration::ZERO && start.elapsed() < BACKEND_CALL_TIMEOUT);
        assert!(shared.cleanup_is_confirmed());
        assert_eq!(backend.probes(), 2);
        assert_eq!(
            backend.cancellations(),
            2,
            "only one cancel during retirement"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn resource_retirement_shares_one_deadline_for_cancel_and_cleanup() {
        let shared = finished_shared_with_hanging_backend();
        let start = tokio::time::Instant::now();
        assert!(matches!(
            shared
                .resource_cleanup("retirement-job", ResourceCleanup::Retire)
                .await,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert_eq!(start.elapsed(), BACKEND_CALL_TIMEOUT);
        assert!(!shared.cleanup_is_confirmed());
    }

    #[tokio::test(start_paused = true)]
    async fn resource_retirement_retries_unclean_jobs_until_cleanup_is_confirmed() {
        use crate::local_actor::ResourceCleanup::{Observe, Retire};
        for cleanup in [
            CommandCleanup::CommandRetained,
            CommandCleanup::CommandCleanupUnknown("external cleanup unknown".into()),
        ] {
            for owner_stops in [false, true] {
                let backend = RetirementBackend::new(cleanup.clone());
                let (shared, actor, task) = admitted_retirement_job(backend.clone()).await;
                if owner_stops {
                    actor.stop(None);
                } else {
                    backend.finished.send_replace(true);
                }
                tokio::time::timeout(Duration::from_secs(5), task)
                    .await
                    .expect("the real job stops before its cleanup callback")
                    .unwrap();
                let initial_cancellations = usize::from(owner_stops);
                assert_eq!(backend.cancellations(), initial_cancellations);
                assert!(!shared.cleanup_is_confirmed());
                let start = tokio::time::Instant::now();
                assert!(matches!(
                    shared.resource_cleanup("retirement-job", Observe).await,
                    crate::CleanupComponentOutcome::Unconfirmed(_)
                ));
                assert_eq!(start.elapsed(), Duration::ZERO);
                assert_eq!(backend.probes(), 1, "observation probes only once");
                assert_eq!(
                    backend.cancellations(),
                    initial_cancellations,
                    "observation does not cancel"
                );
                assert!(matches!(
                    shared.resource_cleanup("retirement-job", Retire).await,
                    crate::CleanupComponentOutcome::Unconfirmed(_)
                ));
                assert_eq!(
                    backend.cancellations(),
                    initial_cancellations + 1,
                    "unclean descendants receive cancellation"
                );
                let probes = backend.probes();
                if cleanup == CommandCleanup::CommandRetained {
                    assert_eq!(start.elapsed(), BACKEND_CALL_TIMEOUT);
                    assert!(probes > 2, "retained descendants get another observation");
                } else {
                    assert_eq!(start.elapsed(), Duration::ZERO);
                    assert_eq!(probes, 2, "unknown cleanup fails without polling");
                }
                assert!(!shared.cleanup_is_confirmed());
                backend.cleanup.send_replace(CommandCleanup::CommandClean);
                assert_eq!(
                    shared.resource_cleanup("retirement-job", Retire).await,
                    crate::CleanupComponentOutcome::Confirmed
                );
                assert_eq!(backend.cancellations(), initial_cancellations + 2);
                assert_eq!(
                    backend.probes(),
                    probes + 1,
                    "the external owner must confirm cleanup"
                );
                for mode in [Retire, Observe] {
                    assert_eq!(
                        shared.resource_cleanup("retirement-job", mode).await,
                        crate::CleanupComponentOutcome::Confirmed
                    );
                }
                assert_eq!(backend.cancellations(), initial_cancellations + 2);
                assert_eq!(backend.probes(), probes + 1);
            }
        }
    }

    #[tokio::test]
    async fn resource_retirement_confirms_never_started_jobs() {
        for refused in [false, true] {
            let shared = Arc::new(test_shared(CommandStatus::CommandQueued, None));
            let (supply, receive) = oneshot::channel();
            let (actor, task) = spawn_retirement_job(shared.clone(), receive).await;
            if refused {
                assert!(supply
                    .send(Err(CommandError::CommandUnavailable(
                        "backend refused".into()
                    )))
                    .is_ok());
            } else {
                actor.stop(None);
            }
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .expect("a job with no execution retires")
                .unwrap();
            let CommandStatus::CommandFinished(result) = shared.phase.borrow().clone() else {
                panic!("the real job owner must publish its terminal result");
            };
            assert_eq!(result.cleanup, CommandCleanup::CommandClean);
            if refused {
                assert!(matches!(result.outcome, CommandOutcome::CommandFailed(_)));
            } else {
                assert_eq!(result.outcome, CommandOutcome::CommandCancelled);
            }
            assert!(shared.backend.lock().is_none());
            assert_eq!(
                shared
                    .resource_cleanup(
                        "retirement-job",
                        crate::local_actor::ResourceCleanup::Retire
                    )
                    .await,
                crate::CleanupComponentOutcome::Confirmed
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_cleanup_probes_preserve_confirmation_in_both_completion_orders() {
        use crate::CleanupComponentOutcome::{Confirmed, Unconfirmed};
        for unclean in [
            Some(CommandCleanup::CommandRetained),
            Some(CommandCleanup::CommandCleanupUnknown(
                "external cleanup unknown".into(),
            )),
            None,
        ] {
            for confirm_first in [false, true] {
                let backend = RetirementBackend::new(CommandCleanup::CommandRetained);
                let shared = Arc::new(test_shared(
                    CommandStatus::CommandFinished(CommandResult {
                        outcome: CommandOutcome::CommandExited(0),
                        cleanup: CommandCleanup::CommandRetained,
                    }),
                    Some(backend.clone()),
                ));
                let (unclean_entered, unclean_answer) = backend.queue_probe();
                let unclean_probe = tokio::spawn({
                    let shared = shared.clone();
                    async move {
                        shared
                            .resource_cleanup(
                                "race-job",
                                crate::local_actor::ResourceCleanup::Observe,
                            )
                            .await
                    }
                });
                unclean_entered.await.unwrap();
                // Distinct deadlines let the first probe time out while the
                // second remains admitted and can still confirm cleanup.
                tokio::time::advance(Duration::from_secs(1)).await;
                let (clean_entered, clean_answer) = backend.queue_probe();
                let clean_probe = tokio::spawn({
                    let shared = shared.clone();
                    async move { shared.status(shared.owner(), "race-job").await }
                });
                clean_entered.await.unwrap();
                assert_eq!(backend.probes(), 2, "both real owner probes are in flight");
                if confirm_first {
                    clean_answer.send(CommandCleanup::CommandClean).unwrap();
                    assert!(
                        matches!(clean_probe.await.unwrap(), CommandStatus::CommandFinished(result) if result.cleanup == CommandCleanup::CommandClean)
                    );
                    if let Some(unclean) = unclean.clone() {
                        unclean_answer.send(unclean).unwrap();
                    }
                    assert_eq!(
                        unclean_probe.await.unwrap(),
                        Confirmed,
                        "a late unclean answer or timeout cannot weaken returned evidence"
                    );
                } else {
                    if let Some(unclean) = unclean.clone() {
                        unclean_answer.send(unclean).unwrap();
                    }
                    assert!(matches!(unclean_probe.await.unwrap(), Unconfirmed(_)));
                    assert!(
                        !shared.cleanup_is_confirmed(),
                        "uncertainty before confirmation remains visible"
                    );
                    clean_answer.send(CommandCleanup::CommandClean).unwrap();
                    assert!(
                        matches!(clean_probe.await.unwrap(), CommandStatus::CommandFinished(result) if result.cleanup == CommandCleanup::CommandClean)
                    );
                }
                assert!(
                    shared.cleanup_is_confirmed(),
                    "confirmation is absorbing in stored state"
                );
                assert_eq!(
                    shared
                        .resource_cleanup("race-job", crate::local_actor::ResourceCleanup::Observe)
                        .await,
                    Confirmed
                );
                assert_eq!(
                    backend.probes(),
                    2,
                    "retained proof avoids another backend probe"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unconfirmed_cleanup_probes_remain_retryable_before_confirmation() {
        for unclean in [
            Some(CommandCleanup::CommandRetained),
            Some(CommandCleanup::CommandCleanupUnknown(
                "external cleanup unknown".into(),
            )),
            None,
        ] {
            let backend = RetirementBackend::new(CommandCleanup::CommandRetained);
            let shared = Arc::new(test_shared(
                CommandStatus::CommandFinished(CommandResult {
                    outcome: CommandOutcome::CommandExited(0),
                    cleanup: CommandCleanup::CommandRetained,
                }),
                Some(backend.clone()),
            ));
            let (entered, answer) = backend.queue_probe();
            let probe = tokio::spawn({
                let shared = shared.clone();
                async move { shared.cleanup("retry-job").await }
            });
            entered.await.unwrap();
            if let Some(unclean) = unclean.clone() {
                answer.send(unclean).unwrap();
            }
            assert_ne!(probe.await.unwrap(), CommandCleanup::CommandClean);
            let CommandStatus::CommandFinished(result) = shared.phase.borrow().clone() else {
                panic!("cleanup probing preserves the terminal job");
            };
            assert_eq!(
                result.cleanup,
                unclean.unwrap_or(CommandCleanup::CommandRetained),
                "a timeout leaves stored state untouched"
            );
            backend.cleanup.send_replace(CommandCleanup::CommandClean);
            assert_eq!(
                shared.cleanup("retry-job").await,
                CommandCleanup::CommandClean
            );
            assert!(shared.cleanup_is_confirmed());
            assert_eq!(
                backend.probes(),
                2,
                "unconfirmed evidence permits a fresh probe"
            );
        }
    }

    /// `Shared::cleanup` is reached from `status`, the retire cleanup closure,
    /// and cancellation of a finished job. Each backend probe is bounded even
    /// when the command-settlement worker overlaps an actor-owned observation.
    /// An unresolved backend returns uncertainty within `BACKEND_CALL_TIMEOUT`.
    #[tokio::test(start_paused = true)]
    async fn shared_cleanup_is_bounded_when_the_backend_never_confirms() {
        let shared = finished_shared_with_hanging_backend();
        let started = tokio::time::Instant::now();
        let cleanup = shared.cleanup("job-under-test").await;
        assert!(
            matches!(cleanup, CommandCleanup::CommandCleanupUnknown(_)),
            "{cleanup:?}"
        );
        assert_eq!(
            started.elapsed(),
            BACKEND_CALL_TIMEOUT,
            "a paused clock should advance exactly to the bound, not hang past it"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn foreign_status_does_not_probe_backend_cleanup() {
        let shared = finished_shared_with_hanging_backend();
        let foreign = ActorRef::first(ActorId(2));
        let started = tokio::time::Instant::now();

        let status = shared.status(foreign, "job-under-test").await;

        assert!(matches!(status, CommandStatus::CommandFinished(_)));
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(matches!(
            &*shared.phase.borrow(),
            CommandStatus::CommandFinished(CommandResult {
                cleanup: CommandCleanup::CommandRetained,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn owner_status_still_probes_backend_cleanup() {
        let shared = finished_shared_with_hanging_backend();
        let started = tokio::time::Instant::now();

        let status = shared.status(shared.owner(), "job-under-test").await;

        assert!(matches!(status, CommandStatus::CommandFinished(_)));
        assert_eq!(started.elapsed(), BACKEND_CALL_TIMEOUT);
    }
}
