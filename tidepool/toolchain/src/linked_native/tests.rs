//! Authentication controls entered only with actual compiler-issued targets.

use super::*;
use crate::recovery_artifacts::PackageInterfaceValidation;
use tidepool_repr::native_code::NativeCodeComponentFacts;

#[derive(Debug, Default)]
pub(crate) struct AuthenticationCoverage {
    pub home_scope: bool,
    pub source_selector: bool,
    pub retained_selector: bool,
    pub package_leaf: bool,
}
impl AuthenticationCoverage {
    pub fn merge(&mut self, other: Self) {
        self.home_scope |= other.home_scope;
        self.source_selector |= other.source_selector;
        self.retained_selector |= other.retained_selector;
        self.package_leaf |= other.package_leaf;
    }
}

pub(crate) fn assert_actual_target_authentication(
    target: &LinkedNativeTarget,
) -> AuthenticationCoverage {
    let mut coverage = AuthenticationCoverage::default();
    let operation = InventoryOperation::new(Default::default());
    let actual = target.closure();
    let exhausted =
        InventoryOperation::new(tidepool_repr::execution_schema::InventoryDecodeLimits {
            max_work: 0,
            ..Default::default()
        });
    assert!(
        matches!(encode_record(target.closure().recorded_facts(), &exhausted),
            Err(CompileError::CompilerEvidence(error)) if matches!(error.as_ref(),
                crate::certified_products::CertificationError::Product(
                    tidepool_repr::execution_schema::ParseError::LimitExceeded(_)
                ))
        ),
        "record byte admission preserves a typed operational refusal"
    );
    for import in target.imports() {
        let LinkedNativeTargetImport::RetainedCapture(capture) = import else {
            continue;
        };
        let Some(entry) = capture.entry_owner() else {
            assert!(target.entry_occurrence().is_none());
            continue;
        };
        assert_eq!(
            entry.owner().home().map(AcquiredNativeCode::occurrence),
            target.entry_occurrence()
        );
        assert_eq!(
            capture.requirement().type_artifact(),
            Some(&entry.binding().artifact.0),
            "direct target captures retain the complete leaf issued by their actual entry slot"
        );
        target
            .verify_slot_owner(
                entry.owner(),
                entry.global_index(),
                entry.binding(),
                capture.requirement(),
            )
            .expect("direct target capture carries the exact full entry-owned retained slot");
    }
    let nodes = actual
        .occurrences
        .values()
        .map(|node| node.as_ref().clone())
        .collect::<Vec<_>>();
    let reissued = AcquiredNativeClosure::from_occurrences(
        nodes.clone(),
        crate::artifact_inventory::OrderedCustodyAssembly::begin(
            &actual.artifacts().inventory().empty_view(),
        )
        .unwrap(),
        &operation,
    )
    .expect("actual acquired rows pass the same live/restore gate");
    assert_eq!(reissued.identity(), actual.identity());
    for selected in target.acquired() {
        for (index, import) in selected.imports().enumerate() {
            let AcquiredNativeImport::Retained {
                requirement,
                binding,
            } = import
            else {
                continue;
            };
            let index = u32::try_from(index).unwrap();
            let NativeOccurrenceId::Home(demander) = selected.occurrence() else {
                panic!("only HOME owns retained leaves")
            };
            let verified = target
                .verify_retained_slot(&selected, index, binding, &requirement)
                .expect("the actual target issues its selected retained slot witness");
            let (owner, slot, selected_binding, leaf) = match verified {
                VerifiedRetainedSlotDemander::CurrentStage(witness) => {
                    assert!(matches!(
                        target.sources[&demander],
                        TargetHomeSource::CurrentStage(_)
                    ));
                    assert_eq!(witness.demander(), Some(demander));
                    (
                        witness.owner().unwrap(),
                        witness.global_index(),
                        witness.binding(),
                        witness.leaf(),
                    )
                }
                VerifiedRetainedSlotDemander::PriorProgramStage(witness) => {
                    assert!(matches!(
                        target.sources[&demander],
                        TargetHomeSource::PriorProgramStage(_)
                    ));
                    assert_eq!(witness.demander(), Some(demander));
                    (
                        witness.owner().unwrap(),
                        witness.global_index(),
                        witness.binding(),
                        witness.leaf(),
                    )
                }
                VerifiedRetainedSlotDemander::HistoricalInput(witness) => {
                    assert!(matches!(
                        target.sources[&demander],
                        TargetHomeSource::HistoricalInput
                    ));
                    assert_eq!(witness.demander(), demander);
                    (
                        witness.owner(),
                        witness.global_index(),
                        witness.binding(),
                        witness.leaf(),
                    )
                }
            };
            assert!(std::ptr::eq(owner, &selected));
            assert_eq!(
                (slot, selected_binding, leaf),
                (index, binding, &requirement)
            );
            let foreign = reissued
                .get(selected.occurrence())
                .unwrap()
                .reborrow(&target.sources);
            assert_eq!(foreign.code(), selected.code());
            assert!(target.verify_retained_slot(&foreign, index, binding, &requirement).is_err(),
                "equal-looking code and source map cannot replace the actual acquired closure issuance");
            assert!(target
                .verify_retained_slot(
                    &selected,
                    selected.imports().len().try_into().unwrap(),
                    binding,
                    &requirement
                )
                .is_err());
            let mut crossed = binding;
            crossed.selection.0[0] ^= 1;
            assert!(target
                .verify_retained_slot(&selected, index, crossed, &requirement)
                .is_err());
            let crossed = NativeRetainedRequirement::new(
                requirement.identity().clone(),
                requirement.generation() ^ 1,
                requirement.type_artifact().copied(),
            );
            assert!(target
                .verify_retained_slot(&selected, index, binding, &crossed)
                .is_err());
        }
    }

    if let Some(package) = nodes
        .iter()
        .find(|node| matches!(node.occurrence(), NativeOccurrenceId::Package { .. }))
    {
        let mut data = serde_json::to_value(package.occurrence()).unwrap();
        data["Package"]["unrecognized"] = serde_json::Value::Bool(true);
        assert!(
            serde_json::from_value::<NativeOccurrenceId>(data).is_err(),
            "persisted occurrence selectors reject unknown proof fields"
        );
    }
    let components = target
        .acquired()
        .map(|selected| {
            let component = selected.code().component();
            (
                *component.identity(),
                Arc::clone(component.snapshot_record()),
            )
        })
        .collect::<BTreeMap<_, Arc<NativeCodeComponentFacts>>>();
    let packages = target
        .acquired()
        .filter_map(|selected| match selected.grant() {
            NativeCodeGrant::Package { product, .. } => {
                Some((product.artifact_id(), Arc::clone(product)))
            }
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let records = BTreeMap::from([(*actual.identity(), Arc::clone(actual.recorded_facts()))]);
    let mut validation = PackageInterfaceValidation::default();
    let restore = |validation: &mut PackageInterfaceValidation| {
        restore_acquired_native_closures(
            &components,
            &records,
            actual.artifacts(),
            &packages,
            validation,
        )
        .expect("actual captured grants restore through the same component and acquisition issuers")
        .pop()
        .unwrap()
    };
    let first = restore(&mut validation);
    let second = restore(&mut validation);
    assert_eq!(first.identity(), actual.identity());
    assert_eq!(second.recorded_facts(), actual.recorded_facts());
    for selected in first.acquired() {
        let repeated = second.get(selected.occurrence()).unwrap();
        assert!(
            Arc::ptr_eq(selected.code().component(), repeated.code().component()),
            "distinct restoration roots share canonical immutable component owners"
        );
        assert!(
            !target.owns_acquired(&selected),
            "restore cannot manufacture receiving-target source authority"
        );
        for (index, import) in selected.imports().enumerate() {
            if let AcquiredNativeImport::Retained {
                requirement,
                binding,
            } = import
            {
                assert!(target
                    .verify_retained_slot(
                        &selected,
                        index.try_into().unwrap(),
                        binding,
                        &requirement
                    )
                    .is_err());
            }
        }
    }

    if let Some(selected) = first
        .acquired()
        .find(|selected| selected.home_code_owner().is_some())
    {
        use tidepool_repr::native_code::NativeCodeNominalKey;

        // A warm component cannot hide a wrong certificate or fragment in the
        // newly supplied record. Recheck with exactly the same physical grant.
        let location = selected.code().location();
        let NativeCodeGrant::Home {
            binding, product, ..
        } = selected.grant()
        else {
            panic!("HOME code selection needs its own grant")
        };
        let record = &components[&location.component].nodes[location.member as usize].body;
        let NativeCodeNominalKey::Home {
            owner,
            original_ordinal,
        } = &record.nominal
        else {
            panic!("HOME code selection needs its own component record")
        };
        assert_eq!(selected.home_code_owner(), Some(owner));
        assert_eq!(*original_ordinal, binding.original_ordinal);
        assert_eq!(
            &record.definitions_sha256,
            product.group().fragment_sha256()
        );
        for change_certificate in [true, false] {
            let mut crossed = components.clone();
            let component = Arc::make_mut(crossed.get_mut(&location.component).unwrap());
            let body = &mut component.nodes[location.member as usize].body;
            let NativeCodeNominalKey::Home { owner, .. } = &mut body.nominal else {
                unreachable!()
            };
            if change_certificate {
                owner.certificate.0[0] ^= 1;
            } else {
                body.definitions_sha256[0] ^= 1;
            }
            assert!(restore_acquired_native_closures(
                &crossed,
                &records,
                actual.artifacts(),
                &packages,
                &mut validation,
            )
            .is_err());
        }
        let after_refusal = restore(&mut validation);
        assert!(Arc::ptr_eq(
            selected.code().component(),
            after_refusal
                .get(selected.occurrence())
                .unwrap()
                .code()
                .component(),
        ));
        for selected in first.acquired() {
            let Some(row) = selected.issued_home_row() else {
                continue;
            };
            let repeated = second.get(selected.occurrence()).unwrap();
            assert!(
                Arc::ptr_eq(row, repeated.issued_home_row().unwrap()),
                "overlapping restored closures retain the same canonical HOME row"
            );
        }
        crate::artifact_inventory::AcquiredNativeClosures::assert_collection_history(&[
            Arc::clone(&first),
            Arc::clone(&second),
        ]);
        let independently_issued = restore(&mut PackageInterfaceValidation::default());
        crate::artifact_inventory::AcquiredNativeClosures::assert_physical_issuance_conflict(
            &first,
            &independently_issued,
        );
    }

    if let Some(identity) = components.keys().next() {
        let mut missing = components.clone();
        missing.remove(identity);
        assert!(
            restore_acquired_native_closures(
                &missing,
                &records,
                actual.artifacts(),
                &packages,
                &mut validation
            )
            .is_err(),
            "a populated operation cache cannot fill absent current component facts"
        );
    }
    if let Some(identity) = packages.keys().next() {
        let mut missing = packages.clone();
        missing.remove(identity);
        assert!(
            restore_acquired_native_closures(
                &components,
                &records,
                actual.artifacts(),
                &missing,
                &mut validation
            )
            .is_err(),
            "a populated operation cache cannot fill absent exact package acquisition"
        );
    }

    // Mutated records remain DATA until they enter the authenticated restore
    // owner. Recommit each mutation so a stale outer digest cannot mask a
    // missing exact-scope, slot or product check.
    let refuse_record = |mut facts: NativeAcquiredClosureFacts| {
        facts.occurrences.sort_by_key(|row| row.occurrence);
        let bytes = encode_record(&facts, &operation).unwrap();
        let mut hash = Sha256::new();
        hash.update(b"Tidepool acquired native closure v1\0");
        hash.update(&bytes);
        let records = BTreeMap::from([(hash.finalize().into(), Arc::new(facts))]);
        assert!(
            restore_acquired_native_closures(
                &components,
                &records,
                actual.artifacts(),
                &packages,
                &mut PackageInterfaceValidation::default(),
            )
            .is_err(),
            "altered exact acquisition must refuse with a valid outer commitment"
        );
    };
    if let Some(home) = actual
        .recorded_facts()
        .occurrences
        .iter()
        .find(|row| matches!(row.occurrence, NativeOccurrenceId::Home(_)))
    {
        coverage.home_scope = true;
        let mut forged = actual.recorded_facts().as_ref().clone();
        let node = forged
            .occurrences
            .iter_mut()
            .find(|row| row.occurrence == home.occurrence)
            .unwrap();
        let NativeOccurrenceId::Home(mut binding) = node.occurrence else {
            unreachable!()
        };
        let mut data = serde_json::to_value(binding).unwrap();
        let unchanged: NativeGroupBinding = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(
            serde_json::to_vec(&unchanged).unwrap(),
            serde_json::to_vec(&binding).unwrap()
        );
        let byte = data["binding"]["selection"][0].as_u64().unwrap();
        data["binding"]["selection"][0] = serde_json::Value::from(byte ^ 1);
        binding = serde_json::from_value(data).unwrap();
        node.occurrence = NativeOccurrenceId::Home(binding);
        refuse_record(forged);
    }
    for selector_kind in [false, true] {
        let slot = actual
            .recorded_facts()
            .occurrences
            .iter()
            .enumerate()
            .find_map(|(node_index, node)| {
                if !matches!(node.occurrence, NativeOccurrenceId::Home(_)) {
                    return None;
                }
                node.imports
                    .iter()
                    .enumerate()
                    .find_map(|(slot, selector)| {
                        let matches = if selector_kind {
                            matches!(selector, NativeGrantSelector::Retained { .. })
                        } else {
                            matches!(
                                selector,
                                NativeGrantSelector::Code(NativeOccurrenceId::Home(_))
                            )
                        };
                        matches.then_some((node_index, slot))
                    })
            });
        let Some((node_index, slot)) = slot else {
            continue;
        };
        if selector_kind {
            coverage.retained_selector = true;
        } else {
            coverage.source_selector = true;
        }
        let mut forged = actual.recorded_facts().as_ref().clone();
        let mut selectors = forged.occurrences[node_index].imports.to_vec();
        match &mut selectors[slot] {
            NativeGrantSelector::Code(NativeOccurrenceId::Home(binding)) => {
                binding.original_ordinal ^= 1
            }
            NativeGrantSelector::Retained { binding } => binding.selection.0[0] ^= 1,
            _ => unreachable!(),
        }
        forged.occurrences[node_index].imports = selectors.into();
        refuse_record(forged);
    }
    if let Some(package) = nodes
        .iter()
        .filter_map(NativeAcquiredOccurrence::package_grant)
        .find(|grant| grant.product().code().globals().is_empty())
    {
        coverage.package_leaf = true;
        let mut forged = actual.recorded_facts().as_ref().clone();
        let receipt = forged
            .package_receipts
            .iter_mut()
            .find(|receipt| receipt.stage_id == *package.stage_id())
            .unwrap();
        let mut facts = receipt.as_ref().clone();
        facts
            .occurrences
            .iter_mut()
            .find(|row| row.occurrence == package.index())
            .unwrap()
            .children
            .push(package.index());
        *receipt = Arc::new(facts);
        refuse_record(forged);
    }
    coverage
}

/// Count actual newly prepared targets that borrowed a package-bearing HOME
/// witness from a different current compiler cohort. The caller must observe
/// the incoming stage ID from its actual compiler receipt, never infer it from
/// already selected grants.
pub(crate) fn assert_borrowed_cohort_witnesses(
    prior: &LinkedNativeTarget,
    incoming: &LinkedNativeTarget,
    incoming_manifest_stage: [u8; 32],
) -> usize {
    let mut witnessed = 0;
    for selected in incoming.acquired() {
        let NativeOccurrenceId::Home(binding) = selected.occurrence() else {
            continue;
        };
        let Some(held) = prior.closure().home(binding) else {
            continue;
        };
        if held.code() != selected.code() {
            continue;
        }
        let original = flat_selected_occurrences(&held);
        if !original.iter().any(|node| {
            matches!(node.occurrence(),
            NativeOccurrenceId::Package {stage_id,..} if stage_id != incoming_manifest_stage)
        }) {
            continue;
        }
        if witnessed == 0 {
            assert_held_selection(&held, &original);
            assert_package_slices(incoming, incoming_manifest_stage);
        }
        for node in original {
            let borrowed = &incoming.closure().occurrences[&node.occurrence()];
            let original = &prior.closure().occurrences[&node.occurrence()];
            assert!(
                Arc::ptr_eq(&original.node, &borrowed.node),
                "held component preserves exact issued nodes"
            );
            assert!(
                Arc::ptr_eq(&original.selectors, &borrowed.selectors),
                "held component preserves ordered selector owners"
            );
            assert!(
                borrowed.same_linkage(&node),
                "borrowing preserves code and ordered exact slots"
            );
            if let Some(old) = node.home_grant() {
                let new = borrowed.home_grant().expect("borrowed HOME grant kind");
                assert_eq!(old.binding(), new.binding());
                assert!(old.product().same_issuance(new.product()));
            } else {
                let old = node.package_grant().expect("actual package grant");
                let new = borrowed
                    .package_grant()
                    .expect("borrowed package grant kind");
                assert!(
                    Arc::ptr_eq(old.product(), new.product()),
                    "borrow the actual immutable package product owner"
                );
                assert!(
                    Arc::ptr_eq(&old.receipt, &new.receipt),
                    "preserve the original receipt rather than rebinding equal code"
                );
                assert!(
                    Arc::ptr_eq(&old.row, &new.row),
                    "preserve the actual acquired package row owner"
                );
                assert_eq!(old.index(), new.index());
            }
        }
        witnessed += 1;
    }
    witnessed
}

/// Compare a mixed target with the ordinary full projection from the same
/// issued nodes, including the charges for skipped grants and selectors.
fn assert_package_slices(target: &LinkedNativeTarget, current: [u8; 32]) {
    use crate::host_work::{HostWorkCounter as C, HostWorkObservation};
    let owner = target.closure();
    let entry = match target.entry_occurrence() {
        Some(NativeOccurrenceId::Home(binding)) => Some(binding),
        _ => None,
    };
    let roots = owner
        .acquired()
        .filter(|node| matches!(node.occurrence(), NativeOccurrenceId::Home(_)))
        .chain(target.imports().iter().filter_map(|import| match import {
            LinkedNativeTargetImport::Code { acquired, .. }
                if matches!(acquired.occurrence(), NativeOccurrenceId::Package { .. }) =>
            {
                Some(acquired.clone())
            }
            _ => None,
        }))
        .collect::<Vec<_>>();
    let project = |cut| {
        let operation = InventoryOperation::new(Default::default());
        let mut nodes = BTreeMap::new();
        let mut traversal = AcquiredOccurrenceTraversal::default();
        let mut package_heads = vec![];
        let mut observe = |candidate: NativeClosureCandidate| {
            nodes.insert(candidate.node().occurrence(), candidate);
            Ok(())
        };
        for root in &roots {
            if cut && root.node().home_grant().is_some() {
                traversal
                    .visit_until(
                        root,
                        Some(&mut |head| package_heads.push(head)),
                        &mut observe,
                    )
                    .unwrap();
            } else {
                traversal.visit(root, &mut observe).unwrap();
            }
        }
        let packages = InheritedPackages::select(package_heads.iter(), current);
        for head in package_heads {
            if !packages.contains(&head.occurrence()) {
                traversal.visit(&head, &mut observe).unwrap();
            }
        }
        let (issued, _) = AcquiredNativeClosure::from_selection(
            roots.iter().map(AcquiredNativeCode::occurrence).collect(),
            entry,
            packages,
            &nodes,
            crate::artifact_inventory::OrderedCustodyAssembly::begin(
                &owner.artifacts().inventory().empty_view(),
            )
            .unwrap(),
            &operation,
        )
        .unwrap();
        assert_eq!(issued.recorded_facts(), owner.recorded_facts());
        assert_eq!(issued.record_bytes(), owner.record_bytes());
        assert_eq!(issued.identity(), owner.identity());
        (issued, operation.work_usage().unwrap())
    };
    let full = HostWorkObservation::new();
    let (_, charged) = full.scope(|| project(false));
    let other = AcquiredNativeClosure::from_occurrences(
        owner.acquired().map(|row| row.node().clone()).collect(),
        crate::artifact_inventory::OrderedCustodyAssembly::begin(
            &owner.artifacts().inventory().empty_view(),
        )
        .unwrap(),
        &InventoryOperation::new(Default::default()),
    )
    .unwrap();
    assert_eq!(other.record_bytes(), owner.record_bytes());
    let cut = HostWorkObservation::new();
    let (issued, reused) = cut.scope(|| project(true));
    assert_eq!(charged, reused);
    let full = full.snapshot();
    let cut = cut.snapshot();
    let mut skipped = 0;
    for (&stage, slice) in &owner.occurrences.packages.0 {
        if stage == current {
            continue;
        }
        skipped += slice.members.len() as u64;
        assert!(Arc::ptr_eq(&issued.occurrences.packages.0[&stage], slice));
        let heads: Vec<_> = slice
            .roots
            .iter()
            .map(|&id| owner.get(id).unwrap())
            .collect();
        assert_eq!(
            InheritedPackages::select(heads.iter(), stage).len(),
            0,
            "current receipts require conflict checks"
        );
        assert_eq!(
            InheritedPackages::select(heads.iter().skip(1), current).len(),
            0,
            "missing root"
        );
        let same_record = other.get(heads[0].occurrence()).unwrap();
        assert_eq!(
            InheritedPackages::select(heads.iter().chain([&same_record]), current).len(),
            0,
            "distinct owners with equal bytes"
        );
    }
    let held = owner
        .acquired()
        .filter_map(|grant| match grant.occurrence() {
            NativeOccurrenceId::Home(binding) => Some((binding, grant)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let separate = other
        .acquired()
        .filter_map(|grant| match grant.occurrence() {
            NativeOccurrenceId::Home(binding) => Some((binding, grant)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        issued.completion_delta(|id| held.get(id)).count() as u64 + skipped,
        owner.acquired().len() as u64
    );
    assert!(
        issued
            .completion_delta(|id| separate.get(id))
            .map(|row| row.occurrence())
            .eq(owner.acquired().map(|row| row.occurrence())),
        "recovered equal records cannot stand in for exact held custody"
    );
    assert!(skipped > 0);
    for counter in [
        C::NativeOccurrenceNodeVisit,
        C::NativeClosureDemandNodeVisit,
        C::NativeClosureConstructionNodeVisit,
        C::NativeClosureInheritedInteriorVisit,
    ] {
        assert_eq!(full.get(counter) - cut.get(counter), skipped);
    }
}

/// Compare a projected cohort with a cold check of its independently
/// expanded exact rows. The enclosing compiler fixture supplies the grants.
fn assert_held_selection(root: &AcquiredNativeCode, expected: &[NativeAcquiredOccurrence]) {
    use crate::host_work::{HostWorkCounter as C, HostWorkObservation};

    let owner = root.closure();
    let begin = || {
        crate::artifact_inventory::OrderedCustodyAssembly::begin(
            &owner.artifacts().inventory().empty_view(),
        )
        .unwrap()
    };
    let mut candidates = BTreeMap::new();
    let mut traversal = AcquiredOccurrenceTraversal::default();
    for acquired in owner.acquired() {
        traversal
            .visit(&acquired, |row| {
                candidates.insert(row.node().occurrence(), row);
                Ok(())
            })
            .unwrap();
    }
    let project = |rows: &BTreeMap<_, NativeClosureCandidate>, roots| {
        AcquiredNativeClosure::from_selection(
            roots,
            None,
            Default::default(),
            rows,
            begin(),
            &InventoryOperation::new(Default::default()),
        )
        .map(|(closure, _)| closure)
    };
    assert_eq!(project(&candidates, vec![]).unwrap().acquired().len(), 0);
    let cold = AcquiredNativeClosure::from_occurrences(
        expected.to_vec(),
        begin(),
        &InventoryOperation::new(Default::default()),
    )
    .unwrap();
    let observation = HostWorkObservation::new();
    let warm = observation
        .scope(|| project(&candidates, vec![root.occurrence()]))
        .unwrap();
    assert_eq!(warm.record_bytes(), cold.record_bytes());
    assert_eq!(warm.identity(), cold.identity());
    let counts = observation.snapshot();
    let edges: usize = expected.iter().map(|node| node.children().count()).sum();
    assert!(edges > 0);
    assert_eq!(
        counts.get(C::NativeClosureDemandNodeVisit),
        expected.len() as u64
    );
    assert_eq!(counts.get(C::NativeClosureReuseNode), expected.len() as u64);
    assert_eq!(counts.get(C::NativeClosureReuseEdge), edges as u64);
    assert_eq!(counts.get(C::NativeClosureConstructionEdgeVisit), 0);
    assert_eq!(
        counts.get(C::NativeClosureConstructionNodeVisit),
        expected.len() as u64
    );
    eprintln!(
        "held acquisition nodes={} internal_edges={} rechecked_edges={}",
        expected.len(),
        edges,
        counts.get(C::NativeClosureConstructionEdgeVisit)
    );

    let (parent, child) = expected
        .iter()
        .find_map(|row| {
            row.home_grant()?;
            row.children()
                .find(|id| matches!(id, NativeOccurrenceId::Package { .. }))
                .map(|child| (row, child))
        })
        .expect("a package-bearing HOME import");
    let prior = candidates.remove(&child).unwrap();
    assert!(project(&candidates, vec![parent.occurrence()]).is_err());
    let current = prior.node().clone();
    candidates.insert(child, NativeClosureCandidate::current(current.clone()));
    let boundary = HostWorkObservation::new();
    let split = boundary
        .scope(|| project(&candidates, vec![root.occurrence()]))
        .unwrap();
    assert_eq!(split.record_bytes(), warm.record_bytes());
    assert!(
        boundary
            .snapshot()
            .get(C::NativeClosureConstructionEdgeVisit)
            > 0
    );
    let changed = current.with_test_package_code(parent.code().clone());
    candidates.insert(child, NativeClosureCandidate::current(changed));
    assert!(matches!(project(&candidates, vec![parent.occurrence()]),
        Err(CompileError::ExtractFailed(detail)) if detail == "native acquisition: acquired child changed its linked code"));
}

fn flat_selected_occurrences(root: &AcquiredNativeCode) -> Vec<NativeAcquiredOccurrence> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![root.occurrence()];
    let mut result = Vec::new();
    while let Some(id) = pending.pop() {
        if seen.insert(id) {
            let node = &root.owner.occurrences[&id];
            pending.extend(node.children());
            result.push(node.as_ref().clone());
        }
    }
    result
}

/// Differential traversal controls use only genuinely issued/restored owners.
/// The oracle independently expands each root before deduplicating observations.
pub(crate) fn assert_actual_multi_root_traversal(target: &LinkedNativeTarget) {
    use crate::host_work::{HostWorkCounter as C, HostWorkObservation};
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerTransactionCancellation,
    };

    fn flat(root: &AcquiredNativeCode) -> Vec<NativeOccurrenceId> {
        flat_selected_occurrences(root)
            .iter()
            .map(|node| node.occurrence())
            .collect()
    }

    let actual = target.closure();
    let mut roots = actual.acquired().collect::<Vec<_>>();
    roots.sort_by_key(|root| flat(root).len());
    assert!(
        roots.len() > 1,
        "multi-ordinal fixture supplies multiple roots"
    );
    let first = flat(&roots[0]).into_iter().collect::<BTreeSet<_>>();
    assert!(
        roots.iter().any(|root| !first.contains(&root.occurrence())),
        "a different root in the same owner adds selected occurrences"
    );
    assert!(
        roots
            .iter()
            .any(|root| flat(root).iter().all(|id| !first.contains(id))),
        "fixture also supplies disjoint reachable roots in the same closure"
    );
    let mut expected_seen = BTreeSet::new();
    let expected = roots
        .iter()
        .flat_map(flat)
        .filter(|id| expected_seen.insert(*id))
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), actual.occurrences.len());
    for repeats in [8, 16, 32, 64] {
        let observation = HostWorkObservation::new();
        let mut traversal = AcquiredOccurrenceTraversal::default();
        let mut visited = Vec::new();
        observation.scope(|| {
            for _ in 0..repeats {
                for root in &roots {
                    traversal
                        .visit(root, |node| {
                            visited.push(node.node().occurrence());
                            Ok(())
                        })
                        .unwrap();
                }
            }
        });
        assert_eq!(visited, expected, "exact first-observation DFS order");
        let counts = observation.snapshot();
        assert_eq!(counts.get(C::NativeOccurrenceOwnerVisit), 1);
        assert_eq!(
            counts.get(C::NativeOccurrenceNodeVisit),
            expected.len() as u64
        );
        assert_eq!(
            counts.get(C::NativeOccurrenceRootVisit),
            (repeats * roots.len()) as u64
        );
        let edges = actual
            .occurrences
            .values()
            .map(|node| node.children().count())
            .sum::<usize>();
        assert_eq!(counts.get(C::NativeOccurrenceEdgeVisit), edges as u64);
        tracing::info!(target: "tidepool_toolchain::tests", repeats,
            roots = roots.len(), unique_nodes = expected.len(), unique_edges = edges,
            expanded_oracle_nodes = roots.iter().map(|root| flat(root).len()).sum::<usize>() * repeats,
            "actual acquired traversal growth");
    }

    let components = target
        .acquired()
        .map(|selected| {
            let component = selected.code().component();
            (
                *component.identity(),
                Arc::clone(component.snapshot_record()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let packages = target
        .acquired()
        .filter_map(|selected| match selected.grant() {
            NativeCodeGrant::Package { product, .. } => {
                Some((product.artifact_id(), Arc::clone(product)))
            }
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    occurrence::assert_held_linkage(actual, &packages);
    let records = BTreeMap::from([(*actual.identity(), Arc::clone(actual.recorded_facts()))]);
    let restore = || {
        restore_acquired_native_closures(
            &components,
            &records,
            actual.artifacts(),
            &packages,
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap()
        .pop()
        .unwrap()
    };
    let left = restore();
    let right = restore();
    assert!(!Arc::ptr_eq(&left, &right));
    assert_eq!(left.record_bytes(), right.record_bytes());
    crate::artifact_inventory::AcquiredNativeClosures::assert_physical_issuance_conflict(
        &left, &right,
    );
    let mut traversal = AcquiredOccurrenceTraversal::default();
    let observation = HostWorkObservation::new();
    observation.scope(|| {
        for owner in [&left, &right] {
            let mut visited = Vec::new();
            for root in owner.acquired() {
                traversal
                    .visit(&root, |node| {
                        visited.push(node.node().occurrence());
                        Ok(())
                    })
                    .unwrap();
            }
            assert_eq!(visited.into_iter().collect::<BTreeSet<_>>(), expected_seen);
        }
    });
    assert_eq!(observation.snapshot().get(C::NativeOccurrenceOwnerVisit), 2);
    assert_eq!(
        observation.snapshot().get(C::NativeOccurrenceNodeVisit),
        2 * expected.len() as u64
    );
    let weak = Arc::downgrade(&left);
    drop(left);
    assert!(
        weak.upgrade().is_some(),
        "operation pins visited allocation identities"
    );
    drop(traversal);
    assert!(
        weak.upgrade().is_none(),
        "no owner registry survives the operation"
    );

    let root = roots.iter().find(|root| flat(root).len() > 1).unwrap();
    let cancellation = CompilerTransactionCancellation::new();
    let mut observed = 0;
    let outcome = with_compiler_transaction_cancellable(
        cancellation.clone(),
        |_| {},
        || {
            AcquiredOccurrenceTraversal::default().visit(root, |_| {
                observed += 1;
                cancellation.cancel();
                Ok(())
            })
        },
    );
    assert!(matches!(outcome.action, Err(CompileError::Io(error))
        if error.kind() == std::io::ErrorKind::Interrupted));
    assert_eq!(
        observed, 1,
        "cancellation stops the actual pending traversal"
    );
}
