//! Quiescent collection, retention of checked bindings, and retirement.
//! Observe the heap's actual collection count. A turn can reuse existing
//! instances, install several source groups, or promote a large value.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tidepool_runtime::session::resident::PrivateHostBindingLease;
use tidepool_runtime::session::{
    resident_workbench_templates, run_turn, BoundBinder, CompiledTurn, HostBindingType,
    HostCarrier, HostInputVisibility, HostPayload, PreparedHostCarrier, ResidentError,
    ResidentOutcome, ResidentSession, RuntimeLexicalScopeLease, SessionError, SessionLib,
    TurnRequest, TurnResult,
};
use tidepool_testing::effect_surface::TestEffectSurface;
use tidepool_testing::eval_harness;

use super::compiler_test_support::{
    run_checked_turn, source_action, CheckedExecution, FixtureSession,
};

/// One machine can install ordinary immutable expressions repeatedly and
/// consume single-use World reservations for its notebook bindings.
struct Notebook {
    session: FixtureSession,
    source: Arc<RuntimeLexicalScopeLease>,
    preamble: String,
    effect_stack: String,
    include: Vec<PathBuf>,
    root: tempfile::TempDir,
    generation: u64,
}

const JSON_ANCHOR: &str = r#"object ["anchor" .= toJSON [Aeson.String ""]]"#;

impl CheckedExecution {
    fn bind(&self, session: &mut FixtureSession, text: &str) -> BoundBinder {
        let (bound, compiled, reservation) = self.compile(session, text, "");
        let [binder]: [BoundBinder; 1] = bound.try_into().expect("one checked binding");
        let outcome = run_checked_turn(
            session,
            &self.source,
            &reservation,
            &compiled,
            std::slice::from_ref(&binder),
        )
        .unwrap_or_else(|error| panic!("{text:?} failed to run: {error}"));
        assert!(
            matches!(outcome, ResidentOutcome::Completed { .. }),
            "{text:?} did not complete: {outcome:?}"
        );
        assert_eq!(
            reservation
                .prefix()
                .snapshot()
                .compiler_prefix()
                .next_item(),
            1
        );
        binder
    }

    fn json_carrier(&self, session: &mut FixtureSession, name: &str) -> PreparedHostCarrier {
        self.host_carrier(session, name, HostBindingType::JSON_VALUE, JSON_ANCHOR, "")
    }

    fn host_carrier(
        &self,
        session: &mut FixtureSession,
        name: &str,
        expected: HostBindingType,
        anchor: &str,
        imports: &str,
    ) -> PreparedHostCarrier {
        use tidepool_runtime::session::turn::{
            finish_world_cell_plan_admitted, prepare_world_cell_plan_admitted, WorldCellPreparation,
        };
        let digest = [19; 32];
        let prototype = session.host_binding_prototype(expected, digest);
        let preparation = source_action(session, &self.source, |session, _| {
            session.prepare_private_host_carrier(self.execution.clone(), digest, prototype.clone())
        })
        .unwrap();
        if let Some(prototype) = prototype {
            let before_requests = tidepool_extract_cmd::extract_spawn_count();
            let before_interfaces =
                tidepool_toolchain::artifacts::host_binding_interface_request_count();
            let admission = source_action(session, &self.source, |session, _| {
                session.admit_private_host_binding_interface(preparation, name.to_owned())
            })
            .unwrap();
            let interface = source_action(session, &self.source, |_, report| {
                tidepool_toolchain::artifacts::issue_host_binding_interface(
                    admission.interface_request(),
                    report,
                )
            })
            .unwrap();
            assert!(
                Arc::ptr_eq(
                    &prototype,
                    &session.host_binding_prototype(expected, digest).unwrap()
                ),
                "reuse the original checked constructor prototype"
            );
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                before_requests + 1,
                "prototype reuse issues only its new binding interface"
            );
            assert_eq!(
                tidepool_toolchain::artifacts::host_binding_interface_request_count(),
                before_interfaces + 1
            );
            let carrier = HostCarrier::from_interface(admission, interface).unwrap();
            let images = carrier.image_request().prepare().unwrap();
            return carrier.with_images(images).unwrap();
        }
        let specification = self.specification(&format!("{name} <- pure ({anchor})"), imports);
        let settled = self
            .source
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, _| {
                    prepare_world_cell_plan_admitted(
                        owner,
                        WorldCellPreparation::Host(
                            session.prepare_private_host_cell(preparation).unwrap(),
                        ),
                        specification,
                    )
                },
            )
            .unwrap();
        let plan = finish_world_cell_plan_admitted(settled).unwrap();
        let admission = source_action(session, &self.source, |session, _| {
            session.admit_world_planned_host_carrier(plan, name.to_owned(), expected, digest)
        })
        .unwrap();
        let (bound, compiled, reservation) = self.consume(session, admission, name);
        let [binder]: [BoundBinder; 1] = bound.try_into().expect("host carrier owns one binder");
        let step = session
            .checked_step(reservation.prefix(), reservation.item())
            .unwrap();
        let carrier =
            HostCarrier::from_checked(reservation, binder, compiled.into_code(), expected, step)
                .unwrap();
        session.retain_host_binding_prototype(&carrier).unwrap();
        let images = carrier.image_request().prepare().unwrap();
        carrier.with_images(images).unwrap()
    }

    fn try_mount(
        &self,
        session: &mut FixtureSession,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
    ) -> Result<PrivateHostBindingLease, ResidentError> {
        source_action(session, &self.source, |session, _| {
            session.mount_private_host_input(
                HostInputVisibility::Visible,
                &self.execution,
                carrier,
                payload,
            )
        })
    }

    fn mount(
        &self,
        session: &mut FixtureSession,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
    ) -> BoundBinder {
        let binder = carrier.binding().clone();
        let registry =
            tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
        let before = tidepool_extract_cmd::extract_spawn_count();
        let mut lease = self.try_mount(session, carrier, payload).unwrap();
        lease.accept().unwrap();
        assert_eq!(
            registry,
            tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations()
        );
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            before,
            "mounting the accepted payload consumes its issued interface without compiling"
        );
        binder
    }

    fn rejected_mount(
        &self,
        session: &mut FixtureSession,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
    ) -> ResidentError {
        let scope = self.execution.private_scope();
        let world = |session: &mut FixtureSession| {
            source_action(session, &self.source, |session, _| {
                session.prepare_private_host_carrier(self.execution.clone(), [19; 32], None)
            })
            .unwrap()
        };
        let before = world(session);
        let visible = session.public_visibility_snapshot_in(scope).unwrap();
        let residency = session.residency();
        let Err(error) = self.try_mount(session, carrier, payload) else {
            panic!("an invalid carrier mount must fail");
        };
        assert_eq!(session.residency(), residency);
        assert_eq!(
            session.public_visibility_snapshot_in(scope).unwrap(),
            visible
        );
        assert_eq!(
            world(session).world().logical_id(),
            before.world().logical_id()
        );
        error
    }

    fn run_discarded_expression(
        &self,
        session: &mut FixtureSession,
        text: &str,
        imports: &str,
    ) -> ResidentOutcome {
        let (bound, compiled, reservation) = self.compile(session, text, imports);
        assert!(
            bound.is_empty(),
            "expression must not capture a value binder"
        );
        let outcome =
            run_checked_turn(session, &self.source, &reservation, &compiled, &bound).unwrap();
        assert_eq!(
            reservation
                .prefix()
                .snapshot()
                .compiler_prefix()
                .next_item(),
            1
        );
        outcome
    }
}

impl Notebook {
    fn new() -> Self {
        Self::with_effects(&[])
    }

    fn with_effects(decls: &[tidepool_mcp::EffectDecl]) -> Self {
        Self::with_images(decls, Arc::default())
    }

    fn with_images(
        decls: &[tidepool_mcp::EffectDecl],
        images: Arc<tidepool_runtime::session::ImageRegistry>,
    ) -> Self {
        eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(decls).expect("materialize effect surface");
        let preamble = effects.preamble().to_owned();
        let effect_stack = effects.row().to_owned();
        let mut include = effects.include_paths().to_vec();
        let root = tempfile::tempdir().expect("session root");
        let lib = SessionLib::open(tidepool_repr::SessionId(1), root.path().join("decl-lib"))
            .expect("open decl plane")
            .with_validation_include(vec![eval_harness::prelude_path()]);
        include.push(lib.include_dir().to_path_buf());
        let mut session = ResidentSession::unbootstrapped_with_images(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
            images,
        );
        let source = session
            .mint_isolated_scope_with_lease()
            .expect("issue the notebook's source owner");
        Self {
            session,
            source,
            preamble,
            effect_stack,
            include,
            root,
            generation: 0,
        }
    }

    fn checked(&mut self) -> CheckedExecution {
        CheckedExecution::start(
            &mut self.session,
            &self.include,
            &self.preamble,
            &self.effect_stack,
        )
    }

    fn prepare_expression(&mut self, text: &str) -> CompiledTurn {
        self.generation += 1;
        let retained = self.session.prepared_retained();
        let templates = resident_workbench_templates(&self.preamble, &self.effect_stack, "");
        let include: Vec<&Path> = self.include.iter().map(PathBuf::as_path).collect();
        let turn = tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: text,
                    templates: &templates,
                    include: &include,
                    session_root: self.root.path(),
                    inject_modules: &[],
                    gen: self.generation,
                    verdict: None,
                    retained_imports: &retained,
                },
                settlement,
            )
        })
        .unwrap_or_else(|failure| {
            panic!(
                "{text:?} failed to compile: {}\n{}",
                tidepool_runtime::classify_compile(&failure.error).message,
                failure
                    .attempted_source
                    .as_deref()
                    .unwrap_or("<no attempted source>")
            )
        });
        let TurnResult::Expr { compiled, .. } = turn else {
            panic!("{text:?} did not classify as an expression");
        };
        compiled
    }

    /// Install the immutable artifact afresh on every turn. Compilation is
    /// shared; mutable heap state and program retirement are still exercised.
    fn expression(&mut self, compiled: &CompiledTurn) {
        let outcome = self
            .source_action(|session, _| {
                session.run_with_sites("residency_expression", compiled.code())
            })
            .expect("prepared expression runs");
        assert!(
            matches!(outcome, ResidentOutcome::Completed { .. }),
            "{outcome:?}"
        );
    }

    fn source_action<T>(
        &mut self,
        action: impl FnOnce(
            &mut FixtureSession,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> T {
        source_action(&mut self.session, &self.source, action)
    }
}

#[test]
fn structural_resume_classifies_rejection_and_consumed_failure() {
    use tidepool_bridge::{BridgeError, HaskellVisitor, ToHaskell};
    use tidepool_repr::DataConTable;
    use tidepool_runtime::session::{PreparedRuntimeError, ResidentResumeError};

    struct MalformedAnswer;
    impl tidepool_bridge::sealed::ToHaskellSealed for MalformedAnswer {}
    impl ToHaskell for MalformedAnswer {
        fn visit(
            &self,
            table: &DataConTable,
            visitor: &mut dyn HaskellVisitor,
        ) -> Result<(), BridgeError> {
            let unit = tidepool_bridge::get_qualified(table, "GHC.Tuple.()", 0)
                .ok_or_else(|| BridgeError::UnknownDataConName("GHC.Tuple.()".into()))?;
            visitor.begin_constructor(unit, 0)?;
            Err(BridgeError::UnknownDataConName(
                "missing response metadata".into(),
            ))
        }
    }

    let mut notebook = Notebook::with_effects(&[tidepool_mcp::console_decl()]);
    let success = notebook.prepare_expression("say \"pause\" >> pure (42 :: Int)");
    let ResidentOutcome::Suspended { hole, .. } = notebook
        .source_action(|session, _| session.run_with_sites("response_rejection", success.code()))
        .unwrap()
    else {
        panic!("Console request must suspend");
    };
    let roots = notebook.session.persistent_roots_count();
    let error = notebook
        .session
        .resume_classified(hole.clone(), MalformedAnswer)
        .unwrap_err();
    assert!(
        matches!(error, ResidentResumeError::Rejected(ResidentError::Prepared(
        PreparedRuntimeError::AnswerRejected { source: BridgeError::UnknownDataConName(ref name), .. }
    )) if name == "missing response metadata"),
        "{error:?}"
    );
    assert_eq!(notebook.session.parked_holes(), vec![hole.cont_id()]);
    assert_eq!(notebook.session.persistent_roots_count(), roots);
    assert!(matches!(
        notebook.session.resume_classified(hole, ()).unwrap(),
        ResidentOutcome::Completed { .. }
    ));
    assert!(notebook.session.parked_holes().is_empty());

    let failure = notebook
        .prepare_expression("say \"pause\" >> (error \"after response\" :: Eff '[Console] Int)");
    let ResidentOutcome::Suspended { hole, .. } = notebook
        .source_action(|session, _| session.run_with_sites("consumed_response", failure.code()))
        .unwrap()
    else {
        panic!("Console request must suspend before its failure");
    };
    let error = notebook.session.resume_classified(hole, ()).unwrap_err();
    assert!(
        matches!(error, ResidentResumeError::Consumed(_)),
        "{error:?}"
    );
    assert!(notebook.session.parked_holes().is_empty());
    let ResidentOutcome::Suspended { hole, .. } = notebook
        .source_action(|session, _| {
            session.run_with_sites("after_consumed_failure", success.code())
        })
        .unwrap()
    else {
        panic!("the session must remain usable after a consumed failure");
    };
    assert!(matches!(
        notebook.session.resume_classified(hole, ()).unwrap(),
        ResidentOutcome::Completed { .. }
    ));
}

#[test]
fn custody_resume_classifies_rejected_frame_and_consumed_failure() {
    use tidepool_runtime::session::ResidentResumeError;

    let mut notebook = Notebook::with_effects(&[tidepool_mcp::console_decl()]);
    let success = notebook.prepare_expression("say \"pause\" >> pure (42 :: Int)");
    let failure = notebook
        .prepare_expression("say \"pause\" >> (error \"after handle\" :: Eff '[Console] Int)");
    let checked = notebook.checked();
    let held_binding = checked.bind(&mut notebook.session, "held <- pure ()");
    let retain_held = |session: &mut FixtureSession| {
        session
            .retain_binding_custody_in(
                checked.execution.private_scope(),
                &held_binding.name,
                tidepool_repr::SessionVarId::from_extract(held_binding.var_id),
            )
            .expect("retain independent binding custody")
            .unwrap()
    };
    notebook
        .session
        .set_run_context(tidepool_runtime::session::SessionRunContext::ROOT)
        .unwrap();
    let ResidentOutcome::Suspended { hole, .. } = notebook
        .source_action(|session, _| session.run_with_sites("framed_rejection", success.code()))
        .unwrap()
    else {
        panic!("Console request must suspend");
    };
    let held = retain_held(&mut notebook.session);
    let error = notebook
        .session
        .resume_framed_custody_classified(
            hole.clone(),
            &held,
            tidepool_repr::DataConId(u64::MAX),
            Vec::new(),
        )
        .unwrap_err();
    assert!(
        matches!(error, ResidentResumeError::Rejected(_)),
        "{error:?}"
    );
    assert_eq!(notebook.session.parked_holes(), vec![hole.cont_id()]);
    assert!(matches!(
        notebook
            .session
            .resume_handle_classified(hole, held)
            .unwrap(),
        ResidentOutcome::Completed { .. }
    ));

    let ResidentOutcome::Suspended { hole, .. } = notebook
        .source_action(|session, _| session.run_with_sites("consumed_handle", failure.code()))
        .unwrap()
    else {
        panic!("Console request must suspend before its failure");
    };
    let held = retain_held(&mut notebook.session);
    let error = notebook
        .session
        .resume_handle_classified(hole, held)
        .unwrap_err();
    assert!(
        matches!(error, ResidentResumeError::Consumed(_)),
        "{error:?}"
    );
    assert!(notebook.session.parked_holes().is_empty());
}

/// Independent machines share code while a transferred static top retains
/// its exact source installation.
#[test]
fn parcel_crosses_two_resident_sessions_sharing_one_image_registry() {
    use tidepool_repr::native_code::NativeCodeBody;
    use tidepool_runtime::session::{ImageRegistry, PreparedSourceEntry};
    use tidepool_toolchain::timing::{HostWorkCounter as C, HostWorkObservation};

    let registry = Arc::new(ImageRegistry::new());
    let mut left = Notebook::with_images(&[], Arc::clone(&registry));
    let mut right = Notebook::with_images(&[], Arc::clone(&registry));

    // The registry only holds weak references. A completed expression can
    // be collected as soon as its machine returns to quiescence.
    let warm = Arc::new(left.prepare_expression("pure (0 :: Int)"));
    let live = PreparedSourceEntry::prepare(warm.clone(), registry.clone()).unwrap();
    let warm_machine = |machine: &mut Notebook| {
        let work = HostWorkObservation::new();
        work.scope(|| machine.expression(&warm));
        assert_eq!(work.snapshot().get(C::NativeApplySupportPrepared), 1);
    };
    warm_machine(&mut left);
    let hits_before_sibling = registry.hits();
    let misses_before_sibling = registry.misses();
    warm_machine(&mut right);
    assert!(
        registry.hits() > hits_before_sibling,
        "the sibling installation must reuse the original compiled image"
    );
    assert_eq!(
        registry.misses(),
        misses_before_sibling,
        "shared ordinary code and its support images compile once"
    );

    drop(live);

    // Keep the payload in a genuine source group. A literal in the action
    // can instead allocate a fresh box on the heap of each machine.
    let source = tempfile::tempdir().unwrap();
    std::fs::write(
        source.path().join("ParcelSource.hs"),
        "module ParcelSource where\nimport Prelude (Int)\n{-# NOINLINE payload #-}\npayload :: Int\npayload = 999999\n",
    )
    .unwrap();
    let install = |notebook: &mut Notebook| {
        notebook.include.insert(0, source.path().to_owned());
        let checked = notebook.checked();
        let (bound, compiled, reservation) = checked.compile(
            &mut notebook.session,
            "held <- pure ParcelSource.payload",
            "qualified ParcelSource",
        );
        let payload = compiled
            .certification()
            .unwrap()
            .original_output()
            .unwrap()
            .linked_native_target()
            .unwrap()
            .acquired()
            .find(|acquired| {
                matches!(acquired.code().body(), NativeCodeBody::Home(body)
                if body.owner().module == "ParcelSource")
            })
            .expect("the issued item must depend on the original static group");
        assert_eq!(bound.len(), 1);
        assert!(compiled.prepared().globals().iter().all(|global| {
            tidepool_repr::SessionModule::from_module_name(&global.identity.module)
                .is_none_or(|module| module.kind != tidepool_repr::SessionModuleKind::Lib)
        }));
        let outcome = run_checked_turn(
            &mut notebook.session,
            &checked.source,
            &reservation,
            &compiled,
            &bound,
        )
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        (checked, compiled.prepared().clone(), payload.code().id())
    };
    let work = HostWorkObservation::new();
    let (left_checked, left_target, left_payload) = work.scope(|| install(&mut left));
    let before_held = (registry.hits(), registry.misses());
    let (right_checked, right_target, right_payload) = work.scope(|| install(&mut right));
    assert_eq!(left_payload, right_payload, "same static source group");
    assert!(
        registry.hits() > before_held.0,
        "the independently reserved held binding must reuse compiled code"
    );
    // Each machine issues its own checked entry. Only the entry can differ,
    // and equal targets must be shared just like their dependencies.
    assert_eq!(
        registry.misses(),
        before_held.1 + u64::from(left_target != right_target),
        "only a different checked entry can require a new image"
    );
    let counts = work.snapshot();
    assert_eq!(counts.get(C::NativeApplySupportPrepared), 0);
    assert_eq!(counts.get(C::NativeApplySupportPinned), 2);
    let left_scope = left_checked.execution.private_scope();
    let right_scope = right_checked.execution.private_scope();
    let left_binding = left.session.current_binding_in(left_scope, "held").unwrap();
    let right_binding = right
        .session
        .current_binding_in(right_scope, "held")
        .unwrap();
    assert_eq!(left_binding.0, right_binding.0, "same original binder ID");
    assert_eq!(left_binding.1, right_binding.1, "same original module");
    let custody = left
        .session
        .retain_binding_custody_in(left_scope, "held", left_binding.0)
        .expect("retain independent binding custody")
        .expect("the bound name resolves to a live custody token");
    let before = left
        .session
        .render_retained_preview(&custody, 64)
        .expect("left can render its own custody");

    let left_handles_before = left.session.value_handle_count();
    let parcel = left
        .session
        .export_custody(custody)
        .expect("the bound value exports as a parcel");
    assert_eq!(
        parcel.bytes(),
        0,
        "the parcel retains the static source instance"
    );
    assert_eq!(
        left.session.value_handle_count(),
        left_handles_before - 1,
        "export releases the original rooted handle"
    );

    assert_eq!(
        left.session.current_binding_in(left_scope, "held").as_ref(),
        Some(&left_binding)
    );

    let right_handles_before = right.session.value_handle_count();
    let right_programs_before = right.session.residency().unwrap().programs;
    let right_visibility_before = right
        .session
        .public_visibility_snapshot_in(right_scope)
        .unwrap();
    let imported = right
        .session
        .import_parcel(parcel, tidepool_runtime::session::RealmId::ROOT)
        .expect("the parcel installs its source instance in the sibling machine");
    assert_eq!(
        right.session.value_handle_count(),
        right_handles_before + 1,
        "a self-contained parcel mints its value handle without declaration-binding handles"
    );
    assert!(
        right.session.residency().unwrap().programs > right_programs_before,
        "import retains the left installation, even with the same code installed on the right"
    );
    assert_eq!(
        right
            .session
            .current_binding_in(right_scope, "held")
            .as_ref(),
        Some(&right_binding)
    );
    assert_eq!(
        right
            .session
            .public_visibility_snapshot_in(right_scope)
            .unwrap(),
        right_visibility_before,
        "native instance custody does not publish source bindings"
    );
    drop(left_checked);
    drop(left);

    let after = right
        .session
        .render_retained_preview(&imported, 64)
        .expect("right can render the imported custody");
    assert_eq!(before, after, "the value round-trips byte-for-byte");
    assert_eq!(after, "999999");

    // There are no declaration-binding imports to retain after releasing the
    // transferred value. The receiver's independently installed binding survives.
    drop(imported);
    assert_eq!(right.session.value_handle_count(), right_handles_before);
    assert_eq!(
        right
            .session
            .current_binding_in(right_scope, "held")
            .as_ref(),
        Some(&right_binding)
    );
}

#[test]
fn root_installation_checks_the_original_source_gate_before_mutation() {
    use tidepool_runtime::session::{SourceAdmissionError, SourceAdmissionPhase};

    let mut notebook = Notebook::new();
    let expression = notebook.prepare_expression("1 + (2 :: Int)");
    notebook.expression(&expression);
    let before = notebook.session.residency();
    let original_scope = notebook.source.scope();
    let _fence = notebook
        .source
        .source_admission()
        .fence()
        .expect("close only the original source gate");

    let error = notebook
        .source_action(|session, _| {
            session.run_with_sites("closed_original_source", expression.code())
        })
        .expect_err("an open ROOT receiver cannot replace the original source authority");
    assert!(
        matches!(
            error,
            ResidentError::Session(SessionError::SourceAdmission(SourceAdmissionError::Closed {
                scope,
                phase: SourceAdmissionPhase::Fenced { .. },
            })) if scope == original_scope
        ),
        "{error:?}"
    );
    assert_eq!(notebook.session.residency(), before);
}

/// Observe the actual major collections. The first turn may introduce a
/// whole support library. Later turns must return to precisely the same
/// programs, roots, descriptors, native entry rows and live heap size.
fn repeated_turns(notebook: &mut Notebook, rounds: usize, mut turn: impl FnMut(&mut Notebook)) {
    let mut completed = notebook.session.heap_stats().map_or(0, |s| s.gc_count);
    let mut collected = None;
    let mut boundaries = 0;
    for i in 0..rounds {
        turn(notebook);
        let heap = notebook.session.heap_stats().unwrap();
        let counts = notebook.session.residency().unwrap();
        assert_eq!(counts.programs as u64, heap.fragments);
        if heap.gc_count > completed {
            let now = (counts, heap.live_bytes);
            if let Some(previous) = collected {
                assert_eq!(now, previous, "the live set grew at turn {i}");
            }
            collected = Some(now);
            completed = heap.gc_count;
            boundaries += 1;
        }
        if let Some((live, _)) = collected {
            // At most one uncollected window can be outstanding. These
            // fixtures install a fresh target but reuse the support library.
            assert!(counts.programs < live.programs + 32, "turn {i}: {counts:?}");
        }
    }
    assert!(
        boundaries >= 2,
        "only {boundaries} collection boundaries across {rounds} turns"
    );
}

#[test]
fn prepared_session_residency_stays_bounded_across_many_turns() {
    let mut notebook = Notebook::new();
    let expression = notebook.prepare_expression("1 + (2 :: Int)");
    repeated_turns(&mut notebook, 20, |notebook| {
        notebook.expression(&expression)
    });

    // Reading a prior binding requires the checked turn's exact import
    // owners. Every readback must both find and evaluate the retained value.
    let checked = notebook.checked();
    checked.bind(&mut notebook.session, "x <- pure (1 :: Int)");
    repeated_turns(&mut notebook, 12, |notebook| {
        let outcome = checked.run_discarded_expression(
            &mut notebook.session,
            "if x + (2 :: Int) == 3 then pure () else error \"wrong result\"",
            "",
        );
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    });
}

#[test]
fn reusable_failed_turns_retire_unreachable_installations() {
    use tidepool_codegen::{
        host_fns::RuntimeError, machine::MachineDisposition, prepared_program::ExecutionError,
    };
    use tidepool_runtime::session::PreparedRuntimeError;

    let mut notebook = Notebook::new();
    let failure = notebook.prepare_expression("error \"boom\" :: Int");
    repeated_turns(&mut notebook, 12, |notebook| {
        let error = notebook
            .source_action(|session, _| session.run_with_sites("reusable_failure", failure.code()))
            .unwrap_err();
        let ResidentError::Prepared(PreparedRuntimeError::Run(ExecutionError::Runtime(failure))) =
            error
        else {
            panic!("unexpected rejection {error:?}")
        };
        assert_eq!(
            failure.cause,
            RuntimeError::RaisedExceptionMessage("boom".into())
        );
        assert_eq!(failure.disposition, MachineDisposition::Reusable);
        assert_eq!(
            notebook.session.machine_disposition(),
            Some(MachineDisposition::Reusable)
        );
    });
    let success = notebook.prepare_expression("2 + (2 :: Int)");
    notebook.expression(&success);
}

/// Force the spine before binding it. An unforced list would retain only
/// the small thunk, leaving the byte-pressure trigger untested.
#[test]
fn prepared_session_large_promotion_triggers_an_early_major_collection() {
    let mut notebook = Notebook::new();
    let expression = notebook.prepare_expression("1 + (2 :: Int)");
    notebook.expression(&expression);
    let checked = notebook.checked();
    let before = notebook.session.heap_stats().unwrap();
    checked.bind(
        &mut notebook.session,
        "xs <- (let ys = [1..200000 :: Int] in seq (length ys) (pure ys))",
    );
    let after = notebook.session.heap_stats().unwrap();
    assert!(after.gc_count > before.gc_count);
    assert!(after.live_bytes >= before.live_bytes + 1024 * 1024);
}

#[test]
fn rust_session_var_id_matches_extract_minted_bound_binder_var_id() {
    let mut notebook = Notebook::new();
    let checked = notebook.checked();
    let binder = checked.bind(&mut notebook.session, "parityVal <- pure (1 :: Int)");
    let expected = tidepool_codegen::prepared_program::session_var_id(&binder.module, &binder.name);
    assert_eq!(
        expected, binder.var_id,
        "Rust-minted session_var_id({:?}, {:?}) = 0x{expected:016x} does not match \
         the extract-minted BoundBinder.var_id 0x{:016x}",
        binder.module, binder.name, binder.var_id
    );
}

#[test]
fn resident_turn_carries_worker_certified_import_owners() {
    let mut notebook = Notebook::new();

    let checked = notebook.checked();
    for text in [
        "source <- pure (1 :: Int)",
        "certified <- pure (source + 1)",
    ] {
        let (bound, compiled, reservation) = checked.compile(&mut notebook.session, text, "");
        let [binder] = bound.as_slice() else {
            panic!("checked bind owns one binder");
        };
        let certification = compiled.certification().expect("checked turn is certified");
        assert_eq!(
            certification
                .original_output()
                .unwrap()
                .pending_imports()
                .len(),
            compiled.prepared().globals().len()
        );
        if binder.name == "certified" {
            assert!(
                !compiled.prepared().globals().is_empty(),
                "second checked turn retains the first value"
            );
        }
        let outcome = run_checked_turn(
            &mut notebook.session,
            &checked.source,
            &reservation,
            &compiled,
            &bound,
        )
        .expect("checked certified turn runs");
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        assert_eq!(
            reservation
                .prefix()
                .snapshot()
                .compiler_prefix()
                .next_item(),
            1
        );
    }
}

#[test]
fn host_carrier_mounts_json_and_text_payloads_from_one_compile_each() {
    let mut notebook = Notebook::new();
    let checked = notebook.checked();
    let imports = "qualified Data.Text as TidepoolHostText\n\
        qualified Data.Text.Internal as TidepoolHostTextInternal\n\
        qualified GHC.Exts as TidepoolHostExts\n";
    let json_anchor = "object [\"anchor\" .= toJSON [Aeson.String \"\", Aeson.Number (Aeson.scientific 0 0), Aeson.Bool True, Aeson.Null]]";
    let carrier_a = checked.host_carrier(
        &mut notebook.session,
        "carriedA",
        HostBindingType::JSON_VALUE,
        json_anchor,
        imports,
    );
    let binder_a = checked.mount(
        &mut notebook.session,
        &carrier_a,
        HostPayload::Json(&serde_json::json!({"tag": "A"})),
    );
    // Each new binding receives its own issued interface. Reusing JSON keeps
    // the same native constructor prototype, without recompiling that anchor.
    let carrier_b = checked.host_carrier(
        &mut notebook.session,
        "carriedB",
        HostBindingType::JSON_VALUE,
        json_anchor,
        imports,
    );
    let binder_b = checked.mount(
        &mut notebook.session,
        &carrier_b,
        HostPayload::Json(&serde_json::json!({"tag": "B"})),
    );
    assert_ne!(binder_a.module, binder_b.module);
    let text_carrier = checked.host_carrier(&mut notebook.session, "carriedText", HostBindingType::TEXT,
        "case TidepoolHostExts.noinline (TidepoolHostText.pack \"\") of TidepoolHostTextInternal.Text bytes offset length -> TidepoolHostTextInternal.Text bytes offset length", imports);
    let binder_text = checked.mount(
        &mut notebook.session,
        &text_carrier,
        HostPayload::Text("hello-carrier-text"),
    );
    let visible = notebook
        .session
        .public_visibility_snapshot_in(checked.execution.private_scope())
        .unwrap();
    for binder in [&binder_a, &binder_b, &binder_text] {
        assert!(visible
            .bindings()
            .iter()
            .any(|(name, id)| name == &binder.name
                && *id == tidepool_repr::SessionVarId::from_extract(binder.var_id)));
    }
    let outcome = checked.run_discarded_expression(
        &mut notebook.session,
        "case (carriedA, carriedB, carriedText) of \
         { (Aeson.Object a, Aeson.Object b, TidepoolHostTextInternal.Text _ _ _) -> \
         if Map.lookup \"tag\" a == Just (Aeson.String \"A\") \
            && Map.lookup \"tag\" b == Just (Aeson.String \"B\") \
            && carriedText == TidepoolHostText.pack \"hello-carrier-text\" \
         then pure () else error \"carrier payload mismatch\"; \
         _ -> error \"carrier constructor mismatch\" }",
        imports,
    );
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
}

#[test]
fn retired_carrier_execution_rejects_deferred_declaration_use() {
    use tidepool_runtime::session::SourceAdmissionError;

    let mut notebook = Notebook::new();
    let checked = notebook.checked();
    let session = &mut notebook.session;
    let carrier = checked.json_carrier(session, "capturedCarrier");
    checked.mount(
        session,
        &carrier,
        HostPayload::Json(&serde_json::json!({"tag": "captured"})),
    );
    let duplicate = checked.rejected_mount(
        session,
        &carrier,
        HostPayload::Json(&serde_json::json!({"tag": "replacement"})),
    );
    assert!(
        matches!(
            duplicate,
            ResidentError::Session(SessionError::WorldCellPublicationBaseStale)
        ),
        "{duplicate:?}"
    );

    checked.adopt_declaration(session, "capturedUse = capturedCarrier", "");
    let read = r#"if capturedUse == object ["tag" .= Aeson.String "captured"]
                   then pure () else error "declaration lost its captured carrier""#;
    assert!(matches!(
        checked.run_discarded_expression(session, read, ""),
        ResidentOutcome::Completed { .. }
    ));

    // A compiled read keeps its original reservation. Losing the private
    // target before installation must leave that reservation unadvanced.
    let (bound, compiled, reservation) = checked.compile(session, read, "");
    assert!(bound.is_empty());
    let before = reservation.prefix().snapshot();
    let private = checked.execution.private_scope();
    let retired = session.retire_scope(private);
    assert_eq!(retired.scopes_retired, 1);
    assert_eq!(retired.bindings_retired, 1);
    assert!(session
        .current_binding_in(private, "capturedCarrier")
        .is_none());
    let residency = session.residency();
    let error = run_checked_turn(session, &checked.source, &reservation, &compiled, &bound)
        .expect_err("a retired target cannot execute even a previously checked read");
    assert!(
        matches!(
            error,
            ResidentError::Session(SessionError::SourceAdmission(
                SourceAdmissionError::MissingTargetLease { scope }
            )) if scope == private
        ),
        "{error:?}"
    );
    assert!(Arc::ptr_eq(&before, &reservation.prefix().snapshot()));
    assert_eq!(session.residency(), residency);
}

#[test]
fn failed_carrier_mount_leaves_world_and_visible_bindings_unchanged() {
    let mut notebook = Notebook::new();
    let checked = notebook.checked();
    let session = &mut notebook.session;
    let carrier = checked.json_carrier(session, "unmountable");
    let (reservation, binder) = carrier.checked_binding().unwrap();
    let mut missing_root = binder.clone();
    missing_root.root_head = None;
    let mut wrong_root = binder.clone();
    wrong_root
        .root_head
        .as_mut()
        .unwrap()
        .symbol
        .unit
        .push_str("-foreign");
    for invalid in [missing_root, wrong_root] {
        let step = session
            .checked_step(reservation.prefix(), reservation.item())
            .unwrap();
        let Err(error) = HostCarrier::from_checked(
            reservation.clone(),
            invalid,
            carrier.code(),
            HostBindingType::JSON_VALUE,
            step,
        ) else {
            panic!("edited checked binder must be refused");
        };
        assert!(
            matches!(
                error,
                ResidentError::Session(SessionError::Compile(
                    tidepool_toolchain::CompileError::ExtractFailed(_)
                ))
            ),
            "{error:?}"
        );
    }
    let code = carrier.code();
    assert!(code.certification().is_some());
    assert!(matches!(
        CompiledTurn::from_prepared(
            Arc::new(code.prepared().clone()),
            tidepool_repr::DataConTable::new(),
            Default::default(),
            code.sites().to_vec(),
        ),
        Err(tidepool_toolchain::CompileError::ReadError(
            tidepool_repr::serial::ReadError::ConstructorMetadata(_)
        ))
    ));

    let before = reservation.prefix().snapshot();
    let error = checked.rejected_mount(
        session,
        &carrier,
        HostPayload::Text("wrong nominal payload"),
    );
    assert!(
        matches!(error, ResidentError::UnsupportedCheckedTurn),
        "{error:?}"
    );
    assert!(Arc::ptr_eq(&before, &reservation.prefix().snapshot()));
    assert!(session
        .current_binding_in(checked.execution.private_scope(), "unmountable")
        .is_none());

    // The original reservation is still good for its actual payload.
    let accepted = checked.mount(
        session,
        &carrier,
        HostPayload::Json(&serde_json::json!({"tag": "accepted"})),
    );
    let visible = session
        .current_binding_in(checked.execution.private_scope(), &accepted.name)
        .unwrap();
    assert_eq!(
        visible.0,
        tidepool_repr::SessionVarId::from_extract(accepted.var_id)
    );
}

#[test]
fn reopening_session_root_rejects_prior_carrier_reservation() {
    let root = tempfile::tempdir().expect("session root");
    let id = tidepool_repr::SessionId(1);
    let prior = {
        let mut old = CheckedIncarnation::open(id, root.path());
        old.checked.json_carrier(&mut old.session, "carried")
    };
    let mut current = CheckedIncarnation::open(id, root.path());
    let fresh = current
        .checked
        .json_carrier(&mut current.session, "carried");
    let (_, old_binder) = prior.checked_binding().unwrap();
    let (admission, new_binder) = fresh.checked_binding().unwrap();
    let interface = root.path().join(
        tidepool_repr::SessionModule::val(admission.value_generation().unwrap()).relative_hi_path(),
    );
    assert_eq!(old_binder.var_id, new_binder.var_id);
    assert_eq!(old_binder.module, new_binder.module);

    // Same path, session ID, name and generation. Only the new machine's
    // own reservation can advance its World.
    let error = current.checked.rejected_mount(
        &mut current.session,
        &prior,
        HostPayload::Json(&serde_json::json!({"who": "old"})),
    );
    assert!(
        matches!(
            error,
            ResidentError::Session(SessionError::StaleStagedDeclaration)
        ),
        "{error:?}"
    );
    assert!(
        !interface.try_exists().unwrap(),
        "the refused reservation must not leave a staged value interface"
    );
    current.checked.mount(
        &mut current.session,
        &fresh,
        HostPayload::Json(&serde_json::json!({"who": "new"})),
    );
    assert!(std::fs::metadata(&interface).unwrap().len() > 0);
    let outcome = current.run_discarded_expression(
        r#"if carried == object ["who" .= Aeson.String "new"]
           then pure () else error "stale payload""#,
    );
    assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
}

/// Measure admission of a read at 10 and 200 accumulated checked bindings.
/// Execute each read before the next mount so the compiler sees a warm World.
#[test]
#[ignore]
fn checked_carrier_growth_admission_compile_time() {
    let root = tempfile::tempdir().expect("session root");
    let mut incarnation = CheckedIncarnation::open(tidepool_repr::SessionId(1), root.path());
    for i in 1..=200usize {
        let name = format!("carried{i}");
        incarnation.mount_json(&name, &serde_json::json!({"tag": i}));
        let read = format!("seq {name} (pure ())");
        let start = std::time::Instant::now();
        let (bound, compiled, reservation) =
            incarnation
                .checked
                .compile(&mut incarnation.session, &read, "");
        let elapsed = start.elapsed();
        assert!(bound.is_empty());
        let outcome = run_checked_turn(
            &mut incarnation.session,
            &incarnation.checked.source,
            &reservation,
            &compiled,
            &bound,
        )
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        if matches!(i, 10 | 200) {
            eprintln!(
                "checked_carrier_growth_admission_compile_time bindings={i} wall_ms={}",
                elapsed.as_millis()
            );
        }
    }
}

/// Independent session issuers may reuse a module generation at the same disk
/// root. Their accepted values and compiler Worlds must remain disjoint.
struct CheckedIncarnation {
    session: FixtureSession,
    checked: CheckedExecution,
}

impl CheckedIncarnation {
    fn open(id: tidepool_repr::SessionId, root: &Path) -> Self {
        eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[]).expect("materialize effect surface");
        let mut include = effects.include_paths().to_vec();
        let lib = SessionLib::open(id, root)
            .expect("open decl plane")
            .with_validation_include(vec![eval_harness::prelude_path()]);
        include.push(lib.include_dir().to_path_buf());
        let mut session = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let checked =
            CheckedExecution::start(&mut session, &include, effects.preamble(), effects.row());
        Self { session, checked }
    }

    fn mount_json(&mut self, name: &str, value: &serde_json::Value) -> BoundBinder {
        let carrier = self.checked.json_carrier(&mut self.session, name);
        self.checked
            .mount(&mut self.session, &carrier, HostPayload::Json(value))
    }

    fn run_discarded_expression(&mut self, source: &str) -> ResidentOutcome {
        self.checked
            .run_discarded_expression(&mut self.session, source, "")
    }
}

#[test]
fn different_incarnations_sharing_one_root_do_not_cross_read_same_named_generations() {
    let root = tempfile::tempdir().expect("shared session root");
    let mut first = CheckedIncarnation::open(tidepool_repr::SessionId(910_001), root.path());
    let first_binder = first.mount_json("carried", &serde_json::json!({"who": "first"}));
    let mut second = CheckedIncarnation::open(tidepool_repr::SessionId(910_002), root.path());
    let second_binder = second.mount_json("carried", &serde_json::json!({"who": "second"}));
    assert_eq!(
        first_binder.module, second_binder.module,
        "independent issuers exercise the same module name with different values"
    );
    assert_eq!(first_binder.name, second_binder.name);
    for _ in 0..2 {
        let outcome = second.run_discarded_expression(
            "case carried of { Aeson.Object o -> \
         if Map.lookup \"who\" o == Just (Aeson.String \"second\") \
         then pure () else error \"cross-incarnation payload mismatch\"; \
         _ -> error \"cross-incarnation constructor mismatch\" }",
        );
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        let outcome = first.run_discarded_expression("case carried of { Aeson.Object o -> if Map.lookup \"who\" o == Just (Aeson.String \"first\") then pure () else error \"first incarnation payload mismatch\"; _ -> error \"first constructor mismatch\" }");
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
    }
}

/// Fifty distinct issued interfaces share one native JSON constructor prototype.
/// Two separately checked readbacks must retain every ordered accepted value.
#[test]
fn fifty_accumulated_session_bindings_read_back_correctly_across_repeat_compiles() {
    let root = tempfile::tempdir().expect("session root");
    let mut incarnation = CheckedIncarnation::open(tidepool_repr::SessionId(920_001), root.path());

    const COUNT: usize = 50;
    let mut names = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let name = format!("carried{i}");
        incarnation.mount_json(&name, &serde_json::json!({"tag": i}));
        names.push(name);
    }

    let read_back_expr = format!(
        "if [ v | Aeson.Object o <- [{}], Just v <- [Map.lookup \"tag\" o] ] \
         == map toJSON ([0..{}] :: [Int]) \
         then pure () else error \"accumulated carrier payload order mismatch\"",
        names.join(", "),
        COUNT - 1
    );

    for attempt in 0..2 {
        let outcome = incarnation.run_discarded_expression(&read_back_expr);
        assert!(
            matches!(outcome, ResidentOutcome::Completed { .. }),
            "attempt {attempt}: all 50 ordered payload assertions must complete: {outcome:?}"
        );
    }
}

#[test]
fn closing_one_realm_notifies_exact_retirement_and_preserves_sibling() {
    use std::sync::Mutex;
    use tidepool_codegen::suspension::RealmId;
    use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
    use tidepool_runtime::session::{ResidentContinuationEvent, SourceAdmissionError};

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Event {
        Retired(String, Result<(), SourceAdmissionError>),
        Dropped(usize, Result<(), SourceAdmissionError>),
    }
    struct FrameOwner {
        slot: usize,
        source: Arc<RuntimeLexicalScopeLease>,
        events: Arc<Mutex<Vec<Event>>>,
    }
    impl Drop for FrameOwner {
        fn drop(&mut self) {
            let read = self.source.validate_lexical_issuer();
            self.events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(Event::Dropped(self.slot, read));
        }
    }
    #[derive(Debug)]
    struct ObserverPanic;

    for panic_first in [false, true] {
        let mut notebook = Notebook::with_effects(&[tidepool_mcp::console_decl()]);
        let closed_realm = RealmId::fresh();
        let sibling_realm = RealmId::fresh();
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut checked_owners = Vec::new();
        let mut reservations = Vec::new();
        let mut holes = Vec::new();
        let mut owners = Vec::new();
        for (slot, realm) in [closed_realm, sibling_realm, closed_realm]
            .into_iter()
            .enumerate()
        {
            let checked = notebook.checked();
            let context = notebook.session.run_context();
            notebook
                .session
                .set_actor_execution(
                    tidepool_runtime::session::SessionRunContext {
                        resource_scope: realm,
                        ..context
                    },
                    EffectRunPolicy::SuspendAll,
                    LivePayloadPolicy::HASKELL_EFFECT_VALUE,
                )
                .unwrap();
            let (bound, compiled, reservation) = checked.compile(
                &mut notebook.session,
                "say \"pause\" >> pure (42 :: Int)",
                "",
            );
            assert!(
                bound.is_empty(),
                "expression must not capture a value binder"
            );
            let outcome = run_checked_turn(
                &mut notebook.session,
                &checked.source,
                &reservation,
                &compiled,
                &bound,
            )
            .unwrap();
            let ResidentOutcome::Suspended { hole, .. } = outcome else {
                panic!("actual checked Console frame must park");
            };
            let owner = Arc::new(FrameOwner {
                slot,
                source: checked.source.clone(),
                events: events.clone(),
            });
            owners.push(Arc::downgrade(&owner));
            notebook
                .session
                .retain_continuation_resource_owner(&hole, owner)
                .unwrap();
            assert_eq!(notebook.session.parked_realm(&hole), Some(realm));
            assert_eq!(
                reservation
                    .prefix()
                    .snapshot()
                    .compiler_prefix()
                    .next_item(),
                0
            );
            holes.push(hole);
            reservations.push(reservation);
            checked_owners.push(checked);
        }
        assert_eq!(notebook.session.parked_count(), 3);
        assert_eq!(notebook.session.stowed_roots_count(), 3);
        assert_eq!(notebook.session.close_realm(RealmId::ROOT), (0, 0));
        assert_eq!(notebook.session.parked_holes().len(), 3);
        assert!(events.lock().unwrap().is_empty());
        assert!(owners.iter().all(|owner| owner.strong_count() == 1));

        let observed = events.clone();
        let read_source = notebook.source.clone();
        let first = holes[0].cont_id().to_owned();
        let observer: Arc<dyn Fn(ResidentContinuationEvent) + Send + Sync> =
            Arc::new(move |event| {
                if let ResidentContinuationEvent::Retired(name) = event {
                    let read = read_source.validate_lexical_issuer();
                    observed
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(Event::Retired(name.clone(), read));
                    if panic_first && name == first {
                        std::panic::panic_any(ObserverPanic);
                    }
                }
            });
        let restored_events = Arc::new(Mutex::new(Vec::new()));
        let restored_observed = restored_events.clone();
        let previous: Arc<dyn Fn(ResidentContinuationEvent) + Send + Sync> =
            Arc::new(move |event| {
                restored_observed
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(event);
            });
        notebook
            .session
            .with_continuation_observer(previous, |session| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session.with_continuation_observer(observer, |session| {
                        session.close_realm(closed_realm)
                    })
                }));

                // Observe native and metadata identity before any cleanup entry.
                let metadata = session
                    .parked_holes()
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                let native = session.parked_count();
                let roots = session.stowed_roots_count();
                let realms = holes
                    .iter()
                    .map(|hole| session.parked_realm(hole))
                    .collect::<Vec<_>>();
                let owner_counts = owners
                    .iter()
                    .map(|owner| owner.strong_count())
                    .collect::<Vec<_>>();
                eprintln!(
                    "REALM_RECONCILIATION_HISTORY {}",
                    serde_json::json!({
                        "history": if panic_first { "first-observer-panic" } else { "normal" },
                        "metadata": metadata,
                        "native_frames": native,
                        "stowed_roots": roots,
                        "owner_counts": owner_counts,
                        "panicked": result.is_err(),
                        "returned_counts": result.as_ref().ok(),
                    })
                );
                if panic_first {
                    assert!(result
                        .expect_err("the first observer must panic")
                        .is::<ObserverPanic>());
                } else {
                    let counts = result.expect("normal close must return its native counts");
                    assert_eq!(counts, (2, 0), "two frames and no realm-owned handles");
                }
                assert_eq!(metadata, [holes[1].cont_id()]);
                assert_eq!(native, 1);
                assert_eq!(roots, 1);
                assert_eq!(realms, [None, Some(sibling_realm), None]);
                assert_eq!(owner_counts, [0, 1, 0]);
                let recorded = events.lock().unwrap().clone();
                if panic_first {
                    assert_eq!(
                        recorded
                            .iter()
                            .filter(|event| matches!(event, Event::Retired(_, _)))
                            .count(),
                        1
                    );
                    assert_eq!(
                        recorded.first(),
                        Some(&Event::Retired(holes[0].cont_id().to_owned(), Ok(())))
                    );
                    for slot in [0, 2] {
                        assert_eq!(
                            recorded
                                .iter()
                                .filter(|event| **event == Event::Dropped(slot, Ok(())))
                                .count(),
                            1
                        );
                    }
                    assert_eq!(
                        recorded.len(),
                        3,
                        "unvisited notifications are not delivered"
                    );
                } else {
                    assert_eq!(
                        recorded,
                        vec![
                            Event::Retired(holes[0].cont_id().to_owned(), Ok(())),
                            Event::Dropped(0, Ok(())),
                            Event::Retired(holes[2].cont_id().to_owned(), Ok(())),
                            Event::Dropped(2, Ok(())),
                        ]
                    );
                }
                assert_eq!(session.close_realm(closed_realm), (0, 0));
                assert_eq!(
                    *events.lock().unwrap(),
                    recorded,
                    "already-empty close has no host effects"
                );
                let outcome = source_action(session, &checked_owners[1].source, |session, _| {
                    session.resume_classified(holes[1].clone(), ())
                })
                .unwrap();
                assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
                assert_eq!(
                    *restored_events.lock().unwrap(),
                    [ResidentContinuationEvent::Retired(
                        holes[1].cont_id().to_owned()
                    )]
                );
                assert_eq!(
                    reservations[1]
                        .prefix()
                        .snapshot()
                        .compiler_prefix()
                        .next_item(),
                    1
                );
                drop(outcome);
                assert_eq!(owners[1].strong_count(), 0);
                assert_eq!(
                    events.lock().unwrap().last(),
                    Some(&Event::Dropped(1, Ok(())))
                );
                assert_eq!(session.parked_count(), 0);
                assert!(session.parked_holes().is_empty());
            });
    }
}
