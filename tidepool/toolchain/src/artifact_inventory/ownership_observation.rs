//! Explicit observations of existing inventory owners, never admission evidence.

use super::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub enum OwnershipCensusStatus {
    #[default]
    Complete,
    RowBudget,
    InventoryBusy,
    InventoryPoisoned,
}

/// These owners are outside the existing weak read-cache registry. Missing
/// observation is not a zero count or evidence that an owner was released.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub enum UnavailableCensusCoverage {
    #[default]
    Unavailable,
}

/// A bounded, non-atomic census of this inventory's registered views and proof
/// table. Counts are lower bounds when partial. Logical counts sum references;
/// unique counts compare allocation addresses while their owners are held.
/// Bytes cover only already encoded scope leaves, not allocator capacity, RSS,
/// artifact payloads, materialization files or acquired closure record bytes.
/// Detached metadata and installed targets can outlive registered views and are
/// outside this census. Lease, per-view payload and materialization source
/// coverage is explicitly unavailable: observing those leases would change
/// Arc uniqueness. Observation never initializes derived caches.
/// Registered snapshots are the registry's retained owners, which may precede
/// a view's private initializer updates; they do not establish its current
/// lease snapshot identity.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ArtifactOwnershipCensus {
    pub status: OwnershipCensusStatus,
    pub row_budget: usize,
    pub rows_examined: usize,
    pub wall_ns: u64,
    pub registry_slots: usize,
    pub live_views: usize,
    pub lease_coverage: UnavailableCensusCoverage,
    pub payload_per_view_coverage: UnavailableCensusCoverage,
    pub materialization_source_coverage: UnavailableCensusCoverage,
    pub unique_registered_snapshots: usize,
    pub logical_registered_scope_references: usize,
    pub logical_registered_root_references: usize,
    pub logical_registered_custody_references: usize,
    pub initialized_read_projections: usize,
    pub initialized_selected_nodes: usize,
    pub logical_projection_nodes: usize,
    pub logical_projection_entries: usize,
    pub logical_selected_nodes: usize,
    pub initialized_dependencies: usize,
    pub logical_dependency_edges: usize,
    pub initialized_native_indexes: usize,
    pub logical_native_groups: usize,
    pub initialized_metadata: usize,
    pub initialized_inherited_materializations: usize,
    pub logical_inherited_materializations: usize,
    pub proof_table_entries: usize,
    pub proofs_examined: usize,
    pub proof_nodes: usize,
    pub proof_edges: usize,
    pub proof_direct_ancestors: usize,
    pub encoded_proofs: usize,
    pub unencoded_proofs: usize,
    pub logical_encoded_scope_bytes: u64,
    pub unique_encoded_scope_bytes: u64,
}

impl ArtifactOwnershipCensus {
    fn row(&mut self) -> bool {
        if self.rows_examined == self.row_budget {
            self.status = OwnershipCensusStatus::RowBudget;
            false
        } else {
            self.rows_examined += 1;
            true
        }
    }
}

impl ArtifactInventory {
    pub(super) fn observe_ownership_phase(&self, boundary: &'static str) -> OwnershipCensusScope {
        static ROW_BUDGET: OnceLock<Option<usize>> = OnceLock::new();
        let budget = tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG)
            .then(|| {
                *ROW_BUDGET.get_or_init(|| {
                    std::env::var("TIDEPOOL_OWNERSHIP_CENSUS_ROWS")
                        .ok()
                        .and_then(|value| value.parse::<usize>().ok())
                        .filter(|rows| *rows > 0)
                })
            })
            .flatten();
        let scope = OwnershipCensusScope {
            inventory: budget.map(|budget| (self.clone(), budget)),
            boundary,
            outcome: OwnershipCensusOutcome::EarlyExit,
        };
        scope.emit(
            OwnershipCensusEdge::Before,
            OwnershipCensusOutcome::InProgress,
        );
        scope
    }

    /// Opt-in phase-boundary observation. The row budget bounds registry,
    /// read-cache and proof enumeration. A contended inventory lock is
    /// reported rather than waited for. No ownership registry is added.
    pub fn ownership_census(&self, row_budget: usize) -> ArtifactOwnershipCensus {
        let started = std::time::Instant::now();
        let mut census = ArtifactOwnershipCensus {
            row_budget,
            ..Default::default()
        };
        self.observe_ownership(&mut census);
        census.wall_ns = started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        census
    }

    fn observe_ownership(&self, census: &mut ArtifactOwnershipCensus) {
        let state = match self.0.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::WouldBlock) => {
                census.status = OwnershipCensusStatus::InventoryBusy;
                return;
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                census.status = OwnershipCensusStatus::InventoryPoisoned;
                return;
            }
        };
        census.registry_slots = state.views.len();
        census.proof_table_entries = state.selection_plans.len();
        let mut snapshots = BTreeSet::new();
        for registered in state.views.values() {
            if !census.row() {
                return;
            }
            snapshots.insert(Arc::as_ptr(&registered.selection) as usize);
            census.unique_registered_snapshots = snapshots.len();
            census.logical_registered_scope_references += registered.selection.scopes.len();
            census.logical_registered_root_references += registered.selection.roots.len();
            census.logical_registered_custody_references +=
                registered.selection.custody_roots.len();
            let Some(reads) = registered.reads.upgrade() else {
                continue;
            };
            census.live_views += 1;
            if let Some(nodes) = reads.membership.selected_nodes.get() {
                census.initialized_selected_nodes += 1;
                census.logical_selected_nodes += nodes.len();
            }
            if let Some(projection) = reads.read_projection.get() {
                census.initialized_read_projections += 1;
                census.logical_projection_nodes += projection.nodes.len();
                census.logical_projection_entries += projection.entries.len();
                if let Some(dependencies) = projection.dependencies.get() {
                    census.initialized_dependencies += 1;
                    census.logical_dependency_edges += dependencies.len();
                }
                if let Some(native) = projection.native_selection.get() {
                    census.initialized_native_indexes += 1;
                    census.logical_native_groups += native.groups.len();
                }
                census.initialized_metadata += usize::from(projection.metadata.get().is_some());
            }
            if let Some(materializations) = reads.inherited_materializations.get() {
                census.initialized_inherited_materializations += 1;
                census.logical_inherited_materializations += materializations.len();
            }
        }
        let mut encoded = BTreeSet::new();
        for proof in state.selection_plans.values() {
            if !census.row() {
                return;
            }
            census.proofs_examined += 1;
            census.proof_nodes += proof.proof().nodes.len();
            census.proof_edges += proof.proof().dependencies.len();
            census.proof_direct_ancestors += proof.direct_ancestors().len();
            if let Some(bytes) = proof.observed_encoded_bytes() {
                census.encoded_proofs += 1;
                census.logical_encoded_scope_bytes = census
                    .logical_encoded_scope_bytes
                    .saturating_add(bytes.len() as u64);
                if encoded.insert((bytes.as_ptr() as usize, bytes.len())) {
                    census.unique_encoded_scope_bytes = census
                        .unique_encoded_scope_bytes
                        .saturating_add(bytes.len() as u64);
                }
            } else {
                census.unencoded_proofs += 1;
            }
        }
    }
}

pub(super) struct OwnershipCensusScope {
    inventory: Option<(ArtifactInventory, usize)>,
    boundary: &'static str,
    outcome: OwnershipCensusOutcome,
}

#[derive(Clone, Copy, Debug)]
enum OwnershipCensusOutcome {
    InProgress,
    Complete,
    Error,
    EarlyExit,
    Panic,
}

#[derive(Clone, Copy, Debug)]
enum OwnershipCensusEdge {
    Before,
    After,
}

impl OwnershipCensusScope {
    pub(super) fn finish(&mut self, success: bool) {
        self.outcome = if success {
            OwnershipCensusOutcome::Complete
        } else {
            OwnershipCensusOutcome::Error
        };
    }

    fn emit(&self, edge: OwnershipCensusEdge, outcome: OwnershipCensusOutcome) {
        if let Some((inventory, budget)) = &self.inventory {
            let census = inventory.ownership_census(*budget);
            let census_json =
                serde_json::to_string(&census).expect("primitive ownership observations");
            tracing::debug!(target: "exomonad_harness::timing",
                phase = "compiler_ownership_census", boundary = self.boundary,
                edge = ?edge, outcome = ?outcome, coverage = "inventory_registry_only", census_json,
                "compiler ownership census");
        }
    }
}

impl Drop for OwnershipCensusScope {
    fn drop(&mut self) {
        self.emit(
            OwnershipCensusEdge::After,
            if std::thread::panicking() {
                OwnershipCensusOutcome::Panic
            } else {
                self.outcome
            },
        );
    }
}
