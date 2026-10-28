use super::*;
use crate::module_candidates::product_decode_observer::DecodeCounter;
use tidepool_repr::execution_schema::RawModuleProduct;

#[test]
fn deployment_evidence_sharing_reauthenticates_every_file_before_reusing_a_proof() {
    let fixture = Fixture::with_modules(&["A", "B"]);
    let catalog = fixture.catalog();
    assert_eq!(
        catalog.modules[0].evidence.sha256,
        catalog.modules[1].evidence.sha256
    );
    assert_eq!(
        catalog.modules[0].evidence.path,
        catalog.modules[1].evidence.path
    );
    let changed = fixture.output.join(&catalog.modules[0].evidence.path);
    let original = fs::read(&changed).unwrap();
    fs::write(&changed, b"changed duplicate physical evidence file").unwrap();
    assert!(
        matches!(fixture.load(), Err(ModulePackageError::ArtifactChanged(path)) if path == changed)
    );
    fs::write(changed, original).unwrap();
    let package = fixture.load().unwrap();
    assert!(std::ptr::eq(
        &*package.records[0].evidence,
        &*package.records[1].evidence
    ));
    let work = package
        .revalidate(&fixture.output.join("catalog.json"), RootPolicy::Fixture)
        .unwrap();
    let distinct_evidence_paths = catalog
        .modules
        .iter()
        .map(|module| &module.evidence.path)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    assert_eq!(distinct_evidence_paths, 1);
    assert_eq!(
        fs::read_dir(fixture.output.join("evidence"))
            .unwrap()
            .count(),
        1,
        "producer writes one physical blob for the shared proof"
    );
    assert_eq!(
        work.artifact_files,
        1 + catalog.execution_graphs.len() as u64
            + (catalog.modules.len() * 5) as u64
            + distinct_evidence_paths as u64
            + catalog
                .modules
                .iter()
                .map(|module| 3 + usize::from(module.module_interface.core.is_some()))
                .sum::<usize>() as u64
    );
    assert_eq!(work.evidence.source_read_attempts, 2);
    assert_eq!(
        work.evidence.source_read_bytes,
        package.records[0]
            .evidence
            .sources
            .iter()
            .filter(|source| source.path != Path::new("@generated-source"))
            .map(|source| fs::metadata(&source.path).unwrap().len())
            .sum::<u64>()
    );
}

#[test]
fn deployment_export_writes_one_evidence_blob_for_78_module_rows() {
    let names = (0..78)
        .map(|index| format!("Owner{index:03}"))
        .collect::<Vec<_>>();
    use crate::module_candidates::publication_observer::{self, Stage};
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = events.clone();
    let fixture = publication_observer::with_observer(
        move |event| observed.borrow_mut().push(event),
        || Fixture::with_modules(&names.iter().map(String::as_str).collect::<Vec<_>>()),
    );
    let catalog = fixture.catalog();
    assert_eq!(catalog.modules.len(), 78);
    assert_eq!(
        catalog
            .modules
            .iter()
            .map(|module| (
                module.evidence.path.clone(),
                module.evidence.sha256.clone(),
                module.evidence.length
            ))
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        1
    );
    assert_eq!(
        fs::read_dir(fixture.output.join("evidence"))
            .unwrap()
            .count(),
        1
    );
    let mut encodes = 0u64;
    let mut encoded_bytes = 0u64;
    let mut writes = 0u64;
    let mut written_bytes = 0u64;
    let mut checks = 0u64;
    let reference = &catalog.modules[0].evidence;
    let physical = fs::read(fixture.output.join(&reference.path)).unwrap();
    assert_eq!(physical.len() as u64, reference.length);
    assert_eq!(sha(&physical), reference.sha256);
    for event in events.borrow().iter() {
        match event {
            Stage::CatalogEvidenceEncoded { sha256, bytes } => {
                assert_eq!(sha256, &reference.sha256);
                assert_eq!(*bytes, reference.length);
                encodes += 1;
                encoded_bytes += bytes;
            }
            Stage::CatalogEvidenceWritten {
                sha256,
                bytes,
                path,
            } => {
                assert_eq!(sha256, &reference.sha256);
                assert_eq!(*bytes, reference.length);
                assert_eq!(fs::read(path).unwrap(), physical);
                writes += 1;
                written_bytes += bytes;
            }
            Stage::CatalogCohortChecked {
                owners,
                proof_modules,
            } => {
                assert_eq!(*owners, 78);
                assert_eq!(*proof_modules, 78);
                checks += 1;
            }
            _ => {}
        }
    }
    assert!(
        encodes > 0 && checks > 0,
        "writer observations must be nonvacuous"
    );
    assert_eq!(writes, 1);
    eprintln!("catalog-proof-work owners=78 sha256={} bounded_json_encodes={encodes} encoded_bytes={encoded_bytes} completed_writes={writes} written_bytes={written_bytes} complete_cohort_checks={checks}", reference.sha256);
    assert_eq!(
        encodes, 1,
        "one bounded encoding for the issued cohort proof"
    );
    assert_eq!(checks, 1, "one complete-cohort validation at export");
    // Independent reader and unbounded test oracle verify the writer's bounded
    // encoding without adding work inside the measured export scope.
    let package = fixture.load().unwrap();
    assert_eq!(
        physical,
        serde_json::to_vec(&package.records[0].evidence).unwrap()
    );
    if let Some(artifacts) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        let destination = PathBuf::from(artifacts).join("catalog-proof.json");
        fs::write(destination, physical).unwrap();
    }
}

#[test]
fn export_evidence_refuses_bounds_and_failed_writes_without_issuing_a_receipt() {
    use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};
    let fixture = Fixture::new();
    let package = fixture.load().unwrap();
    let evidence = &*package.records[0].evidence;
    let root = fixture._root.path().join("refused-export");
    let inventory = InventoryOperation::new(InventoryDecodeLimits {
        max_bytes: 1,
        ..Default::default()
    });
    let mut receipt = ExportEvidence {
        evidence,
        root: &root,
        inventory: &inventory,
        reference: None,
    };
    assert!(matches!(
        receipt.reference(),
        Err(ModulePackageError::Bounds)
    ));
    assert!(receipt.reference.is_none());
    assert!(
        !root.exists(),
        "budget refusal must precede physical writes"
    );

    fs::create_dir(&root).unwrap();
    fs::write(root.join("evidence"), b"blocked directory").unwrap();
    let inventory = InventoryOperation::new(Default::default());
    let mut receipt = ExportEvidence {
        evidence,
        root: &root,
        inventory: &inventory,
        reference: None,
    };
    assert!(matches!(
        receipt.reference(),
        Err(ModulePackageError::Io { .. })
    ));
    assert!(receipt.reference.is_none());
    assert_eq!(
        fs::read(root.join("evidence")).unwrap(),
        b"blocked directory"
    );

    let mut oversized = evidence.clone();
    oversized.packages.push("x".repeat(RECORD_LIMIT));
    let absent = fixture._root.path().join("oversized-export");
    let inventory = InventoryOperation::new(Default::default());
    let mut receipt = ExportEvidence {
        evidence: &oversized,
        root: &absent,
        inventory: &inventory,
        reference: None,
    };
    assert!(matches!(
        receipt.reference(),
        Err(ModulePackageError::Bounds)
    ));
    assert!(receipt.reference.is_none());
    assert!(
        !absent.exists(),
        "format bound must precede physical writes"
    );
}

#[test]
fn deployment_evidence_sharing_keeps_distinct_authenticated_wire_proofs_separate() {
    let fixture = Fixture::with_modules(&["A", "B"]);
    let mut catalog = fixture.catalog();
    let evidence = &mut catalog.modules[1].evidence;
    let original_path = fixture.output.join(&evidence.path);
    let original = fs::read(&original_path).unwrap();
    let altered = [original.as_slice(), b"\n"].concat();
    let decoded_original: crate::cache::DependencyEvidence =
        serde_json::from_slice(&original).unwrap();
    let decoded_altered: crate::cache::DependencyEvidence =
        serde_json::from_slice(&altered).unwrap();
    assert_eq!(
        serde_json::to_value(decoded_original).unwrap(),
        serde_json::to_value(decoded_altered).unwrap()
    );
    evidence.path = PathBuf::from("evidence/alternate-dependencies.json");
    let path = fixture.output.join(&evidence.path);
    fs::write(path, &altered).unwrap();
    evidence.length = altered.len() as u64;
    evidence.sha256 = sha(&altered);
    assert_ne!(
        catalog.modules[0].evidence.sha256,
        catalog.modules[1].evidence.sha256
    );
    fs::write(
        fixture.output.join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();
    let package = fixture.load().unwrap();
    assert!(!std::ptr::eq(
        &*package.records[0].evidence,
        &*package.records[1].evidence
    ));
    let work = package
        .revalidate(&fixture.output.join("catalog.json"), RootPolicy::Fixture)
        .unwrap();
    assert_eq!(work.evidence.source_read_attempts, 4);
}

#[test]
fn deployment_evidence_same_digest_at_distinct_paths_is_authenticated_per_path() {
    let fixture = Fixture::with_modules(&["A", "B"]);
    let mut catalog = fixture.catalog();
    let original = catalog.modules[0].evidence.clone();
    let original_path = fixture.output.join(&original.path);
    let original_bytes = fs::read(&original_path).unwrap();
    let alternate = PathBuf::from("evidence/second-copy.json");
    fs::write(fixture.output.join(&alternate), &original_bytes).unwrap();
    catalog.modules[1].evidence.path = alternate.clone();
    fs::write(
        fixture.output.join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();

    let package = fixture.load().unwrap();
    let baseline = package
        .revalidate(&fixture.output.join("catalog.json"), RootPolicy::Fixture)
        .unwrap();
    assert_eq!(
        baseline.artifact_files,
        1 + 2 * 5
            + 2
            + catalog
                .modules
                .iter()
                .map(|module| 3 + usize::from(module.module_interface.core.is_some()))
                .sum::<usize>() as u64
    );

    let alternate_path = fixture.output.join(&alternate);
    fs::write(&alternate_path, b"changed second physical evidence blob").unwrap();
    assert!(matches!(
        package.revalidate(&fixture.output.join("catalog.json"), RootPolicy::Fixture),
        Err(ModulePackageError::ArtifactChanged(path)) if path == alternate_path
    ));
    assert!(matches!(
        fixture.load(),
        Err(ModulePackageError::ArtifactChanged(path)) if path == alternate_path
    ));
    fs::write(alternate_path, original_bytes).unwrap();
    assert!(
        fixture.load().is_ok(),
        "fresh acquisition succeeds after restore"
    );
    assert!(package
        .revalidate(&fixture.output.join("catalog.json"), RootPolicy::Fixture)
        .is_ok());
}

#[test]
fn deployment_evidence_reference_graph_rejects_metadata_conflicts_and_aliases() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, FileFailurePersistence, RngSeed, TestRunner};

    let mut config = Config::default();
    config.cases = 24;
    config.rng_seed = RngSeed::Fixed(2026101001);
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
    }
    let mut config = proptest::test_runner::contextualize_config(config);
    config.source_file = Some(file!());
    config.test_name = Some(concat!(
        module_path!(),
        "::deployment_evidence_reference_graph_rejects_metadata_conflicts_and_aliases"
    ));
    let mut runner = TestRunner::new(config);
    let result = runner.run(&proptest::collection::vec(0u8..5, 1..8), |actions| {
        let fixture = Fixture::with_modules(&["A", "B"]);
        let package = fixture.load().unwrap();
        let catalog_path = fixture.output.join("catalog.json");
        let original_catalog = fs::read(&catalog_path).unwrap();
        let original = fixture.catalog();
        for action in actions {
            let mut changed = original.clone();
            let products_path = changed.modules[0].products.path.clone();
            let evidence = &mut changed.modules[1].evidence;
            match action {
                0 => evidence.sha256 = "0".repeat(64),
                1 => evidence.length = evidence.length.saturating_add(1),
                2 => evidence.path = products_path,
                3 => evidence.path = PathBuf::from("../outside.json"),
                _ => evidence.path = PathBuf::from("/absolute/evidence.json"),
            }
            fs::write(&catalog_path, serde_json::to_vec(&changed).unwrap()).unwrap();
            prop_assert!(matches!(fixture.load(), Err(ModulePackageError::Format(_))));

            fs::write(&catalog_path, &original_catalog).unwrap();
            prop_assert!(package
                .revalidate(&catalog_path, RootPolicy::Fixture)
                .is_ok());
        }
        Ok(())
    });
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn borrowed_shared_deployment_evidence_rechecks_protected_negative_witnesses() {
    let external = tempfile::tempdir().unwrap();
    let shadow = fs::canonicalize(external.path()).unwrap().join("A.hs");
    let fixture = Fixture::with_modules_execution_packages_and_shadow(
        &["A", "B"],
        false,
        &Default::default(),
        Some(&shadow),
    );
    let counter = DecodeCounter::new();
    let package = Arc::new(fixture.load().unwrap());
    assert!(!package.source_selection().contains_source(&shadow));
    assert!(std::ptr::eq(
        &*package.records[0].evidence,
        &*package.records[1].evidence
    ));
    borrow_catalog(&package).unwrap();
    fs::write(&shadow, b"module A where\nvalue = 8\n").unwrap();
    assert!(borrow_catalog(&package).is_err());
    fs::remove_file(shadow).unwrap();
    borrow_catalog(&package).unwrap();
    assert_eq!(counter.count(), 2);
}

#[test]
fn deployment_hydration_decodes_once_and_selection_carries_exact_products() {
    let names = ["A", "B"];
    let fixture = Fixture::with_modules(&names);
    let counter = DecodeCounter::new();
    let package = fixture.load().unwrap();
    assert_eq!(counter.count(), names.len());

    let expected = names
        .iter()
        .map(|name| {
            let product = RawModuleProduct {
                unit: "u".into(),
                module: (*name).into(),
                interface: name.as_bytes().to_vec(),
                groups: vec![],
            };
            let record = package
                .records
                .iter()
                .find(|record| record.record().module == *name)
                .unwrap();
            assert_eq!(*record.product, product);
            assert_eq!(
                record.record().products,
                product_bytes("u", name, name.as_bytes())
            );
            (
                product,
                record.record().products.clone(),
                record.record().original_owner.owner(),
            )
        })
        .collect::<Vec<_>>();

    let scratch = tempfile::tempdir().unwrap();
    let mut include = vec![scratch.path().to_path_buf()];
    include.extend(package.source_selection().include_roots());
    let candidates = package.candidates(&[3; 32]).unwrap();
    assert_eq!(counter.count(), names.len());
    let selected = super::super::super::select_records_inner(
        &[3; 32],
        &include,
        scratch.path(),
        candidates,
        None,
    )
    .unwrap();
    assert_eq!(counter.count(), names.len());
    assert_eq!(selected.by_owner.len(), names.len());
    for (product, bytes, owner) in expected {
        let bundle = &selected.by_owner[&(product.unit.clone(), product.module.clone())];
        assert_eq!(bundle.product.bytes(), bytes);
        assert_eq!(bundle.product.decoded(), &product);
        assert_eq!(bundle.owner, owner);
    }
}

#[test]
fn fresh_deployment_offers_redecode_and_refuse_changed_product_files() {
    let fixture = Fixture::new();
    let counter = DecodeCounter::new();
    let first = fixture.load().unwrap();
    assert_eq!(counter.count(), 1);
    let original = first.records[0].record().products.clone();
    let first_owner = first.records[0].record().original_owner.owner();
    drop(first);

    let second = fixture.load().unwrap();
    assert_eq!(counter.count(), 2);
    assert_eq!(second.records[0].record().products, original);
    assert_eq!(
        second.records[0].record().original_owner.owner(),
        first_owner
    );
    drop(second);

    let reference = fixture.catalog().modules[0].products.clone();
    let path = fixture.output.join(reference.path);
    let mut corrupt = original.clone();
    corrupt.push(0);
    fs::write(&path, corrupt).unwrap();
    assert!(matches!(
        fixture.load(),
        Err(ModulePackageError::ArtifactChanged(changed)) if changed == path
    ));
    assert_eq!(
        counter.count(),
        2,
        "changed file is refused before product decoding"
    );

    fs::write(path, &original).unwrap();
    let restored = fixture.load().unwrap();
    assert_eq!(counter.count(), 3);
    assert_eq!(restored.records[0].record().products, original);
    assert_eq!(
        restored.records[0].record().original_owner.owner(),
        first_owner
    );
}

#[test]
fn deployment_singleton_decode_refuses_invalid_framing() {
    let fixture = Fixture::new();
    let package = fixture.load().unwrap();
    let record = package.records[0].record().clone();
    let product = (*package.records[0].product).clone();
    let mut trailing = record.products.clone();
    trailing.push(0);
    let mut other = product.clone();
    other.module = "Other".into();
    let cases = [
        b"not CBOR".to_vec(),
        trailing,
        tidepool_test_data::prepared_encode::encode_module_products(&[]),
        tidepool_test_data::prepared_encode::encode_module_products(&[product, other]),
    ];
    let counter = DecodeCounter::new();
    for (index, products) in cases.into_iter().enumerate() {
        let mut invalid = record.clone();
        invalid.data.products = products;
        assert!(matches!(
            DecodedDeploymentRecord::decode(invalid, &InventoryOperation::new(Default::default()),),
            Err(ModulePackageError::Format(_))
        ));
        assert_eq!(counter.count(), index + 1);
    }
}

fn borrow_catalog(
    package: &Arc<DeploymentModulePackage>,
) -> Result<super::super::super::CandidateSet, ModulePackageError> {
    let scratch = tempfile::tempdir().unwrap();
    super::super::super::select_acquired_catalog(
        package,
        &[3; 32],
        &package.source_selection().include_roots(),
        scratch.path(),
    )
    .map(|selected| selected.expect("complete fixture cohort"))
}

#[test]
fn acquired_catalog_borrows_captured_bytes_and_detached_views_keep_transport() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory};
    use crate::declaration_context::original_inputs::OriginalInputKind as Kind;
    let fixture = Fixture::with_modules_and_execution(&["Library"], true);
    let counter = DecodeCounter::new();
    let package = Arc::new(fixture.load().unwrap());
    let weak = Arc::downgrade(&package);
    let selected = borrow_catalog(&package).unwrap();
    let original = &selected.by_owner[&("u".into(), "Library".into())];
    let private_interface = original.iface_path.clone();
    let custody = original
        .original_module_interface
        .catalog_input_custody()
        .unwrap();
    let canonical_path = custody.receiving_alias(Kind::Interface).unwrap().to_owned();
    let graph_path = custody.receiving_alias(Kind::Graph).unwrap().to_owned();
    assert_eq!(
        fs::read_dir(custody._namespace.path()).unwrap().count(),
        0,
        "catalog acquisition creates no duplicate payload files"
    );
    let expected_interface = read_owned_slice(custody.transport(Kind::Interface).unwrap());
    let endpoint = custody.transports()
        [&crate::declaration_context::original_inputs::OriginalInputKind::Interface]
        .endpoint()
        .to_owned();
    let captured_parts = custody
        .transports()
        .iter()
        .map(|(kind, slice)| (*kind, read_owned_slice(slice)))
        .collect::<BTreeMap<_, _>>();
    fs::write(&private_interface, b"changed private alias").unwrap();
    fs::write(&canonical_path, b"changed canonical alias").unwrap();
    assert!(!graph_path.exists());
    for (kind, slice) in &custody.transports() {
        assert_eq!(read_owned_slice(slice), captured_parts[kind]);
    }
    let catalog_paths = fixture.catalog().modules[0].clone();
    let mutable = fixture.output.join(&catalog_paths.interface.path);
    fs::write(&mutable, b"changed deployment interface").unwrap();
    assert!(
        matches!(fixture.load(), Err(ModulePackageError::ArtifactChanged(path)) if path == mutable)
    );
    let continued = borrow_catalog(&package).unwrap();
    let continued_original = &continued.by_owner[&("u".into(), "Library".into())];
    assert_eq!(continued_original.iface_path, private_interface);
    assert_eq!(continued_original.product.bytes(), original.product.bytes());
    assert_eq!(
        read_owned_slice(
            &custody.transports()
                [&crate::declaration_context::original_inputs::OriginalInputKind::Interface]
        ),
        expected_interface
    );
    assert_eq!(counter.count(), 1, "borrowing neither reloads nor decodes");
    let entry = ArtifactEntry::canonical(original.original_module_interface.clone());
    let id = entry.descriptor.id;
    let inventory = ArtifactInventory::default();
    let parent = inventory
        .admit(&inventory.empty_view(), vec![entry])
        .unwrap();
    let detached = parent.select_roots(vec![id]).unwrap();
    assert!(!detached.original_input_origins(id).is_empty());
    drop(custody);
    drop(parent);
    drop(continued);
    drop(selected);
    drop(package);
    assert!(
        weak.upgrade().is_none(),
        "detached view retains exact custody, not the whole package"
    );
    assert!(private_interface.is_file());
    assert!(canonical_path.is_file());
    assert!(!graph_path.exists());
    assert!(
        endpoint.exists(),
        "detached original keeps its physical arena after run owner release"
    );
    drop(detached);
    assert!(
        !endpoint.exists(),
        "last selected custody releases captured transport"
    );
    assert!(
        !private_interface.exists(),
        "last certified original releases owned compiler paths"
    );
}

#[test]
fn acquired_catalog_refuses_protected_negative_search_and_package_observation_drift() {
    let external = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(external.path()).unwrap();
    let shadow = root.join("Library.hs");
    let package_interface = root.join("External.hi");
    let bytes = b"selected external package interface";
    fs::write(&package_interface, bytes).unwrap();
    let fixture = Fixture::with_modules_execution_packages_and_shadow(
        &["Library"],
        false,
        &std::collections::BTreeMap::from([(
            ("external-unit".into(), "External.Module".into()),
            crate::certified_products::PackageInterfaceWitness {
                selected_path: package_interface.clone(),
                sha256: super::super::super::parse_sha(&sha(bytes)).unwrap(),
            },
        )]),
        Some(&shadow),
    );
    let counter = DecodeCounter::new();
    let package = Arc::new(fixture.load().unwrap());
    assert!(!package.source_selection().contains_source(&shadow));
    borrow_catalog(&package).unwrap();
    fs::write(&shadow, b"module Library where\nvalue = 8\n").unwrap();
    assert!(borrow_catalog(&package).is_err());
    fs::remove_file(shadow).unwrap();
    borrow_catalog(&package).unwrap();
    fs::write(&package_interface, b"changed external package interface").unwrap();
    assert!(borrow_catalog(&package).is_err());
    assert!(fixture.load().is_err());
    fs::write(package_interface, bytes).unwrap();
    borrow_catalog(&package).unwrap();
    assert_eq!(counter.count(), 1);
}

#[test]
fn fresh_acquisition_authenticates_every_companion_while_borrowing_keeps_captured_bytes() {
    let fixture = Fixture::with_modules_and_execution(&["Library"], true);
    let package = Arc::new(fixture.load().unwrap());
    let catalog = fixture.catalog();
    let files = &catalog.modules[0];
    let paths = catalog
        .execution_graphs
        .iter()
        .map(|reference| &reference.path)
        .chain([
            &files.owner.path,
            &files.products.path,
            &files.interface.path,
            &files.packages.path,
            &files.evidence.path,
            &files.certification.path,
        ])
        .chain([
            &files.module_interface.interface.interface_path,
            &files.module_interface.interface.package_imports_path,
            &files.module_interface.certificate_path,
        ])
        .chain(files.module_interface.core.iter().map(|core| &core.path))
        .collect::<BTreeSet<_>>();
    for relative in paths {
        let artifact = fixture.output.join(relative);
        let original = fs::read(&artifact).unwrap();
        let mut changed = original.clone();
        changed.push(0);
        fs::write(&artifact, changed).unwrap();
        assert!(
            matches!(fixture.load(), Err(ModulePackageError::ArtifactChanged(path)) if path == artifact)
        );
        let continued = borrow_catalog(&package).unwrap();
        assert_eq!(
            continued.by_owner[&("u".into(), "Library".into())]
                .product
                .bytes(),
            package.records[0].products
        );
        fs::write(artifact, original).unwrap();
    }
    let mut wrong = fixture.authority.clone();
    wrong.consumed_worker_identity[0] ^= 1;
    assert!(matches!(
        DeploymentModulePackage::load_under(
            &fixture.output.join("catalog.json"),
            &wrong,
            RootPolicy::Fixture
        ),
        Err(ModulePackageError::CompilerMismatch)
    ));
}

#[test]
fn acquired_catalog_history_separates_source_drift_from_original_image_drift() {
    use proptest::test_runner::{Config, RngSeed, TestRunner};
    let mut config = Config::default();
    config.cases = 48;
    config.rng_seed = RngSeed::Fixed(2026101001);
    let mut config = proptest::test_runner::contextualize_config(config);
    config.source_file = Some(file!());
    config.test_name = Some(concat!(
        module_path!(),
        "::acquired_catalog_history_separates_source_drift_from_original_image_drift"
    ));
    let configured_cases = config.cases;
    let partitions = std::cell::RefCell::new([0usize; 13]);
    let mut runner = TestRunner::new(config);
    let result = runner.run(&proptest::collection::vec(0u8..13, 1..20), |actions| {
        let fixture = Fixture::with_modules_and_execution(&["Library"], true);
        let package = Arc::new(fixture.load().unwrap());
        let before = package.records[0].products.clone();
        let artifacts = package.records[0].artifacts().unwrap();
        let captured_parts = artifacts
            .transports()
            .iter()
            .map(|(kind, slice)| (*kind, read_owned_slice(slice)))
            .collect::<BTreeMap<_, _>>();
        let reference = &fixture.catalog().modules[0];
        for action in actions {
            partitions.borrow_mut()[usize::from(action)] += 1;
            let path = match action {
                0 => fixture.source.join("lib/Library.hs"),
                1 => fixture.source.join("lib/Extra.hs"),
                2 => fixture.output.join("catalog.json"),
                3 => fixture.output.join(&reference.products.path),
                4 => fixture.output.join(&reference.evidence.path),
                5 => fixture
                    .output
                    .join(&reference.module_interface.certificate_path),
                6 => fixture
                    .output
                    .join(&reference.module_interface.core.as_ref().unwrap().path),
                7 => fixture.output.join(&reference.interface.path),
                8 => artifacts
                    .receiving_alias(
                        crate::declaration_context::original_inputs::OriginalInputKind::Interface,
                    )
                    .unwrap()
                    .to_owned(),
                9 => artifacts
                    .receiving_alias(
                        crate::declaration_context::original_inputs::OriginalInputKind::Native,
                    )
                    .unwrap()
                    .to_owned(),
                10 => artifacts
                    .receiving_alias(
                        crate::declaration_context::original_inputs::OriginalInputKind::Core,
                    )
                    .unwrap()
                    .to_owned(),
                11 => artifacts
                    .receiving_alias(
                        crate::declaration_context::original_inputs::OriginalInputKind::Certificate,
                    )
                    .unwrap()
                    .to_owned(),
                _ => artifacts
                    .receiving_alias(
                        crate::declaration_context::original_inputs::OriginalInputKind::Graph,
                    )
                    .unwrap()
                    .to_owned(),
            };
            let original = fs::read(&path).ok();
            let mut changed = original.clone().unwrap_or_default();
            changed.extend_from_slice(b"\nchanged\n");
            fs::write(&path, changed).unwrap();
            if action < 8 {
                proptest::prop_assert!(fixture.load().is_err());
            } else {
                proptest::prop_assert!(
                    fixture.load().is_ok(),
                    "unrelated old private aliases cannot revoke a new catalog acquisition"
                );
            }
            for (kind, slice) in &artifacts.transports() {
                proptest::prop_assert_eq!(read_owned_slice(slice), captured_parts[kind].as_slice());
            }
            let borrowed = borrow_catalog(&package);
            if action <= 1 {
                proptest::prop_assert!(borrowed.is_err());
            } else {
                let borrowed = borrowed.unwrap();
                proptest::prop_assert_eq!(
                    borrowed.by_owner[&("u".into(), "Library".into())]
                        .product
                        .bytes(),
                    before.as_slice()
                );
            }
            match original {
                Some(original) => fs::write(path, original).unwrap(),
                None => fs::remove_file(path).unwrap(),
            }
            let restored = borrow_catalog(&package).unwrap();
            proptest::prop_assert_eq!(
                restored.by_owner[&("u".into(), "Library".into())]
                    .product
                    .bytes(),
                before.as_slice()
            );
        }
        Ok(())
    });
    eprintln!(
        "{}",
        serde_json::json!({"property":"acquired_catalog_history", "configured_cases":configured_cases,"action_partitions":*partitions.borrow()})
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(partitions.borrow().iter().all(|count| *count > 0));
}

#[test]
fn cancelled_acquisition_preserves_explicit_owner_and_followup_can_acquire() {
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerTransactionCancellation,
        CompilerTransactionClose,
    };
    let fixture = Fixture::new();
    let package = Arc::new(fixture.load().unwrap());
    let cancellation = CompilerTransactionCancellation::new();
    cancellation.cancel();
    let result = with_compiler_transaction_cancellable(cancellation, |_| {}, || fixture.load());
    assert!(matches!(
        result.action,
        Err(ModulePackageError::Interrupted(_))
    ));
    assert_eq!(result.close, CompilerTransactionClose::NotStarted);
    borrow_catalog(&package).unwrap();
    let fresh = fixture.load().unwrap();
    assert_eq!(fresh.catalog_identity(), package.catalog_identity());
}

#[test]
fn selected_merge_preserves_acquired_catalog_origins_in_exact_scope() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory, CompilerInputProjection};
    for acquired_first in [false, true] {
        for cross_inventory in [false, true] {
            let fixture = Fixture::new();
            let package = Arc::new(fixture.load().unwrap());
            let selected = borrow_catalog(&package).unwrap();
            let acquired = selected.by_owner[&("u".into(), "Library".into())]
                .original_module_interface
                .clone();
            let bare = package.records[0]
                .module_interface_proof
                .as_ref()
                .unwrap()
                .clone();
            assert_eq!(acquired, bare);
            let inventory = ArtifactInventory::default();
            let other_inventory = if cross_inventory {
                ArtifactInventory::default()
            } else {
                inventory.clone()
            };
            let first = inventory
                .admit(
                    &inventory.empty_view(),
                    vec![ArtifactEntry::canonical(if acquired_first {
                        acquired.clone()
                    } else {
                        bare.clone()
                    })],
                )
                .unwrap();
            let incoming_entry = Arc::new(ArtifactEntry::canonical(if acquired_first {
                bare
            } else {
                acquired
            }));
            let projection =
                CompilerInputProjection::from_issued_entries(&[incoming_entry.clone()]).unwrap();
            let incoming = other_inventory
                .admit_shared(&other_inventory.empty_view(), vec![incoming_entry])
                .unwrap();
            let merged = first
                .merge_fixture_selected(&incoming, &projection)
                .unwrap();
            let descriptor = &merged.descriptors()[0];
            assert!(!merged.original_input_origins(descriptor.id).is_empty());
            let context = Arc::new(
                crate::declaration_context::ExactDeclarationContext::from_authenticated_interfaces(
                    descriptor.producer_sha256,
                    &merged,
                    projection,
                )
                .unwrap(),
            );
            let request = context
                .prepare_compilation(
                    &fixture._root.path().join("merged-scope"),
                    &fixture.authority.producer_identity,
                )
                .unwrap();
            let scope: ciborium::value::Value =
                ciborium::de::from_reader(fs::read(&request.manifest).unwrap().as_slice()).unwrap();
            let paths = scope.as_array().unwrap()[10].as_array().unwrap()[2]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|image| image.as_array().unwrap()[4].as_array().unwrap())
                .flat_map(|part| part.as_array().unwrap()[4].as_array().unwrap())
                .map(|path| PathBuf::from(path.as_text().unwrap()))
                .collect::<BTreeSet<_>>();
            assert!(
                paths.iter().any(|path| path.starts_with(&fixture.output)),
                "selected merges must retain catalog origins through the production scope encoder"
            );
        }
    }
}

fn catalog_interface_endpoint(
    interface: &crate::certified_products::CertifiedModuleInterface,
) -> PathBuf {
    interface
        .catalog_input_custody()
        .unwrap()
        .transport(crate::declaration_context::original_inputs::OriginalInputKind::Interface)
        .unwrap()
        .endpoint()
        .to_owned()
}

fn read_catalog_view_interface(
    view: &crate::artifact_inventory::ArtifactView,
    id: crate::artifact_inventory::ArtifactId,
) -> Vec<u8> {
    use crate::artifact_inventory::ArtifactPayload;
    let entry = view
        .entries()
        .into_iter()
        .find(|entry| entry.descriptor.id == id)
        .unwrap();
    let interface = match &entry.payload {
        ArtifactPayload::Canonical(interface) => interface,
        ArtifactPayload::Original(product) => product.module_interface(),
        ArtifactPayload::Interface(..) | ArtifactPayload::PackageCode(_) => {
            panic!("catalog original or canonical owner required")
        }
    };
    read_owned_slice(
        interface
            .catalog_input_custody()
            .unwrap()
            .transport(crate::declaration_context::original_inputs::OriginalInputKind::Interface)
            .unwrap(),
    )
}

fn assert_catalog_endpoint_released(endpoint: &Path) {
    assert!(
        matches!(fs::File::open(endpoint), Err(error)
        if error.kind() == std::io::ErrorKind::NotFound),
        "released captured arena must no longer be readable"
    );
}

#[test]
fn identical_canonical_admissions_preserve_new_and_distinct_catalog_custody() {
    let offer_operation = std::sync::Arc::new(
        tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
    );
    let mut offer_validation =
        crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory};
    for acquired_first in [false, true] {
        let fixture = Fixture::new();
        let package = Arc::new(fixture.load().unwrap());
        let selected = borrow_catalog(&package).unwrap();
        let canonical = selected.by_owner[&("u".into(), "Library".into())]
            .original_module_interface
            .clone();
        let bare = package.records[0]
            .module_interface_proof
            .as_ref()
            .unwrap()
            .clone();
        assert_eq!(canonical, bare);
        let original_endpoint = catalog_interface_endpoint(&canonical);
        let expected_interface = canonical.interface_bytes().to_vec();
        let inventory = ArtifactInventory::default();
        let first = ArtifactEntry::canonical(if acquired_first {
            canonical.clone()
        } else {
            bare.clone()
        });
        let id = first.descriptor.id;
        let view = inventory
            .admit(&inventory.empty_view(), vec![first])
            .unwrap();
        let second = ArtifactEntry::canonical(if acquired_first {
            bare
        } else {
            canonical.clone()
        });
        let projection = crate::artifact_inventory::CompilerInputProjection::from_issued_entries(
            &[Arc::new(second.clone())],
        )
        .unwrap();
        let retained = inventory.admit(&view, vec![second]).unwrap();
        drop(canonical);
        assert!(
            !retained.original_input_origins(id).is_empty(),
            "semantic equality cannot erase catalog provenance in either admission order"
        );
        let context = Arc::new(
            crate::declaration_context::ExactDeclarationContext::from_authenticated_interfaces(
                retained.descriptors()[0].producer_sha256,
                &retained,
                projection,
            )
            .unwrap(),
        );
        let first_request = context
            .prepare_compilation(
                &fixture._root.path().join("first-scope"),
                &fixture.authority.producer_identity,
            )
            .unwrap();
        let moved = fixture._root.path().join("moved-products");
        fs::rename(&fixture.output, &moved).unwrap();
        let reacquired = Arc::new(
            DeploymentModulePackage::load_under(
                &moved.join("catalog.json"),
                &fixture.authority,
                RootPolicy::Fixture,
            )
            .unwrap(),
        );
        let new_selected = borrow_catalog(&reacquired).unwrap();
        let other = &new_selected.by_owner[&("u".into(), "Library".into())];
        let other_endpoint = catalog_interface_endpoint(&other.original_module_interface);
        assert_ne!(original_endpoint, other_endpoint);
        let both = inventory
            .admit(
                &retained,
                vec![ArtifactEntry::canonical(
                    other.original_module_interface.clone(),
                )],
            )
            .unwrap();
        let origins = both.original_input_origins(id);
        let paths = origins
            .iter()
            .flat_map(|origins| origins.origins())
            .map(|origin| origin.path.clone())
            .collect::<BTreeSet<_>>();
        assert!(paths.iter().any(|path| path.starts_with(&fixture.output)));
        assert!(paths.iter().any(|path| path.starts_with(&moved)));
        let current = Arc::new(
            (*context)
                .clone()
                .extend_issued_compiler_support(
                    &crate::declaration_context::recover_fixture_compiler_support(
                        context.compiler_input_projection().clone(),
                        both.clone(),
                        [],
                        &mut offer_validation,
                    )
                    .unwrap(),
                )
                .unwrap(),
        );
        let current_request = current
            .prepare_compilation(
                &fixture._root.path().join("current-scope"),
                &fixture.authority.producer_identity,
            )
            .unwrap();
        assert_eq!(first_request.artifacts, current_request.artifacts);
        let image_rows = |path: &Path| {
            let scope: ciborium::value::Value =
                ciborium::de::from_reader(fs::read(path).unwrap().as_slice()).unwrap();
            scope.as_array().unwrap()[10].as_array().unwrap()[2]
                .as_array()
                .unwrap()
                .clone()
        };
        let previous_images = image_rows(&first_request.manifest);
        let current_images = image_rows(&current_request.manifest);
        assert_eq!(previous_images.len(), 1);
        assert_eq!(current_images.len(), 1);
        assert_eq!(
            previous_images[0].as_array().unwrap()[3],
            current_images[0].as_array().unwrap()[3],
            "strengthening origins does not replace immutable content identity"
        );
        let observed = current_images
            .iter()
            .flat_map(|image| image.as_array().unwrap()[4].as_array().unwrap())
            .flat_map(|part| part.as_array().unwrap()[4].as_array().unwrap())
            .map(|path| PathBuf::from(path.as_text().unwrap()))
            .collect::<BTreeSet<_>>();
        assert!(observed
            .iter()
            .any(|path| path.starts_with(&fixture.output)));
        assert!(
            observed.iter().any(|path| path.starts_with(&moved)),
            "fresh receiving image must observe current selected custody even when its aliases are inherited"
        );
        drop(current_request);
        drop(current);
        drop(first_request);
        drop(context);
        drop(new_selected);
        drop(reacquired);
        drop(selected);
        drop(package);
        drop(view);
        drop(retained);
        assert_eq!(read_catalog_view_interface(&both, id), expected_interface);
        assert!(original_endpoint.exists());
        // The merged owner keeps its chosen captured parts plus both origin
        // proofs. Equal incoming bytes do not require a second live arena.
        assert_catalog_endpoint_released(&other_endpoint);
        drop(both);
        assert_catalog_endpoint_released(&original_endpoint);
    }
}

#[test]
fn identical_native_and_same_batch_admissions_preserve_catalog_custody() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory};
    for native in [false, true] {
        for acquired_first in [false, true] {
            let fixture = Fixture::new();
            let package = Arc::new(fixture.load().unwrap());
            let selected = borrow_catalog(&package).unwrap();
            let canonical = selected.by_owner[&("u".into(), "Library".into())]
                .original_module_interface
                .clone();
            let bare = package.records[0]
                .module_interface_proof
                .as_ref()
                .unwrap()
                .clone();
            let make_entry = |interface: crate::certified_products::CertifiedModuleInterface| {
                if !native {
                    return ArtifactEntry::canonical(interface);
                }
                let record = &package.records[0];
                let mut candidate =
                    super::super::super::CandidateRecord::Deployment(Arc::clone(record));
                let product =
                    crate::certified_products::certify_candidate_original_with_validation(
                        crate::certified_products::OriginalNativeCandidate {
                            owner: record.original_owner.owner(),
                            product: candidate.product(Arc::clone(record.product())),
                            certification_bytes: record.original_certification.clone(),
                            module_interface: interface,
                            package_interfaces: record.package_interfaces.as_ref().unwrap().clone(),
                            execution_source: record.execution_source.clone(),
                        },
                        &mut crate::recovery_artifacts::PackageInterfaceValidation::default(),
                    )
                    .unwrap();
                ArtifactEntry::original(canonical.producer_sha256(), product).unwrap()
            };
            let captured_entry = make_entry(canonical.clone());
            let id = captured_entry.descriptor.id;
            let bare_entry = make_entry(bare.clone());
            let bare_canonical = ArtifactEntry::canonical(bare);
            let canonical_id = bare_canonical.descriptor.id;
            let inventory = ArtifactInventory::default();
            let mut entries = if acquired_first {
                vec![captured_entry, bare_entry]
            } else {
                vec![bare_entry, captured_entry]
            };
            if native {
                entries.push(bare_canonical);
            }
            let retained = inventory.admit(&inventory.empty_view(), entries).unwrap();
            assert!(!retained.original_input_origins(id).is_empty());
            assert!(!retained.original_input_origins(canonical_id).is_empty());
            // Repeated acquisition of identical protected origins must retain
            // the existing captured materialization, without accumulating leases.
            let reacquired = Arc::new(fixture.load().unwrap());
            let new_selected = borrow_catalog(&reacquired).unwrap();
            let incoming = new_selected.by_owner[&("u".into(), "Library".into())]
                .original_module_interface
                .clone();
            let incoming_endpoint = catalog_interface_endpoint(&incoming);
            assert!(incoming_endpoint.exists());
            let continued = inventory
                .admit(&retained, vec![make_entry(incoming)])
                .unwrap();
            drop(new_selected);
            drop(reacquired);
            assert_catalog_endpoint_released(&incoming_endpoint);
            assert_eq!(
                read_catalog_view_interface(&continued, id),
                canonical.interface_bytes()
            );
            let origin_facts = |view: &crate::artifact_inventory::ArtifactView| {
                view.original_input_origins(id)
                    .iter()
                    .flat_map(|origins| {
                        origins.origins().iter().map(|origin| {
                            (
                                origin.kind,
                                origin.path.clone(),
                                origin.sha256,
                                origin.bytes,
                            )
                        })
                    })
                    .collect::<BTreeSet<_>>()
            };
            assert_eq!(origin_facts(&continued), origin_facts(&retained));
        }
    }
}

fn origin_paths(
    view: &crate::artifact_inventory::ArtifactView,
    id: crate::artifact_inventory::ArtifactId,
) -> BTreeSet<PathBuf> {
    view.original_input_origins(id)
        .iter()
        .flat_map(|origins| origins.origins().iter().map(|origin| origin.path.clone()))
        .collect()
}

#[test]
fn independent_catalog_views_preserve_cold_and_warm_issuing_custody() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory};
    for warm in [false, true] {
        let fixture = Fixture::new();
        let package = Arc::new(fixture.load().unwrap());
        let selected = borrow_catalog(&package).unwrap();
        let interface = selected.by_owner[&("u".into(), "Library".into())]
            .original_module_interface
            .clone();
        let expected_a = interface
            .original_input_origins()
            .unwrap()
            .origins()
            .iter()
            .map(|origin| origin.path.clone())
            .collect::<BTreeSet<_>>();
        let first_endpoint = catalog_interface_endpoint(&interface);
        let expected_interface = interface.interface_bytes().to_vec();
        let inventory = ArtifactInventory::default();
        let first_entry = ArtifactEntry::canonical(interface);
        let id = first_entry.descriptor.id;
        let a = inventory
            .admit(&inventory.empty_view(), vec![first_entry])
            .unwrap();
        if warm {
            assert_eq!(origin_paths(&a, id), expected_a);
        }
        let moved = fixture._root.path().join("moved-products");
        fs::rename(&fixture.output, &moved).unwrap();
        let new_package = Arc::new(
            DeploymentModulePackage::load_under(
                &moved.join("catalog.json"),
                &fixture.authority,
                RootPolicy::Fixture,
            )
            .unwrap(),
        );
        let new_selected = borrow_catalog(&new_package).unwrap();
        let other = &new_selected.by_owner[&("u".into(), "Library".into())];
        let expected_b = other
            .original_module_interface
            .original_input_origins()
            .unwrap()
            .origins()
            .iter()
            .map(|origin| origin.path.clone())
            .collect::<BTreeSet<_>>();
        let second_endpoint = catalog_interface_endpoint(&other.original_module_interface);
        assert_ne!(first_endpoint, second_endpoint);
        let b = inventory
            .admit(
                &inventory.empty_view(),
                vec![ArtifactEntry::canonical(
                    other.original_module_interface.clone(),
                )],
            )
            .unwrap();
        assert_eq!(
            origin_paths(&a, id),
            expected_a,
            "unrelated admission cannot change a cold or warm view"
        );
        assert_eq!(
            origin_paths(&b, id),
            expected_b,
            "an independent view cannot inherit another issuer's origins"
        );
        let expected_join = expected_a
            .union(&expected_b)
            .cloned()
            .collect::<BTreeSet<_>>();
        let ab = a.merge_fixture_selections(&b).unwrap();
        let ba = b.merge_fixture_selections(&a).unwrap();
        assert_eq!(origin_paths(&ab, id), expected_join);
        assert_eq!(origin_paths(&ba, id), expected_join);
        let other_inventory = ArtifactInventory::default();
        let other_b = other_inventory
            .admit_shared(&other_inventory.empty_view(), b.entries())
            .unwrap();
        let cross_ab = a.merge_fixture_selections(&other_b).unwrap();
        let cross_ba = other_b.merge_fixture_selections(&a).unwrap();
        assert_eq!(origin_paths(&cross_ab, id), expected_join);
        assert_eq!(origin_paths(&cross_ba, id), expected_join);
        assert_eq!(origin_paths(&other_b, id), expected_b);
        let detached_b = b.select_roots(vec![id]).unwrap();
        assert_eq!(origin_paths(&detached_b, id), expected_b);
        drop(ab);
        drop(ba);
        drop(cross_ab);
        drop(cross_ba);
        drop(other_b);
        drop(a);
        drop(b);
        drop(selected);
        drop(package);
        drop(new_selected);
        drop(new_package);
        assert_catalog_endpoint_released(&first_endpoint);
        assert!(second_endpoint.exists());
        assert_eq!(
            read_catalog_view_interface(&detached_b, id),
            expected_interface,
            "detached B must still read its issued sealed bytes after both source parents drop"
        );
        drop(detached_b);
        assert_catalog_endpoint_released(&second_endpoint);
    }
}

#[test]
fn dependency_only_catalog_closure_preserves_bytes_without_ambient_origin_custody() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory, ArtifactPayload};
    let fixture = Fixture::with_dependency();
    let package = Arc::new(fixture.load().unwrap());
    let selected = borrow_catalog(&package).unwrap();
    let inventory = ArtifactInventory::default();
    let first_a = ArtifactEntry::canonical(
        selected.by_owner[&("u".into(), "A".into())]
            .original_module_interface
            .clone(),
    );
    let id_a = first_a.descriptor.id;
    let first_b = ArtifactEntry::canonical(
        selected.by_owner[&("u".into(), "B".into())]
            .original_module_interface
            .clone(),
    );
    let id_b = first_b.descriptor.id;
    let old_endpoint = catalog_interface_endpoint(
        &selected.by_owner[&("u".into(), "A".into())].original_module_interface,
    );
    let original_a = selected.by_owner[&("u".into(), "A".into())]
        .original_module_interface
        .interface_bytes()
        .to_vec();
    let old = inventory
        .admit(&inventory.empty_view(), vec![first_a, first_b])
        .unwrap();
    assert_eq!(
        read_catalog_view_interface(&old, id_a),
        original_a,
        "original captured owner must read its live sealed range before release"
    );
    let moved = fixture._root.path().join("moved-products");
    fs::rename(&fixture.output, &moved).unwrap();
    let new_package = Arc::new(
        DeploymentModulePackage::load_under(
            &moved.join("catalog.json"),
            &fixture.authority,
            RootPolicy::Fixture,
        )
        .unwrap(),
    );
    let new_selected = borrow_catalog(&new_package).unwrap();
    let incoming = || {
        ArtifactEntry::canonical(
            new_selected.by_owner[&("u".into(), "B".into())]
                .original_module_interface
                .clone(),
        )
    };
    let missing = inventory
        .admit(&inventory.empty_view(), vec![incoming()])
        .unwrap_err();
    assert!(matches!(
        missing,
        crate::CompileError::ArtifactInventory(error)
            if matches!(error.failure,
                crate::artifact_inventory::ArtifactInventoryFailure::MissingDependency { .. })
    ));
    // Dependency bytes are explicit authenticated input, independent of the
    // physical catalog custody carried by the old view.
    let semantic_a = ArtifactEntry::canonical(
        selected.by_owner[&("u".into(), "A".into())]
            .original_module_interface
            .clone()
            .without_catalog_input_custody(),
    );
    let b = inventory
        .admit(&inventory.empty_view(), vec![semantic_a, incoming()])
        .unwrap()
        .select_roots(vec![id_b])
        .unwrap();
    assert!(
        origin_paths(&b, id_a).is_empty(),
        "hidden dependency bytes cannot grant unrelated physical issuer custody"
    );
    assert!(origin_paths(&b, id_b)
        .iter()
        .all(|path| path.starts_with(&moved)));
    let old_a = old.select_roots(vec![id_a]).unwrap();
    let issued_parent = inventory.admit(&old_a, vec![incoming()]).unwrap();
    assert_eq!(
        origin_paths(&issued_parent, id_a),
        origin_paths(&old_a, id_a)
    );
    assert_eq!(origin_paths(&issued_parent, id_b), origin_paths(&b, id_b));
    drop(issued_parent);
    drop(old_a);
    drop(old);
    drop(selected);
    drop(package);
    assert_catalog_endpoint_released(&old_endpoint);
    let semantic = b
        .entries()
        .into_iter()
        .find(|entry| entry.descriptor.id == id_a)
        .unwrap();
    let ArtifactPayload::Canonical(interface) = &semantic.payload else {
        panic!("canonical dependency");
    };
    assert_eq!(interface.interface_bytes(), original_a);
    assert!(!interface.certificate_bytes().is_empty());
    assert!(
        interface.core_bytes().is_some(),
        "shared semantic payload retains complete original inputs"
    );
}

#[test]
fn acquired_catalog_append_history_retains_only_new_or_changed_custody_handles() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory};
    let fixture = Fixture::with_modules(&["A", "B"]);
    let inventory = ArtifactInventory::default();
    let mut directory = fixture.output.clone();
    let mut view = inventory.empty_view();
    let mut census = Vec::new();
    for generation in 0..4 {
        if generation > 0 {
            let moved = fixture._root.path().join(format!("products-{generation}"));
            fs::rename(&directory, &moved).unwrap();
            directory = moved;
        }
        let package = Arc::new(
            DeploymentModulePackage::load_under(
                &directory.join("catalog.json"),
                &fixture.authority,
                RootPolicy::Fixture,
            )
            .unwrap(),
        );
        let selected = borrow_catalog(&package).unwrap();
        for _repeat in 0..16 {
            let entries = selected
                .by_owner
                .values()
                .map(|original| {
                    ArtifactEntry::canonical(original.original_module_interface.clone())
                })
                .collect();
            view = inventory.admit(&view, entries).unwrap();
            assert_eq!(
                view.retained_payload_handles(),
                selected.by_owner.len(),
                "one selected payload handle retains merged acquisition custody"
            );
            assert_eq!(view.entries().len(), 2);
        }
        census.push(view.retained_payload_handles());
    }
    assert_eq!(census, vec![2, 2, 2, 2]);
    eprintln!("acquired custody append census: 64 admissions, 4 actual acquisitions, retained handles {census:?}");
}

#[test]
fn acquired_native_custody_join_preserves_selected_source_witness_in_both_orders() {
    use crate::artifact_inventory::{ArtifactEntry, ArtifactInventory, ArtifactPayload};
    for relocated in [false, true] {
        let fixture = Fixture::new();
        let acquired = Arc::new(fixture.load().unwrap());
        let selected = borrow_catalog(&acquired).unwrap();
        let checked_previous = admit_borrowed_catalog(&fixture, &selected)
            .unwrap()
            .data()
            .recovery_products
            .first()
            .expect("the actual fixture compiler returned its Original")
            .clone();
        assert!(acquired.records[0]
            .certified_original()
            .unwrap()
            .source_admission()
            .is_none());
        let incoming_root = if relocated {
            let moved = fixture._root.path().join("moved-products");
            fs::rename(&fixture.output, &moved).unwrap();
            moved
        } else {
            fixture.output.clone()
        };
        let incoming_package = Arc::new(
            DeploymentModulePackage::load_under(
                &incoming_root.join("catalog.json"),
                &fixture.authority,
                RootPolicy::Fixture,
            )
            .unwrap(),
        );
        let incoming_selected = borrow_catalog(&incoming_package).unwrap();
        let checked_incoming = admit_borrowed_catalog(&fixture, &incoming_selected)
            .unwrap()
            .data()
            .recovery_products
            .first()
            .expect("the actual fixture compiler returned its Original")
            .clone();
        assert!(incoming_package.records[0]
            .certified_original()
            .unwrap()
            .source_admission()
            .is_none());
        let source = selected.by_owner[&("u".into(), "Library".into())]
            .original_module_interface
            .source_sha256();
        let producer = selected.by_owner[&("u".into(), "Library".into())]
            .original_module_interface
            .producer_sha256();
        assert_eq!(
            checked_previous
                .source_admission()
                .map(|admission| admission.source_sha256()),
            Some(source)
        );
        assert_eq!(
            checked_incoming
                .source_admission()
                .map(|admission| admission.source_sha256()),
            Some(source)
        );
        for retained_fresh in [false, true] {
            for retained_captured in [false, true] {
                for warm in [false, true] {
                    let mut previous = acquired.records[0].certified_original().unwrap().clone();
                    let mut incoming = incoming_package.records[0]
                        .certified_original()
                        .unwrap()
                        .clone();
                    if retained_fresh {
                        previous = checked_previous.clone();
                    } else {
                        incoming = checked_incoming.clone();
                    }
                    if !retained_captured {
                        previous = previous.without_catalog_input_custody();
                    }
                    assert!(previous.same_durable_artifact(&incoming));
                    assert_ne!(
                        previous, incoming,
                        "fresh source proof is separate from durable recovery identity"
                    );
                    let expected = previous
                        .source_admission()
                        .map(|admission| admission.source_sha256());
                    let first = ArtifactEntry::original(producer, previous).unwrap();
                    let id = first.descriptor.id;
                    let next = ArtifactEntry::original(producer, incoming).unwrap();
                    let inventory = ArtifactInventory::default();
                    let parent = inventory
                        .admit(&inventory.empty_view(), vec![first])
                        .unwrap();
                    let source_of = |view: &crate::artifact_inventory::ArtifactView| {
                        let entry = view
                            .entries()
                            .into_iter()
                            .find(|entry| entry.descriptor.id == id)
                            .unwrap();
                        let ArtifactPayload::Original(product) = &entry.payload else {
                            panic!("native original");
                        };
                        product
                            .source_admission()
                            .map(|admission| admission.source_sha256())
                    };
                    if warm {
                        assert_eq!(source_of(&parent), expected);
                    }
                    let independent = inventory
                        .admit(&inventory.empty_view(), vec![next.clone()])
                        .unwrap();
                    assert_ne!(source_of(&independent), expected);
                    // The same-inventory join must mask a right-side fresh proof,
                    // including when the left product explicitly has no proof.
                    let shallow_join = parent.merge_fixture_selections(&independent).unwrap();
                    let deep_parent = inventory.admit_shared(&parent, parent.entries()).unwrap();
                    let deep_join = deep_parent.merge_fixture_selections(&independent).unwrap();
                    assert_eq!(source_of(&shallow_join), expected);
                    assert_eq!(source_of(&deep_join), expected);
                    let detached = deep_join.select_roots(vec![id]).unwrap();
                    drop(deep_join);
                    drop(deep_parent);
                    drop(shallow_join);
                    drop(independent);
                    assert_eq!(source_of(&detached), expected);
                    let joined = inventory.admit(&parent, vec![next]).unwrap();
                    assert_eq!(
                        source_of(&joined),
                        expected,
                        "custody cannot promote or replace the selected source witness"
                    );
                    assert_eq!(
                        source_of(&parent),
                        expected,
                        "cold and warm old views preserve their source proof"
                    );
                    assert!(!origin_paths(&joined, id).is_empty());
                    if retained_captured && relocated {
                        let origins = origin_paths(&joined, id);
                        assert!(origins.iter().any(|path| path.starts_with(&fixture.output)));
                        assert!(origins.iter().any(|path| path.starts_with(&incoming_root)));
                    }
                    let projected = joined.select_roots(vec![id]).unwrap();
                    drop(joined);
                    drop(parent);
                    assert_eq!(source_of(&projected), expected);
                    assert_eq!(source_of(&detached), expected);
                }
            }
        }
        drop(incoming_selected);
    }
}

fn read_owned_slice(slice: &crate::owned_input_arena::OwnedInputSlice) -> Vec<u8> {
    use sha2::Digest;
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(slice.endpoint()).unwrap();
    file.seek(SeekFrom::Start(slice.offset())).unwrap();
    let mut bytes = vec![0; slice.len() as usize];
    file.read_exact(&mut bytes).unwrap();
    assert_eq!(sha2::Sha256::digest(&bytes).as_slice(), slice.sha256());
    bytes
}

/// The ordinary candidate branch owns real mutable compiler-input files. It
/// cannot inherit an acquired catalog's nonphysical receiving aliases.
fn use_physical_candidate(fixture: &Fixture, bundle: &mut super::super::super::CandidateBundle) {
    let directory = fixture._root.path().join("ordinary-inputs");
    fs::create_dir_all(&directory).unwrap();
    let interface = directory.join(format!("{}-{}.hi", bundle.owner.unit, bundle.owner.module));
    let packages = interface.with_extension("hi.packages");
    fs::write(&interface, &bundle.product.interface).unwrap();
    fs::write(&packages, &bundle.package_imports_bytes).unwrap();
    bundle.product =
        super::super::super::CandidateProduct::decode(bundle.product.bytes().to_vec()).unwrap();
    bundle.iface_path = interface;
    bundle.package_imports_path = packages;
}

/// Compiler-shaped receipts enter the same source and product admission as a
/// completed ordinary request; catalog bytes still come through export/load.
fn admit_borrowed_catalog(
    fixture: &Fixture,
    selected: &super::super::super::CandidateSet,
) -> Result<crate::certified_products::PendingProducts, Box<dyn std::error::Error>> {
    admit_borrowed_catalog_receipt(fixture, selected, &BTreeMap::new(), |_| {})
}

fn admit_borrowed_catalog_receipt(
    fixture: &Fixture,
    selected: &super::super::super::CandidateSet,
    packages: &BTreeMap<(String, String), crate::certified_products::PackageInterfaceWitness>,
    change: impl FnOnce(&mut crate::certified_products::CertifiedReceipt),
) -> Result<crate::certified_products::PendingProducts, Box<dyn std::error::Error>> {
    use crate::certified_products::{
        AcceptedGlobal, AcceptedGroup, CertifiedModuleReceipt, CertifiedReceipt,
        ParsedModuleProducts, ProductOrigin, ReceiptImportOwner, WorkerExecutionSource,
    };
    let input = fixture._root.path().join("current-input.hs");
    fs::write(&input, b"target").unwrap();
    let evidence = selected.by_owner.values().next().unwrap().evidence.clone();
    let evidence_bytes = serde_json::to_vec(&*evidence).unwrap();
    let empty_products = tidepool_test_data::prepared_encode::encode_module_products(&[]);
    let empty_packages = super::super::super::tests::package_bundle_with_sidecars(vec![]);
    let parsed = ParsedModuleProducts::decode(&empty_products, &empty_packages).unwrap();
    let modules = selected
        .by_owner
        .values()
        .map(|bundle| CertifiedModuleReceipt {
            origin: ProductOrigin::Cached,
            unit: bundle.owner.unit.clone(),
            module: bundle.owner.module.clone(),
            module_version: Some(bundle.owner.module_version.clone()),
            skinny_iface_sha256: bundle.owner.skinny_iface_sha256,
            product_sha256: bundle.owner.product_sha256,
            source_sha256: super::super::super::parse_sha(&bundle.source_sha256).unwrap(),
            dependency_witness_sha256: Sha256::digest(
                serde_json::to_vec(&*bundle.evidence).unwrap(),
            )
            .into(),
            groups: bundle
                .product
                .groups
                .iter()
                .map(|group| AcceptedGroup {
                    original_ordinal: group.original_ordinal(),
                    globals: group
                        .globals()
                        .iter()
                        .map(|global| {
                            let package = &packages
                                [&(global.identity.unit.clone(), global.identity.module.clone())];
                            AcceptedGlobal {
                                identity: global.identity.clone(),
                                rep: global.rep.clone(),
                                entry_signature: global.entry_signature.map(|id| {
                                    group.definitions().signatures()[id.0 as usize].clone()
                                }),
                                required_evaluated: global.required_evaluated,
                                owner: ReceiptImportOwner::Package {
                                    unit: global.identity.unit.clone(),
                                    module: global.identity.module.clone(),
                                    binder: global.identity.clone(),
                                    interface_digest: package.sha256,
                                },
                            }
                        })
                        .collect(),
                })
                .collect(),
            interface_requirements: bundle.original_module_interface.requirements().clone(),
        })
        .collect::<Vec<_>>();
    let mut receipt = CertifiedReceipt {
        package_products: Vec::new(),
        package_links: crate::certified_products::PackageLinks::empty(),
        finalization: crate::certified_products::tests::fixture_finalization_from_products(
            None, &modules, &parsed,
        ),
        modules,
        targets: BTreeMap::new(),
        packages: packages.clone(),
        source_recipe: WorkerExecutionSource::Ordinary,
    };
    change(&mut receipt);
    let source = crate::artifacts::admit_compiler_source(
        parsed.operation(),
        &evidence_bytes,
        &input,
        "target",
    )?;
    let include = NativeSourceRole::ORDERED
        .iter()
        .map(|role| fixture.source.join(role.relative_root()))
        .collect::<Vec<_>>();
    Ok(crate::certified_products::certify_products(
        Some(selected),
        &receipt,
        &parsed,
        &source,
        fixture.output.as_path(),
        &fixture.authority.producer_identity,
        &include,
        None,
    )?)
}

#[test]
fn cached_catalog_admission_reuses_issued_facts_after_source_observation_and_recovery() {
    for with_execution in [false, true] {
        let fixture = Fixture::with_modules_and_execution(&["Library"], with_execution);
        let package = Arc::new(fixture.load().unwrap());
        let weak_package = Arc::downgrade(&package);
        let selected = borrow_catalog(&package).unwrap();
        let bundle = &selected.by_owner[&("u".into(), "Library".into())];
        let original = bundle.product.deployment_original().unwrap().clone();
        assert_eq!(
            original
                .source_admission()
                .map(|admission| admission.source_sha256()),
            None,
            "catalog identity is not a fresh source observation"
        );
        let admitted = admit_borrowed_catalog(&fixture, &selected).unwrap();
        let accepted = &admitted.data().recovery_products[0];
        assert_eq!(
            accepted
                .source_admission()
                .map(|admission| admission.source_sha256()),
            Some(super::super::super::parse_sha(&bundle.source_sha256).unwrap())
        );
        assert_eq!(
            original
                .source_admission()
                .map(|admission| admission.source_sha256()),
            None,
            "admission does not upgrade the acquired owner"
        );

        // Ordinary owned candidate issuance is an independent comparison path:
        // it cannot reach the acquired original accessor or the reuse branch.
        let mut ordinary = borrow_catalog(&package).unwrap();
        let bundle = ordinary
            .by_owner
            .get_mut(&("u".into(), "Library".into()))
            .unwrap();
        use_physical_candidate(&fixture, bundle);
        let issued = admit_borrowed_catalog(&fixture, &ordinary).unwrap();
        assert_eq!(accepted, &issued.data().recovery_products[0]);
        assert!(!Arc::ptr_eq(
            accepted.facts(),
            issued.data().recovery_products[0].facts()
        ));
        // Keep semantic comparison before the reuse assertion so a no-reuse
        // sensitivity mutant distinguishes lost sharing from changed output.
        assert!(
            Arc::ptr_eq(original.facts(), accepted.facts()),
            "exact catalog admission must retain its issued facts"
        );

        let durable = tempfile::tempdir().unwrap();
        let producer = accepted.module_interface().producer_sha256();
        let references = crate::recovery_artifacts::materialize_certified_products(
            durable.path(),
            producer,
            &admitted.data().recovery_products,
        )
        .unwrap();
        let verified = references
            .iter()
            .map(|reference| {
                crate::recovery_artifacts::verify_materialized_ref(durable.path(), reference)
                    .unwrap()
            })
            .collect();
        let restored = crate::certified_products::certify_recovery_products_with_validation(
            verified,
            &mut crate::recovery_artifacts::PackageInterfaceValidation::default(),
        )
        .unwrap();
        assert_eq!(
            restored[0]
                .product
                .source_admission()
                .map(|admission| admission.source_sha256()),
            None
        );
        assert!(restored[0].product.same_durable_artifact(accepted));
        drop(ordinary);
        drop(selected);
        drop(package);
        assert!(weak_package.upgrade().is_none());
        assert!(
            accepted.same_durable_artifact(&original),
            "accepted facts outlive catalog selection and package"
        );
    }
}

#[test]
fn cached_catalog_admission_reissues_a_changed_recipe_and_refuses_stale_source() {
    let fixture = Fixture::with_modules_and_execution(&["Library"], true);
    let package = Arc::new(fixture.load().unwrap());
    let mut selected = borrow_catalog(&package).unwrap();
    let bundle = selected
        .by_owner
        .get_mut(&("u".into(), "Library".into()))
        .unwrap();
    let original = bundle.product.deployment_original().unwrap().clone();
    assert!(original.execution_source().is_some());
    // Native receipt admission permits a product without replay authority. This
    // is a binding change, not permission to carry the old recipe into output.
    bundle.original_execution = None;
    let admitted = admit_borrowed_catalog(&fixture, &selected).unwrap();
    let rebound = &admitted.data().recovery_products[0];
    assert!(rebound.execution_source().is_none());
    assert!(!Arc::ptr_eq(original.facts(), rebound.facts()));
    assert_eq!(original.product_bytes(), rebound.product_bytes());
    assert_eq!(original.module_interface(), rebound.module_interface());
    let mut ordinary = borrow_catalog(&package).unwrap();
    let bundle = ordinary
        .by_owner
        .get_mut(&("u".into(), "Library".into()))
        .unwrap();
    bundle.original_execution = None;
    use_physical_candidate(&fixture, bundle);
    let issued = admit_borrowed_catalog(&fixture, &ordinary).unwrap();
    assert_eq!(rebound, &issued.data().recovery_products[0]);

    let source_path = selected.by_owner[&("u".into(), "Library".into())]
        .source
        .clone();
    fs::write(source_path, b"module Library where\nvalue = 8\n").unwrap();
    // The owning source-admission boundary must refuse before product reuse.
    assert!(package.validate_current_sources().is_err());
    for candidates in [&selected, &ordinary] {
        let error = admit_borrowed_catalog(&fixture, candidates).err().unwrap();
        let Some(crate::CompileError::CompilerEvidence(error)) =
            error.downcast_ref::<crate::CompileError>()
        else {
            panic!("source admission must retain its typed refusal");
        };
        assert!(
            matches!(error.as_ref(), crate::certified_products::CertificationError::CompletedSourceEvidence { failure, .. }
            if matches!(failure.as_ref(), crate::cache::DependencyEvidenceFailure::Source {
                reason: crate::cache::SourceWitnessFailure::Changed { .. }, ..
            }))
        );
    }
}

/// Raw representation fixtures receive authority only from the ordinary product
/// certifier, then cross the production catalog writer and reader.
fn package_native_catalog_fixture(
    packages: &BTreeMap<(String, String), crate::certified_products::PackageInterfaceWitness>,
) -> Fixture {
    use crate::certified_products::{
        AcceptedGlobal, AcceptedGroup, CertifiedModuleReceipt, CertifiedReceipt,
        ParsedModuleProducts, ProductOrigin, ReceiptImportOwner, WorkerExecutionSource,
    };
    use tidepool_repr::execution_schema::{testing, GlobalDecl, RuntimeRep};
    let mut fixture = Fixture::with_modules_execution_and_packages(&["Library"], false, packages);
    let acquired = fixture.load().unwrap();
    let evidence = acquired.records[0].evidence.clone();
    let ((unit, module), package) = packages.first_key_value().unwrap();
    let mut binder = testing::identity(module, "package_value");
    binder.unit = unit.clone();
    let mut wire = testing::wire_program();
    let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0] else {
        panic!("raw representation fixture");
    };
    top.identity = testing::identity("Library", "entry");
    top.identity.unit = "u".into();
    wire.globals = vec![GlobalDecl {
        identity: binder.clone(),
        rep: RuntimeRep::LiftedRef,
        entry_signature: None,
        required_evaluated: false,
        required_generation: None,
    }];
    let raw = RawModuleProduct {
        unit: "u".into(),
        module: "Library".into(),
        interface: b"Library".to_vec(),
        groups: vec![testing::projected_group(wire, 7).unwrap()],
    };
    let bytes = tidepool_test_data::prepared_encode::encode_module_products(&[raw]);
    let package_bundle = super::super::super::tests::package_bundle_with_sidecars(vec![(
        "u".into(),
        "Library".into(),
        acquired.records[0].package_imports.clone(),
    )]);
    let parsed = ParsedModuleProducts::decode(&bytes, &package_bundle).unwrap();
    let evidence_bytes = serde_json::to_vec(&*evidence).unwrap();
    let modules = vec![CertifiedModuleReceipt {
        origin: ProductOrigin::Fresh,
        unit: "u".into(),
        module: "Library".into(),
        module_version: None,
        source_sha256: super::super::super::parse_sha(&acquired.records[0].source_sha256).unwrap(),
        skinny_iface_sha256: Sha256::digest(b"Library").into(),
        product_sha256: Sha256::digest(&bytes).into(),
        dependency_witness_sha256: Sha256::digest(&evidence_bytes).into(),
        interface_requirements: BTreeMap::new(),
        groups: vec![AcceptedGroup {
            original_ordinal: 7,
            globals: vec![AcceptedGlobal {
                identity: binder.clone(),
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                required_evaluated: false,
                owner: ReceiptImportOwner::Package {
                    unit: unit.clone(),
                    module: module.clone(),
                    binder,
                    interface_digest: package.sha256,
                },
            }],
        }],
    }];
    let receipt = CertifiedReceipt {
        package_products: Vec::new(),
        package_links: crate::certified_products::PackageLinks::empty(),
        finalization: crate::certified_products::tests::fixture_finalization_from_products(
            Some(&fixture.output),
            &modules,
            &parsed,
        ),
        modules,
        targets: BTreeMap::new(),
        packages: packages.clone(),
        source_recipe: WorkerExecutionSource::Ordinary,
    };
    let input = fixture._root.path().join("native-package-input.hs");
    fs::write(&input, b"target").unwrap();
    let include = acquired.source_selection().include_roots();
    let source = crate::artifacts::admit_compiler_source(
        parsed.operation(),
        &evidence_bytes,
        &input,
        "target",
    )
    .unwrap();
    let issued = crate::certified_products::certify_products(
        None,
        &receipt,
        &parsed,
        &source,
        &fixture.output,
        &fixture.authority.producer_identity,
        &include,
        None,
    )
    .unwrap();
    drop(source);
    let (_, prepared) = super::super::super::prepare_publication(
        &fixture.authority.producer_identity,
        &include,
        &evidence,
        parsed,
        "target",
        super::super::super::CandidateVersionOrigin::Ordinary,
        &issued.data().recovery_products,
    );
    let output = fixture._root.path().join("native-products");
    export_under(
        &output,
        acquired.source_selection(),
        &crate::toolchain::AdmittedCompilerDeployment {
            producer_identity: fixture.authority.producer_identity,
            consumed_worker_identity: fixture.authority.consumed_worker_identity,
            source: crate::toolchain::AdmittedPackageSource::ObservationOnly,
        },
        &prepared,
        RootPolicy::Fixture,
    )
    .unwrap();
    fixture.output = output;
    fixture
}

#[test]
fn cached_catalog_package_binding_reuses_exact_facts_and_refuses_current_drift() {
    let external = tempfile::tempdir().unwrap();
    let path = external.path().join("External.hi");
    fs::write(&path, b"external-package-interface").unwrap();
    let packages = BTreeMap::from([(
        ("external".into(), "External".into()),
        crate::certified_products::PackageInterfaceWitness {
            selected_path: path.clone(),
            sha256: Sha256::digest(b"external-package-interface").into(),
        },
    )]);
    let fixture = package_native_catalog_fixture(&packages);
    let package = Arc::new(fixture.load().unwrap());
    let selected = borrow_catalog(&package).unwrap();
    let original = selected.by_owner[&("u".into(), "Library".into())]
        .product
        .deployment_original()
        .unwrap();
    let admitted = admit_borrowed_catalog_receipt(&fixture, &selected, &packages, |_| {}).unwrap();
    assert_eq!(admitted.data().groups.len(), 1);
    assert!(
        matches!(admitted.data().groups[0].imports(), [crate::certified_products::ReceiptImportOwner::Package { unit, module, .. }]
        if unit == "external" && module == "External")
    );
    assert!(Arc::ptr_eq(
        original.facts(),
        admitted.data().recovery_products[0].facts()
    ));
    let mut ordinary = borrow_catalog(&package).unwrap();
    let bundle = ordinary
        .by_owner
        .get_mut(&("u".into(), "Library".into()))
        .unwrap();
    use_physical_candidate(&fixture, bundle);
    let issued = admit_borrowed_catalog_receipt(&fixture, &ordinary, &packages, |_| {}).unwrap();
    assert_eq!(
        admitted.data().recovery_products,
        issued.data().recovery_products
    );
    assert!(!Arc::ptr_eq(
        original.facts(),
        issued.data().recovery_products[0].facts()
    ));
    fs::write(path, b"changed-external-package-interface").unwrap();
    for candidates in [&selected, &ordinary] {
        let error = admit_borrowed_catalog_receipt(&fixture, candidates, &packages, |_| {})
            .err()
            .unwrap();
        assert!(matches!(
            error.downcast_ref::<crate::certified_products::CertificationError>(),
            Some(
                crate::certified_products::CertificationError::CapturedModulePayload(
                    crate::recovery_artifacts::RecoveryArtifactError::DigestMismatch(_)
                )
            )
        ));
    }
}

#[test]
fn cached_catalog_admission_refuses_conflicting_and_unoffered_receipts_before_reuse() {
    let fixture = Fixture::with_modules(&["Library", "Unused"]);
    let package = Arc::new(fixture.load().unwrap());
    let selected = borrow_catalog(&package).unwrap();
    let conflicting =
        admit_borrowed_catalog_receipt(&fixture, &selected, &BTreeMap::new(), |receipt| {
            receipt
                .modules
                .iter_mut()
                .find(|module| module.module == "Unused")
                .unwrap()
                .dependency_witness_sha256 = [91; 32];
        })
        .err()
        .unwrap();
    assert!(matches!(
        conflicting.downcast_ref::<crate::certified_products::CertificationError>(),
        Some(crate::certified_products::CertificationError::Mismatch(
            "product/iface/source/evidence digest"
        ))
    ));
    let unoffered =
        admit_borrowed_catalog_receipt(&fixture, &selected, &BTreeMap::new(), |receipt| {
            let mut extra = receipt.modules[0].clone();
            extra.module = "UnusedUnoffered".into();
            receipt.modules.push(extra);
        })
        .err()
        .unwrap();
    assert!(matches!(
        unoffered.downcast_ref::<crate::certified_products::CertificationError>(),
        Some(crate::certified_products::CertificationError::Mismatch(
            "selected candidate"
        ))
    ));
}

#[test]
fn cached_catalog_metadata_uses_captured_owner_and_owned_physical_files() {
    use crate::certified_products::{
        CertificationError, EvidenceReadFailure, EvidenceReadOperation,
    };
    let fixture = Fixture::new();
    let package = Arc::new(fixture.load().unwrap());
    let mut selected = borrow_catalog(&package).unwrap();
    let key = ("u".into(), "Library".into());
    let bundle = &selected.by_owner[&key];
    assert!(!bundle.iface_path.exists());
    assert!(!bundle.package_imports_path.exists());
    let first = admit_borrowed_catalog(&fixture, &selected).unwrap();
    let bundle = selected.by_owner.get_mut(&key).unwrap();
    bundle.iface_path = fixture._root.path().join("relocated/nonphysical.hi");
    bundle.package_imports_path = fixture
        ._root
        .path()
        .join("relocated/nonphysical.hi.packages");
    let relocated = admit_borrowed_catalog(&fixture, &selected).unwrap();
    assert_eq!(
        first.data().recovery_products,
        relocated.data().recovery_products
    );
    assert!(Arc::ptr_eq(
        first.data().recovery_products[0].facts(),
        relocated.data().recovery_products[0].facts()
    ));

    let mut ordinary = borrow_catalog(&package).unwrap();
    use_physical_candidate(&fixture, ordinary.by_owner.get_mut(&key).unwrap());
    let physical = admit_borrowed_catalog(&fixture, &ordinary).unwrap();
    assert_eq!(
        first.data().recovery_products,
        physical.data().recovery_products
    );
    let bundle = &ordinary.by_owner[&key];
    for path in [&bundle.iface_path, &bundle.package_imports_path] {
        let bytes = fs::read(path).unwrap();
        fs::write(path, b"changed ordinary metadata").unwrap();
        let error = admit_borrowed_catalog(&fixture, &ordinary).err().unwrap();
        assert!(matches!(
            error.downcast_ref::<CertificationError>(),
            Some(CertificationError::StaleEvidence)
        ));
        fs::write(path, &bytes).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len((32 << 20) + 1)
            .unwrap();
        let error = admit_borrowed_catalog(&fixture, &ordinary).err().unwrap();
        assert!(
            matches!(error.downcast_ref::<CertificationError>(), Some(CertificationError::EvidenceRead {
            path: actual, failure: EvidenceReadFailure::SizeLimit { actual: size, limit }
        }) if actual == path && *size == (32 << 20) + 1 && *limit == 32 << 20)
        );
        fs::write(path, &bytes).unwrap();
        fs::remove_file(path).unwrap();
        let error = admit_borrowed_catalog(&fixture, &ordinary).err().unwrap();
        assert!(
            matches!(error.downcast_ref::<CertificationError>(), Some(CertificationError::EvidenceRead {
            path: actual, failure: EvidenceReadFailure::Io { operation: EvidenceReadOperation::Metadata, error }
        }) if actual == path && error.kind() == std::io::ErrorKind::NotFound)
        );
        fs::write(path, &bytes).unwrap();
    }
    assert!(admit_borrowed_catalog(&fixture, &ordinary).is_ok());
    let incomplete = Arc::new(
        DecodedDeploymentRecord::decode(
            package.records[0].record().clone(),
            &InventoryOperation::new(Default::default()),
        )
        .unwrap(),
    );
    ordinary.by_owner.get_mut(&key).unwrap().product.bytes =
        super::super::super::CandidateProductBytes::Deployment(incomplete);
    let error = admit_borrowed_catalog(&fixture, &ordinary).err().unwrap();
    assert!(
        matches!(
            error.downcast_ref::<CertificationError>(),
            Some(CertificationError::Mismatch(
                "candidate metadata acquisition"
            ))
        ),
        "an incomplete deployment cannot borrow the ordinary physical files"
    );
}

#[test]
fn candidate_census_uses_acquired_alias_and_immutable_transport_after_catalog_removal() {
    use crate::declaration_context::original_inputs::OriginalInputKind as Kind;
    let fixture = Fixture::with_modules_and_execution(&["Library"], true);
    let package = Arc::new(fixture.load().unwrap());
    let scratch = tempfile::tempdir().unwrap();
    let selected = super::super::super::select_acquired_catalog(
        &package,
        &[3; 32],
        &package.source_selection().include_roots(),
        scratch.path(),
    )
    .unwrap()
    .unwrap();
    let bundle = &selected.by_owner[&("u".into(), "Library".into())];
    assert!(
        bundle.owned_native_census.is_empty(),
        "deployment reuses its actual retained record"
    );
    let custody = bundle
        .original_module_interface
        .catalog_input_custody()
        .unwrap();
    let census = custody.transport(Kind::Census).unwrap();
    let expected = read_owned_slice(census);
    assert_eq!(bundle.native_census_bytes(), expected);
    let manifest: ciborium::value::Value =
        ciborium::de::from_reader(fs::read(&selected.manifest_path).unwrap().as_slice()).unwrap();
    let fields = manifest.as_array().unwrap();
    let row = fields[4].as_array().unwrap()[0].as_array().unwrap();
    let descriptor = row[16].as_array().unwrap();
    assert_eq!(descriptor[0].as_text(), Some("native-census"));
    assert_eq!(
        descriptor[1].as_text(),
        custody.receiving_alias(Kind::Census).unwrap().to_str()
    );
    assert_eq!(
        descriptor[2].as_text(),
        Some(super::super::super::hex(census.sha256()).as_str())
    );
    assert!(selected
        .input_transport
        .iter()
        .any(|part| part.endpoint() == census.endpoint()
            && part.offset() == census.offset()
            && part.len() == census.len()
            && part.sha256() == census.sha256()));
    fs::remove_dir_all(&fixture.output).unwrap();
    fs::remove_dir_all(scratch.path()).unwrap();
    assert_eq!(read_owned_slice(census), expected);
    assert_eq!(bundle.native_census_bytes(), expected);
}
