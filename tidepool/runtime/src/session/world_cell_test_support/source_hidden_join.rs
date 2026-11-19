//! Checked declaration shadowing keeps the earlier nominal type private.

use super::*;
use crate::session::{
    finish_admitted_world_inspection, run_admitted_world_scope_inspection,
    CertifiedDeclarationPublication, ModuleEnv, NameScope, PublicManifestCommit,
    PublicationDecision, RecoveryPublicOwner, RuntimeCompileInputs, SessionId, SessionLib,
};
use crate::CompileError;
use tidepool_repr::SessionModule;

#[derive(Clone)]
struct QuietOutput;

impl OutputSink for QuietOutput {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }
    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

type TestSession = ResidentSession<frunk::HNil, QuietOutput>;

fn compile_single(
    resident: &mut TestSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    execution: &Arc<crate::session::PrivateExecutionAdmission>,
    imports: &SourceImports,
    text: &str,
) -> (
    turn::CellCheck,
    Arc<crate::session::RuntimeCheckedItemAdmission>,
) {
    let specification = fixture_cell_recipe(recipe, text, imports);
    let admission =
        plan_fixture_specification_for(resident, specification, execution.clone()).unwrap();
    let original = source.original_source().clone();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| turn::prepare_cell_program_admitted(owner, admission, report),
        )
        .unwrap();
    let (checked, program) = turn::finish_cell_program_admitted(settled).unwrap();
    assert_eq!(checked.items.len(), 1);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let prefix = resident.begin_cell_program(program).unwrap().unwrap();
    let item = checked.checked_item(0).unwrap();
    let admission = source_action_with_original(resident, original, |resident, _| {
        resident.admit_checked_item(prefix, item)
    })
    .unwrap();
    (checked, admission)
}

fn begin_execution(
    resident: &mut TestSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
) -> Arc<crate::session::PrivateExecutionAdmission> {
    Arc::new(
        source_action_with_original(resident, source.original_source().clone(), |resident, _| {
            resident.begin_private_execution(source.scope())
        })
        .unwrap(),
    )
}

fn check_expression(
    resident: &mut TestSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    imports: &SourceImports,
    expression: &str,
) -> Result<(), CompileError> {
    let attempt = begin_execution(resident, source);
    let specification = fixture_cell_recipe(recipe, expression, imports);
    let checked = match plan_fixture_specification_for(resident, specification, attempt.clone()) {
        Err(WorldInspectionError::Runtime(crate::RuntimeError::Compile(error)))
        | Err(WorldInspectionError::Runtime(crate::RuntimeError::Session(
            crate::session::SessionError::Compile(error),
        ))) => Err(error),
        Err(other) => panic!("unexpected World plan refusal: {other:?}"),
        Ok(admission) => tidepool_testing::with_settlement(|settlement| {
            turn::compile_cell_program_admitted(admission, settlement)
        })
        .map(|_| ())
        .map_err(|failure| {
            assert!(
                failure
                    .compiler_close
                    .as_ref()
                    .is_some_and(|close| close.resources_retired()),
                "{failure:?}"
            );
            match failure.cause {
                turn::CellCheckCause::Compiler(error) => error,
                other => panic!("unexpected checked-cell failure: {other:?}"),
            }
        }),
    };
    resident.retire_scope(attempt.private_scope());
    checked
}

fn inspect_published_nominal_types(
    view: &crate::session::SessionCompileView,
    recipe: &InputRecipe,
) {
    use crate::session::{run_inspections, InspectionQuery, InspectionRequest, InspectionResult};

    let imports = view.turn_imports(&SourceImports::new());
    let include = view.include_paths(&recipe.include);
    let include = include.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let injected = view.injected_module_names();
    let queries = [
        InspectionQuery::TypeOf("length (show (makeResult (41 :: Int)))".into()),
        InspectionQuery::TypeOf("PublicResult :: HiddenResult".into()),
        InspectionQuery::TypeOf("makeResult (41 :: Int) :: HiddenResult".into()),
    ];
    let results = tidepool_testing::with_settlement(|report| {
        run_inspections(
            InspectionRequest {
                exact_context: view.exact_compile_context(),
                preamble: &recipe.preamble,
                imports: &imports,
                include: &include,
                session_root: view.session_root(),
                inject_modules: &injected,
                queries: &queries,
                effects: Some(&crate::session::HaskellTypeSource::from(
                    recipe.row.as_str(),
                )),
            },
            report,
        )
    })
    .expect(
        "type inspection uses the published facade and the hidden result's derived Show instance",
    );
    assert!(
        matches!(&results[0], InspectionResult::Type { display, .. } if display == "Int"),
        "{results:?}"
    );
    assert!(
        matches!(&results[1], InspectionResult::Type { display, .. } if display.ends_with("HiddenResult")),
        "{results:?}"
    );
    assert!(
        matches!(&results[2], InspectionResult::Rejected { diagnostic }
        if diagnostic.contains("HiddenResult")),
        "{results:?}"
    );
}

#[test]
fn paired_join_compiles_source_hidden_checked_bind_in_fresh_worker() {
    tidepool_testing::eval_harness::require_extract();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let mut lib = SessionLib::open(SessionId(994), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/source-hidden").unwrap(),
        1,
    )
    .unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let execution = Arc::new(
        source_action_with_original(
            &mut resident,
            source.original_source().clone(),
            |resident, _| resident.begin_durable_private_execution(&owner, public),
        )
        .unwrap(),
    );
    let private = execution.private_scope();
    let (original_generation, declarations, _) = execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        include_str!("../fixtures/exact-join-original.hs"),
    );
    assert_eq!(declarations, vec![original_generation]);
    let original = resident
        .state
        .lib()
        .log
        .certified_authored_arc_at(original_generation)
        .unwrap();
    // A checked declaration shadow advances the World. Raw retraction does not
    // issue completed World progress and is covered by the publication controls.
    let (_, replacements, _) = execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "data HiddenResult = PublicResult deriving Show",
    );
    assert_eq!(replacements.len(), 1);
    let frozen = resident.freeze_private_execution(&execution).unwrap();
    let certified = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            resident
                .state
                .restage_declaration_publication(owner, frozen)
                .unwrap()
                .certify(report)
        },
    )
    .unwrap();
    let CertifiedDeclarationPublication::Accepted(accepted) = certified else {
        panic!("completed declaration shadow must publish")
    };
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident.retire_scope(private);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();

    let original_path = root
        .path()
        .join(SessionModule::lib(original_generation).relative_hs_path());
    assert!(original_path.exists());
    std::fs::remove_file(&original_path).unwrap();
    let interface_path = original_path.with_extension("hi");
    if interface_path.exists() {
        std::fs::remove_file(interface_path).unwrap();
    }
    let view = resident.compile_view_in(public).unwrap();
    let context = view.exact_declaration_context().unwrap();
    let library_import = view.library_import_module().unwrap();
    assert_ne!(
        view.library(),
        Some(SessionModule::lib(original_generation))
    );
    assert_ne!(library_import, original.product().owner().module);
    assert!(context
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == library_import));
    assert!(context
        .lexical_graph()
        .iter()
        .all(|node| node.owner.module != original.product().owner().module));
    let original_artifact = context.authored_native_root(original_generation.0).unwrap();
    assert!(original
        .artifact_view()
        .capture_graph_selection()
        .native_groups
        .iter()
        .any(|group| group.binding.artifact() == original_artifact));
    assert!(context
        .artifact_view()
        .selected_native_groups()
        .iter()
        .all(|key| key.artifact != original_artifact));
    let published_digest = context.semantic_sha256();
    inspect_published_nominal_types(&view, &recipe);

    use tidepool_toolchain::compiler_world::{WorldObservationOutcome, WorldObservationQuestion};
    use tidepool_toolchain::inspection::ScopedReply;
    let scaffold = Arc::new(observation_scaffold(&recipe, Vec::new()));
    for (expression, expected) in [
        ("PublicResult :: HiddenResult", "HiddenResult"),
        ("answer (41 :: Int)", "Int"),
        ("makeResult (41 :: Int)", "HiddenResult"),
    ] {
        let pin = resident
            .capture_inspection_scope_in(
                public,
                recipe.reference.bytes(),
                &SourceImports::new(),
                &RuntimeCompileInputs::default(),
                None,
                NameScope::Current,
            )
            .unwrap();
        let admitted = resident
            .capture_inspection_world_in(public, &recipe.reference, source.original_source())
            .unwrap()
            .with_observation_scaffold(scaffold.clone());
        let settled = source
            .original_source()
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, _| {
                    run_admitted_world_scope_inspection(
                        owner,
                        admitted,
                        || Ok(Some(recipe.sources.clone())),
                        WorldObservationQuestion::Expression(expression.to_owned()),
                        pin,
                    )
                },
            )
            .unwrap();
        let completed = finish_admitted_world_inspection(settled).unwrap();
        assert!(resident.consume_inspection_world_if_current(
            &completed,
            &recipe.reference,
            source.original_source()
        ));
        assert!(
            matches!(completed.answer(), WorldObservationOutcome::Answer(ScopedReply::Expression { expression: observed, display, .. })
            if observed == expression && display.rsplit('.').next() == Some(expected)),
            "{expression}: {:?}",
            completed.answer()
        );
    }
    let hidden_module = original.product().owner().module.as_str();
    let hidden_import =
        format!("import qualified {hidden_module} as Probe\nProbe.answer (41 :: Int)");
    let mut check = |expression: &str| {
        check_expression(
            &mut resident,
            &source,
            &recipe,
            &SourceImports::new(),
            expression,
        )
    };
    check("import qualified Prelude as Probe\nProbe.id (41 :: Int)")
        .expect("an ordinary authored import compiles in the same World");
    let wrong_nominal = check("makeResult (41 :: Int) :: HiddenResult");
    let Err(CompileError::Diagnostics(diagnostics)) = wrong_nominal else {
        panic!("expected nominal type mismatch: {wrong_nominal:?}");
    };
    assert!(
        diagnostics.iter().any(|diagnostic| {
            let message = &diagnostic.message;
            message.contains("Couldn't match expected type")
                && message.contains("with actual type")
                && message.contains(&format!("{hidden_module}.HiddenResult"))
                && message.contains(&SessionModule::lib(replacements[0]).module_name())
        }),
        "{diagnostics:?}"
    );
    let hidden = check(&hidden_import);
    let Err(CompileError::WorldCellPreparationRefused(refusal)) = hidden else {
        panic!("expected hidden authored import refusal: {hidden:?}");
    };
    assert_eq!(
        refusal.reason(),
        tidepool_toolchain::compiler_world::WorldQueryRejection::Unavailable
    );
    assert!(!refusal.observation().truncated);
    let diagnostic: serde_json::Value =
        serde_json::from_str(refusal.observation().stderr.trim()).unwrap();
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.starts_with("world input acquisition rejected: world carried import\n")
            && message.ends_with("detail: current source import lacks captured source"),
        "{message}"
    );

    let binding = begin_execution(&mut resident, &source);
    let (checked, reservation) = compile_single(
        &mut resident,
        &source,
        &recipe,
        &binding,
        &SourceImports::new(),
        "let result = makeResult (41 :: Int)",
    );
    let item = checked.checked_item(0).unwrap();
    assert!(item.signatures()[0]
        .names()
        .iter()
        .any(|name| name.module() == original.product().owner().module
            && name.occurrence() == "HiddenResult"));
    let turn::TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("expected checked bind")
    };
    assert_eq!(bound[0].name, "result");
    assert!(bound[0].type_display.ends_with("HiddenResult"));
    let certification = compiled.certification.as_ref().unwrap();
    assert!(certification
        .checked_execution()
        .unwrap()
        .shares_target(compiled.prepared()));
    assert!(certification
        .artifact_view
        .selected_native_groups()
        .iter()
        .any(|group| group.artifact == original_artifact));
    let mut edited = bound[0].clone();
    edited.name = "edited".into();
    assert!(source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            resident.run_bind_with_sites(
                "edited",
                compiled.code(),
                &edited,
                reservation.value_generation().unwrap(),
                report,
            )
        }
    )
    .is_err());
    assert_eq!(
        reservation
            .prefix()
            .snapshot()
            .compiler_prefix()
            .next_item(),
        0
    );
    let outcome = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            resident.run_bind_with_sites(
                "checked",
                compiled.code(),
                &bound[0],
                reservation.value_generation().unwrap(),
                report,
            )
        },
    )
    .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    assert_eq!(
        reservation
            .prefix()
            .snapshot()
            .compiler_prefix()
            .next_item(),
        1
    );
    assert!(source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            resident.run_bind_with_sites(
                "replayed",
                compiled.code(),
                &bound[0],
                reservation.value_generation().unwrap(),
                report,
            )
        }
    )
    .is_err());
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();

    let expression = begin_execution(&mut resident, &source);
    let (checked, reservation) = compile_single(
        &mut resident,
        &source,
        &recipe,
        &expression,
        &SourceImports::new(),
        "makeResult (42 :: Int)",
    );
    assert!(checked.checked_item(0).unwrap().signatures().is_empty());
    let turn::TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("expected checked expression")
    };
    assert!(bound.is_empty());
    let outcome = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| resident.run_with_sites("expression_discard", compiled.code(), report),
    )
    .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    assert_eq!(
        reservation
            .prefix()
            .snapshot()
            .compiler_prefix()
            .next_item(),
        1
    );
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();

    let answer = begin_execution(&mut resident, &source);
    let (_, reservation) = compile_single(
        &mut resident,
        &source,
        &recipe,
        &answer,
        &SourceImports::new(),
        &include_str!("../fixtures/guarded-integer-capture.hs")
            .replace("__EXPRESSION__", "answer (41 :: Int)")
            .replace("__EXPECTED__", "42"),
    );
    let turn::TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("expected answer observation")
    };
    assert!(bound.is_empty());
    let ResidentOutcome::Completed { .. } = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| resident.run_with_sites("expression_discard", compiled.code(), report),
    )
    .unwrap() else {
        panic!("retained original answer must execute")
    };
    assert!(!original_path.exists());
    assert_eq!(context.semantic_sha256(), published_digest);
    assert!(view.is_current_for(&resident.compile_view_in(public).unwrap()));
    eprintln!("resident World execution: hidden nominal bind and expression complete; retained answer is 42");
}

#[test]
fn fresh_child_declaration_keeps_its_type_after_request_facade_withdrawal() {
    tidepool_testing::eval_harness::require_extract();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let mut lib = SessionLib::open(SessionId(995), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|report| recovery.attach_root(&mut lib, report)).unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let parent = resident.mint_notebook_scope_with_lease(None).unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: parent.scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_public_world_for(&mut resident, &recipe, &parent, None);
    let parent_execution = begin_execution(&mut resident, &parent);
    execute_fixture_cell_for(
        &mut resident,
        &parent,
        &recipe,
        &parent_execution,
        "data SelectedNominal = SelectedNominal\ndata Overlapping = RequestMarker\ndata SiblingNominal = SiblingNominal",
    );
    let parent_private = parent_execution.private_scope();
    let selected = source_action_with_original(
        &mut resident,
        parent.original_source().clone(),
        |resident, report| {
            let exports = resident
                .exact_exports_in(parent_private, &["Overlapping", "SelectedNominal"])
                .unwrap();
            let view = resident.compile_view_in(parent_private).unwrap();
            resident
                .materialize_facade(&exports, &view, report)
                .unwrap()
        },
    );
    let projection = selected.projection().unwrap();
    let request_reference = projection
        .composition()
        .selected_facade_reference()
        .unwrap();
    request_reference.validate_in(projection.context()).unwrap();
    assert_eq!(
        projection
            .receipt()
            .exports()
            .iter()
            .map(|export| export.head.occurrence.as_str())
            .collect::<Vec<_>>(),
        ["Overlapping", "SelectedNominal"]
    );

    let child = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = child.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/request-facade").unwrap(),
        1,
    )
    .unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let public_context = SessionRunContext {
        lexical_scope: public,
        ..SessionRunContext::ROOT
    };
    resident.set_run_context(public_context).unwrap();
    let assert_missing = |error: CompileError, name: &str| {
        let CompileError::Diagnostics(rows) = error else {
            panic!("expected a missing type diagnostic for {name}: {error:?}")
        };
        assert!(
            rows.iter().any(|row| row
                .message
                .contains("Not in scope: type constructor or class")
                && row.message.contains(name)),
            "{rows:?}"
        );
    };
    let request_imports =
        observe_declaration_facade_for(&mut resident, &recipe, &child, Some(projection));
    check_expression(
        &mut resident,
        &child,
        &recipe,
        &request_imports,
        "Nothing :: Maybe SelectedNominal",
    )
    .unwrap();
    assert_missing(
        check_expression(
            &mut resident,
            &child,
            &recipe,
            &request_imports,
            "Nothing :: Maybe SiblingNominal",
        )
        .unwrap_err(),
        "SiblingNominal",
    );

    let local_source =
        "data MembraneLocal = MembraneLocal SelectedNominal\ndata Overlapping = LocalMarker";
    check_expression(
        &mut resident,
        &child,
        &recipe,
        &request_imports,
        &format!("{local_source}\nLocalMarker :: Overlapping"),
    )
    .expect("the declaration governs the rest of its own cell");
    let execution = Arc::new(
        source_action_with_original(
            &mut resident,
            child.original_source().clone(),
            |resident, _| resident.begin_durable_private_execution(&owner, public),
        )
        .unwrap(),
    );
    let (checked, reservation) = compile_single(
        &mut resident,
        &child,
        &recipe,
        &execution,
        &request_imports,
        local_source,
    );
    let item = checked.checked_item(0).unwrap();
    assert!(
        item.planned_declaration().is_some(),
        "the request-typed declaration is certified before adoption"
    );
    let generation = source_action_with_original(
        &mut resident,
        child.original_source().clone(),
        |resident, _| resident.adopt_checked_declaration(reservation),
    )
    .expect("adopt the certified declaration under its request's exact lexical facade")
    .generation;
    assert_eq!(
        item.planned_declaration().unwrap().product().owner().module,
        SessionModule::lib(generation).module_name()
    );
    let guarded = include_str!("../fixtures/guarded-integer-capture.hs")
        .replace("__EXPRESSION__", "case MembraneLocal SelectedNominal of { MembraneLocal SelectedNominal -> (42 :: Int) }")
        .replace("__EXPECTED__", "42");
    let (_, reservation) = compile_single(
        &mut resident,
        &child,
        &recipe,
        &execution,
        &request_imports,
        &guarded,
    );
    let turn::TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("expected a checked expression")
    };
    assert!(bound.is_empty());
    assert!(matches!(
        source_action_with_original(
            &mut resident,
            child.original_source().clone(),
            |resident, report| {
                resident.run_with_sites("expression_discard", compiled.code(), report)
            }
        )
        .unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    assert_eq!(
        reservation
            .prefix()
            .snapshot()
            .compiler_prefix()
            .next_item(),
        1
    );
    resident.set_run_context(public_context).unwrap();

    let frozen = resident.freeze_private_execution(&execution).unwrap();
    let certified = source_action_with_original(
        &mut resident,
        child.original_source().clone(),
        |resident, report| {
            resident
                .state
                .restage_declaration_publication(owner.clone(), frozen)
                .unwrap()
                .certify(report)
        },
    )
    .unwrap();
    let CertifiedDeclarationPublication::Accepted(accepted) = certified else {
        panic!("the fresh declaration must publish")
    };
    let published_generation = accepted.reserved_generation();
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident.retire_scope(execution.private_scope());
    assert_eq!(resident.state.lib().scope_tip(public), published_generation);
    let durable = resident.compile_view_in(public).unwrap();
    assert!(
        request_reference
            .validate_in(durable.exact_declaration_context().unwrap())
            .is_err(),
        "publication retained the request's exact lexical selection"
    );
    let exported = resident.exact_exports_in(public, &["Overlapping"]).unwrap();
    assert_eq!(
        exported.declarations().unwrap()[0].head.module,
        SessionModule::lib(generation).module_name()
    );
    let check_active =
        |resident: &mut TestSession, child: &Arc<crate::session::RuntimeLexicalScopeLease>| {
            let active = observe_declaration_facade_for(resident, &recipe, child, Some(projection));
            check_expression(
                resident,
                child,
                &recipe,
                &active,
                "LocalMarker :: Overlapping",
            )
            .expect("the same local declaration governs the next cell during the same request");
            let request_module = projection.module_name();
            check_expression(
                resident,
                child,
                &recipe,
                &active,
                &format!("{request_module}.RequestMarker :: {request_module}.Overlapping"),
            )
            .expect("the request keeps qualified access to its selected export");
        };
    check_active(&mut resident, &child);
    let empty = observe_declaration_facade_for(&mut resident, &recipe, &child, None);
    check_expression(
        &mut resident,
        &child,
        &recipe,
        &empty,
        "Nothing :: Maybe MembraneLocal",
    )
    .unwrap();
    check_expression(
        &mut resident,
        &child,
        &recipe,
        &empty,
        "LocalMarker :: Overlapping",
    )
    .unwrap();
    for name in ["SelectedNominal", "SiblingNominal"] {
        assert_missing(
            check_expression(
                &mut resident,
                &child,
                &recipe,
                &empty,
                &format!("Nothing :: Maybe {name}"),
            )
            .unwrap_err(),
            name,
        );
    }

    drop(resident);
    let store =
        crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
    let mut reopened =
        SessionLib::open(SessionId(995), root.path(), ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(recipe.include.clone());
    tidepool_testing::with_settlement(|report| store.attach_root(&mut reopened, report)).unwrap();
    let mut recovered =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(reopened));
    let public = recovered.state.recover_public_scope(&owner).unwrap();
    let child = recovered.retain_lexical_scope(public).unwrap();
    recovered
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    check_active(&mut recovered, &child);
}
