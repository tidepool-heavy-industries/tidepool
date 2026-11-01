//! Source admission closes independently of lexical/native custody.
use super::NotebookGenerationId;
use parking_lot::Mutex;
use std::sync::Arc;
use tidepool_codegen::scope::ScopeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAdmissionPhase {
    Open,
    Fenced { attempt: u64 },
    Retired { successor: NotebookGenerationId },
    ScopeRetired,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceAdmissionError {
    #[error("source admission for scope {scope:?} is {phase:?}")]
    Closed {
        scope: ScopeId,
        phase: SourceAdmissionPhase,
    },
    #[error("source compiler work requires its owning runtime transaction")]
    MissingTransaction,
    #[error("source compiler transactions cannot borrow a foreign or nested transaction")]
    ForeignTransaction,
    #[error("source compiler transaction differs from the original runtime source owner")]
    DifferentOriginalSource,
    #[error("a source-neutral owner cannot admit original-source compiler work")]
    NeutralSourceOwner,
    #[error("source lexical lease belongs to a stale issuing epoch")]
    StaleSourceLease,
    #[error("source work has no live canonical target lease for scope {scope:?}")]
    MissingTargetLease { scope: ScopeId },
    #[error("source-dependent admission has no issuing world")]
    Unqualified,
    #[error("initial source publication is unavailable")]
    BootstrapUnavailable,
    #[error(
        "initial source publication retains {claims} active and {unconfirmed} unconfirmed actions"
    )]
    BootstrapBusy { claims: usize, unconfirmed: usize },
    #[error("source retirement attempt identity is exhausted")]
    Exhausted,
    #[error("source retirement attempt no longer owns its fence")]
    StaleFence,
    #[error("publication no longer retains its admitted prerequisite claim")]
    PublicationPrerequisiteReleased,
    #[error("source fence settlement did not commit its scoped reopen")]
    ReopenNotCommitted,
    #[error("source cutoff did not commit its scoped fence")]
    FenceNotCommitted,
    #[error("source admission for scope {scope:?} retains {count} unconfirmed actions")]
    Unconfirmed { scope: ScopeId, count: usize },
}

/// An additional issuer-owned admission check for the current compiler action.
/// The issuer retains any earned custody through its actual native END owner.
pub type SourceAdmissionHook = Arc<dyn Fn() -> Result<(), SourceAdmissionError> + Send + Sync>;

struct AdmissionState {
    next_attempt: u64,
    phase: SourceAdmissionPhase,
    claims: usize,
    unconfirmed: usize,
}
struct SourceAdmissionOwner {
    scope: ScopeId,
    prerequisite: Option<RuntimeSourceAdmission>,
    state: Mutex<AdmissionState>,
    settled: tokio::sync::Notify,
}

/// Issued by the canonical lexical-scope owner. A clone cannot reopen it.
#[derive(Clone)]
pub struct RuntimeSourceAdmission(Arc<SourceAdmissionOwner>);

impl RuntimeSourceAdmission {
    pub(super) fn new(scope: ScopeId, prerequisite: Option<Self>) -> Self {
        Self(Arc::new(SourceAdmissionOwner {
            scope,
            prerequisite,
            state: Mutex::new(AdmissionState {
                next_attempt: 0,
                phase: SourceAdmissionPhase::Open,
                claims: 0,
                unconfirmed: 0,
            }),
            settled: tokio::sync::Notify::new(),
        }))
    }
    pub fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn depends_on(&self, other: &Self) -> bool {
        self.same_owner(other)
            || self
                .0
                .prerequisite
                .as_ref()
                .is_some_and(|parent| parent.depends_on(other))
    }
    pub fn prerequisite(&self) -> Option<&Self> {
        self.0.prerequisite.as_ref()
    }

    /// Gate state alone is not source authority; canonical lease consumers also
    /// hold the issuing epochs through their synchronous reservation.
    #[cfg(test)]
    pub(crate) fn with_open_admission<T>(
        &self,
        admit: impl FnOnce() -> T,
    ) -> Result<T, SourceAdmissionError> {
        Self::with_open_admissions([self], admit)
    }

    pub(super) fn with_open_admissions<'a, T>(
        admissions: impl IntoIterator<Item = &'a Self>,
        admit: impl FnOnce() -> T,
    ) -> Result<T, SourceAdmissionError> {
        let gates = Self::ordered_admissions(admissions);
        let mut guards = Vec::new();
        for gate in &gates {
            let state = gate.0.state.lock();
            if state.unconfirmed != 0 {
                return Err(SourceAdmissionError::Unconfirmed {
                    scope: gate.0.scope,
                    count: state.unconfirmed,
                });
            }
            if state.phase != SourceAdmissionPhase::Open {
                return Err(SourceAdmissionError::Closed {
                    scope: gate.0.scope,
                    phase: state.phase,
                });
            }
            guards.push(state);
        }
        Ok(admit())
    }

    fn ordered_admissions<'a>(admissions: impl IntoIterator<Item = &'a Self>) -> Vec<Self> {
        fn collect(
            admission: &RuntimeSourceAdmission,
            gates: &mut Vec<RuntimeSourceAdmission>,
            metrics: &mut SourceTraversalMetrics,
        ) {
            if metrics.contains(gates, |gate| gate.same_owner(admission)) {
                return;
            }
            if let Some(parent) = admission.prerequisite() {
                metrics.edges(1);
                collect(parent, gates, metrics);
            }
            gates.push(admission.clone());
            metrics.node();
        }
        use tidepool_toolchain::timing::{HostWorkCounter as Counter, InvocationTiming};
        let timing = tidepool_toolchain::timing::host_work_is_observed()
            .then(|| InvocationTiming::start_scoped("runtime.source_gates", "traversal"));
        let mut metrics = SourceTraversalMetrics::new([
            Counter::GateDagNode,
            Counter::GateDagEdge,
            Counter::GateDagDuplicate,
            Counter::GateDagMembershipComparison,
        ]);
        let mut gates = Vec::new();
        for admission in admissions {
            collect(admission, &mut gates, &mut metrics);
        }
        // A total order also covers two unrelated source/target chains. A
        // recursive ancestor-only lock order would invert on overlapping DAGs.
        gates.sort_unstable_by_key(|gate| Arc::as_ptr(&gate.0) as usize);
        if let Some(timing) = timing {
            timing.finish(true);
        }
        gates
    }

    /// Records one actual source action before allocation. A retained claim
    /// permits its admitted action to finish; every new action earns a claim.
    #[cfg(test)]
    pub(crate) fn admit(&self) -> Result<RuntimeSourceClaim, SourceAdmissionError> {
        let prerequisite = self.0.prerequisite.as_ref().map(Self::admit).transpose()?;
        let mut claim = self.admit_local()?;
        claim.prerequisite = prerequisite.map(Box::new);
        Ok(claim)
    }

    fn admit_local(&self) -> Result<RuntimeSourceClaim, SourceAdmissionError> {
        let mut state = self.0.state.lock();
        if state.unconfirmed != 0 {
            return Err(SourceAdmissionError::Unconfirmed {
                scope: self.0.scope,
                count: state.unconfirmed,
            });
        }
        match state.phase {
            SourceAdmissionPhase::Open => {
                state.claims += 1;
                Ok(RuntimeSourceClaim {
                    owner: self.clone(),
                    prerequisite: None,
                    release_on_drop: true,
                })
            }
            phase => Err(SourceAdmissionError::Closed {
                scope: self.0.scope,
                phase,
            }),
        }
    }
    pub fn fence(&self) -> Result<RuntimeSourceFence, SourceAdmissionError> {
        self.fence_inner(false)
    }

    /// Compare the selected owner while canonical custody and this own gate
    /// remain locked. Commit must be the callback's last action. Active and
    /// uncertain claims remain visible to the retirement owner after cutoff.
    pub fn fence_with<E>(
        &self,
        source: &Arc<super::RuntimeOriginalSource>,
        compare: impl for<'a> FnOnce(RuntimeSourceFenceTransition<'a>) -> Result<(), E>,
    ) -> Result<Result<RuntimeSourceFence, SourceFenceTransitionFailure<E>>, SourceAdmissionError>
    {
        self.fence_compared(source, false, compare)
    }

    /// Reserve an idle publication target while comparing its actual owner.
    /// The callback runs under canonical issuer and own-gate custody, so it
    /// must not reacquire either. Refusal before commit leaves the gate open.
    pub fn fence_if_idle_with<E>(
        &self,
        source: &Arc<super::RuntimeOriginalSource>,
        compare: impl for<'a> FnOnce(RuntimeSourceFenceTransition<'a>) -> Result<(), E>,
    ) -> Result<Result<RuntimeSourceFence, SourceFenceTransitionFailure<E>>, SourceAdmissionError>
    {
        self.fence_compared(source, true, compare)
    }

    fn fence_compared<E>(
        &self,
        source: &Arc<super::RuntimeOriginalSource>,
        require_idle: bool,
        compare: impl for<'a> FnOnce(RuntimeSourceFenceTransition<'a>) -> Result<(), E>,
    ) -> Result<Result<RuntimeSourceFence, SourceFenceTransitionFailure<E>>, SourceAdmissionError>
    {
        if !source.source_admission().same_owner(self) {
            return Err(SourceAdmissionError::StaleSourceLease);
        }
        super::RuntimeOriginalSource::with_sources_and_targets([source.clone()], [], |_, _| {
            let mut state = self.0.state.lock();
            if state.phase != SourceAdmissionPhase::Open {
                return Err(SourceAdmissionError::Closed {
                    scope: self.0.scope,
                    phase: state.phase,
                });
            }
            if require_idle && (state.claims != 0 || state.unconfirmed != 0) {
                return Err(SourceAdmissionError::BootstrapBusy {
                    claims: state.claims,
                    unconfirmed: state.unconfirmed,
                });
            }
            let attempt = state.next_attempt;
            let next_attempt = attempt
                .checked_add(1)
                .ok_or(SourceAdmissionError::Exhausted)?;
            let cutoff = ScopedSourceFence {
                state: &mut state,
                attempt,
                next_attempt,
            };
            let outcome = compare(RuntimeSourceFenceTransition {
                state: &mut *cutoff.state,
                attempt,
                next_attempt,
            });
            let committed = cutoff.state.phase == SourceAdmissionPhase::Fenced { attempt };
            match (outcome, committed) {
                (Ok(()), true) => Ok(Ok(RuntimeSourceFence {
                    owner: self.clone(),
                    attempt,
                })),
                (Ok(()), false) => Err(SourceAdmissionError::FenceNotCommitted),
                (Err(error), false) => Ok(Err(SourceFenceTransitionFailure::Refused(error))),
                (Err(error), true) => Ok(Err(SourceFenceTransitionFailure::Unconfirmed {
                    fence: RuntimeSourceFence {
                        owner: self.clone(),
                        attempt,
                    },
                    error,
                })),
            }
        })
    }
    /// Publication cannot expose its target while a source action is active.
    /// Busy refusal leaves the existing phase untouched under this same lock.
    pub fn fence_if_idle(&self) -> Result<RuntimeSourceFence, SourceAdmissionError> {
        self.fence_inner(true)
    }
    fn fence_inner(&self, require_idle: bool) -> Result<RuntimeSourceFence, SourceAdmissionError> {
        let mut state = self.0.state.lock();
        if state.phase != SourceAdmissionPhase::Open {
            return Err(SourceAdmissionError::Closed {
                scope: self.0.scope,
                phase: state.phase,
            });
        }
        if require_idle && (state.claims != 0 || state.unconfirmed != 0) {
            return Err(SourceAdmissionError::BootstrapBusy {
                claims: state.claims,
                unconfirmed: state.unconfirmed,
            });
        }
        let attempt = state.next_attempt;
        state.next_attempt = attempt
            .checked_add(1)
            .ok_or(SourceAdmissionError::Exhausted)?;
        state.phase = SourceAdmissionPhase::Fenced { attempt };
        Ok(RuntimeSourceFence {
            owner: self.clone(),
            attempt,
        })
    }

    pub(super) fn retire_scope(&self, scope: ScopeId) {
        if self.0.scope == scope {
            self.0.state.lock().phase = SourceAdmissionPhase::ScopeRetired;
            self.0.settled.notify_waiters();
        }
    }
}
impl std::fmt::Debug for RuntimeSourceAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeSourceAdmission")
            .field("scope", &self.0.scope)
            .finish_non_exhaustive()
    }
}
impl PartialEq for RuntimeSourceAdmission {
    fn eq(&self, other: &Self) -> bool {
        self.same_owner(other)
    }
}
impl Eq for RuntimeSourceAdmission {}

#[must_use]
pub(crate) struct RuntimeSourceClaim {
    owner: RuntimeSourceAdmission,
    prerequisite: Option<Box<RuntimeSourceClaim>>,
    release_on_drop: bool,
}
impl RuntimeSourceClaim {
    /// The native owner could not prove END. Keep the admitted obligation in
    /// the same gate; losing the waiter is not confirmed resource release.
    pub fn retain_unconfirmed(mut self) {
        self.release_on_drop = false;
        {
            let mut state = self.owner.0.state.lock();
            state.claims -= 1;
            state.unconfirmed += 1;
        }
        self.owner.0.settled.notify_waiters();
        if let Some(prerequisite) = self.prerequisite.take() {
            prerequisite.retain_unconfirmed();
        }
    }
}
impl Drop for RuntimeSourceClaim {
    fn drop(&mut self) {
        if self.release_on_drop {
            self.owner.0.state.lock().claims -= 1;
            self.owner.0.settled.notify_waiters();
        }
    }
}

/// Local diagnostic counts, flushed once into the existing opt-in observer.
/// Identity tests and traversal order are identical when observation is absent.
pub(super) struct SourceTraversalMetrics {
    observed: bool,
    counters: [tidepool_toolchain::timing::HostWorkCounter; 4],
    counts: [u64; 4],
}

impl SourceTraversalMetrics {
    pub(super) fn new(counters: [tidepool_toolchain::timing::HostWorkCounter; 4]) -> Self {
        Self {
            observed: tidepool_toolchain::timing::host_work_is_observed(),
            counters,
            counts: [0; 4],
        }
    }

    pub(super) fn contains<T>(
        &mut self,
        values: &[T],
        mut matches: impl FnMut(&T) -> bool,
    ) -> bool {
        if !self.observed {
            return values.iter().any(matches);
        }
        let found = values.iter().any(|value| {
            self.counts[3] += 1;
            matches(value)
        });
        self.counts[2] += u64::from(found);
        found
    }

    pub(super) fn node(&mut self) {
        if self.observed {
            self.counts[0] += 1;
        }
    }

    pub(super) fn edges(&mut self, count: usize) {
        if self.observed {
            self.counts[1] += count as u64;
        }
    }
}

impl Drop for SourceTraversalMetrics {
    fn drop(&mut self) {
        if self.observed {
            for (counter, count) in self.counters.into_iter().zip(self.counts) {
                tidepool_toolchain::timing::record_host_work(counter, count);
            }
        }
    }
}

/// Affine custody for one source action. Gate identity does not replace the
/// exact original and lexical-target facts retained by that action.
#[derive(Default)]
struct AdmittedSourceAction {
    claims: Vec<RuntimeSourceClaim>,
    sources: Vec<Arc<super::RuntimeOriginalSource>>,
    targets: Vec<Arc<super::RuntimeLexicalScopeLease>>,
}

impl AdmittedSourceAction {
    /// Called under the canonical issuer reads. Refusal or unwind drops only
    /// this delta; an existing admitted action remains unchanged.
    fn stage_extension(
        &self,
        sources: &[Arc<super::RuntimeOriginalSource>],
        targets: &[Arc<super::RuntimeLexicalScopeLease>],
    ) -> Result<Self, SourceAdmissionError> {
        let mut delta = Self::default();
        for source in sources {
            let gate = source.source_admission();
            if !self
                .claims
                .iter()
                .chain(&delta.claims)
                .any(|claim| claim.owner.same_owner(gate))
            {
                delta.claims.push(gate.admit_local()?);
            }
            if !self.sources.iter().any(|held| Arc::ptr_eq(held, source)) {
                delta.sources.push(source.clone());
            }
        }
        for target in targets {
            if !self.targets.iter().any(|held| Arc::ptr_eq(held, target)) {
                delta.targets.push(target.clone());
            }
        }
        Ok(delta)
    }

    /// Commit only after the caller's final canonical validation. Prepare all
    /// allocation before moving any claim or fact into the existing action.
    fn commit_extension(&mut self, mut delta: Self) {
        self.claims.reserve(delta.claims.len());
        self.sources.reserve(delta.sources.len());
        self.targets.reserve(delta.targets.len());
        #[cfg(test)]
        tests::source_action_before_commit();
        self.claims.append(&mut delta.claims);
        self.sources.append(&mut delta.sources);
        self.targets.append(&mut delta.targets);
    }

    fn retain_unconfirmed(self) {
        for source in &self.sources {
            source.retain_unconfirmed_source_custody();
        }
        for target in &self.targets {
            target.retain_unconfirmed_source_custody();
        }
        for claim in self.claims {
            claim.retain_unconfirmed();
        }
    }
}

/// One actual source action retains every exact ancestor even when scopes
/// share a gate. Issued only by a validated canonical lexical lease.
pub struct RuntimeSourceLeaseClaim {
    action: AdmittedSourceAction,
}
impl RuntimeSourceLeaseClaim {
    pub(super) fn admit(
        sources: &[Arc<super::RuntimeOriginalSource>],
        leases: &[Arc<super::RuntimeLexicalScopeLease>],
    ) -> Result<Self, SourceAdmissionError> {
        Ok(Self {
            action: AdmittedSourceAction::default().stage_extension(sources, leases)?,
        })
    }

    pub fn retain_unconfirmed(self) {
        self.action.retain_unconfirmed();
    }

    /// Transfer this actual admitted action into publication custody. A
    /// visibility view can observe this claim but cannot prolong its authority.
    pub fn for_publication(self) -> RuntimeSourcePublicationPrerequisite {
        let witness = Arc::new(PublicationClaimWitness {
            active: std::sync::atomic::AtomicBool::new(true),
            gates: self
                .action
                .claims
                .iter()
                .map(|claim| claim.owner.clone())
                .collect(),
        });
        RuntimeSourcePublicationPrerequisite {
            action: Some(self.action),
            witness,
        }
    }
}

/// Publication retains its exact admitted prerequisite action until settlement.
/// A weak observation of this owner cannot retain or recreate the action.
pub struct RuntimeSourcePublicationPrerequisite {
    action: Option<AdmittedSourceAction>,
    witness: Arc<PublicationClaimWitness>,
}

struct PublicationClaimWitness {
    active: std::sync::atomic::AtomicBool,
    gates: Vec<RuntimeSourceAdmission>,
}

impl RuntimeSourcePublicationPrerequisite {
    pub fn retain_unconfirmed(mut self) {
        self.revoke();
        if let Some(action) = self.action.take() {
            action.retain_unconfirmed();
        }
    }

    fn revoke(&self) {
        self.witness
            .active
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

impl Drop for RuntimeSourcePublicationPrerequisite {
    fn drop(&mut self) {
        // Revoke before the actual claim's Drop can wait for a gate. An
        // observer that upgraded the weak witness must still check `active`
        // while holding every gate, and cannot borrow another action's claim.
        self.revoke();
    }
}

/// Affine retirement attempt. Abandonment keeps admission fenced.
#[must_use]
pub struct RuntimeSourceFence {
    owner: RuntimeSourceAdmission,
    attempt: u64,
}

/// Immutable evidence issued only after the actual fence commits retirement.
/// The actor separately binds this source fact to its exact execution/control.
#[derive(Clone, Debug)]
pub struct RuntimeSourceRetirementProof {
    owner: RuntimeSourceAdmission,
    successor: NotebookGenerationId,
    checked_return: Option<super::RuntimeCheckedReturnOwner>,
}

impl RuntimeSourceRetirementProof {
    pub(super) fn checked_return(&self) -> Option<&super::RuntimeCheckedReturnOwner> {
        self.checked_return.as_ref()
    }

    pub fn successor(&self) -> NotebookGenerationId {
        self.successor
    }

    pub(super) fn validate_current(
        &self,
        original: &RuntimeSourceAdmission,
    ) -> Result<(), SourceAdmissionError> {
        self.with_current(original, || ())
    }

    pub(super) fn with_current<T>(
        &self,
        original: &RuntimeSourceAdmission,
        action: impl FnOnce() -> T,
    ) -> Result<T, SourceAdmissionError> {
        if !self.owner.same_owner(original) {
            return Err(SourceAdmissionError::DifferentOriginalSource);
        }
        let state = self.owner.0.state.lock();
        if state.phase
            != (SourceAdmissionPhase::Retired {
                successor: self.successor,
            })
        {
            return Err(SourceAdmissionError::Closed {
                scope: self.owner.0.scope,
                phase: state.phase,
            });
        }
        Ok(action())
    }
}

/// Publication may observe its exact held fence without reopening or retiring it.
#[derive(Clone)]
pub struct RuntimeSourcePublicationView {
    owner: RuntimeSourceAdmission,
    attempt: u64,
    prerequisite: Option<std::sync::Weak<PublicationClaimWitness>>,
}

impl RuntimeSourcePublicationView {
    pub(super) fn with_current<T>(
        &self,
        lease: &Arc<super::RuntimeLexicalScopeLease>,
        action: impl FnOnce() -> T,
    ) -> Result<T, SourceAdmissionError> {
        self.with_current_state(lease, |_| Ok(action()))
    }

    fn with_current_state<T>(
        &self,
        lease: &Arc<super::RuntimeLexicalScopeLease>,
        action: impl FnOnce(&mut AdmissionState) -> Result<T, SourceAdmissionError>,
    ) -> Result<T, SourceAdmissionError> {
        if !lease.source_admission().same_owner(&self.owner) {
            return Err(SourceAdmissionError::StaleFence);
        }
        super::RuntimeOriginalSource::with_sources_and_targets([], [lease.clone()], |sources, _| {
            let gates = RuntimeSourceAdmission::ordered_admissions(
                sources.iter().map(|source| source.source_admission()),
            );
            // Keep every prerequisite stable through the actual publication
            // transition. An earned claim may finish behind a later fence, but
            // an independent action's uncertain cleanup must prevent publication.
            let mut guards = gates
                .iter()
                .map(|gate| gate.0.state.lock())
                .collect::<Vec<_>>();
            let own = gates
                .iter()
                .position(|gate| gate.same_owner(&self.owner))
                .ok_or(SourceAdmissionError::StaleFence)?;
            let prerequisite = self
                .prerequisite
                .as_ref()
                .map(|witness| {
                    witness
                        .upgrade()
                        .filter(|held| held.active.load(std::sync::atomic::Ordering::Acquire))
                        .ok_or(SourceAdmissionError::PublicationPrerequisiteReleased)
                })
                .transpose()?;
            let state = &guards[own];
            if state.phase
                != (SourceAdmissionPhase::Fenced {
                    attempt: self.attempt,
                })
            {
                return Err(SourceAdmissionError::StaleFence);
            }
            for (index, (gate, state)) in gates.iter().zip(&guards).enumerate() {
                if state.unconfirmed != 0 {
                    return Err(SourceAdmissionError::Unconfirmed {
                        scope: gate.0.scope,
                        count: state.unconfirmed,
                    });
                }
                if index != own
                    && !matches!(state.phase, SourceAdmissionPhase::Open)
                    && !(matches!(state.phase, SourceAdmissionPhase::Fenced { .. })
                        && prerequisite.as_ref().is_some_and(|held| {
                            held.gates.iter().any(|claimed| claimed.same_owner(gate))
                        }))
                {
                    return Err(SourceAdmissionError::Closed {
                        scope: gate.0.scope,
                        phase: state.phase,
                    });
                }
            }
            if state.claims != 0 {
                return Err(SourceAdmissionError::BootstrapBusy {
                    claims: state.claims,
                    unconfirmed: 0,
                });
            }
            action(&mut guards[own])
        })
    }
}

/// A refusal before cutoff differs from a callback that failed after cutoff.
/// The latter returns the same newly issued fence with its primary error.
pub enum SourceFenceTransitionFailure<E> {
    Refused(E),
    Unconfirmed { fence: RuntimeSourceFence, error: E },
}

impl<E: std::fmt::Debug> std::fmt::Debug for SourceFenceTransitionFailure<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(error) => f.debug_tuple("Refused").field(error).finish(),
            Self::Unconfirmed { fence, error } => f
                .debug_struct("Unconfirmed")
                .field("scope", &fence.owner.0.scope)
                .field("attempt", &fence.attempt)
                .field("error", error)
                .finish(),
        }
    }
}

/// Borrowed transition of the existing gate. No independent phase flag can
/// claim a cutoff that the owning gate did not commit.
pub struct RuntimeSourceFenceTransition<'a> {
    state: &'a mut AdmissionState,
    attempt: u64,
    next_attempt: u64,
}

impl RuntimeSourceFenceTransition<'_> {
    pub fn commit(self) {
        self.state.next_attempt = self.next_attempt;
        self.state.phase = SourceAdmissionPhase::Fenced {
            attempt: self.attempt,
        };
    }
}

struct ScopedSourceFence<'a> {
    state: &'a mut AdmissionState,
    attempt: u64,
    next_attempt: u64,
}

impl Drop for ScopedSourceFence<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.state.next_attempt = self.next_attempt;
            self.state.phase = SourceAdmissionPhase::Fenced {
                attempt: self.attempt,
            };
        }
    }
}

/// Evidence that only this own gate reopened. Ancestor gates may still refuse
/// fresh work; this value grants no source admission.
#[derive(Debug)]
pub struct OwnSourceFenceReopened {
    owner: RuntimeSourceAdmission,
    attempt: u64,
}

/// Issued only by the actual publication confirmation transition.
#[derive(Debug)]
pub struct ConfirmedSourcePublication {
    reopened: OwnSourceFenceReopened,
}

impl ConfirmedSourcePublication {
    pub(super) fn matches(&self, owner: &RuntimeSourceAdmission, attempt: u64) -> bool {
        self.reopened.matches(owner, attempt)
    }
}

impl OwnSourceFenceReopened {
    pub(super) fn matches(&self, owner: &RuntimeSourceAdmission, attempt: u64) -> bool {
        self.owner.same_owner(owner) && self.attempt == attempt
    }

    pub(super) fn discard_unpublished(&self) -> Result<(), SourceAdmissionError> {
        let mut state = self.owner.0.state.lock();
        if state.phase != SourceAdmissionPhase::Open
            || state.next_attempt
                != self
                    .attempt
                    .checked_add(1)
                    .ok_or(SourceAdmissionError::Exhausted)?
        {
            return Err(SourceAdmissionError::StaleFence);
        }
        if state.claims != 0 || state.unconfirmed != 0 {
            return Err(SourceAdmissionError::BootstrapBusy {
                claims: state.claims,
                unconfirmed: state.unconfirmed,
            });
        }
        state.phase = SourceAdmissionPhase::ScopeRetired;
        drop(state);
        self.owner.0.settled.notify_waiters();
        Ok(())
    }
}

/// A synchronous view of the existing locked fence. Its owner compares its
/// publication state before committing, without reacquiring a source gate.
pub struct RuntimeSourceReopen<'a> {
    state: &'a mut AdmissionState,
    committed: &'a mut bool,
}
impl RuntimeSourceReopen<'_> {
    pub fn commit(self) {
        self.state.phase = SourceAdmissionPhase::Open;
        *self.committed = true;
    }
}

struct ScopedReopen<'a> {
    state: &'a mut AdmissionState,
    original: SourceAdmissionPhase,
    committed: bool,
    accepted: bool,
}
impl ScopedReopen<'_> {
    fn settle<E>(
        state: &mut AdmissionState,
        owner: &RuntimeSourceAdmission,
        attempt: u64,
        settle: impl for<'a> FnOnce(RuntimeSourceReopen<'a>) -> Result<(), E>,
    ) -> Result<Result<OwnSourceFenceReopened, E>, SourceAdmissionError> {
        let original = state.phase;
        let mut scoped = ScopedReopen {
            state,
            original,
            committed: false,
            accepted: false,
        };
        let result = settle(RuntimeSourceReopen {
            state: &mut *scoped.state,
            committed: &mut scoped.committed,
        });
        match result {
            Ok(()) if scoped.committed => {
                scoped.accepted = true;
                Ok(Ok(OwnSourceFenceReopened {
                    owner: owner.clone(),
                    attempt,
                }))
            }
            Ok(_) => Err(SourceAdmissionError::ReopenNotCommitted),
            Err(error) => Ok(Err(error)),
        }
    }
}
impl Drop for ScopedReopen<'_> {
    fn drop(&mut self) {
        if !self.accepted {
            self.state.phase = self.original;
        }
    }
}
impl RuntimeSourceFence {
    pub(super) fn reservation_for(
        &self,
        lease: &super::RuntimeLexicalScopeLease,
    ) -> Result<u64, SourceAdmissionError> {
        if !lease.source_admission().same_owner(&self.owner)
            || self.owner.0.state.lock().phase
                != (SourceAdmissionPhase::Fenced {
                    attempt: self.attempt,
                })
        {
            return Err(SourceAdmissionError::StaleFence);
        }
        Ok(self.attempt)
    }

    pub fn publication_view(
        &self,
        prerequisite: Option<&RuntimeSourcePublicationPrerequisite>,
    ) -> RuntimeSourcePublicationView {
        RuntimeSourcePublicationView {
            owner: self.owner.clone(),
            attempt: self.attempt,
            prerequisite: prerequisite.map(|held| Arc::downgrade(&held.witness)),
        }
    }

    /// Confirm publication under the exact target's canonical source DAG.
    /// Prerequisite claims earned by the publication owner may finish while
    /// fenced, but uncertain or retired prerequisites refuse confirmation.
    /// The callback follows the same scoped-commit rules as `reopen_with`.
    pub fn confirm_publication_with<E>(
        self,
        lease: &Arc<super::RuntimeLexicalScopeLease>,
        prerequisite: Option<&RuntimeSourcePublicationPrerequisite>,
        settle: impl for<'a> FnOnce(RuntimeSourceReopen<'a>) -> Result<(), E>,
    ) -> Result<Result<ConfirmedSourcePublication, E>, SourceAdmissionError> {
        self.publication_view(prerequisite)
            .with_current_state(lease, |state| {
                ScopedReopen::settle(state, &self.owner, self.attempt, settle)
            })
            .map(|result| result.map(|reopened| ConfirmedSourcePublication { reopened }))
    }

    pub fn unconfirmed_claims(&self) -> usize {
        self.owner.0.state.lock().unconfirmed
    }
    pub fn pending_claims(&self) -> usize {
        let state = self.owner.0.state.lock();
        state.claims + state.unconfirmed
    }
    pub async fn wait_for_claims(&self) -> Result<(), SourceAdmissionError> {
        loop {
            let settled = self.owner.0.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            {
                let state = self.owner.0.state.lock();
                if state.unconfirmed != 0 {
                    return Err(SourceAdmissionError::Unconfirmed {
                        scope: self.owner.0.scope,
                        count: state.unconfirmed,
                    });
                }
                if state.claims == 0 {
                    return Ok(());
                }
            }
            settled.await;
        }
    }
    /// Test-only convenience for an unconditional reopen under the issuing
    /// lease. Production reopening must present its publication compare through
    /// [`Self::reopen_with`]; this wrapper exists so tests can settle without a
    /// compare while still running the canonical custody checks.
    #[cfg(test)]
    pub fn reopen(
        self,
        source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<(), SourceAdmissionError> {
        self.reopen_with(source, |reopen| {
            reopen.commit();
            Ok::<_, ()>(())
        })
        .map(|settled| {
            settled.expect("an unconditional commit settles the fence");
        })
    }
    /// Validate exact canonical custody before taking this own gate. The
    /// callback may hold its actual publication compare guard through commit.
    /// No issuer/ancestor gate may be acquired inside it. Error, panic or a
    /// missing commit leaves the fence closed. Commit must be its last action.
    /// Borrow cleanup custody: dropping a last source claim or lexical owner in
    /// the callback, including during unwind, can reacquire these held locks.
    /// Success reopens only this gate; future work admits the full source chain.
    pub fn reopen_with<E>(
        self,
        source: &Arc<super::RuntimeOriginalSource>,
        settle: impl for<'a> FnOnce(RuntimeSourceReopen<'a>) -> Result<(), E>,
    ) -> Result<Result<OwnSourceFenceReopened, E>, SourceAdmissionError> {
        if !source.source_admission().same_owner(&self.owner) {
            return Err(SourceAdmissionError::StaleFence);
        }
        super::RuntimeOriginalSource::with_sources_and_targets([source.clone()], [], |_, _| {
            let mut state = self.owner.0.state.lock();
            let original = SourceAdmissionPhase::Fenced {
                attempt: self.attempt,
            };
            if state.phase != original {
                return Err(SourceAdmissionError::StaleFence);
            }
            if state.unconfirmed != 0 {
                return Err(SourceAdmissionError::Unconfirmed {
                    scope: self.owner.0.scope,
                    count: state.unconfirmed,
                });
            }
            ScopedReopen::settle(&mut state, &self.owner, self.attempt, settle)
        })
    }
    /// Refusal precedes mutation and returns this exact attempt for explicit
    /// owner reconciliation. It never reopens admission or retries retirement.
    pub fn retire(
        self,
        successor: NotebookGenerationId,
    ) -> Result<RuntimeSourceRetirementProof, (Self, SourceAdmissionError)> {
        self.retire_with_checked_return(successor, None)
    }

    /// Seal the exact pre-cutoff return owner only when this fence retires.
    pub fn retire_with_checked_return(
        self,
        successor: NotebookGenerationId,
        checked_return: Option<super::RuntimeCheckedReturnOwner>,
    ) -> Result<RuntimeSourceRetirementProof, (Self, SourceAdmissionError)> {
        let retire = |grant: Option<super::admission::CheckedReturnGrant<'_>>| {
            let mut state = self.owner.0.state.lock();
            self.validate_settlement(&state, SourceAdmissionPhase::Retired { successor })?;
            let proof = RuntimeSourceRetirementProof {
                owner: self.owner.clone(),
                successor,
                checked_return: checked_return.clone(),
            };
            // The item/prefix/private and source guards exclude observation of
            // either half. Grant insertion is infallible before source mutation.
            if let Some(grant) = grant {
                grant.commit(proof.clone());
            }
            state.phase = SourceAdmissionPhase::Retired { successor };
            Ok(proof)
        };
        let result = match &checked_return {
            Some(selected) => {
                selected.with_retirement_grant(&self.owner, |grant| retire(Some(grant)))
            }
            None => retire(None),
        };
        result.map_err(|error| (self, error))
    }
    fn settle(&self, phase: SourceAdmissionPhase) -> Result<(), SourceAdmissionError> {
        let mut state = self.owner.0.state.lock();
        self.validate_settlement(&state, phase)?;
        state.phase = phase;
        Ok(())
    }

    fn validate_settlement(
        &self,
        state: &AdmissionState,
        phase: SourceAdmissionPhase,
    ) -> Result<(), SourceAdmissionError> {
        if state.phase
            != (SourceAdmissionPhase::Fenced {
                attempt: self.attempt,
            })
        {
            return Err(SourceAdmissionError::StaleFence);
        }
        if state.unconfirmed != 0 {
            return Err(SourceAdmissionError::Unconfirmed {
                scope: self.owner.0.scope,
                count: state.unconfirmed,
            });
        }
        if matches!(phase, SourceAdmissionPhase::Retired { .. }) && state.claims != 0 {
            return Err(SourceAdmissionError::Closed {
                scope: self.owner.0.scope,
                phase: state.phase,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{PersistentSession, SessionError};
    use proptest::prelude::*;

    thread_local! {
        static PANIC_BEFORE_SOURCE_ACTION_COMMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn source_action_before_commit() {
        PANIC_BEFORE_SOURCE_ACTION_COMMIT.with(|fault| {
            assert!(!fault.replace(false), "source action delta commit fault");
        });
    }

    #[test]
    fn unpublished_notebook_abandonment_closes_source_before_first_installer() {
        let mut session = PersistentSession::new(None, 1024);
        let provisional = session.mint_unpublished_notebook_scope(None).unwrap();
        let held = provisional.lease().clone();
        let source = held.original_source().clone();
        assert!(held.admit_source().is_ok());
        drop(provisional);
        assert!(
            held.validate_lexical_issuer().is_ok(),
            "a retained native target is not physical cleanup"
        );
        assert!(matches!(
            held.admit_source(),
            Err(SourceAdmissionError::Closed {
                phase: SourceAdmissionPhase::ScopeRetired,
                ..
            })
        ));
        let entered = std::cell::Cell::new(false);
        let result = session.with_source_compiler_transaction(
            source,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                session
                    .admit_source_work_in(held.scope())
                    .map(|_| entered.set(true))
            },
        );
        let settled = result.unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        assert!(matches!(
            settled.into_outcome().action,
            Err(SourceAdmissionError::Closed {
                phase: SourceAdmissionPhase::ScopeRetired,
                ..
            })
        ));
        assert!(!entered.get());
    }

    #[test]
    fn reserved_notebook_requires_exact_settlement_and_never_auto_retires() {
        let mut session = PersistentSession::new(None, 1024);
        let first = session.mint_unpublished_notebook_scope(None).unwrap();
        let first_lease = first.lease().clone();
        let second = session.mint_unpublished_notebook_scope(None).unwrap();
        let second_lease = second.lease().clone();
        let second_fence = second_lease.source_admission().fence_if_idle().unwrap();
        let (first, error) = first.into_reserved(&second_fence).err().unwrap();
        assert_eq!(error, SourceAdmissionError::StaleFence);
        assert!(first_lease.admit_source().is_ok());
        let first_fence = first_lease.source_admission().fence_if_idle().unwrap();
        let mut first = first
            .into_reserved(&first_fence)
            .unwrap_or_else(|(_, error)| panic!("{error}"));
        let mut second = second
            .into_reserved(&second_fence)
            .unwrap_or_else(|(_, error)| panic!("{error}"));
        let reopened = second_fence
            .reopen_with(second_lease.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            first.close_reopened_source(&reopened),
            Err(SourceAdmissionError::StaleFence)
        );
        second.close_reopened_source(&reopened).unwrap();
        assert!(matches!(
            second_lease.admit_source(),
            Err(SourceAdmissionError::Closed {
                phase: SourceAdmissionPhase::ScopeRetired,
                ..
            })
        ));
        drop(first);
        assert!(
            matches!(
                first_lease.admit_source(),
                Err(SourceAdmissionError::Closed {
                    phase: SourceAdmissionPhase::Fenced { .. },
                    ..
                })
            ),
            "reserved custody Drop cannot retire an uncertain publication"
        );
        let reopened = first_fence
            .reopen_with(first_lease.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        drop(reopened);
        assert!(first_lease.admit_source().is_ok());
    }

    #[test]
    fn transaction_extension_refusal_preserves_prior_action_and_hook() {
        for refuse_first_hook in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let original_lease = session.mint_notebook_scope_with_lease(None).unwrap();
            let original = original_lease.original_source().clone();
            let target = session.mint_notebook_scope_with_lease(None).unwrap();
            let target_gate = target.source_admission().clone();
            let target_observation = Arc::downgrade(&target);
            let delta_parent = session.mint_notebook_scope_with_lease(None).unwrap();
            let delta_target = session
                .mint_notebook_scope_with_lease(Some(delta_parent.clone()))
                .unwrap();
            let late_fence = delta_target.source_admission().fence().unwrap();
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let hook_calls = calls.clone();
            let hook: SourceAdmissionHook = Arc::new(move || {
                let call = hook_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if refuse_first_hook && call == 0 {
                    Err(SourceAdmissionError::BootstrapUnavailable)
                } else {
                    Ok(())
                }
            });
            let expected_calls = if refuse_first_hook { 2 } else { 1 };
            let sink_observation = std::cell::RefCell::new(None);
            let settled = original
                .with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    Some(hook),
                    |close| {
                        let released = target_observation.upgrade().is_none();
                        let pending = target_gate
                            .fence_if_idle()
                            .map(|fence| fence.pending_claims());
                        *sink_observation.borrow_mut() = Some((close, released, pending));
                    },
                    |transaction, _| {
                        let first = transaction.admit(Some(target.clone()));
                        if refuse_first_hook {
                            assert_eq!(first, Err(SourceAdmissionError::BootstrapUnavailable));
                            let idle = target.source_admission().fence_if_idle().unwrap();
                            idle.reopen(target.original_source()).unwrap();
                            transaction.admit(Some(target.clone())).unwrap();
                        } else {
                            first.unwrap();
                        }
                        drop(target);
                        assert!(matches!(
                            original.source_admission().fence_if_idle(),
                            Err(SourceAdmissionError::BootstrapBusy {
                                claims: 1,
                                unconfirmed: 0
                            })
                        ));
                        assert!(matches!(
                            transaction.admit(Some(delta_target.clone())),
                            Err(SourceAdmissionError::Closed { scope, .. })
                                if scope == delta_target.scope()
                        ));
                        // The independent gate/fence owner observes the whole
                        // refused delta released, while the prior action stays busy.
                        let idle = delta_parent.source_admission().fence_if_idle().unwrap();
                        assert_eq!(idle.pending_claims(), 0);
                        idle.reopen(delta_parent.original_source()).unwrap();
                        assert_eq!(late_fence.pending_claims(), 0);
                        assert!(matches!(
                            target_gate.fence_if_idle(),
                            Err(SourceAdmissionError::BootstrapBusy {
                                claims: 1,
                                unconfirmed: 0
                            })
                        ));
                        assert!(target_observation.upgrade().is_some());
                        assert_eq!(
                            calls.load(std::sync::atomic::Ordering::SeqCst),
                            expected_calls
                        );
                        late_fence.reopen(delta_target.original_source()).unwrap();
                        transaction.admit(Some(delta_target.clone())).unwrap();
                        transaction.admit(None).unwrap();
                        assert_eq!(
                            calls.load(std::sync::atomic::Ordering::SeqCst),
                            expected_calls
                        );
                    },
                )
                .unwrap();
            assert_eq!(
                settled.close(),
                &crate::CompilerTransactionClose::NotStarted
            );
            let (close, released, pending) = sink_observation.into_inner().unwrap();
            assert_eq!(close, crate::CompilerTransactionClose::NotStarted);
            assert!(released);
            assert_eq!(pending, Ok(0));
        }
    }

    #[test]
    fn transaction_extension_unwind_drops_only_staged_delta_custody() {
        let mut session = PersistentSession::new(None, 1024);
        let original_lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let original = original_lease.original_source().clone();
        let prior = session.mint_notebook_scope_with_lease(None).unwrap();
        let prior_gate = prior.source_admission().clone();
        let prior_observation = Arc::downgrade(&prior);
        let delta_parent = session.mint_notebook_scope_with_lease(None).unwrap();
        let delta_target = session
            .mint_notebook_scope_with_lease(Some(delta_parent.clone()))
            .unwrap();
        let delta_observation = Arc::downgrade(&delta_target);
        let sink_observation = std::cell::RefCell::new(None);
        let settled = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |close| {
                    *sink_observation.borrow_mut() = Some((
                        close,
                        prior_observation.upgrade().is_none(),
                        delta_observation.upgrade().is_none(),
                    ));
                },
                |transaction, _| {
                    transaction.admit(Some(prior)).unwrap();
                    PANIC_BEFORE_SOURCE_ACTION_COMMIT.with(|fault| fault.set(true));
                    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        transaction.admit(Some(delta_target.clone()))
                    }));
                    assert!(unwind.is_err());
                    for lease in [&delta_parent, &delta_target] {
                        let idle = lease.source_admission().fence_if_idle().unwrap();
                        assert_eq!(idle.pending_claims(), 0);
                        idle.reopen(lease.original_source()).unwrap();
                    }
                    drop(delta_target);
                    assert!(delta_observation.upgrade().is_none());
                    assert!(matches!(
                        prior_gate.fence_if_idle(),
                        Err(SourceAdmissionError::BootstrapBusy {
                            claims: 1,
                            unconfirmed: 0
                        })
                    ));
                    assert!(prior_observation.upgrade().is_some());
                    transaction.admit(None).unwrap();
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        let (close, prior_released, delta_released) = sink_observation.into_inner().unwrap();
        assert_eq!(close, crate::CompilerTransactionClose::NotStarted);
        assert!(prior_released && delta_released);
    }

    #[test]
    fn shared_gate_actions_retain_distinct_originals_and_targets() {
        for compiler in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let parent = session.mint_notebook_scope_with_lease(None).unwrap();
            let first_scope = session.mint_scope(parent.scope()).unwrap();
            let first = session.adopt_initial_notebook_scope(first_scope).unwrap();
            let second_scope = session.mint_scope(parent.scope()).unwrap();
            let second = session.adopt_initial_notebook_scope(second_scope).unwrap();
            assert!(!Arc::ptr_eq(
                first.original_source(),
                second.original_source()
            ));
            assert!(first
                .source_admission()
                .same_owner(second.source_admission()));
            let first_source = Arc::downgrade(first.original_source());
            let second_source = Arc::downgrade(second.original_source());
            let first_target = Arc::downgrade(&first);
            let second_target = Arc::downgrade(&second);
            if compiler {
                let original = parent.original_source().clone();
                let close_observation = std::cell::Cell::new(None);
                let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = original.with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        |close| {
                            close_observation.set(Some((
                                close,
                                parent.source_admission().0.state.lock().unconfirmed,
                            )));
                        },
                        |transaction, _| -> () {
                            transaction.admit(Some(first)).unwrap();
                            transaction.admit(Some(second)).unwrap();
                            panic!("admitted shared-gate targets unwind");
                        },
                    );
                }));
                assert!(unwind.is_err());
                assert_eq!(
                    close_observation.take(),
                    Some((crate::CompilerTransactionClose::NotStarted, 1))
                );
            } else {
                // Source-only issuance isolates original custody from target
                // custody: no lexical target can accidentally keep either alive.
                let claim = super::super::RuntimeOriginalSource::with_sources_and_targets(
                    [
                        first.original_source().clone(),
                        second.original_source().clone(),
                    ],
                    [],
                    RuntimeSourceLeaseClaim::admit,
                )
                .unwrap();
                drop(first);
                drop(second);
                assert!(first_target.upgrade().is_none());
                assert!(second_target.upgrade().is_none());
                claim.retain_unconfirmed();
            }
            session.reap_admission_leases();
            let fence = parent.source_admission().fence().unwrap();
            assert_eq!(fence.unconfirmed_claims(), 1);
            assert!(first_source.upgrade().is_some());
            assert!(second_source.upgrade().is_some());
            if compiler {
                assert!(first_target.upgrade().is_some());
                assert!(second_target.upgrade().is_some());
            }
        }
    }

    #[test]
    fn foreign_origin_refuses_without_waiting_for_inflight_hook() {
        let mut session = PersistentSession::new(None, 1024);
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let target = session.mint_notebook_scope_with_lease(None).unwrap();
        let alias = Arc::new(Mutex::new(
            None::<std::sync::Weak<RuntimeSourceCompilerTransaction>>,
        ));
        let observed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hook_alias = alias.clone();
        let hook_observed = observed.clone();
        let hook: SourceAdmissionHook = Arc::new(move || {
            let transaction = hook_alias.lock().as_ref().unwrap().upgrade().unwrap();
            let (sent, received) = std::sync::mpsc::sync_channel(1);
            let foreign = std::thread::spawn(move || {
                let _ = sent.send(transaction.admit(None));
            });
            let result = received.recv_timeout(std::time::Duration::from_secs(3));
            hook_observed.store(
                matches!(&result, Ok(Err(SourceAdmissionError::ForeignTransaction))),
                std::sync::atomic::Ordering::SeqCst,
            );
            // A failed timing oracle must release this hook's state lock,
            // allowing the foreign caller to finish instead of deadlocking.
            if result.is_ok() {
                foreign.join().unwrap();
            }
            Ok(())
        });
        let settled = run_source_compiler_transaction(
            source.original_source().clone(),
            None,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            Some(hook),
            |_| {},
            |transaction, _| {
                *alias.lock() = Some(Arc::downgrade(&transaction));
                transaction.admit(Some(target)).unwrap();
                assert!(observed.load(std::sync::atomic::Ordering::SeqCst));
            },
        )
        .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
    }

    #[test]
    fn transaction_settlement_releases_before_sink_and_closes_live_origin_alias() {
        for settle_while_origin_is_live in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let source_lease = session.mint_notebook_scope_with_lease(None).unwrap();
            let original = source_lease.original_source().clone();
            let target = session.mint_notebook_scope_with_lease(None).unwrap();
            let target_gate = target.source_admission().clone();
            let target_observation = Arc::downgrade(&target);
            let escaped = std::cell::RefCell::new(None::<Arc<RuntimeSourceCompilerTransaction>>);
            let sink_observation = std::cell::RefCell::new(None);
            let settled = run_source_compiler_transaction(
                original.clone(),
                None,
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |close| {
                    let pending = target_gate
                        .fence_if_idle()
                        .map(|idle| (idle.pending_claims(), idle.unconfirmed_claims()));
                    let late_admission = escaped
                        .borrow()
                        .as_ref()
                        .map(|transaction| transaction.admit(None));
                    *sink_observation.borrow_mut() = Some((
                        close,
                        target_observation.upgrade().is_none(),
                        pending,
                        late_admission,
                    ));
                },
                |transaction, _| {
                    *escaped.borrow_mut() = Some(transaction.clone());
                    let nested_observation = std::cell::RefCell::new(None);
                    let nested = original.with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        |close| {
                            let pending =
                                original
                                    .source_admission()
                                    .fence_if_idle()
                                    .and_then(|idle| {
                                        let count = idle.pending_claims();
                                        idle.reopen(&original).map(|_| count)
                                    });
                            *nested_observation.borrow_mut() = Some((close, pending));
                        },
                        |_, _| panic!("nested source work cannot enter"),
                    );
                    assert!(matches!(
                        nested,
                        Err(SourceAdmissionError::ForeignTransaction)
                    ));
                    let (nested_close, nested_pending) = nested_observation.into_inner().unwrap();
                    assert_eq!(nested_close, crate::CompilerTransactionClose::NotStarted);
                    assert_eq!(nested_pending, Ok(0));
                    transaction.admit(Some(target)).unwrap();
                    if settle_while_origin_is_live {
                        assert_eq!(
                            crate::CompilerTransactionOrigin::current(),
                            Some(transaction.origin().clone())
                        );
                        transaction.settle(true);
                        assert_eq!(
                            transaction.admit(None),
                            Err(SourceAdmissionError::ForeignTransaction)
                        );
                        // A second settlement cannot convert already-released claims.
                        transaction.settle(false);
                    }
                    Err::<(), _>(SourceAdmissionError::BootstrapUnavailable)
                },
            )
            .unwrap();
            assert_eq!(
                settled.into_outcome().action,
                Err(SourceAdmissionError::BootstrapUnavailable)
            );
            let (close, released, pending, late_admission) = sink_observation.into_inner().unwrap();
            assert_eq!(close, crate::CompilerTransactionClose::NotStarted);
            assert!(released);
            assert_eq!(pending, Ok((0, 0)));
            assert_eq!(
                late_admission,
                Some(Err(SourceAdmissionError::ForeignTransaction))
            );
        }
    }

    #[test]
    fn original_source_transaction_keeps_original_and_target_distinct() {
        let mut session = PersistentSession::new(None, 1024);
        let original_scope = session.mint_notebook_scope_with_lease(None).unwrap();
        let original = original_scope.original_source().clone();
        let target = session.mint_notebook_scope_with_lease(None).unwrap();
        assert!(!Arc::ptr_eq(&original, target.original_source()));
        let settled = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |transaction, _| {
                    assert_eq!(
                        transaction.admit_original(target.original_source(), Some(target.clone())),
                        Err(SourceAdmissionError::DifferentOriginalSource),
                    );
                    assert_eq!(original.source_admission().0.state.lock().claims, 0);
                    assert_eq!(target.source_admission().0.state.lock().claims, 0);
                    transaction
                        .admit_original(&original, Some(target.clone()))
                        .unwrap();
                    assert_eq!(original.source_admission().0.state.lock().claims, 1);
                    assert_eq!(target.source_admission().0.state.lock().claims, 1);
                    transaction
                        .admit_original(&original, Some(target.clone()))
                        .unwrap();
                    assert_eq!(original.source_admission().0.state.lock().claims, 1);
                    assert_eq!(target.source_admission().0.state.lock().claims, 1);
                },
            )
            .unwrap();
        assert!(matches!(
            settled.close(),
            crate::CompilerTransactionClose::NotStarted
        ));
        assert_eq!(original.source_admission().0.state.lock().claims, 0);
        assert_eq!(target.source_admission().0.state.lock().claims, 0);
    }

    #[test]
    fn fenced_original_refuses_before_claiming_open_target() {
        let mut session = PersistentSession::new(None, 1024);
        let original_scope = session.mint_notebook_scope_with_lease(None).unwrap();
        let original = original_scope.original_source().clone();
        let target = session.mint_notebook_scope_with_lease(None).unwrap();
        let fence = original.source_admission().fence().unwrap();
        original.validate_source_issuer().unwrap();
        let settled = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |transaction, _| {
                    assert!(matches!(
                        transaction.admit_original(&original, Some(target.clone())),
                        Err(SourceAdmissionError::Closed {
                            phase: SourceAdmissionPhase::Fenced { .. },
                            ..
                        }),
                    ));
                    assert_eq!(target.source_admission().0.state.lock().claims, 0);
                },
            )
            .unwrap();
        assert!(matches!(
            settled.close(),
            crate::CompilerTransactionClose::NotStarted
        ));
        assert_eq!(fence.pending_claims(), 0);
        fence.reopen(&original).unwrap();
        assert!(original.admit_source().is_ok());
        assert!(target.admit_source().is_ok());
    }

    #[test]
    fn publication_view_requires_its_exact_still_held_fence() {
        let mut session = PersistentSession::new(None, 0);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let other = session.mint_notebook_scope_with_lease(None).unwrap();
        let fence = lease.source_admission().fence().unwrap();
        let view = fence.publication_view(None);
        let ran = std::cell::Cell::new(false);
        assert_eq!(
            view.with_current(&other, || ran.set(true)),
            Err(SourceAdmissionError::StaleFence)
        );
        assert!(!ran.get());
        view.with_current(&lease, || ran.set(true)).unwrap();
        assert!(ran.replace(false));

        fence.reopen(lease.original_source()).unwrap();
        assert_eq!(
            view.with_current(&lease, || ran.set(true)),
            Err(SourceAdmissionError::StaleFence)
        );
        let replacement = lease.source_admission().fence().unwrap();
        assert_eq!(
            view.with_current(&lease, || ran.set(true)),
            Err(SourceAdmissionError::StaleFence)
        );
        assert!(!ran.get());
        replacement
            .publication_view(None)
            .with_current(&lease, || ran.set(true))
            .unwrap();
        assert!(ran.get());
    }

    #[test]
    fn publication_view_keeps_pending_and_unconfirmed_source_obligations() {
        for unconfirmed in [false, true] {
            let mut session = PersistentSession::new(None, 0);
            let lease = session.mint_notebook_scope_with_lease(None).unwrap();
            let claim = lease.admit_source().unwrap();
            let fence = lease.source_admission().fence().unwrap();
            let view = fence.publication_view(None);
            if unconfirmed {
                claim.retain_unconfirmed();
                assert!(matches!(
                    view.with_current(&lease, || panic!("unconfirmed source cannot publish")),
                    Err(SourceAdmissionError::Unconfirmed { count: 1, .. })
                ));
                assert_eq!(fence.unconfirmed_claims(), 1);
            } else {
                assert!(matches!(
                    view.with_current(&lease, || panic!("pending source cannot publish")),
                    Err(SourceAdmissionError::BootstrapBusy {
                        claims: 1,
                        unconfirmed: 0
                    })
                ));
                drop(claim);
                view.with_current(&lease, || ()).unwrap();
            }
        }
    }

    #[test]
    fn publication_rechecks_prerequisite_uncertainty_at_visibility_and_confirmation() {
        for visible_before_uncertainty in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let parent = session.mint_notebook_scope_with_lease(None).unwrap();
            let child = session
                .mint_notebook_scope_with_lease(Some(parent.clone()))
                .unwrap();
            let held = parent.admit_source().unwrap().for_publication();
            let independent = parent.admit_source().unwrap();
            let fence = child.source_admission().fence_if_idle().unwrap();
            let view = fence.publication_view(Some(&held));
            if visible_before_uncertainty {
                view.with_current(&child, || ()).unwrap();
            }
            independent.retain_unconfirmed();
            let expected = SourceAdmissionError::Unconfirmed {
                scope: parent.scope(),
                count: 1,
            };
            assert_eq!(
                view.with_current(&child, || panic!("uncertain prerequisite cannot publish")),
                Err(expected.clone())
            );
            assert!(matches!(
                fence.confirm_publication_with::<()>(&child, Some(&held), |_| {
                    panic!("uncertain prerequisite cannot confirm")
                }),
                Err(actual) if actual == expected
            ));
            assert!(matches!(
                child.source_admission().0.state.lock().phase,
                SourceAdmissionPhase::Fenced { .. }
            ));
        }
    }

    #[test]
    fn publication_requires_its_own_live_claim_for_a_fenced_prerequisite() {
        for revoke in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let parent = session.mint_notebook_scope_with_lease(None).unwrap();
            let child = session
                .mint_notebook_scope_with_lease(Some(parent.clone()))
                .unwrap();
            let held = parent.admit_source().unwrap().for_publication();
            let unrelated = parent.admit_source().unwrap();
            let parent_fence = parent.source_admission().fence().unwrap();
            let fence = child.source_admission().fence_if_idle().unwrap();
            assert!(matches!(
                fence.publication_view(None).with_current(&child, || ()),
                Err(SourceAdmissionError::Closed { scope, .. }) if scope == parent.scope()
            ));
            let view = fence.publication_view(Some(&held));
            view.with_current(&child, || ()).unwrap();
            if revoke {
                // An observer may have upgraded before owner release. Keeping
                // that observation alive must not keep the claim authorized.
                let observation = view.prerequisite.as_ref().unwrap().upgrade().unwrap();
                drop(held);
                assert_eq!(
                    view.with_current(&child, || panic!("released claim cannot publish")),
                    Err(SourceAdmissionError::PublicationPrerequisiteReleased)
                );
                assert!(!observation
                    .active
                    .load(std::sync::atomic::Ordering::Acquire));
            } else {
                fence
                    .confirm_publication_with(&child, Some(&held), |reopen| {
                        reopen.commit();
                        Ok::<_, ()>(())
                    })
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    child.admit_source(),
                    Err(SourceAdmissionError::Closed { scope, .. }) if scope == parent.scope()
                ));
                drop(held);
            }
            drop(unrelated);
            parent_fence.reopen(parent.original_source()).unwrap();
        }
    }

    #[test]
    fn publication_checks_source_only_ancestors_and_rollback_only_reopens_its_gate() {
        let mut session = PersistentSession::new(None, 1024);
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let child = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.mint_notebook_scope_with_lease(None),
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        assert!(child.prerequisites().is_empty());
        let held = source.admit_source().unwrap().for_publication();
        let independent = source.admit_source().unwrap();
        let parent_fence = source.source_admission().fence().unwrap();
        let fence = child.source_admission().fence_if_idle().unwrap();
        assert!(matches!(
            fence.publication_view(None).with_current(&child, || ()),
            Err(SourceAdmissionError::Closed { scope, .. }) if scope == source.scope()
        ));
        let view = fence.publication_view(Some(&held));
        view.with_current(&child, || ()).unwrap();
        independent.retain_unconfirmed();
        assert_eq!(
            view.with_current(&child, || panic!("source-only ancestor cannot be omitted")),
            Err(SourceAdmissionError::Unconfirmed {
                scope: source.scope(),
                count: 1,
            })
        );
        fence
            .reopen_with(child.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            child.source_admission().0.state.lock().phase,
            SourceAdmissionPhase::Open
        );
        assert!(matches!(
            child.admit_source(),
            Err(SourceAdmissionError::Unconfirmed { scope, count: 1 }) if scope == source.scope()
        ));
        assert_eq!(parent_fence.unconfirmed_claims(), 1);
    }

    #[test]
    fn scoped_cutoff_refusal_and_missing_commit_leave_gate_unchanged() {
        let mut session = PersistentSession::new(None, 0);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let gate = lease.source_admission();
        assert!(matches!(
            gate.fence_with(lease.original_source(), |_| Err("selection changed")),
            Ok(Err(SourceFenceTransitionFailure::Refused(
                "selection changed"
            )))
        ));
        assert_eq!(gate.0.state.lock().next_attempt, 0);
        assert!(lease.admit_source().is_ok());
        assert!(matches!(
            gate.fence_with(lease.original_source(), |_| Ok::<_, ()>(())),
            Err(SourceAdmissionError::FenceNotCommitted)
        ));
        assert_eq!(gate.0.state.lock().next_attempt, 0);
        assert!(lease.admit_source().is_ok());
    }

    #[test]
    fn scoped_cutoff_holds_gate_through_owner_compare_and_retains_active_claims() {
        let mut session = PersistentSession::new(None, 0);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let gate = lease.source_admission();
        let claim = lease.admit_source().unwrap();
        let fence = match gate.fence_with(lease.original_source(), |transition| {
            assert!(gate.0.state.try_lock().is_none());
            transition.commit();
            Ok::<_, ()>(())
        }) {
            Ok(Ok(fence)) => fence,
            _ => panic!("the actual owner committed its cutoff"),
        };
        assert_eq!(fence.pending_claims(), 1);
        assert!(lease.admit_source().is_err());
        drop(claim);
        fence.reopen(lease.original_source()).unwrap();
        assert!(lease.admit_source().is_ok());
    }

    #[test]
    fn scoped_cutoff_failed_after_commit_returns_same_fence_and_primary_cause() {
        let mut session = PersistentSession::new(None, 0);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let gate = lease.source_admission();
        let fence = match gate.fence_with(lease.original_source(), |transition| {
            transition.commit();
            Err("owner completion failed")
        }) {
            Ok(Err(SourceFenceTransitionFailure::Unconfirmed { fence, error })) => {
                assert_eq!(error, "owner completion failed");
                assert!(fence.owner.same_owner(gate));
                assert_eq!(fence.attempt, 0);
                fence
            }
            _ => panic!("a committed cutoff must retain its exact owner"),
        };
        assert!(lease.admit_source().is_err());
        fence.reopen(lease.original_source()).unwrap();
        assert!(lease.admit_source().is_ok());
    }

    #[test]
    fn scoped_cutoff_unwind_before_or_after_commit_never_reopens_admission() {
        for commit in [false, true] {
            let mut session = PersistentSession::new(None, 0);
            let lease = session.mint_notebook_scope_with_lease(None).unwrap();
            let gate = lease.source_admission();
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = gate.fence_with::<()>(lease.original_source(), |transition| {
                    if commit {
                        transition.commit();
                    }
                    panic!("cutoff owner unwound");
                });
            }))
            .is_err());
            assert!(matches!(
                gate.0.state.lock().phase,
                SourceAdmissionPhase::Fenced { attempt: 0 }
            ));
            assert_eq!(gate.0.state.lock().next_attempt, 1);
            assert!(lease.admit_source().is_err());
        }
    }

    #[test]
    fn conditional_reopen_commits_under_compare_guard_but_preserves_parent_fence() {
        let mut session = PersistentSession::new(None, 1024);
        let parent = session.mint_notebook_scope_with_lease(None).unwrap();
        let child = session
            .mint_notebook_scope_with_lease(Some(parent.clone()))
            .unwrap();
        let parent_fence = parent.source_admission().fence().unwrap();
        let child_fence = child.source_admission().fence().unwrap();
        let selected = Mutex::new(false);
        let _own_only = child_fence
            .reopen_with(child.original_source(), |reopen| {
                let mut current = selected.lock();
                *current = true;
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        assert!(*selected.lock());
        assert!(matches!(
            child.admit_source(),
            Err(SourceAdmissionError::Closed { .. })
        ));
        parent_fence.reopen(parent.original_source()).unwrap();
        child.admit_source().unwrap();
    }

    #[test]
    fn conditional_reopen_missing_commit_error_and_unwind_keep_fence_closed() {
        let mut session = PersistentSession::new(None, 1024);
        for outcome in 0..4 {
            let scope = session.mint_notebook_scope_with_lease(None).unwrap();
            let fence = scope.source_admission().fence().unwrap();
            let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fence.reopen_with(scope.original_source(), |reopen| {
                    if outcome != 0 {
                        reopen.commit();
                    }
                    match outcome {
                        0 => Ok(()),
                        1 => Err("owner refused"),
                        2 => panic!("owner unwound after commit"),
                        _ => Ok(()),
                    }
                })
            }));
            match outcome {
                0 => assert!(matches!(
                    observed.unwrap(),
                    Err(SourceAdmissionError::ReopenNotCommitted)
                )),
                1 => assert!(matches!(observed.unwrap(), Ok(Err("owner refused")))),
                2 => assert!(observed.is_err()),
                _ => assert!(observed.unwrap().unwrap().is_ok()),
            }
            assert_eq!(scope.admit_source().is_ok(), outcome == 3);
        }
    }

    #[test]
    fn conditional_reopen_refuses_wrong_canonical_owner_and_retired_issuer() {
        let mut session = PersistentSession::new(None, 1024);
        let first = session.mint_notebook_scope_with_lease(None).unwrap();
        let other = session.mint_notebook_scope_with_lease(None).unwrap();
        let fence = first.source_admission().fence().unwrap();
        let called = std::cell::Cell::new(false);
        assert!(matches!(
            fence.reopen_with(other.original_source(), |reopen| {
                called.set(true);
                reopen.commit();
                Ok::<_, ()>(())
            }),
            Err(SourceAdmissionError::StaleFence)
        ));
        assert!(!called.get());
        assert!(first.admit_source().is_err());
        let fence = other.source_admission().fence().unwrap();
        drop(session);
        assert!(matches!(
            fence.reopen_with(other.original_source(), |reopen| {
                called.set(true);
                reopen.commit();
                Ok::<_, ()>(())
            }),
            Err(SourceAdmissionError::StaleSourceLease)
        ));
        assert!(!called.get());
    }

    #[test]
    fn unconditional_reopen_requires_same_owner_and_live_issuer() {
        let mut session = PersistentSession::new(None, 1024);
        let first = session.mint_notebook_scope_with_lease(None).unwrap();
        let other = session.mint_notebook_scope_with_lease(None).unwrap();
        let fence = first.source_admission().fence().unwrap();
        assert!(matches!(
            fence.reopen(other.original_source()),
            Err(SourceAdmissionError::StaleFence)
        ));
        assert!(first.source_admission().admit().is_err());
        let fence = other.source_admission().fence().unwrap();
        drop(session);
        assert!(matches!(
            fence.reopen(other.original_source()),
            Err(SourceAdmissionError::StaleSourceLease)
        ));
        assert!(other.source_admission().admit().is_err());
    }

    #[test]
    fn conditional_reopen_cannot_discard_unconfirmed_source_work() {
        let mut session = PersistentSession::new(None, 1024);
        let scope = session.mint_notebook_scope_with_lease(None).unwrap();
        let claim = scope.admit_source().unwrap();
        let fence = scope.source_admission().fence().unwrap();
        claim.retain_unconfirmed();
        let called = std::cell::Cell::new(false);
        assert!(matches!(
            fence.reopen_with(scope.original_source(), |reopen| {
                called.set(true);
                reopen.commit();
                Ok::<_, ()>(())
            }),
            Err(SourceAdmissionError::Unconfirmed { count: 1, .. })
        ));
        assert!(!called.get());
        assert!(scope.admit_source().is_err());
    }

    #[test]
    fn fencing_source_refuses_late_binding_without_retiring_custody() {
        let mut session = PersistentSession::new(None, 1024 * 1024);
        let scope = session.mint_isolated_scope_with_lease().unwrap();
        let mut before = session
            .with_source_compiler_transaction(
                scope.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    crate::session::prepared::tests::rooted_publication_fixture(
                        session, "before", 70,
                    )
                },
            )
            .unwrap()
            .into_outcome()
            .action;
        before.scope = scope.scope();
        session
            .with_source_compiler_transaction(
                scope.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, report| {
                    session.bind_replacing_decls_in(scope.scope(), vec![before], report)
                },
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        let mut late = session
            .with_source_compiler_transaction(
                scope.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    crate::session::prepared::tests::rooted_publication_fixture(session, "late", 71)
                },
            )
            .unwrap()
            .into_outcome()
            .action;
        late.scope = scope.scope();
        let before_handles = session.value_handle_count();
        let fence = scope.source_admission().fence().unwrap();
        assert!(matches!(
            session
                .with_source_compiler_transaction(
                    scope.original_source().clone(),
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |session, report| session.bind_replacing_decls_in(
                        scope.scope(),
                        vec![late],
                        report
                    )
                )
                .unwrap()
                .into_outcome()
                .action,
            Err(SessionError::SourceAdmission(
                SourceAdmissionError::Closed { .. }
            ))
        ));
        assert!(session.resolve_in(scope.scope(), "before").is_some());
        assert!(session.resolve_in(scope.scope(), "late").is_none());
        assert_eq!(session.value_handle_count() + 1, before_handles);
        assert!(session.scope_tree().is_live(scope.scope()));
        fence.reopen(scope.original_source()).unwrap();
        scope.source_admission().admit().unwrap();
    }

    #[tokio::test]
    async fn admitted_claim_outlives_fence_and_unconfirmed_end_keeps_it_closed() {
        let mut session = PersistentSession::new(None, 1024);
        let scope = session.mint_isolated_scope_with_lease().unwrap();
        let claim = scope.source_admission().admit().unwrap();
        let fence = scope.source_admission().fence().unwrap();
        assert_eq!(fence.pending_claims(), 1);
        assert!(scope.source_admission().admit().is_err());
        claim.retain_unconfirmed();
        assert!(matches!(
            fence.wait_for_claims().await,
            Err(SourceAdmissionError::Unconfirmed { count: 1, .. })
        ));
        assert!(matches!(
            fence.reopen(scope.original_source()),
            Err(SourceAdmissionError::Unconfirmed { .. })
        ));
        assert!(scope.source_admission().with_open_admission(|| ()).is_err());
    }

    #[test]
    fn retirement_refusal_returns_exact_attempt_until_claim_settles() {
        let mut session = PersistentSession::new(None, 1024);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let claim = lease.admit_source().unwrap();
        let fence = lease.source_admission().fence().unwrap();
        let attempt = fence.attempt;
        let successor = NotebookGenerationId::INITIAL.next().unwrap();
        let Err((fence, error)) = fence.retire(successor) else {
            panic!("an active source action must prevent retirement");
        };
        assert_eq!(
            error,
            SourceAdmissionError::Closed {
                scope: lease.scope(),
                phase: SourceAdmissionPhase::Fenced { attempt },
            }
        );
        assert!(fence.owner.same_owner(lease.source_admission()));
        assert_eq!(fence.attempt, attempt);
        assert_eq!(fence.pending_claims(), 1);
        assert!(lease.admit_source().is_err());
        drop(claim);
        let proof = fence
            .retire(successor)
            .unwrap_or_else(|(_, error)| panic!("{error:?}"));
        assert_eq!(proof.successor(), successor);
        assert!(proof.validate_current(lease.source_admission()).is_ok());
        let other = session.mint_notebook_scope_with_lease(None).unwrap();
        assert_eq!(
            proof.validate_current(other.source_admission()),
            Err(SourceAdmissionError::DifferentOriginalSource)
        );
        assert_eq!(
            lease.source_admission().0.state.lock().phase,
            SourceAdmissionPhase::Retired { successor }
        );
        session.retire_scope(lease.scope());
        assert!(matches!(
            proof.validate_current(lease.source_admission()),
            Err(SourceAdmissionError::Closed {
                phase: SourceAdmissionPhase::ScopeRetired,
                ..
            })
        ));
    }

    #[test]
    fn retirement_error_preserves_unconfirmed_and_stale_capabilities() {
        for stale in [false, true] {
            let mut session = PersistentSession::new(None, 1024);
            let lease = session.mint_notebook_scope_with_lease(None).unwrap();
            let claim = lease.admit_source().unwrap();
            let fence = lease.source_admission().fence().unwrap();
            let attempt = fence.attempt;
            let error = if stale {
                drop(claim);
                session.retire_scope(lease.scope());
                SourceAdmissionError::StaleFence
            } else {
                claim.retain_unconfirmed();
                SourceAdmissionError::Unconfirmed {
                    scope: lease.scope(),
                    count: 1,
                }
            };
            let phase = lease.source_admission().0.state.lock().phase;
            let successor = NotebookGenerationId::INITIAL.next().unwrap();
            let Err((fence, actual)) = fence.retire(successor) else {
                panic!("retirement must preserve the exact typed refusal");
            };
            assert_eq!(actual, error);
            assert!(fence.owner.same_owner(lease.source_admission()));
            assert_eq!(fence.attempt, attempt);
            assert_eq!(lease.source_admission().0.state.lock().phase, phase);
            let Err((fence, actual)) = fence.retire(successor) else {
                panic!("unsettled refusal cannot become retirement success");
            };
            assert_eq!(actual, error);
            assert_eq!(fence.attempt, attempt);
            assert_eq!(lease.source_admission().0.state.lock().phase, phase);
        }
    }

    #[test]
    fn returned_retirement_fence_cannot_authorize_a_later_attempt() {
        let mut session = PersistentSession::new(None, 1024);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let claim = lease.admit_source().unwrap();
        let fence = lease.source_admission().fence().unwrap();
        let old_view = fence.publication_view(None);
        let successor = NotebookGenerationId::INITIAL.next().unwrap();
        let Err((fence, _)) = fence.retire(successor) else {
            panic!("active work must return its original fence");
        };
        drop(claim);
        fence.reopen(lease.original_source()).unwrap();
        let next = lease.source_admission().fence().unwrap();
        assert_ne!(old_view.attempt, next.attempt);
        assert!(matches!(
            old_view.with_current(&lease, || panic!("a previous attempt cannot publish")),
            Err(SourceAdmissionError::StaleFence)
        ));
        assert!(lease.admit_source().is_err());
        assert!(next.retire(successor).is_ok());
    }

    #[test]
    fn captured_scopes_keep_dependency_but_independent_notebook_issues_its_own() {
        let mut session = PersistentSession::new(None, 1024);
        let parent = session.mint_isolated_scope_with_lease().unwrap();
        let retained = session.retain_lexical_scope(parent.scope()).unwrap();
        let inherited = session.mint_scope_from_lease(&retained).unwrap();
        let child = session
            .adopt_initial_notebook_scope_with_source(inherited, Some(parent.clone()))
            .unwrap();
        let independent = session.mint_notebook_scope_with_lease(None).unwrap();
        assert!(child
            .source_admission()
            .depends_on(parent.source_admission()));
        let fence = parent.source_admission().fence().unwrap();
        assert!(retained.source_admission().admit().is_err());
        assert!(child.source_admission().admit().is_err());
        independent.source_admission().admit().unwrap();
        drop(fence);
        assert!(
            parent.source_admission().admit().is_err(),
            "abandoned fence cannot reopen"
        );
    }

    proptest! {
        #[test]
        fn generated_admission_histories_match_owner_model(history in prop::collection::vec((0_u8..7, 0_usize..2, 0_usize..8), 1..96)) {
            let mut session = PersistentSession::new(None, 1024);
            let parent = session.mint_isolated_scope_with_lease().unwrap();
            let child = session.mint_notebook_scope_with_lease(Some(parent.clone())).unwrap();
            let gates = [parent.source_admission(), child.source_admission()];
            let leases = [&parent, &child];
            let mut phases = [0_u8; 2]; // independent model: open/fenced/retired
            let mut fences: [Option<RuntimeSourceFence>; 2] = [None, None];
            let mut claims: Vec<Option<(usize, RuntimeSourceClaim)>> = (0..8).map(|_| None).collect();
            let mut uncertainty = [0_usize; 2];
            let mut admitted = 0;
            let mut refused = 0;
            // This prefix reaches inherited refusal and confirmed reopening in
            // every case, independently of the generated suffix distribution.
            let prefix = [(0, 1, 0), (1, 0, 0), (0, 1, 1), (4, 0, 0), (2, 0, 0)];
            for (operation, gate, slot) in prefix.into_iter().chain(history) {
                let open = phases[gate] == 0 && uncertainty[gate] == 0 && (gate == 0 || (phases[0] == 0 && uncertainty[0] == 0));
                match operation {
                    0 if claims[slot].is_none() => {
                        let result = gates[gate].admit();
                        prop_assert_eq!(result.is_ok(), open);
                        if let Ok(claim) = result { claims[slot] = Some((gate, claim)); admitted += 1; }
                        else { refused += 1; }
                    }
                    1 => {
                        let result = gates[gate].fence();
                        prop_assert_eq!(result.is_ok(), phases[gate] == 0);
                        if let Ok(fence) = result { phases[gate] = 1; fences[gate] = Some(fence); }
                    }
                    2 => if let Some(fence) = fences[gate].take() {
                        let result = fence.reopen(leases[gate].original_source());
                        prop_assert_eq!(result.is_ok(), uncertainty[gate] == 0);
                        if result.is_ok() { phases[gate] = 0; }
                    },
                    3 => if let Some(fence) = fences[gate].take() {
                        let outstanding = claims.iter().flatten().filter(|(owner, _)| gate == 0 || *owner == gate).count() + uncertainty[gate];
                        let result = fence.retire(NotebookGenerationId::INITIAL.next().unwrap());
                        prop_assert_eq!(result.is_ok(), outstanding == 0);
                        match result {
                            Ok(proof) => {
                                assert_eq!(proof.successor(), NotebookGenerationId::INITIAL.next().unwrap());
                                phases[gate] = 2;
                            },
                            Err((fence, _)) => fences[gate] = Some(fence),
                        }
                    },
                    4 => { claims[slot] = None; },
                    5 => if let Some((owner, claim)) = claims[slot].take() {
                        uncertainty[owner] += 1;
                        if owner == 1 { uncertainty[0] += 1; }
                        claim.retain_unconfirmed();
                    },
                    6 => { fences[gate] = None; },
                    _ => {},
                }
                for checked in 0..2 {
                    let expected = phases[checked] == 0 && uncertainty[checked] == 0 && (checked == 0 || (phases[0] == 0 && uncertainty[0] == 0));
                    let mut entered = false;
                    let result = gates[checked].with_open_admission(|| entered = true);
                    prop_assert_eq!(entered, expected);
                    prop_assert_eq!(result.is_ok(), expected);
                }
            }
            prop_assert!(admitted > 0 && refused > 0);
        }
    }
}

/// One physical compiler scope retains every earned lower claim until its END.
/// The original lease is independent of the recipient's current placement.
pub struct RuntimeSourceCompilerTransaction {
    pub(super) source: Arc<super::RuntimeOriginalSource>,
    operation_target: Option<Arc<super::RuntimeLexicalScopeLease>>,
    origin: crate::CompilerTransactionOrigin,
    hook: Option<SourceAdmissionHook>,
    state: Mutex<SourceCompilerState>,
}
#[derive(Default)]
struct SourceCompilerState {
    closed: bool,
    hook_admitted: bool,
    action: AdmittedSourceAction,
}
impl RuntimeSourceCompilerTransaction {
    pub(super) fn origin(&self) -> &crate::CompilerTransactionOrigin {
        &self.origin
    }

    pub(crate) fn admit_original(
        &self,
        original: &Arc<super::RuntimeOriginalSource>,
        target: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<(), SourceAdmissionError> {
        if !Arc::ptr_eq(&self.source, original) {
            return Err(SourceAdmissionError::DifferentOriginalSource);
        }
        self.admit(target)
    }

    pub(super) fn admit(
        &self,
        target: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<(), SourceAdmissionError> {
        self.admit_sources(target, std::iter::empty())
    }

    pub(super) fn admit_native_sources(
        &self,
        selected: &super::prepared::SelectedHistoricalNativeSources,
    ) -> Result<(), SourceAdmissionError> {
        self.admit_sources(None, selected.originals())
    }

    fn admit_sources(
        &self,
        target: Option<Arc<super::RuntimeLexicalScopeLease>>,
        prerequisites: impl Iterator<Item = Arc<super::RuntimeOriginalSource>>,
    ) -> Result<(), SourceAdmissionError> {
        if crate::CompilerTransactionOrigin::current().as_ref() != Some(&self.origin) {
            return Err(SourceAdmissionError::ForeignTransaction);
        }
        let mut state = self.state.lock();
        if state.closed {
            return Err(SourceAdmissionError::ForeignTransaction);
        }
        self.source.validate_source_issuer()?;
        if !state.hook_admitted {
            if let Some(hook) = &self.hook {
                hook()?;
            }
            state.hook_admitted = true;
        }
        let delta = super::RuntimeOriginalSource::with_sources_and_targets(
            std::iter::once(self.source.clone()).chain(prerequisites),
            self.operation_target.iter().cloned().chain(target),
            |sources, targets| state.action.stage_extension(sources, targets),
        )?;
        state.action.commit_extension(delta);
        Ok(())
    }
    pub(crate) fn admitted_original_source(
        &self,
    ) -> Result<Arc<super::RuntimeOriginalSource>, SourceAdmissionError> {
        self.admit(None)?;
        Ok(self.source.clone())
    }

    fn settle(&self, confirmed: bool) {
        let action = {
            let mut state = self.state.lock();
            state.closed = true;
            std::mem::take(&mut state.action)
        };
        if !confirmed {
            action.retain_unconfirmed();
        }
    }
}

pub(super) fn run_source_compiler_transaction<T>(
    source: Arc<super::RuntimeOriginalSource>,
    operation_target: Option<Arc<super::RuntimeLexicalScopeLease>>,
    workload: tidepool_toolchain::artifacts::CompileWorkload,
    cancellation: crate::CompilerTransactionCancellation,
    supplemental_hook: Option<SourceAdmissionHook>,
    close_sink: impl FnOnce(crate::CompilerTransactionClose),
    action: impl FnOnce(
        Arc<RuntimeSourceCompilerTransaction>,
        &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> T,
) -> Result<crate::CompilerTransactionSettled<T>, SourceAdmissionError> {
    if let Err(error) = source.validate_source_issuer() {
        close_sink(crate::CompilerTransactionClose::NotStarted);
        return Err(error);
    }
    if crate::CompilerTransactionOrigin::current().is_some() {
        close_sink(crate::CompilerTransactionClose::NotStarted);
        return Err(SourceAdmissionError::ForeignTransaction);
    }
    let context = std::cell::RefCell::new(None::<Arc<RuntimeSourceCompilerTransaction>>);
    let returned = std::cell::Cell::new(false);
    Ok(crate::settle_compiler_transaction_cancellable_for_workload(
        workload,
        cancellation,
        |close| {
            if let Some(context) = context.borrow().as_ref() {
                context.settle(returned.get() && close.resources_retired());
            }
            close_sink(close);
        },
        |report| {
            let issued = Arc::new(RuntimeSourceCompilerTransaction {
                source,
                operation_target,
                origin: crate::CompilerTransactionOrigin::current().expect("actual compiler owner"),
                hook: supplemental_hook,
                state: Mutex::new(SourceCompilerState::default()),
            });
            *context.borrow_mut() = Some(issued.clone());
            let value = action(issued, report);
            returned.set(true);
            value
        },
    ))
}

impl super::RuntimeOriginalSource {
    /// Run one off-checkout compiler phase from its actual original-source token.
    /// The borrowed capability can only be used inside this physical owner.
    pub fn with_source_compiler_transaction<T>(
        self: &Arc<Self>,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        cancellation: crate::CompilerTransactionCancellation,
        supplemental_hook: Option<SourceAdmissionHook>,
        close_sink: impl FnOnce(crate::CompilerTransactionClose),
        action: impl FnOnce(
            &RuntimeSourceCompilerTransaction,
            &mut dyn FnMut(crate::CompilerTransactionClose),
        ) -> T,
    ) -> Result<crate::CompilerTransactionSettled<T>, SourceAdmissionError> {
        run_source_compiler_transaction(
            self.clone(),
            None,
            workload,
            cancellation,
            supplemental_hook,
            close_sink,
            |owner, report| action(&owner, report),
        )
    }
}

impl super::RuntimeLexicalScopeLease {
    /// Retain this actual operation placement separately from source identity.
    pub fn with_source_compiler_transaction<T>(
        self: &Arc<Self>,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        cancellation: crate::CompilerTransactionCancellation,
        supplemental_hook: Option<SourceAdmissionHook>,
        close_sink: impl FnOnce(crate::CompilerTransactionClose),
        action: impl FnOnce(
            &RuntimeSourceCompilerTransaction,
            &mut dyn FnMut(crate::CompilerTransactionClose),
        ) -> T,
    ) -> Result<crate::CompilerTransactionSettled<T>, SourceAdmissionError> {
        run_source_compiler_transaction(
            self.original_source().clone(),
            Some(self.clone()),
            workload,
            cancellation,
            supplemental_hook,
            close_sink,
            |owner, report| action(&owner, report),
        )
    }
}
