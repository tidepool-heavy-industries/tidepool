//! Runtime integration histories for machine-local native choices.

use super::*;

#[test]
fn staged_program_facts_survive_support_race_and_refused_publication() {
    use super::super::prepared::tests::{
        assert_isolated_apply_support, assert_only_engine_support_remains, assert_program_retired,
        staged_apply_support, staged_program_ids, staged_source_program_ids,
    };
    use super::super::prepared::{
        assert_parked_receive_schema, CertifiedTurnInstall, ClosedInstantiationPlan, ParkPolicy,
        PreparedSettlement,
    };
    use super::super::turn;
    use tidepool_codegen::prepared_program::ExecutionError;

    tidepool_testing::eval_harness::require_extract();
    let surface = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[
        tidepool_mcp::actor_local_decl(),
    ])
    .unwrap();
    let files = tempfile::tempdir().unwrap();
    for (name, body) in [
        (
            "RetainedReceiveOwner.hs",
            include_str!("../../tests/fixtures/RetainedReceiveOwner.hs"),
        ),
        (
            "RetainedReceiveSupport.hs",
            include_str!("../../tests/fixtures/RetainedReceiveSupport.hs"),
        ),
    ] {
        std::fs::write(files.path().join(name), body).unwrap();
    }
    let mut source =
        turn::with_resume_import(include_str!("../../tests/fixtures/PairedProgramFacts.hs"));
    source.push_str(&turn::prepared_scaffold_binding("result"));
    let mut include = vec![files.path().to_path_buf()];
    include.extend(surface.include_path_refs().into_iter().map(PathBuf::from));
    let targets = tidepool_testing::with_settlement(|settlement| {
        crate::compile_runtime_targets(
            &tidepool_toolchain::artifacts::CompileInvocation {
                source: &source,
                targets: &[turn::PREPARED_SCAFFOLD_TARGET],
                include: &include,
                fallback_module_name: "PairedProgramFacts",
            },
            |_, _, _| {},
            settlement,
        )
    })
    .unwrap();
    let site = targets.artifacts.targets[turn::PREPARED_SCAFFOLD_TARGET]
        .asks
        .sites()
        .into_iter()
        .find(|site| site.origin == "RetainedReceiveOwner.result")
        .expect("the executable dependency owns the receive site")
        .site;
    let compiled =
        turn::CompiledTurn::from_runtime_target(&targets, turn::PREPARED_SCAFFOLD_TARGET).unwrap();
    let code = compiled.code();
    let payload_layout = code
        .certification()
        .unwrap()
        .linked_target
        .as_ref()
        .unwrap()
        .acquired()
        .find_map(|acquired| {
            let definitions = acquired.code().body().definitions();
            if !definitions.sites().iter().any(|row| row.site == site) {
                return None;
            }
            Some(
                definitions
                    .json_layout()
                    .expect("the defining receive group owns its Value layout")
                    .try_map(|id| {
                        definitions
                            .constructors()
                            .get(id.0 as usize)
                            .map(|constructor| constructor.host_id)
                            .ok_or(())
                    })
                    .expect("compiler-issued canonical JSON constructors"),
            )
        })
        .expect("the selected native dependency owns the receive site");
    let mut session = PersistentSession::new(None, 1024 * 1024);
    let plan =
        ClosedInstantiationPlan::prepare(&compiled, &session.certified_image_registry()).unwrap();
    let origin = super::super::resident::CapturedSourceOrigin::from_runtime_targets(&targets);
    let scopes =
        std::array::from_fn::<_, 3, _>(|_| session.mint_detached_scope(ScopeId::ROOT).unwrap());
    let leases = scopes.map(|scope| session.prepared_lexical_scope_lease(scope).unwrap());
    let settled = session
        .with_source_compiler_transaction(
            targets.source.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                for lease in &leases {
                    session.admit_source_lease(lease.clone()).unwrap();
                }
                let metadata = session
                    .stage_install_metadata(
                        Some(compiled.table()),
                        plan.native().target_constructors(),
                        plan.native().dependency_constructors(),
                    )
                    .unwrap();
                let mut bootstrap = PreparedEngine::empty_certified(
                    session.nursery_size,
                    session.image_registry.clone(),
                )
                .unwrap();
                struct StagedFixture {
                    scope: ScopeId,
                    install: CertifiedTurnInstall,
                    snapshot: tidepool_codegen::binding_table::BindingScopeSnapshot,
                }
                let [first, second, refused] = scopes.map(|scope| {
                    let resolved = session
                        .resolve_closed_turn_in(scope, &plan, &origin)
                        .unwrap();
                    let install = bootstrap
                        .install_native_turn(
                            &resolved.instantiation,
                            &resolved.sources,
                            &session.bindings,
                            &session.scopes,
                            scope,
                        )
                        .unwrap();
                    StagedFixture {
                        scope,
                        install,
                        snapshot: resolved.snapshot,
                    }
                });
                let first_support = staged_apply_support(&first.install);
                let second_support = staged_apply_support(&second.install);
                let refused_support = staged_apply_support(&refused.install);
                let refused_programs = staged_program_ids(&refused.install);
                let source_programs = staged_source_program_ids(&first.install)
                    .into_iter()
                    .chain(staged_source_program_ids(&second.install))
                    .collect::<Vec<_>>();
                assert!(
                    source_programs.len() > 2,
                    "both targets install executable HOME dependencies"
                );
                assert_ne!(first_support, second_support);
                assert_ne!(first_support, refused_support);
                let first_program = session
                    .finish_certified_turn_in(
                        first.scope,
                        Some(bootstrap),
                        first.install,
                        metadata.clone(),
                        first.snapshot,
                    )
                    .unwrap()
                    .into_parts()
                    .0;
                assert_eq!(
                    assert_isolated_apply_support(session.prepared_mut().unwrap()),
                    first_support
                );
                session.retire_scope(refused.scope);
                let before_metadata = session.session_table().clone();
                let before_first = session
                    .bindings
                    .scope_snapshot(&session.scopes, first.scope)
                    .unwrap();
                let refusal = match session.finish_certified_turn_in(
                    refused.scope,
                    None,
                    refused.install,
                    metadata.clone(),
                    refused.snapshot,
                ) {
                    Err(error) => error,
                    Ok(_) => panic!("retired scope accepted its staged native batch"),
                };
                assert!(
                    matches!(
                        refusal,
                        PreparedRuntimeError::Install(ExecutionError::BatchSourceContract(_))
                    ),
                    "retired scope refused at another gate: {refusal:?}"
                );
                assert_eq!(session.session_table(), &before_metadata);
                assert_eq!(
                    session
                        .bindings
                        .scope_snapshot(&session.scopes, first.scope)
                        .unwrap(),
                    before_first
                );
                for program in refused_programs {
                    assert_program_retired(session.prepared_mut().unwrap(), program);
                }
                let second_program = session
                    .finish_certified_turn_in(
                        second.scope,
                        None,
                        second.install,
                        metadata,
                        second.snapshot,
                    )
                    .unwrap()
                    .into_parts()
                    .0;
                let engine = session.prepared_mut().unwrap();
                engine.quiesce_and_collect_now().unwrap();
                assert_program_retired(engine, second_support);
                assert_eq!(assert_isolated_apply_support(engine), first_support);
                for program in [first_program, second_program] {
                    assert!(Arc::ptr_eq(
                        &engine
                            .installed_program_sources(program)
                            .require_unique(site)
                            .unwrap(),
                        &targets.source,
                    ));
                    let PreparedSettlement::Suspended {
                        request,
                        continuation,
                    } = engine.run_settled(program, RealmId::ROOT).unwrap()
                    else {
                        panic!("the real dependency must execute its receive site")
                    };
                    let parked = engine
                        .park_suspension(
                            program,
                            RealmId::ROOT,
                            ParkPolicy {
                                principal: tidepool_repr::PrincipalId::SYSTEM,
                                effect_policy: EffectRunPolicy::SuspendAll,
                                live_payload: LivePayloadPolicy::None,
                            },
                            request,
                            continuation,
                            compiled.table(),
                        )
                        .unwrap();
                    assert_eq!(engine.parked_site(parked.id), Some(site));
                    assert_parked_receive_schema(engine, &parked, &payload_layout);
                    engine.abort_parked(parked.id).unwrap();
                    assert!(engine.unpin(program));
                }
                let source_handles = [first.scope, second.scope]
                    .into_iter()
                    .flat_map(|scope| session.bindings.source_instances_in(&session.scopes, scope))
                    .map(|lease| lease.handle())
                    .collect::<Vec<_>>();
                assert!(!source_handles.is_empty());
                for scope in [first.scope, second.scope] {
                    session.retire_scope(scope);
                }
                session
                    .prepared_mut()
                    .unwrap()
                    .quiesce_and_collect_now()
                    .unwrap();
                let engine = session.prepared_mut().unwrap();
                for handle in source_handles {
                    assert_eq!(engine.prepared_handle_of(handle.raw()), None);
                }
                for program in source_programs {
                    assert_program_retired(engine, program);
                }
                assert_eq!(engine.handle_count(), 0);
                assert_eq!(engine.parked_count(), 0);
                assert_only_engine_support_remains(engine);
                assert_eq!(assert_isolated_apply_support(engine), first_support);
            },
        )
        .unwrap()
        .into_outcome();
    assert!(matches!(
        settled.close,
        crate::CompilerTransactionClose::Clean | crate::CompilerTransactionClose::NotStarted
    ));
}

#[test]
fn sibling_native_slot_install_refuses_recorded_vacancy_then_reuses_live_group() {
    use tidepool_repr::native_code::NativeCodeBody;
    tidepool_testing::eval_harness::require_extract();
    let targets = tidepool_testing::with_settlement(|settlement| {
        crate::compile_runtime_targets(
            &tidepool_toolchain::artifacts::CompileInvocation {
                source: include_str!("../../tests/fixtures/WorldPackageRuntime.hs"),
                targets: &["first"],
                include: &[tidepool_testing::eval_harness::prelude_path()],
                fallback_module_name: "WorldPackageRuntime",
            },
            |_, _, _| {},
            settlement,
        )
    })
    .expect("compile a real paired target with executable HOME and PACKAGE imports");
    let compiled =
        super::super::turn::CompiledTurn::from_runtime_target(&targets, "first").unwrap();
    let code = compiled.code();
    let mut session = PersistentSession::new(None, 1024 * 1024);
    let plan = Arc::new(
        super::super::prepared::NativeInstantiationPlan::prepare_code(
            &code,
            &session.certified_image_registry(),
        )
        .unwrap(),
    );
    let plan = super::super::prepared::ClosedInstantiationPlan::restrict(plan).unwrap();
    let origin = super::super::resident::CapturedSourceOrigin::from_runtime_targets(&targets);
    let admitted = session
        .bindings
        .scope_snapshot(&session.scopes, ScopeId::ROOT)
        .unwrap();
    let a = session
        .mint_world_execution_scope(ScopeId::ROOT, &admitted)
        .unwrap();
    let b = session
        .mint_world_execution_scope(ScopeId::ROOT, &admitted)
        .unwrap();
    let isolated = session.mint_detached_scope(ScopeId::ROOT).unwrap();
    let a_lease = session.prepared_lexical_scope_lease(a).unwrap();
    let b_lease = session.prepared_lexical_scope_lease(b).unwrap();
    let isolated_lease = session.prepared_lexical_scope_lease(isolated).unwrap();
    let settled = session
        .with_source_compiler_transaction(
            targets.source.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                session.admit_source_lease(a_lease.clone()).unwrap();
                session.admit_source_lease(b_lease.clone()).unwrap();
                session.admit_source_lease(isolated_lease.clone()).unwrap();
                let stale = session.resolve_closed_turn_in(a, &plan, &origin).unwrap();
                let before_a = session.bindings.scope_snapshot(&session.scopes, a).unwrap();
                let (b_program, _, _) = session
                    .install_closed_turn_in(b, compiled.table(), &plan, &origin)
                    .unwrap()
                    .into_parts();
                let native_groups = |session: &PersistentSession, scope| {
                    let mut groups = BTreeMap::new();
                    for lease in session
                        .bindings
                        .selected_source_instances_in(&session.scopes, scope)
                    {
                        let old = groups.insert(lease.binding_key(), lease.instance());
                        assert!(
                            old.is_none_or(|old| old == lease.instance()),
                            "one selected native binding has one physical group"
                        );
                    }
                    groups
                };
                let b_groups = native_groups(session, b);
                let is_home = |key| {
                    code.certification()
                        .unwrap()
                        .linked_target
                        .as_ref()
                        .unwrap()
                        .acquired()
                        .any(|acquired| {
                            acquired.code().id() == key
                                && matches!(acquired.code().body(), NativeCodeBody::Home(_))
                        })
                };
                let is_package = |key| {
                    code.certification()
                        .unwrap()
                        .linked_target
                        .as_ref()
                        .unwrap()
                        .acquired()
                        .any(|acquired| {
                            acquired.code().id() == key
                                && matches!(acquired.code().body(), NativeCodeBody::Package(_))
                        })
                };
                assert!(
                    b_groups.keys().any(|key| is_home(*key)),
                    "the real fixture must demand HOME custody"
                );
                assert!(
                    b_groups.keys().any(|key| is_package(*key)),
                    "the real fixture must demand PACKAGE custody"
                );
                let residency = session.residency();
                let roots = session.persistent_roots_count();
                let table = session.session_table().clone();
                assert!(matches!(
                    session.install_native_turn_in(a, compiled.table(), stale),
                    Err(PreparedRuntimeError::SourceScopeAdmission)
                ));
                assert_eq!(
                    session.residency(),
                    residency,
                    "stale vacancy refuses before batch staging"
                );
                assert_eq!(
                    session.bindings.scope_snapshot(&session.scopes, a).unwrap(),
                    before_a
                );
                assert_eq!(session.persistent_roots_count(), roots);
                assert_eq!(session.session_table(), &table);
                let (a_program, _, _) = session
                    .install_closed_turn_in(a, compiled.table(), &plan, &origin)
                    .unwrap()
                    .into_parts();
                let a_groups = native_groups(session, a);
                assert!(
                    a_groups.keys().any(|key| is_home(*key)),
                    "fresh sibling resolution must actually request a HOME group"
                );
                // Anchored groups already retain their transitive dependencies;
                // A acquires only its actual requested exports from those groups.
                for (binding, instance) in a_groups {
                    assert_eq!(
                        b_groups.get(&binding),
                        Some(&instance),
                        "fresh resolution must select the exact live sibling group"
                    );
                }
                let captured = session.mint_detached_scope(b).unwrap();
                let captured_lease = session.prepared_lexical_scope_lease(captured).unwrap();
                session.admit_source_lease(captured_lease.clone()).unwrap();
                let current = |session: &PersistentSession, scope| {
                    session
                        .bindings
                        .native_domain_selection_in(&session.scopes, scope)
                        .unwrap()
                        .current()
                };
                assert_ne!(current(session, isolated), current(session, b));
                assert_ne!(current(session, captured), current(session, b));
                let (isolated_program, _, _) = session
                    .install_closed_turn_in(isolated, compiled.table(), &plan, &origin)
                    .unwrap()
                    .into_parts();
                let isolated_groups = native_groups(session, isolated);
                assert_eq!(
                    isolated_groups.keys().collect::<Vec<_>>(),
                    b_groups.keys().collect::<Vec<_>>()
                );
                for (binding, instance) in isolated_groups {
                    assert_ne!(
                        b_groups[&binding], instance,
                        "an empty independent fork instantiates its own native group"
                    );
                }
                let (captured_program, _, _) = session
                    .install_closed_turn_in(captured, compiled.table(), &plan, &origin)
                    .unwrap()
                    .into_parts();
                assert_eq!(
                    native_groups(session, captured),
                    b_groups,
                    "fork relabeling preserves actual selected physical groups"
                );
                for program in [a_program, b_program, isolated_program, captured_program] {
                    assert!(session.prepared_mut().unwrap().unpin(program));
                }
                (captured, captured_lease, b_groups)
            },
        )
        .unwrap()
        .into_outcome();
    assert!(matches!(
        settled.close,
        crate::CompilerTransactionClose::Clean | crate::CompilerTransactionClose::NotStarted
    ));
    let (captured, _captured_lease, groups) = settled.action;
    session.retire_scope(a);
    session.retire_scope(b);
    session.retire_scope(isolated);
    session
        .prepared_mut()
        .unwrap()
        .quiesce_and_collect_now()
        .unwrap();
    assert!(
        session.residency().unwrap().programs > 0,
        "the live captured scope retains its original groups"
    );
    let retained = session
        .bindings
        .selected_source_instances_in(&session.scopes, captured)
        .into_iter()
        .map(|lease| (lease.binding_key(), lease.instance()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        retained, groups,
        "every captured group survives its original scope retirement"
    );
    session.retire_scope(captured);
    session
        .prepared_mut()
        .unwrap()
        .quiesce_and_collect_now()
        .unwrap();
    assert_eq!(session.persistent_roots_count(), 0);
    assert_eq!(session.residency().unwrap().programs, 0);
}

#[test]
fn refused_install_retains_primary_and_uncertain_abort_separately() {
    use super::super::prepared::{PreparedFailureKind, PreparedFailureStage};
    use std::error::Error;
    use tidepool_codegen::prepared_program::ExecutionError;

    let refused = PreparedRuntimeError::SourceScopeAdmission.after_install_abort(Ok(()));
    assert!(matches!(
        refused,
        PreparedRuntimeError::SourceScopeAdmission
    ));
    assert_eq!(refused.stage(), PreparedFailureStage::Install);
    assert_eq!(refused.kind(), PreparedFailureKind::Rejected);

    let uncertain = PreparedRuntimeError::SourceScopeAdmission
        .after_install_abort(Err(PreparedRuntimeError::Run(ExecutionError::NotQuiescent)));
    assert_eq!(uncertain.stage(), PreparedFailureStage::Install);
    assert_eq!(uncertain.kind(), PreparedFailureKind::Integrity);
    let source = uncertain
        .source()
        .unwrap()
        .downcast_ref::<Box<PreparedRuntimeError>>()
        .unwrap();
    assert!(matches!(
        source.as_ref(),
        PreparedRuntimeError::SourceScopeAdmission
    ));
    match uncertain {
        PreparedRuntimeError::InstallCleanup { primary, cleanup } => {
            assert!(matches!(
                *primary,
                PreparedRuntimeError::SourceScopeAdmission
            ));
            assert!(matches!(
                *cleanup,
                PreparedRuntimeError::Run(ExecutionError::NotQuiescent)
            ));
            assert_eq!(cleanup.stage(), PreparedFailureStage::Run);
        }
        other => panic!("missing cleanup uncertainty: {other:?}"),
    }
}
