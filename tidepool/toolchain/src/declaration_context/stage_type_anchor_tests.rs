//! Data-only mutations at the actual World stage projection boundary.

use super::*;

pub(super) fn assert_actual_type_anchors(
    stage_inputs: &Arc<RequestCompilerInputs>,
    actual: &DemandedWorldCompilerInputs,
    prefix_groups: &DemandCertifiedGroups,
    receipt: &crate::certified_products::CertifiedReceipt,
    products: &crate::certified_products::ParsedModuleProducts,
    produced: &crate::checked_cell::ProducedValueTypeInterfaces,
) {
    let prior = produced.before_segment();
    let current_outputs = produced.required().count();
    for output in produced.required() {
        assert!(
            !prior.selects_artifact(output.artifact_id()),
            "current produced TYPE output is outside the prior anchor owner"
        );
    }
    let prior_returned = prior
        .interfaces()
        .filter(|output| {
            let interface = output.interface();
            receipt
                .finalization
                .value_interfaces
                .contains_key(&(interface.unit().to_owned(), interface.module().to_owned()))
        })
        .collect::<Vec<_>>();
    if prior_returned.is_empty() {
        eprintln!("actual World TYPE anchor controls: stage {}, prior 0, omitted 0, wrong facts 0; current structural checks {current_outputs}", actual.initial.stage().index());
        return;
    }
    let project = |observed: &crate::certified_products::CertifiedReceipt| {
        stage_inputs.source_support.project_world_stage_inputs(
            &actual.demand.demand,
            &actual.demand.native_selection.availability,
            &actual.demand.permission_delta,
            prefix_groups,
            &actual.initial,
            &actual.original_bindings,
            observed,
            products,
            produced,
            actual.initial.operation(),
        )
    };
    let assert_choices_unchanged = |support: &crate::artifact_inventory::CompilerSourceSupport| {
        assert_eq!(support.projection(), actual.support.projection());
        assert_eq!(
            support.recorded_input_decisions(),
            actual.support.recorded_input_decisions()
        );
        assert_eq!(
            support.artifacts().selected_native_groups(),
            actual.support.artifacts().selected_native_groups()
        );
        assert_eq!(
            support.artifacts().capture_graph_selection().native_groups,
            actual
                .support
                .artifacts()
                .capture_graph_selection()
                .native_groups
        );
    };
    let mut omitted = receipt.clone();
    for output in &prior_returned {
        let interface = output.interface();
        assert!(omitted
            .finalization
            .value_interfaces
            .remove(&(interface.unit().to_owned(), interface.module().to_owned(),))
            .is_some());
    }
    let base = project(&omitted).expect("omitted TYPE metadata adds no anchor");
    assert_choices_unchanged(&base);
    let base_graph = base.artifacts().capture_graph_selection();
    let mut exercised = 0;
    for output in prior_returned {
        let interface = output.interface();
        let owner = identity(interface.unit(), interface.module());
        let selected = stage_inputs
            .source_support
            .compiler_primary_input(&owner)
            .unwrap()
            .expect("actual prior output retains its selected primary TYPE owner");
        let binding = selected.interface();
        assert_eq!(binding.artifact, output.artifact_id());
        if base_graph.bindings.contains(&binding) {
            // An ordinary demanded dependency already owns this row. Omitting
            // its metadata cannot establish an absence or test this anchor.
            continue;
        }
        assert!(!base_graph.bindings.contains(&binding));
        let actual_graph = actual.support.artifacts().capture_graph_selection();
        assert!(actual_graph.namespace.contains(&binding));
        assert!(actual_graph.bindings.contains(&binding));
        let key = (owner.unit.clone(), owner.module.clone());
        for change_requirements in [false, true] {
            let mut changed = receipt.clone();
            let row = changed.finalization.value_interfaces.get_mut(&key).unwrap();
            if change_requirements {
                row.interface_requirements.insert(
                    (
                        owner.unit.clone(),
                        format!("{}_unexpected_type", owner.module),
                    ),
                    [255; 32],
                );
            } else {
                row.interface.sha256[0] ^= 1;
            }
            let error = project(&changed)
                .err()
                .expect("changed actual TYPE facts must refuse");
            assert!(
                matches!(&error, CompileError::ExtractFailed(detail)
                if detail == "artifact inventory: World prior produced TYPE metadata differs from its captured owner"),
                "TYPE anchor must refuse at its owning exact-fact check: {error:?}"
            );
        }
        let retry = project(receipt).expect("exact TYPE metadata succeeds after refusal");
        assert_choices_unchanged(&retry);
        assert!(retry
            .artifacts()
            .capture_graph_selection()
            .namespace
            .contains(&binding));
        exercised += 1;
        // One absent-from-base witness proves this boundary without repeating
        // every immutable prefix projection in a large produced inventory.
        break;
    }
    eprintln!("actual World TYPE anchor controls: stage {}, prior {exercised}, omitted {exercised}, wrong facts {}; current structural checks {current_outputs}", actual.initial.stage().index(), exercised * 2);
}

thread_local! {
    static BORROWED_TYPE_ADMISSION_CONTROLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn borrowed_type_admission_control_count() -> usize {
    BORROWED_TYPE_ADMISSION_CONTROLS.with(std::cell::Cell::get)
}

/// Prior-request values enter source-fragment admission through the stage's
/// checked TYPE borrow, independently of same-request produced outputs.
/// These mutations observe the actual row; they issue no new input authority.
pub(super) fn assert_actual_borrowed_type_admission(
    segment: &WorldProgramSegment,
    fragment: &Arc<crate::artifact_inventory::CompilerSourceSupport>,
    produced: &crate::checked_cell::ProducedValueTypeInterfaces,
) {
    let prior = segment
        .inputs
        .stage_primary
        .context()
        .compiler_source_support();
    let primary = segment
        .continuation
        .primary
        .context()
        .compiler_source_support();
    let candidate = fragment
        .projection()
        .snapshot_roles()
        .iter()
        .find_map(|(owner, _)| {
            let entry = fragment.implementation_entry(owner)?;
            (matches!(
                &entry.payload,
                ArtifactPayload::Interface(
                    _,
                    crate::artifact_inventory::JoinedInterfaceRole::ValueInterface
                )
            ) && !produced.matches_artifact(entry)
                && primary.implementation_entry(owner).is_none()
                && prior
                    .implementation_entry(owner)
                    .is_some_and(|held| held.descriptor.id == entry.descriptor.id))
            .then(|| (owner.clone(), Arc::clone(entry)))
        });
    let Some((owner, entry)) = candidate else {
        return;
    };
    let issue = |observed: &Arc<ArtifactEntry>, include_prior: bool| {
        SourceAdmissionBundle::issue(
            SourceAdmissionBoundary::WorldStage(segment.stage.index()),
            Arc::clone(fragment),
            segment.source.compiler_dependencies().clone(),
            std::iter::once(&segment.source),
            std::iter::once((&owner, observed)),
            |requested| {
                include_prior
                    .then(|| prior.implementation_entry(requested))
                    .flatten()
            },
            |requested| prior.implementation_entry(requested),
            Some(produced),
        )
    };
    let admitted =
        issue(&entry, true).expect("the exact checked TYPE borrow admits its source fragment");
    assert!(
        !admitted.admits_lexical(&owner),
        "a checked TYPE borrow grants no lexical source authority"
    );
    let missing = issue(&entry, false)
        .err()
        .expect("omitting the borrowed TYPE owner must refuse");
    let mut changed = (*entry).clone();
    changed.descriptor.id.0[0] ^= 1;
    let changed = issue(&Arc::new(changed), true)
        .err()
        .expect("changed borrowed TYPE facts must refuse");
    for error in [missing, changed] {
        assert!(
            matches!(error, CompileError::SourceAdmission(ref refusal)
            if refusal.owner == owner
                && refusal.boundary == SourceAdmissionBoundary::WorldStage(segment.stage.index())
                && refusal.claim.is_none()
                && refusal.reason == SourceAdmissionRefusal::ChangedSynthetic),
            "the borrowed TYPE row must refuse at its exact source-admission boundary: {error:?}"
        );
    }
    BORROWED_TYPE_ADMISSION_CONTROLS.with(|count| count.set(count.get() + 1));
    tracing::debug!(
        stage = segment.stage.index(),
        owner = ?owner,
        positive = 1,
        omitted = 1,
        changed = 1,
        lexical = 0,
        "actual World borrowed TYPE source-admission controls"
    );
}

impl WorldProgramSegment {
    /// Check the real completed prefix without granting demand to metadata.
    pub(crate) fn assert_actual_available_prior_source_inputs(&self) {
        let inputs = &self.inputs;
        let selection = self.originals.source_selection();
        let continuation = &self.continuation;
        let observed = self
            .originals
            .receipt()
            .modules
            .iter()
            .flat_map(|module| module.groups.iter())
            .flat_map(|group| &group.globals)
            .map(|global| &global.owner);
        use crate::certified_products::{
            CertificationError, CertifiedSourceSelection, ReceiptImportOwner,
        };

        let mut exercised = 0;
        for reference in observed {
            let ReceiptImportOwner::Source {
                unit,
                module,
                module_version: None,
                original_ordinal,
                binder,
            } = reference
            else {
                continue;
            };
            let owner = identity(unit, module);
            let Some(receipt) = inputs
                .prior_native_products
                .select(
                    PriorNativeProductReference::Source {
                        unit,
                        module,
                        version: None,
                        ordinal: *original_ordinal,
                        binder,
                    },
                    inputs.initial.operation(),
                )
                .unwrap()
            else {
                continue;
            };
            let expected_entry = receipt
                .row()
                .target_original(receipt.row().original_owner())
                .expect("actual produced Source retains its physical Original");
            let ArtifactPayload::Original(product) = &expected_entry.payload else {
                panic!("actual produced Source has its Original payload");
            };
            let key = crate::artifact_inventory::NativeGroupKey {
                artifact: expected_entry.descriptor.id,
                original_ordinal: *original_ordinal,
            };
            let expected = receipt.groups(key).collect::<BTreeSet<_>>();
            if expected.is_empty() {
                continue;
            }
            let source = selection
                .target_source_entry(reference)
                .expect("actual prior unversioned Source resolves after physical issuance");
            let entry = source.entry();
            let ordinal = source.ordinal();
            assert_eq!(ordinal, *original_ordinal);
            assert_eq!(entry.descriptor.id, expected_entry.descriptor.id);
            let crate::certified_products::TargetSourceOrigin::PriorProgram(prior) =
                source.origin()
            else {
                panic!("actual prior Source retains produced provenance")
            };
            assert_eq!(prior.groups().collect::<BTreeSet<_>>(), expected);
            // The driver consumes the prior group as a dependency. Its exact
            // grant cannot promote this module into a direct compiler role.
            assert!(inputs.support.compiler_roles().original_acquisition(&owner).is_none());
            assert!(selection.permits_native_group(key.artifact, product.owner(), ordinal));
            for binding in expected {
                assert!(std::ptr::eq(
                    prior
                        .support(binding)
                        .expect("prior Source carries exact support"),
                    receipt
                        .support(key, binding)
                        .expect("physical receipt owns exact support"),
                ));
            }

            let mut wrong_version = reference.clone();
            let mut version = product.owner().module_version.clone();
            version.0[0] ^= 1;
            if let ReceiptImportOwner::Source { module_version, .. } = &mut wrong_version {
                *module_version = Some(version);
            }
            assert!(matches!(
                selection.target_source_entry(&wrong_version),
                Err(CertificationError::SourceOutsideCompilerSelection { .. })
            ));
            let mut wrong_binder = reference.clone();
            if let ReceiptImportOwner::Source { binder, .. } = &mut wrong_binder {
                binder.occurrence.push_str("_unissued_binder");
            }
            assert!(matches!(
                selection.target_source_entry(&wrong_binder),
                Err(CertificationError::Mismatch(
                    "target Source exact native membership"
                        | "unversioned source lacks compiler selection"
                ))
            ));

            // This is an absent-body ordinal control, not a Partial-offer oracle.
            let absent = crate::artifact_inventory::NativeGroupKey {
                original_ordinal: u32::MAX,
                ..key
            };
            assert!(!entry
                .native_group_ordinals
                .contains(&absent.original_ordinal));
            let mut wrong_ordinal = reference.clone();
            if let ReceiptImportOwner::Source {
                original_ordinal, ..
            } = &mut wrong_ordinal
            {
                *original_ordinal = absent.original_ordinal;
            }
            assert!(matches!(
                selection.target_source_entry(&wrong_ordinal),
                Err(CertificationError::Mismatch(
                    "target Source exact native membership"
                        | "unversioned source lacks compiler selection"
                ))
            ));
            assert!(!selection.permits_native_group(
                absent.artifact,
                product.owner(),
                absent.original_ordinal
            ));
            // The same carried compiler support and availability, without the
            // actual program-source row, cannot manufacture prior-stage origin.
            let carried = CertifiedSourceSelection::from_compiler_inputs(
                continuation.primary.inputs(),
                inputs.initial.operation(),
            )
            .expect("ordinary carried selection remains valid");
            assert!(matches!(
                carried.target_source_entry(reference),
                Err(CertificationError::Mismatch(
                    "missing cached source version" | "unversioned source lacks compiler selection"
                ))
            ));
            let initial = CertifiedSourceSelection::from_compiler_inputs(
                inputs.initial.initial_inputs(),
                inputs.initial.operation(),
            )
            .expect("actual initial request selection remains valid");
            assert!(matches!(
                initial.target_source_entry(reference),
                Err(CertificationError::Mismatch(
                    "missing cached source version" | "unversioned source lacks compiler selection"
                ))
            ));
            assert_eq!(
                prior.groups().collect::<BTreeSet<_>>(),
                receipt.groups(key).collect::<BTreeSet<_>>()
            );
            exercised += 1;
            break;
        }
        assert!(
            exercised > 0,
            "named prior Source fixture owns an actually available group"
        );
        tracing::info!(
            stage = inputs.initial.stage().index(),
            prior = exercised,
            wrong_version = exercised,
            wrong_binder = exercised,
            absent_ordinal = exercised,
            carried_provenance = exercised,
            "actual World prior Source controls"
        );
    }
}

/// A completed dormant body can publish future permission while its current
/// stage still refuses execution of an available, unselected Original use.
pub(super) fn assert_completed_current_stage_ceiling(
    inputs: &DemandedWorldCompilerInputs,
    originals: &crate::certified_products::CertifiedSegmentOriginals,
) {
    use crate::certified_products::{CertificationError, ReceiptImportOwner};

    let mut exercised = 0;
    if let Some(owner) = inputs.initial.stage().identity().original_owner() {
        let selection = originals.source_selection();
        let physical_inputs = originals.captured_stage();
        let physical = physical_inputs.issued_artifacts();
        'current: for entry in originals.artifact_entries() {
            if entry.descriptor.owner != *owner {
                continue;
            }
            let ArtifactPayload::Original(product) = &entry.payload else {
                continue;
            };
            for &ordinal in &entry.native_group_ordinals {
                let key = crate::artifact_inventory::NativeGroupKey {
                    artifact: entry.descriptor.id,
                    original_ordinal: ordinal,
                };
                let Some(current) = selection.current_product(key, entry).unwrap() else {
                    continue;
                };
                for import in current.nominal_imports().unwrap() {
                    let reference = import.reference();
                    if !matches!(reference, ReceiptImportOwner::OriginalBinding { .. })
                        || current
                            .available_original_group(reference, inputs.initial.operation())
                            .unwrap()
                            .is_none()
                        || inputs
                            .original_bindings
                            .executable(reference, inputs.initial.operation())
                            .unwrap()
                            .is_some()
                    {
                        continue;
                    }
                    let receipt = selection
                        .produced_source_receipt(owner, physical)
                        .unwrap()
                        .expect("actual current product has a completed physical issuer");
                    let own = receipt.groups(key).collect::<BTreeSet<_>>();
                    assert!(
                        !own.is_empty(),
                        "dormant current group is already physically available"
                    );
                    assert!(selection.permits_native_group(key.artifact, product.owner(), ordinal));
                    assert!(
                        inputs
                            .original_bindings
                            .executable(reference, inputs.initial.operation())
                            .unwrap()
                            .is_none(),
                        "actual stage does not select the available Original use"
                    );
                    let roots = physical.capture_graph_selection().roots;
                    let native = physical.capture_graph_selection().native_groups;
                    let decisions = inputs.support.recorded_input_decisions().clone();
                    let refuse_shortcut =
                        || {
                            let error = current.completed_for_target(physical).err().expect(
                                "physical completion cannot bypass the actual stage ceiling",
                            );
                            assert!(matches!(&error, CompileError::CompilerEvidence(error)
                            if matches!(error.as_ref(), CertificationError::Mismatch(
                                "current Original use exceeds actual stage demand"))),
                            "completed target must refuse at the actual stage ceiling: {error:?}");
                        };
                    refuse_shortcut();
                    let publication = physical_inputs
                        .output()
                        .produced_authored_original_publication(owner)
                        .expect("dormant produced body can publish its existing future permission");
                    assert!(Arc::ptr_eq(
                        publication.produced_availability().unwrap(),
                        &receipt
                    ));
                    let published = publication.native_closure().capture_graph_selection();
                    for binding in &own {
                        assert!(published.native_groups.contains(binding));
                    }
                    refuse_shortcut();
                    assert_eq!(physical.capture_graph_selection().roots, roots);
                    assert_eq!(physical.capture_graph_selection().native_groups, native);
                    assert_eq!(inputs.support.recorded_input_decisions(), &decisions);
                    assert_eq!(receipt.groups(key).collect::<BTreeSet<_>>(), own);
                    assert!(selection.permits_native_group(key.artifact, product.owner(), ordinal));
                    assert!(inputs
                        .original_bindings
                        .executable(reference, inputs.initial.operation())
                        .unwrap()
                        .is_none());
                    exercised += 1;
                    break 'current;
                }
            }
        }
    }
    eprintln!("actual World completed-stage ceiling: stage {}, refusal {exercised}, publication {exercised}, retry refusal {exercised}", inputs.initial.stage().index());
}
