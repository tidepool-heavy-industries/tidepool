//! Publication metadata currency through actual completed compiler Worlds.

use super::*;
use crate::session::paired_publication::semantic_currency_tests::{
    assert_preserved_certificate, assert_reused_projection, assert_stale_baseline,
};
use crate::session::paired_publication::ExecutionPublication;
use crate::session::{
    recovery, CertifiedDeclarationPublication, CertifiedPublication, ModuleEnv,
    PublicManifestCommit, PublicationAttempt, PublicationDecision, PublicationPhase,
    RecoveryDomainId, RecoveryPublicOwner, RunRecoveryStore, SessionError, SessionId, SessionLib,
};
use std::collections::BTreeSet;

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
fn owner(name: &str) -> RecoveryPublicOwner {
    RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse(name).unwrap(), 1).unwrap()
}
fn captured_session(
    root: &std::path::Path,
    id: u64,
    durable: bool,
) -> (
    TestSession,
    InputRecipe,
    Option<crate::session::recovery_test_fixture::RecoveryFixture>,
) {
    tidepool_testing::eval_harness::require_extract();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(id), root, ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let recovery =
        durable.then(|| crate::session::recovery_test_fixture::RecoveryFixture::create(root));
    if let Some(recovery) = &recovery {
        tidepool_testing::with_settlement(|report| recovery.attach_root(&mut lib, report)).unwrap();
    }
    (
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib)),
        recipe,
        recovery,
    )
}
fn bootstrap_scope(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    owner: Option<&RecoveryPublicOwner>,
) -> Arc<crate::session::RuntimeLexicalScopeLease> {
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    if let Some(owner) = owner {
        resident
            .initialize_durable_public_scope(owner.clone(), source.scope())
            .unwrap();
    }
    bootstrap_public_world_for(resident, recipe, &source, owner);
    source
}
fn begin(
    resident: &mut TestSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: Option<&RecoveryPublicOwner>,
) -> Arc<crate::session::PrivateExecutionAdmission> {
    Arc::new(
        source_action_with_original(resident, source.original_source().clone(), |resident, _| {
            match owner {
                Some(owner) => resident.begin_durable_private_execution(owner, source.scope()),
                None => resident.begin_ephemeral_private_execution(source.scope()),
            }
        })
        .unwrap(),
    )
}
fn certify(
    base: crate::session::DeclarationPublicationBase,
    report: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> crate::session::AcceptedDeclarationPublication {
    match base.certify(report).unwrap() {
        CertifiedDeclarationPublication::Accepted(accepted) => accepted,
        CertifiedDeclarationPublication::Rejected(_) => {
            panic!("actual checked declaration must certify")
        }
    }
}
fn publish_observation(
    resident: &mut TestSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    owner: &RecoveryPublicOwner,
) {
    let execution = begin(resident, source, Some(owner));
    execute_fixture_cell_for(resident, source, recipe, &execution, "()");
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let ExecutionPublication::Bindings(base) = resident
        .state
        .restage_execution_publication(owner.clone(), intent)
        .unwrap()
    else {
        panic!("observation only")
    };
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
}

#[test]
fn completed_values_and_discards_preserve_the_issued_declaration() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, _recovery) = captured_session(root.path(), 9897, true);
    let owner = owner("root/suffix");
    let source = bootstrap_scope(&mut resident, &recipe, Some(&owner));
    let execution = begin(&mut resident, &source, Some(&owner));
    let scope = execution.private_scope();
    let generation = execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "answer :: Int\nanswer = 42",
    )
    .0;
    let projection = resident
        .state
        .lib()
        .log
        .projection_at(generation)
        .unwrap()
        .clone();
    let before = resident.state.compile_view_in(scope).unwrap();
    let mut complete = |suffix| {
        let (current, declarations, _) =
            execute_fixture_cell_for(&mut resident, &source, &recipe, &execution, suffix);
        assert!(declarations.is_empty());
        assert_eq!(current, generation);
        let selected = resident
            .state
            .lib()
            .current_exact_context_in(scope)
            .unwrap();
        assert!(
            Arc::ptr_eq(&selected, projection.context()),
            "the {suffix:?} successor must retain the authenticated declaration projection"
        );
        resident.state.compile_view_in(scope).unwrap()
    };
    let with_binding = complete("let observed = answer + 1");
    assert_ne!(before.visible_values(), with_binding.visible_values());
    let discarded = complete("(observed :: Int)");
    assert!(Arc::ptr_eq(&with_binding.projection, &discarded.projection));
    // The action can advance native ownership without adding lexical names.
    let action = complete("pure (observed :: Int)");
    assert_eq!(action.visible_values(), discarded.visible_values());
    let observed = resident.state.resolve_in(scope, "observed").unwrap().id;
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let accepted = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            let ExecutionPublication::Declarations(base) = resident
                .state
                .restage_execution_publication(owner.clone(), intent)
                .unwrap()
            else {
                panic!("mixed declaration and value require paired publication")
            };
            certify(base, report)
        },
    );
    assert_reused_projection(&accepted);
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new())
            .unwrap(),
        PublicationAttempt::Settled(PublicManifestCommit::Durable)
    ));
    assert_eq!(
        resident
            .state
            .resolve_in(source.scope(), "observed")
            .unwrap()
            .id,
        observed
    );
}

#[test]
fn reservations_refill_and_unrelated_private_facts_preserve_certificate_through_reopen() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, recovery) = captured_session(root.path(), 9891, true);
    let owner_a = owner("root/currency-a");
    let owner_b = owner("root/currency-b");
    let source_a = bootstrap_scope(&mut resident, &recipe, Some(&owner_a));
    let source_b = bootstrap_scope(&mut resident, &recipe, Some(&owner_b));
    let a = begin(&mut resident, &source_a, Some(&owner_a));
    let b = begin(&mut resident, &source_b, Some(&owner_b));
    let original_a = execute_fixture_cell_for(
        &mut resident,
        &source_a,
        &recipe,
        &a,
        "answerA :: Int\nanswerA = 11",
    )
    .0;
    let original_b = execute_fixture_cell_for(
        &mut resident,
        &source_b,
        &recipe,
        &b,
        "answerB :: Int\nanswerB = 22",
    )
    .0;
    let intent_a = resident.freeze_private_execution(&a).unwrap();
    let intent_b = resident.freeze_private_execution(&b).unwrap();
    for intent in [&intent_a, &intent_b] {
        let admitted = intent.admitted_public();
        assert!(admitted.machine_incarnation.is_some());
        assert_eq!(
            resident
                .state
                .public_visibility_snapshot_in(admitted.scope)
                .as_ref(),
            Some(admitted)
        );
    }
    let base_a = source_action_with_original(
        &mut resident,
        source_a.original_source().clone(),
        |resident, _| {
            resident
                .state
                .restage_declaration_publication(owner_a.clone(), intent_a.clone())
        },
    )
    .unwrap();
    let revision = resident.state.lib().log.publication_revision();
    let base_b = source_action_with_original(
        &mut resident,
        source_b.original_source().clone(),
        |resident, _| {
            resident
                .state
                .restage_declaration_publication(owner_b.clone(), intent_b)
        },
    )
    .unwrap();
    assert_eq!(resident.state.lib().log.publication_revision(), revision);
    let a = source_action_with_original(
        &mut resident,
        source_a.original_source().clone(),
        |_, report| certify(base_a, report),
    );
    let b = source_action_with_original(
        &mut resident,
        source_b.original_source().clone(),
        |_, report| certify(base_b, report),
    );
    assert_reused_projection(&a);
    assert_reused_projection(&b);
    let reservation_a = a.reserved_generation();
    let reservation_b = b.reserved_generation();
    assert_ne!(reservation_a, reservation_b);
    let mut private_original = None;
    let decision = PublicationDecision::new();
    let certified = assert_preserved_certificate(a, |a| {
        let ticket_a = a.stage().unwrap();
        let crate::session::StagedPublication::Declarations {
            target: crate::session::PublicationTarget::Durable(staged),
            ..
        } = &ticket_a.0
        else {
            panic!("expected durable declaration")
        };
        assert_eq!(
            staged.public_changes().len(),
            1,
            "one final owner row per publication"
        );
        let [crate::session::recovery_store::PreparedPublicOwnerChange::Replace {
            expected_epoch,
            next,
        }] = staged.public_changes()
        else {
            panic!("expected the initialized owner to advance")
        };
        assert_eq!(next.owner, owner_a);
        assert_eq!(next.epoch, *expected_epoch + 1);
        assert!(matches!(
            resident
                .state
                .attempt_public_manifest(b.stage().unwrap(), &PublicationDecision::new())
                .unwrap(),
            PublicationAttempt::Settled(PublicManifestCommit::Durable)
        ));

        let c = begin(&mut resident, &source_b, Some(&owner_b));
        let original_c = execute_fixture_cell_for(
            &mut resident,
            &source_b,
            &recipe,
            &c,
            "privateC :: Int\nprivateC = 33",
        )
        .0;
        private_original = Some(original_c);
        let fact_revision = resident.state.lib().log.publication_revision();
        let old_ceiling = resident.state.lib().durable_allocation_ceiling().unwrap();
        resident
            .state
            .lib_mut()
            .reserve_declaration_generations_durable(65)
            .unwrap();
        assert!(resident.state.lib().durable_allocation_ceiling().unwrap() > old_ceiling);
        assert_eq!(
            resident.state.lib().log.publication_revision(),
            fact_revision
        );
        let compiler_requests = tidepool_extract_cmd::extract_spawn_count();
        let PublicationAttempt::RestageMetadata(certified) = resident
            .state
            .attempt_public_manifest(ticket_a, &decision)
            .unwrap()
        else {
            panic!("unrelated owners, private facts and refill only change durable metadata")
        };
        assert_eq!(decision.phase(), PublicationPhase::Running);
        let PublicationAttempt::RestageMetadata(certified) = resident
            .state
            .restage_publication_metadata(certified)
            .unwrap()
        else {
            panic!("same semantic view must preserve certification")
        };
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            compiler_requests
        );
        certified
    });
    let original_c = private_original.unwrap();
    let compiler_requests = tidepool_extract_cmd::extract_spawn_count();
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(certified.stage().unwrap(), &decision)
            .unwrap(),
        PublicationAttempt::Settled(PublicManifestCommit::Durable)
    ));
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        compiler_requests
    );
    assert_eq!(decision.phase(), PublicationPhase::Published);
    let cold = recovery::load_domain_graph(
        Arc::new(RunRecoveryStore::open(recovery.as_ref().unwrap().store.path()).unwrap()),
        RecoveryDomainId::Root,
    )
    .unwrap();
    for generation in [
        original_a,
        original_b,
        original_c,
        reservation_a,
        reservation_b,
    ] {
        assert!(
            cold.node(generation).unwrap().is_some(),
            "durable fact {generation:?} must survive restaging and reopen"
        );
    }
    assert_eq!(
        cold.surface(&owner_a).unwrap().unwrap().declaration_root,
        Some(reservation_a)
    );
    assert_eq!(
        cold.surface(&owner_b).unwrap().unwrap().declaration_root,
        Some(reservation_b)
    );
    assert_eq!(cold.public_surfaces().count(), 2);
}

#[test]
fn semantic_change_between_metadata_retry_and_refresh_retains_execution_intent() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, _recovery) = captured_session(root.path(), 9892, true);
    let owner = owner("root/refresh-race");
    let source = bootstrap_scope(&mut resident, &recipe, Some(&owner));
    let admission = begin(&mut resident, &source, Some(&owner));
    // The first admitted cell establishes the machine incarnation. Freeze a
    // real write in that lifetime before racing only the public epoch.
    execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &admission,
        "let held = (42 :: Int)",
    );
    let held = resident
        .state
        .resolve_in(admission.private_scope(), "held")
        .unwrap()
        .id;
    let intent = resident.freeze_private_execution(&admission).unwrap();
    assert_eq!(intent.native_write_ids(), [held]);
    let ExecutionPublication::Bindings(base) = resident
        .state
        .restage_execution_publication(owner.clone(), intent.clone())
        .unwrap()
    else {
        panic!("bindings")
    };
    let ticket = base.stage().unwrap();
    resident
        .state
        .lib_mut()
        .reserve_declaration_generations_durable(65)
        .unwrap();
    let decision = PublicationDecision::new();
    let PublicationAttempt::RestageMetadata(certified) = resident
        .state
        .attempt_public_manifest(ticket, &decision)
        .unwrap()
    else {
        panic!("refill restages")
    };
    let old_public = resident
        .public_visibility_snapshot_in(source.scope())
        .unwrap();
    let old_private = resident
        .public_visibility_snapshot_in(admission.private_scope())
        .unwrap();
    publish_observation(&mut resident, &source, &recipe, &owner);
    let current_public = resident
        .public_visibility_snapshot_in(source.scope())
        .unwrap();
    assert_eq!(current_public.epoch, old_public.epoch + 1);
    assert_eq!(current_public.bindings, old_public.bindings);
    assert_eq!(
        resident
            .public_visibility_snapshot_in(admission.private_scope())
            .unwrap(),
        old_private
    );
    let compiler_requests = tidepool_extract_cmd::extract_spawn_count();
    let retained = match resident
        .state
        .restage_publication_metadata(certified)
        .unwrap()
    {
        PublicationAttempt::Rebase(intent) => intent,
        PublicationAttempt::Settled(commit) => panic!("expected semantic rebase, got {commit:?}"),
        PublicationAttempt::RestageMetadata(_) => {
            panic!("expected semantic rebase, got metadata restage")
        }
    };
    assert!(Arc::ptr_eq(&retained, &intent));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    let ExecutionPublication::Bindings(base) = resident
        .state
        .restage_execution_publication(owner, retained)
        .unwrap()
    else {
        panic!("retained binding publication must not reserve a declaration join")
    };
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(base.stage().unwrap(), &decision)
            .unwrap(),
        PublicationAttempt::Settled(PublicManifestCommit::Durable)
    ));
    assert_eq!(
        resident
            .state
            .resolve_in(source.scope(), "held")
            .unwrap()
            .id,
        held
    );
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        compiler_requests
    );
}

#[test]
fn raw_visibility_mutation_does_not_issue_a_current_compiler_world() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, _recovery) = captured_session(root.path(), 9896, false);
    let source = bootstrap_scope(&mut resident, &recipe, None);
    let execution = begin(&mut resident, &source, None);
    resident.freeze_private_execution(&execution).unwrap();
    resident.state.advance_public_visibility(source.scope());
    let refused = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, _| resident.begin_ephemeral_private_execution(source.scope()),
    );
    assert!(
        matches!(refused, Err(SessionError::MissingPublishedCompilerWorld(scope)) if scope == source.scope())
    );
}

#[test]
fn declaration_rejection_baseline_refuses_retired_public_owner() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, _recovery) = captured_session(root.path(), 9894, false);
    let source = bootstrap_scope(&mut resident, &recipe, None);
    let public = source.scope();
    let admission = begin(&mut resident, &source, None);
    let private = admission.private_scope();
    execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &admission,
        "retiredAnswer :: Int\nretiredAnswer = 1",
    );
    let intent = resident.freeze_private_execution(&admission).unwrap();
    let rejected = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            let ExecutionPublication::Declarations(base) = resident
                .state
                .restage_ephemeral_execution_publication(intent)
                .unwrap()
            else {
                panic!("actual declaration publication")
            };
            let accepted = certify(base, report);
            crate::session::paired_publication::tests::reject_missing_export(
                accepted,
                "retiredAnswer",
                report,
            )
        },
    );
    assert!(matches!(
        resident
            .revalidate_declaration_rejection(&rejected)
            .unwrap(),
        crate::session::DeclarationPublicationRejection::Rejected { .. }
    ));
    resident.retire_scope(public);
    assert!(resident.state.scope_tree().is_live(private));
    assert!(matches!(
        resident.revalidate_declaration_rejection(&rejected),
        Err(crate::session::SessionError::StaleStagedDeclaration)
    ));
}

#[test]
fn library_replacement_under_same_runtime_owner_refuses_held_publication_and_intent() {
    let root = tempfile::tempdir().unwrap();
    let (mut resident, recipe, _recovery) = captured_session(root.path(), 9895, false);
    let source = bootstrap_scope(&mut resident, &recipe, None);
    let admission = begin(&mut resident, &source, None);
    let intent = resident.freeze_private_execution(&admission).unwrap();
    let ExecutionPublication::Bindings(base) = resident
        .state
        .restage_ephemeral_execution_publication(intent.clone())
        .unwrap()
    else {
        panic!("bindings")
    };
    let before_first_freeze = begin(&mut resident, &source, None);
    let certified = CertifiedPublication::Bindings(base.clone());
    let ticket = base.clone().stage().unwrap();
    let library = SessionLib::open(
        SessionId(9895),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap();
    *resident.state.lib_mut() = library;
    assert!(matches!(
        resident.freeze_private_execution(&before_first_freeze),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert!(matches!(
        resident
            .state
            .compile_view_for_execution(&before_first_freeze),
        Err(SessionError::StaleStagedDeclaration)
    ));
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(ticket, &PublicationDecision::new())
            .unwrap(),
        PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
    ));
    assert!(matches!(
        resident
            .state
            .restage_publication_metadata(certified)
            .unwrap(),
        PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
    ));
    assert!(matches!(
        resident
            .state
            .restage_ephemeral_execution_publication(intent),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert_stale_baseline(&resident.state, &base);
    let _removed_library = resident.state.detach_library_for_test().unwrap();
    assert!(matches!(
        resident.freeze_private_execution(&before_first_freeze),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert!(matches!(
        resident
            .state
            .compile_view_for_execution(&before_first_freeze),
        Err(SessionError::StaleStagedDeclaration)
    ));
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 32, ..proptest::test_runner::Config::default() })]
    #[test]
    fn bounded_interference_then_fair_drain_preserves_public_owners(
        interference in proptest::collection::vec(0u8..4, 0..6),
        value_a in -100i16..100,
        value_b in -100i16..100,
    ) {
        let root = tempfile::tempdir().unwrap();
        let (mut resident, recipe, recovery) = captured_session(root.path(), 9893, true);
        let owner_a = owner("root/progress-a");
        let owner_b = owner("root/progress-b");
        let source_a = bootstrap_scope(&mut resident, &recipe, Some(&owner_a));
        let source_b = bootstrap_scope(&mut resident, &recipe, Some(&owner_b));
        let admission_a = begin(&mut resident, &source_a, Some(&owner_a));
        execute_fixture_cell_for(&mut resident, &source_a, &recipe, &admission_a, &format!("let winner = ({value_a} :: Int)"));
        let expected_a = resident.state.resolve_in(admission_a.private_scope(), "winner").unwrap().id;
        let intent_a = resident.freeze_private_execution(&admission_a).unwrap();
        let ExecutionPublication::Bindings(base) = resident.state.restage_execution_publication(owner_a.clone(), intent_a.clone()).unwrap() else { panic!("bindings") };
        let mut ticket = Some(base.stage().unwrap());
        let decision = PublicationDecision::new();
        let model_owners = BTreeSet::from([owner_a.clone(), owner_b.clone()]);
        let mut expected_b = None;
        let mut expected_b_value = value_b;
        let mut metadata_retries = 0;
        let mut semantic_retries = 0;
        let mut last_generation = resident.state.lib().generation();
        // Force both failure classes, then generate mixtures. End on a freshly
        // staged A followed by a sibling B, so accepting A without a further
        // refresh is observable even for an empty generated history.
        for (step, action) in [1, 3].into_iter().chain(interference).chain([1, 2]).enumerate() {
            let revision = resident.state.lib().log.publication_revision();
            match action {
                0 => { resident.state.lib_mut().reserve_join_generation_durable().unwrap(); }
                1 => { resident.state.lib_mut().reserve_declaration_generations_durable(65).unwrap(); }
                2 => {
                    let b = begin(&mut resident, &source_b, Some(&owner_b));
                    expected_b_value = value_b + step as i16;
                    execute_fixture_cell_for(&mut resident, &source_b, &recipe, &b, &format!("let sibling = ({expected_b_value} :: Int)"));
                    let id = resident.state.resolve_in(b.private_scope(), "sibling").unwrap().id;
                    if let Some(previous) = expected_b { proptest::prop_assert_ne!(id, previous); }
                    expected_b = Some(id);
                    let intent_b = resident.freeze_private_execution(&b).unwrap();
                    let ExecutionPublication::Bindings(base) = resident.state.restage_execution_publication(owner_b.clone(), intent_b).unwrap() else { panic!("bindings") };
                    proptest::prop_assert!(matches!(resident.state.attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new()).unwrap(), PublicationAttempt::Settled(PublicManifestCommit::Durable)));
                }
                3 => {
                    let concurrent = begin(&mut resident, &source_a, Some(&owner_a));
                    execute_fixture_cell_for(&mut resident, &source_a, &recipe, &concurrent, &format!("let winner = ({} :: Int)", value_a as i32 + 1000 + step as i32));
                    let id = resident.state.resolve_in(concurrent.private_scope(), "winner").unwrap().id;
                    proptest::prop_assert_ne!(id, expected_a);
                    let frozen = resident.freeze_private_execution(&concurrent).unwrap();
                    let ExecutionPublication::Bindings(base) = resident.state.restage_execution_publication(owner_a.clone(), frozen).unwrap() else { panic!("concurrent binding") };
                    proptest::prop_assert!(matches!(resident.state.attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new()).unwrap(), PublicationAttempt::Settled(PublicManifestCommit::Durable)));
                }
                _ => unreachable!(),
            }
            if action <= 1 { proptest::prop_assert_eq!(resident.state.lib().log.publication_revision(), revision); }
            proptest::prop_assert!(resident.state.lib().generation() >= last_generation);
            last_generation = resident.state.lib().generation();
            let compiler_requests = tidepool_extract_cmd::extract_spawn_count();
            // Independent sibling edits can accumulate on the held ticket.
            // Only a changed ceiling or our own winner forces a retry.
            if action == 0 || action == 2 { continue; }
            ticket = Some(match resident.state.attempt_public_manifest(ticket.take().unwrap(), &decision).unwrap() {
                PublicationAttempt::RestageMetadata(certified) => {
                    proptest::prop_assert_eq!(action, 1);
                    metadata_retries += 1;
                    let PublicationAttempt::RestageMetadata(certified) = resident.state.restage_publication_metadata(certified).unwrap() else { panic!("no new interference during refresh") };
                    certified.stage().unwrap()
                }
                PublicationAttempt::Rebase(retained) => {
                    proptest::prop_assert_eq!(action, 3);
                    semantic_retries += 1;
                    proptest::prop_assert!(Arc::ptr_eq(&retained, &intent_a));
                    let ExecutionPublication::Bindings(base) = resident.state.restage_execution_publication(owner_a.clone(), retained).unwrap() else { panic!("binding-only intent never reserves a join") };
                    base.stage().unwrap()
                }
                PublicationAttempt::Settled(PublicManifestCommit::Durable) => panic!("each attempted interference changed the captured baseline"),
                _ => panic!("bounded valid interference cannot terminate execution"),
            });
            proptest::prop_assert_eq!(decision.phase(), PublicationPhase::Running);
            proptest::prop_assert_eq!(tidepool_extract_cmd::extract_spawn_count(), compiler_requests);
        }
        let compiler_requests = tidepool_extract_cmd::extract_spawn_count();
        proptest::prop_assert!(matches!(
            resident.state.attempt_public_manifest(ticket.unwrap(), &decision).unwrap(),
            PublicationAttempt::Settled(PublicManifestCommit::Durable)
        ), "a disjoint sibling write must not force metadata restaging");
        proptest::prop_assert_eq!(tidepool_extract_cmd::extract_spawn_count(), compiler_requests);
        proptest::prop_assert_eq!(decision.phase(), PublicationPhase::Published);
        proptest::prop_assert!(metadata_retries >= 1, "durable metadata interference must be observed");
        proptest::prop_assert!(semantic_retries >= 1, "public-winner interference must be observed");
        let expected_b = expected_b.unwrap();
        let previous = resident.run_context();
        for (scope, name, id, value) in [
            (source_a.scope(), "winner", expected_a, value_a),
            (source_b.scope(), "sibling", expected_b, expected_b_value),
        ] {
            proptest::prop_assert_eq!(resident.state.resolve_in(scope, name).unwrap().id, id);
            // Only this notebook's run context can take custody of the published value.
            proptest::prop_assert!(matches!(
                resident.retain_binding_custody_in(scope, name, id),
                Err(ResidentError::Prepared(PreparedRuntimeError::SourceScopeAdmission))
            ));
            resident.set_run_context(SessionRunContext { lexical_scope: scope, ..previous }).unwrap();
            let custody = resident.retain_binding_custody_in(scope, name, id).unwrap().unwrap();
            proptest::prop_assert_eq!(resident.render_retained_preview(&custody, 64), Some(value.to_string()));
            drop(custody);
            resident.set_run_context(previous).unwrap();
        }
        let cold = recovery::load_domain_graph(Arc::new(RunRecoveryStore::open(recovery.as_ref().unwrap().store.path()).unwrap()), RecoveryDomainId::Root).unwrap();
        let observed = cold.public_surfaces().map(|surface| surface.owner.clone()).collect::<BTreeSet<_>>();
        proptest::prop_assert_eq!(observed, model_owners);
        proptest::prop_assert_eq!(cold.surface(&owner_a).unwrap().unwrap().bindings["winner"].variable, expected_a.raw());
        proptest::prop_assert_eq!(cold.surface(&owner_b).unwrap().unwrap().bindings["sibling"].variable, expected_b.raw());
        proptest::prop_assert_eq!(resident.state.lib().generation(), last_generation);
    }
}
