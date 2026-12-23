fn assert_warm_clone_prepares_without_encoding(
    context: &Arc<ExactDeclarationContext>,
    producer: &[u8],
    scratch: &Path,
) -> usize {
    let digest = context.semantic_sha256();
    let bytes = context.observation().semantics.len();
    let before = CONTEXT_OBSERVATION_WORK.with(std::cell::Cell::get);
    let cloned = Arc::new(context.as_ref().clone());
    let request = cloned.prepare_compilation(scratch, producer).unwrap();
    assert_eq!(request.semantic_sha256, digest);
    assert_eq!(cloned.semantic_sha256(), digest);
    assert_context_observation_wire(&cloned);
    assert_eq!(
        CONTEXT_OBSERVATION_WORK.with(std::cell::Cell::get),
        before,
        "preparing a warm immutable clone must not encode semantic facts again"
    );
    bytes
}

fn private_directory_census(root: &Path) -> (usize, u64) {
    let mut pending = vec![root.to_path_buf()];
    let mut files = 0;
    let mut bytes = 0;
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.is_symlink());
        if metadata.is_dir() {
            pending.extend(
                std::fs::read_dir(path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else {
            assert!(metadata.is_file());
            files += 1;
            bytes += metadata.len();
        }
    }
    (files, bytes)
}

fn private_directory_file_bytes(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = BTreeMap::new();
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.is_symlink());
        if metadata.is_dir() {
            pending.extend(
                std::fs::read_dir(path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else {
            assert!(metadata.is_file());
            files.insert(
                path.strip_prefix(root).unwrap().to_path_buf(),
                std::fs::read(path).unwrap(),
            );
        }
    }
    files
}

fn captured_materialization_context(
    source: &Arc<ExactDeclarationContext>,
    roots: Vec<ArtifactId>,
) -> Arc<ExactDeclarationContext> {
    let support = source
        .compiler_source_support()
        .select_support_roots(roots)
        .unwrap();
    let mut selected = source.as_ref().clone();
    selected = selected.rebuild(|facts| facts.compiler_support = support);
    {
        let updated = crate::exact_context::ExactLexicalSnapshot::default();
        selected = selected.rebuild(|facts| facts.lexical = updated);
    }
    selected.normalize().unwrap();
    Arc::new(selected)
}

fn check_materialized_capture_history(length: usize, first: usize, second: usize, warm: bool) {
    let (mut context, producer) = metadata_fixture();
    let scratch = tempfile::tempdir().unwrap();
    let mut base_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let base = context
        .prepare_compilation(&scratch.path().join("base"), &producer)
        .unwrap()
        .materialize(&mut base_resources)
        .unwrap();
    let mut issued_row_counts = vec![base.materialization.rows.len()];
    let mut previous_artifacts = base.artifacts.clone();
    let mut directory_files = vec![private_directory_file_bytes(
        base.materialization.directory().path(),
    )];
    let mut owners = vec![Arc::downgrade(&base.materialization)];
    let mut directories = vec![base.materialization.directory().path().to_path_buf()];
    // The request owns its closed compiler view and physical cache. Publish
    // that actual support before retiring the request; raw paths and Weak
    // observations do not retain the files for the next history step.
    context = Arc::new(
        context
            .as_ref()
            .clone()
            .extend_issued_compiler_support(base.compiler_inputs().compiler_source_support())
            .unwrap(),
    );
    drop(base);
    let mut avoided_bytes = assert_warm_clone_prepares_without_encoding(
        &context,
        &producer,
        &scratch.path().join("base-clone"),
    );
    let mut ids = Vec::new();
    for index in 0..length {
        let module = format!("CaptureHistory{index}");
        let product = crate::certified_products::fixture_finalized_product(
            support_draft(&module),
            context.owner.facts.producer,
        );
        let recovered = crate::certified_products::tests::recovered_witness_fixtures(
            std::slice::from_ref(&product),
        )
        .remove(0)
        .product;
        assert_eq!(recovered.owner(), product.owner());
        assert_eq!(recovered.interface_bytes(), product.interface_bytes());
        assert_eq!(recovered.product_bytes(), product.product_bytes());
        assert_eq!(
            recovered.certification_bytes(),
            product.certification_bytes()
        );
        assert_eq!(
            crate::certified_products::original_available_groups(&recovered)
                .unwrap()
                .count(),
            0,
            "empty originals still need an authenticated availability census"
        );
        let parent = Arc::clone(&context);
        let parent_digest = parent.semantic_sha256();
        context = Arc::new(
            context
                .as_ref()
                .clone()
                .extend_issued_compiler_support(&match support_offer(&[recovered]) {
                    CompilerSupportFixture::Complete(inputs) => {
                        inputs.compiler_source_support().clone()
                    }
                    CompilerSupportFixture::RecordedRoles { .. } => {
                        unreachable!("closed zero-group output")
                    }
                })
                .unwrap(),
        );
        assert_eq!(parent.semantic_sha256(), parent_digest);
        assert_ne!(context.semantic_sha256(), parent_digest);
        assert_context_observation_wire(&parent);
        assert_context_observation_wire(&context);
        ids.push(
            context.compiler_metadata_snapshot().unwrap().entries[&identity("fixture", &module)]
                .descriptor
                .id,
        );
        let mut request_resources = tidepool_extract_cmd::CompilerInputResources::default();
        let request = context
            .prepare_compilation(&scratch.path().join(format!("item-{index}")), &producer)
            .unwrap()
            .materialize(&mut request_resources)
            .unwrap();
        let owner = &request.materialization;
        assert_eq!(
            owner.rows.len(),
            1,
            "growing contexts still store one new row"
        );
        assert!(owner.rows.contains_key(&ids[index]));
        for artifact in &previous_artifacts {
            assert!(request.artifacts.contains(artifact));
        }
        let mut stored_rows = 0;
        let mut physical_sources = BTreeSet::new();
        owner.visit_owners(&mut BTreeSet::new(), &mut |ancestor| {
            stored_rows += ancestor.rows.len();
            for (id, row) in &ancestor.rows {
                let native = match &row.payload {
                    RetainedArtifactPayload::InterfaceOnly => None,
                    RetainedArtifactPayload::Native {
                        product,
                        certification_path,
                        ..
                    } => Some((product.path.clone(), certification_path.clone())),
                };
                physical_sources.insert((
                    *id,
                    row._directory.path().to_path_buf(),
                    row.interface.path.clone(),
                    native,
                ));
            }
        });
        assert_eq!(
            stored_rows,
            issued_row_counts.iter().sum::<usize>() + 1,
            "retained row metadata grows only with newly issued physical rows"
        );
        assert_eq!(
            stored_rows,
            physical_sources.len(),
            "physical rows have one retained metadata owner"
        );
        for (root, files) in directories.iter().zip(&directory_files) {
            assert_eq!(&private_directory_file_bytes(root), files);
        }
        let new_files = private_directory_file_bytes(owner.directory().path());
        let new_bytes = new_files
            .values()
            .map(|bytes| bytes.len() as u64)
            .sum::<u64>();
        assert_eq!(
            owner.payload_work.written_bytes, new_bytes,
            "only newly issued payloads are written"
        );
        assert!(new_bytes > 0);
        directory_files.push(new_files);
        previous_artifacts = request.artifacts.clone();
        issued_row_counts.push(owner.rows.len());
        owners.push(Arc::downgrade(owner));
        directories.push(owner.directory().path().to_path_buf());
        context = Arc::new(
            context
                .as_ref()
                .clone()
                .extend_issued_compiler_support(request.compiler_inputs().compiler_source_support())
                .unwrap(),
        );
        avoided_bytes += assert_warm_clone_prepares_without_encoding(
            &context,
            &producer,
            &scratch.path().join(format!("clone-{index}")),
        );
    }
    eprintln!(
        "{}",
        serde_json::json!({
            "kind": "context_observation_clone_work",
            "warm_clone_preparations": length + 1,
            "additional_semantic_encodings": 0,
            "semantic_bytes_reused": avoided_bytes,
        })
    );
    let before = directories
        .iter()
        .map(|root| private_directory_census(root))
        .fold((0, 0), |left, right| (left.0 + right.0, left.1 + right.1));
    let issued_rows = issued_row_counts.iter().sum::<usize>();
    let captured = captured_materialization_context(&context, vec![ids[first], ids[second]]);
    let mut expected_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let expected = context
        .prepare_compilation(&scratch.path().join("expected"), &producer)
        .unwrap()
        .materialize(&mut expected_resources)
        .unwrap()
        .artifacts
        .clone();
    if warm {
        let mut request_resources_2 = tidepool_extract_cmd::CompilerInputResources::default();
        let request = captured
            .prepare_compilation(&scratch.path().join("capture"), &producer)
            .unwrap()
            .materialize(&mut request_resources_2)
            .unwrap();
        assert_eq!(request.materialization.payload_work.written_bytes, 0);
        assert!(request
            .artifacts
            .iter()
            .all(|artifact| expected.contains(artifact)));
    }
    let fork = captured_materialization_context(&captured, vec![ids[second]]);
    drop(context);
    let selected_directories = BTreeSet::from([first + 1, second + 1]);
    let selected_census = directories
        .iter()
        .filter(|root| root.is_dir())
        .map(|root| private_directory_census(root))
        .fold((0, 0), |left, right| (left.0 + right.0, left.1 + right.1));
    eprintln!(
        "{}",
        serde_json::json!({
            "kind": "retained_materialization_capture_census", "history_length": length,
            "capture_roots": [first, second], "materialized_before_reselection": warm,
            "before": { "directories": directories.len(), "files": before.0, "bytes": before.1, "issued_rows": issued_rows },
            "captured": { "directories": directories.iter().filter(|root| root.is_dir()).count(), "files": selected_census.0, "bytes": selected_census.1 },
            "required_directories": selected_directories.len(),
            "historical_materialization_owners_alive": owners.iter().filter(|owner| owner.upgrade().is_some()).count(),
            "row_struct_bytes_excludes_shared_payload_and_map_nodes": std::mem::size_of::<RetainedArtifactRow>(),
            "materialization_struct_bytes_excludes_collections_and_shared_payload": std::mem::size_of::<RetainedArtifactMaterialization>(),
            "graph_file_struct_bytes_excludes_path_buffer_and_directory": std::mem::size_of::<OwnedExecutionGraphFile>(),
        })
    );
    assert!(
        owners.iter().all(|owner| owner.upgrade().is_none()),
        "a capture must not retain historical materialization metadata"
    );
    for (index, root) in directories.iter().enumerate() {
        assert_eq!(
            root.is_dir(),
            selected_directories.contains(&index),
            "directory {index} retained beyond its selected facts"
        );
    }
    drop(captured);
    for (index, root) in directories.iter().enumerate() {
        assert_eq!(
            root.is_dir(),
            index == second + 1,
            "reselection retains only its required directory"
        );
    }
    let mut request_resources_3 = tidepool_extract_cmd::CompilerInputResources::default();
    let request = fork
        .prepare_compilation(&scratch.path().join("fork"), &producer)
        .unwrap()
        .materialize(&mut request_resources_3)
        .unwrap();
    assert_eq!(request.artifacts.len(), 1);
    assert_eq!(request.materialization.payload_work.written_bytes, 0);
    assert!(expected.contains(&request.artifacts[0]));
    assert!(request.artifacts[0].interface.path.is_file());
    drop(request);
    drop(fork);
    assert!(
        directories.iter().all(|root| !root.exists()),
        "last capture releases its issued directories"
    );
}

#[test]
fn tiny_materialized_capture_releases_unrelated_history_and_reselects_exact_files() {
    for length in [1, 8, 24] {
        check_materialized_capture_history(length, 0, length - 1, true);
    }
}

proptest::proptest! {
    #![proptest_config({ let mut config = policy_property_config(); config.cases = 48; config })]
    #[test]
    fn materialized_capture_select_fork_drop_matches_directory_oracle(
        length in 1usize..9, first in 0usize..8, second in 0usize..8, warm in proptest::bool::ANY,
    ) {
        check_materialized_capture_history(length, first % length, second % length, warm);
    }
}

#[test]
fn selected_rows_keep_same_issuance_directory_files_until_last_capture() {
    let (mut context, producer) = metadata_fixture();
    let scratch = tempfile::tempdir().unwrap();
    let mut request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let request = context
        .prepare_compilation(&scratch.path().join("full"), &producer)
        .unwrap()
        .materialize(&mut request_resources)
        .unwrap();
    let directory = request.materialization.directory().path().to_path_buf();
    let before = private_directory_census(&directory);
    let before_files = private_directory_file_bytes(&directory);
    context = Arc::new(
        context
            .as_ref()
            .clone()
            .extend_issued_compiler_support(request.compiler_inputs().compiler_source_support())
            .unwrap(),
    );
    let selected = context.compiler_metadata_snapshot().unwrap().entries
        [&identity("fixture", "Beta")]
        .descriptor
        .id;
    let capture = captured_materialization_context(&context, vec![selected]);
    let weak = Arc::downgrade(&request.materialization);
    let issued_row = Arc::downgrade(&request.materialization.rows[&selected]);
    drop(request);
    drop(context);
    assert!(weak.upgrade().is_none());
    assert_eq!(private_directory_file_bytes(&directory), before_files);
    assert_eq!(
        private_directory_census(&directory),
        before,
        "same-directory extra files retain their issuance owner's lifetime"
    );
    let mut request_resources_2 = tidepool_extract_cmd::CompilerInputResources::default();
    let request = capture
        .prepare_compilation(&scratch.path().join("selected"), &producer)
        .unwrap()
        .materialize(&mut request_resources_2)
        .unwrap();
    assert_eq!(request.artifacts.len(), 1);
    assert!(
        std::ptr::eq(
            request
                .materialization
                .selected_rows(&request.transport_metadata)[&selected],
            issued_row.as_ptr(),
        ),
        "selected capture keeps the exact issued physical row"
    );

    assert!(request.artifacts[0].interface.path.starts_with(&directory));
    let interface = &request.artifacts[0].interface.path;
    assert_eq!(
        std::fs::read(interface).unwrap(),
        before_files[interface.strip_prefix(&directory).unwrap()],
        "selected files remain readable after historical metadata is dropped"
    );
    assert_eq!(private_directory_file_bytes(&directory), before_files);
    assert_eq!(request.materialization.payload_work.written_bytes, 0);
    drop(request);
    drop(capture);
    assert!(!directory.exists());
}

#[test]
fn demanded_rows_match_full_postorder_and_preserve_immutable_payloads() {
    let (mut first, producer) = metadata_fixture();
    let (mut second, _) = metadata_fixture();
    let scratch = tempfile::tempdir().unwrap();
    let mut first_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let first_request = first
        .prepare_compilation(&scratch.path().join("first"), &producer)
        .unwrap()
        .materialize(&mut first_request_resources)
        .unwrap();
    let mut second_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let second_request = second
        .prepare_compilation(&scratch.path().join("second"), &producer)
        .unwrap()
        .materialize(&mut second_request_resources)
        .unwrap();
    first = Arc::new(
        first
            .as_ref()
            .clone()
            .extend_issued_compiler_support(
                first_request.compiler_inputs().compiler_source_support(),
            )
            .unwrap(),
    );
    second = Arc::new(
        second
            .as_ref()
            .clone()
            .extend_issued_compiler_support(
                second_request.compiler_inputs().compiler_source_support(),
            )
            .unwrap(),
    );
    let first_owner = &first_request.materialization;
    let second_owner = &second_request.materialization;
    let metadata = first.compiler_metadata_snapshot().unwrap();
    let beta = metadata.entries[&identity("fixture", "Beta")].descriptor.id;
    let narrow = captured_materialization_context(&second, vec![beta]);
    let narrow_metadata = Arc::new(narrow.compiler_metadata_snapshot().unwrap());
    let empty = captured_materialization_context(&first, vec![]);
    let empty_metadata = empty.compiler_metadata_snapshot().unwrap();
    // These overlays share already issued physical row handles. They create
    // neither a certificate nor compiler/native selection authority.
    let overlay = |parents, rows| {
        Arc::new(RetainedArtifactMaterialization {
            checked_value_product: None,
            kind: MaterializationKind::Issued,
            _directory: None,
            _parents: parents,
            rows,
            package_rows: Default::default(),
            groups: Default::default(),
            execution_scope: None,
            graph_paths: Arc::new(BTreeMap::new()),
            payload_work: Default::default(),
        })
    };
    let left = overlay(vec![first_owner.clone()], second_owner.rows.clone());
    let right = overlay(vec![first_owner.clone()], Default::default());
    let diamond = overlay(
        vec![left.clone(), right.clone(), left.clone()],
        Default::default(),
    );
    let root_override = overlay(vec![diamond.clone()], first_owner.rows.clone());
    let reverse = overlay(vec![right, left], Default::default());
    for owner in [&diamond, &root_override, &reverse] {
        for selected in [&metadata, narrow_metadata.as_ref(), &empty_metadata] {
            let wanted = selected
                .entries
                .values()
                .map(|entry| entry.descriptor.id)
                .collect::<BTreeSet<_>>();
            let mut expected = BTreeMap::new();
            owner.visit_owners(&mut BTreeSet::new(), &mut |ancestor| {
                for (id, row) in &ancestor.rows {
                    if wanted.contains(id) {
                        expected.insert(*id, row.as_ref());
                    }
                }
            });
            let actual = owner.selected_rows(selected);
            assert_eq!(
                actual.keys().collect::<Vec<_>>(),
                expected.keys().collect::<Vec<_>>()
            );
            assert!(actual
                .iter()
                .all(|(id, row)| std::ptr::eq(*row, expected[id])));
        }
    }
    assert!(
        std::ptr::eq(
            diamond.selected_rows(&narrow_metadata)[&beta],
            second_owner.rows[&beta].as_ref()
        ),
        "the shared ancestor must not replace the later left branch"
    );
    assert!(std::ptr::eq(
        root_override.selected_rows(&narrow_metadata)[&beta],
        first_owner.rows[&beta].as_ref()
    ));
    let mut selected_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let selected_request = narrow
        .prepare_compilation(&scratch.path().join("selected"), &producer)
        .unwrap()
        .materialize(&mut selected_request_resources)
        .unwrap();
    assert!(std::ptr::eq(
        selected_request
            .materialization
            .selected_rows(&selected_request.transport_metadata)[&beta],
        second_owner.rows[&beta].as_ref(),
    ));
    let payloads = second_owner.rows[&beta]
        .owned_inputs
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let selected_rows = selected_request.test_selected_row_owners();
    assert_eq!(selected_rows.len(), 1);
    assert!(selected_rows[0].ptr_eq(&Arc::downgrade(&second_owner.rows[&beta])));
    assert!(!payloads.is_empty());
    let expected_bytes = payloads
        .iter()
        .map(|payload| payload.bytes().to_vec())
        .collect::<Vec<_>>();
    assert!(expected_bytes.iter().all(|bytes| !bytes.is_empty()));
    drop(selected_request);
    drop(diamond);
    drop(root_override);
    drop(reverse);
    drop(narrow);
    drop(empty);
    drop(first_request);
    drop(second_request);
    drop(first);
    drop(second);
    drop(first_request_resources);
    drop(second_request_resources);
    drop(selected_request_resources);
    assert!(selected_rows.iter().all(|row| row.upgrade().is_none()));
    assert_eq!(
        payloads
            .iter()
            .map(|payload| payload.bytes().to_vec())
            .collect::<Vec<_>>(),
        expected_bytes,
        "immutable bytes survive release of exact row owners and physical request resources"
    );
}

#[test]
fn materialization_frontier_preserves_issuer_precedence_and_narrow_release() {
    let (first, producer) = metadata_fixture();
    let (second, second_producer) = metadata_fixture();
    assert_eq!(producer, second_producer);
    let scratch = tempfile::tempdir().unwrap();
    let mut first_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let first_request = first
        .prepare_compilation(&scratch.path().join("first"), &producer)
        .unwrap()
        .materialize(&mut first_request_resources)
        .unwrap();
    let mut second_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let second_request = second
        .prepare_compilation(&scratch.path().join("second"), &producer)
        .unwrap()
        .materialize(&mut second_request_resources)
        .unwrap();
    let first_owner = &first_request.materialization;
    let second_owner = &second_request.materialization;
    assert_eq!(
        first_owner.rows.keys().collect::<Vec<_>>(),
        second_owner.rows.keys().collect::<Vec<_>>()
    );
    for (id, row) in &first_owner.rows {
        let independent = &second_owner.rows[id];
        assert!(!Arc::ptr_eq(row, independent));
        assert!(!Arc::ptr_eq(&row._directory, &independent._directory));
        assert_eq!(
            std::fs::read(&row.interface.path).unwrap(),
            std::fs::read(&independent.interface.path).unwrap()
        );
        match (&row.payload, &independent.payload) {
            (RetainedArtifactPayload::InterfaceOnly, RetainedArtifactPayload::InterfaceOnly) => {}
            (
                RetainedArtifactPayload::Native {
                    product,
                    certification_path,
                    ..
                },
                RetainedArtifactPayload::Native {
                    product: other,
                    certification_path: other_certification,
                    ..
                },
            ) => {
                assert_eq!(
                    std::fs::read(&product.path).unwrap(),
                    std::fs::read(&other.path).unwrap()
                );
                assert_eq!(
                    std::fs::read(certification_path).unwrap(),
                    std::fs::read(other_certification).unwrap()
                );
            }
            _ => panic!("independent fixtures changed physical payload kind"),
        }
    }
    let metadata = first.compiler_metadata_snapshot().unwrap();
    for (owners, expected) in [
        (
            vec![first_owner.clone(), second_owner.clone()],
            second_owner,
        ),
        (vec![second_owner.clone(), first_owner.clone()], first_owner),
        (vec![first_owner.clone(), first_owner.clone()], first_owner),
    ] {
        let selected = RetainedArtifactMaterialization::select_custody_inputs(
            &owners,
            &metadata.retained,
            &first
                .artifact_view()
                .selected_native_bindings()
                .into_iter()
                .collect(),
        )
        .unwrap();
        assert_eq!(selected.len(), 1);
        assert!(Arc::ptr_eq(&selected[0], expected));
    }
    let empty = ArtifactInventory::default()
        .empty_view()
        .metadata_snapshot();
    assert!(RetainedArtifactMaterialization::select_custody_inputs(
        &[first_owner.clone()],
        &empty,
        &BTreeSet::new()
    )
    .unwrap()
    .is_empty());
    let beta = metadata.entries[&identity("fixture", "Beta")].descriptor.id;
    let selected_view = first.artifact_view().select_roots(vec![beta]).unwrap();
    let selected_metadata = selected_view.metadata_snapshot();
    let captured = RetainedArtifactMaterialization::select_custody_inputs(
        &[first_owner.clone()],
        &selected_metadata,
        selected_view.fixture_active_native_groups().bindings(),
    )
    .unwrap();
    assert_eq!(captured.len(), 1);
    assert!(!Arc::ptr_eq(&captured[0], first_owner));
    assert!(captured[0]._parents.is_empty() && captured[0]._directory.is_none());
    assert_eq!(captured[0].rows.len(), 1);
    assert!(Arc::ptr_eq(
        &captured[0].rows[&beta],
        &first_owner.rows[&beta]
    ));
    let first_directory = first_owner.directory().path().to_path_buf();
    let second_directory = second_owner.directory().path().to_path_buf();
    let selected_file = first_owner.rows[&beta].interface.path.clone();
    let first_weak = Arc::downgrade(first_owner);
    let second_weak = Arc::downgrade(second_owner);
    // The narrowed view also owns Beta's files. Test the detached capture alone.
    drop(selected_view);
    drop(first_request);
    drop(second_request);
    drop(first);
    drop(second);
    assert!(first_weak.upgrade().is_none() && second_weak.upgrade().is_none());
    assert!(first_directory.is_dir() && selected_file.is_file());
    assert!(!second_directory.exists());
    drop(captured);
    assert!(!first_directory.exists());
}

#[test]
fn captured_dependency_graph_files_keep_their_issued_directories() {
    let source = tempfile::tempdir().unwrap();
    let (graph_b, originals) = crate::execution_source::test_prepared_graph(source.path());
    let owners = originals
        .iter()
        .map(|original| original.owner.clone())
        .collect::<Vec<_>>();
    let graph_a = crate::execution_source::test_graph_requiring_original(
        &graph_b,
        &owners[1],
        graph_b.digest(),
    );
    let a = execution_entry(originals[0].clone(), Arc::clone(&graph_a));
    let b = execution_entry(originals[1].clone(), Arc::clone(&graph_b));
    let product = |entry: &ArtifactEntry| match &entry.payload {
        ArtifactPayload::Original(product) => product.clone(),
        _ => unreachable!(),
    };
    let b_product = product(&b);
    let a_product = product(&a);
    assert!(
        crate::certified_products::original_available_groups(&b_product)
            .unwrap()
            .next()
            .is_none()
    );
    assert!(
        crate::certified_products::original_available_groups(&a_product)
            .unwrap()
            .next()
            .is_none()
    );
    assert!(b_product
        .execution_source()
        .unwrap()
        .required_original_graphs(b_product.owner())
        .is_empty());
    assert_eq!(
        a_product
            .execution_source()
            .unwrap()
            .required_original_graphs(a_product.owner()),
        vec![(b_product.owner().clone(), graph_b.digest())]
    );
    let mut context = Arc::new({
        let inventory = ArtifactInventory::default();
        let physical = inventory
            .admit_shared_with_demand(
                &inventory.empty_view(),
                vec![b.clone()],
                crate::artifact_inventory::NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        let projection = CompilerInputProjection::from_issued_entries(&[b.clone()]).unwrap();
        let mut validation = PackageInterfaceValidation::default();
        let selection =
            crate::certified_products::CertifiedSourceSelection::from_compiler_projection(
                &projection,
                &physical.metadata_snapshot(),
                &validation.inventory,
            )
            .unwrap();
        let output = crate::declaration_context::CapturedCompilerStage::issue(
            selection,
            &physical,
            vec![b.clone()],
            &mut validation,
        )
        .unwrap();
        assert_eq!(
            output
                .compiler_inputs()
                .role_projection()
                .roles()
                .iter()
                .filter_map(CompilerInputRole::original)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([b.descriptor.id])
        );
        assert!(output
            .issued_artifacts()
            .selected_native_groups()
            .is_empty());
        let facts = output
            .compiler_inputs()
            .native_availability()
            .snapshot_facts()
            .unwrap();
        let row = &facts[&b.descriptor.id];
        assert_eq!(row.original, b.descriptor.id);
        assert!(row.contributions.values().all(|contribution| contribution
            .reachable
            .iter()
            .all(|node| !matches!(node, ArtifactBindingNode::Group(_)))));
        // The authenticated group census is empty; source-graph custody does
        // not require a particular native transport mode for that empty set.
        let support = crate::artifact_inventory::CompilerSourceSupport::close_complete_output(
            output.compiler_inputs(),
        )
        .unwrap();
        ExactDeclarationContext::new(&[], &[], vec![])
            .unwrap()
            .extend_issued_compiler_support(&support)
            .unwrap()
    });
    // This exercises the actual materialization issuer with already certified
    // fixture originals. It needs no compiler endpoint or new proof factory.
    let materialize = |context: &Arc<ExactDeclarationContext>| {
        let metadata = context.compiler_metadata_snapshot().unwrap();
        context
            .owner
            .facts
            .compiler_support
            .artifacts()
            .fixture_active_native_groups()
            .retain_materialization(&metadata, |parents| {
                context.materialize_retained_artifacts(
                    &context.artifact_view().fixture_active_native_groups(),
                    &metadata,
                    parents,
                    tempfile::tempdir().unwrap(),
                    &RequestInputTransport::OwnedArena,
                    None,
                )
            })
            .unwrap()
    };
    let base = materialize(&context);
    assert_eq!(base.graph_paths.len(), 1);
    // An independent real writer supplies equal graph bytes with a distinct
    // physical lease, so pointer precedence is observable.
    let independent_metadata = context.compiler_metadata_snapshot().unwrap();
    let independent_b = context
        .materialize_retained_artifacts(
            &context.artifact_view().fixture_active_native_groups(),
            &independent_metadata,
            vec![],
            tempfile::tempdir().unwrap(),
            &RequestInputTransport::OwnedArena,
            None,
        )
        .unwrap();
    let independent_b_graph = independent_b.graph_paths[&graph_b.digest()].clone();
    assert!(!Arc::ptr_eq(
        &independent_b_graph,
        &base.graph_paths[&graph_b.digest()]
    ));
    let independent_directory = independent_b.directory().path().to_path_buf();
    drop(independent_b);
    let b_path = base.graph_paths[&graph_b.digest()].path.clone();
    let b_directory = base.directory().path().to_path_buf();
    let weak_b = Arc::downgrade(&base);
    drop(base);
    let unrelated = crate::certified_products::fixture_finalized_product(
        support_draft("UnrelatedGraphHistory"),
        [7; 32],
    );
    let recovered = crate::certified_products::tests::recovered_witness_fixtures(
        std::slice::from_ref(&unrelated),
    )
    .remove(0)
    .product;
    assert_eq!(recovered.owner(), unrelated.owner());
    assert_eq!(recovered.interface_bytes(), unrelated.interface_bytes());
    assert_eq!(recovered.product_bytes(), unrelated.product_bytes());
    assert_eq!(
        recovered.certification_bytes(),
        unrelated.certification_bytes()
    );
    assert_eq!(
        crate::certified_products::original_available_groups(&recovered)
            .unwrap()
            .count(),
        0,
        "unrelated fixture history still needs an authenticated empty census"
    );
    context = Arc::new(
        context
            .as_ref()
            .clone()
            .extend_issued_compiler_support(&match support_offer(&[recovered]) {
                CompilerSupportFixture::Complete(inputs) => {
                    inputs.compiler_source_support().clone()
                }
                CompilerSupportFixture::RecordedRoles { .. } => {
                    unreachable!("closed zero-group output")
                }
            })
            .unwrap(),
    );
    let unrelated = materialize(&context);
    let unrelated_directory = unrelated.directory().path().to_path_buf();
    let weak_unrelated = Arc::downgrade(&unrelated);
    drop(unrelated);
    context = Arc::new({
        let physical = context
            .artifact_view()
            .inventory()
            .admit_shared_with_demand(
                context.artifact_view(),
                vec![a.clone()],
                crate::artifact_inventory::NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        let projection = CompilerInputProjection::from_issued_entries(&[a.clone()]).unwrap();
        let mut validation = PackageInterfaceValidation::default();
        let selection =
            crate::certified_products::CertifiedSourceSelection::from_compiler_projection(
                &projection,
                &physical.metadata_snapshot(),
                &validation.inventory,
            )
            .unwrap();
        let output = crate::declaration_context::CapturedCompilerStage::issue(
            selection,
            &physical,
            vec![a.clone()],
            &mut validation,
        )
        .unwrap();
        assert_eq!(
            output
                .compiler_inputs()
                .role_projection()
                .roles()
                .iter()
                .filter_map(CompilerInputRole::original)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([a.descriptor.id]),
            "the exact sealed B source graph is custody; B is not another new output"
        );
        assert!(output
            .issued_artifacts()
            .selected_native_groups()
            .is_empty());
        let facts = output
            .compiler_inputs()
            .native_availability()
            .snapshot_facts()
            .unwrap();
        let row = &facts[&a.descriptor.id];
        assert_eq!(row.original, a.descriptor.id);
        assert!(row.contributions.values().all(|contribution| contribution
            .reachable
            .iter()
            .all(|node| !matches!(node, ArtifactBindingNode::Group(_)))));
        // The authenticated group census is empty; source-graph custody does
        // not require a particular native transport mode for that empty set.
        let support = crate::artifact_inventory::CompilerSourceSupport::close_complete_output(
            output.compiler_inputs(),
        )
        .unwrap();
        context
            .as_ref()
            .clone()
            .extend_issued_compiler_support(&support)
            .unwrap()
    });
    let current = materialize(&context);
    let a_path = current.graph_paths[&graph_a.digest()].path.clone();
    let a_directory = current.directory().path().to_path_buf();
    let weak_a = Arc::downgrade(&current);
    assert_eq!(current.graph_path_refs().len(), 2);
    let graph_payloads = {
        use crate::host_work::{HostWorkCounter, HostWorkObservation};
        let overlay = |parents, paths| {
            Arc::new(RetainedArtifactMaterialization {
                checked_value_product: None,
                kind: MaterializationKind::Issued,
                _directory: None,
                _parents: parents,
                rows: Default::default(),
                package_rows: Default::default(),
                groups: Default::default(),
                execution_scope: None,
                graph_paths: Arc::new(paths),
                payload_work: Default::default(),
            })
        };
        let shared = weak_b.upgrade().unwrap();
        let left = overlay(
            vec![shared.clone()],
            BTreeMap::from([(graph_b.digest(), independent_b_graph.clone())]),
        );
        let right = overlay(vec![shared], BTreeMap::new());
        let diamond = overlay(
            vec![left.clone(), right, left],
            BTreeMap::from([(
                graph_a.digest(),
                current.graph_paths[&graph_a.digest()].clone(),
            )]),
        );
        let full = diamond.graph_path_refs();
        assert!(
            std::ptr::eq(full[&graph_b.digest()], independent_b_graph.as_ref()),
            "the left branch overwrites the shared ancestor despite its repeated reference"
        );
        let missing = [0xfe; 32];
        assert!(!full.contains_key(&missing));
        for wanted in [
            BTreeSet::new(),
            BTreeSet::from([graph_b.digest()]),
            BTreeSet::from([graph_a.digest()]),
            BTreeSet::from([graph_a.digest(), graph_b.digest()]),
            BTreeSet::from([missing]),
            BTreeSet::from([missing, graph_b.digest()]),
        ] {
            let actual = diamond.selected_graph_path_refs(&wanted);
            let expected = full
                .iter()
                .filter(|(digest, _)| wanted.contains(*digest))
                .map(|(digest, file)| (*digest, *file))
                .collect::<BTreeMap<_, _>>();
            assert_eq!(
                actual.keys().collect::<Vec<_>>(),
                expected.keys().collect::<Vec<_>>()
            );
            assert!(actual
                .iter()
                .all(|(digest, file)| std::ptr::eq(*file, expected[digest])));
        }
        let metadata = context.compiler_metadata_snapshot().unwrap();
        let artifacts = metadata
            .retained
            .artifacts
            .iter()
            .map(|(id, entry)| (*id, Arc::clone(entry)))
            .collect::<BTreeMap<_, _>>();
        let flat = RetainedArtifactMaterialization::capture_custody(
            &[diamond],
            &artifacts,
            &BTreeSet::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(flat.graph_paths.len(), 2);
        let all_work = HostWorkObservation::new();
        let all = all_work.scope(|| flat.graph_path_refs());
        let selected_work = HostWorkObservation::new();
        let selected = selected_work
            .scope(|| flat.selected_graph_path_refs(&BTreeSet::from([graph_b.digest()])));
        assert_eq!(
            all_work
                .snapshot()
                .get(HostWorkCounter::MaterializationGraphVisit),
            2
        );
        assert_eq!(
            selected_work
                .snapshot()
                .get(HostWorkCounter::MaterializationGraphVisit),
            1
        );
        assert!(std::ptr::eq(
            selected[&graph_b.digest()],
            all[&graph_b.digest()]
        ));
        let missing_work = HostWorkObservation::new();
        assert!(missing_work
            .scope(|| flat.selected_graph_path_refs(&BTreeSet::from([missing])))
            .is_empty());
        assert_eq!(
            missing_work
                .snapshot()
                .get(HostWorkCounter::MaterializationGraphVisit),
            1,
            "a failed lookup is still a counted probe"
        );
        let empty_work = HostWorkObservation::new();
        assert!(empty_work
            .scope(|| flat.selected_graph_path_refs(&BTreeSet::new()))
            .is_empty());
        assert_eq!(
            empty_work
                .snapshot()
                .get(HostWorkCounter::MaterializationGraphVisit),
            0
        );
        println!("demanded-graph retained=2 selected=1 full_probes=2 selected_probes=1 missing_probes=1 empty_probes=0");
        selected
            .values()
            .map(|graph| graph.transport.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        independent_b_graph.transport.len(),
        graph_b.bytes().len() as u64
    );
    drop(independent_b_graph);
    assert!(
        !independent_directory.exists(),
        "immutable graph payloads do not retain historical directory metadata"
    );
    assert_eq!(graph_payloads.len(), 1);
    assert_eq!(graph_payloads[0].bytes(), graph_b.bytes());
    drop(graph_payloads);
    let captured =
        captured_materialization_context(&context, vec![a.descriptor.id, b.descriptor.id]);
    drop(current);
    drop(context);
    assert!(
        weak_a.upgrade().is_none()
            && weak_b.upgrade().is_none()
            && weak_unrelated.upgrade().is_none()
    );
    assert!(!unrelated_directory.exists());
    let owner = materialize(&captured);
    assert_eq!(owner.payload_work.written_bytes, 0);
    assert!(
        owner.graph_paths.is_empty(),
        "the capture rewrites no dependency graphs"
    );
    let paths = owner.graph_path_refs();
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[&graph_a.digest()].path, a_path);
    assert_eq!(paths[&graph_b.digest()].path, b_path);
    let scope = owner.execution_scope.as_ref().unwrap().as_array().unwrap();
    assert_eq!(scope[0].as_array().unwrap().len(), 2);
    assert_eq!(
        scope[1].as_array().unwrap().len(),
        2,
        "the dependent and required original stay executable"
    );
    assert_eq!(std::fs::read(&a_path).unwrap(), graph_a.bytes());
    assert_eq!(std::fs::read(&b_path).unwrap(), graph_b.bytes());
    drop(captured);
    assert!(a_directory.is_dir() && b_directory.is_dir());
    drop(owner);
    assert!(!a_directory.exists() && !b_directory.exists());
}

#[test]
fn late_private_native_literals_and_graphs_survive_detached_capture() {
    let offer_operation = std::sync::Arc::new(
        tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
    );
    let mut offer_validation =
        crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
    use crate::certified_products::PendingImportOwner;
    use tidepool_repr::execution_schema::{Group, HeapRhs};
    let source = tempfile::tempdir().unwrap();
    let (graph_b, originals) =
        crate::execution_source::test_prepared_graph_with_interfaces(source.path(), |module| {
            format!("{module} graph interface").into_bytes()
        });
    let graph_a = crate::execution_source::test_graph_requiring_original(
        &graph_b,
        &originals[1].owner,
        graph_b.digest(),
    );
    let a = execution_entry(originals[0].clone(), Arc::clone(&graph_a));
    let b = execution_entry(originals[1].clone(), Arc::clone(&graph_b));
    let helper = crate::certified_products::tests::original_groups_fixture_with_interface(
        "LateNativeHelper",
        vec![(7, vec![])],
        11,
        &BTreeMap::new(),
        b"late helper interface".to_vec(),
    );
    let import = PendingImportOwner::Source {
        owner: helper.owner().clone(),
        original_ordinal: 7,
        binder: tidepool_repr::execution_schema::testing::identity("LateNativeHelper", "entry"),
    };
    let literal = [0, 17, 128, 255, 42];
    let root = crate::certified_products::tests::original_groups_fixture_in_unit_with_sites(
        "fixture",
        "LateNativeRoot",
        vec![(7, vec![import.clone()])],
        12,
        &BTreeMap::new(),
        b"late root interface".to_vec(),
        &BTreeMap::new(),
        &literal,
    );
    let products = crate::certified_products::tests::recovered_witness_fixtures(&[
        crate::certified_products::fixture_finalized_product(helper, [7; 32]),
        crate::certified_products::fixture_finalized_product(root, [7; 32]),
    ]);
    let root_product_bytes = products[1].product.product_bytes().to_vec();
    let mut entries = products
        .into_iter()
        .map(|original| Arc::new(ArtifactEntry::original([7; 32], original.product).unwrap()))
        .collect::<Vec<_>>();
    let root_id = entries[1].descriptor.id;
    entries.extend([Arc::clone(&a), Arc::clone(&b)]);
    let roots = vec![root_id, a.descriptor.id, b.descriptor.id];
    let graph_bytes = BTreeMap::from([
        (graph_a.digest(), graph_a.bytes().to_vec()),
        (graph_b.digest(), graph_b.bytes().to_vec()),
    ]);
    // These existing graph fixtures carry a test producer digest. Exercise
    // the production host input/materialization owners without pretending to
    // qualify a compiler endpoint whose producer bytes cannot match it.
    let extend = |context: &Arc<ExactDeclarationContext>, module: &str| {
        let product =
            crate::certified_products::fixture_finalized_product(support_draft(module), [7; 32]);
        let recovered = crate::certified_products::tests::recovered_witness_fixtures(
            std::slice::from_ref(&product),
        )
        .remove(0)
        .product;
        assert_eq!(recovered.owner(), product.owner());
        assert_eq!(recovered.interface_bytes(), product.interface_bytes());
        assert_eq!(recovered.product_bytes(), product.product_bytes());
        assert_eq!(
            recovered.certification_bytes(),
            product.certification_bytes()
        );
        assert_eq!(
            crate::certified_products::original_available_groups(&recovered)
                .unwrap()
                .count(),
            0,
            "private fixture history needs an authenticated empty census"
        );
        Arc::new(
            context
                .as_ref()
                .clone()
                .extend_issued_compiler_support(&match support_offer(&[recovered]) {
                    CompilerSupportFixture::Complete(inputs) => {
                        inputs.compiler_source_support().clone()
                    }
                    CompilerSupportFixture::RecordedRoles { .. } => {
                        unreachable!("closed zero-group output")
                    }
                })
                .unwrap(),
        )
    };
    let ancestor = extend(
        &Arc::new(ExactDeclarationContext::new(&[], &[], vec![]).unwrap()),
        "PrivateBase",
    );
    let materialize = |context: &Arc<ExactDeclarationContext>, inputs: &RequestCompilerInputs| {
        let metadata = &inputs.metadata;
        let offered = inputs
            .private_native_availability()
            .issued_group_rows(
                &inputs
                    .artifacts()
                    .selected_native_bindings()
                    .into_iter()
                    .collect(),
                &PackageInterfaceValidation::default().inventory,
            )
            .unwrap();
        inputs
            .artifacts()
            .fixture_active_native_groups()
            .retain_materialization(metadata, |parents| {
                context.materialize_retained_artifacts(
                    &inputs.artifacts().fixture_active_native_groups(),
                    metadata,
                    parents,
                    tempfile::tempdir().unwrap(),
                    &RequestInputTransport::OwnedArena,
                    Some(&offered),
                )
            })
            .unwrap()
    };
    let private_inputs =
        |context: &Arc<ExactDeclarationContext>,
         validation: &mut crate::recovery_artifacts::PackageInterfaceValidation| {
            // AllGroups is the existing issuer of exact native roots, not an
            // inference from available code or a test certificate constructor.
            let artifacts = context
                .owner
                .facts
                .compiler_support
                .artifacts()
                .inventory()
                .admit_shared(
                    context.owner.facts.compiler_support.artifacts(),
                    entries.clone(),
                )
                .unwrap();
            let projection = CompilerInputProjection::from_issued_entries(&entries).unwrap();
            let support =
                issue_fixture_compiler_support(projection, artifacts, validation).unwrap();
            let private = OriginalCompilerInputs::from_issued_support(&support);

            let inputs = ProtectedScaffoldRequirements::default()
                .compiler_inputs(context, Some(&private))
                .unwrap();
            (inputs, support)
        };
    let descendant = extend(&ancestor, "BeforePrivate");
    let completed = materialize(
        &descendant,
        &ProtectedScaffoldRequirements::default()
            .compiler_inputs(&descendant, None)
            .unwrap(),
    );
    assert!(completed.groups.is_empty());
    assert!(completed.graph_paths.is_empty());
    let completed_directory = completed.directory().path().to_path_buf();
    let (late_inputs, late_support) = private_inputs(&ancestor, &mut offer_validation);
    assert_eq!(
        late_inputs.metadata.retained.selected_native_groups.len(),
        2
    );
    let late = materialize(&ancestor, &late_inputs);
    let late_directory = late.directory().path().to_path_buf();
    let next = extend(&descendant, "AfterPrivate");
    let (inputs, support) = private_inputs(&next, &mut offer_validation);
    assert_ne!(
        inputs.metadata.materialization_key(),
        descendant
            .compiler_metadata_snapshot()
            .unwrap()
            .materialization_key()
    );
    let current = materialize(&next, &inputs);
    let current_directory = current.directory().path().to_path_buf();
    let check_native = |owner: &RetainedArtifactMaterialization, inputs: &RequestCompilerInputs| {
        let metadata = &inputs.metadata;
        assert_eq!(metadata.retained.selected_native_groups.len(), 2);
        let selected = RetainedArtifactMaterialization::selected_group_refs(
            [owner],
            &inputs
                .artifacts()
                .selected_native_bindings()
                .into_iter()
                .collect(),
        )
        .unwrap();
        assert_eq!(selected.len(), 2);
        let root = selected
            .iter()
            .find(|(_, group)| group.owner().module == "LateNativeRoot")
            .map(|(_, group)| *group)
            .unwrap();
        assert_eq!(root.product().imports(), std::slice::from_ref(&import));
        let bindings = root.group().definitions().bindings();
        let Group::Recursive(tops) = &bindings[0] else {
            panic!("fixture literal group")
        };
        assert_eq!(tops[0].binding.rhs, HeapRhs::Bytes(literal.to_vec()));
        let artifact = owner.selected_rows(metadata)[&root_id].artifact();
        assert_eq!(
            std::fs::read(artifact.product.unwrap().path).unwrap(),
            root_product_bytes
        );
    };
    check_native(&late, &late_inputs);
    check_native(&current, &inputs);
    let paths = current
        .graph_path_refs()
        .into_iter()
        .map(|(digest, file)| (digest, file.path.clone()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(paths.len(), 2);
    for (digest, bytes) in &graph_bytes {
        assert_eq!(std::fs::read(&paths[digest]).unwrap(), *bytes);
    }
    let mut captured = next.as_ref().clone();
    let selected = support
        .retain_custody(inputs.artifacts())
        .unwrap()
        .select_support_roots(roots)
        .unwrap();
    captured = captured.rebuild(|facts| {
        facts.compiler_support = selected;
        facts.lexical = crate::exact_context::ExactLexicalSnapshot::default();
    });
    captured.normalize().unwrap();
    let captured = Arc::new(captured);
    let payload = Arc::downgrade(
        &captured
            .owner
            .facts
            .compiler_support
            .artifacts()
            .metadata_snapshot()
            .artifacts[&root_id],
    );
    let proof = Arc::clone(
        captured
            .owner
            .facts
            .compiler_support
            .artifacts()
            .selection_snapshot(),
    );
    let weak_current = Arc::downgrade(&current);
    let weak_late = Arc::downgrade(&late);
    drop(inputs);
    drop(support);
    drop(late_inputs);
    drop(late_support);
    drop(current);
    drop(late);
    drop(completed);
    drop(next);
    drop(descendant);
    drop(ancestor);
    drop(entries);
    drop(a);
    drop(b);
    drop(graph_a);
    drop(graph_b);
    drop(originals);
    std::fs::remove_dir_all(source.path()).unwrap();
    assert!(weak_current.upgrade().is_none() && weak_late.upgrade().is_none());
    assert!(!completed_directory.exists() && !late_directory.exists());
    assert!(current_directory.is_dir());
    for path in paths.values() {
        assert!(path.is_file());
    }
    let restored_metadata = ProtectedScaffoldRequirements::default()
        .compiler_inputs(&captured, None)
        .unwrap();
    let restored = materialize(&captured, &restored_metadata);
    check_native(&restored, &restored_metadata);
    assert_eq!(restored.payload_work.written_bytes, 0);
    let restored_paths = restored.graph_path_refs();
    assert_eq!(restored_paths.len(), 2);
    for (digest, bytes) in &graph_bytes {
        assert_eq!(restored_paths[digest].path, paths[digest]);
        assert_eq!(std::fs::read(&paths[digest]).unwrap(), *bytes);
    }
    drop(restored_metadata);
    drop(captured);
    assert!(current_directory.is_dir());
    drop(restored);
    assert!(!current_directory.exists());
    assert!(paths.values().all(|path| !path.exists()));
    assert!(payload.upgrade().is_none());
    assert!(!proof.scopes.is_empty());
}

#[test]
fn compiler_support_merge_keeps_preferred_physical_rows_after_donor_drop() {
    for reverse in [false, true] {
        let (first, producer) = metadata_fixture();
        let (second, second_producer) = metadata_fixture();
        assert_eq!(producer, second_producer);
        let scratch = tempfile::tempdir().unwrap();
        let mut first_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
        let first_request = first
            .prepare_compilation(&scratch.path().join("first"), &producer)
            .unwrap()
            .materialize(&mut first_request_resources)
            .unwrap();
        let mut second_request_resources = tidepool_extract_cmd::CompilerInputResources::default();
        let second_request = second
            .prepare_compilation(&scratch.path().join("second"), &producer)
            .unwrap()
            .materialize(&mut second_request_resources)
            .unwrap();
        let (left, left_request, right_request) = if reverse {
            (&second, &second_request, &first_request)
        } else {
            (&first, &first_request, &second_request)
        };
        let preferred = right_request;
        let excluded = left_request;
        let preferred_paths = preferred
            .artifacts
            .iter()
            .map(|artifact| artifact.interface.path.clone())
            .collect::<Vec<_>>();
        let expected_bytes = preferred_paths
            .iter()
            .map(|path| std::fs::read(path).unwrap())
            .collect::<Vec<_>>();
        let preferred_directory = preferred.materialization.directory().path().to_path_buf();
        let excluded_directory = excluded.materialization.directory().path().to_path_buf();
        let support = left_request
            .compiler_inputs()
            .compiler_source_support()
            .merge(right_request.compiler_inputs().compiler_source_support())
            .unwrap();
        let merged = Arc::new(left.as_ref().clone().rebuild(|facts| {
            facts.compiler_support = support;
        }));
        let mut request_resources = tidepool_extract_cmd::CompilerInputResources::default();
        let request = merged
            .prepare_compilation(&scratch.path().join("merged"), &producer)
            .unwrap()
            .materialize(&mut request_resources)
            .unwrap();
        assert_eq!(
            request
                .artifacts
                .iter()
                .map(|artifact| artifact.interface.path.clone())
                .collect::<Vec<_>>(),
            preferred_paths,
            "the last physical issuer wins even for byte-identical artifacts"
        );
        assert_eq!(request.materialization.payload_work.written_bytes, 0);
        drop(first_request);
        drop(second_request);
        drop(first);
        drop(second);
        assert!(!excluded_directory.exists());
        assert!(preferred_directory.is_dir());
        for (path, expected) in preferred_paths.iter().zip(expected_bytes) {
            assert_eq!(std::fs::read(path).unwrap(), expected);
        }
        drop(request);
        drop(merged);
        assert!(!preferred_directory.exists());
    }
}
