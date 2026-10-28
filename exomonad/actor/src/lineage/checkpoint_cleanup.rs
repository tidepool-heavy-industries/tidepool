use std::sync::Arc;

use parking_lot::Mutex;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::SessionId;
use tidepool_runtime::session::{RuntimeScopeDisposal, ScopeRetirement};

/// Shared reference to the registry's one affine disposal obligation. Metadata
/// previews never contain this reference or the runtime disposal capability.
#[derive(Clone)]
pub(crate) struct CheckpointCleanup(Arc<CheckpointObligation>);

struct CheckpointObligation {
    session: SessionId,
    scope: ScopeId,
    state: Mutex<DisposalState>,
}

enum DisposalState {
    Pending(RuntimeScopeDisposal),
    Claimed,
    Confirmed(ScopeRetirement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointCleanupError {
    #[error("checkpoint disposal is already being drained")]
    InProgress,
    #[error("checkpoint disposal has no runtime retirement receipt")]
    MissingRetirementReceipt,
}

#[derive(Debug)]
pub(crate) struct CheckpointDisposalClaim {
    owner: CheckpointCleanup,
    disposal: Option<RuntimeScopeDisposal>,
}

impl CheckpointCleanup {
    pub(super) fn new(session: SessionId, disposal: RuntimeScopeDisposal) -> Self {
        Self(Arc::new(CheckpointObligation {
            session,
            scope: disposal.scope(),
            state: Mutex::new(DisposalState::Pending(disposal)),
        }))
    }

    pub(crate) fn session(&self) -> SessionId {
        self.0.session
    }

    pub(crate) fn scope(&self) -> ScopeId {
        self.0.scope
    }

    pub(super) fn is_pending(&self) -> bool {
        !matches!(*self.0.state.lock(), DisposalState::Confirmed(_))
    }

    /// Execute under the registry's already-owned exact machine checkout.
    /// Runtime admission, final reap and acknowledgement form one operation;
    /// a caller's lost async waiter cannot disarm the blocking owner's work.
    pub(crate) fn retire_in<H, O>(
        &self,
        session: &mut tidepool_runtime::session::resident::ResidentSession<H, O>,
    ) -> Result<(), crate::resident_workbench::ResidentActorWorkbenchError>
    where
        H: tidepool_effect::dispatch::DispatchEffect<O> + Send,
        O: tidepool_runtime::session::OutputSink + Sync,
    {
        use crate::resident_workbench::ResidentActorWorkbenchError;
        let Some(mut claim) = self.try_claim()? else {
            return Ok(());
        };
        let disposal = claim.disposal_mut();
        let session_id = self.session();
        let stamp = disposal.owner_stamp().clone();
        session
            .with_cleanup_owner(session_id, &stamp, |cleanup| {
                cleanup.retire_checkpoint_scope(claim.disposal_mut())
            })
            .map_err(ResidentActorWorkbenchError::Resident)?
            .map_err(|error| ResidentActorWorkbenchError::Resident(error.into()))?;
        claim.confirm()?;
        Ok(())
    }

    pub(crate) fn try_claim(
        &self,
    ) -> Result<Option<CheckpointDisposalClaim>, CheckpointCleanupError> {
        let mut state = self.0.state.lock();
        match &*state {
            DisposalState::Confirmed(_) => Ok(None),
            DisposalState::Claimed => Err(CheckpointCleanupError::InProgress),
            DisposalState::Pending(_) => {
                let DisposalState::Pending(disposal) =
                    std::mem::replace(&mut *state, DisposalState::Claimed)
                else {
                    unreachable!("pending disposal is moved once under its owner lock")
                };
                Ok(Some(CheckpointDisposalClaim {
                    owner: self.clone(),
                    disposal: Some(disposal),
                }))
            }
        }
    }
}

impl CheckpointDisposalClaim {
    pub(crate) fn disposal_mut(&mut self) -> &mut RuntimeScopeDisposal {
        self.disposal
            .as_mut()
            .expect("a live claim retains its affine disposal")
    }

    /// The caller confirms after the exact cleanup checkout's final reap has
    /// returned. A lost result or unwind returns the same token for retry.
    pub(crate) fn confirm(mut self) -> Result<ScopeRetirement, CheckpointCleanupError> {
        let receipt = self
            .disposal
            .as_ref()
            .and_then(RuntimeScopeDisposal::retirement_receipt)
            .ok_or(CheckpointCleanupError::MissingRetirementReceipt)?;
        {
            let mut state = self.owner.0.state.lock();
            assert!(matches!(*state, DisposalState::Claimed));
            *state = DisposalState::Confirmed(receipt);
        }
        // Successful runtime retirement already released the retained token
        // root inside its checkout; no native owner is dropped after final reap.
        drop(self.disposal.take());
        Ok(receipt)
    }
}

impl Drop for CheckpointDisposalClaim {
    fn drop(&mut self) {
        if let Some(disposal) = self.disposal.take() {
            let mut state = self.owner.0.state.lock();
            assert!(matches!(*state, DisposalState::Claimed));
            *state = DisposalState::Pending(disposal);
        }
    }
}

impl PartialEq for CheckpointCleanup {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for CheckpointCleanup {}

impl std::fmt::Debug for CheckpointCleanup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.0.state.lock();
        let status = match &*state {
            DisposalState::Pending(_) => "pending",
            DisposalState::Claimed => "claimed",
            DisposalState::Confirmed(_) => "confirmed",
        };
        let receipt = match &*state {
            DisposalState::Confirmed(receipt) => Some(receipt),
            _ => None,
        };
        formatter
            .debug_struct("CheckpointCleanup")
            .field("session", &self.session())
            .field("scope", &self.scope())
            .field("status", &status)
            .field("receipt", &receipt)
            .finish()
    }
}

#[cfg(test)]
static_assertions::assert_not_impl_any!(CheckpointDisposalClaim: Clone, Copy);
