//! Per-child admission retained under the checkpoint owner's transaction lock.

use super::*;
use tidepool_repr::ActorPath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnAdmissionOutcome {
    Pending,
    Ready(ActorRef),
    Failed {
        child: Option<ActorRef>,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, tidepool_bridge_derive::ToHaskell)]
pub enum SpawnCleanupOutcome {
    #[haskell(module = "Tidepool.Effects.Core", name = "SpawnCleanupNotNeeded")]
    NotNeeded,
    #[haskell(module = "Tidepool.Effects.Core", name = "SpawnCleanupConfirmed")]
    Confirmed,
    #[haskell(module = "Tidepool.Effects.Core", name = "SpawnCleanupUnconfirmed")]
    Unconfirmed(String),
}

pub(super) struct SpawnAdmissionRecord {
    owner: ActorRef,
    child: Option<ActorRef>,
    workspace: Option<tidepool_bridge_effects::WtWorktreeHandle>,
    cleanup: SpawnCleanupOutcome,
    sponsors: Vec<ActorRef>,
    outcome: tokio::sync::watch::Sender<SpawnAdmissionOutcome>,
}

/// Exact run-issued admission authority. Clones observe the same retained
/// decision and cannot issue a second child or change a settled outcome.
#[derive(Clone)]
pub struct SpawnAdmission {
    id: uuid::Uuid,
    registry: ActorAdmissionRegistry,
}

pub(crate) struct ClaimedSpawn {
    pub path: ActorPath,
    pub authority: SpawnAdmission,
    pub checkpoint: Option<ClaimedCheckpoint>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpawnClaimError {
    #[error("checkpoint refusal: {0:?}")]
    Checkpoint(#[source] CheckpointRefusal),
    #[error("actor {sponsor:?} descendant limit {maximum} is exhausted")]
    DescendantLimit { sponsor: ActorRef, maximum: usize },
}

/// A descendant keeps both its creator ancestry and every checkpoint sponsor
/// charged by its own admission, even after release or intermediate retirement.
/// The source records are retained under the same lock as new admissions.
pub(super) fn actor_budget_sponsors(
    state: &ActorAdmissionsState,
    owner: ActorRef,
) -> Vec<ActorRef> {
    let mut sponsors = Vec::new();
    let mut ancestor = Some(owner);
    while let Some(actor) = ancestor {
        if !sponsors.contains(&actor) {
            sponsors.push(actor);
        }
        for record in state
            .spawns
            .values()
            .filter(|record| record.child == Some(actor))
        {
            for &sponsor in &record.sponsors {
                if !sponsors.contains(&sponsor) {
                    sponsors.push(sponsor);
                }
            }
        }
        ancestor = state.parents.get(&actor).copied();
    }
    sponsors
}

impl ActorAdmissionRegistry {
    pub(crate) fn claim_spawn(
        &self,
        owner: ActorRef,
        session: SessionId,
        checkpoint: Option<&CheckpointToken>,
        maximum_descendants: Option<usize>,
    ) -> Result<ClaimedSpawn, SpawnClaimError> {
        let mut state = self.state.lock();
        // Release and admission linearize on this same lock. The admitted
        // share remains usable even if the public checkpoint is released.
        let checkpoint = checkpoint
            .map(|token| self.checkpoint_admission_locked(&state, token, session))
            .transpose()
            .map_err(SpawnClaimError::Checkpoint)?;
        if let Some(maximum) = maximum_descendants {
            state
                .descendant_limits
                .entry(owner)
                .and_modify(|old| *old = (*old).min(maximum))
                .or_insert(maximum);
        }
        let mut sponsors = checkpoint
            .as_ref()
            .map(|checkpoint| checkpoint.lease().budget_sponsors.clone())
            .unwrap_or_default();
        for sponsor in actor_budget_sponsors(&state, owner) {
            if !sponsors.contains(&sponsor) {
                sponsors.push(sponsor);
            }
        }
        for sponsor in &sponsors {
            if let Some(maximum) = state.descendant_limits.get(sponsor).copied() {
                let charged = state
                    .spawns
                    .values()
                    .filter(|record| {
                        record.sponsors.contains(sponsor)
                            && match record.child {
                                Some(child) => {
                                    state.active.contains(&child)
                                        || matches!(
                                            *record.outcome.borrow(),
                                            SpawnAdmissionOutcome::Pending
                                        )
                                }
                                None => matches!(
                                    *record.outcome.borrow(),
                                    SpawnAdmissionOutcome::Pending
                                ),
                            }
                    })
                    .count();
                if charged >= maximum {
                    return Err(SpawnClaimError::DescendantLimit {
                        sponsor: *sponsor,
                        maximum,
                    });
                }
            }
        }
        let id = uuid::Uuid::new_v4();
        let path = ActorPath::parse(&format!("spawn-{id}"))
            .expect("runtime generated actor path is valid");
        state.spawns.insert(
            id,
            SpawnAdmissionRecord {
                owner,
                child: None,
                workspace: None,
                cleanup: SpawnCleanupOutcome::NotNeeded,
                sponsors,
                outcome: tokio::sync::watch::channel(SpawnAdmissionOutcome::Pending).0,
            },
        );
        Ok(ClaimedSpawn {
            path,
            authority: SpawnAdmission {
                id,
                registry: self.clone(),
            },
            checkpoint,
        })
    }
}

impl SpawnAdmission {
    pub(crate) fn reserve_child(&self, owner: ActorRef, child: ActorRef) -> Result<(), String> {
        let mut state = self.registry.state.lock();
        let record = state
            .spawns
            .get_mut(&self.id)
            .ok_or("spawn admission unavailable")?;
        if record.owner != owner || record.child.is_some_and(|bound| bound != child) {
            return Err("spawn admission incarnation mismatch".into());
        }
        if !matches!(*record.outcome.borrow(), SpawnAdmissionOutcome::Pending) {
            return Err("spawn admission already settled".into());
        }
        record.child = Some(child);
        Ok(())
    }

    pub(crate) fn bind(&self, owner: ActorRef, child: ActorRef) -> Result<(), String> {
        let mut state = self.registry.state.lock();
        let record = state
            .spawns
            .get_mut(&self.id)
            .ok_or("spawn admission unavailable")?;
        if record.owner != owner || record.child.is_some_and(|bound| bound != child) {
            return Err("spawn admission incarnation mismatch".into());
        }
        if !matches!(*record.outcome.borrow(), SpawnAdmissionOutcome::Pending) {
            return Err("spawn admission already settled".into());
        }
        record.child = Some(child);
        state.parents.insert(child, owner);
        state.active.insert(child);
        Ok(())
    }

    pub(crate) fn retain_workspace(&self, workspace: tidepool_bridge_effects::WtWorktreeHandle) {
        if let Some(record) = self.registry.state.lock().spawns.get_mut(&self.id) {
            record.workspace = Some(workspace);
        }
    }

    pub(crate) fn retain_cleanup(&self, cleanup: SpawnCleanupOutcome) {
        if let Some(record) = self.registry.state.lock().spawns.get_mut(&self.id) {
            record.cleanup = cleanup;
        }
    }

    pub(crate) fn error(&self, detail: String) -> crate::start::SpawnError {
        let state = self.registry.state.lock();
        let Some(record) = state.spawns.get(&self.id) else {
            return crate::start::SpawnError::SpawnRefused(detail);
        };
        let resources = match (record.child, record.workspace.clone()) {
            (Some(child), workspace) => crate::start::SpawnRetainedResources::SpawnRetainedActor(
                (child.id.0 as i64, child.incarnation.0 as i64),
                workspace,
            ),
            (None, Some(workspace)) => {
                crate::start::SpawnRetainedResources::SpawnRetainedWorkspace(workspace)
            }
            (None, None) => return crate::start::SpawnError::SpawnRefused(detail),
        };
        crate::start::SpawnError::SpawnPartialFailure(resources, record.cleanup.clone(), detail)
    }

    pub fn validate_child(&self, child: ActorRef) -> Result<(), String> {
        let state = self.registry.state.lock();
        let record = state
            .spawns
            .get(&self.id)
            .ok_or("spawn admission unavailable")?;
        if record.child != Some(child) {
            return Err("spawn attachment names another incarnation".into());
        }
        let outcome = record.outcome.borrow().clone();
        match outcome {
            SpawnAdmissionOutcome::Pending | SpawnAdmissionOutcome::Ready(_) => Ok(()),
            SpawnAdmissionOutcome::Failed { detail, .. } => Err(detail),
        }
    }

    /// Called after the provider attachment owner acknowledged the exact
    /// installed actor. Startup, workspace, context and tools are ready first.
    pub fn acknowledge(&self, child: ActorRef) -> Result<(), String> {
        let mut state = self.registry.state.lock();
        let record = state
            .spawns
            .get_mut(&self.id)
            .ok_or("spawn admission unavailable")?;
        if record.child != Some(child) {
            return Err("spawn acknowledgement names another incarnation".into());
        }
        let current = record.outcome.borrow().clone();
        match current {
            SpawnAdmissionOutcome::Pending => {
                record
                    .outcome
                    .send_replace(SpawnAdmissionOutcome::Ready(child));
                Ok(())
            }
            SpawnAdmissionOutcome::Ready(actual) if actual == child => Ok(()),
            _ => Err("spawn admission already failed".into()),
        }
    }

    pub fn fail(&self, detail: String) {
        let mut state = self.registry.state.lock();
        if let Some(record) = state.spawns.get_mut(&self.id) {
            if matches!(*record.outcome.borrow(), SpawnAdmissionOutcome::Pending) {
                record.outcome.send_replace(SpawnAdmissionOutcome::Failed {
                    child: record.child,
                    detail,
                });
            }
        }
    }

    pub fn outcome(&self) -> SpawnAdmissionOutcome {
        self.registry
            .state
            .lock()
            .spawns
            .get(&self.id)
            .map(|record| record.outcome.borrow().clone())
            .unwrap_or_else(|| SpawnAdmissionOutcome::Failed {
                child: None,
                detail: "spawn admission unavailable".into(),
            })
    }

    pub async fn wait_ready(&self) -> Result<ActorRef, String> {
        let mut outcome = {
            let state = self.registry.state.lock();
            state
                .spawns
                .get(&self.id)
                .ok_or("spawn admission unavailable")?
                .outcome
                .subscribe()
        };
        loop {
            let decision = outcome.borrow_and_update().clone();
            match decision {
                SpawnAdmissionOutcome::Ready(child) => return Ok(child),
                SpawnAdmissionOutcome::Failed { detail, .. } => return Err(detail),
                SpawnAdmissionOutcome::Pending => {}
            }
            outcome
                .changed()
                .await
                .map_err(|_| "spawn admission owner stopped".to_owned())?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn independent_admissions_keep_exact_terminal_replay_and_ignore_labels() {
        let registry = ActorAdmissionRegistry::new();
        let owner = ActorRef::first(crate::ActorId(1));
        let first = registry
            .claim_spawn(owner, SessionId(1), None, None)
            .unwrap();
        let second = registry
            .claim_spawn(owner, SessionId(1), None, None)
            .unwrap();
        assert_ne!(first.path, second.path);
        let child = ActorRef::first(crate::ActorId(2));
        first.authority.bind(owner, child).unwrap();
        assert!(first.authority.acknowledge(owner).is_err());
        second.authority.fail("workspace refused".into());
        first.authority.acknowledge(child).unwrap();
        first.authority.acknowledge(child).unwrap();
        first.authority.fail("late transport error".into());
        assert_eq!(first.authority.wait_ready().await.unwrap(), child);
        assert_eq!(first.authority.wait_ready().await.unwrap(), child);
        assert_eq!(
            second.authority.wait_ready().await.unwrap_err(),
            "workspace refused"
        );
        assert!(first
            .authority
            .bind(owner, ActorRef::first(crate::ActorId(3)))
            .is_err());
    }
    fn checkpoint(
        registry: &ActorAdmissionRegistry,
        issuer: ActorRef,
    ) -> (
        super::super::CheckpointToken,
        super::super::test_support::RuntimeCheckpointFixture,
    ) {
        checkpoint_with_limit(registry, issuer, Some(1))
    }

    fn checkpoint_with_limit(
        registry: &ActorAdmissionRegistry,
        issuer: ActorRef,
        maximum_active_children: Option<u16>,
    ) -> (
        super::super::CheckpointToken,
        super::super::test_support::RuntimeCheckpointFixture,
    ) {
        let mut runtime = super::super::test_support::RuntimeCheckpointFixture::new(SessionId(1));
        let captured = runtime
            .session
            .capture_checkpoint_scope(ScopeId::ROOT)
            .unwrap();
        let token = registry
            .capture_checkpoint(super::super::CheckpointCapture {
                metadata: super::super::CheckpointCaptureMetadata {
                    session: runtime.id,
                    name: "exact cut".into(),
                    issuer,
                    issuer_capabilities: crate::ActorCapabilities::default()
                        .with_descendant_budget(crate::DescendantBudget {
                            maximum_depth: 4,
                            maximum_active_children,
                        }),
                    issuer_model: None,
                    issuer_reasoning: None,
                    issuer_source_layer: crate::CheckpointSourceLayer::default(),
                    boundary: ContextCheckpointBoundary::Route {
                        actor_id: issuer.id.0,
                        incarnation: issuer.incarnation.0,
                        watch_id: 1,
                    },
                    issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
                },
                host_attachment: None,
                captured,
            })
            .expect("fixture checkpoint issuer is open");
        (token, runtime)
    }

    #[test]
    fn checkpoint_spawn_claim_linearizes_release_and_preserves_admitted_share() {
        for _ in 0..64 {
            let registry = ActorAdmissionRegistry::new();
            let owner = ActorRef::first(crate::ActorId(1));
            let (token, _runtime) = checkpoint(&registry, owner);
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let releasing = registry.clone();
            let release_token = token.clone();
            let ready = barrier.clone();
            let task = std::thread::spawn(move || {
                ready.wait();
                releasing
                    .release_checkpoint(&release_token, SessionId(1))
                    .unwrap();
            });
            barrier.wait();
            let admitted = registry.claim_spawn(owner, SessionId(1), Some(&token), None);
            task.join().unwrap();
            match admitted {
                Ok(claim) => {
                    assert_eq!(
                        claim.checkpoint.unwrap().lease().scope,
                        registry.state.lock().released_checkpoints[&token]
                            .cleanup
                            .scope()
                    );
                    claim
                        .authority
                        .fail("test releases unstarted reservation".into());
                }
                Err(SpawnClaimError::Checkpoint(CheckpointRefusal::ReleasedCheckpoint)) => {}
                other => panic!("unexpected release race outcome: {}", other.err().unwrap()),
            }
            assert!(matches!(
                registry.claim_spawn(owner, SessionId(1), Some(&token), None),
                Err(SpawnClaimError::Checkpoint(
                    CheckpointRefusal::ReleasedCheckpoint
                ))
            ));
        }
    }

    #[test]
    fn checkpoint_issuer_and_creator_ceilings_charge_pending_and_live_children() {
        let registry = ActorAdmissionRegistry::new();
        let issuer = ActorRef::first(crate::ActorId(1));
        let creator = ActorRef::first(crate::ActorId(2));
        let (token, _runtime) = checkpoint(&registry, issuer);
        assert!(matches!(
            registry.claim_spawn(creator, SessionId(2), Some(&token), None),
            Err(SpawnClaimError::Checkpoint(CheckpointRefusal::WrongSession))
        ));
        let admitted = registry
            .claim_spawn(creator, SessionId(1), Some(&token), Some(1))
            .unwrap();
        assert!(
            matches!(registry.claim_spawn(creator, SessionId(1), None, Some(1)),
            Err(SpawnClaimError::DescendantLimit { sponsor, maximum: 1 }) if sponsor == creator)
        );
        let stranger = ActorRef::first(crate::ActorId(3));
        assert!(
            matches!(registry.claim_spawn(stranger, SessionId(1), Some(&token), None),
            Err(SpawnClaimError::DescendantLimit { sponsor, maximum: 1 }) if sponsor == issuer)
        );
        let child = ActorRef::first(crate::ActorId(4));
        admitted.authority.bind(creator, child).unwrap();
        admitted.authority.acknowledge(child).unwrap();
        registry.release_checkpoint(&token, SessionId(1)).unwrap();
        // Revoking the checkpoint cannot forgive the creator's live work.
        assert!(matches!(
            registry.claim_spawn(creator, SessionId(1), None, Some(1)),
            Err(SpawnClaimError::DescendantLimit { .. })
        ));
        registry.retire_actor(child);
        registry
            .claim_spawn(creator, SessionId(1), None, Some(1))
            .unwrap();
    }

    #[test]
    fn failed_unbound_child_releases_only_its_own_reserved_capacity() {
        let registry = ActorAdmissionRegistry::new();
        let owner = ActorRef::first(crate::ActorId(1));
        let first = registry
            .claim_spawn(owner, SessionId(1), None, Some(2))
            .unwrap();
        let second = registry
            .claim_spawn(owner, SessionId(1), None, Some(2))
            .unwrap();
        assert!(registry
            .claim_spawn(owner, SessionId(1), None, Some(2))
            .is_err());
        first.authority.fail("workspace refused".into());
        let third = registry
            .claim_spawn(owner, SessionId(1), None, Some(2))
            .unwrap();
        assert_eq!(second.authority.outcome(), SpawnAdmissionOutcome::Pending);
        assert_eq!(third.authority.outcome(), SpawnAdmissionOutcome::Pending);
        assert!(registry
            .claim_spawn(owner, SessionId(1), None, Some(2))
            .is_err());
    }
    #[test]
    fn pre_start_identity_failure_retains_identity_and_releases_reserved_capacity() {
        let registry = ActorAdmissionRegistry::new();
        let owner = ActorRef::first(crate::ActorId(1));
        let failed = registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .unwrap();
        let child = ActorRef::first(crate::ActorId(2));
        failed.authority.reserve_child(owner, child).unwrap();
        assert!(registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .is_err());
        failed.authority.fail("pre_start journal refused".into());
        assert_eq!(
            failed.authority.outcome(),
            SpawnAdmissionOutcome::Failed {
                child: Some(child),
                detail: "pre_start journal refused".into(),
            }
        );
        assert!(matches!(
            failed.authority.error("pre_start journal refused".into()),
            crate::start::SpawnError::SpawnPartialFailure(
                crate::start::SpawnRetainedResources::SpawnRetainedActor((2, 1), None),
                _,
                _,
            )
        ));
        registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .unwrap();
        assert!(!registry.state.lock().active.contains(&child));
    }
    #[test]
    fn each_later_startup_failure_preserves_prepared_workspace_without_an_actor() {
        use tidepool_bridge_effects::{
            WtGitOid, WtWorktreeHandle, WtWorktreeId, WtWorktreeReceipt,
        };
        for stage in [
            "source admission",
            "child session provision",
            "custody transfer",
            "kernel admission",
        ] {
            let registry = ActorAdmissionRegistry::new();
            let owner = ActorRef::first(crate::ActorId(1));
            let claim = registry
                .claim_spawn(owner, SessionId(1), None, None)
                .unwrap();
            let workspace = WtWorktreeHandle {
                handle_receipt: WtWorktreeReceipt {
                    tree_id: WtWorktreeId {
                        raw: "retained-backing".into(),
                    },
                    cwd: "/retained-backing".into(),
                    branch: None,
                    source_head: WtGitOid {
                        raw: "0123456789012345678901234567890123456789".into(),
                    },
                    snapshot_ref: None,
                    created_at: 0,
                },
            };
            claim.authority.retain_workspace(workspace.clone());
            claim.authority.fail(stage.into());
            match claim.authority.error(stage.into()) {
                crate::start::SpawnError::SpawnPartialFailure(
                    crate::start::SpawnRetainedResources::SpawnRetainedWorkspace(retained),
                    SpawnCleanupOutcome::NotNeeded,
                    detail,
                ) => {
                    assert_eq!(retained, workspace);
                    assert_eq!(detail, stage);
                }
                _ => panic!("partial workspace identity was discarded at {stage}"),
            }
        }
    }

    #[test]
    fn delegated_children_keep_issuer_budget_for_fresh_descendants_and_new_captures() {
        let registry = ActorAdmissionRegistry::new();
        let issuer = ActorRef::first(crate::ActorId(1));
        let creator = ActorRef::first(crate::ActorId(2));
        let child = ActorRef::first(crate::ActorId(3));
        let grandchild = ActorRef::first(crate::ActorId(4));
        let foreign_creator = ActorRef::first(crate::ActorId(5));
        let (token, _runtime) = checkpoint_with_limit(&registry, issuer, Some(2));
        let delegated = registry
            .claim_spawn(creator, SessionId(1), Some(&token), None)
            .unwrap();
        delegated.authority.bind(creator, child).unwrap();
        delegated.authority.acknowledge(child).unwrap();
        let grandchild_claim = registry
            .claim_spawn(child, SessionId(1), None, None)
            .unwrap();
        grandchild_claim.authority.bind(child, grandchild).unwrap();
        grandchild_claim.authority.acknowledge(grandchild).unwrap();
        assert!(matches!(
            registry.claim_spawn(child, SessionId(1), None, None),
            Err(SpawnClaimError::DescendantLimit { sponsor, maximum: 2 }) if sponsor == issuer
        ));
        let (next_token, _next_runtime) = checkpoint_with_limit(&registry, child, None);
        registry.release_checkpoint(&token, SessionId(1)).unwrap();
        registry.retire_actor(child);
        let foreign_claim = registry
            .claim_spawn(foreign_creator, SessionId(1), Some(&next_token), None)
            .unwrap();
        assert!(matches!(
            registry.claim_spawn(foreign_creator, SessionId(1), Some(&next_token), None),
            Err(SpawnClaimError::DescendantLimit { sponsor, maximum: 2 }) if sponsor == issuer
        ));
        // Failure releases this reservation, while the grandchild remains charged.
        foreign_claim.authority.fail("workspace refused".into());
        registry.retire_actor(grandchild);
        registry.retire_actor(issuer);
        registry
            .claim_spawn(foreign_creator, SessionId(1), Some(&next_token), None)
            .unwrap();
    }

    #[test]
    fn failed_bound_child_keeps_capacity_until_its_exact_incarnation_retires() {
        let registry = ActorAdmissionRegistry::new();
        let owner = ActorRef::first(crate::ActorId(1));
        let child = ActorRef::first(crate::ActorId(2));
        let admission = registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .unwrap();
        admission.authority.reserve_child(owner, child).unwrap();
        admission.authority.bind(owner, child).unwrap();
        admission.authority.fail("provider startup failed".into());
        admission
            .authority
            .retain_cleanup(SpawnCleanupOutcome::Unconfirmed("host retained".into()));
        assert!(matches!(
            registry.claim_spawn(owner, SessionId(1), None, Some(1)),
            Err(SpawnClaimError::DescendantLimit { .. })
        ));
        registry.retire_actor(ActorRef {
            incarnation: crate::Incarnation(2),
            ..child
        });
        assert!(registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .is_err());
        registry.retire_actor(child);
        let replacement = registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .unwrap();
        registry.retire_actor(child);
        assert_eq!(
            replacement.authority.outcome(),
            SpawnAdmissionOutcome::Pending
        );
        assert!(registry
            .claim_spawn(owner, SessionId(1), None, Some(1))
            .is_err());
    }

    #[derive(Clone, Debug)]
    enum AccountingOperation {
        Claim { creator: usize, checkpoint: bool },
        Reserve(usize),
        Bind(usize),
        Acknowledge(usize),
        Fail(usize),
        Retire(usize),
    }

    fn accounting_operation() -> impl proptest::strategy::Strategy<Value = AccountingOperation> {
        use proptest::prelude::*;
        prop_oneof![
            4 => (0usize..32, any::<bool>()).prop_map(|(creator, checkpoint)|
                AccountingOperation::Claim { creator, checkpoint }),
            1 => (0usize..32).prop_map(AccountingOperation::Reserve),
            2 => (0usize..32).prop_map(AccountingOperation::Bind),
            1 => (0usize..32).prop_map(AccountingOperation::Acknowledge),
            2 => (0usize..32).prop_map(AccountingOperation::Fail),
            2 => (0usize..32).prop_map(AccountingOperation::Retire),
        ]
    }

    struct ModelAdmission {
        authority: SpawnAdmission,
        creator: ActorRef,
        context: Option<ActorRef>,
        child: ActorRef,
        sponsors: HashSet<ActorRef>,
        pending: bool,
        bound: bool,
        active: bool,
    }

    // Recompute sponsor reachability from explicit creator/context edges. The
    // oracle neither reads registry ancestry nor copies its flattened sponsors.
    fn reachable_sponsors(
        edges: &HashMap<ActorRef, Vec<ActorRef>>,
        creator: ActorRef,
        checkpoint_issuer: Option<ActorRef>,
    ) -> HashSet<ActorRef> {
        let mut reachable = HashSet::from([creator]);
        reachable.extend(checkpoint_issuer);
        loop {
            let before = reachable.len();
            for (actor, parents) in edges {
                if reachable.contains(actor) {
                    reachable.extend(parents.iter().copied());
                }
            }
            if reachable.len() == before {
                return reachable;
            }
        }
    }

    fn property_config() -> proptest::test_runner::Config {
        let mut config = proptest::test_runner::Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(
                proptest::test_runner::FileFailurePersistence::Direct(path),
            ));
        }
        config
    }

    proptest::proptest! {
        #![proptest_config(property_config())]

        #[test]
        fn independent_admission_histories_match_sponsor_graph_model(
            maximum in 1u16..7,
            operations in proptest::collection::vec(accounting_operation(), 1..96),
        ) {
            let registry = ActorAdmissionRegistry::new();
            let issuer = ActorRef::first(crate::ActorId(1));
            let root_creator = ActorRef::first(crate::ActorId(2));
            let (token, _runtime) = checkpoint_with_limit(&registry, issuer, Some(maximum));
            let _creator_capture = checkpoint_with_limit(&registry, root_creator, Some(maximum));
            let mut edges = HashMap::<ActorRef, Vec<ActorRef>>::new();
            let mut admissions = Vec::<ModelAdmission>::new();
            let mut next_actor = 3;
            for (ordinal, operation) in operations.iter().enumerate() {
                match *operation {
                    AccountingOperation::Claim { creator, checkpoint } => {
                        let creators = [issuer, root_creator].into_iter()
                            .chain(admissions.iter().filter(|record| record.active).map(|record| record.child))
                            .collect::<Vec<_>>();
                        let creator = creators[creator % creators.len()];
                        let context = checkpoint.then_some(issuer);
                        let sponsors = reachable_sponsors(&edges, creator, context);
                        let exhausted = sponsors.iter().any(|sponsor| {
                            admissions.iter().filter(|record| {
                                (record.pending || record.active) && record.sponsors.contains(sponsor)
                            }).count() >= usize::from(maximum)
                        });
                        let claim = registry.claim_spawn(
                            creator, SessionId(1), checkpoint.then_some(&token),
                            Some(usize::from(maximum)),
                        );
                        proptest::prop_assert_eq!(claim.is_err(), exhausted,
                            "step {}: {:?}; edges={:?}", ordinal, operation, edges);
                        if let Ok(claim) = claim {
                            admissions.push(ModelAdmission {
                                authority: claim.authority,
                                creator,
                                context,
                                child: ActorRef::first(crate::ActorId(next_actor)),
                                sponsors,
                                pending: true,
                                bound: false,
                                active: false,
                            });
                            next_actor += 1;
                        }
                    }
                    _ if admissions.is_empty() => {}
                    AccountingOperation::Reserve(selected) => {
                        let len = admissions.len();
                        let record = &mut admissions[selected % len];
                        let result = record.authority.reserve_child(record.creator, record.child);
                        proptest::prop_assert_eq!(result.is_ok(), record.pending);
                    }
                    AccountingOperation::Bind(selected) => {
                        let len = admissions.len();
                        let record = &mut admissions[selected % len];
                        let result = record.authority.bind(record.creator, record.child);
                        proptest::prop_assert_eq!(result.is_ok(), record.pending);
                        if result.is_ok() {
                            edges.insert(record.child,
                                [Some(record.creator), record.context].into_iter().flatten().collect());
                            record.bound = true;
                            record.active = true;
                        }
                    }
                    AccountingOperation::Acknowledge(selected) => {
                        let len = admissions.len();
                        let record = &mut admissions[selected % len];
                        if record.pending && record.bound {
                            record.authority.acknowledge(record.child).unwrap();
                            record.pending = false;
                        }
                    }
                    AccountingOperation::Fail(selected) => {
                        let len = admissions.len();
                        let record = &mut admissions[selected % len];
                        record.authority.fail("generated startup refusal".into());
                        record.pending = false;
                    }
                    AccountingOperation::Retire(selected) => {
                        let len = admissions.len();
                        let record = &mut admissions[selected % len];
                        registry.retire_actor(record.child);
                        record.active = false;
                    }
                }
            }
        }

        #[test]
        fn concurrent_independent_admissions_share_one_sponsor_ceiling(
            maximum in 1u16..5,
            contenders in 2usize..9,
            use_checkpoint in proptest::bool::ANY,
        ) {
            let registry = ActorAdmissionRegistry::new();
            let issuer = ActorRef::first(crate::ActorId(1));
            let (token, _runtime) = checkpoint_with_limit(&registry, issuer, Some(maximum));
            let barrier = Arc::new(std::sync::Barrier::new(contenders + 1));
            let tasks = (0..contenders).map(|index| {
                let registry = registry.clone();
                let token = token.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let owner = if use_checkpoint {
                        ActorRef::first(crate::ActorId(index as u64 + 2))
                    } else { issuer };
                    registry.claim_spawn(
                        owner, SessionId(1), use_checkpoint.then_some(&token), None,
                    )
                })
            }).collect::<Vec<_>>();
            barrier.wait();
            let admitted = tasks.into_iter().map(|task| task.join().unwrap())
                .filter_map(Result::ok).collect::<Vec<_>>();
            proptest::prop_assert_eq!(admitted.len(), contenders.min(usize::from(maximum)));
            for (index, claim) in admitted.iter().enumerate() {
                let child = ActorRef::first(crate::ActorId(index as u64 + 100));
                let owner = registry.state.lock().spawns[&claim.authority.id].owner;
                claim.authority.reserve_child(owner, child).unwrap();
                if index == 0 {
                    claim.authority.fail("reserved startup failed".into());
                } else {
                    claim.authority.bind(owner, child).unwrap();
                    claim.authority.acknowledge(child).unwrap();
                }
            }
            let owner = if use_checkpoint { ActorRef::first(crate::ActorId(999)) } else { issuer };
            let replacement = registry.claim_spawn(
                owner, SessionId(1), use_checkpoint.then_some(&token), None,
            );
            proptest::prop_assert!(replacement.is_ok(), "one failed reservation must free capacity");
            if contenders >= usize::from(maximum) {
                proptest::prop_assert!(matches!(
                    registry.claim_spawn(owner, SessionId(1), use_checkpoint.then_some(&token), None),
                    Err(SpawnClaimError::DescendantLimit { .. })
                ), "remaining live children and replacement retain the sponsor ceiling");
            }
        }
    }
}
