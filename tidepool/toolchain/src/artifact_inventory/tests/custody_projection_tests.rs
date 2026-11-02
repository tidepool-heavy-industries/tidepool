use super::*;

// The oracle combines issued facts as sets. It neither reconstructs an
// ArtifactView nor calls either custody/selection merge implementation.
fn assert_custody_union(left: &ArtifactView, right: &ArtifactView, actual: &ArtifactView) {
    let left = left.capture_graph_selection();
    let right = right.capture_graph_selection();
    let actual = actual.capture_graph_selection();
    let roots = left.roots.iter().copied().collect::<BTreeSet<_>>();
    let custody = left
        .custody_roots
        .iter()
        .chain(&right.custody_roots)
        .copied()
        .chain(
            right
                .roots
                .iter()
                .copied()
                .filter(|root| !roots.contains(root)),
        )
        .collect::<BTreeSet<_>>();
    let bindings = left
        .bindings
        .iter()
        .chain(&right.bindings)
        .copied()
        .collect::<BTreeSet<_>>();
    assert_eq!(actual.namespace, left.namespace);
    assert_eq!(actual.roots.into_iter().collect::<BTreeSet<_>>(), roots);
    assert_eq!(
        actual.custody_roots.into_iter().collect::<BTreeSet<_>>(),
        custody
    );
    assert_eq!(
        actual.bindings.into_iter().collect::<BTreeSet<_>>(),
        bindings
    );
    assert_eq!(
        actual.native_groups.into_iter().collect::<BTreeSet<_>>(),
        left.native_groups
            .into_iter()
            .chain(right.native_groups)
            .collect::<BTreeSet<_>>()
    );
}

#[test]
fn custody_histories_preserve_exact_frontiers_without_rewalking_issued_graphs() {
    for width in [1, 8, 32] {
        for cross_inventory in [false, true] {
            let inventory = ArtifactInventory::default();
            let shared = Arc::new(entry("CustodyShared", &[]));
            let receiver_entry = Arc::new(entry("CustodyReceiver", &["CustodyShared"]));
            let receiver_id = receiver_entry.descriptor.id;
            let issued = inventory
                .admit_shared(
                    &inventory.empty_view(),
                    vec![shared.clone(), receiver_entry],
                )
                .unwrap();
            // Explicit custody can overlap a selected root and must survive.
            let roots = issued.roots().to_vec();
            let overlapping = inventory.retain(roots.clone(), roots, vec![], vec![]);
            let mut current = issued
                .retain_projected_materializations(overlapping)
                .unwrap();
            let receiver = Arc::downgrade(&current.lease.payloads[&receiver_id]);
            let mut branches = Vec::new();
            let mut leaves = Vec::new();
            let mut excluded = Vec::new();
            for index in 0..width {
                let branch_inventory = if cross_inventory {
                    ArtifactInventory::default()
                } else {
                    inventory.clone()
                };
                let leaf = Arc::new(entry(&format!("CustodyBranch{index}"), &["CustodyShared"]));
                let leaf_id = leaf.descriptor.id;
                let sibling = Arc::new(entry(&format!("CustodyExcluded{index}"), &[]));
                let sibling_id = sibling.descriptor.id;
                let broad = branch_inventory
                    .admit_shared(
                        &branch_inventory.empty_view(),
                        vec![shared.clone(), leaf, sibling],
                    )
                    .unwrap();
                excluded.push(Arc::downgrade(&broad.lease.payloads[&sibling_id]));
                let branch = broad.select_roots(vec![leaf_id]).unwrap();
                leaves.push(Arc::downgrade(&branch.lease.payloads[&leaf_id]));
                drop(broad);
                assert!(excluded.last().unwrap().upgrade().is_none());
                branches.push(branch);
            }
            drop(issued);
            let original_namespace = current.namespace();
            // Repeated identical acquisitions and overlapping independent scopes
            // enter the same production boundary, in both contribution orders.
            for index in (0..width).chain((0..width).rev()).chain(0..width) {
                let incoming = &branches[index];
                current.entries();
                incoming.entries();
                let before = inventory.metrics().graph_visits;
                let next = current.retain_custody(incoming).unwrap();
                let work = inventory.metrics().graph_visits - before;
                assert_eq!(
                    work, 0,
                    "already-issued custody must not expand an intermediate inventory view"
                );
                assert_custody_union(&current, incoming, &next);
                assert_eq!(next.namespace(), original_namespace);
                let expected_payloads = current
                    .lease
                    .payloads
                    .keys()
                    .chain(incoming.lease.payloads.keys())
                    .copied()
                    .collect::<BTreeSet<_>>();
                assert_eq!(
                    next.lease.payloads.keys().copied().collect::<BTreeSet<_>>(),
                    expected_payloads
                );
                assert!(next.lease.materialization_sources.is_empty());
                assert!(next.lease.materialization.parents.is_empty());
                current = next;
            }
            assert_eq!(current.lease.payloads.len(), width + 2);
            drop(branches);
            drop(shared);
            assert!(receiver.upgrade().is_some());
            assert!(leaves.iter().all(|leaf| leaf.upgrade().is_some()));
            assert!(excluded.iter().all(|leaf| leaf.upgrade().is_none()));
            let packet = current.capture_graph_selection();
            let recovered_inventory = ArtifactInventory::default();
            let recovered = recovered_inventory
                .recover_selection(
                    &recovered_inventory.empty_view(),
                    current.entries(),
                    &packet,
                    &current.binding_dependencies(),
                )
                .unwrap();
            assert_eq!(recovered.capture_graph_selection(), packet);
            drop(recovered);
            drop(current);
            assert!(receiver.upgrade().is_none());
            assert!(leaves.iter().all(|leaf| leaf.upgrade().is_none()));
            assert_eq!(inventory.node_count(), 0);
        }
    }
}

#[test]
fn custody_merge_preserves_selected_source_acquisition_for_equal_payloads() {
    let (_fixture, cold, fresh) = issued_source_admission_pair();
    let id = cold.descriptor.id;
    assert_eq!(id, fresh.descriptor.id);
    let ArtifactPayload::Original(fresh_product) = &fresh.payload else {
        unreachable!()
    };
    let source = Arc::clone(fresh_product.source_admission().unwrap().evidence());
    for fresh_receiver in [false, true] {
        let left_inventory = ArtifactInventory::default();
        let right_inventory = ArtifactInventory::default();
        let (left_entry, right_entry) = if fresh_receiver {
            (fresh.clone(), cold.clone())
        } else {
            (cold.clone(), fresh.clone())
        };
        let left = left_inventory
            .admit(&left_inventory.empty_view(), vec![left_entry])
            .unwrap();
        let right = right_inventory
            .admit(&right_inventory.empty_view(), vec![right_entry])
            .unwrap();
        let expected_namespace = left.namespace();
        let held = Arc::clone(&left.lease.payloads[&id]);
        let actual = left.retain_custody(&right).unwrap();
        assert_custody_union(&left, &right, &actual);
        let ArtifactPayload::Original(product) = &actual.lease.payloads[&id].payload else {
            unreachable!()
        };
        assert_eq!(product.source_admission().is_some(), fresh_receiver);
        if fresh_receiver {
            assert!(Arc::ptr_eq(
                product.source_admission().unwrap().evidence(),
                &source
            ));
        }
        assert!(Arc::ptr_eq(&actual.lease.payloads[&id], &held));
        drop(left);
        drop(right);
        assert_eq!(actual.namespace(), expected_namespace);
    }
}

#[test]
fn custody_merge_rejects_foreign_corrupt_proofs_without_changing_receiver() {
    let issuer = ArtifactInventory::default();
    let base = issuer
        .admit(&issuer.empty_view(), vec![entry("CustodyProofBase", &[])])
        .unwrap();
    let live = issuer
        .admit(
            &base,
            vec![entry("CustodyProofChild", &["CustodyProofBase"])],
        )
        .unwrap();
    let inventory = ArtifactInventory::default();
    let receiver = inventory.empty_view().retain_custody(&live).unwrap();
    let expected = receiver.capture_graph_selection();
    for missing in [false, true] {
        let mut selection = live.selection_snapshot().as_ref().clone();
        if missing {
            selection.scopes.remove(&base.roots()[0].selection());
        } else {
            let scope = live
                .namespace()
                .values()
                .find(|binding| binding.selection != base.roots()[0].selection())
                .unwrap()
                .selection;
            let mut proof = selection.scopes[&scope].proof().as_ref().clone();
            proof.dependencies.clear();
            selection
                .scopes
                .insert(scope, ImmutableScopeProofRef::from_issued(Arc::new(proof)));
        }
        // Corrupt raw immutable evidence at the receiving validation boundary;
        // no production issuer or authority constructor is added.
        let corrupted = ArtifactView::from_custody(Arc::new(ViewLease {
            admission_roots: live.lease.admission_roots.clone(),
            selection: Arc::new(selection),
            payloads: live.lease.payloads.clone(),
            acquired_owner_counts: live.lease.acquired_owner_counts.clone(),
            inventory: live.lease.inventory.clone(),
            materialization_sources: live.lease.materialization_sources.clone(),
            materialization: live.lease.materialization.clone(),
        }));
        let receiving = if missing {
            ArtifactInventory::default().empty_view()
        } else {
            receiver.clone()
        };
        let before = receiving.capture_graph_selection();
        assert!(receiving.retain_custody(&corrupted).is_err());
        assert_eq!(receiving.capture_graph_selection(), before);
        assert_eq!(receiver.capture_graph_selection(), expected);
        assert_eq!(live.entries().len(), 2);
    }
}

#[test]
fn custody_merge_cancellation_releases_partial_receiver_and_can_retry() {
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerTransactionCancellation,
        CompilerTransactionClose,
    };
    let inventory = ArtifactInventory::default();
    let incoming = inventory
        .admit(&inventory.empty_view(), vec![entry("CustodyBusy", &[])])
        .unwrap();
    let receiver = inventory.empty_view();
    let expected = receiver.capture_graph_selection();
    let held = incoming.lease.materialization.cache.lock().unwrap();
    let cancellation = CompilerTransactionCancellation::new();
    let (entered, observed) = std::sync::mpsc::channel();
    let (finished, received) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let cancellation_worker = cancellation.clone();
        let cache = Arc::clone(&incoming.lease.materialization.cache);
        let receiver = &receiver;
        let incoming = &incoming;
        scope.spawn(move || {
            let _observation = MaterializationWaitObserver::install(&cache, entered);
            finished
                .send(with_compiler_transaction_cancellable(
                    cancellation_worker,
                    |_| {},
                    || receiver.retain_custody(incoming).map(|_| ()),
                ))
                .unwrap();
        });
        let boundary = observed.recv_timeout(std::time::Duration::from_secs(5));
        cancellation.cancel();
        let outcome = received.recv_timeout(std::time::Duration::from_secs(5));
        let settled = outcome.is_ok();
        assert!(held.is_empty());
        drop(held);
        let result = outcome
            .or_else(|_| received.recv_timeout(std::time::Duration::from_secs(5)))
            .unwrap();
        assert!(
            boundary.is_ok(),
            "actual inherited materialization wait was not reached"
        );
        assert!(
            settled,
            "cancelled custody merge waited for unrelated producer release"
        );
        assert!(
            matches!(result.action, Err(CompileError::Io(error)) if error.kind() == std::io::ErrorKind::Interrupted)
        );
        assert_eq!(result.close, CompilerTransactionClose::NotStarted);
    });
    assert_eq!(receiver.capture_graph_selection(), expected);
    let retried = receiver.retain_custody(&incoming).unwrap();
    assert_custody_union(&receiver, &incoming, &retried);
    assert!(incoming
        .lease
        .materialization
        .cache
        .lock()
        .unwrap()
        .is_empty());
}
