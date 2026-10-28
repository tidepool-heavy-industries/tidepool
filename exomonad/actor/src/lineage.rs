//! Checkpoint custody and independent child admission under one atomic owner.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::SessionId;

use crate::ContextCheckpointBoundary;

use crate::ActorRef;
use crate::HostedCheckpointAttachment;

mod spawn_admission;
pub use spawn_admission::{
    SpawnAdmission, SpawnAdmissionOutcome, SpawnClaimError, SpawnCleanupOutcome,
};
mod checkpoint_cleanup;
pub(crate) use checkpoint_cleanup::CheckpointCleanup;
pub use checkpoint_cleanup::CheckpointCleanupError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CheckpointId(uuid::Uuid);

/// A parsed canonical token. Registry namespace and session validation remain
/// with the admission owner; internal settlement never reparses wire text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CheckpointToken {
    namespace: uuid::Uuid,
    id: CheckpointId,
}

impl std::fmt::Display for CheckpointToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}:{}", self.namespace, self.id.0)
    }
}

pub struct CheckpointCaptureMetadata {
    pub session: SessionId,
    pub name: String,
    pub issuer: ActorRef,
    pub issuer_capabilities: crate::ActorCapabilities,
    pub issuer_model: Option<crate::Model>,
    pub issuer_reasoning: Option<crate::Reasoning>,
    pub issuer_source_layer: crate::CheckpointSourceLayer,
    pub boundary: ContextCheckpointBoundary,
    pub issuer_persistence_policy: crate::ActorPersistencePolicy,
}

pub struct CheckpointCapture {
    pub metadata: CheckpointCaptureMetadata,
    pub host_attachment: Option<HostedCheckpointAttachment>,
    pub captured: tidepool_runtime::session::CapturedCheckpointScope,
}

#[derive(Default)]
struct ActorAdmissionsState {
    spawns: HashMap<uuid::Uuid, spawn_admission::SpawnAdmissionRecord>,
    parents: HashMap<ActorRef, ActorRef>,
    descendant_limits: HashMap<ActorRef, usize>,
    active: HashSet<ActorRef>,
    checkpoints: HashMap<CheckpointToken, CheckpointRecord>,
    // Closing issuance and registering a native capture share this owner lock.
    closed_checkpoint_issuers: HashSet<ActorRef>,
    // Revocation fences admission immediately; retirement remains retryable.
    released_checkpoints: HashMap<CheckpointToken, ReleasedCheckpoint>,
}

struct CheckpointRecord {
    lease: CheckpointLease,
    retained_capsule: Option<Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
    cleanup: CheckpointCleanup,
    retained_scope: std::sync::Weak<tidepool_runtime::session::RuntimeLexicalScopeLease>,
}

#[derive(Debug)]
pub(crate) struct RejectedCheckpointCapture {
    pub(crate) cleanup: CheckpointCleanup,
}

struct ReleasedCheckpoint {
    session: SessionId,
    cleanup: CheckpointCleanup,
    retained_scope: Option<std::sync::Weak<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
}

/// One atomic owner for checkpoint leases and independent spawn reservations.
#[derive(Clone)]
pub struct ActorAdmissionRegistry {
    state: Arc<Mutex<ActorAdmissionsState>>,
    checkpoint_namespace: uuid::Uuid,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, tidepool_bridge_derive::ToHaskell,
)]
pub enum CheckpointRefusal {
    #[error("no hosted checkpoint boundary")]
    #[haskell(module = "Tidepool.Effects.Core")]
    NoHostedBoundary,
    #[error("checkpoint belongs to another session")]
    #[haskell(module = "Tidepool.Effects.Core")]
    WrongSession,
    #[error("checkpoint is unavailable")]
    #[haskell(module = "Tidepool.Effects.Core")]
    UnavailableCheckpoint,
    #[error("checkpoint was released")]
    #[haskell(module = "Tidepool.Effects.Core")]
    ReleasedCheckpoint,
    #[error("checkpoint capture failed")]
    #[haskell(module = "Tidepool.Effects.Core")]
    CaptureFailed,
    #[error("checkpoint belongs to another process namespace")]
    #[haskell(module = "Tidepool.Effects.Core")]
    ProcessRestartUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointPhase {
    Pending,
    Published,
    Failed,
    Released,
    // A branch admitted before release may still finish provider binding.
    ReleasedAfterPublication,
}

/// Checkpoint metadata used to validate a proposed launch, not child admission.
pub(crate) struct CheckpointPreview(CheckpointLease);

impl CheckpointPreview {
    pub(crate) fn lease(&self) -> &CheckpointLease {
        &self.0
    }
}

#[derive(Clone)]
pub struct CheckpointLease {
    pub name: String,
    pub issuer: ActorRef,
    budget_sponsors: Vec<ActorRef>,
    pub issuer_capabilities: crate::ActorCapabilities,
    pub(crate) issuer_persistence_policy: crate::ActorPersistencePolicy,
    pub issuer_model: Option<crate::Model>,
    pub issuer_reasoning: Option<crate::Reasoning>,
    pub issuer_source_layer: crate::CheckpointSourceLayer,
    pub session: SessionId,
    pub scope: ScopeId,
    pub boundary: ContextCheckpointBoundary,
    host_attachment: Arc<Mutex<Option<HostedCheckpointAttachment>>>,
    phase: tokio::sync::watch::Sender<CheckpointPhase>,
}

impl CheckpointLease {
    /// The retained issuer snapshot remains authoritative after issuer retirement.
    pub fn issuer_conversation_permission(&self) -> Option<&crate::ConversationPermission> {
        self.issuer_capabilities.conversation_permission()
    }

    #[must_use]
    pub fn host_attachment<T: std::any::Any + Send + Sync>(&self) -> Option<Arc<T>> {
        if matches!(
            *self.phase.borrow(),
            CheckpointPhase::Pending | CheckpointPhase::Failed
        ) {
            return None;
        }
        self.host_attachment.lock().as_ref()?.downcast()
    }
}

/// One native capsule share issued atomically with a successful spawn claim.
/// Metadata clones cannot retain this handoff or its native capsule.
pub(crate) struct ClaimedCheckpoint {
    lease: CheckpointLease,
    attachment: Option<HostedCheckpointAttachment>,
    capsule: Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
}

impl ClaimedCheckpoint {
    pub(crate) fn lease(&self) -> &CheckpointLease {
        &self.lease
    }
    pub(crate) fn capsule(&self) -> &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease> {
        &self.capsule
    }
    /// Successful final adoption transfers the branch into the child's actual
    /// source owner; only descriptive installation metadata survives this move.
    pub(crate) fn finish_adoption(self) -> (CheckpointLease, Option<HostedCheckpointAttachment>) {
        (self.lease, self.attachment)
    }
}

impl CheckpointLease {
    pub async fn wait_published(&self) -> Result<(), CheckpointRefusal> {
        let mut phase = self.phase.subscribe();
        loop {
            match *phase.borrow_and_update() {
                CheckpointPhase::Published => return Ok(()),
                CheckpointPhase::ReleasedAfterPublication => return Ok(()),
                CheckpointPhase::Failed => return Err(CheckpointRefusal::CaptureFailed),
                CheckpointPhase::Released => return Err(CheckpointRefusal::ReleasedCheckpoint),
                CheckpointPhase::Pending => {}
            }
            if phase.changed().await.is_err() {
                return Err(CheckpointRefusal::CaptureFailed);
            }
        }
    }
}

impl Default for ActorAdmissionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ActorAdmissionRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(ActorAdmissionsState::default())),
            checkpoint_namespace: uuid::Uuid::new_v4(),
        }
    }

    /// Preserve the token-root disposal and independently retained capsule
    /// issued together by the actual runtime capture owner.
    pub(crate) fn capture_checkpoint(
        &self,
        capture: CheckpointCapture,
    ) -> Result<CheckpointToken, RejectedCheckpointCapture> {
        let CheckpointCapture {
            host_attachment,
            captured,
            metadata,
        } = capture;
        let CheckpointCaptureMetadata {
            session,
            name,
            issuer,
            issuer_capabilities,
            issuer_model,
            issuer_reasoning,
            issuer_source_layer,
            boundary,
            issuer_persistence_policy,
        } = metadata;
        let scope = captured.captured_scope();
        let retained_scope = captured.retained_capsule().clone();
        let retained_observation = Arc::downgrade(&retained_scope);
        let disposal = captured.into_disposal();
        let cleanup = CheckpointCleanup::new(session, disposal);
        let token = CheckpointToken {
            namespace: self.checkpoint_namespace,
            id: CheckpointId(uuid::Uuid::new_v4()),
        };
        let (phase, _) = tokio::sync::watch::channel(CheckpointPhase::Pending);
        let mut state = self.state.lock();
        let closed = state.closed_checkpoint_issuers.contains(&issuer);
        if closed {
            phase.send_replace(CheckpointPhase::Failed);
        }
        let mut attachment = host_attachment;
        let budget_sponsors = spawn_admission::actor_budget_sponsors(&state, issuer);
        if let Some(limit) = issuer_capabilities.descendants().maximum_active_children {
            state
                .descendant_limits
                .entry(issuer)
                .and_modify(|old| *old = (*old).min(usize::from(limit)))
                .or_insert(usize::from(limit));
        }
        state.checkpoints.insert(
            token,
            CheckpointRecord {
                lease: CheckpointLease {
                    name,
                    issuer,
                    budget_sponsors,
                    issuer_capabilities,
                    issuer_persistence_policy,
                    issuer_model,
                    issuer_reasoning,
                    issuer_source_layer,
                    session,
                    scope,
                    boundary,
                    host_attachment: Arc::new(Mutex::new(if closed {
                        None
                    } else {
                        attachment.take()
                    })),
                    phase,
                },
                cleanup: cleanup.clone(),
                retained_capsule: (!closed).then(|| retained_scope.clone()),
                retained_scope: retained_observation,
            },
        );
        drop(state);
        // Native capsule and host attachment drops may enqueue cleanup. They
        // never run under the registry lock or escape with a late rejection.
        drop(retained_scope);
        drop(attachment);
        if closed {
            Err(RejectedCheckpointCapture { cleanup })
        } else {
            Ok(token)
        }
    }

    /// Parse once at the wire ingress. Preserve the established foreign
    /// namespace refusal before local-id validation and the emitted spelling.
    pub fn parse_checkpoint_token(&self, text: &str) -> Result<CheckpointToken, CheckpointRefusal> {
        let (namespace, local) = text
            .split_once(':')
            .ok_or(CheckpointRefusal::UnavailableCheckpoint)?;
        if namespace != self.checkpoint_namespace.to_string() {
            return Err(CheckpointRefusal::ProcessRestartUnsupported);
        }
        let id =
            uuid::Uuid::parse_str(local).map_err(|_| CheckpointRefusal::UnavailableCheckpoint)?;
        if id.to_string() != local {
            return Err(CheckpointRefusal::UnavailableCheckpoint);
        }
        Ok(CheckpointToken {
            namespace: self.checkpoint_namespace,
            id: CheckpointId(id),
        })
    }

    /// Complete the host portion after the pending registry record has taken
    /// native disposal custody. No registry lock crosses the external capture.
    pub(crate) fn attach_checkpoint(
        &self,
        token: &CheckpointToken,
        session: SessionId,
        attachment: Option<HostedCheckpointAttachment>,
    ) -> Result<(), CheckpointRefusal> {
        let mut state = self.state.lock();
        let record = state
            .checkpoints
            .get_mut(token)
            .ok_or(CheckpointRefusal::UnavailableCheckpoint)?;
        if record.lease.session != session {
            return Err(CheckpointRefusal::WrongSession);
        }
        if *record.lease.phase.borrow() != CheckpointPhase::Pending {
            return Err(CheckpointRefusal::CaptureFailed);
        }
        let mut current = record.lease.host_attachment.lock();
        if current.is_some() {
            return Err(CheckpointRefusal::CaptureFailed);
        }
        *current = attachment;
        Ok(())
    }

    pub fn checkpoint(
        &self,
        token: &CheckpointToken,
        session: SessionId,
    ) -> Result<CheckpointLease, CheckpointRefusal> {
        Ok(self
            .checkpoint_record_locked(&self.state.lock(), token, session)?
            .lease
            .clone())
    }

    pub(crate) fn preview_checkpoint(
        &self,
        token: &CheckpointToken,
        session: SessionId,
    ) -> Result<CheckpointPreview, CheckpointRefusal> {
        self.checkpoint(token, session).map(CheckpointPreview)
    }

    fn checkpoint_record_locked<'a>(
        &self,
        state: &'a ActorAdmissionsState,
        token: &CheckpointToken,
        session: SessionId,
    ) -> Result<&'a CheckpointRecord, CheckpointRefusal> {
        if token.namespace != self.checkpoint_namespace {
            return Err(CheckpointRefusal::ProcessRestartUnsupported);
        }
        let record = match state.checkpoints.get(token) {
            Some(record) => record,
            None => {
                return match state.released_checkpoints.get(token) {
                    Some(released) if released.session == session => {
                        Err(CheckpointRefusal::ReleasedCheckpoint)
                    }
                    Some(_) => Err(CheckpointRefusal::WrongSession),
                    None => Err(CheckpointRefusal::UnavailableCheckpoint),
                }
            }
        };
        if record.lease.session != session {
            return Err(CheckpointRefusal::WrongSession);
        }
        match *record.lease.phase.borrow() {
            CheckpointPhase::Pending | CheckpointPhase::Published => {}
            CheckpointPhase::Failed => return Err(CheckpointRefusal::CaptureFailed),
            CheckpointPhase::Released | CheckpointPhase::ReleasedAfterPublication => {
                return Err(CheckpointRefusal::ReleasedCheckpoint)
            }
        }
        Ok(record)
    }

    fn checkpoint_admission_locked(
        &self,
        state: &ActorAdmissionsState,
        token: &CheckpointToken,
        session: SessionId,
    ) -> Result<ClaimedCheckpoint, CheckpointRefusal> {
        let record = self.checkpoint_record_locked(state, token, session)?;
        let capsule = record
            .retained_capsule
            .as_ref()
            .ok_or(CheckpointRefusal::UnavailableCheckpoint)?
            .clone();
        Ok(ClaimedCheckpoint {
            lease: record.lease.clone(),
            attachment: record.lease.host_attachment.lock().clone(),
            capsule,
        })
    }

    /// Revoke admission before returning the same retained cleanup obligation
    /// on every retry. Already-admitted children keep independent capsule shares.
    pub(crate) fn release_checkpoint(
        &self,
        token: &CheckpointToken,
        session: SessionId,
    ) -> Result<Option<CheckpointCleanup>, CheckpointRefusal> {
        if token.namespace != self.checkpoint_namespace {
            return Err(CheckpointRefusal::ProcessRestartUnsupported);
        }
        let mut state = self.state.lock();
        if let Some(released) = state.released_checkpoints.get(token) {
            return if released.session == session {
                Ok(released
                    .cleanup
                    .is_pending()
                    .then(|| released.cleanup.clone()))
            } else {
                Err(CheckpointRefusal::WrongSession)
            };
        }
        let record = state
            .checkpoints
            .get(token)
            .ok_or(CheckpointRefusal::UnavailableCheckpoint)?;
        if record.lease.session != session {
            return Err(CheckpointRefusal::WrongSession);
        }
        let record = state.checkpoints.remove(token).expect("checked checkpoint");
        let phase = *record.lease.phase.borrow();
        match phase {
            CheckpointPhase::Pending => {
                record.lease.phase.send_replace(CheckpointPhase::Released);
            }
            CheckpointPhase::Published => {
                record
                    .lease
                    .phase
                    .send_replace(CheckpointPhase::ReleasedAfterPublication);
            }
            CheckpointPhase::Failed
            | CheckpointPhase::Released
            | CheckpointPhase::ReleasedAfterPublication => {}
        }
        let cleanup = record.cleanup.clone();
        state.released_checkpoints.insert(
            *token,
            ReleasedCheckpoint {
                session,
                cleanup: cleanup.clone(),
                retained_scope: Some(record.retained_scope.clone()),
            },
        );
        drop(state);
        // Drop host/capsule custody outside the registry lock and before the
        // runtime checkout's pre-drain. Prior admitted shares remain independent.
        drop(record);
        Ok(cleanup.is_pending().then_some(cleanup))
    }

    pub(crate) fn pending_checkpoint_releases(&self, session: SessionId) -> Vec<CheckpointCleanup> {
        self.state
            .lock()
            .released_checkpoints
            .values()
            .filter(|released| released.session == session && released.cleanup.is_pending())
            .map(|released| released.cleanup.clone())
            .collect()
    }

    pub(crate) fn settle_checkpoints(
        &self,
        issuer: ActorRef,
        boundary: &ContextCheckpointBoundary,
        success: bool,
    ) -> Vec<CheckpointCleanup> {
        let mut state = self.state.lock();
        let mut cleanup = Vec::new();
        let mut attachments = Vec::new();
        let mut capsules = Vec::new();
        for record in state.checkpoints.values_mut() {
            let lease = &mut record.lease;
            if lease.issuer != issuer || &lease.boundary != boundary {
                continue;
            }
            let phase = *lease.phase.borrow();
            if phase == CheckpointPhase::Pending {
                lease.phase.send_replace(if success {
                    CheckpointPhase::Published
                } else {
                    CheckpointPhase::Failed
                });
                if !success {
                    attachments.extend(lease.host_attachment.lock().take());
                    capsules.extend(record.retained_capsule.take());
                }
            }
            if !success
                && *lease.phase.borrow() == CheckpointPhase::Failed
                && record.cleanup.is_pending()
            {
                cleanup.push(record.cleanup.clone());
            }
        }
        drop(state);
        drop(attachments);
        drop(capsules);
        cleanup
    }

    /// An independently delivered checkpoint stays Published when a later
    /// enclosing boundary fails. Undelivered disposal remains retry-owned.
    pub(crate) fn settle_checkpoint(
        &self,
        token: &CheckpointToken,
        session: SessionId,
        delivered: bool,
    ) -> Result<Option<CheckpointCleanup>, CheckpointRefusal> {
        let mut state = self.state.lock();
        let record = state
            .checkpoints
            .get_mut(token)
            .ok_or(CheckpointRefusal::UnavailableCheckpoint)?;
        let lease = &mut record.lease;
        if lease.session != session {
            return Err(CheckpointRefusal::WrongSession);
        }
        let phase = *lease.phase.borrow();
        let mut attachment = None;
        let mut capsule = None;
        let result = match phase {
            CheckpointPhase::Pending => {
                lease.phase.send_replace(if delivered {
                    CheckpointPhase::Published
                } else {
                    CheckpointPhase::Failed
                });
                if !delivered {
                    attachment = lease.host_attachment.lock().take();
                    capsule = record.retained_capsule.take();
                }
                Ok((!delivered && record.cleanup.is_pending()).then(|| record.cleanup.clone()))
            }
            CheckpointPhase::Published if delivered => Ok(None),
            CheckpointPhase::Failed if !delivered => {
                Ok(record.cleanup.is_pending().then(|| record.cleanup.clone()))
            }
            CheckpointPhase::Released | CheckpointPhase::ReleasedAfterPublication => {
                Err(CheckpointRefusal::ReleasedCheckpoint)
            }
            _ => Err(CheckpointRefusal::CaptureFailed),
        };
        drop(state);
        drop(attachment);
        drop(capsule);
        result
    }

    pub fn fail_issuer_checkpoints(&self, issuer: ActorRef) {
        let mut state = self.state.lock();
        state.closed_checkpoint_issuers.insert(issuer);
        let mut attachments = Vec::new();
        let mut capsules = Vec::new();
        for record in state.checkpoints.values_mut() {
            let lease = &mut record.lease;
            if lease.issuer == issuer && *lease.phase.borrow() == CheckpointPhase::Pending {
                lease.phase.send_replace(CheckpointPhase::Failed);
                attachments.extend(lease.host_attachment.lock().take());
                capsules.extend(record.retained_capsule.take());
            }
        }
        drop(state);
        drop(attachments);
        drop(capsules);
    }

    pub(crate) fn failed_checkpoint_cleanup(&self, issuer: ActorRef) -> Vec<CheckpointCleanup> {
        self.state
            .lock()
            .checkpoints
            .values()
            .filter(|record| {
                record.lease.issuer == issuer
                    && *record.lease.phase.borrow() == CheckpointPhase::Failed
                    && record.cleanup.is_pending()
            })
            .map(|record| record.cleanup.clone())
            .collect()
    }

    /// Pending disposal and prior admitted capsule shares have independent
    /// lifetimes. Confirming token-root A never confirms capsule B's release.
    pub fn retains_session(&self, session: SessionId) -> bool {
        let state = self.state.lock();
        state.checkpoints.values().any(|record| {
            record.lease.session == session
                && match *record.lease.phase.borrow() {
                    CheckpointPhase::Published => true,
                    CheckpointPhase::Failed => record.cleanup.is_pending(),
                    CheckpointPhase::Pending
                    | CheckpointPhase::Released
                    | CheckpointPhase::ReleasedAfterPublication => false,
                }
        }) || state.released_checkpoints.values().any(|released| {
            released.session == session
                && (released.cleanup.is_pending()
                    || released
                        .retained_scope
                        .as_ref()
                        .is_some_and(|scope| scope.strong_count() != 0))
        })
    }

    pub fn retire_actor(&self, actor: ActorRef) {
        self.fail_issuer_checkpoints(actor);
        self.state.lock().active.remove(&actor);
    }
}

#[cfg(test)]
#[path = "lineage/capture_lifetime_tests.rs"]
mod capture_lifetime_tests;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "lineage/checkpoint_tests.rs"]
mod tests;
