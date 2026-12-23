use super::super::world_cell_test_support::adopt_fixture_pure_discard;
use super::*;
use crate::session::{
    NotebookGenerationId, RuntimeSourceRetirementProof, SupersededCompilerProgress,
    SupersededPrivateExecution,
};
use tidepool_toolchain::compiler_world::PrivateCheckedItemProgress;

fn session(id: u64) -> (tempfile::TempDir, Arc<InputRecipe>, TestSession) {
    session_with_effects(id, &[])
}

fn session_with_effects(
    id: u64,
    declarations: &[tidepool_mcp::EffectDecl],
) -> (tempfile::TempDir, Arc<InputRecipe>, TestSession) {
    session_with_effects_and_imports(id, declarations, "")
}

fn session_with_effects_and_imports(
    id: u64,
    declarations: &[tidepool_mcp::EffectDecl],
    imports: &str,
) -> (tempfile::TempDir, Arc<InputRecipe>, TestSession) {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(declarations).unwrap();
    let recipe = Arc::new(InputRecipe::capture(
        if declarations.is_empty() {
            effects.preamble().to_owned()
        } else {
            insert_preamble_imports(
                &insert_preamble_imports(effects.preamble(), "Tidepool.Duration (milliseconds)"),
                imports,
            )
        },
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    ));
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(id), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    (root, recipe, resident)
}

fn retire(resident: &TestSession) -> RuntimeSourceRetirementProof {
    resident
        .public_source
        .original_source()
        .source_admission()
        .fence()
        .unwrap()
        .retire(NotebookGenerationId::INITIAL.next().unwrap())
        .unwrap_or_else(|(_, error)| panic!("{error:?}"))
}

#[test]
fn retired_source_settles_only_its_exact_empty_execution_once() {
    let (_root, _recipe, mut resident) = session(1880);
    let execution = begin_fixture_execution(&mut resident);
    let before = resident.public_visibility_snapshot_in(resident.public_scope());
    let (_foreign_root, _, mut foreign) = session(1881);
    let foreign_proof = retire(&foreign);
    assert!(foreign
        .settle_superseded_private_execution(&execution, &foreign_proof)
        .is_err());
    let other_source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let other_proof = other_source
        .source_admission()
        .fence()
        .unwrap()
        .retire(NotebookGenerationId::INITIAL.next().unwrap())
        .unwrap_or_else(|(_, error)| panic!("{error:?}"));
    assert!(resident
        .settle_superseded_private_execution(&execution, &other_proof)
        .is_err());
    assert!(resident
        .settle_superseded_private_execution(&execution, &foreign_proof)
        .is_err());
    assert!(resident
        .state
        .scope_tree()
        .is_live(execution.private_scope()));
    let proof = retire(&resident);
    let roots_before = resident.state.persistent_roots_count();
    let outcome = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    let SupersededPrivateExecution::Empty { retirement } = outcome else {
        panic!("empty execution acquired writes")
    };
    assert_eq!(retirement.scopes_retired, 1);
    assert_eq!(
        roots_before - resident.state.persistent_roots_count(),
        retirement.roots_released
    );
    assert_eq!(retirement.bindings_retired, 0);
    assert!(!resident
        .state
        .scope_tree()
        .is_live(execution.private_scope()));
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        before
    );
    assert!(resident
        .settle_superseded_private_execution(&execution, &proof)
        .is_err());
    assert!(resident.freeze_private_execution(&execution).is_err());
    assert!(resident
        .public_source
        .original_source()
        .source_admission()
        .fence()
        .is_err());
}

#[test]
fn retired_source_discards_completed_value_without_publishing() {
    let (_root, recipe, mut resident) = session(1882);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, compiled, item) = compile_checked_binding(
        &mut resident,
        &recipe,
        "discardedValue <- pure (41 :: Int)",
        execution.clone(),
    );
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.run_bind_with_sites(
            "discardedValue",
            compiled.code(),
            &bound[0],
            item.value_generation().unwrap(),
            settlement,
        )
    })
    .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    let before = resident.public_visibility_snapshot_in(resident.public_scope());
    let proof = retire(&resident);
    let roots_before = resident.state.persistent_roots_count();
    let outcome = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    let SupersededPrivateExecution::Discarded { writes, retirement } = outcome else {
        panic!("completed value classified empty")
    };
    assert_eq!(writes.bindings.len(), 1);
    assert_eq!(writes.bindings[0].name, "discardedValue");
    assert_eq!(
        writes.compiler_progress,
        SupersededCompilerProgress::Checked
    );
    assert_eq!(writes.accepted_host_mounts, 0);
    assert_eq!(retirement.scopes_retired, 1);
    assert_eq!(
        roots_before - resident.state.persistent_roots_count(),
        retirement.roots_released
    );
    assert!(execution.completed_values.lock().is_empty());
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        before
    );
    assert!(resident
        .state
        .resolve_in(resident.public_scope(), "discardedValue")
        .is_none());
}

#[test]
fn retired_source_refuses_active_execution_without_mutation() {
    #[derive(Clone, Copy, Debug)]
    enum ActivePhase {
        Running,
        Parked,
        Capturing,
    }

    for (index, phase) in [
        ActivePhase::Running,
        ActivePhase::Parked,
        ActivePhase::Capturing,
    ]
    .into_iter()
    .enumerate()
    {
        let (_root, recipe, mut resident) = session(1883 + index as u64);
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        let checked = check_fixture_cell(
            &mut resident,
            &recipe,
            "stillActive <- pure (41 :: Int)",
            execution.clone(),
            0,
        );
        let (_bound, compiled, _item) = checked.compile_binding(&mut resident, 0);
        let native = compiled
            .certification
            .as_ref()
            .unwrap()
            .checked_execution()
            .unwrap()
            .clone();
        let running = source_action(&mut resident, |resident, _| {
            checked
                .prefix
                .start(&resident.state, execution.private_scope(), native)
        })
        .unwrap();
        let capture = match phase {
            ActivePhase::Running => None,
            ActivePhase::Parked => {
                running
                    .completion()
                    .park(execution.private_scope())
                    .unwrap();
                None
            }
            ActivePhase::Capturing => Some(running.completion().capture_ticket().unwrap()),
        };
        let before = resident.public_visibility_snapshot_in(execution.private_scope());
        let public_before = resident.public_visibility_snapshot_in(resident.public_scope());
        let snapshot = checked.prefix.snapshot();
        let proof = retire(&resident);
        if matches!(phase, ActivePhase::Parked) {
            let error = running
                .completion()
                .begin_reentry(&resident.state, execution.private_scope())
                .unwrap_err();
            assert!(matches!(
                error,
                SessionError::SourceAdmission(crate::session::SourceAdmissionError::Closed {
                    phase: crate::session::SourceAdmissionPhase::Retired { .. },
                    ..
                })
            ));
            // Selection checks Parked before checking open source admission.
            // Reaching Closed again proves refused reentry preserved that phase.
            let error = execution
                .capture_checked_return_owner(&resident.state)
                .err()
                .expect("retired source cannot issue a selected return owner");
            assert!(matches!(
                error,
                SessionError::SourceAdmission(crate::session::SourceAdmissionError::Closed {
                    phase: crate::session::SourceAdmissionPhase::Retired { .. },
                    ..
                })
            ));
        }
        assert!(
            matches!(
                resident.settle_superseded_private_execution(&execution, &proof),
                Err(SessionError::WorldCellPublicationIncomplete)
            ),
            "{phase:?}"
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(execution.private_scope()),
            before
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            public_before
        );
        assert!(Arc::ptr_eq(&snapshot, &checked.prefix.snapshot()));
        assert!(execution.frozen_intent().is_none());
        assert!(resident
            .state
            .scope_tree()
            .is_live(execution.private_scope()));
        assert_eq!(
            execution.checked_progress(),
            PrivateCheckedItemProgress::Started
        );
        if let Some(capture) = capture {
            drop(capture);
        } else {
            running.completion().fail();
        }
        let settled = resident
            .settle_superseded_private_execution(&execution, &proof)
            .unwrap();
        let SupersededPrivateExecution::Discarded { writes, retirement } = settled else {
            panic!("{phase:?} claimed an empty completed frontier");
        };
        assert_eq!(
            writes.compiler_progress,
            SupersededCompilerProgress::Incomplete
        );
        assert!(writes.bindings.is_empty());
        assert!(!writes.declarations);
        assert_eq!(writes.accepted_host_mounts, 0);
        assert_eq!(retirement.scopes_retired, 1);
        assert!(!resident
            .state
            .scope_tree()
            .is_live(execution.private_scope()));
        assert!(execution.frozen_intent().is_none());
        assert_eq!(
            execution.checked_progress(),
            PrivateCheckedItemProgress::Started
        );
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
        assert!(Arc::ptr_eq(&snapshot, &checked.prefix.snapshot()));
        assert!(running.completion().capture_ticket().is_err());
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            public_before
        );
        drop(running);
    }
}

#[test]
fn retired_source_discards_declaration_without_publishing() {
    let (_root, recipe, mut resident) = session(1884);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let cell = check_fixture_cell(
        &mut resident,
        &recipe,
        "data DiscardedFlag = DiscardedFlag",
        execution.clone(),
        1,
    );
    cell.adopt_declaration(&mut resident);
    let before = resident.public_visibility_snapshot_in(resident.public_scope());
    let proof = retire(&resident);
    let roots_before = resident.state.persistent_roots_count();
    let outcome = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    let SupersededPrivateExecution::Discarded { writes, retirement } = outcome else {
        panic!("declaration classified empty")
    };
    assert_eq!(
        roots_before - resident.state.persistent_roots_count(),
        retirement.roots_released
    );
    assert!(writes.declarations);
    assert!(writes.bindings.is_empty());
    assert_eq!(
        writes.compiler_progress,
        SupersededCompilerProgress::Checked
    );
    assert_eq!(retirement.scopes_retired, 1);
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        before
    );
}

#[test]
fn retired_source_refuses_pending_hosts_and_discards_accepted_hosts_without_reconciliation() {
    for (index, accept, reconcile) in [(0, false, false), (1, true, false), (2, true, true)] {
        let (_root, recipe, mut resident) = session(1885 + index);
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        let carrier =
            checked_text_host_carrier(&mut resident, &recipe, &execution, "discardedHost");
        let mut pending = source_action(&mut resident, |resident, settlement| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Visible,
                &execution,
                &carrier,
                HostPayload::Text("value"),
                settlement,
            )
        })
        .unwrap();
        if accept {
            pending.accept().unwrap();
        }
        if reconcile {
            source_action(&mut resident, |resident, _| {
                resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
            })
            .unwrap();
        }
        let public_before = resident.public_visibility_snapshot_in(resident.public_scope());
        let private_before = resident.public_visibility_snapshot_in(execution.private_scope());
        let other_public = resident.mint_notebook_scope_with_lease(None).unwrap();
        let other_before = resident.public_visibility_snapshot_in(other_public.scope());
        let proof = retire(&resident);
        let roots_before = resident.state.persistent_roots_count();
        let result = resident.settle_superseded_private_execution(&execution, &proof);
        if accept {
            let SupersededPrivateExecution::Discarded { writes, retirement } = result.unwrap()
            else {
                panic!("host classified empty")
            };
            assert_eq!(writes.accepted_host_mounts, 1);
            assert_eq!(writes.bindings[0].name, "discardedHost");
            assert_eq!(retirement.scopes_retired, 1);
            assert_eq!(
                roots_before - resident.state.persistent_roots_count(),
                retirement.roots_released
            );
        } else {
            assert!(matches!(
                result,
                Err(SessionError::WorldCellPublicationIncomplete)
            ));
            assert_eq!(
                resident.public_visibility_snapshot_in(execution.private_scope()),
                private_before
            );
            assert!(resident
                .state
                .scope_tree()
                .is_live(execution.private_scope()));
        }
        assert_eq!(
            resident.public_visibility_snapshot_in(other_public.scope()),
            other_before
        );
        assert!(resident.public_source.source_admission().admit().is_err());
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            public_before
        );
    }
}

#[test]
fn retired_source_refuses_stale_epoch_without_mutation() {
    let (_root, _, mut resident) = session(1888);
    let execution = begin_fixture_execution(&mut resident);
    let proof = retire(&resident);
    let before = resident.public_visibility_snapshot_in(execution.private_scope());
    let next = resident
        .state
        .prepare_execution_admission_epoch_advance()
        .unwrap();
    resident
        .state
        .invalidate_execution_admissions_after_owner_transfer(next);
    assert!(matches!(
        resident.settle_superseded_private_execution(&execution, &proof),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.private_scope()),
        before
    );
    assert!(resident
        .state
        .scope_tree()
        .is_live(execution.private_scope()));
    assert!(execution.frozen_intent().is_none());
}

#[test]
fn retired_source_aborts_reserved_prefix_without_completing_it() {
    let (_root, recipe, mut resident) = session(1889);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let checked = check_fixture_cell(
        &mut resident,
        &recipe,
        "unstarted <- pure (41 :: Int)",
        execution.clone(),
        0,
    );
    let (_, compiled, _) = checked.compile_binding(&mut resident, 0);
    let native = compiled
        .certification
        .as_ref()
        .unwrap()
        .checked_execution()
        .unwrap()
        .clone();
    let proof = retire(&resident);
    let public_before = resident.public_visibility_snapshot_in(resident.public_scope());
    let settled = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    let SupersededPrivateExecution::Discarded { writes, retirement } = settled else {
        panic!("reserved program cannot claim empty completed frontier")
    };
    assert_eq!(
        writes.compiler_progress,
        SupersededCompilerProgress::Incomplete
    );
    assert!(writes.bindings.is_empty());
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Started
    );
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    assert_eq!(retirement.scopes_retired, 1);
    assert!(checked
        .prefix
        .start(&resident.state, execution.private_scope(), native)
        .is_err());
    assert!(resident.freeze_private_execution(&execution).is_err());
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        public_before
    );
}

#[test]
fn retired_source_discards_failed_and_cancelled_suffixes_without_losing_prior_writes() {
    for cancel in [false, true] {
        let (_root, recipe, mut resident) = session(1890 + u64::from(cancel));
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        let source = if cancel {
            "prior <- pure (41 :: Int)\nsuffix <- pure (42 :: Int)"
        } else {
            "prior <- pure (41 :: Int)\nsuffix <- (error \"superseded suffix\" >> pure (42 :: Int))"
        };
        let checked = check_fixture_cell(&mut resident, &recipe, source, execution.clone(), 0);
        let (bound, compiled, item) = checked.compile_binding(&mut resident, 0);
        let first = source_action(&mut resident, |resident, settlement| {
            resident.run_bind_with_sites(
                "prior",
                compiled.code(),
                &bound[0],
                item.value_generation().unwrap(),
                settlement,
            )
        })
        .unwrap();
        assert!(matches!(first, ResidentOutcome::Completed { .. }));
        let (bound, compiled, item) = checked.compile_binding(&mut resident, 1);
        let failed = source_action(&mut resident, |resident, settlement| {
            resident.with_invocation_cancel(
                Arc::new(std::sync::atomic::AtomicBool::new(cancel)),
                |resident| {
                    resident.run_bind_with_sites(
                        "suffix",
                        compiled.code(),
                        &bound[0],
                        item.value_generation().unwrap(),
                        settlement,
                    )
                },
            )
        });
        let error = failed.expect_err("the suffix must actually fail or observe cancellation");
        if cancel {
            assert!(
                matches!(&error, ResidentError::Prepared(prepared) if prepared.kind() == crate::session::prepared::PreparedFailureKind::Cancelled),
                "{error:?}"
            );
        } else {
            assert!(
                error.failure_facts().fallback()
                    == crate::failclass::FailureFallback::AuthoredRuntime,
                "{error:?}"
            );
        }
        let proof = retire(&resident);
        let before = resident.public_visibility_snapshot_in(resident.public_scope());
        let settled = resident
            .settle_superseded_private_execution(&execution, &proof)
            .unwrap();
        let SupersededPrivateExecution::Discarded { writes, retirement } = settled else {
            panic!("failed suffix lost prior staged value")
        };
        assert_eq!(
            writes.compiler_progress,
            SupersededCompilerProgress::Incomplete
        );
        assert_eq!(
            writes
                .bindings
                .iter()
                .map(|binding| binding.name.as_str())
                .collect::<Vec<_>>(),
            ["prior"]
        );
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
        assert_eq!(
            execution.checked_progress(),
            PrivateCheckedItemProgress::Started
        );
        assert_eq!(retirement.scopes_retired, 1);
        assert!(execution.completed_values.lock().is_empty());
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            before
        );
        assert!(resident.freeze_private_execution(&execution).is_err());
        assert!(resident
            .settle_superseded_private_execution(&execution, &proof)
            .is_err());
    }
}

fn start_parked_return(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
    source: &str,
) -> (CheckedFixtureCell, ResidentHole) {
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let checked = check_fixture_cell(resident, recipe, source, execution, 0);
    let outcome = run_return_item(resident, &checked, 0);
    (checked, suspended(outcome))
}

fn complete_pure_observation(
    resident: &mut TestSession,
    checked: &CheckedFixtureCell,
    index: usize,
) {
    let item = checked.checked.checked_item(index).unwrap();
    let roots = resident.state.persistent_roots_count();
    source_action(resident, |resident, _| {
        let admission = resident.admit_checked_item(checked.prefix.clone(), item)?;
        adopt_fixture_pure_discard(resident, admission)
    })
    .unwrap();
    assert_eq!(resident.state.persistent_roots_count(), roots);
    assert!(resident.parked_holes().is_empty());
    let execution = checked.prefix.admission().private_execution().unwrap();
    assert!(execution.completed_values.lock().is_empty());
    assert!(matches!(
        execution.capture_checked_return_owner(&resident.state),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::WrongPhase
        ))
    ));
}

fn run_return_item(
    resident: &mut TestSession,
    checked: &CheckedFixtureCell,
    index: usize,
) -> ResidentOutcome {
    let item = checked.checked.checked_item(index).unwrap();
    let admission = source_action(resident, |resident, _| {
        resident.admit_checked_item(checked.prefix.clone(), item)
    })
    .unwrap();
    let turn = turn::consume_cell_program_item(admission.clone()).unwrap();
    source_action(resident, |resident, settlement| match &turn {
        TurnResult::Expr { compiled, .. } => {
            resident.run_discarding_result(compiled.code(), settlement)
        }
        TurnResult::Bind {
            bound, compiled, ..
        } if bound.is_empty() => {
            assert!(admission.item().binders().is_empty());
            resident.run_discarding_result(compiled.code(), settlement)
        }
        TurnResult::Bind {
            bound, compiled, ..
        } if bound.len() == 1 => resident.run_bind_with_sites(
            "retiredReturn",
            compiled.code(),
            &bound[0],
            admission.value_generation().unwrap(),
            settlement,
        ),
        TurnResult::Bind {
            bound, compiled, ..
        } => resident.run_projected_bind_with_sites(
            "retiredReturn",
            compiled.code(),
            bound,
            admission.value_generation().unwrap(),
            settlement,
        ),
        TurnResult::Decl(_) => panic!("return fixture must execute"),
    })
    .unwrap()
}

fn retire_return(
    resident: &TestSession,
    owner: crate::session::RuntimeCheckedReturnOwner,
) -> RuntimeSourceRetirementProof {
    resident
        .public_source
        .original_source()
        .source_admission()
        .fence()
        .unwrap()
        .retire_with_checked_return(NotebookGenerationId::INITIAL.next().unwrap(), Some(owner))
        .unwrap_or_else(|(_, error)| panic!("{error:?}"))
}

#[test]
fn retired_checked_returns_preserve_results_and_discard_unpublished_captures() {
    // An authored function binding retains its value for later presentation. Its
    // immediate result is an opaque capture marker, not a forced Int.
    let ordinary_result = {
        let (_root, recipe, mut resident) =
            session_with_effects(1908, &[tidepool_mcp::sleep_decl()]);
        let execution = begin_fixture_execution(&mut resident);
        let (checked, hole) = start_parked_return(
            &mut resident,
            &recipe,
            execution.clone(),
            "ordinaryResult <- sleep (milliseconds 1) >> pure ((+ 1) :: Int -> Int)",
        );
        let outcome = source_action(&mut resident, |resident, settlement| {
            resident.resume_classified(hole, (), settlement)
        })
        .unwrap();
        let ResidentOutcome::Completed { result, .. } = outcome else {
            panic!("ordinary observation did not complete")
        };
        assert!(
            matches!(result.value(), HaskellValue::Con(tag, fields) if *tag == tidepool_codegen::observation::CLOSURE_SENTINEL && fields.is_empty())
        );
        assert_eq!(execution.completed_values.lock().len(), 1);
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
        result
    };
    let cases = [
        ("returnedObservation <- sleep (milliseconds 1) >> pure ((+ 1) :: Int -> Int)", vec!["returnedObservation"]),
        ("returnedValue <- sleep (milliseconds 1) >> pure (41 :: Int)", vec!["returnedValue"]),
        ("(returnedLeft, returnedRight) <- sleep (milliseconds 1) >> pure (41 :: Int, 42 :: Int)", vec!["returnedLeft", "returnedRight"]),
        ("_ <- sleep (milliseconds 1)", vec![]),
        ("observation0 <- sleep (milliseconds 1) >> pure (41 :: Int)", vec!["observation0"]),
    ];
    for (index, (source, expected_names)) in cases.into_iter().enumerate() {
        let (_root, recipe, mut resident) =
            session_with_effects(1900 + index as u64, &[tidepool_mcp::sleep_decl()]);
        let execution = begin_fixture_execution(&mut resident);
        let (checked, hole) =
            start_parked_return(&mut resident, &recipe, execution.clone(), source);
        let predecessor = checked.prefix.snapshot().world().clone();
        let successor = resident.mint_notebook_scope_with_lease(None).unwrap();
        let before = resident.public_visibility_snapshot_in(resident.public_scope());
        let successor_before = resident.public_visibility_snapshot_in(successor.scope());
        let owner = execution
            .capture_checked_return_owner(&resident.state)
            .unwrap();
        let proof = retire_return(&resident, owner);
        assert!(execution
            .capture_checked_return_owner(&resident.state)
            .is_err());
        let outcome = resident.resume_classified(hole, (), &mut |_| {}).unwrap();
        let ResidentOutcome::SupersededReturn {
            bindings, result, ..
        } = outcome
        else {
            panic!("retired return reported ordinary publication")
        };
        assert_eq!(
            bindings
                .iter()
                .map(|binding| binding.name.as_str())
                .collect::<Vec<_>>(),
            expected_names
        );
        assert_eq!(result.is_some(), expected_names.len() == 1);
        if index == 0 {
            let result = result.as_ref().unwrap();
            assert!(
                matches!((ordinary_result.value(), result.value()), (HaskellValue::Con(before, before_fields), HaskellValue::Con(after, after_fields)) if before == after && before_fields.is_empty() && after_fields.is_empty())
            );
            assert_eq!(result.to_json(), ordinary_result.to_json());
        }
        if index == 1 || index == 4 {
            assert_eq!(result.as_ref().unwrap().to_json(), serde_json::json!(41));
        }
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
        assert!(Arc::ptr_eq(checked.prefix.snapshot().world(), &predecessor));
        assert_eq!(
            execution.checked_progress(),
            PrivateCheckedItemProgress::Started
        );
        assert!(execution.completed_values.lock().is_empty());
        assert!(resident.parked_holes().is_empty());
        assert_eq!(resident.stowed_roots_count(), 0);
        assert!(resident.custody_cleanup.abandoned.lock().is_empty());
        assert_eq!(resident.outstanding_custody(), 0);
        for name in &expected_names {
            assert!(resident
                .state
                .resolve_in(execution.private_scope(), name)
                .is_none());
        }
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            before
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(successor.scope()),
            successor_before
        );
        assert!(resident.public_source.admit_source().is_err());
        assert!(resident.freeze_private_execution(&execution).is_err());
        let settled = resident
            .settle_superseded_private_execution(&execution, &proof)
            .unwrap();
        match settled {
            SupersededPrivateExecution::Empty { .. } => assert!(expected_names.is_empty()),
            SupersededPrivateExecution::Discarded { writes, .. } => {
                assert!(!expected_names.is_empty());
                assert_eq!(
                    writes
                        .bindings
                        .iter()
                        .map(|binding| binding.name.as_str())
                        .collect::<Vec<_>>(),
                    expected_names
                );
                assert_eq!(
                    writes.compiler_progress,
                    SupersededCompilerProgress::Incomplete
                );
            }
        }
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            before
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(successor.scope()),
            successor_before
        );
    }
    for capture_prior in [false, true] {
        completed_prefix_before_retired_return(false, capture_prior);
        completed_prefix_before_retired_return(true, capture_prior);
    }
    completed_observations_without_authored_writes();
}

fn completed_observations_without_authored_writes() {
    let (_root, recipe, mut resident) = session(1953);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let checked = check_fixture_cell(
        &mut resident,
        &recipe,
        "(40 :: Int)\n(41 :: Int)",
        execution.clone(),
        0,
    );
    for index in 0..2 {
        complete_pure_observation(&mut resident, &checked, index);
    }
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 2);
    assert!(execution.completed_values.lock().is_empty());
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Completed
    );
    let before = resident.public_visibility_snapshot_in(resident.public_scope());
    let proof = retire(&resident);
    let settled = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    assert!(
        matches!(settled, SupersededPrivateExecution::Empty { .. }),
        "{settled:?}"
    );
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Completed
    );
    assert!(execution.completed_values.lock().is_empty());
    assert!(!resident
        .state
        .scope_tree()
        .is_live(execution.private_scope()));
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        before
    );
}

fn completed_prefix_before_retired_return(unrun_tail: bool, capture_prior: bool) {
    let (_root, recipe, mut resident) =
        session_with_effects(1951 + u64::from(unrun_tail), &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let source = format!(
        "{}\nsleep (milliseconds 1) >> pure (41 :: Int){}",
        if capture_prior {
            "priorValue <- pure (40 :: Int)"
        } else {
            "(40 :: Int)"
        },
        if unrun_tail {
            "\nlet forbiddenTail = 9 :: Int"
        } else {
            ""
        },
    );
    let checked = check_fixture_cell(&mut resident, &recipe, &source, execution.clone(), 0);
    if capture_prior {
        assert!(matches!(
            run_return_item(&mut resident, &checked, 0),
            ResidentOutcome::Completed { .. }
        ));
    } else {
        complete_pure_observation(&mut resident, &checked, 0);
    }
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
    assert_eq!(
        execution.completed_values.lock().len(),
        usize::from(capture_prior)
    );
    let hole = suspended(run_return_item(&mut resident, &checked, 1));
    let before = resident.public_visibility_snapshot_in(resident.public_scope());
    let owner = execution
        .capture_checked_return_owner(&resident.state)
        .unwrap();
    let proof = retire_return(&resident, owner);
    assert!(matches!(
        resident.resume_classified(hole, (), &mut |_| {}).unwrap(),
        ResidentOutcome::SupersededReturn { bindings, result: None, .. } if bindings.is_empty()
    ));
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Started
    );
    let settled = resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
    let retirement = match settled {
        SupersededPrivateExecution::Empty { retirement } => {
            assert!(
                !unrun_tail && !capture_prior,
                "an unrun suffix or captured binding cannot settle empty"
            );
            retirement
        }
        SupersededPrivateExecution::Discarded { writes, retirement } => {
            assert!(
                unrun_tail || capture_prior,
                "completed bindingless program was classified as discarded"
            );
            assert_eq!(
                writes
                    .bindings
                    .iter()
                    .map(|binding| binding.name.as_str())
                    .collect::<Vec<_>>(),
                if capture_prior {
                    vec!["priorValue"]
                } else {
                    vec![]
                }
            );
            assert!(!writes.declarations);
            assert_eq!(writes.accepted_host_mounts, 0);
            assert_eq!(
                writes.compiler_progress,
                SupersededCompilerProgress::Incomplete
            );
            retirement
        }
    };
    assert_eq!(retirement.scopes_retired, 1);
    if capture_prior {
        assert!(
            retirement.roots_released > 0,
            "prior binding root was retained"
        );
    }
    assert!(execution.completed_values.lock().is_empty());
    assert!(!resident
        .state
        .scope_tree()
        .is_live(execution.private_scope()));
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        before
    );
    assert!(resident
        .state
        .resolve_in(execution.private_scope(), "forbiddenTail")
        .is_none());
}

#[test]
fn retired_checked_return_refuses_sibling_and_unknown_holes_without_consuming() {
    let (_root, recipe, mut resident) = session_with_effects(1904, &[tidepool_mcp::sleep_decl()]);
    let first = begin_fixture_execution(&mut resident);
    let (_, first_hole) = start_parked_return(
        &mut resident,
        &recipe,
        first.clone(),
        "sleep (milliseconds 1)",
    );
    let owner = first.capture_checked_return_owner(&resident.state).unwrap();
    let sibling = begin_fixture_execution(&mut resident);
    let (_, sibling_hole) = start_parked_return(
        &mut resident,
        &recipe,
        sibling.clone(),
        "sleep (milliseconds 1)",
    );
    let parked = resident.state.parked_ids();
    resident
        .capture_checked_return_owner(&first, &first_hole)
        .unwrap()
        .expect("the first checked root retains its return owner");
    resident
        .capture_checked_return_owner(&sibling, &sibling_hole)
        .unwrap()
        .expect("the sibling checked root retains its return owner");
    for (execution, hole) in [(&first, &sibling_hole), (&sibling, &first_hole)] {
        let error = resident
            .capture_checked_return_owner(execution, hole)
            .unwrap_err();
        assert!(
            matches!(
                error,
                ResidentError::Session(SessionError::TransitionRefused(
                    crate::session::SessionTransitionReason::OwnerChanged
                ))
            ),
            "{error:?}"
        );
        assert_eq!(resident.state.parked_ids(), parked);
        assert!(resident
            .public_source
            .original_source()
            .admit_source()
            .is_ok());
    }
    let proof = retire_return(&resident, owner);
    let before = resident
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for hole in [
        sibling_hole.clone(),
        ResidentHole::plain("not-an-issued-hole".to_owned()),
    ] {
        assert!(matches!(
            resident.resume_classified(hole, (), &mut |_| {}),
            Err(ResidentResumeError::Rejected(_))
        ));
        assert_eq!(
            resident.parked_holes(),
            before.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }
    assert!(matches!(
        resident
            .resume_classified(first_hole, (), &mut |_| {})
            .unwrap(),
        ResidentOutcome::SupersededReturn { .. }
    ));
    assert!(matches!(
        resident.resume_classified(sibling_hole.clone(), (), &mut |_| {}),
        Err(ResidentResumeError::Rejected(_))
    ));
    assert_eq!(resident.parked_holes(), vec![sibling_hole.cont_id()]);
    assert!(
        resident
            .settle_superseded_private_execution(&sibling, &proof)
            .is_err(),
        "a rejected return still owns its affine completion"
    );
    assert!(resident.abort_continuation(sibling_hole.cont_id()).is_ok());
    assert!(resident.parked_holes().is_empty());
    resident
        .settle_superseded_private_execution(&first, &proof)
        .unwrap();
    assert!(matches!(
        resident
            .settle_superseded_private_execution(&sibling, &proof)
            .unwrap(),
        SupersededPrivateExecution::Discarded { .. }
    ));
}

#[test]
fn source_retirement_without_selected_return_does_not_authorize_capture() {
    let (_root, recipe, mut resident) = session_with_effects(1905, &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    let (_, hole) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        "sleep (milliseconds 1)",
    );
    let proof = retire(&resident);
    assert!(matches!(
        resident.resume_classified(hole.clone(), (), &mut |_| {}),
        Err(ResidentResumeError::Rejected(_))
    ));
    assert_eq!(resident.parked_holes(), vec![hole.cont_id()]);
    assert!(matches!(
        resident.resume_classified(hole.clone(), (), &mut |_| {}),
        Err(ResidentResumeError::Rejected(_))
    ));
    assert!(
        resident
            .settle_superseded_private_execution(&execution, &proof)
            .is_err(),
        "a rejected return must be aborted before private retirement"
    );
    assert!(resident.abort_continuation(hole.cont_id()).is_ok());
    assert!(resident.parked_holes().is_empty());
    assert!(matches!(
        resident
            .settle_superseded_private_execution(&execution, &proof)
            .unwrap(),
        SupersededPrivateExecution::Discarded { .. }
    ));
}

#[test]
fn selected_return_survives_same_item_reparking_without_authorizing_tail() {
    let (_root, recipe, mut resident) = session_with_effects(1906, &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    let (checked, hole) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        "sleep (milliseconds 1) >> sleep (milliseconds 2)\nlet forbiddenTail = 9 :: Int",
    );
    let owner = execution
        .capture_checked_return_owner(&resident.state)
        .unwrap();
    let proof = retire_return(&resident, owner);
    let original = resident.parked_program_provenance(&hole).unwrap();
    let second = suspended(resident.resume_classified(hole, (), &mut |_| {}).unwrap());
    assert!(Arc::ptr_eq(
        &original,
        &resident.parked_program_provenance(&second).unwrap()
    ));
    assert!(
        matches!(resident.resume_classified(second, (), &mut |_| {}).unwrap(), ResidentOutcome::SupersededReturn { bindings, result: None, .. } if bindings.is_empty())
    );
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    assert!(resident
        .admit_checked_item(
            checked.prefix.clone(),
            checked.checked.checked_item(1).unwrap()
        )
        .is_err());
    assert!(resident
        .state
        .resolve_in(execution.private_scope(), "forbiddenTail")
        .is_none());
    assert!(
        matches!(resident.settle_superseded_private_execution(&execution, &proof).unwrap(), SupersededPrivateExecution::Discarded { writes, .. } if writes.bindings.is_empty() && writes.compiler_progress == SupersededCompilerProgress::Incomplete)
    );
}

#[test]
fn refused_source_retirement_cannot_seal_selected_return() {
    let (_root, recipe, mut resident) = session_with_effects(1907, &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    let (_, hole) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        "sleep (milliseconds 1)",
    );
    let selected = execution
        .capture_checked_return_owner(&resident.state)
        .unwrap();
    let original = resident.public_source.original_source().clone();
    let claim = original.admit_source().unwrap();
    let fence = original.source_admission().fence().unwrap();
    let (fence, _) = fence
        .retire_with_checked_return(
            NotebookGenerationId::INITIAL.next().unwrap(),
            Some(selected),
        )
        .expect_err("live admitted source work prevents retirement");
    drop(claim);
    fence.reopen(&original).unwrap();
    assert!(matches!(
        source_action(&mut resident, |resident, settlement| resident
            .resume_classified(hole, (), settlement))
        .unwrap(),
        ResidentOutcome::CompletedWithoutResult { .. }
    ));
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Completed
    );
}

#[test]
fn completed_selected_item_cannot_retire_source_or_grant_another_item() {
    let (_root, recipe, mut resident) = session_with_effects(1909, &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    let (checked, hole) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        "sleep (milliseconds 1)",
    );
    let selected = execution
        .capture_checked_return_owner(&resident.state)
        .unwrap();
    source_action(&mut resident, |resident, settlement| {
        resident.resume_classified(hole, (), settlement)
    })
    .unwrap();
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
    let original = resident.public_source.original_source().clone();
    let fence = original.source_admission().fence().unwrap();
    let (fence, _) = fence
        .retire_with_checked_return(
            NotebookGenerationId::INITIAL.next().unwrap(),
            Some(selected),
        )
        .expect_err("completed item cannot authorize source retirement");
    assert!(
        original.admit_source().is_err(),
        "refusal keeps the source fenced"
    );
    fence.reopen(&original).unwrap();
    assert!(original.admit_source().is_ok());
    assert_eq!(
        execution.checked_progress(),
        PrivateCheckedItemProgress::Completed
    );
}

#[test]
fn source_retirement_contender_wins_before_reentry_without_consuming_hole() {
    let (_root, recipe, mut resident) = session_with_effects(1910, &[tidepool_mcp::sleep_decl()]);
    let execution = begin_fixture_execution(&mut resident);
    let (checked, hole) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        "sleep (milliseconds 1)",
    );
    let before = checked.prefix.snapshot();
    let admission = checked.prefix.pause_next_reentry();
    let original = resident.public_source.original_source().clone();
    let contender = std::thread::spawn(move || {
        admission.wait_until_reentry();
        let proof = original
            .source_admission()
            .fence()
            .unwrap()
            .retire(NotebookGenerationId::INITIAL.next().unwrap())
            .unwrap_or_else(|(_, error)| panic!("{error:?}"));
        admission.release();
        proof
    });
    let outcome = resident.resume_classified(hole.clone(), (), &mut |_| {});
    let proof = contender.join().unwrap();
    assert!(
        matches!(outcome, Err(ResidentResumeError::Rejected(_))),
        "retirement before admission must reject before consuming the native frame: {outcome:?}"
    );
    assert_eq!(resident.parked_holes(), vec![hole.cont_id()]);
    assert!(Arc::ptr_eq(&before, &checked.prefix.snapshot()));
    assert!(matches!(
        resident.settle_superseded_private_execution(&execution, &proof),
        Err(SessionError::WorldCellPublicationIncomplete)
    ));
    assert!(resident.abort_continuation(hole.cont_id()).is_ok());
    assert!(resident.parked_holes().is_empty());
    resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
}

fn child_session(id: u64) -> (tempfile::TempDir, Arc<InputRecipe>, TestSession) {
    session_with_effects_and_imports(
        id,
        &[
            tidepool_mcp::resource_scopes_decl(),
            tidepool_mcp::green_decl(),
            tidepool_mcp::sleep_decl(),
        ],
        "qualified Tidepool.Scope as Scope",
    )
}

fn child_hole(resident: &TestSession, outcome: ResidentOutcome, constructor: &str) -> ResidentHole {
    let ResidentOutcome::Suspended { hole, request, .. } = outcome else {
        panic!("expected {constructor}, got {outcome:?}");
    };
    assert_eq!(
        request_constructor(&request, resident.data_con_table())
            .rsplit('.')
            .next()
            .unwrap(),
        constructor
    );
    hole
}

fn unchecked_scope_entry(resident: &mut TestSession, recipe: &InputRecipe) -> RootCustody {
    let source = format!(
        "let uncheckedEntry :: Int -> Eff {} Int\n    uncheckedEntry _ =\n{}",
        recipe.row,
        include_str!("../fixtures/checked-child-scope.hs")
            .lines()
            .map(|line| format!("      {line}\n"))
            .collect::<String>(),
    );
    let execution = begin_fixture_execution(resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (binders, compiled, admission) =
        compile_checked_binding(resident, recipe, &source, execution.clone());
    assert_eq!(binders.len(), 1);
    assert!(matches!(
        source_action(resident, |resident, settlement| resident
            .run_bind_with_sites(
                "uncheckedEntry",
                compiled.code(),
                &binders[0],
                admission.value_generation().unwrap(),
                settlement,
            ))
        .unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    publish_checked_fixture(resident, &execution, 1);
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(execution.private_scope());
    resident
        .retain_visible_binding_custody("uncheckedEntry")
        .unwrap()
        .unwrap()
}

#[test]
fn unchecked_return_selection_authenticates_private_owner_and_callback_parent() {
    let (_root, recipe, mut resident) = child_session(1952);
    let entry = unchecked_scope_entry(&mut resident, &recipe);
    let execution = begin_fixture_execution(&mut resident);
    let sibling = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.run_protocol_entry_borrowed(&entry, 0, RealmId::ROOT, None, settlement)
    })
    .unwrap();
    let parent = child_hole(&resident, outcome, "ScopeRunWith");
    let parked = resident.state.parked_ids();
    assert!(resident
        .capture_checked_return_owner(&execution, &parent)
        .unwrap()
        .is_none());
    for (owner, hole) in [
        (&sibling, parent.clone()),
        (&execution, ResidentHole::plain("unissued-unchecked-return")),
    ] {
        assert!(resident.capture_checked_return_owner(owner, &hole).is_err());
        assert_eq!(resident.state.parked_ids(), parked);
    }
    let callback = resident
        .capture_child_callback(&parent, RealmId::ROOT, ChildBorrowKind::SynchronousScope)
        .unwrap()
        .unwrap();
    let realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 17, realm, &mut |_| {})
        .unwrap();
    let child = child_hole(&resident, outcome, "SleepWith");
    assert!(resident
        .capture_checked_return_owner(&execution, &child)
        .unwrap()
        .is_none());
    assert!(resident.abort_continuation(parent.cont_id()).is_ok());
    let parked = resident.state.parked_ids();
    assert!(matches!(
        resident.capture_checked_return_owner(&execution, &child),
        Err(ResidentError::Session(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::WrongPhase
        )))
    ));
    assert_eq!(resident.state.parked_ids(), parked);
    assert!(resident
        .public_source
        .original_source()
        .admit_source()
        .is_ok());
    assert!(resident.abort_continuation(child.cont_id()).is_ok());
    resident.close_realm(realm);
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.run_protocol_entry_borrowed(&entry, 0, RealmId::ROOT, None, settlement)
    })
    .unwrap();
    let parent = child_hole(&resident, outcome, "ScopeRunWith");
    assert!(resident
        .capture_checked_return_owner(&execution, &parent)
        .unwrap()
        .is_none());
    let proof = retire(&resident);
    let parked = resident.state.parked_ids();
    assert!(resident
        .capture_checked_return_owner(&execution, &parent)
        .is_err());
    assert_eq!(resident.state.parked_ids(), parked);
    assert!(resident.abort_continuation(parent.cont_id()).is_ok());
    for execution in [execution, sibling] {
        assert!(matches!(
            resident
                .settle_superseded_private_execution(&execution, &proof)
                .unwrap(),
            SupersededPrivateExecution::Empty { .. }
        ));
    }
}

#[test]
fn unchecked_return_selection_refuses_frozen_execution_and_stale_epoch() {
    let (_root, recipe, mut resident) = child_session(1953);
    let entry = unchecked_scope_entry(&mut resident, &recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.run_protocol_entry_borrowed(&entry, 0, RealmId::ROOT, None, settlement)
    })
    .unwrap();
    let parent = child_hole(&resident, outcome, "ScopeRunWith");
    assert!(resident
        .capture_checked_return_owner(&execution, &parent)
        .unwrap()
        .is_none());
    let parked = resident.state.parked_ids();
    let _frozen = resident.freeze_private_execution(&execution).unwrap();
    assert!(resident
        .capture_checked_return_owner(&execution, &parent)
        .is_err());
    assert_eq!(resident.state.parked_ids(), parked);
    let next = resident
        .state
        .prepare_execution_admission_epoch_advance()
        .unwrap();
    resident
        .state
        .invalidate_execution_admissions_after_owner_transfer(next);
    assert!(matches!(
        resident.capture_checked_return_owner(&execution, &parent),
        Err(ResidentError::Session(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        )))
    ));
    assert_eq!(resident.state.parked_ids(), parked);
    assert!(resident.abort_continuation(parent.cont_id()).is_ok());
}

#[test]
fn scope_child_reentry_preserves_root_and_resuspends_after_retirement() {
    let (_root, recipe, mut resident) = child_session(1940);
    let execution = begin_fixture_execution(&mut resident);
    let (checked, parent) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        include_str!("../fixtures/checked-child-scope.hs"),
    );
    let parent_realm = resident.parked_realm(&parent).unwrap();
    let callback = resident
        .capture_child_callback(&parent, parent_realm, ChildBorrowKind::SynchronousScope)
        .unwrap()
        .unwrap();
    let before = resident.state.parked_ids();
    assert!(matches!(
        resident.run_rooted_entry_borrowed(
            "wrong generic route",
            &callback,
            17,
            RealmId::fresh(),
            None,
            &mut |_| {}
        ),
        Err(ResidentError::UnauthenticatedChildCallback)
    ));
    assert_eq!(resident.state.parked_ids(), before);
    let realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 17, realm, &mut |_| {})
        .unwrap();
    let first = child_hole(&resident, outcome, "SleepWith");
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    assert!(resident.parked_realm(&parent).is_some());
    let owner = resident
        .capture_checked_return_owner(&execution, &first)
        .unwrap()
        .expect("the checked scope child selects its root return");
    let proof = retire_return(&resident, owner);
    let outcome = resident.resume_classified(first, (), &mut |_| {}).unwrap();
    let second = child_hole(&resident, outcome, "SleepWith");
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    let outcome = resident.resume_classified(second, (), &mut |_| {}).unwrap();
    let done = child_hole(&resident, outcome, "ScopeDoneWith");
    assert!(matches!(
        resident.resume_classified(done, (), &mut |_| {}).unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    assert!(resident.parked_realm(&parent).is_some());
    let result = resident
        .resume_classified(
            parent,
            (Ok::<(), String>(()), Ok::<(), String>(())),
            &mut |_| {},
        )
        .unwrap();
    assert!(matches!(result, ResidentOutcome::SupersededReturn { .. }));
    assert!(execution
        .capture_checked_return_owner(&resident.state)
        .is_err());
    resident.close_realm(realm);
    resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
}

#[test]
fn stale_scope_callback_refuses_before_body_and_disposes_custody() {
    let (_root, recipe, mut resident) = child_session(1941);
    let execution = begin_fixture_execution(&mut resident);
    let (_checked, parent) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        include_str!("../fixtures/checked-child-scope.hs"),
    );
    let parent_realm = resident.parked_realm(&parent).unwrap();
    let callback = resident
        .capture_child_callback(&parent, parent_realm, ChildBorrowKind::SynchronousScope)
        .unwrap()
        .unwrap();
    let retained = resident.outstanding_custody();
    assert!(resident.abort_continuation(parent.cont_id()).is_ok());
    let before = resident.state.parked_ids();
    let error = resident
        .run_scoped_child_entry(callback, 17, RealmId::fresh(), &mut |_| {})
        .unwrap_err();
    assert!(
        matches!(
            error,
            ResidentError::Session(SessionError::TransitionRefused(
                crate::session::SessionTransitionReason::WrongPhase
            ))
        ),
        "{error:?}"
    );
    assert_eq!(
        resident.state.parked_ids(),
        before,
        "no child body ran or parked"
    );
    assert_eq!(
        resident.outstanding_custody(),
        retained - 1,
        "refused callback custody is disposed"
    );
}

#[test]
fn green_child_runs_in_completed_parent_window_but_cannot_capture_reload() {
    for trailing in [false, true] {
        let (_root, recipe, mut resident) = child_session(1942 + u64::from(trailing));
        let execution = begin_fixture_execution(&mut resident);
        let source = format!(
            "{}{}",
            include_str!("../fixtures/checked-child-green.hs"),
            if trailing {
                "sleep (milliseconds 1)"
            } else {
                ""
            }
        );
        let (checked, parent) =
            start_parked_return(&mut resident, &recipe, execution.clone(), &source);
        let parent_realm = resident.parked_realm(&parent).unwrap();
        let callback = resident
            .capture_child_callback(&parent, parent_realm, ChildBorrowKind::GreenThread)
            .unwrap()
            .unwrap();
        let selected = resident
            .capture_checked_return_owner(&execution, &parent)
            .unwrap()
            .expect("the checked parent selects its return");
        assert!(matches!(
            source_action(&mut resident, |resident, settlement| resident
                .resume_classified(parent, 73_i64, settlement))
            .unwrap(),
            ResidentOutcome::CompletedWithoutResult { .. }
        ));
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
        assert!(
            execution
                .capture_checked_return_owner(&resident.state)
                .is_err(),
            "completed item cannot authorize reload"
        );
        let original = resident.public_source.original_source().clone();
        let fence = original.source_admission().fence().unwrap();
        let (fence, _) = fence
            .retire_with_checked_return(
                NotebookGenerationId::INITIAL.next().unwrap(),
                Some(selected),
            )
            .expect_err("live child item identity does not preserve root completion authority");
        assert!(
            original.admit_source().is_err(),
            "refusal preserves the same fenced source"
        );
        fence.reopen(&original).unwrap();
        let realm = RealmId::fresh();
        let outcome = resident
            .run_scoped_child_entry(callback, 73, realm, &mut |_| {})
            .unwrap();
        let first = child_hole(&resident, outcome, "SleepWith");
        assert!(resident
            .capture_checked_return_owner(&execution, &first)
            .is_err());
        let outcome = resident
            .resume_classified(first.clone(), (), &mut |_| {})
            .unwrap();
        let second = child_hole(&resident, outcome, "SleepWith");
        if trailing {
            let next = checked.checked.checked_item(1).unwrap();
            source_action(&mut resident, |resident, _| {
                resident.admit_checked_item(checked.prefix.clone(), next)
            })
            .unwrap();
            let before = resident.state.parked_ids();
            assert!(matches!(
                resident.resume_classified(second.clone(), (), &mut |_| {}),
                Err(ResidentResumeError::Rejected(_))
            ));
            assert_eq!(resident.state.parked_ids(), before);
            assert!(execution
                .capture_checked_return_owner(&resident.state)
                .is_err());
            assert!(resident.abort_continuation(second.cont_id()).is_ok());
        } else {
            let outcome = resident.resume_classified(second, (), &mut |_| {}).unwrap();
            let done = child_hole(&resident, outcome, "AsyncDoneWith");
            assert!(matches!(
                resident.resume_classified(done, (), &mut |_| {}).unwrap(),
                ResidentOutcome::Completed { .. }
            ));
            assert!(execution
                .capture_checked_return_owner(&resident.state)
                .is_err());
        }
        resident.close_realm(realm);
    }
}

#[test]
fn green_spawn_await_retired_return_keeps_root_parked_through_child_completion() {
    let (_root, recipe, mut resident) = child_session(1944);
    let execution = begin_fixture_execution(&mut resident);
    let (checked, parent) = start_parked_return(
        &mut resident,
        &recipe,
        execution.clone(),
        include_str!("../fixtures/checked-child-green-await.hs"),
    );
    let parent_realm = resident.parked_realm(&parent).unwrap();
    let callback = resident
        .capture_child_callback(&parent, parent_realm, ChildBorrowKind::GreenThread)
        .unwrap()
        .unwrap();
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.resume_classified(parent, 73_i64, settlement)
    })
    .unwrap();
    let awaiting = child_hole(&resident, outcome, "AsyncJoinAnyWith");
    let realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 73, realm, &mut |_| {})
        .unwrap();
    let first = child_hole(&resident, outcome, "SleepWith");
    let owner = resident
        .capture_checked_return_owner(&execution, &first)
        .unwrap()
        .expect("the checked green child selects its parked root return");
    let proof = retire_return(&resident, owner);
    let outcome = resident.resume_classified(first, (), &mut |_| {}).unwrap();
    let second = child_hole(&resident, outcome, "SleepWith");
    let outcome = resident.resume_classified(second, (), &mut |_| {}).unwrap();
    let done = child_hole(&resident, outcome, "AsyncDoneWith");
    assert!(matches!(
        resident.resume_classified(done, (), &mut |_| {}).unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 0);
    assert!(resident.parked_realm(&awaiting).is_some());
    assert!(matches!(
        resident
            .resume_classified(awaiting, 73_i64, &mut |_| {})
            .unwrap(),
        ResidentOutcome::SupersededReturn { .. }
    ));
    resident.close_realm(realm);
    resident
        .settle_superseded_private_execution(&execution, &proof)
        .unwrap();
}

#[test]
fn nested_scope_and_green_callbacks_preserve_effective_root_ancestry() {
    for green_first in [false, true] {
        let (_root, recipe, mut resident) = child_session(1945 + u64::from(green_first));
        let execution = begin_fixture_execution(&mut resident);
        let source = if green_first {
            include_str!("../fixtures/checked-child-green-scope.hs")
        } else {
            include_str!("../fixtures/checked-child-scope-green.hs")
        };
        let (checked, parent) =
            start_parked_return(&mut resident, &recipe, execution.clone(), source);
        let parent_realm = resident.parked_realm(&parent).unwrap();
        let first_kind = if green_first {
            ChildBorrowKind::GreenThread
        } else {
            ChildBorrowKind::SynchronousScope
        };
        let callback = resident
            .capture_child_callback(&parent, parent_realm, first_kind)
            .unwrap()
            .unwrap();
        if green_first {
            assert!(matches!(
                source_action(&mut resident, |resident, settlement| resident
                    .resume_classified(parent.clone(), 73_i64, settlement))
                .unwrap(),
                ResidentOutcome::CompletedWithoutResult { .. }
            ));
        }
        let first_realm = RealmId::fresh();
        let outcome = resident
            .run_scoped_child_entry(callback, 73, first_realm, &mut |_| {})
            .unwrap();
        let middle = child_hole(
            &resident,
            outcome,
            if green_first {
                "ScopeRunWith"
            } else {
                "AsyncSpawnWith"
            },
        );
        let second_kind = if green_first {
            ChildBorrowKind::SynchronousScope
        } else {
            ChildBorrowKind::GreenThread
        };
        let callback = resident
            .capture_child_callback(&middle, first_realm, second_kind)
            .unwrap()
            .unwrap();
        let scope_done = if !green_first {
            let outcome = resident
                .resume_classified(middle, 74_i64, &mut |_| {})
                .unwrap();
            Some(child_hole(&resident, outcome, "ScopeDoneWith"))
        } else {
            None
        };
        let second_realm = RealmId::fresh();
        let outcome = resident
            .run_scoped_child_entry(callback, 74, second_realm, &mut |_| {})
            .unwrap();
        let sleeping = child_hole(&resident, outcome, "SleepWith");
        if let Some(done) = scope_done {
            resident.close_realm(first_realm);
            assert!(resident.parked_realm(&done).is_none());
            assert!(matches!(
                source_action(&mut resident, |resident, settlement| resident
                    .resume_classified(
                        parent,
                        (Ok::<(), String>(()), Ok::<(), String>(())),
                        settlement
                    ))
                .unwrap(),
                ResidentOutcome::CompletedWithoutResult { .. }
            ));
        }
        assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
        assert!(execution
            .capture_checked_return_owner(&resident.state)
            .is_err());
        let outcome = resident
            .resume_classified(sleeping, (), &mut |_| {})
            .unwrap();
        let done = child_hole(
            &resident,
            outcome,
            if green_first {
                "ScopeDoneWith"
            } else {
                "AsyncDoneWith"
            },
        );
        assert!(matches!(
            resident.resume_classified(done, (), &mut |_| {}).unwrap(),
            ResidentOutcome::Completed { .. }
        ));
        resident.close_realm(second_realm);
        resident.close_realm(first_realm);
    }
}

#[test]
fn stale_child_cannot_resume_or_issue_a_descendant_after_immediate_parent_retirement() {
    let (_root, recipe, mut resident) = child_session(1947);
    let execution = begin_fixture_execution(&mut resident);
    let (_checked, parent) = start_parked_return(
        &mut resident,
        &recipe,
        execution,
        include_str!("../fixtures/checked-child-green-nested-scopes.hs"),
    );
    let parent_realm = resident.parked_realm(&parent).unwrap();
    let callback = resident
        .capture_child_callback(&parent, parent_realm, ChildBorrowKind::GreenThread)
        .unwrap()
        .unwrap();
    source_action(&mut resident, |resident, settlement| {
        resident.resume_classified(parent, 73_i64, settlement)
    })
    .unwrap();
    let first_realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 73, first_realm, &mut |_| {})
        .unwrap();
    let middle = child_hole(&resident, outcome, "ScopeRunWith");
    let callback = resident
        .capture_child_callback(&middle, first_realm, ChildBorrowKind::SynchronousScope)
        .unwrap()
        .unwrap();
    let second_realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 74, second_realm, &mut |_| {})
        .unwrap();
    let nested = child_hole(&resident, outcome, "ScopeRunWith");
    assert!(resident.abort_continuation(middle.cont_id()).is_ok());
    let before = resident.state.parked_ids();
    let custody = resident.outstanding_custody();
    assert!(
        resident
            .capture_child_callback(&nested, second_realm, ChildBorrowKind::SynchronousScope)
            .is_err(),
        "stale issuing custody must not be replaced by new parent coordinates"
    );
    assert_eq!(resident.outstanding_custody(), custody);
    assert!(matches!(
        resident.resume_classified(
            nested.clone(),
            (Ok::<(), String>(()), Ok::<(), String>(())),
            &mut |_| {}
        ),
        Err(ResidentResumeError::Rejected(_))
    ));
    assert_eq!(resident.state.parked_ids(), before);
    let payload = resident
        .live_payload_handle_owned_by(nested.cont_id(), second_realm)
        .unwrap()
        .expect("refused descendant capture left its payload untaken");
    drop(payload);
    resident.close_realm(second_realm);
    resident.close_realm(first_realm);
}

#[test]
fn child_post_native_refusal_releases_result_and_unclassified_frame_custody() {
    for completed in [false, true] {
        let (_root, recipe, mut resident) = child_session(1948 + u64::from(completed));
        let execution = begin_fixture_execution(&mut resident);
        let (checked, parent) = start_parked_return(
            &mut resident,
            &recipe,
            execution.clone(),
            include_str!("../fixtures/checked-child-scope.hs"),
        );
        let parent_realm = resident.parked_realm(&parent).unwrap();
        let parent_roots = resident.state.persistent_roots_count();
        let parent_handles = resident.state.value_handle_count();
        let callback = resident
            .capture_child_callback(&parent, parent_realm, ChildBorrowKind::SynchronousScope)
            .unwrap()
            .unwrap();
        let realm = RealmId::fresh();
        let mut callback = Some(callback);
        let done = if completed {
            let outcome = resident
                .run_scoped_child_entry(callback.take().unwrap(), 73, realm, &mut |_| {})
                .unwrap();
            let first = child_hole(&resident, outcome, "SleepWith");
            let outcome = resident.resume_classified(first, (), &mut |_| {}).unwrap();
            let second = child_hole(&resident, outcome, "SleepWith");
            let outcome = resident.resume_classified(second, (), &mut |_| {}).unwrap();
            Some(child_hole(&resident, outcome, "ScopeDoneWith"))
        } else {
            None
        };
        let admission = checked.prefix.pause_next_child_completion();
        let original = resident.public_source.original_source().clone();
        let contender = std::thread::spawn(move || {
            admission.wait_until_completion();
            let proof = original
                .source_admission()
                .fence()
                .unwrap()
                .retire(NotebookGenerationId::INITIAL.next().unwrap())
                .unwrap_or_else(|(_, error)| panic!("{error:?}"));
            admission.release();
            proof
        });
        if let Some(done) = done {
            let result = resident.resume_classified(done, (), &mut |_| {});
            assert!(
                matches!(result, Err(ResidentResumeError::Consumed(_))),
                "{result:?}"
            );
        } else {
            let result =
                resident.run_scoped_child_entry(callback.take().unwrap(), 73, realm, &mut |_| {});
            assert!(
                matches!(
                    result,
                    Err(ResidentError::Session(SessionError::SourceAdmission(_)))
                ),
                "{result:?}"
            );
        }
        let proof = contender.join().unwrap();
        resident.outstanding_custody();
        assert_eq!(
            resident.parked_holes(),
            vec![parent.cont_id()],
            "new native frame was aborted and consumed old child hole retired"
        );
        assert_eq!(resident.state.parked_count(), 1);
        assert_eq!(
            resident.state.value_handle_count(),
            parent_handles,
            "post-native result/callback handles were released"
        );
        assert_eq!(
            resident.state.persistent_roots_count(),
            parent_roots - 1,
            "the taken parent payload and post-native result/frame roots were released"
        );
        assert!(execution
            .capture_checked_return_owner(&resident.state)
            .is_err());
        assert!(resident.abort_continuation(parent.cont_id()).is_ok());
        resident.close_realm(realm);
        resident
            .settle_superseded_private_execution(&execution, &proof)
            .unwrap();
    }
}

#[test]
fn stale_green_requester_cannot_capture_a_later_parked_root() {
    let (_root, recipe, mut resident) = child_session(1950);
    let execution = begin_fixture_execution(&mut resident);
    let source = format!(
        "{}later <- sleep (milliseconds 1) >> pure (42 :: Int)",
        include_str!("../fixtures/checked-child-green.hs")
    );
    let (checked, parent) = start_parked_return(&mut resident, &recipe, execution.clone(), &source);
    let realm = resident.parked_realm(&parent).unwrap();
    let callback = resident
        .capture_child_callback(&parent, realm, ChildBorrowKind::GreenThread)
        .unwrap()
        .unwrap();
    source_action(&mut resident, |resident, settlement| {
        resident.resume_classified(parent, 73_i64, settlement)
    })
    .unwrap();
    let child_realm = RealmId::fresh();
    let outcome = resident
        .run_scoped_child_entry(callback, 73, child_realm, &mut |_| {})
        .unwrap();
    let child = child_hole(&resident, outcome, "SleepWith");
    let (bound, compiled, admission) = checked.compile_binding(&mut resident, 1);
    let outcome = source_action(&mut resident, |resident, settlement| {
        resident.run_bind_with_sites(
            "later",
            compiled.code(),
            &bound[0],
            admission.value_generation().unwrap(),
            settlement,
        )
    })
    .unwrap();
    let later = child_hole(&resident, outcome, "SleepWith");
    let before = resident.state.parked_ids();
    let snapshot = checked.prefix.snapshot();
    let error = resident
        .capture_checked_return_owner(&execution, &child)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ResidentError::Session(SessionError::TransitionRefused(
                crate::session::SessionTransitionReason::WrongPhase
            ))
        ),
        "{error:?}"
    );
    assert_eq!(resident.state.parked_ids(), before);
    assert!(Arc::ptr_eq(&snapshot, &checked.prefix.snapshot()));
    assert!(
        resident
            .public_source
            .original_source()
            .admit_source()
            .is_ok(),
        "refusal did not fence the source"
    );
    let _current = resident
        .capture_checked_return_owner(&execution, &later)
        .expect("the exact later root remains capturable")
        .expect("the exact later root has a checked return");
    source_action(&mut resident, |resident, settlement| {
        resident.resume_classified(later, (), settlement)
    })
    .unwrap();
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 2);
    assert!(resident
        .capture_checked_return_owner(&execution, &child)
        .is_err());
    let before = resident.state.parked_ids();
    assert!(matches!(
        resident.resume_classified(child.clone(), (), &mut |_| {}),
        Err(ResidentResumeError::Rejected(_))
    ));
    assert_eq!(resident.state.parked_ids(), before);
    assert!(resident.abort_continuation(child.cont_id()).is_ok());
    resident.close_realm(child_realm);
}

#[test]
fn retired_source_host_cleanup_requires_exact_execution_and_reaps_unwind_drops() {
    let (_root, recipe, mut resident) = session(1898);
    let first = begin_fixture_execution(&mut resident);
    let second = begin_fixture_execution(&mut resident);
    let mut mounted = Vec::new();
    for (execution, name) in [
        (&first, "firstCleanupInput"),
        (&second, "secondCleanupInput"),
    ] {
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        let carrier = checked_text_host_carrier(&mut resident, &recipe, execution, name);
        let binding = SessionVarId::from_extract(carrier.binding().unwrap().var_id);
        let lease = source_action(&mut resident, |resident, settlement| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Visible,
                execution,
                &carrier,
                HostPayload::Text("retained cleanup"),
                settlement,
            )
        })
        .unwrap();
        drop(carrier);
        mounted.push((lease, binding));
    }
    let (mut second_lease, second_binding) = mounted.pop().unwrap();
    let (first_lease, first_binding) = mounted.pop().unwrap();
    assert_eq!(first.pending_host_count(), 1);
    assert_eq!(second.pending_host_count(), 1);
    let first_stamp = first_lease.owner_stamp().clone();
    let second_stamp = second_lease.owner_stamp().clone();
    let _proof = retire(&resident);
    let before_first = resident.public_visibility_snapshot_in(first.private_scope());
    let before_second = resident.public_visibility_snapshot_in(second.private_scope());
    let result = resident
        .with_cleanup_owner(first.session(), &first_stamp, |cleanup| {
            cleanup.retire_private_host_binding_lease(&first, &mut second_lease)
        })
        .unwrap();
    assert!(matches!(result, Err(ResidentError::CleanupOwnerMismatch)));
    assert!(second_lease.write().is_some());
    assert_eq!(first.pending_host_count(), 1);
    assert_eq!(second.pending_host_count(), 1);
    assert_eq!(
        resident.public_visibility_snapshot_in(first.private_scope()),
        before_first
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(second.private_scope()),
        before_second
    );
    resident
        .with_cleanup_owner(second.session(), &second_stamp, |cleanup| {
            cleanup.retire_private_host_binding_lease(&second, &mut second_lease)
        })
        .unwrap()
        .unwrap();
    assert!(second_lease.write().is_none());
    assert_eq!(second.pending_host_count(), 0);
    assert!(resident.state.bindings().get(second_binding).is_none());
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = resident.with_cleanup_owner(first.session(), &first_stamp, move |_| {
            drop(first_lease);
            panic!("drop authentic source-retired host custody during cleanup");
        });
    }));
    assert!(unwind.is_err());
    assert_eq!(first.pending_host_count(), 0);
    assert!(resident.state.bindings().get(first_binding).is_none());
    assert!(resident
        .custody_cleanup
        .private_host_bindings
        .lock()
        .is_empty());
    assert!(first
        .original_source()
        .unwrap()
        .with_open_source_admission(|| ())
        .is_err());
}

#[test]
fn private_host_epoch_budget_preserves_native_and_binding_rollback() {
    for remaining in [1, 2, 3] {
        let (_root, recipe, mut resident) = session(1900 + remaining);
        let anticipated = resident
            .state
            .exhaust_next_scope_public_visibility_budget(remaining);
        let execution = begin_fixture_execution(&mut resident);
        let scope = execution.private_scope();
        assert_eq!(
            scope, anticipated,
            "budget premise must precede real issuance"
        );
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: scope,
                ..resident.public_context()
            })
            .unwrap();
        let carrier =
            checked_text_host_carrier(&mut resident, &recipe, &execution, "epochBudgetInput");
        let binding = SessionVarId::from_extract(carrier.binding().unwrap().var_id);
        let before = resident.public_visibility_snapshot_in(scope).unwrap();
        assert_eq!(before.epoch, u64::MAX - remaining);
        let selected = |resident: &TestSession| {
            resident
                .state
                .bindings()
                .selected_source_instances_in(resident.state.scope_tree(), scope)
                .into_iter()
                .map(|lease| (lease.instance(), lease.value()))
                .collect::<Vec<_>>()
        };
        let selected_before = selected(&resident);
        let handles = resident.value_handle_count();
        let result = source_action(&mut resident, |resident, settlement| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Visible,
                &execution,
                &carrier,
                HostPayload::Text("epoch-boundary input"),
                settlement,
            )
        });
        if remaining < 3 {
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("exhausted budget unexpectedly admitted a host binding"),
            };
            assert!(
                matches!(
                    error,
                    ResidentError::Session(SessionError::RecoveryManifest { .. })
                ),
                "expected an owning budget refusal, got {error:?}"
            );
            let after = resident.public_visibility_snapshot_in(scope).unwrap();
            assert_eq!(
                after.epoch,
                if remaining == 1 {
                    before.epoch
                } else {
                    u64::MAX
                }
            );
            assert_eq!(after.source_instances, before.source_instances);
            assert_eq!(after.source_selection, before.source_selection);
            let world = resident.state.lib().tips[&scope]
                .inspection_world
                .live()
                .unwrap();
            assert!(
                resident.state.inspection_world_base_is_current(
                    &world.base,
                    &world.base.source,
                    &execution.original_source().unwrap()
                ),
                "remaining {remaining} lost the retained private compiler association"
            );
            assert_eq!(world.base.binding_snapshot, after.source_selection);
            assert_eq!(selected(&resident), selected_before);
            assert!(resident.state.bindings().get(binding).is_none());
            assert_eq!(execution.pending_host_count(), 0);
            assert_eq!(resident.value_handle_count(), handles);
        } else {
            let mut lease = result.unwrap();
            let installed = resident.public_visibility_snapshot_in(scope).unwrap();
            assert_eq!(installed.epoch, u64::MAX - 1);
            assert_ne!(installed.source_instances, before.source_instances);
            assert_ne!(selected(&resident), selected_before);
            assert!(resident.state.bindings().get(binding).is_some());
            assert_eq!(execution.pending_host_count(), 1);
            let selected_installed = selected(&resident);
            let mounted_handles = resident.value_handle_count();
            assert!(
                mounted_handles > handles,
                "native installation must own fresh roots"
            );
            // Retirement can spend the last epoch while a prepared operand
            // still holds the value. Releasing it must need no further epoch.
            let retained = resident.lease_bindings(&[binding.var()]);
            resident
                .retire_private_host_binding_lease(&mut lease)
                .unwrap();
            assert!(lease.write().is_none());
            assert!(resident.state.bindings().get(binding).is_some());
            assert_eq!(execution.pending_host_count(), 0);
            let retired = resident.public_visibility_snapshot_in(scope).unwrap();
            assert_eq!(retired.epoch, u64::MAX);
            assert_eq!(retired.source_instances, installed.source_instances);
            assert_eq!(selected(&resident), selected_installed);
            assert_eq!(resident.value_handle_count(), mounted_handles);
            drop(retained);
            resident.settle_dropped_custody();
            assert_eq!(resident.public_visibility_snapshot_in(scope), Some(retired));
            assert!(resident.state.bindings().get(binding).is_none());
            assert_eq!(resident.value_handle_count(), mounted_handles - 1);
        }
    }
}
