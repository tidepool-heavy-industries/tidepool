use super::*;
use crate::session::persistent::checkpoint_scope_tests::publication_session;

#[derive(Clone)]
struct EmptyOutput;
impl OutputSink for EmptyOutput {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }
    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn world_binding_capture_refuses_visible_stubs_before_missing_rows() {
    use tidepool_toolchain::timing::{HostWorkCounter, HostWorkObservation};
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 422),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original_source = session.adopt_initial_notebook_scope(scope).unwrap();
    let settled = session
        .with_source_compiler_transaction(
            original_source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                let legacy = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "aLegacy", 1300,
                );
                let legacy_module = legacy.module;
                session.bind_in(scope, legacy)?;
                // Raw retained bytes are deliberately not a checked row.
                session.retain_fixture_value_interface(legacy_module, Arc::from([1, 2, 3]));
                session.mark_legacy_value_interface(legacy_module);
                let stub = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "zStub", 1301,
                );
                let identity = stub.value.identity.clone();
                let id = stub.id;
                let module = stub.module;
                let fresh = session.fresh_stub_module(module.gen())?;
                session.bind_in(scope, stub)?;
                session.commit_stub_module(fresh);
                let hidden = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "hidden", 1302,
                );
                session.bind_with_visibility_in(
                    scope,
                    hidden,
                    crate::session::HostInputVisibility::Hidden,
                )?;
                Ok::<_, SessionError>((legacy_module, identity, id, module))
            },
        )
        .unwrap();
    assert_eq!(
        settled.close(),
        &crate::CompilerTransactionClose::NotStarted
    );
    let (legacy_module, identity, stub_id, stub_module) = settled.into_outcome().action.unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"binding source".to_vec());
    let observation = HostWorkObservation::new();
    let refused = observation.scope(|| {
        session.capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
        )
    });
    match refused {
        Err(SessionError::UnsupportedCompilerWorldBinding {
            binding,
            identity: actual,
            id,
            scope: actual_scope,
            module,
        }) => {
            assert_eq!(binding.0, "zStub");
            assert_eq!(actual, identity);
            assert_eq!(id, stub_id);
            assert_eq!(actual_scope, scope);
            assert_eq!(module, stub_module);
        }
        _ => panic!("a visible generic stub must refuse the complete namespace first"),
    }
    let work = observation.snapshot();
    assert_eq!(work.get(HostWorkCounter::ColdBootstrap), 1);
    assert!(work.get(HostWorkCounter::WorldKeyFactRead) > 0);
    for counter in HostWorkCounter::ALL {
        if !matches!(
            counter,
            HostWorkCounter::ColdBootstrap | HostWorkCounter::WorldKeyFactRead
        ) {
            assert_eq!(
                work.get(counter),
                0,
                "unsupported binding performed {counter:?}"
            );
        }
    }
    assert_eq!(session.retire_binding_owner(stub_id), Some(scope));
    assert!(matches!(
        session.capture_inspection_world_in(scope, &source, original_source.original_source(), residency.clone()),
        Err(SessionError::MissingRetainedValueInterface(module)) if module == legacy_module
    ));
    let legacy_id = session.resolve_in(scope, "aLegacy").unwrap().id;
    assert_eq!(session.retire_binding_owner(legacy_id), Some(scope));
    assert!(session.resolve_in(scope, "hidden").is_some());
    let hidden = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
        )
        .unwrap();
    assert!(
        hidden.needs_source_capture(),
        "hidden unsupported rows do not enter the binding namespace"
    );
}

#[test]
fn cold_world_acquisition_checks_original_before_capturing_source() {
    use crate::session::inspection::{
        finish_admitted_compiler_world, run_admitted_compiler_world, WorldInspectionError,
    };
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 419),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original = session.adopt_initial_notebook_scope(scope).unwrap();
    let other_scope = session.mint_isolated_scope();
    let foreign = session.adopt_initial_notebook_scope(other_scope).unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"captured source".to_vec());
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original.original_source(),
            residency.clone(),
        )
        .unwrap();
    let captured = std::cell::Cell::new(false);
    let settled = foreign
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_compiler_world(owner, admitted, || {
                    captured.set(true);
                    Ok(None)
                })
            },
        )
        .unwrap();
    assert!(
        !captured.get(),
        "foreign source must refuse before source capture"
    );
    assert!(matches!(
        finish_admitted_compiler_world(settled),
        Err(WorldInspectionError::Runtime(
            crate::RuntimeError::SourceAdmission(
                crate::session::SourceAdmissionError::ForeignTransaction
            )
        ))
    ));
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original.original_source(),
            residency.clone(),
        )
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_compiler_world(owner, admitted, || {
                    captured.set(true);
                    Ok(None)
                })
            },
        )
        .unwrap();
    assert!(
        captured.get(),
        "the rightful owner reaches its source capture"
    );
    assert!(matches!(
        finish_admitted_compiler_world(settled),
        Err(WorldInspectionError::UnsupportedSource)
    ));
    assert!(session
        .lib()
        .tips
        .get(&scope)
        .is_none_or(|tip| tip.inspection_world.live().is_none()));
}

fn assert_borrowed_scope_requires_its_own_world(
    session: &mut PersistentSession,
    parent: &crate::session::CompletedCompilerWorld,
) {
    let target = &parent.custody.target;
    let child = session.retain_lexical_scope(target.scope()).unwrap();
    // Hold the same original source throughout. Only the target changes.
    let capture = |session: &PersistentSession, scope| {
        session.capture_inspection_world_in(
            scope,
            &parent.association.base.source,
            &parent.custody.original_source,
            parent.custody.residency.clone(),
        )
    };
    let admitted = capture(session, child.scope()).unwrap();
    assert_eq!(admitted.base.scope, child.scope());
    assert_eq!(
        session.scope_version(child.scope()).as_ref(),
        Some(&admitted.base.key)
    );
    assert!(Arc::ptr_eq(&admitted.custody.target, &child));
    assert!(Arc::ptr_eq(
        &admitted.custody.original_source,
        &parent.custody.original_source
    ));
    drop(admitted);

    let before = session.bindings().scope_count();
    assert!(matches!(
        session.begin_private_execution(child.scope()),
        Err(SessionError::MissingPublishedCompilerWorld(scope)) if scope == child.scope()
    ));
    assert_eq!(session.bindings().scope_count(), before);

    let entry =
        crate::session::prepared::tests::rooted_publication_fixture(session, "childOnly", 1409);
    let module = entry.module;
    session
        .bind_with_visibility_in(
            child.scope(),
            entry,
            crate::session::HostInputVisibility::Visible,
        )
        .unwrap();
    assert!(matches!(
        capture(session, child.scope()),
        Err(SessionError::MissingRetainedValueInterface(owner)) if owner == module
    ));
    let current = capture(session, target.scope()).unwrap();
    assert!(!current.needs_source_capture());
    assert_eq!(current.base.key, parent.association.base.key);
    assert!(Arc::ptr_eq(&current.custody.target, target));
}

#[test]
#[ignore = "requires the dedicated rooted compiler-world lifetime group"]
fn completed_world_holds_exact_source_custody_until_install_and_abandonment() {
    use crate::session::inspection::{finish_admitted_compiler_world, run_admitted_compiler_world};
    use tidepool_toolchain::compiler_world::{CapturedCompilerSourceRoot, CapturedCompilerSources};
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 418),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let original = session.mint_notebook_scope_with_lease(None).unwrap();
    let original_scope = original.scope();
    let target_scope = session.mint_isolated_scope();
    let target = session
        .prepared_lexical_scope_lease_with_source(target_scope, Some(original.clone()))
        .unwrap();
    assert!(!Arc::ptr_eq(&original, &target));
    assert!(target
        .prerequisites()
        .iter()
        .any(|lease| Arc::ptr_eq(lease, &original)));

    let source_owner = Arc::new(tempfile::tempdir().unwrap());
    let body = include_bytes!("fixtures/world-lifetime.hs");
    let path = PathBuf::from("WorldLifetime.hs");
    std::fs::write(source_owner.path().join(&path), body).unwrap();
    let manifest = tidepool_toolchain::cache::SourceRootManifest::from_file_digests([(
        path.clone(),
        blake3::hash(body).to_hex().to_string(),
    )])
    .unwrap();
    let revision = tidepool_toolchain::cache::source_manifests_identity(
        b"runtime-world-lifetime-test",
        &[manifest.clone()],
    );
    let reference = crate::session::GenerationArtifactReference::capture(
        serde_json::to_vec(&(source_owner.path(), revision)).unwrap(),
    );
    let sources = Arc::new(
        CapturedCompilerSources::from_captured_roots(
            vec![CapturedCompilerSourceRoot {
                manifest,
                bodies: [(path, Arc::<[u8]>::from(body.as_slice()))]
                    .into_iter()
                    .collect(),
            }],
            Arc::from(reference.bytes()),
            source_owner,
        )
        .unwrap(),
    );
    let admitted = session
        .capture_inspection_world_in(
            target_scope,
            &reference,
            original.original_source(),
            residency.clone(),
        )
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| run_admitted_compiler_world(owner, admitted, || Ok(Some(sources))),
        )
        .unwrap();
    assert!(
        matches!(settled.close(), crate::CompilerTransactionClose::Clean),
        "actual World acquisition close {:?}, primary {:?}",
        settled.close(),
        settled.action().as_ref().err()
    );
    let completed = finish_admitted_compiler_world(settled).unwrap();
    let observation = completed.association.clone();
    let world = completed.world().clone();
    drop(original);
    drop(target);
    session.reap_admission_leases();
    assert!(session.bindings().is_live(original_scope));
    assert!(session.bindings().is_live(target_scope));
    assert!(session.install_compiler_world_association_if_current(
        &completed.association,
        &completed.custody,
        &completed.cancellation,
        &reference,
        &completed.custody.original_source
    ));

    // Observation is not fresh admission: earned custody can still be
    // validated while its source is Fenced, and new work must refuse.
    let fence = completed
        .custody
        .original_source
        .source_admission()
        .fence()
        .unwrap();
    assert!(observation.base.observed_leases().is_ok());
    assert!(observation.base.acquire_custody(residency.clone()).is_err());
    fence.reopen(&completed.custody.original_source).unwrap();

    // A real native root makes the final scope release observable. This
    // owner-state fixture does not claim a checked notebook-cell success.
    let original = completed.custody.original_source.clone();
    let settled = session
        .with_source_compiler_transaction(
            original.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                assert_borrowed_scope_requires_its_own_world(session, &completed);
                let entry = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "held", 1408,
                );
                let id = entry.id;
                let handle = entry.value.handle;
                session.bind_in(target_scope, entry).unwrap();
                (id, handle)
            },
        )
        .unwrap();
    let (id, handle) = settled.into_outcome().action;
    drop(original);
    assert!(session.bindings().get(id).is_some());
    assert!(session
        .prepared()
        .unwrap()
        .prepared_handle_of(handle.raw())
        .is_some());
    drop(completed);
    session.reap_admission_leases();
    assert!(!session.bindings().is_live(target_scope));
    assert!(!session.bindings().is_live(original_scope));
    assert!(session.bindings().get(id).is_none());
    assert!(session
        .prepared()
        .unwrap()
        .prepared_handle_of(handle.raw())
        .is_none());
    assert!(observation.base.observed_leases().is_err());
    assert!(observation.base.acquire_custody(residency.clone()).is_err());
    assert_eq!(world.logical_id(), observation.world.logical_id());
    drop(residency);
    assert_eq!(
        resident.outstanding_custody(),
        0,
        "installed association retains no work lease"
    );
}

#[test]
fn world_observation_refuses_changed_or_foreign_base() {
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 420),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original_source = session.adopt_initial_notebook_scope(scope).unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"source A".to_vec());
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
        )
        .unwrap();
    assert!(admitted.needs_source_capture());
    assert!(session.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let other_source = crate::session::GenerationArtifactReference::capture(b"source B".to_vec());
    assert!(!session.inspection_world_base_is_current(
        &admitted.base,
        &other_source,
        original_source.original_source()
    ));
    let other = publication_session(&recovery, root.path(), 421);
    assert!(!other.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let tip = session.lib().scope_tip(scope);
    let settled = session
        .with_source_compiler_transaction(
            original_source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                let entry = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "changed", 999,
                );
                session.bind_with_visibility_in(
                    scope,
                    entry,
                    crate::session::HostInputVisibility::Hidden,
                )
            },
        )
        .unwrap();
    assert_eq!(
        settled.close(),
        &crate::CompilerTransactionClose::NotStarted
    );
    settled.into_outcome().action.unwrap();
    assert_eq!(session.lib().scope_tip(scope), tip);
    assert!(!session.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let fresh = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
        )
        .unwrap();
    assert!(session.inspection_world_base_is_current(
        &fresh.base,
        &source,
        original_source.original_source()
    ));
    session.retire_scope(scope);
    assert!(!session.inspection_world_base_is_current(
        &fresh.base,
        &source,
        original_source.original_source()
    ));
}

#[test]
#[ignore = "requires the rooted runtime World lifetime group"]
fn work_capture_and_reservation_refuse_a_real_foreign_session_lease() {
    use crate::session::world_cell_test_support::{
        bootstrap_world_for, source_action_with_original as source_action, InputRecipe,
    };
    use tidepool_testing::effect_surface::TestEffectSurface;
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let mut library = SessionLib::open(
        tidepool_repr::SessionId(9111),
        root.path(),
        crate::session::ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| {
        recovery.attach(
            &mut library,
            crate::session::recovery_store::RecoveryDomainId::Session(tidepool_repr::SessionId(
                9111,
            )),
            settlement,
        )
    })
    .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024 * 1024, Some(library));
    let other = resident.mint_notebook_scope_with_lease(None).unwrap();
    let scope = resident.mint_notebook_scope_with_lease(None).unwrap();
    bootstrap_world_for(&mut resident, &recipe, &scope);
    let mut foreign = ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
    let facts = |resident: &ResidentSession<frunk::HNil, EmptyOutput>, scope| {
        (
            resident.state.val_gen(),
            resident.state.lib().log.generation(),
            resident.state.public_visibility_snapshot_in(scope),
            resident.state.bindings().scope_count(),
        )
    };
    let before_capture = facts(&resident, scope.scope());
    let token = foreign.acquire_session_residency();
    assert_eq!(foreign.external_custody_count(), 1);
    assert!(matches!(
        resident.state.capture_inspection_world_in(
            scope.scope(),
            &recipe.reference,
            scope.original_source(),
            token,
        ),
        Err(SessionError::ForeignSessionResidency)
    ));
    assert_eq!(foreign.external_custody_count(), 0);
    assert_eq!(resident.external_custody_count(), 0);
    assert_eq!(facts(&resident, scope.scope()), before_capture);
    let execution = Arc::new(
        source_action(
            &mut resident,
            scope.original_source().clone(),
            |resident, _| resident.begin_private_execution(scope.scope()),
        )
        .unwrap(),
    );
    let before_snapshot = facts(&resident, execution.private_scope());
    let token = foreign.acquire_session_residency();
    let refused_snapshot = source_action(
        &mut resident,
        scope.original_source().clone(),
        |resident, _| {
            resident
                .state
                .prepare_private_execution_snapshot(execution.clone(), token)
        },
    );
    assert!(matches!(
        refused_snapshot,
        Err(SessionError::ForeignSessionResidency)
    ));
    assert_eq!(facts(&resident, execution.private_scope()), before_snapshot);
    let snapshot = source_action(
        &mut resident,
        scope.original_source().clone(),
        |resident, _| resident.prepare_private_execution_snapshot(execution),
    )
    .unwrap();
    assert_eq!(foreign.external_custody_count(), 0);
    assert_eq!(resident.external_custody_count(), 1);
    let specification = crate::session::world_cell_test_support::fixture_cell_recipe(
        &recipe,
        "foreignCarrier <- pure (7 :: Int)",
        &crate::session::SourceImports::default(),
    );
    let before_reservation = facts(&resident, scope.scope());
    let token = foreign.acquire_session_residency();
    assert!(matches!(
        resident
            .state
            .prepare_published_host_cell(scope.scope(), token),
        Err(SessionError::ForeignSessionResidency)
    ));
    assert_eq!(foreign.external_custody_count(), 0);
    assert_eq!(resident.external_custody_count(), 1);

    let parse = |resident: &mut ResidentSession<frunk::HNil, EmptyOutput>,
                 original: &Arc<crate::session::RuntimeOriginalSource>| {
        let host = resident.prepare_published_host_cell(scope.scope()).unwrap();
        original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, _| {
                    crate::session::turn::prepare_world_cell_plan_admitted(
                        owner,
                        crate::session::turn::WorldCellPreparation::Host(host),
                        specification.clone(),
                    )
                },
            )
            .unwrap()
    };
    let crossed = parse(&mut resident, other.original_source());
    assert_eq!(
        *crossed.close(),
        crate::CompilerTransactionClose::NotStarted,
        "a live but different original cannot start the host parser"
    );
    assert!(matches!(
        crate::session::turn::finish_world_cell_plan_admitted(crossed),
        Err(crate::session::WorldInspectionError::Runtime(
            crate::RuntimeError::Session(SessionError::SourceAdmission(
                crate::session::SourceAdmissionError::DifferentOriginalSource
            ))
        ))
    ));
    assert_eq!(resident.external_custody_count(), 1);
    let plan = crate::session::turn::finish_world_cell_plan_admitted(parse(
        &mut resident,
        scope.original_source(),
    ))
    .unwrap();
    let foreign_start = foreign.state.val_gen();
    assert!(matches!(
        foreign.state.admit_world_planned_host_carrier(
            plan,
            "foreignCarrier".into(),
            HostBindingType::TEXT,
            [0; 32]
        ),
        Err(SessionError::ForeignSessionResidency)
    ));
    assert_eq!(foreign.state.val_gen(), foreign_start);
    assert_eq!(resident.external_custody_count(), 1);
    assert_eq!(facts(&resident, scope.scope()), before_reservation);

    let plan = crate::session::turn::finish_world_cell_plan_admitted(parse(
        &mut resident,
        scope.original_source(),
    ))
    .unwrap();
    let admitted = source_action(
        &mut resident,
        scope.original_source().clone(),
        |resident, _| {
            resident.admit_world_planned_host_carrier(
                plan,
                "foreignCarrier".into(),
                HostBindingType::TEXT,
                [0; 32],
            )
        },
    )
    .unwrap();
    assert!(
        resident.state.val_gen() > before_reservation.0,
        "the positive control actually burns a value identity"
    );
    drop(admitted);
    assert_eq!(foreign.external_custody_count(), 0);
    drop(snapshot);
    assert_eq!(resident.external_custody_count(), 0);
}
