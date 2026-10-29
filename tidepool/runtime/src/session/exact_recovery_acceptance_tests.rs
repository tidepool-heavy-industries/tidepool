use super::*;
use crate::session::*;
use std::sync::Arc;
use tidepool_codegen::scope::ScopeId;
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_repr::ActorPath;
use tidepool_testing::effect_surface::TestEffectSurface;

fn owner(incarnation: u64) -> RecoveryPublicOwner {
    RecoveryPublicOwner::new(&ActorPath::parse("root/recovered").unwrap(), incarnation).unwrap()
}

use crate::session::recovery_test_fixture::{domain_state, graph, RecoveryFixture};
pub(in crate::session) use crate::session::recovery_test_fixture::{run_owner, TestRunOwner};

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

struct RecoveryWorld {
    resident: ResidentSession<frunk::HNil, EmptyOutput>,
    source: Arc<RuntimeLexicalScopeLease>,
    recipe: super::world_cell_test_support::InputRecipe,
}

fn recovery_world(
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

fn begin_recovery_execution(world: &mut RecoveryWorld) -> Arc<PrivateExecutionAdmission> {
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

fn complete_recovery_cell(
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

fn publish_recovery_world(
    world: &mut RecoveryWorld,
    execution: &Arc<PrivateExecutionAdmission>,
    public_owner: RecoveryPublicOwner,
) {
    let frozen = world.resident.freeze_private_execution(execution).unwrap();
    let certified = super::world_cell_test_support::source_action_with_original(
        &mut world.resident,
        world.source.original_source().clone(),
        |resident, report| {
            resident
                .state
                .restage_declaration_publication(public_owner, frozen)
                .unwrap()
                .certify(report)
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

struct TestSuccessor {
    run: Arc<TestRunOwner>,
    session: SessionId,
    target: ScopeId,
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

fn library(id: u64, recovery: &RecoveryFixture, include: &[PathBuf]) -> SessionLib {
    let artifact_root = recovery.store.path().parent().unwrap().join("compiler");
    let mut lib = SessionLib::open(
        SessionId(id),
        &artifact_root,
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(include.to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    lib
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
    let before_scope_count = session.scope_tree().len();
    let before_visibility = session.public_visibility_snapshot_in(public);
    let before_domain = domain_state(session.lib());
    assert!(session
        .lib()
        .validate_recovered_public_owner(&owner(1))
        .unwrap());
    assert!(!session.validate_recovered_public_owner(&owner(2)).unwrap());
    assert_eq!(session.scope_tree().len(), before_scope_count);
    assert_eq!(
        session.public_visibility_snapshot_in(public),
        before_visibility
    );
    assert_eq!(domain_state(session.lib()), before_domain);

    let mut sibling = library(4412, &recovery, &[]);
    sibling.reserve_join_generation_durable().unwrap();
    assert!(session.validate_recovered_public_owner(&owner(1)).is_err());
    assert_eq!(session.scope_tree().len(), before_scope_count);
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
        ModuleEnv::standalone_default(),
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
        published.epoch, 2,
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
    assert_eq!(snapshot, published);
    assert!(snapshot.bindings.is_empty());
    assert!(snapshot.source_instances.is_empty());
    assert!(matches!(
        second.freeze_private_execution(&admission),
        Err(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::OwnerChanged
        ))
    ));
    assert!(matches!(
        second.restage_execution_publication(owner(1), intent),
        Err(SessionError::StaleStagedDeclaration)
    ));
    assert!(second.recover_public_scope(&owner(1)).is_err());
    assert_eq!(
        second.public_visibility_snapshot_in(recovered),
        Some(snapshot)
    );
    assert_eq!(recovery.state(), before);
}

#[test]
fn public_scoped_declarations_reuse_selected_originals_without_lexical_names() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut session = PersistentSession::new(
        Some(library(4420, &recovery, effects.include_paths())),
        1024 * 1024,
    );
    let public = session.mint_isolated_scope();
    session
        .initialize_durable_public_scope(owner(1), public)
        .unwrap();
    // This compiler-only API control deliberately does not claim a completed
    // executable World or attempt public publication after raw retraction.
    let private = session.mint_detached_scope(public).unwrap();
    let public_before = session.public_visibility_snapshot_in(public).unwrap();
    let original = tidepool_testing::with_settlement(|settlement| {
        session.define_scoped_in(
            private,
            &[include_str!("fixtures/recovery-original.hs")],
            settlement,
        )
    })
    .expect("public declaration API certifies its first original");
    let original_owner = session
        .lib()
        .log
        .certified_authored_at(original)
        .unwrap()
        .product()
        .owner()
        .clone();
    let selected = session.compile_view_in(private).unwrap();
    assert!(selected
        .exact_declaration_context()
        .unwrap()
        .lexical_graph()
        .iter()
        .all(|node| node.owner.module != original_owner.module));
    let dependent = tidepool_testing::with_settlement(|settlement| {
        session.define_scoped_in(
            private,
            &[include_str!("fixtures/recovery-dependent.hs")],
            settlement,
        )
    })
    .expect("public declaration API reuses the selected original behind its lexical join");
    let certificate = session.lib().log.certified_authored_at(dependent).unwrap();
    assert!(certificate
        .recovery_products()
        .iter()
        .any(|product| product.owner() == &original_owner));
    let selected = session.compile_view_in(private).unwrap();
    let context = selected.exact_declaration_context().unwrap();
    let original_root = context.authored_native_root(original.0).unwrap();
    let dependent_root = context.authored_native_root(dependent.0).unwrap();
    assert!(certificate
        .artifact_view()
        .dependencies()
        .iter()
        .any(|(from, to, edge)| {
            *from == dependent_root
                && *to == original_root
                && matches!(
                    edge,
                    tidepool_toolchain::artifact_inventory::ArtifactDependency::NativeGroup { .. }
                )
        }));

    let private_before = session.public_visibility_snapshot_in(private).unwrap();
    let high_water = session.lib().generation();
    let rejected = tidepool_testing::with_settlement(|settlement| {
        session.define_scoped_in(private, &["bad :: Int\nbad = True"], settlement)
    })
    .expect_err("ill-typed public declaration is refused during validation");
    assert!(matches!(rejected, SessionError::ValidationFailed(_)));
    assert_eq!(session.lib().scope_tip(private), dependent);
    assert!(session.lib().generation() > high_water);
    assert_eq!(
        session.public_visibility_snapshot_in(private),
        Some(private_before)
    );
    assert!(session
        .lib()
        .current_decl_heads_in(private)
        .iter()
        .all(|(name, _)| name != "bad"));
    assert_eq!(
        session.public_visibility_snapshot_in(public),
        Some(public_before)
    );

    tidepool_testing::with_settlement(|settlement| {
        session.retract_many_in(
            private,
            &["answer".into(), "HiddenResult".into()],
            settlement,
        )
    })
    .unwrap();
    let view = session.compile_view_in(private).unwrap();
    let context = view.exact_declaration_context().unwrap().clone();
    assert!(context
        .recovery_products()
        .iter()
        .any(|product| product.owner() == &original_owner));
    let imports = view.turn_imports(&SourceImports::new());
    let include = view.include_paths(effects.include_paths());
    let include = include.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let injected = view.injected_module_names();
    let queries = [
        InspectionQuery::TypeOf("recoveredAnswer (41 :: Int)".into()),
        InspectionQuery::TypeOf("answer (41 :: Int)".into()),
        InspectionQuery::TypeOf("(undefined :: HiddenResult)".into()),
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
    assert!(matches!(&inspected[1], InspectionResult::Rejected { .. }));
    assert!(matches!(&inspected[2], InspectionResult::Rejected { .. }));
    let templates = vec![TurnTemplate {
        kind: TemplateSelector::Expr,
        source: assemble_expression_module(
            &insert_preamble_imports(effects.preamble(), &imports),
            "__result",
            effects.row(),
            "{{TURN}}",
            ExpressionLift::Pure,
        ),
    }];
    let TurnResult::Expr { compiled, .. } = tidepool_testing::with_settlement(|settlement| {
        run_turn(
            TurnRequest {
                exact_context: Some(Arc::new(
                    tidepool_toolchain::declaration_join::ExactCompileContext::new(context),
                )),
                session_id: Some(view.session()),
                turn_text: "recoveredAnswer (41 :: Int)",
                templates: &templates,
                include: &include,
                session_root: view.session_root(),
                inject_modules: &injected,
                gen: view.next_value_generation().0,
                verdict: None,
                retained_imports: &[],
            },
            settlement,
        )
    })
    .unwrap() else {
        panic!("dependent declaration must compile as a native expression");
    };
    let mut resident = ResidentSession::from_persistent_for_test(frunk::HNil, EmptyOutput, session);
    resident
        .set_actor_execution(
            SessionRunContext {
                lexical_scope: private,
                ..SessionRunContext::ROOT
            },
            EffectRunPolicy::HandleOrSuspend,
            LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
    let ResidentOutcome::Completed { result, .. } =
        tidepool_testing::with_settlement(|settlement| {
            resident.run_with_sites(
                "public_scoped_original_dependency",
                compiled.code(),
                settlement,
            )
        })
        .unwrap()
    else {
        panic!("dependent declaration must execute its retained original");
    };
    assert_eq!(result.to_json(), serde_json::json!(42));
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
        .owner()
        .clone();
    complete_recovery_cell(&mut world, &admission, "let existing = (7 :: Int)");
    complete_recovery_cell(&mut world, &admission, "let answer = (42 :: Int)");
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
    let session = &mut world.resident.state;
    let selection = session
        .bindings()
        .source_domain_selection_in(session.scope_tree(), private)
        .unwrap();
    assert_eq!(
        selection
            .domain_for_owner(selection.current(), &authored_owner)
            .unwrap(),
        selection.current()
    );
    let before = session.public_visibility_snapshot_in(private).unwrap();
    tidepool_testing::with_settlement(|settlement| {
        session.retract_in(private, "absent", settlement)
    })
    .unwrap();
    assert_eq!(
        session.public_visibility_snapshot_in(private).unwrap(),
        before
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
    let child = producer.mint_detached_scope(source).unwrap();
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
    assert_eq!(after.bindings, before.bindings);
    assert_eq!(after.source_instances, before.source_instances);
    assert_eq!(after.declaration_tip, before.declaration_tip);
    assert_eq!(after.epoch, before.epoch + 1);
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
    assert!(
        std::env::var_os("TIDEPOOL_EXTRACT_DAEMON_SOCKET").is_none(),
        "this acceptance gate requires fresh compiler processes"
    );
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
    let refused_child = producer.mint_detached_scope(retained_a).unwrap();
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
    publish_recovery_world(&mut world, &admission, owner(1));
    // A raw declaration retraction does not issue completed World progress.
    let unsupported = begin_recovery_execution(&mut world);
    let (_, _, completed) = complete_recovery_cell(&mut world, &unsupported, "pure ()");
    let before_public = world
        .resident
        .public_visibility_snapshot_in(public)
        .unwrap();
    let before_prefix = completed.snapshot();
    super::world_cell_test_support::source_action_with_original(
        &mut world.resident,
        world.source.original_source().clone(),
        |resident, report| {
            resident.state.retract_many_in(
                unsupported.private_scope(),
                &["HiddenResult".into(), "answer".into()],
                report,
            )
        },
    )
    .unwrap();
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
    let producer = &mut world.resident.state;
    let expected = producer.public_visibility_snapshot_in(public).unwrap();
    let child_owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/exact-recovery/child").unwrap(),
        3,
    )
    .unwrap();
    let child = producer.mint_detached_scope(public).unwrap();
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
    assert_eq!(child_snapshot.declaration_tip, expected.declaration_tip);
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
    let additional_child = producer.mint_detached_scope(public).unwrap();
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
        additional_snapshot.declaration_tip,
        expected.declaration_tip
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
    // Only fixture expectations cross the process boundary; the new process
    // acquires the run lock and authenticates the retained compiler artifacts.
    let spec = RecoveryChildSpec {
        store_path: recovery.store.path().to_owned(),
        original: original.0,
        dependent: dependent.0,
        epoch: expected.epoch,
        declaration_tip: expected.declaration_tip.0,
        result_file: durable_root.join("fresh-worker-result.json"),
    };
    drop(recovery);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            concat!(
                module_path!(),
                "::process_helpers::exact_recovery_fresh_process_child"
            ),
            "--ignored",
            "--nocapture",
        ])
        .env(
            "TIDEPOOL_EXACT_RECOVERY_CHILD",
            serde_json::to_string(&spec).unwrap(),
        )
        .env("TIDEPOOL_EXTRACT_NO_DAEMON", "1")
        .env_remove("TIDEPOOL_EXTRACT_DAEMON_SOCKET")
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
    assert_eq!(successor.epoch, expected.epoch + 1);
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
    assert!(std::env::var_os("TIDEPOOL_EXTRACT_DAEMON_SOCKET").is_none());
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
    let report = consumer.lib().declaration_recovery_report().unwrap();
    assert_eq!(report.successor_session, 4403);
    assert!(report
        .restored
        .iter()
        .any(|tip| tip.generation == spec.declaration_tip));
    assert!(!report.durability_unconfirmed);
    assert!(report
        .unavailable_bindings
        .iter()
        .all(|binding| binding.session != 4403));
    assert_eq!(consumer.lib().scope_tip(ScopeId::ROOT), Generation(0));
    // Ordinary minting creates an explicit G0 tip: successor transfer must
    // replace it with the recovered tip, not use inheritance-only seeding.
    let public = consumer.mint_scope(ScopeId::ROOT).unwrap();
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
    assert!(consumer.recover_public_scope(&owner(1)).is_err());
    let before = published_recovery_state(&recovery);
    let snapshot = consumer.public_visibility_snapshot_in(public).unwrap();
    assert_eq!(snapshot.declaration_tip, Generation(spec.declaration_tip));
    assert_eq!(snapshot.epoch, spec.epoch + 1);
    assert!(snapshot.bindings.is_empty());
    let mut recovered_scopes = vec![(public, "root/recovered")];
    for (path, incarnation) in [
        ("root/exact-recovery/child", 3),
        ("root/exact-recovery/second-child", 4),
    ] {
        let child_owner =
            RecoveryPublicOwner::new(&ActorPath::parse(path).unwrap(), incarnation).unwrap();
        let child_scope = consumer.recover_public_scope(&child_owner).unwrap();
        let child_snapshot = consumer.public_visibility_snapshot_in(child_scope).unwrap();
        assert_eq!(
            child_snapshot.declaration_tip,
            Generation(spec.declaration_tip)
        );
        assert_eq!(child_snapshot.epoch, 1);
        assert!(child_snapshot.bindings.is_empty());
        recovered_scopes.push((child_scope, path));
    }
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
    let imports = view.turn_imports(&SourceImports::new());
    let include = view.include_paths(effects.include_paths());
    let include = include.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let injected = view.injected_module_names();
    let queries = [
        InspectionQuery::TypeOf("recoveredAnswer (41 :: Int)".into()),
        InspectionQuery::TypeOf("answer (41 :: Int)".into()),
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
    assert!(matches!(&inspected[2], InspectionResult::Type { .. }));
    assert!(matches!(&inspected[3], InspectionResult::Rejected { .. }));
    let templates = vec![TurnTemplate {
        kind: TemplateSelector::Expr,
        source: assemble_expression_module(
            &insert_preamble_imports(effects.preamble(), &imports),
            "__result",
            effects.row(),
            "{{TURN}}",
            ExpressionLift::Pure,
        ),
    }];
    let TurnResult::Expr { compiled, .. } = tidepool_testing::with_settlement(|settlement| {
        run_turn(
            TurnRequest {
                exact_context: Some(Arc::new(
                    tidepool_toolchain::declaration_join::ExactCompileContext::new(context),
                )),
                session_id: Some(view.session()),
                turn_text: "[recoveredAnswer (41 :: Int), answer (41 :: Int)]",
                templates: &templates,
                include: &include,
                session_root: view.session_root(),
                inject_modules: &injected,
                gen: view.next_value_generation().0,
                verdict: None,
                retained_imports: &[],
            },
            settlement,
        )
    })
    .unwrap() else {
        panic!("recovered transitive call must compile as an expression");
    };
    assert_same_content(&recovery, &before);
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, EmptyOutput, consumer);
    let recovered_child_scopes = recovered_scopes
        .iter()
        .skip(1)
        .map(|(scope, _)| *scope)
        .collect::<Vec<_>>();
    for (scope, path) in recovered_scopes {
        let selected = resident.compile_view_in(scope).unwrap();
        assert_eq!(selected.turn_imports(&SourceImports::new()), imports);
        assert_eq!(
            selected
                .exact_declaration_context()
                .unwrap()
                .semantic_sha256(),
            view.exact_declaration_context().unwrap().semantic_sha256()
        );
        resident
            .set_actor_execution(
                SessionRunContext {
                    lexical_scope: scope,
                    ..SessionRunContext::ROOT
                },
                EffectRunPolicy::HandleOrSuspend,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        // All three scopes select the same exact immutable declaration root.
        // Reuse its compiled pure probe; mutable resident execution stays fresh.
        let ResidentOutcome::Completed { result, .. } =
            tidepool_testing::with_settlement(|settlement| {
                resident.run_with_sites(
                    "recovered_original_dependency",
                    compiled.code(),
                    settlement,
                )
            })
            .unwrap()
        else {
            panic!("real recovered original dependency must execute in each selected scope");
        };
        assert_eq!(result.to_json(), serde_json::json!([42, 141]));
        assert_same_content(&recovery, &before);
        println!(
            "fresh recovery native execution: pid={} owner={path} scope={scope:?} result=[42,141]",
            std::process::id()
        );
    }
    // Notebook cells also require the actual source owner's World over the
    // recovered selection exercised by the immutable native probe above.
    let recipe = super::world_cell_test_support::InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut recovered_sources = Vec::new();
    for (scope, path, incarnation) in [
        (public, "root/recovered", 2),
        (recovered_child_scopes[0], "root/exact-recovery/child", 3),
        (
            recovered_child_scopes[1],
            "root/exact-recovery/second-child",
            4,
        ),
    ] {
        let expected = resident.public_visibility_snapshot_in(scope).unwrap();
        let public_owner =
            RecoveryPublicOwner::new(&ActorPath::parse(path).unwrap(), incarnation).unwrap();
        recovered_sources.push(assert_durable_recovery_admission(
            &mut resident,
            &recipe,
            scope,
            &public_owner,
            &expected,
        ));
    }
    let source = recovered_sources[0].clone();
    let public_before = resident.public_visibility_snapshot_in(public).unwrap();
    let handles_before = resident.value_handle_count();
    let execution = Arc::new(
        super::world_cell_test_support::source_action_with_original(
            &mut resident,
            source.original_source().clone(),
            |resident, _| resident.begin_private_execution(public),
        )
        .unwrap(),
    );
    let private = execution.private_scope();
    let (_, declarations, prefix) = super::world_cell_test_support::execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "let recoveredCellAnswer = recoveredAnswer (41 :: Int)",
    );
    assert!(declarations.is_empty());
    let (id, ..) = resident
        .current_binding_in(private, "recoveredCellAnswer")
        .unwrap();
    let custody = resident
        .retain_binding_custody_in(private, "recoveredCellAnswer", id)
        .unwrap()
        .unwrap();
    assert_eq!(
        resident.render_retained_preview(&custody, 64),
        Some("42".into())
    );
    drop(custody);
    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 1);
    assert_eq!(
        resident.public_visibility_snapshot_in(public),
        Some(public_before.clone())
    );
    assert_same_content(&recovery, &before);
    drop(prefix);
    drop(execution);
    resident.retire_scope(private);
    assert_eq!(resident.value_handle_count(), handles_before);
    assert_eq!(
        resident.public_visibility_snapshot_in(public),
        Some(public_before)
    );
    assert_same_content(&recovery, &before);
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

fn persist_empty_public(recovery: &RecoveryFixture, id: u64) {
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
    let mut lib = SessionLib::open(
        SessionId(4411),
        durable.path().join("compiler"),
        ModuleEnv::standalone_default(),
    )
    .unwrap();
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
    let foreign_artifacts = SessionLib::open(
        SessionId(4412),
        foreign.path().join("compiler"),
        ModuleEnv::standalone_default(),
    )
    .unwrap();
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
        if uncertain {
            assert!(matches!(
                outcome,
                PublicManifestCommit::RecoveryRequired { .. }
            ));
            assert_eq!(session.public_visibility_snapshot_in(target), Some(before));
            assert!(recovery.store.ensure_ready().is_err());
            assert!(session.begin_private_execution(target).is_err());
            let reopened = RecoveryFixture::reopen(recovery.owner.clone());
            let mut recovered = PersistentSession::new(Some(library(4422, &reopened, &[])), 1024);
            assert!(recovered.recover_public_scope(&owner(1)).is_err());
            let successor = recovered.recover_public_scope(&owner(2)).unwrap();
            assert_eq!(
                recovered
                    .public_visibility_snapshot_in(successor)
                    .unwrap()
                    .epoch,
                2
            );
            assert!(session.begin_private_execution(target).is_err());
        } else {
            assert!(matches!(outcome, PublicManifestCommit::Durable));
            assert!(matches!(
                session.freeze_private_execution(&old),
                Err(SessionError::TransitionRefused(
                    crate::session::SessionTransitionReason::OwnerChanged
                ))
            ));
            assert!(matches!(
                session.restage_execution_publication(owner(2), old_intent),
                Err(SessionError::StaleStagedDeclaration)
            ));
            assert!(session.recover_public_scope(&owner(1)).is_err());
            assert_eq!(
                session.public_visibility_snapshot_in(target).unwrap().epoch,
                2
            );
        }
    }
}

#[test]
fn successor_transfer_retains_only_the_sealed_live_bootstrap_dependencies() {
    {
        let durable = tempfile::tempdir().unwrap();
        let recovery = RecoveryFixture::create(durable.path());
        persist_empty_public(&recovery, 4440);
        let run = recovery.owner.clone();
        let mut lib = SessionLib::open(
            SessionId(4441),
            recovery.store.path().parent().unwrap().join("compiler"),
            ModuleEnv::standalone_default(),
        )
        .unwrap();
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let target = session.mint_isolated_scope();
        let (_, keys, _placement) =
            prepared::tests::install_source_publication_fixture(&mut session, target);
        assert!(!keys.is_empty());
        let snapshot = session.public_visibility_snapshot_in(target).unwrap();
        assert_eq!(snapshot.declaration_tip, Generation(0));
        assert!(snapshot.bindings.is_empty());
        let before = domain_state(session.lib());
        let transfer = |session: &mut PersistentSession, scope| {
            session.transfer_recovered_public_owner(
                &owner(1),
                owner(2),
                scope,
                Arc::new(TestSuccessor {
                    run: run.clone(),
                    session: SessionId(4441),
                    target: scope,
                }),
            )
        };
        assert!(matches!(
            transfer(&mut session, target),
            Err(SessionError::InvalidRecoveryInitialization {
                reason: RecoveryInitializationFailure::MissingSeal,
                ..
            })
        ));
        assert_eq!(domain_state(session.lib()), before);
        session.seal_recovery_initialization_scope(target).unwrap();
        session.seal_recovery_initialization_scope(target).unwrap();
        let foreign = session.mint_isolated_scope();
        assert!(matches!(
            transfer(&mut session, foreign),
            Err(SessionError::InvalidRecoveryInitialization {
                reason: RecoveryInitializationFailure::ForeignSeal,
                ..
            })
        ));
        assert_eq!(domain_state(session.lib()), before);
        let outcome = transfer(&mut session, target).unwrap();
        assert!(matches!(outcome, PublicManifestCommit::Durable));
        let transferred = session.public_visibility_snapshot_in(target).unwrap();
        assert_eq!(transferred.source_instances, snapshot.source_instances);
        assert_eq!(
            transferred.machine_incarnation,
            snapshot.machine_incarnation
        );
        assert!(transferred.bindings.is_empty());
        assert_eq!(transferred.epoch, 2);
        let persisted = graph(session.lib());
        assert!(persisted
            .surface(&owner(2))
            .unwrap()
            .unwrap()
            .source_instances
            .is_empty());
        for lease in session
            .bindings()
            .source_instances_in(session.scope_tree(), target)
        {
            assert_eq!(
                session
                    .prepared()
                    .unwrap()
                    .prepared_handle_of(lease.handle().raw()),
                Some(lease.handle())
            );
        }
    }
}

#[test]
fn successor_initialization_refuses_changed_or_released_native_dependencies() {
    for released in [false, true] {
        let durable = tempfile::tempdir().unwrap();
        let recovery = RecoveryFixture::create(durable.path());
        persist_empty_public(&recovery, 4442);
        let run = recovery.owner.clone();
        let mut lib = SessionLib::open(
            SessionId(4443),
            recovery.store.path().parent().unwrap().join("compiler"),
            ModuleEnv::standalone_default(),
        )
        .unwrap();
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let target = session.mint_isolated_scope();
        let (_, keys, _placement) =
            prepared::tests::install_source_publication_fixture(&mut session, target);
        session.seal_recovery_initialization_scope(target).unwrap();
        let reason = if released {
            let lease = session
                .bindings()
                .source_instances_in(session.scope_tree(), target)[0]
                .clone();
            assert!(session.prepared_mut().unwrap().release(lease.handle()));
            RecoveryInitializationFailure::UnavailableNativeDependency
        } else {
            assert!(session.retire_fixture_source_subset(target, &keys[..1]));
            RecoveryInitializationFailure::ChangedNativeDependencies
        };
        let before = recovery.state();
        assert!(matches!(
            session.transfer_recovered_public_owner(
                &owner(1), owner(2), target,
                Arc::new(TestSuccessor { run, session: SessionId(4443), target }),
            ),
            Err(SessionError::InvalidRecoveryInitialization { reason: actual, .. }) if actual == reason
        ));
        assert_eq!(recovery.state(), before);
        assert!(session.lib().durable_public_scopes.is_empty());
        assert_eq!(
            session.public_visibility_snapshot_in(target).unwrap().epoch,
            0
        );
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
            .declaration_tip,
        Generation(0)
    );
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
    let child = session.mint_detached_scope(parent).unwrap();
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
    assert_eq!(expected.epoch, 1);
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
    let child = session.mint_detached_scope(parent).unwrap();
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
    assert_eq!(expected_parent.epoch, 1);
    assert_eq!(expected_child.epoch, 1);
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
