//! Shared captured-source and World admission setup for resident runtime tests.

use super::*;
#[derive(Clone)]
pub(in crate::session) struct FixtureOutput;
impl OutputSink for FixtureOutput {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }
    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

use crate::session::{
    resident_cell_check_template, turn, PrivateExecutionAdmission, RuntimeLexicalScopeLease,
    RuntimeOriginalSource, SourceImports, WorldInspectionError,
};

impl<H, O> ResidentSession<H, O>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    /// Step through the same checked request and prepared image handoff as the actor.
    pub(in crate::session) fn run_checked_fixture(
        &mut self,
        code: TurnCode<'_>,
        binders: &[BoundBinder],
    ) -> Result<ResidentOutcome, ResidentError> {
        let Some(TurnPurpose::Execution { execution, prefix }) =
            code.certification().map(|proof| proof.purpose())
        else {
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        let CheckedStep::Executable(request) = self.checked_step(prefix, execution.item())? else {
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        self.run_checked_item_with_images(code, binders, request.prepare()?)
    }
}

/// Independent of installer occupancy and permit issuance. A typed capture
/// can have proof-only dependencies that are absent from executable slots.
pub(in crate::session) fn expected_execution_code(
    target: &tidepool_toolchain::linked_native::LinkedNativeTarget,
) -> (
    u64,
    std::collections::BTreeSet<tidepool_repr::native_code::NativeCodeId>,
) {
    use std::collections::BTreeSet;
    use tidepool_repr::native_code::NativeCodeImport;
    use tidepool_toolchain::linked_native::LinkedNativeTargetImport;

    let mut pending = target
        .imports()
        .iter()
        .filter_map(|slot| match slot {
            LinkedNativeTargetImport::Code { acquired, .. } => Some(acquired.code().clone()),
            LinkedNativeTargetImport::RetainedCapture(_) => None,
        })
        .collect::<Vec<_>>();
    let direct = pending
        .iter()
        .map(|code| code.id())
        .collect::<BTreeSet<_>>()
        .len() as u64;
    let mut required = BTreeSet::new();
    while let Some(code) = pending.pop() {
        if required.insert(code.id()) {
            pending.extend(code.imports().filter_map(|slot| match slot {
                NativeCodeImport::Code { code, .. } => Some(code),
                NativeCodeImport::Retained(_) => None,
            }));
        }
    }
    (direct, required)
}

/// The same owned source bytes and includes supply the admission and compiler.
pub(in crate::session) struct InputRecipe {
    pub(in crate::session) preamble: String,
    pub(in crate::session) row: String,
    pub(in crate::session) include: Vec<PathBuf>,
    pub(in crate::session) reference: crate::session::GenerationArtifactReference,
    pub(in crate::session) sources:
        Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>,
}

impl InputRecipe {
    pub(in crate::session) fn minimal() -> Self {
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        Self::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        )
    }

    pub(in crate::session) fn capture(
        preamble: String,
        row: String,
        include: Vec<PathBuf>,
    ) -> Self {
        use std::io::Read;
        use tidepool_toolchain::compiler_world::{
            CapturedCompilerSourceRoot, CapturedCompilerSources,
        };
        let owner = Arc::new(tempfile::tempdir().unwrap());
        let mut roots = Vec::new();
        let mut paths = Vec::new();
        let mut remaining = CapturedCompilerSources::capture_byte_allowance().unwrap();
        for (ordinal, input) in include.iter().enumerate() {
            remaining = remaining
                .checked_sub(4)
                .expect("source root framing fits capture allowance");
            let files = tidepool_toolchain::cache::source_root_manifest(input).unwrap();
            let destination = owner.path().join(format!("root-{ordinal}"));
            std::fs::create_dir_all(&destination).unwrap();
            let mut bodies = std::collections::BTreeMap::new();
            for (relative, digest) in &files {
                let path = input.join(relative);
                let length = std::fs::metadata(&path).unwrap().len();
                let framed = 8u64
                    .checked_add(u64::try_from(relative.as_os_str().len()).unwrap())
                    .and_then(|n| n.checked_add(length))
                    .unwrap();
                remaining = remaining
                    .checked_sub(framed)
                    .expect("fixture source capture fits compiler allowance before retention");
                let mut body = Vec::new();
                std::fs::File::open(&path)
                    .unwrap()
                    .take(length.checked_add(1).unwrap())
                    .read_to_end(&mut body)
                    .unwrap();
                assert_eq!(body.len() as u64, length, "source changed during capture");
                assert_eq!(
                    blake3::hash(&body).to_hex().as_str(),
                    digest,
                    "source changed after manifest capture"
                );
                let target = destination.join(relative);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, &body).unwrap();
                bodies.insert(relative.clone(), Arc::<[u8]>::from(body));
            }
            roots.push(CapturedCompilerSourceRoot {
                manifest: tidepool_toolchain::cache::SourceRootManifest::from_file_digests(files)
                    .unwrap(),
                bodies,
            });
            paths.push(destination);
        }
        let manifests = roots
            .iter()
            .map(|root| root.manifest.clone())
            .collect::<Vec<_>>();
        let identity = tidepool_toolchain::cache::source_manifests_identity(
            b"runtime-activation-input-fixture",
            &manifests,
        );
        let reference = crate::session::GenerationArtifactReference::capture(
            serde_json::to_vec(&(&preamble, &row, identity)).unwrap(),
        );
        let sources = Arc::new(
            CapturedCompilerSources::from_captured_roots(
                roots,
                Arc::from(reference.bytes()),
                owner,
            )
            .unwrap(),
        );
        Self {
            preamble,
            row,
            include: paths,
            reference,
            sources,
        }
    }
}

pub(in crate::session) fn state_source_action<T>(
    state: &mut PersistentSession,
    original: Arc<RuntimeOriginalSource>,
    action: impl FnOnce(&mut PersistentSession) -> T,
) -> T {
    if crate::CompilerTransactionOrigin::current().is_some() {
        state
            .source_transaction
            .as_ref()
            .expect("fixture borrows its actual source transaction")
            .admit_original(&original, None)
            .unwrap();
        return action(state);
    }
    let settled = state
        .with_source_compiler_transaction(
            original,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |state, _| action(state),
        )
        .unwrap();
    assert!(settled.close().resources_retired());
    settled.into_outcome().action
}

/// Bootstrap the actual public World before beginning a substrate fixture's
/// private execution. The captured source owner, compiler END and installation
/// are the same production transitions used by resident callers.
pub(in crate::session) fn begin_state_fixture_execution(
    state: &mut PersistentSession,
    source: &Arc<RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
) -> Arc<PrivateExecutionAdmission> {
    let public = source.scope();
    bootstrap_state_world_for(state, recipe, source);
    let original = source.original_source().clone();
    let settled = state
        .with_source_compiler_transaction(
            original,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |state, _| state.begin_private_execution(public),
        )
        .unwrap();
    assert!(settled.close().resources_retired());
    Arc::new(settled.into_outcome().action.unwrap())
}

pub(in crate::session) fn bootstrap_state_world_for(
    state: &mut PersistentSession,
    recipe: &InputRecipe,
    source: &Arc<RuntimeLexicalScopeLease>,
) -> Arc<tidepool_toolchain::compiler_world::CompilerWorld> {
    with_fixture_resident(state, |resident| {
        bootstrap_world_for(resident, recipe, source)
    })
}

fn with_fixture_resident<T>(
    state: &mut PersistentSession,
    action: impl FnOnce(&mut ResidentSession<frunk::HNil, FixtureOutput>) -> T,
) -> T {
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        FixtureOutput,
        std::mem::replace(state, PersistentSession::new(None, 1024)),
    );
    let result = action(&mut resident);
    // Prefix drops enqueue root releases. Complete the resident checkout
    // before returning the bare machine to substrate-level assertions.
    resident.settle_dropped_custody();
    *state = resident.state;
    result
}

/// A durable notebook with its actual source issuer, initialized public
/// surface and installed compiler World. Storage tests can freeze an empty
/// execution without fabricating private writes or compiler progress.
pub(in crate::session) struct DurableBindingWorld {
    pub(in crate::session) source: Arc<RuntimeLexicalScopeLease>,
    recipe: InputRecipe,
    owner: crate::session::RecoveryPublicOwner,
}

impl DurableBindingWorld {
    pub(in crate::session) fn new(
        state: &mut PersistentSession,
        owner: &crate::session::RecoveryPublicOwner,
    ) -> Self {
        let source = state.mint_notebook_scope_with_lease(None).unwrap();
        Self::install(state, owner, source, InputRecipe::minimal())
    }

    pub(in crate::session) fn install(
        state: &mut PersistentSession,
        owner: &crate::session::RecoveryPublicOwner,
        source: Arc<RuntimeLexicalScopeLease>,
        recipe: InputRecipe,
    ) -> Self {
        assert!(matches!(
            state
                .initialize_durable_public_scope(owner.clone(), source.scope())
                .unwrap(),
            crate::session::PublicManifestCommit::Durable
        ));
        with_fixture_resident(state, |resident| {
            bootstrap_public_world_for(resident, &recipe, &source, Some(owner));
        });
        Self {
            source,
            recipe,
            owner: owner.clone(),
        }
    }

    fn begin(&self, state: &mut PersistentSession) -> Arc<PrivateExecutionAdmission> {
        Arc::new(
            state_source_action(state, self.source.original_source().clone(), |state| {
                state.begin_durable_private_execution(&self.owner, self.source.scope())
            })
            .unwrap(),
        )
    }

    pub(in crate::session) fn execute(
        &self,
        state: &mut PersistentSession,
        cell: &str,
    ) -> Arc<PrivateExecutionAdmission> {
        let execution = self.begin(state);
        with_fixture_resident(state, |resident| {
            execute_fixture_cell_for(resident, &self.source, &self.recipe, &execution, cell);
        });
        execution
    }

    pub(in crate::session) fn binding_base(
        &self,
        state: &mut PersistentSession,
        execution: &PrivateExecutionAdmission,
    ) -> crate::session::PublicManifestBase {
        let intent = state.freeze_private_execution(execution).unwrap();
        let crate::session::ExecutionPublication::Bindings(base) = state
            .restage_execution_publication(self.owner.clone(), intent)
            .unwrap()
        else {
            panic!("expected a binding-only World publication")
        };
        base
    }

    pub(in crate::session) fn empty_base(
        &self,
        state: &mut PersistentSession,
    ) -> crate::session::PublicManifestBase {
        let execution = self.begin(state);
        self.binding_base(state, &execution)
    }
}

pub(in crate::session) fn prepare_state_fixture_cell(
    state: &mut PersistentSession,
    execution: Arc<PrivateExecutionAdmission>,
) -> Result<crate::session::PrivateCellPreparation, SessionError> {
    with_fixture_resident(state, |resident| {
        resident.prepare_private_execution(execution, None)
    })
}

pub(in crate::session) fn parse_private_fixture_cell(
    original: &Arc<RuntimeOriginalSource>,
    preparation: crate::session::PrivateCellPreparation,
    specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
) -> Result<turn::RuntimeWorldCellPlan, WorldInspectionError> {
    assert!(!preparation.has_input());

    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                turn::prepare_world_cell_plan_admitted(
                    owner,
                    turn::WorldCellPreparation::Private(preparation),
                    specification,
                )
            },
        )
        .map_err(crate::RuntimeError::from)?;
    turn::finish_world_cell_plan_admitted(settled)
}

pub(in crate::session) fn plan_state_fixture_specification_for(
    state: &mut PersistentSession,
    execution: Arc<PrivateExecutionAdmission>,
    specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
) -> Result<crate::session::CellAdmissionWork, WorldInspectionError> {
    let original = execution
        .original_source()
        .map_err(crate::RuntimeError::from)?;
    let settled = state
        .with_source_compiler_transaction(
            original.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |state, _| prepare_state_fixture_cell(state, execution.clone()),
        )
        .map_err(crate::RuntimeError::from)?;
    assert!(settled.close().resources_retired());
    let preparation = settled
        .into_outcome()
        .action
        .map_err(crate::RuntimeError::from)?;
    let plan = parse_private_fixture_cell(&original, preparation, specification)?;
    let settled = state
        .with_source_compiler_transaction(
            original,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |state, _| state.admit_world_planned_cell_with_input(execution, plan, None),
        )
        .map_err(crate::RuntimeError::from)?;
    assert!(settled.close().resources_retired());
    settled
        .into_outcome()
        .action
        .map_err(crate::RuntimeError::from)
        .map_err(Into::into)
}

/// Check an authored cell without completing any of its items. A failed
/// declaration may be rejected by the World plan or by program preparation.
pub(in crate::session) fn check_state_fixture_cell(
    state: &mut PersistentSession,
    execution: &Arc<PrivateExecutionAdmission>,
    recipe: &InputRecipe,
    source: &str,
) -> Result<turn::SettledCellProgram, crate::CompileError> {
    let specification = fixture_cell_recipe(recipe, source, &SourceImports::new());
    let admission =
        match plan_state_fixture_specification_for(state, execution.clone(), specification) {
            Ok(admission) => admission,
            Err(WorldInspectionError::Runtime(crate::RuntimeError::Compile(error)))
            | Err(WorldInspectionError::Runtime(crate::RuntimeError::Session(
                SessionError::Compile(error),
            ))) => return Err(error),
            Err(other) => panic!("unexpected World plan refusal: {other:?}"),
        };
    tidepool_testing::with_settlement(|settlement| {
        turn::compile_cell_program_admitted(admission, settlement)
    })
    .map(|(_, program)| program)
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
    })
}

pub(in crate::session) fn declare_state_fixture_cell(
    state: &mut PersistentSession,
    execution: &Arc<PrivateExecutionAdmission>,
    recipe: &InputRecipe,
    source: &str,
) -> Generation {
    let program = check_state_fixture_cell(state, execution, recipe, source).unwrap();
    let items = program
        .items()
        .iter()
        .map(|item| item.checked_item().clone())
        .collect::<Vec<_>>();
    let prefix = state
        .begin_cell_program(program)
        .unwrap()
        .expect("nonempty declaration cell");
    let original = execution.original_source().unwrap();
    for item in items {
        assert_eq!(
            item.requirement(),
            tidepool_toolchain::checked_cell::CheckedItemRequirement::Declaration
        );
        state_source_action(state, original.clone(), |state| {
            let reservation = state.admit_checked_item(prefix.clone(), item).unwrap();
            state.adopt_checked_declaration(reservation).unwrap()
        });
    }
    state.lib().scope_tip(execution.private_scope())
}

pub(in crate::session) fn world_recipe(
    specification: &tidepool_toolchain::checked_cell::CellRecipe,
) -> Arc<tidepool_extract_cmd::WorldCellRecipe> {
    Arc::new(tidepool_extract_cmd::WorldCellRecipe {
        source: specification.cell_source().to_owned(),
        environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(
            specification.template_source().to_owned(),
        ),
    })
}

pub(in crate::session) fn source_action_with_original<H, O, T>(
    resident: &mut ResidentSession<H, O>,
    original: Arc<crate::session::RuntimeOriginalSource>,
    action: impl FnOnce(
        &mut ResidentSession<H, O>,
        &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> T,
) -> T
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    if crate::CompilerTransactionOrigin::current().is_some() {
        let owner = resident
            .state
            .source_transaction
            .as_ref()
            .expect("ambient compiler phase has its actual source owner");
        owner
            .admit_original(&original, None)
            .expect("nested fixture phase matches its held source owner");
        let mut settlement = |_close| {};
        return action(resident, &mut settlement);
    }
    let settled = resident
        .with_source_compiler_transaction(
            original,
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |resident, settlement| action(resident, settlement),
        )
        .expect("open the fixture compiler transaction");
    assert!(
        settled.close().resources_retired(),
        "fixture compiler transaction retained source custody: {:?}",
        settled.close()
    );
    settled.into_outcome().action
}

pub(in crate::session) fn bootstrap_world_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
) -> Arc<tidepool_toolchain::compiler_world::CompilerWorld>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    bootstrap_world_from_original_for(resident, recipe, source, source.original_source())
}

pub(in crate::session) fn bootstrap_world_from_original_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    original: &Arc<crate::session::RuntimeOriginalSource>,
) -> Arc<tidepool_toolchain::compiler_world::CompilerWorld>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let scope = source.scope();
    let admitted = resident
        .capture_inspection_world_in(scope, &recipe.reference, original)
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                crate::session::run_admitted_compiler_world(owner, admitted, || {
                    Ok(Some(recipe.sources.clone()))
                })
            },
        )
        .unwrap();
    assert!(settled.close().resources_retired());
    let completed = crate::session::finish_admitted_compiler_world(settled).unwrap();
    assert!(resident.install_compiler_world_if_current(&completed, &recipe.reference, original));
    completed.world().clone()
}

pub(in crate::session) fn prepare_source_world_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    pending: crate::session::PendingPublishedSourceOriginals,
) -> crate::session::CompletedPublishedSourceWorld
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let admitted = resident
        .capture_published_source_world(pending, &recipe.reference, source.original_source())
        .unwrap();
    complete_source_world_for(recipe, source, admitted)
}

pub(in crate::session) fn complete_source_world_for(
    recipe: &InputRecipe,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    admitted: crate::session::AdmittedPublishedSourceWorld,
) -> crate::session::CompletedPublishedSourceWorld {
    let settled = source
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                crate::session::run_admitted_published_source_world(owner, admitted, || {
                    Ok(Some(recipe.sources.clone()))
                })
            },
        )
        .unwrap();
    assert!(settled.close().resources_retired());
    crate::session::finish_admitted_published_source_world(settled).unwrap()
}

/// Establish the same native lifetime as production public bootstrap before
/// admitting a private execution whose unchanged public view can be reused.
/// Compiler-only tests deliberately use `bootstrap_world_for` instead.
pub(in crate::session) fn bootstrap_public_world_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    owner: Option<&crate::session::RecoveryPublicOwner>,
) -> Arc<tidepool_toolchain::compiler_world::CompilerWorld>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    if let Some(owner) = owner {
        let bootstrap = resident
            .begin_durable_public_bootstrap(owner.clone(), source.scope())
            .unwrap();
        assert!(matches!(
            resident
                .publish_durable_public_bootstrap(bootstrap)
                .unwrap(),
            crate::session::PublicManifestCommit::Durable
        ));
    } else {
        let store = resident.state.lib().held_recovery_store().unwrap();
        resident
            .state
            .reserve_admitted_machine_incarnation(store.as_ref())
            .unwrap();
    }
    bootstrap_world_for(resident, recipe, source)
}

pub(in crate::session) fn observation_scaffold(
    recipe: &InputRecipe,
    modules: Vec<String>,
) -> tidepool_toolchain::compiler_world::WorldObservationScaffold {
    use tidepool_toolchain::compiler_world::{WorldObservationProfile, WorldObservationScaffold};

    let fragment = format!(
        "{}\n__tidepool_inspection_row :: Eff {} ()\n__tidepool_inspection_row = let inert = inert in inert\n",
        recipe.preamble, recipe.row
    );
    WorldObservationScaffold::new(
        WorldObservationProfile::Workbench,
        fragment.into(),
        modules,
        None,
        None,
    )
    .unwrap()
}

pub(in crate::session) fn observe_world_question<H, O>(
    resident: &mut ResidentSession<H, O>,
    source: &Arc<RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    scaffold: &Arc<tidepool_toolchain::compiler_world::WorldObservationScaffold>,
    question: tidepool_toolchain::compiler_world::WorldObservationQuestion,
) -> tidepool_toolchain::inspection::ScopedReply
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    use crate::session::{
        finish_admitted_world_inspection, run_admitted_world_scope_inspection, NameScope,
        RuntimeCompileInputs,
    };
    use tidepool_toolchain::compiler_world::WorldObservationOutcome;
    let public = source.scope();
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
                    question,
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
    match completed.answer() {
        WorldObservationOutcome::Answer(answer) => answer.clone(),
        WorldObservationOutcome::Rejected(reason) => {
            panic!("World observation rejected: {reason:?}")
        }
    }
}

pub(in crate::session) fn assert_world_expression<H, O>(
    resident: &mut ResidentSession<H, O>,
    source: &Arc<RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    scaffold: &Arc<tidepool_toolchain::compiler_world::WorldObservationScaffold>,
    expression: &str,
    expected: &str,
) -> String
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    use tidepool_toolchain::compiler_world::WorldObservationQuestion;
    use tidepool_toolchain::inspection::ScopedReply;
    let answer = observe_world_question(
        resident,
        source,
        recipe,
        scaffold,
        WorldObservationQuestion::Expression(expression.to_owned()),
    );
    let ScopedReply::Expression {
        expression: observed,
        display,
        ..
    } = answer
    else {
        panic!("unexpected response to {expression}: {answer:?}")
    };
    assert_eq!(observed, expression);
    assert_eq!(display.rsplit('.').next(), Some(expected));
    display
}

pub(in crate::session) fn observe_declaration_facade_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    child: &Arc<crate::session::RuntimeLexicalScopeLease>,
    selected: Option<&crate::session::CertifiedDeclarationProjection>,
) -> SourceImports
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let modules = selected
        .iter()
        .map(|projection| projection.module_name().to_owned())
        .collect::<Vec<_>>();
    let projections = selected
        .iter()
        .map(|projection| projection.composition().clone())
        .collect();
    let scaffold = observation_scaffold(recipe, modules.clone())
        .with_declaration_projections(projections)
        .unwrap();
    let original = child.original_source();
    let admitted = resident
        .capture_inspection_world_in(child.scope(), &recipe.reference, original)
        .unwrap()
        .with_observation_scaffold(Arc::new(scaffold));
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                crate::session::run_admitted_compiler_world(owner, admitted, || {
                    Ok(Some(recipe.sources.clone()))
                })
            },
        )
        .unwrap();
    let completed = crate::session::finish_admitted_compiler_world(settled).unwrap();
    assert!(resident.install_compiler_world_if_current(&completed, &recipe.reference, original));
    SourceImports::from_specs(modules)
}

pub(in crate::session) fn fixture_cell_recipe(
    recipe: &InputRecipe,
    source: &str,
    imports: &SourceImports,
) -> Arc<tidepool_extract_cmd::WorldCellRecipe> {
    let template =
        resident_cell_check_template(&recipe.preamble, &recipe.row, &imports.template_text());
    Arc::new(tidepool_extract_cmd::WorldCellRecipe {
        source: source.to_owned(),
        environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
    })
}

pub(in crate::session) fn plan_fixture_cell_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    recipe: &InputRecipe,
    source: &str,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
) -> Result<crate::session::CellAdmissionWork, crate::session::WorldInspectionError>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let specification = fixture_cell_recipe(recipe, source, &SourceImports::new());
    plan_fixture_specification_for(resident, specification, execution)
}

pub(in crate::session) fn plan_fixture_specification_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
) -> Result<crate::session::CellAdmissionWork, crate::session::WorldInspectionError>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let original = execution
        .original_source()
        .map_err(crate::RuntimeError::from)?;
    let preparation = source_action_with_original(resident, original.clone(), |resident, _| {
        resident.prepare_private_execution(execution.clone(), None)
    })
    .map_err(crate::RuntimeError::from)?;
    let plan = parse_private_fixture_cell(&original, preparation, specification)?;
    source_action_with_original(resident, original, |resident, _| {
        resident.admit_world_planned_cell_with_input(execution, plan, None)
    })
    .map_err(crate::RuntimeError::from)
    .map_err(Into::into)
}

pub(in crate::session) fn adopt_fixture_pure_discard<H, O>(
    resident: &mut ResidentSession<H, O>,
    reservation: Arc<crate::session::RuntimeCheckedItemAdmission>,
) -> Result<(), crate::session::SessionError>
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let prefix = reservation.prefix().clone();
    let index = reservation.item().index();
    let issued = &prefix.cell_program().items()[index];
    assert_eq!(
        issued.checked_item().requirement(),
        tidepool_toolchain::checked_cell::CheckedItemRequirement::PureDiscard
    );
    assert!(issued.native().is_none());
    assert!(issued.native_turn_bytes().is_none());
    assert!(issued.native_products().is_none());
    assert!(reservation.generation().is_none());
    assert!(reservation.item().signatures().is_empty());
    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index);
    let warnings = resident.adopt_checked_pure_discard(reservation)?;
    assert_eq!(
        warnings,
        issued.checked_item().pure_discard_warnings().unwrap()
    );
    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index + 1);
    Ok(())
}

/// Complete each issued item in order under its original source.
pub(in crate::session) fn execute_fixture_cell_for<H, O>(
    resident: &mut ResidentSession<H, O>,
    source_owner: &Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: &InputRecipe,
    execution: &Arc<crate::session::PrivateExecutionAdmission>,
    source: &str,
) -> (
    crate::session::Generation,
    Vec<crate::session::Generation>,
    Arc<crate::session::RuntimeCheckedPrefix>,
)
where
    H: crate::DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    use tidepool_toolchain::checked_cell::{CheckedItemKind, CheckedItemRequirement};

    let original = source_owner.original_source().clone();
    let admission = plan_fixture_cell_for(resident, recipe, source, execution.clone())
        .expect("plan the cell through its actual World");
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| turn::prepare_cell_program_admitted(owner, admission, report),
        )
        .unwrap();
    let (checked, program) =
        turn::finish_cell_program_admitted(settled).expect("check the complete publication cell");
    let prefix = resident
        .begin_cell_program(program)
        .unwrap()
        .expect("nonempty publication cell");
    let previous = resident.run_context();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..previous
        })
        .unwrap();
    let mut declarations = Vec::new();
    let before_native = tidepool_extract_cmd::extract_spawn_count();
    for index in 0..checked.items.len() {
        let item = checked.checked_item(index).unwrap();
        let reservation = source_action_with_original(resident, original.clone(), |resident, _| {
            resident.admit_checked_item(prefix.clone(), item.clone())
        })
        .unwrap();
        if item.requirement() == CheckedItemRequirement::Declaration {
            let committed =
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.adopt_checked_declaration(reservation)
                })
                .unwrap();
            declarations.push(committed.generation);
        } else if item.requirement() == CheckedItemRequirement::PureDiscard {
            source_action_with_original(resident, original.clone(), |resident, _| {
                adopt_fixture_pure_discard(resident, reservation)
            })
            .unwrap();
        } else {
            let turn::TurnResult::Bind {
                bound, compiled, ..
            } = turn::consume_cell_program_item(reservation.clone()).unwrap()
            else {
                panic!("checked value must compile a binding");
            };
            let outcome = source_action_with_original(resident, original.clone(), |resident, _| {
                if bound.is_empty() {
                    assert!(item.binders().is_empty());
                } else {
                    assert_eq!(item.kind(), CheckedItemKind::Bind);
                }
                resident.run_checked_fixture(compiled.code(), &bound)
            })
            .unwrap();
            if bound.is_empty() {
                assert!(
                    matches!(outcome, ResidentOutcome::CompletedWithoutResult { .. }),
                    "a discarded return must complete without a value: {outcome:?}"
                );
            } else {
                assert!(
                    matches!(outcome, ResidentOutcome::Completed { .. }),
                    "actual publication value must complete: {outcome:?}"
                );
                let visible = resident
                    .public_visibility_snapshot_in(execution.private_scope())
                    .unwrap();
                assert!(visible
                    .bindings()
                    .iter()
                    .any(|(name, id)| name == &bound[0].name
                        && *id == SessionVarId::from_extract(bound[0].var_id)));
            }
        }
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index + 1);
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            before_native,
            "ordered completion must not recompile a sealed item"
        );
    }
    resident.set_run_context(previous).unwrap();
    (
        resident.state.lib().scope_tip(execution.private_scope()),
        declarations,
        prefix,
    )
}

#[path = "world_cell_test_support/source_hidden_join.rs"]
mod source_hidden_join;

#[path = "world_cell_test_support/publication_linearization.rs"]
mod publication_linearization;

#[path = "world_cell_test_support/publication_semantic_currency.rs"]
mod publication_semantic_currency;
