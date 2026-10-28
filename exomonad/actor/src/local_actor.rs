//! Canonical Ractor wrapper for Tidepool actor behavior.

use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::FutureExt;
use ractor::{Actor, ActorProcessingErr, ActorRef as RactorRef, SupervisionEvent};
use tracing::Instrument;

use crate::{
    ActorExitKind, ActorRef, ActorTerminal, ExternalApplicationFailure, ExternalFailureDisposition,
    KernelCallFailure, KernelInvocationFailure, KernelMessage, LocalActorRef, MailboxValue,
    RetainedActorExit,
};
use tidepool_runtime::session::WorkbenchResponse;

pub(crate) mod run_control;
pub use run_control::{DirectoryError, RunControlClient as LocalActorDirectory};
mod workbench_step;
pub use workbench_step::{
    ActorAbandonGuard, ActorAdvance, OwnedActorCompletion, OwnedActorTask,
    OwnedWorkbenchCompletion, OwnedWorkbenchTask, WorkbenchAbandonGuard, WorkbenchAdvance,
    WorkbenchDispatch,
};

use workbench_step::ActorTaskExecution;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct KernelBehaviorError {
    pub detail: String,
    pub diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
}

impl KernelBehaviorError {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            diagnostic: None,
        }
    }

    pub(crate) fn with_diagnostic(
        detail: String,
        diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
    ) -> Self {
        Self {
            detail,
            diagnostic: crate::termination::retain_failure_diagnostic(diagnostic),
        }
    }

    fn context(mut self, detail: String) -> Self {
        self.detail = detail;
        self
    }
}

impl From<String> for KernelBehaviorError {
    fn from(detail: String) -> Self {
        Self::new(detail)
    }
}

impl From<&str> for KernelBehaviorError {
    fn from(detail: &str) -> Self {
        Self::new(detail)
    }
}

impl From<crate::ResidentActorWorkbenchError> for KernelBehaviorError {
    fn from(error: crate::ResidentActorWorkbenchError) -> Self {
        error.into_kernel_behavior_error()
    }
}

impl From<KernelInvocationFailure> for KernelBehaviorError {
    fn from(error: KernelInvocationFailure) -> Self {
        error.into_behavior_error()
    }
}

/// One shutdown budget computed once by `finish_actor` and threaded to every
/// component that can otherwise wait unbounded for a busy or hung resource:
/// hook admission and resource-scope/placement checkout race this deadline, and
/// supervised children receive `deadline - SHUTDOWN_CHILD_MARGIN` so a
/// child's own budget always expires before the parent's, and it can report
/// its own `Unconfirmed` outcome instead of being killed by W3.
pub(crate) const SHUTDOWN_BUDGET: Duration = Duration::from_secs(30);
const SHUTDOWN_CHILD_MARGIN: Duration = Duration::from_secs(5);

/// Who is publishing an actor's terminal result.
///
/// [`publish_exit`] is the only caller of [`RetainedActorExit::publish`]
/// outside `termination`'s own tests, so every write to an actor's exit
/// declares which of the two writers it is.
pub(crate) enum ExitAuthority<'a> {
    /// The actor's own `finish_actor`: an ordinary stop (W1) or a
    /// replacement fence (W2). Carries the children snapshot taken after
    /// child admission closed. A failed final observation stays distinct
    /// from an observed empty inventory in the retained cleanup evidence.
    Own {
        children: Result<&'a [LocalActorRef], &'a run_control::DirectoryError>,
    },
    /// The direct supervisor publishes on behalf of a child whose task is
    /// gone or was killed (W3, W4). This publication issues no cleanup
    /// evidence; the child's task owner may separately retain uncertainty.
    SupervisorForced,
    /// The actor lost the task that owned its behavior. It can report failed
    /// execution and unconfirmed cleanup, but cannot run behavior shutdown.
    OwnerLostExecution,
}

/// What `finish_actor` is settling: an ordinary stop, or a replacement
/// fence handing this actor's identity and owned handles to a successor.
enum Disposition {
    Stop(ActorTerminal),
    Replaced {
        successor: crate::ActorRef,
        summary: String,
    },
}

#[derive(Debug, Clone)]
pub struct ChildExitNotice {
    pub owner: ActorRef,
    pub child: LocalActorRef,
    pub terminal: ActorTerminal,
}

/// Result of one complete logical behavior operation.
///
/// `Stop` carries the ordinary operation result as well as the immutable
/// actor terminal record. The wrapper can therefore settle a caller or tool
/// host before stopping. `ContinueLater` is the one explicit scheduler handoff:
/// settle first, then resume actor-owned work through the same mailbox.
#[derive(Debug)]
pub enum KernelStep<T> {
    Continue(T),
    /// Settle the current caller, then resume actor-owned work from a fresh
    /// mailbox turn. Interactive sessions use this when the model returns a
    /// live Haskell action.
    ContinueLater(T),
    Stop {
        output: T,
        terminal: ActorTerminal,
    },
}

impl<T> KernelStep<T> {
    fn into_parts(self) -> (T, Option<ActorTerminal>, bool) {
        match self {
            Self::Continue(output) => (output, None, false),
            Self::ContinueLater(output) => (output, None, true),
            Self::Stop { output, terminal } => (output, Some(terminal), false),
        }
    }
}

#[derive(Clone)]
pub struct KernelContext {
    identity: ActorRef,
    terminal: RetainedActorExit,
    spawn_ownership: SpawnOwnership,
    myself: RactorRef<KernelMessage>,
    lifecycle: crate::kernel::LifecycleHandle,
    directory: LocalActorDirectory,
}

#[derive(Clone)]
pub(crate) struct ResourceChild {
    cell: ractor::ActorCell,
    cleanup: Arc<
        dyn Fn(ResourceCleanup) -> BoxFuture<'static, crate::CleanupComponentOutcome> + Send + Sync,
    >,
}

#[derive(Clone, Copy)]
pub(crate) enum ResourceCleanup {
    Observe,
    Retire,
}

/// Process-wide issuer for freshly reserved logical actor identities.
///
/// Every [`LocalActorDirectory`] in the process draws new IDs from this one
/// counter, so two `ResidentForest`s spawned in the same process never mint
/// colliding `ActorRef`s for unrelated actors. A *recovered* actor's ID is
/// never drawn from here: it is restored verbatim from that forest's own
/// recovery journal (`claim_exact`/`spawn_local_actor_in_directory_with_identity`)
/// and only fenced against this counter's future output.
static NEXT_ACTOR_ID: AtomicU64 = AtomicU64::new(1);

/// A recovered forest restores historical IDs without drawing them from
/// [`NEXT_ACTOR_ID`]; moving the issuer past each one keeps every later
/// fresh reservation, in any forest, from minting a recovered ID.
fn advance_actor_ids_past(actor: crate::ActorId) {
    NEXT_ACTOR_ID.fetch_max(actor.0.saturating_add(1), Ordering::Relaxed);
}

/// Ownership issued before Ractor runs `pre_start`; live supervision may not yet
/// be linked and remains independently queryable after replacement transfers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpawnOwnership {
    Independent,
    Supervised(ActorRef),
}

impl SpawnOwnership {
    pub(crate) fn is_independent(self) -> bool {
        matches!(self, Self::Independent)
    }
}

/// A sealed membership snapshot must issue cancellation before root cleanup.
pub(crate) struct SealedActorMembership {
    actors: Vec<(LocalActorRef, SpawnOwnership)>,
}

pub(crate) struct ForestRetirementBatch {
    _fence: crate::kernel::RetirementBatch,
    roots: Vec<LocalActorRef>,
}

impl SealedActorMembership {
    pub(crate) async fn cancel_all(self, terminal: ActorTerminal) -> ForestRetirementBatch {
        let roots = self
            .actors
            .iter()
            .filter(|(_, ownership)| ownership.is_independent())
            .map(|(actor, _)| actor.clone())
            .collect();
        let fence = crate::kernel::RetirementBatch::issue(
            self.actors
                .into_iter()
                .map(|(actor, _)| (actor, terminal.clone()))
                .collect(),
        )
        .await;
        ForestRetirementBatch {
            _fence: fence,
            roots,
        }
    }
}

impl ForestRetirementBatch {
    pub(crate) fn into_roots(self) -> Vec<LocalActorRef> {
        self.roots
    }
}

#[derive(Default)]
struct DirectoryIdentities {
    runtime: HashMap<ractor::ActorId, ActorRef>,
    fenced: std::collections::HashSet<crate::ActorId>,
    claimed: HashMap<crate::ActorId, ActorRef>,
}

struct DirectoryEntry {
    actor: LocalActorRef,
    authority: Option<run_control::ActorAuthority>,
    spawn_ownership: SpawnOwnership,
    // Retaining an exit must not keep its execution context (and thus this
    // directory) alive. Ractor's actor state owns the strong context reference.
    context: std::sync::Weak<KernelContext>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LifetimeTransferError {
    Closed,
    Unauthorized,
    Unavailable,
}

impl KernelContext {
    pub(crate) async fn publish_initial_actor_generation(
        &self,
        preparation: crate::resident_workbench::ActorGenerationRetirementPreparation,
    ) -> Result<
        Arc<crate::resident_workbench::ActorGeneration>,
        run_control::InitialGenerationPublicationError,
    > {
        self.directory
            .publish_initial_generation(preparation, self.lifecycle.clone())
            .await
    }

    pub(crate) async fn creation_descendant(
        &self,
        owner: ActorRef,
        target: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory.creation_descendant(owner, target).await
    }

    pub(crate) async fn authorize_control(
        &self,
        target: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory
            .authorize_control(self.identity, target)
            .await
    }
    pub(crate) async fn authorize_control_as(
        &self,
        owner: ActorRef,
        target: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory.authorize_control(owner, target).await
    }
    pub(crate) async fn authorize_observe(
        &self,
        target: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory
            .authorize_observe(self.identity, target)
            .await
    }
    pub(crate) async fn authorize_observe_as(
        &self,
        owner: ActorRef,
        target: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory.authorize_observe(owner, target).await
    }
    pub(crate) async fn register_resident(
        &self,
        context: crate::ActorSessionContext,
        descriptor: crate::ActorDescriptor,
        forest_control: bool,
    ) -> Result<(), run_control::DirectoryError> {
        self.directory
            .register_resident(self.identity, context, descriptor, forest_control)
            .await
    }
    pub(crate) async fn share_observation(
        &self,
        recipient: ActorRef,
        scope: ActorRef,
    ) -> Result<run_control::ObservationShareOutcome, run_control::DirectoryError> {
        self.directory
            .share_observation(self.identity, recipient, scope)
            .await
    }

    pub(crate) async fn replacement_ingress_grant(
        &self,
        successor: ActorRef,
    ) -> Result<run_control::ReplacementIngressGrant, run_control::DirectoryError> {
        self.directory
            .replacement_ingress_grant(self.identity, successor)
            .await
    }

    pub(crate) fn lifecycle(&self) -> &crate::LifecycleHandle {
        &self.lifecycle
    }

    fn preparation_spawn_failure(
        error: Box<dyn std::error::Error + Send + Sync>,
    ) -> ractor::SpawnErr {
        match error.downcast::<ractor::SpawnErr>() {
            Ok(error) => *error,
            Err(error) => ractor::SpawnErr::StartupFailed(error),
        }
    }

    pub(crate) async fn reserve_worker_lifetime_transfer(
        &self,
        child: &LocalActorRef,
        destination_run: bool,
    ) -> Result<run_control::WorkerTransferReservation, LifetimeTransferError> {
        self.directory
            .reserve_worker_transfer(self.identity, child.clone(), destination_run)
            .await
            .map_err(|error| match error {
                run_control::DirectoryError::Closed => LifetimeTransferError::Closed,
                run_control::DirectoryError::Unavailable => LifetimeTransferError::Unavailable,
                _ => LifetimeTransferError::Unauthorized,
            })
    }

    /// The producer owns registration even when its original waiter disappears.
    pub(crate) async fn spawn_resource<A: ractor::Actor>(
        &self,
        name: Option<String>,
        actor: A,
        arguments: A::Arguments,
        cleanup: impl Fn(ResourceCleanup) -> BoxFuture<'static, crate::CleanupComponentOutcome>
            + Send
            + Sync
            + 'static,
    ) -> Result<RactorRef<A::Msg>, ractor::SpawnErr> {
        let context = self.clone();
        let result = self
            .directory
            .prepare_actor_resource(
                self.identity,
                Box::new(move |ticket| {
                    Box::pin(async move {
                        let produced: run_control::RootOperationResult = async {
                            let _admission = context.lifecycle.resource_admission().await?;
                            let mut custody = StartupCustody {
                                directory: context.directory.clone(),
                                parent: context.identity,
                                accounted: false,
                            };
                            let (child, task) =
                                match context.myself.spawn_linked(name, actor, arguments).await {
                                    Ok(spawned) => spawned,
                                    Err(error) => {
                                        context.directory.retain_child_cleanup(
                                            context.identity,
                                            cleanup(ResourceCleanup::Retire).await,
                                        );
                                        custody.accounted = true;
                                        return Err(Box::new(error)
                                            as Box<dyn std::error::Error + Send + Sync>);
                                    }
                                };
                            let resource = ResourceChild {
                                cell: child.get_cell(),
                                cleanup: Arc::new(cleanup),
                            };
                            if let Err(error) = context
                                .directory
                                .register_resource(context.identity, ticket.id, resource.clone())
                                .await
                            {
                                resource.cell.stop(None);
                                let outcome = match tokio::time::timeout(SHUTDOWN_BUDGET, async {
                                    resource.cell.wait(Some(SHUTDOWN_BUDGET)).await?;
                                    Ok::<_, ractor::concurrency::Timeout>(
                                        (resource.cleanup)(ResourceCleanup::Retire).await,
                                    )
                                })
                                .await
                                {
                                    Ok(Ok(outcome)) => outcome,
                                    _ => crate::CleanupComponentOutcome::Unconfirmed(
                                        "resource registration refusal cleanup is unconfirmed"
                                            .into(),
                                    ),
                                };
                                context
                                    .directory
                                    .retain_child_cleanup(context.identity, outcome);
                                drop(task);
                                custody.accounted = true;
                                return Err(
                                    Box::new(error) as Box<dyn std::error::Error + Send + Sync>
                                );
                            }
                            drop(task);
                            custody.accounted = true;
                            Ok(run_control::RootAdmissionOutcome::NativeResource(resource))
                        }
                        .await;
                        let cleanup = if produced.is_ok() {
                            crate::CleanupComponentOutcome::Confirmed
                        } else {
                            context.directory.child_cleanup(context.identity).await
                        };
                        (produced, cleanup)
                    })
                }),
            )
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?
            .map_err(Self::preparation_spawn_failure)?;
        match result {
            // This exact cell was created by the same generic A producer.
            run_control::RootAdmissionOutcome::NativeResource(resource) => Ok(resource.cell.into()),
            _ => Err(ractor::SpawnErr::StartupFailed(
                std::io::Error::other("resource preparation returned another result kind").into(),
            )),
        }
    }

    pub(crate) async fn reserve_resource_lifetime_transfer(
        &self,
        cells: &[ractor::ActorCell],
        source_run: bool,
        destination_run: bool,
    ) -> Result<run_control::ResourceTransferReservation, String> {
        self.directory
            .reserve_resource_transfer(self.identity, cells.to_vec(), source_run, destination_run)
            .await
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn supervisor_identity(
        &self,
    ) -> Result<Option<ActorRef>, run_control::DirectoryError> {
        match self.myself.get_cell().try_get_supervisor() {
            Some(supervisor) => self.directory.runtime_identity(supervisor.get_id()).await,
            None => Ok(None),
        }
    }

    pub(crate) async fn reserve_worker_creation(
        &self,
        lifetime: crate::WorkerLifetime,
    ) -> Result<run_control::ActorReservation, ractor::SpawnErr> {
        let admission = self
            .lifecycle
            .resource_admission()
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        let mut reservation = if lifetime == crate::WorkerLifetime::RunOwned {
            self.directory.reserve(self.identity.incarnation).await
        } else {
            self.directory
                .reserve_worker(self.identity, self.identity.incarnation)
                .await
        }
        .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        reservation.retain_parent_admission(admission);
        Ok(reservation)
    }

    pub(crate) async fn reserve_successor_creation(
        &self,
    ) -> Result<run_control::ActorReservation, ractor::SpawnErr> {
        let admission = self
            .lifecycle
            .resource_admission()
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        let mut reservation = self
            .directory
            .reserve_successor(self.identity, self.identity.incarnation)
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        reservation.retain_parent_admission(admission);
        Ok(reservation)
    }

    pub(crate) async fn reserve_source_worker_creation(
        &self,
        lifetime: crate::WorkerLifetime,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Result<run_control::ActorReservation, ractor::SpawnErr> {
        let admission = self
            .lifecycle
            .resource_admission()
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        let mut reservation = if lifetime == crate::WorkerLifetime::RunOwned {
            self.directory
                .reserve_source_actor(dependency, self.identity.incarnation)
                .await
        } else {
            self.directory
                .reserve_source_worker(dependency, self.identity, self.identity.incarnation)
                .await
        }
        .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        reservation.retain_parent_admission(admission);
        Ok(reservation)
    }

    pub(crate) async fn reserve_source_successor_creation(
        &self,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Result<run_control::ActorReservation, ractor::SpawnErr> {
        let admission = self
            .lifecycle
            .resource_admission()
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        let mut reservation = self
            .directory
            .reserve_source_successor(dependency, self.identity, self.identity.incarnation)
            .await
            .map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?;
        reservation.retain_parent_admission(admission);
        Ok(reservation)
    }

    pub(crate) async fn spawn_successor<B: KernelBehavior>(
        &self,
        behavior: B,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        let reservation = self.reserve_successor_creation().await?;
        self.spawn_reserved_successor(None, behavior, reservation)
            .await
    }

    pub(crate) async fn spawn_reserved_successor<B: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: B,
        reservation: run_control::ActorReservation,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        self.prepare_worker(
            name,
            Box::new(behavior),
            crate::WorkerLifetime::ActorOwned,
            None,
            true,
            reservation,
        )
        .await
    }

    pub(crate) async fn children(&self) -> Result<Vec<LocalActorRef>, run_control::DirectoryError> {
        self.directory.children(self.identity).await
    }

    pub(crate) async fn child_cleanup(&self) -> crate::CleanupComponentOutcome {
        self.directory.child_cleanup(self.identity).await
    }

    pub(crate) async fn retire_resources(
        &self,
        timeout: Duration,
    ) -> crate::CleanupComponentOutcome {
        self.directory
            .retire_actor_resources(self.identity, timeout)
            .await
    }

    pub(crate) async fn owned_resource(
        &self,
        id: ractor::ActorId,
    ) -> Result<Option<ResourceChild>, run_control::DirectoryError> {
        self.directory.owned_resource(self.identity, id).await
    }

    pub(crate) async fn forget_resource(
        &self,
        id: ractor::ActorId,
    ) -> Result<(), run_control::DirectoryError> {
        self.directory.forget_resource(self.identity, id).await
    }

    pub(crate) fn spawn_ownership(&self) -> SpawnOwnership {
        self.spawn_ownership
    }

    pub(crate) fn requested_shutdown(&self) -> Option<ActorTerminal> {
        self.terminal.requested_shutdown()
    }

    pub(crate) fn retained_exit(&self) -> RetainedActorExit {
        self.terminal.clone()
    }

    pub(crate) fn retain_child_startup_cleanup(&self, outcome: crate::CleanupComponentOutcome) {
        self.directory.retain_child_cleanup(self.identity, outcome);
    }

    pub(crate) async fn wait_requested_shutdown(&self) -> ActorTerminal {
        self.retained_exit().wait_requested_shutdown().await
    }

    #[must_use]
    pub fn identity(&self) -> ActorRef {
        self.identity
    }

    pub async fn resolve(
        &self,
        actor: ActorRef,
    ) -> Result<Option<LocalActorRef>, run_control::DirectoryError> {
        self.directory.resolve(actor).await
    }

    pub async fn session_context(
        &self,
        actor: ActorRef,
    ) -> Result<Option<crate::ActorSessionContext>, run_control::DirectoryError> {
        self.directory.session_context(actor).await
    }

    pub async fn owns_child(&self, actor: ActorRef) -> Result<bool, run_control::DirectoryError> {
        Ok(self
            .children()
            .await?
            .iter()
            .any(|child| child.identity() == actor))
    }

    /// The directory retains exact cleanup evidence before forgetting its owner.
    pub async fn forget_terminal_actor(
        &self,
        actor: ActorRef,
    ) -> Result<bool, run_control::DirectoryError> {
        self.directory.forget_terminal(actor).await
    }

    /// Start a linked child and return its exact handle only after startup.
    pub fn spawn_child<C>(
        &self,
        name: Option<String>,
        behavior: C,
    ) -> impl std::future::Future<Output = Result<LocalActorRef, ractor::SpawnErr>> + '_
    where
        C: KernelBehavior,
    {
        self.spawn_worker(name, behavior, crate::WorkerLifetime::ActorOwned)
    }

    pub(crate) async fn spawn_worker<C: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: C,
        lifetime: crate::WorkerLifetime,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        let reservation = self.reserve_worker_creation(lifetime).await?;
        self.spawn_reserved_worker(name, behavior, lifetime, reservation)
            .await
    }

    pub(crate) async fn spawn_worker_scoped<C: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: C,
        lifetime: crate::WorkerLifetime,
        admission: Arc<dyn WorkerStartupAdmission>,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        let reservation = self.reserve_worker_creation(lifetime).await?;
        self.spawn_reserved_worker_scoped(name, behavior, lifetime, admission, reservation)
            .await
    }

    pub(crate) async fn spawn_reserved_worker<C: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: C,
        lifetime: crate::WorkerLifetime,
        reservation: run_control::ActorReservation,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        self.prepare_worker(name, Box::new(behavior), lifetime, None, false, reservation)
            .await
    }

    pub(crate) async fn spawn_reserved_worker_scoped<C: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: C,
        lifetime: crate::WorkerLifetime,
        admission: Arc<dyn WorkerStartupAdmission>,
        reservation: run_control::ActorReservation,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        self.prepare_worker(
            name,
            Box::new(behavior),
            lifetime,
            Some(admission),
            false,
            reservation,
        )
        .await
    }

    async fn prepare_worker<C: KernelBehavior>(
        &self,
        name: Option<String>,
        behavior: Box<C>,
        lifetime: crate::WorkerLifetime,
        startup_admission: Option<Arc<dyn WorkerStartupAdmission>>,
        successor: bool,
        mut reservation: run_control::ActorReservation,
    ) -> Result<LocalActorRef, ractor::SpawnErr> {
        if !successor
            && (lifetime == crate::WorkerLifetime::RunOwned)
                != reservation.planned_ownership().is_independent()
        {
            return Err(ractor::SpawnErr::StartupFailed(
                run_control::DirectoryError::Unauthorized {
                    actor: reservation.identity(),
                }
                .into(),
            ));
        }
        let admission = reservation.take_parent_admission().ok_or_else(|| {
            ractor::SpawnErr::StartupFailed(
                std::io::Error::other(
                    "worker creation reservation has no retained parent admission",
                )
                .into(),
            )
        })?;
        let context = self.clone();
        let result = self.directory.prepare_worker_root(reservation.identity(), Box::new(move |_ticket| Box::pin(async move {
            let produced: run_control::RootOperationResult = async {
                let mut custody = StartupCustody { directory: context.directory.clone(), parent: context.identity, accounted: false };
                let identity = reservation.identity();
                let terminal = reservation.terminal().clone();
                let lifecycle = reservation.lifecycle().clone();
                let startup_refusal = startup_admission.as_ref().and_then(|admission| admission.reserve(identity).err())
                    .map(StartupFailureCause::Reservation);
                let ownership = reservation.planned_ownership();
                let supervisor = match ownership {
                    SpawnOwnership::Independent => None,
                    SpawnOwnership::Supervised(parent) => Some(context.directory.context(parent).await?.ok_or(run_control::DirectoryError::Unauthorized { actor: parent })?),
                };
                let cleanup_only = startup_refusal.is_some();
                let arguments = LocalActorArguments { spawn_ownership: ownership, behavior, startup_refusal,
                    startup_admission, terminal: terminal.clone(), directory: context.directory.clone(), identity,
                    lifecycle: lifecycle.clone(), reservation };
                let spawned = if !cleanup_only {
                    match supervisor {
                        Some(supervisor) => Actor::spawn_linked(name, LocalActor::<C>(PhantomData), arguments, supervisor.myself.get_cell()).await,
                        None => Actor::spawn(name, LocalActor::<C>(PhantomData), arguments).await,
                    }
                } else { Actor::spawn(name, LocalActor::<C>(PhantomData), arguments).await };
                let (address, task) = match spawned {
                    Ok(spawned) => spawned,
                    Err(error) => {
                        let cleanup = startup_cleanup(&error).map(|cleanup| combine_cleanup(combine_cleanup(cleanup.hook, cleanup.realm), cleanup.children))
                            .unwrap_or_else(|| crate::CleanupComponentOutcome::Unconfirmed(format!("child startup failed without retained cleanup: {error}")));
                        context.retain_child_startup_cleanup(cleanup);
                        custody.accounted = true;
                        return Err(Box::new(error) as Box<dyn std::error::Error + Send + Sync>);
                    }
                };
                let child = LocalActorRef::with_identity_admission(address, terminal, identity, lifecycle);
                context.directory.observe_executor_linked(&child);
                custody.accounted = true;
                drop(admission);
                Ok(run_control::RootAdmissionOutcome::Actor(child, task))
            }.await;
            let cleanup = if produced.is_ok() { crate::CleanupComponentOutcome::Confirmed }
                else { context.directory.child_cleanup(context.identity).await };
            (produced, cleanup)
        }))).await.map_err(|error| ractor::SpawnErr::StartupFailed(Box::new(error)))?
            .map_err(Self::preparation_spawn_failure)?;
        match result {
            run_control::RootAdmissionOutcome::Actor(child, task) => {
                drop(task);
                Ok(child)
            }
            _ => Err(ractor::SpawnErr::StartupFailed(
                std::io::Error::other("worker preparation returned another result kind").into(),
            )),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum StartupFailureCause {
    #[error("actor child admission is closed")]
    ChildAdmissionClosed,
    #[error("actor forest admission is closed")]
    MembershipClosed,
    #[error("worker reservation refused: {0}")]
    Reservation(String),
    #[error("worker admission refused: {0}")]
    WorkerAdmission(String),
    #[error("executor lifecycle attachment refused: {0}")]
    Lifecycle(crate::KernelCallFailure),
    #[error(transparent)]
    Behavior(KernelBehaviorError),
}

#[derive(Debug, thiserror::Error)]
#[error("{cause}")]
struct StartupRefusal {
    #[source]
    cause: StartupFailureCause,
    cleanup: Option<crate::ResidentCleanupOutcome>,
}

pub(crate) fn startup_cleanup(error: &ractor::SpawnErr) -> Option<crate::ResidentCleanupOutcome> {
    match error {
        ractor::SpawnErr::StartupFailed(error) => {
            error.downcast_ref::<StartupRefusal>()?.cleanup.clone()
        }
        _ => None,
    }
}

/// Resident execution owned by one sequential local actor.
///
/// The wrapper owns lifecycle, publication, and reply settlement. A behavior
/// owns Haskell/provider/tool execution and returns domain results without
/// gaining access to Ractor's scheduler internals.
pub trait KernelBehavior: Send + 'static {
    /// Register independent retained-exit observations before this incarnation
    /// is exposed or any startup refusal can begin cancellable cleanup.
    fn observe_exit(&mut self, _context: &KernelContext) {}

    fn replacement_staged(&self) -> bool {
        false
    }
    /// Release an unadmitted recipe through the owner of its captured scope.
    fn discard_replacement<'a>(
        &'a mut self,
        _definition: crate::ActorReplacementDefinition,
    ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor cannot confirm replacement recipe cleanup".into(),
                diagnostic: None,
            })
        })
    }
    fn replace_spec<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _definition: crate::SpecReplacementDefinition,
    ) -> BoxFuture<'a, Result<(), crate::SpecReplacementError>> {
        Box::pin(async { Err(crate::SpecReplacementError::Unavailable) })
    }

    fn replace<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _definition: crate::ActorReplacementDefinition,
    ) -> BoxFuture<'a, Result<LocalActorRef, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor does not support stateful replacement".into(),
                diagnostic: None,
            })
        })
    }

    /// A prepared successor is mailbox-inert until its predecessor's fence
    /// transfers the accepted backlog and supervised children.
    fn activate_replacement<'a>(
        &'a mut self,
        _context: &'a KernelContext,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor has no prepared replacement".into(),
                diagnostic: None,
            })
        })
    }

    fn commit_replacement(
        &mut self,
        _predecessor: &KernelContext,
        _successor: &KernelContext,
    ) -> Result<(), KernelBehaviorError> {
        Err(KernelBehaviorError {
            detail: "actor has no replacement custody".into(),
            diagnostic: None,
        })
    }

    fn replacement_retired(&mut self, _context: &KernelContext, _terminal: &ActorTerminal) {}

    fn begin_drain(&mut self) -> Result<(), KernelBehaviorError> {
        Err(KernelBehaviorError {
            detail: "actor does not support draining".into(),
            diagnostic: None,
        })
    }

    fn close_sources(&mut self) {}

    fn drain<'a>(
        &'a mut self,
        _context: &'a KernelContext,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor does not support draining".into(),
                diagnostic: None,
            })
        })
    }
    /// Retain a failed input and its state instead of terminating this actor.
    /// Returning true requires closing execution while retaining mailbox admission.
    fn pause_failed_handler<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _detail: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn source<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _delivery: crate::SourceDelivery,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor has no installed source handler".into(),
                diagnostic: None,
            })
        })
    }

    /// Execute one ready watch continuation on this actor's ordinary turn queue.
    fn route<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _watch: crate::WatchId,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor does not support watch continuations".into(),
                diagnostic: None,
            })
        })
    }

    /// Whether the installed behavior is currently parked on its authored
    /// mailbox receiver. The wrapper retains cast/call ownership while an
    /// external interaction temporarily occupies that continuation.
    fn accepts_mailbox(&self) -> bool {
        true
    }

    /// Permit distinct owned workbench executions to overlap while parked.
    /// Stateful mailbox handlers and serial continuations remain exclusive.
    fn allows_independent_workbench_admission(&self) -> bool {
        false
    }

    /// Serialize publication-capable admitted invocations without occupying an
    /// independent notebook execution's continuation.
    fn serializes_workbench_publication(
        &self,
        _invocation: &crate::ActorWorkbenchInvocation,
    ) -> bool {
        false
    }

    fn start<'a>(
        &'a mut self,
        context: &'a KernelContext,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>>;

    fn cast<'a>(
        &'a mut self,
        context: &'a KernelContext,
        sender: ActorRef,
        request: MailboxValue,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>>;

    fn call<'a>(
        &'a mut self,
        context: &'a KernelContext,
        caller: ActorRef,
        ancestry: crate::CallAncestry,
        request: MailboxValue,
    ) -> BoxFuture<'a, Result<KernelStep<MailboxValue>, KernelBehaviorError>>;

    fn tool<'a>(
        &'a mut self,
        context: &'a KernelContext,
        invocation: exomonad_tool::ToolInvocation,
        hosted_checkpoint_capture: Option<std::sync::Arc<dyn crate::HostedCheckpointCapture>>,
    ) -> BoxFuture<'a, Result<KernelStep<serde_json::Value>, KernelInvocationFailure>>;

    fn expand_display<'a>(
        &'a mut self,
        context: &'a KernelContext,
        _request: crate::DisplayExpansionRequest,
        _control: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> BoxFuture<'a, Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>> {
        Box::pin(async move {
            Err(KernelInvocationFailure::Rejected {
                receipts: Vec::new(),
                actor: context.identity(),
                detail: "display expansion is unsupported".into(),
                diagnostic: None,
            })
        })
    }

    /// Capture a resident tool call as an owned actor task. The default keeps
    /// its stateful effects in the existing serial behavior transfer.
    fn dispatch_tool(
        &mut self,
        _context: &KernelContext,
        invocation: exomonad_tool::ToolInvocation,
        hosted_checkpoint_capture: Option<std::sync::Arc<dyn crate::HostedCheckpointCapture>>,
        control: Arc<crate::WorkbenchExecutionControl>,
    ) -> OwnedActorTask<Self, serde_json::Value>
    where
        Self: Sized,
    {
        OwnedActorTask::serial(move |mut behavior: Box<Self>, context| {
            Box::pin(async move {
                let tool = behavior.tool(&context, invocation, hosted_checkpoint_capture);
                let result = crate::resident_workbench::with_execution_control(control, tool).await;
                (behavior, OwnedActorCompletion::new(move |_| result))
            })
        })
    }

    /// Hand execution-owned work to a task while retaining actor-owned state
    /// on the mailbox turn. The sequential form keeps an invocation intact
    /// for behaviors whose work remains actor-owned. A sequential decision must
    /// not acquire execution authority or perform admission effects: the mailbox
    /// can defer it and dispatch the same invocation again after task progress.
    fn dispatch_workbench(
        &mut self,
        context: &KernelContext,
        invocation: crate::ActorWorkbenchInvocation,
        control: Option<std::sync::Arc<crate::WorkbenchExecutionControl>>,
    ) -> WorkbenchDispatch<Self>
    where
        Self: Sized;

    fn reconcile_workbench_cancellation(
        &self,
        execution: tidepool_runtime::session::WorkbenchExecutionId,
        _invocation: Option<exomonad_tool::ToolInvocationContext>,
    ) -> crate::WorkbenchCancellationOutcome {
        crate::WorkbenchCancellationOutcome::UnknownEvaluation { execution }
    }

    fn reconcile_workbench_boundary<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _boundary: crate::ContextCheckpointBoundary,
    ) -> BoxFuture<'a, Result<crate::WorkbenchBoundaryReconciliation, KernelBehaviorError>> {
        Box::pin(async move { Ok(crate::WorkbenchBoundaryReconciliation::Pending) })
    }

    /// Continue work deliberately yielded after its initiating caller was
    /// settled. Behaviors which never return 'ContinueLater' own no pending
    /// continuation and keep this rejecting default.
    fn tool_completed<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _boundary: crate::ContextCheckpointBoundary,
    ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
        Box::pin(async { Ok(()) })
    }

    fn tool_aborted<'a>(
        &'a mut self,
        _context: &'a KernelContext,
        _boundary: crate::ContextCheckpointBoundary,
    ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
        Box::pin(async { Ok(()) })
    }

    /// Capture an internal continuation under the same single-admission
    /// scheduler. Behaviors with owned continuation inputs override this
    /// default serial transfer.
    fn dispatch_resume(
        &mut self,
        _context: &KernelContext,
        kind: crate::kernel::KernelResume,
    ) -> Result<OwnedActorTask<Self, ()>, KernelBehaviorError>
    where
        Self: Sized,
    {
        if kind != crate::kernel::KernelResume::ContinueProgram {
            return Err(KernelBehaviorError {
                detail: "actor has no child durability confirmation".into(),
                diagnostic: None,
            });
        }
        Ok(OwnedActorTask::serial(
            move |mut behavior: Box<Self>, context| {
                Box::pin(async move {
                    let result = behavior.resume(&context).await.map_err(|error| {
                        KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor: context.identity(),
                            detail: error.detail,
                            diagnostic: error.diagnostic,
                        }
                    });
                    (behavior, OwnedActorCompletion::new(move |_| result))
                })
            },
        ))
    }

    fn resume<'a>(
        &'a mut self,
        _context: &'a KernelContext,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async {
            Err(KernelBehaviorError {
                detail: "actor received an internal resume without pending work".into(),
                diagnostic: None,
            })
        })
    }

    fn external_application_failed<'a>(
        &'a mut self,
        context: &'a KernelContext,
        failure: ExternalApplicationFailure,
    ) -> BoxFuture<'a, ExternalFailureDisposition>;

    fn shutdown<'a>(
        &'a mut self,
        context: &'a KernelContext,
        terminal: &'a ActorTerminal,
    ) -> BoxFuture<'a, Result<(), KernelBehaviorError>>;

    /// Explicit component evidence. Generic behavior success cannot attest a
    /// resident resource scope it does not own; resident behavior overrides this
    /// method. `deadline` is the one shutdown deadline `finish_actor`
    /// computes for this retirement; a behavior that checks out a shared
    /// resource races that checkout against it instead of waiting unbounded.
    fn shutdown_components<'a>(
        &'a mut self,
        context: &'a KernelContext,
        terminal: &'a ActorTerminal,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<
        'a,
        (
            crate::CleanupComponentOutcome,
            crate::CleanupComponentOutcome,
        ),
    > {
        Box::pin(async move {
            let hook = match self.shutdown(context, terminal).await {
                Ok(()) => crate::CleanupComponentOutcome::Confirmed,
                Err(error) => crate::CleanupComponentOutcome::Unconfirmed(error.to_string()),
            };
            (hook, crate::CleanupComponentOutcome::Unsupported)
        })
    }

    /// Observe the immutable terminal after shutdown components and publication.
    /// Final cleanup evidence follows this projection.
    ///
    /// Lifecycle adapters belong here rather than in `shutdown`: consumers
    /// must never observe retirement before `wait` can retrieve the retained
    /// terminal result.
    fn stopped<'a>(
        &'a mut self,
        context: &'a KernelContext,
        terminal: &'a ActorTerminal,
    ) -> BoxFuture<'a, ()>;

    /// Custody needed after an owned serial task drops the behavior on panic.
    /// The retained exit and lifecycle remain the authoritative terminal owners.
    fn abnormal_retirement(&self) -> Box<dyn FnOnce(ActorRef, ActorTerminal) + Send> {
        Box::new(|_, _| {})
    }

    /// Apply an immutable child exit on the actor queue; external cleanup belongs
    /// to the child and its retained lifecycle owner.
    fn child_exited(&mut self, notice: ChildExitNotice);
}

pub struct LocalActor<B>(PhantomData<fn() -> B>);

/// The caller's existing work owner fences custody before actor startup.
pub(crate) trait WorkerStartupAdmission: Send + Sync {
    fn reserve(&self, actor: ActorRef) -> Result<(), String>;
    fn admit(&self, actor: LocalActorRef) -> Result<(), String>;
}

pub struct LocalActorArguments<B> {
    pub(crate) startup_refusal: Option<StartupFailureCause>,
    pub(crate) spawn_ownership: SpawnOwnership,
    /// Retain the launch allocation until the actor installs its boxed state.
    pub behavior: Box<B>,
    pub(crate) startup_admission: Option<Arc<dyn WorkerStartupAdmission>>,
    pub terminal: RetainedActorExit,
    pub directory: LocalActorDirectory,
    /// Logical identity is allocated by the routing owner before scheduler
    /// admission. It deliberately does not reuse Ractor's process ID.
    pub identity: ActorRef,
    pub(crate) lifecycle: crate::kernel::LifecycleHandle,
    pub(crate) reservation: crate::local_actor::run_control::ActorReservation,
}

pub struct LocalActorState<B> {
    replacement: Option<PendingReplacement>,
    drain: DrainState,
    lifecycle: crate::kernel::LifecycleHandle,
    active_ingress: Option<crate::kernel::lifecycle::AdmittedKernelLease>,
    context: std::sync::Arc<KernelContext>,
    behavior: BehaviorSlot<B>,
    abnormal_retirement: Option<Box<dyn FnOnce(ActorRef, ActorTerminal) + Send>>,
    pending_tasks: HashMap<u64, PendingActorTask>,
    next_task_generation: u64,
    pending_child_exits: Vec<ChildExitNotice>,
    terminal: RetainedActorExit,
    pending_cleanup: Option<crate::ResidentCleanupOutcome>,
    deferred_mailbox: VecDeque<KernelMessage>,
    mailbox_drain_scheduled: bool,
}

impl<B> LocalActorState<B> {
    fn retire_abnormal(&mut self) {
        if let Some(retire) = self.abnormal_retirement.take() {
            let terminal = self
                .terminal
                .get()
                .expect("abnormal retirement retains an exit");
            self.lifecycle.retire_resident(terminal.clone());
            self.lifecycle.executor_retired();
            retire(self.context.identity, terminal);
        }
    }

    fn accept_message(
        &mut self,
        message: KernelMessage,
    ) -> Result<KernelMessage, ActorProcessingErr> {
        match message {
            KernelMessage::Admitted(envelope) => {
                let (message, lease) = envelope
                    .into_parts(self.context.identity)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                self.active_ingress = Some(lease);
                Ok(message)
            }
            message => Ok(message),
        }
    }
    fn defer_back(&mut self, message: KernelMessage) {
        let message = match self.active_ingress.take() {
            Some(lease) => lease.wrap(message),
            None => message,
        };
        self.deferred_mailbox.push_back(message);
    }
    fn defer_front(&mut self, message: KernelMessage) {
        let message = match self.active_ingress.take() {
            Some(lease) => lease.wrap(message),
            None => message,
        };
        self.deferred_mailbox.push_front(message);
    }
    fn take_deferred(&mut self, index: usize) -> Option<KernelMessage> {
        let message = self.deferred_mailbox.remove(index)?;
        Some(
            self.accept_message(message)
                .expect("deferred custody keeps its exact issuer"),
        )
    }
}

impl<B> Drop for LocalActorState<B> {
    fn drop(&mut self) {
        self.lifecycle.close_abandoned();
        let detail = "actor stopped while its owned task was still running; execution and cleanup are unconfirmed";
        let mut unconfirmed = false;
        for (_, pending) in self.pending_tasks.drain() {
            if let Some(control) = pending.control() {
                control.request_cancellation();
            }
            unconfirmed = true;
            match pending {
                PendingActorTask::Workbench(pending) => {
                    if let Some(control) = pending.control.as_ref() {
                        control.mark_unconfirmed();
                    }
                    settle_pending_workbench(
                        pending,
                        Err(KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor: self.context.identity,
                            detail: detail.into(),
                            diagnostic: None,
                        }),
                    );
                }
                PendingActorTask::Tool(pending) => {
                    pending.control.mark_unconfirmed();
                    settle_pending_tool(
                        pending,
                        Err(KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor: self.context.identity,
                            detail: detail.into(),
                            diagnostic: None,
                        }),
                    );
                }
                PendingActorTask::Kernel(_) => {}
            }
        }
        if let Some(mut cleanup) = self.pending_cleanup.take() {
            cleanup.hook = combine_cleanup(
                cleanup.hook,
                crate::CleanupComponentOutcome::Unconfirmed(
                    "actor retirement ended before stopped projection completed".into(),
                ),
            );
            self.terminal.retain_cleanup(cleanup);
        } else if unconfirmed || self.abnormal_retirement.is_some() {
            retain_unconfirmed_exit(&self.terminal, self.context.identity, detail);
        } else if self.terminal.get().is_none() {
            retain_unconfirmed_exit(
                &self.terminal,
                self.context.identity,
                "actor execution ended before publishing its terminal; execution and cleanup are unconfirmed",
            );
        }
        self.retire_abnormal();
        for control in self.lifecycle.hosted_cell().take_all_and_clear() {
            control.request_cancellation();
            control.mark_unconfirmed();
            control.settle(Err(KernelInvocationFailure::ActorExited(
                self.context.identity,
            )));
        }
        self.lifecycle.hosted_cell().finalization_owner_lost();
    }
}

/// The behavior has exactly one owner: the actor or its active serial task.
struct BehaviorSlot<B>(Option<Box<B>>);

impl<B> std::ops::Deref for BehaviorSlot<B> {
    type Target = B;

    fn deref(&self) -> &B {
        self.0
            .as_deref()
            .expect("behavior is owned by a pending actor task")
    }
}

impl<B> std::ops::DerefMut for BehaviorSlot<B> {
    fn deref_mut(&mut self) -> &mut B {
        self.0
            .as_deref_mut()
            .expect("behavior is owned by a pending actor task")
    }
}

struct PendingWorkbench {
    _ingress: Option<crate::kernel::lifecycle::AdmittedKernelLease>,
    step: crate::WorkbenchStepKey,
    reply: ractor::RpcReplyPort<crate::KernelWorkbenchReply>,
    control: Option<Arc<crate::WorkbenchExecutionControl>>,
    execution: Option<tidepool_runtime::session::WorkbenchExecutionId>,
    serial: bool,
    publication: bool,
    hosted_cell: crate::kernel::HostedCellSlot,
}

struct PendingTool {
    _ingress: Option<crate::kernel::lifecycle::AdmittedKernelLease>,
    step: crate::WorkbenchStepKey,
    reply: ractor::RpcReplyPort<crate::KernelInvocationReply>,
    control: Arc<crate::WorkbenchExecutionControl>,
    hosted_cell: crate::kernel::HostedCellSlot,
}

enum PendingActorTask {
    Workbench(PendingWorkbench),
    Tool(PendingTool),
    Kernel(PendingKernel),
}

impl PendingActorTask {
    fn step(&self) -> &crate::WorkbenchStepKey {
        match self {
            Self::Workbench(pending) => &pending.step,
            Self::Tool(pending) => &pending.step,
            Self::Kernel(pending) => &pending.step,
        }
    }

    fn generation(&self) -> u64 {
        match self {
            Self::Workbench(pending) => pending.step.execution_generation(),
            Self::Tool(pending) => pending.step.execution_generation(),
            Self::Kernel(pending) => pending.step.execution_generation(),
        }
    }

    fn workbench(&self) -> Option<&PendingWorkbench> {
        match self {
            Self::Workbench(pending) => Some(pending),
            Self::Tool(_) | Self::Kernel(_) => None,
        }
    }

    fn control(&self) -> Option<&Arc<crate::WorkbenchExecutionControl>> {
        match self {
            Self::Workbench(pending) => pending.control.as_ref(),
            Self::Tool(pending) => Some(&pending.control),
            Self::Kernel(_) => None,
        }
    }

    fn matches_workbench_boundary(
        &self,
        actor: ActorRef,
        boundary: &crate::ContextCheckpointBoundary,
    ) -> bool {
        match boundary {
            crate::ContextCheckpointBoundary::Hosted(_) => {
                let Some(key) = self
                    .control()
                    .and_then(|control| control.invocation.as_ref())
                else {
                    return false;
                };
                key.matches_boundary(boundary)
                    && self.step().request_execution()
                        == Some(&crate::resident_tools::execution_id(actor, key))
            }
            crate::ContextCheckpointBoundary::Execution {
                actor_id,
                incarnation,
                execution_id,
            } => {
                *actor_id == actor.id.0
                    && *incarnation == actor.incarnation.0
                    && self.step().request_execution() == Some(execution_id)
            }
            crate::ContextCheckpointBoundary::Route { .. } => false,
        }
    }
}

struct PendingKernel {
    _ingress: Option<crate::kernel::lifecycle::AdmittedKernelLease>,
    step: crate::WorkbenchStepKey,
}

#[cfg(test)]
type WorkbenchTaskOutcome<B> = ActorTaskOutcome<B, WorkbenchResponse>;

enum ActorTaskOutcome<B, T> {
    Rejoined {
        behavior: Box<B>,
        completion: OwnedActorCompletion<B, T>,
    },
    Owned(OwnedActorCompletion<B, T>),
    Lost(String),
}

struct PendingReplacement {
    successor: LocalActorRef,
    reply: Option<ractor::RpcReplyPort<Result<LocalActorRef, crate::KernelInvocationFailure>>>,
    shutdown_waiters: Vec<ractor::RpcReplyPort<ActorTerminal>>,
}

#[derive(Default)]
enum DrainState {
    #[default]
    Open,
    Fencing,
    Draining,
}

enum MessageDisposition {
    Consumed,
    Dispatch(KernelMessage),
}

async fn handle_parked_message<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    message: KernelMessage,
) -> Result<(), ActorProcessingErr> {
    match message {
        KernelMessage::ActorStepCompleted { step, outcome } => {
            complete_actor_task(myself, state, step, outcome).await;
            Ok(())
        }
        KernelMessage::DrainMailbox => {
            state.mailbox_drain_scheduled = false;
            let ready = state.deferred_mailbox.iter().position(|message| {
                can_apply_independent_settlement(state, message)
                    || matches!(message.payload(), KernelMessage::Workbench { invocation, .. }
                        if can_admit_deferred_workbench(state, &invocation))
            });
            if let Some(index) = ready {
                let message = state.take_deferred(index).expect("selected deferred work");
                match message {
                    KernelMessage::Workbench {
                        invocation,
                        control,
                        reply,
                    } => {
                        if matches!(
                            start_workbench(myself, state, invocation, control, reply),
                            WorkbenchStart::Deferred
                        ) {
                            // A serial executor must await actual task progress.
                            return Ok(());
                        }
                    }
                    settlement => apply_hosted_settlement(state, settlement).await,
                }
                schedule_deferred_mailbox(myself, state)?;
            }
            Ok(())
        }
        settlement if can_apply_independent_settlement(state, &settlement) => {
            apply_hosted_settlement(state, settlement).await;
            schedule_deferred_mailbox(myself, state)?;
            Ok(())
        }
        KernelMessage::SealHostedWork { reply } => {
            if true
                && !state
                    .deferred_mailbox
                    .iter()
                    .any(|message| matches!(message.payload(), KernelMessage::Shutdown { .. }))
            {
                reply
                    .send(crate::HostedWorkSeal {
                        actor: state.context.identity,
                    })
                    .ok();
            }
            Ok(())
        }
        KernelMessage::Shutdown { terminal, reply } => {
            for pending in state.pending_tasks.values() {
                match pending {
                    PendingActorTask::Workbench(pending) => {
                        if let Some(control) = &pending.control {
                            control.request_cancellation_with_cause(
                                crate::WorkbenchCancellationCause::Retirement,
                            );
                        }
                    }
                    PendingActorTask::Tool(pending) => {
                        pending.control.request_cancellation_with_cause(
                            crate::WorkbenchCancellationCause::Retirement,
                        );
                    }
                    PendingActorTask::Kernel(_) => {}
                }
            }
            state.lifecycle.close().await?;
            state.defer_back(KernelMessage::Shutdown { terminal, reply });
            Ok(())
        }
        KernelMessage::ReconcileWorkbenchCancellation {
            execution,
            invocation,
            reply,
        } => {
            if pending_cancellation(state, &execution, invocation.as_ref()) {
                reply
                    .send(crate::WorkbenchCancellationOutcome::Unconfirmed {
                        execution: execution.clone(),
                    })
                    .ok();
            } else {
                state.defer_back(KernelMessage::ReconcileWorkbenchCancellation {
                    execution,
                    invocation,
                    reply,
                });
            }
            Ok(())
        }
        KernelMessage::ReconcileWorkbenchBoundary { boundary, reply } => {
            if state.pending_tasks.values().any(|pending| {
                pending.matches_workbench_boundary(state.context.identity, &boundary)
            }) {
                reply
                    .send(crate::WorkbenchBoundaryReconciliation::Pending)
                    .ok();
            } else {
                state.defer_back(KernelMessage::ReconcileWorkbenchBoundary { boundary, reply });
            }
            Ok(())
        }
        KernelMessage::Workbench {
            invocation,
            control,
            reply,
        } if can_admit_workbench_request(state, &invocation) => {
            start_workbench(myself, state, invocation, control, reply);

            Ok(())
        }
        other => {
            state.defer_back(other);
            Ok(())
        }
    }
}
fn admit_idle_message<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    message: KernelMessage,
) -> Result<MessageDisposition, ActorProcessingErr> {
    let message = match message {
        message @ KernelMessage::Shutdown { .. } if state.behavior.replacement_staged() => {
            state.defer_back(message);
            return Ok(MessageDisposition::Consumed);
        }
        message @ KernelMessage::RouteReady { .. }
            if state.replacement.is_some() || state.behavior.replacement_staged() =>
        {
            state.defer_back(message);
            return Ok(MessageDisposition::Consumed);
        }
        message @ (KernelMessage::Cast { .. }
        | KernelMessage::Call { .. }
        | KernelMessage::Source(_))
            if state.replacement.is_some()
                || !state.deferred_mailbox.is_empty()
                || !state.behavior.accepts_mailbox() =>
        {
            state.defer_back(message);
            schedule_deferred_mailbox(myself, state)?;
            return Ok(MessageDisposition::Consumed);
        }
        message @ KernelMessage::Workbench { .. }
            if !state.deferred_mailbox.is_empty()
                && matches!(&message, KernelMessage::Workbench { invocation, .. }
                    if state.behavior.serializes_workbench_publication(&invocation)) =>
        {
            state.defer_back(message);
            schedule_deferred_mailbox(myself, state)?;
            return Ok(MessageDisposition::Consumed);
        }
        KernelMessage::DrainMailbox => {
            state.mailbox_drain_scheduled = false;
            if state.replacement.is_some() {
                return Ok(MessageDisposition::Consumed);
            }
            let message = if state.behavior.accepts_mailbox() {
                state.take_deferred(0)
            } else if !state.behavior.replacement_staged() {
                state
                    .deferred_mailbox
                    .iter()
                    .position(|message| deferred_control(message).is_some())
                    .and_then(|index| state.take_deferred(index))
            } else {
                None
            };
            let Some(message) = message else {
                return Ok(MessageDisposition::Consumed);
            };
            message
        }
        message => message,
    };
    Ok(MessageDisposition::Dispatch(message))
}
async fn handle_executor_message<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    message: KernelMessage,
) -> Result<(), ActorProcessingErr> {
    if !state.pending_tasks.is_empty() {
        handle_parked_message(&myself, state, message).await?;
        return Ok(());
    }
    let message = match admit_idle_message(&myself, state, message)? {
        MessageDisposition::Consumed => return Ok(()),
        MessageDisposition::Dispatch(message) => message,
    };
    match message {
        KernelMessage::Admitted(_) => {
            return Err(std::io::Error::other("nested admitted envelope is invalid").into())
        }
        KernelMessage::AbortReplacement { reply } => {
            if !state.behavior.replacement_staged() {
                reply
                    .send(Err(KernelBehaviorError {
                        detail: "actor is not a prepared replacement".into(),
                        diagnostic: None,
                    }))
                    .ok();
                return Ok(());
            }
            let terminal = finish_actor(
                &myself,
                state,
                Disposition::Stop(ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "replacement preparation aborted".into(),
                    diagnostic: None,
                }),
            )
            .await;
            let result = if state
                .terminal
                .cleanup()
                .is_some_and(|cleanup| cleanup.is_confirmed())
            {
                Ok(())
            } else {
                Err(KernelBehaviorError {
                    detail: format!("prepared actor cleanup unconfirmed: {}", terminal.summary),
                    diagnostic: None,
                })
            };
            reply.send(result).ok();
        }
        KernelMessage::ReplaceSpec { definition, reply } => {
            let outcome = if state.replacement.is_some() {
                Err(crate::SpecReplacementError::Unavailable)
            } else {
                state
                    .behavior
                    .replace_spec(&state.context, *definition)
                    .await
            };
            reply.send(outcome).ok();
        }
        KernelMessage::Replace { definition, reply } => {
            if state.replacement.is_some() {
                let failure = match state.behavior.discard_replacement(*definition).await {
                        Ok(()) => crate::KernelInvocationFailure::Rejected {
                            receipts: Vec::new(),
                            actor: state.context.identity,
                            detail: "actor replacement is already in progress".into(),
                            diagnostic: None,
                        },
                        Err(error) => crate::KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor: state.context.identity,
                            detail: format!(
                                "actor replacement is already in progress; rejected recipe cleanup unconfirmed: {error}"
                            ),
                            diagnostic: error.diagnostic,
                        },
                    };
                reply.send(Err(failure)).ok();
            } else {
                match state.behavior.replace(&state.context, *definition).await {
                    Ok(successor) => {
                        state.replacement = Some(PendingReplacement {
                            successor,
                            reply: Some(reply),
                            shutdown_waiters: Vec::new(),
                        })
                    }
                    Err(error) => {
                        reply
                            .send(Err(crate::KernelInvocationFailure::Rejected {
                                receipts: Vec::new(),
                                actor: state.context.identity,
                                detail: error.detail,
                                diagnostic: error.diagnostic,
                            }))
                            .ok();
                    }
                }
            }
        }
        KernelMessage::ReplacementFence => {
            state
                .lifecycle
                .wait_transactions()
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let Some(mut pending) = state.replacement.take() else {
                return Err(
                    std::io::Error::other("replacement fence has no prepared successor").into(),
                );
            };
            let successor_context = state
                .context
                .directory
                .context(pending.successor.identity())
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))?
                .ok_or_else(|| {
                    std::io::Error::other("prepared successor lost its execution context")
                })?;
            if let Err(error) = state
                .behavior
                .commit_replacement(&state.context, &successor_context)
            {
                if let Some(reply) = pending.reply.take() {
                    let _ = reply.send(Err(crate::KernelInvocationFailure::Failed {
                        receipts: Vec::new(),
                        actor: state.context.identity,
                        detail: error.detail,
                        diagnostic: error.diagnostic,
                    }));
                }
                state.replacement = Some(pending);
                return Ok(());
            }
            transfer_supervised_children(&state.context, &successor_context)
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let grant = state
                .context
                .directory
                .replacement_ingress_grant(state.context.identity, pending.successor.identity())
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let transfer = state
                .lifecycle
                .transfer_backlog(std::mem::take(&mut state.deferred_mailbox), grant.clone())
                .await;
            if let Err(error) = transfer {
                if matches!(
                    error,
                    crate::kernel::lifecycle::ReplacementIngressError::Refused(_)
                ) {
                    state.deferred_mailbox = state
                        .lifecycle
                        .take_refused_transfer_backlog()
                        .await
                        .map_err(|_| {
                            std::io::Error::other(
                                "refused replacement custody observation was lost",
                            )
                        })?;
                }
                if let Some(reply) = pending.reply.take() {
                    let _ = reply.send(Err(crate::KernelInvocationFailure::CleanupUnconfirmed {
                        source: None,
                        receipts:Vec::new(),actor:state.context.identity,publication:None,
                        detail:"replacement ingress adoption was not confirmed; retained custody requires cleanup".into(),
                    }));
                }
                state.replacement = Some(pending);
                return Ok(());
            }
            if let Err(_error) = pending
                .successor
                .lifecycle()
                .activate_transferred_replacement(grant, !matches!(state.drain, DrainState::Open))
                .await
            {
                if let Some(reply) = pending.reply.take() {
                    let _ = reply.send(Err(crate::KernelInvocationFailure::CleanupUnconfirmed {
                        source: None,
                        receipts:Vec::new(),actor:state.context.identity,publication:None,
                        detail:"replacement activation was not confirmed; successor retains transferred custody".into(),
                    }));
                }
                state.replacement = Some(pending);
                return Ok(());
            }
            let summary = format!("replaced by {:?}", pending.successor.identity());
            if let Some(parent) = state
                .context
                .supervisor_identity()
                .await
                .map_err(|error| std::io::Error::other(error.to_string()))?
            {
                if let Some(parent) = state
                    .context
                    .directory
                    .context(parent)
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))?
                {
                    myself.get_cell().unlink(parent.myself.get_cell());
                }
            }
            let terminal = finish_actor(
                &myself,
                state,
                Disposition::Replaced {
                    successor: pending.successor.identity(),
                    summary,
                },
            )
            .await;
            for reply in pending.shutdown_waiters {
                reply.send(terminal.clone()).ok();
            }
            if let Some(reply) = pending.reply {
                reply.send(Ok(pending.successor)).ok();
            }
            return Ok(());
        }
        KernelMessage::ActivateReplacement {
            mut backlog,
            draining,
            reply,
        } => {
            backlog.append(&mut state.deferred_mailbox);
            state.deferred_mailbox = backlog;
            if draining {
                state.lifecycle.close().await?;
                state.drain = DrainState::Draining;
            }
            match state.behavior.activate_replacement(&state.context).await {
                Ok(step) => {
                    let _ = reply.send(Ok(()));
                    if let Some(terminal) = state.context.requested_shutdown() {
                        finish_actor(&myself, state, Disposition::Stop(terminal)).await;
                    } else {
                        finish_after_step(&myself, state, step).await;
                    }
                }
                Err(error) => {
                    let _ = reply.send(Err(error.clone()));
                    fail_actor_with_error(&myself, state, error).await;
                }
            }
        }
        KernelMessage::Drain { reply } => {
            if state.replacement.is_some() {
                reply
                    .send(Err(KernelBehaviorError {
                        detail: "actor replacement is in progress".into(),
                        diagnostic: None,
                    }))
                    .ok();
                return Ok(());
            }
            let result = state.behavior.begin_drain().and_then(|()| {
                if !matches!(state.drain, DrainState::Open) {
                    return Ok(());
                }
                myself
                    .send_message(KernelMessage::DrainFence)
                    .map_err(|error| KernelBehaviorError {
                        detail: error.to_string(),
                        diagnostic: None,
                    })?;
                state.behavior.close_sources();
                state.drain = DrainState::Fencing;
                Ok(())
            });
            reply.send(result).ok();
        }
        KernelMessage::DrainFence => {
            state.drain = DrainState::Draining;
        }
        KernelMessage::Source(delivery) => {
            match state.behavior.source(&state.context, delivery).await {
                Ok(step) => finish_after_step(&myself, state, step).await,
                Err(error) => {
                    let detail = format!("source handler failed: {error}");
                    fail_handler_with_error(&myself, state, error.context(detail)).await
                }
            }
        }
        KernelMessage::SealHostedWork { reply } => {
            reply
                .send(crate::HostedWorkSeal {
                    actor: state.context.identity,
                })
                .ok();
        }
        KernelMessage::Cast { sender, request } => {
            match state.behavior.cast(&state.context, sender, request).await {
                Ok(step) => finish_after_step(&myself, state, step).await,
                Err(error) => {
                    let detail = format!("actor cast failed: {error}");
                    fail_handler_with_error(&myself, state, error.context(detail)).await
                }
            }
        }
        KernelMessage::Call {
            caller,
            ancestry,
            request,
            reply,
        } => match ancestry.enter(state.context.identity) {
            Err(error) => {
                reply.send(Err(error)).ok();
            }
            Ok(ancestry) => match state
                .behavior
                .call(&state.context, caller, ancestry, request)
                .await
            {
                Ok(step) => {
                    settle_step(&myself, state, step, |value| {
                        reply.send(Ok(value)).ok();
                    })
                    .await;
                }
                Err(error) => {
                    let detail = error.to_string();
                    reply
                        .send(Err(KernelCallFailure::Handler {
                            actor: state.context.identity,
                            detail: detail.clone(),
                            diagnostic: error.diagnostic.clone(),
                        }))
                        .ok();
                    fail_handler_with_error(
                        &myself,
                        state,
                        error.context(format!("actor call failed: {detail}")),
                    )
                    .await;
                }
            },
        },
        KernelMessage::Tool { invocation, reply } => {
            start_tool(&myself, state, invocation, None, reply);
            return Ok(());
        }
        KernelMessage::ToolWithHostedCheckpoint {
            invocation,
            capture,
            reply,
        } => {
            start_tool(&myself, state, invocation, Some(capture), reply);
            return Ok(());
        }
        settlement @ (KernelMessage::ReconcileWorkbenchBoundary { .. }
        | KernelMessage::ToolCompleted { .. }
        | KernelMessage::ToolAborted { .. }) => {
            apply_hosted_settlement(state, settlement).await;
        }
        KernelMessage::ExpandDisplay {
            request,
            control,
            reply,
        } => {
            start_workbench_ingress(
                &myself,
                state,
                WorkbenchIngress::Expansion(request),
                control,
                reply,
            );
            return Ok(());
        }
        KernelMessage::Workbench {
            invocation,
            control,
            reply,
        } => {
            start_workbench(&myself, state, invocation, control, reply);
            return Ok(());
        }
        KernelMessage::ActorStepCompleted { step, .. } => {
            tracing::warn!(actor = %state.context.identity, ?step, "stale actor completion ignored");
        }
        settlement @ KernelMessage::ReconcileWorkbenchCancellation { .. } => {
            apply_hosted_settlement(state, settlement).await;
        }
        KernelMessage::DrainMailbox => {
            unreachable!("mailbox drain messages are normalized before dispatch")
        }
        KernelMessage::RouteReady { watch } => {
            match state.behavior.route(&state.context, watch).await {
                Ok(step) => finish_after_step(&myself, state, step).await,
                Err(error) => tracing::error!(?watch, %error, "watch continuation rejected"),
            }
        }
        KernelMessage::Resume { kind } => {
            start_kernel_task(&myself, state, |behavior, context| {
                behavior.dispatch_resume(context, kind)
            })
            .await;
            return Ok(());
        }
        KernelMessage::ExternalApplicationFailed { failure, reply } => {
            let detail = format!("native actor application failed: {}", failure.detail);
            let disposition = state
                .behavior
                .external_application_failed(&state.context, failure)
                .await;
            reply.send(disposition).ok();
            if disposition == ExternalFailureDisposition::Applied {
                fail_actor(&myself, state, detail).await;
            }
        }
        KernelMessage::Shutdown { terminal, reply } => {
            if let Some(replacement) = &mut state.replacement {
                replacement.shutdown_waiters.push(reply);
                return Ok(());
            }
            let terminal = finish_actor(&myself, state, Disposition::Stop(terminal)).await;
            reply.send(terminal).ok();
        }
    }
    maybe_drain(&myself, state).await;
    schedule_deferred_mailbox(&myself, state)?;
    Ok(())
}
impl<B> Actor for LocalActor<B>
where
    B: KernelBehavior,
{
    type Msg = KernelMessage;
    // Ractor carries startup state through its spawn and processing futures.
    // Keep the behavior and pending-task custody in one stable allocation.
    type State = Box<LocalActorState<B>>;
    type Arguments = LocalActorArguments<B>;

    async fn pre_start(
        &self,
        myself: RactorRef<Self::Msg>,
        arguments: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        let identity = arguments.identity;
        let context = std::sync::Arc::new(KernelContext {
            identity,
            terminal: arguments.terminal.clone(),
            spawn_ownership: arguments.spawn_ownership,
            myself: myself.clone(),
            lifecycle: arguments.lifecycle.clone(),
            directory: arguments.directory,
        });
        let startup_admission = arguments.startup_admission;
        let mut startup_refusal = arguments.startup_refusal;
        let mut state = Box::new(LocalActorState {
            replacement: None,
            drain: DrainState::Open,
            lifecycle: arguments.lifecycle,
            active_ingress: None,
            context,
            behavior: BehaviorSlot(Some(arguments.behavior)),
            abnormal_retirement: None,
            pending_tasks: HashMap::new(),
            next_task_generation: 0,
            pending_child_exits: Vec::new(),
            terminal: arguments.terminal,
            pending_cleanup: None,
            deferred_mailbox: VecDeque::new(),
            mailbox_drain_scheduled: false,
        });
        state.abnormal_retirement = Some(state.behavior.abnormal_retirement());
        state.behavior.observe_exit(&state.context);
        // Refused startup retains its actual cell without reopening a closing
        // coordinator. Ordinary startup still requires Starting admission.
        let attachment = if startup_refusal.is_some() {
            state
                .lifecycle
                .attach_cleanup_executor(state.context.myself.clone())
                .await
        } else {
            state
                .lifecycle
                .attach_executor(state.context.myself.clone())
                .await
        };
        if let Err(error) = attachment {
            // A seal may overtake ordinary startup. Record the cleanup cell
            // through the fenced path before settling its prepared resources.
            if startup_refusal.is_none() {
                if let Err(cleanup_error) = state
                    .lifecycle
                    .attach_cleanup_executor(state.context.myself.clone())
                    .await
                {
                    tracing::error!(%cleanup_error, "cleanup executor custody is unavailable");
                }
            }
            startup_refusal = Some(StartupFailureCause::Lifecycle(error));
        }
        if let Some(cause) = startup_refusal {
            finish_actor(
                &state.context.myself.clone(),
                &mut state,
                Disposition::Stop(ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: cause.to_string(),
                    diagnostic: None,
                }),
            )
            .await;
            return Err(Box::new(StartupRefusal {
                cause,
                cleanup: state.terminal.cleanup(),
            }));
        }
        let child = LocalActorRef::with_identity_admission(
            state.context.myself.clone(),
            state.terminal.clone(),
            state.context.identity,
            state.lifecycle.clone(),
        );
        if let Err(detail) = state
            .context
            .directory
            .register_executor(
                arguments.reservation,
                child.clone(),
                std::sync::Arc::downgrade(&state.context),
                state.context.spawn_ownership,
            )
            .await
        {
            finish_actor(
                &state.context.myself.clone(),
                &mut state,
                Disposition::Stop(ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: detail.to_string(),
                    diagnostic: None,
                }),
            )
            .await;
            return Err(Box::new(StartupRefusal {
                cause: StartupFailureCause::MembershipClosed,
                cleanup: state.terminal.cleanup(),
            }));
        }
        if let Some(admission) = startup_admission {
            if let Err(detail) = admission.admit(child) {
                finish_actor(
                    &state.context.myself.clone(),
                    &mut state,
                    Disposition::Stop(ActorTerminal {
                        kind: crate::ActorExitKind::Cancelled,
                        summary: detail.clone(),
                        diagnostic: None,
                    }),
                )
                .await;
                return Err(Box::new(StartupRefusal {
                    cause: StartupFailureCause::WorkerAdmission(detail),
                    cleanup: state.terminal.cleanup(),
                }));
            }
        }
        if !state.behavior.replacement_staged() {
            if let Some(terminal) = state.context.requested_shutdown() {
                finish_actor(
                    &state.context.myself.clone(),
                    &mut state,
                    Disposition::Stop(terminal),
                )
                .await;
                return Ok(state);
            }
        }
        match state.behavior.start(&state.context).await {
            Ok(KernelStep::Continue(())) => {}
            Ok(KernelStep::ContinueLater(())) => {
                state.context.myself.send_message(KernelMessage::Resume {
                    kind: crate::kernel::KernelResume::ContinueProgram,
                })?;
            }
            Ok(KernelStep::Stop { terminal, .. }) => {
                // Successful startup can finish immediately. Establish its
                // actual birth before cleanup records intent and closes the
                // lifecycle; an earlier external cutoff still refuses birth.
                let readiness = state.lifecycle.executor_started().await;
                let terminal = match &readiness {
                    Ok(()) => terminal,
                    Err(error) => state.context.requested_shutdown().unwrap_or_else(|| {
                        ActorTerminal::new(ActorExitKind::Cancelled, error.to_string())
                    }),
                };
                finish_actor(
                    &state.context.myself.clone(),
                    &mut state,
                    Disposition::Stop(terminal),
                )
                .await;
                if let Err(error) = readiness {
                    return Err(Box::new(StartupRefusal {
                        cause: StartupFailureCause::Lifecycle(error),
                        cleanup: state.terminal.cleanup(),
                    }));
                }
                return Ok(state);
            }
            Err(error) => {
                let terminal = ActorTerminal::failed(
                    format!("actor startup failed: {error}"),
                    error.diagnostic.clone(),
                );
                finish_actor(
                    &state.context.myself.clone(),
                    &mut state,
                    Disposition::Stop(terminal),
                )
                .await;
                return Err(Box::new(StartupRefusal {
                    cause: StartupFailureCause::Behavior(error),
                    cleanup: state.terminal.cleanup(),
                }));
            }
        }
        if !state.behavior.replacement_staged() {
            if let Some(terminal) = state.context.requested_shutdown() {
                finish_actor(
                    &state.context.myself.clone(),
                    &mut state,
                    Disposition::Stop(terminal),
                )
                .await;
            }
        }
        if let Err(error) = state.lifecycle.executor_started().await {
            finish_actor(
                &state.context.myself.clone(),
                &mut state,
                Disposition::Stop(ActorTerminal::new(
                    ActorExitKind::Cancelled,
                    error.to_string(),
                )),
            )
            .await;
            return Err(Box::new(StartupRefusal {
                cause: StartupFailureCause::Lifecycle(error),
                cleanup: state.terminal.cleanup(),
            }));
        }
        Ok(state)
    }

    /// The actor level of the run's span tree: one span per inbound
    /// dispatch. An actor runs in its own task, so this span is a root of the
    /// trace rather than a child of the tool call that sent the message; the
    /// cell span's `execution` is what joins the two.
    #[tracing::instrument(
        name = "actor",
        skip_all,
        fields(
            actor = %state.context.identity,
            incarnation = state.context.identity.incarnation.0,
            message = message.kind(),
        )
    )]
    // Every `reply.send(..)` below is a oneshot back to an RPC-style caller
    // (Call, Tool, Workbench, Drain, Shutdown, ...). A dropped receiver means
    // the caller already gave up (timed out, was cancelled, or its own actor
    // died) before this message finished processing; the state mutation this
    // arm performs already happened, so losing the reply loses only the
    // caller's *notification* of it, never the effect itself. `.ok()` is
    // therefore best-effort throughout this handler.
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let message = state.accept_message(message)?;
        let result = handle_executor_message(&myself, state, message).await;
        state.active_ingress.take();
        result
    }

    async fn handle_supervisor_evt(
        &self,
        _myself: RactorRef<Self::Msg>,
        event: SupervisionEvent,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let (cell, observed) = match event {
            SupervisionEvent::ActorStarted(_) | SupervisionEvent::ProcessGroupChanged(_) => {
                return Ok(());
            }
            SupervisionEvent::ActorTerminated(cell, _, reason) => {
                let summary = reason.unwrap_or_else(|| {
                    "linked child stopped without publishing a terminal result".into()
                });
                (cell, failed_terminal(summary))
            }
            SupervisionEvent::ActorFailed(cell, error) => (
                cell,
                failed_terminal(format!("linked child actor failed: {error}")),
            ),
        };
        let resource = state
            .context
            .owned_resource(cell.get_id())
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        if let Some(resource) = resource {
            if matches!(
                tokio::time::timeout(
                    Duration::from_secs(1),
                    (resource.cleanup)(ResourceCleanup::Observe)
                )
                .await,
                Ok(crate::CleanupComponentOutcome::Confirmed)
            ) {
                state
                    .context
                    .forget_resource(cell.get_id())
                    .await
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
            }
            return Ok(());
        }
        let child = state
            .context
            .children()
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .into_iter()
            .find(|child| child.address().get_id() == cell.get_id());
        let Some(child) = child else {
            // Cleanup forgets a child before its supervisor's final lifecycle
            // event can arrive; the late event carries nothing to act on.
            tracing::debug!(child = %cell.get_id(), "received lifecycle event for an already forgotten child");
            return Ok(());
        };
        if child.terminal().get().is_none() {
            publish_exit(child.terminal(), &observed, ExitAuthority::SupervisorForced);
        }
        let Some(terminal) = child.terminal().get() else {
            unreachable!("supervision publishes or observes the child terminal result");
        };
        let notice = ChildExitNotice {
            owner: state.context.identity,
            child,
            terminal,
        };
        if !state.pending_tasks.is_empty() {
            state.pending_child_exits.push(notice);
        } else {
            state.behavior.child_exited(notice);
        }
        Ok(())
    }
}

enum WorkbenchIngress {
    Notebook(crate::ActorWorkbenchInvocation),
    Expansion(crate::DisplayExpansionRequest),
}

enum WorkbenchStart {
    Started,
    Settled,
    Deferred,
}

fn start_workbench<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    invocation: crate::ActorWorkbenchInvocation,
    control: Option<Arc<crate::WorkbenchExecutionControl>>,
    reply: ractor::RpcReplyPort<crate::KernelWorkbenchReply>,
) -> WorkbenchStart {
    start_workbench_ingress(
        myself,
        state,
        WorkbenchIngress::Notebook(invocation),
        control,
        reply,
    )
}

fn start_workbench_ingress<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    ingress: WorkbenchIngress,
    control: Option<Arc<crate::WorkbenchExecutionControl>>,
    reply: ractor::RpcReplyPort<crate::KernelWorkbenchReply>,
) -> WorkbenchStart {
    assert!(
        state.pending_tasks.is_empty()
            || matches!(&ingress, WorkbenchIngress::Notebook(invocation) if can_admit_deferred_workbench(state, invocation)),
        "workbench admission requires an independent owned-task lane"
    );
    let control = control.unwrap_or_else(crate::WorkbenchExecutionControl::untracked);
    let ingress = match ingress {
        WorkbenchIngress::Notebook(invocation) => WorkbenchIngress::Notebook(
            invocation.issue_execution_identity(state.context.identity, &control),
        ),
        WorkbenchIngress::Expansion(request) => WorkbenchIngress::Expansion(request),
    };
    let control = Some(control);
    let Some(generation) = state.next_task_generation.checked_add(1) else {
        let failure = Err(KernelInvocationFailure::Failed {
            receipts: Vec::new(),
            actor: state.context.identity,
            detail: "actor step generation exhausted".into(),
            diagnostic: None,
        });
        if let Some(control) = control {
            control.settle_not_admitted(failure.clone());
            state.lifecycle.hosted_cell().complete(&control);
        }
        reply.send(failure).ok();
        return WorkbenchStart::Settled;
    };
    state.next_task_generation = generation;
    let execution = match &ingress {
        WorkbenchIngress::Notebook(invocation) => invocation.request().execution_id().cloned(),
        WorkbenchIngress::Expansion(_) => None,
    };
    let step = crate::WorkbenchStepKey::new(state.context.identity, generation, execution.clone());
    let concurrent = !state.pending_tasks.is_empty();
    let mut pending = PendingActorTask::Workbench(PendingWorkbench {
        _ingress: state.active_ingress.take(),
        step,
        reply,
        control: control.clone(),
        execution,
        serial: false,
        publication: matches!(&ingress, WorkbenchIngress::Notebook(invocation) if state.behavior.serializes_workbench_publication(invocation)),
        hosted_cell: Arc::clone(state.lifecycle.hosted_cell()),
    });
    let dispatch = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match ingress {
        WorkbenchIngress::Notebook(invocation) => {
            state
                .behavior
                .dispatch_workbench(&state.context, invocation, control)
        }
        WorkbenchIngress::Expansion(request) => WorkbenchDispatch::Owned(OwnedActorTask::serial(
            move |mut behavior: Box<B>, context| {
                Box::pin(async move {
                    let result = if control
                        .as_ref()
                        .is_some_and(|control| control.cancellation_requested())
                    {
                        Err(KernelInvocationFailure::Rejected {
                            receipts: Vec::new(),
                            actor: context.identity(),
                            detail: "display expansion was cancelled before admission".into(),
                            diagnostic: None,
                        })
                    } else {
                        behavior.expand_display(&context, request, control).await
                    };
                    (behavior, OwnedActorCompletion::new(move |_| result))
                })
            },
        )),
    })) {
        Ok(dispatch) => dispatch,
        Err(_) => {
            fail_unconfirmed_task(
                myself,
                state,
                pending,
                "workbench dispatch panicked; execution outcome is unconfirmed".into(),
            );
            return WorkbenchStart::Settled;
        }
    };
    let task = match dispatch {
        WorkbenchDispatch::Owned(task) => task,
        WorkbenchDispatch::Sequential {
            invocation,
            control,
            executor: _,
        } if concurrent => {
            if let Some(control) = pending
                .workbench()
                .and_then(|pending| pending.control.as_ref())
            {
                pending
                    .workbench()
                    .expect("workbench task")
                    .hosted_cell
                    .complete(control);
            }
            state.defer_front(KernelMessage::Workbench {
                invocation,
                control,
                reply: match pending {
                    PendingActorTask::Workbench(pending) => pending.reply,
                    PendingActorTask::Tool(_) => unreachable!("workbench admission"),
                    PendingActorTask::Kernel(_) => unreachable!("workbench admission"),
                },
            });
            return WorkbenchStart::Deferred;
        }
        WorkbenchDispatch::Sequential {
            invocation,
            control,
            executor,
        } => OwnedActorTask::serial(move |behavior, context| {
            executor(behavior, context, invocation, control)
        }),
    };
    if let Some(control) = pending
        .workbench()
        .and_then(|pending| pending.control.as_ref())
    {
        pending
            .workbench()
            .expect("workbench task")
            .hosted_cell
            .claim(control);
    }
    if let PendingActorTask::Workbench(workbench) = &mut pending {
        workbench.serial = task.is_serial();
    }
    let generation = pending.generation();
    let previous = state.pending_tasks.insert(generation, pending);
    assert!(previous.is_none(), "actor execution generation is unique");
    spawn_actor_task(myself, state, generation, task);
    WorkbenchStart::Started
}

fn has_independent_workbench_tasks<B: KernelBehavior>(state: &LocalActorState<B>) -> bool {
    !state.pending_tasks.is_empty()
        && state.behavior.0.is_some()
        && state.behavior.allows_independent_workbench_admission()
        && state.replacement.is_none()
        && !state.behavior.replacement_staged()
        && state.pending_tasks.values().all(|pending| {
            matches!(pending, PendingActorTask::Workbench(workbench) if !workbench.serial)
        })
}

fn can_admit_independent_workbench<B: KernelBehavior>(state: &LocalActorState<B>) -> bool {
    has_independent_workbench_tasks(state)
        && state.deferred_mailbox.iter().all(|message| {
            matches!(
                deferred_control(message),
                Some(DeferredControl::HostedSettlement)
            ) || matches!(message.payload(), KernelMessage::Workbench { invocation, .. }
                    if state.behavior.serializes_workbench_publication(&invocation))
        })
}

fn pending_cancellation<B: KernelBehavior>(
    state: &LocalActorState<B>,
    execution: &tidepool_runtime::session::WorkbenchExecutionId,
    invocation: Option<&exomonad_tool::ToolInvocationContext>,
) -> bool {
    let call = invocation
        .cloned()
        .map(crate::resident_tools::WorkbenchCallKey::from);
    state.pending_tasks.values().any(|pending| match pending {
        PendingActorTask::Workbench(pending) => {
            pending.execution.as_ref() == Some(execution)
                && pending
                    .control
                    .as_ref()
                    .and_then(|control| control.invocation.as_ref())
                    == call.as_ref()
        }
        PendingActorTask::Tool(pending) => {
            pending.step.request_execution() == Some(execution)
                && call
                    .as_ref()
                    .is_some_and(|call| pending.control.invocation.as_ref() == Some(call))
        }
        PendingActorTask::Kernel(_) => false,
    })
}

fn can_apply_independent_settlement<B: KernelBehavior>(
    state: &LocalActorState<B>,
    message: &KernelMessage,
) -> bool {
    if !has_independent_workbench_tasks(state) {
        return false;
    }
    match message.payload() {
        KernelMessage::ReplaceSpec { .. } => state.replacement.is_none()

            && !state.pending_tasks.values().any(|pending| {
                matches!(pending, PendingActorTask::Workbench(workbench) if workbench.publication)
            }),
        KernelMessage::ToolCompleted { boundary, .. }
        | KernelMessage::ToolAborted { boundary, .. }
        | KernelMessage::ReconcileWorkbenchBoundary { boundary, .. } => {
            !matches!(
                boundary,
                crate::ContextCheckpointBoundary::Route { .. }
            ) && !state
                .pending_tasks
                .values()
                .any(|pending| pending.matches_workbench_boundary(state.context.identity, boundary))
        }
        KernelMessage::ReconcileWorkbenchCancellation {
            execution,
            invocation,
            ..
        } => !pending_cancellation(state, execution, invocation.as_ref()),
        _ => false,
    }
}

/// Apply one exact hosted boundary on its serialized actor turn. Admission
/// beside parked cells proves that this boundary owns no pending execution;
/// stateful tools, kernel continuations and mailbox protocols stay exclusive.
async fn apply_hosted_settlement<B: KernelBehavior>(
    state: &mut LocalActorState<B>,
    message: KernelMessage,
) {
    match message {
        KernelMessage::ReplaceSpec { definition, reply } => {
            let result = state
                .behavior
                .replace_spec(&state.context, *definition)
                .await;
            reply.send(result).ok();
        }
        KernelMessage::ReconcileWorkbenchBoundary { boundary, reply } => {
            let outcome = state
                .behavior
                .reconcile_workbench_boundary(&state.context, boundary)
                .await
                .unwrap_or(crate::WorkbenchBoundaryReconciliation::Pending);
            reply.send(outcome).ok();
        }
        KernelMessage::ReconcileWorkbenchCancellation {
            execution,
            invocation,
            reply,
        } => {
            let outcome = state
                .behavior
                .reconcile_workbench_cancellation(execution, invocation);
            reply.send(outcome).ok();
        }
        KernelMessage::ToolCompleted { boundary, reply } => {
            let result = state
                .behavior
                .tool_completed(&state.context, boundary)
                .await
                .map(|()| serde_json::Value::Null)
                .map_err(|error| KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: state.context.identity,
                    detail: error.detail,
                    diagnostic: error.diagnostic,
                });
            reply.send(result).ok();
        }
        KernelMessage::ToolAborted { boundary, reply } => {
            let result = state
                .behavior
                .tool_aborted(&state.context, boundary)
                .await
                .map(|()| serde_json::Value::Null)
                .map_err(|error| KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: state.context.identity,
                    detail: error.detail,
                    diagnostic: error.diagnostic,
                });
            reply.send(result).ok();
        }
        _ => unreachable!("exact hosted settlement"),
    }
}

fn can_admit_deferred_workbench<B: KernelBehavior>(
    state: &LocalActorState<B>,
    invocation: &crate::ActorWorkbenchInvocation,
) -> bool {
    can_admit_independent_workbench(state)
        && (!state.behavior.serializes_workbench_publication(&invocation)
            || !state.pending_tasks.values().any(|pending| {
                matches!(pending, PendingActorTask::Workbench(workbench) if workbench.publication)
            }))
}

fn can_admit_workbench_request<B: KernelBehavior>(
    state: &LocalActorState<B>,
    invocation: &crate::ActorWorkbenchInvocation,
) -> bool {
    can_admit_deferred_workbench(state, &invocation)
        && (!state.behavior.serializes_workbench_publication(&invocation)
            || state.deferred_mailbox.is_empty())
}

fn start_tool<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    invocation: exomonad_tool::ToolInvocation,
    hosted_checkpoint_capture: Option<Arc<dyn crate::HostedCheckpointCapture>>,
    reply: ractor::RpcReplyPort<crate::KernelInvocationReply>,
) {
    assert!(
        state.pending_tasks.is_empty(),
        "tool admission is exclusive"
    );
    let control = crate::WorkbenchExecutionControl::from_invocation(invocation.context.clone());
    state.lifecycle.hosted_cell().claim(&control);
    let Some(generation) = state.next_task_generation.checked_add(1) else {
        settle_pending_tool(
            PendingTool {
                _ingress: state.active_ingress.take(),
                step: crate::WorkbenchStepKey::new(state.context.identity, u64::MAX, None),
                reply,
                control,
                hosted_cell: Arc::clone(state.lifecycle.hosted_cell()),
            },
            Err(KernelInvocationFailure::Failed {
                receipts: Vec::new(),
                actor: state.context.identity,
                detail: "actor step generation exhausted".into(),
                diagnostic: None,
            }),
        );
        return;
    };
    state.next_task_generation = generation;
    let execution = control.execution_id(state.context.identity);
    let pending = PendingActorTask::Tool(PendingTool {
        _ingress: state.active_ingress.take(),
        step: crate::WorkbenchStepKey::new(state.context.identity, generation, Some(execution)),
        reply,
        control: Arc::clone(&control),
        hosted_cell: Arc::clone(state.lifecycle.hosted_cell()),
    });
    let task = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.behavior.dispatch_tool(
            &state.context,
            invocation,
            hosted_checkpoint_capture,
            control,
        )
    })) {
        Ok(task) => task,
        Err(_) => {
            fail_unconfirmed_task(
                myself,
                state,
                pending,
                "tool dispatch panicked; invocation outcome is unconfirmed".into(),
            );
            return;
        }
    };
    let key = pending.generation();
    state.pending_tasks.insert(key, pending);
    spawn_actor_task(myself, state, generation, task);
}

async fn start_kernel_task<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    dispatch: impl FnOnce(&mut B, &KernelContext) -> Result<OwnedActorTask<B, ()>, KernelBehaviorError>,
) {
    let Some(generation) = state.next_task_generation.checked_add(1) else {
        fail_actor(myself, state, "actor step generation exhausted".into()).await;
        return;
    };
    state.next_task_generation = generation;
    assert!(
        state.pending_tasks.is_empty(),
        "kernel admission is exclusive"
    );
    let pending = PendingActorTask::Kernel(PendingKernel {
        _ingress: state.active_ingress.take(),
        step: crate::WorkbenchStepKey::new(state.context.identity, generation, None),
    });
    let key = pending.generation();
    state.pending_tasks.insert(key, pending);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        dispatch(&mut state.behavior, &state.context)
    })) {
        Ok(Ok(task)) => spawn_actor_task(myself, state, generation, task),
        Ok(Err(error)) => {
            state.pending_tasks.remove(&generation);
            fail_handler_with_error(myself, state, {
                let detail = format!("Resume dispatch failed: {error}");
                error.context(detail)
            })
            .await;
        }
        Err(_) => {
            let pending = state
                .pending_tasks
                .remove(&generation)
                .expect("admitted kernel step");
            fail_unconfirmed_task(
                myself,
                state,
                pending,
                "Resume dispatch panicked; cleanup is unconfirmed".into(),
            );
        }
    }
}

fn spawn_actor_task<B: KernelBehavior, T: Send + 'static>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    generation: u64,
    task: OwnedActorTask<B, T>,
) {
    let serial = task.is_serial();
    if let Some(PendingActorTask::Workbench(pending)) = state.pending_tasks.get_mut(&generation) {
        pending.serial = serial;
    }
    let step = state
        .pending_tasks
        .get(&generation)
        .expect("admitted task")
        .step()
        .clone();
    tracing::info!(target: "exomonad_actor::workbench_phase", ?step, phase = "task_dispatched", "actor phase");
    let myself = myself.clone();
    let worker = match task.into_execution() {
        ActorTaskExecution::Owned(run) => tokio::spawn(
            async move {
                match std::panic::AssertUnwindSafe(run).catch_unwind().await {
                    Ok(completion) => ActorTaskOutcome::Owned(completion),
                    Err(_) => ActorTaskOutcome::Lost("execution-owned actor task panicked".into()),
                }
            }
            .instrument(tracing::Span::current()),
        ),
        ActorTaskExecution::Serial(run) => {
            let context = Arc::clone(&state.context);
            let behavior = state
                .behavior
                .0
                .take()
                .expect("one serial actor continuation");
            tokio::spawn(
                async move {
                    match std::panic::AssertUnwindSafe(run(behavior, context))
                        .catch_unwind()
                        .await
                    {
                        Ok((behavior, completion)) => ActorTaskOutcome::Rejoined {
                            behavior,
                            completion,
                        },
                        Err(_) => {
                            ActorTaskOutcome::Lost("serial actor continuation panicked".into())
                        }
                    }
                }
                .instrument(tracing::Span::current()),
            )
        }
    };
    tokio::spawn(async move {
        let outcome: Box<dyn std::any::Any + Send> = match worker.await {
            Ok(outcome) => Box::new(outcome),
            Err(error) => Box::new(ActorTaskOutcome::<B, T>::Lost(error.to_string())),
        };
        if myself
            .send_message(KernelMessage::ActorStepCompleted {
                step: step.clone(),
                outcome,
            })
            .is_err()
        {
            tracing::warn!(
                ?step,
                "actor owner stopped before task completion was delivered"
            );
        }
    });
}

enum TaskApplyFailure {
    Invocation(KernelInvocationFailure),
    Unconfirmed(String),
}

/// Called only after the shared full-step fence. A transferred behavior must
/// not be restored by a stale completion or an outcome of a different kind.
async fn apply_actor_outcome<B: KernelBehavior, T: 'static>(
    state: &mut LocalActorState<B>,
    outcome: Box<dyn std::any::Any + Send>,
) -> Result<ActorAdvance<B, T>, TaskApplyFailure> {
    let outcome = outcome.downcast::<ActorTaskOutcome<B, T>>().map_err(|_| {
        TaskApplyFailure::Unconfirmed(
            "actor step returned a different behavior or output type".into(),
        )
    })?;
    let completion = match *outcome {
        ActorTaskOutcome::Rejoined {
            behavior,
            completion,
        } => {
            state.behavior.0 = Some(behavior);
            completion
        }
        ActorTaskOutcome::Owned(completion) => completion,
        ActorTaskOutcome::Lost(detail) => return Err(TaskApplyFailure::Unconfirmed(detail)),
    };
    match std::panic::AssertUnwindSafe(completion.finish(&mut state.behavior, &state.context))
        .catch_unwind()
        .await
    {
        Ok(result) => result.map_err(TaskApplyFailure::Invocation),
        Err(_) => Err(TaskApplyFailure::Unconfirmed(
            "actor completion panicked".into(),
        )),
    }
}

fn park_actor_task<B: KernelBehavior, T: Send + 'static>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    mut pending: PendingActorTask,
    task: OwnedActorTask<B, T>,
) {
    if task.is_serial() && !state.pending_tasks.is_empty() {
        drop(task);
        fail_unconfirmed_task(
            myself,
            state,
            pending,
            "serial actor continuation parked while independent workbench tasks remain active"
                .into(),
        );
        return;
    }
    let Some(generation) = state.next_task_generation.checked_add(1) else {
        drop(task);
        fail_unconfirmed_task(
            myself,
            state,
            pending,
            "actor step generation exhausted".into(),
        );
        return;
    };
    state.next_task_generation = generation;
    let next_step = pending.step().next_step(generation);
    match &mut pending {
        PendingActorTask::Workbench(pending) => pending.step = next_step,
        PendingActorTask::Tool(pending) => pending.step = next_step,
        PendingActorTask::Kernel(pending) => pending.step = next_step,
    }
    let execution_generation = pending.generation();
    state.pending_tasks.insert(execution_generation, pending);
    spawn_actor_task(myself, state, execution_generation, task);
}

async fn complete_actor_task<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    step: crate::WorkbenchStepKey,
    outcome: Box<dyn std::any::Any + Send>,
) {
    let execution_generation = step.execution_generation();
    if state
        .pending_tasks
        .get(&execution_generation)
        .is_none_or(|pending| pending.step() != &step)
    {
        tracing::warn!(actor = %state.context.identity, ?step, "stale actor completion ignored");
        return;
    }
    let pending = state
        .pending_tasks
        .remove(&execution_generation)
        .expect("matching pending actor task");
    tracing::info!(target: "exomonad_actor::workbench_phase", ?step, phase = "task_completion_admitted", "actor phase");
    match pending {
        PendingActorTask::Workbench(pending) => {
            match apply_actor_outcome::<B, WorkbenchResponse>(state, outcome).await {
                Ok(ActorAdvance::Park(task)) => {
                    park_actor_task(myself, state, PendingActorTask::Workbench(pending), task);
                    return;
                }
                Ok(ActorAdvance::Complete(step)) => {
                    settle_step(myself, state, step, |output| {
                        settle_pending_workbench(pending, Ok(output))
                    })
                    .await;
                }
                Err(TaskApplyFailure::Invocation(error)) => {
                    let retire = matches!(
                        &error,
                        KernelInvocationFailure::TerminalTransferFailed { .. }
                    );
                    let failure = KernelBehaviorError::with_diagnostic(
                        error.to_string(),
                        error.failure_diagnostic().cloned(),
                    );
                    settle_pending_workbench(pending, Err(error));
                    if retire {
                        fail_actor_with_error(myself, state, failure).await;
                        return;
                    }
                }
                Err(TaskApplyFailure::Unconfirmed(detail)) => {
                    fail_unconfirmed_task(
                        myself,
                        state,
                        PendingActorTask::Workbench(pending),
                        detail,
                    );
                    return;
                }
            }
        }
        PendingActorTask::Tool(pending) => {
            match apply_actor_outcome::<B, serde_json::Value>(state, outcome).await {
                Ok(ActorAdvance::Park(task)) => {
                    park_actor_task(myself, state, PendingActorTask::Tool(pending), task);
                    return;
                }
                Ok(ActorAdvance::Complete(step)) => {
                    settle_step(myself, state, step, |output| {
                        settle_pending_tool(pending, Ok(output))
                    })
                    .await;
                }
                Err(TaskApplyFailure::Invocation(error)) => {
                    let retire = matches!(
                        &error,
                        KernelInvocationFailure::TerminalTransferFailed { .. }
                    );
                    let failure = KernelBehaviorError::with_diagnostic(
                        error.to_string(),
                        error.failure_diagnostic().cloned(),
                    );
                    settle_pending_tool(pending, Err(error));
                    if retire {
                        fail_actor_with_error(myself, state, failure).await;
                        return;
                    }
                }
                Err(TaskApplyFailure::Unconfirmed(detail)) => {
                    fail_unconfirmed_task(myself, state, PendingActorTask::Tool(pending), detail);
                    return;
                }
            }
        }
        PendingActorTask::Kernel(pending) => {
            match apply_actor_outcome::<B, ()>(state, outcome).await {
                Ok(ActorAdvance::Park(task)) => {
                    park_actor_task(myself, state, PendingActorTask::Kernel(pending), task);
                    return;
                }
                Ok(ActorAdvance::Complete(step)) => finish_after_step(myself, state, step).await,
                Err(TaskApplyFailure::Invocation(error)) => {
                    let detail = format!("Resume failed: {error}");
                    fail_handler_with_error(
                        myself,
                        state,
                        error.into_behavior_error().context(detail),
                    )
                    .await;
                }
                Err(TaskApplyFailure::Unconfirmed(detail)) => {
                    fail_unconfirmed_task(myself, state, PendingActorTask::Kernel(pending), detail);
                    return;
                }
            }
        }
    }
    if state.pending_tasks.is_empty() && state.terminal.get().is_none() {
        for notice in std::mem::take(&mut state.pending_child_exits) {
            state.behavior.child_exited(notice);
        }
    }
    if state.pending_tasks.is_empty() {
        maybe_drain(myself, state).await;
    }
    if state.terminal.get().is_none() {
        if let Err(error) = schedule_deferred_mailbox(myself, state) {
            fail_actor(
                myself,
                state,
                format!("could not resume actor mailbox: {error}"),
            )
            .await;
        }
    }
}

async fn maybe_drain<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
) {
    if state.pending_tasks.is_empty()
        && state.replacement.is_none()
        && matches!(state.drain, DrainState::Draining)
        && state.deferred_mailbox.is_empty()
        && state.behavior.accepts_mailbox()
        && state.terminal.get().is_none()
    {
        match state.behavior.drain(&state.context).await {
            Ok(step) => finish_after_step(myself, state, step).await,
            Err(error) => {
                let detail = format!("actor drain failed: {error}");
                fail_handler_with_error(myself, state, error.context(detail)).await;
            }
        }
    }
}

fn fail_unconfirmed_task<B: KernelBehavior>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    pending: PendingActorTask,
    detail: String,
) {
    let failure = KernelInvocationFailure::Failed {
        receipts: Vec::new(),
        actor: state.context.identity,
        detail: detail.clone(),
        diagnostic: None,
    };
    match pending {
        PendingActorTask::Workbench(pending) => {
            if let Some(control) = pending.control.as_ref() {
                control.mark_unconfirmed();
            }
            settle_pending_workbench(pending, Err(failure));
        }
        PendingActorTask::Tool(pending) => {
            pending.control.mark_unconfirmed();
            settle_pending_tool(pending, Err(failure));
        }
        PendingActorTask::Kernel(_) => {}
    }

    state.lifecycle.close_abandoned();
    retain_unconfirmed_exit(&state.terminal, state.context.identity, &detail);
    state.retire_abnormal();
    myself.stop(Some(detail));
}

fn settle_pending_workbench(pending: PendingWorkbench, mut reply: crate::KernelWorkbenchReply) {
    if let Some(control) = pending.control {
        reply = if matches!(&reply, Err(KernelInvocationFailure::Rejected { .. })) {
            control.settle_not_admitted(reply)
        } else {
            control.settle_reply(reply)
        };
        pending.hosted_cell.complete(&control);
    }
    let delivered = pending.reply.send(reply).is_ok();
    tracing::info!(target: "exomonad_actor::workbench_phase", step = ?pending.step, delivered, phase = "reply_settled", "workbench phase");
}

pub(crate) fn tool_control_reply(
    reply: &crate::KernelInvocationReply,
) -> crate::KernelWorkbenchReply {
    match reply {
        Ok(value) => Ok(WorkbenchResponse {
            status: tidepool_runtime::session::WorkbenchRunStatus::Committed,
            summary: None,
            items: vec![tidepool_runtime::session::WorkbenchItemReceipt {
                presentation: None,
                index: 0,
                kind: None,
                span: None,
                source_items: Vec::new(),
                status: tidepool_runtime::session::WorkbenchItemStatus::Committed,
                output: value.to_string(),
                value: None,
                diagnostics: Vec::new(),
                failure_layer: None,
                warnings: Vec::new(),
                installed_bindings: Vec::new(),
                operations: Vec::new(),
                terminal_transfer: None,
            }],
            next_index: 1,
            total: 1,
            publication: None,
        }),
        Err(error) => Err(error.clone()),
    }
}

fn settle_pending_tool(pending: PendingTool, mut reply: crate::KernelInvocationReply) {
    if let Err(error) = pending.control.settle_reply(tool_control_reply(&reply)) {
        reply = Err(error);
    }
    pending.hosted_cell.complete(&pending.control);
    let delivered = pending.reply.send(reply).is_ok();
    tracing::info!(
        target: "exomonad_actor::workbench_phase",
        step = ?pending.step,
        delivered,
        phase = "tool_reply_settled",
        "actor phase"
    );
}

fn retain_unconfirmed_exit(terminal: &RetainedActorExit, actor: ActorRef, detail: &str) {
    let unconfirmed = crate::CleanupComponentOutcome::Unconfirmed(detail.into());
    terminal.retain_cleanup(crate::ResidentCleanupOutcome {
        actor,
        hook: unconfirmed.clone(),
        realm: unconfirmed.clone(),
        children: unconfirmed,
    });
    if terminal.get().is_none() {
        publish_exit(
            terminal,
            &failed_terminal(detail.into()),
            ExitAuthority::OwnerLostExecution,
        );
    }
}

/// Actor continuations and hosted work do not require a resident receiver.
/// Their queued forms retain the same admission boundary.
enum DeferredControl {
    ActorContinuation,
    Workbench,
    HostedInvocation,
    HostedSettlement,
    RouteSettlement,
    Shutdown,
}

fn deferred_control(message: &KernelMessage) -> Option<DeferredControl> {
    match message.payload() {
        // ContinueLater owns progress while the behavior has no mailbox
        // receiver. It remains exclusive until every parked task has settled.
        KernelMessage::Resume { .. } => Some(DeferredControl::ActorContinuation),
        KernelMessage::Workbench { .. }
        | KernelMessage::ExpandDisplay { .. }
        | KernelMessage::ReplaceSpec { .. } => Some(DeferredControl::Workbench),
        KernelMessage::Tool { .. } | KernelMessage::ToolWithHostedCheckpoint { .. } => {
            Some(DeferredControl::HostedInvocation)
        }
        KernelMessage::ToolCompleted {
            boundary: crate::ContextCheckpointBoundary::Route { .. },
            ..
        }
        | KernelMessage::ReconcileWorkbenchBoundary {
            boundary: crate::ContextCheckpointBoundary::Route { .. },
            ..
        } => Some(DeferredControl::RouteSettlement),
        KernelMessage::ToolCompleted { .. }
        | KernelMessage::ToolAborted { .. }
        | KernelMessage::ReconcileWorkbenchBoundary { .. }
        | KernelMessage::ReconcileWorkbenchCancellation { .. } => {
            Some(DeferredControl::HostedSettlement)
        }
        KernelMessage::Shutdown { .. } => Some(DeferredControl::Shutdown),
        _ => None,
    }
}

fn schedule_deferred_mailbox<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
) -> Result<(), ActorProcessingErr>
where
    B: KernelBehavior,
{
    let runnable_control = !state.behavior.replacement_staged()
        && state
            .deferred_mailbox
            .iter()
            .any(|message| deferred_control(message).is_some());
    let runnable = if state.pending_tasks.is_empty() {
        state.behavior.accepts_mailbox() || runnable_control
    } else {
        state.deferred_mailbox.iter().any(|message| {
            can_apply_independent_settlement(state, message)
                || matches!(message.payload(), KernelMessage::Workbench { invocation, .. }
                    if can_admit_deferred_workbench(state, &invocation))
        })
    };
    if state.replacement.is_none()
        && state.terminal.get().is_none()
        && runnable
        && !state.deferred_mailbox.is_empty()
        && !state.mailbox_drain_scheduled
    {
        state.mailbox_drain_scheduled = true;
        myself
            .send_message(KernelMessage::DrainMailbox)
            .map_err(|error| Box::new(error) as ActorProcessingErr)?;
    }
    Ok(())
}

/// Spawn one root through the same actor implementation used for children.
pub async fn spawn_local_actor<B>(
    name: Option<String>,
    behavior: B,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
{
    spawn_local_actor_in_incarnation(name, behavior, crate::Incarnation::FIRST).await
}

/// Spawn one root in an explicitly claimed durable host incarnation.
///
/// Ordinary embedders and tests can use [`spawn_local_actor`]. A host whose
/// actor IDs must remain exact across process restarts claims an incarnation
/// durably and supplies it here. Children inherit this value from their
/// parent, so authority cannot accidentally cross a restarted host boundary.
pub async fn spawn_local_actor_in_incarnation<B>(
    name: Option<String>,
    behavior: B,
    incarnation: crate::Incarnation,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
{
    let (directory, _control_task) = LocalActorDirectory::start().await?;
    spawn_local_actor_in_directory(name, behavior, incarnation, directory).await
}

/// Admit an independent root to an existing routing domain. Ractor still owns
/// supervision; sharing a directory does not make one root another's child.
pub(crate) async fn spawn_local_actor_in_directory<B>(
    name: Option<String>,
    behavior: B,
    incarnation: crate::Incarnation,
    directory: LocalActorDirectory,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
{
    let producer_directory = directory.clone();
    let operation: run_control::RootOperation = Box::new(move |_ticket| {
        Box::pin(async move {
            let result = async {
                let reservation = producer_directory
                    .reserve_existing_input(incarnation)
                    .await
                    .map_err(|error| ractor::SpawnErr::StartupFailed(error.into()))?;
                spawn_reserved_local_actor(name, behavior, reservation, producer_directory).await
            }
            .await;
            let settlement = match &result {
                Ok(_) => crate::CleanupComponentOutcome::Confirmed,
                Err(error)
                    if startup_cleanup(error).is_some_and(|cleanup| cleanup.is_confirmed()) =>
                {
                    crate::CleanupComponentOutcome::Confirmed
                }
                Err(error) => crate::CleanupComponentOutcome::Unconfirmed(format!(
                    "prepared actor startup cleanup: {error}"
                )),
            };
            (
                result
                    .map(|(actor, task)| run_control::RootAdmissionOutcome::Actor(actor, task))
                    .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>),
                settlement,
            )
        })
    });
    match directory
        .prepare_existing_input(operation)
        .await
        .map_err(|error| ractor::SpawnErr::StartupFailed(error.into()))?
    {
        Ok(run_control::RootAdmissionOutcome::Actor(actor, task)) => Ok((actor, task)),
        Err(error) => Err(KernelContext::preparation_spawn_failure(error)),
        _ => unreachable!("existing actor producer returns only actor outcomes"),
    }
}

/// Build admission state from the original identity issued by this directory.
pub(crate) async fn spawn_local_actor_in_directory_with_factory<B, F>(
    name: Option<String>,
    incarnation: crate::Incarnation,
    directory: LocalActorDirectory,
    build: F,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
    F: FnOnce(ActorRef) -> B,
{
    let reservation = directory
        .reserve(incarnation)
        .await
        .map_err(|error| ractor::SpawnErr::StartupFailed(error.into()))?;
    let identity = reservation.identity();
    spawn_reserved_local_actor(name, build(identity), reservation, directory).await
}

pub(crate) async fn spawn_local_actor_in_directory_with_identity<B>(
    name: Option<String>,
    behavior: B,
    identity: ActorRef,
    directory: LocalActorDirectory,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
{
    let reservation = directory
        .claim_exact(identity)
        .await
        .map_err(|error| ractor::SpawnErr::StartupFailed(error.into()))?;
    spawn_reserved_local_actor(name, behavior, reservation, directory).await
}

pub(crate) async fn spawn_reserved_local_actor<B>(
    name: Option<String>,
    behavior: B,
    reservation: run_control::ActorReservation,
    directory: LocalActorDirectory,
) -> Result<(LocalActorRef, ractor::concurrency::JoinHandle<()>), ractor::SpawnErr>
where
    B: KernelBehavior,
{
    let identity = reservation.identity();
    let startup_refusal = reservation
        .cleanup_only()
        .then_some(StartupFailureCause::MembershipClosed);
    let terminal = reservation.terminal().clone();
    let lifecycle = reservation.lifecycle().clone();
    let (address, task) = Actor::spawn(
        name,
        LocalActor::<B>(PhantomData),
        LocalActorArguments {
            spawn_ownership: SpawnOwnership::Independent,
            startup_refusal,
            behavior: Box::new(behavior),
            startup_admission: None,
            terminal: terminal.clone(),
            directory: directory.clone(),
            identity,
            lifecycle: lifecycle.clone(),
            reservation,
        },
    )
    .await?;
    let actor = LocalActorRef::with_identity_admission(address, terminal, identity, lifecycle);
    directory.observe_executor_linked(&actor);
    Ok((actor, task))
}

/// A handler failure pauses the actor so replacement can recover it in
/// place — unless a drain was already requested. Once draining, the owner
/// asked this actor to finish accepted work and exit; parking on a failure
/// instead would leave `drainActor >> awaitExit` waiting with no exit and no
/// error. Q1-B: a failing queued message behaves like a failing drain
/// continuation, which already fails outright.
async fn fail_handler_with_error<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    error: KernelBehaviorError,
) where
    B: KernelBehavior,
{
    if matches!(state.drain, DrainState::Open)
        && state
            .behavior
            .pause_failed_handler(&state.context, &error.detail)
            .await
    {
        return;
    }
    fail_actor_with_error(myself, state, error).await;
}

async fn fail_actor<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    detail: String,
) where
    B: KernelBehavior,
{
    fail_actor_with_error(myself, state, KernelBehaviorError::new(detail)).await;
}

async fn fail_actor_with_error<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    error: KernelBehaviorError,
) where
    B: KernelBehavior,
{
    finish_actor(
        myself,
        state,
        Disposition::Stop(ActorTerminal::failed(error.detail, error.diagnostic)),
    )
    .await;
}

async fn finish_after_step<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    step: KernelStep<()>,
) where
    B: KernelBehavior,
{
    settle_step(myself, state, step, |_| {}).await;
}

/// Settle the initiating boundary before applying the actor-owned disposition.
/// Calls, hosted tools, workbench requests, and cast/resume all share this one
/// ordering rule; adding a new transport must not reimplement it.
async fn settle_step<B, T>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    step: KernelStep<T>,
    settle: impl FnOnce(T),
) where
    B: KernelBehavior,
{
    let (output, terminal, resume) = step.into_parts();
    settle(output);
    if let Some(terminal) = terminal {
        finish_actor(myself, state, Disposition::Stop(terminal)).await;
    } else if resume {
        if let Err(error) = myself.send_message(KernelMessage::Resume {
            kind: crate::kernel::KernelResume::ContinueProgram,
        }) {
            fail_actor(
                myself,
                state,
                format!("could not schedule actor continuation: {error}"),
            )
            .await;
        }
    }
}

async fn finish_actor<B>(
    myself: &RactorRef<KernelMessage>,
    state: &mut LocalActorState<B>,
    disposition: Disposition,
) -> ActorTerminal
where
    B: KernelBehavior,
{
    if let Some(terminal) = state.terminal.get() {
        return terminal;
    }
    let requested = match &disposition {
        Disposition::Stop(terminal) => terminal.clone(),
        Disposition::Replaced { summary, .. } => ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: summary.clone(),
            diagnostic: None,
        },
    };
    // Record the actual terminal disposition before asynchronous lifecycle
    // closure. Source settlement cannot reopen admission in that closing gap.
    state.terminal.request_shutdown(requested);
    // Serialized mailbox execution closes completion admission here: queued
    // completion cannot run across this snapshot or after stopping the actor.

    let admission_cleanup = match state.lifecycle.close().await {
        Ok(()) => match state.lifecycle.wait_transactions().await {
            Ok(()) => crate::CleanupComponentOutcome::Confirmed,
            Err(error) => crate::CleanupComponentOutcome::Unconfirmed(format!(
                "lifecycle drain unavailable: {error}"
            )),
        },
        Err(error) => crate::CleanupComponentOutcome::Unconfirmed(format!(
            "lifecycle closure unavailable: {error}"
        )),
    };
    // Wait for admitted startup to register, then permanently reject creation,
    // including through cloned contexts and shutdown hooks.
    match disposition {
        Disposition::Stop(requested) => {
            let requested = requested.bound_diagnostic();
            // One shutdown deadline, computed once: hook admission and resource-scope
            // checkout race it directly, and children get the remainder minus
            // a margin so a child's own budget always expires first and it
            // reports its own `Unconfirmed` outcome instead of being killed.
            let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
            let children_budget = SHUTDOWN_BUDGET.saturating_sub(SHUTDOWN_CHILD_MARGIN);
            let children = combine_cleanup(
                shutdown_children(&state.context, requested.kind, children_budget).await,
                admission_cleanup,
            );
            let (hook, realm) = state
                .behavior
                .shutdown_components(&state.context, &requested, deadline)
                .await;
            let (children_snapshot, children) =
                final_children_cleanup(&state.context, children).await;
            // Q2-B: the exit kind is what was requested; cleanup uncertainty
            // is a separate, already-retained fact and never rewrites it.
            state.terminal.close_terminal_cleanup_admission();
            state.pending_cleanup = Some(crate::ResidentCleanupOutcome {
                actor: state.context.identity,
                hook,
                realm,
                children,
            });
            publish_exit(
                &state.terminal,
                &requested,
                ExitAuthority::Own {
                    children: children_snapshot.as_deref(),
                },
            );
            state.behavior.stopped(&state.context, &requested).await;
            state.lifecycle.retire_resident(requested.clone());
            state.lifecycle.executor_retired();
            state.terminal.retain_cleanup(
                state
                    .pending_cleanup
                    .take()
                    .expect("stopped cleanup receipt"),
            );
            state.abnormal_retirement.take();
            myself.stop(Some(requested.summary.clone()));
            requested
        }
        Disposition::Replaced { successor, summary } => {
            state.terminal.retain_successor(successor);
            let terminal = ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary,
                diagnostic: None,
            };
            // The RunControl transfer has acknowledged successor custody of
            // every child and resource before this call. The predecessor's
            // retained ingress and resource leases prevent retirement from
            // overtaking that ownership handoff.
            let (children_snapshot, children) =
                final_children_cleanup(&state.context, admission_cleanup).await;
            state.terminal.close_terminal_cleanup_admission();
            state.pending_cleanup = Some(crate::ResidentCleanupOutcome {
                actor: state.context.identity,
                hook: crate::CleanupComponentOutcome::Confirmed,
                realm: crate::CleanupComponentOutcome::Confirmed,
                children,
            });
            publish_exit(
                &state.terminal,
                &terminal,
                ExitAuthority::Own {
                    children: children_snapshot.as_deref(),
                },
            );
            state
                .behavior
                .replacement_retired(&state.context, &terminal);
            state.lifecycle.retire_resident(terminal.clone());
            state.lifecycle.executor_retired();
            state.terminal.retain_cleanup(
                state
                    .pending_cleanup
                    .take()
                    .expect("replacement cleanup receipt"),
            );
            state.abnormal_retirement.take();
            myself.stop(Some(terminal.summary.clone()));
            terminal
        }
    }
}

async fn final_children_cleanup(
    context: &KernelContext,
    prior: crate::CleanupComponentOutcome,
) -> (
    Result<Vec<LocalActorRef>, run_control::DirectoryError>,
    crate::CleanupComponentOutcome,
) {
    let snapshot = context.children().await;
    let cleanup = match &snapshot {
        Ok(_) => prior,
        Err(error) => {
            tracing::error!(%error, "child retirement observation is unavailable");
            combine_cleanup(
                prior,
                crate::CleanupComponentOutcome::Unconfirmed(format!(
                    "final child ownership observation is unavailable: {error}"
                )),
            )
        }
    };
    (snapshot, cleanup)
}

/// The only caller of [`RetainedActorExit::publish`] outside `termination`'s
/// own tests. `Own` asserts that every retained child already has an exit.
/// Lifecycle admission has closed and admitted creation and transfer work
/// has settled before RunControl supplies the child inventory. Child shutdown
/// or acknowledged successor ownership supplies the corresponding exits.
/// A violation does not withhold
/// publication — an owner with no exit at all is worse — it only records the
/// invariant break.
fn publish_exit(
    retained: &RetainedActorExit,
    terminal: &ActorTerminal,
    authority: ExitAuthority<'_>,
) {
    if let ExitAuthority::Own { children } = &authority {
        if let Ok(children) = children {
            let all_children_exited = children
                .iter()
                .all(|child| child.terminal().get().is_some());
            debug_assert!(
                all_children_exited,
                "actor published its own exit before every child had one: {terminal:?}"
            );
            if !all_children_exited {
                tracing::error!(
                    ?terminal,
                    "actor published its own exit before every child had an exit"
                );
            }
        }
    }
    if let Err(error) = retained.publish(terminal.clone()) {
        tracing::error!(?terminal, existing = ?error.existing, "actor terminal result published twice");
    }
}

fn failed_terminal(summary: String) -> ActorTerminal {
    ActorTerminal::failed(summary, None)
}

pub(crate) fn combine_cleanup(
    left: crate::CleanupComponentOutcome,
    right: crate::CleanupComponentOutcome,
) -> crate::CleanupComponentOutcome {
    use crate::CleanupComponentOutcome::*;
    match (left, right) {
        (Confirmed, value) | (value, Confirmed) => value,
        (Unconfirmed(a), Unconfirmed(b)) => Unconfirmed(format!("{a}; {b}")),
        (Unsupported, value) | (value, Unsupported) => match value {
            Unconfirmed(_) => value,
            _ => Unsupported,
        },
    }
}

// Cancellation records uncertainty before the producer drops its local lease.
struct StartupCustody {
    directory: LocalActorDirectory,
    parent: ActorRef,
    accounted: bool,
}
impl Drop for StartupCustody {
    fn drop(&mut self) {
        if !self.accounted {
            self.directory.retain_child_cleanup(
                self.parent,
                crate::CleanupComponentOutcome::Unconfirmed(
                    "child producer ended before registration; cleanup unavailable".into(),
                ),
            );
        }
    }
}

/// RunControl moves the actual supervision and cleanup ownership together.
async fn transfer_supervised_children(
    predecessor: &KernelContext,
    successor: &KernelContext,
) -> Result<(), run_control::DirectoryError> {
    predecessor
        .directory
        .transfer_children(predecessor.identity, successor.identity)
        .await
}

fn retained_child_cleanup(
    expected: ActorRef,
    cleanup: &crate::ResidentCleanupOutcome,
) -> crate::CleanupComponentOutcome {
    if cleanup.actor() == expected && cleanup.is_confirmed() {
        return crate::CleanupComponentOutcome::Confirmed;
    }
    let reason = if cleanup.actor() == expected {
        "cleanup is unconfirmed"
    } else {
        "cleanup receipt identity mismatch"
    };
    crate::CleanupComponentOutcome::Unconfirmed(format!(
        "child {expected:?} {reason}: receipt actor {:?}; hook={:?}; realm={:?}; children={:?}",
        cleanup.actor(),
        cleanup.hook(),
        cleanup.realm(),
        cleanup.children(),
    ))
}

async fn shutdown_children(
    context: &KernelContext,
    owner_exit: ActorExitKind,
    timeout: Duration,
) -> crate::CleanupComponentOutcome {
    let children = match context.children().await {
        Ok(children) => children,
        Err(error) => {
            return crate::CleanupComponentOutcome::Unconfirmed(format!(
                "child ownership is unavailable: {error}"
            ))
        }
    };
    let mut outcome = context.child_cleanup().await;
    let requested = ActorTerminal {
        kind: match owner_exit {
            ActorExitKind::Failed => ActorExitKind::Failed,
            ActorExitKind::Interrupted => ActorExitKind::Interrupted,
            ActorExitKind::Completed | ActorExitKind::Cancelled => ActorExitKind::Cancelled,
        },
        summary: "owner actor stopped".into(),
        diagnostic: None,
    };
    let batch = crate::kernel::RetirementBatch::issue(
        children
            .into_iter()
            .map(|child| (child, requested.clone()))
            .collect(),
    )
    .await;
    let resources = context.retire_resources(timeout).await;
    context.retain_child_startup_cleanup(resources);
    outcome = combine_cleanup(outcome, context.child_cleanup().await);
    let mut shutdowns = FuturesUnordered::new();
    for (child, requested) in batch.into_actors() {
        shutdowns.push(async move {
            let result =
                tokio::time::timeout(timeout, child.shutdown_with_cleanup(requested.clone())).await;
            match result {
                Ok(Ok(outcome)) => retained_child_cleanup(child.identity(), &outcome.cleanup),
                _ => {
                    if child.terminal().get().is_none() {
                        publish_exit(
                            child.terminal(),
                            &requested,
                            ExitAuthority::SupervisorForced,
                        );
                    }
                    child.address().kill();
                    crate::CleanupComponentOutcome::Unconfirmed(format!(
                        "child {:?} retirement failed or timed out; kill is not cleanup",
                        child.identity()
                    ))
                }
            }
        });
    }
    while let Some(child) = shutdowns.next().await {
        outcome = combine_cleanup(outcome, child);
    }
    outcome
}

#[cfg(test)]
mod reply_settlement_history;

#[cfg(test)]
mod tests {
    mod resident_registration {
        use super::*;
        use crate::DirectoryError;

        struct Fixture {
            directory: LocalActorDirectory,
            directory_task: ractor::concurrency::JoinHandle<()>,
            actor: LocalActorRef,
            actor_task: ractor::concurrency::JoinHandle<()>,
            peer: LocalActorRef,
            peer_task: ractor::concurrency::JoinHandle<()>,
            kernel: KernelContext,
            descriptor: crate::ActorDescriptor,
        }

        impl Fixture {
            async fn new() -> Self {
                let (directory, directory_task) = LocalActorDirectory::start().await.unwrap();
                let observations = Arc::new(Mutex::new(Vec::new()));
                let (actor, actor_task) = spawn_local_actor_in_directory(
                    None,
                    observed_probe(&observations),
                    crate::Incarnation::FIRST,
                    directory.clone(),
                )
                .await
                .unwrap();
                let kernel = observations.lock()[0].0.clone();
                let (peer, peer_task) = spawn_local_actor_in_directory(
                    None,
                    behavior(false).behavior,
                    crate::Incarnation::FIRST,
                    directory.clone(),
                )
                .await
                .unwrap();
                // This component registers metadata only. Native scope admission
                // and cleanup are exercised by the resident forest tests.
                let descriptor = crate::ActorDescriptor::new(
                    "registration",
                    crate::ActorPlacement {
                        session: tidepool_runtime::session::fresh_session_id(),
                        lexical_scope: tidepool_codegen::scope::ScopeId(0),
                        resource_scope: tidepool_codegen::suspension::RealmId::fresh(),
                    },
                );
                Self {
                    directory,
                    directory_task,
                    actor,
                    actor_task,
                    peer,
                    peer_task,
                    kernel,
                    descriptor,
                }
            }

            async fn observe(&self, expected: Option<&crate::ActorSessionContext>, control: bool) {
                assert_eq!(
                    self.kernel
                        .session_context(self.actor.identity())
                        .await
                        .unwrap()
                        .as_ref(),
                    expected
                );
                assert_eq!(
                    self.kernel
                        .authorize_control(self.peer.identity())
                        .await
                        .unwrap(),
                    control,
                    "forest authority must accompany the observed session"
                );
            }

            async fn finish(self) {
                for actor in [&self.actor, &self.peer] {
                    actor
                        .shutdown(ActorTerminal::new(ActorExitKind::Completed, "test done"))
                        .await
                        .unwrap();
                }
                self.actor_task.await.unwrap();
                self.peer_task.await.unwrap();
                self.directory.stop_owner_for_test().await;
                self.directory_task.await.unwrap();
            }
        }

        #[tokio::test]
        async fn registration_preserves_exact_context_after_admitted_waiter_drop() {
            let fixture = Fixture::new().await;
            let mut context = fixture.descriptor.session_context(fixture.actor.identity());
            let source = tempfile::tempdir().unwrap();
            // An actual selected source path can differ from deployment roots;
            // directory admission must retain it rather than reconstruct it.
            context.source_layer =
                crate::ActorSourceRoots::Deployment(vec![source.path().to_owned()].into());
            drop(fixture.kernel.register_resident(
                context.clone(),
                fixture.descriptor.clone(),
                true,
            ));
            fixture.observe(None, false).await;

            let mut abandoned = Box::pin(fixture.kernel.register_resident(
                context.clone(),
                fixture.descriptor.clone(),
                true,
            ));
            assert!(futures_util::poll!(abandoned.as_mut()).is_pending());
            drop(abandoned);
            // A FIFO observation follows the already enqueued mutation, even
            // though its completion reply no longer has a receiver.
            fixture.observe(Some(&context), true).await;
            fixture.finish().await;
        }

        #[tokio::test]
        async fn registration_refusals_preserve_both_directory_facts() {
            let fixture = Fixture::new().await;
            let context = fixture.descriptor.session_context(fixture.actor.identity());
            for changed in 0..7 {
                let mut mismatched = context.clone();
                match changed {
                    0 => mismatched.actor = fixture.peer.identity(),
                    1 => {
                        mismatched.placement.session = tidepool_runtime::session::fresh_session_id()
                    }
                    2 => mismatched.placement.lexical_scope = tidepool_codegen::scope::ScopeId(1),
                    3 => {
                        mismatched.placement.resource_scope =
                            tidepool_codegen::suspension::RealmId::fresh()
                    }
                    4 => mismatched.effect_policy = tidepool_effect::EffectRunPolicy::SuspendAll,
                    5 => {
                        mismatched.live_payload = tidepool_effect::LivePayloadPolicy::ValueField(0)
                    }
                    _ => mismatched.haskell_effects_alias = "'[]".into(),
                }
                assert_eq!(
                    fixture
                        .kernel
                        .register_resident(mismatched, fixture.descriptor.clone(), true)
                        .await,
                    Err(DirectoryError::ResidentContextMismatch {
                        actor: fixture.actor.identity()
                    })
                );
                fixture.observe(None, false).await;
            }
            fixture
                .kernel
                .register_resident(context.clone(), fixture.descriptor.clone(), true)
                .await
                .unwrap();
            let replacement = fixture
                .descriptor
                .clone()
                .with_supervisor_parent(fixture.peer.identity());
            assert_eq!(
                fixture
                    .kernel
                    .register_resident(context.clone(), replacement, false)
                    .await,
                Err(DirectoryError::AlreadyRegistered {
                    actor: fixture.actor.identity()
                })
            );
            fixture.observe(Some(&context), true).await;
            let stale = ActorRef {
                incarnation: crate::Incarnation(2),
                ..fixture.actor.identity()
            };
            assert_eq!(
                fixture
                    .directory
                    .register_resident(
                        stale,
                        fixture.descriptor.session_context(stale),
                        fixture.descriptor.clone(),
                        false
                    )
                    .await,
                Err(DirectoryError::Unauthorized { actor: stale })
            );
            fixture.observe(Some(&context), true).await;
            fixture.finish().await;
        }

        #[tokio::test]
        async fn seal_order_decides_complete_registration_or_unchanged_refusal() {
            for registration_first in [false, true] {
                let fixture = Fixture::new().await;
                let context = fixture.descriptor.session_context(fixture.actor.identity());
                let mut registration = Box::pin(fixture.kernel.register_resident(
                    context.clone(),
                    fixture.descriptor.clone(),
                    true,
                ));
                let mut seal = Box::pin(fixture.directory.seal());
                if registration_first {
                    assert!(futures_util::poll!(registration.as_mut()).is_pending());
                    assert!(futures_util::poll!(seal.as_mut()).is_pending());
                } else {
                    assert!(futures_util::poll!(seal.as_mut()).is_pending());
                    assert!(futures_util::poll!(registration.as_mut()).is_pending());
                }
                assert_eq!(
                    registration.await,
                    if registration_first {
                        Ok(())
                    } else {
                        Err(DirectoryError::Closed)
                    }
                );
                drop(seal.await.unwrap());
                fixture
                    .observe(registration_first.then_some(&context), registration_first)
                    .await;
                fixture.finish().await;
            }
        }
    }

    mod startup_history {
        use super::*;
        use proptest::prelude::*;
        use proptest::test_runner::{Config, FileFailurePersistence, TestCaseError, TestRunner};

        #[derive(Clone, Debug)]
        enum Operation {
            Spawn {
                parent: usize,
                independent: bool,
                terminal: bool,
            },
            DropUnpolled {
                parent: usize,
            },
            Retire {
                actor: usize,
            },
        }

        struct Birth {
            actor: LocalActorRef,
            context: KernelContext,
            parent: Option<usize>,
            live: bool,
        }

        async fn replay(operations: Vec<Operation>) {
            let observations = Arc::new(Mutex::new(Vec::new()));
            let (root, root_task) = spawn_local_actor(None, observed_probe(&observations))
                .await
                .unwrap();
            let mut births = vec![Birth {
                actor: root,
                context: observations.lock()[0].0.clone(),
                parent: None,
                live: true,
            }];
            for operation in operations {
                match operation {
                    Operation::Spawn {
                        parent,
                        independent,
                        terminal,
                    } => {
                        let parent = parent % births.len();
                        let before = observations.lock().len();
                        let mut probe = observed_probe(&observations);
                        if terminal {
                            probe.startup_terminal = Some(ActorTerminal::new(
                                ActorExitKind::Completed,
                                "history startup completion",
                            ));
                        }
                        let child = births[parent]
                            .context
                            .spawn_worker(
                                None,
                                probe,
                                if independent {
                                    crate::WorkerLifetime::RunOwned
                                } else {
                                    crate::WorkerLifetime::ActorOwned
                                },
                            )
                            .await;
                        assert_eq!(child.is_ok(), births[parent].live);
                        if let Ok(actor) = child {
                            assert_eq!(observations.lock().len(), before + 1);
                            let context = observations.lock().last().unwrap().0.clone();
                            assert_eq!(context.identity(), actor.identity());
                            births.push(Birth {
                                actor,
                                context,
                                parent: (!independent).then_some(parent),
                                live: !terminal,
                            });
                        } else {
                            assert_eq!(
                                observations.lock().len(),
                                before,
                                "refused startup cannot run the behavior"
                            );
                        }
                    }
                    Operation::DropUnpolled { parent } => {
                        let parent = parent % births.len();
                        let before = observations.lock().len();
                        drop(
                            births[parent]
                                .context
                                .spawn_child(None, observed_probe(&observations)),
                        );
                        assert_eq!(observations.lock().len(), before);
                    }
                    Operation::Retire { actor } => {
                        let actor = actor % births.len();
                        if births[actor].live {
                            births[actor]
                                .actor
                                .shutdown_with_cleanup(ActorTerminal {
                                    kind: ActorExitKind::Cancelled,
                                    summary: "history retirement".into(),
                                    diagnostic: None,
                                })
                                .await
                                .unwrap();
                            births[actor].live = false;
                            // The model uses only birth facts. It does not consult
                            // the kernel's supervision or cleanup registries.
                            for index in actor + 1..births.len() {
                                if births[index]
                                    .parent
                                    .is_some_and(|parent| !births[parent].live)
                                {
                                    births[index].live = false;
                                }
                            }
                        }
                    }
                }
                for (parent, birth) in births.iter().enumerate() {
                    for child in &births {
                        assert_eq!(
                            birth
                                .context
                                .owns_child(child.actor.identity())
                                .await
                                .unwrap(),
                            child.parent == Some(parent),
                            "retired children retain exact cleanup ownership"
                        );
                        let stale = ActorRef {
                            incarnation: crate::Incarnation(
                                child.actor.identity().incarnation.0 + 1,
                            ),
                            ..child.actor.identity()
                        };
                        assert!(!birth.context.owns_child(stale).await.unwrap());
                    }
                    assert_eq!(birth.actor.terminal().get().is_none(), birth.live);
                }
            }
            for birth in &births {
                if birth.actor.terminal().get().is_none() {
                    birth
                        .actor
                        .shutdown_with_cleanup(ActorTerminal {
                            kind: ActorExitKind::Cancelled,
                            summary: "history finished".into(),
                            diagnostic: None,
                        })
                        .await
                        .unwrap();
                }
            }
            root_task.await.unwrap();
        }

        fn histories(worker: bool, name: &'static str) {
            let mut config = Config::default();
            if std::env::var_os("PROPTEST_CASES").is_none() {
                config.cases = 24;
            }
            if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
                config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
            }
            let mut config = proptest::test_runner::contextualize_config(config);
            config.source_file = Some(file!());
            config.test_name = Some(name);
            let operations = prop_oneof![
                (0usize..8, any::<bool>(), any::<bool>()).prop_map(
                    |(parent, independent, terminal)| Operation::Spawn {
                        parent,
                        independent,
                        terminal,
                    }
                ),
                (0usize..8).prop_map(|parent| Operation::DropUnpolled { parent }),
                (0usize..8).prop_map(|actor| Operation::Retire { actor }),
            ];
            TestRunner::new(config)
                .run(&proptest::collection::vec(operations, 0..14), |tail| {
                    let mut operations = vec![
                        Operation::Spawn {
                            parent: 0,
                            independent: false,
                            terminal: false,
                        },
                        Operation::Spawn {
                            parent: 1,
                            independent: false,
                            terminal: false,
                        },
                        Operation::Spawn {
                            parent: 1,
                            independent: true,
                            terminal: false,
                        },
                        Operation::Spawn {
                            parent: 0,
                            independent: false,
                            terminal: true,
                        },
                        Operation::Spawn {
                            parent: 0,
                            independent: true,
                            terminal: true,
                        },
                        Operation::DropUnpolled { parent: 1 },
                        Operation::Retire { actor: 1 },
                        Operation::Spawn {
                            parent: 1,
                            independent: false,
                            terminal: false,
                        },
                    ];
                    operations.extend(tail);
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut builder = if worker {
                            let mut builder = tokio::runtime::Builder::new_multi_thread();
                            builder.worker_threads(2);
                            builder
                        } else {
                            tokio::runtime::Builder::new_current_thread()
                        };
                        let runtime = builder.enable_all().build().unwrap();
                        runtime.block_on(async {
                            tokio::time::timeout(Duration::from_secs(5), async {
                                if worker {
                                    tokio::spawn(replay(operations)).await.unwrap();
                                } else {
                                    replay(operations).await;
                                }
                            })
                            .await
                            .expect("bounded actor startup history");
                        });
                    }))
                    .map_err(|panic| {
                        let detail = panic
                            .downcast_ref::<String>()
                            .map(String::as_str)
                            .or_else(|| panic.downcast_ref::<&str>().copied())
                            .unwrap_or("non-string history failure");
                        TestCaseError::fail(detail.to_owned())
                    })
                })
                .unwrap();
        }

        #[test]
        fn generated_startup_histories_preserve_ownership_on_two_mib_current_thread() {
            std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn(|| {
                    histories(
                        false,
                        concat!(module_path!(),
                    "::generated_startup_histories_preserve_ownership_on_two_mib_current_thread"),
                    );
                })
                .unwrap()
                .join()
                .unwrap();
        }

        #[test]
        fn generated_startup_histories_preserve_ownership_on_tokio_workers() {
            histories(
                true,
                concat!(
                    module_path!(),
                    "::generated_startup_histories_preserve_ownership_on_tokio_workers"
                ),
            );
        }
    }

    use std::future::Future;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use crate::ActorLifecycle;
    use std::sync::Arc;

    use crate::WorkbenchRequest;
    use exomonad_tool::{ToolArguments, ToolInvocation, ToolInvocationContext};
    use parking_lot::Mutex;
    use tidepool_repr::SessionId;
    use tidepool_runtime::session::{WorkbenchResponse, WorkbenchRunStatus};
    use tokio::sync::{oneshot, Notify};

    use super::*;

    fn tool_invocation(name: &str) -> ToolInvocation {
        ToolInvocation {
            context: None,
            name: name.into(),
            arguments: ToolArguments::Structured(serde_json::Value::Object(serde_json::Map::new())),
        }
    }

    struct BehaviorCustodyProbe {
        addresses: Mutex<Vec<(&'static str, usize)>>,
        drops: AtomicUsize,
        entered: Notify,
        release: Notify,
        rejoined: Notify,
    }

    impl BehaviorCustodyProbe {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                addresses: Mutex::new(Vec::new()),
                drops: AtomicUsize::new(0),
                entered: Notify::new(),
                release: Notify::new(),
                rejoined: Notify::new(),
            })
        }
    }

    struct BehaviorCustody(Arc<BehaviorCustodyProbe>);

    impl Drop for BehaviorCustody {
        fn drop(&mut self) {
            self.0.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct ProbeBehavior {
        boxed_custody: Option<BehaviorCustody>,
        start_observations: Option<Arc<Mutex<Vec<(KernelContext, Option<ActorRef>)>>>>,
        cleanup_peers: Option<Arc<Mutex<Vec<LocalActorRef>>>>,
        replacement_staged: bool,
        startup_gate: Option<(Arc<Notify>, Arc<Notify>)>,
        startup_successor: Option<Arc<Mutex<Option<LocalActorRef>>>>,
        startup_terminal: Option<ActorTerminal>,
        calls: Arc<Mutex<Vec<&'static str>>>,
        mailbox_calls: Arc<Mutex<Vec<SessionId>>>,
        release_first: Arc<Notify>,
        fail_cast: bool,
        resume_failure: Option<KernelBehaviorError>,
        terminal_callbacks: Arc<Mutex<Vec<ActorTerminal>>>,
        mailbox_ready: bool,
        spawned_child: Arc<Mutex<Option<LocalActorRef>>>,
        child_exits: Arc<Mutex<Vec<ActorTerminal>>>,
        /// Behaviors for children spawned by successive `"spawn_queued"` tool
        /// invocations, consumed in order.
        pending_children: VecDeque<ProbeBehavior>,
        spawned_children: Arc<Mutex<Vec<LocalActorRef>>>,
        /// Overrides `shutdown_components` for the one-shutdown-deadline and
        /// Q2-B tests; `None` keeps the trait's default (delegate to
        /// `shutdown`, realm `Unsupported`).
        shutdown_override: Option<ShutdownOverride>,
        stopped_override: Option<StoppedOverride>,
        workbench_gate: Option<(Arc<Notify>, Arc<Notify>)>,
        workbench_panics: bool,
        owned_workbench: bool,
        independent_workbench_admission: bool,
        administrative_workbench_gate: Option<(Arc<Notify>, Arc<Notify>)>,
        owned_cleanup: Option<Arc<Notify>>,
        owned_finish_fails: bool,
        owned_successor_gate: Option<(Arc<Notify>, Arc<Notify>)>,
        owned_successor_source: Option<String>,
        owned_successor_panics: bool,
        dispatch_panics: bool,
        observed_execution_ids:
            Option<Arc<Mutex<Vec<Option<tidepool_runtime::session::WorkbenchExecutionId>>>>>,
        reconcile_retires_scope: bool,
        sequential_probe: Option<(Arc<AtomicUsize>, Arc<crate::WorkbenchExecutionControl>)>,
        kernel_probe: Option<KernelProbe>,
    }

    #[derive(Clone)]
    struct KernelProbe {
        first: (Arc<Notify>, Arc<Notify>),
        next: (Arc<Notify>, Arc<Notify>),
        abandoned: Arc<Notify>,
        panic_successor: bool,
    }

    #[derive(Clone)]
    enum ShutdownOverride {
        Fixed(
            crate::CleanupComponentOutcome,
            crate::CleanupComponentOutcome,
        ),
        HangRealmUntilDeadline,
        HangRealmForever(Arc<Notify>),
        Gate(Arc<Notify>, Arc<Notify>),
    }

    #[derive(Clone)]
    enum StoppedOverride {
        Gate(Arc<Notify>, Arc<Notify>),
        Panic,
    }

    impl ProbeBehavior {
        fn record_custody_address(&self, phase: &'static str) {
            if let Some(custody) = &self.boxed_custody {
                custody
                    .0
                    .addresses
                    .lock()
                    .push((phase, self as *const Self as usize));
            }
        }

        fn workbench(
            &mut self,
            _context: &KernelContext,
            invocation: crate::ActorWorkbenchInvocation,
            control: Option<std::sync::Arc<crate::WorkbenchExecutionControl>>,
        ) -> BoxFuture<'_, Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>> {
            let gate = if invocation.request().cell_source() == Some("serial-custody") {
                let (_, expected) = self.sequential_probe.as_ref().unwrap();
                assert!(Arc::ptr_eq(control.as_ref().unwrap(), expected));
                assert_eq!(
                    invocation.request().execution_id(),
                    Some(&tidepool_runtime::session::WorkbenchExecutionId::from_digest([29; 16]))
                );
                None
            } else {
                self.workbench_gate.clone()
            };
            let panics = self.workbench_panics;
            Box::pin(async move {
                self.calls.lock().push("workbench-start");
                if let Some((entered, release)) = gate {
                    entered.notify_one();
                    release.notified().await;
                }
                if panics {
                    panic!("workbench probe panic");
                }
                self.calls.lock().push("workbench-end");
                Ok(KernelStep::Continue(WorkbenchResponse {
                    status: WorkbenchRunStatus::Committed,
                    summary: None,
                    items: Vec::new(),
                    next_index: 0,
                    total: 0,
                    publication: None,
                }))
            })
        }
    }

    impl KernelBehavior for ProbeBehavior {
        fn allows_independent_workbench_admission(&self) -> bool {
            self.independent_workbench_admission
        }

        fn serializes_workbench_publication(
            &self,
            invocation: &crate::ActorWorkbenchInvocation,
        ) -> bool {
            matches!(
                invocation.request().cell_source(),
                Some("reload" | "serial-custody")
            )
        }

        fn replacement_staged(&self) -> bool {
            self.replacement_staged
        }

        fn activate_replacement<'a>(
            &'a mut self,
            _context: &'a KernelContext,
        ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async move {
                if !self.replacement_staged {
                    return Err(KernelBehaviorError {
                        detail: "probe is not staged".into(),
                        diagnostic: None,
                    });
                }
                self.replacement_staged = false;
                self.mailbox_ready = true;
                Ok(KernelStep::Continue(()))
            })
        }
        fn begin_drain(&mut self) -> Result<(), KernelBehaviorError> {
            Ok(())
        }

        fn shutdown_components<'a>(
            &'a mut self,
            context: &'a KernelContext,
            terminal: &'a ActorTerminal,
            deadline: tokio::time::Instant,
        ) -> BoxFuture<
            'a,
            (
                crate::CleanupComponentOutcome,
                crate::CleanupComponentOutcome,
            ),
        > {
            use crate::CleanupComponentOutcome::{Confirmed, Unconfirmed, Unsupported};
            match self.shutdown_override.clone() {
                None => Box::pin(async move {
                    let hook = match self.shutdown(context, terminal).await {
                        Ok(()) => Confirmed,
                        Err(error) => Unconfirmed(error.to_string()),
                    };
                    (hook, Unsupported)
                }),
                Some(ShutdownOverride::Fixed(hook, realm)) => {
                    self.calls.lock().push("shutdown");
                    Box::pin(async move { (hook, realm) })
                }
                Some(ShutdownOverride::HangRealmUntilDeadline) => {
                    self.calls.lock().push("shutdown");
                    Box::pin(async move {
                        let realm = match tokio::time::timeout_at(
                            deadline,
                            tokio::time::sleep(Duration::MAX),
                        )
                        .await
                        {
                            Ok(_) => Confirmed,
                            Err(_) => Unconfirmed(
                                "realm cleanup did not confirm before the shutdown deadline".into(),
                            ),
                        };
                        (Confirmed, realm)
                    })
                }
                Some(ShutdownOverride::HangRealmForever(notify)) => {
                    self.calls.lock().push("shutdown");
                    Box::pin(async move {
                        notify.notified().await;
                        (Confirmed, Confirmed)
                    })
                }
                Some(ShutdownOverride::Gate(entered, release)) => {
                    self.calls.lock().push("shutdown");
                    Box::pin(async move {
                        entered.notify_one();
                        release.notified().await;
                        (Confirmed, Confirmed)
                    })
                }
            }
        }

        fn drain<'a>(
            &'a mut self,
            _context: &'a KernelContext,
        ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
            self.calls.lock().push("drain");
            Box::pin(async {
                Ok(KernelStep::Stop {
                    output: (),
                    terminal: ActorTerminal {
                        kind: ActorExitKind::Completed,
                        summary: "drained".into(),
                        diagnostic: None,
                    },
                })
            })
        }
        fn accepts_mailbox(&self) -> bool {
            self.mailbox_ready
        }

        fn start(
            &mut self,
            context: &KernelContext,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            self.record_custody_address("start");
            let observations = self.start_observations.clone();
            let startup_successor = self.startup_successor.clone();
            let context = context.clone();
            let gate = self.startup_gate.clone();
            let terminal = self.startup_terminal.clone();
            Box::pin(async move {
                if let Some(observations) = &observations {
                    let supervisor = context.supervisor_identity().await.unwrap();
                    observations.lock().push((context.clone(), supervisor));
                }
                if let Some(successor) = startup_successor {
                    let child = context
                        .spawn_successor(observed_probe(observations.as_ref().unwrap()))
                        .await
                        .unwrap();
                    *successor.lock() = Some(child);
                }
                if let Some((entered, release)) = gate {
                    entered.notify_one();
                    release.notified().await;
                }
                Ok(match terminal {
                    Some(terminal) => KernelStep::Stop {
                        output: (),
                        terminal,
                    },
                    None => KernelStep::Continue(()),
                })
            })
        }

        fn dispatch_resume(
            &mut self,
            _context: &KernelContext,
            kind: crate::kernel::KernelResume,
        ) -> Result<OwnedActorTask<Self, ()>, KernelBehaviorError> {
            assert_eq!(kind, crate::kernel::KernelResume::ContinueProgram);
            self.record_custody_address("dispatch");
            if let Some(custody) = &self.boxed_custody {
                let observation = Arc::clone(&custody.0);
                return Ok(OwnedActorTask::serial(
                    move |behavior: Box<Self>, _context| {
                        Box::pin(async move {
                            behavior.record_custody_address("serial_started");
                            observation.entered.notify_one();
                            observation.release.notified().await;
                            behavior.record_custody_address("serial_resumed");
                            (
                                behavior,
                                OwnedActorCompletion::new(move |behavior: &mut Self| {
                                    behavior.record_custody_address("rejoined");
                                    observation.rejoined.notify_one();
                                    Ok(KernelStep::Continue(()))
                                }),
                            )
                        })
                    },
                ));
            }
            let Some(probe) = self.kernel_probe.clone() else {
                return Ok(OwnedActorTask::serial(
                    move |mut behavior: Box<Self>, context| {
                        Box::pin(async move {
                            let result = behavior.resume(&context).await.map_err(|error| {
                                KernelInvocationFailure::Failed {
                                    receipts: Vec::new(),
                                    actor: context.identity(),
                                    detail: error.detail,
                                    diagnostic: error.diagnostic,
                                }
                            });
                            (behavior, OwnedActorCompletion::new(move |_| result))
                        })
                    },
                ));
            };
            let abandoned = Arc::clone(&probe.abandoned);
            Ok(OwnedActorTask::new(Box::pin(async move {
                probe.first.0.notify_one();
                probe.first.1.notified().await;
                OwnedActorCompletion::advance(move |behavior: &mut Self, _| {
                    behavior.calls.lock().push("kernel-first");
                    Ok(ActorAdvance::Park(OwnedActorTask::new(Box::pin(
                        async move {
                            probe.next.0.notify_one();
                            probe.next.1.notified().await;
                            if probe.panic_successor {
                                panic!("kernel successor probe panic");
                            }
                            OwnedActorCompletion::advance(|behavior: &mut Self, context| {
                                behavior.calls.lock().push("kernel-last");
                                Ok(ActorAdvance::Complete(match context.requested_shutdown() {
                                    Some(terminal) => KernelStep::Stop {
                                        output: (),
                                        terminal,
                                    },
                                    None => KernelStep::Continue(()),
                                }))
                            })
                        },
                    ))))
                })
                .with_abandon_guard(ActorAbandonGuard::new(move || abandoned.notify_one()))
            })))
        }

        fn cast(
            &mut self,
            _context: &KernelContext,
            _sender: ActorRef,
            _request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            let fail = self.fail_cast;
            Box::pin(async move {
                if fail {
                    Err(KernelBehaviorError {
                        detail: "cast probe".into(),
                        diagnostic: None,
                    })
                } else {
                    Ok(KernelStep::Continue(()))
                }
            })
        }

        fn call(
            &mut self,
            _context: &KernelContext,
            _caller: ActorRef,
            _ancestry: crate::CallAncestry,
            request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<MailboxValue>, KernelBehaviorError>> {
            self.calls.lock().push("call");
            self.mailbox_calls.lock().push(request.session());
            Box::pin(async move { Ok(KernelStep::Continue(request)) })
        }

        fn tool<'a>(
            &'a mut self,
            context: &'a KernelContext,
            invocation: ToolInvocation,
            _hosted_checkpoint_capture: Option<Arc<dyn crate::HostedCheckpointCapture>>,
        ) -> BoxFuture<'a, Result<KernelStep<serde_json::Value>, KernelInvocationFailure>> {
            Box::pin(async move {
                let name = invocation.name;
                if name == "spawn" {
                    let child = context
                        .spawn_child(None, FailingChild)
                        .await
                        .map_err(|error| KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor: context.identity(),
                            detail: error.to_string(),
                            diagnostic: None,
                        })?;
                    *self.spawned_child.lock() = Some(child);
                } else if name == "spawn_queued" {
                    let Some(child_behavior) = self.pending_children.pop_front() else {
                        return Err(KernelInvocationFailure::Rejected {
                            receipts: Vec::new(),
                            actor: context.identity(),
                            detail: "no queued child behavior".into(),
                            diagnostic: None,
                        });
                    };
                    let child =
                        context
                            .spawn_child(None, child_behavior)
                            .await
                            .map_err(|error| KernelInvocationFailure::Failed {
                                receipts: Vec::new(),
                                actor: context.identity(),
                                detail: error.to_string(),
                                diagnostic: None,
                            })?;
                    self.spawned_children.lock().push(child);
                } else if name == "finish" {
                    return Ok(KernelStep::Stop {
                        output: serde_json::Value::String(name),
                        terminal: ActorTerminal {
                            kind: ActorExitKind::Completed,
                            summary: "finished through an agent tool".into(),
                            diagnostic: None,
                        },
                    });
                } else if name == "first" {
                    self.calls.lock().push("first-start");
                    self.release_first.notified().await;
                    self.calls.lock().push("first-end");
                } else if name == "defer" {
                    self.calls.lock().push("reply-ready");
                    return Ok(KernelStep::ContinueLater(serde_json::Value::String(name)));
                } else if name == "park-mailbox" {
                    self.calls.lock().push("park-mailbox");
                    self.mailbox_ready = false;
                } else if name == "unpark-mailbox" {
                    self.calls.lock().push("unpark-mailbox");
                    self.mailbox_ready = true;
                } else {
                    self.calls.lock().push("second");
                }
                Ok(KernelStep::Continue(serde_json::Value::String(name)))
            })
        }

        fn expand_display<'a>(
            &'a mut self,
            _context: &'a KernelContext,
            request: crate::DisplayExpansionRequest,
            _control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> BoxFuture<'a, Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>> {
            assert_eq!(
                request,
                crate::DisplayExpansionRequest {
                    identity: (11, 12, 13),
                    key: 14
                }
            );
            self.calls.lock().push("display-expansion");
            Box::pin(async {
                Ok(KernelStep::Continue(WorkbenchResponse {
                    status: WorkbenchRunStatus::Committed,
                    summary: None,
                    items: Vec::new(),
                    next_index: 1,
                    total: 1,
                    publication: None,
                }))
            })
        }

        fn reconcile_workbench_boundary<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: crate::ContextCheckpointBoundary,
        ) -> BoxFuture<'a, Result<crate::WorkbenchBoundaryReconciliation, KernelBehaviorError>>
        {
            Box::pin(async move {
                if self.reconcile_retires_scope {
                    self.calls.lock().push("boundary-retired");
                    Ok(crate::WorkbenchBoundaryReconciliation::Settled)
                } else {
                    Ok(crate::WorkbenchBoundaryReconciliation::Pending)
                }
            })
        }

        fn dispatch_workbench(
            &mut self,
            context: &KernelContext,
            invocation: crate::ActorWorkbenchInvocation,
            control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> WorkbenchDispatch<Self> {
            if let Some(observed) = &self.observed_execution_ids {
                observed
                    .lock()
                    .push(invocation.request().execution_id().cloned());
            }
            if self.dispatch_panics {
                panic!("workbench dispatch probe panic");
            }
            if invocation.request().cell_source() == Some("serial-custody") {
                self.sequential_probe
                    .as_ref()
                    .unwrap()
                    .0
                    .fetch_add(1, Ordering::SeqCst);
            }
            if !self.owned_workbench || invocation.request().cell_source() == Some("serial-custody")
            {
                return WorkbenchDispatch::Sequential {
                    invocation,
                    control,
                    executor: |mut behavior, context, invocation, control| {
                        Box::pin(async move {
                            let result = behavior.workbench(&context, invocation, control).await;
                            (behavior, OwnedActorCompletion::new(move |_| result))
                        })
                    },
                };
            }
            let calls = Arc::clone(&self.calls);
            let gate = if self.serializes_workbench_publication(&invocation) {
                self.administrative_workbench_gate.clone()
            } else {
                self.workbench_gate.clone()
            };
            let panics = self.workbench_panics;
            let cleanup = self.owned_cleanup.clone();
            let finish_fails = self.owned_finish_fails;
            let successor_gate = if self
                .owned_successor_source
                .as_deref()
                .is_none_or(|source| invocation.request().cell_source() == Some(source))
            {
                self.owned_successor_gate.clone()
            } else {
                None
            };
            let successor_panics = self.owned_successor_panics;
            let actor = context.identity;
            WorkbenchDispatch::Owned(OwnedWorkbenchTask::new(Box::pin(async move {
                let guard =
                    cleanup.map(|cleanup| WorkbenchAbandonGuard::new(move || cleanup.notify_one()));
                calls.lock().push("workbench-start");
                if let Some((entered, release)) = gate {
                    entered.notify_one();
                    release.notified().await;
                }
                if panics {
                    panic!("owned workbench probe panic");
                }
                if let Some((entered, release)) = successor_gate {
                    let completion =
                        OwnedWorkbenchCompletion::advance(move |behavior: &mut Self, _context| {
                            behavior.calls.lock().push("workbench-next-step");
                            Ok(WorkbenchAdvance::Park(OwnedWorkbenchTask::new(Box::pin(
                                async move {
                                    if let Some(control) = &control {
                                        control.arm_sleep();
                                    }
                                    entered.notify_one();
                                    match &control {
                                        Some(control) => tokio::select! {
                                            () = release.notified() => { control.finish_sleep(); }
                                            _ = control.wait_for_cancellation() => {
                                                control.acknowledge_cancellation();
                                            }
                                        },
                                        None => release.notified().await,
                                    }
                                    if successor_panics {
                                        panic!("owned successor probe panic");
                                    }
                                    OwnedWorkbenchCompletion::new(move |behavior: &mut Self| {
                                        behavior.calls.lock().push("workbench-end");
                                        Ok(KernelStep::Continue(WorkbenchResponse {
                                            status: WorkbenchRunStatus::Committed,
                                            summary: None,
                                            items: Vec::new(),
                                            next_index: 0,
                                            total: 0,
                                            publication: None,
                                        }))
                                    })
                                },
                            ))))
                        });
                    return match guard {
                        Some(guard) => completion.with_abandon_guard(guard),
                        None => completion,
                    };
                }
                let completion = OwnedWorkbenchCompletion::new(move |behavior: &mut Self| {
                    behavior.calls.lock().push("workbench-end");
                    if finish_fails {
                        return Err(KernelInvocationFailure::Failed {
                            receipts: Vec::new(),
                            actor,
                            detail: "owned completion probe failed".into(),
                            diagnostic: None,
                        });
                    }
                    Ok(KernelStep::Continue(WorkbenchResponse {
                        status: WorkbenchRunStatus::Committed,
                        summary: None,
                        items: Vec::new(),
                        next_index: 0,
                        total: 0,
                        publication: None,
                    }))
                });
                match guard {
                    Some(guard) => completion.with_abandon_guard(guard),
                    None => completion,
                }
            })))
        }

        fn tool_completed<'a>(
            &'a mut self,
            _context: &'a KernelContext,
            _boundary: crate::ContextCheckpointBoundary,
        ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
            Box::pin(async move {
                self.calls.lock().push("tool-completed");
                Ok(())
            })
        }

        fn resume(
            &mut self,
            _context: &KernelContext,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async move {
                self.calls.lock().push("resume-start");
                if let Some(error) = self.resume_failure.take() {
                    return Err(error);
                }
                self.release_first.notified().await;
                self.calls.lock().push("resume-end");
                Ok(KernelStep::Continue(()))
            })
        }

        fn external_application_failed(
            &mut self,
            _context: &KernelContext,
            _failure: ExternalApplicationFailure,
        ) -> BoxFuture<'_, ExternalFailureDisposition> {
            Box::pin(async { ExternalFailureDisposition::Applied })
        }

        fn shutdown(
            &mut self,
            _context: &KernelContext,
            terminal: &ActorTerminal,
        ) -> BoxFuture<'_, Result<(), KernelBehaviorError>> {
            self.record_custody_address("shutdown");
            let terminal = terminal.clone();
            Box::pin(async move {
                if let Some(peers) = &self.cleanup_peers {
                    for peer in peers.lock().iter() {
                        assert!(
                            peer.terminal().requested_shutdown().is_some(),
                            "peer cleanup before cancellation fence"
                        );
                    }
                }
                self.terminal_callbacks.lock().push(terminal);
                self.calls.lock().push("shutdown");
                Ok(())
            })
        }

        fn stopped(
            &mut self,
            _context: &KernelContext,
            terminal: &ActorTerminal,
        ) -> BoxFuture<'_, ()> {
            self.terminal_callbacks.lock().push(terminal.clone());
            match self.stopped_override.clone() {
                None => Box::pin(async {}),
                Some(StoppedOverride::Gate(entered, release)) => Box::pin(async move {
                    entered.notify_one();
                    release.notified().await;
                }),
                Some(StoppedOverride::Panic) => {
                    Box::pin(async { panic!("stopped projection lost its behavior owner") })
                }
            }
        }

        fn child_exited(&mut self, notice: ChildExitNotice) {
            self.child_exits.lock().push(notice.terminal);
        }
    }

    struct FailingChild;

    impl FailingChild {
        fn workbench<'a>(
            &'a mut self,
            context: &'a KernelContext,
            _invocation: crate::ActorWorkbenchInvocation,
            _control: Option<std::sync::Arc<crate::WorkbenchExecutionControl>>,
        ) -> BoxFuture<'a, Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>> {
            Box::pin(async move {
                Err(KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: context.identity(),
                    detail: "child has no workbench".into(),
                    diagnostic: None,
                })
            })
        }
    }

    impl KernelBehavior for FailingChild {
        fn start(
            &mut self,
            _context: &KernelContext,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async { Ok(KernelStep::Continue(())) })
        }

        fn cast(
            &mut self,
            _context: &KernelContext,
            _sender: ActorRef,
            _request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async {
                Err(KernelBehaviorError {
                    detail: "child failed".into(),
                    diagnostic: None,
                })
            })
        }

        fn call(
            &mut self,
            _context: &KernelContext,
            _caller: ActorRef,
            _ancestry: crate::CallAncestry,
            request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<MailboxValue>, KernelBehaviorError>> {
            Box::pin(async move { Ok(KernelStep::Continue(request)) })
        }

        fn tool<'a>(
            &'a mut self,
            context: &'a KernelContext,
            _invocation: ToolInvocation,
            _hosted_checkpoint_capture: Option<Arc<dyn crate::HostedCheckpointCapture>>,
        ) -> BoxFuture<'a, Result<KernelStep<serde_json::Value>, KernelInvocationFailure>> {
            Box::pin(async move {
                Err(KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: context.identity(),
                    detail: "child has no tool policy".into(),
                    diagnostic: None,
                })
            })
        }

        fn dispatch_workbench(
            &mut self,
            _context: &KernelContext,
            invocation: crate::ActorWorkbenchInvocation,
            control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> crate::WorkbenchDispatch<Self> {
            crate::WorkbenchDispatch::Sequential {
                invocation,
                control,
                executor: |mut behavior, context, invocation, control| {
                    Box::pin(async move {
                        let result = behavior.workbench(&context, invocation, control).await;
                        (behavior, crate::OwnedActorCompletion::new(move |_| result))
                    })
                },
            }
        }

        fn external_application_failed(
            &mut self,
            _context: &KernelContext,
            _failure: ExternalApplicationFailure,
        ) -> BoxFuture<'_, ExternalFailureDisposition> {
            Box::pin(async { ExternalFailureDisposition::Applied })
        }

        fn shutdown(
            &mut self,
            _context: &KernelContext,
            _terminal: &ActorTerminal,
        ) -> BoxFuture<'_, Result<(), KernelBehaviorError>> {
            Box::pin(async { Ok(()) })
        }

        fn stopped(
            &mut self,
            _context: &KernelContext,
            _terminal: &ActorTerminal,
        ) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn child_exited(&mut self, _notice: ChildExitNotice) {}
    }

    struct ProbeFixture {
        behavior: ProbeBehavior,
        calls: Arc<Mutex<Vec<&'static str>>>,
        mailbox_calls: Arc<Mutex<Vec<SessionId>>>,
        release: Arc<Notify>,
        spawned_child: Arc<Mutex<Option<LocalActorRef>>>,
        child_exits: Arc<Mutex<Vec<ActorTerminal>>>,
        terminal_callbacks: Arc<Mutex<Vec<ActorTerminal>>>,
    }

    fn behavior(fail_cast: bool) -> ProbeFixture {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mailbox_calls = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(Notify::new());
        let spawned_child = Arc::new(Mutex::new(None));
        let child_exits = Arc::new(Mutex::new(Vec::new()));
        let spawned_children = Arc::new(Mutex::new(Vec::new()));
        let terminal_callbacks = Arc::new(Mutex::new(Vec::new()));
        ProbeFixture {
            behavior: ProbeBehavior {
                boxed_custody: None,
                start_observations: None,
                cleanup_peers: None,
                replacement_staged: false,
                startup_gate: None,
                startup_successor: None,
                startup_terminal: None,
                calls: Arc::clone(&calls),
                mailbox_calls: Arc::clone(&mailbox_calls),
                release_first: Arc::clone(&release),
                fail_cast,
                resume_failure: None,
                terminal_callbacks: terminal_callbacks.clone(),
                mailbox_ready: true,
                spawned_child: Arc::clone(&spawned_child),
                child_exits: Arc::clone(&child_exits),
                pending_children: VecDeque::new(),
                spawned_children,
                shutdown_override: None,
                stopped_override: None,
                workbench_gate: None,
                workbench_panics: false,
                owned_workbench: false,
                independent_workbench_admission: false,
                administrative_workbench_gate: None,
                owned_cleanup: None,
                owned_finish_fails: false,
                owned_successor_gate: None,
                owned_successor_source: None,
                owned_successor_panics: false,
                dispatch_panics: false,
                observed_execution_ids: None,
                reconcile_retires_scope: false,
                sequential_probe: None,
                kernel_probe: None,
            },
            calls,
            mailbox_calls,
            release,
            spawned_child,
            child_exits,
            terminal_callbacks,
        }
    }

    fn send_workbench(actor: &LocalActorRef) -> oneshot::Receiver<crate::KernelWorkbenchReply> {
        send_workbench_request(actor, WorkbenchRequest::from_cell_input("pure ()"), None)
    }

    fn send_workbench_request(
        actor: &LocalActorRef,
        request: WorkbenchRequest,
        control: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> oneshot::Receiver<crate::KernelWorkbenchReply> {
        let (reply, receive) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Workbench {
                invocation: crate::ActorWorkbenchInvocation::unbound(request),
                control,
                reply: reply.into(),
            })
            .expect("queue workbench");
        receive
    }

    fn kernel_probe(panic_successor: bool) -> KernelProbe {
        KernelProbe {
            first: (Arc::new(Notify::new()), Arc::new(Notify::new())),
            next: (Arc::new(Notify::new()), Arc::new(Notify::new())),
            abandoned: Arc::new(Notify::new()),
            panic_successor,
        }
    }

    fn send_kernel_resume(actor: &LocalActorRef) {
        actor
            .address()
            .send_message(KernelMessage::Resume {
                kind: crate::kernel::KernelResume::ContinueProgram,
            })
            .expect("resume kernel continuation");
    }

    #[tokio::test]
    async fn hosted_tools_queued_during_kernel_continuation_settle_without_receiver() {
        struct UnavailableCapture;
        impl crate::HostedCheckpointCapture for UnavailableCapture {
            fn capture(
                &self,
                _: &str,
                _: &crate::ContextCheckpointBoundary,
            ) -> Result<crate::HostedCheckpointAttachment, crate::HostedCheckpointCaptureError>
            {
                Err(crate::HostedCheckpointCaptureError::Unavailable)
            }
        }

        let mut fixture = behavior(false);
        fixture.behavior.mailbox_ready = false;
        let probe = kernel_probe(false);
        fixture.behavior.kernel_probe = Some(probe.clone());
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        send_kernel_resume(&actor);
        probe.first.0.notified().await;
        let (plain_tx, mut plain_rx) = oneshot::channel();
        let (captured_tx, mut captured_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("plain"),
                reply: plain_tx.into(),
            })
            .unwrap();
        actor
            .address()
            .send_message(KernelMessage::ToolWithHostedCheckpoint {
                invocation: tool_invocation("captured"),
                capture: Arc::new(UnavailableCapture),
                reply: captured_tx.into(),
            })
            .unwrap();
        let workbench_control = crate::WorkbenchExecutionControl::untracked();
        let mut workbench_rx = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("pure ()"),
            Some(Arc::clone(&workbench_control)),
        );
        let (following_tx, mut following_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("following"),
                reply: following_tx.into(),
            })
            .unwrap();
        // The seal acknowledges all preceding deliveries while the continuation
        // remains exclusive. Their admission is rechecked when it finishes.
        actor.seal_hosted_work().await.unwrap();
        assert!(matches!(
            plain_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            captured_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            workbench_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            following_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        probe.first.1.notify_one();
        probe.next.0.notified().await;
        probe.next.1.notify_one();
        for receive in [plain_rx, captured_rx] {
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), receive).await.unwrap().unwrap(),
                Err(KernelInvocationFailure::Rejected { detail, .. })
                    if detail == "hosted work admission is sealed"
            ));
        }
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), workbench_rx).await.unwrap().unwrap(),
            Err(KernelInvocationFailure::Rejected { detail, .. })
                if detail == "hosted work admission is sealed"
        ));
        assert!(matches!(
            workbench_control.terminal_reply(),
            Some(Err(KernelInvocationFailure::Rejected { detail, .. }))
                if detail == "hosted work admission is sealed"
        ));
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), following_rx).await.unwrap().unwrap(),
            Err(KernelInvocationFailure::Rejected { detail, .. })
                if detail == "hosted work admission is sealed"
        ));
        assert_eq!(&*fixture.calls.lock(), &["kernel-first", "kernel-last"]);
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "tool continuation queue checked".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn serial_behavior_keeps_admission_allocation_and_discards_unmatched_rejoin_once() {
        let custody = BehaviorCustodyProbe::new();
        let mut probe = behavior(false).behavior;
        probe.boxed_custody = Some(BehaviorCustody(Arc::clone(&custody)));
        let boxed = Box::new(probe);
        let original_address = (&*boxed) as *const ProbeBehavior as usize;
        custody
            .addresses
            .lock()
            .push(("admission", original_address));
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let reservation = directory.reserve(crate::Incarnation::FIRST).await.unwrap();
        let identity = reservation.identity();
        let lifecycle = reservation.lifecycle().clone();
        let terminal = reservation.terminal().clone();
        let (address, task) = Actor::spawn(
            None,
            LocalActor::<ProbeBehavior>(PhantomData),
            LocalActorArguments {
                behavior: boxed,
                spawn_ownership: SpawnOwnership::Independent,
                startup_refusal: None,
                startup_admission: None,
                terminal: terminal.clone(),
                directory: directory.clone(),
                identity,
                lifecycle: lifecycle.clone(),
                reservation,
            },
        )
        .await
        .unwrap();
        let actor = LocalActorRef::with_identity_admission(address, terminal, identity, lifecycle);
        directory.observe_executor_linked(&actor);
        send_kernel_resume(&actor);
        tokio::time::timeout(Duration::from_secs(2), custody.entered.notified())
            .await
            .expect("serial task started");
        assert_eq!(custody.drops.load(Ordering::SeqCst), 0);

        let unmatched_custody = BehaviorCustodyProbe::new();
        let mut unmatched_behavior = behavior(false).behavior;
        unmatched_behavior.boxed_custody = Some(BehaviorCustody(Arc::clone(&unmatched_custody)));
        let unmatched_dropped = Arc::new(Notify::new());
        let notify = Arc::clone(&unmatched_dropped);
        let completion = OwnedActorCompletion::new(|_: &mut ProbeBehavior| {
            panic!("unmatched rejoin must not restore behavior or run its finalizer")
        })
        .with_abandon_guard(ActorAbandonGuard::new(move || notify.notify_one()));
        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(identity, 2, None),
                outcome: Box::new(ActorTaskOutcome::<ProbeBehavior, ()>::Rejoined {
                    behavior: Box::new(unmatched_behavior),
                    completion,
                }),
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), unmatched_dropped.notified())
            .await
            .unwrap();
        assert_eq!(unmatched_custody.drops.load(Ordering::SeqCst), 1);
        assert!(unmatched_custody.addresses.lock().is_empty());
        assert_eq!(custody.drops.load(Ordering::SeqCst), 0);
        custody.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), custody.rejoined.notified())
            .await
            .unwrap();
        actor
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "boxed custody finished",
            ))
            .await
            .unwrap();
        task.await.unwrap();
        let addresses = custody.addresses.lock();
        assert_eq!(
            addresses
                .iter()
                .map(|(phase, _)| *phase)
                .collect::<Vec<_>>(),
            [
                "admission",
                "start",
                "dispatch",
                "serial_started",
                "serial_resumed",
                "rejoined",
                "shutdown"
            ]
        );
        assert!(
            addresses
                .iter()
                .all(|(_, address)| *address == original_address),
            "behavior allocation moved across actor/task custody: {addresses:?}"
        );
        assert_eq!(custody.drops.load(Ordering::SeqCst), 1);
        assert_eq!(unmatched_custody.drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn actor_task_outcome_layout_is_independent_of_behavior_size() {
        type Resident = crate::resident_actor::ResidentKernelBehavior<
            frunk::HNil,
            tidepool_mcp::CapturedOutput,
        >;
        if std::env::var_os("TIDEPOOL_TIMING").is_some_and(|value| value == "1") {
            println!("ResidentKernelBehavior<HNil,CapturedOutput>={} ActorTaskOutcome<B,WorkbenchResponse>={} BehaviorSlot<B>={}",
                std::mem::size_of::<Resident>(),
                std::mem::size_of::<ActorTaskOutcome<Resident, WorkbenchResponse>>(),
                std::mem::size_of::<BehaviorSlot<Resident>>());
        }
        assert_eq!(
            std::mem::size_of::<ActorTaskOutcome<u8, WorkbenchResponse>>(),
            std::mem::size_of::<ActorTaskOutcome<[u8; 65536], WorkbenchResponse>>()
        );
    }

    #[tokio::test]
    async fn owned_kernel_steps_share_single_admission_and_fence_stale_completion() {
        let mut fixture = behavior(false);
        let probe = kernel_probe(false);
        fixture.behavior.kernel_probe = Some(probe.clone());
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        send_kernel_resume(&actor);
        probe.first.0.notified().await;
        let mut workbench = send_workbench(&actor);
        probe.first.1.notify_one();
        probe.next.0.notified().await;
        assert!(matches!(
            workbench.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let stale_dropped = Arc::new(Notify::new());
        let dropped = Arc::clone(&stale_dropped);
        let stale = OwnedWorkbenchCompletion::new(|_: &mut ProbeBehavior| {
            panic!("stale wrong-output completion must not apply");
        })
        .with_abandon_guard(ActorAbandonGuard::new(move || dropped.notify_one()));
        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(actor.identity(), 1, None),
                outcome: Box::new(WorkbenchTaskOutcome::Owned(stale)),
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), stale_dropped.notified())
            .await
            .unwrap();
        assert_eq!(&*fixture.calls.lock(), &["kernel-first"]);
        assert!(matches!(
            workbench.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        probe.next.1.notify_one();
        assert!(workbench.await.unwrap().is_ok());
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "kernel-first",
                "kernel-last",
                "workbench-start",
                "workbench-end"
            ]
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), probe.abandoned.notified())
                .await
                .is_err()
        );
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn owned_kernel_successor_panic_keeps_cleanup_unconfirmed() {
        let mut fixture = behavior(false);
        let probe = kernel_probe(true);
        fixture.behavior.kernel_probe = Some(probe.clone());
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        send_kernel_resume(&actor);
        probe.first.0.notified().await;
        probe.first.1.notify_one();
        probe.next.0.notified().await;
        probe.next.1.notify_one();
        tokio::time::timeout(Duration::from_secs(2), probe.abandoned.notified())
            .await
            .unwrap();
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        task.await.unwrap();
        assert!(matches!(
            actor.terminal().cleanup().unwrap().hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert_eq!(&*fixture.calls.lock(), &["kernel-first"]);
    }

    #[tokio::test]
    async fn owned_kernel_shutdown_keeps_queue_fenced_until_original_task_settles() {
        let mut fixture = behavior(false);
        let probe = kernel_probe(false);
        fixture.behavior.kernel_probe = Some(probe.clone());
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        send_kernel_resume(&actor);
        probe.first.0.notified().await;
        probe.first.1.notify_one();
        probe.next.0.notified().await;
        let mut workbench = send_workbench(&actor);
        let stopping = actor.clone();
        let shutdown = tokio::spawn(async move {
            stopping
                .shutdown(ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "stop during kernel continuation".into(),
                    diagnostic: None,
                })
                .await
        });
        tokio::time::timeout(
            Duration::from_secs(2),
            actor.terminal().wait_requested_shutdown(),
        )
        .await
        .unwrap();
        assert!(!shutdown.is_finished());
        assert!(matches!(
            workbench.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        probe.next.1.notify_one();
        assert_eq!(
            shutdown.await.unwrap().unwrap().kind,
            ActorExitKind::Cancelled
        );
        task.await.unwrap();
        assert!(workbench.await.is_err());
        assert_eq!(
            &*fixture.calls.lock(),
            &["kernel-first", "kernel-last", "shutdown"]
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), probe.abandoned.notified())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn sequential_dispatch_retains_exact_invocation_across_repeated_deferral() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let attempts = Arc::new(AtomicUsize::new(0));
        let control = crate::WorkbenchExecutionControl::untracked();
        fixture.behavior.sequential_probe = Some((attempts.clone(), control.clone()));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((entered.clone(), release.clone()));
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let first = send_workbench(&actor);
        entered.notified().await;
        let second = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("serial-custody").with_execution_id(
                tidepool_runtime::session::WorkbenchExecutionId::from_digest([29; 16]),
            ),
            Some(control.clone()),
        );
        for count in 1..=3 {
            tokio::time::timeout(Duration::from_secs(2), async {
                while attempts.load(Ordering::SeqCst) < count {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert_eq!(
                attempts.load(Ordering::SeqCst),
                count,
                "deferral awaits actual progress without spinning"
            );
            if count < 3 {
                actor
                    .address()
                    .send_message(KernelMessage::DrainMailbox)
                    .unwrap();
            }
        }
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        assert!(first.await.unwrap().is_ok());
        assert!(tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .unwrap()
            .unwrap()
            .is_ok());
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "workbench-start",
                "workbench-end",
                "workbench-start",
                "workbench-end"
            ]
        );
        assert!(control.terminal_reply().is_some());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn display_expansion_queues_behind_active_call_and_cancelled_callback_never_runs() {
        for cancel in [false, true] {
            let mut fixture = behavior(false);
            fixture.behavior.mailbox_ready = false;
            let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
            let (first_tx, first_rx) = oneshot::channel();
            actor
                .admit_mailbox(KernelMessage::Tool {
                    invocation: tool_invocation("first"),
                    reply: first_tx.into(),
                })
                .await
                .unwrap();
            let control = crate::WorkbenchExecutionControl::untracked();
            actor.hosted_cell().publish_transport(control.clone());
            let (reply, mut receive) = oneshot::channel();
            let expansion = crate::DisplayExpansionRequest {
                identity: (11, 12, 13),
                key: 14,
            };
            actor
                .submit_display_expansion(expansion, Some(control.clone()), reply.into())
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while !fixture.calls.lock().contains(&"first-start") {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(matches!(
                receive.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            assert!(!fixture.calls.lock().contains(&"display-expansion"));
            tokio::time::timeout(Duration::from_secs(2), actor.seal_hosted_work())
                .await
                .expect("seal remains responsive while the original call is parked")
                .expect("seal admits no later display expansion");
            let rejected_control = crate::WorkbenchExecutionControl::untracked();
            let (rejected_reply, rejected_receive) = oneshot::channel();
            assert_eq!(
                actor
                    .submit_display_expansion(
                        expansion,
                        Some(rejected_control.clone()),
                        rejected_reply.into(),
                    )
                    .await,
                Err(KernelCallFailure::MailboxClosed(actor.identity()))
            );
            assert!(
                tokio::time::timeout(Duration::from_secs(2), rejected_receive)
                    .await
                    .expect("refused admission releases its reply sender")
                    .is_err(),
                "refused admission issues no execution reply"
            );
            assert!(
                rejected_control.terminal_reply().is_none(),
                "never-admitted expansion has no actor-owned terminal result"
            );
            assert!(control.terminal_reply().is_none());
            assert!(!fixture.calls.lock().contains(&"display-expansion"));
            if cancel {
                assert!(control.request_cancellation());
            }
            fixture.release.notify_one();
            assert!(first_rx.await.unwrap().is_ok());
            let result = tokio::time::timeout(Duration::from_secs(2), receive)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(result.is_err(), cancel);
            assert_eq!(
                fixture
                    .calls
                    .lock()
                    .iter()
                    .filter(|call| **call == "display-expansion")
                    .count(),
                usize::from(!cancel)
            );
            assert!(control.terminal_reply().is_some());
            assert!(actor
                .hosted_cell()
                .find(|current| std::ptr::eq(current, control.as_ref()))
                .is_none());
            actor
                .shutdown(ActorTerminal {
                    kind: ActorExitKind::Completed,
                    summary: "done".into(),
                    diagnostic: None,
                })
                .await
                .unwrap();
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn workbench_keeps_control_responsive_and_serializes_notebook_calls() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([7; 16]);
        let first_control = crate::WorkbenchExecutionControl::untracked();
        let (first_tx, first) = oneshot::channel();
        actor
            .submit_workbench(
                crate::ActorWorkbenchInvocation::unbound(
                    WorkbenchRequest::from_cell_input("pure ()")
                        .with_execution_id(execution.clone()),
                ),
                Some(Arc::clone(&first_control)),
                first_tx.into(),
            )
            .await
            .expect("admit first notebook");
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("first notebook starts");
        let (reconcile_tx, reconcile_rx) = oneshot::channel();
        actor
            .lifecycle()
            .control(KernelMessage::ReconcileWorkbenchCancellation {
                execution: execution.clone(),
                invocation: None,
                reply: reconcile_tx.into(),
            })
            .await
            .expect("admit reconciliation of active notebook");
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), reconcile_rx)
                .await.expect("reconciliation remains responsive").expect("reconciliation"),
            crate::WorkbenchCancellationOutcome::Unconfirmed { execution: actual }
                if actual == execution
        ));
        let second_control = crate::WorkbenchExecutionControl::untracked();
        let (second_tx, mut second) = oneshot::channel();
        actor
            .submit_workbench(
                crate::ActorWorkbenchInvocation::unbound(WorkbenchRequest::from_cell_input(
                    "pure ()",
                )),
                Some(Arc::clone(&second_control)),
                second_tx.into(),
            )
            .await
            .expect("admit second notebook before seal");
        tokio::time::timeout(Duration::from_secs(2), actor.seal_hosted_work())
            .await
            .expect("seal remains responsive")
            .expect("seal while notebook runs");
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        assert!(matches!(
            second.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(first_control.terminal_reply().is_none());
        assert!(second_control.terminal_reply().is_none());

        let rejected_control = crate::WorkbenchExecutionControl::untracked();
        let (rejected_tx, rejected_rx) = oneshot::channel();
        assert_eq!(
            actor
                .submit_workbench(
                    crate::ActorWorkbenchInvocation::unbound(WorkbenchRequest::from_cell_input(
                        "pure ()"
                    )),
                    Some(Arc::clone(&rejected_control)),
                    rejected_tx.into(),
                )
                .await,
            Err(KernelCallFailure::MailboxClosed(actor.identity()))
        );
        assert!(
            rejected_rx.await.is_err(),
            "refused admission issues no execution reply"
        );
        assert!(
            rejected_control.terminal_reply().is_none(),
            "never-admitted work has no actor-owned terminal result"
        );

        release.notify_one();
        let first_response = tokio::time::timeout(Duration::from_secs(2), first)
            .await
            .expect("first notebook settles")
            .expect("first reply")
            .expect("first result");
        assert_eq!(first_response.status, WorkbenchRunStatus::Committed);
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("admitted second notebook starts after first settles");
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end", "workbench-start"]
        );
        assert!(matches!(
            second.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(first_control.terminal_reply(), Some(Ok(_))));
        assert!(second_control.terminal_reply().is_none());
        release.notify_one();
        let second_response = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("admitted second notebook settles after seal")
            .expect("second reply")
            .expect("second result");
        assert_eq!(second_response.status, WorkbenchRunStatus::Committed);
        assert!(matches!(second_control.terminal_reply(), Some(Ok(_))));
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "workbench-start",
                "workbench-end",
                "workbench-start",
                "workbench-end"
            ]
        );
        tokio::time::timeout(
            Duration::from_secs(2),
            actor.shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            }),
        )
        .await
        .expect("shutdown remains responsive")
        .expect("shutdown");
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("physical actor shutdown")
            .expect("actor task");
    }

    #[tokio::test]
    async fn second_workbench_starts_only_after_first_returns() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let first = send_workbench(&actor);
        entered.notified().await;
        let second = send_workbench(&actor);
        tokio::task::yield_now().await;
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        assert!(first.await.expect("first reply").is_ok());
        entered.notified().await;
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end", "workbench-start"]
        );
        release.notify_one();
        assert!(second.await.expect("second reply").is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn owned_successive_steps_fence_stale_completion_and_retain_terminal_reply() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        let first_entered = Arc::new(Notify::new());
        let first_release = Arc::new(Notify::new());
        let next_entered = Arc::new(Notify::new());
        let next_release = Arc::new(Notify::new());
        let cleaned = Arc::new(Notify::new());
        fixture.behavior.workbench_gate =
            Some((Arc::clone(&first_entered), Arc::clone(&first_release)));
        fixture.behavior.owned_successor_gate =
            Some((Arc::clone(&next_entered), Arc::clone(&next_release)));
        fixture.behavior.owned_cleanup = Some(Arc::clone(&cleaned));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([79; 16]);
        let control = crate::WorkbenchExecutionControl::untracked();
        let mut reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("two steps").with_execution_id(execution.clone()),
            Some(Arc::clone(&control)),
        );
        first_entered.notified().await;
        first_release.notify_one();
        next_entered.notified().await;
        assert!(matches!(
            reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(control.terminal_reply().is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), cleaned.notified())
                .await
                .is_err()
        );
        let stale_dropped = Arc::new(Notify::new());
        let notify = Arc::clone(&stale_dropped);
        let stale = OwnedWorkbenchCompletion::new(|_: &mut ProbeBehavior| {
            panic!("stale finalizer must never execute")
        })
        .with_abandon_guard(WorkbenchAbandonGuard::new(move || notify.notify_one()));
        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(actor.identity(), 1, Some(execution.clone())),
                outcome: Box::new(WorkbenchTaskOutcome::Owned(stale)),
            })
            .expect("stale first-step completion");
        tokio::time::timeout(Duration::from_secs(2), stale_dropped.notified())
            .await
            .expect("stale cleanup claim dropped");
        assert!(control.terminal_reply().is_none());
        control.request_cancellation();
        let response = reply
            .await
            .expect("terminal reply")
            .expect("terminal result");
        assert_eq!(response.status, WorkbenchRunStatus::Committed);
        assert!(matches!(
            control.cancellation_outcome(execution, Ok(response)),
            crate::WorkbenchCancellationOutcome::Cancelled { .. }
        ));
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-next-step", "workbench-end"]
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), cleaned.notified())
                .await
                .is_err()
        );
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn owned_successor_panic_abandons_transferred_cleanup_claim() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.owned_successor_panics = true;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let cleaned = Arc::new(Notify::new());
        fixture.behavior.owned_successor_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        fixture.behavior.owned_cleanup = Some(Arc::clone(&cleaned));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let reply = send_workbench(&actor);
        entered.notified().await;
        release.notify_one();
        assert!(matches!(
            reply.await.expect("reply"),
            Err(KernelInvocationFailure::Failed { .. })
        ));
        tokio::time::timeout(Duration::from_secs(2), cleaned.notified())
            .await
            .expect("successor drops exact cleanup claim");
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        task.await.expect("actor task");
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
    }

    #[tokio::test]
    async fn execution_owned_workbench_settles_exact_step_before_next_admission() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([77; 16]);
        let first = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("first").with_execution_id(execution.clone()),
            None,
        );
        entered.notified().await;
        let second = send_workbench(&actor);
        let (cancel_tx, cancel_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ReconcileWorkbenchCancellation {
                invocation: None,
                execution: execution.clone(),
                reply: cancel_tx.into(),
            })
            .expect("reconcile pending execution");
        assert!(matches!(
            cancel_rx.await.expect("cancellation reply"),
            crate::WorkbenchCancellationOutcome::Unconfirmed { execution: found }
                if found == execution
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        assert!(first.await.expect("first reply").is_ok());
        entered.notified().await;
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end", "workbench-start"]
        );
        release.notify_one();
        assert!(second.await.expect("second reply").is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "workbench-start",
                "workbench-end",
                "workbench-start",
                "workbench-end",
                "shutdown",
            ]
        );
    }

    mod execution_identity_history;

    #[tokio::test]
    async fn independent_workbench_admission_fences_parked_execution_by_full_step() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let parked = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        fixture.behavior.owned_successor_gate = Some((Arc::clone(&parked), Arc::clone(&resume)));
        fixture.behavior.owned_successor_source = Some("A".into());
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");

        let first_execution =
            tidepool_runtime::session::WorkbenchExecutionId::from_digest([81; 16]);
        let mut first = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("A").with_execution_id(first_execution.clone()),
            None,
        );
        parked.notified().await;

        let second_execution =
            tidepool_runtime::session::WorkbenchExecutionId::from_digest([82; 16]);
        let second = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("B").with_execution_id(second_execution),
            None,
        );
        assert!(second.await.expect("second reply").is_ok());
        assert!(matches!(
            first.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(actor.identity(), 1, Some(first_execution)),
                outcome: Box::new(()),
            })
            .expect("queue stale pre-park step");
        tokio::task::yield_now().await;
        assert!(matches!(
            first.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        resume.notify_one();
        assert!(first.await.expect("resumed first reply").is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn administrative_workbench_serializes_reload_without_blocking_cells() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let parked = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        fixture.behavior.owned_successor_gate = Some((parked.clone(), resume.clone()));
        fixture.behavior.owned_successor_source = Some("A".into());
        let reload_started = Arc::new(Notify::new());
        let reload_release = Arc::new(Notify::new());
        fixture.behavior.administrative_workbench_gate =
            Some((reload_started.clone(), reload_release.clone()));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let first = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("A"), None);
        parked.notified().await;
        let reload =
            send_workbench_request(&actor, WorkbenchRequest::from_cell_input("reload"), None);
        reload_started.notified().await;
        let next_reload =
            send_workbench_request(&actor, WorkbenchRequest::from_cell_input("reload"), None);
        let third = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("C"), None);
        assert!(tokio::time::timeout(Duration::from_secs(2), third)
            .await
            .expect("third cell progresses around reloads")
            .expect("third reply")
            .is_ok());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), reload_started.notified())
                .await
                .is_err(),
            "the second reload must not start before the first settles"
        );
        reload_release.notify_one();
        assert!(reload.await.expect("first reload reply").is_ok());
        tokio::time::timeout(Duration::from_secs(2), reload_started.notified())
            .await
            .expect("queued reload starts while A remains parked");
        let fourth = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("D"), None);
        assert!(tokio::time::timeout(Duration::from_secs(2), fourth)
            .await
            .expect("fourth cell progresses")
            .expect("fourth reply")
            .is_ok());
        reload_release.notify_one();
        assert!(next_reload.await.expect("second reload reply").is_ok());
        resume.notify_one();
        assert!(first.await.expect("resumed first reply").is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn queued_administrative_workbench_runs_without_a_mailbox_receiver() {
        let mut fixture = behavior(false);
        fixture.behavior.mailbox_ready = false;
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let reload_started = Arc::new(Notify::new());
        let reload_release = Arc::new(Notify::new());
        fixture.behavior.administrative_workbench_gate =
            Some((reload_started.clone(), reload_release.clone()));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let first =
            send_workbench_request(&actor, WorkbenchRequest::from_cell_input("reload"), None);
        reload_started.notified().await;
        let second =
            send_workbench_request(&actor, WorkbenchRequest::from_cell_input("reload"), None);
        let control = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("C"), None);
        assert!(tokio::time::timeout(Duration::from_secs(2), control)
            .await
            .expect("cell progresses beside the sole reload")
            .expect("cell reply")
            .is_ok());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), reload_started.notified())
                .await
                .is_err(),
            "queued reload preserves the administrative publication boundary"
        );
        reload_release.notify_one();
        assert!(first.await.expect("first reload settles").is_ok());
        tokio::time::timeout(Duration::from_secs(2), reload_started.notified())
            .await
            .expect("queued reload starts after the last task settles without a mailbox receiver");
        reload_release.notify_one();
        assert!(second.await.expect("second reload settles").is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn settled_workbench_acknowledges_while_another_execution_stays_parked() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let parked = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        fixture.behavior.owned_successor_gate = Some((parked.clone(), resume.clone()));
        fixture.behavior.owned_successor_source = Some("A".into());
        let calls = fixture.calls.clone();
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let invocation = ToolInvocationContext::external(
            "ack-thread".into(),
            "A".into(),
            "A".into(),
            Some("A".into()),
            None,
        );
        let control = crate::WorkbenchExecutionControl::from_invocation(Some(invocation));
        let execution = control.execution_id(actor.identity());
        let first = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("A").with_execution_id(execution.clone()),
            Some(control),
        );
        parked.notified().await;
        let (own_tx, mut own_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: crate::ContextCheckpointBoundary::external(
                    "ack-thread".into(),
                    "A".into(),
                    "A".into(),
                ),
                reply: own_tx.into(),
            })
            .expect("queue A's own completion");
        let (execution_ack_tx, mut execution_ack_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: crate::ContextCheckpointBoundary::Execution {
                    actor_id: actor.identity().id.0,
                    incarnation: actor.identity().incarnation.0,
                    execution_id: execution,
                },
                reply: execution_ack_tx.into(),
            })
            .expect("queue A's exact execution completion");
        let second = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("B"), None);
        assert!(tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("B progresses past A's pending acknowledgement")
            .expect("B reply")
            .is_ok());
        let (ack_tx, ack_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: crate::ContextCheckpointBoundary::external(
                    "ack-thread".into(),
                    "B".into(),
                    "B".into(),
                ),
                reply: ack_tx.into(),
            })
            .expect("acknowledge settled B");
        assert!(tokio::time::timeout(Duration::from_secs(2), ack_rx)
            .await
            .expect("B acknowledgement ignores unrelated A")
            .expect("ack reply")
            .is_ok());
        let third = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("C"), None);
        assert!(tokio::time::timeout(Duration::from_secs(2), third)
            .await
            .expect("C progresses")
            .expect("C reply")
            .is_ok());
        assert!(
            matches!(own_rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
            "A's own completion stays fenced"
        );
        assert!(
            matches!(
                execution_ack_rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ),
            "A's exact execution completion stays fenced"
        );
        assert_eq!(
            calls
                .lock()
                .iter()
                .filter(|call| **call == "tool-completed")
                .count(),
            1
        );
        let (route_tx, mut route_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ReconcileWorkbenchBoundary {
                boundary: crate::ContextCheckpointBoundary::Route {
                    actor_id: actor.identity().id.0,
                    incarnation: actor.identity().incarnation.0,
                    watch_id: 7,
                },
                reply: route_tx.into(),
            })
            .expect("queue exclusive route reconciliation");
        let mut fourth =
            send_workbench_request(&actor, WorkbenchRequest::from_cell_input("D"), None);
        let (blocked_tx, blocked_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: crate::ContextCheckpointBoundary::external(
                    "ack-thread".into(),
                    "B".into(),
                    "B".into(),
                ),
                reply: blocked_tx.into(),
            })
            .expect("observe actor turn after route and D");
        assert!(tokio::time::timeout(Duration::from_secs(2), blocked_rx)
            .await
            .expect("settled B still acknowledges")
            .expect("observer ack reply")
            .is_ok());
        assert!(
            matches!(
                route_rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ),
            "route reconciliation stays exclusive while A is parked"
        );
        assert!(
            matches!(fourth.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
            "queued route reconciliation remains an admission barrier"
        );
        resume.notify_one();
        assert!(first.await.expect("A resumes").is_ok());
        assert!(tokio::time::timeout(Duration::from_secs(2), own_rx)
            .await
            .expect("A's deferred acknowledgement drains")
            .expect("A ack reply")
            .is_ok());
        assert!(
            tokio::time::timeout(Duration::from_secs(2), execution_ack_rx)
                .await
                .expect("A's exact execution acknowledgement drains")
                .expect("execution ack reply")
                .is_ok()
        );
        tokio::time::timeout(Duration::from_secs(2), route_rx)
            .await
            .expect("route reconciliation drains after A settles")
            .expect("route reply");
        assert!(tokio::time::timeout(Duration::from_secs(2), fourth)
            .await
            .expect("D resumes after exclusive route reconciliation")
            .expect("D reply")
            .is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn legacy_tool_ingress_waits_for_parked_owned_workbench() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.independent_workbench_admission = true;
        let parked = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        fixture.behavior.owned_successor_gate = Some((Arc::clone(&parked), Arc::clone(&resume)));
        fixture.behavior.owned_successor_source = Some("A".into());
        let calls = Arc::clone(&fixture.calls);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let first = send_workbench_request(&actor, WorkbenchRequest::from_cell_input("A"), None);
        parked.notified().await;

        let (reply, tool) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("queued"),
                reply: reply.into(),
            })
            .expect("queue legacy tool call");
        tokio::task::yield_now().await;
        assert!(!calls.lock().contains(&"second"));

        resume.notify_one();
        assert!(first.await.expect("workbench reply").is_ok());
        assert!(tool.await.expect("tool reply").is_ok());
        assert_eq!(
            &*calls.lock(),
            &[
                "workbench-start",
                "workbench-next-step",
                "workbench-end",
                "second",
            ]
        );
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn abandoned_workbench_waiter_still_settles_retained_control() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let control = crate::WorkbenchExecutionControl::untracked();
        let receiver = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("pure ()"),
            Some(Arc::clone(&control)),
        );
        drop(receiver);
        let settled = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(reply) = control.terminal_reply() {
                    break reply;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("actor settled retained control");
        assert!(settled.is_ok());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn abandoned_hosted_caller_keeps_active_cell_visible_until_actor_settles() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let client = crate::resident_tools::ResidentToolClient::local(actor.clone());
        let caller = tokio::spawn(async move {
            client
                .dispatch_workbench(
                    WorkbenchRequest::from_cell_input("pure ()"),
                    Some(ToolInvocationContext::external(
                        "thread".into(),
                        "turn".into(),
                        "call".into(),
                        None,
                        None,
                    )),
                )
                .await
        });
        entered.notified().await;
        let control = actor
            .hosted_cell()
            .find(|_| true)
            .expect("accepted control");
        caller.abort();
        let _ = caller.await;
        assert!(actor.hosted_cell_computing());
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if control.terminal_reply().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("actor settled abandoned call");
        assert!(control.terminal_reply().expect("terminal").is_ok());
        assert!(!actor.hosted_cell_computing());
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn actor_exit_settles_transport_control_before_sender_accepts() {
        let (actor, task) = spawn_local_actor(None, behavior(false).behavior)
            .await
            .expect("spawn");
        let control = crate::WorkbenchExecutionControl::untracked();
        actor.hosted_cell().publish_transport(Arc::clone(&control));

        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");

        assert!(matches!(
            control.terminal_reply(),
            Some(Err(KernelInvocationFailure::ActorExited(identity)))
                if identity == actor.identity()
        ));
        actor.hosted_cell().accept(&control);
        assert!(actor.hosted_cell().find(|_| true).is_none());
    }

    #[tokio::test]
    async fn retirement_waits_for_short_host_admission_transaction() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let lease = actor.admit_transaction().await.unwrap();
        let retiring = actor.shutdown(ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "done".into(),
            diagnostic: None,
        });
        tokio::pin!(retiring);
        // Polling submits shutdown and closes admission before yielding.
        assert!(futures_util::poll!(&mut retiring).is_pending());
        assert!(actor.admit_transaction().await.is_err());
        assert!(actor.terminal().get().is_none());
        assert!(!fixture.calls.lock().contains(&"shutdown"));
        drop(lease);
        retiring.await.unwrap();
        task.await.unwrap();
        assert!(fixture.calls.lock().contains(&"shutdown"));
        assert!(actor.admit_transaction().await.is_err());
    }

    #[tokio::test]
    async fn admitted_completion_precedes_shutdown_after_workbench() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let workbench = send_workbench(&actor);
        entered.notified().await;
        let (completed_tx, completed_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: crate::ContextCheckpointBoundary::external(
                    "thread".into(),
                    "call".into(),
                    "call".into(),
                ),
                reply: completed_tx.into(),
            })
            .expect("queue completion");
        let terminal = ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "stop".into(),
            diagnostic: None,
        };
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal: terminal.clone(),
                reply: shutdown_tx.into(),
            })
            .expect("queue shutdown");
        release.notify_one();
        assert!(workbench.await.expect("workbench reply").is_ok());
        assert!(completed_rx.await.expect("completion reply").is_ok());
        assert_eq!(shutdown_rx.await.expect("shutdown reply"), terminal);
        task.await.expect("actor task");
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "workbench-start",
                "workbench-end",
                "tool-completed",
                "shutdown"
            ]
        );
    }

    async fn assert_settlement_controls_drain_with_parked_mailbox(owned: bool) {
        let mut fixture = behavior(false);
        fixture.behavior.mailbox_ready = false;
        fixture.behavior.owned_workbench = owned;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let workbench = send_workbench(&actor);
        entered.notified().await;
        let dropped = Arc::new(AtomicUsize::new(0));
        let (call_tx, mut call_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Call {
                caller: ActorRef::first(crate::ActorId(99)),
                ancestry: crate::CallAncestry::begin(ActorRef::first(crate::ActorId(99))),
                request: MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
                reply: call_tx.into(),
            })
            .unwrap();
        let boundary = crate::ContextCheckpointBoundary::external(
            "parked-thread".into(),
            "completed-call".into(),
            "completed-call".into(),
        );
        let (completed_tx, mut completed_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ToolCompleted {
                boundary: boundary.clone(),
                reply: completed_tx.into(),
            })
            .unwrap();
        let (reconcile_tx, reconcile_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ReconcileWorkbenchBoundary {
                boundary,
                reply: reconcile_tx.into(),
            })
            .unwrap();
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([78; 16]);
        let (cancel_tx, cancel_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ReconcileWorkbenchCancellation {
                invocation: None,
                execution: execution.clone(),
                reply: cancel_tx.into(),
            })
            .unwrap();
        // A subsequent seal acknowledges that the earlier controls entered
        // the pending workbench queue before its task is released.
        let (seal_tx, seal_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::SealHostedWork {
                reply: seal_tx.into(),
            })
            .unwrap();
        seal_rx.await.unwrap();
        assert!(matches!(
            completed_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        assert!(workbench.await.unwrap().is_ok());
        tokio::time::timeout(Duration::from_secs(2), async {
            assert!(completed_rx.await.unwrap().is_ok());
            assert!(matches!(reconcile_rx.await.unwrap(), crate::WorkbenchBoundaryReconciliation::Pending));
            assert!(matches!(cancel_rx.await.unwrap(), crate::WorkbenchCancellationOutcome::UnknownEvaluation { execution: found } if found == execution));
        }).await.expect("settlement controls must drain without a resident receiver");
        assert!(matches!(
            call_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end", "tool-completed"]
        );
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
        assert!(call_rx.await.is_err());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn sequential_workbench_completion_drains_settlement_with_parked_mailbox() {
        assert_settlement_controls_drain_with_parked_mailbox(false).await;
    }

    #[tokio::test]
    async fn owned_workbench_completion_drains_settlement_with_parked_mailbox() {
        assert_settlement_controls_drain_with_parked_mailbox(true).await;
    }

    #[tokio::test]
    async fn workbench_shutdown_waits_for_completion_and_ignores_stale_step() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let reply = send_workbench(&actor);
        entered.notified().await;
        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(actor.identity(), u64::MAX, None),
                outcome: Box::new(()),
            })
            .expect("stale step");
        let terminal = ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "stop".into(),
            diagnostic: None,
        };
        let actor_for_shutdown = actor.clone();
        let requested = terminal.clone();
        let shutdown = tokio::spawn(async move { actor_for_shutdown.shutdown(requested).await });
        while actor.terminal().requested_shutdown().is_none() {
            tokio::task::yield_now().await;
        }
        assert!(actor.terminal().get().is_none());
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        assert!(reply.await.expect("workbench reply").is_ok());
        assert_eq!(
            shutdown.await.expect("shutdown task").expect("shutdown"),
            terminal
        );
        task.await.expect("actor task");
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end", "shutdown"]
        );
    }

    #[tokio::test]
    async fn stale_step_and_cancellation_do_not_touch_a_new_workbench_execution() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let first_execution =
            tidepool_runtime::session::WorkbenchExecutionId::from_digest([31; 16]);
        let first = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("first").with_execution_id(first_execution.clone()),
            None,
        );
        entered.notified().await;
        release.notify_one();
        assert!(first.await.expect("first reply").is_ok());

        let second_execution =
            tidepool_runtime::session::WorkbenchExecutionId::from_digest([32; 16]);
        let mut second = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("second").with_execution_id(second_execution.clone()),
            None,
        );
        entered.notified().await;

        actor
            .address()
            .send_message(KernelMessage::ActorStepCompleted {
                step: crate::WorkbenchStepKey::new(
                    actor.identity(),
                    1,
                    Some(first_execution.clone()),
                ),
                outcome: Box::new(()),
            })
            .expect("queue old step completion");
        let (cancel_tx, cancel_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ReconcileWorkbenchCancellation {
                invocation: None,
                execution: first_execution.clone(),
                reply: cancel_tx.into(),
            })
            .expect("queue old cancellation reconciliation");

        assert!(matches!(
            second.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        release.notify_one();
        assert!(second.await.expect("second reply").is_ok());
        assert!(matches!(
            cancel_rx.await.expect("old cancellation reply"),
            crate::WorkbenchCancellationOutcome::UnknownEvaluation { execution }
                if execution == first_execution
        ));
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn workbench_panic_settles_waiter_and_fails_actor() {
        let mut fixture = behavior(false);
        fixture.behavior.workbench_panics = true;
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([8; 16]);
        let control = crate::WorkbenchExecutionControl::untracked();
        let reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("panic").with_execution_id(execution.clone()),
            Some(Arc::clone(&control)),
        );
        let reply = reply.await.expect("workbench reply");
        assert!(matches!(
            &reply,
            Err(KernelInvocationFailure::Failed { .. })
        ));
        assert!(matches!(
            control.cancellation_outcome(execution, reply),
            crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
        ));
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        task.await.expect("actor task");
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup evidence").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
    }

    #[tokio::test]
    async fn execution_owned_workbench_panic_retains_unconfirmed_cleanup() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.workbench_panics = true;
        let cleaned = Arc::new(Notify::new());
        fixture.behavior.owned_cleanup = Some(Arc::clone(&cleaned));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([9; 16]);
        let control = crate::WorkbenchExecutionControl::untracked();
        let reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("panic").with_execution_id(execution.clone()),
            Some(Arc::clone(&control)),
        )
        .await
        .expect("workbench reply");
        assert!(matches!(
            &reply,
            Err(KernelInvocationFailure::Failed { .. })
        ));
        assert!(matches!(
            control.cancellation_outcome(execution, reply),
            crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
        ));
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        task.await.expect("actor task");
        tokio::time::timeout(Duration::from_secs(2), cleaned.notified())
            .await
            .expect("panicked worker's execution guard cleaned up");
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup evidence").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
    }

    #[tokio::test]
    async fn execution_owned_finalizer_failure_releases_cleanup_claim() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        fixture.behavior.owned_finish_fails = true;
        let cleaned = Arc::new(Notify::new());
        fixture.behavior.owned_cleanup = Some(Arc::clone(&cleaned));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let reply = send_workbench(&actor).await.expect("workbench reply");
        assert!(matches!(
            reply,
            Err(KernelInvocationFailure::Failed { detail, .. })
                if detail == "owned completion probe failed"
        ));
        tokio::time::timeout(Duration::from_secs(2), cleaned.notified())
            .await
            .expect("failed finalizer's execution guard cleaned up");
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end"]
        );
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn dispatch_panic_settles_exact_control_as_unconfirmed() {
        let mut fixture = behavior(false);
        fixture.behavior.dispatch_panics = true;
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([10; 16]);
        let control = crate::WorkbenchExecutionControl::untracked();
        let reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("panic").with_execution_id(execution.clone()),
            Some(Arc::clone(&control)),
        )
        .await
        .expect("workbench reply");
        assert!(matches!(
            &reply,
            Err(KernelInvocationFailure::Failed { .. })
        ));
        assert!(matches!(
            control.cancellation_outcome(execution, reply),
            crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
        ));
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        task.await.expect("actor task");
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup evidence").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
    }

    #[tokio::test]
    async fn forced_actor_stop_retains_uncertain_workbench_until_worker_returns() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let control = crate::WorkbenchExecutionControl::untracked();
        let reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("pure ()"),
            Some(Arc::clone(&control)),
        );
        entered.notified().await;
        actor.address().stop(None);
        task.await.expect("actor task");
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Failed);
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup evidence").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert!(matches!(
            reply.await.expect("workbench reply"),
            Err(KernelInvocationFailure::Failed { .. })
        ));
        assert!(matches!(
            control.terminal_reply(),
            Some(Err(KernelInvocationFailure::Failed { .. }))
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if fixture.calls.lock().len() == 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned worker completed after actor stop");
        assert_eq!(
            &*fixture.calls.lock(),
            &["workbench-start", "workbench-end"]
        );
        assert!(matches!(
            control.terminal_reply(),
            Some(Err(KernelInvocationFailure::Failed { .. }))
        ));
    }

    #[tokio::test]
    async fn forced_stop_abandons_execution_owned_completion() {
        let mut fixture = behavior(false);
        fixture.behavior.owned_workbench = true;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let cleaned = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        fixture.behavior.owned_cleanup = Some(Arc::clone(&cleaned));
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let control = crate::WorkbenchExecutionControl::untracked();
        let reply = send_workbench_request(
            &actor,
            WorkbenchRequest::from_cell_input("pure ()"),
            Some(Arc::clone(&control)),
        );
        entered.notified().await;
        actor.address().stop(None);
        task.await.expect("actor task");
        assert!(matches!(
            reply.await.expect("workbench reply"),
            Err(KernelInvocationFailure::Failed { .. })
        ));
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), cleaned.notified())
            .await
            .expect("execution-owned completion was abandoned");
        assert!(matches!(
            actor.terminal().cleanup().expect("cleanup evidence").hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert_eq!(&*fixture.calls.lock(), &["workbench-start"]);
    }

    fn observed_probe(
        observations: &Arc<Mutex<Vec<(KernelContext, Option<ActorRef>)>>>,
    ) -> ProbeBehavior {
        let mut probe = behavior(false).behavior;
        probe.start_observations = Some(observations.clone());
        probe
    }

    #[tokio::test]
    async fn lifecycle_scope_keeps_large_operation_out_of_wrapper_and_drops_it_once() {
        let services = crate::capabilities::WorkbenchServices::new();
        struct PendingOperation {
            payload: [u8; 128 * 1024],
            drops: Arc<AtomicUsize>,
        }

        impl std::future::Future for PendingOperation {
            type Output = ();

            fn poll(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<()> {
                assert!(crate::ActorCompilerCloseOwner::current().is_ok());
                assert_eq!(self.payload[0], 42);
                std::task::Poll::Pending
            }
        }

        impl Drop for PendingOperation {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::SeqCst);
            }
        }

        let observations = Arc::new(Mutex::new(Vec::new()));
        let (actor, task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let drops = Arc::new(AtomicUsize::new(0));
        let operation = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    context.retained_exit(),
                ),
            )
            .for_preparation()
            .scope(PendingOperation {
                payload: [42; 128 * 1024],
                drops: drops.clone(),
            });
        assert!(std::mem::size_of_val(&operation) < 1024);
        let mut operation = Box::pin(operation);
        assert!(futures_util::poll!(operation.as_mut()).is_pending());
        assert!(crate::ActorCompilerCloseOwner::current().is_err());
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(operation);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert!(crate::ActorCompilerCloseOwner::current().is_err());
        actor
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "scope dropped",
            ))
            .await
            .unwrap();
        task.await.unwrap();
        let cleanup = actor.terminal().cleanup().unwrap();
        assert!(matches!(
            cleanup.hook,
            crate::CleanupComponentOutcome::Confirmed
        ));
        assert!(matches!(
            cleanup.realm,
            crate::CleanupComponentOutcome::Unsupported
        ));
        assert!(actor.terminal().compiler_close_observations().is_empty());
    }

    #[tokio::test]
    async fn recipient_lifecycle_owns_compilation_after_sender_retirement() {
        let services = crate::capabilities::WorkbenchServices::new();
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (sender, sender_task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let (recipient, recipient_task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let sender_context = observations.lock()[0].0.clone();
        let recipient_context = observations.lock()[1].0.clone();
        let original = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    sender_context.retained_exit(),
                ),
            )
            .for_preparation();
        original
            .scope(
                services
                    .with_compiler_owner(
                        crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                            recipient_context.retained_exit(),
                        ),
                    )
                    .for_preparation()
                    .scope(async {
                        crate::ActorCompilerCloseOwner::current()
                            .unwrap()
                            .run(|settlement| {
                                tidepool_runtime::compile_haskell(
                                    "module RecipientFirst where\nvalue = (42 :: Int)\n",
                                    "value",
                                    &[],
                                    settlement,
                                )
                            })
                            .unwrap()
                            .action
                            .unwrap();
                    }),
            )
            .await;
        assert!(sender.terminal().compiler_close_observations().is_empty());
        assert!(crate::ActorCompilerCloseOwner::current().is_err());
        sender
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "sender finished",
            ))
            .await
            .unwrap();
        sender_task.await.unwrap();
        services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    recipient_context.retained_exit(),
                ),
            )
            .for_preparation()
            .scope(async {
                crate::ActorCompilerCloseOwner::current()
                    .unwrap()
                    .run(|settlement| {
                        tidepool_runtime::compile_haskell(
                            "module RecipientNext where\nvalue = (43 :: Int)\n",
                            "value",
                            &[],
                            settlement,
                        )
                    })
                    .unwrap()
                    .action
                    .unwrap();
            })
            .await;
        let closes = recipient.terminal().compiler_close_observations();
        assert_eq!(closes.len(), 2);
        assert!(closes.iter().all(|close| matches!(
            close,
            crate::termination::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::Clean
            )
        )));
        recipient
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "recipient finished",
            ))
            .await
            .unwrap();
        recipient_task.await.unwrap();
        let mut entered = false;
        let refused = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    recipient_context.retained_exit(),
                ),
            )
            .for_preparation()
            .scope(async {
                crate::ActorCompilerCloseOwner::current()
                    .unwrap()
                    .run(|_| entered = true)
            })
            .await;
        assert!(matches!(
            refused,
            Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
        ));
        assert!(
            !entered,
            "retirement must refuse before compiler work starts"
        );
    }

    #[tokio::test]
    async fn recipient_retirement_cancels_native_work_after_waiter_drop() {
        let services = crate::capabilities::WorkbenchServices::new();
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (recipient, recipient_task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let owner = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    context.retained_exit(),
                ),
            )
            .for_preparation()
            .scope(async { crate::ActorCompilerCloseOwner::current().unwrap() })
            .await;
        let (entered, observed) = oneshot::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let (finished, settled) = oneshot::channel();
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("must-not-be-read");
        let waiter = tokio::spawn(async move {
            tokio::task::spawn_blocking(move || {
                let result = owner.run(|_settlement| {
                    entered.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                    tidepool_toolchain::cache::source_root_manifest(&missing)
                });
                finished.send(result).ok();
            })
            .await
            .unwrap();
        });
        tokio::time::timeout(Duration::from_secs(5), observed)
            .await
            .unwrap()
            .unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(matches!(
            recipient
                .terminal()
                .compiler_close_observations()
                .as_slice(),
            [crate::termination::CompilerWorkClose::Pending]
        ));
        let terminal = ActorTerminal::new(ActorExitKind::Cancelled, "retire recipient");
        recipient.terminal().request_shutdown(terminal.clone());
        let mut entered_late = false;
        let refused = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    context.retained_exit(),
                ),
            )
            .for_preparation()
            .scope(async {
                crate::ActorCompilerCloseOwner::current()
                    .unwrap()
                    .run(|_| entered_late = true)
            })
            .await;
        assert!(matches!(
            refused,
            Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
        ));
        assert!(!entered_late);
        release.send(()).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), settled)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            outcome.action.unwrap_err().source.kind(),
            std::io::ErrorKind::Interrupted
        );
        assert!(matches!(
            outcome.close,
            tidepool_runtime::CompilerTransactionClose::NotStarted
        ));
        assert!(matches!(
            recipient
                .terminal()
                .compiler_close_observations()
                .as_slice(),
            [crate::termination::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        ));
        recipient.shutdown(terminal).await.unwrap();
        recipient_task.await.unwrap();
    }

    #[tokio::test]
    async fn unfinished_worker_link_refuses_reparent_without_reminting_plan() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let (parent, parent_task) = spawn_local_actor_in_directory(
            None,
            observed_probe(&observations),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let parent_context = observations.lock()[0].0.clone();
        let (target, target_task) = spawn_local_actor_in_directory(
            None,
            observed_probe(&observations),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let target_context = observations.lock()[1].0.clone();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let mut probe = observed_probe(&observations);
        probe.startup_gate = Some((entered.clone(), release.clone()));
        let creator = parent_context.clone();
        let starting = tokio::spawn(async move {
            creator
                .spawn_worker(None, probe, crate::WorkerLifetime::ActorOwned)
                .await
        });
        entered.notified().await;
        let pending = observations.lock().last().unwrap().0.clone();
        assert_eq!(pending.supervisor_identity().await.unwrap(), None);
        assert!(
            matches!(directory.transfer_children(parent.identity(), target.identity()).await,
            Err(run_control::DirectoryError::LifetimeTransitionPending { actor }) if actor == pending.identity())
        );
        assert_eq!(
            pending.spawn_ownership(),
            SpawnOwnership::Supervised(parent.identity())
        );
        release.notify_one();
        let child = starting.await.unwrap().unwrap();
        assert_eq!(
            pending.supervisor_identity().await.unwrap(),
            Some(parent.identity())
        );
        directory
            .transfer_children(parent.identity(), target.identity())
            .await
            .unwrap();
        assert_eq!(
            pending.supervisor_identity().await.unwrap(),
            Some(target.identity())
        );
        // Repeated startup observation is historical, never a reset to old parent.
        directory.observe_executor_linked(&child);
        let transfer = directory
            .reserve_worker_transfer(target.identity(), child.clone(), true)
            .await
            .unwrap();
        drop(transfer);
        assert!(target_context.owns_child(child.identity()).await.unwrap());
        assert!(!parent_context.owns_child(child.identity()).await.unwrap());
        parent
            .shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "test complete",
            ))
            .await
            .unwrap();
        parent_task.await.unwrap();
        target
            .shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "test complete",
            ))
            .await
            .unwrap();
        target_task.await.unwrap();
        assert!(child.terminal().get().is_some());
    }

    #[tokio::test]
    async fn successor_started_before_live_link_keeps_issued_supervisor() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let (parent, parent_task) = spawn_local_actor_in_directory(
            None,
            observed_probe(&observations),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let parent_context = observations.lock()[0].0.clone();
        let successor = Arc::new(Mutex::new(None));
        let mut child_probe = observed_probe(&observations);
        child_probe.startup_successor = Some(successor.clone());
        let child = parent_context
            .spawn_worker(None, child_probe, crate::WorkerLifetime::ActorOwned)
            .await
            .unwrap();
        let observed = observations.lock().clone();
        assert_eq!(observed.len(), 3);
        assert_eq!(
            observed[1].1, None,
            "child start precedes actual Ractor link"
        );
        assert_eq!(
            observed[2].1, None,
            "successor start precedes actual Ractor link"
        );
        let successor = successor.lock().clone().unwrap();
        assert_ne!(successor.identity(), child.identity());
        assert_eq!(
            observed[2].0.spawn_ownership(),
            SpawnOwnership::Supervised(parent.identity())
        );
        assert_eq!(
            observed[2].0.supervisor_identity().await.unwrap(),
            Some(parent.identity())
        );
        assert!(parent_context
            .owns_child(successor.identity())
            .await
            .unwrap());
        parent
            .shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "test complete",
            ))
            .await
            .unwrap();
        parent_task.await.unwrap();
        assert!(
            successor.terminal().get().is_some(),
            "parent lifetime includes successor"
        );
    }

    #[tokio::test]
    async fn startup_ownership_precedes_live_link_and_survives_reparenting() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let (parent, parent_task) = spawn_local_actor_in_directory(
            None,
            observed_probe(&observations),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let parent_context = observations.lock()[0].0.clone();
        assert_eq!(
            parent_context.spawn_ownership(),
            SpawnOwnership::Independent
        );
        assert_eq!(observations.lock()[0].1, None);
        let mut children = Vec::new();
        for lifetime in [
            crate::WorkerLifetime::ActorOwned,
            crate::WorkerLifetime::InvocationOwned,
            crate::WorkerLifetime::RunOwned,
        ] {
            let child = parent_context
                .spawn_worker(None, observed_probe(&observations), lifetime)
                .await
                .unwrap();
            let (context, startup_parent) = observations.lock().last().unwrap().clone();
            assert_eq!(
                startup_parent, None,
                "Ractor has not linked during pre_start"
            );
            match lifetime {
                crate::WorkerLifetime::RunOwned => {
                    assert_eq!(context.spawn_ownership(), SpawnOwnership::Independent);
                    assert_eq!(context.supervisor_identity().await.unwrap(), None);
                }
                _ => {
                    assert_eq!(
                        context.spawn_ownership(),
                        SpawnOwnership::Supervised(parent.identity())
                    );
                    assert_eq!(
                        context.supervisor_identity().await.unwrap(),
                        Some(parent.identity())
                    );
                }
            }
            children.push((child, context));
        }
        let (replacement_parent, replacement_task) = spawn_local_actor_in_directory(
            None,
            observed_probe(&observations),
            crate::Incarnation(1),
            directory.clone(),
        )
        .await
        .unwrap();
        let replacement_context = observations.lock().last().unwrap().0.clone();
        transfer_supervised_children(&parent_context, &replacement_context)
            .await
            .unwrap();
        assert!(!parent_context
            .owns_child(children[0].0.identity())
            .await
            .unwrap());
        assert!(replacement_context
            .owns_child(children[0].0.identity())
            .await
            .unwrap());
        let child_context = &children[0].1;
        assert_eq!(
            child_context.spawn_ownership(),
            SpawnOwnership::Supervised(parent.identity())
        );
        assert_eq!(
            child_context.supervisor_identity().await.unwrap(),
            Some(replacement_parent.identity())
        );
        let successor = child_context
            .spawn_successor(observed_probe(&observations))
            .await
            .unwrap();
        let successor_context = observations.lock().last().unwrap().0.clone();
        assert_eq!(
            successor_context.spawn_ownership(),
            SpawnOwnership::Supervised(replacement_parent.identity())
        );
        assert_eq!(
            successor_context.supervisor_identity().await.unwrap(),
            Some(replacement_parent.identity())
        );
        assert!(replacement_context
            .owns_child(successor.identity())
            .await
            .unwrap());
        let batch = directory
            .seal()
            .await
            .unwrap()
            .cancel_all(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "test retirement",
            ))
            .await;
        let roots = batch.into_roots();
        assert_eq!(roots.len(), 3, "two parents and the unlinked swarm child");
        for root in roots {
            root.shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "test retirement",
            ))
            .await
            .unwrap();
        }
        parent_task.await.unwrap();
        replacement_task.await.unwrap();
        assert_eq!(
            successor.terminal().get().unwrap().kind,
            ActorExitKind::Cancelled
        );
    }

    #[tokio::test]
    async fn completed_startup_retains_successful_birth_and_closed_admission() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let mut probe = observed_probe(&observations);
        let expected = ActorTerminal::new(ActorExitKind::Completed, "completed during startup");
        probe.startup_terminal = Some(expected.clone());
        let (actor, task) = spawn_local_actor(None, probe)
            .await
            .expect("completed startup is a successful birth");
        task.await.unwrap();
        assert_eq!(actor.address().get_status(), ractor::ActorStatus::Stopped);
        assert_eq!(actor.terminal().get().unwrap().kind, expected.kind);
        assert_eq!(actor.terminal().get().unwrap().summary, expected.summary);
        assert_eq!(
            actor.terminal().requested_shutdown(),
            Some(expected.clone())
        );
        assert!(actor.terminal().cleanup().is_some());
        let context = observations.lock()[0].0.clone();
        assert!(context
            .spawn_child(None, behavior(false).behavior)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn retained_shutdown_during_startup_refuses_readiness_before_lifecycle_close() {
        for startup_terminal in [
            None,
            Some(ActorTerminal::new(
                ActorExitKind::Completed,
                "completed during startup",
            )),
        ] {
            let observations = Arc::new(Mutex::new(Vec::new()));
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let mut probe = observed_probe(&observations);
            probe.startup_terminal = startup_terminal;
            probe.startup_gate = Some((entered.clone(), release.clone()));
            let spawning = tokio::spawn(async move { spawn_local_actor(None, probe).await });
            entered.notified().await;
            let context = observations.lock()[0].0.clone();
            let requested = ActorTerminal::new(ActorExitKind::Cancelled, "owner cancelled startup");
            assert_eq!(
                context.terminal.request_shutdown(requested.clone()),
                requested
            );
            assert_eq!(
                context.lifecycle.observation().phase,
                crate::kernel::lifecycle::LifecyclePhase::Starting,
                "retained intent precedes the asynchronous lifecycle cutoff"
            );
            release.notify_one();
            let error = match spawning.await.unwrap() {
                Ok(_) => panic!("retained cancellation published caller readiness"),
                Err(error) => error,
            };
            let ractor::SpawnErr::StartupFailed(ref error) = error else {
                panic!("unexpected startup refusal: {error:?}");
            };
            let refusal = error.downcast_ref::<StartupRefusal>().unwrap();
            assert!(matches!(
                refusal.cause,
                StartupFailureCause::Lifecycle(KernelCallFailure::MailboxClosed(actor))
                    if actor == context.identity()
            ));
            assert!(refusal.cleanup.is_some());
            assert_eq!(
                context.terminal.requested_shutdown(),
                Some(requested.clone())
            );
            assert_eq!(context.terminal.get(), Some(requested));
            context.myself.get_cell().wait(None).await.unwrap();
        }
    }

    #[tokio::test]
    async fn lifecycle_close_during_startup_settles_prepared_behavior() {
        for startup_terminal in [
            None,
            Some(ActorTerminal::new(
                ActorExitKind::Completed,
                "completed during startup",
            )),
        ] {
            let observations = Arc::new(Mutex::new(Vec::new()));
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let mut probe = observed_probe(&observations);
            probe.startup_terminal = startup_terminal;
            probe.startup_gate = Some((entered.clone(), release.clone()));
            let spawning = tokio::spawn(async move { spawn_local_actor(None, probe).await });
            entered.notified().await;
            let context = observations.lock()[0].0.clone();
            context.lifecycle.close().await.unwrap();
            assert!(context.requested_shutdown().is_none());
            release.notify_one();
            let error = match spawning.await.unwrap() {
                Ok(_) => panic!("closed lifecycle published caller readiness"),
                Err(error) => error,
            };
            let cleanup = startup_cleanup(&error).expect("late startup refusal retains cleanup");
            assert_eq!(cleanup.actor(), context.identity());
            assert_eq!(
                context.terminal.get().unwrap().kind,
                ActorExitKind::Cancelled
            );
            context.myself.get_cell().wait(None).await.unwrap();
        }
    }

    #[tokio::test]
    async fn admitted_pre_start_is_included_in_sealed_retirement_snapshot() {
        for startup_terminal in [
            None,
            Some(ActorTerminal::new(
                ActorExitKind::Completed,
                "completed during startup",
            )),
        ] {
            let observations = Arc::new(Mutex::new(Vec::new()));
            let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let mut probe = observed_probe(&observations);
            probe.startup_terminal = startup_terminal;
            probe.startup_gate = Some((entered.clone(), release.clone()));
            let spawning = {
                let directory = directory.clone();
                tokio::spawn(async move {
                    spawn_local_actor_in_directory(None, probe, crate::Incarnation(1), directory)
                        .await
                })
            };
            entered.notified().await;
            let batch = directory
                .seal()
                .await
                .unwrap()
                .cancel_all(ActorTerminal::new(
                    ActorExitKind::Cancelled,
                    "closed while starting",
                ))
                .await;
            let roots = batch.into_roots();
            assert_eq!(roots.len(), 1);
            assert!(roots[0].terminal().get().is_none());
            assert!(roots[0].terminal().requested_shutdown().is_some());
            release.notify_one();
            match spawning.await.unwrap() {
                Err(ractor::SpawnErr::StartupFailed(error)) => {
                    let refusal = error
                        .downcast_ref::<StartupRefusal>()
                        .expect("typed startup refusal");
                    assert!(
                        matches!(
                            refusal.cause,
                            StartupFailureCause::Lifecycle(KernelCallFailure::MailboxClosed(actor))
                                if actor == roots[0].identity()
                        ),
                        "closed startup must refuse publishing caller readiness"
                    );
                    assert!(
                        refusal.cleanup.is_some(),
                        "closed startup retains cleanup evidence"
                    );
                }
                Err(error) => panic!("unexpected startup refusal: {error:?}"),
                Ok(_) => panic!("sealed startup published caller readiness"),
            }
            let actor = &roots[0];
            assert_eq!(
                actor.terminal().get().unwrap().kind,
                ActorExitKind::Cancelled
            );
            assert!(matches!(
                actor.terminal().cleanup().unwrap().realm,
                crate::CleanupComponentOutcome::Unsupported
            ));
        }
    }

    struct FenceResource;

    struct PendingResource;

    impl ractor::Actor for PendingResource {
        type Msg = ();
        type State = ();
        type Arguments = (oneshot::Sender<ractor::ActorRef<()>>, oneshot::Receiver<()>);

        async fn pre_start(
            &self,
            myself: ractor::ActorRef<()>,
            (entered, release): Self::Arguments,
        ) -> Result<(), ractor::ActorProcessingErr> {
            entered.send(myself).unwrap();
            release.await.unwrap();
            Ok(())
        }

        async fn handle(
            &self,
            _myself: ractor::ActorRef<()>,
            _message: (),
            _state: &mut (),
        ) -> Result<(), ractor::ActorProcessingErr> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn native_resource_preparation_retains_issued_actor_before_registration() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let child = context
            .spawn_child(None, observed_probe(&observations))
            .await
            .unwrap();
        let other = observations.lock()[1].0.clone();
        let started = Arc::new(AtomicBool::new(false));
        let observed = started.clone();
        let missing = ActorRef::first(crate::ActorId(u64::MAX));
        assert!(matches!(
            context.directory.prepare_actor_resource(missing, Box::new(move |_| Box::pin(async move {
                observed.store(true, Ordering::SeqCst);
                (Err(std::io::Error::other("unissued actor must not allocate").into()), crate::CleanupComponentOutcome::Confirmed)
            }))).await,
            Err(run_control::DirectoryError::Unauthorized { actor }) if actor == missing
        ));
        assert!(!started.load(Ordering::SeqCst));

        let (entered, pending) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        let cleaned = Arc::new(AtomicUsize::new(0));
        let issued = context.clone();
        let cleanup_count = cleaned.clone();
        let spawning = tokio::spawn(async move {
            issued
                .spawn_resource(None, PendingResource, (entered, resume), move |mode| {
                    if matches!(mode, ResourceCleanup::Retire) {
                        cleanup_count.fetch_add(1, Ordering::SeqCst);
                    }
                    Box::pin(async { crate::CleanupComponentOutcome::Confirmed })
                })
                .await
        });
        let pending = pending.await.unwrap();
        let owners = context
            .directory
            .actor_preparation_observations(parent.identity())
            .await
            .unwrap();
        assert_eq!(
            owners.len(),
            1,
            "actual pending allocation has its issued actor lifetime"
        );
        let (preparation, source_dependent) = owners[0];
        assert!(
            !source_dependent,
            "a native allocation does not inherit Haskell source authority"
        );
        assert!(matches!(
            context.directory.register_resource(other.identity(), preparation, ResourceChild {
                cell: pending.get_cell(),
                cleanup: Arc::new(|_| Box::pin(async { crate::CleanupComponentOutcome::Confirmed })),
            }).await,
            Err(run_control::DirectoryError::Unauthorized { actor }) if actor == other.identity()
        ));
        assert!(context
            .directory
            .owned_resource(other.identity(), pending.get_id())
            .await
            .unwrap()
            .is_none());
        assert_eq!(cleaned.load(Ordering::SeqCst), 0);
        release.send(()).unwrap();
        let resource = spawning.await.unwrap().unwrap();
        assert_eq!(resource.get_id(), pending.get_id());
        assert!(context
            .directory
            .owned_resource(parent.identity(), resource.get_id())
            .await
            .unwrap()
            .is_some());
        parent
            .shutdown_with_cleanup(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "native lifetime control",
            ))
            .await
            .unwrap();
        task.await.unwrap();
        assert!(child.terminal().get().is_some());
        assert_eq!(cleaned.load(Ordering::SeqCst), 1);
    }

    impl ractor::Actor for FenceResource {
        type Msg = ();
        type State = ();
        type Arguments = ();

        async fn pre_start(
            &self,
            _myself: ractor::ActorRef<()>,
            _arguments: (),
        ) -> Result<(), ractor::ActorProcessingErr> {
            Ok(())
        }
        async fn handle(
            &self,
            _myself: ractor::ActorRef<()>,
            _message: (),
            _state: &mut (),
        ) -> Result<(), ractor::ActorProcessingErr> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn native_transfer_abort_and_lost_reply_preserve_actual_ownership() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let cleaned = Arc::new(AtomicUsize::new(0));
        let resource = context
            .spawn_resource(None, FenceResource, (), {
                let cleaned = cleaned.clone();
                move |_| {
                    cleaned.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { crate::CleanupComponentOutcome::Confirmed })
                }
            })
            .await
            .unwrap();
        let cell = resource.get_cell();
        let reservation = context
            .reserve_resource_lifetime_transfer(&[cell.clone()], false, true)
            .await
            .unwrap();
        drop(reservation);
        assert!(context
            .directory
            .owned_resource(parent.identity(), cell.get_id())
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            cell.try_get_supervisor().unwrap().get_id(),
            parent.address().get_id()
        );
        assert_eq!(cleaned.load(Ordering::SeqCst), 0);

        let reservation = context
            .reserve_resource_lifetime_transfer(&[cell.clone()], false, true)
            .await
            .unwrap();
        let terminal = reservation.terminal_observation();
        reservation
            .test_failure(run_control::ResourceTransferTestFailure::LoseReply)
            .await;
        // The actual owner deliberately loses only the reply after recording
        // its real link/ownership settlement. The same issued cell answers it.
        reservation.try_commit().unwrap().await.unwrap();
        assert!(matches!(terminal.get(), Some(Ok(()))));
        assert!(cell.try_get_supervisor().is_none());
        assert!(context
            .directory
            .owned_resource(parent.identity(), cell.get_id())
            .await
            .unwrap()
            .is_none());
        assert_eq!(cleaned.load(Ordering::SeqCst), 0);
        assert!(matches!(
            context.directory.shutdown_run_resources().await,
            crate::CleanupComponentOutcome::Confirmed
        ));
        assert_eq!(cleaned.load(Ordering::SeqCst), 1);
        parent
            .shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "transfer control complete",
            ))
            .await
            .unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn native_transfer_unwind_retains_same_unsettled_owner_and_admission() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let cleaned = Arc::new(AtomicUsize::new(0));
        let resource = context
            .spawn_resource(None, FenceResource, (), {
                let cleaned = cleaned.clone();
                move |_| {
                    cleaned.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { crate::CleanupComponentOutcome::Confirmed })
                }
            })
            .await
            .unwrap();
        let reservation = context
            .reserve_resource_lifetime_transfer(&[resource.get_cell()], false, true)
            .await
            .unwrap();
        let terminal = reservation.terminal_observation();
        reservation
            .test_failure(run_control::ResourceTransferTestFailure::PanicAfterMutation)
            .await;
        assert!(matches!(
            reservation.try_commit().unwrap().await,
            Err(run_control::DirectoryError::LifetimeSettlementUnconfirmed { .. })
        ));
        context.directory.stop_owner_for_test().await;
        context
            .directory
            .assert_unsettled_resource_transfer_for_test(&terminal);
        assert!(resource.get_cell().try_get_supervisor().is_none());
        assert_eq!(cleaned.load(Ordering::SeqCst), 0);
        assert!(parent.lifecycle().observation().transactions > 0);
        // No cleanup receipt was earned. End only the physical test probes;
        // retained uncertainty and its admission remain owned by the terminal.
        resource.stop(None);
        resource
            .get_cell()
            .wait(Some(SHUTDOWN_BUDGET))
            .await
            .unwrap();
        parent.address().get_cell().kill();
        task.await.unwrap();
        assert_eq!(cleaned.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn owned_child_teardown_fences_siblings_before_resource_cleanup() {
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let peers = Arc::new(Mutex::new(Vec::new()));
        for _ in 0..2 {
            let mut child = observed_probe(&observations);
            child.cleanup_peers = Some(peers.clone());
            let actor = context.spawn_child(None, child).await.unwrap();
            peers.lock().push(actor);
        }
        let resource_observed = Arc::new(AtomicBool::new(false));
        context
            .spawn_resource(None, FenceResource, (), {
                let peers = peers.clone();
                let resource_observed = resource_observed.clone();
                move |_| {
                    // This is an actual resource-retirement callback, invoked before
                    // child drain futures. Without the batch neither sibling has
                    // its retirement intent at this point.
                    for peer in peers.lock().iter() {
                        assert!(peer.terminal().requested_shutdown().is_some());
                    }
                    resource_observed.store(true, Ordering::SeqCst);
                    Box::pin(async { crate::CleanupComponentOutcome::Unsupported })
                }
            })
            .await
            .unwrap();
        let shutdown = parent
            .shutdown_with_cleanup(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "owner retirement",
            ))
            .await
            .unwrap();
        task.await.unwrap();
        assert!(resource_observed.load(Ordering::SeqCst));
        assert!(matches!(
            shutdown.cleanup.realm,
            crate::CleanupComponentOutcome::Unsupported
        ));
        // Generic probes cannot issue realm proof. Every sibling nevertheless
        // has its genuine actor-owned cancellation and component evidence.
        assert!(matches!(
            shutdown.cleanup.children,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        for child in peers.lock().iter() {
            assert_eq!(
                child.terminal().get().unwrap().kind,
                ActorExitKind::Cancelled
            );
            assert!(child.terminal().cleanup().is_some());
        }
    }

    #[tokio::test]
    async fn cancelled_prepared_replacement_accepts_custody_without_running_backlog() {
        let mut probe = behavior(false);
        probe.behavior.replacement_staged = true;
        probe.behavior.mailbox_ready = false;
        let (actor, task) = spawn_local_actor(None, probe.behavior).await.unwrap();
        let batch = crate::kernel::RetirementBatch::issue(vec![(
            actor.clone(),
            ActorTerminal::new(ActorExitKind::Cancelled, "cancelled before activation"),
        )])
        .await;
        let caller = ActorRef::first(crate::ActorId(99));
        let dropped = Arc::new(AtomicUsize::new(0));
        let (reply, receive) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::ActivateReplacement {
                backlog: VecDeque::from([KernelMessage::Call {
                    caller,
                    ancestry: crate::CallAncestry::begin(caller),
                    request: MailboxValue::probe(SessionId(7), dropped.clone()),
                    reply: reply.into(),
                }]),
                draining: false,
                reply: oneshot::channel().0.into(),
            })
            .unwrap();
        task.await.unwrap();
        assert!(
            receive.await.is_err(),
            "cancelled backlog cannot execute authored call"
        );
        assert!(probe.mailbox_calls.lock().is_empty());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert_eq!(
            actor.terminal().get().unwrap().kind,
            ActorExitKind::Cancelled
        );
        assert!(matches!(
            actor.terminal().cleanup().unwrap().realm,
            crate::CleanupComponentOutcome::Unsupported
        ));
        assert_eq!(batch.into_actors().len(), 1);
    }

    #[tokio::test]
    async fn prepared_replacement_defers_shutdown_until_activation() {
        let mut probe = behavior(false);
        probe.behavior.replacement_staged = true;
        probe.behavior.mailbox_ready = false;
        let (actor, task) = spawn_local_actor(None, probe.behavior).await.unwrap();
        let (reply, receive) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal: ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "queued shutdown".into(),
                    diagnostic: None,
                },
                reply: reply.into(),
            })
            .unwrap();
        actor
            .address()
            .send_message(KernelMessage::ActivateReplacement {
                backlog: VecDeque::new(),
                draining: false,
                reply: oneshot::channel().0.into(),
            })
            .unwrap();
        let terminal = tokio::time::timeout(Duration::from_secs(2), receive)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.kind, ActorExitKind::Cancelled);
        task.await.unwrap();
        assert!(matches!(
            actor.terminal().cleanup().unwrap().realm,
            crate::CleanupComponentOutcome::Unsupported
        ));
    }

    #[tokio::test]
    async fn replacement_activation_preserves_backlog_order_and_drain_intent() {
        let mut probe = behavior(false);
        probe.behavior.replacement_staged = true;
        probe.behavior.mailbox_ready = false;
        let (actor, task) = spawn_local_actor(None, probe.behavior).await.unwrap();
        let caller = ActorRef::first(crate::ActorId(99));
        let dropped = Arc::new(AtomicUsize::new(0));
        let make_call = |session| {
            let (reply, receive) = oneshot::channel();
            let message = KernelMessage::Call {
                caller,
                ancestry: crate::CallAncestry::begin(caller),
                request: MailboxValue::probe(SessionId(session), Arc::clone(&dropped)),
                reply: reply.into(),
            };
            (message, receive)
        };
        let (before_fence, before_reply) = make_call(1);
        let (after_fence, after_reply) = make_call(2);
        // New-source input can reach the quiet successor before activation.
        actor.address().send_message(after_fence).unwrap();
        actor
            .address()
            .send_message(KernelMessage::ActivateReplacement {
                backlog: VecDeque::from([before_fence]),
                draining: true,
                reply: oneshot::channel().0.into(),
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            drop(before_reply.await.unwrap().unwrap());
            drop(after_reply.await.unwrap().unwrap());
            assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Completed);
            task.await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(*probe.mailbox_calls.lock(), [SessionId(1), SessionId(2)]);
        assert_eq!(*probe.calls.lock(), ["call", "call", "drain", "shutdown"]);
        assert_eq!(dropped.load(Ordering::SeqCst), 2);
        assert!(actor
            .cast(
                caller,
                MailboxValue::probe(SessionId(3), Arc::clone(&dropped))
            )
            .await
            .is_err());
        assert_eq!(dropped.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn prepared_replacement_abort_cleans_only_an_unactivated_actor() {
        let (active, active_task) = spawn_local_actor(None, behavior(false).behavior)
            .await
            .unwrap();
        assert!(active.abort_prepared_replacement().await.is_err());
        assert!(active.terminal().get().is_none());
        let mut probe = behavior(false).behavior;
        probe.replacement_staged = true;
        probe.mailbox_ready = false;
        let (prepared, task) = spawn_local_actor(None, probe).await.unwrap();
        prepared
            .abort_prepared_replacement()
            .await
            .expect_err("generic probe cannot attest resident realm cleanup");
        task.await.unwrap();
        assert!(matches!(
            prepared.terminal().cleanup().unwrap().realm,
            crate::CleanupComponentOutcome::Unsupported
        ));
        active
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "test finished".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        active_task.await.unwrap();
    }

    #[tokio::test]
    async fn one_actor_never_reenters_while_an_operation_is_pending() {
        let mut fixture = behavior(false);
        fixture.behavior.mailbox_ready = false;
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let (first_tx, first_rx) = oneshot::channel();
        let (second_tx, second_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("first"),
                reply: first_tx.into(),
            })
            .expect("queue first");
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("second"),
                reply: second_tx.into(),
            })
            .expect("queue second");

        tokio::task::yield_now().await;
        assert_eq!(&*fixture.calls.lock(), &["first-start"]);
        fixture.release.notify_one();
        assert_eq!(first_rx.await.expect("first reply").unwrap(), "first");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), second_rx)
                .await
                .expect("queued native tool resumes without a mailbox receiver")
                .expect("second reply")
                .unwrap(),
            "second"
        );
        assert_eq!(
            &*fixture.calls.lock(),
            &["first-start", "first-end", "second"]
        );

        let terminal = ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "done".into(),
            diagnostic: None,
        };
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal: terminal.clone(),
                reply: shutdown_tx.into(),
            })
            .expect("queue shutdown");
        assert_eq!(shutdown_rx.await.expect("shutdown reply"), terminal);
        task.await.expect("actor task");
        assert_eq!(actor.terminal().wait().await, terminal);
    }

    #[tokio::test]
    async fn cancelled_owned_drain_before_dispatch_keeps_target_admission_open() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        assert!(control.request_cancellation());
        assert!(matches!(
            crate::resident_actor::wait_drain_event(&actor, &control, &RetainedActorExit::new())
                .await,
            crate::resident_actor::DrainWaitEvent::Cancelled
        ));
        assert!(control.cancellation_requested());
        assert!(actor.terminal().get().is_none());
        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("still-open"),
                    reply,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "test finished".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_owned_drain_waiter_does_not_withdraw_the_accepted_target_fence() {
        let mut fixture = behavior(false);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        fixture.behavior.workbench_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let workbench = send_workbench(&actor);
        entered.notified().await;
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let retirement = RetainedActorExit::new();
        let mut drain = Box::pin(crate::resident_actor::wait_drain_event(
            &actor,
            &control,
            &retirement,
        ));
        assert!(matches!(
            futures_util::poll!(&mut drain),
            std::task::Poll::Pending
        ));
        assert!(control.request_cancellation());
        assert!(matches!(
            drain.await,
            crate::resident_actor::DrainWaitEvent::Cancelled
        ));
        assert!(control.cancellation_requested());
        assert!(actor.terminal().get().is_none());
        release.notify_one();
        assert!(workbench.await.unwrap().is_ok());
        let terminal = tokio::time::timeout(Duration::from_secs(2), actor.terminal().wait())
            .await
            .expect("accepted drain remains owned by its target");
        assert_eq!(terminal.kind, ActorExitKind::Completed);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn prior_owned_retirement_wins_when_target_drain_is_already_ready() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "target completed".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let retirement = RetainedActorExit::new();
        let terminal = ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "original caller retires".into(),
            diagnostic: None,
        };
        retirement.request_shutdown(terminal.clone());
        assert!(matches!(
            crate::resident_actor::wait_drain_event(&actor, &control, &retirement).await,
            crate::resident_actor::DrainWaitEvent::Retired(observed) if observed == terminal
        ));
        assert!(
            control.request_cancellation(),
            "drain never claimed native delivery"
        );
    }

    #[tokio::test]
    async fn drain_racing_shutdown_observes_the_exact_retained_terminal() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let (drained, shutdown) = tokio::join!(
            actor.drain(),
            actor.shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "owner stopped".into(),
                diagnostic: None,
            }),
        );
        drained.unwrap();
        assert_eq!(shutdown.unwrap(), actor.terminal().wait().await);
        task.await.unwrap();
        actor.drain().await.unwrap();
    }

    #[tokio::test]
    async fn drain_fence_finishes_accepted_calls_before_stopping() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("park-mailbox"),
                    reply,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let caller = ActorRef::first(crate::ActorId(99));
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut accepted_call = Box::pin(actor.call(
            caller,
            crate::CallAncestry::begin(caller),
            MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
        ));
        assert!(
            std::future::poll_fn(|context| {
                std::task::Poll::Ready(accepted_call.as_mut().poll(context).is_pending())
            })
            .await
        );
        actor.drain().await.unwrap();
        assert!(actor.terminal().get().is_none());
        assert_eq!(
            actor
                .cast(
                    caller,
                    MailboxValue::probe(SessionId(1), Arc::clone(&dropped))
                )
                .await,
            Err(KernelCallFailure::MailboxClosed(actor.identity()))
        );
        assert!(matches!(
            actor
                .call(
                    caller,
                    crate::CallAncestry::begin(caller),
                    MailboxValue::probe(SessionId(2), Arc::clone(&dropped)),
                )
                .await,
            Err(KernelCallFailure::MailboxClosed(target)) if target == actor.identity()
        ));
        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("unpark-mailbox"),
                    reply,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        drop(accepted_call.await.unwrap());
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Completed);
        task.await.unwrap();
        assert_eq!(
            &*fixture.calls.lock(),
            &[
                "park-mailbox",
                "unpark-mailbox",
                "call",
                "drain",
                "shutdown"
            ]
        );
        assert_eq!(dropped.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn dropping_a_mailbox_waiter_does_not_cancel_accepted_work() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("park-mailbox"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        let caller = ActorRef::first(crate::ActorId(99));
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut waiter = Box::pin(actor.call(
            caller,
            crate::CallAncestry::begin(caller),
            MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
        ));
        assert!(
            std::future::poll_fn(|context| {
                std::task::Poll::Ready(waiter.as_mut().poll(context).is_pending())
            })
            .await
        );
        drop(waiter);

        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("unpark-mailbox"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        actor.drain().await.unwrap();
        assert_eq!(actor.terminal().wait().await.kind, ActorExitKind::Completed);
        assert_eq!(
            &fixture.calls.lock()[..3],
            &["park-mailbox", "unpark-mailbox", "call"]
        );
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn lost_lifecycle_owner_does_not_claim_the_running_executor_exited() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        actor.lifecycle().stop_owner_for_test().await;
        assert_eq!(actor.address().get_status(), ractor::ActorStatus::Running);
        assert!(actor.terminal().get().is_none());
        assert_eq!(
            actor.lifecycle().transaction().await.err().unwrap(),
            KernelCallFailure::TargetUnavailable(actor.identity()),
        );
        let caller = ActorRef::first(crate::ActorId(99));
        assert_eq!(
            actor
                .call(
                    caller,
                    crate::CallAncestry::begin(caller),
                    MailboxValue::probe(SessionId(1), Arc::new(AtomicUsize::new(0)))
                )
                .await
                .err()
                .unwrap(),
            KernelCallFailure::TargetUnavailable(actor.identity()),
        );
        assert!(matches!(actor.seal_hosted_work().await,
            Err(KernelInvocationFailure::CleanupUnconfirmed { actor: target, .. })
                if target == actor.identity()));
        assert!(
            matches!(actor.shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "owner unavailable")).await,
            Err(KernelInvocationFailure::CleanupUnconfirmed { actor: target, .. })
                if target == actor.identity())
        );
        assert!(actor.terminal().get().is_none());
        actor.address().stop(None);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn lost_lifecycle_owner_preserves_the_actual_retained_executor_exit() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        actor
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "actual retirement",
            ))
            .await
            .unwrap();
        task.await.unwrap();
        assert!(actor.terminal().get().is_some());
        actor.lifecycle().stop_owner_for_test().await;
        assert_eq!(
            actor.lifecycle().transaction().await.err().unwrap(),
            KernelCallFailure::TargetExited(actor.identity())
        );
        assert!(matches!(actor.seal_hosted_work().await,
            Err(KernelInvocationFailure::ActorExited(target)) if target == actor.identity()));
    }

    #[tokio::test]
    async fn lifecycle_is_shared_with_shutdown_and_releases_rejected_inputs() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let handle = actor.clone();
        let caller = ActorRef::first(crate::ActorId(99));
        let dropped = Arc::new(AtomicUsize::new(0));
        let reply = handle
            .call(
                caller,
                crate::CallAncestry::begin(caller),
                MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
            )
            .await
            .unwrap();
        drop(reply);
        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
        assert_eq!(
            handle
                .cast(
                    caller,
                    MailboxValue::probe(SessionId(1), Arc::clone(&dropped))
                )
                .await,
            Err(KernelCallFailure::MailboxClosed(actor.identity()))
        );
        assert!(matches!(handle.call(
            caller,
            crate::CallAncestry::begin(caller),
            MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
        ).await, Err(KernelCallFailure::MailboxClosed(target)) if target == actor.identity()));
        assert_eq!(dropped.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn mailbox_calls_retain_fifo_custody_until_behavior_is_ready() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let parked = actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("park-mailbox"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .expect("park transport")
            .expect("park reply")
            .expect("park succeeds");
        assert_eq!(parked, "park-mailbox");

        let dropped = Arc::new(AtomicUsize::new(0));
        let (call_tx, mut call_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Call {
                caller: ActorRef::first(crate::ActorId(99)),
                ancestry: crate::CallAncestry::begin(ActorRef::first(crate::ActorId(99))),
                request: MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
                reply: call_tx.into(),
            })
            .expect("queue call");
        tokio::task::yield_now().await;
        assert!(call_rx.try_recv().is_err());
        assert_eq!(&*fixture.calls.lock(), &["park-mailbox"]);

        let unparked = actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("unpark-mailbox"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .expect("unpark transport")
            .expect("unpark reply")
            .expect("unpark succeeds");
        assert_eq!(unparked, "unpark-mailbox");
        let reply = call_rx
            .await
            .expect("retained call reply")
            .expect("call succeeds");
        drop(reply);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert_eq!(
            &*fixture.calls.lock(),
            &["park-mailbox", "unpark-mailbox", "call"]
        );

        let terminal = ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "done".into(),
            diagnostic: None,
        };
        actor.shutdown(terminal).await.expect("shutdown");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn shutdown_releases_mailbox_custody_deferred_behind_external_work() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("park-mailbox"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .expect("park transport")
            .expect("park reply")
            .expect("park succeeds");

        let dropped = Arc::new(AtomicUsize::new(0));
        let (call_tx, call_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Call {
                caller: ActorRef::first(crate::ActorId(99)),
                ancestry: crate::CallAncestry::begin(ActorRef::first(crate::ActorId(99))),
                request: MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
                reply: call_tx.into(),
            })
            .expect("queue call");
        tokio::task::yield_now().await;

        let terminal = ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "cancel parked actor".into(),
            diagnostic: None,
        };
        let supervisor = ActorRef::first(crate::ActorId(99));
        actor
            .retire_by(supervisor, terminal)
            .await
            .expect("shutdown");
        assert!(actor.terminal().retirement_acknowledged_by(supervisor));
        assert!(!actor
            .terminal()
            .retirement_acknowledged_by(ActorRef::first(crate::ActorId(100))));
        task.await.expect("actor task");
        assert!(call_rx.await.is_err(), "deferred caller must be released");
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn raw_terminal_is_bounded_before_cleanup_callbacks_and_shutdown_reply() {
        let fixture = behavior(false);
        let callbacks = fixture.terminal_callbacks.clone();
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let original = ActorTerminal {
            kind: ActorExitKind::Failed,
            summary: "original terminal disposition".into(),
            diagnostic: Some(tidepool_toolchain::failclass::FailureEnvelope {
                class: tidepool_toolchain::failclass::FailureClass::UserHaskell,
                phase: tidepool_toolchain::failclass::Phase::Compile,
                cause: Some(tidepool_toolchain::failclass::CompileFailureCause::SourceDiagnostics),
                message: "λ\n".repeat(32 * 1024),
            }),
        };
        let (reply, received) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal: original.clone(),
                reply: reply.into(),
            })
            .expect("admit raw public terminal without an intent precheck");
        let returned = received.await.expect("actual shutdown reply");
        task.await.expect("actor task joined");
        assert_eq!(returned.kind, original.kind);
        assert_eq!(returned.summary, original.summary);
        assert!(returned.diagnostic.as_ref().unwrap().message.len() <= 16 * 1024);
        assert_eq!(actor.terminal().get(), Some(returned.clone()));
        assert_eq!(*callbacks.lock(), vec![returned.clone(), returned.clone()]);
        let directory = Arc::new(tempfile::tempdir().unwrap());
        let anchor =
            tidepool_atomic_write::DirectoryAnchor::open_existing(directory.path()).unwrap();
        let journal = crate::ActorRecoveryJournal::open(&anchor, "actors.jsonl", directory.clone())
            .await
            .unwrap();
        let descriptor = crate::ActorDescriptor::new(
            "raw-terminal",
            crate::ActorPlacement {
                session: SessionId(1),
                lexical_scope: tidepool_codegen::scope::ScopeId(1),
                resource_scope: tidepool_codegen::suspension::RealmId(1),
            },
        );
        journal
            .admit(actor.identity(), &descriptor, &[])
            .await
            .unwrap();
        journal.retire(actor.identity(), original).await.unwrap();
        assert_eq!(
            journal.records().await.unwrap()[0].terminal,
            Some(returned.clone())
        );
        assert_eq!(
            actor
                .shutdown(ActorTerminal::new(
                    ActorExitKind::Cancelled,
                    "later cleanup"
                ))
                .await
                .unwrap(),
            returned
        );
    }

    #[tokio::test]
    async fn behavior_failure_publishes_once_and_releases_message_custody() {
        let fixture = behavior(true);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let dropped = Arc::new(AtomicUsize::new(0));
        actor
            .address()
            .send_message(KernelMessage::Cast {
                sender: ActorRef::first(crate::ActorId(99)),
                request: MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
            })
            .expect("queue cast");

        let terminal = actor.terminal().wait().await;
        task.await.expect("actor task");
        assert_eq!(terminal.kind, ActorExitKind::Failed);
        assert_eq!(terminal.diagnostic, None);
        let supervisor = ActorRef::first(crate::ActorId(99));
        let observed = actor
            .retire_by(
                supervisor,
                ActorTerminal {
                    kind: ActorExitKind::Cancelled,
                    summary: "late retirement".into(),
                    diagnostic: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(observed, terminal);
        assert!(!actor.terminal().retirement_acknowledged_by(supervisor));
        assert!(terminal.summary.contains("cast probe"));
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn successful_operation_can_reply_and_publish_terminal_in_one_step() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let reply = actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("finish"),
                    reply,
                },
                None,
            )
            .await
            .expect("RPC transport")
            .expect("actor replied")
            .expect("successful actor reply");
        assert_eq!(reply, serde_json::Value::String("finish".into()));
        task.await.expect("actor task");
        assert_eq!(
            actor.terminal().get(),
            Some(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "finished through an agent tool".into(),
                diagnostic: None,
            })
        );
        assert_eq!(&*fixture.calls.lock(), &["shutdown"]);
    }

    #[tokio::test]
    async fn deferred_work_settles_the_caller_before_resuming() {
        let fixture = behavior(false);
        let (actor, task) = spawn_local_actor(None, fixture.behavior)
            .await
            .expect("spawn");
        let reply = actor
            .address()
            .call(
                |reply| KernelMessage::Tool {
                    invocation: tool_invocation("defer"),
                    reply,
                },
                Some(Duration::from_secs(1)),
            )
            .await
            .expect("RPC transport")
            .expect("actor replied")
            .expect("successful actor reply");
        assert_eq!(reply, serde_json::Value::String("defer".into()));
        assert_eq!(&*fixture.calls.lock(), &["reply-ready", "resume-start"]);

        fixture.release.notify_one();
        for _ in 0..20 {
            if fixture.calls.lock().last() == Some(&"resume-end") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fixture.calls.lock().last(), Some(&"resume-end"));

        let terminal = ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: "done".into(),
            diagnostic: None,
        };
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal,
                reply: shutdown_tx.into(),
            })
            .expect("queue shutdown");
        shutdown_rx.await.expect("shutdown reply");
        task.await.expect("actor task");
    }

    #[tokio::test]
    async fn independent_roots_share_routing_but_not_supervision() {
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let first = behavior(false);
        let second = behavior(false);
        let (owner, owner_task) = spawn_local_actor_in_directory(
            None,
            first.behavior,
            crate::Incarnation(41),
            directory.clone(),
        )
        .await
        .expect("first root");
        let (sibling, sibling_task) = spawn_local_actor_in_directory(
            None,
            second.behavior,
            crate::Incarnation(41),
            directory.clone(),
        )
        .await
        .expect("second root");
        assert!(directory.resolve(owner.identity()).await.unwrap().is_some());
        assert!(directory
            .resolve(sibling.identity())
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            directory
                .context(owner.identity())
                .await
                .unwrap()
                .unwrap()
                .identity(),
            owner.identity()
        );
        assert!(directory
            .resolve(crate::ActorRef {
                incarnation: crate::Incarnation(42),
                ..owner.identity()
            })
            .await
            .unwrap()
            .is_none());
        let (spawn_tx, spawn_rx) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("spawn"),
                reply: spawn_tx.into(),
            })
            .expect("spawn child");
        spawn_rx
            .await
            .expect("spawn response")
            .expect("spawn result");
        let child = first.spawned_child.lock().clone().expect("child");
        assert!(directory.resolve(child.identity()).await.unwrap().is_some());
        assert!(directory
            .context(owner.identity())
            .await
            .unwrap()
            .unwrap()
            .owns_child(child.identity())
            .await
            .unwrap());
        owner
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "retire first tree".into(),
                diagnostic: None,
            })
            .await
            .expect("retire first");
        owner_task.await.expect("first task");
        assert!(directory.context(owner.identity()).await.unwrap().is_none());
        assert!(directory
            .context(sibling.identity())
            .await
            .unwrap()
            .is_some());
        assert!(child.terminal().get().is_some());
        assert!(sibling.terminal().get().is_none());
        // Exact retired addresses retain their exits for late observers.
        assert!(directory
            .resolve(owner.identity())
            .await
            .unwrap()
            .unwrap()
            .terminal()
            .get()
            .is_some());
        let (ping_tx, ping_rx) = oneshot::channel();
        sibling
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("second"),
                reply: ping_tx.into(),
            })
            .expect("sibling still callable");
        assert_eq!(ping_rx.await.expect("sibling reply").unwrap(), "second");
        sibling
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "retire sibling".into(),
                diagnostic: None,
            })
            .await
            .expect("retire sibling");
        sibling_task.await.expect("sibling task");
    }

    #[tokio::test]
    async fn logical_identity_recovery_requires_terminal_predecessor_and_rejects_old_handle() {
        let (directory, _directory_task) = LocalActorDirectory::start().await.unwrap();
        let first_behavior = behavior(false);
        let (first, first_task) = spawn_local_actor_in_directory(
            None,
            first_behavior.behavior,
            crate::Incarnation::FIRST,
            directory.clone(),
        )
        .await
        .expect("first incarnation");
        let successor = crate::ActorRef {
            id: first.identity().id,
            incarnation: crate::Incarnation(2),
        };
        assert!(spawn_local_actor_in_directory_with_identity(
            None,
            behavior(false).behavior,
            successor,
            directory.clone(),
        )
        .await
        .is_err());

        first
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Failed,
                summary: "recoverable failure".into(),
                diagnostic: None,
            })
            .await
            .expect("retire predecessor");
        first_task.await.expect("predecessor task");
        let (second, second_task) = spawn_local_actor_in_directory_with_identity(
            None,
            behavior(false).behavior,
            successor,
            directory.clone(),
        )
        .await
        .expect("successor incarnation");
        assert_eq!(second.identity(), successor);
        assert_eq!(
            directory
                .resolve(first.identity())
                .await
                .unwrap()
                .map(|actor| actor.identity()),
            Some(first.identity())
        );
        assert_eq!(
            directory
                .resolve(successor)
                .await
                .unwrap()
                .map(|actor| actor.identity()),
            Some(successor)
        );
        assert!(first
            .address()
            .send_message(KernelMessage::DrainMailbox)
            .is_err());

        second
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "test complete".into(),
                diagnostic: None,
            })
            .await
            .expect("retire successor");
        second_task.await.expect("successor task");
    }

    #[tokio::test]
    async fn child_failure_is_retained_and_notifies_without_killing_owner() {
        let fixture = behavior(false);
        let incarnation = crate::Incarnation(41);
        let (owner, owner_task) =
            spawn_local_actor_in_incarnation(None, fixture.behavior, incarnation)
                .await
                .expect("spawn owner");
        assert_eq!(owner.identity().incarnation, incarnation);
        let (spawn_tx, spawn_rx) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("spawn"),
                reply: spawn_tx.into(),
            })
            .expect("request child");
        spawn_rx.await.expect("spawn reply").expect("spawn result");
        let child = fixture.spawned_child.lock().clone().expect("child handle");
        assert_eq!(child.identity().incarnation, incarnation);
        assert_eq!(
            child
                .report_external_failure(ExternalApplicationFailure {
                    class: crate::ExternalApplicationFailureClass::ProcessLaunch,
                    detail: "codex did not start".into(),
                })
                .await
                .expect("report child application failure"),
            ExternalFailureDisposition::Applied
        );

        let child_terminal = child.terminal().wait().await;
        assert_eq!(child_terminal.kind, ActorExitKind::Failed);
        assert_eq!(child_terminal.diagnostic, None);
        assert!(child_terminal.summary.contains("codex did not start"));
        for _ in 0..20 {
            if !fixture.child_exits.lock().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fixture.child_exits.lock().len(), 1);

        let (ping_tx, ping_rx) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("second"),
                reply: ping_tx.into(),
            })
            .expect("owner remains callable");
        assert_eq!(ping_rx.await.expect("owner reply").unwrap(), "second");

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Shutdown {
                terminal: ActorTerminal {
                    kind: ActorExitKind::Completed,
                    summary: "owner done".into(),
                    diagnostic: None,
                },
                reply: shutdown_tx.into(),
            })
            .expect("shutdown owner");
        shutdown_rx.await.expect("shutdown reply");
        owner_task.await.expect("owner task");
    }
    #[tokio::test]
    async fn compiler_diagnostic_survives_child_kernel_task_and_retirement() {
        use tidepool_toolchain::failclass::{CompileFailureCause, FailureClass, Phase};

        tidepool_testing::eval_harness::require_extract();
        let compile_error = tidepool_testing::with_settlement(|settlement| {
            tidepool_toolchain::artifacts::check_source(
                &tidepool_toolchain::artifacts::SourceCheckRequest {
                    source: &tidepool_testing::fixture_source(
                        "exomonad/actor/src/local_actor/failure_origin.hs",
                    ),
                    include: &[],
                    fallback_module_name: "FailureOrigin",
                },
                settlement,
            )
        })
        .expect_err("the genuine compiler must reject the authored unknown identifier");
        assert!(matches!(
            compile_error,
            tidepool_toolchain::CompileError::Diagnostics(_)
        ));
        let failure =
            crate::ResidentActorWorkbenchError::Compile(compile_error).into_kernel_behavior_error();
        let expected = failure
            .diagnostic
            .clone()
            .expect("compiler classification retained");
        assert_eq!(expected.class, FailureClass::UserHaskell);
        assert_eq!(expected.phase, Phase::Compile);
        assert_eq!(expected.cause, Some(CompileFailureCause::SourceDiagnostics));
        assert!(expected.message.contains("missingChildFailureOrigin"));
        assert!(expected.message.contains("FailureOrigin.hs"));

        let mut child_fixture = behavior(false);
        child_fixture.behavior.resume_failure = Some(failure);
        let mut owner_fixture = behavior(false);
        owner_fixture
            .behavior
            .pending_children
            .push_back(child_fixture.behavior);
        let children = owner_fixture.behavior.spawned_children.clone();
        let (owner, owner_task) = spawn_local_actor(None, owner_fixture.behavior)
            .await
            .expect("spawn owning actor");
        let (reply, receive) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("spawn_queued"),
                reply: reply.into(),
            })
            .expect("admit child through the actual owner");
        receive
            .await
            .expect("child admission reply")
            .expect("child admitted");
        let child = children
            .lock()
            .first()
            .cloned()
            .expect("exact admitted child");
        child
            .address()
            .send_message(KernelMessage::Resume {
                kind: crate::kernel::KernelResume::ContinueProgram,
            })
            .expect("admit serial child kernel task");
        let terminal = tokio::time::timeout(Duration::from_secs(10), child.terminal().wait())
            .await
            .expect("child failure must settle");
        assert_eq!(terminal.kind, ActorExitKind::Failed);
        assert_eq!(terminal.diagnostic, Some(expected));
        let repeated = child
            .shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "later cancellation",
            ))
            .await
            .expect("repeat child observation");
        assert_eq!(repeated, terminal);
        assert_eq!(child.terminal().get(), Some(terminal.clone()));

        let directory = Arc::new(tempfile::tempdir().expect("durable lifecycle directory"));
        let anchor = tidepool_atomic_write::DirectoryAnchor::open_existing(directory.path())
            .expect("durable lifecycle anchor");
        let journal = crate::ActorRecoveryJournal::open(&anchor, "actors.jsonl", directory.clone())
            .await
            .expect("original lifecycle owner");
        let descriptor = crate::ActorDescriptor::new(
            "compiler-failure-child",
            crate::ActorPlacement {
                session: SessionId(1),
                lexical_scope: tidepool_codegen::scope::ScopeId(1),
                resource_scope: tidepool_codegen::suspension::RealmId(1),
            },
        );
        journal
            .admit(child.identity(), &descriptor, &[])
            .await
            .expect("record exact child identity");
        journal
            .retire(child.identity(), terminal.clone())
            .await
            .expect("persist original terminal");
        journal
            .retire(child.identity(), terminal.clone())
            .await
            .expect("idempotent same retirement");
        assert!(journal
            .retire(
                child.identity(),
                ActorTerminal::new(ActorExitKind::Cancelled, "later cleanup",)
            )
            .await
            .is_err());
        drop(journal);
        let journal =
            crate::ActorRecoveryJournal::open_existing(&anchor, "actors.jsonl", directory.clone())
                .await
                .expect("reopen typed diagnostic evidence");
        assert_eq!(journal.records().await.unwrap()[0].terminal, Some(terminal));

        let (reply, receive) = oneshot::channel();
        owner
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("second"),
                reply: reply.into(),
            })
            .expect("failure remains isolated to its child");
        assert_eq!(
            receive.await.expect("owner reply").expect("owner alive"),
            "second"
        );
        owner
            .shutdown(ActorTerminal::new(ActorExitKind::Completed, "owner done"))
            .await
            .expect("retire owner");
        owner_task.await.expect("owner task");
    }

    #[tokio::test]
    async fn owner_failure_propagates_failure_instead_of_intentional_cancellation() {
        for kind in [ActorExitKind::Failed, ActorExitKind::Cancelled] {
            let fixture = behavior(false);
            let (owner, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
            let (reply, received) = oneshot::channel();
            owner
                .address()
                .send_message(KernelMessage::Tool {
                    invocation: tool_invocation("spawn"),
                    reply: reply.into(),
                })
                .unwrap();
            received.await.unwrap().unwrap();
            let child = fixture.spawned_child.lock().clone().unwrap();
            owner
                .shutdown(ActorTerminal {
                    kind,
                    summary: "stop owner".into(),
                    diagnostic: None,
                })
                .await
                .unwrap();
            task.await.unwrap();
            assert_eq!(child.terminal().wait().await.kind, kind);
        }
    }

    #[tokio::test]
    async fn child_cleanup_retains_owner_components_and_refuses_mismatched_receipt() {
        use crate::CleanupComponentOutcome::{Confirmed, Unconfirmed, Unsupported};
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, parent_task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let mut child = behavior(false).behavior;
        child.shutdown_override = Some(ShutdownOverride::Fixed(
            Unconfirmed("owned hook refusal λ".into()),
            Unsupported,
        ));
        let child = context.spawn_child(None, child).await.unwrap();
        let mut confirmed = behavior(false).behavior;
        confirmed.shutdown_override = Some(ShutdownOverride::Fixed(Confirmed, Confirmed));
        let confirmed = context.spawn_child(None, confirmed).await.unwrap();
        let outcome =
            shutdown_children(&context, ActorExitKind::Cancelled, Duration::from_secs(1)).await;
        let retained = child
            .terminal()
            .cleanup()
            .expect("child owner retained cleanup");
        assert_eq!(retained.actor(), child.identity());
        assert_eq!(retained.hook(), &Unconfirmed("owned hook refusal λ".into()));
        assert_eq!(retained.realm(), &Unsupported);
        assert_eq!(retained.children(), &Confirmed);
        let Unconfirmed(detail) = outcome else {
            panic!("child refusal must remain unconfirmed")
        };
        assert!(detail.contains(&format!("child {:?}", child.identity())));
        assert!(detail.contains(&format!("receipt actor {:?}", retained.actor())));
        assert!(detail.contains("hook=Unconfirmed(\"owned hook refusal λ\")"));
        assert!(detail.contains("realm=Unsupported"));
        assert!(detail.contains("children=Confirmed"));

        // Observe the real retained receipt against another expected owner;
        // the reporting helper cannot turn matching component values into identity.
        let confirmed_receipt = confirmed
            .terminal()
            .cleanup()
            .expect("confirmed owner receipt");
        assert_eq!(
            retained_child_cleanup(confirmed.identity(), &confirmed_receipt),
            Confirmed
        );
        let mismatch = retained_child_cleanup(parent.identity(), &confirmed_receipt);
        let Unconfirmed(detail) = mismatch else {
            panic!("mismatched owner cannot confirm")
        };
        assert!(detail.contains("identity mismatch"));
        assert!(detail.contains(&format!("child {:?}", parent.identity())));
        assert!(detail.contains(&format!("receipt actor {:?}", confirmed.identity())));
        assert!(detail.contains("hook=Confirmed; realm=Confirmed; children=Confirmed"));
        parent
            .shutdown(ActorTerminal::new(ActorExitKind::Completed, "test done"))
            .await
            .unwrap();
        parent_task.await.unwrap();
    }

    #[tokio::test]
    async fn cleanup_child_force_and_terminal_only_never_confirm() {
        let terminal_only = RetainedActorExit::new();
        publish_exit(
            &terminal_only,
            &ActorTerminal::new(ActorExitKind::Cancelled, "forced terminal"),
            ExitAuthority::SupervisorForced,
        );
        assert!(terminal_only.get().is_some());
        assert!(terminal_only.cleanup().is_none());

        let observations = Arc::new(Mutex::new(Vec::new()));
        let (parent, parent_task) = spawn_local_actor(None, observed_probe(&observations))
            .await
            .unwrap();
        let context = observations.lock()[0].0.clone();
        let fixture = behavior(false);
        let actor = context.spawn_child(None, fixture.behavior).await.unwrap();
        let (reply, receiver) = tokio::sync::oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("first"),
                reply: reply.into(),
            })
            .unwrap();
        for _ in 0..1000 {
            if fixture.calls.lock().contains(&"first-start") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(fixture.calls.lock().contains(&"first-start"));
        let result =
            shutdown_children(&context, ActorExitKind::Cancelled, Duration::from_millis(1)).await;
        assert!(matches!(
            result,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        // best-effort: draining the paired oneshot; its value isn't asserted here.
        receiver.await.ok();
        for _ in 0..1000 {
            if actor.terminal().cleanup().is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
        let cleanup = actor
            .terminal()
            .cleanup()
            .expect("task owner retains uncertainty");
        assert_eq!(cleanup.actor, actor.identity());
        for component in [&cleanup.hook, &cleanup.realm, &cleanup.children] {
            assert!(
                matches!(component, crate::CleanupComponentOutcome::Unconfirmed(_)),
                "forced task loss must not manufacture component confirmation: {component:?}"
            );
        }
        assert!(!cleanup.is_confirmed());
        let observed = actor
            .shutdown_with_cleanup(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "observe only".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        assert!(!observed.cleanup.is_confirmed());
        assert_eq!(observed.cleanup.actor(), actor.identity());
        assert!(context
            .forget_terminal_actor(actor.identity())
            .await
            .unwrap());
        assert!(context.children().await.unwrap().is_empty());
        assert!(
            matches!(
                shutdown_children(&context, ActorExitKind::Cancelled, Duration::from_millis(1))
                    .await,
                crate::CleanupComponentOutcome::Unconfirmed(_)
            ),
            "forgetting routing must not erase cleanup uncertainty"
        );
        parent
            .shutdown(ActorTerminal::new(ActorExitKind::Completed, "parent done"))
            .await
            .unwrap();
        parent_task.await.unwrap();
    }
    #[tokio::test]
    async fn startup_admission_cancellation_is_retained_before_barrier() {
        for cancel in [false, true] {
            let observations = Arc::new(Mutex::new(Vec::new()));
            let (owner, task) = spawn_local_actor(None, observed_probe(&observations))
                .await
                .unwrap();
            let context = observations.lock()[0].0.clone();
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let mut child = behavior(false).behavior;
            child.startup_gate = Some((entered.clone(), release.clone()));
            let spawning_context = context.clone();
            let spawning =
                tokio::spawn(async move { spawning_context.spawn_child(None, child).await });
            entered.notified().await;
            let pending = context.children().await.unwrap();
            assert_eq!(
                pending.len(),
                1,
                "owner registers custody before startup finishes"
            );
            assert!(
                pending[0].admit_transaction().await.is_err(),
                "starting child cannot admit ordinary work"
            );
            if cancel {
                spawning.abort();
                assert!(spawning.await.unwrap_err().is_cancelled());
            } else {
                release.notify_one();
                let child = spawning.await.unwrap().unwrap();
                assert_eq!(child.identity(), pending[0].identity());
                assert!(context.owns_child(child.identity()).await.unwrap());
            }
            context.directory.close_run_admission().await.unwrap();
            // Admitted work survives its observer; release the real startup barrier.
            release.notify_one();
            let preparations = context
                .directory
                .settle_root_preparations(Duration::from_secs(1))
                .await;
            if cancel {
                assert!(matches!(
                    preparations,
                    crate::CleanupComponentOutcome::Unconfirmed(_)
                ));
            }
            // Preparation settlement and child routing are separate owner facts.
            // A routed child disappearing cannot discharge preparation uncertainty.
            let outcome = combine_cleanup(
                preparations,
                shutdown_children(&context, ActorExitKind::Cancelled, Duration::from_secs(1)).await,
            );
            // Probe behavior cannot prove resource-scope cleanup even on successful startup.
            assert!(!matches!(
                outcome,
                crate::CleanupComponentOutcome::Confirmed
            ));
            assert!(context
                .spawn_child(None, behavior(false).behavior)
                .await
                .is_err());
            owner
                .shutdown_with_cleanup(ActorTerminal {
                    kind: ActorExitKind::Completed,
                    summary: "test done".into(),
                    diagnostic: None,
                })
                .await
                .unwrap();
            task.await.unwrap();
        }
    }

    // --- Actor exit contract (Q1-B, Q2-B, single publication owner, one
    // shutdown deadline) ---

    /// A behavior whose `pause_failed_handler` always retains the failed
    /// input, mirroring the resident actor's real pausing behavior.
    /// `ProbeBehavior` has no such override and always fails outright, which
    /// is not useful for exercising Q1-B (pausing must be possible at all
    /// before "skip the pause while draining" is a meaningful assertion).
    struct PausingProbe {
        calls: Arc<Mutex<Vec<&'static str>>>,
        block: Arc<Notify>,
        paused: Arc<AtomicBool>,
    }

    impl PausingProbe {
        fn workbench(
            &mut self,
            _context: &KernelContext,
            _invocation: crate::ActorWorkbenchInvocation,
            _control: Option<std::sync::Arc<crate::WorkbenchExecutionControl>>,
        ) -> BoxFuture<'_, Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>> {
            Box::pin(async {
                Ok(KernelStep::Continue(WorkbenchResponse {
                    status: WorkbenchRunStatus::Committed,
                    summary: None,
                    items: Vec::new(),
                    next_index: 0,
                    total: 0,
                    publication: None,
                }))
            })
        }
    }

    impl KernelBehavior for PausingProbe {
        fn begin_drain(&mut self) -> Result<(), KernelBehaviorError> {
            if self.paused.load(Ordering::SeqCst) {
                Err(KernelBehaviorError {
                    detail: "actor is paused".into(),
                    diagnostic: None,
                })
            } else {
                Ok(())
            }
        }

        fn drain<'a>(
            &'a mut self,
            _context: &'a KernelContext,
        ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async {
                Ok(KernelStep::Stop {
                    output: (),
                    terminal: ActorTerminal {
                        kind: ActorExitKind::Completed,
                        summary: "drained".into(),
                        diagnostic: None,
                    },
                })
            })
        }

        fn pause_failed_handler<'a>(
            &'a mut self,
            context: &'a KernelContext,
            detail: &'a str,
        ) -> BoxFuture<'a, bool> {
            Box::pin(async move {
                self.calls.lock().push("paused");
                self.paused.store(true, Ordering::SeqCst);
                context
                    .lifecycle()
                    .retained_terminal()
                    .publish_paused(detail.to_owned());
                true
            })
        }

        fn shutdown_components<'a>(
            &'a mut self,
            _context: &'a KernelContext,
            _terminal: &'a ActorTerminal,
            _deadline: tokio::time::Instant,
        ) -> BoxFuture<
            'a,
            (
                crate::CleanupComponentOutcome,
                crate::CleanupComponentOutcome,
            ),
        > {
            Box::pin(async {
                (
                    crate::CleanupComponentOutcome::Confirmed,
                    crate::CleanupComponentOutcome::Confirmed,
                )
            })
        }

        fn start(
            &mut self,
            _context: &KernelContext,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            Box::pin(async { Ok(KernelStep::Continue(())) })
        }

        fn cast(
            &mut self,
            _context: &KernelContext,
            _sender: ActorRef,
            request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<()>, KernelBehaviorError>> {
            let session = request.session();
            let block = Arc::clone(&self.block);
            Box::pin(async move {
                if session == SessionId(1) {
                    block.notified().await;
                    Ok(KernelStep::Continue(()))
                } else {
                    Err(KernelBehaviorError {
                        detail: "second cast failed".into(),
                        diagnostic: None,
                    })
                }
            })
        }

        fn call(
            &mut self,
            _context: &KernelContext,
            _caller: ActorRef,
            _ancestry: crate::CallAncestry,
            request: MailboxValue,
        ) -> BoxFuture<'_, Result<KernelStep<MailboxValue>, KernelBehaviorError>> {
            Box::pin(async move { Ok(KernelStep::Continue(request)) })
        }

        fn tool<'a>(
            &'a mut self,
            context: &'a KernelContext,
            _invocation: ToolInvocation,
            _hosted_checkpoint_capture: Option<Arc<dyn crate::HostedCheckpointCapture>>,
        ) -> BoxFuture<'a, Result<KernelStep<serde_json::Value>, KernelInvocationFailure>> {
            Box::pin(async move {
                Err(KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: context.identity(),
                    detail: "pausing probe has no tools".into(),
                    diagnostic: None,
                })
            })
        }

        fn dispatch_workbench(
            &mut self,
            _context: &KernelContext,
            invocation: crate::ActorWorkbenchInvocation,
            control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> crate::WorkbenchDispatch<Self> {
            crate::WorkbenchDispatch::Sequential {
                invocation,
                control,
                executor: |mut behavior, context, invocation, control| {
                    Box::pin(async move {
                        let result = behavior.workbench(&context, invocation, control).await;
                        (behavior, crate::OwnedActorCompletion::new(move |_| result))
                    })
                },
            }
        }

        fn external_application_failed(
            &mut self,
            _context: &KernelContext,
            _failure: ExternalApplicationFailure,
        ) -> BoxFuture<'_, ExternalFailureDisposition> {
            Box::pin(async { ExternalFailureDisposition::Applied })
        }

        fn shutdown(
            &mut self,
            _context: &KernelContext,
            _terminal: &ActorTerminal,
        ) -> BoxFuture<'_, Result<(), KernelBehaviorError>> {
            Box::pin(async { Ok(()) })
        }

        fn stopped(
            &mut self,
            _context: &KernelContext,
            _terminal: &ActorTerminal,
        ) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn child_exited(&mut self, _notice: ChildExitNotice) {}
    }

    /// Q1-B: a handler failure while a drain was already requested ends the
    /// actor `Failed` immediately, never `Paused`.
    #[tokio::test(start_paused = true)]
    async fn paused_handler_while_draining_publishes_failed_exit() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let block = Arc::new(Notify::new());
        let paused = Arc::new(AtomicBool::new(false));
        let probe = PausingProbe {
            calls: Arc::clone(&calls),
            block: Arc::clone(&block),
            paused,
        };
        let (actor, task) = spawn_local_actor(None, probe).await.unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _connection = actor
            .terminal()
            .connect_lifecycle(move |event| tx.send(event).is_ok());

        let dropped = Arc::new(AtomicUsize::new(0));
        let sender = ActorRef::first(crate::ActorId(1));
        actor
            .address()
            .send_message(KernelMessage::Cast {
                sender,
                request: MailboxValue::probe(SessionId(1), Arc::clone(&dropped)),
            })
            .unwrap();
        // Let the actor start processing the first (blocking) cast before the
        // drain request and the second cast are enqueued behind it.
        tokio::task::yield_now().await;

        let (drain_reply, drain_rx) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Drain {
                reply: drain_reply.into(),
            })
            .unwrap();
        actor
            .address()
            .send_message(KernelMessage::Cast {
                sender,
                request: MailboxValue::probe(SessionId(2), Arc::clone(&dropped)),
            })
            .unwrap();

        block.notify_one();

        drain_rx.await.unwrap().unwrap();
        let terminal = actor.terminal().wait().await;
        task.await.unwrap();

        assert_eq!(terminal.kind, ActorExitKind::Failed);
        assert!(terminal.summary.contains("second cast failed"));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![
                ActorLifecycle::Live,
                ActorLifecycle::Exited(terminal.clone())
            ]
        );
        assert!(
            calls.lock().is_empty(),
            "pause_failed_handler must not run once a drain was requested"
        );
        assert!(actor.terminal().cleanup().unwrap().is_confirmed());
    }

    /// A pause that happens *before* a drain was requested is unaffected by
    /// Q1-B: `begin_drain` keeps rejecting a paused actor explicitly.
    #[tokio::test(start_paused = true)]
    async fn pause_before_drain_still_rejects_drain_and_stays_live() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let block = Arc::new(Notify::new());
        let paused = Arc::new(AtomicBool::new(false));
        let probe = PausingProbe {
            calls: Arc::clone(&calls),
            block,
            paused,
        };
        let (actor, task) = spawn_local_actor(None, probe).await.unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _connection = actor
            .terminal()
            .connect_lifecycle(move |event| tx.send(event).is_ok());

        let dropped = Arc::new(AtomicUsize::new(0));
        let sender = ActorRef::first(crate::ActorId(1));
        actor
            .address()
            .send_message(KernelMessage::Cast {
                sender,
                request: MailboxValue::probe(SessionId(2), Arc::clone(&dropped)),
            })
            .unwrap();
        for _ in 0..1000 {
            if !calls.lock().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(&*calls.lock(), &["paused"]);

        let rejection = actor.drain().await.expect_err("paused actor rejects drain");
        assert!(matches!(
            rejection,
            crate::KernelInvocationFailure::Rejected { .. }
        ));
        assert!(actor.terminal().get().is_none());
        assert_eq!(
            actor.terminal().lifecycle(),
            ActorLifecycle::Paused("actor cast failed: second cast failed".into())
        );

        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary: "test finished".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();

        let events = rx.try_iter().collect::<Vec<_>>();
        assert_eq!(events[0], ActorLifecycle::Live);
        assert!(matches!(events[1], ActorLifecycle::Paused(_)));
        assert!(matches!(
            events.last().unwrap(),
            ActorLifecycle::Exited(terminal) if terminal.kind == ActorExitKind::Cancelled
        ));
    }

    #[tokio::test]
    async fn forest_shutdown_preserves_confirmed_and_unconfirmed_component_evidence() {
        use crate::{CleanupComponentOutcome as Component, ForestRootShutdown};
        for realm in [
            Component::Confirmed,
            Component::Unconfirmed("busy resident machine".into()),
            Component::Unsupported,
        ] {
            let mut fixture = behavior(false);
            fixture.behavior.shutdown_override =
                Some(ShutdownOverride::Fixed(Component::Confirmed, realm.clone()));
            let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
            let outcome =
                crate::resident_actor::shutdown_forest_root(&actor, Duration::from_secs(1)).await;
            task.await.unwrap();
            assert_eq!(
                outcome.is_confirmed(),
                matches!(realm, Component::Confirmed)
            );
            let ForestRootShutdown::Settled(shutdown) = outcome else {
                panic!("actor did not settle");
            };
            assert_eq!(shutdown.cleanup.actor(), actor.identity());
            assert_eq!(shutdown.cleanup.realm(), &realm);
            assert_eq!(shutdown.terminal.kind, ActorExitKind::Cancelled);
            let repeated =
                crate::resident_actor::shutdown_forest_root(&actor, Duration::from_secs(1)).await;
            assert_eq!(repeated, ForestRootShutdown::Settled(shutdown));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn forest_shutdown_timeout_remains_unconfirmed_after_forced_actor_exit() {
        let mut fixture = behavior(false);
        fixture.behavior.shutdown_override =
            Some(ShutdownOverride::HangRealmForever(Arc::new(Notify::new())));
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let outcome =
            crate::resident_actor::shutdown_forest_root(&actor, Duration::from_secs(1)).await;
        assert_eq!(
            outcome,
            crate::ForestRootShutdown::TimedOut {
                actor: actor.identity()
            }
        );
        assert!(!outcome.is_confirmed());
        task.await.unwrap();
        assert!(
            !outcome.is_confirmed(),
            "scheduler exit must not confirm resource cleanup"
        );
    }

    #[tokio::test]
    async fn final_child_observation_failure_keeps_completed_exit_unconfirmed() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let observations = Arc::new(Mutex::new(Vec::new()));
        let mut fixture = behavior(false);
        fixture.behavior.start_observations = Some(observations.clone());
        fixture
            .behavior
            .pending_children
            .push_back(behavior(false).behavior);
        fixture.behavior.shutdown_override = Some(ShutdownOverride::Gate(
            Arc::clone(&entered),
            Arc::clone(&release),
        ));
        let children = fixture.behavior.spawned_children.clone();
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let (reply, receive) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("spawn_queued"),
                reply: reply.into(),
            })
            .unwrap();
        receive.await.unwrap().unwrap();
        let child = children.lock()[0].clone();
        let directory = observations.lock()[0].0.directory.clone();
        let shutdown = tokio::spawn({
            let actor = actor.clone();
            async move {
                actor
                    .shutdown(ActorTerminal::new(ActorExitKind::Completed, "done"))
                    .await
            }
        });
        entered.notified().await;
        assert!(
            child.terminal().get().is_some(),
            "real child shutdown precedes the gate"
        );
        directory.stop_owner_for_test().await;
        release.notify_one();
        let terminal = shutdown.await.unwrap().unwrap();
        task.await.unwrap();
        assert_eq!(terminal.kind, ActorExitKind::Completed);
        assert!(matches!(
            actor.terminal().cleanup().unwrap().children(),
            crate::CleanupComponentOutcome::Unconfirmed(detail)
                if detail.contains("final child ownership observation")
        ));

        let (empty, empty_task) = spawn_local_actor(None, behavior(false).behavior)
            .await
            .unwrap();
        empty
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "empty inventory",
            ))
            .await
            .unwrap();
        empty_task.await.unwrap();
        assert!(matches!(
            empty.terminal().cleanup().unwrap().children(),
            crate::CleanupComponentOutcome::Confirmed
        ));
    }

    #[tokio::test]
    async fn stopped_projection_publishes_cleanup_only_after_it_finishes() {
        use crate::CleanupComponentOutcome::{Confirmed, Unconfirmed};
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let mut fixture = behavior(false);
        fixture.behavior.shutdown_override = Some(ShutdownOverride::Fixed(Confirmed, Confirmed));
        fixture.behavior.stopped_override =
            Some(StoppedOverride::Gate(entered.clone(), release.clone()));
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
        let shutdown = tokio::spawn({
            let actor = actor.clone();
            async move {
                actor
                    .shutdown(ActorTerminal::new(ActorExitKind::Completed, "done"))
                    .await
            }
        });
        entered.notified().await;
        assert_eq!(
            actor.terminal().get().unwrap().kind,
            ActorExitKind::Completed
        );
        assert!(actor.terminal().cleanup().is_none());
        let early = actor
            .shutdown_with_cleanup(ActorTerminal::new(ActorExitKind::Cancelled, "late"))
            .await
            .unwrap();
        assert_eq!(early.terminal.kind, ActorExitKind::Completed);
        assert!(matches!(early.cleanup.hook(), Unconfirmed(_)));
        release.notify_one();
        assert_eq!(
            shutdown.await.unwrap().unwrap().kind,
            ActorExitKind::Completed
        );
        task.await.unwrap();
        let cleanup = actor.terminal().cleanup().unwrap();
        assert!(matches!(cleanup.hook(), Confirmed));
        assert!(matches!(cleanup.realm(), Confirmed));
        assert!(matches!(cleanup.children(), Confirmed));

        let mut panic_fixture = behavior(false);
        panic_fixture.behavior.shutdown_override =
            Some(ShutdownOverride::Fixed(Confirmed, Confirmed));
        panic_fixture.behavior.stopped_override = Some(StoppedOverride::Panic);
        let (panicked, panic_task) = spawn_local_actor(None, panic_fixture.behavior)
            .await
            .unwrap();
        let _ = panicked
            .shutdown(ActorTerminal::new(
                ActorExitKind::Completed,
                "stopped panics",
            ))
            .await;
        let _ = panic_task.await;
        assert_eq!(
            panicked.terminal().get().unwrap().kind,
            ActorExitKind::Completed
        );
        let cleanup = panicked.terminal().cleanup().unwrap();
        assert!(matches!(cleanup.hook(), Unconfirmed(detail)
            if detail.contains("stopped projection")));
        assert!(matches!(cleanup.realm(), Confirmed));
        assert!(matches!(cleanup.children(), Confirmed));
    }

    /// Q2-B: unconfirmed hook/resource-scope cleanup no longer rewrites the exit kind
    /// to `Failed`. The requested kind is preserved and cleanup uncertainty
    /// stays a separate, already-retained fact.
    #[tokio::test(start_paused = true)]
    async fn unconfirmed_cleanup_preserves_requested_exit_kind() {
        for kind in [ActorExitKind::Completed, ActorExitKind::Cancelled] {
            let mut fixture = behavior(false);
            fixture.behavior.shutdown_override = Some(ShutdownOverride::Fixed(
                crate::CleanupComponentOutcome::Unconfirmed("hook".into()),
                crate::CleanupComponentOutcome::Confirmed,
            ));
            let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let _connection = actor
                .terminal()
                .connect_lifecycle(move |event| tx.send(event).is_ok());

            let terminal = actor
                .shutdown(ActorTerminal {
                    kind,
                    summary: "test".into(),
                    diagnostic: None,
                })
                .await
                .unwrap();
            task.await.unwrap();

            assert_eq!(terminal.kind, kind);
            assert!(!actor.terminal().cleanup().unwrap().is_confirmed());
            assert_eq!(
                rx.try_iter().collect::<Vec<_>>(),
                vec![
                    ActorLifecycle::Live,
                    ActorLifecycle::Exited(terminal.clone())
                ]
            );
        }
    }

    /// Single publication owner: the owner's own exit is never published
    /// (via `finish_actor`/`publish_exit`) before every child already has an
    /// exit.
    #[tokio::test(start_paused = true)]
    async fn owner_exit_follows_every_child_exit() {
        let events: Arc<Mutex<Vec<(&'static str, ActorLifecycle)>>> =
            Arc::new(Mutex::new(Vec::new()));

        let mut fixture = behavior(false);
        fixture
            .behavior
            .pending_children
            .push_back(behavior(false).behavior);
        fixture
            .behavior
            .pending_children
            .push_back(behavior(false).behavior);
        let spawned_children = Arc::clone(&fixture.behavior.spawned_children);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();

        let mut connections = Vec::new();
        let parent_events = Arc::clone(&events);
        connections.push(actor.terminal().connect_lifecycle(move |event| {
            parent_events.lock().push(("parent", event));
            true
        }));

        for _ in 0..2 {
            let (reply, receive) = oneshot::channel();
            actor
                .address()
                .send_message(KernelMessage::Tool {
                    invocation: tool_invocation("spawn_queued"),
                    reply: reply.into(),
                })
                .unwrap();
            receive.await.unwrap().unwrap();
        }
        let children = spawned_children.lock().clone();
        assert_eq!(children.len(), 2);
        for child in &children {
            let child_events = Arc::clone(&events);
            connections.push(child.terminal().connect_lifecycle(move |event| {
                child_events.lock().push(("child", event));
                true
            }));
        }

        actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "owner done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
        drop(connections);

        let log = events.lock().clone();
        let parent_exit = log
            .iter()
            .position(|(who, event)| *who == "parent" && matches!(event, ActorLifecycle::Exited(_)))
            .expect("parent exit recorded");
        let child_exits: Vec<_> = log
            .iter()
            .enumerate()
            .filter(|(_, (who, event))| {
                *who == "child" && matches!(event, ActorLifecycle::Exited(_))
            })
            .map(|(index, _)| index)
            .collect();
        assert_eq!(child_exits.len(), 2);
        assert!(
            child_exits.iter().all(|&index| index < parent_exit),
            "both child exits must precede the owner's exit: {log:?}"
        );
    }

    /// W3: a child whose `shutdown_components` never confirms is forced
    /// (published `Cancelled` by the supervisor, then killed) once the
    /// children's share of the shutdown deadline elapses, so the owner's own
    /// exit still publishes rather than hanging on the hung child.
    #[tokio::test(start_paused = true)]
    async fn hung_child_is_forced_before_owner_publishes() {
        let events: Arc<Mutex<Vec<(&'static str, ActorLifecycle)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let hang = Arc::new(Notify::new());

        let mut fixture = behavior(false);
        let mut child = behavior(false).behavior;
        child.shutdown_override = Some(ShutdownOverride::HangRealmForever(Arc::clone(&hang)));
        fixture.behavior.pending_children.push_back(child);
        let spawned_children = Arc::clone(&fixture.behavior.spawned_children);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();

        let (reply, receive) = oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Tool {
                invocation: tool_invocation("spawn_queued"),
                reply: reply.into(),
            })
            .unwrap();
        receive.await.unwrap().unwrap();
        let child_ref = spawned_children.lock()[0].clone();

        let mut connections = Vec::new();
        let parent_events = Arc::clone(&events);
        connections.push(actor.terminal().connect_lifecycle(move |event| {
            parent_events.lock().push(("parent", event));
            true
        }));
        let child_events = Arc::clone(&events);
        connections.push(child_ref.terminal().connect_lifecycle(move |event| {
            child_events.lock().push(("child", event));
            true
        }));

        let terminal = actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "owner done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();
        drop(connections);

        assert_eq!(terminal.kind, ActorExitKind::Completed);
        assert!(matches!(
            actor.terminal().cleanup().unwrap().children(),
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        assert!(child_ref.terminal().cleanup().is_none());
        let child_terminal = child_ref
            .terminal()
            .get()
            .expect("child was force-published");
        assert_eq!(child_terminal.kind, ActorExitKind::Cancelled);
        assert!(child_terminal.summary.contains("owner actor stopped"));

        let log = events.lock().clone();
        let child_exit = log
            .iter()
            .position(|(who, event)| *who == "child" && matches!(event, ActorLifecycle::Exited(_)))
            .expect("child exit recorded");
        let parent_exit = log
            .iter()
            .position(|(who, event)| *who == "parent" && matches!(event, ActorLifecycle::Exited(_)))
            .expect("parent exit recorded");
        assert!(child_exit < parent_exit);
    }

    /// One shutdown deadline: a resource-scope checkout that never confirms on its own
    /// is still bounded by `finish_actor`'s deadline, so exit publication
    /// cannot be delayed unboundedly by a busy machine.
    #[tokio::test(start_paused = true)]
    async fn busy_machine_cannot_delay_exit_past_deadline() {
        let mut fixture = behavior(false);
        fixture.behavior.shutdown_override = Some(ShutdownOverride::HangRealmUntilDeadline);
        let (actor, task) = spawn_local_actor(None, fixture.behavior).await.unwrap();

        let start = tokio::time::Instant::now();
        let terminal = actor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        task.await.unwrap();

        assert_eq!(terminal.kind, ActorExitKind::Completed);
        assert_eq!(tokio::time::Instant::now() - start, SHUTDOWN_BUDGET);
        assert!(matches!(
            actor.terminal().cleanup().unwrap().realm(),
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
    }

    /// Single publication owner, W2: the replacement fence publishes the
    /// predecessor's exit through `finish_actor`'s `Disposition::Replaced`
    /// arm, the same function that publishes an ordinary stop.
    #[tokio::test(start_paused = true)]
    async fn replacement_fence_publishes_through_finish_actor() {
        let (successor, successor_task) = spawn_local_actor(None, behavior(false).behavior)
            .await
            .unwrap();
        let observations = Arc::new(Mutex::new(Vec::new()));
        let (placeholder, placeholder_task) =
            spawn_local_actor(None, observed_probe(&observations))
                .await
                .unwrap();
        let terminal = placeholder.terminal().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let _connection = terminal.connect_lifecycle(move |event| tx.send(event).is_ok());
        let context = Arc::new(observations.lock()[0].0.clone());
        let lifecycle = context.lifecycle().clone();
        // This unit boundary checks publication by finish_actor after its
        // caller has selected a disposition; transfer authority is tested separately.
        let mut state = LocalActorState {
            active_ingress: None,
            replacement: None,
            drain: DrainState::Open,
            lifecycle,
            context,
            behavior: BehaviorSlot(Some(Box::new(behavior(false).behavior))),
            abnormal_retirement: None,
            pending_tasks: HashMap::new(),
            next_task_generation: 0,
            pending_child_exits: Vec::new(),
            terminal: terminal.clone(),
            pending_cleanup: None,
            deferred_mailbox: VecDeque::new(),
            mailbox_drain_scheduled: false,
        };

        let summary = format!("replaced by {:?}", successor.identity());
        let published = finish_actor(
            placeholder.address(),
            &mut state,
            Disposition::Replaced {
                successor: successor.identity(),
                summary: summary.clone(),
            },
        )
        .await;

        assert_eq!(
            published,
            ActorTerminal {
                kind: ActorExitKind::Cancelled,
                summary,
                diagnostic: None,
            }
        );
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![
                ActorLifecycle::Live,
                ActorLifecycle::Exited(published.clone())
            ]
        );
        assert_eq!(terminal.successor(), Some(successor.identity()));
        assert_eq!(terminal.requested_shutdown(), Some(published.clone()));
        assert!(terminal.cleanup().unwrap().is_confirmed());

        placeholder_task.await.unwrap();
        successor
            .shutdown(ActorTerminal {
                kind: ActorExitKind::Completed,
                summary: "test done".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        successor_task.await.unwrap();
    }
}

#[cfg(test)]
#[path = "local_actor/terminal_transfer_tests.rs"]
mod terminal_transfer_tests;
