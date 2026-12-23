//! A session binding has two halves keyed by a [`SessionVarId`]. GHC emits
//! its type into a generation-specific `Tidepool.Session.Val.G<g>` interface.
//! The resident machine supplies the rooted [`BoundValue`] for the same id.
//!
//! Each scope reads one persistent name map. A fork shares its parent's
//! effective map as the new scope's immutable base. Local writes and
//! declaration masks change only the receiving scope's map. Promotion places
//! a binding in the receiving scope without changing its defining owner.
//!
//! Exact membership includes shadowed generations. Compiled fragments keep
//! resolving their original ids across name changes, and readers, reservations
//! and promotions lease storage independently. Sharing a machine handle never
//! widens another scope's membership.
//!
//! The table owns scope identity, liveness and retirement. No-argument
//! methods refer to the permanent [`ScopeId::ROOT`].

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use rpds::{HashTrieMapSync, HashTrieSetSync};
use tidepool_repr::{BindingName, SessionModule, SessionVarId};

use crate::prepared_program::{GroupInstanceId, NativeInstanceLease};
use crate::scope::ScopeId;

/// Identity of one immutable value-binding view captured for a child scope.
///
/// IDs are monotonic within a resident session and never reused. The ID is
/// presentation/provenance; `SessionVarId` remains the binding authority.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BindingTipId(pub u64);

/// A fork's inherited tip is fixed, so only its own revision can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingScopeWitness {
    scope: ScopeId,
    revision: u64,
}

#[derive(Clone, Debug)]
struct SnapshotOrigin {
    table: Weak<()>,
    scope: ScopeId,
}

impl PartialEq for SnapshotOrigin {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope && self.table.ptr_eq(&other.table)
    }
}

impl Eq for SnapshotOrigin {}

/// Selection and custody are local to a root or captured frame. Replacing
/// its revision discards validation. No snapshot or lease is retained.
#[derive(Default)]
struct ScopeRevision {
    number: u64,
    checked_after_removal: AtomicU64,
}

/// One record per live scope, even when no names are visible.
#[derive(Default)]
struct ScopeState {
    names: ScopeNames,
    revision: ScopeRevision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingScopeMutationError {
    Identity(BindingIdentityError),
    Selection(BindingPromotionError),
}

impl From<BindingIdentityError> for BindingScopeMutationError {
    fn from(error: BindingIdentityError) -> Self {
        Self::Identity(error)
    }
}

impl From<BindingPromotionError> for BindingScopeMutationError {
    fn from(error: BindingPromotionError) -> Self {
        Self::Selection(error)
    }
}

/// Immutable lexical winners, retained identities and native custody for one
/// scope. Holding this observation neither acquires leases nor selects every
/// available native source. Cache revisions do not participate in equality.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingScopeSnapshot {
    origin: SnapshotOrigin,
    inherited: Option<BindingTipId>,
    names: ScopeNames,
    dependencies: HashTrieSetSync<SessionVarId>,
    available: SourceMembership,
    selection: SourceSelectionView,
}

impl BindingScopeSnapshot {
    /// The scope whose roots this table issued.
    #[must_use]
    pub fn scope(&self) -> ScopeId {
        self.origin.scope
    }

    /// Read an exact lexical winner without enumerating unrelated names.
    #[must_use]
    pub fn winner(&self, name: &BindingName) -> Option<SessionVarId> {
        self.names.get(name).map(|placement| placement.binding)
    }

    /// Effective names and their exact winners. Consumers that persist these
    /// rows choose the order required by their format.
    pub fn visible_bindings(&self) -> impl Iterator<Item = (&BindingName, SessionVarId)> + '_ {
        self.names
            .iter()
            .map(|(name, placement)| (name, placement.binding))
    }

    /// All physical coordinates retained by the scope, including those held
    /// solely for published values. Canonical order is materialized on demand.
    #[must_use]
    pub fn available_sources(&self) -> &SourceLeaseKeys {
        self.available.ordered()
    }
}

/// Only an installed scope or a checked preparation can supply the roots of
/// a snapshot. Prepared names and custody must both come from that same edit.
enum ScopeSnapshotView<'a> {
    Installed(ScopeId),
    Declaration {
        changes: &'a PreparedDeclarationBindingChanges,
        origin: Option<&'a PreparedSourceOwnerOrigin>,
    },
    Promotion(&'a PreparedBindingPromotion),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("binding identity {id:?} already belongs to another immutable entry")]
pub struct BindingIdentityError {
    pub id: SessionVarId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingPromotionError {
    DeadScope(ScopeId),
    MissingOrForeignBinding,
    NotCurrentInSource,
    DuplicateName,
    MissingOrForeignSourceInstance,
    ConflictingSourceOrigin,
    MissingSourceDomain,
    MissingAuthoredBindingSupport,
    UnverifiableSourceSelection,
    StaleOrForeignDeclarationPreparation,
    StaleOrForeignPromotion,
    LeaseCountExhausted,
    MutationWitnessExhausted { revision: u64, advances: usize },
}

/// Exact binding writes and dependency leases checked before a publication
/// decision. The caller holds the owning machine checkout through commit.
struct BindingPromotionPlan {
    source: ScopeId,
    target: ScopeId,
    writes: Vec<(BindingName, SessionVarId)>,
    retained: HashSet<SessionVarId>,
    source_instances: HashSet<SourceLeaseKey>,
    source_origins: HashMap<tidepool_repr::execution_schema::HomeCodeOwner, AuthoredSourceOrigin>,
    source_domains: HashMap<crate::prepared_program::SourceInstanceDomain, SourceDomainRecord>,
    next_tip: Option<u64>,
}

/// Preview of a promotion. Only the issuing table may turn this into
/// an exclusive reservation before claiming the durable commit.
pub struct PreparedBindingPromotion {
    baseline: BindingPreparationBaseline,
    plan: BindingPromotionPlan,
    names: PreparedNameChanges,
    custody: PreparedBindingCustody,
    selection: SourceSelectionView,
}

/// An admitted World execution's exact source-selection suffix. The binding
/// owner issues this from the unchanged private scope and the completed private
/// scope so publication can apply only the private changes to the latest public
/// selection. The snapshots are deliberately not public authority.
#[derive(Clone, Debug)]
pub(crate) struct PreparedWorldExecutionSelection {
    admitted: BindingScopeSnapshot,
    completed: BindingScopeSnapshot,
}

/// The exact writes and native selection of one completed private execution.
/// Both endpoint scopes come from the fork. A retry chooses a new predecessor
/// in that same public scope, never a different source or set of writes.
#[derive(Debug)]
pub struct FrozenWorldBindings {
    selection: PreparedWorldExecutionSelection,
    winners: Vec<(String, SessionVarId)>,
}

impl FrozenWorldBindings {
    /// Canonical lexical order for both durable publication and inspection.
    pub fn winners(&self) -> &[(String, SessionVarId)] {
        &self.winners
    }

    pub fn replaces(&self, name: &str) -> bool {
        self.winners
            .binary_search_by(|(head, _)| head.as_str().cmp(name))
            .is_ok()
    }
}

/// An accepted declaration join also publishes its private native domains.
/// A binding-only publication cannot supply removals independently.
pub enum WorldDeclarationChanges<'a> {
    Unchanged,
    Joined {
        owners: &'a [tidepool_repr::execution_schema::HomeCodeOwner],
        replaced: &'a [String],
    },
}

struct PreparedBindingCustody {
    added: Vec<SessionVarId>,
    added_sources: Vec<SourceLeaseKey>,
    membership: PreparedMembership,
    new_promoted: Option<HashSet<SessionVarId>>,
    new_promoted_sources: Option<HashSet<SourceLeaseKey>>,
}

impl PreparedBindingPromotion {
    fn revision_advances(&self) -> usize {
        // Name changes and the installed source selection share one commit.
        self.names.changes.saturating_add(1)
    }
}

/// Borrowed view of the prepared root for the touched names. Each entry
/// retains its definition scope even when placed in another scope.
pub struct PreparedPromotionProjection<'a> {
    table: &'a BindingTable,
    prepared: &'a PreparedBindingPromotion,
    witness: BindingScopeWitness,
}

impl<'a> PreparedPromotionProjection<'a> {
    pub fn target_scope(&self) -> ScopeId {
        self.prepared.plan.target
    }

    pub fn visible_changes(
        &self,
    ) -> impl Iterator<Item = (&'a BindingName, Option<&'a BindingEntry>)> + '_ {
        self.prepared.names.visible_changes(self.table)
    }

    /// Exact custody selected by this prepared promotion, including hidden
    /// authored dependencies and separately admitted value writes. The runtime
    /// checks these entries' current native handles before its commit claim.
    pub fn retained_bindings(
        &self,
    ) -> impl Iterator<Item = Result<&'a BindingEntry, BindingPromotionError>> + '_ {
        self.prepared.plan.retained.iter().map(|id| {
            self.table
                .live
                .get(id)
                .ok_or(BindingPromotionError::MissingOrForeignBinding)
        })
    }

    /// Exact post-commit scope facts for this prepared promotion.
    pub fn into_scope_facts(
        self,
    ) -> Result<(BindingScopeWitness, BindingScopeSnapshot), BindingPromotionError> {
        let scope = self.target_scope();
        self.table.validate_source_domain_selection_in(scope)?;
        let snapshot = self
            .table
            .build_scope_snapshot(ScopeSnapshotView::Promotion(self.prepared));
        Ok((self.witness, snapshot))
    }
}

pub struct PreparedSourceOwnerOrigin {
    scope: ScopeId,
    owner: tidepool_repr::execution_schema::HomeCodeOwner,
    selection: SourceSelectionView,
    baseline: BindingPreparationBaseline,
}

/// The exact declaration shadowing and native custody reserved for publication.
pub struct PreparedDeclarationBindingChanges {
    names: PreparedNameChanges,
    baseline: BindingPreparationBaseline,
    custody: Option<PreparedBindingCustody>,
    support: Option<Arc<FrozenDeclarationBindingSupport>>,
}

/// An observation of this table instance and its exact preparation revision.
/// The marker has no binding, source, or resource ownership.
struct BindingPreparationBaseline {
    table: Arc<()>,
    revision: u64,
}

/// The exact touched-name selections and witness after committing the borrowed
/// origin followed by this declaration delta. No binding inventory is captured.
pub struct PreparedDeclarationProjection<'a> {
    table: &'a BindingTable,
    changes: &'a PreparedDeclarationBindingChanges,
    origin: Option<&'a PreparedSourceOwnerOrigin>,
    witness: BindingScopeWitness,
}

impl<'a> PreparedDeclarationProjection<'a> {
    pub fn target_scope(&self) -> ScopeId {
        self.changes.names.scope
    }

    #[cfg(test)]
    fn scope_witness(&self) -> &BindingScopeWitness {
        &self.witness
    }

    /// Freeze exact binding membership and the post-commit source selection.
    pub fn into_scope_facts(
        self,
    ) -> Result<(BindingScopeWitness, BindingScopeSnapshot), BindingPromotionError> {
        self.table
            .validate_source_domain_selection_in(self.target_scope())?;
        let snapshot = self
            .table
            .build_scope_snapshot(ScopeSnapshotView::Declaration {
                origin: self.origin,
                changes: self.changes,
            });
        Ok((self.witness, snapshot))
    }

    pub fn visible_changes(
        &self,
    ) -> impl Iterator<Item = (&'a BindingName, Option<&'a BindingEntry>)> + '_ {
        self.changes.names.visible_changes(self.table)
    }
}

/// Keep exclusive ownership from the last fallible check through publication.
#[must_use = "dropping the reservation cancels the promotion"]
pub struct ReservedPromotion<'a> {
    table: &'a mut BindingTable,
    names: PreparedNameChanges,
    custody: PreparedBindingCustody,
    selection: PreparedSourceSelectionReplacement,
    next_tip: Option<u64>,
}

impl<'a> ReservedPromotion<'a> {
    /// Return the same table for native retirement while the checkout is held.
    pub fn commit(self) -> &'a mut BindingTable {
        let target = self.names.scope;
        let table = self.table;
        table.install_binding_custody(target, self.custody);
        table.source_selection.commit(self.selection);
        if let Some(next_tip) = self.next_tip {
            table.next_tip = next_tip;
        }
        // Name changes and selection advance the witness together.
        let advances = self.names.changes + 1;
        table.install_name_changes(self.names);
        table.changed_by(target, advances);
        table
    }
}

/// The declaration's source origin and native custody install together.
#[must_use = "dropping the reservation cancels the declaration"]
pub struct ReservedDeclaration<'a> {
    table: &'a mut BindingTable,
    origin: Option<PreparedSourceSelectionReplacement>,
    names: PreparedNameChanges,
    custody: Option<PreparedBindingCustody>,
    revision: u64,
}

impl<'a> ReservedDeclaration<'a> {
    pub fn commit(self) -> &'a mut BindingTable {
        let table = self.table;
        let scope = self.names.scope;
        if let Some(origin) = self.origin {
            table.source_selection.commit(origin);
        }
        if let Some(custody) = self.custody {
            table.install_binding_custody(scope, custody);
        }
        table.install_name_changes(self.names);
        if self.revision != table.revision {
            table.install_revision(scope, self.revision);
        }
        table
    }
}

/// The scope that installed a name controls generation comparisons. The
/// defining scope on `BindingEntry` instead identifies the original owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NamePlacement {
    placed_in: ScopeId,
    binding: SessionVarId,
}

type ScopeNames = HashTrieMapSync<BindingName, NamePlacement>;

struct PreparedNameChanges {
    scope: ScopeId,
    after: ScopeNames,
    touched: Vec<BindingName>,
    changes: usize,
}

impl PreparedNameChanges {
    /// Declaration masks win over writes to the same name. Report every
    /// touched name once, including a mask that found no visible value.
    fn mask(&mut self, removed: &[String]) {
        if removed.is_empty() {
            return;
        }
        let mut masks: HashSet<_> = removed.iter().map(String::as_str).collect();
        self.touched.retain(|name| !masks.contains(name.0.as_str()));
        for name in removed {
            if masks.remove(name.as_str()) {
                let key = BindingName(name.clone());
                self.changes += usize::from(self.after.remove_mut(&key));
                self.touched.push(key);
            }
        }
    }

    fn visible_changes<'a>(
        &'a self,
        table: &'a BindingTable,
    ) -> impl Iterator<Item = (&'a BindingName, Option<&'a BindingEntry>)> + 'a {
        self.touched.iter().map(|name| {
            let winner = self
                .after
                .get(name)
                .map(|placement| &table.live[&placement.binding]);
            (name, winner)
        })
    }
}

struct PreparedMembership {
    retained: HashTrieSetSync<SessionVarId>,
    sources: SourceMembership,
    added_bindings: Vec<SessionVarId>,
    added_sources: Vec<SourceLeaseKey>,
    new: Option<CapturableMembership>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceDomainRecord {
    selected: HashTrieSetSync<SourceLeaseKey>,
    authored: HashTrieMapSync<tidepool_repr::execution_schema::HomeCodeOwner, AuthoredSourceOrigin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AuthoredSourceOrigin {
    domain: crate::prepared_program::SourceInstanceDomain,
    support: Option<Arc<FrozenDeclarationBindingSupport>>,
}

/// An issued set can be empty. The shared allocation identifies the issuer
/// when pairing a prepared origin with its exact declaration changes.
#[derive(Debug, PartialEq, Eq)]
struct FrozenDeclarationBindingSupport {
    roots: HashTrieSetSync<SessionVarId>,
}

impl PreparedSourceOwnerOrigin {
    fn binding_support(&self) -> Option<&Arc<FrozenDeclarationBindingSupport>> {
        self.selection
            .domains
            .get(&self.selection.current)?
            .authored
            .get(&self.owner)?
            .support
            .as_ref()
    }
}

impl SourceDomainRecord {
    fn empty() -> Self {
        Self {
            selected: HashTrieSetSync::new_sync(),
            authored: HashTrieMapSync::new_sync(),
        }
    }

    /// Only needed when both branches changed the same retained domain.
    fn with_private_edits(
        &self,
        domain: crate::prepared_program::SourceInstanceDomain,
        before: &Self,
        completed: &Self,
    ) -> Result<Self, BindingPromotionError> {
        let mut record = self.clone();
        if before.selected != completed.selected {
            for key in before.selected.iter() {
                if !completed.selected.contains(key) && self.selected.contains(key) {
                    record.selected.remove_mut(key);
                }
            }
            for key in completed.selected.iter() {
                if !before.selected.contains(key) && !self.selected.contains(key) {
                    record.selected.insert_mut(key.clone());
                }
            }
        }

        // Keep deterministic conflict order without cloning every owner
        // and its module and unit strings for one changed origin.
        let mut edits = Vec::new();
        if before.authored != completed.authored {
            for (owner, old) in before.authored.iter() {
                let new = completed.authored.get(owner);
                if Some(old) != new {
                    edits.push((owner, Some(old), new));
                }
            }
            for (owner, new) in completed.authored.iter() {
                if !before.authored.contains_key(owner) {
                    edits.push((owner, None, Some(new)));
                }
            }
        }
        edits.sort_unstable_by_key(|(owner, _, _)| *owner);
        for (owner, before, after) in edits {
            let current = self.authored.get(owner);
            if current == after {
                continue;
            }
            if current != before {
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "authored_origin_diverged", ?domain, ?owner, admitted = ?before.map(|origin| origin.domain), completed = ?after.map(|origin| origin.domain), latest = ?current.map(|origin| origin.domain), "private source delta refused");
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
            match after {
                Some(origin) => {
                    record.authored.insert_mut(owner.clone(), origin.clone());
                }
                None => {
                    record.authored.remove_mut(owner);
                }
            }
        }
        Ok(record)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceSelectionView {
    current: crate::prepared_program::SourceInstanceDomain,
    domains: HashTrieMapSync<crate::prepared_program::SourceInstanceDomain, SourceDomainRecord>,
}

pub(crate) mod source_selections;
use source_selections::{PreparedSourceSelectionReplacement, SourceSelections};
pub use source_selections::{WorldNativeDomainRetirement, WorldNativeSlotPermit};

#[derive(Clone, Copy)]
enum SourceSelectionSeed<'a> {
    Fork,
    WorldContinuation(&'a BindingScopeSnapshot),
}

impl SourceSelectionView {
    fn for_scope(scope: ScopeId) -> Self {
        let current = crate::prepared_program::SourceInstanceDomain::for_scope(scope);
        let mut domains = HashTrieMapSync::new_sync();
        domains.insert_mut(current, SourceDomainRecord::empty());
        Self { current, domains }
    }

    fn add(&mut self, domain: crate::prepared_program::SourceInstanceDomain, key: SourceLeaseKey) {
        let mut record = self
            .domains
            .get(&domain)
            .cloned()
            .expect("source domain was admitted");
        record.selected.insert_mut(key);
        self.domains.insert_mut(domain, record);
    }

    fn checked_current(self) -> Result<Self, BindingPromotionError> {
        if !self.domains.contains_key(&self.current) {
            return Err(BindingPromotionError::MissingSourceDomain);
        }
        Ok(self)
    }

    /// Apply exactly the private changes between `admitted` and `completed`
    /// over the latest public selection. An unchanged private selection keeps
    /// every newer public choice. A private edit whose slot already changed
    /// differently in public is a conflict rather than a last-writer choice.
    fn compose_private_delta(
        latest: &Self,
        admitted: &Self,
        completed: &Self,
    ) -> Result<Self, BindingPromotionError> {
        // The persistent maps compare shared roots in constant time. Only
        // concurrent changes on both sides require a three-way merge.
        if completed == admitted {
            return latest.clone().checked_current();
        }
        if latest == admitted {
            return completed.clone().checked_current();
        }
        let mut merged = latest.clone();
        if completed.current != admitted.current {
            if latest.current != admitted.current && latest.current != completed.current {
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "current_domain_diverged", latest = ?latest.current, admitted = ?admitted.current, completed = ?completed.current, "private source delta refused");
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
            merged.current = completed.current;
        }

        let mut domains = completed
            .domains
            .keys()
            .chain(admitted.domains.keys())
            .copied()
            .collect::<Vec<_>>();
        domains.sort();
        domains.dedup();
        for domain in domains {
            let admitted_record = admitted.domains.get(&domain);
            let completed_record = completed.domains.get(&domain);
            let latest_record = latest.domains.get(&domain);
            if admitted_record == completed_record || latest_record == completed_record {
                continue;
            }
            if latest_record == admitted_record {
                match completed_record {
                    Some(record) => merged.domains.insert_mut(domain, record.clone()),
                    None => {
                        merged.domains.remove_mut(&domain);
                    }
                }
                continue;
            }
            let Some(completed_record) = completed_record else {
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "removed_domain_changed", ?domain, "private source delta refused");
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            };
            let Some(latest_record) = latest_record else {
                // Public removal covers every private deletion. An addition
                // or replacement cannot restore the missing domain.
                if admitted_record.is_some_and(|before| {
                    completed_record.selected.is_subset(&before.selected)
                        && completed_record
                            .authored
                            .iter()
                            .all(|(owner, origin)| before.authored.get(owner) == Some(origin))
                }) {
                    continue;
                }
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "changed_domain_absent", ?domain, "private source delta refused");
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            };

            let before = admitted_record
                .cloned()
                .unwrap_or_else(SourceDomainRecord::empty);
            let record = latest_record.with_private_edits(domain, &before, completed_record)?;
            merged.domains.insert_mut(domain, record);
        }
        merged.checked_current()
    }

    /// Relabel the retained semantic graph; physical leases remain unchanged.
    fn fork(
        &self,
        namespace: BindingTipId,
        roots: impl IntoIterator<Item = crate::prepared_program::SourceInstanceDomain>,
    ) -> Result<
        (
            HashMap<
                crate::prepared_program::SourceInstanceDomain,
                crate::prepared_program::SourceInstanceDomain,
            >,
            HashMap<crate::prepared_program::SourceInstanceDomain, SourceDomainRecord>,
        ),
        BindingPromotionError,
    > {
        let mut pending: Vec<_> = roots.into_iter().collect();
        let mut reachable = std::collections::BTreeSet::new();
        while let Some(domain) = pending.pop() {
            if !reachable.insert(domain) {
                continue;
            }
            let record = self
                .domains
                .get(&domain)
                .ok_or(BindingPromotionError::MissingSourceDomain)?;
            pending.extend(record.authored.values().map(|origin| origin.domain));
        }
        let remap: HashMap<_, _> = reachable
            .iter()
            .enumerate()
            .map(|(slot, old)| {
                (
                    *old,
                    crate::prepared_program::SourceInstanceDomain::in_view(namespace, slot as u64),
                )
            })
            .collect();
        let records = reachable
            .into_iter()
            .map(|old| {
                let original = self.domains.get(&old).expect("reachable domain admitted");
                let record = SourceDomainRecord {
                    selected: original.selected.clone(),
                    authored: original
                        .authored
                        .iter()
                        .map(|(owner, origin)| {
                            (
                                owner.clone(),
                                AuthoredSourceOrigin {
                                    domain: remap[&origin.domain],
                                    support: origin.support.clone(),
                                },
                            )
                        })
                        .collect(),
                };
                (remap[&old], record)
            })
            .collect();
        Ok((remap, records))
    }
}

/// One machine-owned materialized source binder. `GroupInstanceId` prevents a
/// second installation of the same immutable group from sharing mutable CAFs.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SourceLeaseKey {
    pub instance: GroupInstanceId,
    pub value: tidepool_repr::execution_schema::ValueId,
}

impl SourceLeaseKey {
    #[must_use]
    pub fn of(lease: &NativeInstanceLease) -> Self {
        Self {
            instance: lease.instance(),
            value: lease.value(),
        }
    }
}

/// Immutable, ordered, unique materialized coordinates. Cloning the view
/// neither keeps instances alive nor grants selection of any of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceLeaseKeys(Arc<[SourceLeaseKey]>);

impl SourceLeaseKeys {
    pub fn from_unsorted(mut keys: Vec<SourceLeaseKey>) -> Self {
        keys.sort_unstable();
        keys.dedup();
        Self(keys.into())
    }
}

impl std::ops::Deref for SourceLeaseKeys {
    type Target = [SourceLeaseKey];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn same_source_lease(left: &NativeInstanceLease, right: &NativeInstanceLease) -> bool {
    left.instance() == right.instance()
        && left.binding_key() == right.binding_key()
        && left.export() == right.export()
        && left.value() == right.value()
        && left.handle() == right.handle()
        && left.entry_signature() == right.entry_signature()
}

/// One install's exact changes to lexical selection and physical custody.
/// It cannot be cloned; failed-turn cleanup applies this delta at most once.
#[derive(Debug)]
pub struct SourceScopeAdmission {
    snapshot: Arc<BindingScopeSnapshot>,
    owned: Vec<SourceLeaseKey>,
    selected: Vec<(
        crate::prepared_program::SourceInstanceDomain,
        SourceLeaseKey,
    )>,
    shares: HashSet<SourceLeaseKey>,
    rolled_back: std::sync::atomic::AtomicBool,
}

impl SourceScopeAdmission {
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty() && self.owned.is_empty() && self.shares.is_empty()
    }

    /// Newly selected coordinates, including roots already held in another
    /// domain. Physical ownership and rollback stay with this receipt.
    pub fn selected_keys(&self) -> SourceLeaseKeys {
        SourceLeaseKeys::from_unsorted(self.selected.iter().map(|(_, key)| key.clone()).collect())
    }

    /// Post-install state issued by the table alongside this receipt. No
    /// caller-selected pre-install snapshot can be combined with its changes.
    #[must_use]
    pub fn binding_snapshot(&self) -> &Arc<BindingScopeSnapshot> {
        assert!(
            !self.rolled_back.load(std::sync::atomic::Ordering::Relaxed),
            "source registration remains installed"
        );
        &self.snapshot
    }
}

static_assertions::assert_impl_all!(SourceScopeAdmission: Send, Sync);

static_assertions::assert_not_impl_any!(SourceScopeAdmission: Default, Clone, Copy, std::ops::Deref);
static_assertions::assert_not_impl_any!(&SourceScopeAdmission: IntoIterator);

struct ScopedSourceLease {
    owner: ScopeId,
    token: NativeInstanceLease,
    shares: usize,
    owner_retired: bool,
}

/// Withdrawing an owner affects one scope. Any outstanding lease keeps
/// the physical entry alive until the last release.
#[must_use]
pub struct BindingRetirement {
    pub scope: ScopeId,
    pub evicted: Option<BindingEntry>,
}

pub struct ScopeDrain {
    pub bindings: Vec<BindingEntry>,
    pub source_instances: Vec<NativeInstanceLease>,
}

#[derive(Debug)]
struct BindingTip {
    id: BindingTipId,
    inherited_names: ScopeNames,
    /// Frozen exact ancestor values, including shadowed generations needed by
    /// inherited declaration code.
    retained: HashTrieSetSync<SessionVarId>,
    // Historical custody needs only the persistent set. Ordered observations
    // belong to current membership and outstanding publication readers.
    source_instances: HashTrieSetSync<SourceLeaseKey>,
    leases: Arc<BindingLeaseChunk>,
}

#[derive(Debug)]
struct BindingLeaseChunk {
    parents: Vec<Arc<BindingLeaseChunk>>,
    bindings: HashSet<SessionVarId>,
    source_instances: HashSet<SourceLeaseKey>,
}

struct CaptureLeaseHistory {
    chunk: Weak<BindingLeaseChunk>,
    retained: HashTrieSetSync<SessionVarId>,
    source_instances: HashTrieSetSync<SourceLeaseKey>,
    append_epoch: Option<u64>,
}

/// Physical custody only. The ordered observation holds coordinates, never
/// leases or the trie. Captures share its cell until their membership diverges.
#[derive(Clone, Debug, Default)]
struct SourceMembership {
    keys: HashTrieSetSync<SourceLeaseKey>,
    ordered: Arc<OnceLock<SourceLeaseKeys>>,
}

// Observing the ordered coordinates must not change snapshot equality.
impl PartialEq for SourceMembership {
    fn eq(&self, other: &Self) -> bool {
        self.keys == other.keys
    }
}

impl Eq for SourceMembership {}

impl SourceMembership {
    fn from_keys(keys: HashTrieSetSync<SourceLeaseKey>) -> Self {
        Self {
            keys,
            ordered: Arc::default(),
        }
    }

    fn ordered(&self) -> &SourceLeaseKeys {
        self.ordered.get_or_init(|| {
            let mut keys: Vec<_> = self.keys.iter().cloned().collect();
            keys.sort_unstable();
            SourceLeaseKeys(keys.into())
        })
    }

    /// A capture shares this immutable coordinate array until the first
    /// membership change. A subset or an independent observation still
    /// needs to be checked against the live trie.
    fn missing<'a>(
        &'a self,
        keys: &'a [SourceLeaseKey],
    ) -> impl Iterator<Item = &'a SourceLeaseKey> {
        let requested = match self.ordered.get() {
            Some(view) if std::ptr::eq(view.0.as_ref(), keys) => &[][..],
            _ => keys,
        };
        requested.iter().filter(|key| !self.keys.contains(*key))
    }

    fn insert_new(&mut self, key: &SourceLeaseKey) -> bool {
        if self.keys.contains(key) {
            return false;
        }
        self.keys.insert_mut(key.clone());
        Arc::make_mut(&mut self.ordered).take();
        true
    }

    fn remove_mut(&mut self, key: &SourceLeaseKey) -> bool {
        if !self.keys.remove_mut(key) {
            return false;
        }
        Arc::make_mut(&mut self.ordered).take();
        true
    }
}

impl std::ops::Deref for SourceMembership {
    type Target = HashTrieSetSync<SourceLeaseKey>;

    fn deref(&self) -> &Self::Target {
        &self.keys
    }
}

/// Exact capture projection maintained by each membership change.
struct CapturableMembership {
    retained: HashTrieSetSync<SessionVarId>,
    source_instances: SourceMembership,
    // Nonzero epochs prove that every mutation since the latest capture only
    // added exact membership. Removing a member breaks this proof.
    append_epoch: u64,
    added_bindings: HashSet<SessionVarId>,
    added_sources: HashSet<SourceLeaseKey>,
}

impl CapturableMembership {
    fn break_append_proof(&mut self) {
        self.append_epoch = if self.append_epoch == 0 {
            0
        } else {
            self.append_epoch.checked_add(1).unwrap_or(0)
        };
        self.added_bindings.clear();
        self.added_sources.clear();
    }
}

/// A value retained by a prepared-STG `PreparedMachine`: tenured as-is (never
/// deep-forced, so its preparation policy is Tier-1's). `handle` names its
/// exact retained value in the owning machine's resource ledger. Later
/// programs name that handle in `ImportBindings`. It is held under the machine's
/// ROOT scope so no resource-scope close releases it; `identity` is what a later
/// program links against when it imports this binding.
#[derive(Clone, Debug)]
pub struct BoundValue {
    pub handle: crate::prepared_program::PreparedHandle,
    pub identity: tidepool_repr::execution_schema::SymbolIdentity,
}

/// One resolved session binding — the bridge record for a single `x`.
pub struct BindingEntry {
    /// The user-facing name (`"x"`).
    pub name: BindingName,
    /// Stable `0xFE` session id minted by the extractor.
    pub id: SessionVarId,
    /// `Tidepool.Session.Val.G<g>` — derives the `.hi` path and is what later
    /// turns inject (`SessionScope.ssValIfaces`).
    pub module: SessionModule,
    /// The live prepared heap root and import identity.
    pub value: BoundValue,
    /// `ppr` of the binding's type, for `:t` only. The STRUCTURED type carrier
    /// is the thin iface on disk, not this string.
    pub type_display: Option<String>,
    /// The bind's defining turn text (`x <- action` / `let x = e`) — so
    /// `:program` can re-emit the session as a replayable notebook. `None` for
    /// bindings minted outside a normal bind turn (tests).
    pub defining_expr: Option<String>,
    /// The defining scope, set by [`BindingTable::bind_in`]. A promotion
    /// changes where the name appears without changing this field.
    pub scope: ScopeId,
}

/// Scope-local name resolution and exact, machine-wide binding storage.
pub struct BindingTable {
    preparation_owner: Arc<()>,
    /// Issuance and retirement are the only operations that change this set.
    scopes: HashMap<ScopeId, ScopeState>,
    next_scope: u64,
    capturable_membership: HashMap<ScopeId, CapturableMembership>,
    /// Append-only-by-id store of every live binding (old gens retained),
    /// flat and globally keyed across every scope.
    live: HashMap<SessionVarId, BindingEntry>,
    /// Direct scope membership, including shadowed generations. Birth scope
    /// on a retained entry alone never gives a new reader access to it.
    owned: HashMap<ScopeId, HashSet<SessionVarId>>,
    modules: HashMap<SessionModule, usize>,
    revision: u64,
    last_source_removal: u64,
    /// Immutable, flattened inherited view captured when a scope is minted.
    tips: HashMap<ScopeId, BindingTip>,
    capture_history: HashMap<ScopeId, CaptureLeaseHistory>,
    /// Prepared work can retain an identity before it is materialized.
    leases: HashMap<SessionVarId, NonZeroUsize>,
    next_tip: u64,
    /// Exact value writes and declaration support retained after promotion.
    promoted: HashMap<ScopeId, HashSet<SessionVarId>>,
    /// Machine-owned source roots share this table's scope/tip lifetime.
    source_instances: HashMap<SourceLeaseKey, ScopedSourceLease>,
    source_owned: HashMap<ScopeId, HashSet<SourceLeaseKey>>,
    promoted_source_instances: HashMap<ScopeId, HashSet<SourceLeaseKey>>,
    /// Explicit lexical installation choices. Custody promotion retains roots
    /// without granting an ambient choice among independent mutable instances.
    source_selection: SourceSelections,
    /// The exact public source selection each live World continuation admitted.
    /// Publication compares against this owner-issued baseline rather than a
    /// caller-selected snapshot.
    world_execution_admissions: HashMap<ScopeId, BindingScopeSnapshot>,
}

#[cfg(test)]
mod source_selection_delta_tests {
    use super::*;
    use crate::prepared_program::{GroupInstanceId, SourceInstanceDomain};
    use tidepool_repr::execution_schema::{HomeCertificate, HomeCodeOwner, ValueId};

    fn domain(slot: u64) -> SourceInstanceDomain {
        SourceInstanceDomain::in_view(BindingTipId(1), slot)
    }

    fn key(raw: u32) -> SourceLeaseKey {
        SourceLeaseKey {
            instance: GroupInstanceId::for_test(raw),
            value: ValueId(0),
        }
    }

    fn owner(raw: u8) -> HomeCodeOwner {
        HomeCodeOwner {
            unit: "unit".into(),
            module: "Source".into(),
            certificate: HomeCertificate([raw; 32]),
        }
    }

    fn view(
        current: SourceInstanceDomain,
        selected: &[(SourceInstanceDomain, &[SourceLeaseKey])],
        authored: &[(SourceInstanceDomain, HomeCodeOwner, SourceInstanceDomain)],
    ) -> SourceSelectionView {
        let mut domains = HashTrieMapSync::new_sync();
        for (domain, keys) in selected {
            let mut set = HashTrieSetSync::new_sync();
            for key in *keys {
                set.insert_mut(key.clone());
            }
            domains.insert_mut(
                *domain,
                SourceDomainRecord {
                    selected: set,
                    authored: HashTrieMapSync::new_sync(),
                },
            );
        }
        for (domain, owner, origin) in authored {
            let mut record = domains
                .get(domain)
                .cloned()
                .unwrap_or_else(SourceDomainRecord::empty);
            record.authored.insert_mut(
                owner.clone(),
                AuthoredSourceOrigin {
                    domain: *origin,
                    support: None,
                },
            );
            domains.insert_mut(*domain, record);
        }
        SourceSelectionView { current, domains }
    }

    #[test]
    fn composes_private_and_public_edits_without_resurrecting_latest_removals() {
        let current = domain(0);
        let removed = domain(1);
        let added = domain(2);
        let public_owner = owner(1);
        let private_owner = owner(2);
        let admitted = view(
            current,
            &[(current, &[key(1)]), (removed, &[key(7)])],
            &[(current, public_owner.clone(), current)],
        );
        let completed = view(
            current,
            &[
                (current, &[key(1), key(2)]),
                (removed, &[key(7)]),
                (added, &[key(3)]),
            ],
            &[
                (current, public_owner.clone(), current),
                (added, private_owner.clone(), added),
            ],
        );
        let latest = view(
            current,
            &[(current, &[key(1), key(9)])],
            &[
                (current, public_owner, current),
                (current, owner(9), current),
            ],
        );

        let merged =
            SourceSelectionView::compose_private_delta(&latest, &admitted, &completed).unwrap();
        let record = merged.domains.get(&current).unwrap();
        for expected in [key(1), key(2), key(9)] {
            assert!(record.selected.contains(&expected));
        }
        assert!(merged
            .domains
            .get(&added)
            .unwrap()
            .authored
            .contains_key(&private_owner));
        assert!(record.authored.contains_key(&owner(9)));
        assert!(merged.domains.contains_key(&added));
        assert!(!merged.domains.contains_key(&removed));
    }

    #[test]
    fn composes_removals_and_current_domain_changes() {
        let original = domain(0);
        let next = domain(1);
        let admitted = view(
            original,
            &[(original, &[key(1), key(2)])],
            &[
                (original, owner(1), original),
                (original, owner(2), original),
            ],
        );
        let completed = view(next, &[(next, &[key(1)])], &[(next, owner(1), next)]);
        let merged =
            SourceSelectionView::compose_private_delta(&admitted, &admitted, &completed).unwrap();
        assert_eq!(merged, completed);
        assert!(merged.domains.ptr_eq(&completed.domains));
    }

    #[test]
    fn private_selection_delta_preserves_public_domain_absence_and_relabel() {
        let old = domain(0);
        let new = domain(1);
        let admitted = view(old, &[(old, &[key(1), key(2)])], &[(old, owner(1), old)]);
        let latest = view(new, &[(new, &[])], &[]);
        let removal = view(old, &[(old, &[key(2)])], &[]);
        let addition = view(old, &[(old, &[key(2)])], &[(old, owner(2), old)]);
        let new_key = view(old, &[(old, &[key(3)])], &[]);
        for completed in [&admitted, &removal] {
            assert_eq!(
                SourceSelectionView::compose_private_delta(&latest, &admitted, completed).unwrap(),
                latest,
                "private removals cannot recreate a publicly retired domain",
            );
        }
        for completed in [&addition, &new_key] {
            assert_eq!(
                SourceSelectionView::compose_private_delta(&latest, &admitted, completed),
                Err(BindingPromotionError::ConflictingSourceOrigin),
                "private additions cannot revive a publicly retired domain",
            );
        }
    }

    #[test]
    fn private_removals_keep_public_sibling_winners() {
        let here = domain(0);
        let gone = domain(1);
        let admitted = view(
            here,
            &[(here, &[key(1)]), (gone, &[])],
            &[(here, owner(1), here)],
        );
        let completed = view(here, &[(here, &[])], &[]);
        let latest = view(
            here,
            &[(here, &[key(1), key(2)]), (gone, &[])],
            &[(here, owner(1), here), (here, owner(2), here)],
        );
        let expected = view(here, &[(here, &[key(2)])], &[(here, owner(2), here)]);
        let merged =
            SourceSelectionView::compose_private_delta(&latest, &admitted, &completed).unwrap();
        assert_eq!(merged, expected);
        let advanced = view(
            here,
            &[(here, &[key(1)]), (gone, &[key(2)])],
            &[(here, owner(1), here)],
        );
        assert_eq!(
            SourceSelectionView::compose_private_delta(&advanced, &admitted, &completed),
            Err(BindingPromotionError::ConflictingSourceOrigin),
            "private removal cannot discard a concurrent public domain change"
        );
    }

    proptest::proptest! {
        // Each bit toggles one lease or one fixed owner from a common base.
        // Simultaneous toggles of the same member always agree.
        #[test]
        fn sibling_membership_edits_commute(base: u8, public: u8, private: u8) {
            fn selection(bits: u8) -> SourceSelectionView {
                let current = domain(0);
                let selected: Vec<_> = (0..4).filter(|i| bits & (1 << i) != 0).map(key).collect();
                let authored: Vec<_> = (0..4).filter(|i| bits & (16 << i) != 0)
                    .map(|i| (current, owner(i), current)).collect();
                view(current, &[(current, &selected)], &authored)
            }

            let admitted = selection(base);
            let latest = selection(base ^ public);
            let completed = selection(base ^ private);
            let expected = selection(base ^ (public | private));
            for (first, second) in [(&latest, &completed), (&completed, &latest)] {
                let result = SourceSelectionView::compose_private_delta(first, &admitted, second);
                proptest::prop_assert_eq!(result.as_ref(), Ok(&expected));
            }
        }
    }

    #[test]
    fn unchanged_world_publication_reuses_latest_selection_root() {
        let mut table = BindingTable::new();
        let public = table.mint_isolated();
        let admitted = table.scope_snapshot(public).unwrap();
        let private = table.fork_world_execution_scope(public, &admitted).unwrap();
        let completed = table.scope_snapshot(private).unwrap();
        let delta = table
            .prepare_world_execution_selection_delta(private, &completed)
            .unwrap();

        let mut origin = table
            .prepare_source_owner_origin_in(public, owner(1))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(public, &mut origin, &[], &[])
            .unwrap();
        table
            .reserve_declaration(Some(origin), changes)
            .unwrap()
            .commit();
        let latest = table.scope_snapshot(public).unwrap();
        assert_ne!(latest.selection, admitted.selection);

        let plan = table
            .prepare_exact_publication_in(private, public, &[], &[])
            .unwrap();
        let prepared = table
            .prepare_world_execution_selection(private, public, &delta, plan)
            .unwrap();
        table.reserve_promotion(prepared).unwrap().commit();
        let published = table.scope_snapshot(public).unwrap();
        assert_eq!(published, latest);
        assert!(published
            .selection
            .domains
            .ptr_eq(&latest.selection.domains));
    }

    #[test]
    fn divergent_authored_edit_refuses_without_mutating_latest() {
        let current = domain(0);
        let private_origin = domain(1);
        let public_origin = domain(2);
        let admitted = view(
            current,
            &[(current, &[key(1)])],
            &[(current, owner(1), current)],
        );
        let completed = view(
            current,
            &[(current, &[key(1)]), (private_origin, &[])],
            &[(current, owner(1), private_origin)],
        );
        let latest = view(
            current,
            &[(current, &[key(1)]), (public_origin, &[])],
            &[(current, owner(1), public_origin)],
        );
        let before = latest.clone();
        let removed = view(current, &[(current, &[key(1)])], &[]);
        for private in [&completed, &removed] {
            assert_eq!(
                SourceSelectionView::compose_private_delta(&latest, &admitted, private),
                Err(BindingPromotionError::ConflictingSourceOrigin)
            );
            assert_eq!(latest, before);
        }
    }
}

#[cfg(test)]
mod promotion_tests {
    use super::*;
    use crate::prepared_program::PreparedHandle;
    use crate::suspension::ValueHandle;
    use tidepool_repr::execution_schema::{RuntimeRep, SymbolIdentity};
    use tidepool_repr::{Generation, SessionModule};

    pub(super) fn entry(name: &str, generation: u64) -> BindingEntry {
        BindingEntry {
            name: BindingName(name.into()),
            id: SessionVarId::from_extract(generation),
            module: SessionModule::val(Generation(generation)),
            value: BoundValue {
                handle: PreparedHandle::new(ValueHandle(generation), RuntimeRep::LiftedRef),
                identity: SymbolIdentity {
                    unit: "test".into(),
                    module: format!("Val.G{generation}"),
                    namespace: "value".into(),
                    occurrence: name.into(),
                    record_parent: None,
                },
            },
            type_display: None,
            defining_expr: None,
            scope: ScopeId::ROOT,
        }
    }

    #[test]
    fn promoted_private_identity_wins_by_completion_and_survives_source_retirement() {
        let mut table = BindingTable::new();
        let source = table.mint_isolated();
        let public = table.mint_isolated();

        let old = entry("answer", 9);
        let newer_completion = entry("answer", 3);
        let old_id = old.id;
        let private_id = newer_completion.id;
        table.bind_in(public, old).expect("fresh immutable binding");
        table
            .bind_in(source, newer_completion)
            .expect("fresh immutable binding");

        table
            .promote_exact_bindings_in(source, public, &[private_id])
            .expect("exact private write publishes");
        assert_eq!(table.resolve_in(public, "answer").unwrap().id, private_id);
        assert_eq!(table.lease_count(private_id), 1);
        table
            .promote_exact_bindings_in(source, public, &[private_id])
            .expect("same exact promotion is idempotent");
        assert_eq!(table.lease_count(private_id), 1);
        assert!(table.retire_scope(source).unwrap().bindings.is_empty());
        assert_eq!(table.resolve_in(public, "answer").unwrap().id, private_id);
        assert!(table
            .scope_reachable_modules(public)
            .any(|module| module == SessionModule::val(Generation(3))));
        let released = table.retire_scope(public).unwrap().bindings;
        assert_eq!(released.len(), 2);
        assert!(released.iter().any(|entry| entry.id == old_id));
        assert!(released.iter().any(|entry| entry.id == private_id));
    }

    #[test]
    fn same_handle_promotion_is_exact_and_invalid_batch_changes_nothing() {
        let mut table = BindingTable::new();
        let source = table.mint_isolated();
        let public = table.mint_isolated();

        let root = entry("root", 4);
        let root_id = root.id;
        table
            .bind_in(source, root)
            .expect("fresh immutable binding");
        let mut second = entry("second", 5);
        second.value.handle = table.get(root_id).unwrap().value.handle;
        let second_id = table.bind_in(source, second).unwrap();
        let missing = SessionVarId::from_extract(99);
        assert_eq!(
            table.promote_exact_bindings_in(source, public, &[second_id, missing]),
            Err(BindingPromotionError::MissingOrForeignBinding)
        );
        assert_eq!(table.lease_count(second_id), 0);
        assert_eq!(table.lease_count(root_id), 0);
        assert!(table.resolve_in(public, "second").is_none());

        table
            .promote_exact_bindings_in(source, public, &[second_id])
            .unwrap();
        assert_eq!(table.lease_count(second_id), 1);
        assert_eq!(table.lease_count(root_id), 0);
        let evicted = table.retire_scope(source).unwrap().bindings;
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].id, root_id);
        assert_eq!(table.resolve_in(public, "second").unwrap().id, second_id);
        assert_eq!(table.scope_reachable_binding_ids(public), vec![second_id]);
        let released = table.retire_scope(public).unwrap().bindings;
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].id, second_id);
        assert!(table.is_empty());
    }

    #[test]
    fn exact_retained_import_uses_frozen_scope_not_global_newest() {
        let mut table = BindingTable::new();

        let first = entry("answer", 4);
        let first_id = first.id;
        let first_identity = first.value.identity.clone();
        table
            .bind_in(ScopeId::ROOT, first)
            .expect("fresh immutable binding");

        table
            .bind_in(ScopeId::ROOT, entry("answer", 6))
            .expect("fresh immutable binding");

        let captured = table.fork_scope(ScopeId::ROOT).unwrap();

        let later = entry("later", 7);
        let later_identity = later.value.identity.clone();
        table
            .bind_in(ScopeId::ROOT, later)
            .expect("fresh immutable binding");
        let descendant = table.fork_scope(captured).unwrap();
        let sibling = table.mint_isolated();

        let newer = entry("answer", 5);
        let newer_identity = newer.value.identity.clone();
        table
            .bind_in(sibling, newer)
            .expect("fresh immutable binding");

        assert_eq!(
            table
                .resolve_exact_prepared_in(captured, &first_identity, 4)
                .map(|entry| entry.id),
            Some(first_id)
        );
        assert!(table
            .resolve_exact_prepared_in(captured, &newer_identity, 5)
            .is_none());
        assert!(table
            .resolve_exact_prepared_in(captured, &later_identity, 7)
            .is_none());
        assert_eq!(
            table
                .resolve_exact_prepared_in(descendant, &first_identity, 4)
                .map(|entry| entry.id),
            Some(first_id)
        );
        assert!(table
            .resolve_exact_prepared_in(descendant, &later_identity, 7)
            .is_none());
        assert!(table
            .resolve_exact_prepared_in(sibling, &first_identity, 4)
            .is_none());

        assert!(table.lease_count(first_id) >= 1);
        assert!(table
            .resolve_exact_prepared_in(descendant, &first_identity, 4)
            .is_some());
        assert!(table.retire_scope(descendant).unwrap().bindings.is_empty());
        assert!(table.retire_scope(captured).unwrap().bindings.is_empty());
    }
}

fn retain_id(counts: &mut HashMap<SessionVarId, NonZeroUsize>, id: SessionVarId) {
    counts
        .entry(id)
        .and_modify(|count| {
            *count = count
                .checked_add(1)
                .expect("binding retention count exhausted")
        })
        .or_insert(NonZeroUsize::MIN);
}

fn release_id(counts: &mut HashMap<SessionVarId, NonZeroUsize>, id: SessionVarId) {
    let count = counts.get_mut(&id).expect("binding retention is balanced");
    if let Some(remaining) = NonZeroUsize::new(count.get() - 1) {
        *count = remaining;
    } else {
        counts.remove(&id);
    }
}

/// A single acquisition of explicit binding custody. The issuing table
/// accepts the complete receipt exactly once, even if the IDs also occur
/// in frozen readers, checkpoints or independent reservations.
#[derive(Debug)]
#[must_use = "return the receipt to its issuing binding table"]
pub struct BindingRetention {
    issuer: Arc<()>,
    ids: Vec<SessionVarId>,
}

impl BindingRetention {
    pub fn ids(&self) -> &[SessionVarId] {
        &self.ids
    }
}

impl Default for BindingTable {
    fn default() -> Self {
        Self {
            preparation_owner: Arc::new(()),
            scopes: HashMap::from([(ScopeId::ROOT, ScopeState::default())]),
            next_scope: 1,
            capturable_membership: HashMap::new(),
            live: HashMap::new(),
            owned: HashMap::new(),
            modules: HashMap::new(),
            revision: 1,
            last_source_removal: 1,
            tips: HashMap::new(),
            capture_history: HashMap::new(),
            leases: HashMap::new(),
            next_tip: 1,
            promoted: HashMap::new(),
            source_instances: HashMap::new(),
            source_owned: HashMap::new(),
            promoted_source_instances: HashMap::new(),
            source_selection: SourceSelections::default(),
            world_execution_admissions: HashMap::new(),
        }
    }
}

impl Drop for BindingTable {
    fn drop(&mut self) {
        // The machine owns final root destruction. Unwind internal chunk
        // ownership iteratively even when a long prefix drops as one table.
        let tips = std::mem::take(&mut self.tips);
        for tip in tips.into_values() {
            self.release_chunks(tip.leases);
        }
    }
}

impl BindingTable {
    fn preparation_baseline(&self) -> BindingPreparationBaseline {
        BindingPreparationBaseline {
            table: Arc::clone(&self.preparation_owner),
            revision: self.revision,
        }
    }

    fn matches_preparation(&self, baseline: &BindingPreparationBaseline) -> bool {
        Arc::ptr_eq(&self.preparation_owner, &baseline.table) && self.revision == baseline.revision
    }

    fn validate_declaration_preparation(
        &self,
        origin: Option<&PreparedSourceOwnerOrigin>,
        changes: &PreparedDeclarationBindingChanges,
    ) -> Result<(), BindingPromotionError> {
        let scope = changes.names.scope;
        if !self.is_live(scope) {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        if !self.matches_preparation(&changes.baseline)
            || origin.is_some_and(|origin| {
                origin.scope != scope || !self.matches_preparation(&origin.baseline)
            })
        {
            return Err(BindingPromotionError::StaleOrForeignDeclarationPreparation);
        }
        match (
            origin.and_then(PreparedSourceOwnerOrigin::binding_support),
            changes.support.as_ref(),
        ) {
            (None, None) => Ok(()),
            (Some(original), Some(support)) if Arc::ptr_eq(original, support) => Ok(()),
            _ => Err(BindingPromotionError::StaleOrForeignDeclarationPreparation),
        }
    }

    fn declaration_revision(
        &self,
        origin: Option<&PreparedSourceOwnerOrigin>,
        changes: &PreparedDeclarationBindingChanges,
    ) -> Result<u64, BindingPromotionError> {
        let advances = usize::from(origin.is_some())
            .checked_add(usize::from(changes.custody.is_some()))
            .and_then(|n| n.checked_add(changes.names.changes))
            .ok_or(BindingPromotionError::MutationWitnessExhausted {
                revision: self.revision,
                advances: usize::MAX,
            })?;
        self.checked_revision_after(advances)
    }

    /// Validate the pair and reserve the final domain changes before COMMIT.
    pub fn reserve_declaration<'a>(
        &'a mut self,
        origin: Option<PreparedSourceOwnerOrigin>,
        changes: PreparedDeclarationBindingChanges,
    ) -> Result<ReservedDeclaration<'a>, BindingPromotionError> {
        let scope = changes.names.scope;
        self.validate_declaration_preparation(origin.as_ref(), &changes)?;
        let revision = self.declaration_revision(origin.as_ref(), &changes)?;
        if let Some(custody) = &changes.custody {
            self.reserve_custody(custody.added.iter(), custody.added_sources.iter())?;
        }
        let origin = origin.map(|origin| {
            self.source_selection
                .prepare_replace(scope, Some(origin.selection))
        });
        Ok(ReservedDeclaration {
            table: self,
            origin,
            names: changes.names,
            custody: changes.custody,
            revision,
        })
    }

    /// Only the receiving frame changes. Promoted and inherited bindings
    /// already carry their exact support independently of the owning frame.
    pub fn prepared_declaration_projection<'a>(
        &'a self,
        origin: Option<&'a PreparedSourceOwnerOrigin>,
        changes: &'a PreparedDeclarationBindingChanges,
    ) -> Result<PreparedDeclarationProjection<'a>, BindingPromotionError> {
        let scope = changes.names.scope;
        self.validate_declaration_preparation(origin, changes)?;
        let final_revision = self.declaration_revision(origin, changes)?;
        let mut witness = self
            .scope_witness(scope)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        if final_revision != self.revision {
            witness.revision = final_revision;
        }
        Ok(PreparedDeclarationProjection {
            table: self,
            changes,
            origin,
            witness,
        })
    }

    /// Table-wide cache invalidation only. Exhaustion permanently disables
    /// witnesses instead of allowing an old revision to become current again.
    #[must_use]
    pub fn mutation_revision(&self) -> Option<u64> {
        (self.revision != 0).then_some(self.revision)
    }

    #[must_use]
    pub fn scope_witness(&self, scope: ScopeId) -> Option<BindingScopeWitness> {
        self.mutation_revision()?;
        Some(BindingScopeWitness {
            scope,
            revision: self.scopes.get(&scope)?.revision.number,
        })
    }

    pub fn prepared_promotion_projection<'a>(
        &'a self,
        prepared: &'a PreparedBindingPromotion,
    ) -> Result<PreparedPromotionProjection<'a>, BindingPromotionError> {
        let scope = prepared.plan.target;
        let revision = self.promotion_revision(prepared)?;
        let mut witness = self
            .scope_witness(scope)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        witness.revision = revision;
        Ok(PreparedPromotionProjection {
            table: self,
            prepared,
            witness,
        })
    }

    /// Freeze exact binding and source membership without acquiring leases.
    pub fn scope_snapshot(
        &self,
        scope: ScopeId,
    ) -> Result<BindingScopeSnapshot, BindingPromotionError> {
        self.validate_source_domain_selection_in(scope)?;
        Ok(self.build_scope_snapshot(ScopeSnapshotView::Installed(scope)))
    }

    /// Clone the exact persistent roots after validation. Commit paths also
    /// use this after their final mutation, without a second fallible pass.
    fn build_scope_snapshot(&self, view: ScopeSnapshotView<'_>) -> BindingScopeSnapshot {
        let (scope, names, membership, selection) = match view {
            ScopeSnapshotView::Installed(scope) => (scope, &self.scopes[&scope].names, None, None),
            ScopeSnapshotView::Declaration { changes, origin } => (
                changes.names.scope,
                &changes.names.after,
                changes.custody.as_ref().map(|custody| &custody.membership),
                origin.map(|origin| &origin.selection),
            ),
            ScopeSnapshotView::Promotion(prepared) => (
                prepared.names.scope,
                &prepared.names.after,
                Some(&prepared.custody.membership),
                Some(&prepared.selection),
            ),
        };
        let (dependencies, available) = if let Some(prepared) = membership {
            (prepared.retained.clone(), prepared.sources.clone())
        } else if let Some(installed) = self.capturable_membership.get(&scope) {
            (
                installed.retained.clone(),
                installed.source_instances.clone(),
            )
        } else {
            Default::default()
        };
        BindingScopeSnapshot {
            origin: SnapshotOrigin {
                table: Arc::downgrade(&self.preparation_owner),
                scope,
            },
            inherited: self.tip_id(scope),
            names: names.clone(),
            dependencies,
            available,
            selection: selection
                .or_else(|| self.source_selection.get(&scope))
                .cloned()
                .unwrap_or_else(|| SourceSelectionView::for_scope(scope)),
        }
    }

    /// Bind and issue facts for the resulting scope under one exclusive owner.
    /// All fallible selection, identity and counter checks precede the mutation.
    pub fn bind_in_with_scope_snapshot(
        &mut self,
        scope: ScopeId,
        entry: BindingEntry,
    ) -> Result<(SessionVarId, Arc<BindingScopeSnapshot>), BindingScopeMutationError> {
        self.validate_bind_in(scope, &entry)?;
        self.validate_source_domain_selection_in(scope)?;
        // A fresh HOST bind may be immediately rolled back in this checkout.
        // This local budget is not a reservation for arbitrary future disposal.
        self.validate_capture_capacity(if self.live.contains_key(&entry.id) {
            0
        } else {
            2
        })?;
        let id = self.bind_in(scope, entry)?;
        Ok((
            id,
            Arc::new(self.build_scope_snapshot(ScopeSnapshotView::Installed(scope))),
        ))
    }

    /// Withdraw the direct owner and issue the resulting scoped facts.
    /// A retained value without that owner is ineligible for a second write.
    pub fn retire_owner_with_scope_snapshot(
        &mut self,
        scope: ScopeId,
        id: SessionVarId,
    ) -> Result<(BindingRetirement, Arc<BindingScopeSnapshot>), BindingPromotionError> {
        if self.owning_scope(id) != Some(scope) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        self.validate_source_domain_selection_in(scope)?;
        self.checked_revision_after(1)?;
        let retired = self.withdraw_owner(id, scope);
        Ok((
            retired,
            Arc::new(self.build_scope_snapshot(ScopeSnapshotView::Installed(scope))),
        ))
    }

    fn changed(&mut self, scope: ScopeId) {
        self.changed_by(scope, 1);
    }

    fn checked_revision_after(&self, advances: usize) -> Result<u64, BindingPromotionError> {
        self.revision_after(advances)
            .ok_or(BindingPromotionError::MutationWitnessExhausted {
                revision: self.revision,
                advances,
            })
    }

    fn revision_after(&self, advances: usize) -> Option<u64> {
        (self.revision != 0)
            .then_some(self.revision)?
            .checked_add(u64::try_from(advances).ok()?)
    }

    fn changed_by(&mut self, scope: ScopeId, advances: usize) {
        if advances == 0 {
            return;
        }
        self.install_revision(scope, self.revision_after(advances).unwrap_or(0));
    }

    fn install_revision(&mut self, scope: ScopeId, revision: u64) {
        self.revision = revision;
        if let Some(state) = self.scopes.get_mut(&scope) {
            state.revision = ScopeRevision {
                number: revision,
                checked_after_removal: AtomicU64::new(0),
            };
        }
    }

    fn membership_mut(&mut self, scope: ScopeId) -> &mut CapturableMembership {
        self.capturable_membership.entry(scope).or_insert_with(|| {
            let tip = self.tips.get(&scope);
            CapturableMembership {
                retained: tip.map(|tip| tip.retained.clone()).unwrap_or_default(),
                source_instances: tip
                    .map(|tip| SourceMembership::from_keys(tip.source_instances.clone()))
                    .unwrap_or_default(),
                append_epoch: 1,
                added_bindings: HashSet::new(),
                added_sources: HashSet::new(),
            }
        })
    }

    fn add_capturable_bindings(
        &mut self,
        scope: ScopeId,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) {
        let projected = self.membership_mut(scope);
        for id in ids {
            if !projected.retained.contains(&id) {
                projected.retained.insert_mut(id);
                projected.added_bindings.insert(id);
            }
        }
    }

    fn add_capturable_sources(
        &mut self,
        scope: ScopeId,
        keys: impl IntoIterator<Item = SourceLeaseKey>,
    ) {
        let projected = self.membership_mut(scope);
        for key in keys {
            if projected.source_instances.insert_new(&key) {
                projected.added_sources.insert(key);
            }
        }
    }

    fn remove_capturable_binding(&mut self, scope: ScopeId, id: SessionVarId) {
        let frozen = self
            .tips
            .get(&scope)
            .is_some_and(|tip| tip.retained.contains(&id))
            || self
                .promoted
                .get(&scope)
                .is_some_and(|ids| ids.contains(&id));
        if let Some(projected) = self.capturable_membership.get_mut(&scope) {
            projected.break_append_proof();
            if !frozen {
                projected.retained.remove_mut(&id);
            }
        }
    }

    fn remove_capturable_source(&mut self, scope: ScopeId, key: &SourceLeaseKey) {
        let frozen = self
            .tips
            .get(&scope)
            .is_some_and(|tip| tip.source_instances.contains(key))
            || self
                .promoted_source_instances
                .get(&scope)
                .is_some_and(|keys| keys.contains(key));
        if let Some(projected) = self.capturable_membership.get_mut(&scope) {
            if !frozen && projected.source_instances.remove_mut(key) {
                projected.break_append_proof();
            }
        }
    }

    fn local_winner(&self, scope: ScopeId, name: &BindingName) -> Option<SessionVarId> {
        let selected = self.scopes.get(&scope)?.names.get(name)?;
        (selected.placed_in == scope).then_some(selected.binding)
    }

    fn owning_scope(&self, id: SessionVarId) -> Option<ScopeId> {
        let scope = self.live.get(&id)?.scope;
        self.owned.get(&scope)?.contains(&id).then_some(scope)
    }

    /// Eviction alone cannot change a scope's membership or witness.
    fn reclaim_detached(&mut self, id: SessionVarId) -> Option<BindingEntry> {
        if self.leases.contains_key(&id) || self.owning_scope(id).is_some() {
            return None;
        }
        // A reservation may be cancelled before materialization.
        let entry = self.live.remove(&id)?;
        let count = self
            .modules
            .get_mut(&entry.module)
            .expect("live module is indexed");
        *count -= 1;
        if *count == 0 {
            self.modules.remove(&entry.module);
        }
        Some(entry)
    }

    fn remove_source(&mut self, key: &SourceLeaseKey) -> Option<ScopedSourceLease> {
        let lease = self.source_instances.remove(key)?;
        self.remove_capturable_source(lease.owner, key);
        if let Some(owned) = self.source_owned.get_mut(&lease.owner) {
            owned.remove(key);
            if owned.is_empty() {
                self.source_owned.remove(&lease.owner);
            }
        }
        self.changed(lease.owner);
        self.last_source_removal = self.revision;
        Some(lease)
    }

    /// Check immutable identity before a caller changes declaration visibility
    /// or transfers native root custody. Identical reinsertion changes nothing.
    pub fn validate_bind_in(
        &self,
        scope: ScopeId,
        entry: &BindingEntry,
    ) -> Result<(), BindingScopeMutationError> {
        self.require_live(scope)?;
        if let Some(existing) = self.live.get(&entry.id) {
            if existing.scope != scope
                || existing.name != entry.name
                || existing.module != entry.module
                || existing.value.handle != entry.value.handle
                || existing.value.identity != entry.value.identity
                || existing.type_display != entry.type_display
                || existing.defining_expr != entry.defining_expr
            {
                return Err(BindingIdentityError { id: entry.id }.into());
            }
        }
        Ok(())
    }

    /// Check the mutation witness before an exclusive capture inserts values.
    pub fn validate_capture_capacity(
        &self,
        insertions: usize,
    ) -> Result<(), BindingPromotionError> {
        let advances = insertions;
        self.revision_after(advances)
            .ok_or(BindingPromotionError::MutationWitnessExhausted {
                revision: self.revision,
                advances,
            })?;
        Ok(())
    }

    /// Create an empty binding table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Scope ids increase monotonically for the lifetime of this table.
    /// ROOT is permanently live and participates in the scope count.
    #[must_use]
    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    #[must_use]
    pub fn is_live(&self, scope: ScopeId) -> bool {
        self.scopes.contains_key(&scope)
    }

    fn require_live(&self, scope: ScopeId) -> Result<(), BindingPromotionError> {
        if self.is_live(scope) {
            Ok(())
        } else {
            Err(BindingPromotionError::DeadScope(scope))
        }
    }

    /// Start a scope without inherited names or source choices.
    #[must_use]
    pub fn mint_isolated(&mut self) -> ScopeId {
        self.mint_scope(ScopeNames::default())
    }

    fn mint_scope(&mut self, names: ScopeNames) -> ScopeId {
        let scope = ScopeId(self.next_scope);
        self.next_scope = self
            .next_scope
            .checked_add(1)
            .expect("scope identity exhausted");
        let previous = self.scopes.insert(
            scope,
            ScopeState {
                names,
                revision: ScopeRevision::default(),
            },
        );
        debug_assert!(previous.is_none());
        scope
    }

    /// Admit the one machine root for a newly materialized source binder.
    /// A second lexical installation has a different GroupInstanceId even if
    /// its immutable code key and source binder are identical.
    #[cfg(test)]
    fn register_source_instance_in(
        &mut self,
        scope: ScopeId,
        token: NativeInstanceLease,
    ) -> Result<SourceLeaseKey, NativeInstanceLease> {
        let domain = self
            .source_selection
            .get(&scope)
            .map(|view| view.current)
            .unwrap_or_else(|| crate::prepared_program::SourceInstanceDomain::for_scope(scope));
        self.register_source_instance_in_domain(scope, domain, token)
    }

    fn register_source_instance_in_domain(
        &mut self,
        scope: ScopeId,
        domain: crate::prepared_program::SourceInstanceDomain,
        token: NativeInstanceLease,
    ) -> Result<SourceLeaseKey, NativeInstanceLease> {
        if !self.is_live(scope) {
            return Err(token);
        }
        let key = SourceLeaseKey::of(&token);
        if self.source_instances.contains_key(&key) {
            return Err(token);
        }
        self.source_instances.insert(
            key.clone(),
            ScopedSourceLease {
                owner: scope,
                token,
                shares: 0,
                owner_retired: false,
            },
        );
        self.source_owned
            .entry(scope)
            .or_default()
            .insert(key.clone());
        self.add_capturable_sources(scope, [key.clone()]);
        self.source_selection.select(scope, domain, key.clone());
        self.changed(scope);
        Ok(key)
    }

    /// Admit a domain-qualified native batch before committing its machine pins.
    /// Domains must already belong to this captured view and every physical root
    /// must be new; independent mutable roots are never chosen by code identity.
    pub(crate) fn register_source_instances_in_domains(
        &mut self,
        scope: ScopeId,
        tokens: Vec<crate::prepared_program::NativeInstanceAttachment>,
        machine: &crate::prepared_program::PreparedMachine<'_>,
    ) -> Result<SourceScopeAdmission, Vec<crate::prepared_program::NativeInstanceAttachment>> {
        if !self.is_live(scope) {
            return Err(tokens);
        }
        let empty = SourceSelectionView::for_scope(scope);
        let view = self.source_selection.get(&scope).unwrap_or(&empty);
        let custody = self.source_membership_in(scope);
        let mut physical = HashMap::<SourceLeaseKey, &NativeInstanceLease>::new();
        let mut entries = Vec::new();
        for (domain, record) in view.domains.iter() {
            for key in record.selected.iter() {
                if !custody.contains(key) {
                    return Err(tokens);
                }
                let Some(existing) = self.source_instances.get(key) else {
                    return Err(tokens);
                };
                entries.push((*domain, &existing.token));
            }
        }
        let mut installs = HashSet::new();
        for attachment in &tokens {
            if machine.validate_source_attachment(attachment).is_err() {
                return Err(tokens);
            }
            let domain = attachment.domain();
            let token = attachment.lease();
            if !view.domains.contains_key(&domain) {
                return Err(tokens);
            }
            let key = SourceLeaseKey::of(token);
            if let Some((permit, _)) = attachment.native_slot() {
                if !self.validate_native_slot_permit(scope, permit) {
                    return Err(tokens);
                }
                if !self.source_instances.contains_key(&key) && !installs.insert(key.clone()) {
                    return Err(tokens);
                }
            } else if self.source_instances.contains_key(&key) || !installs.insert(key.clone()) {
                return Err(tokens);
            }
            let existing = physical
                .get(&key)
                .copied()
                .or_else(|| self.source_instances.get(&key).map(|record| &record.token));
            if existing.is_some_and(|old| !same_source_lease(old, token)) {
                return Err(tokens);
            }
            physical.insert(key, token);
            entries.push((domain, token));
        }
        if crate::prepared_program::NativeDomainSelection::validate(
            view.current,
            |domain| view.domains.contains_key(domain),
            view.domains
                .values()
                .flat_map(|record| record.authored.values())
                .map(|origin| origin.domain),
            entries,
        )
        .is_err()
        {
            return Err(tokens);
        }
        let mut owned = Vec::new();
        let mut selected = Vec::new();
        let mut shares = HashSet::new();
        for attachment in tokens {
            let (domain, token) = attachment.into_parts();
            let key = SourceLeaseKey::of(&token);
            let already_selected = self
                .source_selection
                .get(&scope)
                .and_then(|view| view.domains.get(&domain))
                .is_some_and(|record| record.selected.contains(&key));
            if !already_selected {
                selected.push((domain, key.clone()));
            }
            if self.source_instances.contains_key(&key) {
                if !custody.contains(&key) && shares.insert(key.clone()) {
                    self.promoted_source_instances
                        .entry(scope)
                        .or_default()
                        .insert(key.clone());
                    self.add_capturable_sources(scope, [key.clone()]);
                    self.acquire_source_shares(&HashSet::from([key.clone()]));
                }
                self.source_selection.select(scope, domain, key);
            } else {
                owned.push(
                    self.register_source_instance_in_domain(scope, domain, token)
                        .expect("qualified batch prevalidated"),
                );
            }
        }
        self.changed(scope);
        Ok(SourceScopeAdmission {
            snapshot: Arc::new(self.build_scope_snapshot(ScopeSnapshotView::Installed(scope))),
            owned,
            selected,
            shares,
            rolled_back: false.into(),
        })
    }

    pub fn rollback_source_admission(
        &mut self,
        scope: ScopeId,
        admission: &SourceScopeAdmission,
    ) -> Option<Vec<NativeInstanceLease>> {
        let owner = &admission.snapshot.origin;
        if !self.is_live(scope)
            || !owner.table.ptr_eq(&Arc::downgrade(&self.preparation_owner))
            || owner.scope != scope
            || admission
                .rolled_back
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            return None;
        }
        if admission.owned.iter().any(|key| {
            self.source_instances
                .get(key)
                .is_none_or(|lease| lease.owner != scope || lease.owner_retired)
        }) || admission.shares.iter().any(|key| {
            !self
                .promoted_source_instances
                .get(&scope)
                .is_some_and(|keys| keys.contains(key))
        }) {
            return None;
        }
        if admission.selected.iter().any(|(domain, key)| {
            !self
                .source_selection
                .get(&scope)
                .and_then(|view| view.domains.get(domain))
                .is_some_and(|record| record.selected.contains(key))
        }) {
            return None;
        }
        admission
            .rolled_back
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for (domain, key) in &admission.selected {
            self.source_selection.remove_selected(scope, *domain, key);
        }
        for key in &admission.shares {
            self.promoted_source_instances
                .get_mut(&scope)
                .expect("admission shares owned")
                .remove(key);
            self.remove_capturable_source(scope, key);
        }
        let mut released = Vec::new();
        self.release_source_shares(&admission.shares, &mut released);
        self.retire_owned_sources(scope, &admission.owned, &mut released);
        self.changed(scope);
        Some(released)
    }

    #[cfg(test)]
    fn retire_source_instances_in(
        &mut self,
        scope: ScopeId,
        keys: &[SourceLeaseKey],
    ) -> Option<Vec<NativeInstanceLease>> {
        let mut seen = HashSet::new();
        if keys.iter().any(|key| {
            !seen.insert(key.clone())
                || self
                    .source_instances
                    .get(key)
                    .is_none_or(|lease| lease.owner != scope || lease.owner_retired)
        }) {
            return None;
        }
        let mut released = Vec::new();
        self.retire_owned_sources(scope, keys, &mut released);
        Some(released)
    }

    /// Ownership was validated before applying any part of the receipt. A
    /// shared capture keeps its exact instance rooted until its last release.
    fn retire_owned_sources(
        &mut self,
        scope: ScopeId,
        keys: &[SourceLeaseKey],
        released: &mut Vec<NativeInstanceLease>,
    ) {
        for key in keys {
            let lease = self
                .source_instances
                .get_mut(key)
                .expect("source owner batch was prevalidated");
            lease.owner_retired = true;
            let unshared = lease.shares == 0;
            self.remove_capturable_source(scope, key);
            self.source_selection
                .remove_selected_from_all_domains(scope, key);
            self.changed(scope);
            if unshared {
                released.push(
                    self.remove_source(key)
                        .expect("unshared source owner was prevalidated")
                        .token,
                );
            }
        }
    }

    /// All exact source instances retained by this scope, including dependencies
    /// of independently published values. This is custody, not lexical selection.
    /// Returned descriptors share machine handles; callers never release them.
    #[must_use]
    pub fn source_instances_in(&self, scope: ScopeId) -> Vec<NativeInstanceLease> {
        self.source_instance_keys_in(scope)
            .iter()
            .map(|key| {
                self.source_instances
                    .get(key)
                    .expect("visible source instance retains its machine root")
                    .token
                    .clone()
            })
            .collect()
    }

    /// Exact native instances selected by installation or frozen lexical capture.
    /// Published value dependencies remain rooted separately and cannot choose a
    /// mutable instance for an unrelated execution's source imports.
    #[must_use]
    pub fn selected_source_instances_in(&self, scope: ScopeId) -> Vec<NativeInstanceLease> {
        let mut keys: Vec<_> = self
            .selected_source_keys_in(scope)
            .iter()
            .cloned()
            .collect();
        keys.sort();
        keys.into_iter()
            .map(|key| {
                self.source_instances
                    .get(&key)
                    .expect("selected source retains exact custody")
                    .token
                    .clone()
            })
            .collect()
    }

    fn selected_source_keys_in(&self, scope: ScopeId) -> HashTrieSetSync<SourceLeaseKey> {
        if !self.is_live(scope) {
            return HashTrieSetSync::new_sync();
        }
        self.source_selection
            .get(&scope)
            .into_iter()
            .flat_map(|view| view.domains.values())
            .flat_map(|record| record.selected.iter().cloned())
            .collect()
    }

    /// Observe the canonical descriptor already held by this table. Recovery
    /// encoding cannot reconstruct a lease from a physical key.
    pub fn native_instance(&self, key: &SourceLeaseKey) -> Option<&NativeInstanceLease> {
        self.source_instances.get(key).map(|record| &record.token)
    }

    fn selection_revision(&self, scope: ScopeId) -> Result<&ScopeRevision, BindingPromotionError> {
        if self.mutation_revision().is_none() {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        self.scopes
            .get(&scope)
            .map(|state| &state.revision)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)
    }

    fn record_selection_check(&self, revision: &ScopeRevision) {
        // Concurrent readers see the same immutable table. A missing
        // observation can only cause another check. Mutators require &mut.
        revision
            .checked_after_removal
            .store(self.last_source_removal, Ordering::Relaxed);
    }

    pub fn native_domain_selection_in(
        &self,
        scope: ScopeId,
    ) -> Result<crate::prepared_program::NativeDomainSelection, BindingPromotionError> {
        let revision = self.selection_revision(scope)?;
        let view = self
            .source_selection
            .get(&scope)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(scope));
        let entries = self.source_domain_entries_in(scope, &view)?;
        let selection = crate::prepared_program::NativeDomainSelection::new(
            view.current,
            view.domains
                .iter()
                .map(|(domain, record)| {
                    (
                        *domain,
                        record
                            .authored
                            .iter()
                            .map(|(owner, origin)| (owner.clone(), origin.domain))
                            .collect(),
                    )
                })
                .collect(),
            entries,
        )
        .map_err(|_| BindingPromotionError::ConflictingSourceOrigin)?;
        self.record_selection_check(revision);
        Ok(selection)
    }

    /// Freeze exact original-owner origins and their retained mutable choices.
    /// Every returned lease is backed by this scope's current physical custody.
    #[cfg(test)]
    pub(crate) fn source_domain_selection_in(
        &self,
        scope: ScopeId,
    ) -> Result<crate::prepared_program::SourceDomainSelection, BindingPromotionError> {
        if self.scope_witness(scope).is_none() {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        let empty = SourceSelectionView::for_scope(scope);
        let view = self.source_selection.get(&scope).unwrap_or(&empty);
        let entries = self.source_domain_entries_in(scope, view)?;
        crate::prepared_program::SourceDomainSelection::new(
            view.current,
            view.domains
                .iter()
                .map(|(domain, record)| {
                    (
                        *domain,
                        record
                            .authored
                            .iter()
                            .map(|(owner, origin)| (owner.clone(), origin.domain))
                            .collect(),
                    )
                })
                .collect(),
            entries
                .into_iter()
                .filter_map(|(domain, lease)| match lease {
                    NativeInstanceLease::Home(home) => Some((domain, home.clone())),
                    NativeInstanceLease::Package(_) => None,
                }),
        )
        .map_err(|_| BindingPromotionError::ConflictingSourceOrigin)
    }

    fn validate_source_domain_selection_in(
        &self,
        scope: ScopeId,
    ) -> Result<(), BindingPromotionError> {
        let revision = self.selection_revision(scope)?;
        if revision.checked_after_removal.load(Ordering::Relaxed) == self.last_source_removal {
            return Ok(());
        }
        let Some(view) = self.source_selection.get(&scope) else {
            // An implicit empty domain has no authored or physical edges.
            return Ok(());
        };
        let entries = self.source_domain_entries_in(scope, view)?;
        crate::prepared_program::NativeDomainSelection::validate(
            view.current,
            |domain| view.domains.contains_key(domain),
            view.domains
                .values()
                .flat_map(|record| record.authored.values())
                .map(|origin| origin.domain),
            entries,
        )
        .map_err(|error| {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "scope_native_selection_invalid", ?scope, current = ?view.current, ?error, "source selection refused");
            BindingPromotionError::ConflictingSourceOrigin
        })?;
        self.record_selection_check(revision);
        Ok(())
    }

    fn source_domain_entries_in<'a>(
        &'a self,
        scope: ScopeId,
        view: &SourceSelectionView,
    ) -> Result<
        Vec<(
            crate::prepared_program::SourceInstanceDomain,
            &'a NativeInstanceLease,
        )>,
        BindingPromotionError,
    > {
        let custody = self.source_membership_in(scope);
        let mut entries = Vec::new();
        for (domain, record) in view.domains.iter() {
            for key in record.selected.iter() {
                if !custody.contains(key) {
                    return Err(BindingPromotionError::MissingOrForeignSourceInstance);
                }
                let lease = self
                    .source_instances
                    .get(key)
                    .ok_or(BindingPromotionError::MissingOrForeignSourceInstance)?;
                entries.push((*domain, &lease.token));
            }
        }
        Ok(entries)
    }

    pub fn prepare_source_owner_origin_in(
        &mut self,
        scope: ScopeId,
        owner: tidepool_repr::execution_schema::HomeCodeOwner,
    ) -> Result<PreparedSourceOwnerOrigin, BindingPromotionError> {
        if self.scope_witness(scope).is_none() {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        let empty = SourceSelectionView::for_scope(scope);
        let view = self.source_selection.get(&scope).unwrap_or(&empty);
        if view
            .domains
            .get(&view.current)
            .ok_or(BindingPromotionError::MissingSourceDomain)?
            .authored
            .get(&owner)
            .is_some_and(|origin| origin.domain != view.current)
        {
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        let mut selection = view.clone();
        let mut record = selection
            .domains
            .get(&selection.current)
            .cloned()
            .expect("origin domain admitted");
        if !record.authored.contains_key(&owner) {
            record.authored.insert_mut(
                owner.clone(),
                AuthoredSourceOrigin {
                    domain: selection.current,
                    support: None,
                },
            );
        }
        selection.domains.insert_mut(selection.current, record);
        Ok(PreparedSourceOwnerOrigin {
            scope,
            owner,
            selection,
            baseline: self.preparation_baseline(),
        })
    }

    /// Exact custody in canonical order for publication and checked prefixes.
    /// Holding these coordinates grants no selection or physical lease.
    pub fn source_instance_keys_in(&self, scope: ScopeId) -> SourceLeaseKeys {
        self.source_membership_in(scope).ordered().clone()
    }

    fn source_membership_in(&self, scope: ScopeId) -> SourceMembership {
        self.capturable_membership
            .get(&scope)
            .filter(|_| self.is_live(scope))
            .map(|membership| membership.source_instances.clone())
            .unwrap_or_default()
    }

    fn acquire_source_shares(&mut self, keys: &HashSet<SourceLeaseKey>) {
        for key in keys {
            let lease = self
                .source_instances
                .get_mut(key)
                .expect("source lease key was prevalidated");
            lease.shares = lease
                .shares
                .checked_add(1)
                .expect("source lease share count exhausted");
        }
    }

    fn release_source_shares(
        &mut self,
        keys: &HashSet<SourceLeaseKey>,
        released: &mut Vec<NativeInstanceLease>,
    ) {
        for key in keys {
            let lease = self
                .source_instances
                .get_mut(key)
                .expect("source lease share exists");
            assert!(lease.shares > 0, "source lease share underflow");
            lease.shares -= 1;
            if lease.shares == 0 && lease.owner_retired {
                released.push(
                    self.remove_source(key)
                        .expect("retired source lease exists")
                        .token,
                );
            }
        }
    }

    /// Bind in the root scope and retain earlier generations by exact id.
    pub fn bind(&mut self, entry: BindingEntry) -> Result<SessionVarId, BindingScopeMutationError> {
        self.bind_in(ScopeId::ROOT, entry)
    }

    /// Materialize a value in its defining scope.
    pub fn bind_in(
        &mut self,
        scope: ScopeId,
        mut entry: BindingEntry,
    ) -> Result<SessionVarId, BindingScopeMutationError> {
        self.validate_bind_in(scope, &entry)?;
        if self.live.contains_key(&entry.id) {
            return Ok(entry.id);
        }
        entry.scope = scope;
        let id = entry.id;
        // A suspended bind can resume after a newer generation. Only an
        // existing local placement outranks an older local materialization.
        let shadowed = self
            .local_winner(scope, &entry.name)
            .is_some_and(|current| self.live[&current].module.gen().0 > entry.module.gen().0);
        if !shadowed {
            self.scopes
                .get_mut(&scope)
                .expect("binding scope was checked")
                .names
                .insert_mut(
                    entry.name.clone(),
                    NamePlacement {
                        placed_in: scope,
                        binding: id,
                    },
                );
        }
        self.owned.entry(scope).or_default().insert(id);
        self.add_capturable_bindings(scope, [id]);
        *self.modules.entry(entry.module).or_default() += 1;
        self.live.insert(id, entry);
        self.changed(scope);
        Ok(id)
    }

    #[cfg(test)]
    fn promote_exact_bindings_in(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
    ) -> Result<(), BindingPromotionError> {
        let prepared = self.prepare_exact_publication_in(source, target, ids, &[])?;
        self.reserve_promotion(prepared)?.commit();
        Ok(())
    }

    /// Read-only admission preflight. The publisher prepares reserved install
    /// slots separately while holding the final exclusive checkout.
    pub fn validate_exact_publication_in(
        &self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<(), BindingPromotionError> {
        self.check_publication_inputs(source, target, ids, instances, |_, _| {})
    }

    pub fn prepare_exact_publication_in(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let plan = self.exact_publication_plan(source, target, ids, instances)?;
        self.prepare_promotion_install(plan)
    }

    /// Include declaration shadowing in the same pre-durability preparation.
    pub fn prepare_binding_publication_removals(
        &mut self,
        mut prepared: PreparedBindingPromotion,
        removed_names: &[String],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        self.validate_promotion(&prepared)?;
        prepared.names.mask(removed_names);
        Ok(prepared)
    }

    fn selection_for_promotion(
        plan: &BindingPromotionPlan,
        base: &SourceSelectionView,
    ) -> Result<SourceSelectionView, BindingPromotionError> {
        let mut selection = base.clone();
        for (domain, record) in &plan.source_domains {
            selection.domains.insert_mut(*domain, record.clone());
        }
        if plan.source_origins.is_empty() {
            return selection.checked_current();
        }
        let record = selection
            .domains
            .get_mut(&selection.current)
            .ok_or(BindingPromotionError::MissingSourceDomain)?;
        for (owner, origin) in &plan.source_origins {
            record.authored.insert_mut(owner.clone(), origin.clone());
        }
        Ok(selection)
    }

    /// Select only completed values still winning in the private frame.
    /// The fork determines which public scope can receive this execution.
    pub fn freeze_world_bindings(
        &self,
        admitted: &BindingScopeSnapshot,
        completed: &BindingScopeSnapshot,
        ids: &[SessionVarId],
    ) -> Result<FrozenWorldBindings, BindingPromotionError> {
        let source = completed.scope();
        let selection = self.prepare_world_execution_selection_delta(source, completed)?;
        if &selection.admitted != admitted {
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        self.require_live(admitted.scope())?;
        let mut winners = Vec::with_capacity(ids.len());
        self.check_binding_writes(source, ids, |name, id| winners.push((name.0.clone(), id)))?;
        winners.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        Ok(FrozenWorldBindings { selection, winners })
    }

    /// Rebase the same frozen winners on the current public frame. Private
    /// custody and selection come from the exact snapshot that issued them.
    pub fn prepare_world_publication(
        &mut self,
        frozen: &FrozenWorldBindings,
        declarations: WorldDeclarationChanges<'_>,
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let private = &frozen.selection;
        let source = private.completed.scope();
        let target = private.admitted.scope();
        self.require_live(source)?;
        self.require_live(target)?;
        let writes = frozen
            .winners
            .iter()
            .map(|(name, id)| (BindingName(name.clone()), *id))
            .collect();
        let plan = self.publication_plan(
            source,
            target,
            writes,
            private.completed.available_sources(),
        );
        let (prepared, replaced) = match declarations {
            WorldDeclarationChanges::Unchanged => (self.prepare_promotion_install(plan)?, &[][..]),
            WorldDeclarationChanges::Joined { owners, replaced } => {
                (self.prepare_authored_promotion(plan, owners)?, replaced)
            }
        };
        let prepared = self.prepare_world_execution_selection(source, target, private, prepared)?;
        self.prepare_binding_publication_removals(prepared, replaced)
    }

    /// Freeze the exact private source-selection suffix before the public base
    /// can advance. `completed` must be the binding owner's current snapshot of
    /// the live private scope; a foreign or stale snapshot cannot become a
    /// publication witness.
    pub(crate) fn prepare_world_execution_selection_delta(
        &self,
        source: ScopeId,
        completed: &BindingScopeSnapshot,
    ) -> Result<PreparedWorldExecutionSelection, BindingPromotionError> {
        let observed = self.scope_snapshot(source)?;
        if observed != *completed {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "freeze_snapshot_changed", ?source, expected_tip = ?completed.inherited, observed_tip = ?observed.inherited, expected_current = ?completed.selection.current, observed_current = ?observed.selection.current, names_match = (observed.names == completed.names), dependencies_match = (observed.dependencies == completed.dependencies), available_match = (observed.available == completed.available), selection_match = (observed.selection == completed.selection), "World source selection refused");
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        let admitted = self
            .world_execution_admissions
            .get(&source)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        // The scope snapshot already checked the completed selection. The
        // public base is observed at publication, where conflicts can arise.
        Ok(PreparedWorldExecutionSelection {
            admitted: admitted.clone(),
            completed: completed.clone(),
        })
    }

    /// Continue only the exact native environment of an admitted World
    /// execution. Custody-only publication does not select its retained inputs.
    pub(crate) fn prepare_world_execution_selection(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        private: &PreparedWorldExecutionSelection,
        mut prepared: PreparedBindingPromotion,
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let empty = SourceSelectionView::for_scope(target);
        let target_view = self.source_selection.get(&target).unwrap_or(&empty);
        self.validate_promotion(&prepared)?;
        if prepared.plan.source != source || prepared.plan.target != target {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "publication_target_changed", ?source, ?target, prepared_target = ?prepared.plan.target, "World source selection refused");
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        let observed = self.scope_snapshot(source)?;
        if observed != private.completed {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "publication_snapshot_changed", ?source, ?target, prepared_target = ?prepared.plan.target, expected_tip = ?private.completed.inherited, observed_tip = ?observed.inherited, expected_current = ?private.completed.selection.current, observed_current = ?observed.selection.current, names_match = (observed.names == private.completed.names), dependencies_match = (observed.dependencies == private.completed.dependencies), available_match = (observed.available == private.completed.available), selection_match = (observed.selection == private.completed.selection), "World source selection refused");
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        let admitted = &private.admitted.selection;
        let completed = &private.completed.selection;
        let selection =
            SourceSelectionView::compose_private_delta(target_view, admitted, completed).map_err(|error| {
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "publication_delta_invalid", ?source, ?target, latest_current = ?target_view.current, admitted_current = ?admitted.current, completed_current = ?completed.current, ?error, "World source selection refused");
                error
            })?;
        // Accepted authored publication has already issued its frozen domain
        // additions. Compose those same facts over the completed execution.
        let selection = Self::selection_for_promotion(&prepared.plan, &selection)?;
        let source_custody = &private.completed.available;
        let target_custody = &prepared.custody.membership.sources;
        // Only selections that arrived independently in public can sit
        // outside the private scope's physical custody.
        let public_selected = std::cell::LazyCell::new(|| {
            target_view
                .domains
                .values()
                .flat_map(|record| record.selected.iter())
                .collect::<HashSet<_>>()
        });
        let mut entries = Vec::new();
        for (domain, record) in selection.domains.iter() {
            for key in record.selected.iter() {
                if !source_custody.contains(key) && !public_selected.contains(key) {
                    return Err(BindingPromotionError::MissingOrForeignSourceInstance);
                }
                if !target_custody.contains(key) {
                    return Err(BindingPromotionError::MissingOrForeignSourceInstance);
                }
                let instance = self
                    .source_instances
                    .get(key)
                    .ok_or(BindingPromotionError::MissingOrForeignSourceInstance)?;
                entries.push((*domain, &instance.token));
            }
        }
        crate::prepared_program::NativeDomainSelection::validate(
            selection.current,
            |domain| selection.domains.contains_key(domain),
            selection
                .domains
                .values()
                .flat_map(|record| record.authored.values())
                .map(|origin| origin.domain),
            entries,
        )
        .map_err(|error| {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "publication_native_selection_invalid", ?source, ?target, current = ?selection.current, ?error, "World source selection refused");
            BindingPromotionError::ConflictingSourceOrigin
        })?;
        prepared.selection = selection;
        Ok(prepared)
    }

    fn prepare_promotion_install(
        &mut self,
        mut plan: BindingPromotionPlan,
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let target = plan.target;
        let added = self.unpromoted_bindings(target, plan.retained.iter());
        let existing = self.promoted_source_instances.get(&target);
        let added_sources = plan
            .source_instances
            .iter()
            .filter(|key| !existing.is_some_and(|set| set.contains(*key)))
            .cloned()
            .collect();
        let base = self
            .source_selection
            .get(&target)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(target));
        let selection = Self::selection_for_promotion(&plan, &base)?;

        let custody = self.prepare_binding_custody(target, added, added_sources);
        let names = self.prepare_name_changes(target, std::mem::take(&mut plan.writes), &[]);
        Ok(PreparedBindingPromotion {
            baseline: self.preparation_baseline(),
            plan,
            names,
            custody,
            selection,
        })
    }

    fn unpromoted_bindings<'a>(
        &self,
        target: ScopeId,
        retained: impl Iterator<Item = &'a SessionVarId>,
    ) -> Vec<SessionVarId> {
        let existing = self.promoted.get(&target);
        retained
            .filter(|id| !existing.is_some_and(|set| set.contains(*id)))
            .copied()
            .collect()
    }

    fn prepare_binding_custody(
        &mut self,
        target: ScopeId,
        added: Vec<SessionVarId>,
        added_sources: Vec<SourceLeaseKey>,
    ) -> PreparedBindingCustody {
        let new_promoted = if let Some(existing) = self.promoted.get_mut(&target) {
            existing.reserve(added.len());
            None
        } else {
            Some(added.iter().copied().collect())
        };
        let new_promoted_sources =
            if let Some(existing) = self.promoted_source_instances.get_mut(&target) {
                existing.reserve(added_sources.len());
                None
            } else {
                Some(added_sources.iter().cloned().collect())
            };
        let existing = self.capturable_membership.get(&target);
        let tip = self.tips.get(&target);
        let mut retained = existing
            .map(|m| m.retained.clone())
            .or_else(|| tip.map(|t| t.retained.clone()))
            .unwrap_or_default();
        let mut sources = existing
            .map(|m| m.source_instances.clone())
            .or_else(|| tip.map(|t| SourceMembership::from_keys(t.source_instances.clone())))
            .unwrap_or_default();
        let mut added_bindings = Vec::new();
        let mut added_source_membership = Vec::new();
        for id in &added {
            if !retained.contains(id) {
                retained.insert_mut(*id);
                added_bindings.push(*id);
            }
        }
        for key in &added_sources {
            if sources.insert_new(key) {
                added_source_membership.push(key.clone());
            }
        }
        let new = if let Some(existing) = self.capturable_membership.get_mut(&target) {
            existing.added_bindings.reserve(added_bindings.len());
            existing
                .added_sources
                .reserve(added_source_membership.len());
            None
        } else {
            Some(CapturableMembership {
                retained: retained.clone(),
                source_instances: sources.clone(),
                append_epoch: 1,
                added_bindings: added_bindings.iter().copied().collect(),
                added_sources: added_source_membership.iter().cloned().collect(),
            })
        };
        let membership = PreparedMembership {
            retained,
            sources,
            added_bindings,
            added_sources: added_source_membership,
            new,
        };
        self.promoted.reserve(1);
        self.promoted_source_instances.reserve(1);
        self.capturable_membership.reserve(1);
        PreparedBindingCustody {
            added,
            added_sources,
            membership,
            new_promoted,
            new_promoted_sources,
        }
    }

    fn prepare_name_changes(
        &mut self,
        scope: ScopeId,
        writes: Vec<(BindingName, SessionVarId)>,
        removed_names: &[String],
    ) -> PreparedNameChanges {
        let mut prepared = PreparedNameChanges {
            scope,
            after: self.scopes[&scope].names.clone(),
            touched: Vec::with_capacity(writes.len() + removed_names.len()),
            changes: 0,
        };
        for (name, binding) in writes {
            prepared.after.insert_mut(
                name.clone(),
                NamePlacement {
                    placed_in: scope,
                    binding,
                },
            );
            prepared.touched.push(name);
        }
        prepared.mask(removed_names);
        prepared
    }

    fn install_name_changes(&mut self, prepared: PreparedNameChanges) {
        let PreparedNameChanges { scope, after, .. } = prepared;
        self.scopes
            .get_mut(&scope)
            .expect("reserved live scope")
            .names = after;
    }

    pub fn prepare_declaration_binding_changes_in(
        &mut self,
        scope: ScopeId,
        removed_names: &[String],
    ) -> Result<PreparedDeclarationBindingChanges, BindingPromotionError> {
        self.require_live(scope)?;
        let names = self.prepare_name_changes(scope, Vec::new(), removed_names);
        Ok(PreparedDeclarationBindingChanges {
            names,
            baseline: self.preparation_baseline(),
            custody: None,
            support: None,
        })
    }

    /// Retain the declaration's exact runtime dependencies without publishing
    /// their names. The runtime resolves these identities from the same checked
    /// declaration before entering this owner. Custody follows the existing
    /// scoped promotion lifetime, including ordinary scope drain; lexical
    /// retraction alone does not release an already retained native dependency.
    pub fn prepare_declaration_binding_changes_with_custody_in(
        &mut self,
        scope: ScopeId,
        origin: &mut PreparedSourceOwnerOrigin,
        removed_names: &[String],
        retained_ids: &[SessionVarId],
    ) -> Result<PreparedDeclarationBindingChanges, BindingPromotionError> {
        if origin.scope != scope || !self.matches_preparation(&origin.baseline) {
            return Err(BindingPromotionError::StaleOrForeignDeclarationPreparation);
        }
        if !self.is_live(scope) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        if !retained_ids.is_empty() {
            let reachable = self.scoped_ids(scope);
            if retained_ids.iter().any(|id| {
                !reachable.is_some_and(|ids| ids.contains(id)) || !self.live.contains_key(id)
            }) {
                return Err(BindingPromotionError::MissingOrForeignBinding);
            }
        }
        let roots = retained_ids.iter().copied().collect::<HashTrieSetSync<_>>();
        let support = if let Some(previous) = origin.binding_support() {
            if previous.roots != roots {
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
            previous.clone()
        } else {
            Arc::new(FrozenDeclarationBindingSupport { roots })
        };
        let added = self.unpromoted_bindings(scope, support.roots.iter());
        let custody = if added.is_empty() {
            None
        } else {
            self.check_binding_lease_capacity(added.iter())?;
            Some(self.prepare_binding_custody(scope, added, Vec::new()))
        };
        let mut changes = self.prepare_declaration_binding_changes_in(scope, removed_names)?;
        changes.custody = custody;
        changes.support = Some(support.clone());
        // Publish the local prepared meaning only after every fallible check.
        // The owning table remains unchanged until this same origin commits.
        let mut record = origin.selection.domains[&origin.selection.current].clone();
        let mut authored = record.authored[&origin.owner].clone();
        authored.support = Some(support);
        record.authored.insert_mut(origin.owner.clone(), authored);
        origin
            .selection
            .domains
            .insert_mut(origin.selection.current, record);
        Ok(changes)
    }

    /// Preflight consumes winning heads. The installer also needs owned names.
    fn check_binding_writes(
        &self,
        source: ScopeId,
        ids: &[SessionVarId],
        mut write: impl FnMut(&BindingName, SessionVarId),
    ) -> Result<(), BindingPromotionError> {
        let mut names = HashSet::new();
        for &id in ids {
            let entry = self
                .live
                .get(&id)
                .filter(|entry| entry.scope == source)
                .ok_or(BindingPromotionError::MissingOrForeignBinding)?;
            if self.local_winner(source, &entry.name) != Some(id) {
                return Err(BindingPromotionError::NotCurrentInSource);
            }
            if ids.len() > 1 && !names.insert(&entry.name) {
                return Err(BindingPromotionError::DuplicateName);
            }
            write(&entry.name, id);
        }
        Ok(())
    }

    fn binding_promotion_plan(
        &self,
        source: ScopeId,
        target: ScopeId,
        writes: Vec<(BindingName, SessionVarId)>,
    ) -> BindingPromotionPlan {
        let retained = writes.iter().map(|(_, id)| *id).collect();
        BindingPromotionPlan {
            source,
            target,
            writes,
            retained,
            source_instances: HashSet::new(),
            source_origins: HashMap::new(),
            source_domains: HashMap::new(),
            next_tip: None,
        }
    }

    fn check_publication_inputs(
        &self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
        write: impl FnMut(&BindingName, SessionVarId),
    ) -> Result<(), BindingPromotionError> {
        if !self.is_live(source) || !self.is_live(target) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        self.check_binding_writes(source, ids, write)?;
        if !instances.is_empty() {
            let custody = self.source_membership_in(source);
            if custody.missing(instances).next().is_some() {
                return Err(BindingPromotionError::MissingOrForeignSourceInstance);
            }
        }
        Ok(())
    }

    fn exact_publication_plan(
        &self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<BindingPromotionPlan, BindingPromotionError> {
        let mut writes = Vec::with_capacity(ids.len());
        self.check_publication_inputs(source, target, ids, instances, |name, id| {
            writes.push((name.clone(), id))
        })?;
        Ok(self.publication_plan(source, target, writes, instances))
    }

    fn publication_plan(
        &self,
        source: ScopeId,
        target: ScopeId,
        writes: Vec<(BindingName, SessionVarId)>,
        instances: &[SourceLeaseKey],
    ) -> BindingPromotionPlan {
        let mut prepared = self.binding_promotion_plan(source, target, writes);
        if !instances.is_empty() {
            let custody = self.source_membership_in(target);
            prepared
                .source_instances
                .extend(custody.missing(instances).cloned());
        }
        prepared
    }

    /// Authored declaration publication preserves the originating private
    /// lexical choices within the exact custody batch. Dependencies that are
    /// only retained by that view grant no selection; the installer refuses
    /// conflicting selected domains rather than choosing a mutable instance.
    pub fn prepare_authored_source_publication_in(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
        accepted_owners: &[tidepool_repr::execution_schema::HomeCodeOwner],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let plan = self.exact_publication_plan(source, target, ids, instances)?;
        self.prepare_authored_promotion(plan, accepted_owners)
    }

    fn prepare_authored_promotion(
        &mut self,
        mut prepared: BindingPromotionPlan,
        accepted_owners: &[tidepool_repr::execution_schema::HomeCodeOwner],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let source = prepared.source;
        let target = prepared.target;
        let reachable = self.scoped_ids(source);
        let source_view = self
            .source_selection
            .get(&source)
            .ok_or(BindingPromotionError::MissingSourceDomain)?;
        let current = source_view
            .domains
            .get(&source_view.current)
            .ok_or(BindingPromotionError::MissingSourceDomain)?;
        let roots = accepted_owners
            .iter()
            .map(|owner| {
                current
                    .authored
                    .get(owner)
                    .map(|origin| origin.domain)
                    .ok_or(BindingPromotionError::MissingSourceDomain)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut frozen_bindings = HashSet::new();
        for owner in accepted_owners {
            let support = current.authored[owner]
                .support
                .as_ref()
                .ok_or(BindingPromotionError::MissingAuthoredBindingSupport)?;
            frozen_bindings.extend(support.roots.iter().copied());
        }
        if frozen_bindings
            .iter()
            .any(|id| !reachable.is_some_and(|ids| ids.contains(id)) || !self.live.contains_key(id))
        {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        // Only the accepted declarations contribute their hidden support.
        prepared.retained.extend(frozen_bindings);
        let target_view = self.source_selection.get(&target);
        let target_record = target_view.and_then(|view| view.domains.get(&view.current));
        if accepted_owners
            .iter()
            .any(|owner| target_record.is_some_and(|record| record.authored.contains_key(owner)))
        {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "authored_owner_already_public", ?source, ?target, current = ?target_view.map(|view| view.current), owner = ?accepted_owners.iter().find(|owner| target_record.is_some_and(|record| record.authored.contains_key(*owner))), "authored source publication refused");
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        let next_tip = self
            .next_tip
            .checked_add(1)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        let (remap, records) = source_view.fork(BindingTipId(self.next_tip), roots)?;
        let custody = self.source_membership_in(source);
        let target_custody = self.source_membership_in(target);
        for record in records.values() {
            for key in record.selected.iter() {
                if !custody.contains(key) || !self.source_instances.contains_key(key) {
                    return Err(BindingPromotionError::MissingOrForeignSourceInstance);
                }
                if !target_custody.contains(key) {
                    prepared.source_instances.insert(key.clone());
                }
            }
        }
        for owner in accepted_owners {
            let mut origin = current.authored[owner].clone();
            origin.domain = remap[&origin.domain];
            prepared.source_origins.insert(owner.clone(), origin);
        }
        prepared.source_domains = records;
        prepared.next_tip = Some(next_tip);
        self.prepare_promotion_install(prepared)
    }

    /// Only a current plan can cross into the infallible publication stage.
    pub fn reserve_promotion<'a>(
        &'a mut self,
        prepared: PreparedBindingPromotion,
    ) -> Result<ReservedPromotion<'a>, BindingPromotionError> {
        self.promotion_revision(&prepared)?;
        self.reserve_custody(
            prepared.custody.added.iter(),
            prepared.custody.added_sources.iter(),
        )?;
        let selection = self
            .source_selection
            .prepare_replace(prepared.plan.target, Some(prepared.selection));
        Ok(ReservedPromotion {
            table: self,
            names: prepared.names,
            custody: prepared.custody,
            selection,
            next_tip: prepared.plan.next_tip,
        })
    }

    fn promotion_revision(
        &self,
        prepared: &PreparedBindingPromotion,
    ) -> Result<u64, BindingPromotionError> {
        self.validate_promotion(prepared)?;
        self.checked_revision_after(prepared.revision_advances())
    }

    fn validate_promotion(
        &self,
        prepared: &PreparedBindingPromotion,
    ) -> Result<(), BindingPromotionError> {
        if !self.matches_preparation(&prepared.baseline)
            || !self.is_live(prepared.plan.source)
            || !self.is_live(prepared.plan.target)
        {
            return Err(BindingPromotionError::StaleOrForeignPromotion);
        }
        Ok(())
    }

    fn check_binding_lease_capacity<'a>(
        &self,
        mut added: impl Iterator<Item = &'a SessionVarId>,
    ) -> Result<(), BindingPromotionError> {
        if added.any(|id| self.lease_count(*id) == usize::MAX) {
            return Err(BindingPromotionError::LeaseCountExhausted);
        }
        Ok(())
    }

    // Scope witnesses intentionally ignore standalone leases. Reserve and
    // check the delta against current counts under the final exclusive borrow.
    fn reserve_custody<'a>(
        &mut self,
        bindings: impl ExactSizeIterator<Item = &'a SessionVarId>,
        sources: impl Iterator<Item = &'a SourceLeaseKey>,
    ) -> Result<(), BindingPromotionError> {
        let additional = bindings.len();
        self.check_binding_lease_capacity(bindings)?;
        for key in sources {
            let lease = self
                .source_instances
                .get(key)
                .ok_or(BindingPromotionError::MissingOrForeignSourceInstance)?;
            if lease.shares == usize::MAX {
                return Err(BindingPromotionError::LeaseCountExhausted);
            }
        }
        self.leases.reserve(additional);
        Ok(())
    }

    fn install_binding_custody(&mut self, target: ScopeId, custody: PreparedBindingCustody) {
        let PreparedBindingCustody {
            added,
            added_sources,
            membership,
            new_promoted,
            new_promoted_sources,
        } = custody;
        if let Some(new) = new_promoted {
            self.promoted.insert(target, new);
        } else {
            let existing = self
                .promoted
                .get_mut(&target)
                .expect("reserved promotion slot");
            for id in &added {
                existing.insert(*id);
            }
        }
        for id in added {
            retain_id(&mut self.leases, id);
        }
        if let Some(new) = new_promoted_sources {
            self.promoted_source_instances.insert(target, new);
        } else {
            let existing = self
                .promoted_source_instances
                .get_mut(&target)
                .expect("reserved source slot");
            for key in &added_sources {
                existing.insert(key.clone());
            }
        }
        for key in added_sources {
            self.source_instances
                .get_mut(&key)
                .expect("admitted source slot")
                .shares += 1;
        }
        if let Some(new) = membership.new {
            self.capturable_membership.insert(target, new);
        } else {
            let existing = self
                .capturable_membership
                .get_mut(&target)
                .expect("reserved membership slot");
            existing.retained = membership.retained;
            existing.source_instances = membership.sources;
            existing.added_bindings.extend(membership.added_bindings);
            existing.added_sources.extend(membership.added_sources);
        }
    }

    #[cfg(test)]
    fn remove_current_in(&mut self, scope: ScopeId, name: &str) {
        let changes = self
            .prepare_declaration_binding_changes_in(scope, &[name.to_owned()])
            .unwrap();
        self.reserve_declaration(None, changes).unwrap().commit();
    }

    /// Rollback requires sole ownership. A leased value remains owned.
    pub fn remove_live(&mut self, id: SessionVarId) -> Option<BindingRetirement> {
        if self.leases.contains_key(&id) {
            return None;
        }
        self.retire_owner(id)
    }

    /// Withdraw one direct owner exactly once, even if its value must stay
    /// live for prepared work, a frozen reader or a promotion.
    pub fn retire_owner(&mut self, id: SessionVarId) -> Option<BindingRetirement> {
        let scope = self.owning_scope(id)?;
        Some(self.withdraw_owner(id, scope))
    }

    fn withdraw_owner(&mut self, id: SessionVarId, scope: ScopeId) -> BindingRetirement {
        let name = &self.live[&id].name;
        if self.local_winner(scope, name) == Some(id) {
            // Withdrawing a winning value restores only the frozen base.
            // Earlier local generations remain accessible solely by exact id.
            let inherited = self
                .tips
                .get(&scope)
                .and_then(|tip| tip.inherited_names.get(name));
            let names = &mut self
                .scopes
                .get_mut(&scope)
                .expect("local name placement")
                .names;
            match inherited {
                Some(placement) => {
                    names.insert_mut(name.clone(), *placement);
                }
                None => {
                    names.remove_mut(name);
                }
            }
        }
        let owned = self
            .owned
            .get_mut(&scope)
            .expect("binding owner is indexed");
        let removed = owned.remove(&id);
        debug_assert!(removed);
        if owned.is_empty() {
            self.owned.remove(&scope);
        }
        self.remove_capturable_binding(scope, id);
        self.changed(scope);
        BindingRetirement {
            scope,
            evicted: self.reclaim_detached(id),
        }
    }

    /// Retire the scope and return its unleased machine roots. ROOT, an
    /// unissued id and a repeated retirement leave the table unchanged.
    /// Captures retain their own independently releasable views.
    #[must_use]
    pub fn retire_scope(&mut self, scope: ScopeId) -> Option<ScopeDrain> {
        if scope.is_root() {
            return None;
        }
        self.scopes.remove(&scope)?;
        self.capture_history.remove(&scope);
        self.source_selection.remove(&scope);
        self.world_execution_admissions.remove(&scope);
        self.capturable_membership.remove(&scope);
        let (mut released, mut source_instances) = self.release_tip(scope);
        if let Some(promoted) = self.promoted.remove(&scope) {
            released.extend(self.release_ids(promoted));
        }
        if let Some(promoted) = self.promoted_source_instances.remove(&scope) {
            self.release_source_shares(&promoted, &mut source_instances);
        }
        let mut ids: Vec<SessionVarId> = self
            .owned
            .get(&scope)
            .into_iter()
            .flat_map(HashSet::iter)
            .copied()
            .collect();
        ids.sort_by_key(|id| id.raw());
        self.changed(scope);
        for &id in &ids {
            released.extend(self.withdraw_owner(id, scope).evicted);
        }
        let owned: Vec<_> = self
            .source_owned
            .get(&scope)
            .into_iter()
            .flat_map(HashSet::iter)
            .cloned()
            .collect();
        for key in owned {
            let lease = self
                .source_instances
                .get_mut(&key)
                .expect("owned source lease exists");
            lease.owner_retired = true;
            if lease.shares == 0 {
                source_instances.push(
                    self.remove_source(&key)
                        .expect("retired source lease exists")
                        .token,
                );
            }
        }
        released.sort_by_key(|entry| entry.id.raw());
        source_instances.sort_by(|left, right| {
            left.instance()
                .cmp(&right.instance())
                .then_with(|| left.value().cmp(&right.value()))
        });
        Some(ScopeDrain {
            bindings: released,
            source_instances,
        })
    }

    /// Capture the parent's bindings and fork its source namespaces.
    pub fn fork_scope(&mut self, parent: ScopeId) -> Result<ScopeId, BindingPromotionError> {
        self.fork_with_selection(parent, SourceSelectionSeed::Fork)
    }

    /// A private transaction continues the admitted World's exact native
    /// environment while capturing a fresh value tip and its physical custody.
    pub fn fork_world_execution_scope(
        &mut self,
        parent: ScopeId,
        admitted: &BindingScopeSnapshot,
    ) -> Result<ScopeId, BindingPromotionError> {
        self.fork_with_selection(parent, SourceSelectionSeed::WorldContinuation(admitted))
    }

    fn fork_with_selection(
        &mut self,
        parent: ScopeId,
        native: SourceSelectionSeed<'_>,
    ) -> Result<ScopeId, BindingPromotionError> {
        self.require_live(parent)?;
        let revision = self.checked_revision_after(1)?;
        let id = BindingTipId(self.next_tip);
        let next_tip = self
            .next_tip
            .checked_add(1)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        let captured = self.scope_snapshot(parent)?;
        let selected = match native {
            SourceSelectionSeed::Fork => {
                let view = &captured.selection;
                let (remap, records) = view.fork(id, [view.current])?;
                SourceSelectionView {
                    current: remap[&view.current],
                    domains: records.into_iter().collect(),
                }
            }
            SourceSelectionSeed::WorldContinuation(admitted) => {
                if &captured != admitted {
                    return Err(BindingPromotionError::UnverifiableSourceSelection);
                }
                admitted.selection.clone()
            }
        };

        let inherited_names = captured.names;
        let retained = captured.dependencies;
        let source_instances = captured.available;
        let leases = self.capture_leases(parent, &retained, &source_instances.keys)?;

        // Issue the destination only after validating the selection and
        // reserving all physical custody. No existing frame can be reseeded.
        let child = self.mint_scope(inherited_names.clone());
        if let SourceSelectionSeed::WorldContinuation(admitted) = native {
            self.source_selection.materialize_scope(parent);
            self.world_execution_admissions
                .insert(child, admitted.clone());
        }
        self.source_selection.replace(child, selected);
        self.next_tip = next_tip;
        self.tips.insert(
            child,
            BindingTip {
                id,
                inherited_names,
                retained: retained.clone(),
                source_instances: source_instances.keys.clone(),
                leases,
            },
        );
        self.capturable_membership.insert(
            child,
            CapturableMembership {
                retained,
                source_instances,
                append_epoch: 1,
                added_bindings: HashSet::new(),
                added_sources: HashSet::new(),
            },
        );
        self.install_revision(child, revision);
        Ok(child)
    }

    /// Retain all value generations an exact external facade from `source`
    /// could import, including dependencies its own inherited tip retains,
    /// without making its names visible in `target`.
    pub fn retain_scope_dependencies(&mut self, source: ScopeId, target: ScopeId) -> bool {
        if !self.is_live(source) || !self.is_live(target) || !self.tips.contains_key(&target) {
            return false;
        }
        let already = &self.tips[&target].retained;
        let retained: HashSet<_> = self
            .scoped_ids(source)
            .into_iter()
            .flat_map(|ids| ids.iter().copied())
            .filter(|id| !already.contains(id))
            .collect();
        let source_keys = self.source_membership_in(source);
        let already_source = self.source_membership_in(target);
        let additional_source: HashSet<_> = source_keys
            .iter()
            .filter(|key| !already_source.contains(*key))
            .cloned()
            .collect();
        if !retained.is_empty() || !additional_source.is_empty() {
            self.lease_exact_ids(&retained);
            self.acquire_source_shares(&additional_source);
            self.add_capturable_bindings(target, retained.iter().copied());
            self.add_capturable_sources(target, additional_source.iter().cloned());
            let tip = self.tips.get_mut(&target).expect("target was checked");
            for id in &retained {
                tip.retained.insert_mut(*id);
            }
            for key in &additional_source {
                tip.source_instances.insert_mut(key.clone());
            }
            tip.leases = Arc::new(BindingLeaseChunk {
                parents: vec![Arc::clone(&tip.leases)],
                bindings: retained,
                source_instances: additional_source,
            });
            self.changed(target);
        }
        true
    }

    /// The immutable inherited-view identity for `scope`, when it has one.
    #[must_use]
    pub fn tip_id(&self, scope: ScopeId) -> Option<BindingTipId> {
        self.tips.get(&scope).map(|tip| tip.id)
    }

    fn release_tip(&mut self, scope: ScopeId) -> (Vec<BindingEntry>, Vec<NativeInstanceLease>) {
        let Some(tip) = self.tips.remove(&scope) else {
            return (Vec::new(), Vec::new());
        };
        self.release_chunks(tip.leases)
    }

    // Metadata has one latest owner-local history entry. Its Weak chunk never
    // retains roots; captures and live tips own every physical lease.
    fn capture_leases(
        &mut self,
        parent: ScopeId,
        retained: &HashTrieSetSync<SessionVarId>,
        source_instances: &HashTrieSetSync<SourceLeaseKey>,
    ) -> Result<Arc<BindingLeaseChunk>, BindingPromotionError> {
        let membership = self.capturable_membership.get(&parent);
        let append_epoch = membership
            .map(|m| m.append_epoch)
            .filter(|epoch| *epoch != 0);
        let previous = self.capture_history.get(&parent).and_then(|history| {
            history.chunk.upgrade().map(|chunk| {
                (
                    chunk,
                    history.retained.clone(),
                    history.source_instances.clone(),
                    history.append_epoch,
                )
            })
        });
        let inherited = self.tips.get(&parent).map(|tip| {
            (
                Arc::clone(&tip.leases),
                tip.retained.clone(),
                tip.source_instances.clone(),
                None,
            )
        });
        let mut selected = None;
        // Test coverage while selecting the current deltas, without walking
        // the historical chunk chain. A retraction cannot retain obsolete
        // native custody through a previous capture's physical parent.
        for (chunk, covered, covered_source, epoch) in previous.into_iter().chain(inherited) {
            // Equal nonzero epochs are issued only by the owning append-only
            // mutation paths. Weak upgrade supplies physical custody, never
            // membership authority. The exact accumulated additions suffice.
            let additions = membership.filter(|_| epoch.is_some() && epoch == append_epoch);
            let bindings = if let Some(delta) = additions {
                delta.added_bindings.clone()
            } else if retained.ptr_eq(&covered) {
                HashSet::new()
            } else {
                retained
                    .iter()
                    .filter(|id| !covered.contains(id))
                    .copied()
                    .collect()
            };
            let sources = if let Some(delta) = additions {
                delta.added_sources.clone()
            } else if source_instances.ptr_eq(&covered_source) {
                HashSet::new()
            } else {
                source_instances
                    .iter()
                    .filter(|key| !covered_source.contains(key))
                    .cloned()
                    .collect()
            };
            if additions.is_some()
                || (retained.size() - bindings.len() == covered.size()
                    && source_instances.size() - sources.len() == covered_source.size())
            {
                selected = Some((chunk, bindings, sources));
                break;
            }
            // The exclusive checkout still owns the captured tip. Dropping
            // this temporary candidate cannot release that tip's custody.
            drop(chunk);
        }
        let chunk = match selected {
            Some((chunk, bindings, sources)) if bindings.is_empty() && sources.is_empty() => chunk,
            Some((parent, bindings, sources)) => {
                self.acquire_chunk(vec![parent], bindings, sources)?
            }
            None => self.acquire_chunk(
                Vec::new(),
                retained.iter().copied().collect(),
                source_instances.iter().cloned().collect(),
            )?,
        };
        if let Some(membership) = self.capturable_membership.get_mut(&parent) {
            membership.added_bindings = HashSet::new();
            membership.added_sources = HashSet::new();
        }
        self.capture_history.insert(
            parent,
            CaptureLeaseHistory {
                chunk: Arc::downgrade(&chunk),
                retained: retained.clone(),
                source_instances: source_instances.clone(),
                append_epoch,
            },
        );
        Ok(chunk)
    }

    fn acquire_chunk(
        &mut self,
        parents: Vec<Arc<BindingLeaseChunk>>,
        bindings: HashSet<SessionVarId>,
        source_instances: HashSet<SourceLeaseKey>,
    ) -> Result<Arc<BindingLeaseChunk>, BindingPromotionError> {
        self.reserve_custody(bindings.iter(), source_instances.iter())?;
        self.lease_exact_ids(&bindings);
        self.acquire_source_shares(&source_instances);
        Ok(Arc::new(BindingLeaseChunk {
            parents,
            bindings,
            source_instances,
        }))
    }

    fn release_chunks(
        &mut self,
        chunk: Arc<BindingLeaseChunk>,
    ) -> (Vec<BindingEntry>, Vec<NativeInstanceLease>) {
        let mut pending = vec![chunk];
        let mut bindings = Vec::new();
        let mut sources = Vec::new();
        while let Some(chunk) = pending.pop() {
            if let Ok(chunk) = Arc::try_unwrap(chunk) {
                bindings.extend(self.release_ids(chunk.bindings));
                self.release_source_shares(&chunk.source_instances, &mut sources);
                pending.extend(chunk.parents);
            }
        }
        (bindings, sources)
    }

    /// Lease exact binding identities, including identities reserved for future
    /// materialization. Repeated IDs within one request share one lease.
    pub fn acquire_leases(
        &mut self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> BindingRetention {
        let mut ids: Vec<_> = ids.into_iter().collect();
        ids.sort_unstable_by_key(|id| id.raw());
        ids.dedup();
        self.lease_exact_ids(&ids);
        BindingRetention {
            issuer: Arc::clone(&self.preparation_owner),
            ids,
        }
    }

    fn lease_exact_ids<'a>(&mut self, ids: impl IntoIterator<Item = &'a SessionVarId>) {
        for id in ids {
            retain_id(&mut self.leases, *id);
        }
    }

    /// A receipt presented to a different table is returned intact.
    /// The session deregisters the machine roots of evicted entries.
    pub fn release_leases(
        &mut self,
        receipt: BindingRetention,
    ) -> Result<Vec<BindingEntry>, BindingRetention> {
        if !Arc::ptr_eq(&self.preparation_owner, &receipt.issuer) {
            return Err(receipt);
        }
        Ok(self.release_ids(receipt.ids))
    }

    fn release_ids(
        &mut self,
        retained: impl IntoIterator<Item = SessionVarId>,
    ) -> Vec<BindingEntry> {
        let mut released = Vec::new();
        for id in retained {
            release_id(&mut self.leases, id);
            released.extend(self.reclaim_detached(id));
        }
        released
    }

    /// How many outstanding leases retain `id` right now; zero for an
    /// unleased or unknown identity. [`Self::remove_live`] refuses a leased
    /// entry, and an owner that must report *why* reads this first.
    #[must_use]
    pub fn lease_count(&self, id: SessionVarId) -> usize {
        self.leases.get(&id).copied().map_or(0, NonZeroUsize::get)
    }

    /// Resolve a visible root name.
    #[must_use]
    pub fn resolve(&self, name: &str) -> Option<&BindingEntry> {
        self.resolve_in(ScopeId::ROOT, name)
    }

    /// Resolve a local or captured binding. A dead scope sees no bindings.
    #[must_use]
    pub fn resolve_in(&self, scope: ScopeId, name: &str) -> Option<&BindingEntry> {
        let winner = self
            .scopes
            .get(&scope)?
            .names
            .get(&BindingName(name.to_owned()))?;
        self.live.get(&winner.binding)
    }

    /// Test one exact binding's source visibility without enumerating names.
    /// Every name-map issuer uses the immutable entry's canonical name;
    /// a differently named binding always has a distinct identity.
    pub fn is_binding_visible_in(
        &self,
        scope: ScopeId,
        id: SessionVarId,
    ) -> Result<bool, BindingPromotionError> {
        if !self.is_live(scope) {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        let entry = self
            .live
            .get(&id)
            .ok_or(BindingPromotionError::MissingOrForeignBinding)?;
        Ok(self
            .resolve_in(scope, &entry.name.0)
            .is_some_and(|visible| visible.id == id))
    }

    /// Look up a specific (possibly shadowed) binding by its id.
    #[must_use]
    pub fn get(&self, id: SessionVarId) -> Option<&BindingEntry> {
        self.live.get(&id)
    }

    /// Resolve a compiler-retained import only through the exact lexical
    /// view that admitted the turn. The compiler supplies both the original
    /// Name and its value-interface generation; neither a spelling lookup nor
    /// the newest globally retained binding can authorize a sibling's root.
    #[must_use]
    pub fn resolve_exact_prepared_in(
        &self,
        scope: ScopeId,
        identity: &tidepool_repr::execution_schema::SymbolIdentity,
        generation: u64,
    ) -> Option<&BindingEntry> {
        if !self.is_live(scope) {
            return None;
        }
        let module = SessionModule::val(tidepool_repr::Generation(generation));
        self.scope_reachable_bindings(scope)
            .filter(|entry| entry.module == module && entry.value.identity == *identity)
            .min_by_key(|entry| entry.id.raw())
    }

    /// Every live binding (including shadowed older gens), unordered.
    pub fn iter_live(&self) -> impl Iterator<Item = &BindingEntry> {
        self.live.values()
    }

    /// Visible names of the root scope.
    pub fn iter_current(&self) -> impl Iterator<Item = (&BindingName, &BindingEntry)> {
        self.visible_names(ScopeId::ROOT)
    }

    fn visible_names(&self, scope: ScopeId) -> impl Iterator<Item = (&BindingName, &BindingEntry)> {
        self.scopes
            .get(&scope)
            .into_iter()
            .flat_map(|state| state.names.iter())
            .map(move |(name, winner)| (name, &self.live[&winner.binding]))
    }

    /// The effective names in a live scope, in deterministic name order.
    #[must_use]
    pub fn iter_current_in(&self, scope: ScopeId) -> Vec<(&BindingName, &BindingEntry)> {
        let mut seen: Vec<_> = self.visible_names(scope).collect();
        seen.sort_by(|a, b| a.0 .0.cmp(&b.0 .0));
        seen
    }

    /// Count only effective names placed by this scope, including promotions.
    #[must_use]
    pub fn scope_binding_count(&self, scope: ScopeId) -> usize {
        self.scopes.get(&scope).map_or(0, |state| {
            state
                .names
                .values()
                .filter(|winner| winner.placed_in == scope)
                .count()
        })
    }

    /// The set of live `Val.G<g>` modules to inject (`SessionScope.ssValIfaces`)
    /// before compiling a reference turn — one per still-rooted binding.
    pub fn live_modules(&self) -> impl Iterator<Item = SessionModule> + '_ {
        self.modules.keys().copied()
    }

    /// A reader sees its directly owned generations (including shadowed
    /// ones) and the exact inherited and promoted identities.
    /// All exact-id and module views traverse the same membership.
    pub fn scope_reachable_bindings<'a>(
        &'a self,
        scope: ScopeId,
    ) -> impl Iterator<Item = &'a BindingEntry> {
        self.scoped_ids(scope)
            .into_iter()
            .flat_map(|ids| ids.iter().copied())
            .filter_map(|id| self.live.get(&id))
    }

    /// Exact scoped modules, including shadowed and retained generations.
    pub fn scope_reachable_modules(
        &self,
        scope: ScopeId,
    ) -> impl Iterator<Item = SessionModule> + '_ {
        self.scope_reachable_bindings(scope)
            .map(|entry| entry.module)
    }

    /// Exact live identities available to this scope, including shadowed
    /// owners, inherited bindings and promoted support.
    /// This does not grant another scope's same-module bindings.
    pub fn scope_reachable_binding_ids(&self, scope: ScopeId) -> Vec<SessionVarId> {
        let mut ids = self
            .scope_reachable_bindings(scope)
            .map(|entry| entry.id)
            .collect::<Vec<_>>();
        ids.sort_by_key(|id| id.raw());
        ids
    }

    fn scoped_ids(&self, scope: ScopeId) -> Option<&HashTrieSetSync<SessionVarId>> {
        self.capturable_membership
            .get(&scope)
            .filter(|_| self.is_live(scope))
            .map(|membership| &membership.retained)
    }

    /// Number of live bindings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.live.len()
    }

    /// Whether no bindings are live.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.live.is_empty() && self.source_instances.is_empty()
    }
}

#[cfg(test)]
#[path = "binding_table/identity_tests.rs"]
mod identity_tests;

#[cfg(test)]
#[path = "binding_table/persistent_membership_cost_tests.rs"]
mod persistent_membership_cost_tests;

#[cfg(test)]
#[path = "binding_table/cost_tests.rs"]
pub(crate) mod cost_tests;

#[cfg(test)]
#[path = "binding_table/publication_preparation_tests.rs"]
mod publication_preparation_tests;
