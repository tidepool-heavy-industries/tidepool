//! One imported binding and its dependent successor in a single checked program.

use std::sync::Arc;

use super::compiler_test_support::{capture_world_sources, plan_checked_cell, OwnedEnvironment};
use tidepool_repr::SessionId;
use tidepool_runtime::session::turn::{
    consume_cell_program_item, finish_cell_program_admitted, prepare_cell_program_admitted,
    TurnResult,
};
use tidepool_runtime::session::{
    finish_admitted_compiler_world, finish_admitted_world_inspection, resident_cell_check_template,
    run_admitted_compiler_world, run_admitted_world_inspection, ModuleEnv, NameNamespace,
    NameQuery, NameScope, ResidentOutcome, ResidentSession, RuntimeCompileInputs,
    RuntimeLexicalScopeLease, SessionLib, SessionRunContext, SourceImports,
};
use tidepool_runtime::CompilerTransactionCancellation;
use tidepool_testing::effect_surface::TestEffectSurface;
use tidepool_toolchain::artifacts::CompileWorkload;
use tidepool_toolchain::compiler_world::{
    CompilerWorld, PrivateCheckedItemProgress, PublicModuleQuestionKind, WorldAnswer,
    WorldModuleOrigin,
};

type Session = ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>;

fn inspect_seed(
    session: &mut Session,
    source: &Arc<RuntimeLexicalScopeLease>,
    effects: &TestEffectSurface,
) -> Arc<CompilerWorld> {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Seed.hs"),
        "module Seed where\nseed :: Int\nseed = 7\n",
    )
    .unwrap();
    let mut includes = effects.include_paths().to_vec();
    includes.insert(0, root.path().to_owned());
    let (reference, sources) = capture_world_sources(&includes, effects.preamble(), effects.row());
    let scope = source.scope();
    let admitted = session
        .capture_inspection_world_in(scope, &reference, source.original_source())
        .unwrap();
    assert!(admitted.needs_source_capture());
    let query = NameQuery {
        scope: NameScope::PublicModule("Seed".into()),
        namespace: NameNamespace::Value,
        name: "seed".into(),
    };
    let observation = session
        .capture_inspection_scope_in(
            scope,
            sources.seal(),
            &SourceImports::default(),
            &RuntimeCompileInputs::default(),
            None,
            query.scope.clone(),
        )
        .unwrap();
    let settled = source
        .with_source_compiler_transaction(
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_world_inspection(
                    owner,
                    admitted,
                    || Ok(Some(sources)),
                    query,
                    observation,
                    PublicModuleQuestionKind::StructuredInfo,
                )
            },
        )
        .unwrap();
    let completed = finish_admitted_world_inspection(settled).unwrap();
    assert!(
        matches!(completed.answer(),
            WorldAnswer::Info { defining, info, .. }
                if defining.module == "Seed"
                    && matches!(defining.origin, WorldModuleOrigin::Home { .. })
                    && info.identifier.name == "seed"
        ),
        "unexpected Seed.seed inspection: {:?}",
        completed.answer()
    );
    assert!(session.install_inspection_world_if_current(
        &completed,
        &reference,
        source.original_source()
    ));

    let borrowed = session
        .capture_inspection_world_in(scope, &reference, source.original_source())
        .unwrap();
    assert!(!borrowed.needs_source_capture());
    let settled = source
        .with_source_compiler_transaction(
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_compiler_world(owner, borrowed, || {
                    panic!("published World requested a second source capture")
                })
            },
        )
        .unwrap();
    finish_admitted_compiler_world(settled)
        .unwrap()
        .world()
        .clone()
}

#[test]
#[serial_test::serial]
fn service_cell_slice_imports_seed_bind_and_uses_it() {
    tidepool_testing::eval_harness::require_extract();
    let cache = tempfile::tempdir().unwrap();
    let _cache = OwnedEnvironment::set("TIDEPOOL_COMPILE_CACHE_DIR", Some(cache.path()));
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let lib = SessionLib::open(
        SessionId(20261019),
        root.path().join("decl-lib"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut session = Session::unbootstrapped(
        frunk::HNil,
        tidepool_mcp::CapturedOutput::new(),
        tidepool_runtime::DEFAULT_NURSERY_SIZE,
        Some(lib),
    );
    let source = session.mint_notebook_scope_with_lease(None).unwrap();
    session
        .set_run_context(SessionRunContext {
            lexical_scope: source.scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let published = inspect_seed(&mut session, &source, &effects);
    let started = session
        .with_source_compiler_transaction(
            source.original_source().clone(),
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| session.begin_ephemeral_private_execution(source.scope()),
        )
        .unwrap();
    assert!(started.close().resources_retired());
    let execution = Arc::new(started.into_outcome().action.unwrap());
    let private = execution.private_scope();
    session
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..SessionRunContext::ROOT
        })
        .unwrap();

    let imports = SourceImports::from_specs(["Seed"]).template_text();
    let recipe = Arc::new(tidepool_extract_cmd::WorldCellRecipe {
        source: "x <- pure (seed :: Int)\ny <- pure (x + 1 :: Int)\n".into(),
        environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(
            resident_cell_check_template(effects.preamble(), effects.row(), &imports),
        ),
    });
    let admission = plan_checked_cell(&mut session, &source, execution.clone(), recipe);
    assert!(Arc::ptr_eq(
        &published,
        admission.world_reservation().plan().world_owned()
    ));
    let settled = source
        .with_source_compiler_transaction(
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| prepare_cell_program_admitted(owner, admission, report),
        )
        .unwrap();
    let (checked, program) = finish_cell_program_admitted(settled).unwrap();
    assert_eq!(checked.items.len(), 2);
    let ran = session
        .with_source_compiler_transaction(
            source.original_source().clone(),
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, report| {
                let prefix = session.begin_cell_program(program).unwrap().unwrap();
                for (index, name) in ["x", "y"].into_iter().enumerate() {
                    let reservation = session
                        .admit_checked_item(prefix.clone(), checked.checked_item(index).unwrap())
                        .unwrap();
                    let TurnResult::Bind {
                        bound, compiled, ..
                    } = consume_cell_program_item(reservation.clone()).unwrap()
                    else {
                        panic!("expected bind {name}");
                    };
                    let [binder] = bound.as_slice() else {
                        panic!("expected one binder for {name}");
                    };
                    assert_eq!(binder.name, name);
                    let outcome = session
                        .run_bind_with_sites(
                            name,
                            compiled.code(),
                            binder,
                            reservation.value_generation().unwrap(),
                            report,
                        )
                        .unwrap();
                    assert!(
                        matches!(outcome, ResidentOutcome::Completed { .. }),
                        "{name}: {outcome:?}"
                    );
                    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index + 1);
                }
            },
        )
        .unwrap();
    assert!(ran.close().resources_retired());
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Completed
    );
    for (name, expected) in [("x", "7"), ("y", "8")] {
        let (id, ..) = session.current_binding_in(private, name).unwrap();
        let custody = session
            .retain_binding_custody_in(private, name, id)
            .unwrap()
            .unwrap();
        assert_eq!(
            session.render_retained_preview(&custody, 64).as_deref(),
            Some(expected),
            "{name}"
        );
    }
}
