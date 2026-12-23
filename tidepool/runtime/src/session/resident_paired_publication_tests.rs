//! Atomic publication histories through the actual resident World pipeline.

use super::world_cell_test_support::{
    bootstrap_public_world_for, bootstrap_world_for, execute_fixture_cell_for,
    plan_fixture_cell_for, prepare_source_world_for, source_action_with_original, InputRecipe,
};
use super::*;
use crate::session::paired_publication::{
    tests::{
        assert_allocation_preserves_publication_semantics, assert_original_writes,
        assert_tip_instance_counts, assert_unfrozen_operator_withdrawal, canonical_join_exports,
        force_new_join, projection_is_reused, reject_missing_export, reused_projection,
    },
    AcceptedDeclarationPublication, CertifiedDeclarationPublication,
    DeclarationPublicationRejection, ExecutionPublication, FrozenWorldExecution,
    ProjectionRecompileReason,
};
use crate::session::{
    recovery, turn, Generation, ModuleEnv, PreparedSourceEntry, PublicManifestCommit,
    PublicationDecision, PublicationPhase, RecoveryPublicOwner, RuntimeOriginalSource, SessionId,
    SessionLib, SourceAdmissionError,
};
use std::collections::{BTreeMap, BTreeSet};
use tidepool_toolchain::declaration_join::{ExactDeclarationContext, ExportNamespace};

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
type PublicationSession = ResidentSession<frunk::HNil, QuietOutput>;

fn assert_rich_instances(
    instances: &tidepool_toolchain::declaration_join::InstanceInventory,
    base: Generation,
    boolean_instance: Option<Generation>,
) {
    let base = SessionModule::lib(base).module_name();
    let mut expected_classes = BTreeSet::from([
        (
            base.clone(),
            "$fDisplayPublicRecord".to_owned(),
            "Tidepool.Inspection.Display".to_owned(),
            "Display".to_owned(),
        ),
        (
            base.clone(),
            "$fGenericPublicRecord".to_owned(),
            "GHC.Internal.Generics".to_owned(),
            "Generic".to_owned(),
        ),
        (
            base.clone(),
            "$fPublicClassInt".to_owned(),
            base.clone(),
            "PublicClass".to_owned(),
        ),
    ]);
    let mut expected_families = BTreeSet::from([
        (base.clone(), "Rep_PublicRecord".to_owned()),
        (base.clone(), "D:R:PublicFamilyInt".to_owned()),
    ]);
    if let Some(generation) = boolean_instance {
        let module = SessionModule::lib(generation).module_name();
        expected_classes.insert((
            module.clone(),
            "$fPublicClassBool".to_owned(),
            base,
            "PublicClass".to_owned(),
        ));
        expected_families.insert((module, "D:R:PublicFamilyBool".to_owned()));
    }
    let actual_classes = instances
        .classes
        .iter()
        .map(|instance| {
            assert_eq!(instance.dfun.unit, "main");
            assert_eq!(instance.dfun.namespace, ExportNamespace::Value);
            assert_eq!(instance.class.namespace, ExportNamespace::Type);
            assert!(instance.dfun.record_parent.is_none());
            assert!(instance.class.record_parent.is_none());
            (
                instance.dfun.module.clone(),
                instance.dfun.occurrence.clone(),
                instance.class.module.clone(),
                instance.class.occurrence.clone(),
            )
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(instances.classes.len(), expected_classes.len());
    assert_eq!(actual_classes, expected_classes);
    let actual_families = instances
        .families
        .iter()
        .map(|family| {
            assert_eq!(family.unit, "main");
            assert_eq!(family.namespace, ExportNamespace::Type);
            assert!(family.record_parent.is_none());
            (family.module.clone(), family.occurrence.clone())
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(instances.families.len(), expected_families.len());
    assert_eq!(actual_families, expected_families);
}

fn begin_execution(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: &RecoveryPublicOwner,
) -> Arc<crate::session::PrivateExecutionAdmission> {
    Arc::new(
        source_action_with_original(resident, source.original_source().clone(), |resident, _| {
            resident.begin_durable_private_execution(owner, source.scope())
        })
        .unwrap(),
    )
}

fn certify_declarations(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: RecoveryPublicOwner,
    intent: Arc<FrozenWorldExecution>,
) -> AcceptedDeclarationPublication {
    source_action_with_original(
        resident,
        source.original_source().clone(),
        |resident, report| {
            let base = resident
                .state
                .restage_declaration_publication(owner, intent)
                .unwrap();
            match base.certify(report).unwrap() {
                CertifiedDeclarationPublication::Accepted(accepted) => accepted,
                CertifiedDeclarationPublication::Rejected(_) => {
                    panic!("actual World declaration join rejected")
                }
            }
        },
    )
}

fn restage_execution(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: RecoveryPublicOwner,
    intent: Arc<FrozenWorldExecution>,
) -> ExecutionPublication {
    source_action_with_original(resident, source.original_source().clone(), |resident, _| {
        resident
            .restage_execution_publication(owner, intent)
            .unwrap()
    })
}

fn begin_ephemeral_execution(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
) -> Arc<crate::session::PrivateExecutionAdmission> {
    Arc::new(
        source_action_with_original(resident, source.original_source().clone(), |resident, _| {
            resident.begin_ephemeral_private_execution(source.scope())
        })
        .unwrap(),
    )
}

fn ephemeral_binding_stage(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    intent: Arc<FrozenWorldExecution>,
) -> crate::session::StagedPublicManifest {
    source_action_with_original(resident, source.original_source().clone(), |resident, _| {
        let ExecutionPublication::Bindings(base) = resident
            .restage_ephemeral_execution_publication(intent)
            .unwrap()
        else {
            panic!("actual checked execution contains no declaration writes");
        };
        base.stage().unwrap()
    })
}

fn force_join(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: RecoveryPublicOwner,
    intent: Arc<FrozenWorldExecution>,
) -> AcceptedDeclarationPublication {
    source_action_with_original(
        resident,
        source.original_source().clone(),
        |resident, report| {
            let base = resident
                .state
                .restage_declaration_publication(owner, intent)
                .unwrap();
            force_new_join(base, report)
        },
    )
}

fn execute_cell(
    resident: &mut PublicationSession,
    source_owner: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    execution: &Arc<crate::session::PrivateExecutionAdmission>,
    source: &str,
) -> Generation {
    execute_fixture_cell_for(resident, source_owner, recipe, execution, source).0
}

fn binding_id(resident: &PublicationSession, scope: ScopeId, name: &str) -> SessionVarId {
    resident
        .public_visibility_snapshot_in(scope)
        .unwrap()
        .bindings
        .into_iter()
        .find_map(|(found, id)| (found == name).then_some(id))
        .unwrap()
}

#[test]
fn first_authored_projection_and_public_join_retain_initial_source_families() {
    initial_family_publication(FamilyPublicationStart::Cold);
}

#[test]
fn initial_source_family_publication_reuses_bootstrapped_basis() {
    initial_family_publication(FamilyPublicationStart::Bootstrapped);
}

enum FamilyPublicationStart {
    Cold,
    Bootstrapped,
}

type SourceFixture = (
    InputRecipe,
    Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>,
    turn::CompiledTurn,
);

fn initial_family_source(root: &std::path::Path) -> SourceFixture {
    let sources = [(
        "InitialFamilySupport",
        include_str!("fixtures/initial-family-support.hs"),
    )];
    published_source_fixture(
        root,
        &sources,
        "pure InitialFamilySupport.initialValue",
        &[],
    )
}

fn competing_source_publications(root: &std::path::Path) -> SourceFixture {
    let sources = [
        (
            "PublishedAwait",
            include_str!("fixtures/published-source-await.hs"),
        ),
        (
            "PublishedRival",
            include_str!("fixtures/published-source-rival.hs"),
        ),
    ];
    let actors = PathBuf::from(
        std::env::var_os("TIDEPOOL_HASKELL_ACTORS_DIR")
            .expect("the owned runtime family supplies the actor Haskell sources"),
    );
    published_source_fixture(
        root,
        &sources,
        "pure (PublishedAwait.waitFor 1, PublishedRival.rival 2)",
        &[actors],
    )
}

fn published_source_fixture(
    root: &std::path::Path,
    modules: &[(&str, &str)],
    expression: &str,
    extra_includes: &[PathBuf],
) -> SourceFixture {
    use crate::session::{assemble_expression_module, ExpressionLift, TemplateSelector};
    use tidepool_toolchain::declaration_join::ExactModuleIdentity;

    tidepool_testing::eval_harness::require_extract();
    let sources = root.join("sources");
    std::fs::create_dir(&sources).unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let mut includes = effects.include_paths().to_vec();
    includes.extend_from_slice(extra_includes);
    let mut preamble = effects.preamble().to_owned();
    for (name, body) in modules {
        std::fs::write(sources.join(format!("{name}.hs")), body).unwrap();
        preamble = turn::insert_preamble_imports(&preamble, &format!("qualified {name}"));
    }
    includes.push(sources);
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        includes,
    );
    let producer_root = root.join("producer");
    std::fs::create_dir(&producer_root).unwrap();
    let templates = [turn::TurnTemplate {
        kind: TemplateSelector::Expr,
        source: assemble_expression_module(
            &preamble,
            "__result",
            &recipe.row,
            "{{TURN}}",
            ExpressionLift::Effectful,
        ),
    }];
    let include = recipe
        .include
        .iter()
        .map(PathBuf::as_path)
        .collect::<Vec<_>>();
    let turn::TurnResult::Expr { compiled, .. } = tidepool_testing::with_settlement(|settlement| {
        turn::run_turn(
            turn::TurnRequest {
                exact_context: None,
                session_id: None,
                turn_text: expression,
                templates: &templates,
                include: &include,
                session_root: &producer_root,
                inject_modules: &[],
                gen: 1,
                verdict: None,
                retained_imports: &[],
            },
            settlement,
        )
    })
    .unwrap() else {
        panic!("the initial source producer is an actual ordinary expression");
    };
    let initial_source = compiled
        .published_source_original_selection(
            compiled
                .ordinary_original_compile_input()
                .unwrap()
                .original_input_identity(),
            &ExactModuleIdentity {
                unit: "main".into(),
                module: modules[0].0.into(),
            },
        )
        .unwrap();
    (recipe, initial_source, compiled)
}

#[test]
fn notebook_generation_refuses_a_world_issued_for_another_source_selection() {
    use crate::session::{
        finish_admitted_compiler_world, run_admitted_compiler_world, ComposedPromptSnapshot,
        DurableGenerationReferences, DurablePublicOwnerPublication, GenerationArtifactReference,
    };
    let root = tempfile::tempdir().unwrap();
    let (recipe, selection, _) = initial_family_source(root.path());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        QuietOutput,
        crate::session::persistent::checkpoint_scope_tests::publication_session(
            &recovery,
            root.path(),
            1009,
        ),
    );
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/source-selection").unwrap(),
        1,
    )
    .unwrap();
    let initial = resident.mint_notebook_scope_with_lease(None).unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), initial.scope())
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let references = DurableGenerationReferences {
        source: recipe.reference.clone(),
        installation: GenerationArtifactReference::capture(b"installation".to_vec()),
        prompts: ComposedPromptSnapshot::capture("instructions".into()),
    };
    let first = resident
        .prepare_notebook_generation(initial.scope(), &owner, None, references.clone(), None)
        .unwrap();
    let head = first.selection();
    assert!(matches!(
        resident
            .commit_notebook_generation(first, &PublicationDecision::new(), |_| {})
            .unwrap(),
        DurablePublicOwnerPublication::Committed(_)
    ));

    // Same owner, destination, generation, source bytes and installation.
    // Only one prospective primary includes the selected original.
    let next = resident.mint_notebook_scope_with_lease(None).unwrap();
    let selected = resident
        .prepare_notebook_generation(
            next.scope(),
            &owner,
            Some(head.clone()),
            references.clone(),
            Some(selection.clone().into()),
        )
        .unwrap();
    let empty = resident
        .prepare_notebook_generation(next.scope(), &owner, Some(head.clone()), references, None)
        .unwrap();
    assert_eq!(selected.selection(), empty.selection());
    let original = next.original_source();
    let admitted = resident
        .capture_notebook_generation_world(&selected, original)
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |transaction, _| {
                run_admitted_compiler_world(transaction, admitted, || {
                    Ok(Some(recipe.sources.clone()))
                })
            },
        )
        .unwrap();
    let completed = Arc::new(finish_admitted_compiler_world(settled).unwrap());
    assert!(matches!(
        empty.with_compiler_world(completed.clone()),
        Err(SessionError::WrongPublicManifestTicket)
    ));
    assert_eq!(
        resident.active_notebook_generation(&owner).unwrap(),
        Some(head)
    );
    assert!(resident
        .state
        .lib()
        .current_exact_context_in(next.scope())
        .is_none());

    let selected = selected.with_compiler_world(completed).unwrap();
    let fence = original.source_admission().fence().unwrap();
    assert!(matches!(
        resident
            .commit_notebook_generation_with_world(
                selected,
                &PublicationDecision::new(),
                &fence.publication_view(None),
                |_| {},
            )
            .unwrap(),
        DurablePublicOwnerPublication::Committed(_)
    ));
    fence.reopen(original).unwrap();
    assert_eq!(resident.state.lib().scope_tip(next.scope()), Generation(0));
    let [published] = resident
        .state
        .lib()
        .published_source_selections_in(next.scope())
    else {
        panic!("the replacement publishes its selected original");
    };
    assert!(published.same_authenticated_selection(&selection));
    assert!(!resident
        .capture_inspection_world_in(next.scope(), &recipe.reference, original)
        .unwrap()
        .needs_source_capture());
}

#[test]
fn atomic_initial_source_world_recovers_its_generation_zero_selection() {
    let root = tempfile::tempdir().unwrap();
    let (recipe, selection, compiled) = competing_source_publications(root.path());
    let open = |id| {
        SessionLib::open(
            SessionId(id),
            root.path().join("session"),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone())
    };
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut lib = open(1008);
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let scope = source.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/source-world").unwrap(),
        1,
    )
    .unwrap();
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), scope)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let bootstrap = resident
        .begin_durable_public_bootstrap(owner.clone(), scope)
        .unwrap();
    let entry =
        PreparedSourceEntry::prepare(Arc::new(compiled), Arc::new(ImageRegistry::new())).unwrap();
    let install =
        |resident: &mut PublicationSession,
         issuer: &Arc<RuntimeOriginalSource>,
         root: &tidepool_toolchain::declaration_join::ExactModuleIdentity| {
            source_action_with_original(resident, issuer.clone(), |resident, _| {
                let startup = resident.prepare_source_startup_entry(&entry).unwrap();
                startup
                    .published_source_original(&entry, selection.revision(), root)
                    .unwrap()
            })
        };
    // The notebook that receives this publication has a different source issuer.
    let issuer = resident.mint_notebook_scope_with_lease(None).unwrap();
    let publication = install(
        &mut resident,
        issuer.original_source(),
        selection.public_root(),
    );
    let rival_issuer = resident.mint_notebook_scope_with_lease(None).unwrap();
    let rival = install(
        &mut resident,
        rival_issuer.original_source(),
        &tidepool_toolchain::declaration_join::ExactModuleIdentity {
            unit: "main".into(),
            module: "PublishedRival".into(),
        },
    );
    let rival_selection = rival.selection().clone();
    let accepted_selection = publication.selection().clone();
    let before = resident.public_visibility_snapshot_in(scope).unwrap();
    let admitted = resident
        .capture_published_source_bootstrap_world(
            scope,
            vec![publication.publication(), rival.publication()],
            Some(bootstrap),
            &recipe.reference,
            source.original_source(),
        )
        .unwrap();
    let completed =
        super::world_cell_test_support::complete_source_world_for(&recipe, &source, admitted);
    let issued_world = completed.compiler_world().world().clone();
    assert_eq!(
        resident.public_visibility_snapshot_in(scope).unwrap(),
        before
    );
    assert!(matches!(
        resident.publish_source_bootstrap_world(completed).unwrap(),
        PublicManifestCommit::Durable
    ));
    let after = resident.public_visibility_snapshot_in(scope).unwrap();
    assert_eq!(after.epoch, before.epoch + 1);
    assert_eq!(after.declaration_tip, Generation(0));
    assert_eq!(after.bindings, before.bindings);
    assert_eq!(after.source_instances, before.source_instances);
    assert!(Arc::ptr_eq(
        &resident.state.lib().tips[&scope]
            .inspection_world
            .live()
            .unwrap()
            .world,
        &issued_world
    ));
    assert!(resident
        .state
        .lib()
        .published_source_selections_in(scope)
        .iter()
        .any(|retained| Arc::ptr_eq(retained, &accepted_selection)));
    let expected = resident
        .state
        .lib()
        .current_exact_context_in(scope)
        .unwrap();
    resident
        .state
        .validate_durable_public_admission(&owner, scope)
        .unwrap();
    let execution = begin_execution(&mut resident, &source, &owner);
    let (_, _, prefix) = execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "import qualified PublishedAwait\npicked <- pure (PublishedAwait.waitFor 13)",
    );
    let item = prefix.cell_program().items().last().unwrap();
    let selected = item.native().unwrap().selected_source_originals();
    assert_eq!(
        selected.len(),
        1,
        "one issued target selects one of two published roots"
    );
    assert!(selected[0].same_publication_birth(&accepted_selection));
    let history = &resident.state.lib().tips[&execution.private_scope()].native_sources;
    let competing = history.selected_publications(std::slice::from_ref(&rival_selection));
    assert_eq!(competing.len(), 1);
    assert!(Arc::ptr_eq(
        competing[0].origin.as_ref().unwrap(),
        rival_issuer.original_source()
    ));
    let forwarded = history.selected_publications(selected);
    assert_eq!(forwarded.len(), 1);
    assert!(Arc::ptr_eq(
        forwarded[0].origin.as_ref().unwrap(),
        issuer.original_source()
    ));
    let products = item
        .native_products()
        .unwrap()
        .native_source_products()
        .unwrap();
    let linked = products.linked_native_target().unwrap();
    let mut shared = false;
    for acquired in linked.acquired() {
        if !matches!(acquired.grant(), tidepool_toolchain::linked_native::NativeCodeGrant::Home { product, .. }
            if product.owner().module == "PublishedAwait")
        {
            continue;
        }
        if let tidepool_toolchain::artifacts::PhysicalNativeGroup::Historical(group) =
            products.physical_group_for(linked, &acquired).unwrap()
        {
            if group.sites().next().is_none() {
                continue;
            }
            assert!(Arc::ptr_eq(
                history
                    .select(&group, &competing)
                    .original()
                    .unwrap()
                    .unwrap(),
                rival_issuer.original_source(),
            ));
            assert!(
                group.supplied_by(&accepted_selection) && group.supplied_by(&rival_selection),
                "both acquired births contain the same protected-source carrier"
            );
            assert!(Arc::ptr_eq(
                history
                    .select(&group, &forwarded)
                    .original()
                    .unwrap()
                    .unwrap(),
                issuer.original_source()
            ));
            assert!(history.select(&group, &[]).original().unwrap().is_none());
            shared = true;
        }
    }
    assert!(
        shared,
        "fresh checked target must select a historical shared HOME occurrence"
    );
    drop(prefix);
    drop(execution);
    resident.settle_dropped_custody();
    let retained = recovery.state();
    drop(resident);
    drop(source);
    let reopened =
        crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
    assert_eq!(reopened.state(), retained);
    let mut lib = open(1009);
    tidepool_testing::with_settlement(|settlement| reopened.attach_root(&mut lib, settlement))
        .unwrap();
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    let scope = persistent.recover_public_scope(&owner).unwrap();
    assert_eq!(persistent.lib().scope_tip(scope), Generation(0));
    assert!(persistent
        .lib()
        .current_exact_context_in(scope)
        .unwrap()
        .same_recorded_facts(&expected));
    assert_eq!(
        persistent.lib().published_source_selections_in(scope).len(),
        2
    );
    let original = persistent
        .lib()
        .published_source_selections_in(scope)
        .iter()
        .find(|recorded| recorded.public_root() == selection.public_root())
        .unwrap()
        .clone();
    let mut reopened =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let recovered_issuer = reopened
        .adopt_initial_notebook_scope_with_source(scope, None)
        .unwrap();
    let selected = |session: &PublicationSession| {
        session.state.lib().tips[&scope]
            .native_sources
            .selected_publications(std::slice::from_ref(&original))
    };
    assert!(selected(&reopened)[0].origin.is_none());
    let receipt = install(
        &mut reopened,
        recovered_issuer.original_source(),
        selection.public_root(),
    );
    let unrelated = reopened.mint_notebook_scope_with_lease(None).unwrap();
    let foreign = install(
        &mut reopened,
        unrelated.original_source(),
        selection.public_root(),
    );
    let before = reopened.public_visibility_snapshot_in(scope);
    let bootstrap = reopened
        .begin_durable_public_bootstrap(owner.clone(), scope)
        .unwrap();
    assert!(matches!(
        reopened.publish_recovered_source_bootstrap(bootstrap, foreign),
        Err(SessionError::SourceAdmission(
            SourceAdmissionError::DifferentOriginalSource
        ))
    ));
    assert_eq!(reopened.public_visibility_snapshot_in(scope), before);
    assert!(selected(&reopened)[0].origin.is_none());

    let fenced = reopened
        .begin_durable_public_bootstrap(owner.clone(), scope)
        .unwrap();
    let fence = recovered_issuer.source_admission().fence().unwrap();
    assert!(matches!(
        reopened.publish_recovered_source_bootstrap(fenced, receipt.clone()),
        Err(SessionError::SourceAdmission(
            SourceAdmissionError::Closed { .. }
        ))
    ));
    assert_eq!(reopened.public_visibility_snapshot_in(scope), before);
    assert!(selected(&reopened)[0].origin.is_none());
    fence.reopen(recovered_issuer.original_source()).unwrap();

    let bootstrap = reopened
        .begin_durable_public_bootstrap(owner.clone(), scope)
        .unwrap();
    assert!(matches!(
        reopened
            .publish_recovered_source_bootstrap(bootstrap, receipt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(reopened.public_visibility_snapshot_in(scope), before);
    let restored = selected(&reopened);
    assert_eq!(restored.len(), 1);
    assert!(Arc::ptr_eq(
        restored[0].origin.as_ref().unwrap(),
        recovered_issuer.original_source()
    ));
    reopened
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut reopened, &recipe, &recovered_issuer);
    let execution = begin_execution(&mut reopened, &recovered_issuer, &owner);
    let (_, _, prefix) = execute_fixture_cell_for(
        &mut reopened,
        &recovered_issuer,
        &recipe,
        &execution,
        "import qualified PublishedAwait\nrecoveredPick <- pure (PublishedAwait.waitFor 17)",
    );
    let item = prefix.cell_program().items().last().unwrap();
    let products = item
        .native_products()
        .unwrap()
        .native_source_products()
        .unwrap();
    let linked = products.linked_native_target().unwrap();
    assert!(original.is_recovered_birth_of(&accepted_selection));
    let history = &reopened.state.lib().tips[&execution.private_scope()].native_sources;
    let live_publication = [publication.publication()];
    let mut checked = false;
    for acquired in linked.acquired() {
        let tidepool_toolchain::artifacts::PhysicalNativeGroup::Historical(group) =
            products.physical_group_for(linked, &acquired).unwrap()
        else {
            continue;
        };
        if group.sites().next().is_some() && group.supplied_by(&original) {
            assert!(Arc::ptr_eq(
                history
                    .select(&group, &restored)
                    .original()
                    .unwrap()
                    .unwrap(),
                recovered_issuer.original_source(),
            ));
            assert!(history
                .select(&group, &live_publication)
                .original()
                .unwrap()
                .is_none());
            checked = true;
            break;
        }
    }
    assert!(
        checked,
        "recovered execution installs a protected group from its actual publication"
    );
}

fn initial_family_publication(start: FamilyPublicationStart) {
    assert!(ExactDeclarationContext::empty()
        .declaration_join_inputs(Arc::new(tempfile::tempdir().unwrap()))
        .unwrap()
        .inspect_family_closure(&[], &mut |_| panic!(
            "empty inputs cannot submit compiler work"
        ))
        .unwrap()
        .is_empty());
    let root = tempfile::tempdir().unwrap();
    let (recipe, initial_source, _) = initial_family_source(root.path());
    let mut lib = SessionLib::open(
        SessionId(1006),
        &root.path().join("session"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/initial-family").unwrap(),
        1,
    )
    .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    let pending = resident
        .state
        .stage_published_source_originals_in(public, initial_source)
        .unwrap();
    let completed = prepare_source_world_for(&mut resident, &recipe, &public_source, pending);
    assert!(matches!(
        resident
            .commit_published_source_world(completed, &PublicationDecision::new())
            .unwrap(),
        PublicManifestCommit::Ephemeral
    ));
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner.clone(), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert!(
        crate::session::paired_publication::tip(resident.state.lib(), Generation(0))
            .unwrap()
            .is_none()
    );
    match start {
        FamilyPublicationStart::Cold => {
            bootstrap_world_for(&mut resident, &recipe, &public_source);
        }
        FamilyPublicationStart::Bootstrapped => {
            bootstrap_public_world_for(&mut resident, &recipe, &public_source, Some(&owner));
        }
    }
    let before_execution = resident.public_visibility_snapshot_in(public).unwrap();
    let execution = begin_execution(&mut resident, &public_source, &owner);
    let initial_graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    let initial_context = resident
        .state
        .lib()
        .current_scoped_compiler_context_in(public)
        .unwrap();
    assert!(initial_graph
        .stored_context_baseline(&initial_context)
        .is_some());
    assert_eq!(resident.state.lib().scope_tip(public), Generation(0));
    let (original, first_work) = recovery::observe_context_materialization(|| {
        execute_cell(
            &mut resident,
            &public_source,
            &recipe,
            &execution,
            "answer :: Int\nanswer = 42",
        )
    });
    assert_eq!(first_work.attempted, 1, "{first_work:?}");
    assert_eq!(
        first_work.with_baseline, 1,
        "first declaration uses inherited stored context"
    );
    let authored_graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    assert_eq!(
        authored_graph.node(original).unwrap().unwrap().parent,
        None,
        "representation reuse does not create a declaration parent"
    );
    let authored = resident
        .state
        .lib()
        .log
        .certified_authored_arc_at(original)
        .unwrap();
    assert!(
        authored
            .family_closure()
            .iter()
            .all(|family| family.module != "InitialFamilySupport"),
        "the new declaration does not import the retained initial module"
    );
    let private = crate::session::paired_publication::tip(resident.state.lib(), original)
        .unwrap()
        .unwrap();
    let retained = private
        .families
        .iter()
        .filter(|family| family.module == "InitialFamilySupport")
        .cloned()
        .collect::<Vec<_>>();
    let [family] = retained.as_slice() else {
        panic!("the first private receipt retains exactly one initial-source family: {retained:?}");
    };
    assert!(
        private
            .instances
            .families
            .iter()
            .all(|selected| selected != family),
        "complete compiler family evidence does not select a lexical instance"
    );
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let publication =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let reuse = projection_is_reused(&publication);
    let reason = publication.recompilation_reason_for_test().cloned();
    assert!(publication
        .accepted_join_for_test()
        .family_closure()
        .contains(family));
    let forced = force_join(&mut resident, &public_source, owner.clone(), intent.clone());
    assert_eq!(
        forced.accepted_join_for_test().family_closure(),
        publication.accepted_join_for_test().family_closure()
    );
    let before = resident.public_visibility_snapshot_in(public).unwrap();
    let rejected = source_action_with_original(
        &mut resident,
        public_source.original_source().clone(),
        |resident, report| {
            let base = resident
                .state
                .restage_declaration_publication(owner.clone(), intent)
                .unwrap();
            crate::session::paired_publication::tests::reject_omitted_family(base, family, report)
        },
    );
    assert!(matches!(
        resident
            .state
            .revalidate_declaration_rejection(&rejected)
            .unwrap(),
        DeclarationPublicationRejection::Rejected { .. }
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        before
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    // Semantic acceptance above is independent of the optimization decision.
    match start {
        FamilyPublicationStart::Cold => {
            assert!(before_execution.machine_incarnation.is_none());
            assert!(before.machine_incarnation.is_some());
            let mut same_lifetime = before_execution;
            same_lifetime.machine_incarnation = before.machine_incarnation;
            assert_eq!(
                same_lifetime, before,
                "cold bootstrap changed only native lifetime"
            );
            assert!(!reuse);
            assert_eq!(reason, Some(crate::session::paired_publication::ProjectionRecompileReason::PublicVisibilityChanged));
        }
        FamilyPublicationStart::Bootstrapped => {
            assert!(before_execution.machine_incarnation.is_some());
            assert_eq!(before_execution, before);
            assert!(
                reuse,
                "unchanged initialized basis did not reuse: {reason:?}"
            );
        }
    }
    let bootstrap = resident
        .begin_durable_public_bootstrap(owner.clone(), public)
        .unwrap();
    let (_, unchanged) = recovery::observe_context_materialization(|| {
        resident
            .state
            .publish_durable_public_bootstrap(bootstrap)
            .unwrap()
    });
    assert_eq!(unchanged, recovery::ContextMaterializationWork::default());
    let execution = begin_execution(&mut resident, &public_source, &owner);
    let (changed, changed_work) = recovery::observe_context_materialization(|| {
        execute_cell(
            &mut resident,
            &public_source,
            &recipe,
            &execution,
            "nextAnswer :: Int\nnextAnswer = answer + 1",
        )
    });
    assert_eq!(changed_work.attempted, 1, "{changed_work:?}");
    assert_eq!(changed_work.with_baseline, 1);
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let publication = certify_declarations(&mut resident, &public_source, owner.clone(), intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    assert!(graph.node(changed).unwrap().unwrap().parent.is_some());
    let surface = graph.surface(&owner).unwrap().unwrap();
    let root = surface.context_root.as_ref().unwrap();
    let expected = graph.context(root).unwrap();
    // Reopen through a new store owner, with no resident graph/decoded receipts.
    let cold_store = crate::session::RunRecoveryStore::open(recovery.store.path()).unwrap();
    let actual = tidepool_toolchain::exact_context::hydrate_context(&cold_store, root).unwrap();
    assert_eq!(actual.root(), expected.root());
    assert_eq!(
        actual.snapshot().producer_sha256(),
        expected.snapshot().producer_sha256()
    );
    assert_eq!(
        actual.snapshot().graph_selection().unwrap(),
        expected.snapshot().graph_selection().unwrap()
    );
    assert_eq!(actual.snapshot().lexical(), expected.snapshot().lexical());
}

#[test]
fn changed_public_source_basis_inspects_families_beyond_the_historical_receipt() {
    changed_public_source_family_history(false);
}

#[test]
fn new_private_execution_preserves_families_added_after_the_public_receipt() {
    changed_public_source_family_history(true);
}

fn changed_public_source_family_history(fresh_private: bool) {
    let root = tempfile::tempdir().unwrap();
    let (recipe, source_selection, _) = initial_family_source(root.path());
    let mut lib = SessionLib::open(
        SessionId(1007),
        &root.path().join("session"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|report| recovery.attach_root(&mut lib, report)).unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/changed-family").unwrap(),
        1,
    )
    .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    bootstrap_public_world_for(&mut resident, &recipe, &source, Some(&owner));

    let first = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &first,
        "prior :: Int\nprior = 1",
    );
    let first = resident.freeze_private_execution(&first).unwrap();
    let first = certify_declarations(&mut resident, &source, owner.clone(), first);
    assert!(matches!(
        resident
            .attempt_public_manifest(first.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    bootstrap_public_world_for(&mut resident, &recipe, &source, Some(&owner));
    let execution = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "answer :: Int\nanswer = 42",
    );
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let captured_private_scope = intent.private_scope();
    let captured_private = resident.compile_view_in(captured_private_scope).unwrap();
    let historical = crate::session::paired_publication::tip(
        resident.state.lib(),
        resident.state.lib().scope_tip(public),
    )
    .unwrap()
    .unwrap();
    assert!(historical
        .families
        .iter()
        .all(|family| family.module != "InitialFamilySupport"));

    // Prepare two different contexts against one exact public baseline.
    // Cancellation and rollback preserve the old World; a committed addition
    // rejects the earlier proposal without changing the frozen private intent.
    let old_public = resident.public_visibility_snapshot_in(public).unwrap();
    let old_context = resident
        .state
        .lib()
        .current_exact_context_in(public)
        .unwrap();
    let old_world = resident.state.lib().tips[&public]
        .inspection_world
        .live()
        .cloned()
        .unwrap();
    let pending = resident
        .stage_published_source_original_selections_in(public, Vec::new())
        .unwrap();
    let stale = prepare_source_world_for(&mut resident, &recipe, &source, pending);
    for cancel in [true, false] {
        let pending = resident
            .stage_published_source_originals_in(public, source_selection.clone())
            .unwrap();
        let completed = prepare_source_world_for(&mut resident, &recipe, &source, pending);
        let decision = PublicationDecision::new();
        if cancel {
            assert_eq!(
                decision.request_cancellation(),
                crate::session::PublicationCancellation::RequestedBeforeCommit
            );
        } else {
            recovery
                .store
                .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        }
        let outcome = resident
            .commit_published_source_world(completed, &decision)
            .unwrap();
        if cancel {
            assert!(matches!(outcome, PublicManifestCommit::Cancelled));
        } else {
            assert!(matches!(outcome, PublicManifestCommit::Refused { .. }));
            assert_eq!(decision.phase(), PublicationPhase::Terminated);
        }
        assert_eq!(
            resident.public_visibility_snapshot_in(public).unwrap(),
            old_public
        );
        assert!(Arc::ptr_eq(
            &resident
                .state
                .lib()
                .current_exact_context_in(public)
                .unwrap(),
            &old_context
        ));
        assert!(Arc::ptr_eq(
            resident.state.lib().tips[&public]
                .inspection_world
                .live()
                .unwrap(),
            &old_world
        ));
        // The actual public owner still admits this completed private intent.
        let reusable = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
        drop(reusable);
    }
    let pending = resident
        .stage_published_source_originals_in(public, source_selection)
        .unwrap();
    let completed = prepare_source_world_for(&mut resident, &recipe, &source, pending);
    let issued_world = completed.compiler_world().world().clone();
    assert!(matches!(
        resident
            .commit_published_source_world(completed, &PublicationDecision::new())
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let committed = resident.public_visibility_snapshot_in(public).unwrap();
    assert_eq!(committed.declaration_tip, old_public.declaration_tip);
    assert_eq!(committed.epoch, old_public.epoch + 1);
    // The losing proposal can expose its completed World before settlement.
    // Its predicted epoch has now arrived, under a different primary context.
    assert!(!resident.install_compiler_world_if_current(
        stale.compiler_world(),
        &recipe.reference,
        source.original_source(),
    ));
    assert!(matches!(
        resident.commit_published_source_world(stale, &PublicationDecision::new()),
        Err(crate::session::SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::PublicBaselineChanged
        ))
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        committed
    );
    assert!(Arc::ptr_eq(
        &resident.state.lib().tips[&public]
            .inspection_world
            .live()
            .unwrap()
            .world,
        &issued_world
    ));
    let live = resident
        .state
        .lib()
        .current_exact_context_in(public)
        .unwrap();
    assert!(!live.same_authenticated_context(&historical.context));
    let unchanged_private = resident.compile_view_in(captured_private_scope).unwrap();
    assert!(unchanged_private.is_current_for(&captured_private));
    assert!(unchanged_private
        .exact_declaration_context()
        .unwrap()
        .same_authenticated_context(captured_private.exact_declaration_context().unwrap()));
    let intent =
        if fresh_private {
            let fresh = begin_execution(&mut resident, &source, &owner);
            let original = execute_cell(
                &mut resident,
                &source,
                &recipe,
                &fresh,
                "later :: Int\nlater = 7",
            );
            let authored = resident
                .state
                .lib()
                .log
                .certified_authored_arc_at(original)
                .unwrap();
            assert!(authored
                .family_closure()
                .iter()
                .all(|family| family.module != "InitialFamilySupport"));
            let private = crate::session::paired_publication::tip(resident.state.lib(), original)
                .unwrap()
                .unwrap();
            assert!(private.families.iter().any(|family| family.module == "InitialFamilySupport"),
            "a fresh private receipt must retain the live source family's exact compiler evidence");
            resident.freeze_private_execution(&fresh).unwrap()
        } else {
            intent
        };
    let before = resident.public_visibility_snapshot_in(public).unwrap();
    let publication = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
    if !fresh_private {
        assert_eq!(
            publication.recompilation_reason_for_test(),
            Some(&crate::session::paired_publication::ProjectionRecompileReason::PublicVisibilityChanged)
        );
    }
    let families = publication.accepted_join_for_test().family_closure();
    let added = families
        .iter()
        .filter(|family| family.module == "InitialFamilySupport")
        .cloned()
        .collect::<Vec<_>>();
    let [family] = added.as_slice() else {
        panic!("the changed public basis must retain its newly issued family: {added:?}");
    };
    assert!(!publication
        .accepted_join_for_test()
        .instances()
        .families
        .contains(family));
    let oracle = force_join(&mut resident, &source, owner.clone(), intent.clone());
    assert_eq!(
        canonical_join_exports(&publication),
        canonical_join_exports(&oracle)
    );
    assert_eq!(
        publication.accepted_join_for_test().instances(),
        oracle.accepted_join_for_test().instances()
    );
    assert_eq!(families, oracle.accepted_join_for_test().family_closure());
    let rejected = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            let base = resident
                .state
                .restage_declaration_publication(owner.clone(), intent)
                .unwrap();
            crate::session::paired_publication::tests::reject_omitted_family(base, family, report)
        },
    );
    assert!(matches!(
        resident
            .state
            .revalidate_declaration_rejection(&rejected)
            .unwrap(),
        DeclarationPublicationRejection::Rejected { .. }
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        before
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let published = crate::session::paired_publication::tip(
        resident.state.lib(),
        resident.state.lib().scope_tip(public),
    )
    .unwrap()
    .unwrap();
    assert!(published.families.contains(family));
    resident.retire_scope(captured_private_scope);
    assert!(resident.compile_view_in(captured_private_scope).is_none());
    assert!(captured_private.exact_declaration_context().is_some());
}

#[test]
fn paired_independent_authored_rebase_preserves_originals_and_current_winners() {
    use tidepool_toolchain::artifact_inventory::ArtifactBindingNode;

    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(994), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_source.scope();
    let owner =
        RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/rebase").unwrap(), 1)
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
    bootstrap_world_for(&mut resident, &recipe, &public_source);
    let execution_a = begin_execution(&mut resident, &public_source, &owner);
    let execution_b = begin_execution(&mut resident, &public_source, &owner);
    let private_a = execution_a.private_scope();
    let private_b = execution_b.private_scope();
    let original_a = execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution_a,
        include_str!("fixtures/paired-rebase-A.hs"),
    );
    let original_b = execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution_b,
        include_str!("fixtures/paired-rebase-B.hs"),
    );
    // This history preserves independently authored native closures through
    // publication and recovery. Equal-payload issuer affinity is a separate
    // compiler-source merge contract, not an independent-compile premise.
    let branch_closures =
        [(private_a, original_a), (private_b, original_b)].map(|(scope, generation)| {
            let context = resident
                .state
                .lib()
                .current_exact_context_in(scope)
                .unwrap();
            let artifacts = context.artifact_view();
            let graph = artifacts.capture_graph_selection();
            let original = context.authored_native_root(generation.0).unwrap();
            let edges = artifacts.binding_dependencies();
            let mut closure = graph
                .native_groups
                .iter()
                .filter(|group| group.binding.artifact() == original)
                .copied()
                .map(ArtifactBindingNode::Group)
                .collect::<BTreeSet<_>>();
            assert!(!closure.is_empty(), "authored body has native groups");
            loop {
                let before = closure.len();
                for (source, target, _) in &edges {
                    if closure.contains(source) {
                        closure.insert(*target);
                    }
                }
                if closure.len() == before {
                    break;
                }
            }
            let required_edges = edges
                .into_iter()
                .filter(|(source, _, _)| closure.contains(source))
                .collect::<Vec<_>>();
            (closure, required_edges)
        });
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution_a,
        "let fromA = (73 :: Int)",
    );
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution_b,
        "let fromB = (74 :: Int)",
    );
    let value_a_id = binding_id(&resident, private_a, "fromA");
    let value_b_id = binding_id(&resident, private_b, "fromB");
    let intent_a = resident.freeze_private_execution(&execution_a).unwrap();
    let intent_b = resident.freeze_private_execution(&execution_b).unwrap();

    let old_b = certify_declarations(
        &mut resident,
        &public_source,
        owner.clone(),
        intent_b.clone(),
    )
    .stage()
    .unwrap();
    let first = certify_declarations(
        &mut resident,
        &public_source,
        owner.clone(),
        intent_a.clone(),
    );
    let first_generation = first.reserved_generation();
    assert!(matches!(
        resident
            .attempt_public_manifest(first.stage().unwrap(), &PublicationDecision::new(),)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let first_public = resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap();
    let decision = PublicationDecision::new();
    assert!(matches!(
        resident.attempt_public_manifest(old_b, &decision).unwrap(),
        crate::session::PublicationAttempt::Rebase(_)
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    assert_eq!(
        resident
            .state
            .public_visibility_snapshot_in(public)
            .unwrap(),
        first_public
    );

    let cancelled = certify_declarations(
        &mut resident,
        &public_source,
        owner.clone(),
        intent_b.clone(),
    );
    assert_eq!(
        cancelled
            .accepted_join_for_test()
            .input()
            .public_module
            .as_ref()
            .unwrap()
            .module,
        SessionModule::lib(first_generation).module_name()
    );
    let cancellation = PublicationDecision::new();
    cancellation.request_cancellation();
    assert!(matches!(
        resident
            .attempt_public_manifest(cancelled.stage().unwrap(), &cancellation,)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Cancelled
    ));
    assert_eq!(
        resident
            .state
            .public_visibility_snapshot_in(public)
            .unwrap(),
        first_public
    );

    let retry = certify_declarations(
        &mut resident,
        &public_source,
        owner.clone(),
        intent_b.clone(),
    );
    assert!(Arc::ptr_eq(retry.intent(), &intent_b));
    assert_original_writes(retry.intent(), resident.state.lib(), &[(original_b, 0)]);
    let generation = retry.reserved_generation();
    let proof = retry.accepted_join_for_test().clone();
    for (name, original) in [
        ("keepA", original_a),
        ("keepB", original_b),
        ("answer", original_b),
        ("PublicShape", original_b),
    ] {
        let export = proof
            .exports()
            .iter()
            .find(|export| export.head.occurrence == name)
            .unwrap();
        assert_eq!(
            export.head.module,
            SessionModule::lib(original).module_name()
        );
    }
    let shape = proof
        .exports()
        .iter()
        .find(|export| export.head.occurrence == "PublicShape")
        .unwrap();
    assert_eq!(
        shape
            .children
            .iter()
            .map(|child| child.occurrence.as_str())
            .collect::<Vec<_>>(),
        vec!["NewShape"]
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(retry.stage().unwrap(), &decision,)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(decision.phase(), PublicationPhase::Published);
    let published = resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap();
    assert_eq!(published.declaration_tip, generation);
    assert_eq!(published.epoch, first_public.epoch + 1);
    assert!(published.bindings.contains(&("fromA".into(), value_a_id)));
    assert!(published.bindings.contains(&("fromB".into(), value_b_id)));
    let turn = resident.state.lib().log.turn(generation).unwrap();
    assert_eq!(turn.items.len(), 4);
    assert!(turn.sources.is_empty());
    assert_eq!(
        turn.value_types.get("answer"),
        resident
            .state
            .lib()
            .log
            .turn(original_b)
            .unwrap()
            .value_types
            .get("answer")
    );
    let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    let joined = graph.node(generation).unwrap().unwrap();
    let mut expected_refs = vec![original_b, first_generation];
    expected_refs.sort();
    assert_eq!(joined.implementation_refs, expected_refs);
    assert_eq!(joined.exports.len(), proof.exports().len());
    assert!(joined.exports.iter().all(|export| {
        export
            .children
            .iter()
            .all(|child| child.occurrence != "OldShape")
    }));
    assert_eq!(
        graph.public_surfaces().next().unwrap().declaration_root,
        Some(generation)
    );
    resident.retire_scope(private_a);
    resident.retire_scope(private_b);
    assert!(resident.state.bindings().get(value_a_id).is_some());
    assert!(resident.state.bindings().get(value_b_id).is_some());
    let view = resident.state.compile_view_in(public).unwrap();
    let context = view.exact_declaration_context().unwrap();
    assert_eq!(
        context.lexical_graph().len(),
        1 + resident
            .state
            .lib()
            .log
            .joined_at(generation)
            .unwrap()
            .surface
            .lexical_graph()
            .len()
    );
    assert!(context
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == SessionModule::lib(generation).module_name()));
    assert!(context.lexical_graph().iter().all(|node| {
        ![original_a, original_b]
            .iter()
            .any(|original| node.owner.module == SessionModule::lib(*original).module_name())
    }));
    for original in [original_a, original_b] {
        assert!(context.recovery_products().iter().any(|product| {
            product.owner().module == SessionModule::lib(original).module_name()
        }));
    }
    let materialized = proof.materialize(root.path()).unwrap();
    assert!(materialized
        .anchors
        .iter()
        .any(|anchor| anchor.module == SessionModule::lib(first_generation).module_name()));
    tidepool_toolchain::recovery_artifacts::verify_materialized_join(
        root.path(),
        &materialized.join,
    )
    .unwrap();
    let assert_closures = |context: &ExactDeclarationContext| {
        let graph = context.artifact_view().capture_graph_selection();
        let edges = context.artifact_view().binding_dependencies();
        for (closure, required_edges) in &branch_closures {
            for node in closure {
                assert!(
                    match node {
                        ArtifactBindingNode::Artifact(binding) => graph.bindings.contains(binding),
                        ArtifactBindingNode::Group(group) => graph.native_groups.contains(group),
                    },
                    "publication lost exact historical dependency {node:?}"
                );
            }
            for edge in required_edges {
                assert!(
                    edges.contains(edge),
                    "publication lost exact native edge {edge:?}"
                );
            }
        }
    };
    assert_closures(context);
    drop(view);
    drop(graph);
    drop(proof);
    drop(materialized);
    drop(resident);
    drop(intent_a);
    drop(intent_b);
    drop(execution_a);
    drop(execution_b);
    drop(public_source);
    let mut reopened_lib =
        SessionLib::open(SessionId(995), root.path(), ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(recipe.include.clone());
    let reopened_recovery =
        crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
    tidepool_testing::with_settlement(|settlement| {
        reopened_recovery.attach_root(&mut reopened_lib, settlement)
    })
    .unwrap();
    let mut reopened = PersistentSession::new(Some(reopened_lib), 1024 * 1024);
    let public = reopened.recover_public_scope(&owner).unwrap();
    assert_eq!(reopened.lib().scope_tip(public), generation);
    let cold_view = reopened.compile_view_in(public).unwrap();
    assert_closures(cold_view.exact_declaration_context().unwrap());
}

#[test]
fn paired_first_authored_publication_preserves_atomic_visibility() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(993), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_source.scope();
    let owner =
        RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/paired").unwrap(), 1)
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
    bootstrap_world_for(&mut resident, &recipe, &public_source);
    let baseline = begin_execution(&mut resident, &public_source, &owner);
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &baseline,
        "let answer = (71 :: Int)",
    );
    let old_answer_id = binding_id(&resident, baseline.private_scope(), "answer");
    let baseline_intent = resident.freeze_private_execution(&baseline).unwrap();
    let ExecutionPublication::Bindings(baseline_publication) = restage_execution(
        &mut resident,
        &public_source,
        owner.clone(),
        baseline_intent.clone(),
    ) else {
        panic!("the baseline contains only an actual checked binding");
    };
    assert!(matches!(
        resident
            .attempt_public_manifest(
                baseline_publication.stage().unwrap(),
                &PublicationDecision::new()
            )
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let metadata_execution = begin_execution(&mut resident, &public_source, &owner);
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &metadata_execution,
        "()",
    );
    let metadata_intent = resident
        .freeze_private_execution(&metadata_execution)
        .unwrap();
    assert!(metadata_intent.native_write_ids().is_empty());
    let execution = begin_execution(&mut resident, &public_source, &owner);
    let private = execution.private_scope();
    let original = execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution,
        "data PrivateFlag = PrivateFlag\nanswer :: Int\nanswer = 42",
    );
    let authored = resident
        .state
        .lib()
        .log
        .certified_authored_arc_at(original)
        .unwrap();
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &execution,
        "let other = (72 :: Int)",
    );
    let other_id = binding_id(&resident, private, "other");
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let incarnation = resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .machine_incarnation;

    let first = certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    reused_projection(&first);
    let rejected = source_action_with_original(
        &mut resident,
        public_source.original_source().clone(),
        |_, report| reject_missing_export(first, "answer", report),
    );
    assert!(matches!(
        resident
            .state
            .revalidate_declaration_rejection(&rejected)
            .unwrap(),
        DeclarationPublicationRejection::Rejected { .. }
    ));
    let ExecutionPublication::Bindings(binding_publication) = restage_execution(
        &mut resident,
        &public_source,
        owner.clone(),
        metadata_intent,
    ) else {
        panic!("metadata refresh uses an actual completed no-change World execution");
    };
    let binding_stage = binding_publication.stage().unwrap();
    assert_eq!(binding_stage.reserved_generation(), None);
    assert!(matches!(
        resident
            .attempt_public_manifest(binding_stage, &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(
        resident
            .state
            .revalidate_declaration_rejection(&rejected)
            .unwrap(),
        DeclarationPublicationRejection::Stale
    );

    let cancelled_stage =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone())
            .stage()
            .unwrap();
    let cancelled = PublicationDecision::new();
    cancelled.request_cancellation();
    assert!(matches!(
        resident
            .attempt_public_manifest(cancelled_stage, &cancelled)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Cancelled
    ));
    assert_eq!(resident.state.lib().scope_tip(public), Generation(0));
    assert!(resident.state.bindings().get(old_answer_id).is_some());

    let stale_stage =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone())
            .stage()
            .unwrap();
    resident
        .state
        .lib_mut()
        .reserve_declaration_generations_durable(65)
        .unwrap();
    let decision = PublicationDecision::new();
    assert!(matches!(
        resident
            .attempt_public_manifest(stale_stage, &decision)
            .unwrap(),
        crate::session::PublicationAttempt::RestageMetadata(_)
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    assert_eq!(resident.state.lib().scope_tip(public), Generation(0));

    let retry = certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let generation = retry.reserved_generation();
    let proof = retry.accepted_join_for_test().clone();
    let ticket = retry.stage().unwrap();
    assert_eq!(ticket.reserved_generation(), Some(generation));
    let before_epoch = resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap()
        .epoch;
    assert!(matches!(
        resident
            .attempt_public_manifest(ticket, &decision)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(decision.phase(), PublicationPhase::Published);
    let published = resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap();
    assert_eq!(published.epoch, before_epoch + 1);
    assert_eq!(published.declaration_tip, generation);
    assert_eq!(published.machine_incarnation, incarnation);
    assert!(!published.bindings.iter().any(|(name, _)| name == "answer"));
    assert!(published
        .bindings
        .iter()
        .any(|(name, id)| name == "other" && *id == other_id));
    let compiled_against = resident.state.compile_view_in(public).unwrap();
    let context = compiled_against
        .exact_declaration_context()
        .unwrap()
        .clone();
    assert_eq!(
        context.lexical_graph().len(),
        1 + resident
            .state
            .lib()
            .log
            .joined_at(generation)
            .unwrap()
            .surface
            .lexical_graph()
            .len()
    );
    assert!(context
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == SessionModule::lib(generation).module_name()));
    assert!(context
        .lexical_graph()
        .iter()
        .all(|node| node.owner.module != authored.product().owner().module));
    assert!(context
        .recovery_products()
        .iter()
        .any(|product| product.owner() == authored.product().owner()));
    assert!(Arc::ptr_eq(
        compiled_against.exact_declaration_context().unwrap(),
        resident
            .state
            .compile_view_in(public)
            .unwrap()
            .exact_declaration_context()
            .unwrap(),
    ));
    let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    let joined = graph.node(generation).unwrap().unwrap();
    assert_eq!(joined.kind, recovery::RecoveryNodeKind::Join);
    assert_eq!(joined.implementation_refs, vec![original]);
    assert_eq!(
        graph.public_surfaces().next().unwrap().declaration_root,
        Some(generation)
    );
    assert!(!graph
        .public_surfaces()
        .next()
        .unwrap()
        .bindings
        .keys()
        .any(|name| name == "answer"));
    assert!(
        matches!(resident.state.lib().log.turn(generation), Some(turn) if turn.sources.is_empty())
    );
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::super::render::render_module(
            &resident.state.lib().log,
            generation,
            &ModuleEnv::standalone_default(),
        )
    }))
    .is_err());
    let stored = proof.materialize(root.path()).unwrap();
    assert_eq!(
        tidepool_toolchain::recovery_artifacts::verify_materialized_join(root.path(), &stored.join)
            .unwrap()
            .interface_bytes,
        proof.interface_bytes()
    );
    assert_eq!(
        recovery.state().revision,
        resident
            .state
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .store_revision
    );
    assert_eq!(
        resident
            .state
            .public_visibility_snapshot_in(public)
            .unwrap(),
        published
    );
    resident.retire_scope(private);
    assert!(resident.state.bindings().get(other_id).is_some());
    assert_eq!(resident.state.lib().scope_tip(public), generation);
    let retained = resident.state.compile_view_in(public).unwrap();
    assert!(retained.is_current_for(&compiled_against));
    assert!(Arc::ptr_eq(
        retained.exact_declaration_context().unwrap(),
        &context
    ));
}

#[test]
fn paired_rich_fixed_suffix_rebases_nonempty_base_and_final_value_winners() {
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib =
        SessionLib::open(SessionId(996), root.path(), ModuleEnv::standalone_default()).unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/rich-fixed").unwrap(),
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
    bootstrap_world_for(&mut resident, &recipe, &public_source);
    let base_admission = begin_execution(&mut resident, &public_source, &owner);
    let base_original = execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &base_admission,
        include_str!("fixtures/paired-rich-base.hs"),
    );
    let base_intent = resident.freeze_private_execution(&base_admission).unwrap();
    let base = certify_declarations(&mut resident, &public_source, owner.clone(), base_intent);
    assert_rich_instances(
        base.accepted_join_for_test().instances(),
        base_original,
        None,
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));

    let a = begin_execution(&mut resident, &public_source, &owner);
    let b = begin_execution(&mut resident, &public_source, &owner);
    assert_ne!(a.admitted_public().unwrap().declaration_tip, Generation(0));
    let (a_first, mut a_writes, _) = execute_fixture_cell_for(
        &mut resident,
        &public_source,
        &recipe,
        &a,
        include_str!("fixtures/paired-rich-A1.hs"),
    );
    let (a_second, second_writes, _) = execute_fixture_cell_for(
        &mut resident,
        &public_source,
        &recipe,
        &a,
        include_str!("fixtures/paired-rich-A2.hs"),
    );
    a_writes.extend(second_writes);
    // Actual checked Value ownership replaces retractValue's declaration head.
    // baseValue remains a declaration, so B's later declaration wins on rebase.
    execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &a,
        "let retractValue = (401 :: Int)",
    );
    let value_id = binding_id(&resident, a.private_scope(), "retractValue");
    let intent = resident.freeze_private_execution(&a).unwrap();
    let expected_writes = a_writes
        .iter()
        .map(|generation| (*generation, 0))
        .collect::<Vec<_>>();
    assert_original_writes(&intent, resident.state.lib(), &expected_writes);
    let high_water = resident.state.lib().log.generation();
    let repeated = resident.freeze_private_execution(&a).unwrap();
    assert!(Arc::ptr_eq(&intent, &repeated));
    assert_eq!(resident.state.lib().log.generation(), high_water);
    assert_eq!(intent.native_write_ids(), [value_id]);
    let old_a = certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let original_attempt = old_a.reserved_generation();
    let old_a = old_a.stage().unwrap();

    let b_original = execute_cell(
        &mut resident,
        &public_source,
        &recipe,
        &b,
        include_str!("fixtures/paired-rich-B.hs"),
    );
    let b_intent = resident.freeze_private_execution(&b).unwrap();
    let b_publication =
        certify_declarations(&mut resident, &public_source, owner.clone(), b_intent);
    let b_generation = b_publication.reserved_generation();
    assert!(b_generation > original_attempt);
    assert!(matches!(
        resident
            .attempt_public_manifest(b_publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let decision = PublicationDecision::new();
    assert!(matches!(
        resident.attempt_public_manifest(old_a, &decision).unwrap(),
        crate::session::PublicationAttempt::Rebase(_)
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    let cancelled =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let cancelled_generation = cancelled.reserved_generation();
    assert!(cancelled_generation > b_generation);
    assert!(Arc::ptr_eq(cancelled.intent(), &intent));
    let cancellation = PublicationDecision::new();
    cancellation.request_cancellation();
    assert!(matches!(
        resident
            .attempt_public_manifest(cancelled.stage().unwrap(), &cancellation)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Cancelled
    ));
    assert_eq!(resident.state.lib().scope_tip(public), b_generation);
    let refused =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let refused_generation = refused.reserved_generation();
    assert!(refused_generation > cancelled_generation);
    assert!(Arc::ptr_eq(refused.intent(), &intent));
    let refused = refused.stage().unwrap();
    let before_refusal = recovery.state();
    recovery
        .store
        .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
    assert!(matches!(
        resident
            .attempt_public_manifest(refused, &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Refused { .. }
    ));
    assert_eq!(recovery.state(), before_refusal);
    assert_eq!(resident.state.lib().scope_tip(public), b_generation);
    assert_eq!(
        resident
            .state
            .public_visibility_snapshot_in(a.private_scope()),
        Some(intent.private_snapshot().clone())
    );
    // A new attempt may refill its allocation range. Its ticket must pin
    // the post-reservation scalar revisions without changing causal facts.
    let old_ceiling = resident.state.lib().durable_allocation_ceiling().unwrap();
    let remaining = usize::try_from(old_ceiling.0 - resident.state.lib().generation().0).unwrap();
    resident
        .state
        .lib_mut()
        .reserve_declaration_generations_durable(remaining)
        .unwrap();
    let publication =
        certify_declarations(&mut resident, &public_source, owner.clone(), intent.clone());
    let reserved = publication.reserved_generation();
    assert!(reserved > old_ceiling);
    assert!(reserved > refused_generation);
    assert!(Arc::ptr_eq(publication.intent(), &intent));
    let proof = publication.accepted_join_for_test().clone();
    assert_rich_instances(proof.instances(), base_original, Some(a_second));
    assert!(proof.family_closure().len() >= 2);
    for (name, original) in [
        ("firstPrivate", a_first),
        ("privateWinner", a_second),
        ("fromLaterPublic", b_original),
        ("baseValue", b_original),
    ] {
        let export = proof
            .exports()
            .iter()
            .find(|export| export.head.occurrence == name)
            .unwrap();
        assert_eq!(
            export.head.module,
            SessionModule::lib(original).module_name()
        );
    }
    assert!(!proof
        .exports()
        .iter()
        .any(|export| export.head.occurrence == "retractValue"));
    let record = proof
        .exports()
        .iter()
        .find(|export| export.head.occurrence == "PublicRecord")
        .unwrap();
    assert_eq!(
        record.head.module,
        SessionModule::lib(base_original).module_name()
    );
    assert!(record
        .children
        .iter()
        .any(|child| child.occurrence == "publicField"
            && child.record_parent.as_deref() == Some("PublicRecord")));
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &decision)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(resident.state.lib().scope_tip(public), reserved);
    assert!(resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings
        .iter()
        .any(|(name, id)| name == "retractValue" && *id == value_id));
    let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    let node = graph.node(reserved).unwrap().unwrap();
    assert!(node
        .implementation_refs
        .iter()
        .all(|reference| *reference < reserved));
    assert!(node.implementation_refs.contains(&b_generation));
    assert_eq!(
        node.instances,
        crate::session::paired_publication::recovery_instances(
            proof.instances(),
            proof.family_closure(),
        )
    );
    assert_original_writes(&intent, resident.state.lib(), &expected_writes);
    assert_eq!(intent.native_write_ids(), [value_id]);
    let cold = recovery::load_domain_graph(
        Arc::new(crate::session::RunRecoveryStore::open(recovery.store.path()).unwrap()),
        crate::session::RecoveryDomainId::Root,
    )
    .unwrap();
    let cold_node = cold.node(reserved).unwrap().unwrap();
    assert_eq!(*cold_node, *node);
    assert!(cold.node(original_attempt).unwrap().is_none());
    assert!(cold.node(cancelled_generation).unwrap().is_none());
    assert!(cold.node(refused_generation).unwrap().is_none());
    let cold_surface = cold.surface(&owner).unwrap().unwrap();
    assert_eq!(cold_surface.declaration_root, Some(reserved));
    assert_eq!(
        cold_surface.bindings["retractValue"].variable,
        value_id.raw()
    );
    cold.context(&cold_node.context_root).unwrap();
    assert_eq!(
        resident.state.lib().import_line_in(public).unwrap(),
        format!("import {}", SessionModule::lib(reserved).module_name())
    );
    resident.retire_scope(a.private_scope());
    assert!(resident.state.bindings().get(value_id).is_some());

    let unsupported = begin_execution(&mut resident, &public_source, &owner);
    let (_, _, completed_prefix) = execute_fixture_cell_for(
        &mut resident,
        &public_source,
        &recipe,
        &unsupported,
        "let refusalProbe = (402 :: Int)",
    );
    let probe_id = binding_id(&resident, unsupported.private_scope(), "refusalProbe");
    let before_public = resident.public_visibility_snapshot_in(public).unwrap();
    let before_prefix = completed_prefix.snapshot();
    let original = public_source.original_source().clone();
    source_action_with_original(&mut resident, original, |resident, report| {
        resident.state.retract_many_in(
            unsupported.private_scope(),
            &["retractValue".into(), "baseValue".into()],
            report,
        )
    })
    .unwrap();
    let before_refused_freeze = tidepool_extract_cmd::extract_spawn_count();
    assert!(matches!(
        resident.freeze_private_execution(&unsupported),
        Err(SessionError::WorldCellPublicationBaseStale)
    ));
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        before_refused_freeze
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        before_public
    );
    assert!(Arc::ptr_eq(&before_prefix, &completed_prefix.snapshot()));
    assert_eq!(
        binding_id(&resident, unsupported.private_scope(), "refusalProbe"),
        probe_id
    );
    assert!(resident.captured.snapshot().is_empty());
}

#[test]
fn paired_reused_projection_keeps_nominal_owner_and_atomic_arbitration() {
    tidepool_testing::eval_harness::require_extract();
    for durable in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let mut lib = SessionLib::open(
            SessionId(9831),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        let owner =
            RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/reuse").unwrap(), 1)
                .unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut resident =
            ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
        let source = resident.mint_notebook_scope_with_lease(None).unwrap();
        let public = source.scope();
        if durable {
            assert!(matches!(
                resident
                    .initialize_durable_public_scope(owner.clone(), public)
                    .unwrap(),
                PublicManifestCommit::Durable
            ));
        }
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: public,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_public_world_for(&mut resident, &recipe, &source, durable.then_some(&owner));
        let execution = Arc::new(
            source_action_with_original(
                &mut resident,
                source.original_source().clone(),
                |resident, _| {
                    if durable {
                        resident.begin_durable_private_execution(&owner, public)
                    } else {
                        resident.begin_ephemeral_private_execution(public)
                    }
                },
            )
            .unwrap(),
        );
        let original = execute_cell(
            &mut resident,
            &source,
            &recipe,
            &execution,
            "answer :: Int\nanswer = 42",
        );
        let projection = resident
            .state
            .lib()
            .log
            .projection_at(original)
            .unwrap()
            .clone();
        let intent = resident.freeze_private_execution(&execution).unwrap();
        let restage = |resident: &mut PublicationSession| {
            source_action_with_original(
                resident,
                source.original_source().clone(),
                |resident, report| {
                    let publication = if durable {
                        resident.restage_execution_publication(owner.clone(), intent.clone())
                    } else {
                        resident.restage_ephemeral_execution_publication(intent.clone())
                    }
                    .unwrap();
                    let ExecutionPublication::Declarations(base) = publication else {
                        panic!("authored publication");
                    };
                    match base.certify(report).unwrap() {
                        CertifiedDeclarationPublication::Accepted(publication) => publication,
                        CertifiedDeclarationPublication::Rejected(_) => {
                            panic!("completed authored projection rejected")
                        }
                    }
                },
            )
        };
        let publication = restage(&mut resident);
        assert!(Arc::ptr_eq(reused_projection(&publication), &projection));
        assert_eq!(
            publication.accepted_join_for_test().reserved().module,
            projection.module_name()
        );
        let cancelled = PublicationDecision::new();
        cancelled.request_cancellation();
        assert!(matches!(
            resident
                .attempt_public_manifest(publication.stage().unwrap(), &cancelled)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Cancelled
        ));
        assert_eq!(resident.state.lib().scope_tip(public), Generation(0));
        if durable {
            let before = recovery.state();
            recovery
                .store
                .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
            let publication = restage(&mut resident);
            let decision = PublicationDecision::new();
            assert!(matches!(
                resident
                    .attempt_public_manifest(publication.stage().unwrap(), &decision)
                    .map(crate::session::settled_manifest_attempt)
                    .unwrap(),
                PublicManifestCommit::Refused { .. }
            ));
            assert_eq!(decision.phase(), PublicationPhase::Terminated);
            assert_eq!(resident.state.lib().scope_tip(public), Generation(0));
            assert_eq!(recovery.state(), before);
        }
        let publication = restage(&mut resident);
        assert_allocation_preserves_publication_semantics(&publication, resident.state.lib_mut());
        drop(publication);
        let decision = PublicationDecision::new();
        let publication = restage(&mut resident);
        assert!(Arc::ptr_eq(reused_projection(&publication), &projection));
        let published_generation = publication.reserved_generation();
        let commit = resident
            .attempt_public_manifest(publication.stage().unwrap(), &decision)
            .map(crate::session::settled_manifest_attempt)
            .unwrap();
        assert!(matches!(
            (durable, commit),
            (true, PublicManifestCommit::Durable) | (false, PublicManifestCommit::Ephemeral)
        ));
        assert_eq!(decision.phase(), PublicationPhase::Published);
        assert_eq!(resident.state.lib().scope_tip(public), published_generation);
        assert!(Arc::ptr_eq(
            &resident
                .state
                .lib()
                .current_exact_context_in(public)
                .unwrap(),
            projection.composition().context()
        ));
        assert_eq!(
            resident.state.lib().import_line_in(public).unwrap(),
            format!("import {}", projection.module_name())
        );
        assert!(Arc::ptr_eq(
            resident
                .state
                .lib()
                .current_declaration_projection_in(public)
                .unwrap()
                .receipt(),
            projection.receipt()
        ));
        resident.retire_scope(execution.private_scope());
        assert_eq!(
            resident.state.lib().import_line_in(public).unwrap(),
            format!("import {}", projection.module_name())
        );
        if durable {
            let retained = recovery
                .store
                .read_public_owner(
                    crate::session::recovery_store::RecoveryDomainId::Root,
                    &owner,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                retained.epoch,
                resident
                    .public_visibility_snapshot_in(public)
                    .unwrap()
                    .epoch
            );
            let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
            let summary = graph.node(published_generation).unwrap().unwrap();
            assert_eq!(summary.kind, recovery::RecoveryNodeKind::Join);
            assert_eq!(summary.parent, None);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum DetachedContinuation {
    WarmReused,
    ColdReused,
    ColdForcedJoin,
}

fn observe_detached_context(
    case: DetachedContinuation,
    phase: &str,
    context: &ExactDeclarationContext,
    owner: &tidepool_toolchain::declaration_join::ExactModuleIdentity,
) {
    let role = context.compiler_roles().get(owner).unwrap();
    eprintln!(
        "detached continuation {case:?} {phase}: owner={owner:?} interface={:?} original={:?} semantics={:?}",
        role.interface(),
        role.original(),
        context.semantic_sha256(),
    );
    if let Some(root) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        use std::io::Write;
        let path = std::path::PathBuf::from(root).join(format!("detached-{case:?}-{phase}.txt"));
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, "{:#?}", context.snapshot()).unwrap();
        eprintln!("detached context retained={}", path.display());
    }
}

fn detached_projection_continuation(case: DetachedContinuation) {
    tidepool_testing::eval_harness::require_extract();
    let (root, _root_guard) = match std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        Some(parent) => {
            let root = tempfile::Builder::new()
                .prefix("detached-continuation-")
                .tempdir_in(parent)
                .unwrap()
                .keep();
            eprintln!(
                "detached continuation {case:?} store retained={}",
                root.display()
            );
            (root, None)
        }
        None => {
            let root = tempfile::tempdir().unwrap();
            (root.path().to_path_buf(), Some(root))
        }
    };
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(&root);
    let open = |id| {
        SessionLib::open(
            SessionId(id),
            &root.join("compiler"),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone())
    };
    let mut lib = open(9833);
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/reopened-reuse").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_public_world_for(&mut resident, &recipe, &source, Some(&owner));
    let execution = begin_execution(&mut resident, &source, &owner);
    let first_answer = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "answer :: Int\nanswer = 1",
    );
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &execution,
        "answer :: Int\nanswer = 42",
    );
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let private_context = resident
        .state
        .lib()
        .current_exact_context_in(execution.private_scope())
        .unwrap();
    let publication = match case {
        DetachedContinuation::WarmReused | DetachedContinuation::ColdReused => {
            let publication =
                certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
            reused_projection(&publication);
            publication
        }
        DetachedContinuation::ColdForcedJoin => {
            let publication = force_join(&mut resident, &source, owner.clone(), intent.clone());
            assert!(!projection_is_reused(&publication));
            publication
        }
    };
    let answer = &publication
        .accepted_join_for_test()
        .exports()
        .iter()
        .find(|export| export.head.occurrence == "answer")
        .unwrap()
        .head;
    let answer_owner = tidepool_toolchain::declaration_join::ExactModuleIdentity {
        unit: answer.unit.clone(),
        module: answer.module.clone(),
    };
    let first_projection = resident
        .state
        .lib()
        .log
        .projection_at(first_answer)
        .unwrap();
    assert_eq!(
        intent.check_projection_originals(first_projection),
        Err(ProjectionRecompileReason::OriginalImplementationMissing {
            owner: answer_owner.clone(),
        }),
        "the earlier projection cannot publish a later definition of answer",
    );
    let module = publication
        .accepted_join_for_test()
        .reserved()
        .module
        .clone();
    let published_generation = publication.reserved_generation();
    let staged = publication.stage().unwrap();
    let crate::session::StagedPublication::Declarations { declaration, .. } = &staged.0 else {
        panic!("declaration publication")
    };
    let projection_context = declaration.joined.evidence.composition().context().clone();
    observe_detached_context(case, "private", &private_context, &answer_owner);
    observe_detached_context(case, "projection", &projection_context, &answer_owner);
    eprintln!(
        "detached continuation {case:?}: private_matches_projection={}",
        private_context.same_recorded_facts(&projection_context),
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(staged, &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident
        .state
        .validate_durable_public_admission(&owner, public)
        .unwrap();
    let committed_context = resident
        .state
        .lib()
        .current_exact_context_in(public)
        .unwrap();
    observe_detached_context(case, "committed", &committed_context, &answer_owner);
    let committed_matches = projection_context.same_recorded_facts(&committed_context);
    eprintln!("detached continuation {case:?}: projection_matches_committed={committed_matches}");
    assert!(
        committed_matches,
        "durable installation must preserve the issued projection facts"
    );
    if matches!(case, DetachedContinuation::WarmReused) {
        assert_detached_continuation(&mut resident, &source, &recipe, owner);
        return;
    }
    let retained = recovery.state();
    drop(resident);
    drop(execution);
    drop(intent);
    drop(source);
    let reopened_recovery =
        crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
    assert_eq!(reopened_recovery.state(), retained);
    let mut lib = open(9834);
    tidepool_testing::with_settlement(|settlement| {
        reopened_recovery.attach_root(&mut lib, settlement)
    })
    .unwrap();
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    let public = persistent.recover_public_scope(&owner).unwrap();
    assert_eq!(persistent.lib().scope_tip(public), published_generation);
    assert_eq!(
        persistent.lib().import_line_in(public).unwrap(),
        format!("import {module}")
    );
    let exports = persistent
        .lib()
        .log
        .certified_exports_at(published_generation)
        .unwrap();
    assert_eq!(
        exports
            .iter()
            .filter(|export| export.head.occurrence == "answer")
            .count(),
        1
    );
    let hydrated_context = persistent.lib().current_exact_context_in(public).unwrap();
    observe_detached_context(case, "hydrated", &hydrated_context, &answer_owner);
    let hydrated_matches = committed_context.same_recorded_facts(&hydrated_context);
    eprintln!("detached continuation {case:?}: committed_matches_hydrated={hydrated_matches}");
    assert!(
        hydrated_matches,
        "hydration must preserve roles, offers, native closures and input decisions"
    );
    let source = persistent
        .adopt_initial_notebook_scope_with_source(public, None)
        .unwrap();
    let mut reopened =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    reopened
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_public_world_for(&mut reopened, &recipe, &source, Some(&owner));
    assert_detached_continuation(&mut reopened, &source, &recipe, owner);
}

fn assert_detached_continuation(
    resident: &mut PublicationSession,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    owner: RecoveryPublicOwner,
) {
    let public = source.scope();
    let continuation = begin_execution(resident, source, &owner);
    execute_cell(
        resident,
        source,
        recipe,
        &continuation,
        "next :: Int\nnext = answer + 1",
    );
    let continuation = resident.freeze_private_execution(&continuation).unwrap();
    let publication = certify_declarations(resident, source, owner.clone(), continuation);
    reused_projection(&publication);
    let continuation_generation = publication.reserved_generation();
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(
        resident.state.lib().scope_tip(public),
        continuation_generation
    );
    let probe = begin_execution(resident, source, &owner);
    execute_cell(
        resident,
        source,
        recipe,
        &probe,
        "if next == (43 :: Int) then pure () else error \"recovered declaration returned the wrong value\"",
    );
    let probe_scope = probe.private_scope();
    drop(probe);
    resident.retire_scope(probe_scope);
}

#[test]
fn paired_reused_projection_restores_detached_summary_under_original_interface() {
    detached_projection_continuation(DetachedContinuation::ColdReused);
}

#[test]
fn paired_reused_projection_continues_warm_with_exact_native_value() {
    detached_projection_continuation(DetachedContinuation::WarmReused);
}

#[test]
fn paired_forced_join_restores_detached_summary_with_exact_native_value() {
    detached_projection_continuation(DetachedContinuation::ColdForcedJoin);
}

#[test]
fn paired_authored_parent_inventory_survives_value_only_tip_and_instance_only_suffix() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(985), root.path(), ModuleEnv::standalone_default())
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
        &tidepool_repr::ActorPath::parse("root/authored-inventory").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let baseline = begin_execution(&mut resident, &source, &owner);
    let initial = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &baseline,
        include_str!("fixtures/paired-rich-base.hs"),
    );
    let value_only = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &baseline,
        include_str!("fixtures/paired-public-value-only.hs"),
    );
    assert!(resident
        .state
        .lib()
        .log
        .certified_authored_at(value_only)
        .unwrap()
        .instances()
        .classes
        .is_empty());
    assert_rich_instances(
        resident
            .state
            .lib()
            .log
            .certified_authored_at(initial)
            .unwrap()
            .instances(),
        initial,
        None,
    );
    assert_tip_instance_counts(resident.state.lib(), value_only, 3, 2);
    let baseline_intent = resident.freeze_private_execution(&baseline).unwrap();
    let baseline_publication =
        certify_declarations(&mut resident, &source, owner.clone(), baseline_intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(
                baseline_publication.stage().unwrap(),
                &PublicationDecision::new()
            )
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let a = begin_execution(&mut resident, &source, &owner);
    let b = begin_execution(&mut resident, &source, &owner);
    let private = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &a,
        include_str!("fixtures/paired-instance-only.hs"),
    );
    assert!(resident
        .state
        .lib()
        .log
        .certified_authored_at(private)
        .unwrap()
        .introduced_exports()
        .is_empty());
    let intent = resident.freeze_private_execution(&a).unwrap();
    let accepted_a = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
    assert_rich_instances(
        accepted_a.accepted_join_for_test().instances(),
        initial,
        Some(private),
    );
    assert!(accepted_a
        .accepted_join_for_test()
        .exports()
        .iter()
        .any(|export| export.head.module == SessionModule::lib(initial).module_name()));
    let conflicting = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &b,
        include_str!("fixtures/paired-instance-only.hs"),
    );
    assert_ne!(private, conflicting);
    let b_intent = resident.freeze_private_execution(&b).unwrap();
    let b_publication = certify_declarations(&mut resident, &source, owner.clone(), b_intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(b_publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert!(matches!(
        source_action_with_original(
            &mut resident,
            source.original_source().clone(),
            |resident, report| {
                resident
                    .state
                    .restage_declaration_publication(owner, intent)
                    .unwrap()
                    .certify(report)
            }
        )
        .unwrap(),
        CertifiedDeclarationPublication::Rejected(_)
    ));
}

#[test]
fn paired_ephemeral_completion_order_rebases_without_replaying_native_writes() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let lib = SessionLib::open(
        SessionId(4480),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let a = begin_ephemeral_execution(&mut resident, &source);
    let b = begin_ephemeral_execution(&mut resident, &source);
    let (_, _, a_prefix) =
        execute_fixture_cell_for(&mut resident, &source, &recipe, &a, "let x = (701 :: Int)");
    let a_id = binding_id(&resident, a.private_scope(), "x");
    let (_, _, b_prefix) =
        execute_fixture_cell_for(&mut resident, &source, &recipe, &b, "let x = (702 :: Int)");
    let b_id = binding_id(&resident, b.private_scope(), "x");
    let completed_a = a_prefix.snapshot();
    let completed_b = b_prefix.snapshot();
    let a_intent = resident.freeze_private_execution(&a).unwrap();
    let b_intent = resident.freeze_private_execution(&b).unwrap();
    let before_publication = tidepool_extract_cmd::extract_spawn_count();
    let stale_a = ephemeral_binding_stage(&mut resident, &source, a_intent.clone());
    let b_stage = ephemeral_binding_stage(&mut resident, &source, b_intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(b_stage, &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Ephemeral
    ));
    assert_eq!(binding_id(&resident, public, "x"), b_id);
    let decision = PublicationDecision::new();
    assert!(matches!(
        resident
            .attempt_public_manifest(stale_a, &decision)
            .unwrap(),
        crate::session::PublicationAttempt::Rebase(_)
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    let current_a = ephemeral_binding_stage(&mut resident, &source, a_intent.clone());
    assert!(matches!(
        resident
            .attempt_public_manifest(current_a, &decision)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Ephemeral
    ));
    assert_eq!(decision.phase(), PublicationPhase::Published);
    assert_eq!(binding_id(&resident, public, "x"), a_id);
    assert!(resident.state.bindings().get(b_id).is_some());
    assert!(resident.state.lib().durable_graph.is_none());
    assert!(Arc::ptr_eq(
        &resident.freeze_private_execution(&a).unwrap(),
        &a_intent
    ));
    assert!(Arc::ptr_eq(&a_prefix.snapshot(), &completed_a));
    assert!(Arc::ptr_eq(&b_prefix.snapshot(), &completed_b));
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        before_publication
    );
}

#[test]
fn paired_ephemeral_ticket_keeps_attached_manifest_and_admission_mode() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(
        SessionId(4481),
        root.path().join("source"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(recipe.include.clone());
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let admission = begin_ephemeral_execution(&mut resident, &source);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &admission,
        "let local = (703 :: Int)",
    );
    let id = binding_id(&resident, admission.private_scope(), "local");
    let before_freeze = resident.state.lib().generation();
    let before_freeze_revision = resident.state.lib().log.publication_revision();
    let intent = resident.freeze_private_execution(&admission).unwrap();
    assert_eq!(resident.state.lib().generation(), before_freeze);
    assert_eq!(
        resident.state.lib().log.publication_revision(),
        before_freeze_revision
    );
    let before = recovery.state();
    let cancelled = PublicationDecision::new();
    cancelled.request_cancellation();
    let stage = ephemeral_binding_stage(&mut resident, &source, intent.clone());
    assert_eq!(resident.state.lib().generation(), before_freeze);
    assert_eq!(
        resident.state.lib().log.publication_revision(),
        before_freeze_revision
    );
    assert!(matches!(
        resident
            .attempt_public_manifest(stage, &cancelled)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Cancelled
    ));
    assert!(!resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings
        .iter()
        .any(|(name, _)| name == "local"));

    // Reserve the unrelated identity through its actual World plan. Its checked
    // adoption changes causal facts after the ticket without allocating again.
    let unrelated = begin_ephemeral_execution(&mut resident, &source);
    let planned = plan_fixture_cell_for(
        &mut resident,
        &recipe,
        "unrelated :: Int\nunrelated = 704",
        unrelated.clone(),
    )
    .unwrap();
    let original = source.original_source().clone();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| turn::prepare_cell_program_admitted(owner, planned, report),
        )
        .unwrap();
    let (checked, program) = turn::finish_cell_program_admitted(settled).unwrap();
    assert_eq!(checked.items.len(), 1);
    let prefix = resident.begin_cell_program(program).unwrap().unwrap();
    let stale = ephemeral_binding_stage(&mut resident, &source, intent.clone());
    let generation = resident.state.lib().generation();
    let revision = resident.state.lib().log.publication_revision();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: unrelated.private_scope(),
            ..SessionRunContext::ROOT
        })
        .unwrap();
    source_action_with_original(&mut resident, original, |resident, _| {
        let reservation = resident
            .admit_checked_item(prefix.clone(), checked.checked_item(0).unwrap())
            .unwrap();
        resident.adopt_checked_declaration(reservation).unwrap();
    });
    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 1);
    assert_eq!(resident.state.lib().generation(), generation);
    assert_ne!(resident.state.lib().log.publication_revision(), revision);
    let decision = PublicationDecision::new();
    assert!(matches!(
        resident.attempt_public_manifest(stale, &decision).unwrap(),
        crate::session::PublicationAttempt::Settled(PublicManifestCommit::Ephemeral)
    ));
    assert_eq!(decision.phase(), PublicationPhase::Published);
    assert_eq!(recovery.state(), before);
    assert_eq!(resident.state.lib().generation(), generation);
    assert_eq!(binding_id(&resident, public, "local"), id);
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/ephemeral-mode").unwrap(),
        1,
    )
    .unwrap();
    resident
        .bind_durable_public_scope(owner.clone(), public)
        .unwrap();
    assert!(source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, _| { resident.restage_execution_publication(owner, intent) }
    )
    .is_err());
    assert!(source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, _| { resident.begin_ephemeral_private_execution(public) }
    )
    .is_err());
    assert_eq!(recovery.state(), before);
}

#[test]
fn paired_ephemeral_foreign_runtime_ticket_never_claims() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let make = || {
        let lib = SessionLib::open(
            SessionId(4482),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        let mut resident =
            ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
        let source = resident.mint_notebook_scope_with_lease(None).unwrap();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: source.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_world_for(&mut resident, &recipe, &source);
        (resident, source)
    };
    let (mut first, source) = make();
    let public = source.scope();
    // The actual published World issues an unchanged completed frontier.
    let admission = begin_ephemeral_execution(&mut first, &source);
    let intent = first.freeze_private_execution(&admission).unwrap();
    let ticket = ephemeral_binding_stage(&mut first, &source, intent.clone());
    let (mut second, second_source) = make();
    let second_public = second_source.scope();
    let second_admission = begin_ephemeral_execution(&mut second, &second_source);
    second.freeze_private_execution(&second_admission).unwrap();
    assert_eq!(
        first.public_visibility_snapshot_in(public),
        second.public_visibility_snapshot_in(second_public)
    );
    assert_eq!(
        first.state.lib().log.publication_revision(),
        second.state.lib().log.publication_revision()
    );
    let decision = PublicationDecision::new();
    assert!(matches!(
        second.attempt_public_manifest(ticket, &decision).unwrap(),
        crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    assert!(source_action_with_original(
        &mut second,
        second_source.original_source().clone(),
        |resident, _| { resident.restage_ephemeral_execution_publication(intent) }
    )
    .is_err());
}

#[test]
fn paired_foreign_staged_ticket_never_claims_publication() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut lib = SessionLib::open(SessionId(986), root.path(), ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut first =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let source = first.mint_notebook_scope_with_lease(None).unwrap();
    let public = source.scope();
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/foreign-stage").unwrap(),
        1,
    )
    .unwrap();
    first
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    first
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut first, &recipe, &source);
    let private = begin_execution(&mut first, &source, &owner);
    let intent = first.freeze_private_execution(&private).unwrap();
    let ExecutionPublication::Bindings(base) =
        restage_execution(&mut first, &source, owner.clone(), intent.clone())
    else {
        panic!("actual unchanged World publishes bindings");
    };
    let ticket = base.stage().unwrap();
    let mut second_lib =
        SessionLib::open(SessionId(986), root.path(), ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(recipe.include.clone());
    tidepool_testing::with_settlement(|settlement| {
        recovery.attach(
            &mut second_lib,
            crate::session::recovery_store::RecoveryDomainId::Session(SessionId(986)),
            settlement,
        )
    })
    .unwrap();
    let mut second =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(second_lib));
    let second_source = second.mint_notebook_scope_with_lease(None).unwrap();
    let second_public = second_source.scope();
    second
        .initialize_durable_public_scope(owner.clone(), second_public)
        .unwrap();
    second
        .set_run_context(SessionRunContext {
            lexical_scope: second_public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut second, &recipe, &second_source);
    let second_private = begin_execution(&mut second, &second_source, &owner);
    second.freeze_private_execution(&second_private).unwrap();
    assert_eq!(
        private.admitted_public().unwrap(),
        second_private.admitted_public().unwrap()
    );
    assert_eq!(
        first.public_visibility_snapshot_in(private.private_scope()),
        second.public_visibility_snapshot_in(second_private.private_scope())
    );
    let decision = PublicationDecision::new();
    assert!(matches!(
        second.attempt_public_manifest(ticket, &decision).unwrap(),
        crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
    ));
    assert_eq!(decision.phase(), PublicationPhase::Running);
    let ExecutionPublication::Bindings(base) =
        restage_execution(&mut first, &source, owner, intent)
    else {
        panic!("original unchanged World still owns its binding publication");
    };
    assert!(matches!(
        first
            .attempt_public_manifest(base.stage().unwrap(), &decision)
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
}

#[test]
fn paired_materialized_value_retracts_only_admitted_value_namespace() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(987), root.path(), ModuleEnv::standalone_default())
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
        &tidepool_repr::ActorPath::parse("root/admitted-namespace").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let baseline = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &baseline,
        include_str!("fixtures/paired-late-operator.hs"),
    );
    let baseline_intent = resident.freeze_private_execution(&baseline).unwrap();
    let baseline_publication =
        certify_declarations(&mut resident, &source, owner.clone(), baseline_intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(
                baseline_publication.stage().unwrap(),
                &PublicationDecision::new()
            )
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let a = begin_execution(&mut resident, &source, &owner);
    let withdrawal = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &a,
        "let (%%) = (601 :: Int)",
    );
    let value_id = binding_id(&resident, a.private_scope(), "%%");
    let before_public = resident.public_visibility_snapshot_in(public).unwrap();
    source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, report| {
            resident
                .state
                .retract_many_in(withdrawal.private_scope(), &["%%".into()], report)
        },
    )
    .unwrap();
    assert_unfrozen_operator_withdrawal(resident.state.lib(), withdrawal.private_scope());
    assert!(matches!(
        resident.freeze_private_execution(&withdrawal),
        Err(SessionError::WorldCellPublicationBaseStale)
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        before_public
    );
    assert_eq!(binding_id(&resident, a.private_scope(), "%%"), value_id);

    // Checked values retain their completed World overlay. Publication removes
    // only the matching term head while preserving the same-spelled type head.
    let intent = resident.freeze_private_execution(&a).unwrap();
    assert_original_writes(&intent, resident.state.lib(), &[]);
    let publication = certify_declarations(&mut resident, &source, owner, intent);
    assert!(publication
        .accepted_join_for_test()
        .exports()
        .iter()
        .any(|export| export.head.occurrence == "%%"
            && export.head.namespace == ExportNamespace::Type));
    assert!(!publication
        .accepted_join_for_test()
        .exports()
        .iter()
        .any(|export| export.head.occurrence == "%%"
            && export.head.namespace == ExportNamespace::Value));
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert!(resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings
        .contains(&("%%".into(), value_id)));
}

#[test]
fn paired_binding_only_intent_removes_later_value_head_and_preserves_type_namespace() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(SessionId(984), root.path(), ModuleEnv::standalone_default())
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
        &tidepool_repr::ActorPath::parse("root/binding-late").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);
    let a = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &a,
        "let (%%) = (501 :: Int)",
    );
    let value_id = binding_id(&resident, a.private_scope(), "%%");
    use crate::session::paired_publication::tests::publication_captures;
    let before_initial = publication_captures();
    let intent = resident.freeze_private_execution(&a).unwrap();
    assert_original_writes(&intent, resident.state.lib(), &[]);
    assert!(matches!(
        restage_execution(&mut resident, &source, owner.clone(), intent.clone()),
        ExecutionPublication::Bindings(_)
    ));
    let after_initial = publication_captures();
    let b = begin_execution(&mut resident, &source, &owner);
    let original = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &b,
        include_str!("fixtures/paired-late-operator.hs"),
    );
    let b_intent = resident.freeze_private_execution(&b).unwrap();
    let b_publication = certify_declarations(&mut resident, &source, owner.clone(), b_intent);
    assert!(matches!(
        resident
            .attempt_public_manifest(b_publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    let (bases, tips) = publication_captures();
    let ExecutionPublication::Declarations(base) =
        restage_execution(&mut resident, &source, owner.clone(), intent)
    else {
        panic!("later value head requires a compiler-certified join");
    };
    assert_eq!(
        publication_captures(),
        (bases + 1, tips + 1),
        "a real conflict needs one owned join basis"
    );
    let publication = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |_, report| match base.certify(report).unwrap() {
            CertifiedDeclarationPublication::Accepted(publication) => publication,
            CertifiedDeclarationPublication::Rejected(_) => {
                panic!("exact checked value shadow must certify")
            }
        },
    );
    let proof = publication.accepted_join_for_test().clone();
    assert!(
        proof
            .exports()
            .iter()
            .any(|export| export.head.occurrence == "%%"
                && export.head.namespace == ExportNamespace::Type),
        "certified exports: {:?}",
        proof.exports()
    );
    assert!(!proof
        .exports()
        .iter()
        .any(|export| export.head.occurrence == "%%"
            && export.head.namespace == ExportNamespace::Value));
    assert!(proof
        .exports()
        .iter()
        .any(|export| export.head.occurrence == "laterUnrelated"
            && export.head.module == SessionModule::lib(original).module_name()));
    let published_generation = publication.reserved_generation();
    assert!(matches!(
        resident
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    assert_eq!(resident.state.lib().scope_tip(public), published_generation);
    assert!(resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings
        .contains(&("%%".into(), value_id)));
    resident.retire_scope(a.private_scope());
    assert!(resident.state.bindings().get(value_id).is_some());

    // Binding-only execution above a declaration must inspect its exact
    // winners, but never has to detach the retained declaration graph.
    let c = begin_execution(&mut resident, &source, &owner);
    execute_cell(
        &mut resident,
        &source,
        &recipe,
        &c,
        "let ordinary = (502 :: Int)",
    );
    let before_declared = publication_captures();
    let intent = resident.freeze_private_execution(&c).unwrap();
    let ExecutionPublication::Bindings(base) =
        restage_execution(&mut resident, &source, owner, intent)
    else {
        panic!("unrelated native name must remain binding-only")
    };
    let after_declared = publication_captures();
    assert!(base
        .semantic
        .expected_public
        .bindings
        .contains(&("%%".into(), value_id)));
    let crate::session::PublicPublicationBaseline::Durable(overlay) = &base.target else {
        panic!("expected a durable publication")
    };
    assert_eq!(
        overlay.binding_writes.len(),
        1,
        "one private write above an existing public winner"
    );
    assert_eq!(overlay.binding_writes[0].0, "ordinary");
    assert!(matches!(
        resident
            .attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new())
            .unwrap(),
        crate::session::PublicationAttempt::Settled(PublicManifestCommit::Durable)
    ));
    assert_eq!(resident.state.lib().scope_tip(public), published_generation);
    assert_eq!(
        (after_initial, after_declared),
        (before_initial, before_declared)
    );
}

#[test]
fn paired_rich_projection_reuses_exact_members_and_instance_graph() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(
        SessionId(9835),
        root.path(),
        ModuleEnv::standalone_default(),
    )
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
        &tidepool_repr::ActorPath::parse("root/rich-reuse").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_public_world_for(&mut resident, &recipe, &source, Some(&owner));
    let execution = begin_execution(&mut resident, &source, &owner);
    let original = execute_cell(
        &mut resident,
        &source,
        &recipe,
        &execution,
        include_str!("fixtures/paired-rich-base.hs"),
    );
    let projection = resident
        .state
        .lib()
        .log
        .projection_at(original)
        .unwrap()
        .clone();
    let intent = resident.freeze_private_execution(&execution).unwrap();
    let oracle = force_join(&mut resident, &source, owner.clone(), intent.clone());
    let publication = certify_declarations(&mut resident, &source, owner, intent);
    assert!(Arc::ptr_eq(reused_projection(&publication), &projection));
    assert_eq!(
        canonical_join_exports(&publication),
        canonical_join_exports(&oracle)
    );
    assert_eq!(
        publication.accepted_join_for_test().instances(),
        oracle.accepted_join_for_test().instances()
    );
    assert_eq!(
        publication.accepted_join_for_test().family_closure(),
        oracle.accepted_join_for_test().family_closure()
    );
    assert_rich_instances(
        publication.accepted_join_for_test().instances(),
        original,
        None,
    );
    let record = publication
        .accepted_join_for_test()
        .exports()
        .iter()
        .find(|export| export.head.occurrence == "PublicRecord")
        .unwrap();
    assert!(record
        .children
        .iter()
        .any(|child| child.occurrence == "publicField"
            && child.record_parent.as_deref() == Some("PublicRecord")));
    let class = publication
        .accepted_join_for_test()
        .exports()
        .iter()
        .find(|export| export.head.occurrence == "PublicClass")
        .unwrap();
    assert!(class
        .children
        .iter()
        .any(|child| child.occurrence == "publicClass"));
    assert!(class
        .children
        .iter()
        .any(|child| child.occurrence == "PublicFamily"));
    let published_generation = publication.reserved_generation();
    assert!(matches!(
        resident
            .state
            .attempt_public_manifest(publication.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident.retire_scope(execution.private_scope());
    assert_eq!(
        resident.state.lib().import_line_in(public).unwrap(),
        format!("import {}", projection.module_name())
    );
    let graph = crate::session::recovery_test_fixture::graph(resident.state.lib());
    let summary = graph.node(published_generation).unwrap().unwrap();
    assert_eq!(
        summary.instances.classes.len(),
        projection.receipt().instances().classes.len()
    );
    assert_eq!(
        summary.instances.selected_family_axioms.len(),
        projection.receipt().instances().families.len()
    );
    assert_eq!(
        resident
            .state
            .lib()
            .current_declaration_projection_in(public)
            .unwrap()
            .module_name(),
        projection.module_name()
    );
    assert_eq!(summary.parent, None);
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 8, ..proptest::test_runner::Config::default() })]
    #[test]
    fn paired_projection_history_matches_forced_ghc_join(writes in proptest::collection::vec((0u8..3, -20i16..20), 1..5), contended in proptest::bool::ANY) {
        tidepool_testing::eval_harness::require_extract();
        let root = tempfile::tempdir().unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let recipe = InputRecipe::capture(effects.preamble().to_owned(), effects.row().to_owned(), effects.include_paths().to_vec());
        let mut lib = SessionLib::open(SessionId(9832), root.path(), ModuleEnv::standalone_default()).unwrap()
            .with_validation_include(recipe.include.clone());
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement)).unwrap();
        let mut resident = ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
        let source = resident.mint_notebook_scope_with_lease(None).unwrap();
        let public = source.scope();
        let owner = RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/generated-attempts").unwrap(), 1).unwrap();
        resident.initialize_durable_public_scope(owner.clone(), public).unwrap();
        resident.set_run_context(SessionRunContext { lexical_scope: public, ..SessionRunContext::ROOT }).unwrap();
        bootstrap_public_world_for(&mut resident, &recipe, &source, Some(&owner));
        let execution = begin_execution(&mut resident, &source, &owner);
        let mut winners = BTreeMap::new();
        let mut insertion_order = Vec::new();
        let mut private_generations = Vec::new();
        for (name, value) in writes {
            let occurrence = format!("answer{name}");
            let generation = execute_cell(&mut resident, &source, &recipe, &execution, &format!("{occurrence} :: Int\n{occurrence} = {value}"));
            winners.insert(occurrence, generation);
            insertion_order.push(generation);
            private_generations.push(generation);
        }
        let intent = resident.freeze_private_execution(&execution).unwrap();
        let private = resident.state.public_visibility_snapshot_in(execution.private_scope()).unwrap();
        let old = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
        let old_generation = old.reserved_generation();
        let old = old.stage().unwrap();
        let mut current_public_generation = None;
        if contended {
            let concurrent = begin_execution(&mut resident, &source, &owner);
            let original = execute_cell(&mut resident, &source, &recipe, &concurrent, "concurrent :: Int\nconcurrent = 7");
            insertion_order.push(original);
            let concurrent_intent = resident.freeze_private_execution(&concurrent).unwrap();
            let concurrent_publication = certify_declarations(&mut resident, &source, owner.clone(), concurrent_intent);
            proptest::prop_assert!(projection_is_reused(&concurrent_publication), "concurrent winner itself is unchanged");
            let generation = concurrent_publication.reserved_generation();
            proptest::prop_assert!(matches!(resident.attempt_public_manifest(concurrent_publication.stage().unwrap(), &PublicationDecision::new()).map(crate::session::settled_manifest_attempt).unwrap(), PublicManifestCommit::Durable));
            insertion_order.push(generation);
            current_public_generation = Some(generation);
        }
        let old_decision = PublicationDecision::new();
        if !contended { old_decision.request_cancellation(); }
        let old_outcome = resident.attempt_public_manifest(old, &old_decision).unwrap();
        proptest::prop_assert!(matches!(old_outcome, crate::session::PublicationAttempt::Rebase(_)) && contended || matches!(old_outcome, crate::session::PublicationAttempt::Settled(PublicManifestCommit::Cancelled)) && !contended);
        let cancelled = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
        let cancelled_generation = cancelled.reserved_generation();
        proptest::prop_assert!(Arc::ptr_eq(cancelled.intent(), &intent));
        let cancellation = PublicationDecision::new(); cancellation.request_cancellation();
        proptest::prop_assert!(matches!(resident.attempt_public_manifest(cancelled.stage().unwrap(), &cancellation).map(crate::session::settled_manifest_attempt).unwrap(), PublicManifestCommit::Cancelled));
        let refused = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
        let refused_generation = refused.reserved_generation();
        let refused = refused.stage().unwrap();
        let before_refusal = recovery.state();
        recovery.store.inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        proptest::prop_assert!(matches!(resident.attempt_public_manifest(refused, &PublicationDecision::new()).map(crate::session::settled_manifest_attempt).unwrap(), PublicManifestCommit::Refused { .. }), "known pre-COMMIT refusal");
        proptest::prop_assert_eq!(recovery.state(), before_refusal);
        proptest::prop_assert_eq!(resident.state.public_visibility_snapshot_in(execution.private_scope()).unwrap(), private);
        let oracle = force_join(&mut resident, &source, owner.clone(), intent.clone());
        let reused = certify_declarations(&mut resident, &source, owner.clone(), intent.clone());
        let generation = reused.reserved_generation();
        proptest::prop_assert!(generation > refused_generation && refused_generation > cancelled_generation && cancelled_generation > old_generation);
        proptest::prop_assert!(Arc::ptr_eq(reused.intent(), &intent));
        proptest::prop_assert_eq!(projection_is_reused(&reused), !contended, "full changed public snapshot must force a new join");
        proptest::prop_assert_eq!(canonical_join_exports(&reused), canonical_join_exports(&oracle));
        proptest::prop_assert_eq!(reused.accepted_join_for_test().instances(), oracle.accepted_join_for_test().instances());
        proptest::prop_assert_eq!(reused.accepted_join_for_test().family_closure(), oracle.accepted_join_for_test().family_closure());
        for (name, generation) in winners {
            let export = reused.accepted_join_for_test().exports().iter().find(|export| export.head.occurrence == name).unwrap();
            proptest::prop_assert_eq!(&export.head.module, &SessionModule::lib(generation).module_name());
        }
        proptest::prop_assert!(matches!(resident.attempt_public_manifest(reused.stage().unwrap(), &PublicationDecision::new()).map(crate::session::settled_manifest_attempt).unwrap(), PublicManifestCommit::Durable));
        insertion_order.push(generation);
        let cold = recovery::load_domain_graph(Arc::new(crate::session::RunRecoveryStore::open(recovery.store.path()).unwrap()), crate::session::RecoveryDomainId::Root).unwrap();
        let node = cold.node(generation).unwrap().unwrap();
        let expected_refs = private_generations.into_iter().chain(current_public_generation).collect::<Vec<_>>();
        proptest::prop_assert_eq!(&node.implementation_refs, &expected_refs);
        // The independent model records when facts became durable. It does
        // not duplicate the writer's numeric generation predicate.
        for dependency in &node.implementation_refs {
            proptest::prop_assert!(insertion_order.iter().position(|id| id == dependency).unwrap() < insertion_order.iter().position(|id| *id == generation).unwrap());
        }
        proptest::prop_assert!(cold.node(old_generation).unwrap().is_none());
        proptest::prop_assert!(cold.node(cancelled_generation).unwrap().is_none());
        proptest::prop_assert!(cold.node(refused_generation).unwrap().is_none());
        proptest::prop_assert_eq!(cold.surface(&owner).unwrap().unwrap().declaration_root, Some(generation));
        cold.context(&node.context_root).unwrap();
    }
}

#[test]
fn expressions_allocate_no_bindings_across_publication_and_recovery() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let mut lib = SessionLib::open(
        SessionId(4490),
        root.path(),
        ModuleEnv::standalone_default(),
    )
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
        &tidepool_repr::ActorPath::parse("root/expressions").unwrap(),
        1,
    )
    .unwrap();
    resident
        .initialize_durable_public_scope(owner.clone(), public)
        .unwrap();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(&mut resident, &recipe, &source);

    for (cell, expected, expected_writes) in [
        ("(41 :: Int)", vec![], vec![]),
        ("pure (42 :: Int)", vec![], vec![]),
        ("error \"must remain lazy\" :: Int", vec![], vec![]),
        (
            "observation0 <- pure (43 :: Int)\n(observation0 + 1 :: Int)",
            vec!["observation0"],
            vec!["observation0"],
        ),
        ("(observation0 + 1 :: Int)", vec!["observation0"], vec![]),
        (
            "if observation0 + 1 == (44 :: Int) then pure () else error \"prior binding changed\"",
            vec!["observation0"],
            vec![],
        ),
        (
            "reused <- pure (observation0 + 2 :: Int)\npure reused",
            vec!["observation0", "reused"],
            vec!["reused"],
        ),
    ] {
        let before_residency = resident.state.residency();
        let decision = PublicationDecision::new();
        let mut cleanup = source_action_with_original(
            &mut resident,
            source.original_source().clone(),
            |resident, _| {
                resident.begin_notebook_private_execution(public, Some(&owner), decision.clone())
            },
        )
        .unwrap();
        let execution = cleanup.admission().clone();
        let (_, _, prefix) =
            execute_fixture_cell_for(&mut resident, &source, &recipe, &execution, cell);
        let private = execution.private_scope();
        let private_lease = Arc::downgrade(&execution.retained_lexical_scope());
        let actual_names = execution
            .completed_values
            .lock()
            .values()
            .map(|value| value.name().to_owned())
            .collect::<Vec<_>>();
        assert!(
            actual_names
                .iter()
                .all(|name| expected.contains(&name.as_str())),
            "expressions cannot install private captures"
        );
        let completed_residency = resident.state.residency();
        let private_ids = resident
            .public_visibility_snapshot_in(private)
            .unwrap()
            .bindings;
        let intent = resident.freeze_private_execution(&execution).unwrap();
        let writes = intent
            .native_write_ids()
            .iter()
            .map(|id| resident.state.bindings().get(*id).unwrap().name.0.as_str())
            .collect::<Vec<_>>();
        assert_eq!(writes, expected_writes);
        let ExecutionPublication::Bindings(base) =
            restage_execution(&mut resident, &source, owner.clone(), intent.clone())
        else {
            panic!("binding-only execution");
        };
        assert!(matches!(
            resident
                .attempt_public_manifest(base.stage().unwrap(), &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        let public_names = resident
            .public_visibility_snapshot_in(public)
            .unwrap()
            .bindings
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        assert_eq!(public_names, expected);
        let world_names = resident.state.lib().tips[&public]
            .inspection_world
            .live()
            .unwrap()
            .world
            .restoration()
            .binding_names()
            .map(|name| name.occurrence)
            .collect::<Vec<_>>();
        assert_eq!(world_names, expected);
        let cold = recovery::load_domain_graph(
            Arc::new(crate::session::RunRecoveryStore::open(recovery.store.path()).unwrap()),
            crate::session::RecoveryDomainId::Root,
        )
        .unwrap();
        let cold_surface = cold.surface(&owner).unwrap().unwrap();
        assert_eq!(
            cold_surface
                .bindings
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            expected
        );
        drop(prefix);
        drop(intent);
        assert_eq!(
            resident
                .close_notebook_private_execution(&mut cleanup)
                .unwrap(),
            crate::session::PrivateExecutionCleanupProgress::Ready
        );
        drop(execution);
        drop(cleanup);
        // A normal owner entry drains dropped scope leases; no explicit
        // retirement can hide a retained capture lease in this history.
        drop(resident.retain_lexical_scope(public).unwrap());
        assert!(
            private_lease.upgrade().is_none(),
            "terminal cleanup retained the private scope lease"
        );
        eprintln!("expression residency: before={before_residency:?}; completed={completed_residency:?}; cleaned={:?}", resident.state.residency());
        assert!(resident.compile_view_in(private).is_none());
        for (name, id) in private_ids {
            if !expected.contains(&name.as_str()) {
                assert!(
                    resident.state.bindings().get(id).is_none(),
                    "private capture remained rooted: {name}"
                );
            }
        }
    }
}

#[test]
fn public_scoped_declarations_reuse_selected_originals_without_lexical_names() {
    use crate::session::recovery_test_fixture::RecoveryFixture;
    use crate::session::{
        assemble_expression_module, insert_preamble_imports, run_inspections, run_turn,
        ExpressionLift, InspectionQuery, InspectionRequest, InspectionResult, SourceImports,
        TemplateSelector, TurnRequest, TurnResult, TurnTemplate,
    };
    use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
    use tidepool_testing::effect_surface::TestEffectSurface;
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let durable = tempfile::tempdir().unwrap();
    let recovery = RecoveryFixture::create(durable.path());
    let mut lib = SessionLib::open(
        SessionId(4420),
        &durable.path().join("compiler"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    tidepool_testing::with_settlement(|report| recovery.attach_root(&mut lib, report)).unwrap();
    let mut resident =
        ResidentSession::unbootstrapped(frunk::HNil, QuietOutput, 1024 * 1024, Some(lib));
    let public_lease = resident.mint_notebook_scope_with_lease(None).unwrap();
    let public = public_lease.scope();
    resident
        .state
        .initialize_durable_public_scope(super::exact_recovery_acceptance_tests::owner(1), public)
        .unwrap();
    let private = resident.state.mint_detached_scope(public).unwrap();
    let source = resident
        .adopt_initial_notebook_scope_with_source(private, Some(public_lease))
        .unwrap();
    let public_before = resident
        .state
        .public_visibility_snapshot_in(public)
        .unwrap();
    let original = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, settlement| {
            resident.define_scoped_in(
                private,
                &[include_str!("fixtures/recovery-original.hs")],
                settlement,
            )
        },
    )
    .expect("public declaration API certifies its first original");
    let original_owner = resident
        .state
        .lib()
        .log
        .certified_authored_at(original)
        .unwrap()
        .product()
        .owner()
        .clone();
    let selected = resident.state.compile_view_in(private).unwrap();
    assert!(selected
        .exact_declaration_context()
        .unwrap()
        .lexical_graph()
        .iter()
        .all(|node| node.owner.module != original_owner.module));
    let dependent = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, settlement| {
            resident.define_scoped_in(
                private,
                &[include_str!("fixtures/recovery-dependent.hs")],
                settlement,
            )
        },
    )
    .expect("public declaration API reuses the selected original behind its lexical join");
    let certificate = resident
        .state
        .lib()
        .log
        .certified_authored_at(dependent)
        .unwrap();
    assert!(certificate
        .recovery_products()
        .iter()
        .any(|product| product.owner() == &original_owner));
    let selected = resident.state.compile_view_in(private).unwrap();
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

    let private_before = resident
        .state
        .public_visibility_snapshot_in(private)
        .unwrap();
    let high_water = resident.state.lib().generation();
    let rejected = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, settlement| {
            resident.define_scoped_in(private, &["bad :: Int\nbad = True"], settlement)
        },
    )
    .expect_err("ill-typed public declaration is refused during validation");
    assert!(matches!(rejected, SessionError::ValidationFailed(_)));
    assert_eq!(resident.state.lib().scope_tip(private), dependent);
    assert!(resident.state.lib().generation() > high_water);
    assert_eq!(
        resident.state.public_visibility_snapshot_in(private),
        Some(private_before)
    );
    assert!(resident
        .state
        .lib()
        .current_decl_heads_in(private)
        .iter()
        .all(|(name, _)| name != "bad"));
    assert_eq!(
        resident.state.public_visibility_snapshot_in(public),
        Some(public_before)
    );

    source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, settlement| {
            resident.state.retract_many_in(
                private,
                &["answer".into(), "HiddenResult".into()],
                settlement,
            )
        },
    )
    .unwrap();
    let view = resident.state.compile_view_in(private).unwrap();
    let context = view.exact_declaration_context().unwrap();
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
                exact_context: view.exact_compile_context(),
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
    assert!(
        matches!(&inspected[1], InspectionResult::Rejected { diagnostic }
            if diagnostic.contains("Variable not in scope: answer")),
        "{:?}",
        inspected[1],
    );
    assert!(
        matches!(&inspected[2], InspectionResult::Rejected { diagnostic }
            if diagnostic.contains("Not in scope: type constructor or class")
                && diagnostic.contains("HiddenResult")),
        "{:?}",
        inspected[2],
    );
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
                exact_context: view.exact_compile_context(),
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
    assert!(compiled.ordinary_original_compile_input().is_none());
    let unadmitted = source_action_with_original(
        &mut resident,
        source.original_source().clone(),
        |resident, settlement| {
            resident.run_with_sites(
                "public_scoped_original_dependency",
                compiled.code(),
                settlement,
            )
        },
    );
    assert!(matches!(
        unadmitted,
        Err(ResidentError::Prepared(
            PreparedRuntimeError::CertifiedTargetOwners { .. }
        ))
    ));

    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    bootstrap_public_world_for(&mut resident, &recipe, &source, None);
    let execution = begin_ephemeral_execution(&mut resident, &source);
    execute_fixture_cell_for(
        &mut resident,
        &source,
        &recipe,
        &execution,
        &include_str!("fixtures/guarded-integer-capture.hs")
            .replace("__EXPRESSION__", "recoveredAnswer (41 :: Int)")
            .replace("__EXPECTED__", "42"),
    );
}
