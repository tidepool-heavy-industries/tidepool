//! Finite source publication and later cells use the actual B source owner.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use tidepool_codegen::prepared_program::{NativeInstanceLease, SourceInstanceDomain};
use tidepool_repr::execution_schema::{Group, HeapRhs, UpdatePolicy, ValueId};
use tidepool_repr::native_code::{NativeCodeBody, NativeCodeId, NativeCodeImport};
use tidepool_toolchain::linked_native::{LinkedNativeTarget, LinkedNativeTargetImport};

type CafKey = (NativeCodeId, ValueId);

#[derive(Debug)]
struct HeldPackageCaf {
    domain: SourceInstanceDomain,
    lease: NativeInstanceLease,
    pointer: usize,
    evaluated: bool,
}

fn selected_package_roots(
    resident: &TestSession,
    scope: ScopeId,
) -> (
    SourceInstanceDomain,
    BTreeMap<NativeCodeId, NativeInstanceLease>,
) {
    let selection = resident
        .state
        .bindings()
        .native_domain_selection_in(resident.state.scope_tree(), scope)
        .expect("the actual source owner issues its selected native domain");
    let domain = selection.current();
    let mut roots = BTreeMap::<NativeCodeId, NativeInstanceLease>::new();
    for (key, lease) in selection
        .roots()
        .iter()
        .filter(|(key, _)| key.domain == domain)
    {
        if !matches!(lease, NativeInstanceLease::Package(_)) {
            continue;
        }
        if let Some(previous) = roots.get(&key.binding) {
            assert_eq!(
                previous.instance(),
                lease.instance(),
                "one selected binding in this actual domain has one physical instance"
            );
        } else {
            roots.insert(key.binding, lease.clone());
        }
    }
    (domain, roots)
}

fn observed_package_cafs(
    resident: &mut TestSession,
    scope: ScopeId,
    phase: &str,
) -> BTreeMap<CafKey, HeldPackageCaf> {
    eprintln!("PACKAGE_INSTANCE_PHASE {phase}");
    let (domain, roots) = selected_package_roots(resident, scope);
    let mut observations = BTreeMap::<CafKey, HeldPackageCaf>::new();
    for lease in roots.into_values() {
        let NativeInstanceLease::Package(package) = &lease else {
            continue;
        };
        let values = package
            .image()
            .group()
            .definitions()
            .bindings()
            .iter()
            .flat_map(|group| match group {
                Group::NonRecursive(top) => std::slice::from_ref(top),
                Group::Recursive(tops) => tops.as_slice(),
            })
            .filter(|top| {
                matches!(
                    top.binding.rhs,
                    HeapRhs::Thunk {
                        update: UpdatePolicy::Memoize,
                        ..
                    }
                )
            })
            .map(|top| top.binding.id)
            .collect::<Vec<_>>();
        for value in values {
            let key = (lease.binding_key(), value);
            if let Some(previous) = observations.get(&key) {
                assert_eq!(previous.lease.instance(), lease.instance(),
                    "this actual scope must not conflate two physical instances for one package binding");
                continue;
            }
            let observed = crate::session::prepared::tests::observe_package_instance(
                resident
                    .state
                    .require_prepared()
                    .expect("one actual physical engine"),
                &lease,
                value,
            )
            .expect("the actual package image/program/value/root pairing remains live");
            observations.insert(
                key,
                HeldPackageCaf {
                    domain,
                    lease: lease.clone(),
                    pointer: observed.pointer,
                    evaluated: observed.evaluated,
                },
            );
        }
    }
    observations
}

fn assert_same_package_instance(previous: &HeldPackageCaf, current: &HeldPackageCaf) {
    assert_eq!(previous.domain, current.domain);
    assert_eq!(previous.lease.binding_key(), current.lease.binding_key());
    assert_eq!(
        previous.lease.instance(),
        current.lease.instance(),
        "repeated actual-domain demand must preserve mutable package state"
    );
    let (NativeInstanceLease::Package(a), NativeInstanceLease::Package(b)) =
        (&previous.lease, &current.lease)
    else {
        unreachable!()
    };
    assert!(
        Arc::ptr_eq(a.image().image(), b.image().image()),
        "the actual root retains its same immutable package code"
    );
}

fn assert_unchanged_public_caf<'a>(
    current: &'a BTreeMap<CafKey, HeldPackageCaf>,
    key: CafKey,
    previous: &HeldPackageCaf,
) -> &'a HeldPackageCaf {
    let NativeInstanceLease::Package(expected) = &previous.lease else {
        unreachable!()
    };
    // This fixture never changes the package selection. An old held root must
    // not conceal an additional installation of that same immutable image.
    let matching = current
        .iter()
        .filter(|((_, value), actual)| {
            let NativeInstanceLease::Package(actual) = &actual.lease else {
                return false;
            };
            *value == key.1 && Arc::ptr_eq(expected.image().image(), actual.image().image())
        })
        .collect::<Vec<_>>();
    let [(actual_key, actual)] = matching.as_slice() else {
        panic!("unchanged public B must select one physical CAF for this image: {matching:?}");
    };
    assert_eq!(
        **actual_key, key,
        "the SAME issued package binding must survive each B item"
    );
    assert_same_package_instance(previous, actual);
    *actual
}

#[test]
#[ignore = "requires the rooted runtime_package_source_history_test resources"]
fn finite_source_original_feeds_public_world_cells_after_prior_cutoff() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let root = tempfile::tempdir().unwrap();
    let authored = root.path().join("authored");
    std::fs::create_dir(&authored).unwrap();
    std::fs::write(
        authored.join("PackageCafIsolation.hs"),
        include_str!("../../../tests/fixtures/PackageCafIsolation.hs"),
    )
    .unwrap();
    let mut includes = effects.include_paths().to_vec();
    includes.push(authored);
    let recipe = InputRecipe::capture(
        insert_preamble_imports(
            effects.preamble(),
            "qualified PackageCafIsolation as PackageProbe",
        ),
        effects.row().into(),
        includes,
    );
    let library = SessionLib::open(
        SessionId(1797),
        root.path().join("session"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    let initial_context = resident.public_context();
    resident
        .set_actor_execution(
            initial_context,
            EffectRunPolicy::SuspendAll,
            LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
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
    let finite_root = root.path().join("finite");
    std::fs::create_dir(&finite_root).unwrap();
    assert_ne!(
        std::env::var("TIDEPOOL_TEST_COMPILER_DIAGNOSTICS").as_deref(),
        Ok("off"),
        "the actual producer-removal control requires compiler diagnostic capture"
    );
    let artifact_root = PathBuf::from(
        std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
            .expect("the rooted case owns its compiler diagnostic output"),
    );
    let transaction_root = artifact_root.join("compiler-transactions");
    let compiler_directories = || -> BTreeSet<PathBuf> {
        match std::fs::read_dir(&transaction_root) {
            Ok(entries) => entries
                .map(|entry| {
                    let entry = entry.unwrap();
                    assert!(entry.file_type().unwrap().is_dir());
                    entry.path()
                })
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => panic!("observe this case's actual compiler outputs: {error}"),
        }
    };
    let before_finite = compiler_directories();
    let entry = tidepool_testing::with_settlement(|settlement| {
        run_turn(
            TurnRequest {
                exact_context: None,
                session_id: None,
                turn_text: "pure (if PackageProbe.packageProbe 0 > 0 then (42 :: Int) else 0)",
                templates: &templates,
                include: &include,
                session_root: &finite_root,
                inject_modules: &[],
                gen: 1,
                verdict: None,
                retained_imports: &[],
            },
            settlement,
        )
    })
    .expect("compile the real finite native source through the paired output owner");
    let produced = compiler_directories()
        .difference(&before_finite)
        .filter(|directory| directory.join("turn.cbor").try_exists().unwrap())
        .cloned()
        .collect::<Vec<_>>();
    let [producer_output] = produced.as_slice() else {
        panic!("one actual finite turn producer output, observed {produced:?}");
    };
    let producer_output = producer_output.clone();
    let producer_record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(producer_output.join("transaction.json")).unwrap())
            .unwrap();
    assert_eq!(producer_record["phase"], "compiler_completed");
    assert_eq!(producer_record["compiler_process_success"], true);
    assert_eq!(
        producer_record["original_directory"].as_str(),
        producer_output.to_str()
    );
    assert_ne!(producer_output, finite_root);
    let prepared = crate::session::PreparedSourceEntry::prepare(
        Arc::new(compiled(entry)),
        Arc::new(tidepool_codegen::prepared_program::ImageRegistry::new()),
    )
    .expect("close the actual finite source entry without ambient bindings");
    let selected = prepared
        .published_source_original_selection(
            prepared
                .ordinary_original_compile_input()
                .original_input_identity(),
            &tidepool_toolchain::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: "PackageCafIsolation".into(),
            },
        )
        .expect("the SAME prepared output issues its source-original selection");

    let source_a = resident.public_source.clone();
    let unpublished_b = resident.mint_unpublished_notebook_scope(None).unwrap();
    let source_b = unpublished_b.lease().clone();
    assert_ne!(source_a.scope(), source_b.scope());
    let capsule_a = prepare_package_source(&mut resident, &prepared, &source_a);
    let capsule_b = prepare_package_source(&mut resident, &prepared, &source_b);
    let installation_a = capsule_a.installation_scope().clone();
    let installation_b = capsule_b.installation_scope().clone();
    assert_ne!(installation_a.scope(), installation_b.scope());
    // Read both roots before execution can collect or update either closure.
    let initial_a = observed_package_cafs(&mut resident, installation_a.scope(), "initial_a");
    let initial_b = observed_package_cafs(&mut resident, installation_b.scope(), "initial_b");
    assert!(
        !initial_a.is_empty(),
        "the real selected package groups must contain a memoizing CAF"
    );
    assert_eq!(
        initial_a.keys().collect::<Vec<_>>(),
        initial_b.keys().collect::<Vec<_>>()
    );
    for (key, a) in &initial_a {
        let b = &initial_b[key];
        assert_ne!(a.domain, b.domain);
        assert_ne!(a.lease.instance(), b.lease.instance());
        assert_ne!(
            a.pointer, b.pointer,
            "fresh A/B CAFs must be distinct heap objects: {key:?}"
        );
        let (NativeInstanceLease::Package(a), NativeInstanceLease::Package(b)) =
            (&a.lease, &b.lease)
        else {
            unreachable!()
        };
        assert!(
            Arc::ptr_eq(a.image().image(), b.image().image()),
            "fresh installation shares immutable package code only"
        );
    }
    run_package_source(&mut resident, capsule_a, &source_a);
    let forced_a = observed_package_cafs(&mut resident, installation_a.scope(), "forced_a");
    let untouched_b = observed_package_cafs(&mut resident, installation_b.scope(), "untouched_b");
    let forced_key = initial_a.iter().find_map(|(key, initial)| {
        (!initial.evaluated && !initial_b[key].evaluated && forced_a[key].evaluated
            && !untouched_b[key].evaluated).then_some(*key)
    }).unwrap_or_else(|| panic!(
        "real A execution must force a selected CAF while B stays unforced: A={initial_a:?} after={forced_a:?} B={untouched_b:?}"
    ));
    assert_same_package_instance(&initial_a[&forced_key], &forced_a[&forced_key]);
    assert_same_package_instance(&initial_b[&forced_key], &untouched_b[&forced_key]);
    run_package_source(&mut resident, capsule_b, &source_b);
    let forced_b = observed_package_cafs(&mut resident, installation_b.scope(), "forced_b");
    assert_same_package_instance(&initial_b[&forced_key], &forced_b[&forced_key]);
    assert!(
        forced_b[&forced_key].evaluated,
        "B forces its own actual CAF"
    );

    let captured_a = resident
        .retain_lexical_scope(installation_a.scope())
        .unwrap();
    assert!(
        !resident
            .state
            .bindings()
            .native_domain_selection_in(resident.state.scope_tree(), captured_a.scope())
            .unwrap()
            .roots()
            .is_empty(),
        "the capture holds A's actual installed native instances"
    );

    // Public B is its actual issued lease, not installer I_B or a named substitute.
    resident.public_source = source_b.clone();
    resident.set_run_context(resident.public_context()).unwrap();
    let public_b = source_b.scope();
    let staged = source_action(&mut resident, |resident, _| {
        resident.stage_published_source_originals_in(public_b, selected)
    })
    .unwrap();
    let completed = crate::session::world_cell_test_support::prepare_source_world_for(
        &mut resident.resident,
        &recipe,
        &source_b,
        staged,
    );
    assert!(matches!(
        resident
            .commit_published_source_world(completed, &crate::session::PublicationDecision::new())
            .unwrap(),
        PublicManifestCommit::Ephemeral
    ));
    resident.bootstrap_world_in(&recipe, &source_b);
    let first_selection = public_package_cell(
        &mut resident,
        &recipe,
        "packageFirst",
        "if PackageProbe.packageProbe 0 > 0 then (42 :: Int) else 0",
        42,
    );
    let public_first = observed_package_cafs(&mut resident, public_b, "public_first");
    let first_caf = public_first.get(&forced_key).unwrap_or_else(|| {
        let NativeInstanceLease::Package(expected) = &forced_b[&forced_key].lease else {
            unreachable!()
        };
        let domains = resident.state.bindings().native_domain_selection_in(
            resident.state.scope_tree(), public_b,
        ).unwrap();
        let observed = domains.roots().iter().filter_map(|(key, lease)| {
            let NativeInstanceLease::Package(package) = lease else { return None; };
            Some((key, lease.instance(), package.image().group() == expected.image().group(),
                Arc::ptr_eq(package.image().image(), expected.image().image()),
                package.image().group().owner(), package.image().group().binders()))
        }).collect::<Vec<_>>();
        let edges = |selection: &LinkedNativeTarget| {
            selection.acquired().filter_map(|acquired| {
                let NativeCodeBody::Package(body) = acquired.code().body() else { return None; };
                (body == expected.image().group()).then(|| (
                    acquired.code().id(), acquired.code().imports().filter_map(|import| match import {
                        NativeCodeImport::Code { code, value } => Some((code.id(), value)),
                        NativeCodeImport::Retained(_) => None,
                    }).collect::<Vec<_>>(),
                ))
            }).collect::<Vec<_>>()
        };
        let original = prepared.compiled().certification.as_ref().unwrap()
            .linked_target.as_ref().unwrap();
        panic!("the first B cell demands the SAME issued package CAF binding; expected={forced_key:?} expected_owner={:?} expected_binders={:?} current_domain={:?} original_edges={:?} first_edges={:?} all_observed=(key,instance,same_code,same_image,owner,binders){observed:?}",
            expected.image().group().owner(), expected.image().group().binders(), domains.current(),
            edges(original), edges(&first_selection));
    });
    assert!(first_caf.evaluated);
    assert_ne!(first_caf.domain, forced_b[&forced_key].domain);
    assert_ne!(
        first_caf.lease.instance(),
        forced_b[&forced_key].lease.instance(),
        "public B and private installer I_B are separate physical domains"
    );
    let primary_roles_before_second = resident
        .state
        .lib()
        .current_exact_context_in(public_b)
        .unwrap()
        .compiler_input_roles();
    public_package_cell(
        &mut resident,
        &recipe,
        "packageSecond",
        "P.fst packageFirst + if PackageProbe.packageProbe 1 > 0 && PackageProbe.packageSibling '\\NUL' > 0 then 1 else 0",
        43,
    );
    assert_eq!(
        resident.state.lib().current_exact_context_in(public_b).unwrap().compiler_input_roles(),
        primary_roles_before_second,
        "checked visible value TYPE inputs remain local to the stage; publication does not promote primary compiler roles",
    );
    let callable = public_package_function(
        &mut resident,
        &recipe,
        "packageFunction",
        "\\n -> P.fst packageSecond + n",
    );
    let callable_selection = public_package_cell(
        &mut resident,
        &recipe,
        "packageFunctionUse",
        "packageFunction 2",
        45,
    );
    assert!(
        callable_selection
            .imports()
            .iter()
            .any(|import| matches!(import,
        LinkedNativeTargetImport::RetainedCapture(requirement)
            if requirement.requirement().identity() == &callable)),
        "the common installer must consume an actual retained callable, not recompile its body"
    );
    let public_second = observed_package_cafs(&mut resident, public_b, "public_second");
    assert!(assert_unchanged_public_caf(&public_second, forced_key, first_caf).evaluated);
    let (_, before_expression) = selected_package_roots(&resident, public_b);
    public_package_expression(&mut resident, &recipe);
    let (late_domain, late_roots) = selected_package_roots(&resident, public_b);
    let newly_selected = late_roots
        .keys()
        .filter(|key| !before_expression.contains_key(*key))
        .copied()
        .collect::<Vec<_>>();
    assert!(!newly_selected.is_empty(),
        "the zero-name expression must genuinely select new package bindings: before={before_expression:?}, after={late_roots:?}");
    let after_expression = observed_package_cafs(&mut resident, public_b, "after_expression");
    assert!(assert_unchanged_public_caf(&after_expression, forced_key, first_caf).evaluated);
    public_package_expression_pair(&mut resident, &recipe);

    // The finite run has already sealed its acquired immutable products. Remove
    // its actual disposable compiler output, independently of the session root.
    assert!(producer_output.join("turn.cbor").try_exists().unwrap());
    let retained_diagnostics = artifact_root.join("finite-producer-diagnostics");
    std::fs::create_dir(&retained_diagnostics).unwrap();
    let retained_record = retained_diagnostics.join("transaction.json");
    assert!(!producer_record["files"].as_array().unwrap().is_empty());
    std::fs::write(
        &retained_record,
        serde_json::to_vec_pretty(&producer_record).unwrap(),
    )
    .unwrap();
    for name in [
        "compiler-request.bin",
        "compiler-cwd.bin",
        "compiler.stderr",
        "consumed-sources.json",
    ] {
        let source = producer_output.join(name);
        if source.try_exists().unwrap() {
            std::fs::copy(source, retained_diagnostics.join(name)).unwrap();
        }
    }
    let consumed_sources = producer_output.join("consumed-sources");
    if consumed_sources.try_exists().unwrap() {
        let retained_sources = retained_diagnostics.join("consumed-sources");
        std::fs::create_dir(&retained_sources).unwrap();
        for entry in std::fs::read_dir(consumed_sources).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file());
            std::fs::copy(entry.path(), retained_sources.join(entry.file_name())).unwrap();
        }
    }
    std::fs::remove_dir_all(&producer_output).unwrap();
    assert!(!producer_output.try_exists().unwrap());
    std::fs::write(
        artifact_root.join("finite-producer-removal.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1,
            "removed_output": producer_output,
            "completed_producer_record": retained_record,
            "output_absent": true,
        }))
        .unwrap(),
    )
    .unwrap();

    // This ordinary closure binding retains an earlier B value and its exact
    // package dependency. Request capture/mount is a separate companion gate.
    public_package_binding(
        &mut resident,
        &recipe,
        "packageCallback",
        "packageCallback <- do\n  let captured = P.fst packageSecond\n  pure (\\(n :: Int) -> captured + if PackageProbe.packageProbe n > 0 then 1 else 0)",
        None,
    );

    // The optional warm association owns no replacement for the cold Tip
    // context. Rebuild through that actual context before demanding code again.
    let context = resident
        .state
        .lib()
        .current_exact_context_in(public_b)
        .expect("successful B items retain their completion-bearing context");
    let association = resident
        .state
        .lib_mut()
        .tips
        .get_mut(&public_b)
        .unwrap()
        .inspection_world
        .take()
        .expect("the last successful item installed its actual successor");
    drop(association);
    assert!(Arc::ptr_eq(
        &context,
        &resident
            .state
            .lib()
            .current_exact_context_in(public_b)
            .unwrap()
    ));
    resident.bootstrap_world_in(&recipe, &source_b);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: captured_a.scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let cutoff = source_a.source_admission().fence_if_idle().unwrap();
    assert!(cutoff
        .retire(
            crate::session::NotebookGenerationId::INITIAL
                .next()
                .unwrap()
        )
        .is_ok());
    assert!(matches!(
        source_a.admit_source(),
        Err(crate::session::SourceAdmissionError::Closed { .. })
    ));
    let before_refusal = resident.residency();
    let before_compile =
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
    let refused = source_action(&mut resident, |resident, settlement| {
        resident.run_with_sites("capturedAFenced", prepared.compiled().code(), settlement)
    });
    assert!(
        matches!(refused,
        Err(ResidentError::Session(SessionError::SourceAdmission(crate::session::SourceAdmissionError::Closed { scope, .. })))
            if scope == source_a.scope()),
        "an actual captured A environment cannot initiate native installation after A's cutoff"
    );
    assert_eq!(
        resident.residency(),
        before_refusal,
        "source refusal preserves all existing native instances"
    );
    assert_eq!(
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations(),
        before_compile,
        "the source admission gate precedes native image preparation"
    );
    resident.set_run_context(resident.public_context()).unwrap();
    public_package_cell(
        &mut resident,
        &recipe,
        "packageAfterCutoff",
        "packageCallback 2 + if PackageProbe.packageLater 37 == 23 then 0 else 1000",
        44,
    );
    let callback_selection = public_package_cell(
        &mut resident,
        &recipe,
        "packageCallbackAfterCutoff",
        "P.sum (P.map packageFunction [0,1])",
        87,
    );
    assert!(
        callback_selection
            .imports()
            .iter()
            .any(|import| matches!(import,
        LinkedNativeTargetImport::RetainedCapture(requirement)
            if requirement.requirement().identity() == &callable)),
        "a package callback keeps the SAME actual retained callable after independent A retires"
    );
    let (restored_domain, restored_roots) = selected_package_roots(&resident, public_b);
    assert_eq!(restored_domain, late_domain);
    for key in &newly_selected {
        let restored = restored_roots.get(key).expect(
            "cold rebootstrap and new B use retain the expression's actual package binding",
        );
        assert_eq!(
            restored.instance(),
            late_roots[key].instance(),
            "the later B cell reuses its own already-installed package instance"
        );
    }
    let public_after_cutoff = observed_package_cafs(&mut resident, public_b, "public_after_cutoff");
    assert!(assert_unchanged_public_caf(&public_after_cutoff, forced_key, first_caf).evaluated);
    eprintln!(
        "PACKAGE_CAF_HISTORY {:?} I_A={:?} I_B={:?} public_B={:?}",
        forced_key,
        forced_a[&forced_key].lease.instance(),
        forced_b[&forced_key].lease.instance(),
        public_after_cutoff[&forced_key].lease.instance()
    );
    drop(captured_a);
    drop(resident);
    drop(installation_b);
    drop(installation_a);
    drop(unpublished_b);
    drop(source_a);
}

fn public_package_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    name: &str,
    expression: &str,
    expected: i64,
) -> Arc<LinkedNativeTarget> {
    let source = format!("{name} <- pure (({expression}), T.pack (P.show ({expression})))");
    public_package_binding(resident, recipe, name, &source, Some(expected))
}

fn public_package_binding(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    name: &str,
    source: &str,
    expected: Option<i64>,
) -> Arc<LinkedNativeTarget> {
    let public = resident.public_context();
    let execution = begin_fixture_execution(resident);
    let private = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..public
        })
        .unwrap();
    let (bound, compiled, reservation) =
        compile_checked_binding(resident, recipe, source, execution.clone());
    let selection = compiled
        .certification
        .as_ref()
        .unwrap()
        .linked_target
        .as_ref()
        .unwrap()
        .clone();
    let [binder] = bound.as_slice() else {
        panic!("one actual package-using public binder")
    };
    let completed = source_action(resident, |resident, settlement| {
        resident.run_bind_with_sites(
            name,
            compiled.code(),
            binder,
            reservation.generation(),
            settlement,
        )
    })
    .unwrap();
    let ResidentOutcome::Completed { result, .. } = completed else {
        panic!("the checked public-B package cell must execute")
    };
    assert_eq!(binder.name, name);
    if let Some(expected) = expected {
        assert_eq!(
            result.to_json(),
            serde_json::json!([expected, expected.to_string()])
        );
    }
    publish_checked_fixture(resident, &execution, 1);
    resident.set_run_context(public).unwrap();
    drop(compiled);
    drop(reservation);
    drop(execution);
    resident.retire_scope(private);
    selection
}

fn public_package_function(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    name: &str,
    expression: &str,
) -> tidepool_repr::execution_schema::SymbolIdentity {
    let public = resident.public_context();
    let execution = begin_fixture_execution(resident);
    let private = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..public
        })
        .unwrap();
    let source = format!("{name} <- pure ({expression})");
    let (bound, compiled, reservation) =
        compile_checked_binding(resident, recipe, &source, execution.clone());
    let [binder] = bound.as_slice() else {
        panic!("one real callable binding");
    };
    let completed = source_action(resident, |resident, settlement| {
        resident.run_bind_with_sites(
            name,
            compiled.code(),
            binder,
            reservation.generation(),
            settlement,
        )
    })
    .unwrap();
    assert!(
        matches!(completed, ResidentOutcome::Completed { .. }),
        "the actual callable must complete before publication"
    );
    let identity = resident
        .state
        .bindings()
        .get(tidepool_repr::SessionVarId::from_extract(binder.var_id))
        .expect("native completion owns its actual BindingEntry")
        .value
        .identity
        .clone();
    publish_checked_fixture(resident, &execution, 1);
    resident.set_run_context(public).unwrap();
    drop(compiled);
    drop(reservation);
    drop(execution);
    resident.retire_scope(private);
    identity
}

fn public_package_expression(resident: &mut TestSession, recipe: &InputRecipe) {
    public_package_expression_cell(
        resident,
        recipe,
        "if PackageProbe.packageLater 37 == 23 then (42 :: Int) else 0",
        &[tidepool_toolchain::checked_cell::CheckedExpressionLift::Pure],
    );
}

fn public_package_expression_pair(resident: &mut TestSession, recipe: &InputRecipe) {
    use tidepool_toolchain::checked_cell::CheckedExpressionLift;

    let captures = public_package_expression_cell(
        resident,
        recipe,
        "if PackageProbe.packageLater 37 == 23 then (42 :: Int) else 0\npure (P.fst packageSecond + 1)",
        &[CheckedExpressionLift::Pure, CheckedExpressionLift::Effectful],
    );
    let public = resident.public_context().lexical_scope;
    let before_forcing = resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings;
    let before_roles = resident
        .state
        .lib()
        .current_exact_context_in(public)
        .unwrap()
        .compiler_input_roles();
    for ((name, identity), (result_name, expected)) in captures.into_iter().zip([
        ("packagePureExpressionResult", 42),
        ("packageEffectfulExpressionResult", 44),
    ]) {
        let selection = public_package_cell(
            resident,
            recipe,
            result_name,
            &format!("{name} ()"),
            expected,
        );
        assert!(
            selection.imports().iter().any(|import| matches!(import,
            LinkedNativeTargetImport::RetainedCapture(requirement)
                if requirement.requirement().identity() == &identity)),
            "each result must apply its actual retained expression capture"
        );
        let after = resident.public_visibility_snapshot_in(public).unwrap();
        assert!(
            before_forcing
                .iter()
                .all(|previous| after.bindings.contains(previous)),
            "forcing either capture must preserve every earlier public label and identity"
        );
        assert_eq!(
            resident
                .state
                .lib()
                .current_exact_context_in(public)
                .unwrap()
                .compiler_input_roles(),
            before_roles
        );
    }
}

fn public_package_expression_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    expected_lifts: &[tidepool_toolchain::checked_cell::CheckedExpressionLift],
) -> Vec<(String, tidepool_repr::execution_schema::SymbolIdentity)> {
    let public = resident.public_context();
    let before_bindings = resident
        .public_visibility_snapshot_in(public.lexical_scope)
        .unwrap()
        .bindings;
    let before_roles = resident
        .state
        .lib()
        .current_exact_context_in(public.lexical_scope)
        .unwrap()
        .compiler_input_roles();
    let execution = begin_fixture_execution(resident);
    let private = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..public
        })
        .unwrap();
    let cell = check_fixture_cell(resident, recipe, source, execution.clone(), 0);
    assert_eq!(cell.checked.items.len(), expected_lifts.len());
    let mut captures = Vec::<(String, tidepool_repr::execution_schema::SymbolIdentity)>::new();
    for (index, expected_lift) in expected_lifts.iter().enumerate() {
        assert_eq!(cell.prefix.snapshot().compiler_prefix().next_item(), index);
        let (bound, compiled, reservation) = cell.compile_binding(resident, index);
        assert!(Arc::ptr_eq(reservation.prefix(), &cell.prefix));
        assert_eq!(
            reservation.item().kind(),
            tidepool_toolchain::checked_cell::CheckedItemKind::Expression
        );
        assert!(
            reservation.item().binders().is_empty(),
            "this successful item has zero authored names"
        );
        let [binder] = bound.as_slice() else {
            panic!("the owner issues one actual observation per expression")
        };
        assert_eq!(reservation.observation_name(), Some(binder.name.as_str()));
        assert!(before_bindings.iter().all(|(name, _)| name != &binder.name));
        assert!(captures.iter().all(|(name, _)| name != &binder.name));
        assert_eq!(
            reservation.item().expression_lift().unwrap(),
            Some(*expected_lift)
        );
        let completed = source_action(resident, |resident, settlement| {
            resident.run_observation_with_sites(
                compiled.code(),
                binder,
                reservation.generation(),
                *expected_lift
                    == tidepool_toolchain::checked_cell::CheckedExpressionLift::Effectful,
                settlement,
            )
        })
        .unwrap();
        assert!(
            matches!(completed, ResidentOutcome::Completed { .. }),
            "the zero-name item captures its value before publication"
        );
        let identity = resident
            .state
            .bindings()
            .get(tidepool_repr::SessionVarId::from_extract(binder.var_id))
            .expect("expression completion owns its actual BindingEntry")
            .value
            .identity
            .clone();
        captures.push((binder.name.clone(), identity));
        assert_eq!(
            cell.prefix.snapshot().compiler_prefix().next_item(),
            index + 1
        );
        assert_eq!(
            resident
                .public_visibility_snapshot_in(public.lexical_scope)
                .unwrap()
                .bindings,
            before_bindings,
            "private expression completion must not change the public bindings",
        );
    }
    publish_checked_fixture(resident, &execution, expected_lifts.len());
    let published = resident
        .public_visibility_snapshot_in(public.lexical_scope)
        .unwrap();
    for previous in &before_bindings {
        assert!(
            published.bindings.contains(previous),
            "earlier public binding identity changed"
        );
    }
    for (name, identity) in &captures {
        let id = published
            .bindings
            .iter()
            .find_map(|(label, id)| (label == name).then_some(*id))
            .expect("the same publication exposes each issued observation");
        assert_eq!(
            &resident.state.bindings().get(id).unwrap().value.identity,
            identity
        );
    }
    assert_eq!(
        resident
            .state
            .lib()
            .current_exact_context_in(public.lexical_scope)
            .unwrap()
            .compiler_input_roles(),
        before_roles,
        "zero-name expression publication must not promote primary TYPE roles",
    );
    resident.set_run_context(public).unwrap();
    drop(cell);
    drop(execution);
    resident.retire_scope(private);
    captures
}

fn prepare_package_source(
    resident: &mut TestSession,
    prepared: &crate::session::PreparedSourceEntry,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
) -> crate::session::PreparedSourceStartupEntry {
    let capsule = source_action_with_original(
        &mut resident.resident,
        source.original_source().clone(),
        |resident, _| resident.prepare_source_startup_entry(prepared),
    )
    .unwrap();
    assert_ne!(capsule.installation_scope().scope(), source.scope());
    capsule
}

fn run_package_source(
    resident: &mut TestSession,
    capsule: crate::session::PreparedSourceStartupEntry,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
) {
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: capsule.installation_scope().scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let completed = source_action_with_original(
        &mut resident.resident,
        source.original_source().clone(),
        |resident, settlement| resident.run_source_startup_entry(capsule, settlement),
    )
    .unwrap();
    let ResidentOutcome::Completed { result, .. } = completed else {
        panic!("the genuine source startup must complete its pure package demand");
    };
    assert_eq!(result.to_json(), serde_json::json!(42));
}
