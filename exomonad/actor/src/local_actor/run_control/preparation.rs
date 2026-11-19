//! Supervised preparation and acknowledged result delivery.
use super::*;

use crate::resident_workbench::{
    ActorGenerationBodyOutcome, ActorGenerationPublicationBody,
    ActorGenerationPublicationBodyCompletion, ActorGenerationPublicationBodyResult,
    ActorGenerationPublicationDriver, ActorPublicationAttemptObserver,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum PublicationNonStartKind {
    SupervisorSendFailed,
    SpawnFailed,
    WorkerSendFailed,
    AttemptChanged,
    CandidateChanged,
    TransferOwnerLostBeforeExecute,
}

pub(super) enum PublicationNonStart {
    SupervisorSendFailed,
    SpawnFailed(ractor::SpawnErr),
    WorkerSendFailed,
    AttemptChanged,
    CandidateChanged,
    TransferOwnerLostBeforeExecute,
}

impl PublicationNonStart {
    pub(super) fn kind(&self) -> PublicationNonStartKind {
        match self {
            Self::SupervisorSendFailed => PublicationNonStartKind::SupervisorSendFailed,
            Self::SpawnFailed(_) => PublicationNonStartKind::SpawnFailed,
            Self::WorkerSendFailed => PublicationNonStartKind::WorkerSendFailed,
            Self::AttemptChanged => PublicationNonStartKind::AttemptChanged,
            Self::CandidateChanged => PublicationNonStartKind::CandidateChanged,
            Self::TransferOwnerLostBeforeExecute => {
                PublicationNonStartKind::TransferOwnerLostBeforeExecute
            }
        }
    }
}

pub(super) enum PublicationDelivery {
    NotStarted {
        body: ActorGenerationPublicationBody,
        reason: PublicationNonStart,
    },
    Observed {
        body: ActorGenerationPublicationBodyResult,
    },
}

#[derive(Clone, Copy, Debug)]
pub(super) enum PublicationOutcomeObservation {
    Visible,
    Refused,
    Unconfirmed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PublicationNotificationObservation {
    NotRequired,
    Accepted,
    Refused,
    Unobserved,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum PublicationTerminalObservation {
    NotStarted(PublicationNonStartKind),
    Completed {
        outcome: PublicationOutcomeObservation,
    },
    ProducerLostAfterExecute,
}

/// Only compact tags survive in terminal metadata. Even an error's full primary
/// Arc can recursively retain a published generation; it belongs to custody.
pub(super) struct PublicationWriter {
    sender: Option<oneshot::Sender<PublicationDelivery>>,
    terminal: Arc<std::sync::OnceLock<PublicationTerminalObservation>>,
    actor: ActorRef,
    observer: ActorPublicationAttemptObserver,
    control: RactorRef<RunControlMessage>,
    #[cfg(test)]
    lose_delivery_after_completion: Option<tidepool_codegen::scope::ScopeId>,
}

impl PublicationWriter {
    #[cfg(test)]
    pub(super) fn lose_delivery_after_completion_for_test(
        mut self,
        captured_source: tidepool_codegen::scope::ScopeId,
    ) -> Self {
        self.lose_delivery_after_completion = Some(captured_source);
        self
    }

    fn deliver(&mut self, delivery: PublicationDelivery) {
        let observed = match &delivery {
            PublicationDelivery::NotStarted { reason, .. } => {
                PublicationTerminalObservation::NotStarted(reason.kind())
            }
            PublicationDelivery::Observed { body } => {
                let outcome = match body.completion() {
                    ActorGenerationPublicationBodyCompletion::Observed { outcome, .. } => {
                        match outcome {
                            Ok(ActorGenerationBodyOutcome::Visible { .. }) => {
                                PublicationOutcomeObservation::Visible
                            }
                            Ok(ActorGenerationBodyOutcome::Refused(_)) => {
                                PublicationOutcomeObservation::Refused
                            }
                            Ok(ActorGenerationBodyOutcome::Unconfirmed(_)) => {
                                PublicationOutcomeObservation::Unconfirmed
                            }
                            Err(_) => PublicationOutcomeObservation::Failed,
                        }
                    }
                    ActorGenerationPublicationBodyCompletion::Unobserved { .. } => {
                        PublicationOutcomeObservation::Unconfirmed
                    }
                };
                PublicationTerminalObservation::Completed { outcome }
            }
        };
        #[cfg(test)]
        if let Some(expected) = self.lose_delivery_after_completion {
            let PublicationDelivery::Observed { body } = &delivery else {
                panic!("captured-A refusal control requires an executed body");
            };
            let ActorGenerationPublicationBodyCompletion::Observed {
                outcome: Err(error),
                ..
            } = body.completion()
            else {
                panic!("captured-A publication must fail before visibility");
            };
            match error.failure_facts().publication {
                crate::resident_workbench::ActorPublicationFailureCause::SourceAdmission(
                    tidepool_runtime::session::SourceAdmissionError::Closed {
                        scope,
                        phase: tidepool_runtime::session::SourceAdmissionPhase::Fenced { .. },
                    },
                ) => assert_eq!(
                    scope, expected,
                    "the failed source must be the same captured A"
                ),
                actual => panic!("expected exact fenced captured A, observed {actual:?}"),
            }
        }
        // Publish compact completion before either the oneshot receiver or
        // the serial owner can wake. The actual delivery remains owned here.
        let _ = self.terminal.set(observed);
        #[cfg(test)]
        if self.lose_delivery_after_completion.is_some() {
            eprintln!("publication delivery-loss control: {observed:?}");
            if let PublicationDelivery::Observed { body } = &delivery {
                let detail = match body.completion() {
                    ActorGenerationPublicationBodyCompletion::Observed { outcome, .. } => {
                        match outcome {
                            Ok(ActorGenerationBodyOutcome::Visible { .. }) => None,
                            Ok(ActorGenerationBodyOutcome::Refused(detail)) => {
                                Some(format!("Refused: {detail}"))
                            }
                            Ok(ActorGenerationBodyOutcome::Unconfirmed(detail)) => {
                                Some(format!("Unconfirmed: {detail}"))
                            }
                            Err(error) => Some(format!("Failed: {error:?}")),
                        }
                    }
                    ActorGenerationPublicationBodyCompletion::Unobserved { primary } => {
                        Some(format!("Unobserved: {primary:?}"))
                    }
                };
                if let Some(detail) = detail {
                    let truncated = detail.chars().count() > 4096;
                    eprintln!(
                        "publication delivery-loss primary: {}{}",
                        detail.chars().take(4096).collect::<String>(),
                        if truncated { " [truncated]" } else { "" },
                    );
                }
            }
            // Observe the actual body result, then remove only its sole affine
            // delivery. Printed diagnostics do not settle or confirm publication.
            drop(self.sender.take());
            self.notify();
            drop(delivery);
            return;
        }
        let rejected = self
            .sender
            .take()
            .and_then(|sender| sender.send(delivery).err());
        self.notify();
        drop(rejected);
    }

    fn notify(&self) {
        let _ = self
            .control
            .send_message(RunControlMessage::GenerationPublicationReady {
                actor: self.actor,
                observer: self.observer.clone(),
            });
    }
}

impl Drop for PublicationWriter {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = self
                .terminal
                .set(PublicationTerminalObservation::ProducerLostAfterExecute);
            drop(sender);
            self.notify();
        }
    }
}

/// The transfer retains the actual unexecuted payload across every queue/spawn
/// boundary. Its Drop first returns the unrun body, then releases the publisher.
pub(super) struct PublicationTransfer {
    payload: Option<(
        ActorGenerationPublicationBody,
        ActorGenerationPublicationDriver,
    )>,
    writer: PublicationWriter,
    nonstart: PublicationNonStart,
}

impl PublicationTransfer {
    pub(super) fn channel(
        actor: ActorRef,
        observer: ActorPublicationAttemptObserver,
        control: RactorRef<RunControlMessage>,
    ) -> (
        PublicationWriter,
        oneshot::Receiver<PublicationDelivery>,
        Arc<std::sync::OnceLock<PublicationTerminalObservation>>,
    ) {
        // Allocate the channel while the actual operation/fence are still in
        // RunState. Creating its affine transfer below then only moves values.
        let (sender, receiver) = oneshot::channel();
        let terminal = Arc::new(std::sync::OnceLock::new());
        let writer = PublicationWriter {
            sender: Some(sender),
            terminal: terminal.clone(),
            actor,
            observer,
            control,
            #[cfg(test)]
            lose_delivery_after_completion: None,
        };
        (writer, receiver, terminal)
    }

    pub(super) fn new(
        body: ActorGenerationPublicationBody,
        publisher: ActorGenerationPublicationDriver,
        writer: PublicationWriter,
    ) -> Self {
        Self {
            payload: Some((body, publisher)),
            writer,
            nonstart: PublicationNonStart::TransferOwnerLostBeforeExecute,
        }
    }

    pub(super) fn return_unstarted(mut self, reason: PublicationNonStart) {
        self.nonstart = reason;
    }

    async fn run(mut self) {
        let Some((body, publisher)) = self.payload.take() else {
            return;
        };
        match publisher.run(body).await {
            Ok(body) => self.writer.deliver(PublicationDelivery::Observed { body }),
            Err((body, publisher)) => {
                self.writer.deliver(PublicationDelivery::NotStarted {
                    body,
                    reason: PublicationNonStart::CandidateChanged,
                });
                drop(publisher);
            }
        }
    }
}

impl Drop for PublicationTransfer {
    fn drop(&mut self) {
        if let Some((body, publisher)) = self.payload.take() {
            let reason = std::mem::replace(
                &mut self.nonstart,
                PublicationNonStart::TransferOwnerLostBeforeExecute,
            );
            self.writer
                .deliver(PublicationDelivery::NotStarted { body, reason });
            // Receiver custody precedes disposal, including a panicking test
            // publisher destructor. No terminal/RunState lock is held here.
            drop(publisher);
        }
    }
}

struct PublicationWorker;
struct PublicationWorkerIdentity {
    actor: ActorRef,
    observer: ActorPublicationAttemptObserver,
}

impl Actor for PublicationWorker {
    type Msg = PublicationTransfer;
    type State = PublicationWorkerIdentity;
    type Arguments = PublicationWorkerIdentity;

    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        identity: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(identity)
    }

    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        transfer: Self::Msg,
        identity: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        if transfer.writer.actor != identity.actor
            || !transfer.writer.observer.same_attempt(&identity.observer)
        {
            transfer.return_unstarted(PublicationNonStart::AttemptChanged);
        } else {
            transfer.run().await;
        }
        myself.stop(None);
        Ok(())
    }
}

pub(crate) enum RootAdmissionOutcome {
    StartupPermit(super::RootStartupAdmission),
    Actor(LocalActorRef, ractor::concurrency::JoinHandle<()>),
    Workbench(LocalActorRef),
    Pending(
        LocalActorRef,
        ractor::concurrency::JoinHandle<()>,
        crate::RootStartupRelease,
    ),
    NativeResource(ResourceChild),
}
impl RootAdmissionOutcome {
    fn worker_identity(&self) -> Option<ActorRef> {
        match self {
            Self::Actor(actor, _) | Self::Workbench(actor) | Self::Pending(actor, _, _) => {
                Some(actor.identity())
            }
            Self::StartupPermit(_) | Self::NativeResource(_) => None,
        }
    }
    fn custody(&self) -> ProducedCustody {
        match self {
            Self::StartupPermit(_) => ProducedCustody::NoResource,
            Self::Actor(actor, _) | Self::Workbench(actor) | Self::Pending(actor, _, _) => {
                ProducedCustody::Resident(actor.clone())
            }
            Self::NativeResource(resource) => ProducedCustody::NativeResource(resource.clone()),
        }
    }
}
#[derive(Clone)]
enum ProducedCustody {
    Placement {
        placement: crate::ActorPlacement,
        cleanup: Arc<
            dyn Fn(crate::ActorPlacement) -> BoxFuture<'static, crate::CleanupComponentOutcome>
                + Send
                + Sync,
        >,
    },
    NoResource,
    Resident(LocalActorRef),
    NativeResource(ResourceChild),
}
impl ProducedCustody {
    async fn retire(self) -> crate::CleanupComponentOutcome {
        match self {
            Self::Placement { placement, cleanup } => cleanup(placement).await,
            Self::NoResource => crate::CleanupComponentOutcome::Confirmed,
            Self::Resident(actor) => {
                let cleanup =
                    crate::resident_actor::shutdown_forest_root(&actor, SHUTDOWN_BUDGET).await;
                if cleanup.is_confirmed() {
                    crate::CleanupComponentOutcome::Confirmed
                } else {
                    crate::CleanupComponentOutcome::Unconfirmed(format!(
                        "abandoned root cleanup: {cleanup:?}"
                    ))
                }
            }
            Self::NativeResource(resource) => {
                resource.cell.stop(None);
                match tokio::time::timeout(SHUTDOWN_BUDGET, async {
                    resource.cell.wait(Some(SHUTDOWN_BUDGET)).await?;
                    Ok::<_, ractor::concurrency::Timeout>(
                        (resource.cleanup)(ResourceCleanup::Retire).await,
                    )
                })
                .await
                {
                    Ok(Ok(outcome)) => outcome,
                    _ => crate::CleanupComponentOutcome::Unconfirmed(
                        "abandoned native resource cleanup is unconfirmed".into(),
                    ),
                }
            }
        }
    }
}
/// Preparation keeps the issuing owner's failure and startup cleanup together
/// until its supervisor and recipient have observed the same result.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RootPreparationFailure {
    #[error(transparent)]
    Directory(#[from] DirectoryError),
    #[error(transparent)]
    Lifecycle(#[from] crate::KernelCallFailure),
    #[error(transparent)]
    Workbench(Box<crate::ResidentActorWorkbenchError>),
    #[error(transparent)]
    Startup(crate::local_actor::StartupRefusal),
    #[error(transparent)]
    Spawn(ractor::SpawnErr),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Placement(#[from] RootPlacementPublicationFailure),
    #[error("root preparation returned an incompatible result")]
    UnexpectedOutcome,
}

impl From<crate::ResidentActorWorkbenchError> for RootPreparationFailure {
    fn from(error: crate::ResidentActorWorkbenchError) -> Self {
        Self::Workbench(Box::new(error))
    }
}

impl From<ractor::SpawnErr> for RootPreparationFailure {
    fn from(error: ractor::SpawnErr) -> Self {
        match error {
            ractor::SpawnErr::StartupFailed(error) => {
                match error.downcast::<crate::local_actor::StartupRefusal>() {
                    Ok(refusal) => Self::Startup(*refusal),
                    Err(error) => Self::Spawn(ractor::SpawnErr::StartupFailed(error)),
                }
            }
            error => Self::Spawn(error),
        }
    }
}

impl RootPreparationFailure {
    pub(crate) fn startup_cleanup(&self) -> Option<&crate::ResidentCleanupOutcome> {
        match self {
            Self::Startup(refusal) => refusal.cleanup.as_ref(),
            _ => None,
        }
    }

    /// Restore the external error surface only after typed preparation delivery.
    pub(crate) fn into_error(self) -> Box<dyn std::error::Error + Send + Sync> {
        match self {
            Self::Directory(error) => Box::new(error),
            Self::Lifecycle(error) => Box::new(error),
            Self::Workbench(error) => error,
            Self::Startup(refusal) => Box::new(ractor::SpawnErr::StartupFailed(Box::new(refusal))),
            Self::Spawn(error) => Box::new(error),
            Self::Io(error) => Box::new(error),
            Self::Placement(error) => Box::new(error),
            Self::UnexpectedOutcome => Box::new(self),
        }
    }

    pub(crate) fn into_spawn_error(self) -> ractor::SpawnErr {
        match self {
            Self::Startup(refusal) => ractor::SpawnErr::StartupFailed(Box::new(refusal)),
            Self::Spawn(error) => error,
            failure => ractor::SpawnErr::StartupFailed(failure.into_error()),
        }
    }
}

pub(crate) type RootOperationResult = Result<RootAdmissionOutcome, RootPreparationFailure>;
pub(crate) type RootOperation = Box<
    dyn FnOnce(
            RootPreparationTicket,
        ) -> BoxFuture<'static, (RootOperationResult, crate::CleanupComponentOutcome)>
        + Send,
>;

/// Immutable placement facts issued through consumed preparation authority.
/// Sharing these facts does not duplicate mint or cleanup authority.
pub(super) struct IssuedRootPlacement {
    id: u64,
    placement: crate::ActorPlacement,
}
impl IssuedRootPlacement {
    pub(super) fn id(&self) -> u64 {
        self.id
    }
    pub(super) fn placement(&self) -> crate::ActorPlacement {
        self.placement
    }
}

pub(super) struct NativeRootPlacement {
    issued: Arc<IssuedRootPlacement>,
    cleanup: Arc<
        dyn Fn(crate::ActorPlacement) -> BoxFuture<'static, crate::CleanupComponentOutcome>
            + Send
            + Sync,
    >,
}

/// The native placement issuer publishes facts against this admitted operation.
pub(crate) struct RootPreparationTicket {
    pub(crate) id: u64,
    owner: RactorRef<RunControlMessage>,
    supervisor: RactorRef<PreparationMessage>,
}
/// Single-use publication authority for one admitted native placement.
pub(crate) struct RootPlacementPublisher {
    id: u64,
    owner: RactorRef<RunControlMessage>,
    supervisor: RactorRef<PreparationMessage>,
    cleanup: Arc<
        dyn Fn(crate::ActorPlacement) -> BoxFuture<'static, crate::CleanupComponentOutcome>
            + Send
            + Sync,
    >,
}

/// Single-use authority acquired before entering native allocation.
#[must_use = "consume this mint to publish its exact native placement"]
pub(crate) struct RootPlacementMint {
    publisher: RootPlacementPublisher,
}

/// Exact published facts retained until native cleanup or actor handoff.
/// The supervisor owns abandoned cleanup independently of this producer record.
#[must_use = "retain native custody until actor handoff or confirmed removal"]
pub(crate) struct PublishedRootPlacement {
    publisher: RootPlacementPublisher,
    placement: crate::ActorPlacement,
}

#[derive(thiserror::Error)]
#[error("{failure}")]
pub(crate) struct RootPlacementPublicationError {
    #[source]
    failure: RootPlacementPublicationFailure,
    record: PublishedRootPlacement,
}
impl RootPlacementPublicationError {
    pub(crate) fn into_parts(self) -> (RootPlacementPublicationFailure, PublishedRootPlacement) {
        (self.failure, self.record)
    }

    pub(crate) fn into_record(self) -> PublishedRootPlacement {
        self.into_parts().1
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RootPlacementPublicationFailure {
    #[error("root placement cleanup handoff was refused")]
    SupervisorUnavailable,
    #[error("root placement cleanup was queued but observation publication was refused")]
    ControlUnavailable,
}
impl std::fmt::Debug for RootPlacementPublicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootPlacementPublicationError")
            .field("failure", &self.failure)
            .field("placement", &self.record.placement)
            .finish()
    }
}

impl RootPlacementPublisher {
    pub(crate) fn into_mint(self) -> RootPlacementMint {
        RootPlacementMint { publisher: self }
    }

    #[cfg(test)]
    pub(crate) fn with_control_for_test(mut self, control: &RunControlClient) -> Self {
        self.owner = control.owner.clone();
        self
    }

    #[cfg(test)]
    pub(crate) fn observer_for_test(&self) -> RootPreparationObserver {
        RootPreparationObserver {
            id: self.id,
            supervisor: self.supervisor.clone(),
        }
    }

    fn publish(
        self,
        placement: crate::ActorPlacement,
    ) -> Result<PublishedRootPlacement, RootPlacementPublicationError> {
        let record = PublishedRootPlacement {
            publisher: self,
            placement,
        };
        let issued = Arc::new(IssuedRootPlacement {
            id: record.publisher.id,
            placement,
        });
        if record
            .publisher
            .supervisor
            .send_message(PreparationMessage::NativePlacement(NativeRootPlacement {
                issued: issued.clone(),
                cleanup: record.publisher.cleanup.clone(),
            }))
            .is_err()
        {
            return Err(RootPlacementPublicationError {
                failure: RootPlacementPublicationFailure::SupervisorUnavailable,
                record,
            });
        }
        if record
            .publisher
            .owner
            .send_message(RunControlMessage::PlacementPrepared(issued))
            .is_err()
        {
            return Err(RootPlacementPublicationError {
                failure: RootPlacementPublicationFailure::ControlUnavailable,
                record,
            });
        }
        Ok(record)
    }
}
impl RootPlacementMint {
    pub(crate) fn publish(
        self,
        placement: crate::ActorPlacement,
    ) -> Result<PublishedRootPlacement, RootPlacementPublicationError> {
        self.publisher.publish(placement)
    }
}
impl PublishedRootPlacement {
    pub(crate) fn placement(&self) -> crate::ActorPlacement {
        self.placement
    }

    /// Consume producer authority after actor admission. Supervisor fallback
    /// remains retained until the produced actor reaches that owner.
    pub(crate) fn transferred(self) {}

    /// Called only after exact native removal is confirmed, never by Drop.
    pub(crate) fn release(self) -> Result<(), DirectoryError> {
        let supervisor =
            self.publisher
                .supervisor
                .send_message(PreparationMessage::NativePlacementReleased {
                    id: self.publisher.id,
                    placement: self.placement,
                });
        let control = self
            .publisher
            .owner
            .send_message(RunControlMessage::PlacementReleased {
                id: self.publisher.id,
                placement: self.placement,
            });
        supervisor.map_err(|_| DirectoryError::Unavailable)?;
        control.map_err(|_| DirectoryError::Unavailable)
    }
}

#[cfg(test)]
pub(crate) struct RootPreparationObserver {
    id: u64,
    supervisor: RactorRef<PreparationMessage>,
}
#[cfg(test)]
impl RootPreparationObserver {
    pub(crate) async fn kill_producer_for_test(&self) -> Result<(), DirectoryError> {
        let (reply, receiver) = oneshot::channel();
        self.supervisor
            .send_message(PreparationMessage::KillRoot { id: self.id, reply })
            .map_err(|_| DirectoryError::Unavailable)?;
        receiver.await.map_err(|_| DirectoryError::Unavailable)
    }
}

impl RootPreparationTicket {
    pub(crate) fn placement_publisher(
        self,
        cleanup: Arc<
            dyn Fn(crate::ActorPlacement) -> BoxFuture<'static, crate::CleanupComponentOutcome>
                + Send
                + Sync,
        >,
    ) -> RootPlacementPublisher {
        RootPlacementPublisher {
            id: self.id,
            owner: self.owner,
            supervisor: self.supervisor,
            cleanup,
        }
    }

    /// Adopt an already-prepared placement without issuing another native mint.
    pub(crate) fn adopt_placement(
        self,
        placement: crate::ActorPlacement,
        cleanup: Arc<
            dyn Fn(crate::ActorPlacement) -> BoxFuture<'static, crate::CleanupComponentOutcome>
                + Send
                + Sync,
        >,
    ) -> Result<PublishedRootPlacement, RootPlacementPublicationError> {
        self.placement_publisher(cleanup).publish(placement)
    }

    /// Observation of separately owned prepared-root admission; no mint authority.
    pub(crate) fn placement_prepared(
        self,
        placement: crate::ActorPlacement,
    ) -> Result<(), DirectoryError> {
        self.owner
            .send_message(RunControlMessage::PlacementPrepared(Arc::new(
                IssuedRootPlacement {
                    id: self.id,
                    placement,
                },
            )))
            .map_err(|_| DirectoryError::Unavailable)
    }
}

pub(super) struct RootDelivery {
    pub(super) id: u64,
    outcome: RootOperationResult,
    accepted: oneshot::Sender<()>,
}
impl RootDelivery {
    pub(super) fn is_error(&self) -> bool {
        self.outcome.is_err()
    }
    pub(super) fn accept(self) -> RootOperationResult {
        let _ = self.accepted.send(());
        self.outcome
    }
}

pub(super) enum PreparationMessage {
    PublishGeneration(PublicationTransfer),
    #[cfg(test)]
    KillRoot {
        id: u64,
        reply: oneshot::Sender<()>,
    },
    NativePlacement(NativeRootPlacement),
    NativePlacementReleased {
        id: u64,
        placement: crate::ActorPlacement,
    },
    RetireResources {
        owner: ResourceLifetime,
        resources: Vec<(ractor::ActorId, ResourceChild)>,
    },
    ReserveActor {
        identity: ActorRef,
        terminal: RetainedActorExit,
        predecessor: Option<crate::kernel::LifecycleHandle>,
    },
    Start {
        id: u64,
        expected_worker: Option<ActorRef>,
        dependency: Option<SourceDependency>,
        operation: RootOperation,
        compiler: RetainedActorExit,
        reply: oneshot::Sender<RootDelivery>,
    },
    Produced {
        id: u64,
        custody: ProducedCustody,
        reply: oneshot::Sender<()>,
    },
    WorkerSettled {
        id: u64,
        outcome: crate::CleanupComponentOutcome,
    },
    ReservationReady {
        actor: ActorRef,
        lifecycle: Result<crate::kernel::LifecycleHandle, ReservationStartFailure>,
    },
    ResourceRetirementUpdate {
        worker: ractor::ActorId,
        update: ResourceRetirementUpdate,
    },
    VerifyTerminal {
        worker: ractor::ActorId,
    },
    AbandonedCleanupSettled {
        id: u64,
        outcome: crate::CleanupComponentOutcome,
    },
    Cancel {
        id: u64,
    },
}
pub(super) struct PreparationSupervisor;
pub(super) struct PreparationState {
    control: RactorRef<RunControlMessage>,
    compiler_services: crate::capabilities::WorkbenchServices,
    workers: HashMap<ractor::ActorId, TrackedWorker>,
}
enum WorkerKind {
    Publication {
        actor: ActorRef,
        observer: ActorPublicationAttemptObserver,
        terminal: Arc<std::sync::OnceLock<PublicationTerminalObservation>>,
    },
    Root {
        id: u64,
        compiler: RetainedActorExit,
        produced: Option<ProducedCustody>,
        native: Option<ProducedCustody>,
    },
    Reserve {
        identity: ActorRef,
        terminal: RetainedActorExit,
    },
    Retire {
        owner: ResourceLifetime,
    },
    Abandoned {
        id: u64,
        custody: ProducedCustody,
    },
}
impl WorkerKind {
    // Completion reporting does not release an uncertain cleanup capability.
    // These records remain owned until confirmed run finalization stops us.
    fn retains_cleanup_custody(&self) -> bool {
        matches!(
            self,
            Self::Abandoned { .. }
                | Self::Root {
                    native: Some(_),
                    ..
                }
        )
    }
}

struct TrackedWorker {
    cell: ractor::ActorCell,
    kind: WorkerKind,
    terminal: bool,
    reported: bool,
}
impl Actor for PreparationSupervisor {
    type Msg = PreparationMessage;
    type State = PreparationState;
    type Arguments = RactorRef<RunControlMessage>;
    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        control: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(PreparationState {
            control,
            compiler_services: crate::capabilities::WorkbenchServices::new(),
            workers: HashMap::new(),
        })
    }
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        message: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        match message {
            PreparationMessage::PublishGeneration(transfer) => {
                let actor = transfer.writer.actor;
                let observer = transfer.writer.observer.clone();
                let terminal = transfer.writer.terminal.clone();
                let identity = PublicationWorkerIdentity { actor, observer: observer.clone() };
                match Actor::spawn_linked(None, PublicationWorker, identity, myself.get_cell()).await {
                    Ok((worker, task)) => {
                        state.workers.insert(worker.get_id(), TrackedWorker {
                            cell: worker.get_cell(), kind: WorkerKind::Publication { actor, observer, terminal },
                            terminal: false, reported: false,
                        });
                        drop(task);
                        if let Err(ractor::MessagingErr::SendErr(transfer)) = worker.send_message(transfer) {
                            transfer.return_unstarted(PublicationNonStart::WorkerSendFailed);
                        }
                    }
                    Err(error) => transfer.return_unstarted(PublicationNonStart::SpawnFailed(error)),
                }
            }
            #[cfg(test)]
            PreparationMessage::KillRoot { id, reply } => {
                for worker in state.workers.values() { if matches!(&worker.kind, WorkerKind::Root { id: issued, .. } if *issued == id) { worker.cell.kill(); } }
                let _ = reply.send(());
            }
            PreparationMessage::NativePlacement(custody) => {
                let id = custody.issued.id;
                let placement = custody.issued.placement;
                // Only the consuming mint can construct this message. Never
                // replace retained cleanup on a repeated identical delivery.
                if let Some((identity, worker)) = state.workers.iter_mut().find(|(_, worker)|
                    matches!(&worker.kind, WorkerKind::Root { id: issued, .. } if *issued == id)) {
                    if let WorkerKind::Root { native, .. } = &mut worker.kind {
                        if native.is_none() {
                            *native = Some(ProducedCustody::Placement { placement, cleanup: custody.cleanup });
                        }
                    }
                    // An admitted blocking mint can publish after producer death.
                    if worker.terminal && !worker.reported {
                        let _ = myself.send_message(PreparationMessage::VerifyTerminal { worker: *identity });
                    }
                }
            }
            PreparationMessage::NativePlacementReleased { id, placement } => {
                for worker in state.workers.values_mut() { if let WorkerKind::Root { id: issued, native, .. } = &mut worker.kind { if *issued == id && matches!(native, Some(ProducedCustody::Placement { placement: exact, .. }) if *exact == placement) { *native = None; } } }
            }
            PreparationMessage::RetireResources { owner, resources } => {
                let arguments = ResourceRetirementArguments { resources, supervisor: myself.clone() };
                match Actor::spawn_linked(None, ResourceRetirementWorker, arguments, myself.get_cell()).await {
                    Ok((worker, task)) => {
                        state.workers.insert(worker.get_id(), TrackedWorker { cell: worker.get_cell(), kind: WorkerKind::Retire { owner }, terminal: false, reported: false });
                        drop(task); let _ = worker.send_message(());
                    }
                    Err(error) => { let _ = state.control.send_message(RunControlMessage::RunResourceWorkerFailed { owner, detail: format!("resource retirement worker failed to start: {error}") }); }
                }
            }
            PreparationMessage::ReserveActor { identity, terminal, predecessor } => {
                let arguments = ReservationArguments { identity, terminal: terminal.clone(), supervisor: myself.clone(), predecessor };
                match Actor::spawn_linked(None, ReservationStarter, arguments, myself.get_cell()).await {
                    Ok((worker, task)) => {
                        state.workers.insert(worker.get_id(), TrackedWorker { cell: worker.get_cell(), kind: WorkerKind::Reserve { identity, terminal }, terminal: false, reported: false });
                        drop(task); let _ = worker.send_message(());
                    }
                    Err(error) => { let _ = state.control.send_message(RunControlMessage::ReservationReady { actor: identity, lifecycle: Err(ReservationStartFailure::NotStarted(error.to_string())) }); }
                }
            }
            PreparationMessage::Start { id, expected_worker, dependency, operation, compiler, reply } => {
                let compiler_scope = state.compiler_services.with_compiler_owner(
                    crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(compiler.clone()),
                );
                let compiler_scope = match dependency {
                    Some(dependency) => compiler_scope.with_source_dependency(
                        &dependency,
                    ),
                    None => compiler_scope.for_preparation(),
                };
                let arguments = RootWorkerArguments { id, expected_worker, operation: Some(operation), compiler: compiler.clone(), compiler_scope, reply: Some(reply), control: state.control.clone(), supervisor: myself.clone() };
                match Actor::spawn_linked(None, RootWorker, arguments, myself.get_cell()).await {
                    Ok((worker, task)) => {
                        state.workers.insert(worker.get_id(), TrackedWorker { cell: worker.get_cell(), kind: WorkerKind::Root { id, compiler, produced: None, native: None }, terminal: false, reported: false });
                        drop(task); let _ = worker.send_message(RootWorkerMessage::Execute);
                    }
                    Err(error) => { let _ = state.control.send_message(RunControlMessage::PreparationSettled { id, outcome: crate::CleanupComponentOutcome::Unconfirmed(format!("root preparation worker failed to start: {error}")) }); }
                }
            }
            PreparationMessage::Produced { id, custody, reply } => {
                if let Some(worker) = state.workers.values_mut().find(|worker| matches!(&worker.kind, WorkerKind::Root { id: issued, .. } if *issued == id)) {
                    if let WorkerKind::Root { produced, .. } = &mut worker.kind { *produced = Some(custody); }
                    let _ = reply.send(());
                }
            }
            PreparationMessage::Cancel { id } => {
                for worker in state.workers.values() { if let WorkerKind::Root { id: issued, compiler, .. } = &worker.kind { if *issued == id { compiler.request_shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "forest preparation shutdown")); } } }
            }
            PreparationMessage::WorkerSettled { id, outcome } => {
                for worker in state.workers.values_mut() { if matches!(&worker.kind, WorkerKind::Root { id: issued, .. } if *issued == id) { worker.reported = true; } }
                let custody = state.workers.values_mut().find_map(|worker| match &mut worker.kind { WorkerKind::Root { id: issued, produced, native, .. } if *issued == id && produced.is_none() => native.take(), _ => None });
                if let Some(custody) = custody {
                    let compiler = state.workers.values().find_map(|worker| match &worker.kind { WorkerKind::Root { id: issued, compiler, .. } if *issued == id => Some(compiler.clone()), _ => None });
                    let arguments = AbandonedCleanupArguments { id, custody: custody.clone(), supervisor: myself.clone(), prior: outcome.clone(), compiler };
                    match Actor::spawn_linked(None, AbandonedCleanupWorker, arguments, myself.get_cell()).await {
                        Ok((cleanup, task)) => { state.workers.insert(cleanup.get_id(), TrackedWorker { cell: cleanup.get_cell(), kind: WorkerKind::Abandoned { id, custody }, terminal: false, reported: false }); drop(task); let _ = cleanup.send_message(()); }
                        Err(error) => {
                            for worker in state.workers.values_mut() { if let WorkerKind::Root { id: issued, native, .. } = &mut worker.kind { if *issued == id { *native = Some(custody.clone()); } } }
                            let _ = state.control.send_message(RunControlMessage::PreparationSettled { id, outcome: crate::CleanupComponentOutcome::Unconfirmed(format!("native placement cleanup worker failed to start: {error}; original {outcome:?}")) });
                        }
                    }
                } else { let _ = state.control.send_message(RunControlMessage::PreparationSettled { id, outcome }); }
            }
            PreparationMessage::ReservationReady { actor, lifecycle } => {
                for worker in state.workers.values_mut() { if matches!(&worker.kind, WorkerKind::Reserve { identity, .. } if *identity == actor) { worker.reported = true; } }
                if let Err(error) = state.control.send_message(RunControlMessage::ReservationReady { actor, lifecycle }) {
                    if let ractor::MessagingErr::SendErr(RunControlMessage::ReservationReady { lifecycle: Ok(lifecycle), .. }) = error { lifecycle.close_abandoned(); }
                }
            }
            PreparationMessage::ResourceRetirementUpdate { worker, update } => {
                let Some(record) = state.workers.get_mut(&worker) else { return Ok(()) };
                let WorkerKind::Retire { owner } = &record.kind else { return Ok(()) };
                if !record.reported {
                    record.reported = matches!(update, ResourceRetirementUpdate::Finished(_));
                    let _ = state.control.send_message(RunControlMessage::ResourceRetirementUpdate { owner: *owner, update });
                }
            }
            PreparationMessage::AbandonedCleanupSettled { id, outcome } => {
                for worker in state.workers.values_mut() { if matches!(&worker.kind, WorkerKind::Abandoned { id: issued, .. } if *issued == id) { worker.reported = true; } }
                let _ = state.control.send_message(RunControlMessage::PreparationSettled { id, outcome });
            }
            PreparationMessage::VerifyTerminal { worker } => {
                let Some(record) = state.workers.get_mut(&worker) else { return Ok(()); };
                if record.reported {
                    if !record.kind.retains_cleanup_custody() { state.workers.remove(&worker); }
                    return Ok(());
                }
                match &mut record.kind {
                    WorkerKind::Publication { actor, observer, terminal } => {
                        // The actual sender/transfer publishes before any identity
                        // notification. Absence stays uncertain; never replay.
                        let _ = terminal.get();
                        let _ = state.control.send_message(RunControlMessage::GenerationPublicationReady {
                            actor: *actor, observer: observer.clone(),
                        });
                        record.reported = true;
                    }
                    WorkerKind::Root { id, compiler, produced, native } => {
                        compiler.request_shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "root preparation worker lost"));
                        let id = *id;
                        if let Some(custody) = produced.take().or_else(|| native.take()) {
                            let arguments = AbandonedCleanupArguments { id, custody: custody.clone(), supervisor: myself.clone(), prior: crate::CleanupComponentOutcome::Unconfirmed("root producer exited before its completion receipt".into()), compiler: Some(compiler.clone()) };
                            match Actor::spawn_linked(None, AbandonedCleanupWorker, arguments, myself.get_cell()).await {
                                Ok((cleanup, task)) => { state.workers.insert(cleanup.get_id(), TrackedWorker { cell: cleanup.get_cell(), kind: WorkerKind::Abandoned { id, custody }, terminal: false, reported: false }); drop(task); let _ = cleanup.send_message(()); }
                                Err(error) => {
                                    if let Some(record) = state.workers.get_mut(&worker) { if let WorkerKind::Root { native, .. } = &mut record.kind { *native = Some(custody); } }
                                    let _ = state.control.send_message(RunControlMessage::PreparationSettled { id, outcome: crate::CleanupComponentOutcome::Unconfirmed(format!("abandoned root cleanup worker failed to start: {error}")) });
                                }
                            }
                        } else { let _ = state.control.send_message(RunControlMessage::PreparationLost { id }); }
                    }
                    WorkerKind::Reserve { identity, terminal } => {
                        terminal.request_shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "actor reservation worker lost"));
                        let _ = state.control.send_message(RunControlMessage::ReservationReady { actor: *identity, lifecycle: Err(ReservationStartFailure::Unconfirmed("actor reservation worker exited without settlement".into())) });
                    }
                    WorkerKind::Retire { owner } => {
                        let _ = state.control.send_message(RunControlMessage::RunResourceWorkerFailed {
                            owner: *owner, detail: "resource retirement worker exited without settlement".into(),
                        });
                        record.reported = true;
                    }
                    WorkerKind::Abandoned { id, .. } => { let _ = state.control.send_message(RunControlMessage::PreparationSettled { id: *id, outcome: crate::CleanupComponentOutcome::Unconfirmed("abandoned root cleanup worker exited without settlement".into()) }); }
                }
            }
        }
        state.workers.retain(|_, worker| {
            !(worker.terminal && worker.reported) || worker.kind.retains_cleanup_custody()
        });
        Ok(())
    }
    async fn handle_supervisor_evt(
        &self,
        myself: RactorRef<Self::Msg>,
        event: SupervisionEvent,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let cell = match event {
            SupervisionEvent::ActorTerminated(cell, _, _)
            | SupervisionEvent::ActorFailed(cell, _) => cell,
            _ => return Ok(()),
        };
        if let Some(worker) = state.workers.get_mut(&cell.get_id()) {
            worker.terminal = true;
            // Ordinary payload publication precedes worker termination, but
            // Ractor prioritizes this event. Verify behind queued payloads.
            let _ = myself.send_message(PreparationMessage::VerifyTerminal {
                worker: cell.get_id(),
            });
        }
        Ok(())
    }
}

struct RootWorker;
enum RootWorkerMessage {
    Execute,
}
struct RootWorkerArguments {
    id: u64,
    expected_worker: Option<ActorRef>,
    operation: Option<RootOperation>,
    compiler: RetainedActorExit,
    compiler_scope: crate::capabilities::CompilerOwnerScope,
    reply: Option<oneshot::Sender<RootDelivery>>,
    control: RactorRef<RunControlMessage>,
    supervisor: RactorRef<PreparationMessage>,
}
impl Actor for RootWorker {
    type Msg = RootWorkerMessage;
    type State = RootWorkerArguments;
    type Arguments = RootWorkerArguments;
    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        arguments: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(arguments)
    }
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        _: Self::Msg,
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let Some(operation) = state.operation.take() else {
            return Ok(());
        };
        let ticket = RootPreparationTicket {
            id: state.id,
            owner: state.control.clone(),
            supervisor: state.supervisor.clone(),
        };
        let mut reply = state.reply.take().expect("root result has one recipient");
        let operation = std::panic::AssertUnwindSafe(state.compiler_scope.scope(operation(ticket)))
            .catch_unwind();
        tokio::pin!(operation);
        let completed = tokio::select! {
            completed = &mut operation => completed,
            _ = reply.closed() => {
                state.compiler.request_shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "root preparation recipient disappeared"));
                operation.await
            }
        };
        let outcome = match completed {
            Err(_) => crate::CleanupComponentOutcome::Unconfirmed(
                "root preparation panicked before cleanup settlement".into(),
            ),
            Ok((result, settled)) => {
                let settled = if let Some(cleanup) = result
                    .as_ref()
                    .err()
                    .and_then(RootPreparationFailure::startup_cleanup)
                {
                    if cleanup.is_confirmed() {
                        settled
                    } else {
                        combine_cleanup(
                            settled,
                            crate::CleanupComponentOutcome::Unconfirmed(format!(
                                "root startup cleanup: {cleanup:?}"
                            )),
                        )
                    }
                } else {
                    settled
                };
                let custody = result.as_ref().ok().map(RootAdmissionOutcome::custody);
                if let Some(custody) = &custody {
                    let (retained, receipt) = oneshot::channel();
                    let published = state.supervisor.send_message(PreparationMessage::Produced {
                        id: state.id,
                        custody: custody.clone(),
                        reply: retained,
                    });
                    if published.is_err() || receipt.await.is_err() {
                        return Err("preparation supervisor lost produced custody".into());
                    }
                }
                if let Some(expected) = state.expected_worker {
                    if result
                        .as_ref()
                        .is_ok_and(|produced| produced.worker_identity() != Some(expected))
                    {
                        return Err(
                            "worker preparation produced a resource outside its reserved owner"
                                .into(),
                        );
                    }
                }
                let (accepted, acceptance) = oneshot::channel();
                let delivered = reply.send(RootDelivery {
                    id: state.id,
                    outcome: result,
                    accepted,
                });
                let accepted = if delivered.is_ok() {
                    tokio::select! { accepted = acceptance => accepted.is_ok(), _ = state.compiler.wait_requested_shutdown() => false }
                } else {
                    false
                };
                if accepted {
                    settled
                } else if let Some(custody) = custody {
                    custody.retire().await
                } else {
                    settled
                }
            }
        };
        let compilers = state.compiler.compiler_close_observations();
        let outcome = if compilers.iter().all(|close| close.is_confirmed()) {
            outcome
        } else {
            crate::CleanupComponentOutcome::Unconfirmed(format!(
                "root cleanup {outcome:?}; compiler close {compilers:?}"
            ))
        };
        let _ = state
            .supervisor
            .send_message(PreparationMessage::WorkerSettled {
                id: state.id,
                outcome,
            });
        myself.stop(None);
        Ok(())
    }
}

pub(super) struct ReservationStarter;
pub(super) struct ReservationArguments {
    pub(super) predecessor: Option<crate::kernel::LifecycleHandle>,
    pub(super) identity: ActorRef,
    pub(super) terminal: RetainedActorExit,
    pub(super) supervisor: RactorRef<PreparationMessage>,
}
impl Actor for ReservationStarter {
    type Msg = ();
    type State = ReservationArguments;
    type Arguments = ReservationArguments;
    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        arguments: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(arguments)
    }
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        _: (),
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let lifecycle = async {
            if let Some(predecessor) = &state.predecessor {
                let receipt =
                    tokio::time::timeout(SHUTDOWN_BUDGET, predecessor.retire_for_successor())
                        .await
                        .map_err(|_| {
                            ReservationStartFailure::Unconfirmed(
                                "predecessor retirement remains in flight".into(),
                            )
                        })?
                        .map_err(|error| ReservationStartFailure::Unconfirmed(error.to_string()))?;
                if receipt.predecessor() != predecessor.identity()
                    || !receipt.confirms_actor_retirement()
                {
                    return Err(ReservationStartFailure::Unconfirmed(
                        "predecessor retirement is unconfirmed".into(),
                    ));
                }
            }
            if state.terminal.requested_shutdown().is_some() {
                return Err(ReservationStartFailure::NotStarted(
                    "actor reservation was closed before lifecycle startup".into(),
                ));
            }
            crate::kernel::LifecycleHandle::start_linked(
                state.identity,
                state.terminal.clone(),
                state.supervisor.get_cell(),
            )
            .await
            .map_err(|error| ReservationStartFailure::Unconfirmed(error.to_string()))
        }
        .await;
        let _ = state
            .supervisor
            .send_message(PreparationMessage::ReservationReady {
                actor: state.identity,
                lifecycle,
            });
        myself.stop(None);
        Ok(())
    }
}

struct ResourceRetirementWorker;
struct ResourceRetirementArguments {
    resources: Vec<(ractor::ActorId, ResourceChild)>,
    supervisor: RactorRef<PreparationMessage>,
}
impl Actor for ResourceRetirementWorker {
    type Msg = ();
    type State = ResourceRetirementArguments;
    type Arguments = ResourceRetirementArguments;
    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        arguments: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(arguments)
    }
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        _: (),
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        for (_, resource) in &state.resources {
            resource.cell.stop(None);
        }
        let mut pending = FuturesUnordered::new();
        for (id, resource) in state.resources.drain(..) {
            pending.push(async move {
                let cleanup = tokio::time::timeout(SHUTDOWN_BUDGET, async {
                    resource.cell.wait(Some(SHUTDOWN_BUDGET)).await?;
                    Ok::<_, ractor::concurrency::Timeout>(
                        (resource.cleanup)(ResourceCleanup::Retire).await,
                    )
                })
                .await;
                let outcome = match cleanup {
                    Ok(Ok(outcome)) => outcome,
                    _ => crate::CleanupComponentOutcome::Unconfirmed(
                        "run resource retirement is unconfirmed".into(),
                    ),
                };
                (id, outcome)
            });
        }
        let mut combined = crate::CleanupComponentOutcome::Confirmed;
        while let Some((id, outcome)) = pending.next().await {
            // Publish each confirmed resource before polling another callback.
            // A worker lost mid-attempt cannot revoke a peer's cleanup evidence.
            if outcome == crate::CleanupComponentOutcome::Confirmed {
                let _ =
                    state
                        .supervisor
                        .send_message(PreparationMessage::ResourceRetirementUpdate {
                            worker: myself.get_id(),
                            update: ResourceRetirementUpdate::Confirmed(id),
                        });
            }
            combined = combine_cleanup(combined, outcome);
        }
        let _ = state
            .supervisor
            .send_message(PreparationMessage::ResourceRetirementUpdate {
                worker: myself.get_id(),
                update: ResourceRetirementUpdate::Finished(combined),
            });
        myself.stop(None);
        Ok(())
    }
}

struct AbandonedCleanupWorker;
struct AbandonedCleanupArguments {
    prior: crate::CleanupComponentOutcome,
    compiler: Option<RetainedActorExit>,
    id: u64,
    custody: ProducedCustody,
    supervisor: RactorRef<PreparationMessage>,
}
impl Actor for AbandonedCleanupWorker {
    type Msg = ();
    type State = AbandonedCleanupArguments;
    type Arguments = AbandonedCleanupArguments;
    async fn pre_start(
        &self,
        _myself: RactorRef<Self::Msg>,
        arguments: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(arguments)
    }
    async fn handle(
        &self,
        myself: RactorRef<Self::Msg>,
        _: (),
        state: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let outcome = combine_cleanup(state.prior.clone(), state.custody.clone().retire().await);
        let outcome = if state.compiler.as_ref().is_none_or(|compiler| {
            compiler
                .compiler_close_observations()
                .iter()
                .all(|close| close.is_confirmed())
        }) {
            outcome
        } else {
            crate::CleanupComponentOutcome::Unconfirmed(format!(
                "native cleanup {outcome:?}; compiler settlement remains unconfirmed"
            ))
        };
        let _ = state
            .supervisor
            .send_message(PreparationMessage::AbandonedCleanupSettled {
                id: state.id,
                outcome,
            });
        myself.stop(None);
        Ok(())
    }
}
