//! Ordered custody growth without publishing an intermediate view per operand.
use super::*;
use crate::declaration_context::RetainedArtifactMaterialization;
use crate::host_work::{HostWorkBatch, HostWorkCounter};

/// Each push completes the same validation and physical projection as a binary
/// custody merge. Only immutable topology is shared across pushes. A refusal
/// consumes the assembly; no partially validated view can escape.
pub(crate) struct OrderedCustodyAssembly {
    receiver: ArtifactView,
    prefix: Option<CustodyPrefix>,
}

struct CustodyPrefix {
    selection: ExactSelectionSnapshot,
    nodes: imbl::OrdSet<InventoryNodeKey>,
    payloads: imbl::OrdMap<ArtifactId, Arc<ArtifactEntry>>,
    selected_groups: BTreeSet<NativeGroupBinding>,
    physical: Vec<Arc<RetainedArtifactMaterialization>>,
    // Retained leases keep the address keys valid for this operation. A hit
    // skips topology only, never payload validation or mutable physical caches.
    topology_owners: BTreeMap<usize, Arc<ViewLease>>,
}

impl ArtifactView {
    /// A retained publication must be reopenable from the receiver's own
    /// snapshot. Its birth contributes custody, never roles or native demand.
    pub(super) fn retain_publication_birth(&self, birth: &Self) -> Result<Self, CompileError> {
        let issued = birth.selection_snapshot();
        let current = self.selection_snapshot();
        if Arc::ptr_eq(&self.lease, &birth.lease) {
            return Ok(self.clone());
        }
        if Arc::ptr_eq(&self.lease.inventory.0, &birth.lease.inventory.0) {
            let state = self.lease.inventory.0.lock().expect("inventory lock");
            let owned = &self.read_projection(&state).nodes;
            if issued
                .roots
                .keys()
                .chain(issued.custody_roots.keys())
                .all(|root| owned.contains(root))
                && issued
                    .scopes
                    .iter()
                    .all(|(scope, proof)| current.scopes.get(scope) == Some(proof))
                && birth
                    .lease
                    .payloads
                    .keys()
                    .all(|id| self.lease.payloads.contains_key(id))
            {
                return Ok(self.clone());
            }
        }
        let mut assembly = OrderedCustodyAssembly::begin(self)?.push(birth)?;
        let prefix = assembly.prefix.as_mut().expect("pushed publication birth");
        // Ordinary custody follows reachable edges. A publication also commits
        // opaque native evidence, including scopes and payloads beyond those edges.
        for source in [self, birth] {
            for (scope, proof) in &source.lease.selection.scopes {
                prefix
                    .selection
                    .scopes
                    .entry(*scope)
                    .or_insert_with(|| proof.clone());
            }
            for (id, entry) in &source.lease.payloads {
                prefix
                    .payloads
                    .entry(*id)
                    .or_insert_with(|| Arc::clone(entry));
            }
        }
        assembly.finish()
    }
}

impl OrderedCustodyAssembly {
    pub(crate) fn begin(receiver: &ArtifactView) -> Result<Self, CompileError> {
        Ok(Self {
            receiver: receiver.clone(),
            prefix: None,
        })
    }

    pub(crate) fn push(mut self, incoming: &ArtifactView) -> Result<Self, CompileError> {
        let mut work = HostWorkBatch::new([
            HostWorkCounter::OrderedCustodyPush,
            HostWorkCounter::OrderedCustodyTopologyVisit,
            HostWorkCounter::OrderedCustodyTopologyReuse,
            HostWorkCounter::ScopeProofWalkVisit,
            HostWorkCounter::ScopeProofRootVisit,
            HostWorkCounter::ScopeProofVisit,
            HostWorkCounter::ScopeProofDuplicateVisit,
            HostWorkCounter::ScopeProofCachedAncestorVisit,
        ]);
        work.add(HostWorkCounter::OrderedCustodyPush, 1);
        self.receiver.validate_issued_merge(incoming)?;
        let previous = self
            .prefix
            .as_ref()
            .map_or(&self.receiver.lease.payloads, |prefix| &prefix.payloads);
        for (id, entry) in &incoming.lease.payloads {
            if let Some(previous) = previous.get(id) {
                ArtifactEntry::retain_identical(previous, entry).map_err(|mut error| {
                    if let CompileError::ArtifactInventory(inventory) = &mut error {
                        if let Some(ArtifactOwnerConflictEvidence::Metadata { selected, .. }) =
                            &mut inventory.owner_conflict
                        {
                            let receiving = self.receiver.contains_namespace_artifact(*id);
                            *selected = Some((
                                receiving,
                                incoming.contains_namespace_artifact(*id),
                                receiving,
                            ));
                        }
                    }
                    error
                })?;
            }
        }
        let namespace_entries = self
            .receiver
            .lease
            .selection
            .namespace
            .keys()
            .map(|id| (*id, Arc::clone(&previous[id])))
            .collect();
        {
            let state = self
                .receiver
                .lease
                .inventory
                .0
                .lock()
                .expect("inventory lock");
            SelectedInterfaces::new(&state, &namespace_entries, &BTreeSet::new())?;
        }

        let first = self.prefix.is_none();
        if first {
            let roots = self.receiver.roots();
            let custody = self.receiver.custody_roots();
            let state = self
                .receiver
                .lease
                .inventory
                .0
                .lock()
                .expect("inventory lock");
            let selection = selection_snapshot_for_lease(
                &state,
                &self.receiver.namespace(),
                &roots,
                &custody,
                &[],
            );
            let nodes = self.receiver.retained_nodes(&state).clone();
            drop(state);
            let ids = nodes
                .iter()
                .map(|node| node.artifact())
                .collect::<BTreeSet<_>>();
            self.prefix = Some(CustodyPrefix {
                selection: selection.as_ref().clone(),
                nodes,
                payloads: self
                    .receiver
                    .lease
                    .payloads
                    .iter()
                    .filter(|(id, _)| ids.contains(id))
                    .map(|(id, entry)| (*id, Arc::clone(entry)))
                    .collect(),
                selected_groups: self
                    .receiver
                    .selected_native_binding_rows()
                    .1
                    .into_iter()
                    .collect(),
                physical: Vec::new(),
                topology_owners: BTreeMap::new(),
            });
        }
        let prefix = self.prefix.as_mut().expect("initialized custody prefix");
        let mut state = self
            .receiver
            .lease
            .inventory
            .0
            .lock()
            .expect("inventory lock");
        if !Arc::ptr_eq(
            &self.receiver.lease.inventory.0,
            &incoming.lease.inventory.0,
        ) {
            let proofs = scope_proof::prepare_issued_install(
                &state,
                incoming
                    .lease
                    .selection
                    .scopes
                    .iter()
                    .filter(|(scope, _)| !state.selection_plans.contains_key(*scope))
                    .map(|(_, proof)| proof.clone()),
            )?;
            scope_proof::install(&mut state, proofs);
        }
        let identity = Arc::as_ptr(&incoming.lease) as usize;
        if prefix.topology_owners.contains_key(&identity) {
            work.add(HostWorkCounter::OrderedCustodyTopologyReuse, 1);
        } else {
            let mut seeds = Vec::new();
            for root in incoming
                .lease
                .selection
                .custody_roots
                .keys()
                .copied()
                .chain(
                    incoming
                        .lease
                        .selection
                        .roots
                        .keys()
                        .copied()
                        .filter(|root| !prefix.selection.roots.contains_key(root)),
                )
            {
                if !prefix.selection.custody_roots.contains_key(&root) {
                    prefix.selection.custody_roots.insert(root, ());
                    seeds.push(root);
                }
            }
            let mut scopes = seeds
                .iter()
                .map(|node| node.selection())
                .collect::<Vec<_>>();
            work.add(HostWorkCounter::ScopeProofWalkVisit, 1);
            work.add(HostWorkCounter::ScopeProofRootVisit, scopes.len() as u64);
            while let Some(scope) = scopes.pop() {
                crate::host_work::checkpoint()?;
                work.add(HostWorkCounter::ScopeProofVisit, 1);
                if prefix.selection.scopes.contains_key(&scope) {
                    work.add(HostWorkCounter::ScopeProofDuplicateVisit, 1);
                    continue;
                }
                let proof = state.selection_plans[&scope].clone();
                work.add(
                    HostWorkCounter::ScopeProofCachedAncestorVisit,
                    proof.direct_ancestors().len() as u64,
                );
                scopes.extend(proof.direct_ancestors().iter().copied());
                prefix.selection.scopes.insert(scope, proof);
            }
            // The complete scoped key distinguishes equal payloads with
            // different canonical children and exact native group issuers.
            while let Some(node) = seeds.pop() {
                crate::host_work::checkpoint()?;
                work.add(HostWorkCounter::OrderedCustodyTopologyVisit, 1);
                if prefix.nodes.contains(&node) {
                    continue;
                }
                prefix.nodes.insert(node);
                let proof = prefix.selection.scopes[&node.selection()].proof();
                assert!(
                    proof.nodes.binary_search(&node).is_ok(),
                    "issued custody node"
                );
                let start = proof
                    .dependencies
                    .partition_point(|(source, _, _)| *source < node);
                seeds.extend(
                    proof.dependencies[start..]
                        .iter()
                        .take_while(|(source, _, _)| *source == node)
                        .map(|(_, target, _)| *target),
                );
                let id = node.artifact();
                if !prefix.payloads.contains_key(&id) {
                    prefix.payloads.insert(
                        id,
                        Arc::clone(
                            incoming
                                .lease
                                .payloads
                                .get(&id)
                                .expect("issued payload custody"),
                        ),
                    );
                }
            }
            prefix
                .topology_owners
                .insert(identity, Arc::clone(&incoming.lease));
        }
        drop(state);

        // Each physical prefix is observable. Reusing the original operand
        // list, or remembering cache visits across pushes, changes A→B→A.
        if !prefix.nodes.is_empty() {
            let mut physical = std::mem::take(&mut prefix.physical);
            let mut visited = BTreeSet::new();
            if first {
                self.receiver
                    .collect_materializations(&mut physical, &mut visited)?;
            }
            incoming.collect_materializations(&mut physical, &mut visited)?;
            if !physical.is_empty() {
                prefix.physical =
                    RetainedArtifactMaterialization::select_custody_inputs_for_artifacts(
                        &physical,
                        &prefix.payloads,
                        &prefix.selected_groups,
                    )?;
            }
        }
        Ok(self)
    }

    pub(crate) fn finish(self) -> Result<ArtifactView, CompileError> {
        let Some(prefix) = self.prefix else {
            return Ok(self.receiver);
        };
        crate::host_work::record_host_work(HostWorkCounter::OrderedCustodyFinish, 1);
        let ids = prefix.payloads.keys().copied().collect();
        let lease = ViewLease::from_issued_draft(
            ViewDraft {
                selection: Arc::new(prefix.selection),
                inventory: self.receiver.lease.inventory.clone(),
                parents: vec![],
                issuing_payloads: prefix.payloads.into_iter().collect(),
                materialization_parents: prefix.physical,
                materialization: Mutex::new(BTreeMap::new()),
            },
            ids,
        );
        // Pushes change custody only. The receiver's typed executable closure
        // remains valid even when an incoming scope uses the same payloads.
        if let Some(selected) = self.receiver.lease.membership.selected_nodes.get() {
            lease
                .membership
                .selected_nodes
                .set(selected.clone())
                .expect("fresh custody");
        }
        Ok(ArtifactView::from_custody_with_nodes(lease, prefix.nodes))
    }
}
