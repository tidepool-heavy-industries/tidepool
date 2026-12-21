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
fn custody_histories_preserve_exact_frontiers_and_release() {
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
                let next = current.retain_custody(incoming).unwrap();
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
        let actual = OrderedCustodyAssembly::begin(&left)
            .unwrap()
            .push(&right)
            .unwrap()
            .push(&left)
            .unwrap()
            .finish()
            .unwrap();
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
            membership: Arc::default(),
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
        let prefix = receiving
            .inventory()
            .admit(
                &receiving.inventory().empty_view(),
                vec![entry("ValidBeforeCorruption", &[])],
            )
            .unwrap();
        let assembly = OrderedCustodyAssembly::begin(&receiving)
            .unwrap()
            .push(&prefix)
            .unwrap();
        assert!(assembly.push(&corrupted).is_err());
        // Invalid incoming proof is checked before a cooperative cancellation
        // point, both at entry and after a previously accepted prefix.
        for accepted_prefix in [false, true] {
            use tidepool_extract_cmd::{
                with_compiler_transaction_cancellable, CompilerTransactionCancellation,
                CompilerTransactionClose,
            };
            let assembly = accepted_prefix.then(|| {
                OrderedCustodyAssembly::begin(&receiving)
                    .unwrap()
                    .push(&prefix)
                    .unwrap()
            });
            let cancellation = CompilerTransactionCancellation::new();
            cancellation.cancel();
            let refused = with_compiler_transaction_cancellable(
                cancellation,
                |_| {},
                || {
                    let assembly = match assembly {
                        Some(assembly) => assembly,
                        None => OrderedCustodyAssembly::begin(&receiving)?,
                    };
                    assembly.push(&corrupted).map(|_| ())
                },
            );
            assert!(
                matches!(refused.action, Err(CompileError::ExtractFailed(_))),
                "invalid immutable proof must refuse before cancellation; prefix={accepted_prefix}"
            );
            assert_eq!(refused.close, CompilerTransactionClose::NotStarted);
        }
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
    let prefix = inventory
        .admit(&inventory.empty_view(), vec![entry("CustodyPrefix", &[])])
        .unwrap();
    let prefix_owner = Arc::downgrade(&prefix.lease.payloads.values().next().unwrap());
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
        let prefix = &prefix;
        scope.spawn(move || {
            let _observation = MaterializationWaitObserver::install(&cache, entered);
            finished
                .send(with_compiler_transaction_cancellable(
                    cancellation_worker,
                    |_| {},
                    || {
                        OrderedCustodyAssembly::begin(receiver)?
                            .push(prefix)?
                            .push(incoming)?
                            .finish()
                            .map(|_| ())
                    },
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
    drop(prefix);
    assert!(
        prefix_owner.upgrade().is_none(),
        "cancelled assembly releases its accepted prefix"
    );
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

#[test]
fn ordered_custody_batch_matches_independent_union_and_releases_overlapping_history() {
    for width in [0, 1, 8, 32] {
        let inventory = ArtifactInventory::default();
        let receiver = inventory
            .admit(&inventory.empty_view(), vec![entry("BatchReceiver", &[])])
            .unwrap();
        let initial = receiver.capture_graph_selection();
        let mut expected_bindings = initial.bindings.iter().copied().collect::<BTreeSet<_>>();
        let roots = initial.roots.iter().copied().collect::<BTreeSet<_>>();
        let mut expected_custody = initial
            .custody_roots
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        let mut inputs = Vec::new();
        let mut weak = Vec::new();
        for index in 0..width {
            let issuer = ArtifactInventory::default();
            let view = issuer
                .admit(
                    &issuer.empty_view(),
                    vec![entry(&format!("BatchLeaf{index}"), &[])],
                )
                .unwrap();
            weak.extend(view.lease.payloads.values().map(Arc::downgrade));
            let graph = view.capture_graph_selection();
            expected_bindings.extend(graph.bindings);
            expected_custody.extend(graph.custody_roots);
            expected_custody.extend(graph.roots.into_iter().filter(|root| !roots.contains(root)));
            inputs.push(view);
        }
        let work = crate::host_work::HostWorkObservation::new();
        let actual = work.scope(|| {
            let mut assembly = OrderedCustodyAssembly::begin(&receiver).unwrap();
            for index in (0..width).chain((0..width).rev()).chain(0..width) {
                assembly = assembly.push(&inputs[index]).unwrap();
            }
            assembly.finish().unwrap()
        });
        if width == 0 {
            assert!(
                Arc::ptr_eq(&actual.lease, &receiver.lease),
                "empty assembly preserves its exact receiver"
            );
        }
        let graph = work.scope(|| {
            let graph = actual.capture_graph_selection();
            let reopened = ArtifactView::from_custody(Arc::clone(&actual.lease));
            assert_eq!(reopened.capture_graph_selection(), graph);
            assert!(reopened.selected_native_groups().is_empty());
            graph
        });
        assert_eq!(
            work.snapshot()
                .get(crate::host_work::HostWorkCounter::ExactSelectionWalkVisit),
            0
        );
        assert_eq!(graph.namespace, initial.namespace);
        assert_eq!(graph.roots.into_iter().collect::<BTreeSet<_>>(), roots);
        assert_eq!(
            graph.custody_roots.into_iter().collect::<BTreeSet<_>>(),
            expected_custody
        );
        assert_eq!(
            graph.bindings.into_iter().collect::<BTreeSet<_>>(),
            expected_bindings
        );
        assert!(graph.native_groups.is_empty());
        for input in &inputs {
            for (id, expected) in &input.lease.payloads {
                assert!(Arc::ptr_eq(&actual.lease.payloads[id], expected));
            }
        }
        drop(inputs);
        assert!(weak.iter().all(|owner| owner.upgrade().is_some()));
        drop(actual);
        assert!(weak.iter().all(|owner| owner.upgrade().is_none()));
    }
}

#[test]
fn ordered_custody_shared_home_cohorts_preserve_exact_occurrences_through_recovery() {
    use crate::host_work::{HostWorkCounter, HostWorkObservation};
    use crate::linked_native::{AcquiredNativeClosure, NativeOccurrenceId, NativeOccurrencePlan};
    use crate::recovery_artifacts::PackageInterfaceValidation;
    let mut node_work = Vec::new();
    for width in [1, 8, 32] {
        let inventory = ArtifactInventory::default();
        let original = issued_native_groups(
            "OrderedHomeCohort",
            (1..=width).map(|ordinal| (ordinal, Vec::new())).collect(),
            &[],
            &BTreeMap::new(),
        );
        let id = original.descriptor.id;
        let issued = inventory
            .admit(&inventory.empty_view(), vec![original])
            .unwrap();
        let payload = Arc::downgrade(&issued.lease.payloads[&id]);
        let bindings = issued
            .selected_native_binding_rows()
            .1
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(bindings.len(), width as usize);
        assert_eq!(
            bindings
                .iter()
                .map(|binding| binding.original_ordinal)
                .collect::<BTreeSet<_>>(),
            (1..=width).collect()
        );
        let mut validation = PackageInterfaceValidation::default();
        let grants = crate::certified_products::acquire_linked_home_grants(
            &issued,
            &bindings,
            &mut validation,
        )
        .unwrap();
        let cohort = grants.values().next().unwrap().artifacts().clone();
        assert!(
            grants
                .values()
                .all(|grant| Arc::ptr_eq(&grant.artifacts().lease, &cohort.lease)),
            "the real acquisition issuer shares one custody lease across this cohort"
        );
        {
            let first = *bindings.iter().next().unwrap();
            let selected = issued
                .retain_projected_materializations(inventory.retain(
                    vec![InventoryNodeKey::Group(first)],
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                ))
                .unwrap();
            assert_eq!(selected.selected_native_binding_rows().1, vec![first]);
            let widened = OrderedCustodyAssembly::begin(&selected)
                .unwrap()
                .push(&cohort)
                .unwrap()
                .finish()
                .unwrap();
            assert_eq!(
                widened.selected_native_binding_rows().1,
                vec![first],
                "custody growth cannot promote the other HOME groups to receiving demand"
            );
            assert_eq!(
                widened
                    .capture_graph_selection()
                    .native_groups
                    .into_iter()
                    .collect::<BTreeSet<_>>(),
                bindings
            );
        }
        let plans = || {
            grants
                .values()
                .cloned()
                .map(|grant| {
                    NativeOccurrencePlan::home(grant, BTreeMap::new(), &validation.inventory)
                })
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let nodes = NativeOccurrencePlan::link(plans(), [], &validation.inventory).unwrap();
        let receiving = inventory.empty_view();
        let work = HostWorkObservation::new();
        let actual = work
            .scope(|| {
                AcquiredNativeClosure::from_occurrences(
                    nodes,
                    OrderedCustodyAssembly::begin(&receiving).unwrap(),
                    &validation.inventory,
                )
            })
            .unwrap();
        {
            // Every other head is held. The remaining ordinals must still link
            // in their original order, even across holes in the local indices.
            let held = actual.acquired().step_by(2).collect::<Vec<_>>();
            let relink = HostWorkObservation::new();
            let linked = relink
                .scope(|| NativeOccurrencePlan::link(plans(), &held, &validation.inventory))
                .unwrap();
            assert_eq!(linked.len(), bindings.len());
            let counts = relink.snapshot();
            assert_eq!(
                counts.get(HostWorkCounter::NativeCodeReuseHomeOccurrence),
                held.len() as u64
            );
            assert_eq!(
                counts.get(HostWorkCounter::NativeCodeLinkOccurrence),
                (bindings.len() - held.len()) as u64
            );
            for (index, (old, new)) in actual.acquired().zip(linked).enumerate() {
                assert_eq!(old.occurrence(), new.occurrence());
                assert_eq!(old.code(), new.code());
                assert_eq!(
                    Arc::ptr_eq(old.code().component(), new.code().component()),
                    index % 2 == 0
                );
            }
        }
        drop(grants);
        let observed = work.snapshot();
        eprintln!(
            "{}",
            serde_json::json!({
                "ordered_custody_home_cohort": width,
                "view_constructions": observed.get(HostWorkCounter::ArtifactViewConstruction),
                "exact_selection_node_visits": observed.get(HostWorkCounter::ExactSelectionNodeVisit),
                "ordered_topology_visits": observed.get(HostWorkCounter::OrderedCustodyTopologyVisit),
                "ordered_pushes": observed.get(HostWorkCounter::OrderedCustodyPush),
                "ordered_topology_reuses": observed.get(HostWorkCounter::OrderedCustodyTopologyReuse),
                "ordered_finishes": observed.get(HostWorkCounter::OrderedCustodyFinish),
            })
        );
        assert_eq!(
            observed.get(HostWorkCounter::ArtifactViewConstruction),
            1,
            "one closure publishes one final custody view regardless of HOME count"
        );
        let nodes = observed.get(HostWorkCounter::ExactSelectionNodeVisit)
            + observed.get(HostWorkCounter::OrderedCustodyTopologyVisit);
        assert!(
            nodes > 0,
            "observe actual graph traversal, not only read-cache queries"
        );
        node_work.push(nodes);
        assert_eq!(
            actual
                .acquired()
                .map(|node| node.occurrence())
                .collect::<BTreeSet<_>>(),
            bindings
                .iter()
                .copied()
                .map(NativeOccurrenceId::Home)
                .collect()
        );
        assert!(actual.artifacts().namespace().is_empty());
        assert!(
            actual.artifacts().selected_native_groups().is_empty(),
            "acquired code custody does not become receiving execution roots"
        );
        assert_custody_union(&inventory.empty_view(), &cohort, actual.artifacts());
        let components = actual
            .acquired()
            .map(|node| {
                let component = node.code().component();
                (
                    *component.identity(),
                    Arc::clone(component.snapshot_record()),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let records = BTreeMap::from([(*actual.identity(), Arc::clone(actual.recorded_facts()))]);
        let packet = actual.artifacts().capture_graph_selection();
        let recovered_inventory = ArtifactInventory::default();
        let recovered = recovered_inventory
            .recover_selection(
                &recovered_inventory.empty_view(),
                actual.artifacts().entries(),
                &packet,
                &actual.artifacts().binding_dependencies(),
            )
            .unwrap();
        let restored = crate::linked_native::restore_acquired_native_closures(
            &components,
            &records,
            &recovered,
            &BTreeMap::new(),
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].identity(), actual.identity());
        assert_eq!(restored[0].recorded_facts(), actual.recorded_facts());
        assert_eq!(restored[0].artifacts().capture_graph_selection(), packet);
        for node in actual.acquired() {
            assert_eq!(
                restored[0].get(node.occurrence()).unwrap().code(),
                node.code()
            );
        }
        drop(recovered);
        drop(cohort);
        drop(issued);
        drop(actual);
        assert!(
            payload.upgrade().is_some(),
            "restored exact acquisition retains required bytes"
        );
        drop(restored);
        assert!(
            payload.upgrade().is_none(),
            "last actual/recovered closure releases original bytes"
        );
    }
    assert!(node_work[2] <= node_work[1] * 5 + node_work[0],
        "1/8/32 HOME cohort traversal must scale with its graph, not HOME count times graph: {node_work:?}");
}
