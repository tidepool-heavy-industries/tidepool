use super::*;
use crate::session::world_cell_test_support::{
    bootstrap_world_for, plan_fixture_cell_for, source_action_with_original, InputRecipe,
};
use crate::session::{
    turn, ModuleEnv, OutputSink, ResidentError, ResidentOutcome, ResidentSession, SessionId,
    SessionLib, SessionRunContext,
};
use tidepool_testing::effect_surface::TestEffectSurface;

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
type Session = ResidentSession<frunk::HNil, QuietOutput>;

struct Fixture {
    session: Session,
    public: Arc<super::super::RuntimeLexicalScopeLease>,
    recipe: InputRecipe,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn new(console: bool) -> Self {
        tidepool_testing::eval_harness::require_extract();
        let declarations = if console {
            vec![tidepool_mcp::console_decl()]
        } else {
            Vec::new()
        };
        let effects = TestEffectSurface::minimal(&declarations).unwrap();
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let root = tempfile::tempdir().unwrap();
        let lib = SessionLib::open(
            SessionId(20281),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        let mut session = Session::unbootstrapped(
            frunk::HNil,
            QuietOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let public = session.mint_notebook_scope_with_lease(None).unwrap();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: public.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_world_for(&mut session, &recipe, &public);
        Self {
            session,
            public,
            recipe,
            _root: root,
        }
    }

    fn prepare(
        &mut self,
        source: &str,
    ) -> (
        Arc<PrivateExecutionAdmission>,
        Arc<RuntimeCheckedPrefix>,
        turn::CellCheck,
        crate::CompilerTransactionCancellation,
    ) {
        self.session
            .set_run_context(SessionRunContext {
                lexical_scope: self.public.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let original = self.public.original_source().clone();
        let public = self.public.scope();
        let execution = Arc::new(
            source_action_with_original(&mut self.session, original.clone(), |session, _| {
                session.begin_private_execution(public)
            })
            .unwrap(),
        );
        let work =
            plan_fixture_cell_for(&mut self.session, &self.recipe, source, execution.clone())
                .unwrap();
        let cancellation = crate::CompilerTransactionCancellation::new();
        let prepared = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                cancellation.clone(),
                None,
                |_| {},
                |owner, report| turn::prepare_cell_program_admitted(owner, work, report),
            )
            .unwrap();
        assert_eq!(*prepared.close(), crate::CompilerTransactionClose::Clean);
        let (checked, program) = turn::finish_cell_program_admitted(prepared).unwrap();
        let prefix = self.session.begin_cell_program(program).unwrap().unwrap();
        self.session
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        (execution, prefix, checked, cancellation)
    }

    fn action<T>(
        &mut self,
        action: impl FnOnce(&mut Session, &mut dyn FnMut(crate::CompilerTransactionClose)) -> T,
    ) -> T {
        source_action_with_original(
            &mut self.session,
            self.public.original_source().clone(),
            action,
        )
    }
}

fn assert_failed(
    execution: &PrivateExecutionAdmission,
    prefix: &RuntimeCheckedPrefix,
    before: &Arc<RuntimeCheckedPrefixSnapshot>,
) {
    assert!(
        matches!(&prefix.state.lock().phase, CellPhase::Failed(snapshot) if Arc::ptr_eq(snapshot, before))
    );
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Failed
    ));
}

fn run_value(
    session: &mut Session,
    reservation: Arc<RuntimeCheckedItemAdmission>,
    report: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<ResidentOutcome, ResidentError> {
    let turn::TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("real checked binding")
    };
    if reservation.item().kind() == tidepool_toolchain::checked_cell::CheckedItemKind::Expression {
        assert!(reservation.item().expression_lift().unwrap().is_some());
        session.run_with_sites("expression_discard", compiled.code(), report)
    } else {
        session.run_bind_with_sites(
            "checkedStart",
            compiled.code(),
            &bound[0],
            reservation.value_generation().unwrap(),
            report,
        )
    }
}

#[test]
fn completion_error_and_unwind_fail_reserved_with_another_prefix_holder() {
    let mut fixture = Fixture::new(false);
    for panic in [false, true] {
        let (execution, prefix, checked, _cancellation) =
            fixture.prepare("answer <- pure (42 :: Int)");
        let sibling = prefix.clone();
        let before = prefix.snapshot();
        let item = checked.checked_item(0).unwrap();
        let entered = std::cell::Cell::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::super::with_native_transition_fault(
                0,
                if panic {
                    super::super::NativeTransitionTestFault::Panic
                } else {
                    super::super::NativeTransitionTestFault::Refuse
                },
                || {
                    fixture.action(|session, _| {
                        session.start_checked_item(prefix.clone(), item, |_, _| entered.set(true))
                    })
                },
            )
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert!(matches!(
                result.unwrap(),
                Err(SessionError::StaleStagedDeclaration)
            ));
        }
        assert!(!entered.get(), "failure precedes the actor/start callback");
        assert!(
            Arc::strong_count(&sibling) > 1,
            "the last-prefix fallback cannot be the owner"
        );
        assert_failed(&execution, &sibling, &before);
    }
}

#[test]
fn callback_error_and_unwind_fail_only_the_original_reserved_item() {
    let mut fixture = Fixture::new(false);
    for panic in [false, true] {
        let (execution, prefix, checked, _cancellation) =
            fixture.prepare("answer <- pure (42 :: Int)");
        let sibling = prefix.clone();
        let before = prefix.snapshot();
        let item = checked.checked_item(0).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fixture.action(|session, _| {
                session.start_checked_item(prefix, item, |_, admission| -> Result<(), SessionError> {
                    assert!(matches!(&sibling.state.lock().phase, CellPhase::Reserved(current) if Arc::ptr_eq(current, &admission.ticket)));
                    if panic {
                        panic!("checked-item callback test panic");
                    }
                    Err(SessionError::StaleStagedDeclaration)
                })
            })
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().unwrap().is_err());
        }
        assert_failed(&execution, &sibling, &before);
        if !panic {
            let (_next_execution, next, checked, _cancellation) =
                fixture.prepare("afterError <- pure (44 :: Int)");
            let retained = next.clone();
            let outcome = fixture
                .action(|session, report| {
                    session.start_checked_item(
                        next,
                        checked.checked_item(0).unwrap(),
                        |session, admission| run_value(session, admission, report),
                    )
                })
                .unwrap()
                .unwrap();
            assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
            assert!(matches!(
                retained.state.lock().phase,
                CellPhase::Complete(_)
            ));
        }
    }
}

#[test]
fn cancelled_native_start_fails_reserved_and_next_cell_remains_usable() {
    let mut fixture = Fixture::new(false);
    let (execution, prefix, checked, cancellation) = fixture.prepare("answer <- pure (42 :: Int)");
    let sibling = prefix.clone();
    let before = prefix.snapshot();
    let item = checked.checked_item(0).unwrap();
    let result = fixture
        .action(|session, report| {
            session.start_checked_item(prefix, item, |session, admission| {
                let turn::TurnResult::Bind {
                    bound, compiled, ..
                } = turn::consume_cell_program_item(admission.clone()).unwrap()
                else {
                    panic!("sealed checked bind")
                };
                cancellation.cancel();
                session.run_bind_with_sites(
                    "cancelledCheckedStart",
                    compiled.code(),
                    &bound[0],
                    admission.value_generation().unwrap(),
                    report,
                )
            })
        })
        .unwrap();
    assert!(result.is_err());
    assert_failed(&execution, &sibling, &before);
    let (_next_execution, next, checked, _cancellation) =
        fixture.prepare("nextAnswer <- pure (43 :: Int)");
    let retained = next.clone();
    let outcome = fixture
        .action(|session, report| {
            session.start_checked_item(
                next,
                checked.checked_item(0).unwrap(),
                |session, admission| run_value(session, admission, report),
            )
        })
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    assert!(matches!(
        retained.state.lock().phase,
        CellPhase::Complete(_)
    ));
}

#[test]
fn cancelled_pure_discard_fails_the_original_reservation() {
    let mut fixture = Fixture::new(false);
    let (execution, prefix, checked, cancellation) = fixture.prepare("42 :: Int");
    let before = prefix.snapshot();
    let result = fixture
        .action(|session, _| {
            session.start_checked_item(
                prefix.clone(),
                checked.checked_item(0).unwrap(),
                |session, admission| {
                    cancellation.cancel();
                    session.adopt_checked_pure_discard(admission)
                },
            )
        })
        .unwrap();
    assert!(result.is_err());
    assert_failed(&execution, &prefix, &before);
}

#[test]
fn cancelled_declaration_adoption_fails_reserved_without_publication() {
    let mut fixture = Fixture::new(false);
    let (execution, prefix, checked, cancellation) =
        fixture.prepare("declaredNumber = (42 :: Int)");
    let sibling = prefix.clone();
    let before = prefix.snapshot();
    let public_before = fixture
        .session
        .public_visibility_snapshot_in(fixture.public.scope())
        .unwrap();
    let private_before = fixture
        .session
        .public_visibility_snapshot_in(execution.private_scope())
        .unwrap();
    let requests = tidepool_extract_cmd::extract_spawn_count();
    let result = fixture
        .action(|session, _| {
            session.start_checked_item(
                prefix,
                checked.checked_item(0).unwrap(),
                |session, admission| {
                    cancellation.cancel();
                    session.adopt_checked_declaration(admission)
                },
            )
        })
        .unwrap();
    assert!(
        matches!(result, Err(SessionError::Compile(tidepool_toolchain::CompileError::Io(error))) if error.kind() == std::io::ErrorKind::Interrupted)
    );
    assert_failed(&execution, &sibling, &before);
    assert_eq!(
        fixture
            .session
            .public_visibility_snapshot_in(fixture.public.scope()),
        Some(public_before)
    );
    assert_eq!(
        fixture
            .session
            .public_visibility_snapshot_in(execution.private_scope()),
        Some(private_before)
    );
    assert_eq!(requests, tidepool_extract_cmd::extract_spawn_count());
}

#[test]
fn post_commit_completion_error_preserves_new_prefix_and_authored_progress() {
    let mut fixture = Fixture::new(false);
    let (execution, prefix, checked, _cancellation) = fixture
        .prepare("type CheckedStartMarker = Int\nnextAnswer <- pure (42 :: CheckedStartMarker)");
    assert!(checked.items.len() >= 2);
    let sibling = prefix.clone();
    let before = prefix.snapshot();
    let result = super::super::with_native_transition_fault(
        1,
        super::super::NativeTransitionTestFault::Refuse,
        || {
            fixture.action(|session, _| {
                session.start_checked_item(
                    prefix,
                    checked.checked_item(0).unwrap(),
                    |session, admission| session.adopt_checked_declaration(admission),
                )
            })
        },
    )
    .unwrap();
    assert!(result.is_err());
    let state = sibling.state.lock();
    assert!(matches!(state.phase, CellPhase::Ready(_)));
    assert_eq!(state.snapshot().compiler_prefix.next_item(), 1);
    assert!(!Arc::ptr_eq(state.snapshot(), &before));
    let private = execution.state.lock();
    assert!(
        matches!(&private.authored, PrivateAuthoredProgram::Active { prefix, predecessor, .. } if prefix.ptr_eq(&Arc::downgrade(&sibling)) && Arc::ptr_eq(predecessor, state.snapshot().world()))
    );
    drop(private);
    drop(state);

    let (execution, prefix, checked, _cancellation) = fixture
        .prepare("type NewReservedMarker = Int\nnewAnswer <- pure (42 :: NewReservedMarker)");
    let sibling = prefix.clone();
    let newer = fixture
        .action(|session, _| {
            session.start_checked_item(
                prefix.clone(),
                checked.checked_item(0).unwrap(),
                |session, admission| {
                    session.adopt_checked_declaration(admission)?;
                    session.admit_checked_item(prefix, checked.checked_item(1).unwrap())
                },
            )
        })
        .unwrap()
        .unwrap();
    let next = sibling.snapshot();
    assert_eq!(next.compiler_prefix.next_item(), 1);
    assert!(
        matches!(&sibling.state.lock().phase, CellPhase::Reserved(current) if Arc::ptr_eq(current, &newer.ticket))
    );
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Active { .. }
    ));
    let outcome = fixture
        .action(|session, report| run_value(session, newer, report))
        .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    assert!(matches!(sibling.state.lock().phase, CellPhase::Complete(_)));
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Ready(_)
    ));
}

fn assert_running_owner_handoff() {
    use crate::session::world_cell_test_support::{
        begin_state_fixture_execution, fixture_cell_recipe, plan_state_fixture_specification_for,
        state_source_action,
    };
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let lib = SessionLib::open(
        SessionId(20282),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let mut session = PersistentSession::new(Some(lib), crate::DEFAULT_NURSERY_SIZE);
    let public = session.mint_notebook_scope_with_lease(None).unwrap();
    let execution = begin_state_fixture_execution(&mut session, &public, &recipe);
    let specification = fixture_cell_recipe(
        &recipe,
        "runningAnswer <- pure (41 :: Int)",
        &crate::session::SourceImports::new(),
    );
    let work = plan_state_fixture_specification_for(&mut session, execution.clone(), specification)
        .unwrap();
    let original = public.original_source().clone();
    let prepared = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| turn::prepare_cell_program_admitted(owner, work, report),
        )
        .unwrap();
    assert_eq!(*prepared.close(), crate::CompilerTransactionClose::Clean);
    let (checked, program) = turn::finish_cell_program_admitted(prepared).unwrap();
    let prefix = session.begin_cell_program(program).unwrap().unwrap();
    let running = state_source_action(&mut session, original, |session| {
        let owner = session
            .reserve_checked_item_start(prefix.clone(), checked.checked_item(0).unwrap())
            .unwrap();
        let native = prefix.cell_program().items()[0].native().unwrap().clone();
        let running = prefix
            .start(session, execution.private_scope(), native)
            .unwrap();
        drop(owner);
        assert!(matches!(prefix.state.lock().phase, CellPhase::Running(_)));
        assert!(matches!(
            execution.state.lock().authored,
            PrivateAuthoredProgram::Active { .. }
        ));
        running
    });
    let before = prefix.snapshot();
    drop(running);
    assert_failed(&execution, &prefix, &before);
}

#[test]
fn normal_declarations_values_and_parked_handoff_do_not_trigger_reserved_failure() {
    let mut fixture = Fixture::new(true);
    for source in [
        "import qualified Data.Text as T",
        "type CheckedStartMarker = Int",
    ] {
        let (execution, prefix, checked, _cancellation) = fixture.prepare(source);
        assert_eq!(checked.items.len(), 1);
        let sibling = prefix.clone();
        let item = checked.checked_item(0).unwrap();
        assert!(item.binders().is_empty());
        assert_eq!(item.source().is_empty(), source.starts_with("import"));
        fixture
            .action(|session, _| {
                session.start_checked_item(prefix, item, |session, admission| {
                    session.adopt_checked_declaration(admission)
                })
            })
            .unwrap()
            .unwrap();
        assert!(matches!(sibling.state.lock().phase, CellPhase::Complete(_)));
        assert!(matches!(
            execution.state.lock().authored,
            PrivateAuthoredProgram::Ready(_)
        ));
    }
    let (execution, prefix, checked, _cancellation) = fixture.prepare("43 :: Int");
    let sibling = prefix.clone();
    fixture
        .action(|session, _| {
            session.start_checked_item(
                prefix,
                checked.checked_item(0).unwrap(),
                |session, admission| {
                    assert!(admission.generation().is_none());
                    session
                        .adopt_checked_pure_discard(Arc::clone(&admission))
                        .unwrap();
                    assert!(matches!(
                        session.adopt_checked_pure_discard(admission),
                        Err(SessionError::StaleStagedDeclaration)
                    ));
                },
            )
        })
        .unwrap();
    assert!(execution.completed_values.lock().is_empty());
    assert!(matches!(sibling.state.lock().phase, CellPhase::Complete(_)));
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Ready(_)
    ));

    assert_running_owner_handoff();

    let (execution, prefix, checked, _cancellation) =
        fixture.prepare("answer <- do { putStrLn \"park\"; pure (42 :: Int) }");
    fixture
        .session
        .set_actor_execution(
            fixture.session.run_context(),
            tidepool_effect::EffectRunPolicy::SuspendAll,
            tidepool_effect::LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
    let sibling = prefix.clone();
    let outcome = fixture
        .action(|session, report| {
            session.start_checked_item(
                prefix,
                checked.checked_item(0).unwrap(),
                |session, admission| run_value(session, admission, report),
            )
        })
        .unwrap()
        .unwrap();
    let ResidentOutcome::Suspended { hole, .. } = outcome else {
        panic!("the real console effect must park")
    };
    assert!(matches!(sibling.state.lock().phase, CellPhase::Parked(_)));
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Active { .. }
    ));
    let outcome = fixture
        .action(|session, report| session.resume(hole, (), report))
        .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    assert!(matches!(sibling.state.lock().phase, CellPhase::Complete(_)));
    assert!(matches!(
        execution.state.lock().authored,
        PrivateAuthoredProgram::Ready(_)
    ));
}
