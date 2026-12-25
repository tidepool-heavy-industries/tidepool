//! The lexical graph is persistent. A capture is one edge to an immutable
//! record. Its *occurrence* under a live root gives it a distinct mutable
//! identity. Publishing a declaration does not enumerate paths through all
//! previous declarations.

use super::*;
use crate::prepared_program::SourceInstanceDomain as Domain;
use std::sync::Mutex;
use tidepool_repr::execution_schema::HomeCodeOwner;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct CaptureId {
    tip: BindingTipId,
    index: usize,
}

#[cfg(test)]
impl CaptureId {
    pub(super) fn new(tip: BindingTipId, index: usize) -> Self {
        Self { tip, index }
    }
    pub(super) fn tip(self) -> BindingTipId {
        self.tip
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuthoredSourceOrigin {
    // Empty means this domain, including a declaration's recursive references.
    // Owners issued together can refer to the same capture.
    pub(super) path: Arc<[CaptureId]>,
    pub(super) support: Option<Arc<FrozenDeclarationBindingSupport>>,
}

/// Lexical equality compares physical choices. A rollback needs the stronger
/// fact that the *installation* it made is still present. A later choice of
/// the same export gets a new allocation, while snapshots share the old one.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct SourceChoice(Arc<SourceLeaseKey>);

impl SourceChoice {
    pub(crate) fn key(&self) -> &SourceLeaseKey {
        &self.0
    }
    pub(super) fn same_installation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    #[cfg(test)]
    pub(super) fn fixture(key: SourceLeaseKey) -> Self {
        Self(Arc::new(key))
    }
}

impl std::borrow::Borrow<SourceLeaseKey> for SourceChoice {
    fn borrow(&self) -> &SourceLeaseKey {
        self.key()
    }
}

#[derive(Clone, Default)]
pub(super) struct SourceDomainRecord {
    pub(super) selected: HashTrieSetSync<SourceChoice>,
    pub(super) authored: HashTrieMapSync<HomeCodeOwner, AuthoredSourceOrigin>,
    pub(super) captures: HashTrieMapSync<CaptureId, Arc<Self>>,
}

type RecordId = *const SourceDomainRecord;
type Rebased = HashMap<(RecordId, RecordId, RecordId), Arc<SourceDomainRecord>>;

#[derive(Clone, Copy)]
enum Comparison {
    Equal,
    Subset,
}

impl PartialEq for SourceDomainRecord {
    fn eq(&self, other: &Self) -> bool {
        self.compare(other, Comparison::Equal)
    }
}
impl Eq for SourceDomainRecord {}

// A recursive Debug would print one copy per path through the graph.
impl std::fmt::Debug for SourceDomainRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceDomainRecord")
            .field("selected", &self.selected)
            .field("authored", &self.authored)
            .field("captures", &self.captures.size())
            .finish()
    }
}

/// Bidirectional addresses under one live root. The same path in two World
/// continuations has the same address. A lexical fork gets a new root. The
/// address book holds no code, lease, or native slot authority.
#[derive(Default)]
struct DomainPaths {
    slots: HashMap<(Domain, CaptureId), u64>,
    links: Vec<(Domain, CaptureId)>,
}

impl DomainPaths {
    fn child(&mut self, parent: Domain, edge: CaptureId) -> Domain {
        let slot = self.slots.entry((parent, edge)).or_insert_with(|| {
            self.links.push((parent, edge));
            self.links.len() as u64
        });
        parent.with_slot(*slot)
    }

    fn path(&self, root: Domain, mut domain: Domain) -> Option<Vec<CaptureId>> {
        let mut path = Vec::new();
        while domain != root {
            let slot = domain.slot_in(root)?.checked_sub(1)?;
            let (parent, edge) = self.links.get(usize::try_from(slot).ok()?)?;
            path.push(*edge);
            domain = *parent;
        }
        path.reverse();
        Some(path)
    }
}

#[derive(Clone)]
pub(crate) struct SourceSelectionView {
    pub(crate) current: Domain,
    pub(super) root: Arc<SourceDomainRecord>,
    paths: Arc<Mutex<DomainPaths>>,
}

impl PartialEq for SourceSelectionView {
    fn eq(&self, other: &Self) -> bool {
        self.current == other.current
            && (Arc::ptr_eq(&self.root, &other.root) || self.root == other.root)
    }
}

impl Eq for SourceSelectionView {}

impl std::fmt::Debug for SourceSelectionView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceSelectionView")
            .field("current", &self.current)
            .field("root", &self.root)
            .finish()
    }
}

impl SourceSelectionView {
    pub(super) fn for_scope(scope: ScopeId) -> Self {
        Self::new(Domain::for_scope(scope), Arc::default())
    }

    pub(super) fn new(current: Domain, root: Arc<SourceDomainRecord>) -> Self {
        Self {
            current,
            root,
            paths: Arc::default(),
        }
    }

    pub(super) fn fork(&self, id: BindingTipId) -> Self {
        Self::new(Domain::in_view(id, 0), self.root.clone())
    }

    fn path(&self, domain: Domain) -> Option<Vec<CaptureId>> {
        if domain == self.current {
            return Some(Vec::new());
        }
        self.paths.lock().unwrap().path(self.current, domain)
    }

    pub(crate) fn domain_for_owner(&self, caller: Domain, owner: &HomeCodeOwner) -> Option<Domain> {
        let record = self.root.follow(&self.path(caller)?)?;
        let Some(origin) = record.authored.get(owner) else {
            return Some(caller);
        };
        if origin.path.is_empty() {
            return Some(caller);
        }
        record.follow(&origin.path)?;
        let mut paths = self.paths.lock().unwrap();
        Some(
            origin
                .path
                .iter()
                .fold(caller, |parent, edge| paths.child(parent, *edge)),
        )
    }

    pub(crate) fn selected_in(&self, domain: Domain) -> Option<&HashTrieSetSync<SourceChoice>> {
        Some(&self.root.follow(&self.path(domain)?)?.selected)
    }

    // One lifetime for the root and each independently published branch.
    // Below a branch the tree is immutable except for per-path selections.
    pub(super) fn lifetimes(&self) -> Vec<Domain> {
        let mut result = Vec::with_capacity(self.root.captures.size() + 1);
        result.push(self.current);
        if !self.root.captures.is_empty() {
            let mut paths = self.paths.lock().unwrap();
            result.extend(
                self.root
                    .captures
                    .keys()
                    .map(|id| paths.child(self.current, *id)),
            );
        }
        result
    }

    pub(super) fn lifetime(&self, domain: Domain) -> Option<Domain> {
        let path = self.path(domain)?;
        self.root.follow(&path)?;
        Some(match path.first() {
            None => self.current,
            Some(first) => self.paths.lock().unwrap().child(self.current, *first),
        })
    }

    fn selected_mut(&mut self, domain: Domain) -> Option<&mut HashTrieSetSync<SourceChoice>> {
        let path = self.path(domain)?;
        let mut record = &mut self.root;
        for edge in path {
            record = Arc::make_mut(record).captures.get_mut(&edge)?;
        }
        Some(&mut Arc::make_mut(record).selected)
    }

    pub(super) fn add(&mut self, domain: Domain, key: SourceLeaseKey) -> SourceChoice {
        let choice = SourceChoice(Arc::new(key));
        self.selected_mut(domain)
            .expect("source domain admitted")
            .insert_mut(choice.clone());
        choice
    }

    pub(super) fn remove(&mut self, domain: Domain, key: &SourceLeaseKey) {
        self.selected_mut(domain)
            .expect("source domain admitted")
            .remove_mut(key);
    }

    pub(super) fn remove_everywhere(&mut self, key: &SourceLeaseKey) {
        self.root = self.root.without(key, &mut HashMap::new());
    }

    /// Rebase the actual private edits over the latest public graph. Unchanged
    /// subgraphs retain the other side's exact selections and shared storage.
    pub(super) fn compose_private_delta(
        latest: &Self,
        admitted: &Self,
        completed: &Self,
    ) -> Result<Self, BindingPromotionError> {
        if completed == admitted || completed == latest {
            return Ok(latest.clone());
        }
        // Equal visible keys can have different rollback receipts. Only an
        // untouched public root can be replaced wholesale by the private one.
        if latest.current == admitted.current && Arc::ptr_eq(&latest.root, &admitted.root) {
            return Ok(completed.clone());
        }
        if latest.current != admitted.current
            && completed.current == admitted.current
            && completed.root.compare(&admitted.root, Comparison::Subset)
        {
            return Ok(latest.clone());
        }
        if latest.current != admitted.current || completed.current != admitted.current {
            return Err(BindingPromotionError::ConflictingSourceOrigin);
        }
        Ok(Self {
            root: latest.root.with_private_edits(
                &admitted.root,
                &completed.root,
                &mut Rebased::new(),
            )?,
            ..latest.clone()
        })
    }
}

/// The new references and exactly the captured subtrees they name are
/// installed together. Only a committed publication consumes the tip.
pub(super) struct PreparedCapture {
    pub(super) next_tip: u64,
    roots: HashMap<CaptureId, Arc<SourceDomainRecord>>,
    origins: HashMap<HomeCodeOwner, AuthoredSourceOrigin>,
}

impl PreparedCapture {
    pub(super) fn records(&self) -> impl Iterator<Item = &SourceDomainRecord> {
        SourceDomainRecord::distinct_records(self.roots.values())
    }

    pub(super) fn attach(
        &self,
        selection: &mut SourceSelectionView,
    ) -> Result<(), BindingPromotionError> {
        if self.roots.is_empty() {
            return Ok(());
        }
        let root = Arc::make_mut(&mut selection.root);
        for (id, record) in &self.roots {
            if root.captures.contains_key(id) {
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
            root.captures.insert_mut(*id, record.clone());
        }
        for (owner, origin) in &self.origins {
            root.authored.insert_mut(owner.clone(), origin.clone());
        }
        Ok(())
    }
}

impl SourceDomainRecord {
    pub(super) fn follow(self: &Arc<Self>, path: &[CaptureId]) -> Option<&Arc<Self>> {
        path.iter()
            .try_fold(self, |record, edge| record.captures.get(edge))
    }

    /// Physical custody and consistency are properties of each unique record.
    /// Walking every path visits the same frozen choices exponentially often.
    pub(super) fn distinct_records<'a>(
        roots: impl IntoIterator<Item = &'a Arc<Self>>,
    ) -> impl Iterator<Item = &'a Self> {
        let mut seen = HashSet::new();
        let mut pending = roots
            .into_iter()
            .filter(|record| seen.insert(Arc::as_ptr(record)))
            .collect::<Vec<_>>();
        std::iter::from_fn(move || {
            let record = pending.pop()?;
            pending.extend(
                record
                    .captures
                    .values()
                    .filter(|child| seen.insert(Arc::as_ptr(child))),
            );
            Some(record.as_ref())
        })
    }

    /// A retracted owner can also occur in later captures in the same
    /// scope. Preserve all aliases while withdrawing it from this view only.
    fn without(
        self: &Arc<Self>,
        key: &SourceLeaseKey,
        visited: &mut HashMap<*const Self, Arc<Self>>,
    ) -> Arc<Self> {
        let id = Arc::as_ptr(self);
        if let Some(after) = visited.get(&id) {
            return after.clone();
        }
        let mut after = self.clone();
        if self.selected.contains(key) {
            Arc::make_mut(&mut after).selected.remove_mut(key);
        }
        for (edge, child) in self.captures.iter() {
            let update = child.without(key, visited);
            if !Arc::ptr_eq(&update, child) {
                Arc::make_mut(&mut after).captures.insert_mut(*edge, update);
            }
        }
        visited.insert(id, after.clone());
        after
    }

    /// Copy the minimal set of requested subtrees. If an accepted root also
    /// contains another accepted root, both names still reach the same path.
    pub(super) fn capture(
        self: &Arc<Self>,
        tip: BindingTipId,
        owners: &[HomeCodeOwner],
    ) -> Result<PreparedCapture, BindingPromotionError> {
        let mut capture = PreparedCapture {
            next_tip: tip
                .0
                .checked_add(1)
                .ok_or(BindingPromotionError::UnverifiableSourceSelection)?,
            roots: HashMap::new(),
            origins: HashMap::new(),
        };
        let mut requested = owners
            .iter()
            .map(|owner| {
                self.authored
                    .get(owner)
                    .map(|origin| (owner, origin))
                    .ok_or(BindingPromotionError::MissingSourceDomain)
            })
            .collect::<Result<Vec<_>, _>>()?;
        requested.sort_unstable_by(|(_, a), (_, b)| a.path.cmp(&b.path));
        let mut previous: Option<(&[CaptureId], CaptureId)> = None;
        for (owner, origin) in requested {
            let (prefix, edge) = match previous {
                Some((prefix, edge)) if origin.path.starts_with(prefix) => (prefix, edge),
                _ => {
                    let source = self
                        .follow(&origin.path)
                        .ok_or(BindingPromotionError::MissingSourceDomain)?;
                    let edge = CaptureId {
                        tip,
                        index: capture.roots.len(),
                    };
                    capture.roots.insert(edge, source.clone());
                    previous = Some((&origin.path, edge));
                    (&*origin.path, edge)
                }
            };
            let path = std::iter::once(edge)
                .chain(origin.path[prefix.len()..].iter().copied())
                .collect();
            capture.origins.insert(
                owner.clone(),
                AuthoredSourceOrigin {
                    path,
                    support: origin.support.clone(),
                },
            );
        }
        Ok(capture)
    }

    fn with_private_edits(
        self: &Arc<Self>,
        before: &Arc<Self>,
        completed: &Arc<Self>,
        rebased: &mut Rebased,
    ) -> Result<Arc<Self>, BindingPromotionError> {
        let inputs = (
            Arc::as_ptr(self),
            Arc::as_ptr(before),
            Arc::as_ptr(completed),
        );
        if let Some(record) = rebased.get(&inputs) {
            return Ok(record.clone());
        }
        if completed == before || completed == self {
            return Ok(self.clone());
        }
        if Arc::ptr_eq(self, before) {
            return Ok(completed.clone());
        }
        let mut record = self.as_ref().clone();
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
                tracing::warn!(target: "tidepool_codegen::source_selection", reason = "authored_origin_diverged", ?owner, admitted = ?before.map(|origin| &origin.path), completed = ?after.map(|origin| &origin.path), latest = ?current.map(|origin| &origin.path), "private source delta refused");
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
        if !before.captures.ptr_eq(&completed.captures) {
            let mut changed = before
                .captures
                .keys()
                .chain(completed.captures.keys())
                .copied()
                .collect::<Vec<_>>();
            changed.sort_unstable();
            changed.dedup();
            for edge in changed {
                let old = before.captures.get(&edge);
                let new = completed.captures.get(&edge);
                let latest = self.captures.get(&edge);
                if old == new || latest == new {
                    continue;
                }
                match (old, latest, new) {
                    (Some(base), Some(public), Some(private)) => {
                        let child = public.with_private_edits(base, private, rebased)?;
                        record.captures.insert_mut(edge, child);
                    }
                    (None, None, Some(child)) => {
                        record.captures.insert_mut(edge, child.clone());
                    }
                    (Some(base), Some(public), None) if base == public => {
                        record.captures.remove_mut(&edge);
                    }
                    (Some(base), None, Some(private))
                        if private.compare(base, Comparison::Subset) => {}
                    _ => return Err(BindingPromotionError::ConflictingSourceOrigin),
                }
            }
        }
        for origin in record.authored.values() {
            if origin
                .path
                .iter()
                .try_fold(&record, |node, step| {
                    node.captures.get(step).map(Arc::as_ref)
                })
                .is_none()
            {
                return Err(BindingPromotionError::ConflictingSourceOrigin);
            }
        }
        let result = Arc::new(record);
        rebased.insert(inputs, result.clone());
        Ok(result)
    }

    /// Independently edited branches can be structurally identical despite
    /// having no nodes in common. Compare each pair once, even after rollback.
    fn compare(&self, other: &Self, relation: Comparison) -> bool {
        let mut pending = vec![(self, other)];
        let mut seen = HashSet::new();
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right) {
                continue;
            }
            let matches = match relation {
                Comparison::Equal => {
                    left.selected == right.selected
                        && left.authored == right.authored
                        && left.captures.size() == right.captures.size()
                }
                Comparison::Subset => {
                    left.selected.is_subset(&right.selected)
                        && left
                            .authored
                            .iter()
                            .all(|(owner, origin)| right.authored.get(owner) == Some(origin))
                }
            };
            if !matches {
                return false;
            }
            if left.captures.ptr_eq(&right.captures) {
                continue;
            }
            for (id, child) in left.captures.iter() {
                let Some(other_child) = right.captures.get(id) else {
                    return false;
                };
                if !Arc::ptr_eq(child, other_child)
                    && seen.insert((Arc::as_ptr(child), Arc::as_ptr(other_child)))
                {
                    pending.push((child.as_ref(), other_child.as_ref()));
                }
            }
        }
        true
    }
}

/// A physical key has one table-issued descriptor, even when many captures
/// select it. A native binding has one instance *per record*, never per scope.
pub(crate) struct CheckedNativeSelection<'a> {
    pub(crate) view: SourceSelectionView,
    pub(crate) leases: HashMap<SourceLeaseKey, &'a NativeInstanceLease>,
}

impl SourceSelectionView {
    pub(super) fn check<'a>(
        &self,
        mut resolve: impl FnMut(&SourceLeaseKey) -> Option<&'a NativeInstanceLease>,
    ) -> Result<CheckedNativeSelection<'a>, BindingPromotionError> {
        let mut leases = HashMap::new();
        let mut anchors = HashMap::new();
        for record in SourceDomainRecord::distinct_records([&self.root]) {
            anchors.clear();
            for key in record.selected.iter().map(SourceChoice::key) {
                let token = match leases.entry(key.clone()) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let lease = resolve(key)
                            .ok_or(BindingPromotionError::MissingOrForeignSourceInstance)?;
                        if SourceLeaseKey::of(lease) != *key {
                            return Err(BindingPromotionError::MissingOrForeignSourceInstance);
                        }
                        *entry.insert(lease)
                    }
                };
                let binding = token.binding_key();
                if let Some(old) = anchors.insert(binding, token.instance()) {
                    if old != token.instance() {
                        tracing::warn!(target: "tidepool_codegen::source_selection", reason = "native_binding_instance_diverged", current = ?self.current, ?binding, expected_instance = ?old, observed_instance = ?token.instance(), "native source selection refused");
                        return Err(BindingPromotionError::ConflictingSourceOrigin);
                    }
                }
            }
        }
        Ok(CheckedNativeSelection {
            view: self.clone(),
            leases,
        })
    }
}
