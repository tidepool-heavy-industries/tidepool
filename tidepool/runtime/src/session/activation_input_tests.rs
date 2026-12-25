//! Real parked inputs through thin original-type issuance and affine mounting.

fn only_execution(input: &AuthenticatedInputContext) -> &Arc<OriginalExecutionContext> {
    let OriginalExecutionContexts::Unique(owner) = &input.execution else {
        panic!("a freshly instantiated site has one original execution");
    };
    owner
}

#[test]
fn retired_observer_panic_preserves_resuspended_frame_for_explicit_abort() {
    #[derive(Debug)]
    struct ObserverPanic;

    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1911),
    );
    let mut resident = fixture.fresh();
    let hole = fixture.start(&mut resident);
    let unrelated = fixture.start(&mut resident);
    let old_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == hole.cont_id())
        .unwrap()
        .id;
    let unrelated_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == unrelated.cont_id())
        .unwrap()
        .id;
    let lexical = resident.mint_isolated_scope_with_lease().unwrap();
    let scope = lexical.scope();
    let retained = Arc::downgrade(&lexical);
    resident
        .retain_continuation_resource_owner(&hole, lexical)
        .unwrap();
    assert_eq!(retained.strong_count(), 1);
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let retiring = hole.cont_id().to_owned();
    let observer = Arc::new(move |event: ResidentContinuationEvent| {
        observed.lock().push(event.clone());
        if event == ResidentContinuationEvent::Retired(retiring.clone()) {
            std::panic::panic_any(ObserverPanic);
        }
    });
    assert!(resident.continuation_observer.is_none());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resident.with_continuation_observer(observer, |resident| {
            resident.resume_classified(hole.clone(), Ok::<i64, ()>(17))
        })
    }));
    let Err(panic) = caught else {
        panic!("the real Retired observer did not panic");
    };
    assert!(panic.is::<ObserverPanic>());
    assert!(resident.continuation_observer.is_none());
    assert_eq!(
        *events.lock(),
        vec![ResidentContinuationEvent::Retired(
            hole.cont_id().to_owned()
        )]
    );

    // Raw observations precede any cleanup entry. The native successor must
    // have a resident owner even though the operation never returned its hole.
    let native = resident.state.parked_ids();
    assert!(!native.contains(&old_id));
    assert!(native.contains(&unrelated_id));
    assert!(!resident.parked.iter().any(|entry| entry.id == old_id));
    assert!(resident.parked.iter().any(|entry| entry.id == unrelated_id));
    let successors = native
        .iter()
        .copied()
        .filter(|id| *id != unrelated_id)
        .collect::<Vec<_>>();
    assert_eq!(successors.len(), 1);
    let successor = successors[0];
    let registered = resident.parked.iter().find(|entry| entry.id == successor);
    eprintln!(
        "OBSERVER_PANIC_BASELINE {}",
        serde_json::json!({
            "native_frames": native.len(),
            "resident_frames": resident.parked.len(),
            "successor_registered": registered.is_some(),
            "lexical_strong_count": retained.strong_count(),
            "lexical_scope_live": resident.state.bindings().is_live(scope),
        })
    );
    let successor_name = registered
        .expect("observer panic lost the native successor's resident custody")
        .name
        .clone();
    assert_eq!(retained.strong_count(), 1);
    assert!(resident.state.bindings().is_live(scope));

    // Recovery uses the existing registered name and public abort operation;
    // it neither invents a hole nor silently resumes after a failed observer.
    assert!(resident.abort_continuation(&successor_name).is_ok());
    assert!(!resident.state.parked_ids().contains(&successor));
    assert!(!resident.parked.iter().any(|entry| entry.id == successor));
    assert_eq!(retained.strong_count(), 0);
    assert!(!resident.state.bindings().is_live(scope));
    assert!(resident.state.parked_ids().contains(&unrelated_id));
    assert!(resident.parked.iter().any(|entry| entry.id == unrelated_id));
    assert_eq!(
        events.lock().len(),
        1,
        "the panicking observer was restored away"
    );

    let normal_events = Arc::new(Mutex::new(Vec::new()));
    let normal_observed = normal_events.clone();
    let next = resident.with_continuation_observer(
        Arc::new(move |event| normal_observed.lock().push(event)),
        |resident| {
            resident
                .resume_classified(unrelated.clone(), Ok::<i64, ()>(18))
                .unwrap()
        },
    );
    let next = suspended(next);
    assert_eq!(
        *normal_events.lock(),
        vec![
            ResidentContinuationEvent::Retired(unrelated.cont_id().to_owned()),
            ResidentContinuationEvent::Parked(next.cont_id().to_owned()),
        ]
    );
    assert!(resident.continuation_observer.is_none());
    assert!(!resident.state.parked_ids().contains(&unrelated_id));
    assert!(resident.abort_continuation(next.cont_id()).is_ok());
    assert_eq!(normal_events.lock().len(), 2);
    assert!(resident.state.parked_ids().is_empty());
    assert!(resident.parked.is_empty());
}

#[test]
fn native_abort_failure_is_not_success_after_frame_reconciliation() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1998),
    );
    let mut resident = fixture.fresh();
    let hole = fixture.start(&mut resident);
    let sibling = fixture.start(&mut resident);
    let frame_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == hole.cont_id())
        .unwrap()
        .id;
    let sibling_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == sibling.cont_id())
        .unwrap()
        .id;
    // Fault the native/resident seam while retaining the real resident record.
    // The subsequent abort reconciles the missing frame, but its error is not Ok.
    resident
        .state
        .prepared_mut()
        .unwrap()
        .abort_parked(frame_id)
        .unwrap();
    assert!(matches!(resident.abort_continuation(hole.cont_id()),
        Err(ResidentError::Prepared(PreparedRuntimeError::Run(
            tidepool_codegen::prepared_program::ExecutionError::UnknownContinuation(actual)
        ))) if actual == frame_id));
    assert!(!resident
        .parked
        .iter()
        .any(|entry| entry.name == hole.cont_id()));
    assert!(resident.state.parked_ids().contains(&sibling_id));
    resident.abort_continuation(sibling.cont_id()).unwrap();
}

#[test]
fn abort_reaps_the_lexical_owner_released_by_its_parked_frame_before_return() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1910),
    );
    let mut resident = fixture.fresh();
    let hole = fixture.start(&mut resident);
    let unrelated = fixture.start(&mut resident);
    let frame_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == hole.cont_id())
        .unwrap()
        .id;
    let unrelated_frame_id = resident
        .parked
        .iter()
        .find(|entry| entry.name == unrelated.cont_id())
        .unwrap()
        .id;

    let lexical = resident.mint_isolated_scope_with_lease().unwrap();
    let scope = lexical.scope();
    let dropped = Arc::downgrade(&lexical);
    resident
        .retain_continuation_resource_owner(&hole, lexical)
        .unwrap();
    let unrelated_lexical = resident.mint_isolated_scope_with_lease().unwrap();
    let unrelated_scope = unrelated_lexical.scope();
    let retained = Arc::downgrade(&unrelated_lexical);
    resident
        .retain_continuation_resource_owner(&unrelated, unrelated_lexical)
        .unwrap();
    assert_eq!(
        dropped.strong_count(),
        1,
        "the frame is the sole lexical owner"
    );
    assert_eq!(retained.strong_count(), 1);

    let missing = format!("{}-missing", hole.cont_id());
    assert!(matches!(
        resident.abort_continuation(&missing),
        Err(ResidentError::WrongContinuation { attempted, .. }) if attempted == missing
    ));
    assert!(resident.state.parked_ids().contains(&frame_id));
    assert!(resident.state.parked_ids().contains(&unrelated_frame_id));
    assert_eq!(dropped.strong_count(), 1);
    assert_eq!(retained.strong_count(), 1);
    assert!(resident.state.bindings().is_live(scope));
    assert!(resident.state.bindings().is_live(unrelated_scope));

    assert!(resident.abort_continuation(hole.cont_id()).is_ok());
    // These observations do not enter checkout, count handles, or drain any
    // release queue. The engine and resident records must both have consumed
    // exactly the aborted frame before its sole owner can have dropped.
    assert!(!resident.state.parked_ids().contains(&frame_id));
    assert!(resident.state.parked_ids().contains(&unrelated_frame_id));
    assert!(!resident
        .parked
        .iter()
        .any(|entry| entry.name == hole.cont_id()));
    assert!(resident
        .parked
        .iter()
        .any(|entry| entry.name == unrelated.cont_id()));
    assert_eq!(dropped.strong_count(), 0);
    assert_eq!(retained.strong_count(), 1);
    assert!(resident.state.bindings().is_live(unrelated_scope));
    let live_on_return = resident.state.bindings().is_live(scope);
    assert!(matches!(
        resident.abort_continuation(hole.cont_id()),
        Err(ResidentError::WrongContinuation { attempted, pending })
            if attempted == hole.cont_id()
                && pending.contains(&unrelated.cont_id().to_owned())
    ));
    assert!(resident.state.parked_ids().contains(&unrelated_frame_id));
    assert!(resident
        .parked
        .iter()
        .any(|entry| entry.name == unrelated.cont_id()));
    assert_eq!(retained.strong_count(), 1);
    assert!(resident.state.bindings().is_live(unrelated_scope));
    assert_eq!(resident.state.bindings().is_live(scope), live_on_return);
    eprintln!(
        "PROMPT_REAP_BASELINE {}",
        serde_json::json!({
            "aborted_scope": scope.0,
            "aborted_scope_live_on_return": live_on_return,
            "aborted_lexical_strong_count": dropped.strong_count(),
            "unrelated_scope": unrelated_scope.0,
            "unrelated_scope_live": resident.state.bindings().is_live(unrelated_scope),
            "unrelated_lexical_strong_count": retained.strong_count(),
        })
    );
    assert!(
        !live_on_return,
        "abort returned before reaping its released lexical owner"
    );
}

#[path = "activation_input_tests/superseded_execution.rs"]
mod superseded_execution;

#[path = "activation_input_tests/finite_source_world_history.rs"]
mod finite_source_world_history;

#[path = "activation_input_tests/compiler_end_history.rs"]
mod compiler_end_history;

#[path = "activation_input_tests/world_disposal_history.rs"]
mod world_disposal_history;

#[path = "activation_input_tests/historical_original_recovery.rs"]
mod historical_original_recovery;

pub(in crate::session) fn run_historical_original_recovery_fixture() {
    historical_original_recovery::run();
}

use super::world_cell_test_support::{
    bootstrap_world_for, fixture_cell_recipe, parse_private_fixture_cell, plan_fixture_cell_for,
    source_action_with_original, FixtureOutput as EmptyOutput, InputRecipe,
};
use super::*;
use crate::session::prepared::tests::{assert_isolated_apply_support, assert_no_turn_scaffolds};
use crate::session::{
    insert_preamble_imports, resident_workbench_templates,
    turn::{self, run_turn, CompiledTurn, TurnRequest, TurnResult},
    PublicManifestCommit, SessionCompileView, SessionId, SourceImports,
};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;
use tidepool_codegen::prepared_program::{
    NativeDomainSelection, NativeInstanceLease, ScopedNativeExport, SourceInstanceLease,
};
use tidepool_codegen::scope::ScopeId;
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_testing::effect_surface::TestEffectSurface;
use tidepool_toolchain::declaration_join::{OriginalSiteTypes, RequestHelperRecipe};

fn same_selected_input_contexts(
    left: &BTreeMap<u64, AuthenticatedInputContext>,
    right: &BTreeMap<u64, AuthenticatedInputContext>,
) -> bool {
    left.len() == right.len()
        && left.iter().all(|(site, input)| {
            right
                .get(site)
                .is_some_and(|other| input.same_selected_acquisitions(other))
        })
}

type RuntimeTestSession = ResidentSession<frunk::HNil, EmptyOutput>;

struct TestSession {
    // Drop the machine before its actual notebook source lease.
    resident: RuntimeTestSession,
    public_source: Arc<crate::session::RuntimeLexicalScopeLease>,
}

impl std::ops::Deref for TestSession {
    type Target = RuntimeTestSession;
    fn deref(&self) -> &Self::Target {
        &self.resident
    }
}

impl std::ops::DerefMut for TestSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.resident
    }
}

impl TestSession {
    fn unbootstrapped(
        handlers: frunk::HNil,
        output: EmptyOutput,
        nursery: usize,
        library: Option<SessionLib>,
    ) -> Self {
        Self::in_notebook(RuntimeTestSession::unbootstrapped(
            handlers, output, nursery, library,
        ))
    }

    fn in_notebook(mut resident: RuntimeTestSession) -> Self {
        let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: public_source.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        Self {
            resident,
            public_source,
        }
    }

    fn public_scope(&self) -> ScopeId {
        self.public_source.scope()
    }

    fn public_context(&self) -> SessionRunContext {
        SessionRunContext {
            lexical_scope: self.public_scope(),
            ..SessionRunContext::ROOT
        }
    }

    fn set_run_context(&mut self, context: SessionRunContext) -> Result<(), ResidentError> {
        self.resident.set_run_context(context)
    }

    fn retain_visible_binding_custody(
        &mut self,
        name: &str,
    ) -> Result<Option<RootCustody>, ResidentError> {
        let scope = self.resident.run_context().lexical_scope;
        let Some(binding) = self
            .resident
            .state
            .resolve_in(scope, name)
            .map(|entry| entry.id)
        else {
            return Ok(None);
        };
        self.resident
            .retain_binding_custody_in(scope, name, binding)
    }

    fn bootstrap_world(&mut self, recipe: &InputRecipe) {
        let source = self.public_source.clone();
        self.bootstrap_world_in(recipe, &source);
    }

    fn bootstrap_world_in(
        &mut self,
        recipe: &InputRecipe,
        source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    ) {
        bootstrap_world_for(&mut self.resident, recipe, source);
    }
}

struct InputFixture {
    root: tempfile::TempDir,
    session: SessionId,
    recipe: Arc<InputRecipe>,
    producer: CompiledTurn,
}

#[derive(Clone)]
struct ProtocolOriginal {
    selection: Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>,
    constructors: IssuedFixtureConstructors,
    response_result: Option<IssuedFixtureConstructors>,
}

type IssuedFixtureConstructors = BTreeSet<(
    tidepool_repr::execution_schema::ConstructorIdentity,
    tidepool_repr::DataConId,
)>;

fn issued_fixture_constructors(
    turn: &CompiledTurn,
    module: &str,
    occurrence: &str,
) -> IssuedFixtureConstructors {
    let constructors = turn
        .certification
        .as_ref()
        .unwrap()
        .linked_target()
        .unwrap()
        .acquired()
        .flat_map(|acquired| {
            acquired
                .code()
                .body()
                .definitions()
                .constructors()
                .iter()
                .filter(|decl| {
                    decl.identity.symbol.unit == "main"
                        && decl.identity.symbol.namespace == "constructor"
                        && decl.identity.symbol.record_parent.is_none()
                        && decl.identity.symbol.module == module
                        && decl.identity.symbol.occurrence == occurrence
                })
                .map(|decl| (decl.identity.clone(), decl.host_id))
                .collect::<Vec<_>>()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        constructors.len(),
        1,
        "one issued {module}.{occurrence} constructor"
    );
    constructors
}

fn run_request_constructors(turn: &CompiledTurn) -> IssuedFixtureConstructors {
    issued_fixture_constructors(turn, "Tidepool.Agent.Ref.Internal", "RunRequest")
}

impl InputFixture {
    fn compile(source: &str, opaque: bool, session: SessionId) -> Self {
        Self::compile_with_imports(source, opaque, session, &[])
    }

    fn compile_with_imports(
        source: &str,
        opaque: bool,
        session: SessionId,
        imports: &[&str],
    ) -> Self {
        let (root, recipe) = Self::source_recipe_with_imports(opaque, imports);
        let library = SessionLib::open(session, root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let view = PersistentSession::new(Some(library), crate::DEFAULT_NURSERY_SIZE)
            .compile_view_in(ScopeId::ROOT)
            .unwrap();
        let producer = compiled(compile_turn(&view, &recipe, source, &[]));
        assert_startup_origin("producer", &producer, true);
        Self {
            root,
            session,
            recipe,
            producer,
        }
    }

    fn source_recipe(opaque: bool) -> (tempfile::TempDir, Arc<InputRecipe>) {
        Self::source_recipe_with_imports(opaque, &[])
    }

    fn source_recipe_with_imports(
        opaque: bool,
        imports: &[&str],
    ) -> (tempfile::TempDir, Arc<InputRecipe>) {
        tidepool_testing::eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[
            tidepool_mcp::agent_tools_decl(),
            tidepool_mcp::agent_session_decl(),
            tidepool_mcp::actor_decl(),
            tidepool_mcp::actor_kernel_decl(),
            tidepool_mcp::actor_local_decl(),
            tidepool_mcp::fs_read_decl(),
            tidepool_mcp::worktree_decl(),
            tidepool_mcp::notifications_decl(),
            tidepool_mcp::console_decl(),
            tidepool_mcp::sleep_decl(),
        ])
        .expect("minimal real AgentSession surface");
        let root = tempfile::tempdir().unwrap();
        let mut include = effects.include_paths().to_vec();
        include.push(PathBuf::from(
            std::env::var_os("TIDEPOOL_HASKELL_ACTORS_DIR")
                .expect("TIDEPOOL_HASKELL_ACTORS_DIR must name the declared actor source resource"),
        ));
        let mut preamble = effects.preamble().to_owned();
        for import in [
            "Tidepool.Agent.Reply (Replies, ResponseResult(..))",
            "Tidepool.Agent.Ref.Internal (AgentProtocol(..))",
            "qualified Tidepool.Agent.Ref.Internal as Ref",
            "qualified Tidepool.Actors.Internal.Agent as Agents",
            "qualified Tidepool.Effects.Core as Core",
        ]
        .into_iter()
        .chain(imports.iter().copied())
        {
            preamble = insert_preamble_imports(&preamble, import);
        }
        if opaque {
            let home = root.path().join("home");
            std::fs::create_dir(&home).unwrap();
            std::fs::write(
                home.join("ActivationInputOriginal.hs"),
                include_str!("fixtures/activation-input-original.hs"),
            )
            .unwrap();
            std::fs::write(
                home.join("ActivationInputReplacement.hs"),
                include_str!("fixtures/activation-input-replacement.hs"),
            )
            .unwrap();
            include.push(home);
            for import in [
                "ActivationInputOriginal (Input)",
                "qualified ActivationInputOriginal",
                "qualified ActivationInputOriginal as Original",
            ] {
                preamble = insert_preamble_imports(&preamble, import);
            }
        }
        let recipe = Arc::new(InputRecipe::capture(preamble, "'[Replies]".into(), include));
        (root, recipe)
    }

    fn fresh(&self) -> TestSession {
        let library = SessionLib::open(self.session, self.root.path())
            .unwrap()
            .with_validation_include(self.recipe.include.clone());
        Self::fresh_with_selected_receiver(
            library,
            &self.recipe,
            include_str!("fixtures/activation-input-receiver.hs"),
            2,
            Some(self.protocol_original()),
        )
    }

    fn protocol_original(&self) -> ProtocolOriginal {
        self.protocol_original_from("Tidepool.Agent.Ref.Internal")
    }

    fn protocol_original_from(&self, module: &str) -> ProtocolOriginal {
        let selection = self
            .producer
            .published_source_original_selection(
                self.producer
                    .ordinary_original_compile_input()
                    .unwrap()
                    .original_input_identity(),
                &tidepool_toolchain::declaration_join::ExactModuleIdentity {
                    unit: "main".into(),
                    module: module.into(),
                },
            )
            .expect("producer issues its actual protocol source selection");
        ProtocolOriginal {
            selection,
            constructors: run_request_constructors(&self.producer),
            response_result: None,
        }
    }

    fn fresh_in(session: SessionId, root: &tempfile::TempDir, recipe: &InputRecipe) -> TestSession {
        let library = SessionLib::open(session, root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        Self::fresh_with_library(library, recipe)
    }

    fn fresh_with_library(library: SessionLib, recipe: &InputRecipe) -> TestSession {
        Self::fresh_with_receiver(
            library,
            recipe,
            include_str!("fixtures/activation-input-receiver.hs"),
            2,
        )
    }

    fn fresh_with_receiver(
        library: SessionLib,
        recipe: &InputRecipe,
        receiver_source: &str,
        binding_count: usize,
    ) -> TestSession {
        Self::fresh_with_selected_receiver(library, recipe, receiver_source, binding_count, None)
    }

    fn fresh_with_selected_receiver(
        library: SessionLib,
        recipe: &InputRecipe,
        receiver_source: &str,
        binding_count: usize,
        original: Option<ProtocolOriginal>,
    ) -> TestSession {
        let resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        Self::install_receiver(resident, recipe, receiver_source, binding_count, original)
    }

    fn install_receiver(
        mut resident: TestSession,
        recipe: &InputRecipe,
        receiver_source: &str,
        binding_count: usize,
        original: Option<ProtocolOriginal>,
    ) -> TestSession {
        let public_context = resident.public_context();
        resident
            .set_actor_execution(
                public_context,
                EffectRunPolicy::SuspendAll,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        assert_ne!(resident.public_scope(), ScopeId::ROOT);
        assert!(matches!(
            source_action(&mut resident, |resident, _| resident
                .begin_private_execution(ScopeId::ROOT)),
            Err(SessionError::MissingPublishedCompilerWorld(ScopeId::ROOT))
        ));
        if let Some(original) = &original {
            let public = resident.public_scope();
            publish_protocol_original(&mut resident, recipe, public, original.selection.clone());
        }
        resident.bootstrap_world(recipe);
        let previous_context = resident.run_context();
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..previous_context
            })
            .unwrap();
        let (bound, receiver, reservation) =
            compile_checked_binding(&mut resident, recipe, receiver_source, execution.clone());
        if let Some(original) = &original {
            let receiver_context = receiver.original_execution_context().unwrap();
            let published_roles =
                |context: &tidepool_toolchain::declaration_join::ExactDeclarationContext| {
                    context
                        .compiler_input_roles()
                        .into_iter()
                        .filter(tidepool_toolchain::artifact_inventory::CompilerInputRole::is_published_source_original)
                        .collect::<Vec<_>>()
                };
            let expected_roles = published_roles(original.selection.context());
            assert_eq!(expected_roles.len(), 1);
            let tidepool_toolchain::artifact_inventory::CompilerInputRole::PublishedSourceOriginal {
                interface,
                original: source_original,
                ..
            } = &expected_roles[0]
            else {
                panic!("producer selection carries its published Original role")
            };
            let selections = receiver_context
                .published_source_original_selections()
                .unwrap();
            let selected = selections
                .iter()
                .find(|selected| {
                    selected.public_root() == original.selection.public_root()
                        && selected.revision() == original.selection.revision()
                })
                .expect("receiver retains the producer's protocol publication");
            assert_eq!(published_roles(selected.context()), expected_roles);
            let producer_graph = original
                .selection
                .context()
                .artifact_view()
                .capture_graph_selection();
            let receiver_graph = receiver_context.artifact_view().capture_graph_selection();
            for artifact in [interface, source_original] {
                let expected = producer_graph
                    .namespace
                    .iter()
                    .find(|binding| &binding.artifact == artifact)
                    .expect("producer retains the exact protocol artifact binding");
                let received = receiver_graph
                    .namespace
                    .iter()
                    .find(|binding| &binding.artifact == artifact)
                    .expect("receiver retains the exact protocol artifact binding");
                assert_eq!(received, expected);
            }
            assert_eq!(run_request_constructors(&receiver), original.constructors);
            if let Some(expected) = &original.response_result {
                assert_eq!(
                    &issued_fixture_constructors(
                        &receiver,
                        "Tidepool.Agent.Reply.Internal",
                        "ResponseResult",
                    ),
                    expected,
                    "receiver consumes the producer's exact ResponseResult family"
                );
            }
        }
        assert_eq!(
            bound.len(),
            binding_count,
            "declared native receiver bindings"
        );
        for name in ["activationReceiver", "activationUnitReply"] {
            assert_eq!(bound.iter().filter(|binder| binder.name == name).count(), 1);
        }
        if binding_count == 2 {
            assert!(
                receiver.asks.is_empty(),
                "pure receiver setup has no request sites"
            );
        }
        let checked_execution = receiver
            .certification
            .as_ref()
            .and_then(|certificate| certificate.checked_execution())
            .expect("receiver setup has its checked native output proof");
        assert!(checked_execution.matches_target(&receiver.prepared()));
        let interface = checked_execution
            .value_interface_certificate()
            .expect("receiver setup issued its exact value-interface certificate");
        assert_eq!(
            interface.owner(),
            tidepool_repr::SessionModule::val(reservation.value_generation().unwrap())
        );
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_fixture(receiver.code(), &bound)
        })
        .expect("install the checked native protocol receiver and Unit reply");
        assert!(
            matches!(outcome, ResidentOutcome::CompletedWithoutResult { .. }),
            "projected native binding completion: {outcome:?}"
        );
        publish_checked_fixture(&mut resident, &execution, binding_count);
        resident.set_run_context(previous_context).unwrap();
        resident.retire_scope(execution.private_scope());
        let retained = resident
            .state
            .retained_checked_value_artifact(interface.owner())
            .expect("receiver settlement retained the checked value-interface proof");
        assert!(Arc::ptr_eq(retained, &interface));
        let published = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        for binder in &bound {
            assert!(
                published.bindings().iter().any(|(name, id)| {
                    name == &binder.name && *id == SessionVarId::from_extract(binder.var_id)
                }),
                "ROOT must select the original checked receiver binding ID"
            );
            assert!(resident
                .state
                .bindings()
                .get(SessionVarId::from_extract(binder.var_id))
                .is_some_and(|binding| binding.name.0 == binder.name));
        }
        resident
    }

    fn resume_activation(&self, resident: &mut TestSession, hole: ResidentHole) -> ResidentOutcome {
        let site = parked_site(resident, &hole);
        let handles = resident.value_handle_count();
        assert!(matches!(
            source_action(resident, |resident, _| {
                resident.resume(hole.clone(), ())
            }),
            Err(ResidentError::Prepared(PreparedRuntimeError::AnswerDelivery {
                site: rejected,
                delivery: tidepool_repr::execution_schema::SiteDelivery::ExitCellFill,
            })) if rejected == site
        ));
        assert_eq!(
            resident.value_handle_count(),
            handles,
            "refusing a structural answer before native delivery creates no root"
        );
        assert!(resident.parked_holes().contains(&hole.cont_id()));
        let reply = resident
            .retain_visible_binding_custody("activationUnitReply")
            .expect("retain the genuine native Unit reply")
            .expect("compiled Unit reply binding is installed");
        // Native delivery borrows its registry root after consuming the token.
        // This fixture owns that borrow through the reply's resource scope.
        let reply_realm = RealmId::fresh();
        let reply = resident.rehome_custody(reply, reply_realm).unwrap();
        let reply_raw = reply.handle.unwrap();
        let publication = suspended(
            source_action(resident, |resident, _| resident.resume_handle(hole, reply))
                .expect("deliver native reply custody into the original request"),
        );
        assert!(
            resident
                .state
                .prepared_mut()
                .unwrap()
                .prepared_handle_of(reply_raw)
                .is_some(),
            "native delivery retains this exact resource-owned answer root"
        );
        let captured = resident
            .capture_result_publication(&publication, site, RealmId::ROOT)
            .expect("the protected helper publishes the original typed native result");
        let outcome = source_action(resident, |resident, _| resident.resume(publication, ()))
            .expect("settle owned result publication");
        drop(captured.custody);
        resident.settle_dropped_custody();
        assert_eq!(resident.close_realm(reply_realm), (0, 1));
        assert!(
            resident
                .state
                .prepared_mut()
                .unwrap()
                .prepared_handle_of(reply_raw)
                .is_none(),
            "resource retirement releases the exact delivered answer handle"
        );
        outcome
    }

    fn start(&self, resident: &mut TestSession) -> ResidentHole {
        suspended(
            source_action(resident, |resident, _| {
                resident.run_with_sites("originalActivationRequests", self.producer.code())
            })
            .expect("execute authentic compiled request sites"),
        )
    }

    fn deliver(
        &self,
        resident: &mut TestSession,
        reservation: ResidentHole,
        request: i64,
    ) -> (ResidentHole, ResidentHole) {
        let submission = settle_request_reservation(resident, reservation, request);
        // The compiler attests the original site at field1 and protocol payload at field2.
        let payload = resident
            .live_payload_handle(submission.cont_id())
            .unwrap()
            .expect("original RunRequest remains a live native value");
        let receiver = resident
            .retain_visible_binding_custody("activationReceiver")
            .unwrap()
            .expect("real compiled native receiver");
        let activation = suspended(
            source_action(resident, |resident, _| {
                resident.run_rooted_application(
                    "realRequestSession",
                    &receiver,
                    &payload,
                    RealmId::ROOT,
                    None,
                )
            })
            .expect("execute original RunRequest through the typed receiver"),
        );
        let site = parked_site(resident, &activation);
        let provenance = resident.parked_program_provenance(&activation).unwrap();
        let metadata_matches = self
            .producer
            .asks
            .iter()
            .find(|original| original.site == site)
            .zip(provenance.sites.get(&site))
            .is_some_and(|(original, parked)| original.same_metadata(parked));
        eprintln!(
            "ACTIVATION_TRANSITION {}",
            serde_json::json!({
                "site": site,
                "payload_origin_authenticated": payload.provenance.authenticated_inputs.contains_key(&site),
                "parked_origin_authenticated": provenance.authenticated_inputs.contains_key(&site),
                "original_metadata_matches": metadata_matches,
            })
        );
        (submission, activation)
    }
}

fn publish_protocol_original(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    scope: ScopeId,
    original: Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>,
) {
    let staged = source_action(resident, |resident, _| {
        resident.stage_published_source_originals_in(scope, original.clone())
    })
    .expect("stage the actual protocol Original for its receiving scope");
    let source = resident.public_source.clone();
    let completed = crate::session::world_cell_test_support::prepare_source_world_for(
        &mut resident.resident,
        recipe,
        &source,
        staged,
    );
    assert!(matches!(
        resident
            .commit_published_source_world(completed, &crate::session::PublicationDecision::new())
            .unwrap(),
        PublicManifestCommit::Ephemeral | PublicManifestCommit::Durable
    ));
    assert!(resident
        .state
        .lib()
        .published_source_selections_in(scope)
        .iter()
        .any(|selected| Arc::ptr_eq(selected, &original)));
}

/// Run one runtime source phase under the compiler transaction it requires.
///
/// The transaction is origin-bound, so a phase that owns its own transaction
/// (checked-cell compilation, renderer production) must be called outside this
/// helper. A nested call reuses the ambient transaction; its owner already
/// holds the close-report sink.
fn source_action<T>(
    resident: &mut TestSession,
    action: impl FnOnce(&mut RuntimeTestSession, &mut dyn FnMut(crate::CompilerTransactionClose)) -> T,
) -> T {
    let original = resident.public_source.original_source().clone();
    source_action_with_original(&mut resident.resident, original, action)
}

#[track_caller]
fn begin_fixture_execution(
    resident: &mut TestSession,
) -> Arc<crate::session::PrivateExecutionAdmission> {
    let scope = resident.public_scope();
    let source = resident.public_source.original_source().clone();
    let execution = source_action(resident, |resident, _| {
        resident.begin_private_execution(scope)
    })
    .expect("begin the fixture private source execution");
    let execution = Arc::new(execution);
    assert!(Arc::ptr_eq(&execution.original_source().unwrap(), &source));
    execution
}

#[test]
fn notebook_private_close_without_holes_preserves_observation_but_refuses_installation() {
    use crate::session::admission::CompilerWorldAdmission;
    use crate::session::{PrivateExecutionCleanupProgress, PublicationDecision, PublicationPhase};

    let (root, recipe) = InputFixture::source_recipe(false);
    let mut resident = InputFixture::fresh_in(SessionId(1912), &root, &recipe);
    let public = resident.public_scope();
    let decision = PublicationDecision::new();
    let mut terminal = source_action(&mut resident, |resident, _| {
        resident.begin_notebook_private_execution(public, None, decision.clone())
    })
    .unwrap();
    let execution = terminal.admission().clone();
    let lexical = execution.retained_lexical_scope();
    let world = execution.compiler_world().unwrap().clone();
    let private = execution.private_scope();
    let intent = resident.freeze_private_execution(&execution).unwrap();
    assert!(Arc::ptr_eq(
        &intent,
        &resident.freeze_private_execution(&execution).unwrap()
    ));
    let retained_intent = Arc::downgrade(&intent);
    let closed = resident
        .close_notebook_private_execution(&mut terminal)
        .unwrap();
    assert_eq!(closed, PrivateExecutionCleanupProgress::Ready);
    assert!(execution.frozen_intent().is_none());
    assert!(retained_intent.upgrade().is_some());
    drop(intent);
    assert!(retained_intent.upgrade().is_none());
    assert_eq!(decision.phase(), PublicationPhase::Terminated);
    assert!(decision.claim_commit().is_none());
    assert!(source_action(&mut resident, |resident, _| {
        resident.prepare_private_execution_snapshot(execution.clone())
    })
    .is_err());
    assert!(lexical
        .with_compiler_world_admission(&world, CompilerWorldAdmission::Install, |_| ())
        .is_err());
    assert!(!lexical
        .with_compiler_world_admission(&world, CompilerWorldAdmission::Observe, |install| install)
        .unwrap());
    assert!(resident
        .public_source
        .with_compiler_world_admission(&world, CompilerWorldAdmission::Observe, |install| install)
        .unwrap());
    drop(execution);
    drop(terminal);
    resident.settle_dropped_custody();
    assert!(resident.state.bindings().is_live(private));
    // A source observer is a real lexical holder even after execution dies.
    assert!(!lexical
        .with_compiler_world_admission(&world, CompilerWorldAdmission::Observe, |install| install)
        .unwrap());
    drop(lexical);
    resident.settle_dropped_custody();
    assert!(!resident.state.bindings().is_live(private));
}

#[test]
fn notebook_private_close_blocks_host_acceptance_before_draining_pending_mount() {
    use crate::session::{PrivateExecutionCleanupProgress, PublicationDecision};

    let (root, recipe) = InputFixture::source_recipe(false);
    let mut resident = InputFixture::fresh_in(SessionId(1913), &root, &recipe);
    let public = resident.public_scope();
    let mut terminal = source_action(&mut resident, |resident, _| {
        resident.begin_notebook_private_execution(public, None, PublicationDecision::new())
    })
    .unwrap();
    let execution = terminal.admission().clone();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let carrier = checked_text_host_carrier(&mut resident, &recipe, &execution, "closingInput");
    let binding = SessionVarId::from_extract(carrier.binding().var_id);
    let mut lease = source_action(&mut resident, |resident, _| {
        resident.mount_private_host_input(
            crate::session::HostInputVisibility::Visible,
            &execution,
            &carrier,
            HostPayload::Text("pending close"),
        )
    })
    .unwrap();
    let progress = resident
        .close_notebook_private_execution(&mut terminal)
        .unwrap();
    assert_eq!(
        progress,
        PrivateExecutionCleanupProgress::HostMountsPending(1)
    );
    assert!(lease.accept().is_err());
    assert!(resident.state.bindings().get(binding).is_some());
    drop(lease);
    let progress = resident
        .close_notebook_private_execution(&mut terminal)
        .unwrap();
    assert_eq!(progress, PrivateExecutionCleanupProgress::Ready);
    assert_eq!(execution.pending_host_count(), 0);
    assert!(resident.state.bindings().get(binding).is_none());
}

#[test]
fn notebook_terminal_owner_finds_successor_after_observer_panic_and_epoch_fence() {
    use crate::session::PublicationDecision;

    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1914),
    );
    let mut resident = fixture.fresh();
    let public = resident.public_scope();
    let mut terminal = source_action(&mut resident, |resident, _| {
        resident.begin_notebook_private_execution(public, None, PublicationDecision::new())
    })
    .unwrap();
    let sibling = fixture.start(&mut resident);
    let admission = terminal.admission().clone();
    let marker: ContinuationResourceOwner = admission.clone();
    let host_owner: ContinuationResourceOwner = Arc::new(());
    let outcome = source_action(&mut resident, |resident, _| {
        resident.with_continuation_resource_owner(host_owner.clone(), |resident| {
            resident.with_continuation_resource_owner(marker.clone(), |resident| {
                resident.run_with_sites("originalActivationRequests", fixture.producer.code())
            })
        })
    })
    .unwrap();
    let hole = suspended(outcome);
    let retiring = hole.cont_id().to_owned();
    let old = resident
        .parked
        .iter()
        .find(|entry| entry.name == retiring)
        .unwrap()
        .id;
    let observer = Arc::new(move |event: ResidentContinuationEvent| {
        if event == ResidentContinuationEvent::Retired(retiring.clone()) {
            panic!("retired observer fails before successor notification");
        }
    });
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resident.with_continuation_resource_owner(host_owner.clone(), |resident| {
            resident.with_continuation_resource_owner(marker.clone(), |resident| {
                resident.with_continuation_observer(observer, |resident| {
                    resident.resume_classified(hole, Ok::<i64, ()>(17))
                })
            })
        })
    }));
    assert!(caught.is_err());
    assert!(resident.continuation_resource_owners.is_empty());
    assert!(resident.continuation_observer.is_none());
    assert!(!resident.state.parked_ids().contains(&old));
    let successor = resident
        .parked
        .iter()
        .find(|entry| {
            entry
                .resource_owners
                .iter()
                .any(|owner| Arc::ptr_eq(owner, &marker))
        })
        .unwrap();
    let successor_id = successor.id;
    assert!(successor
        .resource_owners
        .iter()
        .any(|owner| Arc::ptr_eq(owner, &host_owner)));
    let mut foreign = fixture.fresh();
    assert!(matches!(
        foreign.abort_notebook_private_continuations(&terminal),
        Err(ResidentError::CleanupOwnerMismatch)
    ));
    assert!(resident.state.parked_ids().contains(&successor_id));
    let next = resident
        .state
        .prepare_execution_admission_epoch_advance()
        .unwrap();
    resident
        .state
        .invalidate_execution_admissions_after_owner_transfer(next);
    resident
        .abort_notebook_private_continuations(&terminal)
        .unwrap();
    assert!(!resident.state.parked_ids().contains(&successor_id));
    assert!(resident
        .parked
        .iter()
        .any(|entry| entry.name == sibling.cont_id()));
    assert!(matches!(
        resident.close_notebook_private_execution(&mut terminal),
        Err(ResidentError::CleanupOwnerMismatch)
    ));
    assert!(Arc::ptr_eq(terminal.admission(), &admission));
}

#[test]
fn notebook_private_birth_retires_exact_scope_on_each_native_settlement_failure() {
    use crate::session::{NativeStoreStatus, PublicationDecision, RecoveryPublicOwner};

    let (_source_root, recipe) = InputFixture::source_recipe(false);
    for completed_before_failure in [0, 1] {
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut library = SessionLib::open(SessionId(1915), &root.path().join("compiler"))
            .unwrap()
            .with_validation_include(recipe.include.clone());
        tidepool_testing::with_settlement(|settlement| {
            recovery.attach_root(&mut library, settlement)
        })
        .unwrap();
        let mut resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        let public = resident.public_scope();
        let owner = RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/birth-failure").unwrap(),
            1,
        )
        .unwrap();
        resident
            .initialize_durable_public_scope(owner.clone(), public)
            .unwrap();
        resident.bootstrap_world(&recipe);
        let scopes = resident.state.bindings().scope_count();
        let roots = resident.state.persistent_roots_count();
        let original = resident.public_source.original_source().clone();
        recovery
            .store
            .fail_native_settlement_after(completed_before_failure);
        let result = source_action(&mut resident, |resident, _| {
            resident.begin_notebook_private_execution(
                public,
                Some(&owner),
                PublicationDecision::new(),
            )
        });
        assert!(matches!(result, Err(SessionError::RecoveryStore(_))));
        assert!(matches!(
            recovery.store.status(),
            NativeStoreStatus::Fenced(_)
        ));
        // Observe immediately: no unrelated checkout/reaper may establish the
        // rollback on behalf of the private birth issuer.
        assert_eq!(resident.state.bindings().scope_count(), scopes);
        assert_eq!(resident.state.persistent_roots_count(), roots);
        assert!(resident.state.bindings().is_live(public));
        assert!(Arc::ptr_eq(
            resident.public_source.original_source(),
            &original
        ));
    }
}

fn publish_checked_fixture(
    resident: &mut TestSession,
    execution: &crate::session::PrivateExecutionAdmission,
    native_writes: usize,
) {
    let intent = resident
        .freeze_private_execution(execution)
        .expect("freeze the checked fixture publication");
    assert_eq!(intent.native_writes().len(), native_writes);
    source_action(resident, |resident, settlement| {
        let publication = resident
            .restage_ephemeral_execution_publication(intent)
            .expect("stage the checked fixture into ROOT");
        let ticket = match publication {
            crate::session::ExecutionPublication::Bindings(base) => base.stage().unwrap(),
            crate::session::ExecutionPublication::Declarations(base) => {
                let crate::session::CertifiedDeclarationPublication::Accepted(accepted) = base
                    .certify(settlement)
                    .expect("certify the checked declaration/value publication")
                else {
                    panic!("checked fixture publication must be accepted");
                };
                accepted.stage().unwrap()
            }
        };
        assert!(matches!(
            resident
                .attempt_public_manifest(ticket, &crate::session::PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt)
                .expect("commit the checked fixture to ROOT"),
            crate::session::PublicManifestCommit::Ephemeral
        ));
    });
}

fn assert_startup_origin(label: &str, compiled: &CompiledTurn, requires_input: bool) {
    let proof = compiled
        .certification
        .as_ref()
        .and_then(|certification| certification.ordinary_original());
    let matches = compiled
        .certification
        .as_ref()
        .and_then(|certification| certification.original_output())
        .is_some_and(|output| {
            proof.is_some_and(|proof| {
                proof.matches_bundle(
                    &compiled.prepared(),
                    &output.certified_groups,
                    output.pending_imports(),
                    &output.package_interfaces,
                    &compiled.table(),
                    &compiled.asks,
                )
            })
        });
    let sites = compiled
        .asks
        .iter()
        .map(|site| {
            serde_json::json!({
                "site": site.site,
                "inputs": site.inputs.len(),
                "input_witnesses": site.input_type_witnesses.len(),
                "first_input_witness": site.input_type_witnesses.first().and_then(Option::as_ref).map(|witness| witness.commitment()),
            })
        })
        .collect::<Vec<_>>();
    eprintln!(
        "ACTIVATION_ORIGIN {}",
        serde_json::json!({
            "stage": label,
            "certification_present": compiled.certification.is_some(),
            "original_compile_input_present": proof.is_some(),
            "matches_bundle": matches,
            "sites": sites,
        })
    );
    assert!(
        proof.is_some(),
        "{label}: startup compiler input proof absent"
    );
    assert!(matches, "{label}: startup compiler input bundle mismatch");
    if requires_input {
        assert!(
            compiled.asks.iter().any(|site| {
                site.input_type_witnesses.len() == site.inputs.len()
                    && site
                        .input_type_witnesses
                        .first()
                        .is_some_and(Option::is_some)
            }),
            "{label}: original canonical input witness absent"
        );
    }
}

fn compile_turn(
    view: &SessionCompileView,
    recipe: &InputRecipe,
    source: &str,
    retained: &[(tidepool_repr::execution_schema::SymbolIdentity, u64)],
) -> TurnResult {
    let imports = view.turn_imports(&SourceImports::new());
    let templates = resident_workbench_templates(&recipe.preamble, &recipe.row, &imports);
    let include = view.include_paths(&recipe.include);
    let include = include.iter().map(PathBuf::as_path).collect::<Vec<_>>();
    let injected = view.injected_module_names();
    assert!(injected.is_empty(), "startup has no retained environment");
    assert!(retained.is_empty(), "startup has no retained native inputs");
    tidepool_testing::with_settlement(|settlement| {
        run_turn(
            TurnRequest {
                exact_context: None,
                session_id: None,
                turn_text: source,
                templates: &templates,
                include: &include,
                session_root: view.session_root(),
                inject_modules: &injected,
                gen: view.next_value_generation().0,
                verdict: None,
                retained_imports: retained,
            },
            settlement,
        )
    })
    .expect("compile actual startup fixture")
}

fn compiled(result: TurnResult) -> CompiledTurn {
    match result {
        TurnResult::Bind { compiled, .. } | TurnResult::Expr { compiled, .. } => compiled,
        TurnResult::Decl(_) => panic!("fixture must execute a real request or value probe"),
    }
}

fn parked_site(resident: &mut TestSession, hole: &ResidentHole) -> u64 {
    let id = resident
        .parked
        .iter()
        .find(|entry| entry.name == hole.cont_id())
        .unwrap()
        .id;
    resident
        .state
        .prepared_mut()
        .unwrap()
        .parked_site(id)
        .expect("activation fixture parks at a typed request site")
}

fn suspended(outcome: ResidentOutcome) -> ResidentHole {
    match outcome {
        ResidentOutcome::Suspended { hole, .. } => hole,
        other => panic!("expected native request suspension, got {other:?}"),
    }
}

#[test]
fn request_receiver_capture_preserves_exact_authority_and_refusal_cleanup() {
    let (root, recipe) = InputFixture::source_recipe(false);
    let recipe = InputRecipe::capture(
        recipe.preamble.clone(),
        "'[Core.AgentTools]".into(),
        recipe.include.clone(),
    );
    let library = SessionLib::open(SessionId(1789), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    let public_context = resident.public_context();
    resident
        .set_actor_execution(
            public_context,
            EffectRunPolicy::SuspendAll,
            LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (binders, compiled, _) = compile_checked_binding(
        &mut resident, &recipe,
        "let receiverInstaller :: Int -> Eff '[Core.AgentTools] ()\n    receiverInstaller _ = Agents.installRequestReceiver\n    receiverInstallerUnit :: ()\n    receiverInstallerUnit = ()",
        execution.clone(),
    );
    assert_eq!(binders.len(), 2);
    let outcome = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), &binders)
    })
    .unwrap();
    assert!(matches!(
        outcome,
        ResidentOutcome::CompletedWithoutResult { .. }
    ));
    publish_checked_fixture(&mut resident, &execution, binders.len());
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(execution.private_scope());
    let installer = resident
        .retain_visible_binding_custody("receiverInstaller")
        .unwrap()
        .unwrap();
    let realm = RealmId::fresh();

    // Keep real installed code and reply evidence, but carry public observations
    // across the value-to-code boundary without its compiler-issued authority.
    let mut observed = resident
        .retain_visible_binding_custody("receiverInstaller")
        .unwrap()
        .unwrap();
    observed.provenance =
        Arc::new(ProgramProvenance::from_sites(&installer.provenance.sites()).unwrap());
    let observation_hole = suspended(
        source_action(&mut resident, |resident, _| {
            resident.run_rooted_entry_borrowed(
                "observedReceiverInstaller",
                &observed,
                0,
                realm,
                None,
            )
        })
        .unwrap(),
    );
    let site = parked_site(&mut resident, &observation_hole);
    let site_wire = i64::try_from(site).unwrap();
    let handles = resident.value_handle_count();
    let custody = resident.outstanding_custody();
    assert!(
        matches!(resident.capture_request_receiver_entry(&observation_hole, site_wire, realm),
        Err(ResidentError::UnissuedRequestReceiverSite { site: rejected, issued, observation })
            if rejected == site && issued.is_empty() && observation.is_some())
    );
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.outstanding_custody(), custody);
    assert_eq!(resident.parked_realm(&observation_hole), Some(realm));
    assert!(resident
        .abort_continuation(observation_hole.cont_id())
        .is_ok());
    assert_eq!(resident.parked_realm(&observation_hole), None);
    assert_eq!(resident.parked_count(), 0);
    drop(observed);
    resident.settle_dropped_custody();

    let register = |resident: &mut TestSession| {
        suspended(
            source_action(resident, |resident, _| {
                resident.run_rooted_entry_borrowed(
                    "issuedReceiverInstaller",
                    &installer,
                    0,
                    realm,
                    None,
                )
            })
            .unwrap(),
        )
    };
    let registration = register(&mut resident);
    assert_eq!(parked_site(&mut resident, &registration), site);
    assert!(
        resident
            .parked_program_provenance(&registration)
            .unwrap()
            .has_completion_site(site),
        "the real typed compiler producer must issue registration authority"
    );
    let handles = resident.value_handle_count();
    let custody = resident.outstanding_custody();
    assert!(matches!(
        resident.capture_request_receiver_entry(&registration, -1, realm),
        Err(ResidentError::InvalidRequestReceiverSite { site: -1 })
    ));
    assert!(
        matches!(resident.capture_request_receiver_entry(&registration, site_wire, RealmId::fresh()),
        Err(ResidentError::RequestReceiverRealmMismatch { actual: Some(actual), .. }) if actual == realm)
    );
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.outstanding_custody(), custody);
    assert_eq!(resident.parked_realm(&registration), Some(realm));

    let entry = resident
        .capture_request_receiver_entry(&registration, site_wire, realm)
        .unwrap();
    assert_eq!(resident.outstanding_custody(), custody + 1);
    drop(entry);
    assert_eq!(resident.outstanding_custody(), custody);
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.parked_realm(&registration), Some(realm));

    assert!(matches!(
        resident.capture_request_receiver_entry(&registration, site_wire, realm),
        Err(ResidentError::MissingRequestReceiverEntry { .. })
    ));
    assert_eq!(resident.outstanding_custody(), custody);
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.parked_realm(&registration), Some(realm));
    assert!(resident.abort_continuation(registration.cont_id()).is_ok());
    assert_eq!(resident.parked_count(), 0);
    let registration = register(&mut resident);
    let entry = resident
        .capture_request_receiver_entry(&registration, site_wire, realm)
        .unwrap();
    let mut foreign = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
    assert!(matches!(
        source_action(&mut foreign, |foreign, _| {
            foreign.run_request_receiver_entry(entry)
        }),
        Err(ResidentError::ForeignCustody)
    ));
    assert_eq!(resident.outstanding_custody(), custody);
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.parked_realm(&registration), Some(realm));
    assert_eq!(foreign.parked_count(), 0);

    assert!(resident.abort_continuation(registration.cont_id()).is_ok());
    assert_eq!(resident.parked_count(), 0);
    let registration = register(&mut resident);

    let entry = resident
        .capture_request_receiver_entry(&registration, site_wire, realm)
        .unwrap();
    let settled = source_action(&mut resident, |resident, _| {
        resident.resume(registration.clone(), ())
    })
    .unwrap();
    assert!(matches!(settled, ResidentOutcome::Completed { .. }));
    let receiver = suspended(
        source_action(&mut resident, |resident, _| {
            resident.run_request_receiver_entry(entry)
        })
        .unwrap(),
    );
    assert_eq!(resident.parked_realm(&receiver), Some(realm));
    assert!(resident
        .parked_program_provenance(&receiver)
        .unwrap()
        .has_completion_site(site));
    assert!(matches!(
        resident.capture_request_receiver_entry(&registration, site_wire, realm),
        Err(ResidentError::WrongContinuation { .. })
    ));
    assert!(resident.abort_continuation(receiver.cont_id()).is_ok());
    drop(installer);
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(resident.parked_count(), 0);
}

// These fixtures exercise the admitted branch of Replies' Either answers.
// The unused error type supplies no value; native reply evidence validates
// Right and its payload against the compiler-issued reply type.
fn settle_request_reservation(
    resident: &mut TestSession,
    hole: ResidentHole,
    request: i64,
) -> ResidentHole {
    suspended(
        source_action(resident, |resident, _| {
            resident.resume(hole, Ok::<i64, ()>(request))
        })
        .expect("settle ReserveRequestWith with Right request ID"),
    )
}

fn settle_request_submission(resident: &mut TestSession, hole: ResidentHole) -> ResidentOutcome {
    source_action(resident, |resident, _| {
        resident.resume(hole, Ok::<(), ()>(()))
    })
    .expect("settle SubmitRequestWith with Right Unit")
}

type InputInterface = Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>;

fn issued_input(
    resident: &mut TestSession,
    hole: &ResidentHole,
    site: u64,
) -> (RuntimeActivationInputAdmission, InputInterface) {
    let realm = resident.parked_realm(hole).expect("original parked realm");
    let input = resident
        .capture_activation_input(hole, realm, site)
        .expect("claim original input and authenticated canonical type");
    issued_captured_input(resident, input)
}

fn issued_captured_input(
    resident: &mut TestSession,
    input: RuntimeActivationInput,
) -> (RuntimeActivationInputAdmission, InputInterface) {
    issued_captured_input_with_private(resident, input, None)
}

fn issued_captured_input_with_private(
    resident: &mut TestSession,
    input: RuntimeActivationInput,
    private: Option<&Arc<crate::session::PrivatePreparationSnapshot>>,
) -> (RuntimeActivationInputAdmission, InputInterface) {
    let scope = resident.run_context().lexical_scope;
    let witness = input.input_type_witness.clone();
    let before = resident.residency();
    let codegen = resident.codegen_totals();
    let visibility = resident.public_visibility_snapshot_in(scope).unwrap();
    let owner = source_action_with_original(resident, input.original_source(), |resident, _| {
        match private {
            Some(snapshot) => resident.admit_activation_input_for_execution(snapshot, input),
            None => resident.admit_activation_input_in(scope, input),
        }
        .expect("reserve one original live input without authored checking")
    });
    let requests = tidepool_toolchain::artifacts::host_binding_interface_request_count();
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let interface = tidepool_testing::with_settlement(|settlement| {
        tidepool_toolchain::artifacts::issue_host_binding_interface(
            owner.interface_request(),
            settlement,
        )
    })
    .expect("issue only the original-type thin binding interface");
    assert_eq!(
        tidepool_toolchain::artifacts::host_binding_interface_request_count(),
        requests + 1,
    );
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), submissions + 1);
    assert_eq!(resident.residency(), before);
    assert_eq!(resident.codegen_totals(), codegen);
    assert_eq!(
        resident.public_visibility_snapshot_in(scope).unwrap(),
        visibility,
        "interface issuance cannot publish its reserved binder",
    );
    assert!(interface.issued_for(owner.interface_request()));
    assert!(Arc::ptr_eq(interface.prototype(), &owner.input.prototype));
    let original = interface
        .original_input_type()
        .expect("live-input purpose receipt");
    assert_eq!(original, witness.as_ref());
    assert_eq!(original.metadata_digest(), witness.metadata_digest());
    let binder = turn::decode_bound_binder(interface.binder()).unwrap();
    assert_eq!(binder.name, "sessionInput");
    assert!(
        binder.host_authority.is_none(),
        "live input has no host-builder authority"
    );
    (owner, interface)
}

fn mount_original(
    resident: &mut TestSession,
    owner: RuntimeActivationInputAdmission,
    interface: InputInterface,
) -> MountedActivationInput {
    let scope = resident.run_context().lexical_scope;
    let original_provenance = owner.input.custody.provenance.clone();
    let original_handle = owner.input.custody.handle.unwrap();
    let original_root = resident
        .state
        .require_prepared()
        .unwrap()
        .handle_slot(original_handle)
        .unwrap()
        .addr() as usize;
    let reservation = owner.reservation.clone();
    let certificate = interface.value_interface_certificate();
    let handles = resident.value_handle_count();
    let roots = resident.persistent_roots_count();
    let custody = resident.outstanding_custody();
    let codegen = resident.codegen_totals();
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let mounted =
        source_action_with_original(resident, owner.input.original_source(), |resident, _| {
            resident.mount_activation_input(owner, interface.clone())
        })
        .expect("mount the original value under its thin type interface");
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        submissions,
        "mounting an issued host interface cannot recompile a declaration projection"
    );
    assert!(resident
        .binding_names_in(scope)
        .iter()
        .any(|name| name == "sessionInput"));
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.persistent_roots_count(), roots);
    assert_eq!(resident.outstanding_custody(), custody - 1);
    let entry = resident.state.bindings().get(mounted.binding()).unwrap();
    assert_eq!(entry.value.handle.raw(), original_handle);
    assert_eq!(
        resident
            .state
            .require_prepared()
            .unwrap()
            .handle_slot(original_handle)
            .unwrap()
            .addr(),
        original_root as *mut *mut u8,
    );
    assert_eq!(
        resident.codegen_totals(),
        codegen,
        "mount installs no preview program"
    );
    assert!(Arc::ptr_eq(
        resident
            .state
            .binding_provenance(mounted.binding().raw())
            .unwrap(),
        &original_provenance,
    ));
    assert!(Arc::ptr_eq(
        resident
            .state
            .retained_checked_value_artifact(certificate.owner())
            .unwrap(),
        &certificate,
    ));
    assert!(
        matches!(
            resident
                .state
                .consume_binding_interface(&reservation, &interface),
            Err(SessionError::StaleStagedDeclaration),
        ),
        "a transferred input reservation cannot be consumed twice"
    );
    mounted
}

struct CheckedFixtureCell {
    checked: turn::CellCheck,
    prefix: Arc<crate::session::RuntimeCheckedPrefix>,
}

fn check_fixture_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
    declaration_count: usize,
) -> CheckedFixtureCell {
    try_check_fixture_cell(resident, recipe, source, execution, declaration_count)
        .expect("check fixture bindings through runtime admission")
}

fn plan_fixture_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
) -> crate::session::CellAdmissionWork {
    plan_fixture_cell_for(&mut resident.resident, recipe, source, execution)
        .expect("plan fixture through its actual World")
}

fn parse_host_fixture_cell(
    resident: &mut TestSession,
    preparation: Arc<crate::session::PrivateHostCarrierPreparation>,
    specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
) -> turn::RuntimeWorldCellPlan {
    let original = resident.public_source.original_source().clone();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                turn::prepare_world_cell_plan_admitted(
                    owner,
                    turn::WorldCellPreparation::Host(
                        resident.prepare_private_host_cell(preparation).unwrap(),
                    ),
                    specification,
                )
            },
        )
        .unwrap();
    turn::finish_world_cell_plan_admitted(settled).expect("parse fixture through its actual World")
}

fn try_check_fixture_cell(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
    declaration_count: usize,
) -> Result<CheckedFixtureCell, turn::CellCheckFailure> {
    let _ = declaration_count;
    let admission = plan_fixture_cell(resident, recipe, source, execution);
    finish_fixture_cell(resident, admission)
}

fn finish_fixture_cell(
    resident: &mut TestSession,
    admission: crate::session::CellAdmissionWork,
) -> Result<CheckedFixtureCell, turn::CellCheckFailure> {
    let original = resident.public_source.original_source().clone();
    let prepared = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, settlement| turn::prepare_cell_program_admitted(owner, admission, settlement),
        )
        .unwrap();
    let (checked, program) = turn::finish_cell_program_admitted(prepared)?;
    if !checked.items.is_empty() {
        checked
            .checked_item(0)
            .expect("the actual World checking source matches its issued owner");
        let mut edited = checked.clone();
        edited.checked_source.push('\n');
        assert!(
            matches!(edited.checked_item(0), Err(tidepool_toolchain::CompileError::ExtractFailed(detail))
                if detail == "checked module observation was edited"),
            "changed checking-source observations cannot retain item authority"
        );
    }
    let prefix = resident
        .begin_cell_program(program)
        .unwrap()
        .expect("compiled fixture has executable items");
    Ok(CheckedFixtureCell { checked, prefix })
}

#[test]
fn completed_checked_metadata_does_not_retain_compiler_work_custody() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1911), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    assert_eq!(resident.external_custody_count(), 0);
    let preparation = source_action(&mut resident, |resident, _| {
        resident.prepare_private_execution(execution.clone(), None)
    })
    .unwrap();
    let snapshot_facts = preparation.snapshot().facts().clone();
    let cloned_work = preparation.snapshot().clone();
    assert!(Arc::ptr_eq(
        preparation.snapshot().facts(),
        cloned_work.facts()
    ));
    assert_eq!(resident.external_custody_count(), 2);
    drop(cloned_work);
    let plan = parse_private_fixture_cell(
        resident.public_source.original_source(),
        preparation,
        fixture_cell_recipe(&recipe, "_ <- pure (41 :: Int)", &SourceImports::new()),
    )
    .unwrap();
    let admission = source_action(&mut resident, |resident, _| {
        resident.admit_world_planned_cell_with_input(execution.clone(), plan, None)
    })
    .unwrap();
    let admission_facts = admission.facts().clone();
    let original = resident.public_source.original_source().clone();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, report| turn::prepare_cell_program_admitted(owner, admission, report),
        )
        .unwrap();
    let (checked, program) = turn::finish_cell_program_admitted(settled).unwrap();
    assert!(Arc::ptr_eq(checked.admission().unwrap(), &admission_facts));
    assert!(Arc::ptr_eq(program.admission(), &admission_facts));
    assert_eq!(
        resident.external_custody_count(),
        1,
        "the settled pending packet retains work until begin"
    );
    let prefix = resident.begin_cell_program(program).unwrap().unwrap();
    assert_eq!(
        resident.external_custody_count(),
        0,
        "installed facts do not retain pending compiler work"
    );
    let checked = CheckedFixtureCell { checked, prefix };
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, compiled, reservation) = checked.compile_binding(&mut resident, 0);
    assert!(bound.is_empty(), "the metadata control captures no value");
    assert!(matches!(
        source_action(&mut resident, |resident, _| {
            resident.run_discarding_result(compiled.code())
        })
        .unwrap(),
        ResidentOutcome::CompletedWithoutResult { .. }
    ));
    assert_eq!(checked.prefix.snapshot().compiler_prefix().next_item(), 1);
    assert!(Arc::ptr_eq(checked.prefix.admission(), &admission_facts));
    assert!(Arc::ptr_eq(
        snapshot_facts.world(),
        admission_facts.world_reservation().plan().world_owned()
    ));
    assert_eq!(
        resident.external_custody_count(),
        0,
        "live snapshot, admission, checked, prefix and compiled metadata are passive facts"
    );
    // Keep every passive owner live across the count observation.
    std::hint::black_box((
        &snapshot_facts,
        &admission_facts,
        &checked,
        &compiled,
        &reservation,
    ));
}

#[test]
fn convenience_compiler_refusal_retains_work_through_close_and_sink_unwind() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1912), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    let first = plan_fixture_cell(&mut resident, &recipe, "pure (1 :: Int)", execution.clone());
    let second = plan_fixture_cell(&mut resident, &recipe, "pure (2 :: Int)", execution);
    assert_eq!(resident.external_custody_count(), 2);
    let original = resident.public_source.original_source().clone();
    let _retirement = original
        .source_admission()
        .fence()
        .unwrap()
        .retire(
            crate::session::NotebookGenerationId::INITIAL
                .next()
                .unwrap(),
        )
        .unwrap_or_else(|(_, error)| panic!("{error:?}"));
    let closed = std::cell::Cell::new(false);
    let refused = turn::compile_cell_program_admitted(first, &mut |close| {
        assert_eq!(close, crate::CompilerTransactionClose::NotStarted);
        assert_eq!(
            resident.external_custody_count(),
            2,
            "first action is gone; its runner guard and second work remain through close"
        );
        closed.set(true);
    });
    assert!(refused.is_err());
    assert!(closed.get());
    assert_eq!(resident.external_custody_count(), 1);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        turn::compile_cell_program_admitted(second, &mut |close| {
            assert_eq!(close, crate::CompilerTransactionClose::NotStarted);
            assert_eq!(
                resident.external_custody_count(),
                1,
                "the consumed action's runner guard survives its close sink"
            );
            panic!("deterministic close sink unwind");
        })
    }));
    assert!(unwound.is_err());
    assert_eq!(resident.external_custody_count(), 0);
}

impl CheckedFixtureCell {
    fn compile_binding(
        &self,
        resident: &mut TestSession,
        index: usize,
    ) -> (
        Vec<BoundBinder>,
        CompiledTurn,
        Arc<crate::session::RuntimeCheckedItemAdmission>,
    ) {
        let item = self.checked.checked_item(index).unwrap();
        let reservation = source_action(resident, |resident, _| {
            resident
                .admit_checked_item(self.prefix.clone(), item.clone())
                .unwrap()
        });
        let TurnResult::Bind {
            bound, compiled, ..
        } = turn::consume_cell_program_item(reservation.clone())
            .expect("obtain admitted fixture bindings")
        else {
            panic!("fixture setup or value probe must be a checked bind");
        };
        (bound, compiled, reservation)
    }

    fn adopt_declaration(&self, resident: &mut TestSession) -> String {
        let item = self.checked.checked_item(0).unwrap();
        let owner = item
            .planned_declaration()
            .unwrap()
            .product()
            .owner()
            .module
            .clone();
        source_action(resident, |resident, _| {
            let reservation = resident
                .admit_checked_item(self.prefix.clone(), item)
                .unwrap();
            resident.adopt_checked_declaration(reservation).unwrap();
        });
        owner
    }
}

fn compile_checked_binding(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
) -> (
    Vec<BoundBinder>,
    CompiledTurn,
    Arc<crate::session::RuntimeCheckedItemAdmission>,
) {
    check_fixture_cell(resident, recipe, source, execution, 0).compile_binding(resident, 0)
}

fn run_checked_binding(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    execution: Arc<crate::session::PrivateExecutionAdmission>,
    source: &str,
    expected: Option<serde_json::Value>,
) -> (BoundBinder, CompiledTurn) {
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, compiled, _) = compile_checked_binding(resident, recipe, source, execution);
    let [binder] = bound.as_slice() else {
        panic!("one actual checked binding");
    };
    let ResidentOutcome::Completed { result, .. } = source_action(resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
    })
    .unwrap() else {
        panic!("checked capture history completes");
    };
    if let Some(expected) = expected {
        assert_eq!(result.to_json(), expected);
    }
    (binder.clone(), compiled)
}

fn publish_fixture_declaration(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    native_writes: usize,
) -> String {
    let previous_context = resident.run_context();
    let execution = begin_fixture_execution(resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..previous_context
        })
        .unwrap();
    let checked = check_fixture_cell(resident, recipe, source, execution.clone(), 1);
    let owner = checked.adopt_declaration(resident);
    assert_eq!(checked.checked.items.len(), native_writes + 1);
    let mut retained: Vec<(
        BoundBinder,
        Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
    )> = Vec::new();
    for index in 1..checked.checked.items.len() {
        let (bound, compiled, _) = checked.compile_binding(resident, index);
        assert_eq!(bound.len(), 1);
        let selected = compiled
            .certification
            .as_ref()
            .unwrap()
            .original_output()
            .unwrap()
            .artifact_view()
            .descriptors();
        for (_, prior) in &retained {
            use sha2::Digest;
            let original = prior.certified_interface();
            let interface = original.interface();
            let selected = selected
                .iter()
                .find(|descriptor| descriptor.id == original.artifact_id())
                .expect("next checked binding retains the actual completed value certificate");
            let interface_sha256: [u8; 32] =
                sha2::Sha256::digest(interface.interface_bytes()).into();
            assert_eq!(selected.owner.unit, interface.unit());
            assert_eq!(selected.owner.module, interface.module());
            assert_eq!(
                selected.producer_sha256,
                interface.toolchain_identity_sha256()
            );
            assert_eq!(selected.interface_sha256, interface_sha256);
        }
        let certificate = compiled
            .certification
            .as_ref()
            .unwrap()
            .checked_execution()
            .unwrap()
            .value_interface_certificate()
            .unwrap();
        let outcome = source_action(resident, |resident, _| {
            resident.run_checked_fixture(compiled.code(), &bound)
        })
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        retained.push((bound[0].clone(), certificate));
    }
    publish_checked_fixture(resident, &execution, native_writes);
    resident.set_run_context(previous_context).unwrap();
    resident.retire_scope(execution.private_scope());
    let published = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    for (binder, certificate) in retained {
        assert!(published
            .bindings()
            .iter()
            .any(|(name, id)| name == &binder.name
                && *id == SessionVarId::from_extract(binder.var_id)));
        assert!(Arc::ptr_eq(
            resident
                .state
                .retained_checked_value_artifact(certificate.owner())
                .unwrap(),
            &certificate
        ));
    }
    owner
}

fn original_value_probe(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    source: &str,
    value: i64,
) {
    resident.bootstrap_world(recipe);
    let previous_context = resident.run_context();
    let original_bindings = resident.binding_names_in(resident.public_scope());
    let execution = begin_fixture_execution(resident);
    let private_scope = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private_scope,
            ..previous_context
        })
        .unwrap();
    // The actual checked bind evaluates the original input and its display.
    let source = format!("originalInputProbe <- pure (({source}), T.pack (P.show ({source})))");
    let (bound, compiled, _) = compile_checked_binding(resident, recipe, &source, execution);
    assert_eq!(bound.len(), 1);
    let ResidentOutcome::Completed { result, .. } = source_action(resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), &bound)
    })
    .expect("call mounted original input through its checked value interface") else {
        panic!("pure original-input probe must complete");
    };
    resident.set_run_context(previous_context).unwrap();
    resident.retire_scope(private_scope);
    assert_eq!(
        resident.binding_names_in(resident.public_scope()),
        original_bindings
    );
    assert_eq!(
        result.to_json(),
        serde_json::json!([value, value.to_string()])
    );
}

fn refuse_changed_checked_sites(resident: &mut TestSession, fixture: &InputFixture) {
    let execution = begin_fixture_execution(resident);
    let scope = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..resident.public_context()
        })
        .unwrap();
    let prepared = check_fixture_cell(
        resident,
        &fixture.recipe,
        "let ordinaryValue = (42 :: Int)",
        execution,
        0,
    );
    let item = prepared.checked.checked_item(0).unwrap();
    let prefix = prepared.prefix;
    let reservation = source_action(resident, |resident, _| {
        resident.admit_checked_item(prefix.clone(), item).unwrap()
    });
    let TurnResult::Bind {
        bound, compiled, ..
    } = turn::consume_cell_program_item(reservation.clone()).unwrap()
    else {
        panic!("real checked bind must carry its original site map");
    };
    let source_code = compiled.code();
    let source = source_code.original_source().unwrap().unwrap();
    assert!(Arc::ptr_eq(
        &source.execution().context().clone(),
        &compiled.original_execution_context().unwrap(),
    ));
    let raw = turn::CompiledTurn::from_prepared(
        compiled.prepared().clone(),
        compiled.table().clone(),
        Default::default(),
        compiled.sites().to_vec(),
    )
    .unwrap();
    assert!(raw.code().original_source().unwrap().is_none());
    assert!(raw.original_execution_context().is_err());
    let before = resident.public_visibility_snapshot_in(scope).unwrap();
    let before_prefix = prefix.snapshot();
    let residency = resident.residency();
    let mut changed = compiled.code();
    let mut sites = changed.sites.to_vec();
    sites.push(
        fixture
            .producer
            .asks
            .iter()
            .find(|site| !site.inputs.is_empty())
            .unwrap()
            .clone(),
    );
    changed.sites = Cow::Owned(sites);
    assert!(changed.original_source().is_err());
    let error = source_action(resident, |resident, _| {
        resident.run_checked_fixture(changed, &bound)
    })
    .err()
    .expect("sealed ordinary site map must reject tampering");
    assert!(
        matches!(error, ResidentError::Session(SessionError::Compile(_))),
        "{error:?}"
    );
    assert_eq!(resident.residency(), residency);
    assert!(Arc::ptr_eq(&before_prefix, &prefix.snapshot()));
    assert_eq!(
        resident.public_visibility_snapshot_in(scope).unwrap(),
        before
    );
    assert!(!resident
        .binding_names_in(scope)
        .iter()
        .any(|name| name == "ordinaryValue"));
}

#[test]
fn resident_parcel_executes_evaluated_receive_value_after_producer_retirement() {
    use tidepool_repr::execution_schema::SiteDelivery;

    fn fresh(session: SessionId, root: &tempfile::TempDir, recipe: &InputRecipe) -> TestSession {
        let library = SessionLib::open(session, root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let mut resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        let public_context = resident.public_context();
        resident
            .set_actor_execution(
                public_context,
                EffectRunPolicy::SuspendAll,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        resident.bootstrap_world(recipe);
        resident
    }

    fn bind_request_items(
        session: &mut TestSession,
        recipe: &InputRecipe,
        program: &str,
        expected: usize,
    ) -> CompiledTurn {
        let execution = begin_fixture_execution(session);
        session
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..session.public_context()
            })
            .unwrap();
        let (bound, compiled, _admission) =
            compile_checked_binding(session, recipe, program, execution.clone());
        assert_eq!(bound.len(), expected);
        let outcome = source_action(session, |resident, _| {
            resident.run_checked_fixture(compiled.code(), &bound)
        })
        .unwrap();
        assert!(matches!(
            (expected, outcome),
            (1, ResidentOutcome::Completed { .. })
                | (2, ResidentOutcome::CompletedWithoutResult { .. })
        ));
        publish_checked_fixture(session, &execution, expected);
        session.set_run_context(session.public_context()).unwrap();
        session.retire_scope(execution.private_scope());
        compiled
    }

    tidepool_testing::eval_harness::require_extract();
    let surface = TestEffectSurface::minimal(&[tidepool_mcp::actor_local_decl()]).unwrap();
    let recipe = InputRecipe::capture(
        insert_preamble_imports(
            &insert_preamble_imports(surface.preamble(), "Tidepool.Actor (receive)"),
            "qualified Tidepool.Aeson.Value as Json",
        ),
        surface.row().into(),
        surface.include_paths().to_vec(),
    );
    let source_root = tempfile::tempdir().unwrap();
    let mut source = fresh(SessionId(1791), &source_root, &recipe);
    let compiled = bind_request_items(
        &mut source,
        &recipe,
        include_str!("fixtures/resident-receive-value.hs"),
        1,
    );
    let custody = source
        .retain_visible_binding_custody("heldRequest")
        .unwrap()
        .unwrap();
    let original = Arc::clone(&custody.provenance);
    let sites = original.sites();
    let [issued] = sites.as_slice() else {
        panic!("the actual receive-value custody must retain its unique GHC-issued site");
    };
    let site = issued.site;
    assert!(
        compiled.asks.iter().any(|row| row.same_metadata(issued)),
        "binding custody retains genuine compiler observations"
    );

    // The receiver compiles only an identity runner and the live answer. It
    // has never executed or installed the producer's request definition.
    let receiver_root = tempfile::tempdir().unwrap();
    let mut receiver = fresh(SessionId(1792), &receiver_root, &recipe);
    let runner = bind_request_items(
        &mut receiver,
        &recipe,
        include_str!("fixtures/resident-receive-value-runner.hs"),
        2,
    );
    assert!(
        runner.asks.iter().all(|row| row.site != site),
        "the independent receiver did not issue the producer's receive site"
    );

    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let source_handles = source.value_handle_count();
    let parcel = source.export_custody(custody).unwrap();
    assert_eq!(source.value_handle_count(), source_handles - 1);
    assert!(Arc::ptr_eq(&parcel.provenance, &original));
    let images = parcel
        .native
        .images()
        .iter()
        .map(|image| Arc::downgrade(&image.image))
        .collect::<Vec<_>>();
    let emitting_images = parcel
        .native
        .images()
        .iter()
        .filter(|image| {
            image
                .image
                .definition_facts()
                .sites
                .iter()
                .any(|row| row.site == site && row.delivery == SiteDelivery::LiveReentry)
        })
        .count();
    // This census observes the production exporter. An Eff continuation or
    // static binding may retain code; no image is removed to force a data-only case.
    eprintln!(
        "receive custody parcel: images={}, emitting_images={emitting_images}, bytes={}",
        images.len(),
        parcel.bytes()
    );
    drop(compiled);
    drop(source);
    drop(source_root);
    assert!(images.iter().all(|image| image.upgrade().is_some()));

    let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    assert!(Arc::ptr_eq(&imported.provenance, &original));
    let runner = receiver
        .retain_visible_binding_custody("runRequestValue")
        .unwrap()
        .unwrap();
    let hole = suspended(
        source_action(&mut receiver, |receiver, _| {
            receiver.run_rooted_application(
                "importedReceiveValue",
                &runner,
                &imported,
                RealmId::ROOT,
                None,
            )
        })
        .expect("the production custody importer admits the original typed request"),
    );
    assert_eq!(parked_site(&mut receiver, &hole), site);
    let parked = receiver.parked_program_provenance(&hole).unwrap();
    assert!(parked.sites[&site].same_metadata(&original.sites[&site]));
    assert_eq!(receiver.parked_count(), 1);
    assert_eq!(receiver.stowed_roots_count(), 1);
    assert!(matches!(
        source_action(&mut receiver, |receiver, _| receiver
            .resume_classified(hole.clone(), serde_json::json!("custody reply"))),
        Err(ResidentResumeError::Rejected(ResidentError::Prepared(
            PreparedRuntimeError::AnswerDelivery {
                delivery: SiteDelivery::LiveReentry,
                ..
            }
        )))
    ));
    assert_eq!(receiver.parked_holes(), vec![hole.cont_id()]);
    let answer = receiver
        .retain_visible_binding_custody("custodyAnswer")
        .unwrap()
        .unwrap();
    let ResidentOutcome::Completed { result, .. } = source_action(&mut receiver, |receiver, _| {
        receiver.resume_handle(hole, answer)
    })
    .unwrap() else {
        panic!("the genuine typed live answer must complete the receive value");
    };
    assert_eq!(result.to_json(), serde_json::json!("custody reply"));
    assert!(receiver.parked_holes().is_empty());
    assert_eq!(receiver.stowed_roots_count(), 0);
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), submissions);
    drop(imported);
    receiver.settle_dropped_custody();
    drop(runner);
    receiver.settle_dropped_custody();
    assert_eq!(receiver.outstanding_custody(), 0);
}

#[test]
fn resident_parcel_preserves_original_authenticated_request_across_sessions() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1706),
    );
    let mut source = fixture.fresh();
    let reservation = fixture.start(&mut source);
    let submission = settle_request_reservation(&mut source, reservation, 1);
    let payload = source
        .live_payload_handle(submission.cont_id())
        .unwrap()
        .unwrap();
    let original = Arc::clone(&payload.provenance);
    assert!(
        !original.authenticated_inputs.is_empty(),
        "real compiler issuer authenticates input"
    );
    let observations_only = ProgramProvenance::from_sites(&fixture.producer.asks).unwrap();
    assert!(
        observations_only.authenticated_inputs.is_empty(),
        "public metadata construction cannot create input authority"
    );
    let shared = source.export_shared(&payload).unwrap();
    assert!(Arc::ptr_eq(&shared.provenance, &original));
    let destination_root = tempfile::tempdir().unwrap();
    let mut destination =
        InputFixture::fresh_in(SessionId(1707), &destination_root, &fixture.recipe);
    let wrong_owner = source
        .retain_visible_binding_custody("activationReceiver")
        .unwrap()
        .unwrap();
    let before = destination.residency();
    assert!(matches!(
        destination.export_shared(&payload),
        Err(ResidentError::ForeignCustody)
    ));
    assert!(matches!(
        destination.export_custody(wrong_owner),
        Err(ResidentError::ForeignCustody)
    ));
    assert_eq!(
        destination.residency(),
        before,
        "foreign export cannot attach another owner's metadata"
    );
    let consumed = source.export_custody(payload).unwrap();
    assert!(Arc::ptr_eq(&consumed.provenance, &original));
    let imported = destination.import_parcel(shared, RealmId::ROOT).unwrap();
    let repeated = destination.import_parcel(consumed, RealmId::ROOT).unwrap();
    assert!(Arc::ptr_eq(&imported.provenance, &original));
    assert!(Arc::ptr_eq(&repeated.provenance, &original));
    drop(source);

    let receiver = destination
        .retain_visible_binding_custody("activationReceiver")
        .unwrap()
        .unwrap();
    let activation = suspended(
        source_action(&mut destination, |destination, _| {
            destination.run_rooted_application(
                "importedOriginalRequest",
                &receiver,
                &imported,
                RealmId::ROOT,
                None,
            )
        })
        .unwrap(),
    );
    let site = parked_site(&mut destination, &activation);
    let parked = destination.parked_program_provenance(&activation).unwrap();
    assert!(parked.sites[&site].same_metadata(&original.sites[&site]));
    assert!(
        parked.authenticated_inputs[&site]
            .same_selected_acquisitions(&original.authenticated_inputs[&site]),
        "the original selected immutable interface view survives source retirement"
    );
    let realm = destination.parked_realm(&activation).unwrap();
    let retained_context = original.authenticated_inputs[&site].types.interfaces();
    let certification = fixture.producer.certification.as_ref().unwrap();
    let output = certification.original_output().unwrap();
    let compiler_source = certification
        .ordinary_original()
        .unwrap()
        .validated_original_source(
            &fixture.producer.prepared(),
            &output.certified_groups,
            output.pending_imports(),
            &output.package_interfaces,
            &fixture.producer.table(),
            &fixture.producer.asks,
        )
        .unwrap();
    let compiler_context = compiler_source.execution().context().clone();
    let site_metadata = &original.sites[&site];
    assert_eq!(site_metadata.inputs.len(), 2);
    let input_witness = site_metadata.input_type_witnesses[0].as_ref().unwrap();
    let result_witness = site_metadata.input_type_witnesses[1].as_ref().unwrap();
    assert!(result_witness.signature().names().iter().any(|name| {
        name.module() == "Tidepool.Agent.Reply.Internal" && name.occurrence() == "ResponseResult"
    }));
    let package_types = compiler_source
        .project_type_interfaces(&[input_witness], &[])
        .unwrap();
    let expected_types = compiler_source
        .project_type_interfaces(&[result_witness], &[])
        .unwrap();
    assert!(
        !package_types.same_authenticated_interfaces(&expected_types),
        "ResponseResult () retains its original home interface beyond package-only Int -> Int"
    );
    assert!(
        retained_context.same_authenticated_interfaces(&expected_types),
        "the joint request projection retains exactly the sealed response interface closure"
    );
    let producer = compiler_context.toolchain_identity_sha256();
    assert_ne!(producer, [0; 32]);
    assert_eq!(retained_context.toolchain_identity_sha256(), producer);
    assert_eq!(
        only_execution(&original.authenticated_inputs[&site])
            .evidence
            .context()
            .toolchain_identity_sha256(),
        producer
    );
    assert!(
        !only_execution(&original.authenticated_inputs[&site])
            .evidence
            .context()
            .artifact_view()
            .descriptors()
            .is_empty(),
        "native execution authority survives the type-only projection"
    );
    let mut repeated_provenance = (*original).clone();
    repeated_provenance.merge(&original).unwrap();
    assert!(repeated_provenance.same_selected_acquisitions(&original));
    assert!(
        !compiler_context.artifact_view().descriptors().is_empty(),
        "the compiler proof retains its original home closure before type projection"
    );
    let input_only = OriginalSiteTypes::Inputs(Arc::clone(retained_context));
    assert!(!original.authenticated_inputs[&site]
        .types
        .same_authenticated_types(&input_only));
    let package_only = OriginalSiteTypes::Inputs(Arc::new(package_types));
    assert!(!input_only.same_authenticated_types(&package_only));
    let mut conflicting = (*original).clone();
    conflicting.authenticated_inputs.insert(
        site,
        AuthenticatedInputContext {
            types: package_only,
            execution: original.authenticated_inputs[&site].execution.clone(),
        },
    );
    assert!(
        matches!(
            repeated_provenance.merge(&conflicting),
            Err(ProgramProvenanceError::AuthenticatedInputTypeContext { site: rejected, .. })
                if rejected == site
        ),
        "same site metadata cannot replace its retained authenticated interface context"
    );
    assert!(
        repeated_provenance.same_selected_acquisitions(&original),
        "context collision is atomic"
    );
    let input = destination
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    let observations = destination.request_site_type_evidence(site).unwrap();
    assert_ne!(
        observations.commitment(),
        input.type_evidence().commitment(),
        "request authority commitment includes original compiler authentication"
    );
    let authenticated = parked.authenticated_inputs[&site]
        .types
        .request_for(&original.sites[&site])
        .unwrap();
    let repeated_evidence = destination
        .state
        .prepared()
        .unwrap()
        .authenticated_request_types(authenticated)
        .unwrap();
    assert!(Arc::ptr_eq(
        repeated_evidence.request_types(),
        input.type_evidence().request_types()
    ));
    assert_eq!(
        observations.commitment(),
        repeated_evidence.site_graph().commitment()
    );
    assert_eq!(
        repeated_evidence.commitment(),
        input.type_evidence().commitment()
    );
    let request_context = input
        .type_evidence()
        .annotations(RequestHelperRecipe::None)
        .compile_context(None)
        .unwrap();
    assert_eq!(
        request_context.declarations().toolchain_identity_sha256(),
        producer
    );
    assert_interface_only_roles_without_native_selection(request_context.declarations());
    assert!(request_context.declarations().lexical_graph().is_empty());
    assert!(request_context
        .declarations()
        .select_original_type_interfaces(&[result_witness], &[])
        .unwrap()
        .same_authenticated_interfaces(retained_context));
    let compile_context = input
        .type_evidence()
        .annotations(RequestHelperRecipe::None)
        .compile_context(Some(&compiler_context))
        .unwrap();
    assert_eq!(
        compile_context.declarations().toolchain_identity_sha256(),
        producer
    );
    assert_eq!(input.input_type(), original.sites[&site].inputs[0].ty);
    assert!(Arc::ptr_eq(&input.custody.provenance, &parked));
    drop(imported);
    destination.settle_dropped_custody();
    drop(repeated);
    destination.settle_dropped_custody();
    let mut remaining_holes = destination
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(remaining_holes.remove(activation.cont_id()));
    let parked_count = destination.parked_count();
    assert!(destination.abort_continuation(activation.cont_id()).is_ok());
    assert_eq!(
        destination
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>(),
        remaining_holes
    );
    assert_eq!(destination.parked_count(), parked_count - 1);
    assert!(destination.parked_program_provenance(&activation).is_none());
    drop(input);
    drop(receiver);
    assert_eq!(destination.outstanding_custody(), 0);
}

fn shared_request_recipe() -> (tempfile::TempDir, Arc<InputRecipe>) {
    let (root, base) = InputFixture::source_recipe(false);
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join("ProvenanceSharedRequest.hs"),
        include_str!("fixtures/ProvenanceSharedRequest.hs"),
    )
    .unwrap();
    let mut include = base.include.clone();
    include.push(home);
    let recipe = Arc::new(InputRecipe::capture(
        insert_preamble_imports(
            &insert_preamble_imports(&base.preamble, "Data.Text (Text)"),
            "qualified ProvenanceSharedRequest as Shared",
        ),
        base.row.clone(),
        include,
    ));
    (root, recipe)
}

// Resident cells issue private drivers. A custom template would produce
// ordinary module evidence and miss the shared private-driver case.
fn compile_request_cell(
    source: &mut TestSession,
    recipe: &InputRecipe,
    execution: &Arc<crate::session::PrivateExecutionAdmission>,
    text: &str,
) -> (Vec<BoundBinder>, CompiledTurn) {
    source
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..source.public_context()
        })
        .unwrap();
    let specification = tidepool_extract_cmd::WorldCellRecipe {
        source: text.to_owned(),
        environment: tidepool_extract_cmd::WorldCellEnvironment::Resident {
            preamble: crate::session::resident_world_cell_environment(&recipe.preamble, ""),
            effect_row: recipe.row.clone(),
        },
    };
    let admission = super::world_cell_test_support::plan_fixture_specification_for(
        &mut source.resident,
        Arc::new(specification),
        execution.clone(),
    )
    .unwrap();
    let cell = finish_fixture_cell(source, admission).unwrap();
    let last = cell.checked.items.len() - 1;
    // A prologue can precede one or more declarations before the statement.
    for index in 0..last {
        let item = cell.checked.checked_item(index).unwrap();
        assert!(item.planned_declaration().is_some());
        source_action(source, |source, _| {
            let reservation = source
                .admit_checked_item(cell.prefix.clone(), item)
                .unwrap();
            source.adopt_checked_declaration(reservation).unwrap();
        });
    }
    let (bound, compiled, _) = cell.compile_binding(source, last);
    (bound, compiled)
}

#[test]
fn checked_request_reuses_the_same_site_after_importing_a_previous_value() {
    let (root, recipe) = shared_request_recipe();
    let session = SessionId(1816);
    let mut source = InputFixture::fresh_in(session, &root, &recipe);
    let previous = begin_fixture_execution(&mut source);
    let (bound, producer) = compile_request_cell(
        &mut source,
        &recipe,
        &previous,
        r#"import qualified Data.Text as Question
firstQuestion = Question.pack "first question"
saved <- do
  answer <- Shared.emit firstQuestion
  pure ("second question" :: Text, answer)"#,
    );
    let reservation = suspended(
        source_action(&mut source, |source, _| {
            source.run_checked_fixture(producer.code(), &bound)
        })
        .unwrap(),
    );
    let fixture = InputFixture {
        root,
        session,
        recipe: recipe.clone(),
        producer,
    };
    let (submission, activation) = fixture.deliver(&mut source, reservation, 1);
    let first_site = parked_site(&mut source, &activation);
    let realm = source.parked_realm(&activation).unwrap();
    let input = source
        .capture_activation_input(&activation, realm, first_site)
        .unwrap();
    assert_eq!(
        preview_in_receiver(&mut source, input, &recipe),
        serde_json::json!(["first question", false]),
    );
    assert!(matches!(
        fixture.resume_activation(&mut source, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut source, submission),
        ResidentOutcome::Completed { .. }
    ));
    publish_checked_fixture(&mut source, &previous, 1);
    source.set_run_context(source.public_context()).unwrap();
    source.retire_scope(previous.private_scope());

    let execution = begin_fixture_execution(&mut source);
    let (bound, producer) = compile_request_cell(
        &mut source,
        &recipe,
        &execution,
        "let askAgain :: Int -> Eff '[Replies] ()\n    askAgain _ = Shared.emit (fst saved)",
    );
    assert!(matches!(
        source_action(&mut source, |source, _| source
            .run_checked_fixture(producer.code(), &bound))
        .unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    let action = source
        .retain_visible_binding_custody("askAgain")
        .unwrap()
        .unwrap();
    let reservation = suspended(
        source_action(&mut source, |source, _| {
            source.run_rooted_entry("askAgain", action, 1, RealmId::ROOT, None)
        })
        .unwrap(),
    );
    let fixture = InputFixture {
        producer,
        ..fixture
    };
    let (submission, activation) = fixture.deliver(&mut source, reservation, 2);
    let site = parked_site(&mut source, &activation);
    assert_eq!(site, first_site);
    let realm = source.parked_realm(&activation).unwrap();
    let provenance = source.parked_program_provenance(&activation).unwrap();
    let contexts = provenance.authenticated_inputs[&site]
        .execution
        .contexts()
        .collect::<Vec<_>>();
    assert!(
        contexts.len() >= 2,
        "the previous value retained the same callable site"
    );
    let input = source
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    assert_eq!(input.display.agreeing.len() + 1, contexts.len());
    let mut reverse = OriginalExecutionContexts::Unique(Arc::clone(contexts.last().unwrap()));
    for context in contexts.iter().rev() {
        reverse.merge(&OriginalExecutionContexts::Unique(Arc::clone(context)));
    }
    let repeated = reverse.capture_display(site, &input.prototype).unwrap();
    assert_eq!(
        repeated.execution_digest(),
        input.display.execution_digest()
    );
    assert!(Arc::ptr_eq(&repeated.renderer, &input.display.renderer));
    source.set_run_context(source.public_context()).unwrap();
    assert_eq!(
        preview_in_receiver(&mut source, input, &fixture.recipe),
        serde_json::json!(["second question", false]),
    );
    assert!(matches!(
        fixture.resume_activation(&mut source, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut source, submission),
        ResidentOutcome::Completed { .. }
    ));
}

#[test]
fn checked_request_refuses_changed_private_instances() {
    let (root, recipe) = shared_request_recipe();
    let session = SessionId(1817);
    let mut source = InputFixture::fresh_in(session, &root, &recipe);
    // Keep the source generation, input and helper identical. In particular,
    // the locally defined class contributes a non-orphan instance.
    let mut inputs = Vec::new();
    for (index, declaration) in [
        "neutralMarker = (0 :: Int)",
        "class Marker a\ninstance Marker Int",
        "{-# LANGUAGE TypeFamilies #-}\ntype family Marker a\ntype instance Marker Int = Bool",
    ]
    .into_iter()
    .enumerate()
    {
        let execution = begin_fixture_execution(&mut source);
        let (bound, producer) = compile_request_cell(
            &mut source,
            &recipe,
            &execution,
            &format!("{declaration}\n_ <- Shared.emit \"same\""),
        );
        assert!(bound.is_empty());
        let fixture = InputFixture {
            root: tempfile::tempdir().unwrap(),
            session,
            recipe: recipe.clone(),
            producer,
        };
        let reservation = fixture.start(&mut source);
        let (submission, activation) = fixture.deliver(&mut source, reservation, index as i64 + 1);
        let site = parked_site(&mut source, &activation);
        let realm = source.parked_realm(&activation).unwrap();
        inputs.push(
            source
                .capture_activation_input(&activation, realm, site)
                .unwrap(),
        );
        assert!(matches!(
            fixture.resume_activation(&mut source, activation),
            ResidentOutcome::Completed { .. }
        ));
        assert!(matches!(
            settle_request_submission(&mut source, submission),
            ResidentOutcome::Completed { .. }
        ));
        source.set_run_context(source.public_context()).unwrap();
    }
    for changed in &inputs[1..] {
        assert_eq!(inputs[0].site, changed.site);
        assert_conflicting_displays(&inputs[0], changed);
    }
}

#[test]
fn shared_request_site_composes_but_demands_unique_original_preview_context() {
    // Two independent values carry the same imported site into the request.
    use proptest::prelude::*;
    use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};

    let (root, recipe) = shared_request_recipe();
    let session = SessionId(1791);
    let mut source = InputFixture::fresh_in(session, &root, &recipe);
    let actual_source = source.public_source.original_source().clone();
    let execution = begin_fixture_execution(&mut source);
    source
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..source.public_context()
        })
        .unwrap();
    let source_text = format!(
        "{}\n{}",
        include_str!("fixtures/provenance-shared-request-receiver.hs"),
        include_str!("fixtures/provenance-shared-request-producer.hs"),
    );
    let checked = check_fixture_cell(&mut source, &recipe, &source_text, execution.clone(), 0);
    assert_eq!(checked.checked.items.len(), 2);
    let (receiver_bound, receiver_code, receiver_reservation) =
        checked.compile_binding(&mut source, 0);
    assert_eq!(receiver_bound.len(), 3);
    assert!(matches!(
        source_action(&mut source, |source, _| {
            source.run_checked_fixture(receiver_code.code(), &receiver_bound)
        })
        .unwrap(),
        ResidentOutcome::CompletedWithoutResult { .. }
    ));
    let receiver = source
        .retain_visible_binding_custody("sharedReceiver")
        .unwrap()
        .unwrap();
    let receiver_original = Arc::clone(&receiver.provenance);
    let receiver_parcel = source.export_custody(receiver).unwrap();
    let (producer_bound, producer, producer_reservation) = checked.compile_binding(&mut source, 1);
    let [producer_binder] = producer_bound.as_slice() else {
        panic!("one genuine request-producing callable")
    };
    assert!(matches!(
        source_action(&mut source, |source, _| {
            source.run_checked_fixture(producer.code(), std::slice::from_ref(producer_binder))
        })
        .unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    let action = source
        .retain_visible_binding_custody("sharedProducer")
        .unwrap()
        .unwrap();
    let reservation = suspended(
        source_action(&mut source, |source, _| {
            source.run_rooted_entry("sharedSiteRequest", action, 1, RealmId::ROOT, None)
        })
        .unwrap(),
    );
    let submission = settle_request_reservation(&mut source, reservation, 1);
    let payload = source
        .live_payload_handle(submission.cont_id())
        .unwrap()
        .unwrap();
    let original = Arc::clone(&payload.provenance);
    let parcel = source.export_custody(payload).unwrap();
    let receiver_root = tempfile::tempdir().unwrap();
    let mut destination = InputFixture::fresh_in(SessionId(1792), &receiver_root, &recipe);
    let receiver = destination
        .import_parcel(receiver_parcel, RealmId::ROOT)
        .unwrap();
    assert!(Arc::ptr_eq(&receiver.provenance, &receiver_original));
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer,
    };
    let overlap = original
        .authenticated_inputs
        .iter()
        .filter_map(|(site, context)| {
            receiver_original
                .authenticated_inputs
                .get(site)
                .map(|other| (*site, context, other))
        })
        .collect::<Vec<_>>();
    assert!(
        !overlap.is_empty(),
        "the unused imported function carries its genuinely issued request site"
    );
    for (site, left, right) in &overlap {
        assert!(original.sites[site].same_metadata(&receiver_original.sites[site]));
        assert_eq!(
            left.types.interfaces().semantic_sha256(),
            right.types.interfaces().semantic_sha256()
        );
        assert!(
            left.types.same_authenticated_types(&right.types),
            "composition requires identical authenticated TYPE acquisitions"
        );
        assert!(
            !left
                .execution
                .same_authenticated_execution(&right.execution),
            "different original output environments survive issuance"
        );
        for provenance in [&original, &receiver_original] {
            assert!(
                Arc::ptr_eq(
                    &provenance.original_sources.require_unique(*site).unwrap(),
                    &actual_source,
                ),
                "installed values retain the actual producing source"
            );
        }
    }
    let mut composed = (*receiver_original).clone();
    composed
        .merge(&original)
        .expect("compatible unused sites cannot block rooted application");
    let (_, left, right) = overlap[0];
    let pool = [left.execution.clone(), right.execution.clone()];
    let fold = |indices: &[usize]| {
        let mut contexts = pool[indices[0]].clone();
        for index in &indices[1..] {
            contexts.merge(&pool[*index]);
        }
        contexts
    };
    let mut config = Config::default();
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
    }
    let mut config = proptest::test_runner::contextualize_config(config);
    config.source_file = Some(file!());
    config.test_name = Some(concat!(
        module_path!(),
        "::shared_request_site_composes_but_demands_unique_original_preview_context"
    ));
    TestRunner::new(config)
        .run(
            &(proptest::collection::vec(0usize..2, 2..24), any::<usize>()),
            |(indices, split)| {
                // Independent list oracle: flatten captured identities, sort, dedup.
                let mut expected = indices
                    .iter()
                    .flat_map(|index| {
                        pool[*index]
                            .contexts()
                            .map(|context| context.evidence.identity())
                    })
                    .collect::<Vec<_>>();
                expected.sort();
                expected.dedup();
                let result = fold(&indices);
                let actual = result
                    .contexts()
                    .map(|context| context.evidence.identity())
                    .collect::<Vec<_>>();
                prop_assert_eq!(actual, expected);
                let mut reversed = indices.clone();
                reversed.reverse();
                prop_assert!(result.same_authenticated_execution(&fold(&reversed)));
                let mut repeated = result.clone();
                repeated.merge(&result);
                prop_assert!(result.same_authenticated_execution(&repeated));
                let split = 1 + split % (indices.len() - 1);
                let mut associated = fold(&indices[..split]);
                associated.merge(&fold(&indices[split..]));
                prop_assert!(result.same_authenticated_execution(&associated));
                Ok(())
            },
        )
        .unwrap();
    let original_context = left.execution.contexts().next().unwrap();
    let duplicate = OriginalExecutionContexts::Unique(OriginalExecutionContext::capture(
        Arc::clone(&original_context.evidence),
    ));
    let mut repeated = left.execution.clone();
    repeated.merge(&duplicate);
    assert!(
        Arc::ptr_eq(repeated.contexts().next().unwrap(), original_context),
        "exact semantic duplicates retain the original context owner"
    );

    // Negative metadata tampering is observation-only: it cannot mint a native
    // site or input authority. A lower sorted row exposes partial insertion.
    let (site, _, _) = overlap[0];
    let mut conflicting = (*original).clone();
    let mut fresh = original.sites[&site].clone();
    fresh.site = 0;
    assert!(!receiver_original.sites.contains_key(&0));
    conflicting.sites.insert(0, fresh);
    conflicting
        .sites
        .get_mut(&site)
        .unwrap()
        .ty
        .push_str(" tampered");
    let mut unchanged = (*receiver_original).clone();
    let refused = unchanged.merge(&conflicting);
    assert!(
        matches!(refused, Err(ProgramProvenanceError::NativeSiteAuthority(_))),
        "issued companion authentication precedes generic site comparison: {refused:?}"
    );
    assert!(unchanged.same_selected_acquisitions(&receiver_original));

    let imported = destination.import_parcel(parcel, RealmId::ROOT).unwrap();
    assert!(Arc::ptr_eq(&imported.provenance, &original));
    let activation = suspended(
        source_action(&mut destination, |destination, _| {
            destination.run_rooted_application(
                "sharedOriginalRequest",
                &receiver,
                &imported,
                RealmId::ROOT,
                None,
            )
        })
        .unwrap(),
    );
    let demanded = parked_site(&mut destination, &activation);
    assert!(
        overlap.iter().any(|(site, _, _)| *site == demanded),
        "the real continuation executes the shared site, not an unrelated constructed row"
    );
    let parked = destination.parked_program_provenance(&activation).unwrap();
    assert!(parked.same_selected_acquisitions(&composed));
    assert!(Arc::ptr_eq(
        &parked.original_sources.require_unique(demanded).unwrap(),
        &actual_source,
    ));
    assert!(
        !Arc::ptr_eq(&actual_source, destination.public_source.original_source(),),
        "the receiving source cannot restamp the transferred site"
    );
    let expected = parked.authenticated_inputs[&demanded]
        .execution
        .contexts()
        .map(|context| context.evidence.identity())
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 2);
    let realm = destination.parked_realm(&activation).unwrap();
    let handles = destination.value_handle_count();
    let roots = destination.persistent_roots_count();
    let custody = destination.outstanding_custody();
    let holes = destination
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let visibility = destination.public_visibility_snapshot_in(destination.public_scope());
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    assert!(
        matches!(destination.capture_activation_input(&activation, realm, demanded),
        Err(ResidentError::AmbiguousActivationInputOriginalContext {site, contexts})
        if site == demanded && contexts == expected)
    );
    assert!(matches!(
        destination.capture_activation_input(&activation, realm, demanded.wrapping_add(1)),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    assert_eq!(destination.value_handle_count(), handles);
    assert_eq!(destination.persistent_roots_count(), roots);
    assert_eq!(destination.outstanding_custody(), custody);
    assert_eq!(
        destination
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        holes
    );
    assert_eq!(
        destination.public_visibility_snapshot_in(destination.public_scope()),
        visibility
    );
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        submissions,
        "ambiguity refuses before mount, preview compilation or display execution"
    );
    assert!(destination
        .state
        .bindings()
        .resolve("sessionInput")
        .is_none());

    assert!(matches!(
        fixture.resume_activation(&mut destination, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut source, submission),
        ResidentOutcome::Completed { .. }
    ));
    drop(imported);
    drop(receiver);
    // Completed checked outputs still own their resolved input loans.
    drop(checked);
    drop(receiver_code);
    drop(receiver_reservation);
    drop(producer_reservation);
    drop(fixture);
    source.set_run_context(source.public_context()).unwrap();
    source.retire_scope(execution.private_scope());
    drop(execution);
    assert_eq!(source.outstanding_custody(), 0);
    assert_eq!(source.parked_count(), 0);
    assert_eq!(destination.outstanding_custody(), 0);
    assert_eq!(destination.parked_count(), 0);
}

#[test]
fn activation_authentication_follows_selected_native_sites_through_custody() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};

    let (root, base) = InputFixture::source_recipe(false);
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join("ProvenanceSharedRequest.hs"),
        include_str!("fixtures/ProvenanceSharedRequest.hs"),
    )
    .unwrap();
    let mut include = base.include.clone();
    include.push(home);
    let recipe = Arc::new(InputRecipe::capture(
        insert_preamble_imports(
            &base.preamble,
            "qualified ProvenanceSharedRequest as Shared",
        ),
        base.row.clone(),
        include,
    ));
    let session = SessionId(1793);
    let mut source = InputFixture::fresh_in(session, &root, &recipe);
    let execution = begin_fixture_execution(&mut source);
    source
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..source.public_context()
        })
        .unwrap();
    let checked = check_fixture_cell(
        &mut source,
        &recipe,
        include_str!("fixtures/activation-selected-site-segment.hs"),
        execution.clone(),
        0,
    );
    assert_eq!(checked.checked.items.len(), 4);
    let mut outputs = Vec::new();
    let mut values = Vec::new();
    for index in 0..4 {
        let (bound, compiled, _) = checked.compile_binding(&mut source, index);
        assert!(
            compiled
                .certification
                .as_ref()
                .and_then(|certification| certification.checked_execution())
                .is_some(),
            "item {index} retains its compiler-issued checked execution"
        );
        let [binder] = bound.as_slice() else {
            panic!("each selected-site fixture item binds one value");
        };
        assert!(matches!(
            source_action(&mut source, |source, _| source
                .run_checked_fixture(compiled.code(), std::slice::from_ref(binder)))
            .unwrap(),
            ResidentOutcome::Completed { .. }
        ));
        let binding = SessionVarId::from_extract(binder.var_id);
        assert_eq!(
            source
                .current_binding_in(execution.private_scope(), &binder.name)
                .unwrap()
                .0,
            binding,
            "native settlement owns the exact private binding"
        );
        assert!(source
            .current_binding_in(source.public_scope(), &binder.name)
            .is_none());
        values.push(
            source
                .retain_binding_custody_in(execution.private_scope(), &binder.name, binding)
                .expect("retain the exact settled binding in its private scope")
                .expect("the checked native binding remains visible in its issuing scope"),
        );
        outputs.push(compiled);
    }

    let entries = outputs
        .iter()
        .map(|output| {
            output
                .certification
                .as_ref()
                .unwrap()
                .checked_execution()
                .unwrap()
                .typed_entry()
        })
        .collect::<Vec<_>>();
    for entry in &entries[1..] {
        assert_eq!(entry.origin(), entries[0].origin());
        assert_eq!(entry.plan_digest(), entries[0].plan_digest());
        assert_ne!(entry.entry(), entries[0].entry());
    }

    // The fixture's shared action calls one OPAQUE home function. Its actual
    // original wire supplies the site ID; the other action's input is Int.
    // Neither expected membership set uses the provenance admission algorithm.
    let shared_sites = outputs[1]
        .certification
        .as_ref()
        .unwrap()
        .original_output()
        .unwrap()
        .certified_groups
        .iter()
        .filter(|group| group.owner().module == "ProvenanceSharedRequest")
        .flat_map(|group| group.group().definitions().sites())
        .filter(|site| !site.inputs.is_empty())
        .map(|site| site.site)
        .collect::<std::collections::BTreeSet<_>>();
    let local_sites = outputs[2]
        .asks
        .iter()
        .filter(|site| site.inputs.first().is_some_and(|input| input.ty == "Int"))
        .map(|site| site.site)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(shared_sites.len(), 1, "genuine imported native site");
    assert_eq!(local_sites.len(), 1, "genuine authored Int request site");
    assert!(shared_sites.is_disjoint(&local_sites));
    let expected = [
        std::collections::BTreeSet::new(),
        shared_sites.clone(),
        local_sites.clone(),
        std::collections::BTreeSet::new(),
    ];
    assert!(
        shared_sites.iter().all(|site| {
            source
                .state
                .prepared()
                .unwrap()
                .request_site_type_evidence(*site)
                .is_some()
        }),
        "the machine retains the selected callable's site after unrelated target installation"
    );
    assert!(
        shared_sites
            .iter()
            .all(|site| { values[1].provenance.authenticated_inputs.contains_key(site) }),
        "the earlier callable still owns its authenticated site custody"
    );
    let reobserved = outputs
        .iter()
        .map(|output| {
            let code = output.code();
            let mut metadata = code
                .provenance
                .get()
                .expect("actual installation populated the immutable plan")
                .instantiate(&source.display_owners);
            Arc::make_mut(&mut metadata).original_sources = NativeSourceCustody::default();
            metadata
        })
        .collect::<Vec<_>>();
    for (output, retained) in outputs.iter().zip(&reobserved) {
        let mut recomputed = CompiledProvenancePlan::build(&output.code())
            .unwrap()
            .instantiate(&source.display_owners);
        Arc::make_mut(&mut recomputed).original_sources = NativeSourceCustody::default();
        assert!(
            retained.same_selected_acquisitions(&recomputed),
            "retained plan agrees with fresh selected-fact recomputation"
        );
        for (site, input) in &retained.authenticated_inputs {
            let owner = only_execution(input);
            let independent = only_execution(&recomputed.authenticated_inputs[site]);
            assert!(
                !Arc::ptr_eq(owner, independent),
                "runtime execution owners remain fresh"
            );
        }
        let weak = recomputed
            .authenticated_inputs
            .values()
            .next()
            .map(|input| Arc::downgrade(only_execution(input)));
        drop(recomputed);
        if let Some(weak) = weak {
            assert!(
                weak.upgrade().is_none(),
                "compiled plan never retains runtime execution owners"
            );
        }
    }
    for (index, (value, output)) in values.iter().zip(&outputs).enumerate() {
        assert_eq!(
            value
                .provenance
                .authenticated_inputs
                .keys()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            expected[index],
            "item {index}: available originals do not select an executable site"
        );
        let selected = output
            .certification
            .as_ref()
            .unwrap()
            .checked_execution()
            .unwrap()
            .selected_native_sites();
        assert!(
            value
                .provenance
                .native_sites
                .same_selected_acquisitions(selected),
            "settled custody retains exactly the issuer's selected native rows"
        );
        assert!(
            reobserved[index]
                .native_sites
                .same_selected_acquisitions(selected),
            "later installation cannot widen earlier native site authority"
        );
        assert_eq!(
            selected
                .ids()
                .filter(|site| shared_sites.contains(site) || local_sites.contains(site))
                .collect::<std::collections::BTreeSet<_>>(),
            expected[index],
            "issued selection follows the authored target, independently of installed custody"
        );
        assert!(
            same_selected_input_contexts(
                &reobserved[index].authenticated_inputs,
                &value.provenance.authenticated_inputs
            ),
            "later native installation preserves the earlier target's exact authority"
        );
        // Each item retains its own compiler-issued census. Available native
        // owners and later items need not contribute metadata to every item.
        for site in &output.asks {
            assert!(
                value
                    .provenance
                    .sites
                    .get(&site.site)
                    .is_some_and(|retained| retained.same_metadata(site)),
                "issued site metadata remains unchanged on item {index}: {}",
                site.site,
            );
        }
    }

    for (index, (source_text, expected_sites)) in [
        ("let selectedAlias = selectedAction", &shared_sites),
        ("let consecutiveAlias = selectedAlias", &shared_sites),
        ("let unrelatedAlias = unrelatedValue", &expected[0]),
    ]
    .into_iter()
    .enumerate()
    {
        let alias = check_fixture_cell(&mut source, &recipe, source_text, execution.clone(), 0);
        let (bound, compiled, _) = alias.compile_binding(&mut source, 0);
        let [binder] = bound.as_slice() else {
            panic!("retained import control binds one alias");
        };
        let before_run = source_action(&mut source, |source, _| {
            source
                .admit_turn_code_in(
                    source.run_context.lexical_scope,
                    compiled.code(),
                    TurnInstallationAdmission::Compilation,
                )
                .and_then(|admission| {
                    source
                        .provenance_for(&admission)
                        .map(|prepared| prepared.metadata)
                })
                .unwrap()
        });
        if index == 0 {
            let previous = source.run_context();
            let sibling = begin_fixture_execution(&mut source);
            source
                .set_run_context(SessionRunContext {
                    lexical_scope: sibling.private_scope(),
                    ..previous
                })
                .unwrap();
            let roots = source.persistent_roots_count();
            let prefix = alias.prefix.snapshot();
            let original_visibility =
                source.public_visibility_snapshot_in(execution.private_scope());
            let sibling_visibility = source.public_visibility_snapshot_in(sibling.private_scope());
            let refused = source_action(&mut source, |source, _| {
                source.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
            });
            let observation = match &refused {
                Ok(_) => "execution admitted".to_owned(),
                Err(error) => format!("{error:?}").chars().take(1024).collect(),
            };
            assert!(
                matches!(
                    refused,
                    Err(ResidentError::Session(SessionError::StaleStagedDeclaration))
                ),
                "the checked execution requires its original lexical lease: {observation}"
            );
            assert!(Arc::ptr_eq(&prefix, &alias.prefix.snapshot()));
            assert_eq!(
                source.public_visibility_snapshot_in(execution.private_scope()),
                original_visibility
            );
            assert_eq!(
                source.public_visibility_snapshot_in(sibling.private_scope()),
                sibling_visibility
            );
            assert_eq!(source.persistent_roots_count(), roots);
            assert!(source.state.binding_provenance(binder.var_id).is_none());
            source.retire_scope(sibling.private_scope());
            let retired_visibility =
                source.public_visibility_snapshot_in(execution.private_scope());
            let roots = source.persistent_roots_count();
            let refused = source_action(&mut source, |source, _| {
                source.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
            });
            let observation = match &refused {
                Ok(_) => "execution admitted".to_owned(),
                Err(error) => format!("{error:?}").chars().take(1024).collect(),
            };
            assert!(
                matches!(
                    refused,
                    Err(ResidentError::Session(SessionError::SourceAdmission(
                        super::super::SourceAdmissionError::MissingTargetLease { scope }
                    ))) if scope == sibling.private_scope()
                ),
                "retired execution refuses at source target admission: {observation}"
            );
            assert!(Arc::ptr_eq(&prefix, &alias.prefix.snapshot()));
            assert_eq!(
                source.public_visibility_snapshot_in(execution.private_scope()),
                retired_visibility
            );
            assert_eq!(source.persistent_roots_count(), roots);
            assert!(source.state.binding_provenance(binder.var_id).is_none());
            source.set_run_context(previous).unwrap();
            assert!(
                same_selected_input_contexts(
                    &source_action(&mut source, |source, _| {
                        source
                            .admit_turn_code_in(
                                source.run_context.lexical_scope,
                                compiled.code(),
                                TurnInstallationAdmission::Compilation,
                            )
                            .and_then(|admission| {
                                source
                                    .provenance_for(&admission)
                                    .map(|prepared| prepared.metadata)
                            })
                            .unwrap()
                            .authenticated_inputs
                            .clone()
                    }),
                    &before_run.authenticated_inputs
                ),
                "failed and retired scope observations do not poison the immutable plan"
            );
        }
        assert!(matches!(
            source_action(&mut source, |source, _| source
                .run_checked_fixture(compiled.code(), std::slice::from_ref(binder)))
            .unwrap(),
            ResidentOutcome::Completed { .. }
        ));
        let original = source
            .state
            .binding_provenance(binder.var_id)
            .unwrap()
            .clone();
        assert_eq!(
            original
                .authenticated_inputs
                .keys()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            *expected_sites,
            "implicit retained imports carry exactly their original authority"
        );
        assert!(
            compiled.code().provenance.get().is_some(),
            "successful installation retains the already observed immutable plan"
        );
        assert!(
            same_selected_input_contexts(
                &before_run.authenticated_inputs,
                &original.authenticated_inputs,
            ),
            "the one successful run retains its unconsumed admission's binding lineage"
        );
    }

    let mut config = Config::default();
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
    }
    let mut config = proptest::test_runner::contextualize_config(config);
    config.source_file = Some(file!());
    config.test_name = Some(concat!(
        module_path!(),
        "::activation_authentication_follows_selected_native_sites_through_custody"
    ));
    let mut runner = TestRunner::new(config);
    runner
        .run(
            &prop::collection::vec((0_usize..4, any::<bool>()), 0..48),
            |history| {
                let mut composed = (*values[0].provenance).clone();
                let mut oracle = std::collections::BTreeSet::new();
                let mut native_oracle = values[0]
                    .provenance
                    .native_sites
                    .ids()
                    .collect::<std::collections::BTreeSet<_>>();
                for (index, after_installation) in history {
                    let observed = if after_installation {
                        &reobserved[index]
                    } else {
                        &values[index].provenance
                    };
                    composed.merge(observed).unwrap();
                    oracle.extend(expected[index].iter().copied());
                    native_oracle.extend(values[index].provenance.native_sites.ids());
                    prop_assert_eq!(
                        composed
                            .native_sites
                            .ids()
                            .collect::<std::collections::BTreeSet<_>>(),
                        native_oracle.clone()
                    );
                    prop_assert_eq!(
                        composed
                            .authenticated_inputs
                            .keys()
                            .copied()
                            .collect::<std::collections::BTreeSet<_>>(),
                        oracle.clone()
                    );
                    for site in &oracle {
                        let owner = if shared_sites.contains(site) { 1 } else { 2 };
                        prop_assert!(composed.authenticated_inputs[site]
                            .same_selected_acquisitions(
                                &values[owner].provenance.authenticated_inputs[site]
                            ));
                    }
                }
                Ok(())
            },
        )
        .unwrap();

    let issued_request = values[1]
        .provenance
        .sites
        .values()
        .find(|site| shared_sites.contains(&site.site))
        .unwrap();
    let mut conflicting_observation = issued_request.clone();
    conflicting_observation.inputs.clear();
    conflicting_observation.input_type_witnesses.clear();
    let observed_only = ProgramProvenance::from_sites(&[conflicting_observation]).unwrap();
    assert!(
        observed_only.native_sites.ids().next().is_none(),
        "public sidecar construction cannot issue original native authority"
    );
    assert!(
        !observed_only.has_completion_site(issued_request.site),
        "an unsealed zero-input observation cannot issue completion authority"
    );
    for (left, right) in [
        (values[1].provenance.as_ref(), &observed_only),
        (&observed_only, values[1].provenance.as_ref()),
    ] {
        let mut combined = left.clone();
        let before = combined.clone();
        assert!(
            combined.merge(right).is_err(),
            "native input and observed completion cannot share one site id"
        );
        assert!(
            combined.same_selected_acquisitions(&before),
            "refused authority composition is atomic"
        );
    }

    let receiver_parcel = source.export_custody(values.remove(0)).unwrap();
    let action = values.remove(0);
    let reservation = suspended(
        source_action(&mut source, |source, _| {
            source.run_rooted_entry("selectedAction", action, 1, RealmId::ROOT, None)
        })
        .unwrap(),
    );
    let holes_before_answer = source
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let handles_before_answer = source.value_handle_count();
    assert!(matches!(
        source_action(&mut source, |source, _| source
            .resume(reservation.clone(), 1_i64)),
        Err(ResidentError::Prepared(
            PreparedRuntimeError::AnswerConstructor { .. }
        ))
    ));
    assert_eq!(
        source
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        holes_before_answer
    );
    assert_eq!(source.value_handle_count(), handles_before_answer);
    let submission = settle_request_reservation(&mut source, reservation, 1);
    let payload = source
        .live_payload_handle(submission.cont_id())
        .unwrap()
        .unwrap();
    let original = Arc::clone(&payload.provenance);
    let payload_parcel = source.export_custody(payload).unwrap();
    let destination_root = tempfile::tempdir().unwrap();
    let mut destination = InputFixture::fresh_in(SessionId(1794), &destination_root, &recipe);
    let receiver = destination
        .import_parcel(receiver_parcel, RealmId::ROOT)
        .unwrap();
    let payload = destination
        .import_parcel(payload_parcel, RealmId::ROOT)
        .unwrap();
    assert!(receiver.provenance.authenticated_inputs.is_empty());
    assert!(Arc::ptr_eq(&payload.provenance, &original));
    assert!(
        payload
            .provenance
            .native_sites
            .same_selected_acquisitions(&original.native_sites),
        "parcel export/import keeps original native site rows"
    );
    let activation = suspended(
        source_action(&mut destination, |destination, _| {
            destination.run_rooted_application(
                "selectedOriginalRequest",
                &receiver,
                &payload,
                RealmId::ROOT,
                None,
            )
        })
        .unwrap(),
    );
    let site = parked_site(&mut destination, &activation);
    assert!(shared_sites.contains(&site));
    let input = destination
        .capture_activation_input(&activation, RealmId::ROOT, site)
        .unwrap();
    assert_eq!(
        input.display.representative.identity(),
        only_execution(&original.authenticated_inputs[&site])
            .evidence
            .identity()
    );
    drop(input);
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer: outputs.remove(1),
    };
    assert!(matches!(
        fixture.resume_activation(&mut destination, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut source, submission),
        ResidentOutcome::Completed { .. }
    ));
    drop(receiver);
    drop(payload);
    drop(values);
    // Release the completed prefixes before observing final custody cleanup.
    drop(checked);
    drop(outputs);
    drop(fixture);
    source.set_run_context(source.public_context()).unwrap();
    source.retire_scope(execution.private_scope());
    drop(execution);
    assert_eq!(source.outstanding_custody(), 0);
    assert_eq!(destination.outstanding_custody(), 0);
    assert!(source.parked_holes().is_empty());
    assert!(destination.parked_holes().is_empty());
}

#[test]
fn activation_ownerless_heap_text_mounts_and_reads_through_issued_interface() {
    let fixture = InputFixture::compile_with_imports(
        include_str!("fixtures/activation-input-heap-text.hs"),
        false,
        SessionId(1851),
        &["qualified Data.Text as Text", "qualified GHC.Exts as Exts"],
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (submission, activation) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &activation);
    let realm = resident.parked_realm(&activation).unwrap();
    let input = resident
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    let engine = resident.state.prepared_mut().unwrap();
    let handle = engine
        .prepared_handle_of(input.custody.handle.unwrap())
        .unwrap();
    assert!(
        engine.owner_of_handle(handle).is_none(),
        "fixture must be an evaluated heap constructor without a descriptor owner"
    );
    let (owner, interface) = issued_captured_input(&mut resident, input);
    let mounted = mount_original(&mut resident, owner, interface);
    assert!(matches!(
        fixture.resume_activation(&mut resident, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));
    let engine = resident.state.prepared_mut().unwrap();
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    original_value_probe(
        &mut resident,
        &fixture.recipe,
        "if sessionInput == Text.pack \"42\" then (42 :: Int) else 0",
        42,
    );
    retire_ownerless_input_fixture(&mut resident, mounted);
}

fn retire_ownerless_input_fixture(resident: &mut TestSession, mounted: MountedActivationInput) {
    let binding = mounted.binding();
    drop(mounted);
    let roots = resident.persistent_roots_count();
    let scope = resident.public_scope();
    let retired = resident.retire_scope(scope);
    assert!(
        retired.bindings_retired >= 3,
        "the fixture retires its input and native receiver bindings together"
    );
    assert_eq!(
        retired.roots_released,
        roots - resident.persistent_roots_count()
    );
    assert!(resident.state.bindings().get(binding).is_none());
    assert!(resident.state.binding_provenance(binding.raw()).is_none());
    assert_eq!(resident.retire_scope(scope), ScopeRetirement::default());
    assert!(resident.parked_holes().is_empty());
    assert!(resident.state.parked_ids().is_empty());
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(
        resident.value_handle_count(),
        0,
        "the retired fixture leaves no input, receiver, or temporary value root"
    );
}

#[test]
fn activation_ownerless_constructor_retains_nested_closure_after_callers_and_collection() {
    let fixture = InputFixture::compile_with_imports(
        include_str!("fixtures/activation-input-heap-closure.hs"),
        false,
        SessionId(1852),
        &["qualified GHC.Exts as Exts"],
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (submission, activation) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &activation);
    let realm = resident.parked_realm(&activation).unwrap();
    let input = resident
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    let engine = resident.state.prepared_mut().unwrap();
    let handle = engine
        .prepared_handle_of(input.custody.handle.unwrap())
        .unwrap();
    assert!(
        engine.owner_of_handle(handle).is_none(),
        "the outer constructor must be ownerless even though its nested closure needs native code"
    );
    let (owner, interface) = issued_captured_input(&mut resident, input);
    let mounted = mount_original(&mut resident, owner, interface);
    assert!(matches!(
        fixture.resume_activation(&mut resident, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));
    let InputFixture {
        root: _root,
        recipe,
        producer,
        ..
    } = fixture;
    drop(producer);
    assert!(resident.parked_holes().is_empty());
    let engine = resident.state.prepared_mut().unwrap();
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    original_value_probe(
        &mut resident,
        &recipe,
        "case sessionInput of Just f -> f (1 :: Int); Nothing -> 0",
        42,
    );
    retire_ownerless_input_fixture(&mut resident, mounted);
}

#[test]
fn activation_mount_refuses_a_released_live_handle_before_reservation_consumption() {
    let fixture = InputFixture::compile_with_imports(
        include_str!("fixtures/activation-input-heap-text.hs"),
        false,
        SessionId(1853),
        &["qualified Data.Text as Text", "qualified GHC.Exts as Exts"],
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (submission, activation) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &activation);
    let realm = RealmId::fresh();
    let input = resident
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    let raw = input.custody.handle.unwrap();
    let (owner, interface) = issued_captured_input(&mut resident, input);
    let reservation = owner.reservation.clone();
    let visibility = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    assert!(resident
        .state
        .prepared_mut()
        .unwrap()
        .prepared_handle_of(raw)
        .is_some());
    assert_eq!(resident.close_realm(realm), (0, 1));
    let handles = resident.value_handle_count();
    let roots = resident.persistent_roots_count();
    let error = source_action(&mut resident, |resident, _| {
        resident.mount_activation_input(owner, interface.clone())
    })
    .err()
    .expect("released input handle must refuse");
    assert!(
        matches!(error, ResidentError::InvalidActivationInput { site: rejected, reason: ActivationInputRefusal::ReleasedHandle } if rejected == site)
    );
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.persistent_roots_count(), roots);
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(
        resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap(),
        visibility
    );
    assert!(resident
        .state
        .validate_binding_interface(&reservation, &interface)
        .is_ok());
    assert!(resident
        .state
        .retained_checked_value_artifact(interface.value_interface_certificate().owner())
        .is_none());
    for hole in [submission, activation] {
        resident.abort_continuation(hole.cont_id()).unwrap();
    }
}

#[test]
fn activation_function_input_preserves_value_across_repeated_checked_mounts() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1701),
    );
    let mut resident = fixture.fresh();
    let mut reservation = fixture.start(&mut resident);
    let mut previous_hole = None;
    for (request, value) in [(1, 42), (2, 43)] {
        let (submission, hole) = fixture.deliver(&mut resident, reservation, request);
        let site = parked_site(&mut resident, &hole);
        let wrong_site = fixture
            .producer
            .asks
            .iter()
            .find(|candidate| !candidate.inputs.is_empty() && candidate.site != site)
            .expect("other authentic request site")
            .site;
        let realm = resident.parked_realm(&hole).unwrap();
        let before = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        let custody = resident.outstanding_custody();
        if let Some(previous) = &previous_hole {
            assert!(matches!(
                resident.capture_activation_input(previous, realm, site),
                Err(ResidentError::InvalidActivationInput { site: rejected, reason: ActivationInputRefusal::MissingContinuation }) if rejected == site
            ));
        }
        assert!(matches!(
            resident.capture_activation_input(&hole, realm, wrong_site),
            Err(ResidentError::InvalidActivationInput { site: rejected, reason: ActivationInputRefusal::SiteMismatch { actual } }) if rejected == wrong_site && actual == site
        ));
        assert_eq!(resident.outstanding_custody(), custody);
        assert_eq!(
            resident
                .public_visibility_snapshot_in(resident.public_scope())
                .unwrap(),
            before
        );
        let (owner, compiled) = issued_input(&mut resident, &hole, site);
        let mounted = mount_original(&mut resident, owner, compiled);
        original_value_probe(
            &mut resident,
            &fixture.recipe,
            "sessionInput (41 :: Int)",
            value,
        );
        let binding = mounted.binding();
        drop(mounted);
        resident.retire_binding_owner(binding);
        previous_hole = Some(hole.clone());
        let outcome = fixture.resume_activation(&mut resident, hole);
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        let caller = settle_request_submission(&mut resident, submission);
        if request == 1 {
            reservation = suspended(caller);
        } else {
            assert!(matches!(caller, ResidentOutcome::Completed { .. }));
            assert!(resident.parked_holes().is_empty());
            break;
        }
    }

    // Public site observations cannot issue input authority. Reuse the real
    // installed native closure and retain its custody, but carry only the
    // public sidecar across the value-to-code boundary.
    let mut unsealed = fixture.fresh();
    let reservation = fixture.start(&mut unsealed);
    let submission = settle_request_reservation(&mut unsealed, reservation, 1);
    let mut payload = unsealed
        .live_payload_handle(submission.cont_id())
        .unwrap()
        .expect("real original request payload");
    assert!(!payload.provenance.authenticated_inputs.is_empty());
    payload.provenance = Arc::new(ProgramProvenance::from_sites(&fixture.producer.asks).unwrap());
    assert!(payload.provenance.authenticated_inputs.is_empty());
    assert!(payload.provenance.native_sites.ids().next().is_none());
    let receiver = unsealed
        .retain_visible_binding_custody("activationReceiver")
        .unwrap()
        .expect("real compiled request receiver");
    let hole = suspended(
        source_action(&mut unsealed, |unsealed, _| {
            unsealed.run_rooted_application(
                "observedRequestWithoutInputAuthority",
                &receiver,
                &payload,
                RealmId::ROOT,
                None,
            )
        })
        .expect("native custody survives carrying public site observations"),
    );
    let site = parked_site(&mut unsealed, &hole);
    let provenance = unsealed.parked_program_provenance(&hole).unwrap();
    assert!(provenance.sites.contains_key(&site));
    assert!(!provenance.authenticated_inputs.contains_key(&site));
    drop(provenance);
    drop(receiver);
    drop(payload);
    let realm = unsealed.parked_realm(&hole).unwrap();
    let custody = unsealed.outstanding_custody();
    let before = unsealed
        .public_visibility_snapshot_in(unsealed.public_scope())
        .unwrap();
    assert!(matches!(
        unsealed.capture_activation_input(&hole, realm, site),
        Err(ResidentError::UnauthenticatedActivationInputWitness { site: rejected })
            if rejected == site
    ));
    assert_eq!(unsealed.outstanding_custody(), custody);
    assert_eq!(
        unsealed
            .public_visibility_snapshot_in(unsealed.public_scope())
            .unwrap(),
        before
    );
    let mut owned_holes = [submission, hole]
        .into_iter()
        .map(|hole| hole.cont_id().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        unsealed
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>(),
        owned_holes
    );
    assert_eq!(unsealed.close_realm(RealmId::ROOT), (0, 0));
    for id in owned_holes.clone() {
        assert!(unsealed.abort_continuation(&id).is_ok());
        assert!(owned_holes.remove(&id));
        assert_eq!(
            unsealed
                .parked_holes()
                .into_iter()
                .map(str::to_owned)
                .collect::<std::collections::BTreeSet<_>>(),
            owned_holes
        );
    }

    let mut checked = fixture.fresh();
    refuse_changed_checked_sites(&mut checked, &fixture);
}

/// Resident declarations and captured checked values retain nominal owners across
/// lawful source shadowing. External-module type custody has a separate test.
#[test]
fn activation_opaque_input_native_owner_survives_same_spelling_source_shadow() {
    let (root, recipe) = InputFixture::source_recipe(false);
    let session = SessionId(1711);
    let mut resident = InputFixture::fresh_in(session, &root, &recipe);
    let original = publish_fixture_declaration(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-resident-original.hs"),
        2,
    );
    let original_head = resident
        .current_decl_heads_in(resident.public_scope())
        .into_iter()
        .find(|(name, _)| name == "Input")
        .unwrap();
    let original_projection = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap()
        .bindings()
        .iter()
        .cloned()
        .find(|(name, _)| name == "originalProject")
        .unwrap()
        .1;
    let original_input = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap()
        .bindings()
        .iter()
        .cloned()
        .find(|(name, _)| name == "originalInput")
        .unwrap()
        .1;
    let previous_context = resident.run_context();
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..previous_context
        })
        .unwrap();
    let (bound, producer, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-resident-request.hs"),
        execution.clone(),
    );
    assert!(
        bound.is_empty(),
        "request setup has no public output bindings"
    );
    assert!(producer
        .certification
        .as_ref()
        .unwrap()
        .checked_execution()
        .unwrap()
        .matches_target(&producer.prepared()));
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer,
    };
    let reservation = fixture.start(&mut resident);
    resident.set_run_context(previous_context).unwrap();
    let (submission, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let realm = resident.parked_realm(&hole).unwrap();
    let input = resident
        .capture_activation_input(&hole, realm, site)
        .unwrap();
    let shadow = publish_fixture_declaration(
        &mut resident,
        &fixture.recipe,
        include_str!("fixtures/activation-input-resident-shadow.hs"),
        0,
    );
    assert_ne!(
        original, shadow,
        "same spelling has a distinct nominal declaration owner"
    );
    let selected = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    for (name, id) in [
        ("originalProject", original_projection),
        ("originalInput", original_input),
    ] {
        assert!(
            selected
                .bindings()
                .iter()
                .any(|(selected, actual)| selected == name && *actual == id),
            "shadowing preserves the actual original checked value ID"
        );
    }
    let shadow_head = resident
        .current_decl_heads_in(resident.public_scope())
        .into_iter()
        .find(|(name, _)| name == "Input")
        .unwrap();
    assert_ne!(
        original_head, shadow_head,
        "ROOT publication advanced after lawful declaration shadow"
    );
    let (owner, compiled) = issued_captured_input(&mut resident, input);
    mount_original(&mut resident, owner, compiled);
    original_value_probe(
        &mut resident,
        &fixture.recipe,
        "originalProject sessionInput",
        42,
    );
    assert_eq!(resident.outstanding_custody(), 0);
    assert!(matches!(
        fixture.resume_activation(&mut resident, hole),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));
    resident.retire_scope(execution.private_scope());
    assert!(resident.parked_holes().is_empty());
}

/// One genuine compiler output supplies the witness, selected canonical roles
/// and retained native carriers. No metadata codec fixture issues this proof.
#[test]
fn original_input_type_consumers_select_canonical_roles_over_native_custody() {
    use std::collections::{BTreeMap, BTreeSet};
    use tidepool_toolchain::artifact_inventory::{
        ArtifactBindingNode, ArtifactDependency, ArtifactKind,
    };
    use tidepool_toolchain::checked_cell::ExactHostBindingPrototype;
    use tidepool_toolchain::declaration_join::ExactModuleIdentity;

    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-opaque.hs"),
        true,
        SessionId(1793),
    );
    let code = fixture.producer.code();
    let context = code
        .original_source()
        .unwrap()
        .unwrap()
        .execution()
        .context()
        .clone();
    let (site, witness) = fixture
        .producer
        .asks
        .iter()
        .find_map(|site| {
            site.input_type_witnesses
                .first()
                .and_then(Option::as_ref)
                .filter(|witness| {
                    witness
                        .interface_seals()
                        .any(|(_, module, _)| module == "ActivationInputOriginal")
                })
                .map(|witness| (site, witness.clone()))
        })
        .expect("real opaque home input witness");
    let before_roles = context.compiler_input_roles();
    let before_graph = context.snapshot().graph_selection().unwrap();
    let before_edges = context.artifact_view().binding_dependencies();
    let before_groups = context.artifact_view().selected_native_groups();
    let before_lexical = context.lexical_graph().to_vec();
    let before_bytes = witness.original_bytes().to_vec();
    let before_digest = witness.metadata_digest();
    let before_commitment = witness.commitment();
    let producer = context.toolchain_identity_sha256();
    assert_ne!(producer, [0; 32]);
    let descriptors = context.artifact_view().descriptors();
    // Roles come from the authenticated compiler proof. Custody descriptors
    // are used only to observe this test's contrasting native/history premise.
    let selected = before_roles
        .iter()
        .map(|role| {
            let descriptor = descriptors
                .iter()
                .find(|descriptor| descriptor.id == role.interface())
                .unwrap();
            assert_ne!(descriptor.kind, ArtifactKind::OriginalModule);
            (descriptor.owner.clone(), descriptor)
        })
        .collect::<BTreeMap<_, _>>();
    let owner = ExactModuleIdentity {
        unit: "main".into(),
        module: "ActivationInputOriginal".into(),
    };
    let canonical = *selected
        .get(&owner)
        .expect("opaque input has a selected canonical role");
    assert_eq!(canonical.kind, ArtifactKind::CanonicalModuleInterface);
    assert_eq!(canonical.producer_sha256, producer);
    let owned_originals = descriptors
        .iter()
        .filter(|descriptor| {
            descriptor.owner == owner && descriptor.kind == ArtifactKind::OriginalModule
        })
        .collect::<Vec<_>>();
    eprintln!(
        "ORIGINAL_TYPE_PREMISE {}",
        serde_json::json!({
            "site": site.site, "owner": owner, "selected_canonical": canonical.id,
            "witness_seals": witness.interface_seals().collect::<Vec<_>>(),
            "native_custody": owned_originals.iter().map(|original| original.id).collect::<Vec<_>>(),
            "other_canonical_custody": descriptors.iter().filter(|descriptor| descriptor.owner == canonical.owner && descriptor.kind == ArtifactKind::CanonicalModuleInterface && descriptor.id != canonical.id).map(|descriptor| descriptor.id).collect::<Vec<_>>(),
        })
    );
    assert!(
        !owned_originals.is_empty(),
        "fixture premise: the actual selected type retains its issued native carrier"
    );
    assert!(owned_originals
        .iter()
        .all(|original| original.id != canonical.id));
    let current_seal = canonical
        .interface_sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert!(witness
        .interface_seals()
        .any(|(unit, module, seal)| unit == owner.unit
            && module == owner.module
            && seal == current_seal));
    let binding_for = |id| {
        *before_graph
            .namespace
            .iter()
            .find(|binding| binding.artifact == id)
            .expect("selected canonical retains its exact issued binding")
    };
    let input_roots = witness
        .interface_seals()
        .filter_map(|(unit, module, seal)| {
            let owner = ExactModuleIdentity {
                unit: unit.into(),
                module: module.into(),
            };
            selected.get(&owner).map(|descriptor| {
                assert_eq!(
                    descriptor
                        .interface_sha256
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>(),
                    seal
                );
                binding_for(descriptor.id)
            })
        })
        .collect::<BTreeSet<_>>();
    assert!(input_roots.contains(&binding_for(canonical.id)));
    // This reference walk observes only the issuer's recorded type edges. It
    // does not call either production consumer's owner/root selection logic.
    let type_closure =
        |roots: BTreeSet<tidepool_toolchain::artifact_inventory::ArtifactBinding>| {
            let mut expected = roots;
            let mut pending = expected.iter().copied().collect::<Vec<_>>();
            while let Some(binding) = pending.pop() {
                for (from, to, dependency) in &before_edges {
                    if *from != ArtifactBindingNode::Artifact(binding)
                        || *dependency != ArtifactDependency::Interface
                    {
                        continue;
                    }
                    if let ArtifactBindingNode::Artifact(target) = to {
                        if expected.insert(*target) {
                            pending.push(*target);
                        }
                    }
                }
            }
            expected
        };
    let expected_input = type_closure(input_roots);
    let mut request_roots = site
        .input_type_witnesses
        .iter()
        .flatten()
        .flat_map(|witness| {
            witness.interface_seals().filter_map(|(unit, module, _)| {
                selected
                    .get(&ExactModuleIdentity {
                        unit: unit.into(),
                        module: module.into(),
                    })
                    .map(|descriptor| binding_for(descriptor.id))
            })
        })
        .collect::<BTreeSet<_>>();
    for name in site
        .request_type_signatures
        .iter()
        .flat_map(|signatures| std::iter::once(signatures.reply()).chain(signatures.progress()))
        .flat_map(|signature| signature.names())
    {
        if let Some(descriptor) = selected.get(&ExactModuleIdentity {
            unit: name.unit().into(),
            module: name.module().into(),
        }) {
            request_roots.insert(binding_for(descriptor.id));
        }
    }
    let expected_request = type_closure(request_roots);
    // Install the existing bounded diagnostic target only after physical
    // compilation. Both real consumers run even when the first one refuses.
    let subscriber = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "off,tidepool::certified_products::source_closure_trace=debug",
        ))
        .finish();
    let (plan, prototype) = tracing::subscriber::with_default(subscriber, || {
        (
            CompiledProvenancePlan::build(&fixture.producer.code()),
            context
                .select_original_type_interfaces(&[&witness], &[])
                .and_then(|interfaces| {
                    ExactHostBindingPrototype::from_original_input(
                        witness.clone(),
                        Arc::new(interfaces),
                    )
                }),
        )
    });
    eprintln!(
        "ORIGINAL_TYPE_CONSUMERS {}",
        serde_json::json!({
            "program_provenance": plan.as_ref().err().map(ToString::to_string),
            "host_prototype": prototype.as_ref().err().map(ToString::to_string),
        })
    );
    assert_eq!(context.compiler_input_roles(), before_roles);
    assert_eq!(context.snapshot().graph_selection().unwrap(), before_graph);
    assert_eq!(context.artifact_view().binding_dependencies(), before_edges);
    assert_eq!(
        context.artifact_view().selected_native_groups(),
        before_groups
    );
    assert_eq!(context.lexical_graph(), before_lexical);
    assert_eq!(witness.original_bytes(), before_bytes);
    assert_eq!(witness.metadata_digest(), before_digest);
    assert_eq!(witness.commitment(), before_commitment);
    let plan = plan.expect("actual program provenance selects its issuer's canonical type roles");
    let prototype =
        prototype.expect("actual host prototype selects its issuer's canonical type roles");
    let request_types = plan
        .inputs
        .as_ref()
        .unwrap()
        .site_types()
        .get(&site.site)
        .expect("actual selected request site authenticated")
        .interfaces();
    assert!(prototype.type_interfaces().same_authenticated_interfaces(
        &context
            .select_original_type_interfaces(&[&witness], &[])
            .unwrap()
    ));
    assert!(expected_input.is_subset(&expected_request));
    assert_eq!(request_types.toolchain_identity_sha256(), producer);
    assert_eq!(
        prototype.type_interfaces().toolchain_identity_sha256(),
        producer
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (_, hole) = fixture.deliver(&mut resident, reservation, 1);
    let captured_site = parked_site(&mut resident, &hole);
    assert_eq!(captured_site, site.site);
    let realm = resident.parked_realm(&hole).unwrap();
    let input = resident
        .capture_activation_input(&hole, realm, captured_site)
        .unwrap();
    assert!(input
        .type_evidence()
        .request_types()
        .interfaces()
        .same_authenticated_interfaces(request_types));
    let request = input
        .type_evidence()
        .annotations(RequestHelperRecipe::None)
        .compile_context(None)
        .unwrap();
    let declarations = request.declarations();
    assert_interface_only_roles_without_native_selection(declarations);
    assert!(declarations.lexical_graph().is_empty());
    let actual = declarations
        .snapshot()
        .graph_selection()
        .unwrap()
        .namespace
        .into_iter()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        actual, expected_request,
        "the real receiving compiler context retains exactly the issued canonical TYPE closure"
    );
    let retained_witness = prototype
        .original_input_type()
        .expect("original witness retained");
    assert_eq!(retained_witness, &witness);
    assert_eq!(retained_witness.original_bytes(), before_bytes);
    assert_eq!(retained_witness.metadata_digest(), before_digest);
}

#[test]
fn native_input_generation_retains_original_type_owner_after_source_readers_drop() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-opaque.hs"),
        true,
        SessionId(1712),
    );
    let inventory = fixture
        .producer
        .certification
        .as_ref()
        .expect("original sealed products")
        .original_output()
        .unwrap()
        .artifact_view()
        .inventory()
        .clone();
    let (original_unit, original_module, original_seal) = fixture
        .producer
        .asks
        .iter()
        .filter_map(|site| site.input_type_witnesses.first().and_then(Option::as_ref))
        .flat_map(|witness| witness.interface_seals())
        .find(|(_, module, _)| *module == "ActivationInputOriginal")
        .map(|(unit, module, seal)| (unit.to_owned(), module.to_owned(), seal.to_owned()))
        .expect("original input witness authenticates its private home type owner");
    let producer_descriptors = fixture
        .producer
        .certification
        .as_ref()
        .unwrap()
        .original_output()
        .unwrap()
        .artifact_view()
        .descriptors();
    let original = producer_descriptors
        .iter()
        .filter(|descriptor| {
            descriptor.kind
                == tidepool_toolchain::artifact_inventory::ArtifactKind::CanonicalModuleInterface
        })
        .find(|descriptor| {
            descriptor.owner.unit == original_unit && descriptor.owner.module == original_module
        })
        .cloned()
        .expect("compiler retained the actual original canonical home interface");
    assert_eq!(
        original
            .interface_sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        original_seal,
        "canonical interface seal matches the original authenticated input witness"
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (_submission, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let realm = resident.parked_realm(&hole).unwrap();
    let input = resident
        .capture_activation_input(&hole, realm, site)
        .unwrap();
    let evidence = input.type_evidence().clone();
    let original_type_interfaces = input.type_prototype().type_interfaces().clone();
    let original_home = fixture
        .recipe
        .include
        .iter()
        .find(|path| path.join("ActivationInputOriginal.hs").is_file())
        .unwrap()
        .clone();
    let InputFixture { root, producer, .. } = fixture;
    drop(producer);
    std::fs::remove_dir_all(root.path().join("home")).unwrap();
    std::fs::remove_dir_all(original_home).unwrap();
    let retained = evidence
        .annotations(RequestHelperRecipe::None)
        .compile_context(None)
        .unwrap();
    let retained_descriptors = retained.declarations().artifact_view().descriptors();
    eprintln!(
        "ACTIVATION_TYPE_CUSTODY {}",
        serde_json::json!({
            "selected": original,
            "producer": producer_descriptors,
            "retained": retained_descriptors,
        })
    );
    assert!(
        retained_descriptors.contains(&original),
        "original canonical owner, producer and interface seals must survive: selected={original:?}, producer={producer_descriptors:?}, retained={retained_descriptors:?}"
    );
    assert_eq!(
        retained.declarations().toolchain_identity_sha256(),
        original.producer_sha256,
        "type context retains the canonical interface's authenticated producer"
    );
    assert_interface_only_roles_without_native_selection(retained.declarations());
    assert!(
        retained.declarations().lexical_graph().is_empty(),
        "type custody grants no source names"
    );
    drop(retained);
    assert!(inventory.node_count() > 0);

    let before = resident
        .compile_view_in(resident.public_scope())
        .unwrap()
        .exact_compile_context()
        .expect("the receiver has already published its protocol");
    let (owner, compiled) = issued_captured_input(&mut resident, input);
    let prototype = Arc::downgrade(compiled.prototype());
    let mounted = mount_original(&mut resident, owner, compiled);
    let view = resident.compile_view_in(resident.public_scope()).unwrap();
    assert!(
        view.exact_compile_context()
            .unwrap()
            .same_authenticated_context(&before),
        "mounting a type interface must preserve the receiver's exact source context",
    );
    drop(before);
    assert!(
        Arc::ptr_eq(
            prototype
                .upgrade()
                .expect("mounted interface retains its original type prototype")
                .type_interfaces(),
            &original_type_interfaces,
        ),
        "the mounted interface retains its exact original TYPE dependency owner"
    );
    drop(original_type_interfaces);
    drop(view);
    drop(mounted);
    assert!(inventory.node_count() > 0);
    drop(evidence);
    drop(resident);
    assert_eq!(
        inventory.node_count(),
        0,
        "the final native/value/request reader releases the original graph"
    );
}

fn home_display_recipe(module: &str) -> (tempfile::TempDir, Arc<InputRecipe>) {
    let (root, recipe) = InputFixture::source_recipe(false);
    let home = root.path().join("display-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("ActivationDisplayOriginal.hs"), module).unwrap();
    let mut include = recipe.include.clone();
    include.push(home);
    let recipe = Arc::new(InputRecipe::capture(
        insert_preamble_imports(
            &recipe.preamble,
            "qualified ActivationDisplayOriginal as Original",
        ),
        recipe.row.clone(),
        include,
    ));
    (root, recipe)
}

/// Compile an ordinary request whose home module owns a custom display dictionary.
fn ordinary_home_display_fixture(session: SessionId) -> InputFixture {
    let (root, recipe) = home_display_recipe(include_str!(
        "fixtures/activation-input-display-original.hs"
    ));
    let library = SessionLib::open(session, root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let view = PersistentSession::new(Some(library), crate::DEFAULT_NURSERY_SIZE)
        .compile_view_in(ScopeId::ROOT)
        .unwrap();
    let producer = compiled(compile_turn(
        &view,
        &recipe,
        include_str!("fixtures/activation-input-opaque.hs"),
        &[],
    ));
    assert_startup_origin("ordinary custom display producer", &producer, true);
    InputFixture {
        root,
        session,
        recipe,
        producer,
    }
}

#[test]
fn activation_preview_keeps_original_display_with_retained_prefix_and_refuses_explicit_heap_inputs()
{
    use tidepool_toolchain::activation_preview::ActivationPreviewSpecification;
    use tidepool_toolchain::artifacts::ModuleCandidateOffer;
    use tidepool_toolchain::certified_products::PendingImportOwner;

    let fixture = ordinary_home_display_fixture(SessionId(1741));
    let mut resident = fixture.fresh();
    publish_fixture_declaration(
        &mut resident,
        &fixture.recipe,
        include_str!("fixtures/activation-preview-retained-prefix.hs"),
        2,
    );
    let unrelated_binding = resident
        .current_binding_in(resident.public_scope(), "unrelatedPreviewPrefix")
        .expect("genuine unrelated completed binding is present before request compilation");
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, producer, _) = compile_checked_binding(
        &mut resident,
        &fixture.recipe,
        include_str!("fixtures/activation-preview-retained-request.hs"),
        execution.clone(),
    );
    assert!(bound.is_empty());
    let retained = producer
        .certification
        .as_ref()
        .unwrap()
        .original_output()
        .unwrap()
        .certified_groups
        .iter()
        .flat_map(|group| group.imports())
        .find_map(|import| match import {
            PendingImportOwner::Retained {
                identity,
                generation,
            } if identity.occurrence == "previewPrefix" => Some((identity.clone(), *generation)),
            _ => None,
        })
        .expect("actual request producer must retain its earlier live prefix binding");
    let producer_fixture = InputFixture {
        root: tempfile::tempdir().unwrap(),
        session: fixture.session,
        recipe: fixture.recipe.clone(),
        producer,
    };
    let reservation = producer_fixture.start(&mut resident);
    let (_, hole) = producer_fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let input = resident
        .capture_activation_input(&hole, RealmId::ROOT, site)
        .unwrap();
    resident.set_run_context(resident.public_context()).unwrap();
    let (owner, interface) = issued_captured_input(&mut resident, input);
    let mounted = mount_original(&mut resident, owner, interface);
    let view = resident
        .compile_view_in(resident.public_scope())
        .unwrap()
        .with_scoped_injection();
    let admission = resident.admit_activation_preview(mounted, view).unwrap();
    let template = turn::assemble_activation_preview_module(512);
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("ActivationPreviewTemplate.hs");
    std::fs::write(&source, &template).unwrap();
    let mut command = tidepool_extract_cmd::ExtractCmd::new().unwrap();
    command
        .input(&source)
        .turn()
        .activation_preview()
        .turn_out(scratch.path().join("turn.cbor"))
        .output_dir(scratch.path())
        .includes(&fixture.recipe.include)
        .session_root(admission.view().session_root())
        .session_incarnation(admission.view().session().0.to_string())
        .bind_gen(admission.generation().0);
    let endpoint = tidepool_toolchain::toolchain::AdmittedCompilerEndpoint::from_bound(
        command.bind().unwrap(),
    )
    .unwrap();
    let make_offer = |offer_root: &std::path::Path| {
        ModuleCandidateOffer::select_activation_preview(
            &endpoint,
            &fixture.recipe.include,
            offer_root,
            admission.original_display_context().unwrap().clone(),
            admission.input_interface().prototype().clone(),
            ActivationPreviewSpecification {
                original_context_digest: admission.original_context_digest(),
                budget: 512,
                template_source: template.clone(),
            },
        )
        .unwrap()
    };
    let offer = make_offer(scratch.path());
    if let Some(root) = offer.checked_value_root() {
        command.session_root(root);
    }
    let original_request = command.clone();
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let offer = offer
        .apply_to(command, scratch.path())
        .expect("genuine preview offer accepts its original retained context");
    assert!(
        tidepool_extract_cmd::ExtractRequest::decode(&offer.command().request_bytes())
            .unwrap()
            .retained_generations()
            .is_empty(),
        "successful pure preview transports no retained-generation fields"
    );
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), submissions);
    let refusal_scratch = tempfile::tempdir().unwrap();
    let refusal_offer = make_offer(refusal_scratch.path());
    let mut command = original_request;
    if let Some(root) = refusal_offer.checked_value_root() {
        command.session_root(root);
    }
    command.retained_generation(
        tidepool_extract_cmd::SymbolIdentity {
            unit: retained.0.unit,
            module: retained.0.module,
            namespace: retained.0.namespace,
            occurrence: retained.0.occurrence,
            record_parent: retained.0.record_parent,
        },
        retained.1,
    );
    let refused_request = command.request_bytes();
    assert!(
        refusal_offer
            .apply_to(command.clone(), refusal_scratch.path())
            .is_err(),
        "genuine preview offer refuses an explicit retained heap input"
    );
    assert_eq!(
        command.request_bytes(),
        refused_request,
        "explicit refusal cannot mutate the request"
    );
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), submissions);
    drop(offer);
    drop(endpoint);
    let handles = resident.value_handle_count();
    let visibility = resident.public_visibility_snapshot_in(resident.public_scope());
    let compiled =
        match compile_activation_preview(admission, &template, 512, &fixture.recipe.include)
            .expect("pure preview must not transport unrelated original prefix generations")
        {
            turn::ActivationPreviewCompilation::Ready(compiled) => compiled,
            turn::ActivationPreviewCompilation::Opaque => {
                panic!("an opaque proof cannot execute the custom display")
            }
            turn::ActivationPreviewCompilation::OriginalDisplayEvidenceUnavailable => {
                panic!("actual custom display remains available")
            }
        };
    let ActivationRendererNative::Renderable(bundle) = &compiled.renderer.native else {
        panic!("renderable native custody")
    };
    let before_images =
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
    let before_fault = resident.residency();
    let refused = source_action(&mut resident, |resident, _| {
        resident.admit_turn_code_with_images_in(
            compiled.admission().scope_lease.scope(),
            fixture.producer.code(),
            TurnInstallationAdmission::Compilation,
            Some(bundle),
        )
    });
    assert!(
        matches!(
            refused,
            Err(ResidentError::Prepared(
                PreparedRuntimeError::MissingPreparedNativeImage
            ))
        ),
        "a real separately issued producer cannot use the renderer's native plan"
    );
    assert_eq!(
        resident.residency(),
        before_fault,
        "a mismatched native plan publishes no program or mutable instance"
    );
    assert_eq!(
        before_images,
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations(),
        "Ready plan refusal never compiles"
    );
    let ResidentOutcome::Completed { result, .. } = run_preview(&mut resident, compiled).unwrap()
    else {
        panic!("pure display must complete");
    };
    assert_eq!(
        result.to_json(),
        serde_json::json!(["original task display 42", false])
    );
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        visibility
    );
    assert_eq!(
        resident.current_binding_in(resident.public_scope(), "unrelatedPreviewPrefix"),
        Some(unrelated_binding)
    );
}

fn assert_interface_only_roles_without_native_selection(
    context: &tidepool_toolchain::declaration_join::ExactDeclarationContext,
) {
    let roles = context.compiler_input_roles();
    assert!(!roles.is_empty());
    assert!(roles.iter().all(|role| matches!(
        role,
        tidepool_toolchain::artifact_inventory::CompilerInputRole::InterfaceOnly { .. }
    )));
    assert!(context.artifact_view().selected_native_groups().is_empty());
    eprintln!(
        "type interface selection roles={} selected_native_groups=0 held_originals={}",
        roles.len(),
        context.recovery_products().len()
    );
}

#[test]
fn activation_preview_executes_original_ordinary_home_custom_display_after_readers_drop() {
    use tidepool_toolchain::activation_preview::ActivationPreviewDisposition;
    let fixture = ordinary_home_display_fixture(SessionId(1739));
    let mut resident = fixture.fresh();
    let (owner, interface) = parked_input_owner(&fixture, &mut resident);
    let input_types = interface.prototype().type_interfaces();
    let witness = interface
        .prototype()
        .original_input_type()
        .expect("the actual input retains its issued type witness");
    assert!(witness
        .interface_seals()
        .any(|(unit, module, _)| unit == "main" && module == "ActivationDisplayOriginal"));
    let code = fixture.producer.code();
    let source = code.original_source().unwrap().unwrap();
    let expected = source.project_type_interfaces(&[witness], &[]).unwrap();
    assert!(input_types.same_authenticated_interfaces(&expected));
    assert_eq!(
        input_types.toolchain_identity_sha256(),
        interface.prototype().producer()
    );
    drop(expected);
    drop(source);
    drop(code);
    let mounted = mount_original(&mut resident, owner, interface);
    let binding = mounted.binding();
    let original_context = mounted
        .display
        .renderer
        .display
        .as_ref()
        .unwrap()
        .declarations()
        .clone();
    let InputFixture {
        root: _session_root,
        recipe,
        producer,
        ..
    } = fixture;
    let child_home = tempfile::tempdir().unwrap();
    std::fs::write(
        child_home.path().join("ActivationDisplayOriginal.hs"),
        include_str!("fixtures/activation-input-display-shadow.hs"),
    )
    .unwrap();
    let mut includes = recipe.include.clone();
    includes.pop();
    includes.insert(0, child_home.path().to_path_buf());
    drop(producer);
    drop(recipe);
    let view = resident
        .compile_view_in(resident.public_scope())
        .unwrap()
        .with_scoped_injection();
    let admission = resident.admit_activation_preview(mounted, view).unwrap();
    assert!(Arc::ptr_eq(
        admission.original_display_context().unwrap().declarations(),
        &original_context
    ));
    let handles = resident.value_handle_count();
    let visibility = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    let template = turn::assemble_activation_preview_module(512);
    let retained_owner = admission.mounted.display.renderer.clone();
    let compiled = match compile_activation_preview(admission, &template, 512, &includes)
        .expect("prepare a pure display from the original ordinary compiler evidence")
    {
        turn::ActivationPreviewCompilation::Ready(compiled) => compiled,
        turn::ActivationPreviewCompilation::Opaque => {
            panic!("the genuine ordinary home dictionary must expose its rendered display")
        }
        turn::ActivationPreviewCompilation::OriginalDisplayEvidenceUnavailable => panic!(
            "the genuine ordinary home dictionary must retain complete original instance evidence"
        ),
    };
    assert_eq!(
        compiled.proof().disposition(),
        ActivationPreviewDisposition::Rendered
    );
    let code = compiled.renderer.compiled.code();
    assert!(code.sites().is_empty(), "the genuine renderer is pure");
    let source = code.original_source().unwrap().unwrap();
    assert!(Arc::ptr_eq(
        &source.execution().context().clone(),
        &original_context
    ));
    assert!(matches!(
        source.execution(),
        tidepool_toolchain::declaration_join::OriginalExecutionSource::PurePreview(display)
            if Arc::ptr_eq(&display, compiled.proof().original_display_context())
    ));
    assert!(
        source.project_type_interfaces(&[], &[]).is_err(),
        "a renderer cannot substitute its original display execution for an input type source"
    );
    let plan = CompiledProvenancePlan::build(&code).unwrap();
    assert!(plan.inputs.is_none());
    let other_target = tidepool_repr::execution_schema::testing::prepare(
        tidepool_repr::execution_schema::testing::wire_program(),
    )
    .unwrap();
    assert!(!compiled.proof().matches_target(&other_target));
    assert!(compiled
        .proof()
        .original_source(&other_target, code.table(), code.sites())
        .is_err());
    let changed_target = turn::CompiledTurn::from_prepared(
        Arc::new(other_target),
        code.table().clone(),
        Default::default(),
        code.sites().to_vec(),
    )
    .unwrap();
    let mut changed_target = changed_target.into_code();
    changed_target.certification = std::borrow::Cow::Owned(code.certification().cloned());
    assert!(changed_target.original_source().is_err());
    let mut edited_table = code.table().clone();
    edited_table
        .insert_checked(tidepool_repr::DataCon {
            identity: {
                let mut symbol = tidepool_repr::execution_schema::testing::identity(
                    "PreviewEdited",
                    "PreviewEdited",
                );
                symbol.namespace = "constructor".into();
                let mut family = symbol.clone();
                family.namespace = "type".into();
                tidepool_repr::execution_schema::testing::constructor_identity(symbol, family)
            },
            id: tidepool_repr::DataConId(99999),
            name: "PreviewEdited".into(),
            tag: 1,
            rep_arity: 0,
            field_bangs: vec![],
            qualified_name: None,
            type_name: "PreviewEdited".into(),
        })
        .unwrap();
    assert!(compiled
        .proof()
        .original_source(code.prepared(), &edited_table, code.sites())
        .is_err());
    let changed_table = turn::CompiledTurn::from_prepared(
        Arc::new(code.prepared().clone()),
        edited_table,
        Default::default(),
        code.sites().to_vec(),
    )
    .unwrap();
    let mut changed_table = changed_table.into_code();
    changed_table.certification = std::borrow::Cow::Owned(code.certification().cloned());
    assert!(changed_table.original_source().is_err());
    let mut edited_code = code.clone();
    edited_code.sites.to_mut().push(YieldSite {
        site: 99999,
        origin: "PreviewEdited".into(),
        ordinal: 0,
        ty: "Int".into(),
        modules: vec![],
        heads: vec![],
        inputs: vec![],
        input_type_witnesses: vec![],
        reply_declaration: None,
        request_type_signatures: None,
    });
    assert!(edited_code.original_source().is_err());
    assert!(
        CompiledProvenancePlan::build(&edited_code).is_err(),
        "zero authenticated inputs cannot skip exact output-site validation"
    );
    drop(edited_code);
    drop(plan);
    drop(source);
    drop(code);
    let ActivationRendererNative::Renderable(bundle) = &compiled.renderer.native else {
        panic!("renderable native custody")
    };
    let weak_images = bundle
        .image_owners()
        .map(Arc::downgrade)
        .collect::<Vec<_>>();
    assert!(!weak_images.is_empty());
    let before =
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
    let repeated = super::super::prepared::NativeImageBundle::prepare_activation_renderer(
        &compiled.renderer.compiled,
        &resident.state.certified_image_registry(),
    )
    .unwrap();
    assert_eq!(
        before,
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations(),
        "same immutable code/literal keys reuse every native image"
    );
    eprintln!(
        "original ordinary-home display Ready bundle images: {}",
        bundle.image_owners().count()
    );
    for (first, next) in bundle.image_owners().zip(repeated.image_owners()) {
        assert!(Arc::ptr_eq(first, next));
    }
    drop(repeated);
    // Preview provenance and execution need separate live admissions, but
    // both must consume the same immutable closed installation recipe.
    let admitted_plan = |resident: &mut TestSession| {
        source_action(resident, |resident, _| {
            let admission = resident
                .admit_turn_code_with_images_in(
                    resident.run_context.lexical_scope,
                    compiled.renderer.compiled.code(),
                    TurnInstallationAdmission::ActivationPreviewFresh(compiled.admission()),
                    Some(bundle),
                )
                .unwrap();
            let NativeTurnAdmission::Closed { plan, .. } = admission.resolved else {
                panic!("a pure renderer requires a closed plan")
            };
            plan
        })
    };
    assert!(
        Arc::ptr_eq(&admitted_plan(&mut resident), &admitted_plan(&mut resident)),
        "source admission rebuilt the renderer's closed plan"
    );
    let missing = source_action(&mut resident, |resident, _| {
        resident.admit_turn_code_in(
            resident.run_context.lexical_scope,
            compiled.renderer.compiled.code(),
            TurnInstallationAdmission::ActivationPreviewFresh(compiled.admission()),
        )
    });
    assert!(
        matches!(
            missing,
            Err(ResidentError::Prepared(
                PreparedRuntimeError::MissingPreparedNativeImage
            ))
        ),
        "a missing renderer plan must not fall back to compilation in checkout"
    );
    // The same sealed renderer code still cannot enter through the generic
    // source installer: only its opaque original-A/target-B admission may
    // install a preview.
    let unsealed = source_action(&mut resident, |resident, _| {
        resident.admit_turn_code_in(
            compiled.admission().scope_lease.scope(),
            compiled.renderer.compiled.code(),
            TurnInstallationAdmission::Compilation,
        )
    });
    assert!(
        matches!(
            unsealed,
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Unqualified
            )))
        ),
        "preview code cannot enter the generic source installer"
    );
    assert!(
        !compiled.admission().is_consumed(),
        "generic-installer refusal must not spend the affine preview admission"
    );
    // The purpose refusal precedes source-lease admission: outside any
    // compiler transaction the generic installer still reports the
    // unqualified purpose rather than a missing transaction.
    assert!(
        matches!(
            resident.admit_turn_code_in(
                compiled.admission().scope_lease.scope(),
                compiled.renderer.compiled.code(),
                TurnInstallationAdmission::Compilation,
            ),
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Unqualified
            )))
        ),
        "generic-installer refusal precedes missing-transaction admission"
    );
    // The authored-turn production entry reaches the same purpose refusal
    // without a caller-side pre-check, and that refusal leaves the admission
    // fresh for its own preview install.
    let production = source_action(&mut resident, |resident, _| {
        resident.run_with_sites("genericPreviewRefusal", compiled.renderer.compiled.code())
    });
    assert!(
        matches!(
            production,
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Unqualified
            )))
        ),
        "the authored-turn entry refuses preview code through the generic installer"
    );
    assert!(
        !compiled.admission().is_consumed(),
        "authored-turn refusal must not spend the affine preview admission"
    );
    let ResidentOutcome::Completed { result, .. } = run_preview(&mut resident, compiled)
        .expect("execute the original custom dictionary against the original mounted heap input")
    else {
        panic!("a pure custom input display must complete without suspension");
    };
    assert_eq!(
        result.to_json(),
        serde_json::json!(["original task display 42", false])
    );
    assert_eq!(
        before,
        tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations(),
        "the actual Ready execution consumes its prepared plan without compiling"
    );
    assert!(
        resident.state.bindings().get(binding).is_some(),
        "preview keeps its committed input binding"
    );
    assert_eq!(
        resident.value_handle_count(),
        handles,
        "pure preview releases its temporary native source roots"
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        Some(visibility)
    );
    drop(resident);
    assert!(
        weak_images.iter().all(|image| image.upgrade().is_some()),
        "original renderer owner retains code after its machine exits"
    );
    drop(retained_owner);
    drop(original_context);
    assert!(
        weak_images.iter().all(|image| image.upgrade().is_none()),
        "last original renderer owner releases native code and literal storage"
    );
}

#[test]
fn activation_preview_package_only_input_preserves_original_producer_and_renders() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-package.hs"),
        false,
        SessionId(1741),
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (_, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let original = resident.parked_program_provenance(&hole).unwrap();
    let joint_types = original.authenticated_inputs[&site].types.interfaces();
    let input = resident
        .capture_activation_input(&hole, RealmId::ROOT, site)
        .unwrap();
    let request = input
        .type_evidence()
        .annotations(RequestHelperRecipe::None)
        .compile_context(None)
        .unwrap();
    let joint_descriptors = request.declarations().artifact_view().descriptors();
    assert!(
        !joint_descriptors.is_empty(),
        "the joint request retains the ResponseResult home interface"
    );
    let input_witness = original.sites[&site].input_type_witnesses[0]
        .as_ref()
        .unwrap();
    assert!(input_witness.interface_seals().all(|(unit, module, _)| {
        joint_descriptors
            .iter()
            .all(|descriptor| descriptor.owner.unit != unit || descriptor.owner.module != module)
    }));
    let producer = input.prototype.producer();
    assert_eq!(producer, joint_types.toolchain_identity_sha256());
    let package_types = joint_types.select(&[], &[]).unwrap();
    assert!(input
        .prototype
        .type_interfaces()
        .same_authenticated_interfaces(&package_types));
    assert_ne!(producer, [0; 32]);
    let (owner, interface) = issued_captured_input(&mut resident, input);
    assert_eq!(interface.prototype().producer(), producer);
    assert!(interface
        .prototype()
        .type_interfaces()
        .same_authenticated_interfaces(&package_types));
    assert_eq!(
        execute_mounted_input_preview(&mut resident, owner, interface, &fixture.recipe),
        serde_json::json!(["42", false]),
    );
}

struct DisplayChild {
    machine: TestSession,
    admission: Arc<RuntimeActivationPreviewAdmission>,
    _root: tempfile::TempDir,
}

fn display_children(
    fixture: &InputFixture,
    parent: &mut TestSession,
) -> ([DisplayChild; 2], ResidentHole) {
    let dispatch = |parent: &mut TestSession, reservation, request: i64| {
        let submission = settle_request_reservation(parent, reservation, request);
        let payload = parent
            .live_payload_handle(submission.cont_id())
            .unwrap()
            .unwrap();
        let parcel = parent.export_custody(payload).unwrap();
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(SessionId(fixture.session.0 + request as u64), root.path())
            .unwrap()
            .with_validation_include(fixture.recipe.include.clone());
        // A live native slot requires its exact image. Share the parent's
        // registry before any receiver code is installed in the child.
        let mut child = TestSession::in_notebook(RuntimeTestSession::unbootstrapped_with_images(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
            parent.image_registry(),
        ));
        child.set_activation_display_owners(parent.display_owners.clone());
        let mut child = InputFixture::install_receiver(
            child,
            &fixture.recipe,
            include_str!("fixtures/activation-input-receiver.hs"),
            2,
            None,
        );
        let imported = child.import_parcel(parcel, RealmId::ROOT).unwrap();
        let receiver = child
            .retain_visible_binding_custody("activationReceiver")
            .unwrap()
            .unwrap();
        let hole = suspended(
            source_action(&mut child, |child, _| {
                child.run_rooted_application(
                    "sharedDisplayChild",
                    &receiver,
                    &imported,
                    RealmId::ROOT,
                    None,
                )
            })
            .unwrap(),
        );
        let site = parked_site(&mut child, &hole);
        let (input, interface) = issued_input(&mut child, &hole, site);
        let mounted = mount_original(&mut child, input, interface);
        let view = child
            .compile_view_in(child.public_scope())
            .unwrap()
            .with_scoped_injection();
        let admission = child.admit_activation_preview(mounted, view).unwrap();
        assert!(Arc::ptr_eq(
            &admission.original_source(),
            parent.public_source.original_source()
        ));
        assert!(!Arc::ptr_eq(
            &admission.original_source(),
            child.public_source.original_source()
        ));
        (
            DisplayChild {
                machine: child,
                admission,
                _root: root,
            },
            submission,
        )
    };
    let reservation = fixture.start(parent);
    let (first, submission) = dispatch(parent, reservation, 1);
    let reservation = suspended(settle_request_submission(parent, submission));
    let (second, submission) = dispatch(parent, reservation, 2);
    ([first, second], submission)
}

#[test]
fn display_owner_shares_specialization_across_two_child_machines_after_parent_failure() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-display-two-children.hs"),
        false,
        SessionId(1840),
    );
    let mut parent = fixture.fresh();
    let owners = parent.display_owners.clone();
    let (mut children, last_submission) = display_children(&fixture, &mut parent);
    assert!(Arc::ptr_eq(
        &children[0].admission.mounted.display.renderer,
        &children[1].admission.mounted.display.renderer
    ));
    let template = turn::assemble_activation_preview_module(512);
    let before = tidepool_extract_cmd::extract_spawn_count();
    let turn::ActivationPreviewCompilation::Ready(first) = compile_activation_preview(
        children[0].admission.clone(),
        &template,
        512,
        &fixture.recipe.include,
    )
    .unwrap() else {
        panic!("package input is renderable")
    };
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before + 1);
    let renderer = Arc::downgrade(&first.renderer);
    let cached = first.renderer.clone();
    let failed = source_action(&mut parent, |parent, _| {
        parent.resume(last_submission, Ok::<(), ()>(()))
    });
    assert!(
        failed.is_err(),
        "parent continuation must really fail after dispatch"
    );
    // A failed continuation leaves its source issuer live. Retiring the
    // machine would also revoke the children's pending preview admissions.
    let original = children[0].admission.original_source();
    original.validate_source_issuer().unwrap();
    // Two concurrent binders race for the second child's single admission.
    let (left, right) = std::thread::scope(|scope| {
        let cached = &cached;
        let left_admission = children[1].admission.clone();
        let right_admission = children[1].admission.clone();
        let left = scope.spawn(move || {
            turn::bind_activation_renderer(
                left_admission,
                &SharedActivationRenderer::Renderable(cached.clone()),
            )
        });
        let right = scope.spawn(move || {
            turn::bind_activation_renderer(
                right_admission,
                &SharedActivationRenderer::Renderable(cached.clone()),
            )
        });
        (left.join().unwrap(), right.join().unwrap())
    });
    let (second, refused_binding) = match (left, right) {
        (
            Ok(turn::ActivationPreviewCompilation::Ready(second)),
            Err(turn::ActivationRendererFailure::Admission(
                ResidentError::ActivationPreviewRefused { binding },
            )),
        )
        | (
            Err(turn::ActivationRendererFailure::Admission(
                ResidentError::ActivationPreviewRefused { binding },
            )),
            Ok(turn::ActivationPreviewCompilation::Ready(second)),
        ) => (second, binding),
        _ => panic!("exactly one concurrent binder must win"),
    };
    assert_eq!(refused_binding, children[1].admission.mounted.binding);
    assert!(Arc::ptr_eq(&first.renderer, &second.renderer));
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        before + 1,
        "later child specializes no second renderer"
    );
    for (index, preview) in [first, second].into_iter().enumerate() {
        let child = &mut children[index].machine;
        let ResidentOutcome::Completed { result, .. } = run_preview(child, preview).unwrap() else {
            panic!("pure preview completes")
        };
        assert_eq!(
            result.to_json(),
            serde_json::json!([format!("{}", index + 41), false])
        );
    }
    assert!(
        children[0].admission.is_consumed() && children[1].admission.is_consumed(),
        "a successful preview install spends its admission"
    );
    assert!(matches!(
        children[0].admission.try_bind(),
        Err(ResidentError::ActivationPreviewRefused { binding })
            if binding == children[0].admission.mounted.binding
    ));
    // Reuse of immutable renderer code still requires its own unconsumed
    // admission; the spent first-child permission cannot be resealed.
    let refused = turn::bind_activation_renderer(
        children[0].admission.clone(),
        &SharedActivationRenderer::Renderable(cached.clone()),
    );
    assert!(
        matches!(
            refused,
            Err(turn::ActivationRendererFailure::Admission(
                ResidentError::ActivationPreviewRefused { binding }
            )) if binding == children[0].admission.mounted.binding
        ),
        "a spent admission cannot bind cached renderer code"
    );
    drop(cached);
    drop(parent);
    assert!(matches!(
        original.validate_source_issuer(),
        Err(super::super::SourceAdmissionError::StaleSourceLease)
    ));
    assert!(
        renderer.upgrade().is_some(),
        "child provenance retains native code"
    );
    drop(children);
    assert!(
        renderer.upgrade().is_none(),
        "weak run index alone retains no code"
    );
    assert!(owners
        .owners
        .lock()
        .buckets
        .values()
        .flatten()
        .all(|owner| owner.upgrade().is_none()));
}

#[test]
fn activation_preview_revoked_original_lease_refuses_before_spend() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-display-two-children.hs"),
        false,
        SessionId(1851),
    );
    let mut parent = fixture.fresh();
    let (mut children, _last_submission) = display_children(&fixture, &mut parent);
    let template = turn::assemble_activation_preview_module(512);
    let turn::ActivationPreviewCompilation::Ready(first) = compile_activation_preview(
        children[0].admission.clone(),
        &template,
        512,
        &fixture.recipe.include,
    )
    .unwrap() else {
        panic!("package input is renderable")
    };
    let cached = first.renderer.clone();
    // A revoked original lease refuses a fresh bind and leaves the admission
    // unspent, so the refusal cannot strand it in the bound phase.
    let revoked_scope = children[1].admission.scope_lease.scope();
    let retired = children[1].machine.retire_scope(revoked_scope);
    assert_eq!(
        retired.scopes_retired, 1,
        "the detached preview scope retires"
    );
    let refused = turn::bind_activation_renderer(
        children[1].admission.clone(),
        &SharedActivationRenderer::Renderable(cached.clone()),
    );
    assert!(
        matches!(
            refused,
            Err(turn::ActivationRendererFailure::Admission(
                ResidentError::Session(SessionError::SourceAdmission(
                    super::super::SourceAdmissionError::StaleSourceLease
                ))
            ))
        ),
        "a revoked original lease refuses a fresh bind"
    );
    assert!(
        !children[1].admission.is_consumed(),
        "the refused bind leaves the preview admission unspent"
    );
    // The same revocation between bind and run refuses execution before the
    // spend, with a typed dead-scope failure that consumes nothing. The first
    // child's renderer is already bound, so only the execution lease stands
    // between the admission and its spend.
    let revoked_scope = children[0].admission.scope_lease.scope();
    let retired = children[0].machine.retire_scope(revoked_scope);
    assert_eq!(retired.scopes_retired, 1, "the bound preview scope retires");
    let refused = run_preview(&mut children[0].machine, first);
    assert!(
        matches!(
            refused,
            Err(ResidentError::Session(SessionError::DeadScope(scope))) if scope == revoked_scope
        ),
        "a revoked original lease refuses execution before consumption, got {:?}",
        refused.as_ref().err()
    );
    assert!(
        !children[0].admission.is_consumed(),
        "revocation between bind and run does not spend the admission"
    );
    drop(parent);
}

#[test]
fn activation_preview_failed_execution_admission_after_spend_stays_consumed() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-package.hs"),
        false,
        SessionId(1854),
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (_, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let input = resident
        .capture_activation_input(&hole, RealmId::ROOT, site)
        .unwrap();
    let (owner, interface) = issued_captured_input(&mut resident, input);
    let mounted = mount_original(&mut resident, owner, interface);
    let view = resident
        .compile_view_in(resident.public_scope())
        .unwrap()
        .with_scoped_injection();
    let admission = resident.admit_activation_preview(mounted, view).unwrap();
    let template = turn::assemble_activation_preview_module(512);
    let turn::ActivationPreviewCompilation::Ready(compiled) =
        compile_activation_preview(admission.clone(), &template, 512, &fixture.recipe.include)
            .unwrap()
    else {
        panic!("package input is renderable")
    };
    let CompiledActivationPreview { bound, renderer } = compiled;
    let binding = admission.mounted.binding;
    let spent = bound
        .try_consume()
        .expect("the bound preview admission spends exactly once");
    assert!(admission.is_consumed());
    // A failing execution admission after the spend leaves the admission
    // consumed: the spent token admits only code carrying this admission's
    // preview proof, and the failure cannot reseal it.
    let mut foreign = renderer.compiled.code().into_owned();
    foreign.certification = Cow::Owned(None);
    let refused = resident.admit_turn_code_in(
        admission.scope_lease.scope(),
        foreign,
        TurnInstallationAdmission::ActivationPreviewSpent(&spent),
    );
    assert!(
        matches!(
            refused,
            Err(ResidentError::ActivationPreviewRefused { binding: refused }) if refused == binding
        ),
        "the spent token refuses code without this admission's preview proof"
    );
    assert!(
        admission.is_consumed(),
        "a failed execution admission cannot reseal the spent preview"
    );
    assert!(matches!(
        admission.try_bind(),
        Err(ResidentError::ActivationPreviewRefused { binding: refused }) if refused == binding
    ));
    let refused = turn::bind_activation_renderer(
        admission.clone(),
        &SharedActivationRenderer::Renderable(renderer.clone()),
    );
    assert!(
        matches!(
            refused,
            Err(turn::ActivationRendererFailure::Admission(
                ResidentError::ActivationPreviewRefused { binding: refused }
            )) if refused == binding
        ),
        "cached renderer reuse after the spend is refused"
    );
    drop(spent);
}

#[test]
fn world_and_preview_share_exact_home_helpers_without_replaying_actions() {
    check_world_preview_history(FirstStepDemand::World);
}

#[test]
fn preview_first_home_demand_is_followed_by_the_same_world() {
    check_world_preview_history(FirstStepDemand::Preview);
}

enum FirstStepDemand {
    World,
    Preview,
}

fn check_world_preview_history(first: FirstStepDemand) {
    use tidepool_toolchain::artifact_inventory::ArtifactDescriptor;
    use tidepool_toolchain::declaration_join::ExactModuleIdentity;

    // Measure overlap on actual execution grants. The declaration context also
    // contains canonical inputs that this particular target may never call.
    fn check_helpers(turn: &CompiledTurn, interface: &ArtifactDescriptor, expected: &[&str]) {
        let mut names = BTreeSet::new();
        let target = turn
            .certification
            .as_ref()
            .unwrap()
            .linked_target()
            .unwrap();
        for (_, grant) in target.acquired_homes() {
            let tidepool_repr::native_code::NativeCodeBody::Home(body) = grant.code().body() else {
                unreachable!("HOME grant must have a HOME body")
            };
            let tidepool_toolchain::linked_native::NativeCodeGrant::Home { product, .. } =
                grant.grant()
            else {
                unreachable!("HOME grants must have a HOME product")
            };
            let owner = product.owner();
            if owner.unit == interface.owner.unit && owner.module == interface.owner.module {
                assert_eq!(owner.skinny_iface_sha256, interface.interface_sha256);
                for (id, _) in body.exported_values() {
                    if matches!(id.occurrence.as_str(), "step" | "score") {
                        assert!(names.insert(id.occurrence.clone()));
                    }
                }
            }
        }
        assert_eq!(names, expected.iter().copied().map(str::to_owned).collect());
    }

    let session = SessionId(1946);
    let (root, recipe) =
        home_display_recipe(include_str!("fixtures/activation-display-overlap.hs"));
    let mut resident = InputFixture::fresh_in(session, &root, &recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (make, initial, rendered): (&str, &[&str], &str) = match first {
        FirstStepDemand::World => ("Original.make", &["step"], "96"),
        FirstStepDemand::Preview => ("Original.direct", &[], "90"),
    };
    let request = format!(
        "_ <- Agents.request @() (Ref.internalAgentRef 17 1) ({make} 42) Agents.defaultRequestOptions >> pure ()"
    );
    let (bound, producer, _) =
        compile_checked_binding(&mut resident, &recipe, &request, execution.clone());
    assert!(bound.is_empty());
    let original = producer.original_execution_evidence().unwrap();
    let context = original.context();
    let role = context
        .compiler_roles()
        .get(&ExactModuleIdentity {
            unit: "main".into(),
            module: "ActivationDisplayOriginal".into(),
        })
        .expect("the producer selected the original Task interface");
    let interface = context
        .artifact_view()
        .descriptors()
        .into_iter()
        .find(|entry| entry.id == role.interface())
        .unwrap();
    check_helpers(&producer, &interface, initial);
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer,
    };
    let reservation = fixture.start(&mut resident);
    let (submission, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let realm = resident.parked_realm(&hole).unwrap();
    let input = resident
        .capture_activation_input(&hole, realm, site)
        .unwrap();
    with_preview_receiver(&mut resident, input, |receiver, owner, witness| {
        let admission = admit_mounted_input_preview(receiver, owner, witness);
        let template = turn::assemble_activation_preview_module(512);
        let turn::ActivationPreviewCompilation::Ready(preview) =
            compile_activation_preview(admission, &template, 512, &fixture.recipe.include).unwrap()
        else {
            panic!("the original Task dictionary must render")
        };
        assert!(preview
            .proof()
            .original_display_context()
            .execution_evidence()
            .same_authenticated_execution(&original));
        check_helpers(&preview.renderer.compiled, &interface, &["step", "score"]);
        let ResidentOutcome::Completed { result, .. } = run_preview(receiver, preview).unwrap()
        else {
            panic!("preview must finish without effects")
        };
        assert_eq!(result.to_json(), serde_json::json!([rendered, false]));
    });
    assert_eq!(
        resident.parked_holes(),
        [submission.cont_id(), hole.cont_id()]
    );
    assert!(matches!(
        fixture.resume_activation(&mut resident, hole),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));

    let (_, following) = run_checked_binding(
        &mut resident,
        &fixture.recipe,
        execution,
        "laterScore <- pure (Original.score 17)",
        Some(serde_json::json!(34)),
    );
    check_helpers(&following, &interface, &["score"]);
    assert!(resident.parked_holes().is_empty());
}

#[test]
fn display_owner_preserves_checked_segment_capture_demand_across_value_prefix() {
    let (root, recipe) = InputFixture::source_recipe(false);
    let mut source = InputFixture::fresh_in(SessionId(1844), &root, &recipe);
    let execution = begin_fixture_execution(&mut source);
    source
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..source.public_context()
        })
        .unwrap();
    let checked = check_fixture_cell(
        &mut source,
        &recipe,
        include_str!("fixtures/activation-display-value-prefix.hs"),
        execution.clone(),
        0,
    );
    let template = turn::assemble_activation_preview_module(512);
    struct RenderedInput {
        interface: InputInterface,
        owner: Arc<OriginalDisplayOwner>,
        renderer: Arc<CompiledActivationRenderer>,
    }
    let mut rendered = Vec::new();
    for index in 0..3 {
        let (bound, producer, _) = checked.compile_binding(&mut source, index);
        if index == 1 {
            let [binder] = bound.as_slice() else {
                panic!("middle item binds one unrelated value")
            };
            assert!(matches!(
                source_action(&mut source, |source, _| source
                    .run_checked_fixture(producer.code(), std::slice::from_ref(binder)))
                .unwrap(),
                ResidentOutcome::Completed { .. }
            ));
            continue;
        }
        assert!(
            bound.is_empty(),
            "request statement has no native value binding"
        );
        let fixture = InputFixture {
            root: tempfile::tempdir().unwrap(),
            session: SessionId(1844),
            recipe: recipe.clone(),
            producer,
        };
        let reservation = fixture.start(&mut source);
        let (submission, hole) = fixture.deliver(&mut source, reservation, index as i64 + 1);
        let site = parked_site(&mut source, &hole);
        let realm = source.parked_realm(&hole).unwrap();
        let input = source.capture_activation_input(&hole, realm, site).unwrap();
        let evidence = with_preview_receiver(&mut source, input, |receiver, owner, interface| {
            let admission = admit_mounted_input_preview(receiver, owner, interface.clone());
            let before = tidepool_extract_cmd::extract_spawn_count();
            let turn::ActivationPreviewCompilation::Ready(preview) =
                compile_activation_preview(admission.clone(), &template, 512, &recipe.include)
                    .unwrap()
            else {
                panic!("Int input renders")
            };
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before + 1);
            let renderer = preview.renderer.clone();
            let ResidentOutcome::Completed { result, .. } = run_preview(receiver, preview).unwrap()
            else {
                panic!("pure preview completes")
            };
            assert_eq!(
                result.to_json(),
                serde_json::json!([format!("{}", index / 2 + 41), false])
            );
            let owner = admission.mounted.display.renderer.clone();
            assert_eq!(
                admission.original_execution_digest(),
                owner
                    .display
                    .as_ref()
                    .unwrap()
                    .execution_evidence()
                    .identity()
            );
            RenderedInput {
                interface,
                owner,
                renderer,
            }
        });
        rendered.push(evidence);
        assert!(matches!(
            fixture.resume_activation(&mut source, hole),
            ResidentOutcome::Completed { .. }
        ));
        assert!(matches!(
            settle_request_submission(&mut source, submission),
            ResidentOutcome::Completed { .. }
        ));
    }
    let [first, second] = rendered.as_slice() else {
        panic!("the checked prefix must bracket one binding with two requests")
    };
    let first_type = first.interface.prototype();
    let second_type = second.interface.prototype();
    assert_eq!(
        first_type.original_input_type().unwrap().original_bytes(),
        second_type.original_input_type().unwrap().original_bytes(),
        "different values have the same full canonical input witness"
    );
    assert!(first_type
        .type_interfaces()
        .same_authenticated_interfaces(second_type.type_interfaces()));
    let first_display = first.owner.display.as_ref().unwrap();
    let second_display = second.owner.display.as_ref().unwrap();
    assert_ne!(
        first_display.execution_evidence().identity(),
        second_display.execution_evidence().identity()
    );
    let earlier = first_display.declarations();
    let later = second_display.declarations();
    assert_eq!(
        earlier.artifact_view().descriptors(),
        later.artifact_view().descriptors()
    );
    assert_eq!(
        earlier.compiler_input_projection(),
        later.compiler_input_projection()
    );
    assert_eq!(earlier.lexical_graph(), later.lexical_graph());
    let earlier_edges = earlier
        .artifact_view()
        .dependencies()
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let later_edges = later
        .artifact_view()
        .dependencies()
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert!(earlier_edges.is_subset(&later_edges));
    let additional = later_edges.difference(&earlier_edges).collect::<Vec<_>>();
    assert!(!additional.is_empty());
    assert!(additional.iter().all(|(_, _, dependency)| matches!(
        dependency,
        tidepool_toolchain::artifact_inventory::ArtifactDependency::NativeGroup { .. }
    )));
    // Both requests have the same input type and compiler roles. The later
    // target captures additional native groups in the same carrier.
    assert_ne!(first.owner.identity, second.owner.identity);
    assert!(!Arc::ptr_eq(&first.owner, &second.owner));
    assert!(!Arc::ptr_eq(&first.renderer, &second.renderer));
}

struct DisplayHistory {
    resident: TestSession,
    fixture: InputFixture,
    owner: String,
    earlier: RuntimeActivationInput,
    later: RuntimeActivationInput,
}

fn display_history(
    session: SessionId,
    preamble: impl FnOnce(&str) -> String,
    declaration: &str,
) -> DisplayHistory {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-opaque.hs"),
        true,
        session,
    );
    let mut resident = fixture.fresh();
    let reservation = fixture.start(&mut resident);
    let (_, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let earlier = resident
        .capture_activation_input(&hole, RealmId::ROOT, site)
        .unwrap();
    let recipe = Arc::new(InputRecipe::capture(
        preamble(&fixture.recipe.preamble),
        fixture.recipe.row.clone(),
        fixture.recipe.include.clone(),
    ));
    // Running the first ordinary request changed the public bindings. The
    // amended preamble also belongs to a new captured source generation.
    resident.bootstrap_world(&recipe);
    let owner = publish_fixture_declaration(&mut resident, &recipe, declaration, 0);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, producer, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-opaque.hs"),
        execution,
    );
    assert!(bound.is_empty());
    // The checked output executes against the private view that admitted it.
    let later_fixture = InputFixture {
        root: fixture.root,
        session: fixture.session,
        recipe,
        producer,
    };
    let reservation = later_fixture.start(&mut resident);
    let (_, hole) = later_fixture.deliver(&mut resident, reservation, 2);
    let site = parked_site(&mut resident, &hole);
    let later = resident
        .capture_activation_input(&hole, RealmId::ROOT, site)
        .unwrap();
    resident.set_run_context(resident.public_context()).unwrap();
    DisplayHistory {
        resident,
        fixture: later_fixture,
        owner,
        earlier,
        later,
    }
}

// Each receiver owns its sessionInput until its scope retires. Keep the
// public history intact while comparing the two original instance selections.
fn with_preview_receiver<T>(
    resident: &mut TestSession,
    input: RuntimeActivationInput,
    render: impl FnOnce(&mut TestSession, RuntimeActivationInputAdmission, InputInterface) -> T,
) -> T {
    let previous = resident.run_context();
    let receiver = resident
        .resident
        .mint_notebook_scope_with_lease(Some(resident.public_source.clone()))
        .unwrap();
    let scope = receiver.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..previous
        })
        .unwrap();
    let (owner, interface) = issued_captured_input(resident, input);
    let value = render(resident, owner, interface);
    resident.set_run_context(previous).unwrap();
    // Dropping the preview queues its detached lexical scope for release.
    // Settle that lease before checking sole ownership of sessionInput.
    resident.settle_dropped_custody();
    let retired = resident.retire_scope(scope);
    assert_eq!(retired.scopes_retired, 1);
    assert_eq!(retired.bindings_retired, 1);
    value
}

fn preview_in_receiver(
    resident: &mut TestSession,
    input: RuntimeActivationInput,
    recipe: &InputRecipe,
) -> serde_json::Value {
    with_preview_receiver(resident, input, |receiver, owner, interface| {
        execute_mounted_input_preview(receiver, owner, interface, recipe)
    })
}

fn assert_conflicting_displays(earlier: &RuntimeActivationInput, later: &RuntimeActivationInput) {
    let site = later.site;
    let earlier_identity = earlier.display.representative.identity();
    let later_identity = later.display.representative.identity();
    assert_ne!(earlier_identity, later_identity);
    let mut distinct = OriginalExecutionContexts::Unique(OriginalExecutionContext::capture(
        Arc::clone(&earlier.display.representative),
    ));
    distinct.merge(&OriginalExecutionContexts::Unique(
        OriginalExecutionContext::capture(Arc::clone(&later.display.representative)),
    ));
    let expected_contexts = std::collections::BTreeSet::from([earlier_identity, later_identity])
        .into_iter()
        .collect::<Vec<_>>();
    assert!(matches!(
        distinct.capture_display(site, &earlier.prototype),
        Err(ResidentError::AmbiguousActivationInputOriginalContext { site: rejected, contexts })
            if rejected == site && contexts == expected_contexts
    ));
}

#[test]
fn activation_preview_earlier_output_ignores_later_display_instance() {
    let DisplayHistory {
        mut resident,
        fixture,
        owner: display_owner,
        earlier,
        later,
    } = display_history(
        SessionId(1742),
        |preamble| {
            insert_preamble_imports(
                &insert_preamble_imports(
                    preamble,
                    "Tidepool.Inspection.Display (Display(..), WorkbenchDisplay(..))",
                ),
                "qualified Data.Text as Text",
            )
        },
        include_str!("fixtures/activation-input-later-display.hs"),
    );
    assert!(earlier
        .display
        .representative
        .context()
        .recovery_products()
        .iter()
        .all(|product| product.owner().module != display_owner));
    assert!(later
        .display.representative
        .context()
        .recovery_products()
        .iter()
        .any(|product| product.owner().module == display_owner),
        "the original instance environment retains its defining native declaration, even when the request did not call Display");
    assert_conflicting_displays(&earlier, &later);
    assert_eq!(
        preview_in_receiver(&mut resident, earlier, &fixture.recipe),
        serde_json::json!(["<opaque>", false]),
        "the earlier output retains its original instance environment",
    );
    assert_eq!(
        preview_in_receiver(&mut resident, later, &fixture.recipe),
        serde_json::json!(["later display 42", false]),
        "the later output must actually own the added instance",
    );
}

fn admit_mounted_input_preview(
    resident: &mut TestSession,
    owner: RuntimeActivationInputAdmission,
    interface: InputInterface,
) -> Arc<RuntimeActivationPreviewAdmission> {
    let mounted = mount_original(resident, owner, interface);
    let view = resident
        .compile_view_in(resident.run_context().lexical_scope)
        .unwrap()
        .with_scoped_injection();
    resident.admit_activation_preview(mounted, view).unwrap()
}

fn execute_mounted_input_preview(
    resident: &mut TestSession,
    owner: RuntimeActivationInputAdmission,
    interface: InputInterface,
    recipe: &InputRecipe,
) -> serde_json::Value {
    let scope = resident.run_context().lexical_scope;
    let admission = admit_mounted_input_preview(resident, owner, interface);
    let binding = admission.mounted.binding();
    let handles = resident.value_handle_count();
    let visibility = resident.public_visibility_snapshot_in(scope).unwrap();
    let template = turn::assemble_activation_preview_module(512);
    let compiled = match compile_activation_preview(admission, &template, 512, &recipe.include)
        .expect("prepare preview against actual original compiler authority")
    {
        turn::ActivationPreviewCompilation::Ready(compiled) => compiled,
        turn::ActivationPreviewCompilation::Opaque => {
            panic!("complete original display environment must remain renderable")
        }
        turn::ActivationPreviewCompilation::OriginalDisplayEvidenceUnavailable => {
            panic!("complete original display environment must remain available")
        }
    };
    assert_eq!(
        compiled.proof().disposition(),
        tidepool_toolchain::activation_preview::ActivationPreviewDisposition::Rendered,
        "the universal Display fallback is a real renderer, not missing-instance evidence",
    );
    let ResidentOutcome::Completed { result, .. } = run_preview(resident, compiled).unwrap() else {
        panic!("pure display must complete")
    };
    assert!(resident.state.bindings().get(binding).is_some());
    assert_eq!(
        resident.value_handle_count(),
        handles,
        "pure preview releases its temporary native source roots"
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(scope),
        Some(visibility)
    );
    result.to_json()
}

#[test]
fn display_owner_preserves_later_family_evidence_without_a_new_display_dictionary() {
    let DisplayHistory {
        mut resident,
        fixture,
        owner: family_owner,
        earlier,
        later,
    } = display_history(
        SessionId(1845),
        |preamble| format!("{{-# LANGUAGE TypeFamilies #-}}\n{preamble}"),
        include_str!("fixtures/activation-display-later-family.hs"),
    );
    assert_eq!(
        earlier.input_type_witness.original_bytes(),
        later.input_type_witness.original_bytes()
    );
    assert!(earlier
        .display
        .representative
        .context()
        .recovery_products()
        .iter()
        .all(|product| product.owner().module != family_owner));
    assert!(later
        .display
        .representative
        .context()
        .recovery_products()
        .iter()
        .any(|product| product.owner().module == family_owner));
    assert_ne!(earlier.display.renderer.identity, later.display.renderer.identity, "a new family environment changes the complete display observation even without another Display dictionary");
    assert!(!Arc::ptr_eq(
        &earlier.display.renderer,
        &later.display.renderer
    ));
    assert_conflicting_displays(&earlier, &later);
    for input in [earlier, later] {
        assert_eq!(
            preview_in_receiver(&mut resident, input, &fixture.recipe),
            serde_json::json!(["<opaque>", false])
        );
    }
}

#[test]
fn activation_preview_selected_original_dictionary_without_native_body_is_unavailable() {
    let (root, recipe) = InputFixture::source_recipe(true);
    let home = root.path().join("home");
    std::fs::write(
        home.join("ActivationDisplayUnavailable.hs"),
        include_str!("fixtures/activation-input-unavailable-display.hs"),
    )
    .unwrap();
    let mut include = recipe.include.clone();
    include.push(home);
    let recipe = Arc::new(InputRecipe::capture(
        insert_preamble_imports(&recipe.preamble, "ActivationDisplayUnavailable ()"),
        recipe.row.clone(),
        include,
    ));
    let session = SessionId(1743);
    let library = SessionLib::open(session, root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let view = PersistentSession::new(Some(library), crate::DEFAULT_NURSERY_SIZE)
        .compile_view_in(ScopeId::ROOT)
        .unwrap();
    let producer = compiled(compile_turn(
        &view,
        &recipe,
        include_str!("fixtures/activation-input-opaque.hs"),
        &[],
    ));
    assert_startup_origin("unused foreign-export dictionary owner", &producer, true);
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer,
    };
    let mut resident = fixture.fresh();
    let (owner, interface) = parked_input_owner(&fixture, &mut resident);
    let mounted = mount_original(&mut resident, owner, interface);
    let binding = mounted.binding();
    let dictionary_owner = mounted
        .display
        .representative
        .context()
        .artifact_view()
        .descriptors()
        .into_iter()
        .find(|owner| owner.owner.module == "ActivationDisplayUnavailable")
        .expect("actual original output retains the dictionary owner's canonical interface");
    assert_eq!(
        dictionary_owner.kind,
        tidepool_toolchain::artifact_inventory::ArtifactKind::CanonicalModuleInterface
    );
    assert!(dictionary_owner.product_sha256.is_none());
    let view = resident
        .compile_view_in(resident.public_scope())
        .unwrap()
        .with_scoped_injection();
    let admission = resident.admit_activation_preview(mounted, view).unwrap();
    let roots = resident.persistent_roots_count();
    let visibility = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let template = turn::assemble_activation_preview_module(512);
    let selected = compile_activation_preview(
        Arc::clone(&admission),
        &template,
        512,
        &fixture.recipe.include,
    )
    .expect(
        "selected dictionary lacking native original Core has an authenticated unavailable result",
    );
    match selected {
        turn::ActivationPreviewCompilation::OriginalDisplayEvidenceUnavailable => {},
        turn::ActivationPreviewCompilation::Opaque => panic!(
            "an opaque proof is not authenticated unavailable evidence"
        ),
        turn::ActivationPreviewCompilation::Ready(compiled) => panic!(
            "original dictionary {} has no native body, but preview returned Ready with {:?} disposition",
            dictionary_owner.owner.module,
            compiled.proof().disposition(),
        ),
    }
    assert!(
        tidepool_extract_cmd::extract_spawn_count() > submissions,
        "the actual compiler probed and selected the original dictionary"
    );
    // The same missing dictionary now occurs only in an exported sibling.
    // Its reference to the entry point constrains the original input type.
    let mut sibling_template = template.replace(
        "{{ACTIVATION_PREVIEW}}",
        "(TidepoolScaffoldText.empty, False)",
    );
    sibling_template.push_str(
        "\n{-# NOINLINE unusedOriginalDisplay #-}\n\
         unusedOriginalDisplay __activationInput = const ({{ACTIVATION_PREVIEW}}) (__activationPreview __activationInput)\n",
    );
    let sibling =
        compile_activation_preview(admission, &sibling_template, 512, &fixture.recipe.include);
    let diagnostics = match sibling {
        Err(turn::ActivationRendererFailure::Frontend(turn::TurnFailure {
            error: crate::CompileError::WorkerFailure(diagnostics),
            ..
        })) => diagnostics,
        Err(error) => panic!("expected the withdrawn target's strict root refusal: {error:?}"),
        Ok(_) => panic!(
            "a missing sibling dictionary cannot issue an executable or an unavailable preview"
        ),
    };
    assert!(
        diagnostics.iter().any(|entry| entry
            .message
            .starts_with("target root lacks a current HOME group:")
            && entry.message.contains("symbolOccurrence = \"__prepared\"")),
        "expected the unissued target root: {diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|entry| entry
            .message
            .contains("UnavailableOriginalHomeDependencies")
            && entry.message.contains("ActivationDisplayUnavailable")
            && entry.message.contains("$fDisplayInput_$cdisplayWith")),
        "the sibling's missing original dictionary must withdraw the module: {diagnostics:?}"
    );
    assert_eq!(resident.persistent_roots_count(), roots);
    assert_eq!(
        resident.public_visibility_snapshot_in(resident.public_scope()),
        Some(visibility)
    );
    assert!(resident.state.bindings().get(binding).is_some());
}

#[test]
fn activation_preview_keeps_completed_output_separate_from_type_only_input() {
    use tidepool_toolchain::activation_preview::OriginalDisplayContext;
    let fixture = ordinary_home_display_fixture(SessionId(1740));
    let mut resident = fixture.fresh();
    let (owner, interface) = parked_input_owner(&fixture, &mut resident);
    let mounted = mount_original(&mut resident, owner, interface);
    let binding = mounted.binding();
    let type_only = mounted.interface().prototype().type_interfaces().clone();
    assert_eq!(
        type_only.toolchain_identity_sha256(),
        mounted
            .display
            .representative
            .context()
            .toolchain_identity_sha256()
    );
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    let roots = resident.persistent_roots_count();
    let visibility = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    let selected = OriginalDisplayContext::issue(
        mounted.interface().prototype(),
        mounted.display.representative.completed().unwrap(),
    )
    .expect("the actual output owns complete original evidence separately from TYPE input");
    assert!(Arc::ptr_eq(
        selected.execution_evidence(),
        &mounted.display.representative
    ));
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        submissions,
        "no incomplete instance solver was invoked"
    );
    assert_eq!(resident.persistent_roots_count(), roots);
    assert_eq!(
        resident
            .public_visibility_snapshot_in(resident.public_scope())
            .as_ref(),
        Some(&visibility)
    );
    assert!(resident.state.bindings().get(binding).is_some());
}

#[test]
fn activation_task_input_preserves_parent_action_row_across_child_facade() {
    let (root, recipe) = InputFixture::source_recipe(false);
    let session = SessionId(1736);
    let mut resident = InputFixture::fresh_in(session, &root, &recipe);
    publish_fixture_declaration(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-resident-task.hs"),
        3,
    );
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, producer, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-resident-request.hs"),
        execution.clone(),
    );
    assert!(bound.is_empty());
    let fixture = InputFixture {
        root,
        session,
        recipe,
        producer,
    };
    let reservation = fixture.start(&mut resident);
    resident.set_run_context(resident.public_context()).unwrap();
    let (submission, hole) = fixture.deliver(&mut resident, reservation, 1);
    let site = parked_site(&mut resident, &hole);
    let realm = resident.parked_realm(&hole).unwrap();
    let input = resident
        .capture_activation_input(&hole, realm, site)
        .unwrap();

    let child_effects = TestEffectSurface::minimal(&[]).unwrap();
    let child_recipe = Arc::new(InputRecipe::capture(
        child_effects.preamble().to_owned(),
        child_effects.row().to_owned(),
        child_effects.include_paths().to_vec(),
    ));
    assert_ne!(child_recipe.row, fixture.recipe.row);
    let (owner, interface) = issued_captured_input(&mut resident, input);
    mount_original(&mut resident, owner, interface);
    original_value_probe(
        &mut resident,
        &child_recipe,
        "originalProject sessionInput",
        42,
    );

    let action_execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: action_execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let source = "originalActionResult <- originalAction sessionInput";
    let before = resident
        .public_visibility_snapshot_in(action_execution.private_scope())
        .unwrap();
    let failure = try_check_fixture_cell(
        &mut resident,
        &child_recipe,
        source,
        action_execution.clone(),
        0,
    )
    .err()
    .expect("captured parent action cannot be retyped to the child empty effect row");
    assert!(
        matches!(
            failure.cause,
            crate::session::CellCheckCause::Compiler(crate::CompileError::Diagnostics(_))
        ),
        "{failure:?}"
    );
    assert_eq!(
        resident
            .public_visibility_snapshot_in(action_execution.private_scope())
            .unwrap(),
        before
    );
    assert!(!resident
        .binding_names_in(action_execution.private_scope())
        .iter()
        .any(|name| name == "originalActionResult"));
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(action_execution.private_scope());

    let action_execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: action_execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, compiled, _) = compile_checked_binding(
        &mut resident,
        &fixture.recipe,
        source,
        action_execution.clone(),
    );
    let [binder] = bound.as_slice() else {
        panic!("parent action has one checked result");
    };
    let ResidentOutcome::Completed { result, .. } = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
    })
    .expect("execute the original captured closure under its original permitted effect row") else {
        panic!("pure parent action must complete");
    };
    assert_eq!(result.to_json(), serde_json::json!(43));
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(action_execution.private_scope());
    assert!(matches!(
        fixture.resume_activation(&mut resident, hole),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));
    resident.retire_scope(execution.private_scope());
    assert!(resident.parked_holes().is_empty());
}

fn parked_input_owner(
    fixture: &InputFixture,
    resident: &mut TestSession,
) -> (RuntimeActivationInputAdmission, InputInterface) {
    let reservation = fixture.start(resident);
    let (_, hole) = fixture.deliver(resident, reservation, 1);
    let site = parked_site(resident, &hole);
    issued_input(resident, &hole, site)
}

// These fixtures demand HOME exports from the current scope via their direct owner.
fn direct_home_slot(
    selection: &NativeDomainSelection,
    home: &SourceInstanceLease,
) -> ScopedNativeExport {
    let slot = ScopedNativeExport {
        domain: selection
            .domain_for_owner(selection.current(), home.owner())
            .unwrap(),
        binding: home.binding(),
        value: home.value(),
    };
    let selected = selection
        .root(&slot)
        .unwrap()
        .expect("HOME is selected in its authored domain");
    assert_eq!(selected.instance(), home.instance());
    assert_eq!(selected.handle(), home.handle());
    slot
}

#[test]
fn durable_activation_binding_retains_private_authored_source_after_retirement_and_collection() {
    use crate::session::{PublicManifestCommit, PublicationDecision, RecoveryPublicOwner};
    let (root, recipe) = InputFixture::source_recipe(false);
    let session = SessionId(1741);
    let durable_root = tempfile::tempdir().unwrap();
    let recovery =
        crate::session::recovery_test_fixture::RecoveryFixture::create(durable_root.path());
    let mut library = SessionLib::open(session, durable_root.path().join("compiler"))
        .unwrap()
        .with_validation_include(recipe.include.clone());
    // Attach before receiver setup can reserve a Join identity.
    assert_eq!(library.generation(), Generation(0));
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut library, settlement))
        .unwrap_or_else(|error| {
            panic!("fresh declaration library must attach recovery: {error:?}")
        });
    let protocol_bootstrap = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        session,
    );
    let protocol_original = protocol_bootstrap.protocol_original();
    let mut resident = InputFixture::fresh_with_selected_receiver(
        library,
        &recipe,
        include_str!("fixtures/activation-input-receiver.hs"),
        2,
        Some(protocol_original.clone()),
    );
    fn selected_home_sources(
        selection: &NativeDomainSelection,
    ) -> impl Iterator<Item = &SourceInstanceLease> {
        selection.selected().filter_map(|lease| match lease {
            NativeInstanceLease::Home(home) => Some(home),
            NativeInstanceLease::Package(_) => None,
        })
    }
    let selected_sources = |selection: &NativeDomainSelection| {
        let mut sources = selected_home_sources(selection)
            .map(|home| {
                (
                    direct_home_slot(selection, home),
                    home.binder().clone(),
                    home.instance(),
                    home.handle(),
                )
            })
            .collect::<Vec<_>>();
        sources.sort_by_key(|row| row.0);
        sources
    };
    let parent_selection = resident
        .state
        .bindings()
        .native_domain_selection_in(resident.public_source.scope())
        .unwrap();
    assert_eq!(resident.state.lib().scope_tip(ScopeId::ROOT), Generation(0));
    let durable_ceiling = recovery.state().allocation_ceiling;
    assert_eq!(
        crate::session::recovery_test_fixture::graph(resident.state.lib()).high_water(),
        durable_ceiling,
    );
    assert!(durable_ceiling >= resident.state.lib().generation());
    let public = resident
        .resident
        .fork_scope(resident.public_source.scope())
        .unwrap();
    let public_source = resident.adopt_initial_notebook_scope(public).unwrap();
    resident.public_source = public_source;
    assert_eq!(resident.public_source.scope(), public);
    let durable = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/private-source-input").unwrap(),
        1,
    )
    .unwrap();
    let public_context = SessionRunContext {
        lexical_scope: public,
        ..resident.public_context()
    };
    resident.set_run_context(public_context).unwrap();
    publish_protocol_original(
        &mut resident,
        &recipe,
        public,
        protocol_original.selection.clone(),
    );
    assert!(matches!(
        resident
            .initialize_durable_public_scope(durable.clone(), public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    resident.bootstrap_world(&recipe);
    let before = resident.public_visibility_snapshot_in(public).unwrap();
    let before_binding_ids = resident
        .state
        .bindings()
        .scope_reachable_binding_ids(public);
    let before_selection = resident
        .state
        .bindings()
        .native_domain_selection_in(public)
        .unwrap();
    let physical_sources = |selection: &NativeDomainSelection| {
        let mut rows = selected_sources(selection)
            .into_iter()
            .map(|(slot, binder, instance, handle)| {
                ((slot.binding, slot.value, binder), instance, handle)
            })
            .collect::<Vec<_>>();
        rows.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
        rows
    };
    assert_eq!(
        physical_sources(&before_selection),
        physical_sources(&parent_selection)
    );
    let before_binding_tip = resident.state.bindings().tip_id(public);

    let producer_execution = Arc::new(source_action(&mut resident, |resident, _| {
        resident
            .begin_durable_private_execution(&durable, public)
            .unwrap()
    }));
    assert!(Arc::ptr_eq(
        &producer_execution.original_source().unwrap(),
        resident.public_source.original_source()
    ));
    let producer_scope = producer_execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: producer_scope,
            ..public_context
        })
        .unwrap();
    let checked = check_fixture_cell(
        &mut resident,
        &recipe,
        include_str!("fixtures/activation-input-private-source.hs"),
        producer_execution.clone(),
        1,
    );
    assert_eq!(checked.checked.items.len(), 2);
    let private_declaration = checked.adopt_declaration(&mut resident);
    let private_owner = checked
        .checked
        .checked_item(0)
        .unwrap()
        .planned_declaration()
        .unwrap()
        .product()
        .home_code_owner();
    assert_eq!(private_owner.module, private_declaration);
    assert!(selected_home_sources(&before_selection).all(|lease| lease.owner() != &private_owner));
    assert_eq!(
        before_selection
            .domain_for_owner(before_selection.current(), &private_owner)
            .unwrap(),
        before_selection.current()
    );

    let (bound, producer, reservation) = checked.compile_binding(&mut resident, 1);
    assert_eq!(
        run_request_constructors(&producer),
        protocol_original.constructors
    );
    assert!(bound.is_empty());
    assert!(resident
        .current_decl_heads_in(producer_scope)
        .iter()
        .any(|(name, _)| name == "privateIncrement"));
    let fixture = InputFixture {
        root,
        session,
        recipe: recipe.clone(),
        producer,
    };
    let reservation_hole = fixture.start(&mut resident);
    let installed = resident
        .public_visibility_snapshot_in(producer_scope)
        .unwrap();
    assert_ne!(installed.source_instances(), before.source_instances());
    assert!(installed.source_instances().iter().any(|key| resident
        .state
        .bindings()
        .native_instance(key)
        .is_some_and(|lease| lease.export().module == private_declaration)));
    let (submission, activation) = fixture.deliver(&mut resident, reservation_hole, 1);
    let site = parked_site(&mut resident, &activation);
    let realm = resident.parked_realm(&activation).unwrap();
    let captured = resident
        .capture_activation_input(&activation, realm, site)
        .unwrap();
    resident.set_run_context(public_context).unwrap();
    let foreign_execution = Arc::new(source_action(&mut resident, |resident, _| {
        resident
            .begin_durable_private_execution(&durable, public)
            .unwrap()
    }));
    let activation_execution = Arc::new(source_action(&mut resident, |resident, _| {
        resident
            .begin_durable_private_execution(&durable, public)
            .unwrap()
    }));
    let activation_scope = activation_execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: activation_scope,
            ..public_context
        })
        .unwrap();
    let preparation = source_action(&mut resident, |resident, _| {
        resident.prepare_private_execution(activation_execution.clone(), None)
    })
    .unwrap();
    assert!(!preparation.has_input());
    let (input, interface) = issued_captured_input_with_private(
        &mut resident,
        captured,
        Some(preparation.snapshot().facts()),
    );
    let mounted = source_action(&mut resident, |resident, _| {
        resident.mount_activation_input(input, interface)
    })
    .unwrap();
    drop(preparation);
    let published_binding = mounted.binding();
    assert!(!before_binding_ids.contains(&published_binding));
    let view = resident
        .compile_view_in(activation_scope)
        .unwrap()
        .with_scoped_injection();
    let preview = resident.admit_activation_preview(mounted, view).unwrap();
    assert_eq!(preview.mounted_scope(), activation_scope);
    assert_ne!(preview.source_lease().scope(), preview.mounted_scope());
    assert!(resident
        .state
        .bindings()
        .is_live(preview.source_lease().scope()));
    assert!(matches!(
        resident.snapshot_activation_publication(&foreign_execution, &preview),
        Err(ResidentError::ActivationPreviewRefused { binding })
            if binding == published_binding
    ));
    assert!(foreign_execution.frozen_intent().is_none());
    resident.retire_scope(foreign_execution.private_scope());
    drop(foreign_execution);
    let recipient_sources = resident
        .public_visibility_snapshot_in(activation_scope)
        .unwrap()
        .source_instances()
        .clone();
    let base = resident
        .snapshot_activation_publication(&activation_execution, &preview)
        .unwrap();
    assert_eq!(
        base.intent.private_snapshot().source_instances(),
        &recipient_sources,
        "Final publication keeps the recipient's exact source selection"
    );
    let intent = activation_execution.frozen_intent().unwrap();
    assert_eq!(
        intent.binding_policy,
        crate::session::BindingPublicationPolicy::ActivationInput(published_binding)
    );
    assert!(matches!(
        source_action(&mut resident, |resident, _| resident
            .attempt_public_manifest(base.stage().unwrap(), &PublicationDecision::new())
            .map(crate::session::settled_manifest_attempt)
            .unwrap()),
        PublicManifestCommit::Durable
    ));
    let published = resident.public_visibility_snapshot_in(public).unwrap();
    assert_eq!(published.source_instances(), before.source_instances());
    let mut expected_binding_ids = before_binding_ids;
    expected_binding_ids.push(published_binding);
    expected_binding_ids.sort_by_key(|id| id.raw());
    assert_eq!(
        resident
            .state
            .bindings()
            .scope_reachable_binding_ids(public),
        expected_binding_ids
    );
    let mut expected_bindings = before.bindings().to_vec();
    expected_bindings.push(("sessionInput".into(), published_binding));
    expected_bindings.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(published.bindings(), expected_bindings);
    assert_eq!(published.epoch(), before.epoch() + 1);
    assert_eq!(resident.state.bindings().tip_id(public), before_binding_tip);
    let selection = resident
        .state
        .bindings()
        .native_domain_selection_in(public)
        .unwrap();
    assert_eq!(selection.current(), before_selection.current());
    assert_eq!(
        selected_sources(&selection),
        selected_sources(&before_selection)
    );
    assert_eq!(
        selection
            .domain_for_owner(selection.current(), &private_owner)
            .unwrap(),
        before_selection
            .domain_for_owner(before_selection.current(), &private_owner)
            .unwrap()
    );

    assert_eq!(published.declaration_tip(), before.declaration_tip());
    assert!(!resident
        .current_decl_heads_in(public)
        .iter()
        .any(|(name, _)| name == "privateIncrement"));
    drop(intent);
    assert!(matches!(
        fixture.resume_activation(&mut resident, activation),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut resident, submission),
        ResidentOutcome::Completed { .. }
    ));
    resident.set_run_context(public_context).unwrap();
    drop(preview);
    drop(reservation);
    drop(checked);
    let InputFixture {
        root: _source_root,
        producer,
        recipe: producer_recipe,
        ..
    } = fixture;
    drop(producer);
    drop(producer_recipe);
    drop(producer_execution);
    drop(activation_execution);
    resident.retire_scope(producer_scope);
    resident.retire_scope(activation_scope);
    assert!(resident.parked_holes().is_empty());
    assert_eq!(resident.outstanding_custody(), 0);
    let prepared = resident.state.prepared_mut().unwrap();
    let collections = prepared.heap_stats().gc_count;
    prepared.quiesce_and_collect_now().unwrap();
    assert_eq!(prepared.heap_stats().gc_count, collections + 1);
    let read = Arc::new(source_action(&mut resident, |resident, _| {
        resident
            .begin_durable_private_execution(&durable, public)
            .unwrap()
    }));
    let read_scope = read.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: read_scope,
            ..public_context
        })
        .unwrap();
    let (bound, code, item) = compile_checked_binding(
        &mut resident,
        &recipe,
        "privateSourceResult <- pure (sessionInput (1 :: Int))",
        read.clone(),
    );
    let ResidentOutcome::Completed { result, .. } = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(code.code(), &bound)
    })
    .unwrap() else {
        panic!("published original closure must complete after collection");
    };
    assert_eq!(result.to_json(), serde_json::json!(42));
    resident.set_run_context(public_context).unwrap();
    drop(item);
    drop(code);
    drop(read);
    resident.retire_scope(read_scope);
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        published
    );
}

fn assert_unpublished_input(
    resident: &mut TestSession,
    scope: ScopeId,
    visibility: &crate::session::PublicVisibilitySnapshot,
    handles_with_input: usize,
    persistent_roots: usize,
) {
    assert_eq!(resident.value_handle_count(), handles_with_input - 1);
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(
        resident.persistent_roots_count(),
        persistent_roots - 1,
        "refusal releases the affine input's owned root without publishing a binding"
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(scope).as_ref(),
        Some(visibility)
    );
    assert!(!resident
        .binding_names_in(scope)
        .iter()
        .any(|name| name == "sessionInput"));
}

#[test]
fn activation_input_staging_does_not_publish_a_reserved_interface() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1737),
    );
    let mut resident = fixture.fresh();
    let (owner, interface) = parked_input_owner(&fixture, &mut resident);
    let reservation = &owner.reservation;
    let view = resident.compile_view_in(resident.public_scope()).unwrap();
    let other = interface
        .prototype()
        .prepare_in_declarations(view.exact_declaration_context().map(Arc::as_ref))
        .unwrap()
        .interface_request(
            interface.admission_digest(),
            owner.interface_request().generation(),
            owner.interface_request().binding().to_owned(),
        )
        .unwrap();
    let independent = tidepool_testing::with_settlement(|settlement| {
        tidepool_toolchain::artifacts::issue_host_binding_interface(&other, settlement)
    })
    .unwrap();
    assert_eq!(
        independent.value_interface_certificate().bytes_owned(),
        interface.value_interface_certificate().bytes_owned()
    );
    assert!(
        matches!(
            resident
                .state
                .consume_binding_interface(reservation, &independent),
            Err(SessionError::StaleStagedDeclaration)
        ),
        "the same slot, type and compiler bytes cannot substitute an independently issued request"
    );
    resident
        .state
        .validate_binding_interface(reservation, &interface)
        .unwrap();
    let certificate = interface.value_interface_certificate();
    let path = view
        .session_root()
        .join(certificate.owner().relative_hi_path());
    let visibility = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    let handles = resident.value_handle_count();
    let roots = resident.persistent_roots_count();
    let staged = resident
        .state
        .stage_checked_value_interface(certificate.clone())
        .unwrap();
    resident
        .state
        .validate_staged_value_interface(&staged)
        .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        certificate.bytes_owned().as_ref()
    );
    let current = resident.compile_view_in(resident.public_scope()).unwrap();
    assert!(current.is_current_for(&view) && view.is_current_for(&current));
    assert_eq!(
        current.next_value_generation(),
        view.next_value_generation()
    );
    assert_eq!(current.injected_values(), view.injected_values());
    assert_eq!(
        resident
            .public_visibility_snapshot_in(resident.public_scope())
            .as_ref(),
        Some(&visibility)
    );
    assert!(resident
        .state
        .retained_checked_value_artifact(certificate.owner())
        .is_none());
    assert_eq!(resident.value_handle_count(), handles);
    assert_eq!(resident.persistent_roots_count(), roots);
    let foreign_root = tempfile::tempdir().unwrap();
    let foreign = InputFixture::fresh_in(SessionId(1738), &foreign_root, &fixture.recipe);
    assert!(matches!(
        foreign.state.validate_staged_value_interface(&staged),
        Err(SessionError::StaleStagedDeclaration)
    ));
    drop(staged);
    assert!(
        !path.exists(),
        "dropping a stage cleans only its uncommitted creation"
    );
    mount_original(&mut resident, owner, interface);
    assert!(path.exists());
    let repeated = resident
        .state
        .stage_checked_value_interface(certificate.clone())
        .expect("the installed certificate remains an idempotent admission");
    resident
        .state
        .validate_staged_value_interface(&repeated)
        .unwrap();
    drop(repeated);

    let independent_root = tempfile::tempdir().unwrap();
    let mut independent =
        InputFixture::fresh_in(SessionId(1739), &independent_root, &fixture.recipe);
    let (independent_owner, independent_interface) = parked_input_owner(&fixture, &mut independent);
    let independent_certificate = independent_interface.value_interface_certificate();
    assert_eq!(independent_certificate.owner(), certificate.owner());
    assert_eq!(
        independent_certificate.bytes_owned(),
        certificate.bytes_owned()
    );
    mount_original(&mut independent, independent_owner, independent_interface);
    assert!(matches!(
        resident
            .state
            .stage_checked_value_interface(independent_certificate),
        Err(SessionError::StaleStagedDeclaration)
    ));
    assert!(Arc::ptr_eq(
        resident
            .state
            .retained_checked_value_artifact(certificate.owner())
            .unwrap(),
        &certificate
    ));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        certificate.bytes_owned().as_ref()
    );
}

#[test]
fn activation_input_interface_staging_io_failure_precedes_root_consumption() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1731),
    );
    #[derive(Clone, Copy)]
    enum ExistingFile {
        Directory,
        Conflict,
        Identical,
    }
    for existing in [
        ExistingFile::Directory,
        ExistingFile::Conflict,
        ExistingFile::Identical,
    ] {
        let mut resident = fixture.fresh();
        let (owner, interface) = parked_input_owner(&fixture, &mut resident);
        let reservation = owner.reservation.clone();
        let certificate = interface.value_interface_certificate();
        let path = resident
            .compile_view_in(resident.public_scope())
            .unwrap()
            .session_root()
            .join(certificate.owner().relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        match existing {
            ExistingFile::Directory => std::fs::create_dir(&path).unwrap(),
            ExistingFile::Conflict => {
                std::fs::write(&path, b"unrelated immutable interface").unwrap()
            }
            ExistingFile::Identical => std::fs::write(&path, certificate.bytes_owned()).unwrap(),
        }
        let visibility = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        let handles = resident.value_handle_count();
        let roots = resident.persistent_roots_count();
        let requests = tidepool_toolchain::artifacts::host_binding_interface_request_count();
        match existing {
            ExistingFile::Identical => {
                let mounted = mount_original(&mut resident, owner, interface);
                drop(mounted);
                assert_eq!(
                    std::fs::read(&path).unwrap(),
                    certificate.bytes_owned().as_ref()
                );
            }
            ExistingFile::Directory | ExistingFile::Conflict => {
                let error = source_action(&mut resident, |resident, _| {
                    resident.mount_activation_input(owner, interface.clone())
                })
                .err()
                .expect("real filesystem failure must refuse before consuming input");
                assert!(
                    matches!(error, ResidentError::Session(SessionError::Io(_))),
                    "{error:?}"
                );
                let scope = resident.public_scope();
                assert_unpublished_input(&mut resident, scope, &visibility, handles, roots);
                assert!(
                    resident
                        .state
                        .validate_binding_interface(&reservation, &interface)
                        .is_ok(),
                    "staging failure cannot consume the reservation"
                );
                assert!(resident
                    .state
                    .retained_checked_value_artifact(certificate.owner())
                    .is_none());
                match existing {
                    ExistingFile::Directory => assert!(path.is_dir()),
                    ExistingFile::Conflict => assert_eq!(
                        std::fs::read(&path).unwrap(),
                        b"unrelated immutable interface"
                    ),
                    ExistingFile::Identical => unreachable!(),
                }
            }
        }
        assert_eq!(
            tidepool_toolchain::artifacts::host_binding_interface_request_count(),
            requests,
            "mount cannot retry interface issuance or rebuild a consumed root"
        );
        drop(resident);
        if path.is_dir() {
            std::fs::remove_dir(&path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[test]
fn activation_input_mount_observes_invocation_and_resource_cancellation_before_transfer() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1732),
    );
    for invocation in [true, false] {
        let mut resident = fixture.fresh();
        let (owner, interface) = parked_input_owner(&fixture, &mut resident);
        let reservation = owner.reservation.clone();
        let certificate = interface.value_interface_certificate();
        let path = resident
            .compile_view_in(resident.public_scope())
            .unwrap()
            .session_root()
            .join(certificate.owner().relative_hi_path());
        let visibility = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        let handles = resident.value_handle_count();
        let roots = resident.persistent_roots_count();
        let original = resident.public_source.original_source().clone();
        let error = if invocation {
            resident
                .with_invocation_cancel(
                    Arc::new(std::sync::atomic::AtomicBool::new(true)),
                    |resident| {
                        source_action_with_original(resident, original, |resident, _| {
                            resident.mount_activation_input(owner, interface.clone())
                        })
                    },
                )
                .err()
        } else {
            resident
                .state
                .require_prepared()
                .unwrap()
                .cancel_handle(RealmId::ROOT)
                .cancel();
            source_action(&mut resident, |resident, _| {
                resident.mount_activation_input(owner, interface.clone())
            })
            .err()
        }
        .expect("observed cancellation refuses before affine root transfer");
        assert!(
            matches!(
                error,
                ResidentError::Prepared(PreparedRuntimeError::Cancelled)
            ),
            "{error:?}"
        );
        let scope = resident.public_scope();
        assert_unpublished_input(&mut resident, scope, &visibility, handles, roots);
        assert!(resident
            .state
            .validate_binding_interface(&reservation, &interface)
            .is_ok());
        assert!(resident
            .state
            .retained_checked_value_artifact(certificate.owner())
            .is_none());
        assert!(
            !path.exists(),
            "uncommitted interface staging removes only its own file"
        );
    }
}

#[test]
fn activation_input_mount_fences_owner_epoch_visibility_and_consumed_reservations() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1733),
    );
    enum Fence {
        OwnerEpoch,
        Visibility,
        Consumed,
        ForeignSession,
        Principal,
    }
    for fence in [
        Fence::OwnerEpoch,
        Fence::Visibility,
        Fence::Consumed,
        Fence::ForeignSession,
        Fence::Principal,
    ] {
        let mut resident = fixture.fresh();
        let (owner, interface) = parked_input_owner(&fixture, &mut resident);
        let reservation = owner.reservation.clone();
        match fence {
            Fence::OwnerEpoch => {}
            Fence::Visibility => resident
                .resident
                .advance_public_visibility(resident.public_source.scope()),
            Fence::Consumed => {
                resident
                    .state
                    .consume_binding_interface(&reservation, &interface)
                    .unwrap();
            }
            Fence::ForeignSession => {
                let destination_root = tempfile::tempdir().unwrap();
                let mut destination =
                    InputFixture::fresh_in(SessionId(1734), &destination_root, &fixture.recipe);
                let visibility = destination
                    .public_visibility_snapshot_in(destination.public_scope())
                    .unwrap();
                let roots = destination.persistent_roots_count();
                let handles = resident.value_handle_count();
                assert!(matches!(
                    source_action(&mut destination, |destination, _| destination
                        .mount_activation_input(owner, interface)),
                    Err(ResidentError::ForeignCustody)
                ));
                assert_eq!(resident.value_handle_count(), handles - 1);
                assert_eq!(resident.outstanding_custody(), 0);
                assert_eq!(destination.persistent_roots_count(), roots);
                assert_eq!(
                    destination
                        .public_visibility_snapshot_in(destination.public_scope())
                        .unwrap(),
                    visibility
                );
                continue;
            }
            Fence::Principal => {
                let mut context = resident.run_context();
                context.principal.incarnation += 1;
                resident.set_run_context(context).unwrap();
            }
        }
        let visibility = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        let handles = resident.value_handle_count();
        let roots = resident.persistent_roots_count();
        let error = source_action(&mut resident, |resident, _| {
            if matches!(fence, Fence::OwnerEpoch) {
                let next = resident
                    .state
                    .prepare_execution_admission_epoch_advance()
                    .unwrap();
                resident
                    .state
                    .invalidate_execution_admissions_after_owner_transfer(next);
            }
            resident.mount_activation_input(owner, interface)
        })
        .err()
        .expect("stale or consumed admission must not transfer the original root");
        assert!(
            matches!(
                error,
                ResidentError::Session(SessionError::StaleStagedDeclaration)
                    | ResidentError::InvalidActivationInput { .. }
            ),
            "{error:?}"
        );
        let scope = resident.public_scope();
        assert_unpublished_input(&mut resident, scope, &visibility, handles, roots);
    }
}

#[test]
fn activation_input_reservation_refuses_visible_names_without_recompiling() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1743),
    );
    for materialized in [false, true] {
        let mut resident = fixture.fresh();
        if materialized {
            let (owner, interface) = parked_input_owner(&fixture, &mut resident);
            drop(mount_original(&mut resident, owner, interface));
        } else {
            publish_fixture_declaration(
                &mut resident,
                &fixture.recipe,
                "sessionInput :: Int\nsessionInput = 13",
                0,
            );
        }
        let reservation = fixture.start(&mut resident);
        let (_, hole) = fixture.deliver(&mut resident, reservation, 1);
        let site = parked_site(&mut resident, &hole);
        let realm = resident.parked_realm(&hole).unwrap();
        let input = resident
            .capture_activation_input(&hole, realm, site)
            .unwrap();
        let visibility = resident
            .public_visibility_snapshot_in(resident.public_scope())
            .unwrap();
        let heads = resident.current_decl_heads_in(resident.public_scope());
        let generation = resident.val_gen();
        let handles = resident.value_handle_count();
        let roots = resident.persistent_roots_count();
        let submissions = tidepool_extract_cmd::extract_spawn_count();
        let requests = tidepool_toolchain::artifacts::host_binding_interface_request_count();
        let scope = resident.public_scope();
        let result = source_action(&mut resident, |resident, _| {
            resident.admit_activation_input_in(scope, input)
        });
        assert!(matches!(result, Err(ResidentError::Session(
            SessionError::HostBindingNameCollision { scope: rejected, ref binding }
        )) if rejected == scope && binding == "sessionInput"));
        assert_eq!(
            resident
                .public_visibility_snapshot_in(resident.public_scope())
                .unwrap(),
            visibility
        );
        assert_eq!(
            resident.current_decl_heads_in(resident.public_scope()),
            heads
        );
        assert_eq!(resident.val_gen(), generation);
        assert_eq!(tidepool_extract_cmd::extract_spawn_count(), submissions);
        assert_eq!(
            tidepool_toolchain::artifacts::host_binding_interface_request_count(),
            requests
        );
        assert_eq!(resident.outstanding_custody(), 0);
        assert_eq!(resident.value_handle_count(), handles - 1);
        assert_eq!(resident.persistent_roots_count(), roots - 1);
    }
}

#[test]
fn activation_input_committed_binding_owns_interface_and_scope_releases_root_once() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1735),
    );
    let mut resident = fixture.fresh();
    let public = resident.public_scope();
    let scope_lease = resident.retain_lexical_scope(public).unwrap();
    let scope = scope_lease.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: scope,
            ..resident.public_context()
        })
        .unwrap();
    let (owner, interface) = parked_input_owner(&fixture, &mut resident);
    let roots = resident.persistent_roots_count() - 1;
    let certificate = interface.value_interface_certificate();
    let certificate_lease = Arc::downgrade(&certificate);
    let prototype_lease = Arc::downgrade(interface.prototype());
    let mounted = mount_original(&mut resident, owner, interface);
    let binding = mounted.binding();
    drop(mounted);
    drop(certificate);
    assert!(
        certificate_lease.upgrade().is_some(),
        "binding owns its checked interface lease"
    );
    assert!(
        prototype_lease.upgrade().is_some(),
        "binding retains its original type/context prototype"
    );
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(resident.persistent_roots_count(), roots + 1);
    resident
        .state
        .require_prepared()
        .unwrap()
        .cancel_handle(RealmId::ROOT)
        .cancel();
    let parked = resident.parked_count();
    let roots_before_retirement = resident.persistent_roots_count();
    let retired = resident.retire_scope(scope);
    assert_eq!(retired.bindings_retired, 1);
    assert_eq!(
        retired.roots_released,
        roots_before_retirement - resident.persistent_roots_count()
    );
    assert!(retired.roots_released >= retired.bindings_retired);
    assert_eq!(
        resident.parked_count(),
        parked,
        "scope cleanup leaves original parked callers owned by their realm"
    );
    assert!(resident.state.bindings().get(binding).is_none());
    assert!(resident.state.binding_provenance(binding.raw()).is_none());
    assert_eq!(resident.retire_scope(scope), ScopeRetirement::default());
    assert!(certificate_lease.upgrade().is_none());
    assert!(
        prototype_lease.upgrade().is_some(),
        "the original parked caller still owns its checked type prototype"
    );
    drop(resident);
    drop(scope_lease);
    drop(fixture);
    assert!(prototype_lease.upgrade().is_none());
}

fn checked_text_host_carrier(
    resident: &mut TestSession,
    recipe: &InputRecipe,
    execution: &Arc<crate::session::PrivateExecutionAdmission>,
    name: &str,
) -> PreparedHostCarrier {
    let preparation = source_action(resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
    })
    .unwrap();
    let imports = SourceImports::from_specs([
        "qualified Data.Text as TidepoolHostText",
        "qualified Data.Text.Internal as TidepoolHostTextInternal",
        "qualified GHC.Exts as TidepoolHostExts",
        "qualified Tidepool.Aeson as TidepoolHostJson",
    ]);
    let specification = fixture_cell_recipe(
        recipe,
        &format!("{name} <- pure ((case TidepoolHostExts.noinline (TidepoolHostText.pack \"\") of TidepoolHostTextInternal.Text bytes offset length -> TidepoolHostTextInternal.Text bytes offset length) :: TidepoolHostText.Text)"),
        &imports,
    );
    let plan = parse_host_fixture_cell(resident, preparation, specification);
    let admission = source_action(resident, |resident, _| {
        resident.admit_world_planned_host_carrier(
            plan,
            name.to_owned(),
            HostBindingType::TEXT,
            [19; 32],
        )
    })
    .unwrap();
    let original = resident.public_source.original_source().clone();
    let prepared = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, settlement| turn::prepare_cell_program_admitted(owner, admission, settlement),
        )
        .unwrap();
    let (checked, program) = turn::finish_cell_program_admitted(prepared).unwrap();
    let prefix = resident.begin_cell_program(program).unwrap().unwrap();
    let fixture = CheckedFixtureCell { checked, prefix };
    let (bound, compiled, item) = fixture.compile_binding(resident, 0);
    let [binder] = bound.as_slice() else {
        panic!("the checked cleanup carrier has one original binder");
    };
    let step = resident.checked_step(item.prefix(), item.item()).unwrap();
    let carrier = HostCarrier::from_checked(
        item,
        binder.clone(),
        compiled.into_code(),
        HostBindingType::TEXT,
        step,
    )
    .unwrap();
    let images = carrier.image_request().prepare().unwrap();
    carrier.with_images(images).unwrap()
}

#[test]
fn recovery_report_tracks_visible_and_hidden_private_host_overlays_until_retirement() {
    use super::exact_recovery_acceptance_tests as recovery;
    use crate::session::{
        recovery_test_fixture::RecoveryFixture, HostInputVisibility, UnavailableBinding,
    };

    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage = RecoveryFixture::create(root.path());
    let owner = recovery::owner(1);
    let mut world = recovery::recovery_world(
        recovery::library(4444, &storage, effects.include_paths()),
        &effects,
        Some(owner.clone()),
    );
    let execution = recovery::begin_recovery_execution(&mut world);
    recovery::complete_recovery_cell(
        &mut world,
        &execution,
        "seed :: Int\nseed = 17\noverlay <- pure seed",
    );
    recovery::publish_recovery_world(&mut world, &execution, owner.clone());
    let lost = UnavailableBinding {
        name: "overlay",
        session: SessionId(4444),
        variable: world
            .resident
            .current_binding_in(world.source.scope(), "overlay")
            .unwrap()
            .0,
    };
    drop(execution);
    drop(world);

    let reopened = RecoveryFixture::reopen(storage.owner.clone());
    let world = recovery::reopen_recovery_world(
        recovery::library(4445, &reopened, effects.include_paths()),
        &effects,
        &owner,
    );
    let mut resident = TestSession {
        resident: world.resident,
        public_source: world.source,
    };
    let public = resident.public_scope();
    let assert_loss = |resident: &TestSession, scope, expected: &[UnavailableBinding<'_>]| {
        let report = resident
            .declaration_recovery_report_in(scope)
            .unwrap()
            .unwrap();
        assert_eq!(report.unavailable_binding_count(), expected.len());
        assert_eq!(report.unavailable_bindings().collect::<Vec<_>>(), expected);
    };
    for visibility in [HostInputVisibility::Visible, HostInputVisibility::Hidden] {
        let execution = begin_fixture_execution(&mut resident);
        let private = execution.private_scope();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..resident.public_context()
            })
            .unwrap();
        assert_loss(&resident, private, &[lost]);
        let carrier =
            checked_text_host_carrier(&mut resident, &world.recipe, &execution, lost.name);
        let mut mounted = source_action(&mut resident, |resident, _| {
            resident.mount_private_host_input(
                visibility,
                &execution,
                &carrier,
                HostPayload::Text("fresh"),
            )
        })
        .unwrap();
        let visible = visibility == HostInputVisibility::Visible;
        assert_eq!(
            resident
                .binding_names_in(private)
                .iter()
                .any(|name| name == lost.name),
            visible
        );
        assert_loss(
            &resident,
            private,
            if visible {
                &[]
            } else {
                std::slice::from_ref(&lost)
            },
        );
        assert_loss(&resident, public, &[lost]);
        resident
            .retire_private_host_binding_lease(&mut mounted)
            .unwrap();
        assert_loss(&resident, private, &[lost]);
        resident.set_run_context(resident.public_context()).unwrap();
        resident.retire_scope(private);
        assert!(matches!(resident.declaration_recovery_report_in(private),
            Err(SessionError::DeadScope(dead)) if dead == private));
    }
}

#[test]
fn private_host_preparation_preserves_active_frontier_across_hidden_refusal_and_retirement() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let fresh_owner = || {
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(SessionId(1745), root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let mut resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        resident.bootstrap_world(&recipe);
        let execution = begin_fixture_execution(&mut resident);
        let private = execution.private_scope();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..resident.public_context()
            })
            .unwrap();
        (root, resident, execution)
    };
    let (_root, mut resident, execution) = fresh_owner();
    let private = execution.private_scope();
    let world = |resident: &TestSession| {
        resident.state.lib().tips[&private]
            .inspection_world
            .live()
            .unwrap()
            .world
            .clone()
    };
    let carrier = checked_text_host_carrier(&mut resident, &recipe, &execution, "acceptedHost");
    let before_retention = source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
    })
    .unwrap();
    let prototype = resident.retain_host_binding_prototype(&carrier).unwrap();
    {
        let (_other_root, mut other, other_execution) = fresh_owner();
        assert_eq!(execution.session(), other_execution.session());
        assert_eq!(execution.private_scope(), other_execution.private_scope());
        let generation = other.state.val_gen();
        let rejected = source_action(&mut other, |resident, _| {
            resident.prepare_private_host_carrier(
                other_execution,
                [19; 32],
                Some(prototype.clone()),
            )
        });
        assert!(
            matches!(rejected, Err(SessionError::StaleStagedDeclaration)),
            "equal IDs and authority do not permit a foreign machine's prototype"
        );
        assert_eq!(other.state.val_gen(), generation);
    }
    let generation = resident.state.val_gen();
    let crossed = source_action(&mut resident, |resident, _| {
        resident.admit_private_host_binding_interface(before_retention, "laterPrototype".into())
    });
    assert!(
        matches!(
            crossed,
            Err(ResidentError::Session(SessionError::StaleStagedDeclaration))
        ),
        "a matching authority digest cannot add a prototype to an earlier preparation"
    );
    assert_eq!(resident.state.val_gen(), generation);
    let before_ready = world(&resident);
    let mut accepted = source_action(&mut resident, |resident, _| {
        carrier
            .checked_binding()
            .unwrap()
            .0
            .assert_rebuilt_host_reservation_refused(&resident.state);
        resident.mount_private_host_input(
            crate::session::HostInputVisibility::Visible,
            &execution,
            &carrier,
            HostPayload::Text("visible"),
        )
    })
    .unwrap();
    accepted.accept().unwrap();
    assert!(Arc::ptr_eq(&before_ready, &world(&resident)));
    source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], Some(prototype.clone()))
    })
    .unwrap();
    assert!(
        !Arc::ptr_eq(&before_ready, &world(&resident)),
        "Ready preparation reconciles the accepted host"
    );

    let (bound, compiled, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        "pendingPrivate <- pure (41 :: Int)",
        execution.clone(),
    );
    let active_world = world(&resident);
    let preparation = source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], Some(prototype.clone()))
    })
    .unwrap();
    let repeated = source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], Some(prototype.clone()))
    })
    .unwrap();
    assert!(
        Arc::ptr_eq(&active_world, &world(&resident)),
        "Active preparation preserves the parked predecessor"
    );
    assert_eq!(
        preparation.world().logical_id(),
        repeated.world().logical_id()
    );
    assert!(Arc::ptr_eq(
        &prototype,
        &resident
            .host_binding_prototype(HostBindingType::TEXT, [19; 32])
            .unwrap()
    ));

    let generation = resident.state.val_gen();
    let wrong_authority = source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [20; 32], Some(prototype.clone()))
    });
    assert!(
        matches!(wrong_authority, Err(SessionError::StaleStagedDeclaration)),
        "a prototype cannot cross the preparation authority"
    );
    assert_eq!(
        resident.state.val_gen(),
        generation,
        "refusal cannot allocate a value generation"
    );
    assert!(Arc::ptr_eq(&active_world, &world(&resident)));

    let admission = source_action(&mut resident, |resident, _| {
        resident.admit_private_host_binding_interface(preparation.clone(), "hiddenHost".into())
    })
    .unwrap();
    let interface = source_action(&mut resident, |_, settlement| {
        tidepool_toolchain::artifacts::issue_host_binding_interface(
            admission.interface_request(),
            settlement,
        )
    })
    .unwrap();
    let certificate = interface.value_interface_certificate();
    let hidden = HostCarrier::from_interface(admission, interface).unwrap();
    let images = hidden.image_request().prepare().unwrap();
    // The prototype and original share their linked target. A closed install
    // must never borrow the original checked plan or vice versa.
    assert!(Arc::ptr_eq(
        hidden.code().prepared_owner(),
        carrier.code().prepared_owner()
    ));
    assert!(matches!(
        carrier.images.0.native_plan(&hidden.code()),
        Err(PreparedRuntimeError::MissingPreparedNativeImage)
    ));
    assert!(matches!(
        images.0.native_plan(&carrier.code()),
        Err(PreparedRuntimeError::MissingPreparedNativeImage)
    ));
    let hidden = hidden.with_images(images).unwrap();
    let visibility = resident.public_visibility_snapshot_in(private).unwrap();
    let key = resident.state.scope_version(private).unwrap();
    let original = resident.public_source.original_source().clone();
    let error = resident
        .with_invocation_cancel(
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
            |resident| {
                source_action_with_original(resident, original, |resident, _| {
                    resident.mount_private_host_input(
                        crate::session::HostInputVisibility::Hidden,
                        &execution,
                        &hidden,
                        HostPayload::Text("hidden"),
                    )
                })
            },
        )
        .err()
        .expect("cancelled hidden mount refuses before consuming its reservation");
    assert!(matches!(
        error,
        ResidentError::Prepared(PreparedRuntimeError::Cancelled)
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(private),
        Some(visibility.clone())
    );
    assert_eq!(resident.state.scope_version(private), Some(key));
    assert!(Arc::ptr_eq(&active_world, &world(&resident)));
    assert_eq!(execution.pending_host_count(), 0);
    assert!(resident
        .state
        .retained_checked_value_artifact(certificate.owner())
        .is_none());

    let mut mounted = source_action(&mut resident, |resident, _| {
        resident.mount_private_host_input(
            crate::session::HostInputVisibility::Hidden,
            &execution,
            &hidden,
            HostPayload::Text("hidden"),
        )
    })
    .expect("the same interface reservation remains usable after cancellation");
    assert_eq!(execution.pending_host_count(), 1);
    let mounted_id = SessionVarId::from_extract(hidden.binding().var_id);
    // Retirement excludes a second settlement but leaves the state observable
    // while the resident performs fallible work. Failure restores the mount.
    std::thread::scope(|threads| {
        let refused = execution.commit_pending_retirement(
            mounted_id,
            crate::session::HostInputVisibility::Hidden,
            || {
                let (tx, rx) = std::sync::mpsc::channel();
                let observer = execution.clone();
                threads.spawn(move || {
                    let count = observer.pending_host_count();
                    let duplicate = observer.settle_pending_host(
                        mounted_id,
                        crate::session::HostInputVisibility::Hidden,
                    );
                    let _ = tx.send((
                        count,
                        matches!(duplicate, Err(SessionError::StaleStagedDeclaration)),
                    ));
                });
                let observation = rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("private lifecycle remains observable during retirement");
                assert_eq!(observation, (1, true));
                Err(SessionError::StaleStagedDeclaration)
            },
        );
        assert!(matches!(refused, Err(SessionError::StaleStagedDeclaration)));
    });
    assert_eq!(execution.pending_host_count(), 1);
    assert!(!resident
        .binding_names_in(private)
        .iter()
        .any(|name| name == "hiddenHost"));
    assert!(
        resident
            .public_visibility_snapshot_in(private)
            .unwrap()
            .bindings()
            .iter()
            .any(|(name, _)| name == "hiddenHost"),
        "publication identity retains hidden custody independently of name visibility"
    );
    assert!(Arc::ptr_eq(&active_world, &world(&resident)));
    source_action(&mut resident, |resident, _| {
        resident.prepare_private_host_carrier(execution.clone(), [19; 32], Some(prototype.clone()))
    })
    .unwrap();
    resident
        .retire_private_host_binding_lease(&mut mounted)
        .unwrap();
    assert_eq!(execution.pending_host_count(), 0);
    assert!(Arc::ptr_eq(&active_world, &world(&resident)));
    let outcome = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), &bound)
    })
    .expect("the original Active prefix survives hidden mount refusal, reuse and retirement");
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    let generation = resident.state.val_gen();
    assert!(
        source_action(&mut resident, |resident, _| {
            resident.admit_private_host_binding_interface(preparation, "staleActive".into())
        })
        .is_err(),
        "completion fences the earlier Active preparation"
    );
    assert_eq!(resident.state.val_gen(), generation);
    publish_checked_fixture(&mut resident, &execution, 2);
    original_value_probe(&mut resident, &recipe, "pendingPrivate + 1", 42);
}

#[test]
fn abandoned_private_mount_after_epoch_change_settles_only_after_scope_retirement() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1744), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    let private = execution.private_scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: private,
            ..resident.public_context()
        })
        .unwrap();
    let carrier = checked_text_host_carrier(&mut resident, &recipe, &execution, "cleanupInput");
    let prototype = resident.retain_host_binding_prototype(&carrier).unwrap();
    assert!(Arc::ptr_eq(
        &prototype,
        &resident
            .host_binding_prototype(HostBindingType::TEXT, [19; 32])
            .unwrap()
    ));
    let binding = SessionVarId::from_extract(carrier.binding().var_id);
    let lease = source_action(&mut resident, |resident, _| {
        resident.mount_private_host_input(
            crate::session::HostInputVisibility::Visible,
            &execution,
            &carrier,
            HostPayload::Text("retained cleanup"),
        )
    })
    .unwrap();
    assert!(lease.write().is_some());
    assert!(resident.state.bindings().get(binding).is_some());
    assert_eq!(execution.pending_host_count(), 1);
    let next = resident
        .state
        .prepare_execution_admission_epoch_advance()
        .unwrap();
    resident
        .state
        .invalidate_execution_admissions_after_owner_transfer(next);
    assert!(
        resident
            .host_binding_prototype(HostBindingType::TEXT, [19; 32])
            .is_none(),
        "a previous owner’s cache entry cannot be selected after an epoch change"
    );
    assert!(!prototype.receipt.belongs_to(&resident.state));
    let stamp = lease.owner_stamp().clone();
    let mut entered = false;
    assert!(matches!(
        resident.with_cleanup_owner(execution.session(), &stamp, |_| {
            entered = true;
        }),
        Err(ResidentError::CleanupOwnerMismatch)
    ));
    assert!(
        !entered,
        "a stale stored epoch refuses before the cleanup closure"
    );
    assert!(lease.write().is_some());
    assert_eq!(execution.pending_host_count(), 1);
    assert!(resident.state.bindings().get(binding).is_some());
    drop(lease);
    resident.settle_dropped_custody();
    assert_eq!(resident.outstanding_custody(), 1);
    assert_eq!(execution.pending_host_count(), 1);
    assert!(resident.state.bindings().get(binding).is_some());
    let retired = resident.retire_scope(private);
    assert_eq!(retired.bindings_retired, 1);
    resident.settle_dropped_custody();
    assert_eq!(resident.outstanding_custody(), 0);
    assert_eq!(execution.pending_host_count(), 0);
    assert!(resident.state.bindings().get(binding).is_none());
    assert_eq!(resident.retire_scope(private), ScopeRetirement::default());
}

#[test]
fn crossed_world_declarations_refuse_foreign_checked_prefixes_then_both_publish() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1801), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let a = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: a.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let checked_a = check_fixture_cell(
        &mut resident,
        &recipe,
        "sameSourceName = (41 :: Int)",
        a.clone(),
        1,
    );
    let b = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: b.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let checked_b = check_fixture_cell(
        &mut resident,
        &recipe,
        "sameSourceName = (42 :: Int)",
        b.clone(),
        1,
    );
    let item_a = checked_a.checked.checked_item(0).unwrap();
    let item_b = checked_b.checked.checked_item(0).unwrap();
    let owner_a = item_a
        .planned_declaration()
        .unwrap()
        .product()
        .owner()
        .clone();
    let owner_b = item_b
        .planned_declaration()
        .unwrap()
        .product()
        .owner()
        .clone();
    assert_ne!(
        owner_a.module, owner_b.module,
        "independent World cells reserve distinct Lib module identities even for the same visible binder"
    );
    let public_before = resident
        .public_visibility_snapshot_in(resident.public_scope())
        .unwrap();
    let a_before = resident
        .public_visibility_snapshot_in(a.private_scope())
        .unwrap();
    let b_before = resident
        .public_visibility_snapshot_in(b.private_scope())
        .unwrap();
    let prefix_a = checked_a.prefix.snapshot();
    let prefix_b = checked_b.prefix.snapshot();
    let high_water = resident.declaration_generation_high_water().unwrap();
    let requests = tidepool_extract_cmd::extract_spawn_count();
    for (scope, prefix, foreign) in [
        (a.private_scope(), checked_a.prefix.clone(), item_b),
        (b.private_scope(), checked_b.prefix.clone(), item_a),
    ] {
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: scope,
                ..resident.public_context()
            })
            .unwrap();
        let refused = source_action(&mut resident, |resident, _| {
            resident.admit_checked_item(prefix, foreign)
        });
        assert!(matches!(refused, Err(SessionError::StaleStagedDeclaration)));
        assert!(Arc::ptr_eq(&prefix_a, &checked_a.prefix.snapshot()));
        assert!(Arc::ptr_eq(&prefix_b, &checked_b.prefix.snapshot()));
        assert_eq!(
            resident.public_visibility_snapshot_in(resident.public_scope()),
            Some(public_before.clone())
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(a.private_scope()),
            Some(a_before.clone())
        );
        assert_eq!(
            resident.public_visibility_snapshot_in(b.private_scope()),
            Some(b_before.clone())
        );
        assert_eq!(
            resident.declaration_generation_high_water().unwrap(),
            high_water
        );
        assert_eq!(tidepool_extract_cmd::extract_spawn_count(), requests);
    }
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: a.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    assert_eq!(checked_a.adopt_declaration(&mut resident), owner_a.module);
    publish_checked_fixture(&mut resident, &a, 0);
    original_value_probe(&mut resident, &recipe, "sameSourceName", 41);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: b.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    assert_eq!(checked_b.adopt_declaration(&mut resident), owner_b.module);
    publish_checked_fixture(&mut resident, &b, 0);
    original_value_probe(&mut resident, &recipe, "sameSourceName", 42);
}

#[test]
fn checked_declaration_cancellation_after_reservation_preserves_prefix() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1799), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let admission = plan_fixture_cell(
        &mut resident,
        &recipe,
        "declaredNumber = (42 :: Int)",
        execution.clone(),
    );
    let cancellation = crate::CompilerTransactionCancellation::new();
    let original = resident.public_source.original_source().clone();
    let outcome = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            cancellation.clone(),
            None,
            |_| {},
            |owner, settlement| turn::prepare_cell_program_admitted(owner, admission, settlement),
        )
        .unwrap();
    assert_eq!(*outcome.close(), crate::CompilerTransactionClose::Clean);
    let (checked, program) = turn::finish_cell_program_admitted(outcome).unwrap();
    let prefix = resident.begin_cell_program(program).unwrap().unwrap();
    let item = checked.checked_item(0).unwrap();
    assert_eq!(
        item.kind(),
        tidepool_toolchain::checked_cell::CheckedItemKind::Declaration
    );
    let reservation = source_action(&mut resident, |resident, _| {
        resident.admit_checked_item(prefix.clone(), item)
    })
    .unwrap();
    let before = prefix.snapshot();
    let public_before = resident
        .public_visibility_snapshot_in(execution.public_scope())
        .unwrap();
    let private_before = resident
        .public_visibility_snapshot_in(execution.private_scope())
        .unwrap();
    let requests = tidepool_extract_cmd::extract_spawn_count();
    cancellation.cancel();
    let failure = source_action(&mut resident, |resident, _| {
        resident.adopt_checked_declaration(reservation)
    })
    .unwrap_err();
    assert!(matches!(failure,
        SessionError::Compile(tidepool_toolchain::CompileError::Io(error))
        if error.kind() == std::io::ErrorKind::Interrupted
    ));
    assert!(Arc::ptr_eq(&before, &prefix.snapshot()));
    assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.public_scope()),
        Some(public_before)
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.private_scope()),
        Some(private_before)
    );
    assert_eq!(requests, tidepool_extract_cmd::extract_spawn_count());
    let retired = resident.retire_scope(execution.private_scope());
    assert_eq!(retired.scopes_retired, 1);
    assert_eq!(retired.bindings_retired, 0);
    assert_eq!(retired.roots_released, 0);
    assert_eq!(
        resident.retire_scope(execution.private_scope()),
        ScopeRetirement::default()
    );
    resident.set_run_context(resident.public_context()).unwrap();
    publish_fixture_declaration(&mut resident, &recipe, "declaredNumber = (42 :: Int)", 0);
    original_value_probe(&mut resident, &recipe, "declaredNumber", 42);
}

#[test]
fn active_world_item_freeze_refusal_preserves_completion_and_publication() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1720), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let borrowed = resident.state.lib().tips[&resident.public_context().lexical_scope]
        .inspection_world
        .live()
        .unwrap()
        .clone();
    let execution = begin_fixture_execution(&mut resident);
    assert!(
        Arc::ptr_eq(
            &borrowed.world,
            &resident.state.lib().tips[&execution.private_scope()]
                .inspection_world
                .live()
                .unwrap()
                .world
        ),
        "private borrowing preserves the published compiler World"
    );
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let observation = tidepool_toolchain::timing::HostWorkObservation::new();
    let admitted = observation.scope(|| {
        resident
            .capture_inspection_world_in(
                execution.private_scope(),
                &borrowed.base.source,
                &execution.original_source().unwrap(),
            )
            .unwrap()
    });
    assert!(!admitted.needs_source_capture());
    drop(admitted);
    assert!(
        observation
            .snapshot()
            .get(tidepool_toolchain::timing::HostWorkCounter::WorldBorrowHit)
            > 0,
        "private inspection borrows the actual published World"
    );
    let (bound, compiled, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        "pendingPrivate <- pure (41 :: Int)",
        execution.clone(),
    );
    let public_before = resident
        .public_visibility_snapshot_in(execution.public_scope())
        .unwrap();
    let private_before = resident
        .public_visibility_snapshot_in(execution.private_scope())
        .unwrap();
    let private_world = resident.state.lib().tips[&execution.private_scope()]
        .inspection_world
        .live()
        .unwrap()
        .world
        .clone();
    let error = match resident.freeze_private_execution(&execution) {
        Ok(_) => panic!("an admitted active program refuses freeze before sealing"),
        Err(error) => error,
    };
    assert!(
        matches!(error, SessionError::WorldCellPublicationIncomplete),
        "{error:?}"
    );
    assert!(execution.frozen_intent().is_none());
    assert!(Arc::ptr_eq(
        &private_world,
        &resident.state.lib().tips[&execution.private_scope()]
            .inspection_world
            .live()
            .unwrap()
            .world
    ));
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.public_scope()),
        Some(public_before)
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.private_scope()),
        Some(private_before)
    );
    let outcome = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), &bound)
    })
    .expect("the same admitted item remains usable after refused freeze");
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    publish_checked_fixture(&mut resident, &execution, 1);
    original_value_probe(&mut resident, &recipe, "pendingPrivate + 1", 42);
}

#[test]
fn frozen_private_execution_refuses_a_later_checked_start() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1719), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let fixture = check_fixture_cell(
        &mut resident,
        &recipe,
        "frozenPrivate <- pure (41 :: Int)",
        execution.clone(),
        0,
    );
    let private_before = resident
        .public_visibility_snapshot_in(execution.private_scope())
        .unwrap();
    resident
        .freeze_private_execution(&execution)
        .expect("an unstarted private execution freezes as unchanged");
    let item = fixture.checked.checked_item(0).unwrap();
    let error = source_action(&mut resident, |resident, _| {
        resident.admit_checked_item(fixture.prefix.clone(), item)
    })
    .expect_err("a frozen execution refuses the first real item entry");
    assert!(
        matches!(error, SessionError::StaleStagedDeclaration),
        "{error:?}"
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.private_scope()),
        Some(private_before)
    );
}

#[test]
fn checked_binding_survives_export_and_executes_in_later_cell() {
    use tidepool_codegen::prepared_program::GroupInstanceId;
    use tidepool_toolchain::certified_products::PendingImportOwner;

    fn selected_home(
        resident: &TestSession,
        scope: ScopeId,
        binder: &tidepool_repr::execution_schema::SymbolIdentity,
    ) -> (ScopedNativeExport, GroupInstanceId) {
        let selection = resident
            .state
            .bindings()
            .native_domain_selection_in(scope)
            .unwrap();
        let home = selection
            .selected()
            .find_map(|lease| match lease {
                NativeInstanceLease::Home(home) if &home.binder().binder == binder => Some(home),
                _ => None,
            })
            .expect("the actual checked HOME export is selected physically");
        (direct_home_slot(&selection, home), home.instance())
    }

    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1721), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let (bound, compiled, reservation) = compile_checked_binding(
        &mut resident,
        &recipe,
        "held <- pure (999999 :: Int)",
        execution.clone(),
    );
    let [binder] = bound.as_slice() else {
        panic!("held must retain one original checked binder");
    };
    let interface = compiled
        .certification
        .as_ref()
        .unwrap()
        .checked_execution()
        .unwrap()
        .value_interface_certificate()
        .unwrap();
    assert_eq!(
        interface.owner(),
        tidepool_repr::SessionModule::val(reservation.value_generation().unwrap())
    );
    let outcome = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
    })
    .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    publish_checked_fixture(&mut resident, &execution, 1);
    resident.set_run_context(resident.public_context()).unwrap();
    let private_scope = execution.private_scope();
    drop(compiled);
    drop(reservation);
    drop(execution);
    resident.retire_scope(private_scope);
    assert!(Arc::ptr_eq(
        resident
            .state
            .retained_checked_value_artifact(interface.owner())
            .unwrap(),
        &interface
    ));
    let original = resident
        .current_binding_in(resident.public_scope(), "held")
        .unwrap();
    assert_eq!(original.0, SessionVarId::from_extract(binder.var_id));
    let custody = resident
        .retain_visible_binding_custody("held")
        .unwrap()
        .unwrap();
    let handles_before_export = resident.value_handle_count();
    let parcel = resident.export_custody(custody).unwrap();
    assert_eq!(resident.value_handle_count(), handles_before_export - 1);

    original_value_probe(&mut resident, &recipe, "held + 1", 1_000_000);
    assert_eq!(
        resident
            .current_binding_in(resident.public_scope(), "held")
            .as_ref(),
        Some(&original)
    );
    assert!(Arc::ptr_eq(
        resident
            .state
            .retained_checked_value_artifact(interface.owner())
            .unwrap(),
        &interface
    ));
    drop(parcel);
    let held_identity = resident
        .state
        .bindings()
        .get(original.0)
        .unwrap()
        .value
        .identity
        .clone();
    let held_generation = interface.owner().gen.0;
    let f_owner = publish_fixture_declaration(
        &mut resident,
        &recipe,
        include_str!("fixtures/world-native-captured-home.hs"),
        0,
    );
    let a = begin_fixture_execution(&mut resident);
    let (_, a_compiled) = run_checked_binding(
        &mut resident,
        &recipe,
        a.clone(),
        "fa <- pure capturedHome",
        None,
    );
    let a_certification = a_compiled.certification.as_ref().unwrap();
    let f_binder = a_certification
        .original_output()
        .unwrap()
        .pending_imports()
        .iter()
        .find_map(|owner| match owner {
            PendingImportOwner::Source { owner, binder, .. } if owner.module == f_owner => {
                Some(binder.clone())
            }
            _ => None,
        })
        .expect("taking the function selects its actual non-inline HOME body");
    let a_target = a_certification.linked_target().unwrap();
    assert!(
        a_target.acquired().any(|code| {
            let tidepool_repr::native_code::NativeCodeBody::Home(body) = code.code().body() else {
                return false;
            };
            body.owner().module == f_owner
                && code.imports().any(|import| matches!(import,
                    tidepool_toolchain::linked_native::AcquiredNativeImport::Retained { requirement, .. }
                    if requirement.identity() == &held_identity
                        && requirement.generation() == held_generation))
        }),
        "the original HOME body really captures the old exact value generation"
    );
    let (f_key, f_instance) = selected_home(&resident, a.private_scope(), &f_binder);
    drop(a_compiled);
    resident.set_run_context(resident.public_context()).unwrap();

    let shadow = begin_fixture_execution(&mut resident);
    let (shadow_binder, shadow_compiled) = run_checked_binding(
        &mut resident,
        &recipe,
        shadow.clone(),
        "held <- pure (41 :: Int)",
        Some(serde_json::json!(41)),
    );
    assert_ne!(
        SessionVarId::from_extract(shadow_binder.var_id),
        original.0,
        "same-spelling shadowing burns a fresh checked value identity"
    );
    drop(shadow_compiled);
    publish_checked_fixture(&mut resident, &shadow, 1);
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(shadow.private_scope());
    let g_owner = publish_fixture_declaration(
        &mut resident,
        &recipe,
        "freshHome :: Int -> Int\nfreshHome n = held + n",
        0,
    );
    assert_ne!(
        f_owner, g_owner,
        "later authored meaning has its own reserved Lib owner"
    );

    let b = begin_fixture_execution(&mut resident);
    let before_b = resident
        .state
        .bindings()
        .native_domain_selection_in(b.private_scope())
        .unwrap();
    assert!(
        before_b
            .anchor(f_key.domain, f_key.binding)
            .unwrap()
            .is_none(),
        "B has no selected f anchor: the next install must use weak occupancy"
    );
    let (fb, b_compiled) = run_checked_binding(
        &mut resident,
        &recipe,
        b.clone(),
        "fb <- pure capturedHome",
        None,
    );
    assert!(b_compiled.certification.as_ref().unwrap().original_output().unwrap().pending_imports().iter().any(|owner|
        matches!(owner, PendingImportOwner::Source { binder, .. } if binder == &f_binder)),
        "B demands the same actual Source body rather than A's private fa value");
    assert_eq!(
        selected_home(&resident, b.private_scope(), &f_binder),
        (f_key, f_instance),
        "same-domain first demand reuses the exact issuer, domain, export and physical group"
    );
    let fb_identity = resident
        .state
        .bindings()
        .get(SessionVarId::from_extract(fb.var_id))
        .unwrap()
        .value
        .identity
        .clone();
    drop(b_compiled);
    let a_scope = a.private_scope();
    drop(a);
    resident.retire_scope(a_scope);
    resident
        .state
        .prepared_mut()
        .unwrap()
        .quiesce_and_collect_now()
        .unwrap();
    assert_eq!(
        selected_home(&resident, b.private_scope(), &f_binder),
        (f_key, f_instance),
        "B's actual custody outlives the original private installer"
    );

    let (_, after) = run_checked_binding(
        &mut resident,
        &recipe,
        b.clone(),
        "captureHistory <- pure (fb 1, freshHome 1, held + 1)",
        Some(serde_json::json!([1_000_000, 42, 42])),
    );
    let later_target = after
        .certification
        .as_ref()
        .unwrap()
        .linked_target()
        .unwrap();
    assert!(
        later_target.imports().iter().any(|import| matches!(import,
        tidepool_toolchain::linked_native::LinkedNativeTargetImport::RetainedCapture(requirement)
            if requirement.requirement().identity() == &fb_identity)),
        "later Val use crosses the exact retained callable boundary"
    );
    assert!(
        !later_target
            .acquired()
            .any(|code| matches!(code.code().body(),
            tidepool_repr::native_code::NativeCodeBody::Home(body)
                if body.owner().module == fb_identity.module)),
        "a later cell must not reinterpret the generated Val body as Source"
    );
    drop(after);
    publish_checked_fixture(&mut resident, &b, 2);
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(b.private_scope());
    original_value_probe(&mut resident, &recipe, "fb 1", 1_000_000);
    original_value_probe(&mut resident, &recipe, "held + 1", 42);
    assert!(Arc::ptr_eq(resident.state.retained_checked_value_artifact(interface.owner()).unwrap(), &interface),
        "the old exact value artifact survives lawful source shadowing and original scope retirement");
    drop(interface);
    drop(resident);
}

fn run_preview(
    resident: &mut TestSession,
    preview: CompiledActivationPreview,
) -> Result<ResidentOutcome, ResidentError> {
    source_action_with_original(
        resident,
        preview.admission().original_source(),
        |resident, _| resident.run_activation_preview(preview),
    )
}

fn compile_activation_preview(
    admission: Arc<RuntimeActivationPreviewAdmission>,
    template: &str,
    budget: u64,
    includes: &[std::path::PathBuf],
) -> Result<turn::ActivationPreviewCompilation, turn::ActivationRendererFailure> {
    use crate::CompileError;
    let renderer = match admission
        .acquire_renderer(template, budget)
        .expect("admitted renderer slot")
    {
        RendererAccess::Ready(renderer) => renderer,
        RendererAccess::Produce(mut producer) => {
            let outcome = admission
                .original_source()
                .with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |source_owner, settlement| {
                        producer.begin_native().map_err(CompileError::from)?;
                        turn::compile_activation_renderer(
                            source_owner,
                            &admission,
                            template,
                            budget,
                            includes,
                            settlement,
                        )
                    },
                );
            let outcome = outcome.map_err(|error| {
                turn::ActivationRendererFailure::from(super::PreparedRuntimeError::from(error))
            })?;
            producer.settle_native(outcome).map_err(|failure| {
                match Arc::try_unwrap(failure).unwrap_or_else(|failure| {
                    panic!("semantic fixture cannot recover terminal renderer failure: {failure}")
                }) {
                    RendererProductionFailure::Compile(error) => error,
                    failure => panic!(
                        "semantic fixture cannot recover terminal renderer failure: {failure}"
                    ),
                }
            })?
        }
        RendererAccess::Wait(_) => {
            panic!("synchronous semantic fixture has no concurrent producer")
        }
        RendererAccess::Terminal(_) => {
            panic!("semantic fixture has no unconfirmed native close")
        }
    };
    turn::bind_activation_renderer(admission, &renderer).map_err(Into::into)
}

#[test]
fn owned_callable_result_authenticates_joint_capture_and_survives_source_retirement() {
    let fixture = InputFixture::compile_with_imports(
        include_str!("fixtures/owned-result-callable.hs"),
        false,
        SessionId(1750),
        &["qualified Tidepool.Agent.Reply.Internal"],
    );
    let mut protocol_original = fixture.protocol_original_from("Tidepool.Agent.Reply.Internal");
    protocol_original.response_result = Some(issued_fixture_constructors(
        &fixture.producer,
        "Tidepool.Agent.Reply.Internal",
        "ResponseResult",
    ));
    let mut source = InputFixture::fresh_with_selected_receiver(
        SessionLib::open(fixture.session, fixture.root.path())
            .unwrap()
            .with_validation_include(fixture.recipe.include.clone()),
        &fixture.recipe,
        include_str!("fixtures/owned-result-receiver.hs"),
        5,
        Some(protocol_original.clone()),
    );
    let reservation = fixture.start(&mut source);
    let (submission, activation) = fixture.deliver(&mut source, reservation, 41);
    let site = parked_site(&mut source, &submission);
    let expected = Arc::new(
        source
            .request_submission_layout(site, &submission)
            .unwrap()
            .response()
            .clone(),
    );
    assert!(matches!(
        source.original_result_type_witness(site, &submission),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    assert!(matches!(
        source.original_result_type_witness(site ^ 1, &submission),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    let reply = source
        .retain_visible_binding_custody("activationFunctionReply")
        .unwrap()
        .unwrap();
    let activation_frame = source
        .parked
        .iter()
        .find(|entry| entry.name == activation.cont_id())
        .unwrap()
        .id;
    let engine = source.state.prepared_mut().unwrap();
    let source_support = assert_isolated_apply_support(engine);
    let reply_handle = engine.prepared_handle_of(reply.handle.unwrap()).unwrap();
    let reply_owner = engine.owner_of_handle(reply_handle).unwrap();
    assert_ne!(reply_owner, source_support);
    assert_eq!(engine.hosting_program(reply_handle), Some(source_support));
    let parked_before = engine.parked(activation_frame).unwrap();
    assert_eq!(parked_before.1.runner, source_support);
    assert_ne!(parked_before.1.reply.owner(), source_support);
    assert_ne!(
        parked_before
            .1
            .reply
            .site_owner()
            .unwrap_or(parked_before.1.reply.owner()),
        source_support
    );
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    assert_eq!(assert_isolated_apply_support(engine), source_support);
    assert_eq!(engine.parked(activation_frame), Some(parked_before));
    assert_eq!(engine.owner_of_handle(reply_handle), Some(reply_owner));
    assert_eq!(engine.hosting_program(reply_handle), Some(source_support));
    assert!(source.parked_holes().contains(&submission.cont_id()));
    assert!(source.parked_holes().contains(&activation.cont_id()));
    let publication = suspended(
        source_action(&mut source, |source, _| {
            source.resume_handle(activation, reply)
        })
        .unwrap(),
    );
    let baseline = source.outstanding_custody();
    let native_roots = source.value_handle_count();
    assert!(matches!(
        source.capture_result_publication(&publication, site ^ 1, RealmId::ROOT),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    assert!(matches!(
        source.capture_result_publication(&publication, site, RealmId::fresh()),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    let row = source
        .parked
        .iter()
        .position(|entry| entry.name == publication.cont_id())
        .unwrap();
    let genuine = source.parked[row].provenance.clone();
    let mut withdrawn = (*genuine).clone();
    assert!(withdrawn.authenticated_inputs.remove(&site).is_some());
    assert!(withdrawn.sites.contains_key(&site));
    source.parked[row].provenance = Arc::new(withdrawn.clone());
    assert!(matches!(
        source.capture_result_publication(&publication, site, RealmId::ROOT),
        Err(ResidentError::UnauthenticatedActivationInputWitness { .. })
    ));
    // An output participating in this site cannot borrow missing proof from
    // another output, even when both retain the same exact TYPE acquisition.
    for metadata_only in [false, true] {
        for reverse in [false, true] {
            let (mut composed, incoming) = if reverse {
                ((*genuine).clone(), &withdrawn)
            } else {
                (withdrawn.clone(), genuine.as_ref())
            };
            let merge = |target: &mut ProgramProvenance, incoming: &ProgramProvenance| {
                if metadata_only {
                    target.merge_metadata(incoming)
                } else {
                    target.merge(incoming)
                }
            };
            merge(&mut composed, incoming).unwrap();
            merge(&mut composed, &genuine).unwrap();
            let held = &composed.authenticated_inputs[&site];
            assert!(held
                .types
                .same_authenticated_types(&genuine.authenticated_inputs[&site].types));
            assert_eq!(
                held.execution.contexts().count(),
                genuine.authenticated_inputs[&site]
                    .execution
                    .contexts()
                    .count()
            );
            source.parked[row].provenance = Arc::new(composed);
            assert!(matches!(
                source.capture_result_publication(&publication, site, RealmId::ROOT),
                Err(ResidentError::UnauthenticatedActivationInputWitness { site: refused })
                    if refused == site
            ), "composition cannot repair a participant's withdrawn proof (metadata_only={metadata_only}, reverse={reverse})");

            let mut neutral = ProgramProvenance::default();
            merge(&mut neutral, &genuine).unwrap();
            merge(&mut neutral, &ProgramProvenance::default()).unwrap();
            source.parked[row].provenance = Arc::new(neutral);
            source
                .authenticated_parked_site(publication.cont_id(), Some(site))
                .expect("an absent participant contributes no missing proof");
        }
    }
    let mut missing = (*genuine).clone();
    missing.sites.remove(&site);
    source.parked[row].provenance = Arc::new(missing);
    assert!(matches!(
        source.capture_result_publication(&publication, site, RealmId::ROOT),
        Err(ResidentError::InvalidActivationInput { .. })
    ));
    source.parked[row].provenance = genuine;
    assert_eq!(
        source.outstanding_custody(),
        baseline,
        "refusals allocate no result root"
    );
    assert_eq!(source.value_handle_count(), native_roots);
    let captured = source
        .capture_result_publication(&publication, site, RealmId::ROOT)
        .unwrap();
    assert_eq!(&expected, captured.type_witness());
    assert_eq!(source.outstanding_custody(), baseline + 1);
    assert_eq!(source.value_handle_count(), native_roots + 1);
    let source_lease = source.acquire_session_residency();
    assert!(captured.belongs_to_residency(&source_lease));
    let parcel = source.export_result_shared(&captured).unwrap();
    assert!(matches!(
        source_action(&mut source, |source, _| { source.resume(publication, ()) }).unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    assert!(matches!(
        settle_request_submission(&mut source, submission),
        ResidentOutcome::Completed { .. }
    ));
    drop(source_lease);
    let engine = source.state.prepared_mut().unwrap();
    let captured_raw = captured.custody().handle.unwrap();
    let captured_handle = engine.prepared_handle_of(captured_raw).unwrap();
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    assert_eq!(assert_isolated_apply_support(engine), source_support);
    assert_no_turn_scaffolds(engine);
    assert_eq!(
        engine.prepared_handle_of(captured_raw),
        Some(captured_handle)
    );
    let before_release = source.value_handle_count();
    drop(captured);
    source.settle_dropped_custody();
    assert_eq!(
        source.value_handle_count(),
        before_release - 1,
        "the capture root is physical: dropping custody releases its native root"
    );
    assert_eq!(
        source.outstanding_custody(),
        0,
        "source result root releases before machine retirement"
    );
    drop(source);
    let destination_root = tempfile::tempdir().unwrap();
    let mut destination = InputFixture::fresh_with_selected_receiver(
        SessionLib::open(SessionId(1751), destination_root.path())
            .unwrap()
            .with_validation_include(fixture.recipe.include.clone()),
        &fixture.recipe,
        include_str!("fixtures/owned-result-receiver.hs"),
        5,
        Some(protocol_original),
    );
    let imported = destination.import_result(parcel).unwrap();
    let destination_lease = destination.acquire_session_residency();
    assert!(imported.belongs_to_residency(&destination_lease));
    let mut foreign = RuntimeTestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
    assert!(!imported.belongs_to_residency(&foreign.acquire_session_residency()));
    assert_eq!(&expected, imported.type_witness());
    let probe = destination
        .retain_visible_binding_custody("ownedResultProbe")
        .unwrap()
        .unwrap();
    let entry = destination
        .retain_visible_binding_custody("ownedEntryProbe")
        .unwrap()
        .unwrap();
    let engine = destination.state.require_prepared().unwrap();
    let destination_support = assert_isolated_apply_support(engine);
    let imported_raw = imported.custody().handle.unwrap();
    let imported_handle = engine.prepared_handle_of(imported_raw).unwrap();
    let roots = [&probe, &entry]
        .into_iter()
        .map(|root| {
            let handle = engine.prepared_handle_of(root.handle.unwrap()).unwrap();
            let owner = engine.owner_of_handle(handle).unwrap();
            assert_ne!(owner, destination_support);
            assert_eq!(engine.hosting_program(handle), Some(destination_support));
            (handle, owner)
        })
        .collect::<Vec<_>>();
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    assert_eq!(assert_isolated_apply_support(engine), destination_support);
    assert_no_turn_scaffolds(engine);
    assert_eq!(
        engine.prepared_handle_of(imported_raw),
        Some(imported_handle)
    );
    for (handle, owner) in roots {
        assert_eq!(engine.owner_of_handle(handle), Some(owner));
        assert_eq!(engine.hosting_program(handle), Some(destination_support));
    }
    let ResidentOutcome::Completed { result, .. } =
        source_action(&mut destination, |destination, _| {
            destination.run_rooted_application(
                "forceRetiredCallableResult",
                &probe,
                imported.custody(),
                RealmId::ROOT,
                None,
            )
        })
        .unwrap()
    else {
        panic!("native callable result probe must complete")
    };
    assert_eq!(result.to_json(), serde_json::json!(42));
    let ResidentOutcome::Completed { result, .. } =
        source_action(&mut destination, |destination, _| {
            destination.run_rooted_entry_borrowed(
                "applyEntryAfterRetirement",
                &entry,
                41,
                RealmId::ROOT,
                None,
            )
        })
        .unwrap()
    else {
        panic!("native entry probe must complete after collection")
    };
    assert_eq!(result.to_json(), serde_json::json!(42));
    drop(entry);
    drop(probe);
    drop(imported);
    drop(destination_lease);
    destination.settle_dropped_custody();
    assert_eq!(destination.outstanding_custody(), 0);
}

#[test]
fn request_input_layout_captures_original_nominal_input_and_optional_progress() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-request-layout.hs"),
        true,
        SessionId(1760),
    );
    let mut resident = fixture.fresh();
    let mut reservation = fixture.start(&mut resident);
    for (index, progress) in [false, true].into_iter().enumerate() {
        let (submission, activation) =
            fixture.deliver(&mut resident, reservation, 51 + index as i64);
        let site = parked_site(&mut resident, &activation);
        let provenance = resident.parked_program_provenance(&activation).unwrap();
        let metadata = provenance.site(site).unwrap();
        let layout = metadata.request_input_layout().unwrap();
        assert_eq!(layout.signatures().reply().presentation(), "()");
        assert!(
            layout
                .input()
                .signature()
                .names()
                .iter()
                .any(|name| name.module() == "ActivationInputOriginal"
                    && name.occurrence() == "Input")
        );
        assert_eq!(layout.progress().is_some(), progress);
        if progress {
            let witness = layout.progress().unwrap();
            assert!(witness
                .signature()
                .names()
                .iter()
                .any(|name| name.module() == "ActivationInputOriginal"
                    && name.occurrence() == "Input"));
            assert!(witness
                .signature()
                .names()
                .iter()
                .any(|name| name.occurrence() == "Maybe"));
            assert_ne!(witness, layout.input());
        }
        assert!(layout
            .response()
            .signature()
            .names()
            .iter()
            .any(|name| name.module() == "Tidepool.Agent.Reply.Internal"
                && name.occurrence() == "ResponseResult"));
        let submitted = resident
            .request_submission_layout(site, &submission)
            .unwrap();
        assert_eq!(submitted.input(), layout.input());
        assert_eq!(submitted.signatures(), layout.signatures());
        assert_eq!(submitted.response(), layout.response());
        assert!(matches!(
            resident.request_submission_layout(site ^ 1, &submission),
            Err(ResidentError::InvalidActivationInput { site: rejected, .. }) if rejected == site ^ 1
        ));

        let row = resident
            .parked
            .iter()
            .position(|entry| entry.name == activation.cont_id())
            .unwrap();
        let genuine = resident.parked[row].provenance.clone();
        let mut incomplete = (*genuine).clone();
        incomplete
            .sites
            .get_mut(&site)
            .unwrap()
            .input_type_witnesses[layout.response_index()] = None;
        resident.parked[row].provenance = Arc::new(incomplete);
        let baseline = resident.outstanding_custody();
        assert!(
            matches!(resident.capture_activation_input(&activation, RealmId::ROOT, site),
            Err(ResidentError::MissingActivationInputWitness { site: rejected }) if rejected == site)
        );
        assert_eq!(
            resident.outstanding_custody(),
            baseline,
            "incomplete final response evidence cannot capture a value"
        );
        let mut crossed = (*genuine).clone();
        let metadata = crossed.sites.get_mut(&site).unwrap();
        assert_ne!(layout.input(), layout.response());
        metadata.input_type_witnesses[layout.response_index()] = Some(layout.input().clone());
        metadata
            .request_input_layout()
            .expect("well-formed but different metadata");
        resident.parked[row].provenance = Arc::new(crossed);
        assert!(
            matches!(resident.capture_activation_input(&activation, RealmId::ROOT, site),
            Err(ResidentError::UnauthenticatedActivationInputWitness { site: rejected }) if rejected == site),
            "an unrelated complete response witness cannot borrow the original request proof"
        );
        assert_eq!(resident.outstanding_custody(), baseline);
        resident.parked[row].provenance = genuine;

        let input = resident
            .capture_activation_input(&activation, RealmId::ROOT, site)
            .unwrap();
        let evidence = input.type_evidence();
        assert_eq!(
            evidence.request_types().signatures().as_ref(),
            layout.signatures()
        );
        for recipe in [RequestHelperRecipe::None, RequestHelperRecipe::ActorReply] {
            let context = evidence.annotations(recipe).compile_context(None).unwrap();
            let actual = context.request_annotations().unwrap();
            assert_eq!(actual.helper_recipe(), recipe);
            assert!(Arc::ptr_eq(actual.request(), evidence.request_types()));
        }
        assert_eq!(input.input_type_witness.as_ref(), layout.input());
        assert_eq!(input.progress_type_witness.is_some(), progress);
        if let Some(witness) = &input.progress_type_witness {
            assert_eq!(witness.as_ref(), layout.progress().unwrap());
        }
        assert_eq!(
            input.input_type(),
            layout.input().signature().presentation()
        );
        drop(input.custody);
        resident.settle_dropped_custody();
        assert!(matches!(
            fixture.resume_activation(&mut resident, activation),
            ResidentOutcome::Completed { .. }
        ));
        let retired_submission = submission.clone();
        let outcome = settle_request_submission(&mut resident, submission);
        assert!(matches!(
            resident.request_submission_layout(site, &retired_submission),
            Err(ResidentError::InvalidActivationInput { site: rejected, .. }) if rejected == site
        ));
        if index == 0 {
            reservation = suspended(outcome);
        } else {
            assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
            break;
        }
    }
}

/// Cross two real targets after runtime-owned World capture and checked admission.
pub(in crate::session) fn run_checked_native_source_selection() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let root = tempfile::tempdir().unwrap();
    // Keep both imported bodies as actual native demands under optimization.
    let original = format!(
        "{}\n{{-# NOINLINE homeValue #-}}\n{{-# NOINLINE homeNumber #-}}\n",
        include_str!("fixtures/checked-home-value.hs"),
    );
    std::fs::write(root.path().join("CheckedHomeValue.hs"), original).unwrap();
    let mut include = effects.include_paths().to_vec();
    include.insert(0, root.path().to_owned());
    let recipe = InputRecipe::capture(
        insert_preamble_imports(effects.preamble(), "qualified CheckedHomeValue"),
        effects.row().to_owned(),
        include,
    );
    let library = SessionLib::open(SessionId(1753), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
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
        "let nativeFirst = CheckedHomeValue.homeNumber CheckedHomeValue.homeValue\nlet nativeSecond = CheckedHomeValue.homeNumber CheckedHomeValue.homeValue",
        execution,
        0,
    );
    assert_eq!(cell.checked.items.len(), 2);
    let mut previous_target: Option<CompiledTurn> = None;
    let mut crossed_targets = 0;
    for index in 0..2 {
        let (bound, compiled, _) = cell.compile_binding(&mut resident, index);
        let [binder] = bound.as_slice() else {
            panic!("each source-control target binds one number");
        };
        if let Some(previous) = previous_target.take() {
            source_action(&mut resident, |resident, _| {
                resident.assert_checked_native_source_selection(&compiled.code(), &previous.code());
            });
            crossed_targets += 1;
        }
        assert!(
            compiled
                .certification
                .as_ref()
                .unwrap()
                .linked_target()
                .unwrap()
                .acquired()
                .any(|code| matches!(code.code().body(),
                    tidepool_repr::native_code::NativeCodeBody::Home(body)
                        if body.owner().module == "CheckedHomeValue")),
            "the real target must select the non-inlined HOME body"
        );
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
        })
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        assert_eq!(
            cell.prefix.snapshot().compiler_prefix().next_item(),
            index + 1
        );
        previous_target = Some(compiled);
    }
    assert_eq!(crossed_targets, 1);
    for name in ["nativeFirst", "nativeSecond"] {
        let custody = resident
            .retain_visible_binding_custody(name)
            .unwrap()
            .unwrap();
        assert_eq!(
            resident.render_retained_preview(&custody, 64),
            Some("41".to_owned())
        );
    }
}

#[test]
fn prior_source_home_contracts_execute_first_demands_and_published_originals() {
    use tidepool_toolchain::certified_products::PendingImportOwner;
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("PriorSourceBodies.hs"),
        include_str!("fixtures/prior-source-bodies.hs"),
    )
    .unwrap();
    let mut include = effects.include_paths().to_vec();
    include.insert(0, root.path().to_owned());
    let recipe = InputRecipe::capture(
        insert_preamble_imports(effects.preamble(), "qualified PriorSourceBodies"),
        effects.row().to_owned(),
        include,
    );
    let library = SessionLib::open(SessionId(1754), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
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
        include_str!("fixtures/prior-source-first-demands.hs"),
        execution.clone(),
        2,
    );
    assert_eq!(cell.checked.items.len(), 5);
    let mut source_uses = 0;
    for index in 0..cell.checked.items.len() {
        let item = cell.checked.checked_item(index).unwrap();
        if item.planned_declaration().is_some() {
            source_action(&mut resident, |resident, _| {
                let admission = resident
                    .admit_checked_item(cell.prefix.clone(), item)
                    .unwrap();
                resident.adopt_checked_declaration(admission).unwrap();
            });
            continue;
        }
        let (bound, compiled, _) = cell.compile_binding(&mut resident, index);
        let [binder] = bound.as_slice() else {
            panic!("one checked result per prior Source demand")
        };
        let certification = compiled.certification.as_ref().unwrap();
        let target = certification.linked_target().unwrap();
        if binder.name == "priorSeed" {
            assert!(
                !target.acquired().any(|code| matches!(code.code().body(),
                    tidepool_repr::native_code::NativeCodeBody::Home(body)
                        if body.owner().module == "PriorSourceBodies")),
                "the first target must not select either later-demanded body"
            );
        } else {
            let expected = if binder.name == "priorPlain" {
                "plainNumber"
            } else {
                "textNumber"
            };
            let actual_binder = certification
                .original_output()
                .unwrap()
                .pending_imports()
                .iter()
                .find_map(|owner| match owner {
                    PendingImportOwner::Source { owner, binder, .. }
                        if owner.module == "PriorSourceBodies" =>
                    {
                        Some(binder)
                    }
                    _ => None,
                })
                .expect("the same-program target names its actual prior Source binder");
            assert!(target.acquired().any(|code| matches!(code.code().body(),
                tidepool_repr::native_code::NativeCodeBody::Home(body)
                    if body.owner().module == "PriorSourceBodies" && body.binders().contains(actual_binder))),
                "the actual non-inline prior body is selected, including an optimized worker if issued");
            let packages = target
                .acquired()
                .filter(|code| matches!(code.code().body(),
                    tidepool_repr::native_code::NativeCodeBody::Home(body)
                        if body.owner().module == "PriorSourceBodies"))
                .flat_map(|code| code.imports().collect::<Vec<_>>())
                .filter(|import| matches!(import,
                    tidepool_toolchain::linked_native::AcquiredNativeImport::Code { acquired, .. }
                        if matches!(acquired.code().body(), tidepool_repr::native_code::NativeCodeBody::Package(_))))
                .count();
            if expected == "plainNumber" {
                assert_eq!(packages, 0, "package-free prior HOME witness premise");
            } else {
                assert!(
                    packages > 0,
                    "first packageful demand must retain actual package imports after optimization"
                );
            }
            source_uses += 1;
        }
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
        })
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    }
    assert_eq!(source_uses, 2);
    for (name, expected) in [("priorPlain", "41"), ("priorText", "9")] {
        let custody = resident
            .retain_visible_binding_custody(name)
            .unwrap()
            .unwrap();
        assert_eq!(
            resident.render_retained_preview(&custody, 64).as_deref(),
            Some(expected)
        );
    }
    publish_checked_fixture(&mut resident, &execution, 3);
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(execution.private_scope());
    let reopened = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: reopened.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let cell = check_fixture_cell(&mut resident, &recipe,
        "publishedPlain <- pure (PriorSourceBodies.plainNumber (41 :: Int))\npublishedText <- pure (PriorSourceBodies.textNumber \"forty-one\")",
        reopened.clone(), 0);
    for index in 0..cell.checked.items.len() {
        let (bound, compiled, _) = cell.compile_binding(&mut resident, index);
        let [binder] = bound.as_slice() else {
            panic!("one reopened result per target")
        };
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
        })
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    }
    for (name, expected) in [("publishedPlain", "41"), ("publishedText", "9")] {
        let custody = resident
            .retain_visible_binding_custody(name)
            .unwrap()
            .unwrap();
        assert_eq!(
            resident.render_retained_preview(&custody, 64).as_deref(),
            Some(expected)
        );
    }
    publish_checked_fixture(&mut resident, &reopened, 2);
    resident.set_run_context(resident.public_context()).unwrap();
    resident.retire_scope(reopened.private_scope());
}

#[test]
fn frozen_world_retry_keeps_completed_effect_and_original_binding() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[tidepool_mcp::console_decl()]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    let root = tempfile::tempdir().unwrap();
    let library = SessionLib::open(SessionId(1804), root.path())
        .unwrap()
        .with_validation_include(recipe.include.clone());
    let mut resident = TestSession::unbootstrapped(
        frunk::HNil,
        EmptyOutput,
        crate::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    resident.bootstrap_world(&recipe);
    let public_context = resident.public_context();
    resident
        .set_actor_execution(
            public_context,
            EffectRunPolicy::SuspendAll,
            LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
    let a = begin_fixture_execution(&mut resident);
    let b = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: a.private_scope(),
            ..public_context
        })
        .unwrap();
    let (bound, compiled, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        "selectedResult <- do { putStrLn \"once\"; pure (41 :: Int) }",
        a.clone(),
    );
    let effect_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed_requests = effect_requests.clone();
    let observer: Arc<dyn Fn(ResidentContinuationEvent) + Send + Sync> = Arc::new(move |event| {
        if matches!(event, ResidentContinuationEvent::Parked(_)) {
            observed_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let hole = suspended(
        source_action(&mut resident, |resident, _| {
            resident.with_continuation_observer(observer.clone(), |resident| {
                resident.run_checked_fixture(compiled.code(), &bound)
            })
        })
        .unwrap(),
    );
    // The host delivers this actual suspended effect exactly once. Publication
    // retries receive only the completed frontier, never this continuation.
    assert!(matches!(
        resident.freeze_private_execution(&a),
        Err(SessionError::WorldCellPublicationIncomplete)
    ));
    assert!(a.frozen_intent().is_none());
    let completed = source_action(&mut resident, |resident, _| resident.resume(hole, ())).unwrap();
    assert!(matches!(completed, ResidentOutcome::Completed { .. }));
    let intent = resident.freeze_private_execution(&a).unwrap();
    let [(_, original_id)] = intent.native_writes() else {
        panic!("one completed binding")
    };
    let original_id = *original_id;
    let original_handle = resident
        .state
        .bindings()
        .get(original_id)
        .unwrap()
        .value
        .handle;
    let private_world = intent.world().private.world.clone();
    let stale = match resident
        .restage_ephemeral_execution_publication(intent.clone())
        .unwrap()
    {
        crate::session::ExecutionPublication::Bindings(base) => base.stage().unwrap(),
        _ => panic!("a value-only World execution has no authored declaration suffix"),
    };

    resident
        .set_run_context(SessionRunContext {
            lexical_scope: b.private_scope(),
            ..public_context
        })
        .unwrap();
    let (bound_b, compiled_b, _) = compile_checked_binding(
        &mut resident,
        &recipe,
        "selectedResult <- pure (91 :: Int)",
        b.clone(),
    );
    let outcome = source_action(&mut resident, |resident, _| {
        resident.run_checked_fixture(compiled_b.code(), &bound_b)
    })
    .unwrap();
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    let newer_id = SessionVarId::from_extract(bound_b[0].var_id);
    assert_ne!(original_id, newer_id);
    publish_checked_fixture(&mut resident, &b, 1);
    assert_eq!(
        resident
            .state
            .resolve_in(public_context.lexical_scope, "selectedResult")
            .unwrap()
            .id,
        newer_id
    );
    let decision = crate::session::PublicationDecision::new();
    let crate::session::PublicationAttempt::Rebase(retained) = resident
        .with_continuation_observer(observer.clone(), |resident| {
            resident.attempt_public_manifest(stale, &decision)
        })
        .unwrap()
    else {
        panic!("the intervening public winner changes only the merge baseline")
    };
    assert!(Arc::ptr_eq(&retained, &intent));
    assert_eq!(effect_requests.load(std::sync::atomic::Ordering::SeqCst), 1);
    let current = match resident
        .restage_ephemeral_execution_publication(retained)
        .unwrap()
    {
        crate::session::ExecutionPublication::Bindings(base) => base.stage().unwrap(),
        _ => panic!("retry preserves the binding-only payload"),
    };
    assert!(matches!(
        source_action(&mut resident, |resident, _| {
            resident.with_continuation_observer(observer.clone(), |resident| {
                resident.attempt_public_manifest(current, &decision)
            })
        })
        .unwrap(),
        crate::session::PublicationAttempt::Settled(
            crate::session::PublicManifestCommit::Ephemeral
        )
    ));
    assert!(Arc::ptr_eq(&private_world, &intent.world().private.world));
    assert_eq!(
        resident
            .state
            .resolve_in(public_context.lexical_scope, "selectedResult")
            .unwrap()
            .id,
        original_id
    );
    assert_eq!(
        resident
            .state
            .bindings()
            .get(original_id)
            .unwrap()
            .value
            .handle,
        original_handle
    );
    assert!(Arc::ptr_eq(
        &resident.freeze_private_execution(&a).unwrap(),
        &intent
    ));
    assert_eq!(effect_requests.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn frozen_world_unchanged_and_declaration_controls_preserve_source_refusals() {
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    #[derive(Clone, Copy)]
    enum History {
        Unchanged,
        Declaration,
        ScopeRevoked,
        SourceFenced,
    }
    for (ordinal, history) in [
        History::Unchanged,
        History::Declaration,
        History::ScopeRevoked,
        History::SourceFenced,
    ]
    .into_iter()
    .enumerate()
    {
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(SessionId(1810 + ordinal as u64), root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let mut resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        resident.bootstrap_world(&recipe);
        let execution = begin_fixture_execution(&mut resident);
        let public_before = resident
            .public_visibility_snapshot_in(execution.public_scope())
            .unwrap();
        match history {
            History::ScopeRevoked => {
                resident.retire_scope(execution.private_scope());
                assert!(matches!(
                    resident.freeze_private_execution(&execution),
                    Err(SessionError::TransitionRefused(
                        crate::session::SessionTransitionReason::ScopeRevoked
                    ))
                ));
                assert!(execution.frozen_intent().is_none());
                assert_eq!(
                    resident.public_visibility_snapshot_in(execution.public_scope()),
                    Some(public_before)
                );
                continue;
            }
            History::SourceFenced => {
                let original = resident.public_source.original_source().clone();
                let (held_tx, held_rx) = std::sync::mpsc::channel();
                let (release_tx, release_rx) = std::sync::mpsc::channel();
                let source = original.clone();
                let (refused, fence, started) = std::thread::scope(|threads| {
                    let fencer = threads.spawn(move || {
                        source
                            .source_admission()
                            .fence_with(&source, |cutoff| {
                                held_tx.send(()).unwrap();
                                release_rx
                                    .recv_timeout(std::time::Duration::from_secs(30))
                                    .unwrap();
                                cutoff.commit();
                                Ok::<_, ()>(())
                            })
                            .unwrap()
                            .unwrap()
                    });
                    held_rx
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap();
                    let freezer = threads.spawn(|| resident.freeze_private_execution(&execution));
                    // Wait for the actual freeze exclusion, not a scheduling
                    // delay. The fence owns the source gate throughout this
                    // observation and commits only after freezing has entered.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    let started = loop {
                        if execution.ensure_open().is_err() {
                            break true;
                        }
                        if std::time::Instant::now() >= deadline {
                            break false;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    };
                    assert!(execution.frozen_intent().is_none());
                    release_tx.send(()).unwrap();
                    let fence = fencer.join().unwrap();
                    let refused = freezer.join().unwrap();
                    (refused, fence, started)
                });
                assert!(
                    started,
                    "the competing freeze entered before source cutoff committed"
                );
                assert!(matches!(
                    refused,
                    Err(SessionError::SourceAdmission(
                        crate::session::SourceAdmissionError::Closed {
                            phase: crate::session::SourceAdmissionPhase::Fenced { .. },
                            ..
                        }
                    ))
                ));
                assert!(execution.frozen_intent().is_none());
                execution
                    .ensure_open()
                    .expect("a refused freeze restores the settled execution");
                assert_eq!(
                    resident.public_visibility_snapshot_in(execution.public_scope()),
                    Some(public_before)
                );
                fence.reopen(&original).unwrap();
            }
            History::Declaration => {
                resident
                    .set_run_context(SessionRunContext {
                        lexical_scope: execution.private_scope(),
                        ..resident.public_context()
                    })
                    .unwrap();
                let cell = check_fixture_cell(
                    &mut resident,
                    &recipe,
                    "data FrozenFlag = FrozenFlag",
                    execution.clone(),
                    1,
                );
                cell.adopt_declaration(&mut resident);
            }
            History::Unchanged => {}
        }
        let intent = resident.freeze_private_execution(&execution).unwrap();
        assert!(Arc::ptr_eq(
            intent.retained_private_scope(),
            &execution.retained_lexical_scope()
        ));
        assert!(intent.native_writes().is_empty());
        match history {
            History::Declaration => assert!(matches!(
                intent.world().progress,
                tidepool_toolchain::compiler_world::CompletedPrivateCompilerProgress::Checked(_)
            )),
            _ => assert!(matches!(
                intent.world().progress,
                tidepool_toolchain::compiler_world::CompletedPrivateCompilerProgress::Unchanged
            )),
        }
        publish_checked_fixture(&mut resident, &execution, 0);
        if matches!(history, History::Declaration) {
            assert!(resident
                .current_decl_heads_in(execution.public_scope())
                .iter()
                .any(|(name, _)| name == "FrozenFlag"));
        }
    }
}

#[test]
fn frozen_activation_replays_same_input_and_refuses_second_private_input() {
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1815),
    );
    let mut resident = fixture.fresh();
    let caller = resident.run_context();
    let parked_before = resident
        .parked_holes()
        .iter()
        .map(|hole| hole.to_string())
        .collect::<Vec<_>>();
    let producer_lease = resident.retain_lexical_scope(caller.lexical_scope).unwrap();
    let producer_scope = producer_lease.scope();
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: producer_scope,
            ..caller
        })
        .unwrap();
    let mut captured = Vec::new();
    for request in [1, 2] {
        let reservation = fixture.start(&mut resident);
        let (submission, activation) = fixture.deliver(&mut resident, reservation, request);
        let site = parked_site(&mut resident, &activation);
        captured.push(
            resident
                .capture_activation_input(&activation, RealmId::ROOT, site)
                .unwrap(),
        );
        for hole in [submission, activation] {
            assert!(resident.abort_continuation(hole.cont_id()).is_ok());
        }
    }
    resident.settle_dropped_custody();
    assert_eq!(
        resident
            .parked_holes()
            .iter()
            .map(|hole| hole.to_string())
            .collect::<Vec<_>>(),
        parked_before
    );
    resident.set_run_context(caller).unwrap();
    assert_eq!(resident.run_context(), caller);
    drop(producer_lease);
    resident.settle_dropped_custody();
    assert!(!resident.state.bindings().is_live(producer_scope));
    assert!(resident.state.bindings().is_live(caller.lexical_scope));
    let engine = resident.state.prepared_mut().unwrap();
    let captured_owners = captured
        .iter()
        .map(|input| {
            let handle = engine
                .prepared_handle_of(input.custody.handle.unwrap())
                .unwrap();
            (handle, engine.owner_of_handle(handle).unwrap())
        })
        .collect::<Vec<_>>();
    let support = assert_isolated_apply_support(engine);
    for (handle, owner) in &captured_owners {
        assert_ne!(*owner, support);
        assert_eq!(engine.hosting_program(*handle), Some(support));
    }
    let collections = engine.heap_stats().gc_count;
    engine.quiesce_and_collect_now().unwrap();
    assert_eq!(engine.heap_stats().gc_count, collections + 1);
    assert_eq!(assert_isolated_apply_support(engine), support);
    assert_no_turn_scaffolds(engine);
    for (handle, owner) in captured_owners {
        assert_eq!(engine.owner_of_handle(handle), Some(owner));
        assert_eq!(engine.hosting_program(handle), Some(support));
    }
    let second = captured.pop().unwrap();
    let first = captured.pop().unwrap();
    let foreign_execution = begin_fixture_execution(&mut resident);
    let execution = begin_fixture_execution(&mut resident);
    resident
        .set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..resident.public_context()
        })
        .unwrap();
    let preparation = source_action(&mut resident, |resident, _| {
        resident.prepare_private_execution(execution.clone(), None)
    })
    .unwrap();
    assert!(!preparation.has_input());
    let (input, interface) = issued_captured_input_with_private(
        &mut resident,
        first,
        Some(preparation.snapshot().facts()),
    );
    let mounted = source_action(&mut resident, |resident, _| {
        resident.mount_activation_input(input, interface)
    })
    .unwrap();
    let first_binding = mounted.binding();
    let view = resident
        .compile_view_in(execution.private_scope())
        .unwrap()
        .with_scoped_injection();
    let preview = resident.admit_activation_preview(mounted, view).unwrap();
    assert_eq!(preview.mounted_scope(), execution.private_scope());
    assert_ne!(preview.source_lease().scope(), preview.mounted_scope());
    assert!(resident
        .state
        .bindings()
        .is_live(preview.source_lease().scope()));
    assert!(matches!(
        resident.snapshot_activation_publication(&foreign_execution, &preview),
        Err(ResidentError::ActivationPreviewRefused { binding })
            if binding == first_binding
    ));
    assert!(foreign_execution.frozen_intent().is_none());
    resident.retire_scope(foreign_execution.private_scope());
    drop(foreign_execution);
    let preparation = source_action(&mut resident, |resident, _| {
        resident.prepare_private_execution(execution.clone(), None)
    })
    .unwrap();
    assert!(!preparation.has_input());
    let visibility = resident
        .public_visibility_snapshot_in(execution.private_scope())
        .unwrap();
    let requests = tidepool_extract_cmd::extract_spawn_count();
    let interface_requests = tidepool_toolchain::artifacts::host_binding_interface_request_count();
    let parked = resident.parked_count();
    let refused = source_action(&mut resident, |resident, _| {
        resident.admit_activation_input_for_execution(preparation.snapshot().facts(), second)
    });
    assert!(
        matches!(refused, Err(ResidentError::Session(SessionError::HostBindingNameCollision {
        scope, ref binding,
    })) if scope == execution.private_scope() && binding == "sessionInput")
    );
    assert_eq!(
        resident.public_visibility_snapshot_in(execution.private_scope()),
        Some(visibility)
    );
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), requests);
    assert_eq!(
        tidepool_toolchain::artifacts::host_binding_interface_request_count(),
        interface_requests
    );
    assert_eq!(resident.parked_count(), parked);
    let first_base = resident
        .snapshot_activation_publication(&execution, &preview)
        .unwrap();
    let intent = execution.frozen_intent().unwrap().clone();
    assert_eq!(
        intent.native_writes(),
        [("sessionInput".to_owned(), first_binding)]
    );
    let replay = resident
        .snapshot_activation_publication(&execution, &preview)
        .unwrap();
    assert!(Arc::ptr_eq(&execution.frozen_intent().unwrap(), &intent));
    assert!(Arc::ptr_eq(&first_base.intent, &intent));
    assert!(Arc::ptr_eq(&replay.intent, &intent));
    assert_eq!(resident.parked_count(), parked);
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), requests);
    assert_eq!(
        tidepool_toolchain::artifacts::host_binding_interface_request_count(),
        interface_requests
    );
    let detached_scope = preview.source_lease().scope();
    resident.retire_scope(detached_scope);
    assert!(!resident.state.bindings().is_live(detached_scope));
    assert!(resident.state.bindings().is_live(execution.private_scope()));
    assert!(matches!(
        resident.snapshot_activation_publication(&execution, &preview),
        Err(ResidentError::Session(SessionError::TransitionRefused(
            crate::session::SessionTransitionReason::ScopeRevoked
        )))
    ));
    assert!(Arc::ptr_eq(&execution.frozen_intent().unwrap(), &intent));
}

mod admission_pair_tests {
    use super::*;

    fn fixture() -> (TestSession, InputRecipe, tempfile::TempDir) {
        tidepool_testing::eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[]).unwrap();
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(SessionId(1758), root.path())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let mut resident = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        resident
            .state
            .reserve_admitted_machine_incarnation(None)
            .unwrap();
        resident.bootstrap_world(&recipe);
        (resident, recipe, root)
    }

    fn bind_unrelated_value(
        resident: &mut RuntimeTestSession,
        ordinal: u64,
    ) -> Arc<crate::session::RuntimeLexicalScopeLease> {
        let owner = resident.state.mint_isolated_scope_with_lease().unwrap();
        let entry = crate::session::prepared::tests::rooted_publication_fixture(
            &mut resident.state,
            "unrelatedObservation",
            9500 + ordinal,
        );
        resident.state.bind_in(owner.scope(), entry).unwrap();
        owner
    }

    fn unrelated_observation(resident: &mut TestSession, private: ScopeId, ordinal: u64) {
        let visibility = resident.public_visibility_snapshot_in(private).unwrap();
        let private_key = resident.state.scope_version(private).unwrap();
        source_action(resident, |resident, _| {
            let observed = bind_unrelated_value(resident, ordinal * 2);
            let scope = observed.scope();
            let key = resident.state.scope_version(scope).unwrap();
            let sibling = bind_unrelated_value(resident, ordinal * 2 + 1);
            assert_eq!(resident.state.scope_version(scope).as_ref(), Some(&key));
            assert_ne!(
                resident.state.scope_version(sibling.scope()).as_ref(),
                Some(&key)
            );
            assert_eq!(resident.state.scope_version(private).unwrap(), private_key);
            assert_eq!(
                resident.public_visibility_snapshot_in(private).unwrap(),
                visibility
            );
            resident.retire_scope(sibling.scope());
            assert_eq!(resident.state.scope_version(scope), Some(key));
            resident.retire_scope(scope);
        });
        assert_eq!(
            resident.public_visibility_snapshot_in(private).unwrap(),
            visibility
        );
    }

    fn compile_admission(
        resident: &TestSession,
        admission: crate::session::CellAdmissionWork,
    ) -> (turn::CellCheck, crate::session::SettledCellProgram) {
        let original = resident.public_source.original_source().clone();
        let settled = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| turn::prepare_cell_program_admitted(owner, admission, report),
            )
            .unwrap();
        turn::finish_cell_program_admitted(settled).unwrap()
    }

    enum LaterInputBase {
        Current,
        VisibilityAdvanced,
    }

    fn private_input_fixture() -> (
        TestSession,
        InputRecipe,
        Arc<crate::session::PrivateExecutionAdmission>,
        tempfile::TempDir,
    ) {
        let (mut resident, recipe, root) = fixture();
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        (resident, recipe, execution, root)
    }

    #[test]
    fn declaration_only_capture_holds_the_exact_existing_input_until_prefix_release() {
        use tidepool_toolchain::compiler_world::WorldCellInputOrigin;
        let (mut resident, recipe, execution, _root) = private_input_fixture();
        let (other, _) = run_checked_binding(
            &mut resident,
            &recipe,
            execution.clone(),
            "notUsed <- pure (17 :: Int)",
            None,
        );
        let other = tidepool_repr::SessionVarId::from_extract(other.var_id);
        let (binder, _) = run_checked_binding(
            &mut resident,
            &recipe,
            execution.clone(),
            "supplied <- pure (7 :: Int)",
            None,
        );
        let id = tidepool_repr::SessionVarId::from_extract(binder.var_id);
        let source = "borrowedCapture :: Int\nborrowedCapture = supplied\n";
        let admission = plan_fixture_cell(&mut resident, &recipe, source, execution.clone());
        let (checked, program) = compile_admission(&resident, admission);
        let [item] = program.items() else {
            panic!("one declaration")
        };
        let inputs = item.checked_item().world_selected_runtime_inputs();
        let [selected] = inputs.inputs() else {
            panic!("one direct input")
        };
        assert_eq!(selected.origin(), WorldCellInputOrigin::BaseWorld);
        assert_eq!(selected.session_var(), id);
        assert_eq!(selected.defining_scope(), execution.private_scope().0);
        assert!(item.checked_item().planned_declaration().is_some());
        assert!(item.native().is_none());
        assert_eq!(
            item.checked_item()
                .world_stage_dependencies()
                .terminals()
                .len(),
            0
        );
        resident.settle_dropped_custody();
        let before = resident.state.bindings().lease_count(id);
        let unrelated = resident.state.bindings().lease_count(other);
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        assert_eq!(resident.state.bindings().lease_count(id), before + 1);
        assert_eq!(resident.state.bindings().lease_count(other), unrelated);
        assert_eq!(
            prefix.snapshot().actual_retained_imports().count(),
            0,
            "direct declaration custody cannot add executable imports"
        );
        // Cancellation before adoption must release just this program's hold.
        drop(prefix);
        resident.settle_dropped_custody();
        assert_eq!(resident.state.bindings().lease_count(id), before);
        assert_eq!(resident.state.bindings().lease_count(other), unrelated);
        assert!(resident
            .current_binding_in(execution.private_scope(), "supplied")
            .is_some());
        assert!(checked
            .checked_item(0)
            .unwrap()
            .planned_declaration()
            .is_some());

        let declaration = check_fixture_cell(&mut resident, &recipe, source, execution.clone(), 1);
        declaration.adopt_declaration(&mut resident);
        drop(declaration);
        run_checked_binding(
            &mut resident,
            &recipe,
            execution,
            "seen <- pure borrowedCapture",
            Some(serde_json::json!(7)),
        );
    }

    #[test]
    fn prior_stage_demand_waits_for_the_producing_capture() {
        use tidepool_toolchain::compiler_world::WorldCellInputOrigin;
        let (mut resident, recipe, execution, _root) = private_input_fixture();
        let admission = plan_fixture_cell(
            &mut resident,
            &recipe,
            include_str!("fixtures/checked-produced-native-capture.hs"),
            execution,
        );
        let (checked, program) = compile_admission(&resident, admission);
        let [producer, declaration, consumer] = program.items() else {
            panic!("one producer, a declaration capturing it, then its consumer")
        };
        assert!(producer
            .checked_item()
            .world_selected_runtime_inputs()
            .inputs()
            .is_empty());
        let selected = declaration.checked_item().world_selected_runtime_inputs();
        let [capture] = selected.inputs() else {
            panic!("one produced input")
        };
        let future = capture.session_var();
        // The declaration's stage selects the producer. The downstream
        // executable retains that same selection through the declaration.
        assert_eq!(selected.stage_first_ordinal(), 1);
        for item in [declaration, consumer] {
            let inputs = item.checked_item().world_selected_runtime_inputs();
            let [selected] = inputs.inputs() else {
                panic!("one stage input")
            };
            assert_eq!(selected.session_var(), future);
            assert_eq!(
                selected.origin(),
                WorldCellInputOrigin::PriorStage {
                    producer: 0,
                    consumer: 1
                }
            );
        }
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        assert!(resident.state.bindings().get(future).is_none());
        assert_eq!(resident.state.bindings().lease_count(future), 0);
        let cell = CheckedFixtureCell { checked, prefix };
        let (bound, compiled, reservation) = cell.compile_binding(&mut resident, 0);
        let [binder] = bound.as_slice() else {
            panic!("one producer")
        };
        assert_eq!(binder.var_id, future.raw());
        let crate::session::resident::CheckedStep::Executable(images) = resident
            .checked_step(&cell.prefix, reservation.item())
            .unwrap()
        else {
            panic!("the producer has an executable body")
        };
        let images = images.prepare().unwrap();
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_item_with_images(compiled.code(), &bound, images)
        })
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        assert!(resident.state.bindings().get(future).is_some());
        assert_eq!(resident.state.bindings().lease_count(future), 1);
        let held = cell.prefix.snapshot();
        drop((reservation, compiled, cell));
        resident.settle_dropped_custody();
        assert_eq!(resident.state.bindings().lease_count(future), 1);
        drop(held);
        resident.settle_dropped_custody();
        assert_eq!(resident.state.bindings().lease_count(future), 0);
    }

    fn mount_hidden_input(
        resident: &mut TestSession,
        recipe: &InputRecipe,
        execution: &Arc<crate::session::PrivateExecutionAdmission>,
        name: &str,
    ) -> (
        tidepool_repr::SessionVarId,
        crate::session::resident::PrivateHostBindingLease,
    ) {
        let carrier = checked_text_host_carrier(resident, recipe, execution, name);
        let id = tidepool_repr::SessionVarId::from_extract(carrier.binding().var_id);
        let lease = source_action(resident, |resident, _| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Hidden,
                execution,
                &carrier,
                HostPayload::Text(name),
            )
        })
        .unwrap();
        (id, lease)
    }

    #[test]
    fn private_host_fence_refuses_before_mount_and_preserves_prior_cleanup() {
        let (mut resident, recipe, execution, _root) = private_input_fixture();
        let scope = execution.private_scope();
        let (earlier, mut first) =
            mount_hidden_input(&mut resident, &recipe, &execution, "firstInput");
        let carrier = checked_text_host_carrier(&mut resident, &recipe, &execution, "secondInput");
        let second = tidepool_repr::SessionVarId::from_extract(carrier.binding().var_id);
        let original = execution.original_source().unwrap();
        let before = resident.public_visibility_snapshot_in(scope).unwrap();
        let handles = resident.value_handle_count();
        let (fence, result) = source_action(&mut resident, |resident, _| {
            // A generation can close while the compiler transaction is admitted.
            resident.admit_source_mutation(scope).unwrap();
            let fence = original.source_admission().fence().unwrap();
            assert!(fence.pending_claims() > 0);
            let result = resident.mount_private_host_input(
                crate::session::HostInputVisibility::Hidden,
                &execution,
                &carrier,
                HostPayload::Text("two"),
            );
            (fence, result)
        });
        assert!(matches!(
            result,
            Err(ResidentError::Session(SessionError::SourceAdmission(
                crate::session::SourceAdmissionError::Closed {
                    phase: crate::session::SourceAdmissionPhase::Fenced { .. },
                    ..
                }
            )))
        ));
        assert!(resident.state.bindings().get(second).is_none());
        assert!(resident.state.bindings().get(earlier).is_some());
        assert_eq!(execution.pending_host_count(), 1);
        assert_eq!(resident.value_handle_count(), handles);
        let after = resident.public_visibility_snapshot_in(scope).unwrap();
        resident
            .retire_private_host_binding_lease(&mut first)
            .unwrap();
        assert_eq!(before, after);
        assert!(resident.state.bindings().get(earlier).is_none());
        assert_eq!(execution.pending_host_count(), 0);
        fence.reopen(&original).unwrap();
        let (_, mut next) = mount_hidden_input(&mut resident, &recipe, &execution, "freshInput");
        resident
            .retire_private_host_binding_lease(&mut next)
            .unwrap();
        assert_eq!(execution.pending_host_count(), 0);
    }

    fn release_earlier_input(base: LaterInputBase) {
        let (mut resident, recipe, execution, _root) = private_input_fixture();
        let scope = execution.private_scope();
        let (earlier, mut first) =
            mount_hidden_input(&mut resident, &recipe, &execution, "retireFirst");
        let preparation = source_action(&mut resident, |owner, _| {
            owner.prepare_private_execution(execution.clone(), first.write())
        })
        .unwrap();
        assert_eq!(resident.state.bindings().lease_count(earlier), 1);
        let (later, mut second) =
            mount_hidden_input(&mut resident, &recipe, &execution, "retireSecond");
        assert_eq!(execution.pending_host_count(), 2);
        resident
            .retire_private_host_binding_lease(&mut first)
            .unwrap();
        assert!(first.write().is_none());
        drop(first);
        resident.settle_dropped_custody();
        assert_eq!(execution.pending_host_count(), 1);
        let bindings = resident.state.bindings();
        assert!(resident.current_binding_in(scope, "retireFirst").is_none());
        assert!(bindings.get(earlier).is_some());
        assert!(resident.state.is_hidden_host_binding(earlier));
        let reachable = bindings.scope_reachable_binding_ids(scope);
        assert!(reachable.contains(&later));
        assert!(!reachable.contains(&earlier));
        let association = resident.state.lib().tips[&scope]
            .inspection_world
            .live()
            .unwrap()
            .clone();
        assert_eq!(
            resident.state.scope_version(scope).as_ref(),
            Some(&association.base.key)
        );
        assert_eq!(
            resident
                .public_visibility_snapshot_in(scope)
                .unwrap()
                .binding_snapshot(),
            &association.base.binding_snapshot
        );

        if matches!(base, LaterInputBase::VisibilityAdvanced) {
            resident.advance_public_visibility(scope);
        }
        let before = resident.public_visibility_snapshot_in(scope).unwrap();
        let key = resident.state.scope_version(scope).unwrap();
        let roots = resident.persistent_roots_count();
        drop(preparation);
        resident.settle_dropped_custody();
        assert_eq!(resident.persistent_roots_count() + 1, roots);
        assert!(resident.state.bindings().get(earlier).is_none());
        assert!(!resident.state.is_hidden_host_binding(earlier));
        assert_eq!(resident.public_visibility_snapshot_in(scope), Some(before));
        assert_eq!(resident.state.scope_version(scope), Some(key));
        assert!(Arc::ptr_eq(
            &association,
            resident.state.lib().tips[&scope]
                .inspection_world
                .live()
                .unwrap()
        ));
        assert_eq!(execution.pending_host_count(), 1);

        let result = resident.retire_private_host_binding_lease(&mut second);
        match base {
            LaterInputBase::Current => {
                result.unwrap();
                assert!(second.write().is_none());
                assert_eq!(execution.pending_host_count(), 0);
                assert!(resident.state.bindings().get(later).is_none());
            }
            LaterInputBase::VisibilityAdvanced => {
                assert!(matches!(
                    result,
                    Err(ResidentError::Session(
                        SessionError::WorldCellPublicationBaseStale
                    ))
                ));
                assert!(second.write().is_some());
                assert_eq!(execution.pending_host_count(), 1);
                assert!(resident.state.bindings().get(later).is_some());
                drop(second);
                resident.retire_scope(scope);
                resident.settle_dropped_custody();
                assert_eq!(execution.pending_host_count(), 0);
                assert!(resident.state.bindings().get(later).is_none());
            }
        }
    }

    #[test]
    fn held_input_release_keeps_the_later_cleanup_base() {
        release_earlier_input(LaterInputBase::Current);
    }

    #[test]
    fn held_input_release_preserves_genuine_visibility_drift() {
        release_earlier_input(LaterInputBase::VisibilityAdvanced);
    }

    #[test]
    fn checked_source_rollback_preserves_only_its_exact_world() {
        #[derive(Clone, Copy, Debug)]
        enum Change {
            None,
            Visibility,
            Replacement,
        }
        let (mut resident, recipe, _root) = fixture();
        for change in [Change::None, Change::Visibility, Change::Replacement] {
            let execution = begin_fixture_execution(&mut resident);
            let scope = execution.private_scope();
            resident
                .set_run_context(SessionRunContext {
                    lexical_scope: scope,
                    ..resident.public_context()
                })
                .unwrap();
            let cell = check_fixture_cell(
                &mut resident,
                &recipe,
                "answer <- if show (42 :: Int) == \"42\" then pure True else error \"missing\"",
                execution.clone(),
                0,
            );
            let (_, compiled, _reservation) = cell.compile_binding(&mut resident, 0);
            source_action(&mut resident, |session, _| {
                let live = |session: &RuntimeTestSession| {
                    session.state.lib().tips[&scope]
                        .inspection_world
                        .live()
                        .unwrap()
                        .clone()
                };
                let original = execution.original_source().unwrap();
                let before = live(session);
                let initial = session.public_visibility_snapshot_in(scope).unwrap();
                let admission = session
                    .admit_turn_code_in(
                        scope,
                        compiled.code(),
                        TurnInstallationAdmission::Compilation,
                    )
                    .unwrap();
                let provenance = session.provenance_for(&admission).unwrap();
                let native = cell.prefix.cell_program().items()[0]
                    .native()
                    .unwrap()
                    .clone();
                let ticket = cell.prefix.start(&session.state, scope, native).unwrap();
                let installed = session
                    .install_admitted_turn(
                        admission,
                        TurnImageAcquisition::Compile,
                        provenance,
                        Some(ticket.completion()),
                    )
                    .unwrap();
                assert!(session
                    .state
                    .prepared_mut()
                    .unwrap()
                    .unpin(installed.program));
                let registration = installed.source_keys.as_ref().unwrap();
                assert!(
                    !registration.is_empty(),
                    "rollback must undo a real registration"
                );
                let issued = live(session);
                assert!(session.state.inspection_world_base_is_current(
                    &issued.base,
                    &before.base.source,
                    &original,
                ));
                match change {
                    Change::None => {}
                    Change::Visibility => session.advance_public_visibility(scope),
                    Change::Replacement => session
                        .state
                        .lib_mut()
                        .tips
                        .get_mut(&scope)
                        .unwrap()
                        .inspection_world
                        .install(Arc::new((*issued).clone())),
                }
                let held = live(session);
                session.retire_failed_turn_source_instances(scope, Some(registration));
                let restored = session.public_visibility_snapshot_in(scope).unwrap();
                assert_eq!(initial.source_instances(), restored.source_instances());
                assert_eq!(initial.binding_snapshot(), restored.binding_snapshot());
                let after = live(session);
                assert!(Arc::ptr_eq(&after.world, &before.world));
                let current = session.state.inspection_world_base_is_current(
                    &after.base,
                    &before.base.source,
                    &original,
                );
                assert_eq!(current, matches!(change, Change::None), "{change:?}");
                if current {
                    assert_eq!(&after.base.binding_snapshot, initial.binding_snapshot());
                } else {
                    assert!(
                        Arc::ptr_eq(&held, &after),
                        "a stale association was rewritten"
                    );
                }
            });
        }
    }

    #[test]
    fn identical_world_and_syntax_cannot_exchange_host_and_private_plans() {
        let (mut resident, recipe, _root) = fixture();
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..resident.public_context()
            })
            .unwrap();
        let authored = source_action(&mut resident, |resident, _| {
            resident.prepare_private_execution(execution.clone(), None)
        })
        .unwrap();
        let host = source_action(&mut resident, |resident, _| {
            resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
        })
        .unwrap();
        assert!(Arc::ptr_eq(authored.world(), host.world()));
        assert!(!authored.has_input());
        let spec = fixture_cell_recipe(
            &recipe,
            "payload <- pure (Text.pack \"\")",
            &SourceImports::from_specs(["qualified Data.Text as Text"]),
        );
        let before = resident.state.val_gen();
        let host_plan = parse_host_fixture_cell(&mut resident, host, spec.clone());
        let private_plan = parse_private_fixture_cell(
            resident.public_source.original_source(),
            authored,
            spec.clone(),
        )
        .unwrap();
        assert!(matches!(
            source_action(&mut resident, |resident, _| {
                resident.admit_world_planned_cell_with_input(execution.clone(), host_plan, None)
            }),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert!(matches!(
            source_action(&mut resident, |resident, _| {
                resident.admit_world_planned_host_carrier(
                    private_plan,
                    "payload".into(),
                    HostBindingType::TEXT,
                    [19; 32],
                )
            }),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert_eq!(
            resident.state.val_gen(),
            before,
            "neither refusal reserves values"
        );
        let next = source_action(&mut resident, |resident, _| {
            resident.prepare_private_execution(execution.clone(), None)
        })
        .unwrap();
        let plan = parse_private_fixture_cell(resident.public_source.original_source(), next, spec)
            .unwrap();
        source_action(&mut resident, |resident, _| {
            resident.admit_world_planned_cell_with_input(execution, plan, None)
        })
        .expect("an unchanged private request still admits after both refusals");
    }

    #[test]
    fn captured_private_association_survives_unrelated_revisions_at_all_initial_gates() {
        let (mut resident, recipe, _root) = fixture();
        let execution = begin_fixture_execution(&mut resident);
        let private = execution.private_scope();
        let source = resident.public_source.clone();
        super::super::world_cell_test_support::execute_fixture_cell_for(
            &mut resident.resident,
            &source,
            &recipe,
            &execution,
            "pure (0 :: Int)",
        );
        let preparation = source_action(&mut resident, |resident, _| {
            resident.prepare_private_execution(execution.clone(), None)
        })
        .unwrap();
        let plan = parse_private_fixture_cell(
            resident.public_source.original_source(),
            preparation,
            fixture_cell_recipe(&recipe, "answer <- pure (42 :: Int)", &SourceImports::new()),
        )
        .unwrap();
        unrelated_observation(&mut resident, private, 1);
        let admission = source_action(&mut resident, |resident, _| {
            resident.admit_world_planned_cell_with_input(execution.clone(), plan, None)
        })
        .unwrap();
        unrelated_observation(&mut resident, private, 2);
        let (checked, program) = compile_admission(&resident, admission);
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        unrelated_observation(&mut resident, private, 3);
        let reservation = source_action(&mut resident, |resident, _| {
            resident.admit_checked_item(prefix.clone(), checked.checked_item(0).unwrap())
        })
        .unwrap();
        assert_eq!(reservation.item().index(), 0);
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
    }

    #[test]
    fn captured_host_carrier_survives_unrelated_revisions_without_private_execution() {
        let (mut resident, recipe, _root) = fixture();
        let execution = begin_fixture_execution(&mut resident);
        let private = execution.private_scope();
        let source = resident.public_source.clone();
        super::super::world_cell_test_support::execute_fixture_cell_for(
            &mut resident.resident,
            &source,
            &recipe,
            &execution,
            "pure (0 :: Int)",
        );
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..resident.public_context()
            })
            .unwrap();
        let preparation = source_action(&mut resident, |resident, _| {
            resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
        })
        .unwrap();
        let imports = SourceImports::from_specs([
            "qualified Data.Text as TidepoolHostText",
            "qualified Data.Text.Internal as TidepoolHostTextInternal",
            "qualified GHC.Exts as TidepoolHostExts",
            "qualified Tidepool.Aeson as TidepoolHostJson",
        ]);
        let specification = fixture_cell_recipe(&recipe,
            "hostValue <- pure ((case TidepoolHostExts.noinline (TidepoolHostText.pack \"\") of TidepoolHostTextInternal.Text bytes offset length -> TidepoolHostTextInternal.Text bytes offset length) :: TidepoolHostText.Text)",
            &imports,
        );
        let plan = parse_host_fixture_cell(&mut resident, preparation, specification);
        unrelated_observation(&mut resident, private, 4);
        let admission = source_action(&mut resident, |resident, _| {
            resident.admit_world_planned_host_carrier(
                plan,
                "hostValue".to_owned(),
                HostBindingType::TEXT,
                [19; 32],
            )
        })
        .unwrap();
        assert!(admission.private_execution().is_none());
        unrelated_observation(&mut resident, private, 5);
        let (checked, program) = compile_admission(&resident, admission);
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        unrelated_observation(&mut resident, private, 6);
        let fixture = CheckedFixtureCell { checked, prefix };
        let (bound, compiled, item) = fixture.compile_binding(&mut resident, 0);
        let step = resident.checked_step(item.prefix(), item.item()).unwrap();
        let carrier = HostCarrier::from_checked(
            item,
            bound[0].clone(),
            compiled.into_code(),
            HostBindingType::TEXT,
            step,
        )
        .unwrap();
        let images = carrier.image_request().prepare().unwrap();
        let carrier = carrier.with_images(images).unwrap();
        unrelated_observation(&mut resident, private, 7);
        let mounted = source_action(&mut resident, |resident, _| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Visible,
                &execution,
                &carrier,
                HostPayload::Text("exact-pair"),
            )
        })
        .unwrap();
        drop(mounted);
    }

    #[test]
    fn captured_host_preparation_refuses_same_world_after_real_binding_refresh() {
        let (mut resident, recipe, _root) = fixture();
        let execution = begin_fixture_execution(&mut resident);
        let private = execution.private_scope();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..resident.public_context()
            })
            .unwrap();
        let carrier = checked_text_host_carrier(&mut resident, &recipe, &execution, "refreshHost");
        let preparation = source_action(&mut resident, |resident, _| {
            resident.prepare_private_host_carrier(execution.clone(), [19; 32], None)
        })
        .unwrap();
        let imports = SourceImports::from_specs([
            "qualified Data.Text as TidepoolHostText",
            "qualified Data.Text.Internal as TidepoolHostTextInternal",
            "qualified GHC.Exts as TidepoolHostExts",
            "qualified Tidepool.Aeson as TidepoolHostJson",
        ]);
        let specification = fixture_cell_recipe(&recipe,
            "laterHost <- pure ((case TidepoolHostExts.noinline (TidepoolHostText.pack \"\") of TidepoolHostTextInternal.Text bytes offset length -> TidepoolHostTextInternal.Text bytes offset length) :: TidepoolHostText.Text)",
            &imports,
        );
        let baseline_plan =
            parse_host_fixture_cell(&mut resident, preparation.clone(), specification.clone());
        source_action(&mut resident, |resident, _| {
            resident.admit_world_planned_host_carrier(
                baseline_plan,
                "laterHost".to_owned(),
                HostBindingType::TEXT,
                [19; 32],
            )
        })
        .expect("the same preparation admits the genuine TEXT recipe before mutation");
        let plan = parse_host_fixture_cell(&mut resident, preparation, specification);
        let world = resident.state.lib().tips[&private]
            .inspection_world
            .live()
            .unwrap()
            .world
            .clone();
        let mut mounted = source_action(&mut resident, |resident, _| {
            resident.mount_private_host_input(
                crate::session::HostInputVisibility::Visible,
                &execution,
                &carrier,
                HostPayload::Text("refresh"),
            )
        })
        .unwrap();
        mounted.accept().unwrap();
        assert!(Arc::ptr_eq(
            &world,
            &resident.state.lib().tips[&private]
                .inspection_world
                .live()
                .unwrap()
                .world
        ));
        let before = resident.state.val_gen();
        assert!(matches!(
            source_action(&mut resident, |resident, _| {
                resident.admit_world_planned_host_carrier(
                    plan,
                    "laterHost".to_owned(),
                    HostBindingType::TEXT,
                    [19; 32],
                )
            }),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert_eq!(
            resident.state.val_gen(),
            before,
            "refuse before reserving values"
        );
    }
}

#[test]
fn transferred_notebook_owner_follows_request_successor_and_refuses_replacement() {
    use crate::session::{PrivateExecutionCleanupProgress, PublicationDecision};
    let fixture = InputFixture::compile(
        include_str!("fixtures/activation-input-function.hs"),
        false,
        SessionId(1916),
    );
    for abort_successor in [false, true] {
        let mut resident = fixture.fresh();
        let public = resident.public_scope();
        let mut terminal = source_action(&mut resident, |resident, _| {
            resident.begin_notebook_private_execution(public, None, PublicationDecision::new())
        })
        .unwrap();
        let marker: ContinuationResourceOwner = terminal.admission().clone();
        let outcome = source_action(&mut resident, |resident, _| {
            resident.with_continuation_resource_owner(marker, |resident| {
                resident.run_with_sites("originalActivationRequests", fixture.producer.code())
            })
        })
        .unwrap();
        let first = suspended(outcome);
        let target = Arc::new(
            resident
                .notebook_continuation_cleanup(&terminal, &first)
                .unwrap(),
        );
        resident
            .transfer_notebook_continuation(&terminal, &target)
            .unwrap();
        assert!(resident
            .transfer_notebook_continuation(&terminal, &target)
            .is_err());
        assert_eq!(
            resident
                .close_notebook_private_execution(&mut terminal)
                .unwrap(),
            PrivateExecutionCleanupProgress::Ready
        );
        let mut replacement = fixture.fresh();
        let replacement_hole = fixture.start(&mut replacement);
        assert_eq!(
            first.cont_id(),
            replacement_hole.cont_id(),
            "control must collide on the old diagnostic name"
        );
        assert!(matches!(
            replacement.abort_transferred_notebook_continuation(&target),
            Err(ResidentError::CleanupOwnerMismatch)
        ));
        assert!(replacement
            .parked_holes()
            .contains(&replacement_hole.cont_id()));
        let second = suspended(
            resident
                .resume_classified(first, Ok::<i64, ()>(17))
                .unwrap(),
        );
        assert_ne!(second.cont_id(), target.name);
        let exact_target: ContinuationResourceOwner = target.clone();
        assert!(resident
            .parked
            .iter()
            .any(|frame| frame.name == second.cont_id()
                && frame
                    .resource_owners
                    .iter()
                    .any(|owner| Arc::ptr_eq(owner, &exact_target))));
        if abort_successor {
            resident
                .abort_transferred_notebook_continuation(&target)
                .unwrap();
        } else {
            // Each authored request issues ReserveRequest (request id), then
            // SubmitRequest (unit acknowledgement) through its exact schema.
            let third = suspended(
                resident
                    .resume_classified(second, Ok::<(), ()>(()))
                    .unwrap(),
            );
            let fourth = suspended(
                resident
                    .resume_classified(third, Ok::<i64, ()>(18))
                    .unwrap(),
            );
            assert!(matches!(
                resident
                    .resume_classified(fourth, Ok::<(), ()>(()))
                    .unwrap(),
                ResidentOutcome::Completed { .. }
            ));
            resident
                .abort_transferred_notebook_continuation(&target)
                .unwrap();
        }
        assert!(resident.parked_holes().is_empty());
        assert!(replacement
            .parked_holes()
            .contains(&replacement_hole.cont_id()));
    }
}

#[test]
fn historical_response_poll_retains_authenticated_result_type() {
    let (root, recipe) = InputFixture::source_recipe_with_imports(
        false,
        &[
            "Control.Monad.Freer (Eff, Member)",
            "qualified Tidepool.Agent.Reply.Internal as Reply",
            "qualified Data.Text as Text",
        ],
    );
    let mut resident = InputFixture::fresh_in(SessionId(1999), &root, &recipe);
    publish_fixture_declaration(
        &mut resident,
        &recipe,
        include_str!("fixtures/historical-response-poll-helper.hs"),
        0,
    );
    publish_fixture_declaration(
        &mut resident,
        &recipe,
        include_str!("fixtures/historical-response-poll-poly-helper.hs"),
        0,
    );
    // The internal Request is only a typed carrier to reach the actual parked
    // observation site. No actor request or reply authority is exercised.
    let mut expected = None;
    for (label, source) in [
        (
            "direct",
            include_str!("fixtures/historical-response-poll-direct.hs"),
        ),
        (
            "historical",
            include_str!("fixtures/historical-response-poll-demand.hs"),
        ),
        ("historical_polymorphic_effects", "observed <- historicalPollPoly (Reply.Request (Reply.RequestId 17) (Ref.internalAgentRef 17 1))"),
    ] {
        let previous = resident.public_context();
        let execution = begin_fixture_execution(&mut resident);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..previous
            })
            .unwrap();
        let checked = check_fixture_cell(&mut resident, &recipe, source, execution.clone(), 0);
        assert_eq!(checked.checked.items.len(), 1);
        let (bound, compiled, _) = checked.compile_binding(&mut resident, 0);
        let [binder] = bound.as_slice() else {
            panic!("one observation binding")
        };
        let outcome = source_action(&mut resident, |resident, _| {
            resident.run_checked_fixture(compiled.code(), std::slice::from_ref(binder))
        })
        .unwrap();
        let hole = suspended(outcome);
        let site = parked_site(&mut resident, &hole);
        let code = compiled.code();
        let prepared_selected = code.prepared().sites().iter().any(|row| row.site == site);
        let issued_selected = code
            .certification()
            .and_then(|certification| certification.checked_execution())
            .is_some_and(|execution| execution.selected_native_sites().ids().any(|id| id == site));
        let metadata = compiled.asks.iter().find(|row| row.site == site);
        let plan = CompiledProvenancePlan::build(&code).unwrap();
        let parked = resident.parked_program_provenance(&hole).unwrap();
        eprintln!(
            "HISTORICAL_RESPONSE_SITE {}",
            serde_json::json!({
                "label": label, "site": site,
                "code_sites": compiled.asks.iter().map(|row| row.site).collect::<Vec<_>>(),
                "prepared_selected": prepared_selected, "issued_selected": issued_selected,
                "metadata_present": metadata.is_some(),
                "input_count": metadata.map(|row| row.inputs.len()),
                "witness_count": metadata.map(|row| row.input_type_witnesses.len()),
                "some_witness": metadata.map(|row| row.input_type_witnesses.iter().any(Option::is_some)),
                "plan_authenticated": plan.inputs.as_ref().is_some_and(|inputs| inputs.site_types().contains_key(&site)),
                "parked_authenticated": parked.authenticated_inputs.contains_key(&site),
            })
        );
        let result = resident.result_type_witness(hole.cont_id());
        let presentation = result
            .as_ref()
            .map(|witness| witness.signature().presentation())
            .map_err(ToString::to_string);
        eprintln!("HISTORICAL_RESPONSE_WITNESS label={label} site={site} result={presentation:?}");
        assert!(resident.abort_continuation(hole.cont_id()).is_ok());
        resident.set_run_context(previous).unwrap();
        resident.retire_scope(execution.private_scope());
        let result = result.unwrap_or_else(|error| panic!("{label} original result type must authenticate: {error}"));
        assert_eq!(result.signature().presentation(), "ResponseResult Text");
        if let Some(expected) = &expected { assert_eq!(&result, expected); }
        else { expected = Some(result); }
    }
}
