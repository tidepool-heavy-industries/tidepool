//! Actual Request continuation over a sealed ordinary publication. The model
//! varies later demand while the real issuer's selection remains immutable.
use super::*;
use crate::artifact_inventory::{
    ArtifactBinding, ArtifactEntry, ArtifactPayload, CanonicalProducerIdentity, CompilerInputRole,
    NativeGroupBinding, NativeGroupKey,
};
use crate::declaration_context::{
    CapturedCompilerStage, ExactCompileContext, ExactDeclarationContext, NativeDependencySupport,
    RecoveredArtifactAcquisition, RecoveredArtifactInventory,
};
use crate::declaration_join::ExactLexicalNode;
use crate::CompileError;
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Operation {
    Demand(usize),
    Compose,
    Recover,
    Reopen,
    DuplicateSelection,
    AlterSelection(u8),
}

fn operations(choices: usize) -> impl Strategy<Value = Vec<Operation>> {
    proptest::collection::vec(
        prop_oneof![
            4 => (0..choices).prop_map(Operation::Demand),
            2 => Just(Operation::Compose),
            2 => Just(Operation::Recover),
            1 => Just(Operation::Reopen),
            1 => (0u8..7).prop_map(Operation::AlterSelection),
        ],
        0..24,
    )
}

fn acquire_recovery_inventory(
    context: &ExactDeclarationContext,
) -> (tempfile::TempDir, RecoveredArtifactInventory) {
    let view = context.artifact_view();
    let scratch = tempfile::tempdir().unwrap();
    let references = context
        .materialize_recovery_artifacts(
            scratch.path(),
            &context.artifact_view().artifact_ids().into_iter().collect(),
        )
        .unwrap();
    let selection: crate::artifact_inventory::ArtifactGraphSelection =
        serde_json::from_slice(&serde_json::to_vec(&view.capture_graph_selection()).unwrap())
            .unwrap();
    let edges: Vec<_> =
        serde_json::from_slice(&serde_json::to_vec(&view.binding_dependencies()).unwrap()).unwrap();
    let inventory = RecoveredArtifactAcquisition::new(scratch.path())
        .capture_payloads_bound(
            &references,
            &view.descriptors(),
            &selection.bindings,
            &edges,
        )
        .expect("history recovery: certificate acquisition");
    (scratch, inventory)
}

type RecordedRows = Vec<(
    crate::declaration_join::ExactModuleIdentity,
    crate::exact_context::RecordedCompilerRow,
)>;

fn recorded_rows(context: &ExactDeclarationContext) -> RecordedRows {
    context
        .snapshot()
        .recorded_rows()
        .iter()
        .map(|(owner, row)| (owner.clone(), row.clone()))
        .collect()
}

fn restore_recorded_rows(
    context: &ExactDeclarationContext,
    rows: &RecordedRows,
) -> Result<ExactDeclarationContext, CompileError> {
    let offer_operation = std::sync::Arc::new(
        tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
    );
    let mut offer_validation =
        crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
    let (_scratch, inventory) = acquire_recovery_inventory(context);
    let mut snapshot = context.snapshot();
    let raw_rows = rows.iter().cloned().collect();
    let selection = context.artifact_view().capture_graph_selection();
    let artifacts = inventory
        .authenticate_recorded_graph_selection(&selection, &raw_rows)?
        .recover_snapshot_scope_custody(snapshot.selection())?;
    // Authenticate decoded transport before maintaining facts can reuse a
    // semantically equal prior row and discard its noncanonical raw graph.
    drop(
        crate::artifact_inventory::CompilerSourceSupport::authenticate_recorded_rows(
            artifacts,
            &raw_rows,
            snapshot.offers(),
            snapshot.native_availability(),
            &mut offer_validation,
        )?,
    );
    crate::exact_context::edit_snapshot_native_maps(&mut snapshot, |maps| maps.roles = raw_rows);
    use fvm_ipld_blockstore::Blockstore;
    let store = fvm_ipld_blockstore::MemoryBlockstore::default();
    let mut writer = crate::exact_context::Materializer::new(&store);
    let persisted = writer
        .materialize_context(None, &snapshot)
        .map_err(|error| {
            CompileError::ExtractFailed(format!("history recovery snapshot: {error}"))
        })?;
    for (cid, bytes) in writer
        .finish()
        .map_err(|error| {
            CompileError::ExtractFailed(format!("history recovery snapshot: {error}"))
        })?
        .into_blocks()
    {
        store.put_keyed(&cid, &bytes).unwrap();
    }
    let decoded =
        crate::exact_context::hydrate_context(&store, persisted.root()).map_err(|error| {
            CompileError::ExtractFailed(format!("history recovery snapshot: {error}"))
        })?;
    inventory.context_for_expected_snapshot(decoded.root(), &decoded)
}

fn restored(context: &ExactDeclarationContext) -> Result<ExactDeclarationContext, CompileError> {
    let (_scratch, inventory) = acquire_recovery_inventory(context);
    use fvm_ipld_blockstore::Blockstore;
    let store = fvm_ipld_blockstore::MemoryBlockstore::default();
    let mut writer = crate::exact_context::Materializer::new(&store);
    let persisted = writer
        .materialize_context(None, &context.snapshot())
        .expect("history recovery: materialize retained context owner");
    for (cid, bytes) in writer
        .finish()
        .expect("history recovery: finish retained context blocks")
        .into_blocks()
    {
        store.put_keyed(&cid, &bytes).unwrap();
    }
    let acquired = crate::exact_context::hydrate_context(&store, persisted.root())
        .expect("history recovery: hydrate retained context owner");
    inventory
        .context_for_expected_snapshot(persisted.root(), &acquired)
        .map_err(|error| {
            eprintln!("history recovery stage=expected-root-full-owner error={error:?}");
            error
        })
}

/// Candidate lookup names only the requested group. Its issuing contribution
/// owns the transitive dependencies selected by that exact group binding.
fn selected_group_carriers(
    dependency: &NativeDependencySupport<'_>,
) -> BTreeMap<NativeGroupBinding, ArtifactBinding> {
    let mut carriers = BTreeMap::new();
    let operation = InventoryOperation::new(Default::default());
    for group in dependency.groups() {
        let offer = dependency.offer_for_group(group).unwrap();
        let contribution = Arc::new(
            offer
                .contribution_for(&BTreeSet::from([group.binding.artifact()]))
                .unwrap()
                .unwrap(),
        );
        let selected = contribution.for_groups(&BTreeSet::from([group])).unwrap();
        let issued = offer.issued_group_carriers().unwrap();
        for selected in selected.original_group_bindings(&operation).unwrap() {
            let carrier = issued[&selected];
            assert!(carriers
                .insert(selected, carrier)
                .is_none_or(|prior| prior == carrier));
        }
    }
    carriers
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

#[test]
#[ignore = "requires the declared rooted resident compiler"]
fn generated_publication_support_and_recovery_preserve_issuer_selection() {
    let mut config = proptest::test_runner::contextualize_config(property_config());
    config.source_file = Some(file!());
    config.test_name = Some(concat!(
        module_path!(),
        "::generated_publication_support_and_recovery_preserve_issuer_selection"
    ));
    let configured_cases = config.cases;
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let callbacks = std::cell::Cell::new(0usize);
    let observed: [std::cell::Cell<usize>; 5] = std::array::from_fn(|_| std::cell::Cell::new(0));
    let refusals: [std::cell::Cell<usize>; 7] = std::array::from_fn(|_| std::cell::Cell::new(0));
    let duplicate_refusals = std::cell::Cell::new(0usize);
    let carried_reuses = std::cell::Cell::new(0usize);
    let stale_publication_refusals = std::cell::Cell::new(0usize);
    let recovered_publication_composes = std::cell::Cell::new(0usize);
    // One immutable ordinary output issues the publication before any generated
    // history. Mutable demand and recovery never create completion authority.
    let fixture =
        crate::artifacts::test_support::prepare_source_publication_entry_fixture().unwrap();
    let root = &fixture.root;
    let helper = &fixture.helper;
    let ordinals = fixture.root_ordinals;
    let producer_bytes = &fixture.producer_bytes;
    let producer = CanonicalProducerIdentity::from_producer_bytes(producer_bytes).sha256();
    let publication = fixture
        .entry
        .products()
        .published_source_original_selection("history-revision", &root.descriptor.owner)
        .unwrap();
    let original = publication.context();
    let permissions = original.compiler_source_support().native_availability();
    let root_permissions = permissions
        .rows()
        .find(|row| {
            row.target_original(row.original_owner())
                .unwrap()
                .descriptor
                .id
                == root.descriptor.id
        })
        .unwrap();
    assert!(root
        .native_group_ordinals
        .iter()
        .all(|ordinal| root_permissions.permits(*ordinal)));
    assert_eq!(producer, original.toolchain_identity_sha256());
    let ArtifactPayload::Original(root_product) = &root.payload else {
        unreachable!()
    };
    let ArtifactPayload::Original(helper_product) = &helper.payload else {
        unreachable!()
    };
    let helper_second = helper
        .native_group_ordinals
        .iter()
        .copied()
        .find(|ordinal| {
            original_native_group_definitions(helper_product, *ordinal)
                .unwrap()
                .export_contracts()
                .any(|contract| {
                    let identity = &contract.unwrap().identity;
                    identity.unit == helper.descriptor.owner.unit
                        && identity.module == helper.descriptor.owner.module
                        && identity.occurrence == "second"
                })
        })
        .expect("the actual helper product exports second");
    // Record the actual producer's exact closures before any generated demand,
    // custody attachment or recovery. Later inventory membership is no oracle
    // for whether a target used that immutable issuer.
    let mut publication_issuer_groups = BTreeSet::new();
    for (index, ordinal) in ordinals.iter().enumerate() {
        let definitions = original_native_group_definitions(root_product, *ordinal).unwrap();
        assert_eq!(
            definitions.globals().iter().any(|global| {
                global.identity.unit == helper.descriptor.owner.unit
                    && global.identity.module == helper.descriptor.owner.module
                    && global.identity.occurrence == "second"
            }),
            index == 1,
            "the compiled bodies retain the distinguishing Helper.second import"
        );
        let dependency = root_permissions
            .dependency_support(
                NativeGroupKey {
                    artifact: root.descriptor.id,
                    original_ordinal: *ordinal,
                },
                root_product.owner(),
            )
            .unwrap();
        let candidates = dependency.groups().collect::<BTreeSet<_>>();
        assert!(!candidates.is_empty());
        assert!(candidates
            .iter()
            .all(|group| group.binding.artifact() == root.descriptor.id
                && group.original_ordinal == *ordinal));
        let closure = selected_group_carriers(&dependency);
        publication_issuer_groups.extend(closure.keys().copied());
        let helper_groups = closure
            .keys()
            .filter(|group| group.binding.artifact() == helper.descriptor.id)
            .map(|group| group.original_ordinal)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            helper_groups,
            if index == 1 {
                BTreeSet::from([helper_second])
            } else {
                BTreeSet::new()
            },
            "the exact issued group closure distinguishes independent and helper-dependent demand"
        );
    }
    let publication_native_domain = original
        .compiler_input_roles()
        .iter()
        .filter_map(CompilerInputRole::original)
        .chain(
            publication_issuer_groups
                .iter()
                .map(|group| group.binding.artifact()),
        )
        .collect::<BTreeSet<_>>();
    let expected_publication = original
        .compiler_input_roles()
        .into_iter()
        .find(CompilerInputRole::is_published_source_original)
        .unwrap();
    assert!(matches!(
        &expected_publication,
        CompilerInputRole::PublishedSourceOriginal { .. }
    ));
    let initial_groups = original.artifact_view().selected_native_groups();
    let wire_context = original;
    let wire_root = root;
    let wire_helper = helper;
    let issued_rows = recorded_rows(wire_context);
    let wire_bytes = serde_json::to_vec(&issued_rows).unwrap();
    let wire_roles: RecordedRows = serde_json::from_slice(&wire_bytes).unwrap();
    assert_eq!(serde_json::to_vec(&wire_roles).unwrap(), wire_bytes);
    let wire_owner = restore_recorded_rows(wire_context, &wire_roles).unwrap();
    assert_eq!(
        wire_owner.artifact_view().capture_graph_selection(),
        wire_context.artifact_view().capture_graph_selection()
    );
    let result = runner.run(&(0..ordinals.len(), operations(ordinals.len())), |(initial, history)| {
        callbacks.set(callbacks.get() + 1);
        let mut expected_roles = original.compiler_input_roles();
        let mut expected_artifacts = original.artifact_view().artifact_ids();
        let mut expected_lexical = original.lexical_graph().iter()
            .map(|node| (node.owner.clone(), node.clone())).collect::<BTreeMap<_, _>>();
        let mut demanded = BTreeSet::from([ordinals[initial]]);
        let mut context = original.as_ref().clone();
        let mut live_publication = Arc::clone(&publication);
        let mut outputs = BTreeMap::new();
        let mut output_producers: BTreeMap<u32, (
            CapturedCompilerStage,
            BTreeSet<NativeGroupBinding>, ProductOrigin,
        )> = BTreeMap::new();
        let mut cached_outputs = BTreeSet::new();
        let request_scratch = tempfile::tempdir().unwrap();
        // Every history reaches the causal interaction, even after shrinking:
        // later same-owner body -> compose publication -> durable reconstruction.
        let history = history
            .into_iter()
            .chain([
                Operation::Demand(initial),
                Operation::Demand((initial + 1) % ordinals.len()),
                Operation::Demand((initial + 1) % ordinals.len()),
                Operation::Demand((initial + 1) % ordinals.len()),
                Operation::Compose,
                Operation::Recover,
                Operation::Reopen,
                Operation::DuplicateSelection,
            ])
            .chain((0..7).map(Operation::AlterSelection));
        for (step, operation) in history.enumerate() {
            match operation {
                Operation::Demand(index) => {
                    observed[0].set(observed[0].get() + 1);
                    let ordinal = ordinals[index];
                    let ArtifactPayload::Original(product) = &root.payload else {
                        unreachable!()
                    };
                    let definitions = crate::certified_products::original_native_group_definitions(product, ordinal).unwrap();
                    let binding = match &definitions.bindings()[0] {
                        tidepool_repr::execution_schema::Group::NonRecursive(binding) => binding,
                        tidepool_repr::execution_schema::Group::Recursive(bindings) => &bindings[0],
                    };
                    let import = PendingImportOwner::Source {
                        owner: product.owner().clone(),
                        original_ordinal: ordinal,
                        binder: binding.identity.clone(),
                    };
                    let row = context.compiler_source_support().native_availability().rows()
                        .find(|row| row.target_original(row.original_owner()).unwrap().descriptor.id == root.descriptor.id).unwrap();
                    prop_assert!(row.permits(ordinal));
                    let dependency = row.dependency_support(NativeGroupKey {
                        artifact: root.descriptor.id, original_ordinal: ordinal,
                    }, product.owner()).unwrap();
                    let permitted_carriers = selected_group_carriers(&dependency);
                    prop_assert!(!permitted_carriers.is_empty());
                    let module = format!("HistoryOutput{ordinal}");
                    let product = crate::certified_products::tests::recovered_witness_fixtures(&[
                        crate::certified_products::fixture_finalized_product_with_requirements(
                            crate::certified_products::tests::original_groups_fixture_with_interface(
                                &module, vec![(0, vec![import.clone()])], 1, &BTreeMap::new(),
                                format!("{module} interface").into_bytes(),
                            ), producer, Some(BTreeMap::from([(
                                (root.descriptor.owner.unit.clone(), root.descriptor.owner.module.clone()), root.descriptor.interface_sha256,
                            )])),
                        ),
                    ]).remove(0).product;
                    let output = Arc::new(ArtifactEntry::original(producer, product.clone()).unwrap());
                    let canonical = ArtifactEntry::canonical(product.module_interface().clone());

                    let request = ExactCompileContext::new(Arc::new(context.clone()))
                        .prepare_compilation(&request_scratch.path().join(format!("input-{step}")), producer_bytes).unwrap();
                    let operation = InventoryOperation::new(Default::default());
                    let mut selection = CertifiedSourceSelection::from_compiler_inputs(
                        request.compiler_inputs(), &operation,
                    ).unwrap();
                    let existing = request.compiler_inputs().projection().snapshot_roles()
                        .get(&output.descriptor.owner);
                    let emitted_before = outputs.contains_key(&ordinal);
                    prop_assert_eq!(existing.is_some(), emitted_before);
                    if let Some(existing) = existing {
                        prop_assert_eq!(existing.interface(), canonical.descriptor.id);
                        prop_assert_eq!(existing.original(), cached_outputs.contains(&ordinal)
                            .then_some(output.descriptor.id));
                        prop_assert!(request.compiler_inputs().native_availability(output.descriptor.id)
                            .is_some_and(|row| row.permits(0)));
                    }
                    let origin = if emitted_before { ProductOrigin::Cached } else { ProductOrigin::RetainedCore };
                    let expected_output_role = if emitted_before {
                        CompilerInputRole::ReusableOriginal { interface: canonical.descriptor.id, original: output.descriptor.id }
                    } else {
                        CompilerInputRole::InterfaceOnly { interface: canonical.descriptor.id }
                    };
                    selection.admit_fixture_product(&product, origin,
                        product.module_interface(), &operation).unwrap();
                    selection.bind_produced_originals(
                        &IssuedGroupCandidates::bind(Arc::from([]), std::slice::from_ref(&product)).unwrap(),
                    ).unwrap();
                    let completed = crate::declaration_context::CapturedCompilerStage::issue(
                        selection, request.compiler_inputs().artifacts(), vec![output.clone()],
                        &mut PackageInterfaceValidation::default(),
                    ).unwrap();
                    let selection = completed.source_selection();
                    let actual_role = &completed.compiler_inputs().role_projection().snapshot_roles()[&output.descriptor.owner];
                    prop_assert_eq!(actual_role, &expected_output_role,
                        "completed output role: step={} ordinal={} owner={:?} origin={:?} input_role={:?}",
                        step, ordinal, output.descriptor.owner, origin, existing);
                    let output_permission = completed.compiler_inputs().native_availability().rows()
                        .find(|row| row.original_owner() == product.owner()).unwrap();
                    prop_assert!(output_permission.permits(0));
                    prop_assert_eq!(completed.compiler_inputs().native_availability().snapshot_facts().unwrap()[&output.descriptor.id].mode.clone(),
                        crate::declaration_context::NativeTransportMode::Full);
                    prop_assert!(!completed.issued_artifacts().selected_native_groups().iter()
                        .any(|group| group.artifact == output.descriptor.id));
                    let produced = selection.produced_source_receipt(
                        &output.descriptor.owner, completed.issued_artifacts(),
                    ).unwrap();
                    let new_bindings = if let Some(own) = produced {
                        Some(own.own_offer().issued_group_carriers().unwrap()
                            .into_keys().collect::<BTreeSet<_>>())
                    } else {
                        prop_assert!(emitted_before && cached_outputs.contains(&ordinal));
                        let (prior_stage, prior_bindings, prior_origin) = output_producers.get(&ordinal)
                            .expect("carried Cached input must retain its actual earlier producer");
                        let definitions = crate::certified_products::original_native_group_definitions(&product, 0).unwrap();
                        let export = definitions.export_contracts().next().unwrap().unwrap();
                        let source = ReceiptImportOwner::Source {
                            unit: product.owner().unit.clone(), module: product.owner().module.clone(),
                            module_version: (*prior_origin != ProductOrigin::RetainedCore).then(|| product.owner().module_version.clone()),
                            original_ordinal: 0, binder: export.identity.clone(),
                        };
                        let prior_source = prior_stage.source_selection().target_source_entry(&source).unwrap();
                        let prior = prior_source.entry();
                        prop_assert_eq!(prior.as_ref(), output.as_ref());
                        let ArtifactPayload::Original(prior_product) = &prior.payload else { unreachable!() };
                        prop_assert_eq!(prior_product.product_bytes(), product.product_bytes());
                        prop_assert_eq!(prior_product.certification_bytes(), product.certification_bytes());
                        prop_assert_eq!(prior_product.module_interface(), product.module_interface());
                        let key = NativeGroupKey { artifact: output.descriptor.id, original_ordinal: 0 };
                        prop_assert!(selection.current_product(key, &output).unwrap().is_none());
                        let carried = output_permission.dependency_support(key, product.owner()).unwrap()
                            .groups().collect::<BTreeSet<_>>();
                        let prior_own = prior_bindings.iter().filter(|group|
                            group.binding.artifact() == output.descriptor.id && group.original_ordinal == 0)
                            .copied().collect::<BTreeSet<_>>();
                        prop_assert_eq!(prior_own.len(), 1);
                        prop_assert!(prior_own.is_subset(&carried));
                        carried_reuses.set(carried_reuses.get() + 1);
                        None
                    };
                    let support = crate::artifact_inventory::CompilerSourceSupport::close_complete_output(completed.compiler_inputs()).unwrap();
                    context = context.extend_issued_compiler_support(&support).unwrap();
                    if let Some(bindings) = new_bindings {
                        output_producers.insert(ordinal, (completed, bindings, origin));
                    }
                    prop_assert_eq!(&output.requirements, &vec![root.descriptor.owner.clone()]);
                    let output_lexical = ExactLexicalNode {
                        owner: output.descriptor.owner.clone(),
                        imports: vec![root.descriptor.owner.clone()],
                    };
                    let mut lexical = context.lexical_graph().to_vec();
                    lexical.push(output_lexical.clone());
                    context = context.extend_lexical_joins(&[], &lexical).unwrap();
                    expected_lexical.insert(output_lexical.owner.clone(), output_lexical);
                    let definitions = crate::certified_products::original_native_group_definitions(
                        match &output.payload { ArtifactPayload::Original(product) => product, _ => unreachable!() }, 0,
                    ).unwrap();
                    let binding = match &definitions.bindings()[0] {
                        tidepool_repr::execution_schema::Group::NonRecursive(binding) => binding,
                        tidepool_repr::execution_schema::Group::Recursive(bindings) => &bindings[0],
                    };
                    let output_import = PendingImportOwner::Source {
                        owner: match &output.payload { ArtifactPayload::Original(product) => product.owner().clone(), _ => unreachable!() },
                        original_ordinal: 0,
                        binder: binding.identity.clone(),
                    };
                    if emitted_before { cached_outputs.insert(ordinal); }
                    expected_roles.retain(|role| role.interface() != canonical.descriptor.id);
                    expected_roles.push(expected_output_role);
                    if outputs.insert(ordinal, (output.clone(), output_import, permitted_carriers)).is_none() {
                        expected_artifacts.extend([output.descriptor.id, canonical.descriptor.id]);
                    }
                    demanded.insert(ordinal);
                }
                Operation::Compose => {
                    observed[1].set(observed[1].get() + 1);
                    context = context
                        .with_published_source_originals(&live_publication)
                        .unwrap();
                }
                Operation::Recover => {
                    observed[2].set(observed[2].get() + 1);
                    let before = context.artifact_view().clone();
                    let roles = context.compiler_input_roles();
                    let before_publications = context.published_source_original_selections().unwrap();
                    prop_assert_eq!(before_publications.len(), 1);
                    let pre_recovery_publication = Arc::clone(&before_publications[0]);
                    context = restored(&context).unwrap();
                    prop_assert_eq!(context.artifact_view(), &before);
                    prop_assert_eq!(context.compiler_input_roles(), roles);
                    let reopened = context.published_source_original_selections().unwrap();
                    prop_assert_eq!(reopened.len(), 1);
                    prop_assert!(pre_recovery_publication.same_recorded_facts(&reopened[0]));
                    prop_assert!(!pre_recovery_publication.same_authenticated_selection(&reopened[0]));
                    let before_refusal = context.clone();
                    let refusal_graph = context.artifact_view().capture_graph_selection();
                    let refusal_roles = context.compiler_input_roles();
                    let stale = context.clone().with_published_source_originals(&pre_recovery_publication)
                        .map(|_| ());
                    prop_assert!(matches!(&stale, Err(CompileError::ArtifactInventory(error))
                        if matches!(&error.failure, crate::artifact_inventory::ArtifactInventoryFailure::AcquiredHomeConflict { conflict }
                            if conflict.reason == crate::artifact_inventory::AcquiredHomeConflictReason::PhysicalIssuance)),
                        "pre-recovery publication remains a distinct acquired owner: {stale:?}");
                    let error = stale.unwrap_err();
                    let diagnostic = crate::failclass::classify_compile(&error);
                    prop_assert_eq!(diagnostic.class, crate::failclass::FailureClass::VersionSkew);
                    let CompileError::ArtifactInventory(error) = error else { unreachable!() };
                    let crate::artifact_inventory::ArtifactInventoryFailure::AcquiredHomeConflict { conflict } = &error.failure else { unreachable!() };
                    prop_assert_eq!(conflict.existing.binding, conflict.incoming.binding);
                    prop_assert_eq!(conflict.existing.code, conflict.incoming.code);
                    prop_assert_eq!(conflict.comparison.same_selected_issuance, Some(false));
                    let operation = InventoryOperation::new(Default::default());
                    let existing = context.compiler_source_support().acquired_native_closures()
                        .group_owner(conflict.existing.binding, &operation).unwrap().unwrap();
                    let incoming = pre_recovery_publication.context().compiler_source_support().acquired_native_closures()
                        .group_owner(conflict.incoming.binding, &operation).unwrap().unwrap();
                    let left = existing.issued_home_row().unwrap();
                    let right = incoming.issued_home_row().unwrap();
                    let a = left.product();
                    let b = right.product();
                    let observed = &conflict.comparison;
                    prop_assert_eq!(observed.same_origin, a.origin == b.origin);
                    prop_assert_eq!(observed.same_owner, a.owner == b.owner);
                    prop_assert_eq!(observed.same_group_allocation, Arc::ptr_eq(&a.group, &b.group));
                    prop_assert_eq!(observed.same_pending_imports_allocation, Arc::ptr_eq(&a.imports, &b.imports));
                    prop_assert_eq!(observed.same_site_metadata, a.site_metadata == b.site_metadata);
                    prop_assert_eq!(observed.groups_equal, a.group == b.group);
                    prop_assert_eq!(observed.pending_imports_equal, a.imports == b.imports);
                    prop_assert!(observed.existing_selected_row && observed.incoming_selected_row);
                    prop_assert_eq!(observed.selected_imports_equal, Some(left.imports == right.imports));
                    prop_assert_eq!(observed.original_imports_equal, Some(left.original_imports == right.original_imports));
                    for (source, observed) in [(&context, &conflict.existing), (pre_recovery_publication.context().as_ref(), &conflict.incoming)] {
                        let acquired = source.compiler_source_support().acquired_native_closures()
                            .group_owner(observed.binding, &operation).unwrap().expect("reported occurrence belongs to actual failed side");
                        let crate::linked_native::NativeCodeGrant::Home { binding, product } = acquired.grant() else { unreachable!() };
                        prop_assert_eq!(observed.binding, binding);
                        prop_assert_eq!(observed.module_version, product.owner().module_version.0);
                        prop_assert_eq!(observed.interface_sha256, product.owner().skinny_iface_sha256);
                        prop_assert_eq!(observed.product_sha256, product.owner().product_sha256);
                        prop_assert_eq!(observed.code, *acquired.code().id().as_bytes());
                        prop_assert_eq!(observed.closure, *acquired.closure().identity());
                    }
                    prop_assert!(matches!(diagnostic.cause,
                        Some(crate::failclass::CompileFailureCause::ArtifactInventory { failure, native_refusal: None })
                        if failure == error.failure), "classification preserves exact typed HOME conflict");
                    prop_assert!(context.same_authenticated_context(&before_refusal));
                    prop_assert_eq!(context.artifact_view().capture_graph_selection(), refusal_graph);
                    prop_assert_eq!(context.compiler_input_roles(), refusal_roles);
                    stale_publication_refusals.set(stale_publication_refusals.get() + 1);
                    live_publication = Arc::clone(&reopened[0]);
                    context = context.with_published_source_originals(&live_publication).unwrap();
                    recovered_publication_composes.set(recovered_publication_composes.get() + 1);
                }
                Operation::Reopen => {
                    observed[3].set(observed[3].get() + 1);
                    let reopened = context.published_source_original_selections().unwrap();
                    prop_assert_eq!(reopened.len(), 1);
                    prop_assert_eq!(
                        reopened[0].context().compiler_input_roles().into_iter()
                            .find(CompilerInputRole::is_published_source_original).unwrap(),
                        expected_publication.clone()
                    );
                    prop_assert_eq!(
                        reopened[0]
                            .context()
                            .artifact_view()
                            .selected_native_groups(),
                        initial_groups.clone()
                    );
                }
                Operation::AlterSelection(partition) => {
                    observed[4].set(observed[4].get() + 1);
                    let issued_rows = recorded_rows(wire_context);
                    if partition == 6 {
                        let mut altered = issued_rows.clone();
                        let dependency = altered
                            .iter_mut()
                            .find(|(_, row)| row.original() == Some(wire_helper.descriptor.id))
                            .unwrap();
                        dependency.1 = crate::exact_context::RecordedCompilerRow::InterfaceOnly {
                            interface: dependency.1.interface(),
                        };
                        prop_assert!(restore_recorded_rows(wire_context, &altered).is_err());
                        refusals[6].set(refusals[6].get() + 1);
                        continue;
                    }
                    let published = issued_rows
                        .iter()
                        .position(|(_, row)| row.publication().is_some())
                        .unwrap();
                    let mut roles = serde_json::to_value(&issued_rows).unwrap();
                    let issued = roles[published].clone();
                    let graph = &mut roles[published][1]["provenance"]["birth"]["selection"]["graph"];
                    match partition {
                        0 => graph["native_groups"].as_array_mut().unwrap().clear(),
                        1 => {
                            let groups = graph["native_groups"].as_array_mut().unwrap();
                            let roots = groups.iter().map(|group|
                                serde_json::from_value::<NativeGroupBinding>(group.clone()).unwrap())
                                .filter(|group| group.binding.artifact() == wire_root.descriptor.id
                                    && ordinals.contains(&group.original_ordinal))
                                .collect::<Vec<_>>();
                            prop_assert!(!roots.is_empty(), "mutation names an exact selected Root, independently of helper row order");
                            let mut unissued = roots[0];
                            unissued.original_ordinal = (0..=u32::MAX).find(|ordinal|
                                crate::certified_products::original_native_group_definitions(
                                    match &wire_root.payload { ArtifactPayload::Original(product) => product, _ => unreachable!() },
                                    *ordinal,
                                ).is_none()
                            ).unwrap();
                            groups.push(serde_json::to_value(unissued).unwrap());
                        }
                        2 => graph["bindings"].as_array_mut().unwrap().clear(),
                        3 => {
                            let bindings = graph["bindings"].as_array_mut().unwrap();
                            let scope = bindings[0]["selection"].as_array_mut().unwrap();
                            scope[0] = serde_json::json!(scope[0].as_u64().unwrap() ^ 1);
                        }
                        4 => graph["namespace"].as_array_mut().unwrap().clear(),
                        5 => {
                            let digest =
                                roles[published][1]["provenance"]["birth"]["selection_sha256"].as_array_mut().unwrap();
                            digest[0] = serde_json::json!(digest[0].as_u64().unwrap() ^ 1);
                        }
                        _ => unreachable!(),
                    }
                    prop_assert_ne!(&roles[published], &issued);
                    let altered: RecordedRows = serde_json::from_value(roles).unwrap();
                    prop_assert!(restore_recorded_rows(wire_context, &altered).is_err());
                    refusals[usize::from(partition)]
                        .set(refusals[usize::from(partition)].get() + 1);
                }
                Operation::DuplicateSelection => {
                    // Semantic equality does not admit a noncanonical wire selection.
                    let issued_rows = recorded_rows(wire_context);
                    let published = issued_rows
                        .iter()
                        .position(|(_, row)| row.publication().is_some())
                        .unwrap();
                    let mut roles = serde_json::to_value(&issued_rows).unwrap();
                    let baseline_wire: RecordedRows = serde_json::from_value(roles.clone()).unwrap();
                    let bindings = roles[published][1]["provenance"]["birth"]["selection"]["graph"]["bindings"]
                        .as_array_mut()
                        .unwrap();
                    bindings.push(bindings[0].clone());
                    let repeated: RecordedRows = serde_json::from_value(roles).unwrap();
                    prop_assert_eq!(&repeated, &baseline_wire);
                    prop_assert!(restore_recorded_rows(wire_context, &repeated).is_err());
                    duplicate_refusals.set(duplicate_refusals.get() + 1);
                }
            }
            let actual_roles = context.compiler_input_roles();
            prop_assert_eq!(actual_roles.len(), expected_roles.len());
            prop_assert!(expected_roles.iter().all(|role| actual_roles.contains(role)));
            prop_assert_eq!(context.lexical_graph().iter()
                .map(|node| (node.owner.clone(), node.clone())).collect::<BTreeMap<_, _>>(),
                expected_lexical.clone());
            prop_assert_eq!(actual_roles.iter().find(|role| role.is_published_source_original()).unwrap(),
                &expected_publication);
            let mut actual_artifacts = context.artifact_view().artifact_ids();
            actual_artifacts.sort_unstable();
            let mut expected_artifacts_sorted = expected_artifacts.clone();
            expected_artifacts_sorted.sort_unstable();
            prop_assert_eq!(actual_artifacts, expected_artifacts_sorted);
            // Recorded source choices are independent of later executable demand.
            prop_assert_eq!(context.artifact_view().selected_native_groups(), initial_groups.clone());
            if !outputs.is_empty() {
                // Each emission has its own physical producer. Recovery of the
                // context preserves availability, not same-program Source identity.
                let mut aggregate_targets = BTreeSet::new();
                for (ordinal, (output, _, permitted_carriers)) in &outputs {
                    let (physical, expected_bindings, origin) = &output_producers[ordinal];
                    let ArtifactPayload::Original(product) = &output.payload else { unreachable!() };
                    let mut observations = source_target_observations(&[(product, 0)]);
                    if *origin == ProductOrigin::RetainedCore {
                        let ReceiptImportOwner::Source { module_version, .. } = &mut observations[0].owner
                            else { unreachable!() };
                        *module_version = None;
                    }
                    let prepared = prepared_target_fixture(&observations);
                    let inventory = physical.issued_artifacts().inventory();
                    let baseline = physical.issued_artifacts().capture_graph_selection().native_groups
                        .into_iter().collect::<BTreeSet<_>>();
                    let before_target = inventory.metrics().issued_scope_nodes;
                    let mut validation = PackageInterfaceValidation::default();
                    let observed = AuthenticatedTargetImports::issue(
                        &prepared, &observations, &validation.inventory,
                    ).unwrap();
                    let target = inventory.select_native_target(
                        physical.physical_cohort(),
                        observed, None, None, &[], &BTreeMap::new(), &mut validation,
                    ).unwrap();
                    let groups = target.resolve().unwrap().groups().clone();
                    prop_assert_eq!(&groups, expected_bindings);
                    prop_assert_eq!(inventory.metrics().issued_scope_nodes, before_target);
                    let edges = target.artifacts().binding_dependencies();
                    prop_assert!(edges.iter().any(|(dependent, required, edge)| {
                        matches!((dependent, required), (
                            crate::artifact_inventory::ArtifactBindingNode::Group(dependent),
                            crate::artifact_inventory::ArtifactBindingNode::Group(required),
                        ) if dependent.binding.artifact() == output.descriptor.id
                            && dependent.original_ordinal == 0
                            && permitted_carriers.get(required).is_some_and(|carrier| edges.iter().any(|(source, target, edge)| {
                                source == &crate::artifact_inventory::ArtifactBindingNode::Group(*required)
                                    && target == &crate::artifact_inventory::ArtifactBindingNode::Artifact(*carrier)
                                    && matches!(edge, crate::artifact_inventory::ArtifactDependency::Interface)
                            })))
                            && matches!(edge, crate::artifact_inventory::ArtifactDependency::NativeGroup {
                                dependent_ordinal: 0, required_ordinal,
                            } if required_ordinal == ordinal)
                    }), "target output requires the previously permitted Root group with its issuing carrier edge: expected={:?}, actual={:?}", permitted_carriers, edges);
                    let expected_target = permitted_carriers.keys().map(|group| NativeGroupKey {
                        artifact: group.binding.artifact(), original_ordinal: group.original_ordinal,
                    }).chain(std::iter::once(NativeGroupKey {
                        artifact: output.descriptor.id, original_ordinal: 0,
                    })).collect::<BTreeSet<_>>();
                    let expected_retained = baseline.union(expected_bindings)
                        .copied().collect::<BTreeSet<_>>();
                    prop_assert_eq!(target.artifacts().capture_graph_selection().native_groups
                        .into_iter().collect::<BTreeSet<_>>(), expected_retained);
                    let actual_target = groups.iter().map(|group| NativeGroupKey {
                        artifact: group.binding.artifact(), original_ordinal: group.original_ordinal,
                    }).collect::<BTreeSet<_>>();
                    prop_assert_eq!(&actual_target, &expected_target);
                    aggregate_targets.extend(actual_target);
                    let issued_groups = groups.iter().filter(|group| publication_native_domain.contains(&group.binding.artifact()))
                        .all(|group| publication_issuer_groups.contains(group));
                    let selected = context.published_source_original_selections_for_target(&groups, target.imports()).unwrap();
                    prop_assert_eq!(selected.len(), usize::from(issued_groups),
                        "target policy follows exact issuer-owned dependency groups: {:?}", groups);
                }
                let expected_targets = outputs.values().flat_map(|(output, _, carriers)|
                    carriers.keys().map(|group| NativeGroupKey {
                        artifact: group.binding.artifact(), original_ordinal: group.original_ordinal,
                    }).chain(std::iter::once(NativeGroupKey {
                        artifact: output.descriptor.id, original_ordinal: 0,
                    }))
                ).collect::<BTreeSet<_>>();
                prop_assert_eq!(&aggregate_targets, &expected_targets);
                // The real issuer's selection is fixed; later demand may add a
                // different closure, but may not rewrite that publication proof.
                prop_assert_eq!(context.artifact_view().selected_native_groups(), initial_groups.clone());
            }
            let exact_request = ExactCompileContext::new(Arc::new(context.clone()))
                .prepare_compilation(&request_scratch.path().join(format!("published-wire-{step}")), producer_bytes).unwrap();
            let mut exact_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
            let exact_request = exact_request.materialize(&mut exact_request_resources).unwrap();
            let bytes = std::fs::read(&exact_request.manifest).unwrap();
            let scope: Value = ciborium::de::from_reader(bytes.as_slice()).unwrap();
            let scope = scope.as_array().unwrap();
            prop_assert_eq!(scope.len(), 13);
            prop_assert_eq!(&scope[0], &Value::Text("TPEXACTSCOPE".into()));
            prop_assert_eq!(&scope[1], &Value::Text("19".into()));
            prop_assert_eq!(&scope[12], &Value::Array(vec![]));
            let Value::Array(rows) = &scope[9] else { unreachable!() };
            let Value::Array(row) = &rows[0] else {
                unreachable!()
            };
            let Value::Array(dependencies) = &row[7] else {
                unreachable!()
            };
            prop_assert_eq!(dependencies.len(), 1, "the published source has exactly its authored helper dependency");
            prop_assert_eq!(context.published_source_original_selections().unwrap().len(), 1);
            prop_assert_eq!(
                context.compiler_metadata_snapshot().unwrap().entries[&helper.descriptor.owner]
                    .descriptor
                    .id,
                helper.descriptor.id
            );
        }
        prop_assert!(demanded.len() >= 2);
        Ok(())
    });
    eprintln!(
        "publication history configured_cases={configured_cases} callbacks={} demand={} compose={} recovery={} reopen={} refusal={}",
        callbacks.get(),
        observed[0].get(),
        observed[1].get(),
        observed[2].get(),
        observed[3].get(),
        observed[4].get()
    );
    eprintln!(
        "publication refusal cases missing_groups={} unissued_group={} missing_bindings={} wrong_binding_scope={} wrong_namespace={} wrong_digest={} changed_dependency_role={}",
        refusals[0].get(),
        refusals[1].get(),
        refusals[2].get(),
        refusals[3].get(),
        refusals[4].get(),
        refusals[5].get(),
        refusals[6].get()
    );
    eprintln!(
        "publication duplicate-row refusals={}",
        duplicate_refusals.get()
    );
    eprintln!(
        "publication carried producer reuses={}",
        carried_reuses.get()
    );
    eprintln!(
        "publication acquired lineage stale_composition_refusals={} recovered_compositions={}",
        stale_publication_refusals.get(),
        recovered_publication_composes.get(),
    );
    result.unwrap();
    assert!(stale_publication_refusals.get() >= configured_cases as usize);
    assert_eq!(
        stale_publication_refusals.get(),
        recovered_publication_composes.get()
    );
    assert!(duplicate_refusals.get() >= configured_cases as usize);
    assert!(carried_reuses.get() >= configured_cases as usize);
    assert!(refusals
        .iter()
        .all(|count| count.get() >= configured_cases as usize));
}

#[test]
fn finite_transport_follows_only_the_selected_original_binding_branch() {
    use crate::artifact_inventory::{ArtifactInventory, CompilerInputProjection};
    let producer = CanonicalProducerIdentity::from_producer_bytes(BRANCH_PRODUCER).sha256();
    let leaves = [("LeftLeaf", 17), ("RightLeaf", 31)].map(|(module, ordinal)| {
        let product = fixture_finalized_product(
            original_groups_fixture_with_interface(
                module,
                vec![(ordinal, vec![])],
                1,
                &BTreeMap::new(),
                module.as_bytes().to_vec(),
            ),
            producer,
        );
        Arc::new(ArtifactEntry::original(producer, product).unwrap())
    });
    let inventory = ArtifactInventory::default();
    let view = inventory
        .admit_shared(&inventory.empty_view(), leaves.to_vec())
        .unwrap();
    let leaf_support = crate::declaration_context::issue_fixture_compiler_support(
        CompilerInputProjection::from_issued_entries(&leaves).unwrap(),
        view,
        &mut PackageInterfaceValidation::default(),
    )
    .unwrap();
    let source_context = |support: &crate::artifact_inventory::CompilerSourceSupport| {
        ExactDeclarationContext::empty()
            .extend_issued_compiler_support(support)
            .unwrap()
    };
    let leaf_context = source_context(&leaf_support);
    let (child_context, child, child_edges) = issue_branch_product(
        &leaf_context,
        "ForkingChild",
        &[(7, &leaves[0], 17), (11, &leaves[1], 31)],
    );
    let child_input = Arc::new(child_context.clone())
        .fixture_compiler_inputs()
        .unwrap();
    let retained_child = crate::declaration_context::OriginalCompilerInputs::from_issued_support(
        child_input.compiler_source_support(),
    );
    let branches = [(7, 17), (11, 31)].map(|(ordinal, leaf_ordinal)| {
        let (whole, parent, parent_edges) =
            issue_branch_product(&child_context, "FiniteParent", &[(13, &child, ordinal)]);
        (ordinal, leaf_ordinal, whole, parent, parent_edges)
    });
    for (index, (ordinal, leaf_ordinal, whole, parent, parent_edges)) in
        branches.into_iter().enumerate()
    {
        let roots = BTreeSet::from([parent.descriptor.owner.clone()]);
        let whole = whole.compiler_source_support();
        let parent_only = source_context(&whole.source_support(&roots).unwrap())
            .retain_issued_native_inputs(&retained_child)
            .unwrap();
        // A TYPE row may legitimately retain both executable offers in custody.
        // Inspection still serves only the closure of its rendered direct Original.
        let with_types = source_context(&whole.for_source_owners(&roots).unwrap())
            .retain_issued_native_inputs(&retained_child)
            .unwrap();
        for (includes_types, issued) in [(false, &parent_only), (true, &with_types)] {
            for cold in [false, true] {
                let context = if cold {
                    restored(issued).unwrap()
                } else {
                    issued.clone()
                };
                let prior = context
                    .compiler_source_support()
                    .native_availability()
                    .issued_row(child.descriptor.id)
                    .unwrap();
                assert!(prior.permits(ordinal));
                let other = if ordinal == 7 { 11 } else { 7 };
                assert_eq!(prior.permits(other), includes_types,
                "sibling custody before lowering: selected={ordinal}, type={includes_types}, cold={cold}");
                let directory = tempfile::tempdir().unwrap();
                let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
                let compiler = ExactCompileContext::new(Arc::new(context));
                let mut plans =
                    vec![compiler.prepare_inspection(directory.path(), BRANCH_PRODUCER, None)];
                if !includes_types {
                    plans.push(compiler.prepare_compilation(directory.path(), BRANCH_PRODUCER));
                    plans.push(compiler.prepare_activation_preview(
                        directory.path(),
                        BRANCH_PRODUCER,
                        Value::Null,
                        None,
                    ));
                }
                for plan in plans {
                    let request = plan.unwrap().materialize(&mut resources).unwrap();
                    let manifest: Value =
                        ciborium::de::from_reader(std::fs::File::open(&request.manifest).unwrap())
                            .unwrap();
                    let fields = manifest.as_array().unwrap();
                    assert_eq!(fields.len(), 13);
                    assert_eq!(fields[1], value_text("19"));
                    let direct = fields[6].as_array().unwrap();
                    assert_eq!(direct.len(), 1);
                    assert_eq!(direct[0].as_array().unwrap()[1], value_text("FiniteParent"));
                    assert_eq!(
                        direct[0].as_array().unwrap()[9],
                        value_text("compiler-original")
                    );
                    let resolutions = fields[11].as_array().unwrap();
                    assert_eq!(
                        resolutions.len(),
                        2,
                        "only the chosen child's OriginalBinding can enter the parent request"
                    );
                    for edge in [&parent_edges[0], &child_edges[index]] {
                        assert!(
                            resolutions.contains(edge),
                            "missing certified resolution {edge:?} from {resolutions:?}"
                        );
                    }
                    let history = fields[12].as_array().unwrap();
                    assert_eq!(history.len(), 2);
                    for (entry, group) in [(&child, ordinal), (&leaves[index], leaf_ordinal)] {
                        let ArtifactPayload::Original(product) = &entry.payload else {
                            unreachable!()
                        };
                        assert!(
                            history.iter().any(|row| {
                                let row = row.as_array().unwrap();
                                row[0] == value_text(&product.owner().unit)
                                    && row[1] == value_text(&product.owner().module)
                                    && row[2] == value_text(hex(&product.owner().module_version.0))
                                    && row[6] == Value::Array(vec![Value::Integer(group.into())])
                                    && row[7] == Value::Bytes(entry.descriptor.id.0.to_vec())
                            }),
                            "missing exact historical group {group} for {}",
                            entry.descriptor.owner.module
                        );
                    }
                    if includes_types {
                        continue;
                    }
                    let selection = request.fixture_physical_source_selection(
                        &InventoryOperation::new(Default::default()),
                    );
                    for (leaf, leaf_ordinal) in leaves.iter().zip([17, 31]) {
                        let ArtifactPayload::Original(product) = &leaf.payload else {
                            unreachable!()
                        };
                        let owner = product.owner();
                        let fresh = ReceiptImportOwner::Source {
                            unit: owner.unit.clone(),
                            module: owner.module.clone(),
                            module_version: Some(owner.module_version.clone()),
                            original_ordinal: leaf_ordinal,
                            binder: product
                                .original_native()
                                .group(leaf_ordinal)
                                .unwrap()
                                .group()
                                .binders()[0]
                                .clone(),
                        };
                        assert!(matches!(selection.target_source_entry(&fresh),
                        Err(CertificationError::SourceOutsideCompilerSelection {owner, ..}) if owner == leaf.descriptor.owner));
                    }
                }
            }
        }
    }
}

const BRANCH_PRODUCER: &[u8] = b"nested-original-resolution";

/// Issue the exact compiler import pairs first, then certify the authored
/// cohort that consumes them. The wire oracle records those pairs at issuance.
fn issue_branch_product(
    input: &ExactDeclarationContext,
    module: &str,
    imports: &[(u32, &Arc<ArtifactEntry>, u32)],
) -> (ExactDeclarationContext, Arc<ArtifactEntry>, Vec<Value>) {
    use crate::artifact_inventory::ArtifactPayload;
    use crate::declaration_context::ProductCompilerInputs;
    let producer = CanonicalProducerIdentity::from_producer_bytes(BRANCH_PRODUCER).sha256();
    let input = Arc::new(input.clone()).fixture_compiler_inputs().unwrap();
    let source = input.shared_compiler_source_support();
    let mut groups = Vec::new();
    let mut receipts = Vec::new();
    let mut wire_edges = Vec::new();
    let pair = |binding: ArtifactBinding| {
        Value::Array(vec![
            Value::Bytes(binding.artifact.0.to_vec()),
            Value::Bytes(binding.selection.0.to_vec()),
        ])
    };
    for &(ordinal, target, target_ordinal) in imports {
        let ArtifactPayload::Original(product) = &target.payload else {
            unreachable!()
        };
        let role = source
            .compiler_primary_input(&target.descriptor.owner)
            .unwrap()
            .unwrap();
        let interface = role.interface();
        let original = role
            .original()
            .expect("the prior segment selected this Original");
        let owner = product.owner();
        let binder = product
            .original_native()
            .group(target_ordinal)
            .unwrap()
            .group()
            .binders()[0]
            .clone();
        groups.push((
            ordinal,
            vec![PendingImportOwner::Source {
                owner: owner.clone(),
                original_ordinal: target_ordinal,
                binder: binder.clone(),
            }],
        ));
        receipts.push(vec![ReceiptImportOwner::OriginalBinding {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            interface,
            original,
            binder: binder.clone(),
        }]);
        wire_edges.push(Value::Array(vec![
            value_text("fixture"),
            value_text(module),
            value_text(hex(&[2; 32])),
            Value::Integer(ordinal.into()),
            Value::Integer(0.into()),
            value_text(&owner.unit),
            value_text(&owner.module),
            pair(interface),
            pair(original),
            value_identity(&binder),
            value_text(hex(&owner.module_version.0)),
            Value::Integer(target_ordinal.into()),
        ]));
    }
    let operation = Arc::new(InventoryOperation::new(Default::default()));
    let resolved =
        ResolvedOriginalBindings::issue(source, Arc::clone(&operation), receipts.iter().flatten())
            .unwrap();
    let inputs = ProductCompilerInputs::from_candidates(&input)
        .with_original_bindings(
            OriginalBindingSelection::from_resolved(resolved),
            &operation,
        )
        .unwrap();
    let mut selection =
        CertifiedSourceSelection::from_product_compiler_inputs(&inputs, &operation).unwrap();
    let draft = original_groups_fixture_with_interface(
        module,
        groups,
        2,
        &BTreeMap::new(),
        module.as_bytes().to_vec(),
    );
    let (product, _) =
        original_fixture_with_receipts(producer, draft, receipts, &HomeSourceMetadata::default());
    selection
        .admit_fixture_product(
            &product,
            ProductOrigin::Fresh,
            product.module_interface(),
            &operation,
        )
        .unwrap();
    selection
        .bind_produced_originals(
            &IssuedGroupCandidates::bind(Arc::from([]), std::slice::from_ref(&product)).unwrap(),
        )
        .unwrap();
    let entry = Arc::new(ArtifactEntry::original(producer, product).unwrap());
    let physical = input
        .artifacts()
        .inventory()
        .bind_segment(
            input.artifacts(),
            vec![entry.clone()],
            &selection,
            &mut PackageInterfaceValidation::with_inventory(operation),
        )
        .unwrap();
    let context = ExactDeclarationContext::empty()
        .extend_issued_compiler_support(
            physical
                .captured_stage()
                .compiler_inputs()
                .compiler_source_support(),
        )
        .unwrap();
    for edge in &mut wire_edges {
        edge.as_array_mut()
            .unwrap()
            .push(Value::Bytes(entry.descriptor.id.0.to_vec()));
    }
    (context, entry, wire_edges)
}
