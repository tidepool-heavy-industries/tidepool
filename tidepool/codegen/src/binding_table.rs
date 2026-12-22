//! Session binding table — the bridge GHC already uses, made concrete.
//!
//! GHCi splits a binding's identity into a *type* half (`ic_tythings`) and a
//! *value* half (the linker's `closure_env`), keyed by one `Name`. Our
//! [`BindingTable`] is exactly that bridge: keyed by one [`SessionVarId`], the
//! type half is the thin `Tidepool.Session.Val.G<g>` interface on disk (GHC's generated module)
//! and the value half is the live, GC-rooted [`BoundValue`] in the resident
//! machine's heap (the JIT's managed storage).
//!
//! ## The two-layer shape (domain model §4)
//!
//! A mutable `name → SessionVarId` map (`current`) over a retained set of
//! `SessionVarId → BindingEntry` (`live`). Rebinding a name mints a *fresh*
//! `SessionVarId` (a new `Val.G<g'>` module → a new `stableVarId`) and repoints
//! only `current`, so old roots stay reachable from captures in
//! already-compiled fragments and the `DataConTable::insert_checked` collision
//! guard is structurally never tripped: the gen-versioned module name yields a
//! fresh, collision-free `0xFE` external id per (re)bind, and the structured
//! type lives in the `.hi`, not a string. The `var_id` is minted by the
//! Haskell extract (`Translate.stableVarId`) and stored here verbatim (see
//! [`SessionVarId`]).
//!
//! Aliases retain their source while current, referenced by another alias, or
//! leased by a frozen tip. Explicit persistent captures acquire the ordinary
//! scope lifetime for their dependencies.
//!
//! ## Scope frames and immutable tips
//!
//! The shadowing layer is one frame PER SCOPE ([`ScopeId`]), not one map for
//! the session: `current: ScopeId → (name → newest id)`. `live` stays FLAT and
//! globally keyed by [`SessionVarId`] — ids are globally unique, and every
//! id-keyed read ([`BindingTable::get`], [`BindingTable::seed_external_env`],
//! [`BindingTable::live_modules`]) therefore resolves a scoped binding with no
//! change at all.
//!
//! A newly minted inheriting scope captures a flattened immutable tip of the
//! values visible from its parent. Later parent rebindings cannot leak into
//! the child. The child retains those entries through root leases and writes
//! new bindings only to its own mutable frame.
//!
//! Every no-arg method means [`ScopeId::ROOT`], the flat session, and keeps its
//! exact pre-C2 behavior: `bind(e) == bind_in(ROOT, e)`, `resolve(n) ==
//! resolve_in(_, ROOT, n)`, and `iter_current()` is the ROOT frame. The scoped
//! siblings take the [`ScopeTree`] as a PARAMETER rather than owning one: the
//! persistent declaration environment keys off the same [`ScopeId`]s, so exactly one tree exists per
//! session (`PersistentSession::scopes`). This table stores handle identities;
//! their owning machine resolves them when a program imports or evaluates a value.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use rpds::{HashTrieMapSync, HashTrieSetSync};
use tidepool_repr::{BindingName, SessionModule, SessionVarId, VarId};

use crate::prepared_program::{GroupInstanceId, NativeInstanceLease};
use crate::scope::{ScopeId, ScopeTree};

/// Identity of one immutable value-binding view captured for a child scope.
///
/// IDs are monotonic within a resident session and never reused. The ID is
/// presentation/provenance; `SessionVarId` remains the binding authority.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BindingTipId(pub u64);

/// Cache witness issued by the binding owner. A changed witness requires
/// recomputing scoped semantics; it is not itself a stale-admission verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingScopeWitness {
    inherited: Option<BindingTipId>,
    frames: Vec<(ScopeId, u64)>,
    dependency_revision: Option<u64>,
}

/// Selection and custody are local to a root or captured frame. Replacing
/// its revision discards validation. No snapshot or lease is retained.
struct ScopeRevision {
    number: u64,
    checked_after_removal: AtomicU64,
}

impl BindingScopeWitness {
    /// Revalidate an observation-dependency cache change against exact owner
    /// snapshots. Local binding frames and inherited names remain unchanged;
    /// both witnesses must actually track mutable observation dependencies.
    pub fn matches_revalidated_dependency_snapshot<
        E,
        S: std::borrow::Borrow<BindingScopeSnapshot>,
    >(
        &self,
        current: &Self,
        issued_scope: &BindingScopeSnapshot,
        observe_scope: impl FnOnce() -> Result<S, E>,
    ) -> Result<bool, E> {
        if self.inherited != current.inherited
            || self.frames != current.frames
            || !matches!(
                (self.dependency_revision, current.dependency_revision),
                (Some(_), Some(_))
            )
        {
            return Ok(false);
        }
        Ok(issued_scope == observe_scope()?.borrow())
    }
}

#[derive(Debug)]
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

/// Exact scoped binding and source-selection semantics for admission and
/// publication. Cache revisions do not participate in this proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingScopeSnapshot {
    inherited: Option<BindingTipId>,
    dependencies: Vec<SessionVarId>,
    observation_dependencies: Vec<(SessionVarId, Vec<SessionVarId>)>,
    selection: SourceSelectionView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("binding identity {id:?} already belongs to another immutable entry")]
pub struct BindingIdentityError {
    pub id: SessionVarId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingPromotionError {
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
    source_origins: HashMap<tidepool_repr::execution_schema::CachedHomeOwner, AuthoredSourceOrigin>,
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
pub struct PreparedWorldExecutionSelection {
    admitted: BindingScopeSnapshot,
    completed: BindingScopeSnapshot,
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

/// Borrowed projection of only names touched by this exact prepared commit.
/// Each selection is the actual post-removal visible owner, including lexical
/// fallback. Definition scope remains on the entry; target scope is separate.
pub struct PreparedPromotionProjection<'a> {
    table: &'a BindingTable,
    tree: &'a ScopeTree,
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
        self.prepared.names.visible_changes(self.table, self.tree)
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

    /// Exact post-commit scope facts for this prepared promotion. Newly added
    /// custody is frozen; only the target's own mutable observations are followed.
    pub fn into_scope_facts(
        self,
    ) -> Result<(BindingScopeWitness, BindingScopeSnapshot), BindingPromotionError> {
        let scope = self.target_scope();
        self.table
            .validate_source_domain_selection_in(self.tree, scope)?;
        let snapshot = self.table.build_scope_snapshot(
            self.tree,
            scope,
            &[],
            Some(&self.prepared.custody),
            self.prepared.selection.clone(),
        );
        Ok((self.witness, snapshot))
    }
}

pub struct PreparedSourceOwnerOrigin {
    scope: ScopeId,
    owner: tidepool_repr::execution_schema::CachedHomeOwner,
    selection: SourceSelectionView,
    baseline: BindingPreparationBaseline,
}

/// Exact observation preservation and declaration shadowing prepared before
/// durable admission. Dropping this token leaves all semantic state unchanged.
pub struct PreparedDeclarationBindingChanges {
    names: PreparedNameChanges,
    observations: Vec<SessionVarId>,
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
    tree: &'a ScopeTree,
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

    /// Freeze the exact source selection and observation graph only when
    /// the caller needs a complete post-commit scope.
    pub fn into_scope_facts(
        self,
    ) -> Result<(BindingScopeWitness, BindingScopeSnapshot), BindingPromotionError> {
        let snapshot = self.table.prepared_scope_snapshot_in(
            self.tree,
            self.target_scope(),
            self.origin,
            Some(self.changes),
        )?;
        Ok((self.witness, snapshot))
    }

    pub fn visible_changes(
        &self,
    ) -> impl Iterator<Item = (&'a BindingName, Option<&'a BindingEntry>)> + '_ {
        self.changes.names.visible_changes(self.table, self.tree)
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
    changes: PreparedDeclarationBindingChanges,
}

impl<'a> ReservedDeclaration<'a> {
    pub fn commit(self) -> &'a mut BindingTable {
        let table = self.table;
        if let Some(origin) = self.origin {
            table.source_selection.commit(origin);
            table.changed(self.changes.names.scope);
        }
        table.install_declaration_changes(self.changes);
        table
    }
}

struct PreparedNameChanges {
    scope: ScopeId,
    writes: Vec<(BindingName, SessionVarId)>,
    removals: Vec<BindingName>,
    removal_set: HashSet<BindingName>,
    hidden_additions: Vec<BindingName>,
    new_current: Option<HashMap<BindingName, SessionVarId>>,
    new_hidden: Option<HashSet<BindingName>>,
    projection: Option<HashTrieMapSync<BindingName, SessionVarId>>,
    changes: usize,
}

impl PreparedNameChanges {
    fn visible_changes<'a>(
        &'a self,
        table: &'a BindingTable,
        tree: &'a ScopeTree,
    ) -> impl Iterator<Item = (&'a BindingName, Option<&'a BindingEntry>)> + 'a {
        self.writes
            .iter()
            .filter(|(name, _)| !self.removal_set.contains(name))
            .map(|(name, id)| (name, table.live.get(id)))
            .chain(self.removals.iter().map(move |name| {
                let selected = if table.tips.contains_key(&self.scope) {
                    None
                } else {
                    table.resolve_frame_name_in(tree, self.scope, name, false)
                };
                (name, selected)
            }))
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
    authored:
        HashTrieMapSync<tidepool_repr::execution_schema::CachedHomeOwner, AuthoredSourceOrigin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AuthoredSourceOrigin {
    domain: crate::prepared_program::SourceInstanceDomain,
    support: Option<Arc<FrozenDeclarationBindingSupport>>,
}

/// Immutable runtime dependency meaning issued with one authored declaration.
/// IDs are physical binding identities; there are no lease or resource links.
#[derive(Debug, PartialEq, Eq)]
struct FrozenDeclarationBindingSupport {
    roots: HashTrieSetSync<SessionVarId>,
    retained: HashTrieSetSync<SessionVarId>,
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

enum SourceSelectionSeed<'a> {
    Fork,
    WorldContinuation(&'a SourceSelectionView),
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

#[derive(Debug)]
struct SourceAdmissionOwner {
    table: Arc<()>,
    scope: ScopeId,
}

/// One install's exact changes to lexical selection and physical custody.
/// It cannot be cloned; failed-turn cleanup applies this delta at most once.
#[derive(Debug)]
pub struct SourceScopeAdmission {
    owner: SourceAdmissionOwner,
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

    /// Project this exact registration over its checked pre-install snapshot.
    /// Registration adds native selections but never changes binding roots or
    /// observation edges. The owning checkout keeps the input snapshot current
    /// until this receipt is issued and consumed by its native installer.
    pub fn scope_snapshot_after_registration(
        &self,
        scope: ScopeId,
        mut before: BindingScopeSnapshot,
    ) -> BindingScopeSnapshot {
        assert_eq!(self.owner.scope, scope, "source registration scope");
        assert!(
            !self.rolled_back.load(std::sync::atomic::Ordering::Relaxed),
            "source registration remains installed"
        );
        for (domain, key) in &self.selected {
            before.selection.add(*domain, key.clone());
        }
        before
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

pub struct ScopeDrain {
    pub bindings: Vec<BindingEntry>,
    pub source_instances: Vec<NativeInstanceLease>,
}

#[derive(Debug)]
struct BindingTip {
    id: BindingTipId,
    visible: HashTrieMapSync<BindingName, SessionVarId>,
    /// Frozen exact ancestor values, including shadowed generations needed by
    /// inherited declaration code. Leasing them keeps observations alive if
    /// their original owner later stops naming them.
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

impl SourceMembership {
    fn from_keys(keys: HashTrieSetSync<SourceLeaseKey>) -> Self {
        Self {
            keys,
            ordered: Arc::default(),
        }
    }

    fn ordered(&self) -> SourceLeaseKeys {
        self.ordered
            .get_or_init(|| {
                let mut keys: Vec<_> = self.keys.iter().cloned().collect();
                keys.sort_unstable();
                SourceLeaseKeys(keys.into())
            })
            .clone()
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

/// Mutation-owned exact capture projection. Immutable inherited/promoted
/// memberships are closed; only own mutable observations require refresh.
struct CapturableMembership {
    retained: HashTrieSetSync<SessionVarId>,
    source_instances: SourceMembership,
    /// Mutable observation closure outside the scope's own binding set.
    /// Frozen inherited/promoted membership is maintained independently.
    dependency_ids: HashSet<SessionVarId>,
    dependency_revision: u64,
    dependencies_dirty: bool,
    // Nonzero epochs prove that every mutation since the latest capture only
    // added exact membership. A removal or retracting graph refresh breaks it.
    append_epoch: u64,
    added_bindings: HashSet<SessionVarId>,
    added_sources: HashSet<SourceLeaseKey>,
}

struct CaptureMembership {
    retained: HashTrieSetSync<SessionVarId>,
    source_instances: SourceMembership,
    append_epoch: Option<u64>,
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
    /// The scope frame this binding was born in — [`ScopeId::ROOT`] for every
    /// flat-session bind. Set by [`BindingTable::bind_in`] from its `scope`
    /// argument (a literal's value here is overwritten at bind time, so a
    /// construction site cannot desync the entry from its frame), and read by
    /// [`BindingTable::drain_scope`] to find exactly the entries a retiring
    /// scope owns.
    pub scope: ScopeId,
}

/// The `name → (SessionVarId, PreparedHandle, SessionModule)` bridge (domain §4).
///
/// `current` maps a name to its newest binding's id (shadowing: latest-wins);
/// `live` retains EVERY still-rooted binding, including shadowed older ones, so
/// fragments compiled against an old gen keep resolving. Scope retirement and
/// alias collection return unreferenced entries to the session
/// owner, which releases their root registrations.
///
/// `current` is keyed by [`ScopeId`] FIRST: one shadowing frame per scope, so
/// two sibling scopes can each bind `helper` without either seeing the other
/// and without the parent gaining the name. `live` is deliberately NOT keyed
/// by scope — a `SessionVarId` is globally unique, and an already-compiled
/// fragment resolves by id regardless of which frame minted it.
pub struct BindingTable {
    preparation_owner: Arc<()>,
    /// Shadowing layer, one frame per scope: scope → (name → newest gen's id).
    /// A scope with no bindings has no frame (absent, not empty).
    current: HashMap<ScopeId, HashMap<BindingName, SessionVarId>>,
    /// The exact name projection this frame passes to a new child. Seeded
    /// frames start at their inherited root; mutation changes only trie paths.
    /// Own aliases stay in `current` but suppress the captured name.
    capturable_names: HashMap<ScopeId, HashTrieMapSync<BindingName, SessionVarId>>,
    capturable_membership: HashMap<ScopeId, CapturableMembership>,
    /// Append-only-by-id store of every live binding (old gens retained),
    /// flat and globally keyed across every scope.
    live: HashMap<SessionVarId, BindingEntry>,
    owned: HashMap<ScopeId, HashSet<SessionVarId>>,
    modules: HashMap<SessionModule, usize>,
    revision: u64,
    scope_revisions: HashMap<ScopeId, ScopeRevision>,
    last_source_removal: u64,
    /// Immutable, flattened inherited view captured when a scope is minted.
    tips: HashMap<ScopeId, BindingTip>,
    capture_history: HashMap<ScopeId, CaptureLeaseHistory>,
    /// Names deliberately hidden by this scope's persistent declaration environment.
    hidden: HashMap<ScopeId, HashSet<BindingName>>,
    /// Binding tips and prepared work retaining each value identity.
    leases: HashMap<SessionVarId, usize>,
    /// Entries whose owning scope retired while another owner still leased
    /// them. They leave `live` when the final lease is released.
    retired_owners: HashSet<SessionVarId>,
    next_tip: u64,
    observations: HashMap<SessionVarId, ObservationBinding>,
    observation_owners: HashMap<ScopeId, usize>,
    dependency_revision: u64,
    scope_local_aliases: HashSet<SessionVarId>,
    /// Exact private owners and their dependency closure retained by a
    /// public scope after promotion. The original ids, interfaces and roots
    /// remain in `live`; retiring the private scope cannot evict them.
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
    use tidepool_repr::execution_schema::{CachedHomeOwner, ModuleVersion, ValueId};

    fn domain(slot: u64) -> SourceInstanceDomain {
        SourceInstanceDomain::in_view(BindingTipId(1), slot)
    }

    fn key(raw: u32) -> SourceLeaseKey {
        SourceLeaseKey {
            instance: GroupInstanceId::for_test(raw),
            value: ValueId(0),
        }
    }

    fn owner(raw: u8) -> CachedHomeOwner {
        CachedHomeOwner {
            unit: "unit".into(),
            module: "Source".into(),
            module_version: ModuleVersion([raw; 32]),
            skinny_iface_sha256: [raw; 32],
            product_sha256: [raw; 32],
        }
    }

    fn view(
        current: SourceInstanceDomain,
        selected: &[(SourceInstanceDomain, &[SourceLeaseKey])],
        authored: &[(SourceInstanceDomain, CachedHomeOwner, SourceInstanceDomain)],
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
        let mut tree = ScopeTree::new();
        let public = tree.mint_isolated();
        let private = tree.mint_isolated();
        let mut table = BindingTable::new();
        let admitted = table.scope_snapshot(&tree, public).unwrap();
        table
            .seed_world_execution_scope(&tree, public, private, &admitted)
            .unwrap();
        let completed = table.scope_snapshot(&tree, private).unwrap();
        let delta = table
            .prepare_world_execution_selection_delta(&tree, private, &completed)
            .unwrap();

        let mut origin = table
            .prepare_source_owner_origin_in(&tree, public, owner(1))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                public,
                &mut origin,
                &[],
                &[],
                &[],
            )
            .unwrap();
        table
            .reserve_declaration(&tree, Some(origin), changes)
            .unwrap()
            .commit();
        let latest = table.scope_snapshot(&tree, public).unwrap();
        assert_ne!(latest.selection, admitted.selection);

        let plan = table
            .prepare_exact_publication_in(&tree, private, public, &[], &[])
            .unwrap();
        let prepared = table
            .prepare_world_execution_selection(&tree, private, public, &delta, plan)
            .unwrap();
        table.reserve_promotion(&tree, prepared).unwrap().commit();
        let published = table.scope_snapshot(&tree, public).unwrap();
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
        let mut tree = ScopeTree::new();
        let source = tree.mint_isolated();
        let public = tree.mint_isolated();
        let mut table = BindingTable::new();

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
        assert_eq!(
            table.resolve_in(&tree, public, "answer").unwrap().id,
            private_id
        );
        assert_eq!(table.lease_count(private_id), 1);
        table
            .promote_exact_bindings_in(source, public, &[private_id])
            .expect("same exact promotion is idempotent");
        assert_eq!(table.lease_count(private_id), 1);
        assert!(table.drain_scope(source).is_empty());
        assert_eq!(
            table.resolve_in(&tree, public, "answer").unwrap().id,
            private_id
        );
        assert!(table
            .scope_reachable_modules(&tree, public)
            .any(|module| module == SessionModule::val(Generation(3))));
        let released = table.drain_scope(public);
        assert_eq!(released.len(), 2);
        assert!(released.iter().any(|entry| entry.id == old_id));
        assert!(released.iter().any(|entry| entry.id == private_id));
    }

    #[test]
    fn promoted_alias_retains_source_dependency_and_invalid_batch_changes_nothing() {
        let mut tree = ScopeTree::new();
        let source = tree.mint_isolated();
        let public = tree.mint_isolated();
        let mut table = BindingTable::new();

        let root = entry("root", 4);
        let root_id = root.id;
        table
            .bind_in(source, root)
            .expect("fresh immutable binding");
        let mut alias = entry("alias", 5);
        alias.value.handle = table.get(root_id).unwrap().value.handle;
        let alias_id = alias.id;
        table
            .bind_alias_in(source, alias, root_id)
            .expect("same-scope alias binds");
        let missing = SessionVarId::from_extract(99);
        assert_eq!(
            table.promote_exact_bindings_in(source, public, &[alias_id, missing]),
            Err(BindingPromotionError::MissingOrForeignBinding)
        );
        assert_eq!(table.lease_count(alias_id), 0);
        assert_eq!(table.lease_count(root_id), 0);
        assert!(table.resolve_in(&tree, public, "alias").is_none());

        table
            .promote_exact_bindings_in(source, public, &[alias_id])
            .expect("alias publishes with dependency closure");
        assert_eq!(table.lease_count(alias_id), 1);
        assert_eq!(table.lease_count(root_id), 1);
        assert!(table.drain_scope(source).is_empty());
        assert_eq!(
            table.resolve_in(&tree, public, "alias").unwrap().id,
            alias_id
        );
        let reachable: Vec<_> = table.scope_reachable_modules(&tree, public).collect();
        assert!(reachable.contains(&SessionModule::val(Generation(4))));
        assert!(reachable.contains(&SessionModule::val(Generation(5))));
        let released = table.drain_scope(public);
        assert_eq!(released.len(), 2);
        assert!(table.is_empty());
    }

    #[test]
    fn exact_retained_import_uses_frozen_scope_not_global_newest() {
        let mut tree = ScopeTree::new();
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

        let captured = tree.mint_child(ScopeId::ROOT).expect("live root");
        table.seed_scope(&tree, ScopeId::ROOT, captured);

        let later = entry("later", 7);
        let later_identity = later.value.identity.clone();
        table
            .bind_in(ScopeId::ROOT, later)
            .expect("fresh immutable binding");
        let descendant = tree.mint_child(captured).expect("captured scope lives");
        table.seed_scope(&tree, captured, descendant);
        let sibling = tree.mint_isolated();

        let newer = entry("answer", 5);
        let newer_identity = newer.value.identity.clone();
        table
            .bind_in(sibling, newer)
            .expect("fresh immutable binding");

        assert_eq!(
            table
                .resolve_exact_prepared_in(&tree, captured, &first_identity, 4)
                .map(|entry| entry.id),
            Some(first_id)
        );
        assert!(table
            .resolve_exact_prepared_in(&tree, captured, &newer_identity, 5)
            .is_none());
        assert!(table
            .resolve_exact_prepared_in(&tree, captured, &later_identity, 7)
            .is_none());
        assert_eq!(
            table
                .resolve_exact_prepared_in(&tree, descendant, &first_identity, 4)
                .map(|entry| entry.id),
            Some(first_id)
        );
        assert!(table
            .resolve_exact_prepared_in(&tree, descendant, &later_identity, 7)
            .is_none());
        assert!(table
            .resolve_exact_prepared_in(&tree, sibling, &first_identity, 4)
            .is_none());

        assert!(table.lease_count(first_id) >= 1);
        assert!(table
            .resolve_exact_prepared_in(&tree, descendant, &first_identity, 4)
            .is_some());
        assert!(table.drain_scope(descendant).is_empty());
        assert!(table.drain_scope(captured).is_empty());
        assert!(table.collect_observations().is_empty());
    }
}

struct ObservationBinding {
    owner: ScopeId,
    dependencies: Vec<SessionVarId>,
}

impl Default for BindingTable {
    fn default() -> Self {
        Self {
            preparation_owner: Arc::new(()),
            current: HashMap::new(),
            capturable_names: HashMap::new(),
            capturable_membership: HashMap::new(),
            live: HashMap::new(),
            owned: HashMap::new(),
            modules: HashMap::new(),
            revision: 1,
            scope_revisions: HashMap::new(),
            last_source_removal: 1,
            tips: HashMap::new(),
            capture_history: HashMap::new(),
            hidden: HashMap::new(),
            leases: HashMap::new(),
            retired_owners: HashSet::new(),
            next_tip: 1,
            observations: HashMap::new(),
            observation_owners: HashMap::new(),
            dependency_revision: 1,
            scope_local_aliases: HashSet::new(),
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
        scope: ScopeId,
        origin: Option<&PreparedSourceOwnerOrigin>,
        changes: Option<&PreparedDeclarationBindingChanges>,
    ) -> Result<(), BindingPromotionError> {
        if origin.is_some_and(|origin| {
            origin.scope != scope || !self.matches_preparation(&origin.baseline)
        }) || changes.is_some_and(|changes| {
            changes.names.scope != scope || !self.matches_preparation(&changes.baseline)
        }) {
            return Err(BindingPromotionError::StaleOrForeignDeclarationPreparation);
        }
        match (
            origin.and_then(PreparedSourceOwnerOrigin::binding_support),
            changes.and_then(|changes| changes.support.as_ref()),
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
        let advances = changes
            .observations
            .len()
            .checked_add(usize::from(origin.is_some()))
            .and_then(|n| n.checked_add(usize::from(changes.custody.is_some())))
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
        tree: &'a ScopeTree,
        origin: Option<PreparedSourceOwnerOrigin>,
        changes: PreparedDeclarationBindingChanges,
    ) -> Result<ReservedDeclaration<'a>, BindingPromotionError> {
        let scope = changes.names.scope;
        self.validate_declaration_preparation(scope, origin.as_ref(), Some(&changes))?;
        if !tree.is_live(scope) {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        self.declaration_revision(origin.as_ref(), &changes)?;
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
            changes,
        })
    }

    /// Predict the exact origin → observation removals → name changes commit.
    /// Only the prepared observations, touched names, and lookup chain are read.
    pub fn prepared_declaration_projection<'a>(
        &'a self,
        tree: &'a ScopeTree,
        origin: Option<&'a PreparedSourceOwnerOrigin>,
        changes: &'a PreparedDeclarationBindingChanges,
    ) -> Result<PreparedDeclarationProjection<'a>, BindingPromotionError> {
        let scope = changes.names.scope;
        self.validate_declaration_preparation(scope, origin, Some(changes))?;
        let final_revision = self.declaration_revision(origin, changes)?;
        let mut witness = self
            .scope_witness(tree, scope)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        let mut removed_by_owner: HashMap<ScopeId, (usize, u64)> = HashMap::new();
        let mut revision = self.revision + u64::from(origin.is_some());
        let origin_revision = revision;
        revision += u64::from(changes.custody.is_some());
        let custody_revision = revision;
        for id in &changes.observations {
            let observation = self
                .observations
                .get(id)
                .ok_or(BindingPromotionError::StaleOrForeignDeclarationPreparation)?;
            revision += 1; // Bounded by the checked complete commit above.
            let removed = removed_by_owner.entry(observation.owner).or_default();
            removed.0 += 1;
            removed.1 = revision;
        }
        let mut has_observers = false;
        for (owner, owner_revision) in &mut witness.frames {
            let removed = removed_by_owner.get(owner).copied().unwrap_or_default();
            let remaining = self
                .observation_owners
                .get(owner)
                .copied()
                .unwrap_or(0)
                .checked_sub(removed.0)
                .ok_or(BindingPromotionError::StaleOrForeignDeclarationPreparation)?;
            has_observers |= remaining != 0;
            if origin.is_some() && *owner == scope {
                *owner_revision = origin_revision;
            }
            if changes.custody.is_some() && *owner == scope {
                *owner_revision = custody_revision;
            }
            if removed.0 != 0 {
                *owner_revision = if self.has_revision_scope(*owner)
                    || ((origin.is_some() || changes.custody.is_some()) && *owner == scope)
                {
                    removed.1
                } else {
                    0
                };
            }
            if *owner == scope && changes.names.changes != 0 {
                *owner_revision = if self.has_revision_scope(scope)
                    || origin.is_some()
                    || changes.custody.is_some()
                {
                    final_revision
                } else {
                    0
                };
            }
        }
        witness.dependency_revision = has_observers.then_some(if changes.observations.is_empty() {
            self.dependency_revision
        } else {
            revision
        });
        Ok(PreparedDeclarationProjection {
            table: self,
            tree,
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
    pub fn scope_witness(&self, tree: &ScopeTree, scope: ScopeId) -> Option<BindingScopeWitness> {
        if !tree.is_live(scope) || self.mutation_revision().is_none() {
            return None;
        }
        let inherited = self.tip_id(scope);
        let owners = if inherited.is_some() {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        Some(BindingScopeWitness {
            inherited,
            dependency_revision: owners
                .iter()
                .any(|owner| self.observation_owners.contains_key(owner))
                .then_some(self.dependency_revision),
            frames: owners
                .into_iter()
                .map(|owner| {
                    (
                        owner,
                        self.scope_revisions
                            .get(&owner)
                            .map_or(0, |slot| slot.number),
                    )
                })
                .collect(),
        })
    }

    pub fn prepared_promotion_projection<'a>(
        &'a self,
        tree: &'a ScopeTree,
        prepared: &'a PreparedBindingPromotion,
    ) -> Result<PreparedPromotionProjection<'a>, BindingPromotionError> {
        let scope = prepared.plan.target;
        let revision = self.promotion_revision(prepared)?;
        if !tree.is_live(prepared.plan.source) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        let mut witness = self
            .scope_witness(tree, scope)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        let (_, target_revision) = witness
            .frames
            .iter_mut()
            .find(|(owner, _)| *owner == scope)
            .ok_or(BindingPromotionError::UnverifiableSourceSelection)?;
        *target_revision = revision;
        Ok(PreparedPromotionProjection {
            table: self,
            tree,
            prepared,
            witness,
        })
    }

    /// Recompute the relevant observation closure and retain exact source
    /// domain choices. Unrelated observation mutations invalidate caches but
    /// cannot change this immutable semantic snapshot.
    pub fn scope_snapshot(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Result<BindingScopeSnapshot, BindingPromotionError> {
        self.prepared_scope_snapshot_in(tree, scope, None, None)
    }

    /// Semantic view used to prepare the durable prefix without publishing the
    /// staged declaration's names, observations, or source origin.
    fn prepared_scope_snapshot_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
        origin: Option<&PreparedSourceOwnerOrigin>,
        changes: Option<&PreparedDeclarationBindingChanges>,
    ) -> Result<BindingScopeSnapshot, BindingPromotionError> {
        self.validate_declaration_preparation(scope, origin, changes)?;
        // The existing selection owner validates every selected lease and
        // authored domain before its metadata can authorize publication.
        self.validate_source_domain_selection_in(tree, scope)?;
        let selection = origin.map(|p| p.selection.clone()).unwrap_or_else(|| {
            self.source_selection
                .get(&scope)
                .cloned()
                .unwrap_or_else(|| SourceSelectionView::for_scope(scope))
        });
        Ok(self.build_scope_snapshot(
            tree,
            scope,
            changes
                .map(|p| p.observations.as_slice())
                .unwrap_or_default(),
            changes.and_then(|p| p.custody.as_ref()),
            selection,
        ))
    }

    fn build_scope_snapshot(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
        excluded: &[SessionVarId],
        custody: Option<&PreparedBindingCustody>,
        selection: SourceSelectionView,
    ) -> BindingScopeSnapshot {
        let owners = if self.tips.contains_key(&scope) {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        let own = owners
            .iter()
            .flat_map(|owner| self.owned.get(owner).into_iter().flat_map(HashSet::iter))
            .copied();
        let retained = self.dependency_closure_excluding(own, excluded);
        let mut dependencies: Vec<_> = retained
            .iter()
            .copied()
            .chain(
                self.tips
                    .get(&scope)
                    .into_iter()
                    .flat_map(|tip| tip.visible.values().chain(tip.retained.iter()))
                    .copied(),
            )
            .chain(
                owners
                    .iter()
                    .flat_map(|owner| self.promoted.get(owner).into_iter().flat_map(HashSet::iter))
                    .copied(),
            )
            .chain(
                custody
                    .into_iter()
                    .flat_map(|custody| custody.added.iter().copied()),
            )
            .collect();
        dependencies.sort_by_key(|id| id.raw());
        dependencies.dedup();
        // Own mutable observations can transitively reference foreign
        // observations. Retain the exact edges as well as the root union:
        // a changed per-write closure can hide inside an unchanged union.
        // Inherited/promoted custody is already frozen and does not follow
        // later edits to the original observation graph.
        let mut observation_dependencies: Vec<_> = retained
            .into_iter()
            .filter(|id| !excluded.contains(id))
            .filter_map(|id| {
                self.observations.get(&id).map(|observation| {
                    let mut edges = observation.dependencies.clone();
                    edges.sort_by_key(|id| id.raw());
                    edges.dedup();
                    (id, edges)
                })
            })
            .collect();
        observation_dependencies.sort_by_key(|(id, _)| id.raw());
        BindingScopeSnapshot {
            inherited: self.tip_id(scope),
            dependencies,
            observation_dependencies,
            selection,
        }
    }

    /// Bind and issue facts from the resulting graph under one exclusive owner.
    /// All fallible selection, identity and counter checks precede the mutation.
    pub fn bind_in_with_scope_snapshot(
        &mut self,
        tree: &ScopeTree,
        scope: ScopeId,
        entry: BindingEntry,
    ) -> Result<(SessionVarId, Arc<BindingScopeSnapshot>), BindingScopeMutationError> {
        self.validate_bind_in(scope, &entry)?;
        self.validate_source_domain_selection_in(tree, scope)?;
        // A fresh HOST bind may be immediately rolled back in this checkout.
        // This local budget is not a reservation for arbitrary future disposal.
        self.validate_capture_capacity(if self.live.contains_key(&entry.id) {
            0
        } else {
            2
        })?;
        let selection = self
            .source_selection
            .get(&scope)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(scope));
        let id = self.bind_in(scope, entry)?;
        Ok((
            id,
            Arc::new(self.build_scope_snapshot(tree, scope, &[], None, selection)),
        ))
    }

    /// Retire the exact owner and return both its actual cleanup entry and the
    /// resulting facts. Leased roots and transitive observation edges are read
    /// from the committed graph, rather than approximated by deleting an ID.
    pub fn retire_owner_with_scope_snapshot(
        &mut self,
        tree: &ScopeTree,
        scope: ScopeId,
        id: SessionVarId,
    ) -> Result<(Option<BindingEntry>, Arc<BindingScopeSnapshot>), BindingPromotionError> {
        let entry = self
            .live
            .get(&id)
            .filter(|entry| entry.scope == scope)
            .ok_or(BindingPromotionError::MissingOrForeignBinding)?;
        self.validate_source_domain_selection_in(tree, scope)?;
        let leased = self.leases.get(&id).copied().unwrap_or(0) > 0;
        let advances = if leased {
            usize::from(
                !self.retired_owners.contains(&id)
                    || self
                        .current
                        .get(&scope)
                        .and_then(|frame| frame.get(&entry.name))
                        == Some(&id),
            )
        } else {
            1 + usize::from(self.observations.contains_key(&id))
        };
        self.revision_after(advances)
            .ok_or(BindingPromotionError::MutationWitnessExhausted {
                revision: self.revision,
                advances,
            })?;
        let selection = self
            .source_selection
            .get(&scope)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(scope));
        let retired = self.retire_owner(id);
        Ok((
            retired,
            Arc::new(self.build_scope_snapshot(tree, scope, &[], None, selection)),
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
        self.revision = self.revision_after(advances).unwrap_or(0);
        if self.has_revision_scope(scope) {
            let revision = ScopeRevision {
                number: self.revision,
                checked_after_removal: AtomicU64::new(0),
            };
            if let Some(slot) = self.scope_revisions.get_mut(&scope) {
                *slot = revision;
            } else {
                self.scope_revisions.insert(scope, revision);
            }
        } else {
            self.scope_revisions.remove(&scope);
        }
    }

    fn has_revision_scope(&self, scope: ScopeId) -> bool {
        self.current.contains_key(&scope)
            || self.tips.contains_key(&scope)
            || self.owned.contains_key(&scope)
            || self.source_owned.contains_key(&scope)
            || self.promoted.contains_key(&scope)
            || self.promoted_source_instances.contains_key(&scope)
            || self.source_selection.contains_key(&scope)
    }

    fn membership_mut(&mut self, scope: ScopeId) -> &mut CapturableMembership {
        self.capturable_membership.entry(scope).or_insert_with(|| {
            let tip = self.tips.get(&scope);
            CapturableMembership {
                retained: tip.map(|tip| tip.retained.clone()).unwrap_or_default(),
                source_instances: tip
                    .map(|tip| SourceMembership::from_keys(tip.source_instances.clone()))
                    .unwrap_or_default(),
                dependency_ids: HashSet::new(),
                dependency_revision: self.dependency_revision,
                dependencies_dirty: false,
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
        let observations = self.observation_owners.contains_key(&scope);
        if let Some(projected) = self.capturable_membership.get_mut(&scope) {
            projected.break_append_proof();
            if observations {
                projected.dependencies_dirty = true;
            }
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

    fn membership_dependencies_current(
        &self,
        scope: ScopeId,
        projected: &CapturableMembership,
    ) -> bool {
        !projected.dependencies_dirty
            && (!self.observation_owners.contains_key(&scope)
                || (self.dependency_revision != 0
                    && projected.dependency_revision == self.dependency_revision))
    }

    fn capture_membership(&mut self, tree: &ScopeTree, scope: ScopeId) -> CaptureMembership {
        if !tree.is_live(scope) {
            return CaptureMembership {
                retained: HashTrieSetSync::new_sync(),
                source_instances: SourceMembership::default(),
                append_epoch: None,
                added_bindings: HashSet::new(),
                added_sources: HashSet::new(),
            };
        }
        if !self.has_local_membership(tree, scope) {
            // Unseeded legacy scopes observe mutable ancestors. Their full
            // current closure remains the existing conservative fallback.
            return CaptureMembership {
                retained: self
                    .scope_dependency_ids_slow(tree, scope)
                    .into_iter()
                    .collect(),
                source_instances: self.source_membership_in(tree, scope),
                append_epoch: None,
                added_bindings: HashSet::new(),
                added_sources: HashSet::new(),
            };
        }
        self.membership_mut(scope);
        if !self.membership_dependencies_current(scope, &self.capturable_membership[&scope]) {
            // Validate the complete mutable owner graph, including cycles and
            // foreign observation edits. Own bindings already have mutation-
            // maintained trie paths; only foreign dependency membership needs
            // reconciliation with the previous graph closure.
            let own = self.owned.get(&scope);
            let mut dependency_ids =
                self.dependency_closure(own.into_iter().flat_map(HashSet::iter).copied());
            dependency_ids.retain(|id| !own.is_some_and(|ids| ids.contains(id)));
            let tip = self.tips.get(&scope);
            let promoted = self.promoted.get(&scope);
            let revision = self.dependency_revision;
            let projected = self
                .capturable_membership
                .get_mut(&scope)
                .expect("membership exists");
            // A removed mutable edge cannot retract separately frozen custody.
            let removed = projected
                .dependency_ids
                .iter()
                .filter(|id| {
                    !dependency_ids.contains(id)
                        && !own.is_some_and(|ids| ids.contains(id))
                        && !tip.is_some_and(|tip| tip.retained.contains(id))
                        && !promoted.is_some_and(|ids| ids.contains(id))
                })
                .copied()
                .collect::<Vec<_>>();
            if !removed.is_empty() {
                projected.break_append_proof();
                for id in removed {
                    projected.retained.remove_mut(&id);
                }
            }
            for id in dependency_ids
                .difference(&projected.dependency_ids)
                .copied()
            {
                if !projected.retained.contains(&id) {
                    projected.retained.insert_mut(id);
                    projected.added_bindings.insert(id);
                }
            }
            projected.dependency_ids = dependency_ids;
            projected.dependency_revision = revision;
            projected.dependencies_dirty = false;
        }
        let projected = self
            .capturable_membership
            .get_mut(&scope)
            .expect("membership exists");
        CaptureMembership {
            retained: projected.retained.clone(),
            source_instances: projected.source_instances.clone(),
            append_epoch: (projected.append_epoch != 0).then_some(projected.append_epoch),
            added_bindings: std::mem::take(&mut projected.added_bindings),
            added_sources: std::mem::take(&mut projected.added_sources),
        }
    }

    /// Project one mutated local name over its immutable inherited winner.
    /// A current alias masks that inherited winner even though children do
    /// not inherit the alias itself. Explicit hiding masks both namespaces.
    fn refresh_capturable_name(&mut self, scope: ScopeId, name: &BindingName) {
        let current = self.current.get(&scope).and_then(|frame| frame.get(name));
        let selected = if let Some(id) = current {
            (!self.scope_local_aliases.contains(id) && self.live.contains_key(id)).then_some(*id)
        } else if self
            .hidden
            .get(&scope)
            .is_some_and(|hidden| hidden.contains(name))
        {
            None
        } else {
            self.tips
                .get(&scope)
                .and_then(|tip| tip.visible.get(name))
                .copied()
                .filter(|id| self.live.contains_key(id))
        };
        match selected {
            Some(id) => {
                let projected = self.capturable_names.entry(scope).or_default();
                if projected.get(name) != Some(&id) {
                    projected.insert_mut(name.clone(), id);
                }
            }
            None => {
                if let Some(projected) = self.capturable_names.get_mut(&scope) {
                    if projected.contains_key(name) {
                        projected.remove_mut(name);
                    }
                    if projected.is_empty() && !self.tips.contains_key(&scope) {
                        self.capturable_names.remove(&scope);
                    }
                }
            }
        }
    }

    fn remove_entry(&mut self, id: SessionVarId) -> Option<BindingEntry> {
        let entry = self.live.remove(&id)?;
        self.remove_observation(id);
        if let Some(owned) = self.owned.get_mut(&entry.scope) {
            owned.remove(&id);
            if owned.is_empty() {
                self.owned.remove(&entry.scope);
            }
        }
        self.remove_capturable_binding(entry.scope, id);
        let count = self
            .modules
            .get_mut(&entry.module)
            .expect("live module is indexed");
        *count -= 1;
        if *count == 0 {
            self.modules.remove(&entry.module);
        }
        self.refresh_capturable_name(entry.scope, &entry.name);
        self.changed(entry.scope);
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
    ) -> Result<(), BindingIdentityError> {
        if let Some(existing) = self.live.get(&entry.id) {
            if existing.scope != scope
                || existing.name != entry.name
                || existing.module != entry.module
                || existing.value.handle != entry.value.handle
                || existing.value.identity != entry.value.identity
                || existing.type_display != entry.type_display
                || existing.defining_expr != entry.defining_expr
            {
                return Err(BindingIdentityError { id: entry.id });
            }
        }
        Ok(())
    }

    fn insert_observation(&mut self, id: SessionVarId, observation: ObservationBinding) {
        self.remove_observation(id);
        let scope = observation.owner;
        *self.observation_owners.entry(scope).or_default() += 1;
        self.observations.insert(id, observation);
        self.membership_mut(scope).dependencies_dirty = true;
        self.changed(scope);
        self.dependency_revision = self.revision;
    }

    fn remove_observation(&mut self, id: SessionVarId) -> Option<ObservationBinding> {
        let observation = self.observations.remove(&id)?;
        if let Some(projected) = self.capturable_membership.get_mut(&observation.owner) {
            projected.dependencies_dirty = true;
        }
        let count = self
            .observation_owners
            .get_mut(&observation.owner)
            .expect("observation owner is indexed");
        *count -= 1;
        if *count == 0 {
            self.observation_owners.remove(&observation.owner);
        }
        self.changed(observation.owner);
        self.dependency_revision = self.revision;
        Some(observation)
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

    /// Explicit persistent code captures its referenced observations under the
    /// ordinary binding lifetime, including their compiled slot dependencies.
    pub fn preserve_observations(&mut self, referenced: &[VarId]) {
        let mut pending: Vec<_> = referenced
            .iter()
            .copied()
            .map(SessionVarId::from_var)
            .collect();
        while let Some(id) = pending.pop() {
            if let Some(observation) = self.remove_observation(id) {
                pending.extend(observation.dependencies);
            }
        }
    }

    /// Collect alias roots after accounting for dependent aliases and immutable fork views.
    pub fn collect_observations(&mut self) -> Vec<BindingEntry> {
        let stale = self
            .observations
            .keys()
            .filter(|id| !self.live.contains_key(id))
            .copied()
            .collect::<Vec<_>>();
        for id in stale {
            self.remove_observation(id);
        }
        let mut pending: Vec<_> = self
            .observations
            .iter()
            .filter(|(id, _)| {
                self.leases.get(id).copied().unwrap_or(0) > 0
                    || self.live.get(id).is_some_and(|entry| {
                        self.current
                            .get(&entry.scope)
                            .and_then(|frame| frame.get(&entry.name))
                            == Some(id)
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        let mut retained = HashSet::new();
        while let Some(id) = pending.pop() {
            if retained.insert(id) {
                if let Some(observation) = self.observations.get(&id) {
                    pending.extend(observation.dependencies.iter().copied());
                }
            }
        }
        let expired: Vec<_> = self
            .observations
            .keys()
            .filter(|id| !retained.contains(id))
            .copied()
            .collect();
        let mut released = Vec::new();
        for id in expired {
            self.remove_observation(id);
            if let Some(entry) = self.remove_live(id) {
                released.push(entry);
            }
        }
        released
    }

    /// Create an empty binding table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Admit the one machine root for a newly materialized source binder.
    /// A second lexical installation has a different GroupInstanceId even if
    /// its immutable code key and source binder are identical.
    pub fn register_source_instance_in(
        &mut self,
        tree: &ScopeTree,
        scope: ScopeId,
        token: NativeInstanceLease,
    ) -> Result<SourceLeaseKey, NativeInstanceLease> {
        let domain = self
            .source_selection
            .get(&scope)
            .map(|view| view.current)
            .unwrap_or_else(|| crate::prepared_program::SourceInstanceDomain::for_scope(scope));
        self.register_source_instance_in_domain(tree, scope, domain, token)
    }

    fn register_source_instance_in_domain(
        &mut self,
        tree: &ScopeTree,
        scope: ScopeId,
        domain: crate::prepared_program::SourceInstanceDomain,
        token: NativeInstanceLease,
    ) -> Result<SourceLeaseKey, NativeInstanceLease> {
        if !tree.is_live(scope) {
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
    pub fn register_source_instances_in_domains(
        &mut self,
        tree: &ScopeTree,
        scope: ScopeId,
        tokens: Vec<crate::prepared_program::NativeInstanceAttachment>,
        machine: &crate::prepared_program::PreparedMachine<'_>,
    ) -> Result<SourceScopeAdmission, Vec<crate::prepared_program::NativeInstanceAttachment>> {
        if !tree.is_live(scope) {
            return Err(tokens);
        }
        let empty = SourceSelectionView::for_scope(scope);
        let view = self.source_selection.get(&scope).unwrap_or(&empty);
        let mut physical = HashMap::<SourceLeaseKey, &NativeInstanceLease>::new();
        let mut entries = Vec::new();
        for (domain, record) in view.domains.iter() {
            for key in record.selected.iter() {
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
                if !self.validate_native_slot_permit(tree, scope, permit) {
                    return Err(tokens);
                }
                if !self.source_instances.contains_key(&key) && !installs.insert(key.clone()) {
                    return Err(tokens);
                }
            } else if let Some(anchor) = attachment.anchor() {
                let anchor_key = SourceLeaseKey::of(anchor);
                let selected = view
                    .domains
                    .get(&domain)
                    .is_some_and(|record| record.selected.contains(&anchor_key));
                if !selected
                    || self.source_instances.get(&anchor_key).is_none_or(|anchor| {
                        !same_source_lease(
                            &anchor.token,
                            attachment.anchor().expect("anchor branch"),
                        )
                    })
                {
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
        let mut admission = SourceScopeAdmission {
            owner: SourceAdmissionOwner {
                table: Arc::clone(&self.preparation_owner),
                scope,
            },
            owned: Vec::new(),
            selected: Vec::new(),
            shares: HashSet::new(),
            rolled_back: false.into(),
        };
        let custody = self.source_membership_in(tree, scope);
        let mut attached = HashSet::new();
        for attachment in tokens {
            let (domain, token) = attachment.into_parts();
            let key = SourceLeaseKey::of(&token);
            let selected = self
                .source_selection
                .get(&scope)
                .and_then(|view| view.domains.get(&domain))
                .is_some_and(|record| record.selected.contains(&key));
            if !selected {
                admission.selected.push((domain, key.clone()));
            }
            if self.source_instances.contains_key(&key) {
                if !custody.contains(&key) && attached.insert(key.clone()) {
                    admission.shares.insert(key.clone());
                    self.promoted_source_instances
                        .entry(scope)
                        .or_default()
                        .insert(key.clone());
                    self.add_capturable_sources(scope, [key.clone()]);
                    self.acquire_source_shares(&HashSet::from([key.clone()]));
                }
                self.source_selection.select(scope, domain, key);
            } else {
                admission.owned.push(
                    self.register_source_instance_in_domain(tree, scope, domain, token)
                        .expect("qualified batch prevalidated"),
                );
            }
        }
        self.changed(scope);
        Ok(admission)
    }

    pub fn rollback_source_admission(
        &mut self,
        scope: ScopeId,
        admission: &SourceScopeAdmission,
    ) -> Option<Vec<NativeInstanceLease>> {
        let owner = &admission.owner;
        if !Arc::ptr_eq(&owner.table, &self.preparation_owner)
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

    /// An exact existing sibling root can be attached to a second captured
    /// domain only through its already selected physical group anchor.
    pub fn retained_source_sibling_attachment(
        &self,
        demand: &crate::prepared_program::InheritedSourceDemand,
    ) -> Option<crate::prepared_program::NativeInstanceAttachment> {
        let anchor = self.source_instances.get(&SourceLeaseKey {
            instance: demand.anchor().instance(),
            value: demand.anchor().value(),
        })?;
        if !same_source_lease(
            &anchor.token,
            &NativeInstanceLease::Home(demand.anchor().clone()),
        ) {
            return None;
        }
        let key = SourceLeaseKey {
            instance: demand.anchor().instance(),
            value: demand.value(),
        };
        let NativeInstanceLease::Home(token) = &self.source_instances.get(&key)?.token else {
            return None;
        };
        (token.owner() == demand.owner()
            && token.original_ordinal() == demand.original_ordinal()
            && token.value() == demand.value())
        .then(|| {
            crate::prepared_program::NativeInstanceAttachment::inherited(demand, token.clone()).ok()
        })
        .flatten()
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
    pub fn source_instances_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Vec<NativeInstanceLease> {
        self.source_instance_keys_in(tree, scope)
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
    pub fn selected_source_instances_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Vec<NativeInstanceLease> {
        let mut keys: Vec<_> = self
            .selected_source_keys_in(tree, scope)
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

    fn selected_source_keys_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> HashTrieSetSync<SourceLeaseKey> {
        if !tree.is_live(scope) {
            return HashTrieSetSync::new_sync();
        }
        let owners = if self.has_local_membership(tree, scope) {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        owners
            .into_iter()
            .flat_map(|owner| {
                self.source_selection
                    .get(&owner)
                    .into_iter()
                    .flat_map(|view| view.domains.values())
                    .flat_map(|record| record.selected.iter().cloned())
            })
            .collect()
    }

    /// Observe the canonical descriptor already held by this table. Recovery
    /// encoding cannot reconstruct a lease from a physical key.
    pub fn native_instance(&self, key: &SourceLeaseKey) -> Option<&NativeInstanceLease> {
        self.source_instances.get(key).map(|record| &record.token)
    }

    // Dynamic descendants still see changes to mutable ancestors.
    fn has_local_membership(&self, tree: &ScopeTree, scope: ScopeId) -> bool {
        self.tips.contains_key(&scope) || tree.parent_of(scope).is_none()
    }

    fn selection_revision(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Result<Option<&ScopeRevision>, BindingPromotionError> {
        if !tree.is_live(scope) || self.mutation_revision().is_none() {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        Ok(if self.has_local_membership(tree, scope) {
            self.scope_revisions.get(&scope)
        } else {
            None
        })
    }

    fn record_selection_check(&self, revision: Option<&ScopeRevision>) {
        if let Some(revision) = revision {
            // Concurrent readers see the same immutable table. A missing
            // observation can only cause another check. Mutators require &mut.
            revision
                .checked_after_removal
                .store(self.last_source_removal, Ordering::Relaxed);
        }
    }

    pub fn native_domain_selection_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Result<crate::prepared_program::NativeDomainSelection, BindingPromotionError> {
        let revision = self.selection_revision(tree, scope)?;
        let view = self
            .source_selection
            .get(&scope)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(scope));
        let entries = self.source_domain_entries_in(tree, scope, &view)?;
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
    pub fn source_domain_selection_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Result<crate::prepared_program::SourceDomainSelection, BindingPromotionError> {
        if self.scope_witness(tree, scope).is_none() {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        let empty = SourceSelectionView::for_scope(scope);
        let view = self.source_selection.get(&scope).unwrap_or(&empty);
        let entries = self.source_domain_entries_in(tree, scope, view)?;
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
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Result<(), BindingPromotionError> {
        let revision = self.selection_revision(tree, scope)?;
        if revision.is_some_and(|slot| {
            slot.checked_after_removal.load(Ordering::Relaxed) == self.last_source_removal
        }) {
            return Ok(());
        }
        let Some(view) = self.source_selection.get(&scope) else {
            // An implicit empty domain has no authored or physical edges.
            return Ok(());
        };
        let entries = self.source_domain_entries_in(tree, scope, view)?;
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
        tree: &ScopeTree,
        scope: ScopeId,
        view: &SourceSelectionView,
    ) -> Result<
        Vec<(
            crate::prepared_program::SourceInstanceDomain,
            &'a NativeInstanceLease,
        )>,
        BindingPromotionError,
    > {
        let custody = self.source_membership_in(tree, scope);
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
        tree: &ScopeTree,
        scope: ScopeId,
        owner: tidepool_repr::execution_schema::CachedHomeOwner,
    ) -> Result<PreparedSourceOwnerOrigin, BindingPromotionError> {
        if self.scope_witness(tree, scope).is_none() {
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
        self.scope_revisions.reserve(1);
        Ok(PreparedSourceOwnerOrigin {
            scope,
            owner,
            selection,
            baseline: self.preparation_baseline(),
        })
    }

    /// Exact custody in canonical order for publication and checked prefixes.
    /// Holding these coordinates grants no selection or physical lease.
    pub fn source_instance_keys_in(&self, tree: &ScopeTree, scope: ScopeId) -> SourceLeaseKeys {
        self.source_membership_in(tree, scope).ordered()
    }

    fn source_membership_in(&self, tree: &ScopeTree, scope: ScopeId) -> SourceMembership {
        if tree.is_live(scope) && self.has_local_membership(tree, scope) {
            if let Some(projected) = self.capturable_membership.get(&scope) {
                return projected.source_instances.clone();
            }
        }
        // Unseeded descendants can observe mutable ancestors, so a local
        // projection alone cannot describe their current frame.
        SourceMembership::from_keys(
            self.source_instance_keys_in_slow(tree, scope)
                .cloned()
                .collect(),
        )
    }

    fn source_instance_keys_in_slow(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> impl Iterator<Item = &SourceLeaseKey> {
        let tip = self.tips.get(&scope).filter(|_| tree.is_live(scope));
        let owners = if tip.is_some() {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        tip.into_iter()
            .flat_map(|tip| tip.source_instances.iter())
            .chain(owners.into_iter().flat_map(move |owner| {
                let owned =
                    self.source_owned
                        .get(&owner)
                        .into_iter()
                        .flatten()
                        .filter(move |key| {
                            self.source_instances
                                .get(*key)
                                .is_some_and(|lease| !lease.owner_retired)
                        });
                let promoted = self
                    .promoted_source_instances
                    .get(&owner)
                    .into_iter()
                    .flatten();
                owned.chain(promoted)
            }))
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

    /// Record a (re)bind. Repoints `current[name]` to the fresh id and inserts
    /// the entry into `live`; any prior entry for the same name stays in `live`
    /// under its own (older) id. Returns the bound id.
    ///
    pub fn bind(&mut self, entry: BindingEntry) -> Result<SessionVarId, BindingIdentityError> {
        self.bind_in(ScopeId::ROOT, entry)
    }

    /// Scoped [`Self::bind`]: write ONLY `scope`'s frame. `bind(e) ==
    /// bind_in(ScopeId::ROOT, e)`.
    ///
    /// Nothing walks downward, so a child bind is invisible to the parent
    /// (the parent never gains child declarations by name — this holds by
    /// representation, not by a check), and sibling frames are disjoint
    /// maps, so two siblings binding the same name never collide.
    ///
    pub fn bind_in(
        &mut self,
        scope: ScopeId,
        mut entry: BindingEntry,
    ) -> Result<SessionVarId, BindingIdentityError> {
        self.validate_bind_in(scope, &entry)?;
        if self.live.contains_key(&entry.id) {
            return Ok(entry.id);
        }
        entry.scope = scope;
        let id = entry.id;
        let name = entry.name.clone();
        // NEWEST GEN WINS BY COMPARISON, not by insertion order: with
        // With any-order resume, a bind minted at gen 6 can
        // MATERIALIZE after a same-name bind minted at gen 7 — arrival order
        // no longer implies gen order. `current` must track the highest-gen
        // binding for the name; an out-of-order older materialization stays
        // `live` (fragments compiled against it still resolve) but never
        // shadows a newer one. Unchanged by C2 — it now applies WITHIN a
        // frame, comparing only against this scope's own current binding.
        let newer_current_exists = self
            .current
            .get(&scope)
            .and_then(|frame| frame.get(&entry.name))
            .and_then(|cur_id| self.live.get(cur_id))
            .is_some_and(|cur| cur.module.gen().0 > entry.module.gen().0);
        if !newer_current_exists {
            if let Some(hidden) = self.hidden.get_mut(&scope) {
                hidden.remove(&entry.name);
            }
            self.current
                .entry(scope)
                .or_default()
                .insert(entry.name.clone(), id);
        }
        self.owned.entry(scope).or_default().insert(id);
        self.add_capturable_bindings(scope, [id]);
        *self.modules.entry(entry.module).or_default() += 1;
        self.live.insert(id, entry);
        self.refresh_capturable_name(scope, &name);
        self.changed(scope);
        Ok(id)
    }

    /// Make exact completed private bindings visible in `target` without
    /// cloning roots or selecting winners by compile-generation order. The
    /// caller validates both live scopes and declaration compatibility before
    /// this infallible visibility change. Every requested name is validated
    /// first, so an invalid batch leaves the target frame untouched.
    pub fn promote_exact_bindings_in(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
    ) -> Result<(), BindingPromotionError> {
        let prepared = self.prepare_exact_binding_promotion_in(source, target, ids)?;
        self.reserve_promotion_install(prepared)?.commit();
        Ok(())
    }

    pub fn prepare_exact_binding_promotion_in(
        &mut self,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let mut writes = Vec::with_capacity(ids.len());
        self.check_binding_writes(source, ids, |name, id| writes.push((name.clone(), id)))?;
        let plan = self.binding_promotion_plan(source, target, writes);
        self.prepare_promotion_install(plan)
    }

    /// Read-only admission preflight. The publisher prepares reserved install
    /// slots separately while holding the final exclusive checkout.
    pub fn validate_exact_publication_in(
        &self,
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<(), BindingPromotionError> {
        self.check_publication_inputs(tree, source, target, ids, instances, |_, _| {})
    }

    pub fn prepare_exact_publication_in(
        &mut self,
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let plan = self.exact_publication_plan(tree, source, target, ids, instances)?;
        self.prepare_promotion_install(plan)
    }

    /// Include declaration shadowing in the same pre-durability preparation.
    pub fn prepare_binding_publication_removals(
        &mut self,
        mut prepared: PreparedBindingPromotion,
        removed_names: &[String],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        self.validate_promotion(&prepared)?;
        if !removed_names.is_empty() {
            prepared.names = self.prepare_name_changes(
                prepared.plan.target,
                prepared.names.writes,
                removed_names,
            );
        }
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

    /// Freeze the exact private source-selection suffix before the public base
    /// can advance. `completed` must be the binding owner's current snapshot of
    /// the live private scope; a foreign or stale snapshot cannot become a
    /// publication witness.
    pub fn prepare_world_execution_selection_delta(
        &self,
        tree: &ScopeTree,
        source: ScopeId,
        completed: &BindingScopeSnapshot,
    ) -> Result<PreparedWorldExecutionSelection, BindingPromotionError> {
        let observed = self.scope_snapshot(tree, source)?;
        if observed != *completed {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "freeze_snapshot_changed", ?source, expected_tip = ?completed.inherited, observed_tip = ?observed.inherited, expected_current = ?completed.selection.current, observed_current = ?observed.selection.current, dependencies_match = (observed.dependencies == completed.dependencies), observations_match = (observed.observation_dependencies == completed.observation_dependencies), selection_match = (observed.selection == completed.selection), "World source selection refused");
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
    pub fn prepare_world_execution_selection(
        &mut self,
        tree: &ScopeTree,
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
        let observed = self.scope_snapshot(tree, source)?;
        if observed != private.completed {
            tracing::warn!(target: "tidepool_codegen::source_selection", reason = "publication_snapshot_changed", ?source, ?target, prepared_target = ?prepared.plan.target, expected_tip = ?private.completed.inherited, observed_tip = ?observed.inherited, expected_current = ?private.completed.selection.current, observed_current = ?observed.selection.current, dependencies_match = (observed.dependencies == private.completed.dependencies), observations_match = (observed.observation_dependencies == private.completed.observation_dependencies), selection_match = (observed.selection == private.completed.selection), "World source selection refused");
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
        let source_custody = self.source_membership_in(tree, source);
        let target_custody = self.source_membership_in(tree, target);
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
                if !target_custody.contains(key) && !prepared.plan.source_instances.contains(key) {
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
                dependency_ids: HashSet::new(),
                dependency_revision: self.dependency_revision,
                dependencies_dirty: false,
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
        let frame = self.current.get(&scope);
        let hidden = self.hidden.get(&scope);
        let tip = self.tips.get(&scope);
        let mut projection = self
            .capturable_names
            .get(&scope)
            .cloned()
            .unwrap_or_default();
        let written: HashMap<_, _> = writes.iter().cloned().collect();
        for (name, id) in &writes {
            if !self.scope_local_aliases.contains(id) && self.live.contains_key(id) {
                projection.insert_mut(name.clone(), *id);
            } else {
                projection.remove_mut(name);
            }
        }
        let mut removals = Vec::with_capacity(removed_names.len());
        let mut hidden_additions = Vec::new();
        let mut seen = HashSet::new();
        let mut changes = 0;
        for name in removed_names {
            let name = BindingName(name.clone());
            if !seen.insert(name.clone()) {
                continue;
            }
            let removed =
                written.contains_key(&name) || frame.is_some_and(|f| f.contains_key(&name));
            let hide = tip.is_some_and(|t| t.visible.contains_key(&name));
            let newly_hidden =
                hide && (written.contains_key(&name) || !hidden.is_some_and(|h| h.contains(&name)));
            if newly_hidden {
                hidden_additions.push(name.clone());
            }
            if removed || newly_hidden {
                changes += 1;
                projection.remove_mut(&name);
            }
            removals.push(name);
        }
        let new_current = if frame.is_none() && !writes.is_empty() {
            let mut new: HashMap<_, _> = writes.iter().cloned().collect();
            for name in &removals {
                new.remove(name);
            }
            Some(new)
        } else {
            None
        };
        let new_hidden = if hidden.is_none() && !hidden_additions.is_empty() {
            Some(hidden_additions.iter().cloned().collect())
        } else {
            None
        };
        let has_tip = tip.is_some();
        if let Some(frame) = self.current.get_mut(&scope) {
            frame.reserve(writes.len());
        }
        if let Some(hidden) = self.hidden.get_mut(&scope) {
            hidden.reserve(hidden_additions.len());
        }
        self.current.reserve(1);
        self.hidden.reserve(1);
        self.capturable_names.reserve(1);
        self.scope_revisions.reserve(1);
        PreparedNameChanges {
            scope,
            writes,
            removals,
            removal_set: seen,
            hidden_additions,
            new_current,
            new_hidden,
            projection: (!projection.is_empty() || has_tip).then_some(projection),
            changes,
        }
    }

    fn commit_name_changes(&mut self, prepared: PreparedNameChanges) {
        let scope = prepared.scope;
        let changes = prepared.changes;
        self.install_name_changes(prepared);
        self.changed_by(scope, changes);
    }

    fn install_name_changes(&mut self, prepared: PreparedNameChanges) {
        let PreparedNameChanges {
            scope,
            writes,
            removals,
            removal_set: _,
            hidden_additions,
            new_current,
            new_hidden,
            projection,
            changes: _,
        } = prepared;
        if let Some(new) = new_current {
            self.current.insert(scope, new);
            if let Some(hidden) = self.hidden.get_mut(&scope) {
                for (name, _) in &writes {
                    hidden.remove(name);
                }
            }
        } else if let Some(frame) = self.current.get_mut(&scope) {
            for (name, id) in writes {
                if let Some(hidden) = self.hidden.get_mut(&scope) {
                    hidden.remove(&name);
                }
                frame.insert(name, id);
            }
            for name in &removals {
                frame.remove(name);
            }
        }
        if let Some(new) = new_hidden {
            self.hidden.insert(scope, new);
        } else if let Some(hidden) = self.hidden.get_mut(&scope) {
            hidden.extend(hidden_additions);
        }
        match projection {
            Some(root) => {
                self.capturable_names.insert(scope, root);
            }
            None => {
                self.capturable_names.remove(&scope);
            }
        }
    }

    pub fn prepare_declaration_binding_changes_in(
        &mut self,
        scope: ScopeId,
        captured: &[VarId],
        removed_names: &[String],
    ) -> Result<PreparedDeclarationBindingChanges, BindingPromotionError> {
        let mut pending: Vec<_> = captured
            .iter()
            .copied()
            .map(SessionVarId::from_var)
            .collect();
        let mut seen = HashSet::new();
        let mut observations = Vec::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(observation) = self.observations.get(&id) {
                pending.extend(observation.dependencies.iter().copied());
                observations.push(id);
            }
        }
        // Each removal may establish an owner revision slot. Reserve all of
        // them without inserting empty semantic frames during preparation.
        self.scope_revisions.reserve(observations.len() + 1);
        let names = self.prepare_name_changes(scope, Vec::new(), removed_names);
        Ok(PreparedDeclarationBindingChanges {
            names,
            observations,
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
        tree: &ScopeTree,
        scope: ScopeId,
        origin: &mut PreparedSourceOwnerOrigin,
        captured: &[VarId],
        removed_names: &[String],
        retained_ids: &[SessionVarId],
    ) -> Result<PreparedDeclarationBindingChanges, BindingPromotionError> {
        if origin.scope != scope || !self.matches_preparation(&origin.baseline) {
            return Err(BindingPromotionError::StaleOrForeignDeclarationPreparation);
        }
        if !tree.is_live(scope) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        let tip = self.tips.get(&scope);
        let owners = if tip.is_some() {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        for id in retained_ids {
            let entry = self
                .live
                .get(id)
                .ok_or(BindingPromotionError::MissingOrForeignBinding)?;
            if !owners.contains(&entry.scope)
                && !tip.is_some_and(|tip| tip.retained.contains(id))
                && !owners
                    .iter()
                    .any(|owner| self.promoted.get(owner).is_some_and(|ids| ids.contains(id)))
            {
                return Err(BindingPromotionError::MissingOrForeignBinding);
            }
        }
        let roots = retained_ids.iter().copied().collect::<HashTrieSetSync<_>>();
        let support = if let Some(previous) = origin.binding_support() {
            if previous.roots != roots {
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
            // This owner already issued its immutable captured meaning. A
            // later mutable observation graph cannot rewrite that evidence.
            previous.clone()
        } else {
            Arc::new(FrozenDeclarationBindingSupport {
                roots,
                retained: self
                    .dependency_closure(retained_ids.iter().copied())
                    .into_iter()
                    .collect(),
            })
        };
        if support
            .retained
            .iter()
            .any(|id| !self.live.contains_key(id))
        {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        let added = self.unpromoted_bindings(scope, support.retained.iter());
        let custody = if added.is_empty() {
            None
        } else {
            self.check_binding_lease_capacity(added.iter())?;
            Some(self.prepare_binding_custody(scope, added, Vec::new()))
        };
        let mut changes =
            self.prepare_declaration_binding_changes_in(scope, captured, removed_names)?;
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

    fn install_declaration_changes(&mut self, prepared: PreparedDeclarationBindingChanges) {
        if let Some(custody) = prepared.custody {
            self.install_binding_custody(prepared.names.scope, custody);
            self.changed(prepared.names.scope);
        }
        for id in prepared.observations {
            self.remove_observation(id);
        }
        self.commit_name_changes(prepared.names);
    }

    /// Preflight only consumes winning heads. Only the installer needs owned
    /// names and the transitive closure of their observations.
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
            if self
                .current
                .get(&source)
                .and_then(|frame| frame.get(&entry.name))
                != Some(&id)
            {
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
        let retained = self.dependency_closure(writes.iter().map(|(_, id)| *id));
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
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
        write: impl FnMut(&BindingName, SessionVarId),
    ) -> Result<(), BindingPromotionError> {
        if !tree.is_live(source) || !tree.is_live(target) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        self.check_binding_writes(source, ids, write)?;
        if !instances.is_empty() {
            let custody = self.source_membership_in(tree, source);
            if custody.missing(instances).next().is_some() {
                return Err(BindingPromotionError::MissingOrForeignSourceInstance);
            }
        }
        Ok(())
    }

    fn exact_publication_plan(
        &self,
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
    ) -> Result<BindingPromotionPlan, BindingPromotionError> {
        let mut writes = Vec::with_capacity(ids.len());
        self.check_publication_inputs(tree, source, target, ids, instances, |name, id| {
            writes.push((name.clone(), id))
        })?;
        let mut prepared = self.binding_promotion_plan(source, target, writes);
        if !instances.is_empty() {
            let custody = self.source_membership_in(tree, target);
            prepared
                .source_instances
                .extend(custody.missing(instances).cloned());
        }
        Ok(prepared)
    }

    /// Authored declaration publication preserves the originating private
    /// lexical choices within the exact custody batch. Dependencies that are
    /// only retained by that view grant no selection; the installer refuses
    /// conflicting selected domains rather than choosing a mutable instance.
    pub fn prepare_authored_source_publication_in(
        &mut self,
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
        ids: &[SessionVarId],
        instances: &[SourceLeaseKey],
        accepted_owners: &[tidepool_repr::execution_schema::CachedHomeOwner],
    ) -> Result<PreparedBindingPromotion, BindingPromotionError> {
        let mut prepared = self.exact_publication_plan(tree, source, target, ids, instances)?;
        let reachable = self.scope_dependency_ids(tree, source);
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
            frozen_bindings.extend(support.retained.iter().copied());
        }
        if frozen_bindings
            .iter()
            .any(|id| !reachable.contains(id) || !self.live.contains_key(id))
        {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        // This is the immutable captured closure. A later observation update
        // must neither retract it nor widen it to another runtime binding.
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
        let custody = self.source_membership_in(tree, source);
        let target_custody = self.source_membership_in(tree, target);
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
        tree: &'a ScopeTree,
        prepared: PreparedBindingPromotion,
    ) -> Result<ReservedPromotion<'a>, BindingPromotionError> {
        if !tree.is_live(prepared.plan.source) || !tree.is_live(prepared.plan.target) {
            return Err(BindingPromotionError::MissingOrForeignBinding);
        }
        self.reserve_promotion_install(prepared)
    }

    fn reserve_promotion_install(
        &mut self,
        prepared: PreparedBindingPromotion,
    ) -> Result<ReservedPromotion<'_>, BindingPromotionError> {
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
        if !self.matches_preparation(&prepared.baseline) {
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
            *self.leases.entry(id).or_default() += 1;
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

    /// Publish an alias of an existing root through the ordinary scoped name
    /// map. Its source remains live while the alias is current, captured by
    /// another observation, or externally leased. Replacing the alias lets
    /// ordinary observation collection release the old entry and its source
    /// when nothing else reaches them. Both entries share one registered slot.
    pub fn bind_alias_in(
        &mut self,
        scope: ScopeId,
        entry: BindingEntry,
        source: SessionVarId,
    ) -> Option<(SessionVarId, Vec<BindingEntry>)> {
        if self
            .live
            .get(&source)
            .is_none_or(|source_entry| source_entry.scope != scope)
            || self.live.contains_key(&entry.id)
        {
            return None;
        }
        let id = self.bind_in(scope, entry).ok()?;
        self.scope_local_aliases.insert(id);
        let name = self.live[&id].name.clone();
        self.refresh_capturable_name(scope, &name);
        self.insert_observation(
            id,
            ObservationBinding {
                owner: scope,
                dependencies: vec![source],
            },
        );
        Some((id, self.collect_observations()))
    }

    /// Drop `name` from the ROOT frame so `iter_current`/`resolve` no longer
    /// see it (its `live` entry + root are retained for fragments compiled
    /// against the old gen). Used when a pure decl of the same name supersedes
    /// a materialized value binding (cross-store shadow, GHCi-environment
    /// model). No-op if `name` isn't current.
    pub fn remove_current(&mut self, name: &str) {
        self.remove_current_in(ScopeId::ROOT, name);
    }

    /// Scoped [`Self::remove_current`]: remove `name` from this scope's frame
    /// only.  A declaration committed in a child scope must not make an
    /// ancestor's materialized binding disappear from the ancestor's view.
    pub fn remove_current_in(&mut self, scope: ScopeId, name: &str) {
        let name = BindingName(name.to_string());
        let mut changed = false;
        if let Some(frame) = self.current.get_mut(&scope) {
            changed |= frame.remove(&name).is_some();
        }
        if self
            .tips
            .get(&scope)
            .is_some_and(|tip| tip.visible.contains_key(&name))
        {
            changed |= self.hidden.entry(scope).or_default().insert(name.clone());
        }
        if changed {
            self.refresh_capturable_name(scope, &name);
            self.changed(scope);
        }
    }

    /// Evict one binding from `live` ENTIRELY — the primitive scope
    /// retirement is built from, and the only thing that ever removes a `live`
    /// entry ([`Self::remove_current`] merely un-shadows one).
    ///
    /// PURE BOOKKEEPING: it removes the entry from `live`, and clears the
    /// owning frame's `name → id` mapping if (and only if) that frame still
    /// points at this id. It does not touch the machine. The session owner
    /// releases the retained handle after its final alias
    /// leaves the store.
    ///
    /// Returns the evicted entry with its retained handle, or
    /// `None` if `id` was not live.
    pub fn remove_live(&mut self, id: SessionVarId) -> Option<BindingEntry> {
        if self.leases.get(&id).copied().unwrap_or(0) > 0 {
            return None;
        }
        let entry = self.remove_entry(id)?;
        self.retired_owners.remove(&id);
        if let Some(frame) = self.current.get_mut(&entry.scope) {
            // Only if the frame still names THIS id: a newer same-name gen in
            // the same frame has already repointed it, and a shadowed older
            // gen must not resurrect by removal of its shadower.
            if frame.get(&entry.name) == Some(&id) {
                frame.remove(&entry.name);
            }
        }
        self.scope_local_aliases.remove(&id);
        self.refresh_capturable_name(entry.scope, &entry.name);
        Some(entry)
    }

    /// Retire one exact owner without touching older captured generations.
    /// A leased entry leaves the current frame now and is released after its
    /// final lease; an unleased entry is returned to the session owner now.
    pub fn retire_owner(&mut self, id: SessionVarId) -> Option<BindingEntry> {
        let entry = self.live.get(&id)?;
        let scope = entry.scope;
        let name = entry.name.clone();
        let mut changed = false;
        if let Some(frame) = self.current.get_mut(&entry.scope) {
            if frame.get(&entry.name) == Some(&id) {
                frame.remove(&entry.name);
                changed = true;
            }
        }
        self.refresh_capturable_name(scope, &name);
        if self.leases.get(&id).copied().unwrap_or(0) > 0 {
            changed |= self.retired_owners.insert(id);
            if changed {
                self.changed(scope);
            }
            None
        } else {
            let removed = self.remove_entry(id);
            if removed.is_some() {
                self.retired_owners.remove(&id);
                self.scope_local_aliases.remove(&id);
            }
            removed
        }
    }

    /// Evict every binding born in `scope`'s OWN frame (shadowed older gens
    /// included) and drop the frame itself. Returns the evicted entries, in
    /// ascending id order for determinism.
    ///
    /// Retirement is BY SCOPE, never by shadowing: this drains one frame
    /// wholesale and leaves every other frame — parent, sibling, child —
    /// untouched. Descendant frames are the caller's job, in the deepest-first
    /// order [`ScopeTree::retire`] hands back.
    pub fn drain_scope(&mut self, scope: ScopeId) -> Vec<BindingEntry> {
        assert!(
            self.source_owned.get(&scope).is_none_or(HashSet::is_empty)
                && self
                    .tips
                    .get(&scope)
                    .is_none_or(|tip| tip.source_instances.is_empty())
                && self
                    .promoted_source_instances
                    .get(&scope)
                    .is_none_or(HashSet::is_empty),
            "source roots require drain_scope_with_sources"
        );
        self.drain_scope_with_sources(scope).bindings
    }

    /// Retire one scope's binding and materialized source ownership together.
    /// The session owner releases returned machine handles under checkout.
    pub fn drain_scope_with_sources(&mut self, scope: ScopeId) -> ScopeDrain {
        self.capture_history.remove(&scope);
        self.source_selection.remove(&scope);
        self.world_execution_admissions.remove(&scope);
        self.capturable_membership.remove(&scope);
        let (mut released, mut source_instances) = self.release_tip(scope);
        if let Some(promoted) = self.promoted.remove(&scope) {
            released.extend(self.release_leases(promoted));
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
        self.current.remove(&scope);
        self.capturable_names.remove(&scope);
        self.hidden.remove(&scope);
        self.changed(scope);
        for id in ids {
            if self.leases.get(&id).copied().unwrap_or(0) > 0 {
                self.retired_owners.insert(id);
            } else if let Some(entry) = self.remove_entry(id) {
                self.scope_local_aliases.remove(&id);
                released.push(entry);
            }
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
        ScopeDrain {
            bindings: released,
            source_instances,
        }
    }

    /// Freeze the value bindings visible from `parent` as `child`'s immutable
    /// inherited view. Immutable chunks share existing physical custody;
    /// each newly captured exact root receives one lease in the new delta.
    pub fn seed_scope(
        &mut self,
        tree: &ScopeTree,
        parent: ScopeId,
        child: ScopeId,
    ) -> BindingTipId {
        self.seed_scope_with_selection(tree, parent, child, SourceSelectionSeed::Fork)
    }

    /// A private transaction continues the admitted World's exact native
    /// environment while capturing a fresh value tip and its physical custody.
    pub fn seed_world_execution_scope(
        &mut self,
        tree: &ScopeTree,
        parent: ScopeId,
        child: ScopeId,
        admitted: &BindingScopeSnapshot,
    ) -> Result<BindingTipId, BindingPromotionError> {
        if !tree.is_live(child)
            || child == parent
            || self.has_revision_scope(child)
            || self.hidden.contains_key(&child)
            || self.scope_snapshot(tree, parent)? != *admitted
        {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        self.source_selection.materialize_scope(parent);
        let tip = self.seed_scope_with_selection(
            tree,
            parent,
            child,
            SourceSelectionSeed::WorldContinuation(&admitted.selection),
        );
        match self.world_execution_admissions.get(&child) {
            Some(existing) if existing != admitted => {
                return Err(BindingPromotionError::UnverifiableSourceSelection);
            }
            Some(_) => {}
            None => {
                self.world_execution_admissions
                    .insert(child, admitted.clone());
            }
        }
        Ok(tip)
    }

    fn seed_scope_with_selection(
        &mut self,
        tree: &ScopeTree,
        parent: ScopeId,
        child: ScopeId,
        native: SourceSelectionSeed<'_>,
    ) -> BindingTipId {
        if let Some(tip) = self.tips.get(&child) {
            return tip.id;
        }
        if tree.is_live(parent) {
            self.source_selection.materialize_scope(parent);
        }
        let id = BindingTipId(self.next_tip);
        let next_tip = self
            .next_tip
            .checked_add(1)
            .expect("binding tip identity exhausted");
        let visible = if !tree.is_live(parent) {
            HashTrieMapSync::new_sync()
        } else if self.tips.contains_key(&parent) || tree.parent_of(parent).is_none() {
            self.capturable_names
                .get(&parent)
                .cloned()
                .unwrap_or_default()
        } else {
            // Unseeded legacy children still read mutable ancestor frames.
            // Their exact current view cannot reuse an owner-local projection.
            self.iter_current_in(tree, parent)
                .into_iter()
                .filter(|(_, entry)| !self.scope_local_aliases.contains(&entry.id))
                .map(|(name, entry)| (name.clone(), entry.id))
                .collect()
        };
        // Inherited custody is already closed at its capture. Only the
        // parent's own mutable owner dependencies may grow this new capture.
        let parent_view = self
            .source_selection
            .get(&parent)
            .cloned()
            .unwrap_or_else(|| SourceSelectionView::for_scope(parent));
        let mut selected = match native {
            SourceSelectionSeed::Fork => {
                let (remap, records) = parent_view
                    .fork(id, [parent_view.current])
                    .expect("captured source domain graph is closed");
                SourceSelectionView {
                    current: remap[&parent_view.current],
                    domains: records.into_iter().collect(),
                }
            }
            SourceSelectionSeed::WorldContinuation(admitted) => admitted.clone(),
        };
        if let Some(previous) = self.source_selection.get(&child).cloned() {
            let mut record = selected
                .domains
                .get(&selected.current)
                .cloned()
                .expect("captured current domain exists");
            let previous_current = previous
                .domains
                .get(&previous.current)
                .expect("preseed current domain exists");
            for key in previous_current.selected.iter() {
                record.selected.insert_mut(key.clone());
            }
            for (owner, origin) in previous_current.authored.iter() {
                record.authored.insert_mut(owner.clone(), origin.clone());
            }
            for (domain, record) in previous.domains.iter() {
                selected.domains.insert_mut(*domain, record.clone());
            }
            selected.domains.insert_mut(selected.current, record);
        }
        self.source_selection.replace(child, selected);
        let mut membership = self.capture_membership(tree, parent);
        let leases = self.capture_leases(parent, &mut membership);
        let CaptureMembership {
            retained,
            source_instances,
            ..
        } = membership;
        self.next_tip = next_tip;
        self.capturable_names.insert(child, visible.clone());
        self.tips.insert(
            child,
            BindingTip {
                id,
                visible,
                retained,
                source_instances: source_instances.keys.clone(),
                leases,
            },
        );
        // Normally a fresh scope has no own entries. Preserve the supported
        // pre-seed owner case without widening its new frozen inheritance.
        let mut child_membership = CapturableMembership {
            retained: self.tips[&child].retained.clone(),
            source_instances,
            dependency_ids: HashSet::new(),
            dependency_revision: self.dependency_revision,
            dependencies_dirty: self.observation_owners.contains_key(&child),
            append_epoch: 1,
            added_bindings: HashSet::new(),
            added_sources: HashSet::new(),
        };
        if let Some(previous) = self.capturable_membership.remove(&child) {
            child_membership.dependencies_dirty |= previous.dependencies_dirty;
            child_membership.dependency_ids = previous.dependency_ids;
            for id in previous.retained.iter() {
                child_membership.retained.insert_mut(*id);
            }
            for key in previous.source_instances.iter() {
                child_membership.source_instances.insert_new(key);
            }
        }
        self.capturable_membership.insert(child, child_membership);
        self.capture_history.remove(&child);
        let local_names = self
            .current
            .get(&child)
            .into_iter()
            .flat_map(HashMap::keys)
            .cloned()
            .collect::<Vec<_>>();
        for name in local_names {
            self.refresh_capturable_name(child, &name);
        }
        self.changed(child);
        id
    }

    /// Freeze an environment that can outlive `parent` and every ancestor.
    /// Inherited declaration modules may refer to older shadowed value
    /// generations, so retain the ancestors' complete live value set and
    /// transitive tip dependencies as well as the ordinary visible names.
    pub fn seed_detached_scope(
        &mut self,
        tree: &ScopeTree,
        parent: ScopeId,
        child: ScopeId,
    ) -> BindingTipId {
        self.seed_scope(tree, parent, child)
    }

    /// Retain all value generations an exact external facade from `source`
    /// could import, including dependencies its own inherited tip retains,
    /// without making its names visible in `target`.
    pub fn retain_scope_dependencies(
        &mut self,
        tree: &ScopeTree,
        source: ScopeId,
        target: ScopeId,
    ) -> bool {
        if !tree.is_live(source) || !tree.is_live(target) || !self.tips.contains_key(&target) {
            return false;
        }
        let already = &self.tips[&target].retained;
        let retained: HashSet<_> = self
            .scope_dependency_ids(tree, source)
            .iter()
            .filter(|id| !already.contains(id))
            .copied()
            .collect();
        let source_keys = self.source_membership_in(tree, source);
        let already_source = self.source_membership_in(tree, target);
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
        membership: &mut CaptureMembership,
    ) -> Arc<BindingLeaseChunk> {
        let retained = &membership.retained;
        let source_instances = &membership.source_instances.keys;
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
            let append_only = epoch.is_some() && epoch == membership.append_epoch;
            let bindings = if append_only {
                std::mem::take(&mut membership.added_bindings)
            } else if retained.ptr_eq(&covered) {
                HashSet::new()
            } else {
                retained
                    .iter()
                    .filter(|id| !covered.contains(id))
                    .copied()
                    .collect()
            };
            let sources = if append_only {
                std::mem::take(&mut membership.added_sources)
            } else if source_instances.ptr_eq(&covered_source) {
                HashSet::new()
            } else {
                source_instances
                    .iter()
                    .filter(|key| !covered_source.contains(key))
                    .cloned()
                    .collect()
            };
            if append_only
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
                self.acquire_chunk(vec![parent], bindings, sources)
            }
            None => self.acquire_chunk(
                Vec::new(),
                retained.iter().copied().collect(),
                source_instances.iter().cloned().collect(),
            ),
        };
        self.capture_history.insert(
            parent,
            CaptureLeaseHistory {
                chunk: Arc::downgrade(&chunk),
                retained: retained.clone(),
                source_instances: source_instances.clone(),
                append_epoch: membership.append_epoch,
            },
        );
        chunk
    }

    fn acquire_chunk(
        &mut self,
        parents: Vec<Arc<BindingLeaseChunk>>,
        bindings: HashSet<SessionVarId>,
        source_instances: HashSet<SourceLeaseKey>,
    ) -> Arc<BindingLeaseChunk> {
        self.reserve_custody(bindings.iter(), source_instances.iter())
            .expect("capture custody counts and source slots admitted");
        self.lease_exact_ids(&bindings);
        self.acquire_source_shares(&source_instances);
        Arc::new(BindingLeaseChunk {
            parents,
            bindings,
            source_instances,
        })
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
                bindings.extend(self.release_leases(chunk.bindings));
                self.release_source_shares(&chunk.source_instances, &mut sources);
                pending.extend(chunk.parents);
            }
        }
        (bindings, sources)
    }

    /// Lease exact binding identities, including identities reserved for future
    /// materialization. Existing observation dependencies share the same lease.
    pub fn acquire_leases(
        &mut self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> HashSet<SessionVarId> {
        let retained = self.dependency_closure(ids);
        self.lease_exact_ids(&retained);
        retained
    }

    fn dependency_closure(
        &self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> HashSet<SessionVarId> {
        let mut retained = HashSet::new();
        let mut pending = ids.into_iter().collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if retained.insert(id) {
                if let Some(observation) = self.observations.get(&id) {
                    pending.extend(observation.dependencies.iter().copied());
                }
            }
        }
        retained
    }

    fn dependency_closure_excluding(
        &self,
        ids: impl IntoIterator<Item = SessionVarId>,
        excluded: &[SessionVarId],
    ) -> HashSet<SessionVarId> {
        let mut retained = HashSet::new();
        let mut pending: Vec<_> = ids.into_iter().collect();
        while let Some(id) = pending.pop() {
            if retained.insert(id) && !excluded.contains(&id) {
                if let Some(observation) = self.observations.get(&id) {
                    pending.extend(observation.dependencies.iter().copied());
                }
            }
        }
        retained
    }

    fn lease_exact_ids(&mut self, ids: &HashSet<SessionVarId>) {
        for id in ids {
            let count = self.leases.entry(*id).or_default();
            *count = count.checked_add(1).expect("binding lease count exhausted");
        }
    }

    /// Release a previously acquired set; the session owns deregistration of
    /// the returned roots. Unmaterialized identities need no special cleanup.
    pub fn release_leases(
        &mut self,
        retained: impl IntoIterator<Item = SessionVarId>,
    ) -> Vec<BindingEntry> {
        let mut released = Vec::new();
        for id in retained {
            let Some(count) = self.leases.get_mut(&id) else {
                continue;
            };
            *count -= 1;
            if *count == 0 {
                self.leases.remove(&id);
                if self.retired_owners.remove(&id) {
                    if let Some(entry) = self.remove_entry(id) {
                        self.scope_local_aliases.remove(&id);
                        released.push(entry);
                    }
                }
            }
        }
        released
    }

    /// How many outstanding leases retain `id` right now; zero for an
    /// unleased or unknown identity. [`Self::remove_live`] refuses a leased
    /// entry, and an owner that must report *why* reads this first.
    #[must_use]
    pub fn lease_count(&self, id: SessionVarId) -> usize {
        self.leases.get(&id).copied().unwrap_or(0)
    }

    /// Resolve a name to its CURRENT binding (newest gen) in the ROOT frame,
    /// or `None` if the name is not session-bound (the caller then falls
    /// through to normal Var resolution / the unresolved-var trap).
    #[must_use]
    pub fn resolve(&self, name: &str) -> Option<&BindingEntry> {
        let id = self
            .current
            .get(&ScopeId::ROOT)?
            .get(&BindingName(name.to_string()))?;
        self.live.get(id)
    }

    /// Scoped [`Self::resolve`]. A seeded scope reads its own mutable frame,
    /// then the immutable inherited tip captured at mint time. Unseeded
    /// scopes retain the legacy upward walk for low-level callers; production
    /// scope minting always seeds a tip.
    ///
    /// `None` for a retired or never-minted `scope` (its lookup chain is
    /// empty) — a stale scope reference resolves nothing rather than silently
    /// falling back to ROOT.
    #[must_use]
    pub fn resolve_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
        name: &str,
    ) -> Option<&BindingEntry> {
        let key = BindingName(name.to_string());
        if self.tips.contains_key(&scope) {
            if let Some(id) = self.current.get(&scope).and_then(|frame| frame.get(&key)) {
                return self.live.get(id);
            }
            if self
                .hidden
                .get(&scope)
                .is_some_and(|hidden| hidden.contains(&key))
            {
                return None;
            }
            return self
                .tips
                .get(&scope)
                .and_then(|tip| tip.visible.get(&key))
                .and_then(|id| self.live.get(id));
        }
        self.resolve_frame_name_in(tree, scope, &key, true)
    }

    fn resolve_frame_name_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
        key: &BindingName,
        include_local: bool,
    ) -> Option<&BindingEntry> {
        for s in tree.lookup_chain(scope) {
            if !include_local && s == scope {
                continue;
            }
            if let Some(id) = self.current.get(&s).and_then(|frame| frame.get(key)) {
                if s != scope && self.scope_local_aliases.contains(id) {
                    continue;
                }
                return self.live.get(id);
            }
        }
        None
    }

    /// Test one exact binding's source visibility without enumerating names.
    /// Every name-map issuer uses the immutable entry's canonical name;
    /// a differently named alias is a new binding identity.
    pub fn is_binding_visible_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
        id: SessionVarId,
    ) -> Result<bool, BindingPromotionError> {
        if !tree.is_live(scope) {
            return Err(BindingPromotionError::UnverifiableSourceSelection);
        }
        let entry = self
            .live
            .get(&id)
            .ok_or(BindingPromotionError::MissingOrForeignBinding)?;
        Ok(self
            .resolve_in(tree, scope, &entry.name.0)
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
        tree: &ScopeTree,
        scope: ScopeId,
        identity: &tidepool_repr::execution_schema::SymbolIdentity,
        generation: u64,
    ) -> Option<&BindingEntry> {
        if !tree.is_live(scope) {
            return None;
        }
        let module = SessionModule::val(tidepool_repr::Generation(generation));
        self.scope_reachable_binding_ids(tree, scope)
            .into_iter()
            .filter_map(|id| self.live.get(&id))
            .find(|entry| entry.module == module && entry.value.identity == *identity)
    }

    /// Every live binding (including shadowed older gens), unordered.
    pub fn iter_live(&self) -> impl Iterator<Item = &BindingEntry> {
        self.live.values()
    }

    /// The current (newest) ROOT-frame bindings, as `(name, entry)` pairs —
    /// the `:bindings` view (shadowed older gens are excluded, and so is every
    /// non-ROOT scope: a child's names are not the flat session's).
    pub fn iter_current(&self) -> impl Iterator<Item = (&BindingName, &BindingEntry)> {
        self.current
            .get(&ScopeId::ROOT)
            .into_iter()
            .flat_map(move |frame| {
                frame
                    .iter()
                    .filter_map(|(name, id)| self.live.get(id).map(|e| (name, e)))
            })
    }

    /// The visible environment at `scope`: its local mutable frame over its
    /// immutable inherited tip. Unseeded scopes use the legacy upward walk.
    /// `iter_current_in(tree, ScopeId::ROOT)` is exactly
    /// [`Self::iter_current`]'s set.
    ///
    /// A `Vec` rather than an iterator because the shadowing dedup is stateful;
    /// the result is sorted by name so callers get a deterministic order out of
    /// `HashMap` iteration.
    #[must_use]
    pub fn iter_current_in(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Vec<(&BindingName, &BindingEntry)> {
        if !tree.is_live(scope) {
            return Vec::new();
        }
        if let Some(tip) = self.tips.get(&scope) {
            let hidden = self.hidden.get(&scope);
            let mut seen: Vec<(&BindingName, &BindingEntry)> = self
                .current
                .get(&scope)
                .into_iter()
                .flat_map(|frame| frame.iter())
                .filter_map(|(name, id)| self.live.get(id).map(|entry| (name, entry)))
                .collect();
            let mut names: HashSet<_> = seen.iter().map(|(name, _)| *name).collect();
            for (name, id) in tip.visible.iter() {
                if names.contains(name) || hidden.is_some_and(|hidden| hidden.contains(name)) {
                    continue;
                }
                if let Some(entry) = self.live.get(id) {
                    names.insert(name);
                    seen.push((name, entry));
                }
            }
            seen.sort_by(|a, b| a.0 .0.cmp(&b.0 .0));
            return seen;
        }
        let mut seen: Vec<(&BindingName, &BindingEntry)> = Vec::new();
        let mut names = HashSet::new();
        for s in tree.lookup_chain(scope) {
            let Some(frame) = self.current.get(&s) else {
                continue;
            };
            for (name, id) in frame {
                // Nearest frame wins: a name already taken from a DEEPER frame
                // shadows this one.
                if names.contains(name) {
                    continue;
                }
                if s != scope && self.scope_local_aliases.contains(id) {
                    continue;
                }
                if let Some(e) = self.live.get(id) {
                    names.insert(name);
                    seen.push((name, e));
                }
            }
        }
        seen.sort_by(|a, b| a.0 .0.cmp(&b.0 .0));
        seen
    }

    /// How many names `scope`'s OWN frame currently binds — the persistent-binding-store
    /// accounting class per scope, the scoped mirror of `iter_current().count()`
    /// (which is the ROOT frame). Shadowed older gens are not counted, exactly
    /// as they are not counted at ROOT; a scope with no frame answers 0.
    #[must_use]
    pub fn scope_binding_count(&self, scope: ScopeId) -> usize {
        self.current.get(&scope).map_or(0, HashMap::len)
    }

    /// The set of live `Val.G<g>` modules to inject (`SessionScope.ssValIfaces`)
    /// before compiling a reference turn — one per still-rooted binding.
    pub fn live_modules(&self) -> impl Iterator<Item = SessionModule> + '_ {
        self.modules.keys().copied()
    }

    /// The live `Val.G<g>` modules a turn compiled at `scope` can reach:
    /// every generation, shadowed ones included, bound in a frame that
    /// [`Self::iter_current_in`] reads for `scope`, plus the values its
    /// inherited tip holds.
    ///
    /// A seeded scope reads only its own frame over its immutable tip, so an
    /// ancestor's later binds are outside this set; an unseeded scope reads
    /// its whole lookup chain. Bindings owned by any other scope (a sibling,
    /// a descendant, an unrelated actor's isolated root) are never imported
    /// by such a turn, and whatever an imported value reaches through them is
    /// leased by its owner's custody rather than named here.
    ///
    /// Frozen tips include shadowed generations required by inherited code.
    /// One entry may be reached through more than one custody path; callers
    /// selecting a set deduplicate the returned identities.
    pub fn scope_reachable_bindings<'a>(
        &'a self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> impl Iterator<Item = &'a BindingEntry> {
        let tip = self.tips.get(&scope).filter(|_| tree.is_live(scope));
        let frames = if !tree.is_live(scope) {
            Vec::new()
        } else if tip.is_some() {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        let promoted_frames = frames.clone();
        let owned = frames
            .into_iter()
            .flat_map(|owner| self.owned.get(&owner).into_iter().flat_map(HashSet::iter))
            .filter_map(|id| self.live.get(id));
        let inherited = tip
            .into_iter()
            .flat_map(|tip| tip.visible.values().chain(tip.retained.iter()))
            .filter_map(|id| self.live.get(id));
        let promoted = promoted_frames
            .into_iter()
            .flat_map(|scope| {
                self.promoted
                    .get(&scope)
                    .into_iter()
                    .flat_map(HashSet::iter)
            })
            .filter_map(|id| self.live.get(id));
        owned.chain(inherited).chain(promoted)
    }

    /// Exact scoped modules, including shadowed and retained generations.
    pub fn scope_reachable_modules(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> impl Iterator<Item = SessionModule> + '_ {
        self.scope_reachable_bindings(tree, scope)
            .map(|entry| entry.module)
    }

    /// Exact live identities available to this scope, including shadowed
    /// owners, inherited and promoted custody, and observation dependencies.
    /// This does not grant another scope's same-module bindings.
    pub fn scope_reachable_binding_ids(
        &self,
        tree: &ScopeTree,
        scope: ScopeId,
    ) -> Vec<SessionVarId> {
        let mut ids = self
            .scope_dependency_ids(tree, scope)
            .into_iter()
            .filter(|id| self.live.contains_key(id))
            .collect::<Vec<_>>();
        ids.sort_by_key(|id| id.raw());
        ids
    }

    fn scope_dependency_ids(&self, tree: &ScopeTree, scope: ScopeId) -> HashSet<SessionVarId> {
        if tree.is_live(scope) && self.has_local_membership(tree, scope) {
            if let Some(projected) = self.capturable_membership.get(&scope) {
                if self.membership_dependencies_current(scope, projected) {
                    return projected.retained.iter().copied().collect();
                }
            }
        }
        self.scope_dependency_ids_slow(tree, scope)
    }

    fn scope_dependency_ids_slow(&self, tree: &ScopeTree, scope: ScopeId) -> HashSet<SessionVarId> {
        if !tree.is_live(scope) {
            return HashSet::new();
        }
        let tip = self.tips.get(&scope);
        let owners = if tip.is_some() {
            vec![scope]
        } else {
            tree.lookup_chain(scope)
        };
        let own = owners
            .iter()
            .flat_map(|owner| self.owned.get(owner).into_iter().flat_map(HashSet::iter))
            .copied();
        let inherited = tip
            .into_iter()
            .flat_map(|tip| tip.visible.values().chain(tip.retained.iter()))
            .copied();
        let promoted = owners
            .iter()
            .flat_map(|owner| self.promoted.get(owner).into_iter().flat_map(HashSet::iter))
            .copied();
        self.dependency_closure(own)
            .into_iter()
            .chain(inherited)
            .chain(promoted)
            .collect()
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
