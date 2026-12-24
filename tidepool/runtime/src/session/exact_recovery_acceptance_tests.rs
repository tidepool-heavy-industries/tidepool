use super::*;
use crate::session::*;
use std::sync::Arc;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::ActorPath;
use tidepool_testing::effect_surface::TestEffectSurface;

pub(super) fn owner(incarnation: u64) -> RecoveryPublicOwner {
    RecoveryPublicOwner::new(&ActorPath::parse("root/recovered").unwrap(), incarnation).unwrap()
}

use crate::session::recovery_test_fixture::{domain_state, graph, RecoveryFixture};
pub(in crate::session) use crate::session::recovery_test_fixture::{run_owner, TestRunOwner};

use super::world_cell_test_support::FixtureOutput as EmptyOutput;

pub(super) struct RecoveryWorld {
    pub(super) resident: ResidentSession<frunk::HNil, EmptyOutput>,
    pub(super) source: Arc<RuntimeLexicalScopeLease>,
    pub(super) recipe: super::world_cell_test_support::InputRecipe,
}

pub(super) fn recovery_world(
    lib: SessionLib,
    effects: &TestEffectSurface,
    public_owner: Option<RecoveryPublicOwner>,
) -> RecoveryWorld {
    use super::world_cell_test_support::{bootstrap_world_for, InputRecipe};
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut resident = ResidentSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        1024 * 1024,
        Some(lib.with_validation_include(recipe.include.clone())),
    );
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    if let Some(owner) = public_owner {
        assert!(matches!(
            resident
                .initialize_durable_public_scope(owner, source.scope())
                .unwrap(),
            PublicManifestCommit::Durable
        ));
    }
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: source.scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    RecoveryWorld {
        resident,
        source,
        recipe,
    }
}

pub(super) fn begin_recovery_execution(
    world: &mut RecoveryWorld,
) -> Arc<PrivateExecutionAdmission> {
    let public = world.source.scope();
    Arc::new(
        super::world_cell_test_support::source_action_with_original(
            &mut world.resident,
            world.source.original_source().clone(),
            |resident, _| resident.begin_private_execution(public),
        )
        .unwrap(),
    )
}

pub(super) fn complete_recovery_cell(
    world: &mut RecoveryWorld,
    execution: &Arc<PrivateExecutionAdmission>,
    source: &str,
) -> (Generation, Vec<Generation>, Arc<RuntimeCheckedPrefix>) {
    super::world_cell_test_support::execute_fixture_cell_for(
        &mut world.resident,
        &world.source,
        &world.recipe,
        execution,
        source,
    )
}

pub(super) fn publish_recovery_world(
    world: &mut RecoveryWorld,
    execution: &Arc<PrivateExecutionAdmission>,
    public_owner: RecoveryPublicOwner,
) {
    let frozen = world.resident.freeze_private_execution(execution).unwrap();
    let certified = super::world_cell_test_support::source_action_with_original(
        &mut world.resident,
        world.source.original_source().clone(),
        |resident, report| {
            let ExecutionPublication::Declarations(base) = resident
                .restage_execution_publication(public_owner, frozen)
                .unwrap()
            else {
                panic!("checked authored items require a declaration publication");
            };
            base.certify(report)
        },
    )
    .unwrap();
    let CertifiedDeclarationPublication::Accepted(accepted) = certified else {
        panic!("completed recovery World must publish");
    };
    assert!(matches!(
        world
            .resident
            .state
            .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new(),)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
}

pub(in crate::session) struct PublishedShadowRecovery {
    pub old_root: tidepool_toolchain::exact_context::ContextRoot,
    pub old_lexical_root: tidepool_toolchain::declaration_join::ExactModuleIdentity,
    pub old_selection: tidepool_toolchain::artifact_inventory::ArtifactGraphSelection,
    pub current_root: tidepool_toolchain::exact_context::ContextRoot,
    pub current_lexical_root: tidepool_toolchain::declaration_join::ExactModuleIdentity,
}

pub(in crate::session) fn published_shadow_recovery(
    lib: SessionLib,
    effects: &TestEffectSurface,
    public_owner: RecoveryPublicOwner,
) -> PublishedShadowRecovery {
    let mut world = recovery_world(lib, effects, Some(public_owner.clone()));
    let execution = begin_recovery_execution(&mut world);
    let (old_tip, _, _) = complete_recovery_cell(
        &mut world,
        &execution,
        include_str!("fixtures/recovery-original.hs"),
    );
    let old_node = graph(world.resident.state.lib())
        .node(old_tip)
        .unwrap()
        .unwrap();
    let old_root = old_node.context_root.clone();
    let old_lexical_root = old_node.lexical_roots[0].clone();
    let old_selection = world
        .resident
        .compile_view_in(execution.private_scope())
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .artifact_view()
        .capture_graph_selection();
    complete_recovery_cell(
        &mut world,
        &execution,
        "answer :: Int -> Int\nanswer value = value + 100",
    );
    publish_recovery_world(&mut world, &execution, public_owner.clone());
    let public = world.source.scope();
    let state = world.resident.state.lib();
    let current_node = graph(state).node(state.scope_tip(public)).unwrap().unwrap();
    let current_lexical_root = current_node.lexical_roots[0].clone();
    let current_root = graph(state)
        .surface(&public_owner)
        .unwrap()
        .unwrap()
        .context_root
        .clone()
        .unwrap();
    assert_ne!(old_root, current_root);
    // Acquire the persisted selection independently of the live World before
    // lending only immutable expectations to the hydration owner's test.
    let reopened = graph(state).acquire_context(&current_root).unwrap();
    assert_eq!(
        reopened.snapshot().graph_selection().unwrap(),
        world
            .resident
            .compile_view_in(public)
            .unwrap()
            .exact_declaration_context()
            .unwrap()
            .artifact_view()
            .capture_graph_selection()
    );
    PublishedShadowRecovery {
        old_root,
        old_lexical_root,
        old_selection,
        current_root,
        current_lexical_root,
    }
}

fn assert_durable_recovery_admission(
    resident: &mut ResidentSession<frunk::HNil, EmptyOutput>,
    recipe: &super::world_cell_test_support::InputRecipe,
    scope: ScopeId,
    public_owner: &RecoveryPublicOwner,
    expected: &PublicVisibilitySnapshot,
) -> Arc<RuntimeLexicalScopeLease> {
    let source = resident.state.prepared_lexical_scope_lease(scope).unwrap();
    super::world_cell_test_support::bootstrap_world_for(resident, recipe, &source);
    let execution = super::world_cell_test_support::source_action_with_original(
        resident,
        source.original_source().clone(),
        |resident, _| resident.begin_durable_private_execution(public_owner, scope),
    )
    .unwrap();
    assert_eq!(execution.admitted_public().unwrap(), expected);
    resident.retire_scope(execution.private_scope());
    source
}

pub(super) struct TestSuccessor {
    pub(super) run: Arc<TestRunOwner>,
    pub(super) session: SessionId,
    pub(super) target: ScopeId,
}
impl RecoverySuccessorAuthority for TestSuccessor {
    fn validate_successor(
        &self,
        root: &Path,
        old: &RecoveryPublicOwner,
        new: &RecoveryPublicOwner,
        session: SessionId,
        target: ScopeId,
    ) -> std::io::Result<bool> {
        Ok(self.run.owns_run(root)?
            && old == &owner(1)
            && new == &owner(2)
            && session == self.session
            && target == self.target)
    }
}

pub(super) fn library(id: u64, recovery: &RecoveryFixture, include: &[PathBuf]) -> SessionLib {
    let artifact_root = recovery.store.path().parent().unwrap().join("compiler");
    let mut lib = SessionLib::open(SessionId(id), &artifact_root)
        .unwrap()
        .with_validation_include(include.to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    lib
}

pub(super) fn reopen_recovery_world(
    lib: SessionLib,
    effects: &TestEffectSurface,
    owner: &RecoveryPublicOwner,
) -> RecoveryWorld {
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    let scope = persistent.recover_public_scope(owner).unwrap();
    assert!(persistent
        .public_visibility_snapshot_in(scope)
        .unwrap()
        .bindings()
        .is_empty());
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, EmptyOutput, persistent);
    let source = resident
        .adopt_initial_notebook_scope_with_source(scope, None)
        .unwrap();
    let recipe = super::world_cell_test_support::InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    super::world_cell_test_support::bootstrap_public_world_for(
        &mut resident,
        &recipe,
        &source,
        Some(owner),
    );
    RecoveryWorld {
        resident,
        source,
        recipe,
    }
}

fn store_status(report: &DeclarationRecoveryReport) -> NativeStoreStatus {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(report.store_status())
}

#[test]
fn recovered_binding_losses_follow_subsequent_public_winners() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let owner = owner(1);
    let mut original = recovery_world(
        library(4431, &recovery, effects.include_paths()),
        &effects,
        Some(owner.clone()),
    );
    let execution = begin_recovery_execution(&mut original);
    complete_recovery_cell(
        &mut original,
        &execution,
        "seedValue :: Int\nseedValue = 17\nstillLost <- pure seedValue\nnewValue <- pure seedValue\nnewDecl <- pure seedValue",
    );
    publish_recovery_world(&mut original, &execution, owner.clone());
    let original_loss = |name: &'static str| UnavailableBinding {
        name,
        session: original.resident.state.lib().session_id(),
        variable: original
            .resident
            .current_binding_in(original.source.scope(), name)
            .unwrap()
            .0,
    };
    let still_lost = original_loss("stillLost");
    let replaced_value = original_loss("newValue");
    let replaced_decl = original_loss("newDecl");
    drop(execution);
    drop(original);
    let reopened = RecoveryFixture::reopen(recovery.owner.clone());
    let mut successor = reopen_recovery_world(
        library(4432, &reopened, effects.include_paths()),
        &effects,
        &owner,
    );
    let scope = successor.source.scope();
    assert_eq!(
        successor
            .resident
            .declaration_recovery_report_in(scope)
            .unwrap()
            .unwrap()
            .unavailable_bindings()
            .collect::<Vec<_>>(),
        [replaced_decl, replaced_value, still_lost]
    );
    let execution = begin_recovery_execution(&mut successor);
    complete_recovery_cell(
        &mut successor,
        &execution,
        "newDecl :: Int\nnewDecl = 23\nnewValue <- pure (newDecl + 1)",
    );
    publish_recovery_world(&mut successor, &execution, owner.clone());
    assert_eq!(
        successor
            .resident
            .declaration_recovery_report_in(scope)
            .unwrap()
            .unwrap()
            .unavailable_bindings()
            .collect::<Vec<_>>(),
        [still_lost]
    );
    let new_loss = UnavailableBinding {
        name: "newValue",
        session: successor.resident.state.lib().session_id(),
        variable: successor
            .resident
            .current_binding_in(scope, "newValue")
            .unwrap()
            .0,
    };
    drop(execution);
    drop(successor);
    let third = RecoveryFixture::reopen(recovery.owner.clone());
    let mut recovered =
        PersistentSession::new(Some(library(4433, &third, effects.include_paths())), 1024);
    let scope = recovered.recover_public_scope(&owner).unwrap();
    let report = recovered
        .declaration_recovery_report_in(scope)
        .unwrap()
        .unwrap();
    assert_eq!(report.source_session, SessionId(4431));
    assert_eq!(report.successor_session, SessionId(4433));
    assert_eq!(
        report.unavailable_bindings().collect::<Vec<_>>(),
        [new_loss, still_lost]
    );
}

#[test]
fn recovered_names_do_not_capture_generated_cell_support() {
    use super::world_cell_test_support::plan_fixture_specification_for;
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let owner = owner(1);
    let mut world = recovery_world(
        library(4434, &recovery, effects.include_paths()),
        &effects,
        Some(owner.clone()),
    );
    let execution = begin_recovery_execution(&mut world);
    complete_recovery_cell(
        &mut world,
        &execution,
        "seed :: Int\nseed = 41\nlet id = seed\nlet pure = seed",
    );
    publish_recovery_world(&mut world, &execution, owner.clone());
    drop(execution);
    drop(world);

    let reopened = RecoveryFixture::reopen(recovery.owner.clone());
    let mut world = reopen_recovery_world(
        library(4435, &reopened, effects.include_paths()),
        &effects,
        &owner,
    );
    let lost = world
        .resident
        .declaration_recovery_report_in(world.source.scope())
        .unwrap()
        .unwrap();
    assert_eq!(
        lost.unavailable_bindings()
            .map(|binding| binding.name)
            .collect::<Vec<_>>(),
        ["id", "pure"]
    );

    // The resident compiler and the explicit template both need an effect-row
    // pin even for a bare value. Neither helper may depend on user resolution.
    let execution = begin_recovery_execution(&mut world);
    let spec = Arc::new(tidepool_extract_cmd::WorldCellRecipe {
        source: "seed + 1".into(),
        environment: tidepool_extract_cmd::WorldCellEnvironment::Resident {
            preamble: resident_world_cell_environment(&world.recipe.preamble, ""),
            effect_row: world.recipe.row.clone(),
        },
    });
    let work =
        plan_fixture_specification_for(&mut world.resident, spec, execution.clone()).unwrap();
    tidepool_testing::with_settlement(|report| turn::compile_cell_program_admitted(work, report))
        .expect("ordinary resident cell after a lost Prelude name");
    world.resident.retire_scope(execution.private_scope());

    let execution = begin_recovery_execution(&mut world);
    complete_recovery_cell(
        &mut world,
        &execution,
        "import qualified Prelude as P\nif seed + 1 == 42 then P.pure () else P.error \"wrong recovered value\"",
    );
    world.resident.retire_scope(execution.private_scope());
}

#[test]
fn recovered_owner_validation_checks_the_current_domain_without_minting_scopes() {
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut session = PersistentSession::new(Some(library(4410, &recovery, &[])), 1024);
    let public = session.mint_isolated_scope();
    session
        .initialize_durable_public_scope(owner(1), public)
        .unwrap();
    let before_scope_count = session.bindings().scope_count();
    let before_visibility = session.public_visibility_snapshot_in(public);
    let before_domain = domain_state(session.lib());
    assert!(session
        .lib()
        .validate_recovered_public_owner(&owner(1))
        .unwrap());
    assert!(!session.validate_recovered_public_owner(&owner(2)).unwrap());
    assert_eq!(session.bindings().scope_count(), before_scope_count);
    assert_eq!(
        session.public_visibility_snapshot_in(public),
        before_visibility
    );
    assert_eq!(domain_state(session.lib()), before_domain);

    let mut sibling = library(4412, &recovery, &[]);
    sibling.reserve_join_generation_durable().unwrap();
    assert!(session.validate_recovered_public_owner(&owner(1)).is_err());
    assert_eq!(session.bindings().scope_count(), before_scope_count);
}

#[test]
fn recovered_owner_validation_retains_and_revalidates_the_actual_run_authority() {
    struct RevocableRun {
        retained: Arc<TestRunOwner>,
        admitted: std::sync::atomic::AtomicBool,
    }
    impl RecoveryRunAuthority for RevocableRun {
        fn owns_run(&self, root: &Path) -> std::io::Result<bool> {
            Ok(self.admitted.load(std::sync::atomic::Ordering::Acquire)
                && self.retained.owns_run(root)?)
        }
    }
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let retained = Arc::new(RevocableRun {
        retained: recovery.owner.clone(),
        admitted: std::sync::atomic::AtomicBool::new(true),
    });
    let mut lib = SessionLib::open(
        SessionId(4411),
        recovery.store.path().parent().unwrap().join("compiler"),
    )
    .unwrap();
    tidepool_testing::with_settlement(|settlement| {
        lib.attach_owned_recovery_domain(
            recovery.store.clone(),
            crate::session::recovery_store::RecoveryDomainId::Root,
            lib.include_dir().canonicalize().unwrap(),
            retained.clone(),
            settlement,
        )
    })
    .unwrap();
    let mut session = PersistentSession::new(Some(lib), 1024);
    let public = session.mint_isolated_scope();
    session
        .initialize_durable_public_scope(owner(1), public)
        .unwrap();
    assert!(session.validate_recovered_public_owner(&owner(1)).unwrap());
    retained
        .admitted
        .store(false, std::sync::atomic::Ordering::Release);
    assert!(session.validate_recovered_public_owner(&owner(1)).is_err());
}

#[test]
fn recovered_public_owner_rejects_foreign_admission_and_incarnation_without_effects() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut world = recovery_world(
        library(4401, &recovery, effects.include_paths()),
        &effects,
        Some(owner(1)),
    );
    let public = world.source.scope();
    let admission = begin_recovery_execution(&mut world);
    complete_recovery_cell(&mut world, &admission, "pure ()");
    let first = &mut world.resident.state;
    let intent = first.freeze_private_execution(&admission).unwrap();
    let ExecutionPublication::Bindings(base) = first
        .restage_execution_publication(owner(1), intent.clone())
        .unwrap()
    else {
        panic!("empty execution has a binding-only publication");
    };
    assert!(matches!(
        first
            .attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let published = first.public_visibility_snapshot_in(public).unwrap();
    assert_eq!(
        published.epoch(),
        2,
        "initialization plus one completed publication"
    );
    let before = recovery.state();
    drop(world);
    // Even identical serialized session/scope counters cannot restore this
    // process's admission owner. No heap bindings are fabricated on restart.
    let mut second = PersistentSession::new(Some(library(4401, &recovery, &[])), 1024);
    assert!(second.recover_public_scope(&owner(2)).is_err());
    assert!(second.lib().durable_public_scopes.is_empty());
    let recovered = second.recover_public_scope(&owner(1)).unwrap();
    assert_eq!(
        recovered, public,
        "equal numeric scope IDs do not transfer the runtime owner"
    );
    let snapshot = second.public_visibility_snapshot_in(recovered).unwrap();
    assert_eq!(snapshot.scope(), published.scope());
    assert_eq!(snapshot.epoch(), published.epoch());
    assert_eq!(snapshot.declaration_tip(), published.declaration_tip());
    assert!(published.machine_incarnation().is_some());
    assert!(!published.source_instances().is_empty());
    assert_eq!(snapshot.machine_incarnation(), None);
    assert!(snapshot.bindings().is_empty());
    assert!(snapshot.source_instances().is_empty());
    assert!(matches!(
        second.freeze_private_execution(&admission),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert!(matches!(
        second.restage_execution_publication(owner(1), intent),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert!(second.recover_public_scope(&owner(1)).is_err());
    assert_eq!(
        second.public_visibility_snapshot_in(recovered),
        Some(snapshot)
    );
    assert_eq!(recovery.state(), before);
}

#[test]
fn captured_value_shadow_cannot_reveal_a_retired_declaration_on_recovery() {
    use super::world_cell_test_support::{
        assert_world_expression, bootstrap_world_for, observation_scaffold, observe_world_question,
        plan_fixture_cell_for,
    };
    use tidepool_toolchain::compiler_world::WorldObservationQuestion;
    use tidepool_toolchain::inspection::{
        NameNamespace, NameQuery, NameScope, QueryError, ScopedReply,
    };

    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let joined = owner(1);
    let before = owner(2);
    let captured = owner(3);
    let mut world = recovery_world(
        library(4441, &recovery, effects.include_paths()),
        &effects,
        Some(joined.clone()),
    );
    let execution = begin_recovery_execution(&mut world);
    let private = execution.private_scope();
    complete_recovery_cell(
        &mut world,
        &execution,
        include_str!("fixtures/recovery-original.hs"),
    );
    capture_earned_context(&mut world.resident.state, private, before.clone());

    complete_recovery_cell(&mut world, &execution, "let answer = (42 :: Int)");
    let winner = world
        .resident
        .current_binding_in(private, "answer")
        .unwrap()
        .0;
    let child = world.resident.state.fork_scope(private).unwrap();
    assert_eq!(
        world
            .resident
            .current_binding_in(child, "answer")
            .unwrap()
            .0,
        winner
    );
    assert!(matches!(
        world
            .resident
            .initialize_durable_public_scope(captured.clone(), child)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    publish_recovery_world(&mut world, &execution, joined.clone());
    assert_eq!(
        world
            .resident
            .current_binding_in(world.source.scope(), "answer")
            .unwrap()
            .0,
        winner
    );
    let loss = UnavailableBinding {
        name: "answer",
        session: world.resident.state.lib().session_id(),
        variable: winner,
    };
    drop(execution);
    drop(world);
    let run = recovery.owner.clone();
    drop(recovery);

    let reopened = RecoveryFixture::reopen(run.clone());
    let mut world = reopen_recovery_world(
        library(4442, &reopened, effects.include_paths()),
        &effects,
        &captured,
    );
    let check_loss = |world: &RecoveryWorld, owner: &RecoveryPublicOwner| {
        let surface = graph(world.resident.state.lib())
            .surface(owner)
            .unwrap()
            .unwrap();
        let lost = surface.bindings.get("answer").unwrap();
        assert_eq!(
            (lost.session, lost.variable),
            (loss.session.0, loss.variable.raw())
        );
    };
    check_loss(&world, &joined);
    check_loss(&world, &captured);
    let scaffold = Arc::new(observation_scaffold(&world.recipe, Vec::new()));
    let query = NameQuery {
        scope: NameScope::Current,
        namespace: NameNamespace::Value,
        name: "answer".into(),
    };
    let check_scope = |world: &mut RecoveryWorld, owner: &RecoveryPublicOwner| {
        let source = if owner == &captured {
            world.source.clone()
        } else {
            let scope = world.resident.state.recover_public_scope(owner).unwrap();
            let source = world
                .resident
                .adopt_initial_notebook_scope_with_source(scope, None)
                .unwrap();
            bootstrap_world_for(&mut world.resident, &world.recipe, &source);
            source
        };
        let scope = source.scope();
        assert!(world.resident.current_binding_in(scope, "answer").is_none());
        assert_world_expression(
            &mut world.resident,
            &source,
            &world.recipe,
            &scaffold,
            "makeResult (41 :: Int)",
            "HiddenResult",
        );
        let answer = observe_world_question(
            &mut world.resident,
            &source,
            &world.recipe,
            &scaffold,
            WorldObservationQuestion::Type(query.clone()),
        );
        let exported = world.resident.exact_exports_in(scope, &["answer"]);
        let listed = world
            .resident
            .current_decl_heads_in(scope)
            .into_iter()
            .any(|(name, _)| name == "answer");
        let report = world
            .resident
            .declaration_recovery_report_in(scope)
            .unwrap()
            .unwrap();
        let unavailable = report.unavailable_bindings().collect::<Vec<_>>();
        assert_eq!(report.unavailable_binding_count(), unavailable.len());
        if owner == &before {
            assert!(
                matches!(&answer, ScopedReply::Type(info) if info.identifier.name == "answer"),
                "{owner:?}: {answer:?}"
            );
            assert!(listed);
            exported.unwrap();
            assert_eq!(
                unavailable,
                [],
                "the selected scope still exports answer despite its sibling's loss"
            );
        } else {
            assert_eq!(unavailable, [loss]);
            assert_eq!(
                answer,
                ScopedReply::Error(QueryError::Unknown(query.clone())),
                "losing the checked winner must not expose the previous declaration for {owner:?}"
            );
            assert!(!listed);
            assert!(
                matches!(exported, Err(ExactExportError::UnknownExport { name, .. }) if name == "answer")
            );
        }
        source
    };
    for owner in [&before, &joined, &captured] {
        check_scope(&mut world, owner);
    }

    // The original qualified name remains usable. A normal cell must reject
    // the same occurrence unqualified, even when no inspection is requested.
    let original = world
        .resident
        .state
        .lib()
        .current_recovered_declaration_in(world.source.scope())
        .unwrap();
    assert_world_expression(
        &mut world.resident,
        &world.source,
        &world.recipe,
        &scaffold,
        &format!("{}.answer (41 :: Int)", original.root().module),
        "Int",
    );
    drop(original);
    let probe = begin_recovery_execution(&mut world);
    let work = plan_fixture_cell_for(
        &mut world.resident,
        &world.recipe,
        "answer (41 :: Int)",
        probe.clone(),
    )
    .unwrap();
    let failure = tidepool_testing::with_settlement(|report| {
        turn::compile_cell_program_admitted(work, report)
    })
    .err()
    .expect("unqualified expression must fail before execution");
    assert!(
        matches!(&failure.cause,
            turn::CellCheckCause::Compiler(crate::CompileError::Diagnostics(diagnostics))
            if diagnostics.iter().any(|diag| diag.message.contains("answer")
                && diag.span.as_ref().is_some_and(|span| span.file == "<cell>" && span.start_line == 1))
        ),
        "{failure:?}"
    );
    drop(probe);

    // A private authored tip still certifies its complete ancestry. The new
    // public join selects only the current heads. Both must survive reopening.
    let recaptured = owner(4);
    let edit = begin_recovery_execution(&mut world);
    complete_recovery_cell(&mut world, &edit, "another :: Int\nanother = 53");
    capture_earned_context(
        &mut world.resident.state,
        edit.private_scope(),
        recaptured.clone(),
    );
    publish_recovery_world(&mut world, &edit, captured.clone());
    drop(edit);
    check_scope(&mut world, &captured);
    let joined_tip = world
        .resident
        .state
        .lib()
        .current_joined_declaration_in(world.source.scope())
        .unwrap();
    assert!(joined_tip
        .exports()
        .iter()
        .all(|group| group.head.occurrence != "answer"));
    drop(joined_tip);
    drop(world);
    drop(reopened);

    let third = RecoveryFixture::reopen(run);
    let mut world = reopen_recovery_world(
        library(4443, &third, effects.include_paths()),
        &effects,
        &captured,
    );
    check_loss(&world, &recaptured);
    check_loss(&world, &captured);
    let sibling = check_scope(&mut world, &recaptured);
    check_scope(&mut world, &captured);
    let replacement = begin_recovery_execution(&mut world);
    complete_recovery_cell(
        &mut world,
        &replacement,
        concat!(
            "answer :: Bool\nanswer = True\n",
            "if answer && (case makeResult (41 :: Int) of { HiddenResult n -> n == 42 }) ",
            "then pure () else error \"lost original declaration\"",
        ),
    );
    publish_recovery_world(&mut world, &replacement, captured.clone());
    assert_world_expression(
        &mut world.resident,
        &world.source,
        &world.recipe,
        &scaffold,
        "answer",
        "Bool",
    );
    let surface = graph(world.resident.state.lib())
        .surface(&captured)
        .unwrap()
        .unwrap();
    assert!(!surface.bindings.contains_key("answer"));
    check_loss(&world, &recaptured);
    let current = world.source.scope();
    let report = world
        .resident
        .declaration_recovery_report_in(current)
        .unwrap()
        .unwrap();
    assert_eq!(
        report.tip,
        DeclarationRecoveryTip::Current(world.resident.state.lib().scope_tip(current))
    );
    assert_eq!(report.unavailable_binding_count(), 0);
    let sibling_report = world
        .resident
        .declaration_recovery_report_in(sibling.scope())
        .unwrap()
        .unwrap();
    assert!(
        matches!(sibling_report.tip, DeclarationRecoveryTip::Restored { generation, .. }
        if generation == world.resident.state.lib().scope_tip(sibling.scope()))
    );
    assert_eq!(
        sibling_report.unavailable_bindings().collect::<Vec<_>>(),
        [loss]
    );
}

#[test]
fn materialization_retraction_attaches_authored_owner_before_publication() {
    tidepool_testing::eval_harness::require_extract();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let mut world = recovery_world(
        library(4412, &recovery, effects.include_paths()),
        &effects,
        Some(owner(1)),
    );
    let admission = begin_recovery_execution(&mut world);
    let private = admission.private_scope();
    let (generation, _, _) = complete_recovery_cell(
        &mut world,
        &admission,
        include_str!("fixtures/recovery-original.hs"),
    );
    let authored_owner = world
        .resident
        .state
        .lib()
        .log
        .certified_authored_at(generation)
        .unwrap()
        .product()
        .home_code_owner();
    complete_recovery_cell(&mut world, &admission, "let existing = (7 :: Int)");
    complete_recovery_cell(&mut world, &admission, "let answer = (42 :: Int)");
    let previous = world.resident.run_context();
    world
        .resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..previous
        })
        .unwrap();
    for (name, preview) in [("existing", "7"), ("answer", "42")] {
        let (id, ..) = world.resident.current_binding_in(private, name).unwrap();
        let custody = world
            .resident
            .retain_binding_custody_in(private, name, id)
            .unwrap()
            .unwrap();
        assert_eq!(
            world.resident.render_retained_preview(&custody, 64),
            Some(preview.into())
        );
    }
    world.resident.set_run_context(previous).unwrap();
    let session = &mut world.resident.state;
    let selection = session
        .bindings()
        .native_domain_selection_in(private)
        .unwrap();
    assert_eq!(
        selection
            .domain_for_owner(selection.current(), &authored_owner)
            .unwrap(),
        selection.current()
    );
    publish_recovery_world(&mut world, &admission, owner(1));
    for name in ["existing", "answer"] {
        assert_eq!(
            world
                .resident
                .current_binding_in(world.source.scope(), name)
                .unwrap()
                .0,
            world.resident.current_binding_in(private, name).unwrap().0
        );
    }
}

fn capture_earned_context(
    producer: &mut PersistentSession,
    source: ScopeId,
    public_owner: RecoveryPublicOwner,
) -> (ScopeId, tidepool_toolchain::exact_context::ContextRoot) {
    let original = producer
        .lib()
        .current_exact_context_in(source)
        .expect("the actual authored declaration issued a compiler context");
    assert!(!original.compiler_input_roles().is_empty());
    let selection = original.snapshot().graph_selection().unwrap();
    let child = producer.fork_scope(source).unwrap();
    let before = producer.public_visibility_snapshot_in(child).unwrap();
    let (outcome, work) = crate::session::recovery::observe_context_materialization(|| {
        producer.initialize_durable_public_scope(public_owner.clone(), child)
    });
    assert!(matches!(outcome.unwrap(), PublicManifestCommit::Durable));
    assert_eq!(
        work,
        crate::session::recovery::ContextMaterializationWork::default()
    );
    let after = producer.public_visibility_snapshot_in(child).unwrap();
    assert_eq!(after.bindings(), before.bindings());
    assert_eq!(after.source_instances(), before.source_instances());
    assert_eq!(after.declaration_tip(), before.declaration_tip());
    assert_eq!(after.epoch(), before.epoch() + 1);
    let captured = producer.lib().current_exact_context_in(child).unwrap();
    assert!(Arc::ptr_eq(&original, &captured));
    assert_eq!(captured.snapshot().graph_selection().unwrap(), selection);
    let root = graph(producer.lib())
        .surface(&public_owner)
        .unwrap()
        .unwrap()
        .context_root
        .clone()
        .expect("a nonempty published context has a durable root");
    eprintln!(
        "earned context capture owner={public_owner:?} scope={child:?} root={root:?} work={work:?}"
    );
    (child, root)
}

#[test]
fn exact_publication_recovery_in_fresh_worker_preserves_originals_checked_shadows_and_raw_retraction_refusal(
) {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let (durable_root, _durable_guard) = match std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        Some(parent) => {
            let parent = PathBuf::from(parent);
            assert!(parent.is_absolute());
            let root = tempfile::Builder::new()
                .prefix("exact-recovery-run-")
                .tempdir_in(parent)
                .unwrap()
                .keep();
            eprintln!("exact-recovery run retained={}", root.display());
            (root, None)
        }
        None => {
            let root = tempfile::tempdir().unwrap();
            (root.path().to_path_buf(), Some(root))
        }
    };
    let recovery = RecoveryFixture::create(&durable_root);
    let mut world = recovery_world(
        library(4402, &recovery, effects.include_paths()),
        &effects,
        Some(owner(1)),
    );
    let public = world.source.scope();
    // Withdrawing a completed value invalidates the checked private frontier.
    let unsupported = begin_recovery_execution(&mut world);
    let (_, _, completed) = complete_recovery_cell(
        &mut world,
        &unsupported,
        "data TemporaryHead = TemporaryHead\nlet temporaryValue = (7 :: Int)",
    );
    let before_public = world
        .resident
        .public_visibility_snapshot_in(public)
        .unwrap();
    let before_prefix = completed.snapshot();
    let private = unsupported.private_scope();
    let id = world
        .resident
        .current_binding_in(private, "temporaryValue")
        .unwrap()
        .0;
    world.resident.retire_binding_owner(id);
    assert!(world
        .resident
        .current_binding_in(private, "temporaryValue")
        .is_none());
    let before_store = recovery.state();
    let before_freeze = tidepool_extract_cmd::extract_spawn_count();
    assert!(matches!(
        world.resident.freeze_private_execution(&unsupported),
        Err(SessionError::WorldCellPublicationBaseStale)
    ));
    assert_eq!(
        world.resident.public_visibility_snapshot_in(public),
        Some(before_public)
    );
    assert_eq!(recovery.state(), before_store);
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before_freeze);
    assert!(Arc::ptr_eq(&before_prefix, &completed.snapshot()));
    world.resident.retire_scope(unsupported.private_scope());
    let admission = begin_recovery_execution(&mut world);
    let (original, original_declarations, _) = complete_recovery_cell(
        &mut world,
        &admission,
        include_str!("fixtures/recovery-original.hs"),
    );
    assert_eq!(original_declarations, vec![original]);
    let producer = &mut world.resident.state;
    let (retained_a, root_a) =
        capture_earned_context(producer, admission.private_scope(), owner(41));
    let (dependent, dependent_declarations, _) = complete_recovery_cell(
        &mut world,
        &admission,
        include_str!("fixtures/recovery-dependent.hs"),
    );
    assert_eq!(dependent_declarations, vec![dependent]);
    let producer = &mut world.resident.state;
    let (retained_b, root_b) =
        capture_earned_context(producer, admission.private_scope(), owner(42));
    assert_ne!(
        root_a, root_b,
        "the dependent declaration changes exact compiler facts"
    );
    let (retained_a_again, root_a_again) = capture_earned_context(producer, retained_a, owner(43));
    assert_ne!(retained_a_again, retained_b);
    assert_eq!(
        root_a_again, root_a,
        "a historical child retains A after parent B"
    );
    let refused_child = producer.fork_scope(retained_a).unwrap();
    let before_refusal = producer
        .public_visibility_snapshot_in(refused_child)
        .unwrap();
    let store_before = domain_state(producer.lib());
    let exact_before = producer
        .lib()
        .current_exact_context_in(refused_child)
        .unwrap();
    recovery
        .store
        .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
    let (refused, work) = crate::session::recovery::observe_context_materialization(|| {
        producer.initialize_durable_public_scope(owner(44), refused_child)
    });
    assert!(matches!(
        refused.unwrap(),
        PublicManifestCommit::Refused { .. }
    ));
    assert_eq!(
        work,
        crate::session::recovery::ContextMaterializationWork::default()
    );
    assert_eq!(
        producer.public_visibility_snapshot_in(refused_child),
        Some(before_refusal)
    );
    assert_eq!(domain_state(producer.lib()), store_before);
    assert!(graph(producer.lib()).surface(&owner(44)).unwrap().is_none());
    assert!(Arc::ptr_eq(
        &producer
            .lib()
            .current_exact_context_in(refused_child)
            .unwrap(),
        &exact_before,
    ));
    let (retried, retry_work) = crate::session::recovery::observe_context_materialization(|| {
        producer.initialize_durable_public_scope(owner(44), refused_child)
    });
    assert!(matches!(retried.unwrap(), PublicManifestCommit::Durable));
    assert_eq!(
        retry_work,
        crate::session::recovery::ContextMaterializationWork::default()
    );
    assert_eq!(
        graph(producer.lib())
            .surface(&owner(44))
            .unwrap()
            .unwrap()
            .context_root
            .as_ref(),
        Some(&root_a),
    );
    // Checked shadows advance the actual compiler World while the earlier
    // Original remains the authority for its hidden transitive dependency.
    complete_recovery_cell(
        &mut world,
        &admission,
        "answer :: Int -> Int\nanswer value = value + 100",
    );
    complete_recovery_cell(
        &mut world,
        &admission,
        "data HiddenResult = PublicResult deriving Show",
    );
    // A captured child can make the authored tip durable before the parent's
    // join flattens the history. Its lexical heads must match that exact tip.
    let producer = &mut world.resident.state;
    let (captured, _) = capture_earned_context(producer, admission.private_scope(), owner(45));
    let authored_tip = producer.lib().scope_tip(captured);
    let certified_heads = producer
        .lib()
        .log
        .certified_exports_at(authored_tip)
        .unwrap()
        .iter()
        .map(|export| crate::session::authored_identity(&export.head))
        .collect::<std::collections::BTreeSet<_>>();
    let projected_heads = graph(producer.lib())
        .interface_projection(&owner(45), &Default::default())
        .unwrap()
        .into_keys()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(projected_heads, certified_heads);
    publish_recovery_world(&mut world, &admission, owner(1));
    let producer = &mut world.resident.state;
    let expected = producer.public_visibility_snapshot_in(public).unwrap();
    let child_owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/exact-recovery/child").unwrap(),
        3,
    )
    .unwrap();
    let child = producer.fork_scope(public).unwrap();
    let parent_surface = recovery
        .store
        .read_public_owner(RecoveryDomainId::Root, &owner(1))
        .unwrap()
        .unwrap();
    assert!(matches!(
        producer
            .initialize_durable_public_scope(child_owner.clone(), child)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let child_snapshot = producer.public_visibility_snapshot_in(child).unwrap();
    assert_eq!(child_snapshot.declaration_tip(), expected.declaration_tip());
    assert_eq!(
        recovery
            .store
            .read_public_owner(RecoveryDomainId::Root, &owner(1))
            .unwrap(),
        Some(parent_surface)
    );
    let _child_source = assert_durable_recovery_admission(
        &mut world.resident,
        &world.recipe,
        child,
        &child_owner,
        &child_snapshot,
    );
    let producer = &mut world.resident.state;
    let additional_owner = RecoveryPublicOwner::new(
        &ActorPath::parse("root/exact-recovery/second-child").unwrap(),
        4,
    )
    .unwrap();
    let additional_child = producer.fork_scope(public).unwrap();
    assert!(matches!(
        producer
            .initialize_durable_public_scope(additional_owner.clone(), additional_child)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let additional_snapshot = producer
        .public_visibility_snapshot_in(additional_child)
        .unwrap();
    assert_eq!(
        additional_snapshot.declaration_tip(),
        expected.declaration_tip()
    );
    let _additional_source = assert_durable_recovery_admission(
        &mut world.resident,
        &world.recipe,
        additional_child,
        &additional_owner,
        &additional_snapshot,
    );
    drop(admission);
    drop(completed);
    drop(unsupported);
    drop(_child_source);
    drop(_additional_source);
    drop(world);
    let removed_source = durable_root.join("compiler/Tidepool/Session");
    assert!(
        removed_source.is_dir(),
        "the issuer actually wrote authored source modules"
    );
    assert!(durable_root.join("compiler/artifacts").is_dir());
    std::fs::remove_dir_all(&removed_source).unwrap();
    assert!(
        !removed_source.exists(),
        "producer authored sources must be absent before recovery"
    );
    // The child reopens retained artifacts with its own run lock. The family
    // rotates the shared compiler service's worker after every physical job.
    let spec = RecoveryChildSpec {
        store_path: recovery.store.path().to_owned(),
        original: original.0,
        dependent: dependent.0,
        epoch: expected.epoch(),
        declaration_tip: expected.declaration_tip().0,
        result_file: durable_root.join("fresh-worker-result.json"),
    };
    drop(recovery);
    let (_, child_test) = concat!(
        module_path!(),
        "::process_helpers::exact_recovery_fresh_process_child"
    )
    .split_once("::")
    .expect("libtest lists modules relative to the crate root");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", child_test, "--ignored", "--nocapture"])
        .env(
            "TIDEPOOL_EXACT_RECOVERY_CHILD",
            serde_json::to_string(&spec).unwrap(),
        )
        .stdin(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "fresh Rust recovery worker failed: {status}"
    );
    let child_pid: u32 = serde_json::from_slice(
        &std::fs::read(&spec.result_file)
            .expect("exact child phase must execute, not match zero tests"),
    )
    .unwrap();
    assert_ne!(
        child_pid,
        std::process::id(),
        "recovery must execute in a distinct Rust process"
    );
    let reopened = RecoveryFixture::reopen(run_owner(&durable_root));
    let successor = reopened
        .store
        .read_public_owner(
            crate::session::recovery_store::RecoveryDomainId::Root,
            &owner(2),
        )
        .unwrap()
        .unwrap();
    assert_eq!(successor.epoch, expected.epoch() + 1);
    assert!(reopened
        .store
        .read_public_owner(
            crate::session::recovery_store::RecoveryDomainId::Root,
            &owner(1)
        )
        .unwrap()
        .is_none());
    for child in [child_owner, additional_owner] {
        let surface = reopened
            .store
            .read_public_owner(
                crate::session::recovery_store::RecoveryDomainId::Root,
                &child,
            )
            .unwrap()
            .unwrap();
        assert_eq!(surface.epoch, 1);
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RecoveryChildSpec {
    store_path: PathBuf,
    original: u64,
    dependent: u64,
    epoch: u64,
    declaration_tip: u64,
    result_file: PathBuf,
}

mod process_helpers {
    use super::*;

    #[test]
    #[ignore = "invoked by the exact fresh-process parent with owned fixture paths"]
    fn exact_recovery_fresh_process_child() {
        let spec = std::env::var("TIDEPOOL_EXACT_RECOVERY_CHILD")
            .expect("fresh-process parent must supply fixture expectations");
        execute_recovery_child(serde_json::from_str(&spec).unwrap());
    }
}

fn execute_recovery_child(spec: RecoveryChildSpec) {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = spec.store_path.parent().unwrap();
    let recovery = RecoveryFixture::reopen(run_owner(durable));
    assert_eq!(recovery.store.path(), spec.store_path);
    let before = published_recovery_state(&recovery);
    let original = Generation(spec.original);
    let dependent = Generation(spec.dependent);
    let recovery_owner = recovery.owner.clone();
    let recovered_library = library(4403, &recovery, effects.include_paths());
    let mut consumer = PersistentSession::new(Some(recovered_library), 1024 * 1024);
    let root = consumer
        .declaration_recovery_report_in(ScopeId::ROOT)
        .unwrap()
        .unwrap();
    assert_eq!(root.tip, DeclarationRecoveryTip::Empty);
    assert_eq!(root.unavailable_binding_count(), 0);
    assert_eq!(consumer.lib().scope_tip(ScopeId::ROOT), Generation(0));
    // Ordinary minting creates an explicit G0 tip: successor transfer must
    // replace it with the recovered tip, not use inheritance-only seeding.
    let public = consumer.fork_scope(ScopeId::ROOT).unwrap();
    assert_same_content(&recovery, &before);
    let other = consumer.mint_isolated_scope();
    for (session, target) in [(SessionId(4404), public), (SessionId(4403), other)] {
        assert!(consumer
            .transfer_recovered_public_owner(
                &owner(1),
                owner(2),
                public,
                Arc::new(TestSuccessor {
                    run: recovery_owner.clone(),
                    session,
                    target
                }),
            )
            .is_err());
        assert!(consumer.lib().durable_public_scopes.is_empty());
        assert_eq!(consumer.lib().scope_tip(public), Generation(0));
        assert_same_content(&recovery, &before);
    }
    assert!(matches!(
        consumer
            .transfer_recovered_public_owner(
                &owner(1),
                owner(2),
                public,
                Arc::new(TestSuccessor {
                    run: recovery_owner,
                    session: SessionId(4403),
                    target: public
                })
            )
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let report = consumer
        .declaration_recovery_report_in(public)
        .unwrap()
        .unwrap();
    assert_eq!(report.successor_session, SessionId(4403));
    assert_eq!(
        report.tip,
        DeclarationRecoveryTip::Restored {
            generation: Generation(spec.declaration_tip),
            root: consumer
                .lib()
                .current_recovered_declaration_in(public)
                .unwrap()
                .root()
                .clone(),
        }
    );
    assert_eq!(store_status(&report), NativeStoreStatus::Ready);
    assert!(report
        .unavailable_bindings()
        .all(|binding| binding.session != SessionId(4403)));
    assert!(consumer.recover_public_scope(&owner(1)).is_err());
    let before = published_recovery_state(&recovery);
    let snapshot = consumer.public_visibility_snapshot_in(public).unwrap();
    assert_eq!(snapshot.declaration_tip(), Generation(spec.declaration_tip));
    assert_eq!(snapshot.epoch(), spec.epoch + 1);
    assert!(snapshot.bindings().is_empty());
    let mut recovered_scopes = vec![(public, owner(2))];
    for (path, incarnation) in [
        ("root/exact-recovery/child", 3),
        ("root/exact-recovery/second-child", 4),
    ] {
        let child_owner =
            RecoveryPublicOwner::new(&ActorPath::parse(path).unwrap(), incarnation).unwrap();
        let child_scope = consumer.recover_public_scope(&child_owner).unwrap();
        let child_snapshot = consumer.public_visibility_snapshot_in(child_scope).unwrap();
        assert_eq!(
            child_snapshot.declaration_tip(),
            Generation(spec.declaration_tip)
        );
        assert_eq!(child_snapshot.epoch(), 1);
        assert!(child_snapshot.bindings().is_empty());
        recovered_scopes.push((child_scope, child_owner));
    }
    let captured = consumer.recover_public_scope(&owner(45)).unwrap();
    let captured_tip = consumer.lib().scope_tip(captured);
    assert_ne!(captured_tip, Generation(spec.declaration_tip));
    let report = consumer
        .declaration_recovery_report_in(captured)
        .unwrap()
        .unwrap();
    assert!(
        matches!(report.tip, DeclarationRecoveryTip::Restored { generation, .. }
        if generation == captured_tip)
    );
    assert_same_content(&recovery, &before);
    let view = consumer.compile_view_in(public).unwrap();
    let context = view.exact_declaration_context().unwrap().clone();
    for generation in [original, dependent] {
        assert!(context
            .recovery_products()
            .iter()
            .any(|product| product.owner().module == SessionModule::lib(generation).module_name()));
        assert!(
            context
                .lexical_graph()
                .iter()
                .all(|node| node.owner.module != SessionModule::lib(generation).module_name()),
            "retained implementation must not become lexical authority"
        );
    }
    let exports = consumer
        .lib()
        .log
        .certified_exports_at(Generation(spec.declaration_tip))
        .unwrap();
    let heads = exports
        .iter()
        .map(|export| &export.head)
        .collect::<Vec<_>>();
    assert!(heads.iter().any(|head| head.occurrence == "makeResult"
        && head.module == SessionModule::lib(original).module_name()));
    assert!(heads.iter().any(|head| head.occurrence == "recoveredAnswer"
        && head.module == SessionModule::lib(dependent).module_name()));
    for name in ["HiddenResult", "answer"] {
        assert!(heads.iter().any(|head| head.occurrence == name
            && head.module != SessionModule::lib(original).module_name()));
        assert!(heads.iter().all(|head| head.occurrence != name
            || head.module != SessionModule::lib(original).module_name()));
    }
    assert_eq!(
        consumer
            .lib()
            .log
            .certified_exports_at(captured_tip)
            .unwrap()
            .iter()
            .map(|export| &export.head)
            .collect::<std::collections::BTreeSet<_>>(),
        heads.iter().copied().collect()
    );
    let original_module = SessionModule::lib(original).module_name();
    let replacement_module = &heads
        .iter()
        .find(|head| head.occurrence == "HiddenResult")
        .unwrap()
        .module;
    let imports = view.turn_imports(&SourceImports::new());
    let include = view.include_paths(effects.include_paths());
    let include = include.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let injected = view.injected_module_names();
    let queries = [
        InspectionQuery::TypeOf("recoveredAnswer (41 :: Int)".into()),
        InspectionQuery::TypeOf("answer (41 :: Int)".into()),
        InspectionQuery::TypeOf("length (show (makeResult (41 :: Int)))".into()),
        InspectionQuery::TypeOf("PublicResult :: HiddenResult".into()),
        InspectionQuery::TypeOf("makeResult (41 :: Int) :: HiddenResult".into()),
    ];
    let inspected = tidepool_testing::with_settlement(|settlement| {
        run_inspections(
            InspectionRequest {
                exact_context: Some(Arc::new(
                    tidepool_toolchain::declaration_join::ExactCompileContext::new(context.clone()),
                )),
                preamble: effects.preamble(),
                imports: &imports,
                include: &include,
                session_root: view.session_root(),
                inject_modules: &injected,
                queries: &queries,
                effects: Some(&crate::session::HaskellTypeSource::from(effects.row())),
            },
            settlement,
        )
    })
    .unwrap();
    assert!(matches!(&inspected[0], InspectionResult::Type { display, .. } if display == "Int"));
    assert!(matches!(&inspected[1], InspectionResult::Type { display, .. } if display == "Int"));
    assert!(
        matches!(&inspected[2], InspectionResult::Type { display, .. } if display == "Int"),
        "{inspected:?}"
    );
    assert!(
        matches!(&inspected[3], InspectionResult::Type { display, .. } if display == "HiddenResult" || display == &format!("{replacement_module}.HiddenResult")),
        "{inspected:?}"
    );
    let InspectionResult::Rejected { diagnostic } = &inspected[4] else {
        panic!("the original result cannot inhabit the replacement type: {inspected:?}");
    };
    assert!(
        diagnostic.contains("Couldn't match expected type `HiddenResult'")
            && diagnostic.contains(&format!(
                "with actual type `{original_module}.HiddenResult'"
            ))
            && diagnostic.contains(&format!(
                "`HiddenResult' is defined in `{replacement_module}'"
            )),
        "{diagnostic}"
    );
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, EmptyOutput, consumer);
    let recipe = super::world_cell_test_support::InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut machine_incarnation = None;
    for (scope, public_owner) in recovered_scopes {
        let selected = resident.compile_view_in(scope).unwrap();
        assert_eq!(selected.turn_imports(&SourceImports::new()), imports);
        assert_eq!(
            selected
                .exact_declaration_context()
                .unwrap()
                .semantic_sha256(),
            context.semantic_sha256()
        );
        let source = resident.state.prepared_lexical_scope_lease(scope).unwrap();
        super::world_cell_test_support::bootstrap_world_for(&mut resident, &recipe, &source);
        let public_before = resident.public_visibility_snapshot_in(scope).unwrap();
        assert_eq!(public_before.machine_incarnation(), machine_incarnation);
        let handles_before = resident.value_handle_count();
        let execution = Arc::new(
            super::world_cell_test_support::source_action_with_original(
                &mut resident,
                source.original_source().clone(),
                |resident, _| resident.begin_durable_private_execution(&public_owner, scope),
            )
            .unwrap(),
        );
        assert_eq!(execution.admitted_public().unwrap(), &public_before);
        let private = execution.private_scope();
        let (_, declarations, prefix) = super::world_cell_test_support::execute_fixture_cell_for(
            &mut resident,
            &source,
            &recipe,
            &execution,
            concat!(
                "let recoveredCellAnswer = recoveredAnswer (41 :: Int)\n",
                "if recoveredCellAnswer == 42 && answer (41 :: Int) == 141 ",
                "then pure () else error \"recovered original or shadow returned the wrong answer\"",
            ),
        );
        assert!(declarations.is_empty());
        let name = "recoveredCellAnswer";
        let (id, ..) = resident.current_binding_in(private, name).unwrap();
        let previous = resident.run_context();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..previous
            })
            .unwrap();
        let custody = resident
            .retain_binding_custody_in(private, name, id)
            .unwrap()
            .unwrap();
        resident.set_run_context(previous).unwrap();
        assert_eq!(
            resident.render_retained_preview(&custody, 64).as_deref(),
            Some("42")
        );
        drop(custody);
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 2);
        let after = resident.public_visibility_snapshot_in(scope).unwrap();
        let incarnation = after
            .machine_incarnation()
            .expect("native execution installs a machine");
        assert_eq!(*machine_incarnation.get_or_insert(incarnation), incarnation);
        assert_eq!(after.epoch(), public_before.epoch());
        assert_eq!(after.declaration_tip(), public_before.declaration_tip());
        assert_eq!(after.binding_snapshot(), public_before.binding_snapshot());
        drop(prefix);
        drop(execution);
        resident.retire_scope(private);
        assert_eq!(resident.value_handle_count(), handles_before);
        assert_eq!(resident.public_visibility_snapshot_in(scope), Some(after));
        assert_same_content(&recovery, &before);
    }
    std::fs::write(
        &spec.result_file,
        serde_json::to_vec(&std::process::id()).unwrap(),
    )
    .unwrap();
}

fn published_recovery_state(
    recovery: &RecoveryFixture,
) -> (
    crate::session::recovery_store::RecoveryDomainState,
    Vec<crate::session::recovery_store::RecoveryPublicOwnerState>,
) {
    (
        recovery.state(),
        recovery
            .store
            .public_owner_states(RecoveryDomainId::Root)
            .unwrap(),
    )
}

fn assert_same_content(
    recovery: &RecoveryFixture,
    before: &(
        crate::session::recovery_store::RecoveryDomainState,
        Vec<crate::session::recovery_store::RecoveryPublicOwnerState>,
    ),
) {
    let (current, owners) = published_recovery_state(recovery);
    assert_eq!(current.snapshot_root, before.0.snapshot_root);
    assert_eq!(owners, before.1);
    assert!(current.allocation_ceiling >= before.0.allocation_ceiling);
    assert!(current.revision.0 >= before.0.revision.0);
    assert!(current.content_revision.0 >= before.0.content_revision.0);
}

pub(super) fn persist_empty_public(recovery: &RecoveryFixture, id: u64) {
    let mut session = PersistentSession::new(Some(library(id, recovery, &[])), 1024);
    let public = session.mint_isolated_scope();
    assert!(matches!(
        session
            .initialize_durable_public_scope(owner(1), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
}

#[test]
fn owned_domain_attachment_refuses_foreign_run_and_artifact_directory() {
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    persist_empty_public(&recovery, 4410);
    let foreign = tempfile::tempdir().unwrap();
    let foreign_recovery = RecoveryFixture::create(foreign.path());
    let mut lib = SessionLib::open(SessionId(4411), durable.path().join("compiler")).unwrap();
    let artifact_root = lib.include_dir().canonicalize().unwrap();
    assert!(
        tidepool_testing::with_settlement(|settlement| lib.attach_owned_recovery_domain(
            recovery.store.clone(),
            crate::session::recovery_store::RecoveryDomainId::Root,
            artifact_root.clone(),
            foreign_recovery.owner.clone(),
            settlement,
        ))
        .is_err()
    );
    assert!(lib.durable_graph.is_none());
    let foreign_artifacts =
        SessionLib::open(SessionId(4412), foreign.path().join("compiler")).unwrap();
    assert!(
        tidepool_testing::with_settlement(|settlement| lib.attach_owned_recovery_domain(
            recovery.store.clone(),
            crate::session::recovery_store::RecoveryDomainId::Root,
            foreign_artifacts.include_dir().canonicalize().unwrap(),
            recovery.owner.clone(),
            settlement,
        ))
        .is_err()
    );
    assert!(lib.durable_graph.is_none());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut session = PersistentSession::new(Some(lib), 1024);
    assert!(session.recover_public_scope(&owner(2)).is_err());
    assert!(session.lib().durable_public_scopes.is_empty());
    session.recover_public_scope(&owner(1)).unwrap();
}

#[test]
fn successor_transfer_fences_old_admissions_after_commit_or_commit_error() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    for uncertain in [false, true] {
        let durable = tempfile::tempdir().unwrap();
        let recovery = RecoveryFixture::create(durable.path());
        persist_empty_public(&recovery, 4420);
        let mut world = recovery_world(
            library(4421, &recovery, effects.include_paths()),
            &effects,
            None,
        );
        let target = world.source.scope();
        let old = begin_recovery_execution(&mut world);
        complete_recovery_cell(&mut world, &old, "pure ()");
        let session = &mut world.resident.state;
        let old_intent = session.freeze_private_execution(&old).unwrap();
        let before = session.public_visibility_snapshot_in(target).unwrap();
        if uncertain {
            recovery
                .store
                .inject_fault(crate::session::recovery_store::StoreFault::CommitError);
        }
        let outcome = session
            .transfer_recovered_public_owner(
                &owner(1),
                owner(2),
                target,
                Arc::new(TestSuccessor {
                    run: recovery.owner.clone(),
                    session: SessionId(4421),
                    target,
                }),
            )
            .unwrap();
        assert!(matches!(
            world.source.validate_lexical_issuer(),
            Err(SourceAdmissionError::StaleSourceLease)
        ));
        assert!(matches!(
            session.freeze_private_execution(&old),
            Err(SessionError::TransitionRefused(
                crate::session::SessionTransitionReason::OwnerChanged
            ))
        ));
        assert!(matches!(
            session.restage_execution_publication(owner(2), old_intent),
            Err(SessionError::TransitionRefused(
                crate::session::SessionTransitionReason::OwnerChanged
            ))
        ));
        let report = session
            .declaration_recovery_report_in(target)
            .unwrap()
            .unwrap();
        assert_eq!(report.tip, DeclarationRecoveryTip::Empty);
        assert_eq!(report.unavailable_binding_count(), 0);
        if uncertain {
            assert!(matches!(
                outcome,
                PublicManifestCommit::RecoveryRequired { .. }
            ));
            assert!(matches!(
                store_status(&report),
                NativeStoreStatus::Fenced(_)
            ));
            assert_eq!(session.public_visibility_snapshot_in(target), Some(before));
            assert!(recovery.store.ensure_ready().is_err());
            let reopened = RecoveryFixture::reopen(recovery.owner.clone());
            let mut recovered = PersistentSession::new(Some(library(4422, &reopened, &[])), 1024);
            assert!(recovered.recover_public_scope(&owner(1)).is_err());
            let successor = recovered.recover_public_scope(&owner(2)).unwrap();
            assert_eq!(
                recovered
                    .public_visibility_snapshot_in(successor)
                    .unwrap()
                    .epoch(),
                2
            );
            assert!(matches!(
                world.source.with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |_, _| panic!("reopening cannot revive the uncertain owner's lease"),
                ),
                Err(SourceAdmissionError::StaleSourceLease)
            ));
        } else {
            assert!(matches!(outcome, PublicManifestCommit::Durable));
            assert_eq!(store_status(&report), NativeStoreStatus::Ready);
            assert!(session.recover_public_scope(&owner(1)).is_err());
            assert_eq!(
                session
                    .public_visibility_snapshot_in(target)
                    .unwrap()
                    .epoch(),
                2
            );
        }
    }
}

#[test]
fn initial_public_owner_survives_restart_before_first_cell() {
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    persist_empty_public(&recovery, 4430);
    let previous = recovery
        .store
        .read_public_owner(
            crate::session::recovery_store::RecoveryDomainId::Root,
            &owner(1),
        )
        .unwrap()
        .unwrap();
    assert_eq!(recovery.state().allocation_ceiling, Generation(0));
    let reopened = RecoveryFixture::reopen(recovery.owner.clone());
    let mut session = PersistentSession::new(Some(library(4431, &reopened, &[])), 1024);
    assert!(graph(session.lib()).node_ids().next().is_none());
    let retired = session.mint_isolated_scope();
    session.retire_scope(retired);
    assert!(matches!(session.declaration_recovery_report_in(retired),
        Err(SessionError::DeadScope(scope)) if scope == retired));
    let target = session.mint_isolated_scope();
    assert!(matches!(
        session
            .transfer_recovered_public_owner(
                &owner(1),
                owner(2),
                target,
                Arc::new(TestSuccessor {
                    run: reopened.owner.clone(),
                    session: SessionId(4431),
                    target
                }),
            )
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert!(graph(session.lib()).node_ids().next().is_none());
    let work = reopened.store.work().unwrap();
    let report = session
        .declaration_recovery_report_in(target)
        .unwrap()
        .unwrap();
    assert_eq!(report.tip, DeclarationRecoveryTip::Empty);
    assert_eq!(report.unavailable_binding_count(), 0);
    assert_eq!(store_status(&report), NativeStoreStatus::Ready);
    let transition = reopened.store.begin_native_transition().unwrap();
    assert_eq!(store_status(&report), NativeStoreStatus::Pending);
    transition.complete_blocking().unwrap();
    assert_eq!(store_status(&report), NativeStoreStatus::Ready);
    assert_eq!(reopened.store.work().unwrap(), work);
    assert_eq!(reopened.state().allocation_ceiling, Generation(0));
    let successor = reopened
        .store
        .read_public_owner(
            crate::session::recovery_store::RecoveryDomainId::Root,
            &owner(2),
        )
        .unwrap()
        .unwrap();
    assert_eq!(successor.surface_root, previous.surface_root);
    assert_eq!(successor.epoch, previous.epoch + 1);
    assert!(reopened
        .store
        .read_public_owner(
            crate::session::recovery_store::RecoveryDomainId::Root,
            &owner(1)
        )
        .unwrap()
        .is_none());
    assert_eq!(
        session
            .public_visibility_snapshot_in(target)
            .unwrap()
            .declaration_tip(),
        Generation(0)
    );
    drop(session);
    drop(reopened);
    assert!(
        matches!(store_status(&report), NativeStoreStatus::Fenced(error)
        if error.kind == StoreErrorKind::RecoveryRequired)
    );
    assert_eq!(report.tip, DeclarationRecoveryTip::Empty);
    assert_eq!(recovery.store.status(), NativeStoreStatus::Ready);
}

#[test]
fn durable_child_initializer_preserves_parent_and_refuses_a_local_only_owner() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut world = recovery_world(
        library(4407, &recovery, effects.include_paths()),
        &effects,
        Some(owner(1)),
    );
    let parent = world.source.scope();
    let session = &mut world.resident.state;
    let before_parent = session.public_visibility_snapshot_in(parent).unwrap();
    let parent_surface = recovery
        .store
        .read_public_owner(RecoveryDomainId::Root, &owner(1))
        .unwrap()
        .unwrap();
    let child = session.fork_scope(parent).unwrap();
    let child_owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/exact-recovery/child").unwrap(),
        3,
    )
    .unwrap();
    session
        .bind_durable_public_scope(child_owner.clone(), child)
        .unwrap();
    assert!(matches!(
        session.begin_durable_private_execution(&child_owner, child),
        Err(SessionError::InvalidDurablePublicAdmission {
            reason: DurablePublicAdmissionFailure::MissingSurface,
            ..
        })
    ));

    let before = recovery.state();
    assert!(session
        .initialize_durable_public_scope(child_owner.clone(), parent)
        .is_err());
    assert_eq!(recovery.state(), before);
    assert!(matches!(
        session
            .initialize_durable_public_scope(child_owner.clone(), child)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(
        session.public_visibility_snapshot_in(parent),
        Some(before_parent)
    );
    assert_eq!(
        recovery
            .store
            .read_public_owner(RecoveryDomainId::Root, &owner(1))
            .unwrap(),
        Some(parent_surface)
    );
    assert!(session.lib().tips.contains_key(&child));
    let expected = session.public_visibility_snapshot_in(child).unwrap();
    assert_eq!(expected.epoch(), 1);
    let _child_source = assert_durable_recovery_admission(
        &mut world.resident,
        &world.recipe,
        child,
        &child_owner,
        &expected,
    );
    let session = &mut world.resident.state;
    let initialized = recovery.state();
    assert!(matches!(
        session
            .initialize_durable_public_scope(child_owner.clone(), child)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(recovery.state(), initialized);
}

#[test]
fn durable_child_commit_error_requires_reopen_without_reinitializing_or_reexecuting() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut world = recovery_world(
        library(4408, &recovery, effects.include_paths()),
        &effects,
        Some(owner(1)),
    );
    let parent = world.source.scope();
    let session = &mut world.resident.state;
    let parent_before = session.public_visibility_snapshot_in(parent).unwrap();
    let child = session.fork_scope(parent).unwrap();
    let child_before = session.public_visibility_snapshot_in(child).unwrap();
    let child_owner =
        RecoveryPublicOwner::new(&ActorPath::parse("root/exact-recovery/child").unwrap(), 3)
            .unwrap();
    recovery
        .store
        .inject_fault(crate::session::recovery_store::StoreFault::CommitError);
    assert!(matches!(
        session
            .initialize_durable_public_scope(child_owner.clone(), child)
            .unwrap(),
        PublicManifestCommit::RecoveryRequired { .. }
    ));
    assert_eq!(
        session.public_visibility_snapshot_in(parent),
        Some(parent_before)
    );
    assert_eq!(
        session.public_visibility_snapshot_in(child),
        Some(child_before)
    );
    assert!(session
        .begin_durable_private_execution(&child_owner, child)
        .is_err());
    assert!(session
        .begin_durable_private_execution(&owner(1), parent)
        .is_err());
    let reopened = RecoveryFixture::reopen(recovery.owner.clone());
    let durable_before = reopened.state();
    let mut recovered = PersistentSession::new(
        Some(library(4409, &reopened, effects.include_paths())),
        1024,
    );
    let parent = recovered.recover_public_scope(&owner(1)).unwrap();
    let child = recovered.recover_public_scope(&child_owner).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, EmptyOutput, recovered);
    let expected_parent = resident.public_visibility_snapshot_in(parent).unwrap();
    let expected_child = resident.public_visibility_snapshot_in(child).unwrap();
    assert_eq!(expected_parent.epoch(), 1);
    assert_eq!(expected_child.epoch(), 1);
    let _parent_source = assert_durable_recovery_admission(
        &mut resident,
        &world.recipe,
        parent,
        &owner(1),
        &expected_parent,
    );
    let _child_source = assert_durable_recovery_admission(
        &mut resident,
        &world.recipe,
        child,
        &child_owner,
        &expected_child,
    );
    assert_eq!(reopened.state(), durable_before);
    assert!(world
        .resident
        .begin_durable_private_execution(&owner(1), world.source.scope())
        .is_err());
}
