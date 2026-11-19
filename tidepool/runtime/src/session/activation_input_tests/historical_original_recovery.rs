//! Genuine World publication and cold historical Original recovery.
//! Explicit result bindings keep this control independent of expression-name issuance.
use super::*;
use crate::session::{
    CertifiedDeclarationPublication, ExecutionPublication, PublicManifestCommit,
    PublicationDecision, RecoveryPublicOwner,
};
use std::path::PathBuf;
use tidepool_codegen::prepared_program::ImageRegistry;
use tidepool_toolchain::certified_products::SelectedNativeImport;
use tidepool_toolchain::checked_cell::CheckedItemKind;
use tidepool_toolchain::declaration_join::AcceptedJoin;

pub(super) fn run() {
    let subscriber = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "off,tidepool::artifact_inventory::ambiguity_trace=debug",
        ))
        .finish();
    tracing::subscriber::with_default(subscriber, run_history);
}

fn run_history() {
    tidepool_testing::eval_harness::require_extract();
    let diagnostic_root = PathBuf::from(
        std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
            .expect("cold producer-removal control requires the native runner's owned case root"),
    );
    let transactions = diagnostic_root.join("compiler-transactions");
    let transaction_directories = || match std::fs::read_dir(&transactions) {
        Ok(entries) => entries
            .map(|entry| {
                let entry = entry.unwrap();
                assert!(entry.file_type().unwrap().is_dir());
                entry.path()
            })
            .collect::<std::collections::BTreeSet<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(error) => panic!("cannot inspect case compiler outputs: {error}"),
    };
    let before_outputs = transaction_directories();
    let mut root = tempfile::Builder::new()
        .prefix("historical-original-run-")
        .tempdir_in(&diagnostic_root)
        .unwrap();
    root.disable_cleanup(true);
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let source_root = root.path().join("authored-source");
    std::fs::create_dir(&source_root).unwrap();
    std::fs::write(
        source_root.join("HistoricalOriginalG.hs"),
        include_str!("../fixtures/historical-original-g.hs"),
    )
    .unwrap();
    let source = source_root.join("HistoricalOriginalH.hs");
    let original_source = include_str!("../fixtures/historical-original-h.hs");
    std::fs::write(&source, original_source).unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut lib = SessionLib::open(
        SessionId(1018),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public_source = persistent.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_source.scope();
    let mut runtime =
        RuntimeTestSession::from_persistent_for_test(frunk::HNil, EmptyOutput, persistent);
    runtime
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let mut resident = TestSession {
        resident: runtime,
        public_source,
    };
    let mut include = effects.include_paths().to_vec();
    include.push(source_root.clone());
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        include.clone(),
    );
    let producer_owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/historical-original/producer").unwrap(),
        1,
    )
    .unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(producer_owner.clone(), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident.bootstrap_world(&recipe);
    let publication = producer_owner;
    let _ = execute_historical_cell(
        &mut resident,
        &recipe,
        &publication,
        "import qualified HistoricalOriginalG\nlet historicalWarm = HistoricalOriginalG.g",
        None,
        |_| {},
    );
    let mut historical = None;
    let accepted_join = execute_historical_cell(
        &mut resident,
        &recipe,
        &publication,
        include_str!("../fixtures/historical-original-world-reader.hs"),
        Some(("historicalReaderResult", 41)),
        |program| {
            let products = program.items().last().unwrap().native_products().unwrap();
            let selected = products.native_source_products().unwrap();
            let reader = selected
                .groups()
                .find(|row| {
                    row.group()
                        .group()
                        .binders()
                        .iter()
                        .any(|binder| binder.occurrence == "historicalRead")
                })
                .expect("the actual declaration selects its reader group");
            let child = selected
                .groups()
                .find(|row| row.group().owner().module == "HistoricalOriginalG")
                .expect("the reader selects its actual original child");
            assert!(reader.imports().iter().any(|import| {
                matches!(import, SelectedNativeImport::Source { binding, .. }
                    if *binding == child.binding())
            }));
            let implementation = selected
                .groups()
                .find(|row| row.group().owner().module == "HistoricalOriginalH")
                .expect("the original child retains its actual implementation dependency");
            assert!(child.imports().iter().any(|import| {
                matches!(import, SelectedNativeImport::Source { binding, .. }
                    if *binding == implementation.binding())
            }));
            historical = Some((
                reader.binding(),
                reader.group().owner().clone(),
                child.binding(),
                child.group().owner().clone(),
                implementation.binding(),
                implementation.group().owner().clone(),
            ));
        },
    )
    .expect("the historical reader publication is an accepted declaration join");
    let (reader_binding, reader_owner, old_binding, old_owner, old_impl_binding, old_impl_owner) =
        historical.unwrap();
    let old_product = accepted_join
        .recovery_products()
        .into_iter()
        .find(|product| product.owner() == &old_owner)
        .expect("the parent retains its exact original child's immutable bytes");
    let old_interface_bytes = old_product.interface_bytes().to_vec();
    let old_reader_product = accepted_join
        .recovery_products()
        .into_iter()
        .find(|product| product.owner() == &reader_owner)
        .expect("the accepted reader retains its immutable defining bytes");
    let old_reader_interface_bytes = old_reader_product.interface_bytes().to_vec();
    let assert_accepted_join = |accepted: &AcceptedJoin| {
        let reader_export = accepted
            .exports()
            .iter()
            .find(|export| {
                export.head.unit == reader_owner.unit
                    && export.head.module == reader_owner.module
                    && export.head.occurrence == "historicalRead"
            })
            .expect("the accepted export head names defining R in HistoricalOriginalH");
        assert_eq!(
            (&reader_export.head.unit, &reader_export.head.module),
            (&reader_owner.unit, &reader_owner.module),
            "the accepted export and native reader owner name the same defining R"
        );
        assert!(
            !accepted.interface_bytes().is_empty(),
            "the accepted export has an authenticated joined interface"
        );
        let products = accepted.recovery_products();
        let reader_product = products
            .iter()
            .find(|product| product.owner() == &reader_owner)
            .expect("the accepted export retains defining R's exact product");
        assert_eq!(
            reader_product.interface_bytes(),
            old_reader_interface_bytes,
            "the accepted export retains R's exact defining interface bytes"
        );
        let historical_child = products
            .iter()
            .find(|product| product.owner() == &old_owner)
            .expect("defining R retains its exact historical G product");
        assert_eq!(
            historical_child.interface_bytes(),
            old_interface_bytes,
            "the accepted export retains G's historical interface bytes"
        );
    };
    assert_accepted_join(&accepted_join);
    drop(accepted_join);
    let current_source = original_source
        .replace("h = 41", "h = 99")
        .replace("alternateLeaf = 73", "alternateLeaf = 74");
    assert_ne!(current_source, original_source);
    let current_root = root.path().join("current-source");
    std::fs::create_dir(&current_root).unwrap();
    std::fs::copy(
        source_root.join("HistoricalOriginalG.hs"),
        current_root.join("HistoricalOriginalG.hs"),
    )
    .unwrap();
    std::fs::write(current_root.join("HistoricalOriginalH.hs"), current_source).unwrap();
    let mut current_include = effects.include_paths().to_vec();
    current_include.push(current_root);
    let current_preamble =
        insert_preamble_imports(effects.preamble(), "qualified HistoricalOriginalG");
    let current_recipe = InputRecipe::capture(
        current_preamble.clone(),
        effects.row().to_owned(),
        current_include.clone(),
    );
    let current = compile_current_original(&current_recipe, &root.path().join("finite-current"));
    let selected = current
        .published_source_original_selection(
            current
                .ordinary_original_compile_input()
                .unwrap()
                .original_input_identity(),
            &tidepool_toolchain::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: "HistoricalOriginalG".into(),
            },
        )
        .expect("completed current source issues the direct G import");
    let current_products = current
        .certification()
        .unwrap()
        .original_output
        .as_ref()
        .unwrap()
        .native_source_products()
        .unwrap();
    let current_implementation = current_products
        .groups()
        .find(|row| row.group().owner().module == "HistoricalOriginalH")
        .unwrap();
    let current_impl_owner = current_implementation.group().owner();
    let current_child = current_products
        .groups()
        .find(|row| {
            row.group().owner().module == "HistoricalOriginalG"
                && row.imports().iter().any(|import| {
                    matches!(import, SelectedNativeImport::Source { binding, .. }
                        if *binding == current_implementation.binding())
                })
        })
        .unwrap();
    let current_owner = current_child.group().owner();
    assert_eq!(current_owner.module, "HistoricalOriginalG");
    assert!(current_child.imports().iter().any(|import| {
        matches!(import, SelectedNativeImport::Source { binding, .. }
            if *binding == current_implementation.binding())
    }));
    assert_ne!(
        old_impl_owner.product_sha256,
        current_impl_owner.product_sha256
    );
    assert_ne!(old_impl_binding, current_implementation.binding());
    assert_ne!(old_binding, current_child.binding());
    eprintln!(
        "historical-original G_payload_equal={} old_G={old_binding:?} current_G={:?} old_H={old_impl_binding:?} current_H={:?}",
        old_owner.product_sha256 == current_owner.product_sha256,
        current_child.binding(),
        current_implementation.binding(),
    );
    let current_parent = current_child.binding();
    let current_leaf = current_implementation.binding();
    let observe_original_history = |program: &tidepool_toolchain::checked_cell::CellProgram| {
        let mut selected_old = false;
        let mut selected_old_child = false;
        let mut selected_old_implementation = false;

        for item in program.items() {
            let Some(products) = item.native_products() else {
                continue;
            };
            let selected = products.native_source_products().unwrap();
            for row in selected.groups() {
                assert_ne!(row.binding(), current_parent);
                assert_ne!(row.binding(), current_leaf);
                if row.binding() == reader_binding {
                    selected_old = true;
                    assert!(row.imports().iter().any(|import| {
                        matches!(import, SelectedNativeImport::Source { binding, .. }
                            if *binding == old_binding)
                    }));
                }
                if row.binding() == old_binding {
                    selected_old_child = true;
                    assert!(row.imports().iter().any(|import| {
                        matches!(import, SelectedNativeImport::Source { binding, .. }
                            if *binding == old_impl_binding)
                    }));
                }
                if row.binding() == old_impl_binding {
                    selected_old_implementation = true;
                }
            }
        }
        assert!(
            selected_old,
            "the actual World stage must select the original parent"
        );
        assert!(
            selected_old_child && selected_old_implementation,
            "the actual World stage must retain both exact historical dependency rows"
        );
    };
    let prior = resident.public_visibility_snapshot_in(public).unwrap();
    let before = resident
        .state
        .lib()
        .current_exact_context_in(public)
        .unwrap();
    let refused = source_action(&mut resident, |resident, _| {
        resident.stage_published_source_originals_in(public, selected.clone())
    });
    assert!(
        matches!(refused, Err(ResidentError::Session(crate::session::SessionError::Compile(
        tidepool_toolchain::CompileError::ArtifactInventory(error)
    ))) if matches!(error.failure, tidepool_toolchain::artifact_inventory::ArtifactInventoryFailure::OwnerConflict { ref owner }
        if owner.unit == "main" && owner.module == "HistoricalOriginalG"))
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        prior
    );
    assert_eq!(
        resident
            .state
            .lib()
            .current_exact_context_in(public)
            .unwrap()
            .semantic_sha256(),
        before.semantic_sha256()
    );
    drop(before);
    let cold_owner =
        capture_for_recovery(&mut resident, "root/historical-original/history-capture");
    let historical = execute_historical_cell(
        &mut resident,
        &recipe,
        &publication,
        include_str!("../fixtures/historical-original-world-observe.hs"),
        Some(("historicalResult", 41)),
        &observe_original_history,
    )
    .unwrap();
    assert_accepted_join(&historical);
    drop(historical);

    let current_scope = resident.mint_notebook_scope_with_lease(None).unwrap();
    resident.public_source = current_scope.clone();
    resident.set_run_context(resident.public_context()).unwrap();
    let current_public = current_scope.scope();
    let current_owner = public_owner("root/historical-original/current");
    assert!(matches!(
        resident
            .initialize_durable_public_scope(current_owner.clone(), current_public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let staged = source_action(&mut resident, |resident, _| {
        resident.stage_published_source_originals_in(current_public, selected)
    })
    .expect("the same selection enters an independent current World");
    let world = crate::session::world_cell_test_support::prepare_source_world_for(
        &mut resident.resident,
        &current_recipe,
        &current_scope,
        staged,
    );
    assert!(matches!(
        resident
            .commit_published_source_world(world, &PublicationDecision::new())
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let cold_current =
        capture_for_recovery(&mut resident, "root/historical-original/current-capture");
    execute_current_branches(
        &mut resident,
        &current_recipe,
        &current_owner,
        [current_parent, current_leaf],
    );
    drop(current_scope);
    drop(current_recipe);
    drop(recipe);

    let evidence = diagnostic_root.join("historical-original-producer-evidence");
    std::fs::create_dir(&evidence).unwrap();
    let mut disposable_outputs = Vec::new();
    let mut saw_finite_output = false;
    for output in transaction_directories().difference(&before_outputs) {
        let transaction_path = output.join("transaction.json");
        let transaction = match std::fs::read(&transaction_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("cannot inspect completed compiler transaction: {error}"),
        };
        let record: serde_json::Value = serde_json::from_slice(&transaction).unwrap();
        match record["phase"].as_str() {
            Some("compiler_completed") => {
                assert_eq!(record["compiler_process_success"], true);
                if output.join("turn.cbor").try_exists().unwrap() {
                    assert!(output.join("certified-products.cbor").try_exists().unwrap());
                    saw_finite_output = true;
                }
            }
            Some("prepared") => {
                assert_eq!(record["submission"], "not_attempted");
                assert!(record["compiler_process_success"].is_null());
            }
            phase => panic!("unexpected compiler transaction phase {phase:?}"),
        }
        assert_eq!(
            PathBuf::from(record["original_directory"].as_str().unwrap()),
            *output
        );
        let retained = evidence.join(output.file_name().unwrap());
        std::fs::create_dir(&retained).unwrap();
        std::fs::write(retained.join("transaction.json"), transaction).unwrap();
        for filename in [
            "consumed-sources.json",
            "compiler-request.bin",
            "compiler-cwd.bin",
            "compiler.stderr",
        ] {
            let source = output.join(filename);
            if source.try_exists().unwrap() {
                std::fs::copy(&source, retained.join(filename)).unwrap();
            }
        }
        let consumed = output.join("consumed-sources");
        if consumed.try_exists().unwrap() {
            let destination = retained.join("consumed-sources");
            std::fs::create_dir(&destination).unwrap();
            for source in std::fs::read_dir(consumed).unwrap() {
                let source = source.unwrap();
                assert!(source.file_type().unwrap().is_file());
                std::fs::copy(source.path(), destination.join(source.file_name())).unwrap();
            }
        }
        disposable_outputs.push(output.clone());
    }
    assert!(
        saw_finite_output,
        "the absence control must remove the actual finite producer’s certified turn"
    );
    std::fs::write(
        evidence.join("removed-output-inventory.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "original_directories": &disposable_outputs,
            "retained_run": root.path(),
            "reader_binding": reader_binding,
            "old_g_binding": old_binding,
            "old_h_binding": old_impl_binding,
        }))
        .unwrap(),
    )
    .unwrap();

    drop(current_products);
    drop(current);
    drop(old_product);
    drop(old_reader_product);
    drop(resident);
    drop(images);
    drop(publication);
    drop(recovery);

    for output in &disposable_outputs {
        if output.try_exists().unwrap() {
            std::fs::remove_dir_all(output).unwrap();
        }
        assert!(!output.try_exists().unwrap());
    }
    assert!(root.path().join("artifacts").is_dir());
    eprintln!(
        "historical-original cold run={} removed_outputs={} retained_diagnostics={}",
        root.path().display(),
        disposable_outputs.len(),
        evidence.display(),
    );

    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::reopen(
        crate::session::recovery_test_fixture::run_owner(root.path()),
    );
    let mut lib = SessionLib::open(
        SessionId(1019),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.recover_public_scope(&cold_owner).unwrap();
    let public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut runtime =
        RuntimeTestSession::from_persistent_for_test(frunk::HNil, EmptyOutput, persistent);
    runtime
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let mut resident = TestSession {
        resident: runtime,
        public_source,
    };
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        include,
    );
    resident.bootstrap_world(&recipe);
    let recovered_join = execute_historical_cell(
        &mut resident,
        &recipe,
        &cold_owner,
        include_str!("../fixtures/historical-original-world-observe.hs"),
        Some(("historicalResult", 41)),
        &observe_original_history,
    )
    .expect("the explicit successor declaration republishes the recovered reader");
    assert_accepted_join(&recovered_join);
    drop(recovered_join);
    let current_public = resident.state.recover_public_scope(&cold_current).unwrap();
    resident.public_source = resident
        .state
        .adopt_initial_notebook_scope(current_public)
        .unwrap();
    resident.set_run_context(resident.public_context()).unwrap();
    let recipe = InputRecipe::capture(current_preamble, effects.row().to_owned(), current_include);
    resident.bootstrap_world(&recipe);
    execute_current_branches(
        &mut resident,
        &recipe,
        &cold_current,
        [current_parent, current_leaf],
    );
}

fn public_owner(path: &str) -> RecoveryPublicOwner {
    RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse(path).unwrap(), 1).unwrap()
}

fn capture_for_recovery(resident: &mut TestSession, path: &str) -> RecoveryPublicOwner {
    let owner = public_owner(path);
    let public = resident.public_scope();
    let captured = resident.mint_detached_scope(public).unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), captured)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    owner
}

fn compile_current_original(recipe: &InputRecipe, directory: &std::path::Path) -> CompiledTurn {
    std::fs::create_dir(directory).unwrap();
    let templates = [turn::TurnTemplate {
        kind: crate::session::TemplateSelector::Expr,
        source: crate::session::assemble_expression_module(
            &recipe.preamble,
            "__result",
            &recipe.row,
            "{{TURN}}",
            crate::session::ExpressionLift::Effectful,
        ),
    }];
    let include = recipe
        .include
        .iter()
        .map(PathBuf::as_path)
        .collect::<Vec<_>>();
    compiled(
        tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: include_str!("../fixtures/historical-original-probe.hs"),
                    templates: &templates,
                    include: &include,
                    session_root: directory,
                    inject_modules: &[],
                    gen: 1,
                    verdict: None,
                    retained_imports: &[],
                },
                settlement,
            )
        })
        .expect("compile the current source through its finite publication issuer"),
    )
}

fn execute_current_branches(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    publication: &RecoveryPublicOwner,
    issued: [tidepool_toolchain::artifact_inventory::NativeGroupBinding; 2],
) {
    let branches = [
        ("g", "h", "currentResult", 99),
        ("alternate", "alternateLeaf", "alternateResult", 74),
    ];
    for (index, (entry, implementation, result, expected)) in branches.into_iter().enumerate() {
        let (other_entry, other_implementation, _, _) = branches[1 - index];
        execute_historical_cell(
            resident,
            recipe,
            publication,
            &format!("{result} <- pure HistoricalOriginalG.{entry}"),
            Some((result, expected)),
            |program| {
                let [item] = program.items() else {
                    panic!("each current consumer is one checked bind");
                };
                let products = item.native_products().unwrap();
                let selected = products.native_source_products().unwrap();
                let named = |module: &str, occurrence: &str| {
                    selected.groups().find(|row| {
                        row.group().group().binders().iter().any(|name| {
                            name.unit == "main"
                                && name.module == module
                                && name.occurrence == occurrence
                        })
                    })
                };
                let direct = named("HistoricalOriginalG", entry).expect("selected current entry");
                let leaf = named("HistoricalOriginalH", implementation)
                    .expect("selected current implementation");
                let observed = [direct.binding(), leaf.binding()];
                assert_eq!(
                    observed.map(|group| group.binding),
                    issued.map(|group| group.binding),
                    "the consumer must retain the current finite producer's group issuers"
                );
                if index == 0 {
                    assert_eq!(
                        observed, issued,
                        "the finite producer selected these exact groups"
                    );
                }
                assert!(direct.imports().iter().any(|import| matches!(import, SelectedNativeImport::Source { binding, .. } if *binding == leaf.binding())));
                assert!(named("HistoricalOriginalG", other_entry).is_none());
                assert!(named("HistoricalOriginalH", other_implementation).is_none());
            },
        );
    }
}

fn execute_historical_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    owner: &RecoveryPublicOwner,
    source: &str,
    expected_result: Option<(&str, i64)>,
    observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
) -> Option<Arc<AcceptedJoin>> {
    let public_context = resident.public_context();
    let execution = begin_fixture_execution(resident);
    let private = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..public_context
        })
        .unwrap();
    let checked = check_fixture_cell(resident, recipe, source, execution.clone(), 0);
    observe(checked.prefix.cell_program());
    let mut expected_result_seen = false;
    for index in 0..checked.checked.items.len() {
        let item = checked.checked.checked_item(index).unwrap();
        if item.kind() == CheckedItemKind::Declaration {
            source_action(resident, |resident, _| {
                let reservation = resident
                    .admit_checked_item(checked.prefix.clone(), item)
                    .unwrap();
                resident.adopt_checked_declaration(reservation).unwrap();
            });
        } else {
            let (bound, compiled, reservation) = checked.compile_binding(resident, index);
            let outcome = source_action(resident, |resident, settlement| {
                if item.kind() == CheckedItemKind::Bind {
                    match bound.as_slice() {
                        [] => resident.run_with_sites(
                            "historical-original",
                            compiled.code(),
                            settlement,
                        ),
                        [binder] => resident.run_bind_with_sites(
                            &binder.name,
                            compiled.code(),
                            binder,
                            reservation.value_generation().unwrap(),
                            settlement,
                        ),
                        _ => resident.run_projected_bind_with_sites(
                            "historical-original",
                            compiled.code(),
                            &bound,
                            reservation.value_generation().unwrap(),
                            settlement,
                        ),
                    }
                } else {
                    assert_eq!(bound.len(), 1);
                    resident.run_with_sites("expression_discard", compiled.code(), settlement)
                }
            })
            .unwrap();
            assert!(
                matches!(outcome, ResidentOutcome::Completed { .. }),
                "historical cell completes: {outcome:?}"
            );
            if let Some((name, expected)) = expected_result {
                if item.binders() == [name] {
                    assert_eq!(bound.len(), 1);
                    assert_eq!(
                        bound[0].name, name,
                        "the exact checked result binder executes"
                    );
                    let ResidentOutcome::Completed { result, .. } = outcome else {
                        unreachable!()
                    };
                    assert_eq!(result.to_json(), serde_json::json!(expected));
                    expected_result_seen = true;
                }
            }
        }
    }
    assert!(
        expected_result.is_none() || expected_result_seen,
        "the authored result binding produces the expected historical value"
    );
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let accepted_join = source_action(resident, |resident, settlement| {
        let publication = resident
            .restage_execution_publication(owner.clone(), intent)
            .unwrap();
        let (ticket, accepted_join) = match publication {
            ExecutionPublication::Bindings(base) => (base.stage().unwrap(), None),
            ExecutionPublication::Declarations(base) => {
                let CertifiedDeclarationPublication::Accepted(accepted) =
                    base.certify(settlement).unwrap()
                else {
                    panic!("historical declaration publication must be accepted")
                };
                let accepted_join = Arc::clone(accepted.accepted_join_for_test());
                (accepted.stage().unwrap(), Some(accepted_join))
            }
        };
        assert!(matches!(
            resident
                .attempt_public_manifest(ticket, &PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        accepted_join
    });
    resident.set_run_context(public_context).unwrap();
    drop(checked);
    drop(execution);
    resident.retire_scope(private);
    accepted_join
}
