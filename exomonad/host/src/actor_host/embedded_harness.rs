use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use parking_lot::Mutex as ParkingMutex;

use exomonad_actor::{
    ActorAdmissionLease, ActorExitKind, ActorRef, ActorTerminal, HostedCheckpointAttachment,
    HostedCheckpointCapture, HostedCheckpointCaptureError, KernelCallFailure,
    KernelInvocationFailure, LocalActorRef, LocalResidentInstallation, ResidentActorWorkbenchError,
    ResidentToolError, WorkbenchCancellationOutcome,
};
use exomonad_tool::{ToolArguments, ToolInvocationContext};
use futures_util::future::BoxFuture;
use harness::{
    embedding::{
        AdmissionGuard, Conversation, EmbeddedError, EmbeddedRoundId, HostActor, HostControl,
        HostControlError, HostIdentity, ToolSurface,
    },
    engine::{ModelOutput, ModelOutputObserver, ModelOutputUpdate},
    hooks::{BeforeRequestDecision, BeforeRequestResult, RequestPlanView},
    mailbox::DurableMailboxWake,
    model::{AgentPath, ConversationIdentity, OperationId, RequestId},
    provider::{
        CallContext, CancellationAcknowledgment, CancellationOwner, InvocationCompletionSource,
        JobHandle, Provider, ProviderCompletion, ProviderError, ToolFailure,
    },
    store::{ProviderResponseState, Store},
    turn::{JobOutput, JobScheduler},
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};

use super::cell_context::{
    EmbeddedContextBinding, InferenceSelectionObserver, ModelResolver, ReasoningResolver,
};
use super::embedded_policy::{EmbeddedPolicyInstallation, EmbeddedPolicySnapshot};

/// Observes real transaction boundaries without replacing admission or Store checks.
#[cfg(test)]
#[derive(Default)]
pub(super) struct EmbeddedAdmissionTestHooks {
    pub(super) before_input_wake:
        Option<Arc<dyn Fn(i64) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync>>,
    pub(super) before_idle_probe: Option<Arc<dyn Fn() + Send + Sync>>,
}

fn request_surface_version(
    identity: &HostIdentity,
    generation: Option<tidepool_runtime::session::NotebookGenerationId>,
    sequence: u64,
) -> String {
    let generation =
        generation.map_or_else(|| "control".to_owned(), |value| value.get().to_string());
    format!(
        "{}:{}:{}:{generation}:{sequence}",
        identity.run, identity.actor.0, identity.incarnation
    )
}

struct StoreAdmission {
    _lease: ActorAdmissionLease,
}
impl AdmissionGuard for StoreAdmission {}

pub(super) enum RootAttachment {
    Initial,
    InterruptedStartup,
    Resumed(Arc<RecoveryNotice>),
}

impl RootAttachment {
    pub(super) fn resumed(summary: exomonad_actor::NotebookRecoverySummary) -> Self {
        Self::Resumed(Arc::new(RecoveryNotice {
            pending: ParkingMutex::new(Some(PendingNotice {
                summary,
                started: None,
            })),
        }))
    }
}

pub(super) struct RecoveryNotice {
    pending: ParkingMutex<Option<PendingNotice>>,
}

struct PendingNotice {
    summary: exomonad_actor::NotebookRecoverySummary,
    started: Option<RequestId>,
}

impl RecoveryNotice {
    // One Engine driver serializes requests for this conversation. A new tool
    // surface can appear on every attempt, including a transport retry.
    async fn pending_summary(
        &self,
        store: &Arc<Store>,
    ) -> Option<exomonad_actor::NotebookRecoverySummary> {
        let (summary, started) = {
            let pending = self.pending.lock();
            let pending = pending.as_ref()?;
            (pending.summary, pending.started.clone())
        };
        if let Some(request) = started {
            let store = Arc::clone(store);
            match tidepool_runtime::spawn_blocking_in_span(move || {
                store.provider_response_state(&request)
            })
            .await
            {
                Ok(Ok(Some(ProviderResponseState::Completed))) => {
                    *self.pending.lock() = None;
                    return None;
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "could not confirm recovery notice delivery")
                }
                Err(error) => tracing::warn!(%error, "recovery notice observation failed"),
            }
        }
        Some(summary)
    }
}

struct RecoveryOutputObserver {
    notice: Arc<RecoveryNotice>,
    downstream: Option<Arc<dyn ModelOutputObserver>>,
}

impl ModelOutputObserver for RecoveryOutputObserver {
    fn observe(&self, output: ModelOutput) {
        // Started identifies the issued inference request. Individual output
        // items can commit before a stream fails, so only Store confirms it.
        if matches!(&output.update, ModelOutputUpdate::Started) {
            if let Some(pending) = self.notice.pending.lock().as_mut() {
                pending.started = Some(output.request_id.clone());
            }
        }
        if let Some(observer) = &self.downstream {
            observer.observe(output);
        }
    }
}

fn recovery_message(
    summary: exomonad_actor::NotebookRecoverySummary,
    plan: &RequestPlanView<'_>,
) -> String {
    use exomonad_actor::NotebookRecoveryTip;
    let declarations = match summary.tip {
        NotebookRecoveryTip::Empty => "No saved declarations.".to_owned(),
        NotebookRecoveryTip::Restored(id) => format!("Restored declaration generation {id}."),
        NotebookRecoveryTip::Current(id) => format!("Current declaration generation is {id}."),
    };
    let unavailable = match summary.unavailable_bindings {
        0 => "No unavailable bindings.".to_owned(),
        1 => "One prior binding is unavailable.".to_owned(),
        count => format!("{count} prior bindings are unavailable."),
    };
    let mut message = format!(
        "[Notebook recovery] The host restarted. {declarations} {unavailable} Check external effects before repeating them."
    );
    if plan
        .tools_allowed
        .iter()
        .any(|tool| tool["name"] == "status")
    {
        message.push_str(" See status views recovery and bindings.");
    }
    message
}

pub(super) fn embedded_admission_error(error: KernelCallFailure) -> EmbeddedError {
    match error {
        KernelCallFailure::MailboxClosed(_) | KernelCallFailure::TargetExited(_) => {
            EmbeddedError::AdmissionClosed
        }
        error => EmbeddedError::Host(error.to_string()),
    }
}

/// The catalog and the provider instances selected from it enter service
/// together. Conversations and cells share the same frozen resolution.
pub(super) struct RunModelCatalog {
    pub(super) catalog: Arc<crate::exomonad::model_catalog::ResolvedCatalog>,
    pub(super) providers: Arc<std::collections::BTreeMap<String, super::run_auth::RunAuth>>,
}

struct RunInference {
    primary: super::run_auth::RunAuth,
    models: Option<RunModelCatalog>,
}

/// One harness owner for the existing run directory. The default
/// Codex launch never opens this Store; the embedding owner calls `open` when
/// it admits a bound conversation.
pub(super) struct EmbeddedHarnessRuntime {
    run: String,
    store: Arc<Store>,
    scheduler: Arc<JobScheduler>,
    output_observer: Arc<OnceLock<harness::server::ServerControl>>,
    recovery: OnceLock<Arc<super::embedded_recovery::EmbeddedApplicationRecovery>>,
    inference: OnceLock<RunInference>,
    #[cfg(test)]
    admission_test_hooks: OnceLock<Arc<EmbeddedAdmissionTestHooks>>,
}

impl EmbeddedHarnessRuntime {
    pub(super) fn open(run_root: &Path, concurrent_jobs: usize) -> Result<Self, EmbeddedError> {
        let store =
            super::display_output::open_run_store(run_root).map_err(EmbeddedError::Binding)?;
        Ok(Self {
            run: super::runtime_namespace(run_root),
            output_observer: Arc::new(OnceLock::new()),
            recovery: OnceLock::new(),
            inference: OnceLock::new(),
            #[cfg(test)]
            admission_test_hooks: OnceLock::new(),
            store,
            scheduler: Arc::new(
                JobScheduler::new(concurrent_jobs)
                    .map_err(|error| EmbeddedError::Binding(error.to_string()))?,
            ),
        })
    }

    pub(super) fn configure_inference(
        &self,
        primary: super::run_auth::RunAuth,
        models: Option<RunModelCatalog>,
    ) -> Result<(), String> {
        self.inference
            .set(RunInference { primary, models })
            .map_err(|_| "run inference already configured".into())
    }

    pub(super) fn model_catalog(&self) -> Option<&RunModelCatalog> {
        self.inference.get()?.models.as_ref()
    }

    pub(super) fn inference_auth(&self) -> &super::run_auth::RunAuth {
        &self
            .inference
            .get()
            .expect("run inference configured before model admission")
            .primary
    }

    pub(super) fn conversation_auth(
        &self,
        permission: &exomonad_actor::ConversationPermission,
    ) -> Result<super::run_auth::RunAuth, String> {
        let models = self.model_catalog().ok_or("no admitted model catalog")?;
        let catalog = &models.catalog;
        let identity = permission.model();
        let selected = catalog
            .models
            .get(identity.key())
            .ok_or("conversation model is unavailable")?;
        if identity.catalog_identity() != catalog.identity
            || identity.provider() != selected.provider
            || identity.model() != &selected.model
        {
            return Err("conversation permission differs from the frozen catalog".into());
        }
        if !permission
            .efforts()
            .iter()
            .all(|effort| selected.allowed_efforts.contains(effort))
        {
            return Err(
                "conversation permission exceeds the frozen catalog's reasoning efforts".into(),
            );
        }
        let auth = models
            .providers
            .get(identity.provider())
            .ok_or("conversation provider is unavailable")?;
        if auth.backend() != identity.model().backend() {
            return Err("conversation transport differs from the admitted model family".into());
        }
        Ok(auth.clone())
    }

    pub(super) fn account_auth(
        &self,
    ) -> Option<&harness::transport::auth::chatgpt::RunAccountAuth> {
        self.inference_auth().account()
    }

    #[cfg(test)]
    pub(super) fn configure_admission_test_hooks(
        &self,
        hooks: Arc<EmbeddedAdmissionTestHooks>,
    ) -> Result<(), String> {
        self.admission_test_hooks
            .set(hooks)
            .map_err(|_| "embedded admission test hooks were already configured".into())
    }

    pub(super) fn configure_output_observer(
        &self,
        control: harness::server::ServerControl,
    ) -> Result<(), String> {
        self.output_observer
            .set(control)
            .map_err(|_| "embedded output observer was already configured".into())
    }
    pub(super) fn output_observer(
        &self,
        rounds: &EmbeddedRoundControl,
    ) -> Option<Arc<dyn ModelOutputObserver>> {
        let downstream = self
            .output_observer
            .get()
            .map(|control| Arc::new(control.clone()) as Arc<dyn ModelOutputObserver>);
        match &rounds.recovery_notice {
            Some(notice) => Some(Arc::new(RecoveryOutputObserver {
                notice: Arc::clone(notice),
                downstream,
            })),
            None => downstream,
        }
    }

    pub(super) fn configure_application_recovery(
        &self,
        recovery: Arc<super::embedded_recovery::EmbeddedApplicationRecovery>,
    ) -> Result<(), String> {
        self.recovery
            .set(recovery)
            .map_err(|_| "embedded recovery owner was already configured".into())
    }

    async fn prepare_application(
        &self,
        actor: ActorRef,
        identity: &HostIdentity,
    ) -> Result<(), EmbeddedError> {
        match self.recovery.get() {
            Some(recovery) => recovery
                .prepare(actor, identity)
                .await
                .map_err(EmbeddedError::Binding),
            #[cfg(test)]
            None => Ok(()),
            #[cfg(not(test))]
            None => Err(EmbeddedError::Binding(
                "embedded runtime has no retained recovery owner".into(),
            )),
        }
    }

    async fn bind_application(
        &self,
        actor: ActorRef,
        conversation: &Conversation,
    ) -> Result<(), EmbeddedError> {
        match self.recovery.get() {
            Some(recovery) => recovery
                .bind(actor, conversation.identity(), &self.store)
                .await
                .map_err(EmbeddedError::Binding),
            #[cfg(test)]
            None => Ok(()),
            #[cfg(not(test))]
            None => Err(EmbeddedError::Binding(
                "embedded runtime has no retained recovery owner".into(),
            )),
        }
    }

    fn root_attachment(&self, actor: ActorRef) -> Option<&RootAttachment> {
        self.recovery
            .get()
            .filter(|recovery| recovery.root == actor)
            .map(|recovery| &recovery.root_attachment)
    }

    pub(super) fn admit_initial_input(&self, actor: ActorRef) -> bool {
        matches!(
            self.root_attachment(actor),
            None | Some(RootAttachment::Initial)
        )
    }

    pub(super) async fn attach(
        &self,
        attachment: super::provider_attachment::ProviderAttachment,
        identity: HostIdentity,
        actor: LocalActorRef,
        installation: Arc<EmbeddedPolicyInstallation>,
        parent: Option<&HostIdentity>,
    ) -> Result<EmbeddedConversation, EmbeddedError> {
        self.store.ensure_ready()?;
        if identity.run != self.run {
            return Err(EmbeddedError::Binding(
                "embedded host run does not match the owning run directory".into(),
            ));
        }
        if parent.is_some_and(|parent| parent.run != identity.run) {
            return Err(EmbeddedError::Binding(
                "provider parent belongs to another run".into(),
            ));
        }
        let session_identity = harness::transport::SessionIdentity::from_relationship(
            provider_thread(&identity),
            parent.map(provider_thread),
            None,
        );
        let actor_identity = actor.identity();
        let provider_actor = actor.clone();
        let observation = installation.observation();
        self.prepare_application(actor_identity, &identity).await?;
        let (wakes, incoming) = mpsc::unbounded_channel();
        let round_control = Arc::new(EmbeddedRoundControl {
            recovery_notice: match self.root_attachment(actor_identity) {
                Some(RootAttachment::Resumed(notice)) => Some(Arc::clone(notice)),
                _ => None,
            },
            ..Default::default()
        });
        let host = EmbeddedHostActor::new(
            attachment.clone(),
            identity,
            actor,
            installation,
            self.store.clone(),
            wakes,
            round_control.clone(),
        )
        .await?;
        #[cfg(test)]
        let host = host.with_admission_test_hooks(self.admission_test_hooks.get().cloned());
        let host = Arc::new(host);
        let conversation = Arc::new(
            Conversation::attach(
                self.store.clone(),
                host.clone(),
                parent.map(|parent| &parent.actor),
            )
            .await?,
        );
        self.bind_application(actor_identity, &conversation).await?;
        let provider_admission = attach_native_provider(
            &provider_actor,
            &conversation,
            self.store.clone(),
            observation.clone(),
            attachment.native_readiness().ok_or_else(|| {
                EmbeddedError::Binding("provider lacks its issued native readiness".into())
            })?,
            #[cfg(test)]
            self.admission_test_hooks.get().cloned(),
        )
        .await?;
        Ok(EmbeddedConversation {
            session_identity,
            provider_admission,
            conversation,
            incoming,
            round_control,
            observation,
        })
    }

    pub(super) async fn attach_checkpoint(
        &self,
        attachment: super::provider_attachment::ProviderAttachment,
        identity: HostIdentity,
        installation: &LocalResidentInstallation,
        policy: Arc<EmbeddedPolicyInstallation>,
        captured: Arc<EmbeddedHostedCheckpoint>,
        projection_target: &harness::context::ContextProjectionTarget,
    ) -> Result<EmbeddedConversation, EmbeddedError> {
        self.store.ensure_ready()?;
        if identity.run != self.run
            || identity.actor != captured.child_path(installation.actor.identity())
            || identity.incarnation != installation.actor.identity().incarnation.0.to_string()
        {
            return Err(EmbeddedError::Binding(
                "embedded checkpoint child belongs to another admitted run/actor".into(),
            ));
        }
        installation
            .spawn_admission
            .as_ref()
            .ok_or_else(|| {
                EmbeddedError::Binding("checkpoint child has no independent spawn authority".into())
            })?
            .validate_child(installation.actor.identity())
            .map_err(EmbeddedError::Binding)?;
        let checkpoint = if let Some(lease) = &installation.checkpoint {
            if captured.issuer != lease.issuer || installation.context_parent != Some(lease.issuer)
            {
                return Err(EmbeddedError::Binding(
                    "embedded checkpoint issuer mismatch".into(),
                ));
            }
            captured.cuts.before_call()
        } else {
            captured.validate_inherited_origin(
                &self.run,
                installation.creator,
                installation.context_parent,
                installation.checkpoint_boundary.as_ref(),
            )?;
            captured.cuts.deferred()
        };
        let actor = installation.actor.clone();
        let parent = checkpoint.origin().clone();
        // Capture owns the original issuer incarnation even after that actor
        // has retired or been replaced. Do not resolve it through the live tree.
        let source_identity = HostIdentity {
            run: self.run.clone(),
            actor: parent.clone(),
            incarnation: captured.issuer.incarnation.0.to_string(),
        };
        let session_identity = harness::transport::SessionIdentity::from_relationship(
            provider_thread(&identity),
            None,
            Some(provider_thread(&source_identity)),
        );
        let actor_identity = actor.identity();
        let provider_actor = actor.clone();
        self.prepare_application(actor_identity, &identity).await?;
        let (wakes, incoming) = mpsc::unbounded_channel();
        let round_control = Arc::new(EmbeddedRoundControl::default());
        let host = EmbeddedHostActor::new(
            attachment.clone(),
            identity,
            actor,
            policy,
            self.store.clone(),
            wakes,
            round_control.clone(),
        )
        .await?;
        #[cfg(test)]
        let host = host.with_admission_test_hooks(self.admission_test_hooks.get().cloned());
        let host = Arc::new(host);
        // The embedded root also records an empty contract. This installation
        // has no authoritative checkout revision to record for the child.
        let conversation = Arc::new(
            Conversation::from_checkpoint(
                self.store.clone(),
                host,
                &parent,
                checkpoint,
                &json!({}),
                &json!({}),
                projection_target,
            )
            .await?,
        );
        self.bind_application(actor_identity, &conversation).await?;
        let provider_admission = attach_native_provider(
            &provider_actor,
            &conversation,
            self.store.clone(),
            installation.runtime_observation.clone(),
            attachment.native_readiness().ok_or_else(|| {
                EmbeddedError::Binding("provider lacks its issued native readiness".into())
            })?,
            #[cfg(test)]
            self.admission_test_hooks.get().cloned(),
        )
        .await?;
        Ok(EmbeddedConversation {
            session_identity,
            provider_admission,
            conversation,
            incoming,
            round_control,
            observation: installation.runtime_observation.clone(),
        })
    }

    pub(super) fn scheduler(&self) -> Arc<JobScheduler> {
        self.scheduler.clone()
    }

    pub(super) fn output_control_handle(&self) -> Arc<OnceLock<harness::server::ServerControl>> {
        self.output_observer.clone()
    }

    pub(super) fn run_identity(&self) -> &str {
        &self.run
    }

    pub(super) fn store(&self) -> Arc<Store> {
        self.store.clone()
    }
}

struct EmbeddedProviderIdleProbe {
    store: Arc<Store>,
    identity: HostIdentity,
    #[cfg(test)]
    test_hooks: Option<Arc<EmbeddedAdmissionTestHooks>>,
}

impl exomonad_actor::ProviderIdleProbe for EmbeddedProviderIdleProbe {
    fn check_idle(&self) -> futures_util::future::BoxFuture<'static, Result<bool, String>> {
        let store = Arc::clone(&self.store);
        let identity = self.identity.clone();
        #[cfg(test)]
        let test_hooks = self.test_hooks.clone();
        Box::pin(async move {
            tidepool_runtime::spawn_blocking_in_span(move || {
                #[cfg(test)]
                if let Some(probe) = test_hooks
                    .as_ref()
                    .and_then(|hooks| hooks.before_idle_probe.as_ref())
                {
                    probe();
                }
                let frontier = store
                    .embedded_round_frontier(&identity)
                    .map_err(|error| error.to_string())?;
                Ok(frontier.pending_head.is_none()
                    && frontier.pending_interruption.is_none()
                    && store
                        .unread(&identity.actor.0)
                        .map_err(|error| error.to_string())?
                        .is_empty())
            })
            .await
            .map_err(|error| error.to_string())?
        })
    }
}

async fn attach_native_provider(
    actor: &LocalActorRef,
    conversation: &Conversation,
    store: Arc<Store>,
    observation: exomonad_actor::ActorRuntimeObservationHandle,
    readiness: Arc<tidepool_runtime::session::RuntimeDurablePublicReadiness>,
    #[cfg(test)] test_hooks: Option<Arc<EmbeddedAdmissionTestHooks>>,
) -> Result<exomonad_actor::NativeProviderAdmission, EmbeddedError> {
    actor
        .attach_native_provider(
            observation,
            readiness,
            Arc::new(EmbeddedProviderIdleProbe {
                store,
                identity: conversation.identity().clone(),
                #[cfg(test)]
                test_hooks,
            }),
        )
        .await
        .map_err(|error| EmbeddedError::Binding(error.into()))
}

pub(super) fn provider_thread(identity: &HostIdentity) -> String {
    format!(
        "{}:{}:{}",
        identity.run, identity.actor.0, identity.incarnation
    )
}

pub(super) struct EmbeddedConversation {
    pub(super) session_identity: harness::transport::SessionIdentity,
    pub(super) provider_admission: exomonad_actor::NativeProviderAdmission,
    pub(super) conversation: Arc<Conversation>,
    pub(super) incoming: mpsc::UnboundedReceiver<DurableMailboxWake>,
    pub(super) round_control: Arc<EmbeddedRoundControl>,
    pub(super) observation: exomonad_actor::ActorRuntimeObservationHandle,
}

/// The host and its single Engine driver share one exact active-round slot.
/// A handle can signal only the watch instance created for its own round.
#[derive(Default)]
pub(super) struct EmbeddedRoundControl {
    active: ParkingMutex<Option<RoundCancellationHandle>>,
    recovery_changed: tokio::sync::Notify,
    recovery_notice: Option<Arc<RecoveryNotice>>,
}

#[derive(Clone)]
pub(super) struct RoundCancellationHandle {
    id: EmbeddedRoundId,
    sender: watch::Sender<bool>,
}

pub(super) struct EmbeddedRoundLease {
    control: Arc<EmbeddedRoundControl>,
    handle: RoundCancellationHandle,
    receiver: watch::Receiver<bool>,
}

impl EmbeddedRoundControl {
    pub(super) fn recovery_changed(&self) -> tokio::sync::futures::Notified<'_> {
        self.recovery_changed.notified()
    }

    pub(super) fn begin(self: &Arc<Self>) -> Result<EmbeddedRoundLease, String> {
        let mut active = self.active.lock();
        if active.is_some() {
            return Err("an embedded Engine round is already active".into());
        }
        let (sender, receiver) = watch::channel(false);
        let handle = RoundCancellationHandle {
            id: EmbeddedRoundId(uuid::Uuid::new_v4()),
            sender,
        };
        *active = Some(handle.clone());
        Ok(EmbeddedRoundLease {
            control: self.clone(),
            handle,
            receiver,
        })
    }

    pub(super) fn active_round(&self) -> Option<EmbeddedRoundId> {
        self.active.lock().as_ref().map(|handle| handle.id)
    }

    pub(super) fn interrupt(&self, expected_round: EmbeddedRoundId) -> Result<(), String> {
        let active = self.active.lock();
        let handle = active
            .as_ref()
            .ok_or_else(|| "no embedded Engine round is active".to_owned())?;
        if handle.id != expected_round {
            return Err("the targeted embedded Engine round is no longer active".into());
        }
        // Match and signal under the active slot lock. A delayed request never
        // resolves its old identity to a successor round.
        handle.cancel();
        Ok(())
    }
}

impl RoundCancellationHandle {
    pub(super) fn cancel(&self) {
        self.sender.send_replace(true);
    }
}

impl EmbeddedRoundLease {
    pub(super) fn id(&self) -> EmbeddedRoundId {
        self.handle.id
    }

    pub(super) fn cancellation(&self) -> watch::Receiver<bool> {
        self.receiver.clone()
    }

    pub(super) fn cancel(&self) {
        self.handle.cancel();
    }
}

impl Drop for EmbeddedRoundLease {
    fn drop(&mut self) {
        let mut active = self.control.active.lock();
        if active
            .as_ref()
            .is_some_and(|current| current.sender.same_channel(&self.handle.sender))
        {
            *active = None;
        }
    }
}

/// Durable notification owner for one exact embedded actor incarnation. The
/// read-only observer survives retirement; `live` fences new input admission.
#[derive(Clone)]
pub(super) struct EmbeddedActorBinding {
    pub(super) native_actor: ActorRef,
    identity: HostIdentity,
    conversation: Arc<Mutex<BoundConversation>>,
    observer: Arc<Mutex<Option<Arc<harness::embedding::InputObserver>>>>,
    pub(super) inbox: Arc<super::ActorInbox>,
    pub(super) inbox_key: String,
    pub(super) delivery: Arc<tokio::sync::Mutex<()>>,
}

enum BoundConversation {
    Pending {
        conversation: Option<Arc<Conversation>>,
        activations: Vec<exomonad_actor::ResidentActivation>,
    },
    Ready(Arc<Conversation>),
    Retired,
}

pub(super) enum ActivationAdmission {
    Pending,
    Ready {
        conversation: Arc<Conversation>,
        activation: exomonad_actor::ResidentActivation,
    },
    Retired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConversationAttachError {
    Retired,
    IdentityMismatch,
}

impl EmbeddedActorBinding {
    pub(super) fn pending(
        native_actor: ActorRef,
        identity: HostIdentity,
        inbox: Arc<super::ActorInbox>,
        inbox_key: String,
    ) -> Self {
        Self {
            native_actor,
            identity,
            conversation: Arc::new(Mutex::new(BoundConversation::Pending {
                conversation: None,
                activations: Vec::new(),
            })),
            observer: Arc::new(Mutex::new(None)),
            inbox,
            inbox_key,
            delivery: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    #[cfg(test)]
    pub(super) fn new(
        native_actor: ActorRef,
        identity: HostIdentity,
        inbox: Arc<super::ActorInbox>,
        inbox_key: String,
        conversation: Option<Arc<Conversation>>,
    ) -> Self {
        let binding = Self::pending(native_actor, identity, inbox, inbox_key);
        if let Some(conversation) = conversation {
            binding.set_conversation(conversation).unwrap();
        }
        binding
    }

    pub(super) fn is_live(&self) -> bool {
        !matches!(
            *self
                .conversation
                .lock()
                .expect("embedded conversation lock poisoned"),
            BoundConversation::Retired
        )
    }

    pub(super) fn admit_if_live<T>(&self, admit: impl FnOnce() -> T) -> Option<T> {
        let state = self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned");
        if matches!(*state, BoundConversation::Retired) {
            None
        } else {
            Some(admit())
        }
    }

    pub(super) fn mark_retired(&self) {
        let mut conversation = self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned");
        *conversation = BoundConversation::Retired;
    }

    pub(super) fn conversation(&self) -> Option<Arc<Conversation>> {
        match &*self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned")
        {
            BoundConversation::Ready(conversation) => Some(conversation.clone()),
            BoundConversation::Pending { .. } | BoundConversation::Retired => None,
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        matches!(
            *self
                .conversation
                .lock()
                .expect("embedded conversation lock poisoned"),
            BoundConversation::Pending { .. }
        )
    }

    pub(super) fn admit_activation(
        &self,
        activation: exomonad_actor::ResidentActivation,
    ) -> ActivationAdmission {
        match &mut *self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned")
        {
            BoundConversation::Pending { activations, .. } => {
                activations.push(activation);
                ActivationAdmission::Pending
            }
            BoundConversation::Ready(conversation) => ActivationAdmission::Ready {
                conversation: conversation.clone(),
                activation,
            },
            BoundConversation::Retired => ActivationAdmission::Retired,
        }
    }

    pub(super) fn release_initial_context(
        &self,
        ready: super::embedded_service::InitialContextReady,
    ) -> Result<Vec<exomonad_actor::ResidentActivation>, ConversationAttachError> {
        self.activate_conversation(ready.into_conversation())
    }

    pub(super) fn control_conversation(&self) -> Option<Arc<Conversation>> {
        match &*self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned")
        {
            BoundConversation::Pending { conversation, .. } => conversation.clone(),
            BoundConversation::Ready(conversation) => Some(conversation.clone()),
            BoundConversation::Retired => None,
        }
    }

    pub(super) fn stage_conversation(
        &self,
        conversation: Arc<Conversation>,
    ) -> Result<(), ConversationAttachError> {
        let mut current = self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned");
        if matches!(*current, BoundConversation::Retired) {
            return Err(ConversationAttachError::Retired);
        }
        if conversation.identity() != &self.identity {
            return Err(ConversationAttachError::IdentityMismatch);
        }
        match &mut *current {
            BoundConversation::Pending {
                conversation: pending,
                ..
            } => *pending = Some(conversation.clone()),
            BoundConversation::Ready(_) => return Err(ConversationAttachError::IdentityMismatch),
            BoundConversation::Retired => unreachable!("checked under same gate"),
        }
        *self
            .observer
            .lock()
            .expect("embedded observer lock poisoned") =
            Some(Arc::new(conversation.input_observer()));
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn set_conversation(
        &self,
        conversation: Arc<Conversation>,
    ) -> Result<(), ConversationAttachError> {
        self.activate_conversation(conversation).map(|_| ())
    }

    fn activate_conversation(
        &self,
        conversation: Arc<Conversation>,
    ) -> Result<Vec<exomonad_actor::ResidentActivation>, ConversationAttachError> {
        let mut current = self
            .conversation
            .lock()
            .expect("embedded conversation lock poisoned");
        if matches!(*current, BoundConversation::Retired) {
            return Err(ConversationAttachError::Retired);
        }
        if conversation.identity() != &self.identity {
            return Err(ConversationAttachError::IdentityMismatch);
        }
        *self
            .observer
            .lock()
            .expect("embedded observer lock poisoned") =
            Some(Arc::new(conversation.input_observer()));
        let previous = std::mem::replace(&mut *current, BoundConversation::Ready(conversation));
        Ok(match previous {
            BoundConversation::Pending { activations, .. } => activations,
            BoundConversation::Ready(_) => Vec::new(),
            BoundConversation::Retired => unreachable!("retirement checked under same gate"),
        })
    }

    pub(super) fn input_observer(&self) -> Option<Arc<harness::embedding::InputObserver>> {
        self.observer
            .lock()
            .expect("embedded observer lock poisoned")
            .clone()
    }

    pub(super) fn identity(&self) -> &HostIdentity {
        &self.identity
    }
}

// These handles cross every async Harness callback. Prove Send and Sync at
// attachment so each future need not traverse the actor and compiler graphs.
pub(super) trait EmbeddedActorControl: Send + Sync {
    fn identity(&self) -> ActorRef;
    fn admit_transaction(&self) -> BoxFuture<'_, Result<ActorAdmissionLease, KernelCallFailure>>;
    fn shutdown(
        &self,
        terminal: ActorTerminal,
    ) -> BoxFuture<'_, Result<ActorTerminal, KernelInvocationFailure>>;
}

impl EmbeddedActorControl for LocalActorRef {
    fn identity(&self) -> ActorRef {
        LocalActorRef::identity(self)
    }
    fn admit_transaction(&self) -> BoxFuture<'_, Result<ActorAdmissionLease, KernelCallFailure>> {
        Box::pin(LocalActorRef::admit_transaction(self))
    }
    fn shutdown(
        &self,
        terminal: ActorTerminal,
    ) -> BoxFuture<'_, Result<ActorTerminal, KernelInvocationFailure>> {
        Box::pin(LocalActorRef::shutdown(self, terminal))
    }
}

trait ProviderAccess: Send + Sync {
    fn validate(&self) -> BoxFuture<'_, Result<(), ResidentActorWorkbenchError>>;
    fn initial_context_wire_observation(
        &self,
    ) -> BoxFuture<
        '_,
        Result<tidepool_bridge_effects::InitialContextObservation, ResidentActorWorkbenchError>,
    >;
}

impl ProviderAccess for super::provider_attachment::ProviderAttachment {
    fn validate(&self) -> BoxFuture<'_, Result<(), ResidentActorWorkbenchError>> {
        Box::pin(self.validate())
    }
    fn initial_context_wire_observation(
        &self,
    ) -> BoxFuture<
        '_,
        Result<tidepool_bridge_effects::InitialContextObservation, ResidentActorWorkbenchError>,
    > {
        Box::pin(self.initial_context_wire_observation())
    }
}

/// The exact actor and installation used by one bound harness conversation.
/// The run runtime owns Store and its scheduler; this host supplies authority
/// and an identity-only wake channel for their existing mailbox path.
pub(super) struct EmbeddedHostActor {
    attachment: Arc<dyn ProviderAccess>,
    identity: HostIdentity,
    actor: Box<dyn EmbeddedActorControl>,
    installation: Arc<EmbeddedPolicyInstallation>,
    store: Arc<Store>,
    wakes: mpsc::UnboundedSender<DurableMailboxWake>,
    round_control: Arc<EmbeddedRoundControl>,
    next_surface: AtomicU64,
    #[cfg(test)]
    admission_test_hooks: Option<Arc<EmbeddedAdmissionTestHooks>>,
}

impl EmbeddedHostActor {
    #[cfg(test)]
    fn with_admission_test_hooks(mut self, hooks: Option<Arc<EmbeddedAdmissionTestHooks>>) -> Self {
        self.admission_test_hooks = hooks;
        self
    }

    pub(super) async fn new(
        attachment: super::provider_attachment::ProviderAttachment,
        identity: HostIdentity,
        actor: LocalActorRef,
        installation: Arc<EmbeddedPolicyInstallation>,
        store: Arc<Store>,
        wakes: mpsc::UnboundedSender<DurableMailboxWake>,
        round_control: Arc<EmbeddedRoundControl>,
    ) -> Result<Self, EmbeddedError> {
        let exact_actor = actor.identity();
        if attachment.actor() != exact_actor
            || installation.actor() != exact_actor
            || identity.incarnation != exact_actor.incarnation.0.to_string()
        {
            return Err(EmbeddedError::Binding(
                "embedded host identity and installed policy must name the exact actor incarnation"
                    .into(),
            ));
        }
        attachment
            .validate()
            .await
            .map_err(|error| EmbeddedError::Binding(error.to_string()))?;
        Ok(Self {
            attachment: Arc::new(attachment),
            identity,
            actor: Box::new(actor),
            installation,
            store,
            wakes,
            round_control,
            next_surface: AtomicU64::new(1),
            #[cfg(test)]
            admission_test_hooks: None,
        })
    }
}

#[async_trait::async_trait]
impl HostActor for EmbeddedHostActor {
    fn tool_encoding_profile(&self) -> Option<harness::transport::ToolEncodingProfile> {
        Some(harness::transport::ToolEncodingProfile::FunctionResults)
    }

    fn identity(&self) -> &HostIdentity {
        &self.identity
    }

    fn active_round(&self) -> Option<EmbeddedRoundId> {
        self.round_control.active_round()
    }

    async fn output_retained(&self, operation: &OperationId) -> Result<(), String> {
        let recorded = self
            .store
            .inspect_embedded_result(&self.identity, operation)
            .map_err(|error| error.to_string())?
            .ok_or("canonical retained operation is missing")?;
        if !matches!(
            recorded.item.0["type"].as_str(),
            Some("function_call_output" | "custom_tool_call_output")
        ) || recorded.output_format == harness::provider::OutputFormat::LegacyOpaque
        {
            return Ok(());
        }
        if let Some(projected) =
            super::embedded_policy::project_retained_result(&recorded, operation)?
        {
            self.store
                .publish_model_output_projection(operation, projected)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    async fn output_committed(&self, operation: &OperationId) -> Result<(), String> {
        let original = original_operation(&self.identity, operation)?;
        self.installation
            .complete(exomonad_actor::ContextCheckpointBoundary::Hosted(original))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    async fn output_aborted(&self, operation: &OperationId) -> Result<(), String> {
        let original = original_operation(&self.identity, operation)?;
        self.installation
            .abort(exomonad_actor::ContextCheckpointBoundary::Hosted(original))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    async fn admit(&self) -> Result<Box<dyn AdmissionGuard>, EmbeddedError> {
        self.store.ensure_ready()?;
        self.attachment
            .validate()
            .await
            .map_err(|error| match error {
                exomonad_actor::ResidentActorWorkbenchError::PublicOwner(
                    exomonad_actor::ActorPublicOwnerRefusal::Closed,
                ) => EmbeddedError::AdmissionClosed,
                error => EmbeddedError::Host(error.to_string()),
            })?;
        self.actor
            .admit_transaction()
            .await
            .map(|lease| Box::new(StoreAdmission { _lease: lease }) as Box<dyn AdmissionGuard>)
            .map_err(embedded_admission_error)
    }

    async fn tool_surface(&self) -> Result<Arc<ToolSurface>, EmbeddedError> {
        // A request must pin its handler before retirement closes admission.
        // The short lease also prevents cleanup from overtaking snapshot capture.
        let _admission = self.admit().await?;
        self.store.ensure_ready()?;
        let snapshot = Arc::new(
            self.installation
                .request_snapshot()
                .map_err(|error| EmbeddedError::Surface(error.to_string()))?,
        );
        let sequence = self.next_surface.fetch_add(1, Ordering::Relaxed);
        let version =
            request_surface_version(&self.identity, snapshot.request_generation(), sequence);
        let manifest = snapshot.manifest();
        let dispatcher: Arc<dyn Provider> = Arc::new(EmbeddedDispatcher {
            attachment: self.attachment.clone(),
            identity: self.identity.clone(),
            issuer: self.actor.identity(),
            initial_reasoning: self.installation.inference_reasoning(),
            conversation_permission: self.installation.conversation_permission().cloned(),
            recovery_notice: self.round_control.recovery_notice.clone(),
            snapshot,
            store: self.store.clone(),
        });
        Ok(Arc::new(ToolSurface::from_manifest(
            version, manifest, dispatcher,
        )?))
    }

    async fn wake(&self, envelope_id: i64) -> Result<(), String> {
        // Harness has committed input and released its ActorAdmissionLease.
        #[cfg(test)]
        if let Some(wake) = self
            .admission_test_hooks
            .as_ref()
            .and_then(|hooks| hooks.before_input_wake.as_ref())
        {
            wake(envelope_id).await;
        }
        self.wakes
            .send(DurableMailboxWake { envelope_id })
            .map_err(|_| "embedded Engine wake receiver closed".into())
    }

    async fn wake_recovery(&self) -> Result<(), String> {
        self.round_control.recovery_changed.notify_one();
        Ok(())
    }

    async fn control(&self, control: HostControl) -> Result<Value, HostControlError> {
        match control {
            HostControl::Retire => {
                self.actor
                    .shutdown(ActorTerminal {
                        kind: ActorExitKind::Cancelled,
                        summary: "embedded host requested retirement".into(),
                        diagnostic: None,
                    })
                    .await
                    .map_err(|error| HostControlError::Unconfirmed(error.to_string()))?;
                Ok(json!({"requested":true}))
            }
            HostControl::Interrupt { expected_round } => self
                .round_control
                .interrupt(expected_round)
                .map(|()| json!({"requested":true}))
                .map_err(HostControlError::Refused),
        }
    }
}

struct EmbeddedCancellationOwner {
    identity: HostIdentity,
    snapshot: Arc<EmbeddedPolicySnapshot>,
}

struct EmbeddedDispatcher {
    attachment: Arc<dyn ProviderAccess>,
    initial_reasoning: Option<exomonad_actor::Reasoning>,
    identity: HostIdentity,
    issuer: ActorRef,
    recovery_notice: Option<Arc<RecoveryNotice>>,
    conversation_permission: Option<exomonad_actor::ConversationPermission>,
    snapshot: Arc<EmbeddedPolicySnapshot>,
    store: Arc<Store>,
}

pub(super) fn original_operation(
    identity: &HostIdentity,
    operation: &OperationId,
) -> Result<exomonad_tool::OriginalOperation, String> {
    match &operation.origin {
        ConversationIdentity::Embedded {
            run,
            actor,
            incarnation,
        } if run == &identity.run
            && actor == &identity.actor
            && incarnation == &identity.incarnation => {}
        _ => return Err("foreign embedded operation".into()),
    }
    let original = exomonad_tool::OriginalOperation {
        origin: exomonad_tool::ConversationOrigin::Embedded {
            run: identity.run.clone(),
            actor: identity.actor.0.clone(),
            incarnation: identity.incarnation.clone(),
        },
        request_id: operation.request.0.clone(),
        call_id: operation.call.0.clone(),
    };
    if !original.is_complete() {
        return Err("incomplete embedded operation".into());
    }
    Ok(original)
}

/// Host-owned durable half of a Haskell checkpoint. Registry release refuses
/// new children; an admitted child keeps its captured attachment for install.
pub(super) struct EmbeddedHostedCheckpoint {
    issuer: ActorRef,
    pub(super) cuts: harness::checkpoint::CheckpointCuts<()>,
}

impl EmbeddedHostedCheckpoint {
    fn validate_inherited_origin(
        &self,
        run: &str,
        creator: Option<ActorRef>,
        context_parent: Option<ActorRef>,
        boundary: Option<&exomonad_actor::ContextCheckpointBoundary>,
    ) -> Result<(), EmbeddedError> {
        let operation = self.cuts.deferred().operation().ok_or_else(|| {
            EmbeddedError::Binding("inherited hosted context has no captured operation".into())
        })?;
        validate_inherited_operation(
            self.issuer,
            self.cuts.deferred().origin(),
            operation,
            run,
            creator,
            context_parent,
            boundary,
        )
    }

    pub(super) fn child_path(&self, actor: ActorRef) -> AgentPath {
        AgentPath(format!(
            "{}/a{}_i{}",
            self.cuts.deferred().origin().0,
            actor.id.0,
            actor.incarnation.0
        ))
    }
}

fn validate_inherited_operation(
    issuer: ActorRef,
    parent: &AgentPath,
    operation: &OperationId,
    run: &str,
    creator: Option<ActorRef>,
    context_parent: Option<ActorRef>,
    boundary: Option<&exomonad_actor::ContextCheckpointBoundary>,
) -> Result<(), EmbeddedError> {
    let refused = || {
        EmbeddedError::Binding(
            "inherited hosted context does not match its admitted issuer/operation".into(),
        )
    };
    if creator != Some(issuer) || context_parent != Some(issuer) {
        return Err(refused());
    }
    let original = boundary
        .and_then(exomonad_actor::ContextCheckpointBoundary::hosted)
        .filter(|operation| operation.is_complete())
        .ok_or_else(refused)?;
    match (&operation.origin, &original.origin) {
        (
            ConversationIdentity::Embedded {
                run: source_run,
                actor,
                incarnation,
            },
            exomonad_tool::ConversationOrigin::Embedded {
                run: boundary_run,
                actor: boundary_actor,
                incarnation: boundary_incarnation,
            },
        ) if source_run == run
            && boundary_run == run
            && actor == parent
            && boundary_actor == &parent.0
            && incarnation == &issuer.incarnation.0.to_string()
            && boundary_incarnation == incarnation
            && original.request_id == operation.request.0
            && original.call_id == operation.call.0 =>
        {
            Ok(())
        }
        _ => Err(refused()),
    }
}

struct EmbeddedCheckpointCapture {
    store: Arc<Store>,
    identity: HostIdentity,
    issuer: ActorRef,
    operation: OperationId,
    context_head: Option<harness::model::RequestId>,
}

impl HostedCheckpointCapture for EmbeddedCheckpointCapture {
    fn capture(
        &self,
        name: &str,
        boundary: &exomonad_actor::ContextCheckpointBoundary,
    ) -> Result<HostedCheckpointAttachment, HostedCheckpointCaptureError> {
        let original = original_operation(&self.identity, &self.operation)
            .map_err(|_| HostedCheckpointCaptureError::CaptureFailed)?;
        if boundary.hosted() != Some(&original) || name.is_empty() {
            return Err(HostedCheckpointCaptureError::CaptureFailed);
        }

        let metadata = json!({
            "name": name,
            "operation": self.operation,
        });
        let cuts = match &self.context_head {
            Some(head) => self.store.capture_checkpoint_cuts_at_head(
                &self.operation,
                head,
                &metadata,
                Arc::new(()),
            ),
            None => self
                .store
                .capture_checkpoint_cuts(&self.operation, &metadata, Arc::new(())),
        }
        .map_err(|_| HostedCheckpointCaptureError::CaptureFailed)?;
        Ok(HostedCheckpointAttachment::captured(Arc::new(
            EmbeddedHostedCheckpoint {
                issuer: self.issuer,
                cuts,
            },
        )))
    }
}

pub(super) fn embedded_invocation_context(
    identity: &HostIdentity,
    operation: &OperationId,
) -> Result<ToolInvocationContext, ProviderError> {
    let original = original_operation(identity, operation)
        .map_err(|error| ProviderError::Tool(error.into()))?;
    Ok(ToolInvocationContext {
        origin: exomonad_tool::ToolInvocationOrigin::Model(original),
        call_id: operation.call.0.clone(),
        namespace: None,
    })
}

/// Dispatch needs only the checkpoint head. Transfer the full prefix lease to
/// the context editor, or drop it before a read-only invocation can park.
struct DispatchContext {
    call: CallContext,
    head: Option<harness::model::RequestId>,
}

impl DispatchContext {
    fn split(mut call: CallContext) -> (Self, Option<harness::context::ContextSnapshot>) {
        let snapshot = call.context.take();
        let head = snapshot.as_ref().map(|snapshot| snapshot.head.clone());
        (Self { call, head }, snapshot)
    }
}

impl EmbeddedDispatcher {
    fn context(&self, operation: &OperationId) -> Result<ToolInvocationContext, ProviderError> {
        embedded_invocation_context(&self.identity, operation)
    }

    async fn dispatch(
        &self,
        name: &str,
        arguments: ToolArguments,
        dispatch: DispatchContext,
        context_binding: Option<Arc<dyn exomonad_actor::HostedContextBinding>>,
    ) -> Result<Value, ProviderError> {
        let context = dispatch.call;
        let operation = context.operation.as_ref().ok_or_else(|| {
            ProviderError::Tool("embedded dispatch requires an exact operation".into())
        })?;
        if context.request.as_ref() != Some(&operation.request)
            || context.call_id != operation.call
            || context.agent != self.identity.actor
        {
            return Err(ProviderError::Tool("foreign embedded call context".into()));
        }
        let invocation_context = self.context(operation)?;
        let checkpoint_capture = self.snapshot.implementation(name).map(|_| {
            Arc::new(EmbeddedCheckpointCapture {
                store: self.store.clone(),
                identity: self.identity.clone(),
                issuer: self.issuer,
                operation: operation.clone(),
                context_head: dispatch.head,
            }) as Arc<dyn HostedCheckpointCapture>
        });
        self.snapshot
            .dispatch(
                name.to_owned(),
                arguments,
                invocation_context,
                checkpoint_capture,
                context_binding,
            )
            .await
            .map_err(|error| provider_tool_error(error, Some(operation)))
    }
}

const TOOL_ERROR_MESSAGE_BYTE_BUDGET: usize = 8192;
const FAILURE_INSPECTION: &str =
    "ResidentToolEndpoint::retained_operation(exact ToolInvocationContext).reply()";

/// Stop formatting at the transport boundary without first allocating the full
/// diagnostic. Invocation summaries deliberately never format receipt outputs.
struct BoundedErrorMessage {
    text: String,
    limit: usize,
    omitted: bool,
}

impl std::fmt::Write for BoundedErrorMessage {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let available = self.limit.saturating_sub(self.text.len());
        if text.len() <= available {
            self.text.push_str(text);
            return Ok(());
        }
        let mut cut = available;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        self.text.push_str(&text[..cut]);
        self.omitted = true;
        Err(std::fmt::Error)
    }
}

fn write_invocation_summary(
    out: &mut BoundedErrorMessage,
    failure: &exomonad_actor::KernelInvocationFailure,
) -> std::fmt::Result {
    use exomonad_actor::KernelInvocationFailure as Failure;
    use std::fmt::Write;

    match failure {
        Failure::WithReceipts { source, .. } | Failure::WithCancellation { source, .. } => {
            write_invocation_summary(out, source)
        }
        Failure::RequestReplyRefused {
            request,
            refusal,
            source,
        } => {
            write_invocation_summary(out, source)?;
            write!(out, "\nRequest {request:?} reply refused: {refusal}")
        }
        Failure::ActorExited(actor) => write!(out, "actor {actor} has exited"),
        Failure::Cancelled { actor } => write!(out, "actor {actor} invocation was cancelled"),
        Failure::Rejected { actor, detail, .. } => {
            write!(out, "{detail}\nActor {actor} rejected the invocation")
        }
        Failure::Failed { actor, detail, .. } => {
            write!(out, "{detail}\nActor {actor} invocation failed")
        }
        Failure::CleanupUnconfirmed {
            source,
            actor,
            detail,
            ..
        } => {
            if let Some(source) = source {
                write_invocation_summary(out, source)?;
                writeln!(out)?;
            }
            write!(
                out,
                "Actor {actor} invocation cleanup remains unconfirmed: {detail}"
            )
        }
        Failure::TerminalTransferFailed {
            actor,
            request,
            source,
        } => {
            write_invocation_summary(out, source)?;
            write!(
                out,
                "\nActor {actor} accepted request {request:?}, but its terminal transfer failed"
            )
        }
        Failure::Workbench(failure) => {
            write!(
                out,
                "{}\n",
                failure
                    .diagnostic
                    .as_ref()
                    .map_or(failure.detail.as_str(), |diagnostic| diagnostic
                        .message
                        .as_str())
            )?;
            use tidepool_runtime::session::WorkbenchFailurePoint as Point;
            match failure.point {
                Point::InputUnit { index } => write!(
                    out,
                    "Actor {} workbench input unit {} of {} failed",
                    failure.actor,
                    index + 1,
                    failure.total
                ),
                Point::Publication {
                    completed_input_units,
                } => write!(
                    out,
                    "Actor {} workbench publication failed after {} completed input units",
                    failure.actor, completed_input_units
                ),
                Point::Finalization {
                    completed_input_units,
                } => write!(
                    out,
                    "Actor {} workbench finalization failed after {} completed input units",
                    failure.actor, completed_input_units
                ),
            }
        }
    }
}

fn bounded_tool_error_message(
    error: &ResidentToolError,
    _operation: Option<&OperationId>,
) -> String {
    use std::fmt::Write;

    // The same summary crosses native and provider output. Reserve the
    // provider's framing through its owner rather than duplicating its prefix.
    let provider_framing_bytes = ProviderError::Tool(ToolFailure::from(""))
        .into_tool_failure()
        .message()
        .len();
    const OMITTED: &str = "\n[Detail or receipt output omitted. Completed effects are not rolled back. When a retained-result reference is issued, inspect it without repeating effects.]";
    let mut out = BoundedErrorMessage {
        text: String::new(),
        limit: TOOL_ERROR_MESSAGE_BYTE_BUDGET - OMITTED.len() - provider_framing_bytes,
        omitted: false,
    };
    if let ResidentToolError::Invocation(failure) = error {
        let _ = write_invocation_summary(&mut out, failure);
        if let Some(publication) = failure.publication() {
            let _ = write!(out, "\n{}", workbench_publication_context(publication));
        }
        out.omitted |= failure
            .receipts()
            .iter()
            .any(|receipt| !receipt.output.is_empty());
    } else {
        let _ = write!(out, "{error}");
    }
    if out.omitted {
        out.text.push_str(OMITTED);
    }
    out.text
}

/// Serialize only within the existing metadata budget, rather than allocate a
/// huge receipt output and discard it afterward. ToolFailure still owns depth
/// and final combined metadata admission.
fn bounded_failure_metadata(value: &(impl serde::Serialize + ?Sized)) -> Option<Value> {
    bounded_failure_metadata_with_budget(value, TOOL_ERROR_MESSAGE_BYTE_BUDGET)
}

fn bounded_failure_metadata_with_budget(
    value: &(impl serde::Serialize + ?Sized),
    budget: usize,
) -> Option<Value> {
    struct Bytes {
        bytes: Vec<u8>,
        budget: usize,
    }
    impl std::io::Write for Bytes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.budget.saturating_sub(self.bytes.len()) {
                return Err(std::io::Error::other(
                    "failure metadata byte budget exceeded",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut bytes = Bytes {
        bytes: Vec::new(),
        budget,
    };
    serde_json::to_writer(&mut bytes, value).ok()?;
    serde_json::from_slice(&bytes.bytes).ok()
}

fn add_failure_recovery(metadata: &mut Value, operation: Option<&OperationId>) {
    metadata["retainedEvidence"] = json!({"owner": "native hosted operation settlement", "inspection": FAILURE_INSPECTION, "modelTool": false});
    if let Some(operation) = operation {
        // Leave space for publication, classification, counts and the inspection
        // reference even when the original correlation strings are unusually long.
        if let Some(operation) = bounded_failure_metadata_with_budget(operation, 4096) {
            metadata["originalOperation"] = operation;
        } else {
            metadata["originalOperationOmitted"] = json!(true);
        }
    }
}

fn operation_outcome_counts(invocation: Option<&exomonad_actor::KernelInvocationFailure>) -> Value {
    use tidepool_runtime::session::WorkbenchOperationDisposition as Disposition;
    let mut counts = [0usize; 6];
    for operation in invocation
        .into_iter()
        .flat_map(|failure| failure.receipts())
        .flat_map(|item| &item.operations)
    {
        counts[match operation.disposition {
            Disposition::Prepared => 0,
            Disposition::Read => 1,
            Disposition::Staged => 2,
            Disposition::Committed => 3,
            Disposition::Rejected => 4,
            Disposition::Unknown => 5,
        }] += 1;
    }
    json!({"prepared": counts[0], "read": counts[1], "staged": counts[2], "committed": counts[3], "rejected": counts[4], "unknown": counts[5]})
}

fn reduced_publication_metadata(
    publication: Option<&tidepool_runtime::session::WorkbenchPublicationOutcome>,
) -> Value {
    use tidepool_runtime::session::WorkbenchPublicationOutcome as Publication;
    match publication {
        None => Value::Null,
        Some(Publication::NotPublished { reason }) => {
            json!({"status": "notPublished", "reason": reason})
        }
        Some(Publication::Published { bindings }) => {
            json!({"status": "published", "bindingsOmitted": bindings.len()})
        }
        Some(Publication::Rejected { .. }) => json!({"status": "rejected", "detailOmitted": true}),
        Some(Publication::RecoveryRequired { .. }) => {
            json!({"status": "recoveryRequired", "detailOmitted": true})
        }
    }
}

// Semantic tool values can be arbitrarily nested. Inspect their shape without
// recursive serialization; leave depth for the enclosing metadata structure.
// ToolFailure remains the final metadata admission owner.
fn receipt_values_fit_projection(
    receipts: &[tidepool_runtime::session::WorkbenchItemReceipt],
) -> bool {
    let mut visited = 0usize;
    for value in receipts.iter().filter_map(|receipt| receipt.value.as_ref()) {
        let mut pending = vec![(value, 1usize)];
        while let Some((value, depth)) = pending.pop() {
            visited += 1;
            if depth > 4 || visited > TOOL_ERROR_MESSAGE_BYTE_BUDGET {
                return false;
            }
            let children = match value {
                Value::Array(values) => values.len(),
                Value::Object(values) => values.len(),
                _ => 0,
            };
            if children > TOOL_ERROR_MESSAGE_BYTE_BUDGET.saturating_sub(visited + pending.len()) {
                return false;
            }
            match value {
                Value::Array(values) => {
                    pending.extend(values.iter().map(|value| (value, depth + 1)))
                }
                Value::Object(values) => {
                    pending.extend(values.values().map(|value| (value, depth + 1)))
                }
                _ => {}
            }
        }
    }
    true
}

fn failure_metadata_fits(metadata: &Value) -> bool {
    ToolFailure::with_metadata("", metadata.clone())
        .metadata_omitted()
        .is_none()
}

fn reduced_close_metadata(close: &tidepool_extract_cmd::CompilerCloseDiagnostic) -> Value {
    json!({
        "kind": close.kind, "resources_retired": close.resources_retired,
        "reason": close.reason.as_ref().map(|reason| json!({"kind": reason.category()})),
        "earlier_closes": close.earlier_closes, "earlier_unconfirmed": close.earlier_unconfirmed,
        "detailOmitted": true,
    })
}

fn native_occurrence_conflict(
    mut cause: &tidepool_toolchain::failclass::CompileFailureCause,
) -> Option<&tidepool_toolchain::artifact_inventory::NativeOccurrenceConflict> {
    use tidepool_toolchain::failclass::CompileFailureCause;
    while let CompileFailureCause::NativeDemandRefused { semantic, .. } = cause {
        cause = semantic;
    }
    match cause {
        CompileFailureCause::ArtifactInventory {
            failure: tidepool_toolchain::artifact_inventory::ArtifactInventoryFailure::NativeOccurrenceConflict { conflict }, ..
        } => Some(conflict),
        _ => None,
    }
}

fn failure_metadata_core(
    invocation: Option<&exomonad_actor::KernelInvocationFailure>,
    diagnostic: Option<&tidepool_toolchain::failclass::FailureEnvelope>,
    operation: Option<&OperationId>,
) -> Value {
    let mut core = json!({
        "publication": reduced_publication_metadata(invocation.and_then(|failure| failure.publication())),
        "operationOutcomes": operation_outcome_counts(invocation),
    });
    if let Some(diagnostic) = diagnostic {
        core["class"] = json!(diagnostic.class);
        core["phase"] = json!(diagnostic.phase);
        if let Some(cause) = &diagnostic.cause {
            if let Some(conflict) = native_occurrence_conflict(cause) {
                // Preserve the owner's bounded facts independently of arbitrary
                // semantic-wrapper depth. Full causal detail stays in the native result.
                core["cause"] = json!({"kind": cause.category(), "detailOmitted": true});
                core["nativeConflict"] = json!(conflict.compact_evidence());
                if let tidepool_toolchain::failclass::CompileFailureCause::NativeDemandRefused {
                    execution,
                    ..
                } = cause
                {
                    core["nativeDemandExecution"] = json!(execution);
                }
            } else {
                let detail = bounded_failure_metadata_with_budget(cause, 4096);
                core["cause"] = detail
                    .unwrap_or_else(|| json!({"kind": cause.category(), "detailOmitted": true}));
                if !failure_metadata_fits(&core) {
                    core["cause"] = json!({"kind": cause.category(), "detailOmitted": true});
                }
            }
        }
        if let Some(close) = &diagnostic.compiler_close {
            core["compilerClose"] = bounded_failure_metadata_with_budget(close, 1536)
                .unwrap_or_else(|| reduced_close_metadata(close));
        }
    }
    if let Some(cause) = invocation.and_then(|failure| failure.cancellation_cause()) {
        core["cancellationCause"] = json!(cause);
    }
    if invocation.is_some_and(|failure| failure.request_reply_refusal().is_some()) {
        core["requestReplyRefusalOmitted"] = json!(true);
    }
    // Test the assembled mandatory core, including the largest final markers.
    // Escaped strings and nested causes share the provider's byte/depth budget.
    add_failure_recovery(&mut core, None);
    core["itemsOmitted"] = json!(usize::MAX);
    core["applicationValuesOmitted"] = json!(true);
    if !failure_metadata_fits(&core) {
        if let Some(close) = diagnostic.and_then(|diagnostic| diagnostic.compiler_close.as_ref()) {
            core["compilerClose"] = reduced_close_metadata(close);
        }
    }
    if !failure_metadata_fits(&core) {
        if let Some(cause) = diagnostic.and_then(|diagnostic| diagnostic.cause.as_ref()) {
            core["cause"] = json!({"kind": cause.category(), "detailOmitted": true});
        }
    }
    core.as_object_mut().unwrap().remove("itemsOmitted");
    core.as_object_mut()
        .unwrap()
        .remove("applicationValuesOmitted");
    // Correlation strings are optional. They cannot evict cause or settlement facts.
    if let Some(operation) = operation {
        if let Some(value) = bounded_failure_metadata_with_budget(operation, 4096) {
            let mut with_operation = core.clone();
            with_operation["originalOperation"] = value;
            // Leave space for final omission markers even at the metadata boundary.
            with_operation["itemsOmitted"] = json!(usize::MAX);
            with_operation["applicationValuesOmitted"] = json!(true);
            if failure_metadata_fits(&with_operation) {
                with_operation
                    .as_object_mut()
                    .unwrap()
                    .remove("itemsOmitted");
                with_operation
                    .as_object_mut()
                    .unwrap()
                    .remove("applicationValuesOmitted");
                return with_operation;
            }
        }
        core["originalOperationOmitted"] = json!(true);
    }
    core
}

fn trace_failure_projection(core: &Value, operation: Option<&OperationId>) {
    let operation = operation.filter(|_| core.get("originalOperation").is_some());
    let run = operation.and_then(|operation| match &operation.origin {
        ConversationIdentity::Embedded { run, .. } => Some(run.as_str()),
        _ => None,
    });
    tracing::warn!(
        target: "tidepool::host_dynamic_tools",
        failure_schema = 1u64,
        observation_stage = "provider_failure_projection",
        request_id = operation.map(|operation| operation.request.0.as_str()),
        call_id = operation.map(|operation| operation.call.0.as_str()),
        run_id = run,
        failure_class = core["class"].as_str(),
        failure_phase = core["phase"].as_str(),
        cause_kind = core["cause"]["kind"].as_str(),
        native_conflict_site = core["nativeConflict"]["site"].as_str(),
        compiler_close_kind = core["compilerClose"]["kind"].as_str(),
        compiler_resources_retired = core["compilerClose"]["resources_retired"].as_bool(),
        compiler_close_reason = core["compilerClose"]["reason"]["kind"].as_str(),
        cancellation_cause = core["cancellationCause"].as_str(),
        "resident tool dispatch failed"
    );
}

fn provider_tool_error(error: ResidentToolError, operation: Option<&OperationId>) -> ProviderError {
    let diagnostic = match &error {
        ResidentToolError::Invocation(failure) => failure.failure_diagnostic(),
        _ => None,
    };
    let invocation = match &error {
        ResidentToolError::Invocation(failure) => Some(failure),
        _ => None,
    };
    let message = bounded_tool_error_message(&error, operation);
    // This core is preserved unchanged through every optional-detail reduction.
    let core = failure_metadata_core(invocation, diagnostic, operation);
    trace_failure_projection(&core, operation);
    let mut metadata = core.clone();
    if let Some(invocation) = invocation {
        add_request_reply_refusal(&mut metadata, invocation);
        if let Some(publication) = bounded_failure_metadata(&invocation.publication()) {
            metadata["publication"] = publication;
        }
        metadata["items"] = if receipt_values_fit_projection(invocation.receipts()) {
            bounded_failure_metadata(invocation.receipts()).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
    }
    let full = ToolFailure::with_metadata(message.clone(), metadata.clone());
    let failure = if full.metadata_omitted().is_none() && metadata["items"].is_array() {
        full
    } else {
        metadata = core.clone();
        metadata["items"] = json!(invocation
            .map(|failure| failure.receipts().iter().take(16).map(|item| json!({
                "index": item.index, "status": item.status,
                "terminalTransfer": item.terminal_transfer,
                "operations": item.operations.iter().take(16).map(|operation| json!({
                    "id": operation.id, "effect": exomonad_actor::bound_workbench_display(&operation.effect, 128),
                    "disposition": operation.disposition,
                })).collect::<Vec<_>>(),
                "operationsOmitted": item.operations.len().saturating_sub(16),
            })).collect::<Vec<_>>()).unwrap_or_default());
        metadata["itemsReduced"] = json!(true);
        metadata["applicationValuesOmitted"] = json!(true);
        metadata["itemsOmitted"] =
            json!(invocation.map_or(0, |failure| failure.receipts().len().saturating_sub(16)));
        let reduced = ToolFailure::with_metadata(message.clone(), metadata);
        if reduced.metadata_omitted().is_none() {
            reduced
        } else {
            let mut metadata = core;
            metadata["itemsOmitted"] =
                json!(invocation.map_or(0, |failure| failure.receipts().len()));
            metadata["applicationValuesOmitted"] = json!(true);
            ToolFailure::with_metadata(message, metadata)
        }
    };
    // A typed unit receipt or publication outcome is native evidence even when
    // execution produced no application value (for example after an effect).
    let failure = match (invocation.filter(|failure| !failure.receipts().is_empty() || failure.publication().is_some()), operation) {
        (Some(invocation), Some(operation)) => match super::embedded_policy::native_original(operation) {
            Ok(original) => failure.with_result_receipt(super::embedded_policy::encode_native_failure(
                json!({"items": invocation.receipts(), "publication": invocation.publication()}), original)),
            Err(_) => failure,
        },
        _ => failure,
    };
    ProviderError::Tool(failure)
}

/// Failure metadata is observation only; the native request owner already made
/// the admission decision. Keep omission explicit when operation identities
/// exceed the provider's bounded failure receipt.
fn add_request_reply_refusal(
    metadata: &mut Value,
    failure: &exomonad_actor::KernelInvocationFailure,
) {
    if let Some((request, refusal)) = failure.request_reply_refusal() {
        #[derive(serde::Serialize)]
        struct Receipt<'a> {
            request: exomonad_actor::RequestId,
            refusal: &'a exomonad_actor::RequestReplyAdmissionError,
        }
        match bounded_failure_metadata(&Receipt { request, refusal }) {
            Some(value) => {
                metadata["requestReplyRefusal"] = value;
                metadata
                    .as_object_mut()
                    .unwrap()
                    .remove("requestReplyRefusalOmitted");
            }
            None => metadata["requestReplyRefusalOmitted"] = json!(true),
        }
    }
}

fn workbench_publication_context(
    publication: &tidepool_runtime::session::WorkbenchPublicationOutcome,
) -> &'static str {
    use tidepool_runtime::session::WorkbenchPublicationOutcome;

    match publication {
        WorkbenchPublicationOutcome::NotPublished { .. }
        | WorkbenchPublicationOutcome::Rejected { .. } => {
            "This cell published no notebook bindings. Per-unit receipts describe private progress and effect outcomes. Completed external effects are not rolled back."
        }
        WorkbenchPublicationOutcome::Published { .. } => {
            "Notebook bindings were published; later failure does not undo publication."
        }
        WorkbenchPublicationOutcome::RecoveryRequired { .. } => {
            "No notebook bindings were activated in this run. The database commit outcome requires authenticated recovery before more work can be admitted. Completed external effects are not rolled back."
        }
    }
}

#[async_trait::async_trait]
impl Provider for EmbeddedDispatcher {
    fn has_after_turn(&self) -> bool {
        self.snapshot.after_turn_hook().is_some()
    }

    async fn after_turn(
        &self,
        turn: harness::hooks::CompletedTurn<'_>,
        cancellation: watch::Receiver<bool>,
    ) -> Result<(), ProviderError> {
        use exomonad_actor::AfterTurnOutcome;
        let Some(hook) = self.snapshot.after_turn_hook() else {
            return Ok(());
        };
        let started = std::time::Instant::now();
        let outcome = match super::embedded_reflect::completed_turn(&self.store, turn).await {
            Ok(input) => hook
                .run(input, cancellation)
                .await
                .map_err(|err| ProviderError::Tool(err.to_string().into()))?,
            Err(err) => {
                tracing::warn!(%err, request = %turn.request.0, "could not observe completed turn");
                AfterTurnOutcome::Failed
            }
        };
        let status = match outcome {
            AfterTurnOutcome::Succeeded => "succeeded",
            AfterTurnOutcome::Failed => "failed",
            AfterTurnOutcome::Superseded => "superseded",
            AfterTurnOutcome::Cancelled => "cancelled",
        };
        let decision = harness::store::Decision {
            hook: "after-turn".into(),
            event_refs: vec![],
            decision: json!(status),
            evidence: json!({"actor":self.identity.actor, "incarnation": self.identity.incarnation}),
            latency_ms: Some(started.elapsed().as_millis().min(u64::MAX as u128) as u64),
        };
        let request = turn.request.clone();
        let store = Arc::clone(&self.store);
        tidepool_runtime::spawn_blocking_in_span(move || {
            store.record_decision(Some(&request), &decision)
        })
        .await
        .map_err(|err| ProviderError::Tool(err.to_string().into()))?
        .map_err(|err| ProviderError::Tool(err.to_string().into()))?;
        Ok(())
    }

    async fn before_request(&self, plan: &RequestPlanView<'_>) -> BeforeRequestResult {
        let Some(notice) = &self.recovery_notice else {
            return BeforeRequestResult::default();
        };
        let Some(summary) = notice.pending_summary(&self.store).await else {
            return BeforeRequestResult::default();
        };
        BeforeRequestResult {
            decision: BeforeRequestDecision::Inject {
                item: harness::item::Item::user_text(recovery_message(summary, plan)),
                tools_allowed: None,
            },
            evidence: None,
        }
    }

    fn retained_model_outputs(&self) -> Option<harness::provider::RetainedModelOutputs<'_>> {
        Some(self.store.retained_model_outputs())
    }

    fn request_activation(&self) -> Option<harness::provider::RequestActivation> {
        self.snapshot.request_activation()
    }
    fn invocation_role(&self, name: &str) -> harness::provider::InvocationRole {
        self.snapshot.invocation_role(name)
    }

    fn request_instructions(&self) -> Option<&str> {
        self.snapshot.request_instructions()
    }

    fn holds_job_capacity(&self) -> bool {
        // The actor owns execution admission. Parked cells may await independent
        // model invocations that need this same scheduler's provider slots.
        false
    }

    fn tools(&self) -> Vec<Value> {
        self.snapshot.tools().to_vec()
    }

    fn cancellation_owner(&self) -> Option<Arc<dyn CancellationOwner>> {
        Some(Arc::new(EmbeddedCancellationOwner {
            identity: self.identity.clone(),
            snapshot: Arc::clone(&self.snapshot),
        }))
    }

    async fn complete_call(
        &self,
        name: &str,
        input: harness::item::ToolInput,
        context: CallContext,
    ) -> ProviderCompletion {
        let snapshot = match checked_context_snapshot(&context) {
            Ok(snapshot) => snapshot,
            Err(error) => return unavailable_context_completion(JobOutput::Completed(Err(error))),
        };
        let context_read_write =
            match if matches!(&input, harness::item::ToolInput::InvalidFunction { .. }) {
                Ok(false)
            } else {
                self.snapshot.context_read_write(name)
            } {
                Ok(admitted) => admitted,
                Err(error) => {
                    return unavailable_context_completion(JobOutput::Completed(Err(
                        provider_tool_error(error, context.operation.as_ref()).into_tool_failure(),
                    )));
                }
            };
        if context_read_write && snapshot.is_none() {
            return unavailable_context_completion(JobOutput::Completed(Err(
                "ContextReadWrite requires an exact synchronous context snapshot".into(),
            )));
        }
        let (dispatch, snapshot) = DispatchContext::split(context);
        let context = &dispatch.call;
        let binding = match snapshot.filter(|_| context_read_write) {
            Some(snapshot) => {
                let operation = context
                    .operation
                    .as_ref()
                    .expect("checked snapshot operation");
                let invocation = match self.context(operation) {
                    Ok(invocation) => invocation,
                    Err(error) => {
                        return unavailable_context_completion(JobOutput::Completed(Err(
                            error.into_tool_failure()
                        )));
                    }
                };
                let fixed = self.conversation_permission.clone();
                let model_permission = fixed.clone();
                let resolver: ModelResolver = Arc::new(move |model| {
                    let permission = model_permission
                        .as_ref()
                        .ok_or("actor has no conversation permission")?;
                    if model != permission.model().model() {
                        return Err("the actor conversation model is fixed".into());
                    }
                    Ok(model.value().to_owned())
                });
                let reasoning_permission = fixed.clone();
                let reasoning: ReasoningResolver = Arc::new(move |reasoning| {
                    let permission = reasoning_permission
                        .as_ref()
                        .ok_or("actor has no conversation permission")?;
                    if !permission.permits(permission.model(), *reasoning) {
                        return Err(
                            "reasoning effort is not permitted for this actor conversation".into(),
                        );
                    }
                    Ok(super::reasoning_effort(reasoning))
                });
                let observing_store = self.store.clone();
                let observing_identity = snapshot.operation.origin.clone();
                let initial_reasoning = self.initial_reasoning;
                let inference_selection: InferenceSelectionObserver = Arc::new(move || {
                    let permission = fixed
                        .as_ref()
                        .ok_or("actor has no conversation permission")?;
                    let model = permission.model().model();
                    let reasoning =
                        initial_reasoning.ok_or("actor has no admitted conversation effort")?;
                    if !permission.permits(permission.model(), reasoning) {
                        return Err(
                            "initial effort differs from the conversation permission".into()
                        );
                    }
                    let selected = observing_store
                        .effective_inference_selection(
                            &observing_identity,
                            model.value(),
                            super::reasoning_effort(&reasoning),
                        )
                        .map_err(|error| error.to_string())?;
                    let effort = super::reasoning_from_effort(model.backend(), selected.effort)?;
                    if selected.model != model.value()
                        || !permission.permits(permission.model(), effort)
                    {
                        return Err(
                            "retained inference differs from the actor conversation permission"
                                .into(),
                        );
                    }
                    Ok((model.clone(), effort))
                });
                let observed_initial_context =
                    match self.attachment.initial_context_wire_observation().await {
                        Ok(observation) => observation,
                        Err(error) => {
                            return unavailable_context_completion(JobOutput::Completed(Err(
                                provider_tool_error(
                                    ResidentToolError::Unavailable(format!(
                                        "initial context observation failed: {error}"
                                    )),
                                    context.operation.as_ref(),
                                )
                                .into_tool_failure(),
                            )));
                        }
                    };
                let initial_context = Arc::new(move || Ok(observed_initial_context.clone()));
                let binding = match EmbeddedContextBinding::new(
                    invocation,
                    snapshot,
                    resolver,
                    reasoning,
                    inference_selection,
                    initial_context,
                    self.store.clone(),
                ) {
                    Ok(binding) => binding,
                    Err(error) => {
                        return unavailable_context_completion(JobOutput::Completed(Err(
                            error.into()
                        )));
                    }
                };
                let binding = match self.snapshot.request_reply_activation() {
                    Some(activation) => match binding.with_request_reply(
                        activation,
                        context.invocations.clone(),
                        self.identity.clone(),
                    ) {
                        Ok(binding) => binding,
                        Err(error) => {
                            return unavailable_context_completion(JobOutput::Completed(Err(
                                error.into(),
                            )));
                        }
                    },
                    None => binding,
                };
                let binding = Arc::new(binding);
                if let Err(error) = context
                    .completion
                    .register(operation, binding.completion_source())
                {
                    return unavailable_context_completion(JobOutput::Completed(Err(error
                        .to_string()
                        .into())));
                }
                Some(binding)
            }
            None => None,
        };
        if binding.is_none() {
            // All native terminals retain their owner-issued format, including
            // cancellation which wins before the ordinary provider waiter.
            if let Some(operation) = context.operation.as_ref() {
                if let Err(error) = context
                    .completion
                    .register(operation, Arc::new(UneditedInvocationCompletion))
                {
                    return unavailable_context_completion(JobOutput::Completed(Err(error
                        .to_string()
                        .into())));
                }
            }
        }
        let arguments = match input {
            harness::item::ToolInput::Function(arguments) => ToolArguments::Structured(arguments),
            harness::item::ToolInput::Custom(_) => {
                return unavailable_context_completion(JobOutput::Completed(Err(
                    "Exomonad tools require function calls".into(),
                )));
            }
            harness::item::ToolInput::InvalidFunction { arguments, .. } => {
                ToolArguments::InvalidFunction(arguments)
            }
        };
        let authority = binding
            .as_ref()
            .map(|binding| binding.clone() as Arc<dyn exomonad_actor::HostedContextBinding>);
        let cancellation = context.cancel.clone();
        let cancellation_intent = context.cancellation_intent.clone();
        let cancellation_handle = context.handle.clone();
        let operation = context.operation.clone();
        let result = self
            .dispatch(name, arguments, dispatch, authority)
            .await
            .map_err(ProviderError::into_tool_failure);
        let invocation = operation.as_ref().map(|operation| self.context(operation));
        let retained_terminal = invocation
            .as_ref()
            .and_then(|invocation| invocation.as_ref().ok())
            .and_then(|invocation| self.snapshot.retained_operation(invocation.clone()).ok())
            .map(|owner| owner.terminal());
        // Native retirement can win before scheduler cancellation is signalled.
        // Its immutable CellExit, rather than notification timing, determines
        // cancellation, publication and unconfirmed cleanup.
        let terminal = match retained_terminal {
            Some(exomonad_actor::HostedOperationTerminal::Settled(terminal)) => Some(Ok(terminal)),
            _ if cancellation.is_cancelled() => Some(match invocation.as_ref() {
                Some(Ok(invocation)) => {
                    let intent = operation
                        .as_ref()
                        .and_then(|operation| {
                            cancellation_intent.as_ref().and_then(|observation| {
                                observation.observed_for(operation, &cancellation_handle)
                            })
                        })
                        .unwrap_or(harness::provider::CancellationCause::Unknown);
                    self.snapshot
                        .cancel(
                            invocation.clone(),
                            EmbeddedCancellationOwner::native_cause(intent),
                        )
                        .await
                }
                Some(Err(error)) => Err(ResidentToolError::Unavailable(error.to_string())),
                None => Err(ResidentToolError::Unavailable(
                    "native cancellation requires an exact operation".into(),
                )),
            }),
            _ => None,
        };
        let output = if let Some(terminal) = terminal {
            if matches!(
                &terminal,
                Ok(WorkbenchCancellationOutcome::Cancelled { .. })
            ) {
                let finalized = match invocation.as_ref() {
                    Some(Ok(invocation)) => self.snapshot.abort_operation(invocation.clone()).await,
                    _ => Err(ResidentToolError::Unavailable(
                        "cancelled operation lacks original finalization authority".into(),
                    )),
                };
                if let Err(error) = finalized {
                    return unavailable_context_completion(JobOutput::CancellationUnconfirmed(
                        retain_unconfirmed_receipt(
                            bounded_tool_error_message(&error, operation.as_ref()),
                            result,
                        ),
                    ));
                }
            }
            native_terminal_output(result, terminal, operation.as_ref())
        } else {
            JobOutput::Completed(result)
        };
        if let Some(binding) = binding {
            return binding
                .completion_source()
                .completion(output.clone())
                .unwrap_or_else(|| unavailable_context_completion(output));
        }
        UneditedInvocationCompletion::project(output)
    }

    async fn call(&self, _: &str, _: Value) -> Result<Value, ProviderError> {
        Err(ProviderError::Tool(
            "embedded dispatch requires an exact operation".into(),
        ))
    }

    async fn call_with_context(
        &self,
        name: &str,
        arguments: Value,
        context: CallContext,
    ) -> Result<Value, ProviderError> {
        let (dispatch, _) = DispatchContext::split(context);
        self.dispatch(name, ToolArguments::Structured(arguments), dispatch, None)
            .await
    }
}

fn checked_context_snapshot(
    context: &CallContext,
) -> Result<Option<&harness::context::ContextSnapshot>, ToolFailure> {
    let Some(snapshot) = context.context.as_ref() else {
        return Ok(None);
    };
    let operation = context
        .operation
        .as_ref()
        .ok_or_else(|| ToolFailure::from("context dispatch requires an exact operation"))?;
    if &snapshot.operation != operation {
        return Err("context snapshot belongs to another operation".into());
    }
    Ok(Some(snapshot))
}

pub(super) fn native_output_format(output: &JobOutput) -> harness::provider::OutputFormat {
    use harness::provider::OutputFormat;
    match output {
        JobOutput::Completed(Ok(_)) | JobOutput::CancelledWithReceipt(Ok(_)) => {
            OutputFormat::NativeReceiptV1
        }
        JobOutput::Completed(Err(failure))
        | JobOutput::CancelledWithReceipt(Err(failure))
        | JobOutput::CancellationUnconfirmed(failure)
            if failure.result_receipt().is_some() =>
        {
            OutputFormat::NativeReceiptV1
        }
        _ => OutputFormat::LegacyOpaque,
    }
}

struct UneditedInvocationCompletion;

impl UneditedInvocationCompletion {
    fn project(output: JobOutput) -> ProviderCompletion {
        ProviderCompletion {
            output_format: native_output_format(&output),
            activation_terminal: None,
            full_success: matches!(&output, JobOutput::Completed(Ok(_))),
            output,
            context: harness::provider::ContextDisposition::Unedited,
        }
    }
}

impl InvocationCompletionSource for UneditedInvocationCompletion {
    fn completion(&self, output: JobOutput) -> Option<ProviderCompletion> {
        Some(Self::project(output))
    }
}

impl EmbeddedCancellationOwner {
    fn native_cause(
        cause: harness::provider::CancellationCause,
    ) -> exomonad_actor::WorkbenchCancellationCause {
        match cause {
            harness::provider::CancellationCause::DeliveredInput => {
                exomonad_actor::WorkbenchCancellationCause::DeliveredInput
            }
            harness::provider::CancellationCause::ProviderFailureCleanup => {
                exomonad_actor::WorkbenchCancellationCause::ProviderFailureCleanup
            }
            harness::provider::CancellationCause::RoundFailureCleanup => {
                exomonad_actor::WorkbenchCancellationCause::RoundFailureCleanup
            }
            harness::provider::CancellationCause::ExplicitCancellation => {
                exomonad_actor::WorkbenchCancellationCause::ExplicitCancellation
            }
            harness::provider::CancellationCause::Retirement => {
                exomonad_actor::WorkbenchCancellationCause::Retirement
            }
            harness::provider::CancellationCause::Unknown => {
                exomonad_actor::WorkbenchCancellationCause::Unknown
            }
        }
    }
}

#[async_trait::async_trait]
impl CancellationOwner for EmbeddedCancellationOwner {
    fn observe_operation(
        &self,
        operation: &OperationId,
        _handle: &JobHandle,
    ) -> harness::operation_observation::NativeOperationObservation {
        use harness::operation_observation::{
            NativeOperationExecution as Execution, NativeOperationObservation,
            OperationFinalization as Finalization,
        };
        let owner = embedded_invocation_context(&self.identity, operation)
            .ok()
            .and_then(|context| self.snapshot.retained_operation(context).ok());
        let Some(owner) = owner else {
            return NativeOperationObservation {
                execution: Execution::Unavailable,
                finalization: Finalization::Unknown,
            };
        };
        let execution = match owner.terminal() {
            exomonad_actor::HostedOperationTerminal::Pending => Execution::Pending,
            exomonad_actor::HostedOperationTerminal::Settled(
                WorkbenchCancellationOutcome::Unconfirmed { .. }
                | WorkbenchCancellationOutcome::UnknownEvaluation { .. },
            ) => Execution::Unconfirmed,
            exomonad_actor::HostedOperationTerminal::Settled(_) => Execution::Terminal,
        };
        use exomonad_actor::{HostedOperationFinalization, ProviderFinalizationKind};
        let finalization = match owner.finalization() {
            HostedOperationFinalization::Pending => Finalization::Pending,
            HostedOperationFinalization::Settled(Err(_)) => Finalization::Unconfirmed,
            HostedOperationFinalization::Settled(Ok(kind)) => match kind {
                ProviderFinalizationKind::Completed => Finalization::Completed,
                ProviderFinalizationKind::Aborted => Finalization::Aborted,
                ProviderFinalizationKind::RetirementAborted => Finalization::RetirementAborted,
                ProviderFinalizationKind::NotAdmitted => Finalization::NotAdmitted,
            },
        };
        NativeOperationObservation {
            execution,
            finalization,
        }
    }

    fn cancellation_wait(&self) -> harness::provider::CancellationWait {
        // The exact native operation retains its execution and cleanup owner.
        // Cancellation joins that terminal; actor loss settles the observation
        // as unconfirmed, including original provider-boundary finalization.
        harness::provider::CancellationWait::OwnerSettlement
    }

    async fn cancel(
        &self,
        operation: &OperationId,
        _handle: &JobHandle,
        cause: harness::provider::CancellationCause,
    ) -> CancellationAcknowledgment {
        let context = match embedded_invocation_context(&self.identity, operation) {
            Ok(context) => context,
            Err(error) => return CancellationAcknowledgment::Unconfirmed(error.to_string().into()),
        };
        let cause = Self::native_cause(cause);
        match self.snapshot.cancel(context.clone(), cause).await {
            Ok(WorkbenchCancellationOutcome::Cancelled { reply, .. }) => {
                match self.snapshot.abort_operation(context).await {
                    Ok(()) => CancellationAcknowledgment::StoppedWithReceipt(
                        workbench_reply_receipt(reply, Some(operation)),
                    ),
                    Err(error) => {
                        CancellationAcknowledgment::Unconfirmed(retain_unconfirmed_receipt(
                            bounded_tool_error_message(&error, Some(operation)),
                            workbench_reply_receipt(reply, Some(operation)),
                        ))
                    }
                }
            }
            Ok(
                WorkbenchCancellationOutcome::Expired { reply, .. }
                | WorkbenchCancellationOutcome::PublicationSettled { reply, .. },
            ) => CancellationAcknowledgment::Completed(workbench_reply_receipt(
                reply,
                Some(operation),
            )),
            Ok(outcome) => {
                let failure = match self.snapshot.retained_operation(context) {
                    Ok(owner) => match owner.reply() {
                        Some(reply) => retain_unconfirmed_receipt(
                            format!("{outcome:?}"),
                            workbench_reply_receipt(reply, Some(operation)),
                        ),
                        None => format!("{outcome:?}").into(),
                    },
                    Err(error) => bounded_tool_error_message(&error, Some(operation)).into(),
                };
                CancellationAcknowledgment::Unconfirmed(failure)
            }
            Err(error) => CancellationAcknowledgment::Unconfirmed(
                bounded_tool_error_message(&error, Some(operation)).into(),
            ),
        }
    }
}

fn unavailable_context_completion(output: JobOutput) -> ProviderCompletion {
    ProviderCompletion {
        output_format: native_output_format(&output),
        activation_terminal: None,
        output,
        full_success: false,
        context: harness::provider::ContextDisposition::Unavailable,
    }
}

fn workbench_reply_receipt(
    reply: exomonad_actor::KernelWorkbenchReply,
    operation: Option<&OperationId>,
) -> Result<Value, ToolFailure> {
    reply
        .map_err(ResidentToolError::Invocation)
        .and_then(|response| match operation {
            Some(operation) => super::embedded_policy::native_original(operation)
                .map_err(ResidentToolError::Unavailable)
                .and_then(|original| {
                    super::embedded_policy::encode_native_result(
                        exomonad_actor::ResidentToolResponse::Workbench(response),
                        original,
                    )
                    .map_err(ResidentToolError::Encoding)
                }),
            None => serde_json::to_value(response).map_err(ResidentToolError::Encoding),
        })
        .map_err(|error| provider_tool_error(error, operation))
        .map_err(ProviderError::into_tool_failure)
}

pub(super) fn retain_unconfirmed_receipt(
    message: String,
    receipt: Result<Value, ToolFailure>,
) -> ToolFailure {
    match receipt {
        Ok(value) => ToolFailure::from(message).with_result_receipt(value),
        Err(failure) => failure,
    }
}

fn native_terminal_output(
    result: Result<Value, ToolFailure>,
    terminal: Result<WorkbenchCancellationOutcome, ResidentToolError>,
    operation: Option<&OperationId>,
) -> JobOutput {
    match terminal {
        Ok(WorkbenchCancellationOutcome::Cancelled { reply, .. }) => {
            JobOutput::CancelledWithReceipt(workbench_reply_receipt(reply, operation))
        }
        Ok(
            WorkbenchCancellationOutcome::Expired { .. }
            | WorkbenchCancellationOutcome::PublicationSettled { .. }
            | WorkbenchCancellationOutcome::NotSleeping { .. },
        ) => JobOutput::Completed(result),
        Ok(outcome) => JobOutput::CancellationUnconfirmed(retain_unconfirmed_receipt(
            format!("{outcome:?}"),
            result,
        )),
        Err(error) => {
            let failure = provider_tool_error(error, operation).into_tool_failure();
            JobOutput::CancellationUnconfirmed(match result {
                Ok(value) => failure.with_result_receipt(value),
                Err(original) => original,
            })
        }
    }
}

#[cfg(test)]
#[path = "embedded_cancel_receipt_tests.rs"]
mod cancellation_receipt_tests;

#[cfg(test)]
#[path = "embedded_failure_projection_tests.rs"]
mod failure_projection_tests;

#[cfg(test)]
mod round_control_tests {
    use super::*;

    #[test]
    fn admission_mapping_preserves_temporary_and_generic_refusals() {
        let actor = ActorRef {
            id: exomonad_actor::ActorId(7),
            incarnation: exomonad_actor::Incarnation(2),
        };
        for error in [
            KernelCallFailure::MailboxClosed(actor),
            KernelCallFailure::TargetExited(actor),
        ] {
            assert!(matches!(
                embedded_admission_error(error),
                EmbeddedError::AdmissionClosed
            ));
        }
        for error in [
            KernelCallFailure::RetirementPending(actor),
            KernelCallFailure::TargetUnavailable(actor),
            KernelCallFailure::Handler {
                actor,
                detail: "host request admission closed".into(),
                diagnostic: None,
            },
        ] {
            assert!(matches!(
                embedded_admission_error(error),
                EmbeddedError::Host(_)
            ));
        }
    }

    fn readonly_snapshot() -> harness::context::ContextSnapshot {
        use harness::{
            item::Item,
            model::{CallId, RequestId},
            store::Usage,
        };
        let store = Store::memory().unwrap();
        let head = RequestId("root".into());
        store.write_request(&head, None, "/root", &[
            Item(json!({"type":"message", "role":"user", "content":"checkpoint prefix"})),
            Item(json!({"type":"custom_tool_call", "call_id":"call", "name":"notebook", "input":"display True"})),
        ], Usage::default()).unwrap();
        let operation = store.claim(&CallId("call".into()), &head).unwrap();
        store.begin_context(&operation, &head).unwrap()
    }

    #[test]
    fn readonly_checkpoint_snapshot_requires_its_exact_operation() {
        let snapshot = readonly_snapshot();
        let operation = snapshot.operation.clone();
        let (mut context, _) = CallContext::detached_for_test(
            JobHandle("probe".into()),
            operation.call.clone(),
            operation.origin.actor().clone(),
        );
        assert!(checked_context_snapshot(&context).unwrap().is_none());
        context.context = Some(snapshot);
        assert!(checked_context_snapshot(&context).is_err());
        context.operation = Some(operation.clone());
        assert!(std::ptr::eq(
            checked_context_snapshot(&context).unwrap().unwrap(),
            context.context.as_ref().unwrap()
        ));
        context.operation.as_mut().unwrap().request.0 = "foreign-request".into();
        assert!(checked_context_snapshot(&context).is_err());
        context.operation = Some(operation.clone());
        context.operation.as_mut().unwrap().call.0 = "foreign-call".into();
        assert!(checked_context_snapshot(&context).is_err());

        context.operation = Some(operation);
        let snapshot = checked_context_snapshot(&context).unwrap().unwrap();
        let head = snapshot.head.clone();
        let prefix = &snapshot.document.blocks;
        assert!(!prefix.is_empty());
        let allocation = prefix.as_ptr();
        let (dispatch, lease) = DispatchContext::split(context);
        assert_eq!(dispatch.head, Some(head));
        assert!(dispatch.call.context.is_none());
        assert_eq!(lease.unwrap().document.blocks.as_ptr(), allocation);
    }

    #[test]
    fn unedited_invocation_completion_preserves_terminal_categories() {
        let outputs = [
            JobOutput::Completed(Ok(json!({"value":42}))),
            JobOutput::Completed(Err("failed".into())),
            JobOutput::Cancelled,
            JobOutput::CancelledWithReceipt(Ok(json!({"cancelled":true}))),
            JobOutput::CancelledWithReceipt(Err("abort failed".into())),
            JobOutput::Interrupted,
            JobOutput::CancellationUnconfirmed("owner unavailable".into()),
        ];
        for output in outputs {
            let normal = UneditedInvocationCompletion::project(output.clone());
            let raced = UneditedInvocationCompletion
                .completion(output.clone())
                .unwrap();
            assert_eq!(normal.output, output);
            assert_eq!(raced.output, output);
            assert_eq!(
                normal.full_success,
                matches!(output, JobOutput::Completed(Ok(_)))
            );
            assert_eq!(raced.full_success, normal.full_success);
            assert_eq!(
                normal.context,
                harness::provider::ContextDisposition::Unedited
            );
            assert_eq!(raced.context, normal.context);
        }
    }

    #[tokio::test]
    async fn readonly_sync_completion_survives_native_terminal_before_provider_waiter() {
        struct Probe {
            started: tokio::sync::Notify,
            release: tokio::sync::Notify,
            operation: OperationId,
        }
        #[async_trait::async_trait]
        impl Provider for Probe {
            fn tools(&self) -> Vec<Value> {
                Vec::new()
            }
            fn cancellation_owner(&self) -> Option<Arc<dyn CancellationOwner>> {
                Some(Arc::new(NativeCompleted(self.operation.clone())))
            }
            async fn call(&self, _: &str, _: Value) -> Result<Value, ProviderError> {
                unreachable!("the scheduler supplies an exact call context")
            }
            async fn complete_call(
                &self,
                _: &str,
                _: harness::item::ToolInput,
                context: CallContext,
            ) -> ProviderCompletion {
                let snapshot = checked_context_snapshot(&context).unwrap().unwrap();
                let mut foreign = snapshot.operation.clone();
                foreign.call.0 = "foreign".into();
                assert_eq!(
                    context
                        .completion
                        .register(&foreign, Arc::new(UneditedInvocationCompletion)),
                    Err(harness::provider::CompletionRegistrationError::ForeignOperation)
                );
                context
                    .completion
                    .register(&snapshot.operation, Arc::new(UneditedInvocationCompletion))
                    .unwrap();
                assert_eq!(
                    context
                        .completion
                        .register(&snapshot.operation, Arc::new(UneditedInvocationCompletion)),
                    Err(harness::provider::CompletionRegistrationError::AlreadyRegistered)
                );
                self.started.notify_one();
                self.release.notified().await;
                UneditedInvocationCompletion::project(JobOutput::Completed(Ok(
                    json!({"native":42}),
                )))
            }
        }
        struct NativeCompleted(OperationId);
        #[async_trait::async_trait]
        impl CancellationOwner for NativeCompleted {
            async fn cancel(
                &self,
                operation: &OperationId,
                _: &JobHandle,
                _cause: harness::provider::CancellationCause,
            ) -> CancellationAcknowledgment {
                assert_eq!(operation, &self.0);
                CancellationAcknowledgment::Completed(Ok(json!({"native":42})))
            }
        }
        let snapshot = readonly_snapshot();
        let operation = snapshot.operation.clone();
        let provider = Arc::new(Probe {
            started: Default::default(),
            release: Default::default(),
            operation: operation.clone(),
        });
        let scheduler = JobScheduler::new(1).unwrap();
        scheduler
            .queue_operation(
                provider.clone(),
                operation.clone(),
                operation.origin.actor().clone(),
                Some(operation.request.clone()),
                "notebook".into(),
                harness::item::ToolInput::Custom("display True".into()),
            )
            .await
            .unwrap();
        scheduler
            .release_operation(&operation, Some(snapshot))
            .await
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            provider.started.notified(),
        )
        .await
        .unwrap();
        let settlement = scheduler.cancel(&operation).await.unwrap().unwrap();
        assert_eq!(
            settlement.output,
            JobOutput::Completed(Ok(json!({"native":42})))
        );
        let completion = scheduler
            .invocation_completion(&operation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(completion.output, settlement.output);
        assert!(completion.full_success);
        assert_eq!(
            completion.context,
            harness::provider::ContextDisposition::Unedited
        );
        provider.release.notify_one();
    }

    #[test]
    fn missing_context_terminal_metadata_refuses_publication() {
        let output = JobOutput::Completed(Ok(json!({"exact": "receipt"})));
        let completion = unavailable_context_completion(output.clone());
        assert_eq!(completion.output, output);
        assert!(!completion.full_success);
        assert_eq!(
            completion.context,
            harness::provider::ContextDisposition::Unavailable
        );
    }

    #[test]
    fn native_cancelled_owner_preserves_value_free_and_value_bearing_failure_formats() {
        use harness::model::{CallId, RequestId};
        use harness::provider::OutputFormat;
        use tidepool_runtime::session::{
            WorkbenchItemReceipt, WorkbenchItemStatus, WorkbenchNotPublishedReason,
            WorkbenchPublicationOutcome,
        };
        let operation = OperationId {
            origin: ConversationIdentity::Embedded {
                run: "cancel-format".into(),
                actor: AgentPath("/root".into()),
                incarnation: "1".into(),
            },
            request: RequestId("original-request".into()),
            call: CallId("original-call".into()),
        };
        for (value, expected_format) in [
            (None, OutputFormat::LegacyOpaque),
            (Some(json!(42)), OutputFormat::NativeReceiptV1),
        ] {
            let value_bearing = value.is_some();
            let output = native_terminal_output(
                Err("ordinary waiter error".into()),
                Ok(WorkbenchCancellationOutcome::Cancelled {
                    execution: tidepool_runtime::session::WorkbenchExecutionId::from_digest(
                        [6; 16],
                    ),
                    reply: Err(exomonad_actor::KernelInvocationFailure::Workbench(
                        exomonad_actor::KernelWorkbenchFailure {
                            execution_failure_kind: None,
                            actor: ActorRef::first(exomonad_actor::ActorId(1)),
                            receipts: vec![WorkbenchItemReceipt {
                                after_tool: None,
                                presentation: None,
                                index: 0,
                                kind: None,
                                span: None,
                                source_items: Vec::new(),
                                status: WorkbenchItemStatus::Committed,
                                output: "private prefix".into(),
                                value,
                                diagnostics: Vec::new(),
                                failure_layer: None,
                                warnings: Vec::new(),
                                installed_bindings: Vec::new(),
                                operations: Vec::new(),
                                terminal_transfer: None,
                            }],
                            point: tidepool_runtime::session::WorkbenchFailurePoint::InputUnit {
                                index: 1,
                            },
                            publication: Some(WorkbenchPublicationOutcome::NotPublished {
                                reason: WorkbenchNotPublishedReason::Cancelled,
                            }),
                            total: 2,
                            detail: "native abort with retained prefix".into(),
                            diagnostic: None,
                        },
                    )),
                }),
                Some(&operation),
            );
            let JobOutput::CancelledWithReceipt(Err(failure)) = &output else {
                panic!("{output:?}");
            };
            let metadata = failure.metadata().unwrap();
            assert_eq!(
                metadata["originalOperation"],
                serde_json::to_value(&operation).unwrap()
            );
            assert_eq!(
                metadata["publication"],
                json!({"status":"notPublished","reason":"cancelled"})
            );
            assert_eq!(failure.result_receipt().is_some(), value_bearing);
            assert_eq!(native_output_format(&output), expected_format);
            if let Some(receipt) = failure.result_receipt() {
                assert_eq!(
                    receipt["nativeResult"]["operation"],
                    serde_json::to_value(
                        super::super::embedded_policy::native_original(&operation).unwrap()
                    )
                    .unwrap()
                );
                assert_eq!(
                    receipt["nativeResult"]["body"]["items"][0]["value"],
                    json!(42)
                );
            }
        }
    }

    #[test]
    fn native_completed_owner_preserves_the_original_waiter_result() {
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([7; 16]);
        let reply = Ok(tidepool_runtime::session::WorkbenchResponse {
            publication: None,
            status: tidepool_runtime::session::WorkbenchRunStatus::Completed,
            summary: None,
            items: Vec::new(),
            next_index: 1,
            total: 1,
        });
        for terminal in [
            WorkbenchCancellationOutcome::Expired {
                execution: execution.clone(),
                reply: reply.clone(),
            },
            WorkbenchCancellationOutcome::PublicationSettled { execution, reply },
        ] {
            let result = Ok(json!({"exact": "native return"}));
            assert_eq!(
                native_terminal_output(result.clone(), Ok(terminal), None),
                JobOutput::Completed(result)
            );
        }
    }

    #[test]
    fn embedded_tool_failure_preserves_classification_without_rendering_receipt_outputs() {
        for (output, reduced) in [
            ("private unit output".to_owned(), false),
            ("large retained command output".repeat(1024), true),
        ] {
            let diagnostic = tidepool_toolchain::failclass::classify_compile(
                &tidepool_toolchain::CompileError::ExtractFailed("retained owner missing".into()),
            );
            let error = ResidentToolError::Invocation(
                exomonad_actor::KernelInvocationFailure::Workbench(
                    exomonad_actor::KernelWorkbenchFailure {
                        execution_failure_kind: None,
                        actor: ActorRef::first(exomonad_actor::ActorId(7)),
                        receipts: vec![tidepool_runtime::session::WorkbenchItemReceipt {
                            after_tool: None,
                            presentation: None,
                            index: 0,
                            kind: None,
                            span: None,
                            source_items: Vec::new(),
                            status: tidepool_runtime::session::WorkbenchItemStatus::Committed,
                            output,
                            value: None,
                            diagnostics: Vec::new(),
                            failure_layer: None,
                            warnings: Vec::new(),
                            installed_bindings: vec!["privateValue".into()],
                            operations: vec![tidepool_runtime::session::WorkbenchOperationReceipt {
                                id: tidepool_runtime::session::WorkbenchOperationId {
                                    execution: tidepool_runtime::session::WorkbenchExecutionId::from_digest(
                                        [7; 16],
                                    ),
                                    input_unit_index: 0,
                                    effect_ordinal: 0,
                                },
                                effect: "record_send".into(),
                                disposition: tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
                                display: None,
                                display_publication: None,
                            }],
                            terminal_transfer: None,
                        }],
                        point: tidepool_runtime::session::WorkbenchFailurePoint::InputUnit {
                            index: 0,
                        },
                        publication: Some(
                            tidepool_runtime::session::WorkbenchPublicationOutcome::NotPublished {
                                reason:
                                    tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
                            },
                        ),
                        total: 1,
                        detail: "retained owner missing".into(),
                        diagnostic: Some(diagnostic),
                    },
                ),
            );
            let failure = provider_tool_error(error, None).into_tool_failure();
            assert!(failure.message().contains("retained owner missing"));
            assert!(!failure.message().contains("private unit output"));
            assert!(!failure.message().contains("large retained command output"));
            assert!(failure.message().len() <= TOOL_ERROR_MESSAGE_BYTE_BUDGET);
            assert!(failure.message().contains("receipt output omitted"));
            let metadata = failure.metadata().unwrap();
            assert_eq!(metadata["publication"]["status"], "notPublished");
            assert_eq!(metadata["publication"]["reason"], "failed");
            assert_eq!(metadata["items"][0]["status"], "committed");
            assert_eq!(
                metadata["items"][0]["operations"][0]["disposition"],
                "committed"
            );
            if reduced {
                assert_eq!(metadata["itemsReduced"], true);
            } else {
                assert!(metadata.get("itemsReduced").is_none());
                assert_eq!(metadata["items"][0]["installedBindings"][0], "privateValue");
            }
            assert_eq!(metadata["class"], "version-skew");
            assert_eq!(metadata["phase"], "compile");
            assert_eq!(metadata["cause"]["kind"], "extractor_contract");
        }
    }

    #[test]
    fn delayed_interrupt_never_targets_a_successor_round() {
        let control = Arc::new(EmbeddedRoundControl::default());
        let absent = EmbeddedRoundId(uuid::Uuid::new_v4());
        assert!(control.interrupt(absent).is_err());
        assert_eq!(control.active_round(), None);

        let first = control.begin().expect("first round");
        let first_id = control.active_round().expect("active first round");
        let first_receiver = first.cancellation();
        let old_handle = first.handle.clone();
        assert!(control.begin().is_err());
        control.interrupt(first_id).expect("interrupt first round");
        assert!(*first_receiver.borrow());
        drop(first);
        assert!(control.interrupt(first_id).is_err());

        let second = control.begin().expect("second round");
        let second_id = control.active_round().expect("active second round");
        assert_ne!(first_id, second_id);
        let second_receiver = second.cancellation();
        assert!(control.interrupt(first_id).is_err());
        old_handle.cancel();
        assert!(
            !*second_receiver.borrow(),
            "a delayed interrupt or old handle must not cancel its successor"
        );
        control
            .interrupt(second_id)
            .expect("interrupt second round");
        assert!(*second_receiver.borrow());
        drop(second);
        assert_eq!(control.active_round(), None);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reply_refusal_metadata_retains_exact_pending_identities_and_explicit_omission() {
        use exomonad_actor::{
            HostedInvocationState, HostedPendingInvocation, KernelInvocationFailure,
            RequestReplyAdmissionError,
        };
        let pending = [
            HostedInvocationState::Queued,
            HostedInvocationState::Running,
            HostedInvocationState::Unconfirmed,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, state)| HostedPendingInvocation {
            invocation: ToolInvocationContext::original(exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::Embedded {
                    run: "run".into(),
                    actor: "/child".into(),
                    incarnation: "epoch".into(),
                },
                request_id: "provider-request".into(),
                call_id: format!("domain-{index}"),
            }),
            name: format!("work-{index}"),
            state,
        })
        .collect::<Vec<_>>();
        let make_error = |pending| {
            ResidentToolError::Invocation(KernelInvocationFailure::RequestReplyRefused {
                request: exomonad_actor::RequestId(17),
                refusal: RequestReplyAdmissionError::Pending(pending),
                source: Box::new(KernelInvocationFailure::Rejected {
                    actor: ActorRef::first(exomonad_actor::ActorId(7)),
                    detail: "reply refused".into(),
                    receipts: vec![],
                    diagnostic: None,
                }),
            })
        };
        let failure = provider_tool_error(make_error(pending.clone()), None).into_tool_failure();
        let metadata = failure.metadata().expect("bounded typed refusal");
        assert!(failure.metadata_omitted().is_none());
        assert_eq!(metadata["requestReplyRefusal"]["request"], 17);
        let refusal: RequestReplyAdmissionError =
            serde_json::from_value(metadata["requestReplyRefusal"]["refusal"].clone()).unwrap();
        assert_eq!(
            refusal,
            RequestReplyAdmissionError::Pending(pending.clone())
        );
        assert!(metadata.get("requestReplyRefusalOmitted").is_none());
        let mut oversized = pending;
        oversized[0].name = "large".repeat(20_000);
        let failure = provider_tool_error(make_error(oversized), None).into_tool_failure();
        let metadata = failure.metadata().expect("explicit omission fits");
        assert_eq!(metadata["requestReplyRefusalOmitted"], true);
        assert!(metadata.get("requestReplyRefusal").is_none());
    }

    #[test]
    fn surface_version_tracks_generation_even_when_sequence_and_actor_are_unchanged() {
        let identity = harness::embedding::HostIdentity {
            run: "run".into(),
            actor: harness::model::AgentPath("/root".into()),
            incarnation: "one".into(),
        };
        let first = tidepool_runtime::session::NotebookGenerationId::INITIAL;
        let second = serde_json::from_value(serde_json::json!(2)).unwrap();
        assert_ne!(
            super::request_surface_version(&identity, Some(first), 1),
            super::request_surface_version(&identity, Some(second), 1)
        );
    }

    use super::*;
    use crate::actor_host::hosted_test_context::HostedTestRuntime;
    use crate::actor_host::test_campaign::TestCampaign;
    use async_trait::async_trait;
    use futures_util::StreamExt;
    use harness::{
        embedding::InputObservation,
        engine::ResponsesTransport,
        item::Item,
        transport::{ResponsesRequest, ResponsesTurn, TransportError},
    };
    use std::{sync::Mutex, time::Duration};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    // These semantic checks include cold whole-cell compilation in a debug
    // worker. Keep that budget bounded, while leaving provider and cleanup
    // waits short because they do not include native compilation.
    const COLD_NATIVE_CELL_SETTLEMENT_BUDGET: Duration = Duration::from_secs(300);

    #[test]
    fn m1_only_accepts_fresh_root_and_rejects_inherited_or_child_attachments() {
        let root = exomonad_actor::ActorRef::first(exomonad_actor::ActorId(1));
        let child = exomonad_actor::ActorRef::first(exomonad_actor::ActorId(2));
        assert_eq!(
            crate::actor_host::embedded_root_attachment_error(root, true, false, None),
            None
        );
        assert!(
            crate::actor_host::embedded_root_attachment_error(root, true, true, None)
                .unwrap()
                .contains("checkpoint")
        );
        assert!(
            crate::actor_host::embedded_root_attachment_error(root, true, false, Some(child))
                .unwrap()
                .contains("inherited claims")
        );
        assert!(
            crate::actor_host::embedded_root_attachment_error(child, false, false, None)
                .unwrap()
                .contains("explicit fresh-launch")
        );
    }

    #[test]
    fn inherited_hosted_operation_requires_exact_admitted_parent_and_call() {
        let issuer = ActorRef::first(exomonad_actor::ActorId(1));
        let other = ActorRef::first(exomonad_actor::ActorId(2));
        let parent = AgentPath("/root".into());
        let operation = OperationId {
            origin: ConversationIdentity::Embedded {
                run: "run".into(),
                actor: parent.clone(),
                incarnation: "1".into(),
            },
            request: harness::model::RequestId("request".into()),
            call: harness::model::CallId("call".into()),
        };
        let original = exomonad_tool::OriginalOperation {
            origin: exomonad_tool::ConversationOrigin::Embedded {
                run: "run".into(),
                actor: parent.0.clone(),
                incarnation: "1".into(),
            },
            request_id: "request".into(),
            call_id: "call".into(),
        };
        let boundary = exomonad_actor::ContextCheckpointBoundary::Hosted(original.clone());
        let check =
            |run: &str,
             creator,
             context_parent,
             boundary: Option<&exomonad_actor::ContextCheckpointBoundary>| {
                validate_inherited_operation(
                    issuer,
                    &parent,
                    &operation,
                    run,
                    creator,
                    context_parent,
                    boundary,
                )
            };
        assert!(check("run", Some(issuer), Some(issuer), Some(&boundary)).is_ok());
        assert!(check("other-run", Some(issuer), Some(issuer), Some(&boundary)).is_err());
        assert!(check("run", Some(other), Some(issuer), Some(&boundary)).is_err());
        assert!(check("run", Some(issuer), Some(other), Some(&boundary)).is_err());
        assert!(check("run", None, Some(issuer), Some(&boundary)).is_err());
        assert!(check("run", Some(issuer), Some(issuer), None).is_err());
        for foreign in [
            exomonad_tool::OriginalOperation {
                request_id: "other-request".into(),
                ..original.clone()
            },
            exomonad_tool::OriginalOperation {
                call_id: "other-call".into(),
                ..original.clone()
            },
            exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::Embedded {
                    run: "run".into(),
                    actor: "/other".into(),
                    incarnation: "1".into(),
                },
                ..original.clone()
            },
            exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::Embedded {
                    run: "run".into(),
                    actor: "/root".into(),
                    incarnation: "2".into(),
                },
                ..original.clone()
            },
            exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::External {
                    thread_id: "thread".into(),
                },
                ..original
            },
        ] {
            let boundary = exomonad_actor::ContextCheckpointBoundary::Hosted(foreign);
            assert!(check("run", Some(issuer), Some(issuer), Some(&boundary)).is_err());
        }
        let route = exomonad_actor::ContextCheckpointBoundary::Route {
            actor_id: 1,
            incarnation: 1,
            watch_id: 1,
        };
        assert!(check("run", Some(issuer), Some(issuer), Some(&route)).is_err());
    }

    #[derive(Clone)]
    struct ParkUntilInput {
        entered: Arc<tokio::sync::Notify>,
        completed: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        requests: Arc<Mutex<Vec<ResponsesRequest>>>,
        compactions: Arc<AtomicU64>,
    }

    #[async_trait]
    impl ResponsesTransport for ParkUntilInput {
        fn response_contract(
            &self,
        ) -> Result<
            (
                harness::transport::ResponsesRoute,
                harness::transport::ResponsesProtocol,
            ),
            harness::transport::TransportError,
        > {
            Ok((
                harness::transport::ResponsesRoute::ChatGptPlan,
                harness::transport::ResponsesProtocol::Standard,
            ))
        }

        async fn create(
            &self,
            request: harness::transport::PreparedProviderRequest,
        ) -> Result<ResponsesTurn, TransportError> {
            let request = request.request();
            if request.tools_allowed.as_ref().is_some_and(Vec::is_empty) {
                assert!(request.tools.is_empty());
                assert!(
                    request.input.iter().any(|item| {
                        item.0["type"] == "custom_tool_call_output"
                            && item.0.to_string().contains("42")
                    }),
                    "compaction must receive the actual settled Haskell result"
                );
                self.compactions.fetch_add(1, Ordering::Relaxed);
                return Ok(ResponsesTurn {
                    response_id: "offline-compaction".into(),
                    items: vec![Item(json!({
                        "type":"message", "role":"assistant",
                        "content":[{"type":"output_text","text":"The Haskell cell completed with result 42."}]
                    }))],
                    usage: Default::default(),
                });
            }
            let round = {
                let mut requests = self.requests.lock().unwrap();
                requests.push(request.clone());
                requests.len()
            };
            let items = if round == 1 {
                vec![Item(json!({
                    "type":"custom_tool_call", "call_id":"raw-cell-1",
                    "name":"haskell", "input":"40 + 2 :: Int"
                }))]
            } else if round == 2 {
                self.entered.notify_one();
                self.release.notified().await;
                // Keep the round nonfinal after settlement so the next boundary compacts.
                vec![Item(json!({
                    "type":"custom_tool_call", "call_id":"raw-cell-2",
                    "name":"haskell",
                    "input":include_str!("embedded_checkpoint_capture.hs")
                }))]
            } else {
                self.completed.notify_one();
                vec![Item(json!({
                    "type":"message", "role":"assistant", "phase":"final_answer",
                    "content":[{"type":"output_text","text":"done"}]
                }))]
            };
            Ok(ResponsesTurn {
                response_id: format!("park-{round}"),
                items,
                usage: harness::transport::Usage {
                    input_tokens: Some(if round == 2 { 100_001 } else { 0 }),
                    ..Default::default()
                },
            })
        }
    }

    #[tokio::test]
    async fn production_embedded_engine_compacts_and_publishes_checkpoint_effect() {
        let files = tempfile::tempdir().unwrap();
        let assets = files.path().join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join("index.html"), "<!doctype html>").unwrap();
        let secret = "embedded-browser-offline-test-secret-32-bytes";
        let secret_file = files.path().join("session-secret");
        std::fs::write(&secret_file, secret).unwrap();
        let auth_file = files.path().join("chatgpt-auth.json");
        std::fs::write(&auth_file, "{}").unwrap();
        let settings = crate::exomonad::EmbeddedLaunchConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
            public_origin: None,
            asset_root: assets,
            browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
            session_secret_file: Some(secret_file),
            provider: exomonad_actor::Backend::OpenAIPlan,
            inference_limits: Default::default(),
            credential_file: auth_file,
            compaction_input_tokens: 100_000,
            concurrent_jobs: 1,
        };
        let transport = ParkUntilInput {
            entered: Arc::new(tokio::sync::Notify::new()),
            completed: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            requests: Arc::new(Mutex::new(vec![])),
            compactions: Arc::new(AtomicU64::new(0)),
        };
        let provider: Arc<dyn ResponsesTransport> = Arc::new(transport.clone());
        let host = HostedTestRuntime::start(&settings, &provider)
            .await
            .unwrap();
        host.input("Run the cell before browser compaction and checkpoint capture.")
            .await
            .unwrap();
        let conversation = host
            .context
            .binding(host.context.actor.identity())
            .unwrap()
            .conversation()
            .unwrap();
        tokio::time::timeout(
            COLD_NATIVE_CELL_SETTLEMENT_BUDGET,
            transport.entered.notified(),
        )
        .await
        .expect("actual admitted Haskell cell must settle before provider round two");
        let origin = format!("https://{}", host.address);
        let api = format!("http://{}/api", host.address);
        let client = reqwest::Client::new();
        let login = client
            .post(format!("{api}/session"))
            .header("Origin", &origin)
            .json(&serde_json::json!({"secret": secret}))
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), reqwest::StatusCode::OK);
        let set_cookie = login.headers()[reqwest::header::SET_COOKIE]
            .to_str()
            .unwrap();
        for flag in ["HttpOnly", "SameSite=Strict", "Max-Age=28800", "Secure"] {
            assert!(set_cookie.split(';').any(|part| part.trim() == flag));
        }
        let cookie = set_cookie.split(';').next().unwrap().to_owned();
        let (mut receipt_socket, _) =
            crate::actor_host::m1_host_tests::browser_snapshot(host.address, &cookie).await;
        let response = client
            .post(format!("{api}/commands"))
            .header("Origin", &origin)
            .header(reqwest::header::COOKIE, &cookie)
            .json(&harness::server::ClientCommand::Host {
                operation_id: harness::embedding::ClientOperationId(uuid::Uuid::new_v4()),
                command: harness::server::HostCommand::Input {
                    target: conversation.identity().clone(),
                    text: "wake me".into(),
                },
            })
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::ACCEPTED);
        let accepted: serde_json::Value = response.json().await.unwrap();
        let command_id = accepted["command_id"].as_str().unwrap().to_owned();
        let receipt = crate::actor_host::m1_host_tests::next_browser_event(
            &mut receipt_socket,
            "command.receipt",
        )
        .await;
        let receipt = &receipt["event"]["event"]["value"];
        assert_eq!(receipt["commandId"], command_id);
        assert_eq!(receipt["outcome"], "admitted");
        let envelope_id = receipt["envelopeId"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        receipt_socket.close(None).await.unwrap();
        let store = host.runtime.store();
        let call = harness::model::CallId("raw-cell-1".into());
        let host_identity = conversation.identity().clone();
        let embedded_origin = ConversationIdentity::Embedded {
            run: host_identity.run.clone(),
            actor: host_identity.actor.clone(),
            incarnation: host_identity.incarnation.clone(),
        };
        let claim = store
            .claims(&call)
            .unwrap()
            .into_iter()
            .find(|claim| claim.operation.origin == embedded_origin)
            .expect("the real Engine call must retain its exact embedded operation");
        let output = tokio::time::timeout(
            COLD_NATIVE_CELL_SETTLEMENT_BUDGET,
            host.runtime.scheduler().wait(&claim.operation),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "real Haskell operation {:?} did not settle while the scripted provider round was held within {:?}; provider_rounds={}, compactions={}",
                claim.operation,
                COLD_NATIVE_CELL_SETTLEMENT_BUDGET,
                transport.requests.lock().unwrap().len(),
                transport.compactions.load(Ordering::Relaxed),
            )
        })
        .unwrap();
        assert!(
            matches!(output, harness::turn::JobOutput::Completed(Ok(_))),
            "real Haskell call did not settle successfully: {output:?}"
        );
        transport.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), transport.completed.notified())
            .await
            .unwrap();
        let checkpoint_call = harness::model::CallId("raw-cell-2".into());
        let checkpoint_claim = store
            .claims(&checkpoint_call)
            .unwrap()
            .into_iter()
            .find(|claim| claim.operation.origin == embedded_origin)
            .expect("the real Engine checkpoint call must retain its exact operation");
        let checkpoint_output = tokio::time::timeout(
            COLD_NATIVE_CELL_SETTLEMENT_BUDGET,
            host
                .runtime
                .scheduler()
                .wait(&checkpoint_claim.operation),
        )
        .await
        .unwrap_or_else(|_| {
            panic!(
                "real Haskell checkpoint operation {:?} did not settle within {:?}; provider_rounds={}, compactions={}",
                checkpoint_claim.operation,
                COLD_NATIVE_CELL_SETTLEMENT_BUDGET,
                transport.requests.lock().unwrap().len(),
                transport.compactions.load(Ordering::Relaxed),
            )
        })
        .unwrap();
        let checkpoint_response = match checkpoint_output {
            harness::turn::JobOutput::Completed(Ok(response)) => response,
            other => panic!("real Haskell checkpoint effect failed: {other:?}"),
        };
        let committed_run =
            serde_json::to_value(tidepool_runtime::session::WorkbenchRunStatus::Committed).unwrap();
        let committed_item =
            serde_json::to_value(tidepool_runtime::session::WorkbenchItemStatus::Committed)
                .unwrap();
        assert_eq!(
            checkpoint_response["status"], committed_run,
            "{checkpoint_response}"
        );
        let checkpoint_items = checkpoint_response["items"]
            .as_array()
            .expect("WorkbenchResponse.items must be an array");
        let checkpoint_item = checkpoint_items
            .last()
            .expect("checkpoint workbench response must contain the result item");
        assert_eq!(
            checkpoint_item["status"], committed_item,
            "{checkpoint_response}"
        );
        assert_eq!(checkpoint_item["output"], "True", "{checkpoint_response}");
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(transport.compactions.load(Ordering::Relaxed), 1);
        assert_eq!(
            requests[2]
                .input
                .iter()
                .filter(|item| item.0["content"] == "wake me")
                .count(),
            1
        );
        assert!(
            requests[2]
                .input
                .iter()
                .any(|item| item.0.to_string().contains("42")),
            "post-compaction history lost the settled Haskell result: {:#?}",
            requests[2].input
        );
        assert!(matches!(
            conversation.input_observation(envelope_id).unwrap(),
            InputObservation::Included(_)
        ));
        drop(requests);
        let mut reconnect_identity = None;
        for _ in 0..2 {
            let mut request = format!("ws://{}/api/ws", host.address)
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert("Origin", origin.parse().unwrap());
            request
                .headers_mut()
                .insert("Cookie", cookie.parse().unwrap());
            let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
            let frame: serde_json::Value =
                serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap())
                    .unwrap();
            assert!(frame.get("snapshot").is_some(), "{frame}");
            assert_eq!(frame["snapshot"]["actors"].as_array().unwrap().len(), 1);
            assert_eq!(frame["snapshot"]["actors"][0]["modelConversation"], "/root");
            assert_eq!(frame["snapshot"]["conversations"][0]["path"], "/root");
            let actor_identity = frame["snapshot"]["actors"][0]["identity"].clone();
            if let Some(previous) = reconnect_identity.as_ref() {
                assert_eq!(
                    &actor_identity, previous,
                    "actor identity changed on reconnect"
                );
            } else {
                reconnect_identity = Some(actor_identity);
            }
            let command_receipts = frame["snapshot"]["commandReceipts"]
                .as_array()
                .expect("reconnect snapshot retains command receipts");
            assert!(
                command_receipts.iter().any(|command_receipt| {
                    command_receipt["commandId"] == command_id
                        && command_receipt["outcome"] == "admitted"
                        && command_receipt["envelopeId"] == envelope_id.to_string()
                }),
                "reconnect snapshot lost the admitted browser input receipt: {command_receipts:?}"
            );
            socket.close(None).await.unwrap();
        }
        host.stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
            .await
            .unwrap();
        let rotated_secret = "rotated-embedded-browser-test-secret-32-bytes";
        std::fs::write(
            settings.session_secret_file.as_ref().unwrap(),
            rotated_secret,
        )
        .unwrap();
        let (idle_provider, _held_requests) =
            crate::actor_host::test_campaign::hosted_script_provider();
        let restarted = HostedTestRuntime::start(&settings, &idle_provider)
            .await
            .unwrap();
        let restarted_api = format!("http://{}/api", restarted.address);
        let restarted_origin = format!("https://{}", restarted.address);
        let stale = client
            .post(format!("{restarted_api}/commands"))
            .header("Origin", &restarted_origin)
            .header(reqwest::header::COOKIE, &cookie)
            .json(&harness::server::ClientCommand::Submit {
                command: "stale session".into(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(stale.status(), reqwest::StatusCode::UNAUTHORIZED);
        for (secret, expected) in [
            (secret, reqwest::StatusCode::UNAUTHORIZED),
            (rotated_secret, reqwest::StatusCode::OK),
        ] {
            let login = client
                .post(format!("{restarted_api}/session"))
                .header("Origin", &restarted_origin)
                .json(&serde_json::json!({"secret": secret}))
                .send()
                .await
                .unwrap();
            assert_eq!(login.status(), expected);
        }
        restarted
            .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn request_snapshot_rejects_closed_actor_before_installation_clears() {
        let campaign = TestCampaign::start().await;
        campaign
            .run_scenario(|campaign| {
                Box::pin(async move {
                    let actor = campaign.actor.identity();
                    let installation = Arc::new(EmbeddedPolicyInstallation::from_installation(
                        &campaign.root_installation,
                    ));
                    let identity = HostIdentity {
                        run: super::super::runtime_namespace(campaign.session_root.path()),
                        actor: AgentPath("/root".into()),
                        incarnation: actor.incarnation.0.to_string(),
                    };
                    let scratch_runtime =
                        EmbeddedHarnessRuntime::open(campaign.session_root.path(), 1).unwrap();
                    for foreign in [
                        HostIdentity {
                            incarnation: "wrong-incarnation".into(),
                            ..identity.clone()
                        },
                        HostIdentity {
                            run: "another-run".into(),
                            ..identity.clone()
                        },
                    ] {
                        assert!(scratch_runtime
                            .attach(
                                super::super::provider_attachment::ProviderAttachment::admit(
                                    campaign.forest.clone(),
                                    actor,
                                )
                                .await
                                .unwrap(),
                                foreign,
                                campaign.actor.clone(),
                                installation.clone(),
                                None,
                            )
                            .await
                            .is_err());
                    }
                    let (wakes, _incoming) = mpsc::unbounded_channel();
                    let scratch = tempfile::tempdir().unwrap();
                    let store = Arc::new(Store::open(scratch.path().join("store.sqlite")).unwrap());
                    let host = EmbeddedHostActor::new(
                        super::super::provider_attachment::ProviderAttachment::admit(
                            campaign.forest.clone(),
                            actor,
                        )
                        .await
                        .unwrap(),
                        identity,
                        campaign.actor.clone(),
                        installation.clone(),
                        store,
                        wakes,
                        Arc::new(EmbeddedRoundControl::default()),
                    )
                    .await
                    .unwrap();
                    let held_store_transaction = campaign.actor.admit_transaction().await.unwrap();
                    let retiring_actor = campaign.actor.clone();
                    let retiring = tokio::spawn(async move {
                        retiring_actor
                            .shutdown(ActorTerminal {
                                kind: ActorExitKind::Cancelled,
                                summary: "request snapshot retirement race".into(),
                                diagnostic: None,
                            })
                            .await
                    });
                    tokio::time::timeout(Duration::from_secs(2), async {
                        loop {
                            if campaign.actor.admit_transaction().await.is_err() {
                                break;
                            }
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .unwrap();
                    assert!(
                        installation.request_snapshot().is_ok(),
                        "the old installation remains published"
                    );
                    let rejected = host.tool_surface().await;
                    let admission_closed = matches!(&rejected, Err(EmbeddedError::AdmissionClosed));
                    let refusal = format!("{:?}", rejected.as_ref().err());
                    drop(held_store_transaction);
                    retiring.await.unwrap().unwrap();
                    assert!(
                        admission_closed,
                        "closed admission must retain its exact cancellation category: {refusal}"
                    );
                })
            })
            .await;
    }
}
