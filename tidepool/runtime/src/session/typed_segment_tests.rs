//! Semantic observations through admitted compilation, native execution and publication.

use super::*;
use crate::session::resident::world_cell_test_support::{
    bootstrap_world_for, bootstrap_world_from_original_for, fixture_cell_recipe,
    plan_fixture_specification_for, source_action_with_original, InputRecipe,
};
use std::collections::BTreeSet;
use tidepool_bridge_derive::FromHaskell;
use tidepool_effect::dispatch::{EffectContext, EffectHandler, Response};
use tidepool_effect::EffectError;
use tidepool_toolchain::artifact_inventory::{ArtifactKind, NativeGroupKey};

#[path = "staged_world_acceptance_tests.rs"]
mod staged_world_acceptance;

#[path = "world_scaffold_diagnostic_tests.rs"]
mod scaffold_diagnostics;

#[derive(FromHaskell)]
enum ProbeRequest {
    #[haskell(name = "Print")]
    Print(String),
}

struct ProbeHandler {
    trace: Arc<CaptureMutex<Vec<i64>>>,
    raw_result: Option<Arc<CaptureMutex<Vec<String>>>>,
    compiler_counts: Arc<CaptureMutex<Vec<u64>>>,
    cancel_after_record: Arc<CaptureMutex<Option<Arc<std::sync::atomic::AtomicBool>>>>,
}

impl EffectHandler<QuietOutput> for ProbeHandler {
    type Request = ProbeRequest;

    fn handle(
        &mut self,
        request: ProbeRequest,
        cx: &EffectContext<'_, QuietOutput>,
    ) -> Result<Response, EffectError> {
        let ProbeRequest::Print(value) = request;
        if let Some(result) = &self.raw_result {
            result.lock().push(value);
        } else {
            self.trace
                .lock()
                .push(value.parse().expect("recorded decimal Int"));
        }
        self.compiler_counts
            .lock()
            .push(tidepool_extract_cmd::extract_spawn_count());
        if let Some(cancel) = self.cancel_after_record.lock().take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        cx.respond(())
    }

    fn prepare(
        &mut self,
        request: ProbeRequest,
        cx: &EffectContext<'_, QuietOutput>,
    ) -> Result<tidepool_effect::dispatch::EffectDispatch, EffectError> {
        if matches!(&request, ProbeRequest::Print(value) if value == "-2147483647") {
            Ok(tidepool_effect::dispatch::EffectDispatch::Unhandled)
        } else {
            self.handle(request, cx)
                .map(tidepool_effect::dispatch::EffectDispatch::Immediate)
        }
    }
}

type ProbeSession = ScaleSession<frunk::HList!(ProbeHandler)>;

struct SemanticSession {
    resident: ProbeSession,
    public: ScopeId,
    public_source: Arc<crate::session::RuntimeLexicalScopeLease>,
    recipe: InputRecipe,
    trace: Arc<CaptureMutex<Vec<i64>>>,
    compiler_counts: Arc<CaptureMutex<Vec<u64>>>,
    history_compiler_census: Option<(u64, Vec<CompilerModeObservation>)>,
    cancel_after_record: Arc<CaptureMutex<Option<Arc<std::sync::atomic::AtomicBool>>>>,
    effects: TestEffectSurface,
    recovery: Option<crate::session::recovery_test_fixture::RecoveryFixture>,
    _root: tempfile::TempDir,
}

fn semantic_recovery_owner() -> RecoveryPublicOwner {
    RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/semantic-history").unwrap(),
        1,
    )
    .unwrap()
}

impl SemanticSession {
    fn new() -> Self {
        Self::with_raw_result(None)
    }

    fn with_raw_result(raw_result: Option<Arc<CaptureMutex<Vec<String>>>>) -> Self {
        Self::with_raw_result_and_recovery(raw_result, false)
    }

    fn durable() -> Self {
        Self::with_raw_result_and_recovery(None, true)
    }

    fn with_raw_result_and_recovery(
        raw_result: Option<Arc<CaptureMutex<Vec<String>>>>,
        durable: bool,
    ) -> Self {
        tidepool_testing::eval_harness::require_extract();
        let root = tidepool_toolchain::artifacts::compiler_scratch_directory().unwrap();
        std::fs::create_dir(root.path().join("support")).unwrap();
        std::fs::write(
            root.path().join("support/SegmentProbeSupport.hs"),
            include_str!("fixtures/typed-segment-probe-support.hs"),
        )
        .unwrap();
        let effects = TestEffectSurface::with_options(
            &[tidepool_mcp::console_decl()],
            tidepool_testing::effect_surface::TestEffectSurfaceOptions {
                row_args: tidepool_mcp::RowArgs::default().importing(["SegmentProbeSupport"]),
                ..Default::default()
            },
        )
        .unwrap();
        let mut includes = effects.include_paths().to_vec();
        includes.push(root.path().join("support"));
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            includes,
        );
        let mut lib = SessionLib::open(
            SessionId(1010),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        let recovery = durable.then(|| {
            let recovery =
                crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
            tidepool_testing::with_settlement(|settlement| {
                recovery.attach_root(&mut lib, settlement)
            })
            .unwrap();
            recovery
        });
        let trace = Arc::new(CaptureMutex::new(Vec::new()));
        let compiler_counts = Arc::new(CaptureMutex::new(Vec::new()));
        let cancel_after_record = Arc::new(CaptureMutex::new(None));
        let mut resident = ResidentSession::unbootstrapped(
            frunk::hlist![ProbeHandler {
                trace: trace.clone(),
                raw_result,
                compiler_counts: compiler_counts.clone(),
                cancel_after_record: cancel_after_record.clone()
            }],
            QuietOutput,
            1024 * 1024,
            Some(lib),
        );
        assert_eq!(
            resident.effect_policy(),
            tidepool_effect::EffectRunPolicy::HandleOrSuspend
        );
        let public_source = resident.mint_notebook_scope_with_lease(None).unwrap();
        let public = public_source.scope();
        if recovery.is_some() {
            assert!(matches!(
                resident
                    .initialize_durable_public_scope(semantic_recovery_owner(), public)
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
        bootstrap_world_for(&mut resident, &recipe, &public_source);
        Self {
            resident,
            public,
            public_source,
            recipe,
            trace,
            compiler_counts,
            history_compiler_census: None,
            cancel_after_record,
            effects,
            recovery,
            _root: root,
        }
    }

    fn execute(
        &mut self,
        label: &str,
        source: &str,
        declarations: usize,
    ) -> Result<Duration, ResidentError> {
        self.execute_observed(
            label,
            source,
            CellDeclarationExpectation::Total(declarations),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |_| {},
        )
        .map(|(elapsed, _)| elapsed)
    }

    fn observed(&self) -> Vec<i64> {
        self.trace.lock().clone()
    }

    fn observe_compiler_work<T>(&mut self, action: impl FnOnce(&mut Self) -> T) -> T {
        let submissions_before = tidepool_extract_cmd::extract_spawn_count();
        let (result, requests) = with_compiler_mode_capture(|| action(self));
        assert_eq!(
            requests.len() as u64,
            tidepool_extract_cmd::extract_spawn_count() - submissions_before,
            "every physical compiler submission must have a typed request observation"
        );
        self.history_compiler_census = Some((submissions_before, requests));
        result
    }

    fn execute_history(
        &mut self,
        label: &str,
        history: &RenderedHistory,
    ) -> Result<Duration, ResidentError> {
        self.observe_compiler_work(|session| {
            session.execute_observed(
                label,
                &history.cell,
                CellDeclarationExpectation::CapturedAt {
                    name: "historyCaptured",
                    line: history.declaration_line,
                },
                SemanticChecks::None,
                &SourceImports::new(),
                None,
                |_| {},
            )
        })
        .map(|(elapsed, _)| elapsed)
    }

    fn assert_no_compiler_since_last_effect(&self) {
        assert_eq!(
            self.compiler_counts.lock().last().copied(),
            Some(tidepool_extract_cmd::extract_spawn_count()),
            "execution after an effect must consume the complete admitted program"
        );
    }

    fn assert_only_publication_join_since_last_effect(&self) {
        let (submissions_before, requests) = self
            .history_compiler_census
            .as_ref()
            .expect("history retains its complete typed request census");
        assert_eq!(
            requests.len() as u64,
            tidepool_extract_cmd::extract_spawn_count() - *submissions_before,
            "no unobserved compiler request may follow history completion"
        );
        let effect_submission = self
            .compiler_counts
            .lock()
            .last()
            .copied()
            .expect("history executes its fixed final observation");
        let index = usize::try_from(effect_submission - *submissions_before).unwrap();
        let following = &requests[index..];
        let published = self
            .resident
            .public_visibility_snapshot_in(self.public)
            .unwrap();
        eprintln!(
            "typed-segment-history-compiler-census before_effect={index} total={} post_effect={following:?} published_generation={}",
            requests.len(),
            published.declaration_tip.0,
        );
        assert!(
            following.len() <= 1,
            "only the accepted public declaration join may follow the last effect: {following:?}"
        );
        if let [join] = following {
            assert!(
                join.is_publication_join(published.declaration_tip.0),
                "post-effect work must certify the exact published interface: {join:?}"
            );
        }
    }
}

#[derive(Clone, Copy)]
enum SemanticChecks {
    None,
    Resident,
    Shape(super::SegmentWorkShape),
    NativeEntries,
    ItemOrder { future_item: usize },
}

impl SemanticSession {
    fn execute_observed(
        &mut self,
        label: &str,
        source: &str,
        declarations: CellDeclarationExpectation,
        checks: SemanticChecks,
        imports: &SourceImports,
        preamble: Option<&str>,
        observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
    ) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError> {
        execute_semantic_cell(
            &mut self.resident,
            &self.public_source,
            None,
            &self.recipe,
            self.recovery.as_ref().map(|_| semantic_recovery_owner()),
            label,
            source,
            declarations,
            checks,
            imports,
            preamble,
            observe,
        )
    }
}

fn semantic_plan_error(error: crate::session::WorldInspectionError) -> ResidentError {
    match error {
        crate::session::WorldInspectionError::Runtime(crate::RuntimeError::Compile(error)) => {
            crate::session::SessionError::Compile(error).into()
        }
        crate::session::WorldInspectionError::Runtime(error) => ResidentError::Run(error),
        other => panic!("semantic fixture World observation failed: {other:?}"),
    }
}

fn execute_semantic_cell(
    resident: &mut ProbeSession,
    public_source: &Arc<crate::session::RuntimeLexicalScopeLease>,
    original_source: Option<Arc<crate::session::RuntimeOriginalSource>>,
    recipe: &InputRecipe,
    durable_owner: Option<RecoveryPublicOwner>,
    label: &str,
    source: &str,
    declarations: CellDeclarationExpectation,
    checks: SemanticChecks,
    imports: &SourceImports,
    preamble: Option<&str>,
    observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError> {
    let started = Instant::now();
    let public = public_source.scope();
    let original = original_source.unwrap_or_else(|| public_source.original_source().clone());
    let previous_context = resident.run_context();
    let execution = Arc::new(source_action_with_original(
        resident,
        original.clone(),
        |resident, _| match &durable_owner {
            Some(owner) => resident.begin_durable_private_execution(owner, public),
            None => resident.begin_private_execution(public),
        },
    )?);
    let result = (|| {
        let mut specification = (*fixture_cell_recipe(recipe, source, imports)).clone();
        if matches!(checks, SemanticChecks::Resident) {
            specification.environment = tidepool_extract_cmd::WorldCellEnvironment::Resident {
                preamble: crate::session::resident_world_cell_environment(
                    preamble.unwrap_or(&recipe.preamble),
                    &imports.template_text(),
                ),
                effect_row: recipe.row.clone(),
            };
        } else if let Some(preamble) = preamble {
            specification.environment = tidepool_extract_cmd::WorldCellEnvironment::Custom(
                resident_cell_check_template(preamble, &recipe.row, &imports.template_text()),
            );
        }
        let admission =
            plan_fixture_specification_for(resident, Arc::new(specification), execution.clone())
                .map_err(semantic_plan_error)?;
        let plan = admission.world_reservation().plan();
        use tidepool_toolchain::cell_plan::ParsedCellPlanKind;
        match declarations {
            CellDeclarationExpectation::Total(expected) => assert_eq!(
                plan.items()
                    .iter()
                    .filter(|item| matches!(
                        item.kind(),
                        ParsedCellPlanKind::Prologue | ParsedCellPlanKind::Declaration
                    ))
                    .count(),
                expected
            ),
            CellDeclarationExpectation::CapturedAt { name, line } => {
                let declarations = plan
                    .items()
                    .iter()
                    .filter(|item| item.kind() == ParsedCellPlanKind::Declaration)
                    .collect::<Vec<_>>();
                let [declaration] = declarations.as_slice() else {
                    panic!("one authored declaration group: {declarations:?}")
                };
                assert_eq!(declaration.binders(), [name]);
                assert_eq!(declaration.span().start_line(), line);
                assert_eq!(declaration.span().end_line(), line + 1);
                assert_eq!(declaration.source_ordinals().len(), 2);
                let prologues = plan
                    .items()
                    .iter()
                    .filter(|item| item.kind() == ParsedCellPlanKind::Prologue)
                    .collect::<Vec<_>>();
                assert!(prologues.len() <= 1);
                for prologue in prologues {
                    assert!(prologue.index() < declaration.index());
                    assert_eq!(prologue.span().start_line(), 1);
                    assert!(prologue.source().is_empty() && prologue.binders().is_empty());
                }
            }
        }
        let settled = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| prepare_cell_program_admitted(owner, admission, report),
            )
            .map_err(|error| ResidentError::Run(error.into()))?;
        let (checked, program) =
            finish_cell_program_admitted(settled).map_err(|failure| match failure.cause {
                crate::session::CellCheckCause::Compiler(error) => {
                    crate::session::SessionError::Compile(error)
                }
                crate::session::CellCheckCause::SourceAdmission(error) => {
                    crate::session::SessionError::SourceAdmission(error)
                }
                crate::session::CellCheckCause::Session(error) => *error,
            })?;
        observe(&program);
        if let SemanticChecks::Shape(shape) = checks {
            assert_segment_shape(&program, shape);
        }
        if matches!(checks, SemanticChecks::NativeEntries) {
            assert_checked_native_entries(resident, public, &checked, &program);
        }
        let native_targets = program
            .items()
            .iter()
            .filter_map(|item| item.native().map(|native| native.target_owned()))
            .collect();
        let prefix = resident
            .begin_cell_program(program)?
            .expect("nonempty semantic cell has ordered items");
        let future_item = match checks {
            SemanticChecks::NativeEntries => Some(1),
            SemanticChecks::ItemOrder { future_item } => Some(future_item),
            _ => None,
        };
        if let Some(future_item) = future_item {
            assert!(future_item > 0);
            let before = resident.public_visibility_snapshot_in(public).unwrap();
            let before_private = resident
                .public_visibility_snapshot_in(execution.private_scope())
                .unwrap();
            let before_prefix = prefix.snapshot();
            let before_requests = tidepool_extract_cmd::extract_spawn_count();
            assert!(matches!(
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.admit_checked_item(
                        prefix.clone(),
                        checked.checked_item(future_item).unwrap(),
                    )
                }),
                Err(crate::session::SessionError::StaleStagedDeclaration)
            ));
            assert_eq!(
                resident.public_visibility_snapshot_in(public).unwrap(),
                before
            );
            assert_eq!(
                resident
                    .public_visibility_snapshot_in(execution.private_scope())
                    .unwrap(),
                before_private
            );
            assert!(Arc::ptr_eq(&before_prefix, &prefix.snapshot()));
            assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before_requests);
        }
        let before_effects = tidepool_extract_cmd::extract_spawn_count();
        resident.set_run_context(SessionRunContext {
            lexical_scope: execution.private_scope(),
            ..previous_context
        })?;
        for index in 0..checked.items.len() {
            let item = checked.checked_item(index).unwrap();
            let reservation =
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.admit_checked_item(prefix.clone(), item.clone())
                })?;
            if item.kind() == CheckedItemKind::Declaration {
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.adopt_checked_declaration(reservation)
                })?;
            } else if item.requirement()
                == tidepool_toolchain::checked_cell::CheckedItemRequirement::PureDiscard
            {
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.adopt_checked_pure_discard(reservation)
                })?;
            } else {
                let TurnResult::Bind {
                    bound, compiled, ..
                } = consume_cell_program_item(reservation.clone()).unwrap()
                else {
                    panic!("checked semantic item must return its binding recipe")
                };
                if matches!(checks, SemanticChecks::NativeEntries) && index == 1 {
                    assert_checked_capture_refusals(&compiled, &reservation);
                }
                let outcome =
                    source_action_with_original(resident, original.clone(), |resident, report| {
                        if bound.is_empty() {
                            resident.run_discarding_result(compiled.code(), report)
                        } else if bound.len() == 1 {
                            resident.run_bind_with_sites(
                                &bound[0].name,
                                compiled.code(),
                                &bound[0],
                                reservation.value_generation().unwrap(),
                                report,
                            )
                        } else {
                            resident.run_projected_bind_with_sites(
                                label,
                                compiled.code(),
                                &bound,
                                reservation.value_generation().unwrap(),
                                report,
                            )
                        }
                    })?;
                if bound.len() != 1 {
                    assert!(
                        matches!(
                            outcome,
                            crate::session::ResidentOutcome::CompletedWithoutResult { .. }
                        ),
                        "discarded and projected results require no presentation: {outcome:?}"
                    );
                } else {
                    assert!(matches!(outcome, crate::session::ResidentOutcome::Completed { .. }),
                        "semantic native item must complete after dispatching its real effects: {outcome:?}");
                }
            }
            assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index + 1);
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                before_effects,
                "native execution consumes the complete admitted program without compiler requests"
            );
        }
        let intent = resident.freeze_private_execution(&execution)?;
        source_action_with_original(resident, original.clone(), |resident, report| {
            let publication = match &durable_owner {
                Some(owner) => resident.restage_execution_publication(owner.clone(), intent)?,
                None => resident.restage_ephemeral_execution_publication(intent)?,
            };
            let ticket = match publication {
                ExecutionPublication::Bindings(base) => base.stage()?,
                ExecutionPublication::Declarations(base) => {
                    let reserved = base.reserved_generation();
                    let span = tracing::info_span!(
                        "publication_declaration_certification",
                        reserved_generation = reserved.0
                    );
                    let _entered = span.enter();
                    let CertifiedDeclarationPublication::Accepted(accepted) =
                        base.certify(report)?
                    else {
                        panic!("actual World declaration publication was refused")
                    };
                    accepted.stage()?
                }
            };
            let committed = resident
                .attempt_public_manifest(ticket, &PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt)?;
            assert!(matches!(
                (durable_owner.as_ref(), committed),
                (Some(_), PublicManifestCommit::Durable) | (None, PublicManifestCommit::Ephemeral)
            ));
            Ok::<_, crate::session::SessionError>(())
        })?;
        Ok((started.elapsed(), native_targets))
    })();
    resident.set_run_context(previous_context).unwrap();
    resident.retire_scope(execution.private_scope());
    result
}

fn ghc_trace(source: &str) -> Vec<i64> {
    ghc_trace_with_declarations("", source)
}

fn ghc_trace_with_declarations(declarations: &str, source: &str) -> Vec<i64> {
    ghc_trace_with_language("", declarations, source)
}

#[allow(
    clippy::disallowed_methods,
    reason = "bounded independent oracle from the native target's declared toolchain"
)]
fn ghc_oracle_with_language(
    language: &str,
    declarations: &str,
    source: &str,
) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    let body = source
        .lines()
        .map(|line| format!("  {line}\n"))
        .collect::<String>();
    let source = include_str!("fixtures/typed-segment-oracle.hs")
        .replace("__LANGUAGE__", language)
        .replace("__DECLARATIONS__", declarations)
        .replace("__BODY__", &body);
    let path = root.path().join("SegmentOracle.hs");
    std::fs::write(&path, source).unwrap();
    let ghc = std::env::var_os("TIDEPOOL_GHC")
        .expect("native semantic target must declare its exact GHC executable");
    let libdir = std::env::var("TIDEPOOL_GHC_LIBDIR")
        .expect("native semantic target must declare its pinned GHC oracle");
    std::process::Command::new(ghc)
        .env_remove("GHC_PACKAGE_PATH")
        .env_remove("GHC_ENVIRONMENT")
        .current_dir(root.path())
        .arg(format!("-B{libdir}"))
        .arg(&path)
        .args([
            "-clear-package-db",
            "-global-package-db",
            "-no-user-package-db",
            "-hide-all-packages",
            "-package",
            "base",
            "-package-env",
            "-",
            "-v0",
            "-e",
            "SegmentOracle.main",
        ])
        .output()
        .expect("execute the declared GHC oracle")
}

fn ghc_trace_with_language(language: &str, declarations: &str, source: &str) -> Vec<i64> {
    let oracle = ghc_oracle_with_language(language, declarations, source);
    assert!(
        oracle.status.success(),
        "GHC rejected semantic oracle: {}",
        String::from_utf8_lossy(&oracle.stderr)
    );
    serde_json::from_slice(&oracle.stdout).expect("GHC integer trace")
}

fn is_raised_exception(error: &ResidentError) -> bool {
    matches!(error,
        ResidentError::Prepared(PreparedRuntimeError::Run(
            tidepool_codegen::prepared_program::ExecutionError::Runtime(failure)
        )) if matches!(failure.cause,
            tidepool_codegen::host_fns::RuntimeError::RaisedException
            | tidepool_codegen::host_fns::RuntimeError::RaisedExceptionMessage(_)))
}

#[test]
fn signed_template_helpers_execute_recursion_and_polymorphism_once() {
    use super::super::tests::TestEnvGuard;

    let _timing = TestEnvGuard::set("TIDEPOOL_TIMING", "1");
    let results = Arc::new(CaptureMutex::new(Vec::new()));
    let mut session = SemanticSession::with_raw_result(Some(results.clone()));
    let definitions = include_str!("fixtures/typed-segment-template-helpers.hs")
        .replace("__EFFECT_ROW__", session.effects.row());
    let preamble = crate::session::insert_preamble_imports(
        &crate::session::insert_preamble_imports(
            &format!("{}\n{definitions}", session.effects.preamble()),
            "qualified Control.Monad.Freer as SegmentHelperEff",
        ),
        "qualified Data.Text as SegmentHelperText",
    );
    session
        .execute_observed(
            "signed_template_helpers",
            include_str!("fixtures/typed-segment-template-helper-use.hs"),
            CellDeclarationExpectation::Total(0),
            SemanticChecks::Shape(super::SegmentWorkShape::IndependentActions(7)),
            &SourceImports::new(),
            Some(&preamble),
            |program| assert_eq!(program.items().len(), 7),
        )
        .unwrap();
    let observed = results.lock().clone();
    let [result] = observed.as_slice() else {
        panic!("the single authored report must execute exactly once: {observed:?}");
    };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(result).unwrap(),
        serde_json::json!([7, 7, 3, 3.0]),
    );
    assert_eq!(session.compiler_counts.lock().len(), 1);
    session.assert_no_compiler_since_last_effect();
    for name in ["replyValue", "recursiveValue", "integerStep", "doubleStep"] {
        assert!(session
            .resident
            .current_binding_in(session.public, name)
            .is_some());
    }
}

#[test]
fn genuine_let_generalization_and_unused_inner_bottom_match_ghc() {
    let source = include_str!("fixtures/typed-segment-let-generalization.hs");
    let inline_source = source
        .replacen(
            "let segmentIdentity value = value",
            "let { segmentIdentity value = value }",
            1,
        )
        .lines()
        .collect::<Vec<_>>()
        .join("; ");
    let retained_actions = [
        "segmentRecord (segmentIdentity (17 :: Int))",
        "segmentRecord (if segmentIdentity True then 19 else 0)",
    ];
    for (cold_source, separator) in [(source, "\n"), (inline_source.as_str(), "; ")] {
        assert_eq!(ghc_trace(cold_source), [7, 11, 13]);
        let mut session = SemanticSession::new();
        session
            .execute("let_generalization", cold_source, 0)
            .unwrap();
        assert_eq!(session.observed(), [7, 11, 13]);
        session
            .execute(
                "retained_let_generalization",
                &retained_actions.join(separator),
                0,
            )
            .unwrap();
        assert_eq!(session.observed(), [7, 11, 13, 17, 19]);
        let (multiline_let, multiline_do) = if separator == "; " {
            (
                include_str!("fixtures/typed-segment-retained-layout-inline-let.hs"),
                include_str!("fixtures/typed-segment-retained-layout-inline-do.hs"),
            )
        } else {
            (
                include_str!("fixtures/typed-segment-retained-layout-newline-let.hs"),
                include_str!("fixtures/typed-segment-retained-layout-newline-do.hs"),
            )
        };
        for (name, authored, expected_trace) in [
            ("retained_multiline_let", multiline_let, [29, 32]),
            ("retained_multiline_do", multiline_do, [37, 41]),
        ] {
            assert_eq!(
                ghc_trace_with_language("", "segmentIdentity value = value", authored),
                expected_trace
            );
            session.execute(name, authored, 0).unwrap();
        }
        assert_eq!(session.observed(), [7, 11, 13, 17, 19, 29, 32, 37, 41]);
        let snapshot = session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap();
        let error = session
            .execute("invalid_statement_list", "answer <- ; segmentRecord 23", 0)
            .unwrap_err();
        assert!(
            matches!(&error, ResidentError::Session(crate::session::SessionError::Compile(crate::CompileError::Diagnostics(diagnostics))) if !diagnostics.is_empty()),
            "malformed statements must retain parser diagnostics: {error:?}"
        );
        assert_eq!(session.observed(), [7, 11, 13, 17, 19, 29, 32, 37, 41]);
        assert_eq!(
            session
                .resident
                .public_visibility_snapshot_in(session.public)
                .unwrap(),
            snapshot
        );
    }
}

#[test]
fn scalar_publication_forces_after_effect_without_publishing_then_recovers() {
    let mut session = SemanticSession::new();
    session
        .execute("scalar_prior", "let preservedScalar = (9 :: Int)", 0)
        .unwrap();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let error = session
        .execute(
            "scalar_bottom",
            include_str!("fixtures/typed-segment-strict-publication.hs"),
            0,
        )
        .unwrap_err();
    assert!(
        is_raised_exception(&error),
        "the actual scalar forcing failure is preserved: {error:?}"
    );
    assert_eq!(session.observed(), [1]);
    session.assert_no_compiler_since_last_effect();
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    session.execute("scalar_recovery", "segmentRecord preservedScalar; valueAfterFailure <- pure (10 :: Int); segmentRecord valueAfterFailure", 0).unwrap();
    assert_eq!(session.observed(), [1, 9, 10]);
}

#[test]
fn retained_action_closure_demand_does_not_repeat_completed_effect() {
    let mut session = SemanticSession::new();
    session
        .execute(
            "retain_closure",
            include_str!("fixtures/typed-segment-retained-bottom.hs"),
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [1]);
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let error = session
        .execute(
            "demand_closure",
            "demandedClosure <- pure (retainedBottom ()); segmentRecord demandedClosure",
            0,
        )
        .unwrap_err();
    assert!(
        is_raised_exception(&error),
        "later closure demand preserves the actual exception: {error:?}"
    );
    assert_eq!(session.observed(), [1]);
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    session
        .execute("closure_recovery", "segmentRecord (23 :: Int)", 0)
        .unwrap();
    assert_eq!(session.observed(), [1, 23]);
}

#[test]
fn bare_expression_discards_lazy_bottom_without_binding_or_generation() {
    let mut session = SemanticSession::new();
    let before = session.resident.binding_names_in(session.public);
    let generation = session.resident.val_gen();
    use tidepool_toolchain::timing::{HostWorkCounter as C, HostWorkObservation};
    let work = HostWorkObservation::new();
    let (_, entries) = work
        .scope(|| {
            session.execute_observed(
                "bare_bottom",
                "error \"discarded expression bottom\" :: Int",
                CellDeclarationExpectation::Total(0),
                SemanticChecks::None,
                &SourceImports::new(),
                None,
                |program| {
                    let [item] = program.items() else {
                        panic!("one pure observation")
                    };
                    assert!(item.native().is_none());
                    assert!(item.native_products().is_none());
                },
            )
        })
        .unwrap();
    assert!(entries.is_empty());
    assert_eq!(work.snapshot().get(C::NativeApplySupportPrepared), 0);
    assert!(session.observed().is_empty());
    assert_eq!(session.resident.binding_names_in(session.public), before);
    assert_eq!(session.resident.val_gen(), generation);
    session
        .execute("bare_recovery", "segmentRecord (23 :: Int)", 0)
        .unwrap();
    assert_eq!(session.observed(), [23]);
    assert_eq!(session.resident.val_gen(), generation);
}

#[test]
fn effectful_expression_runs_once_and_discards_lazy_result() {
    use tidepool_toolchain::linked_native::NativeOccurrenceId;
    use tidepool_toolchain::timing::{HostWorkCounter as C, HostWorkObservation};

    let mut session = SemanticSession::new();
    let images = session.resident.image_registry();
    let before = session.resident.binding_names_in(session.public);
    let generation = session.resident.val_gen();
    let first = HostWorkObservation::new();
    first
        .scope(|| {
            session.execute(
                "effectful_discard",
                "segmentRecord 1 >> pure (error \"discarded effectful bottom\" :: Int)",
                0,
            )
        })
        .unwrap();
    assert_eq!(first.snapshot().get(C::NativeApplySupportPrepared), 1);
    let cold_packages = first.snapshot().get(C::NativePackageSourceSelection);
    assert!(cold_packages > 0);
    assert_eq!(session.observed(), [1]);
    assert_eq!(session.resident.binding_names_in(session.public), before);
    assert_eq!(session.resident.val_gen(), generation);
    let work = HostWorkObservation::new();
    let mut dependencies = 0;
    let mut direct = 0;
    let first_lookups = images.hits() + images.misses();
    work.scope(|| {
        session.execute_observed(
            "effectful_followup",
            "segmentRecord (23 :: Int)",
            CellDeclarationExpectation::Total(0),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |program| {
                let [item] = program.items() else {
                    panic!("one checked expression")
                };
                let target = item
                    .native_products()
                    .unwrap()
                    .linked_native_target()
                    .unwrap();
                let entry = target.get(target.entry_occurrence().unwrap()).unwrap();
                let homes = target
                    .acquired()
                    .filter_map(|row| match row.occurrence() {
                        NativeOccurrenceId::Home(binding) => Some(binding),
                        NativeOccurrenceId::Package { .. } => None,
                    })
                    .collect::<BTreeSet<_>>();
                assert!(!homes.is_empty());
                assert_eq!(
                    homes,
                    target
                        .acquired_homes()
                        .map(|(binding, row)| {
                            assert_eq!(row.occurrence(), NativeOccurrenceId::Home(binding));
                            binding
                        })
                        .collect()
                );
                // Count the complete executable closure independently of live
                // slot occupancy. The capture proof is outside that closure.
                let (direct_count, required) =
                    crate::session::world_cell_test_support::expected_execution_code(target);
                direct = direct_count;
                assert!(!required.is_empty());
                assert!(!required.contains(&entry.code().id()));
                dependencies = required.len() as u64;
                assert!(target.acquired().len() as u64 > dependencies);
            },
        )
    })
    .unwrap();
    let counts = work.snapshot();
    assert_eq!(counts.get(C::NativeApplySupportPrepared), 0);
    assert_eq!(counts.get(C::NativeApplySupportPinned), 1);
    let lookups = images.hits() + images.misses() - first_lookups;
    let requested = counts.get(C::NativeDependencyImageRequest);
    let anchors = counts.get(C::NativeSlotAnchorHit);
    let packages = counts.get(C::NativePackageSourceSelection);
    eprintln!("native image lookups first={first_lookups} followup={lookups} executable_dependencies={dependencies} direct={direct} requested={requested} anchors={anchors} cold_package_sources={cold_packages} warm_package_sources={packages}");
    assert_eq!(lookups, requested + 1, "only the target is additional");
    assert_eq!(requested, direct, "live direct imports must stop descent");
    assert_eq!(packages, 0, "installed groups retain their own source");
    assert!(anchors > 0);
    assert!(
        requested < dependencies,
        "live source slots must cut at least one dependency lookup on the second target"
    );
    assert_eq!(session.observed(), [1, 23]);
    assert_eq!(session.resident.val_gen(), generation);
}

#[test]
fn late_type_error_prevents_all_effects_and_publication_before_new_retry() {
    let mut session = SemanticSession::new();
    session
        .execute("compile_prior", "let priorTypedValue = (9 :: Int)", 0)
        .unwrap();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let error = session
        .execute(
            "compile_refusal",
            include_str!("fixtures/typed-segment-illtyped.hs"),
            1,
        )
        .unwrap_err();
    assert!(
        matches!(&error, ResidentError::Session(crate::session::SessionError::Compile(crate::CompileError::Diagnostics(diagnostics))) if !diagnostics.is_empty()),
        "the real GHC refusal must survive: {error:?}"
    );
    assert!(session.observed().is_empty());
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    session
        .execute(
            "compile_retry",
            "segmentRecord priorTypedValue; retryTypedValue <- pure (2 :: Int); segmentRecord retryTypedValue",
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [9, 2]);
}

#[test]
fn cancellation_after_real_effect_preserves_receipt_and_allows_new_intent() {
    use std::sync::atomic::AtomicBool;
    let mut session = SemanticSession::new();
    session
        .execute("cancel_prior", "let priorCancelledValue = (9 :: Int)", 0)
        .unwrap();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    *session.cancel_after_record.lock() = Some(cancel.clone());
    let error = session
        .resident
        .with_invocation_cancel(cancel, |resident| {
            execute_semantic_cell(
                resident, &session.public_source, None, &session.recipe, None,
                "cancel_after_effect",
                "cancelledValue <- segmentRecord 1 >> pure (2 :: Int); segmentRecord cancelledValue",
                CellDeclarationExpectation::Total(0), SemanticChecks::None,
                &SourceImports::new(), None, |_| {},
            )
        })
        .unwrap_err();
    assert!(
        matches!(&error, ResidentError::Prepared(error) if error.kind() == crate::session::PreparedFailureKind::Cancelled),
        "cancellation must not be an integrity or language failure: {error:?}"
    );
    assert_eq!(session.observed(), [1]);
    session.assert_no_compiler_since_last_effect();
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    session.execute("cancel_new_intent", "retriedValue <- segmentRecord 2 >> pure (3 :: Int); segmentRecord retriedValue; segmentRecord priorCancelledValue", 0).unwrap();
    assert_eq!(session.observed(), [1, 2, 3, 9]);
}

#[derive(Clone, Debug, serde::Serialize)]
enum HistoryOperation {
    LetInt(i8),
    PureBindInt(i8),
    ReadInt(i8),
    Tuple(i8, bool),
    Observe,
    UnusedBottom,
    Capture,
    Shadow,
    ObserveCapture,
    RetainCallable,
    ApplyCallable(i8),
}

#[derive(Default, Debug, serde::Serialize)]
struct HistoryCoverage {
    pure_binds: usize,
    later_constraints: usize,
    tuples: usize,
    observations: usize,
    unused_bottoms: usize,
    captures: usize,
    shadows: usize,
    captured_uses: usize,
    callable_applications: usize,
}

struct RenderedHistory {
    cell: String,
    declaration_line: usize,
    oracle: String,
    mutated_expected: Vec<i64>,
    expected: Vec<i64>,
    captured: i64,
    coverage: HistoryCoverage,
}

fn render_history(seed: i8, operations: &[HistoryOperation], no_mr: bool) -> RenderedHistory {
    // The reference state retains values directly. It does not reuse compiler
    // binder identities, artifact roots, source selection or capture machinery.
    let mut value = i64::from(seed);
    let mut captured = value;
    let mut captured_callable = None;
    let mut current = "historyValue0".to_owned();
    let initial = format!("let {current} = ({value} :: Int)\n");
    let language = if no_mr {
        "NoMonomorphismRestriction"
    } else {
        "MonomorphismRestriction"
    };
    let mut cell = format!("{{-# LANGUAGE {language} #-}}\n{initial}");
    let mut declaration_line = None;
    let mut oracle = initial;
    let mut mutated_expected = Vec::new();
    let mut expected = Vec::new();
    let mut coverage = HistoryCoverage::default();
    for (index, operation) in operations.iter().enumerate() {
        let fresh = format!("historyValue{}", index + 1);
        let line = match operation {
            HistoryOperation::LetInt(next) => {
                value = i64::from(*next);
                current = fresh;
                format!("let {current} = ({value} :: Int)\n")
            }
            HistoryOperation::PureBindInt(next) => {
                value = i64::from(*next);
                current = fresh;
                coverage.pure_binds += 1;
                format!("{current} <- pure ({value} :: Int)\n")
            }
            HistoryOperation::ReadInt(next) => {
                value = i64::from(*next) + 1;
                current = fresh;
                coverage.later_constraints += 1;
                format!("historyRead{index} <- pure (read \"{next}\")\nlet {current} = historyRead{index} + (1 :: Int)\n")
            }
            HistoryOperation::Tuple(next, flag) => {
                value = i64::from(*next) + i64::from(*flag);
                current = fresh;
                coverage.tuples += 1;
                let flag = if *flag { "True" } else { "False" };
                format!("(historyTuple{index}, historyFlag{index}) <- pure (({next} :: Int), {flag})\nlet {current} = historyTuple{index} + (if historyFlag{index} then 1 else 0)\n")
            }
            HistoryOperation::Observe => {
                expected.push(value);
                mutated_expected.push(value);
                coverage.observations += 1;
                format!("segmentRecord {current}\n")
            }
            HistoryOperation::UnusedBottom => {
                coverage.unused_bottoms += 1;
                format!("let historyInner{index} = (let unused = undefined :: Int in {current})\n")
            }
            HistoryOperation::Capture => {
                captured = value;
                coverage.captures += 1;
                assert!(
                    declaration_line.replace(cell.lines().count() + 1).is_none(),
                    "a generated history retains one authored capture declaration"
                );
                cell.push_str(&format!(
                    "historyCaptured :: Int\nhistoryCaptured = {current}\n"
                ));
                let line = format!("let historyCaptured = {current}\n");
                oracle.push_str(&line);
                continue;
            }
            HistoryOperation::RetainCallable => {
                captured_callable = Some(value);
                expected.push(73);
                mutated_expected.push(73);
                format!("historyCallable <- do {{ segmentRecord 73; pure ({current}, \\n -> {current} + n) }}\n")
            }
            HistoryOperation::ApplyCallable(argument) => {
                let retained = captured_callable.expect("a callable must have been retained");
                let argument = i64::from(*argument);
                expected.extend([retained, retained + argument]);
                mutated_expected.extend([value, value + argument]);
                coverage.callable_applications += 1;
                format!("segmentRecord (fst historyCallable)\nsegmentRecord (snd historyCallable ({argument} :: Int))\n")
            }
            HistoryOperation::Shadow => {
                value += 1;
                coverage.shadows += 1;
                format!("let {current} = ({value} :: Int)\n")
            }
            HistoryOperation::ObserveCapture => {
                expected.push(captured);
                coverage.captured_uses += 1;
                cell.push_str("segmentRecord historyCaptured\n");
                oracle.push_str("segmentRecord historyCaptured\n");
                // A plausible capture bug resolves the most recent same-spelled
                // value rather than the original declaration's lexical value.
                mutated_expected.push(value);
                continue;
            }
        };
        cell.push_str(&line);
        oracle.push_str(&line);
    }
    RenderedHistory {
        cell,
        declaration_line: declaration_line.expect("history capture declaration"),
        oracle,
        mutated_expected,
        expected,
        captured,
        coverage,
    }
}

fn history_operation_strategy() -> impl proptest::strategy::Strategy<Value = HistoryOperation> {
    use proptest::prelude::*;
    prop_oneof![
        (-3_i8..4).prop_map(HistoryOperation::LetInt),
        (-3_i8..4).prop_map(HistoryOperation::PureBindInt),
        (-3_i8..4).prop_map(HistoryOperation::ReadInt),
        (-3_i8..4, any::<bool>()).prop_map(|(value, flag)| HistoryOperation::Tuple(value, flag)),
        Just(HistoryOperation::Observe),
        Just(HistoryOperation::UnusedBottom),
    ]
}

fn history_config() -> proptest::test_runner::Config {
    use proptest::test_runner::{Config, FileFailurePersistence};
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = 3;
    }
    config.max_shrink_iters = 16;
    config.source_file = Some(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/session/typed_segment_tests.rs"
    ));
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
    }
    config
}

fn mandatory_capture_operations(seed: i8, flag: bool, argument: i8) -> [HistoryOperation; 13] {
    [
        HistoryOperation::ReadInt(seed),
        HistoryOperation::Observe,
        HistoryOperation::PureBindInt(seed),
        HistoryOperation::Tuple(seed, flag),
        HistoryOperation::UnusedBottom,
        HistoryOperation::Capture,
        HistoryOperation::RetainCallable,
        HistoryOperation::ObserveCapture,
        HistoryOperation::UnusedBottom,
        HistoryOperation::Shadow,
        HistoryOperation::Observe,
        HistoryOperation::ObserveCapture,
        HistoryOperation::ApplyCallable(argument),
    ]
}

fn report_history_input(
    seed: i8,
    prefix: &[HistoryOperation],
    flag: bool,
    no_mr: bool,
    operations: &[HistoryOperation],
    history: &RenderedHistory,
) {
    // Emit before either oracle or native execution so shrinking failures retain
    // their complete input even when the runner's watchdog interrupts the case.
    eprintln!(
        "typed-segment-history-input {}",
        serde_json::json!({
            "seed": seed, "prefix": prefix, "flag": flag, "no_mr": no_mr,
            "operations": operations, "source": history.cell,
            "oracle_source": history.oracle, "expected": history.expected,
            "captured": history.captured, "declaration_line": history.declaration_line,
        })
    );
}

fn exercise_capture_history(history: &RenderedHistory) {
    let mut session = SemanticSession::new();
    session.execute_history("generated_cold", history).unwrap();
    session.assert_only_publication_join_since_last_effect();
    assert_eq!(session.observed(), history.expected.clone());
    session.execute_history("generated_warm", history).unwrap();
    session.assert_only_publication_join_since_last_effect();
    let mut expected = history.expected.repeat(2);
    assert_eq!(session.observed(), expected.clone());
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let error = session
        .execute(
            "generated_rejected",
            include_str!("fixtures/typed-segment-illtyped.hs"),
            1,
        )
        .unwrap_err();
    assert!(matches!(error,
        ResidentError::Session(crate::session::SessionError::Compile(crate::CompileError::Diagnostics(ref diagnostics)))
            if !diagnostics.is_empty()));
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    assert_eq!(session.observed(), expected.clone());
    session
        .execute(
            "generated_recovery",
            "segmentRecord historyCaptured\nsegmentRecord (fst historyCallable)\nsegmentRecord (snd historyCallable 17)",
            0,
        )
        .unwrap();
    expected.extend([history.captured, history.captured, history.captured + 17]);
    assert_eq!(session.observed(), expected);
}

#[test]
fn deterministic_capture_history_matches_ghc_cold_warm_and_recovery() {
    // This fixed input preserves the mandatory capture/shadow and
    // rejection/recovery sequence without a random prefix.
    let operations = mandatory_capture_operations(0, false, 2);
    let history = render_history(0, &operations, false);
    report_history_input(0, &[], false, false, &operations, &history);
    assert_eq!(history.expected, [1, 73, 0, 1, 0, 0, 2]);
    assert_eq!(history.captured, 0);
    assert_ne!(history.mutated_expected, history.expected);
    assert_eq!(
        ghc_trace_with_language(
            "{-# LANGUAGE MonomorphismRestriction #-}",
            "",
            &history.oracle,
        ),
        history.expected
    );
    exercise_capture_history(&history);
}

proptest::proptest! {
    #![proptest_config(history_config())]

    #[test]
    fn generated_capture_histories_match_ghc_cold_warm_and_recovery(
        seed in -3_i8..4,
        prefix in proptest::collection::vec(history_operation_strategy(), 0..4),
        flag in proptest::bool::ANY,
        argument in -5_i8..6,
        no_mr in proptest::bool::ANY,
    ) {
        let mut operations = prefix.clone();
        operations.extend(mandatory_capture_operations(seed, flag, argument));
        let history = render_history(seed, &operations, no_mr);
        report_history_input(seed, &prefix, flag, no_mr, &operations, &history);
        let language = if no_mr { "NoMonomorphismRestriction" } else { "MonomorphismRestriction" };
        let pragma = format!("{{-# LANGUAGE {language} #-}}");
        proptest::prop_assert_eq!(ghc_trace_with_language(&pragma, "", &history.oracle), history.expected.clone());
        proptest::prop_assert_ne!(&history.mutated_expected, &history.expected);
        proptest::prop_assert!(history.coverage.pure_binds > 0 && history.coverage.later_constraints > 0
            && history.coverage.tuples > 0 && history.coverage.observations > 0
            && history.coverage.unused_bottoms > 0 && history.coverage.captures > 0
            && history.coverage.shadows > 0 && history.coverage.captured_uses > 0
            && history.coverage.callable_applications > 0);
        exercise_capture_history(&history);
        eprintln!("typed-segment-history {}", serde_json::json!({
            "operations": operations.len(), "coverage": history.coverage,
            "cold_runs": 1, "warm_runs": 1, "rejections": 1, "recoveries": 1,
            "oracle_sensitivity_controls": 1, "monomorphism_restriction": !no_mr,
        }));
    }
}

#[test]
fn retained_function_and_redefined_body_survive_a_rejected_edit_on_cold_replay() {
    use super::super::tests::TestEnvGuard;
    use tidepool_toolchain::declaration_join::ExportNamespace;

    let first = "f x = (x :: Int) + 1";
    let second = "f x = (x :: Int) * 2";
    let retain = "old <- do { segmentRecord 73; pure (f 3, f) }";
    let apply = "segmentRecord (fst old)\nsegmentRecord (snd old 10)\nsegmentRecord (f 10)";
    let oracle = ghc_trace(&format!("let {first}\n{retain}\nlet {second}\n{apply}"));
    assert_eq!(oracle, [73, 4, 11, 20]);

    let owner = |session: &SemanticSession| {
        session
            .resident
            .exact_exports_in_namespace(session.public, ExportNamespace::Value, &["f"])
            .unwrap()
            .source_module()
            .expect("an authored function has a published source module")
    };
    for _ in 0..2 {
        let cache = tempfile::tempdir().unwrap();
        let _cache = TestEnvGuard::set("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        let mut session = SemanticSession::new();
        session.execute("first_body", first, 1).unwrap();
        let first_owner = owner(&session);
        session.execute("retain_function", retain, 0).unwrap();
        session.execute("replacement_body", second, 1).unwrap();
        let second_owner = owner(&session);
        assert_ne!(first_owner, second_owner);

        let before = session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap();
        let rejected = session
            .execute(
                "rejected_replacement",
                "f x = (x :: Int) + True\nsegmentRecord 999",
                1,
            )
            .unwrap_err();
        let ResidentError::Session(crate::session::SessionError::Compile(
            crate::CompileError::Diagnostics(diagnostics),
        )) = rejected
        else {
            panic!("expected a type error in the replacement body: {rejected:?}");
        };
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.severity == crate::diag::DiagnosticSeverity::Error
                    && diagnostic.span.as_ref().is_some_and(|span| {
                        span.file == "<cell>" && span.start_line == 1 && span.end_line == 1
                    })
                    && diagnostic.message.contains("match")
                    && diagnostic.message.contains("Int")
                    && diagnostic.message.contains("Bool")
            }),
            "expected the Int/Bool mismatch on the authored f line: {diagnostics:?}"
        );
        assert_eq!(
            session
                .resident
                .public_visibility_snapshot_in(session.public)
                .unwrap(),
            before
        );
        assert_eq!(session.observed(), [73]);
        assert_eq!(owner(&session), second_owner);
        session.execute("apply_both_bodies", apply, 0).unwrap();
        assert_eq!(session.observed(), oracle);
    }
}

#[test]
fn successive_capture_declarations_select_new_value_and_keep_qualified_history() {
    let operations = [
        HistoryOperation::Capture,
        HistoryOperation::ObserveCapture,
        HistoryOperation::Shadow,
        HistoryOperation::ObserveCapture,
    ];
    let first = render_history(23, &operations, false);
    let mut second = render_history(91, &operations, false);
    assert_eq!(ghc_trace(&first.oracle), first.expected);
    assert_eq!(ghc_trace(&second.oracle), second.expected);
    assert_ne!(first.captured, second.captured);

    let mut session = SemanticSession::new();
    session.execute_history("first_capture", &first).unwrap();
    session.assert_only_publication_join_since_last_effect();
    assert_eq!(session.observed(), first.expected);
    let previous_module = session
        .resident
        .exact_exports_in_namespace(
            session.public,
            tidepool_toolchain::declaration_join::ExportNamespace::Value,
            &["historyCaptured"],
        )
        .unwrap()
        .source_module()
        .expect("the first capture has a published declaration owner");

    // Different values distinguish a stale unqualified winner from the new
    // declaration. The previous owner remains readable through its qualifier.
    second.cell.push_str(&format!(
        "segmentRecord {}.historyCaptured\n",
        previous_module.module_name()
    ));
    session
        .execute_history("replacement_capture", &second)
        .unwrap();
    session.assert_only_publication_join_since_last_effect();
    let mut expected = first.expected.clone();
    expected.extend_from_slice(&second.expected);
    expected.push(first.captured);
    assert_eq!(session.observed(), expected);

    session
        .execute("published_replacement", "segmentRecord historyCaptured", 0)
        .unwrap();
    expected.push(second.captured);
    assert_eq!(session.observed(), expected);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn one_four_eight_actions_use_one_completed_inference_segment() {
    use super::super::tests::TestEnvGuard;

    let _timing = TestEnvGuard::set("TIDEPOOL_TIMING", "1");
    for count in [1, 4, 8] {
        let cache = tempfile::tempdir().unwrap();
        let _cache = TestEnvGuard::set("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
        let mut session = SemanticSession::new();
        let source = (1..=count)
            .map(|ordinal| {
                let value = if ordinal == 1 {
                    "(1 :: Int)".to_owned()
                } else {
                    format!("(count{count}Value{} + 1)", ordinal - 1)
                };
                format!("count{count}Value{ordinal} <- segmentRecord {value} >> pure {value}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        session
            .execute_observed(
                &format!("one_segment_{count}"),
                &source,
                CellDeclarationExpectation::Total(0),
                SemanticChecks::Shape(super::SegmentWorkShape::CaptureChain(count)),
                &SourceImports::new(),
                None,
                |_| {},
            )
            .unwrap();
        assert_eq!(session.observed(), (1..=count as i64).collect::<Vec<_>>());
        assert_eq!(session.compiler_counts.lock().len(), count);
        session.assert_no_compiler_since_last_effect();
        for ordinal in 1..=count {
            assert!(session
                .resident
                .current_binding_in(session.public, &format!("count{count}Value{ordinal}"))
                .is_some());
        }
    }
}

#[test]
fn produced_capture_types_cross_a_declaration_barrier_without_replaying_effects() {
    let mut session = SemanticSession::new();
    let history = render_history(
        23,
        &[
            HistoryOperation::Capture,
            HistoryOperation::PureBindInt(1),
            HistoryOperation::ObserveCapture,
        ],
        false,
    );
    assert_eq!(ghc_trace(&history.oracle), [23]);
    session
        .execute_history("produced_types_across_declaration", &history)
        .unwrap();
    assert_eq!(session.observed(), [23]);
    session.assert_only_publication_join_since_last_effect();
    let published = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let declaration_surface = session
        .resident
        .exact_exports_in_namespace(
            session.public,
            tidepool_toolchain::declaration_join::ExportNamespace::Value,
            &["historyCaptured"],
        )
        .unwrap();
    assert_eq!(
        declaration_surface.source_module(),
        Some(tidepool_repr::SessionModule::lib(published.declaration_tip))
    );
    let [declaration] = declaration_surface.declarations().unwrap() else {
        panic!("published barrier must retain exactly one certified declaration export");
    };
    assert_eq!(
        declaration.kind,
        tidepool_toolchain::declaration_join::DeclarationKind::Value
    );
    assert_eq!(
        declaration.head.namespace,
        tidepool_toolchain::declaration_join::ExportNamespace::Value
    );
    assert_eq!(declaration.head.occurrence, "historyCaptured");
    assert!(session
        .resident
        .current_binding_in(session.public, "historyValue0")
        .is_some());
    session
        .execute("produced_type_reuse", "segmentRecord historyCaptured", 0)
        .unwrap();
    assert_eq!(session.observed(), [23, 23]);
    session.assert_no_compiler_since_last_effect();

    // This Original captures a value published by a previous World. Its later
    // consumer names only the Original, so loading it must retain the value's
    // interface transitively across the declaration preparation phase.
    let before_capture = Arc::clone(&session.trace);
    session
        .execute_observed(
            "previous_world_value_through_original",
            include_str!("fixtures/typed-segment-previous-world-original.hs"),
            CellDeclarationExpectation::Total(1),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |program| {
                assert_eq!(
                    before_capture.lock().as_slice(),
                    &[23, 23],
                    "preparing the new Original cannot execute its later consumer"
                );
                assert_eq!(program.items().len(), 3);
                assert!(program.items()[1]
                    .checked_item()
                    .planned_declaration()
                    .is_some());
                let unrelated = program.items()[0]
                    .native()
                    .expect("the unrelated binding is a real preceding staged value");
                let later = program.items()[2]
                    .native()
                    .expect("the later stage consumes the new Original");
                assert!(
                    later.required_native_imports().all(|(symbol, generation)| {
                        symbol.occurrence != "unrelatedBeforeOriginal"
                            || Some(generation) != unrelated.generation()
                    }),
                    "the new Original consumer must not demand the unrelated staged value"
                );
            },
        )
        .unwrap();
    assert_eq!(session.observed(), [23, 23, 23]);
    session
        .execute(
            "previous_world_original_fresh_consumer",
            "segmentRecord previousWorldCapture",
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [23, 23, 23, 23]);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn inherited_prior_stage_capture_preserves_effect_metadata_without_replay() {
    use tidepool_toolchain::compiler_world::WorldCellInputOrigin;

    let mut session = SemanticSession::new();
    let source = include_str!("fixtures/typed-segment-inherited-effect-capture.hs")
        .replace("__EFFECT_ROW__", session.effects.row());
    let imports = SourceImports::from_specs(["qualified Control.Monad.Freer as StageEff"]);
    let before_effects = Arc::clone(&session.trace);
    session
        .observe_compiler_work(|session| {
            session.execute_observed(
                "inherited_effect_capture",
                &source,
                CellDeclarationExpectation::Total(1),
                SemanticChecks::None,
                &imports,
                None,
                |program| {
                    assert!(before_effects.lock().is_empty());
                    let last = program.items().last().unwrap().checked_item();
                    let selected = last.world_selected_runtime_inputs();
                    let captured = selected
                        .inputs()
                        .iter()
                        .find(|input| input.occurrence() == "inheritedEffectValue")
                        .expect("the effectful declaration retains its original produced value");
                    let WorldCellInputOrigin::PriorStage { producer, consumer } = captured.origin()
                    else {
                        panic!("the same cell's value must retain prior-stage provenance");
                    };
                    assert!(producer < consumer);
                    assert!(
                        consumer < last.index(),
                        "inherited selection keeps the original consumer, not the final stage"
                    );
                    assert!(program.items()[consumer]
                        .checked_item()
                        .planned_declaration()
                        .is_some());
                },
            )
        })
        .unwrap();
    assert_eq!(session.observed(), [11, 23]);
    session.assert_only_publication_join_since_last_effect();
    session
        .execute("reuse_inherited_effect", "inheritedEffectAction", 0)
        .unwrap();
    assert_eq!(session.observed(), [11, 23, 23]);
    session.assert_no_compiler_since_last_effect();
    session
        .execute("first_historical_effect_demand", "unreachedEffectAction", 0)
        .unwrap();
    assert_eq!(session.observed(), [11, 23, 23, 997]);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn first_historical_result_site_demand_preserves_original_source() {
    use tidepool_toolchain::linked_native::NativeCodeGrant;

    let mut session = SemanticSession::new();
    let imports = SourceImports::from_specs([
        "qualified Tidepool.Agent.Watch as Watch",
        "qualified Tidepool.Agent.Reply.Internal as Reply",
        "qualified Tidepool.Agent.Ref.Internal as Ref",
        "qualified Data.Text as T",
    ]);
    let original_source = session.public_source.original_source().clone();
    let source_scope = session.public;
    let caller = session
        .resident
        .mint_notebook_scope_with_lease(None)
        .unwrap();
    let caller_source = caller.original_source().clone();
    assert!(!Arc::ptr_eq(&original_source, &caller_source));
    assert!(!original_source
        .source_admission()
        .same_owner(caller_source.source_admission()));
    assert!(!caller_source
        .source_admission()
        .depends_on(original_source.source_admission()));
    session.public = caller.scope();
    session.public_source = caller;
    session
        .resident
        .set_run_context(SessionRunContext {
            lexical_scope: session.public,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_from_original_for(
        &mut session.resident,
        &session.recipe,
        &session.public_source,
        &original_source,
    );
    execute_semantic_cell(
        &mut session.resident,
        &session.public_source,
        Some(original_source.clone()),
        &session.recipe,
        None,
        "declare_unreached_result",
        include_str!("fixtures/typed-segment-historical-result.hs"),
        CellDeclarationExpectation::Total(1),
        SemanticChecks::None,
        &imports,
        None,
        |_| {},
    )
    .unwrap();
    assert_eq!(session.observed(), [11]);
    let declaration_scope = session.public;
    // This observes physical custody, not native offer authorization. Cold
    // World capture must select the already-issued authored implementation.
    let (descriptors, graph) = session
        .resident
        .historical_source_graph_in_for_test(session.public);
    let authored = descriptors
        .iter()
        .filter(|descriptor| {
            descriptor.kind == ArtifactKind::OriginalModule
                && descriptor.owner.module == "Tidepool.Session.Lib.G1"
        })
        .collect::<Vec<_>>();
    assert_eq!(authored.len(), 1);
    assert!(
        graph.native_groups.iter().any(|group| {
            group.binding.artifact() == authored[0].id && group.original_ordinal == 3
        }),
        "the exact authored helper group remains in pre-capture custody"
    );
    bootstrap_world_for(
        &mut session.resident,
        &session.recipe,
        &session.public_source,
    );
    let source_records = session
        .resident
        .historical_source_records_in_for_test(session.public);
    assert!(!source_records.is_empty());
    let installed = session
        .resident
        .native_source_codes_in_for_test(session.public);
    let selected = Arc::new(CaptureMutex::new(Vec::new()));
    let observed = selected.clone();
    // This Request is only a typed value carrier for the pure result projection.
    // No reply or request authority is exercised by this fixture.
    let outcome = session.execute_observed(
        "first_historical_result_demand",
        include_str!("fixtures/typed-segment-historical-result-demand.hs"),
        CellDeclarationExpectation::Total(0),
        SemanticChecks::None,
        &imports,
        None,
        move |program| {
            let mut receiving_targets = Vec::new();
            for item in program.items() {
                let Some(native) = item.native_products() else { continue };
                let products = native.native_source_products().unwrap();
                let linked = products.linked_native_target().unwrap();
                let mut helper = None;
                for row in products.groups() {
                    if !row.group().group().binders().iter().any(|binder| binder.occurrence.contains("unreachedAwait")) {
                        continue;
                    }
                    let sites = row.group().group().definitions().sites();
                    if sites.is_empty() { continue; }
                    assert!(row.physical_current().is_none(), "helper must be historical");
                    let acquired = linked.acquired().find(|acquired| matches!(acquired.grant(), NativeCodeGrant::Home { binding, .. } if binding == row.binding())).unwrap();
                    assert!(!installed.contains(&acquired.code().id()), "helper must not already have an anchor");
                    eprintln!("historical_result_precondition acquired={:?} code={:?} sites={}", acquired.occurrence(), acquired.code().id(), sites.len());
                    observed.lock().push((acquired.occurrence(), acquired.code().id(), sites[0].site));
                    helper = Some(acquired);
                }
                if let Some(helper) = helper { receiving_targets.push((products, helper)); }
            }
            assert!(receiving_targets.len() >= 2, "two genuine consumers select the helper");
            let (first, first_group) = &receiving_targets[0];
            let (second, second_group) = &receiving_targets[1];
            let first_target = first.linked_native_target().unwrap();
            let second_target = second.linked_native_target().unwrap();
            assert!(!Arc::ptr_eq(first_target, second_target));
            assert_eq!(first_group.code().id(), second_group.code().id());
            assert!(matches!(
                first.physical_group_for(first_target, first_group).unwrap(),
                tidepool_toolchain::artifacts::PhysicalNativeGroup::Historical(_)
            ));
            assert!(matches!(
                second.physical_group_for(second_target, second_group).unwrap(),
                tidepool_toolchain::artifacts::PhysicalNativeGroup::Historical(_)
            ));
            assert!(first.physical_group_for(second_target, second_group).is_err(), "equal code cannot replace the exact receiving source issuer");
            assert!(second.physical_group_for(first_target, first_group).is_err());
            assert!(!observed.lock().is_empty(), "selected historical helper must own protected result sites");
        },
    );
    if let Err(ResidentError::Prepared(PreparedRuntimeError::CertifiedTargetOwners {
        reason: crate::session::CertifiedTargetOwnershipRefusal::MissingHistoricalSource(detail),
        ..
    })) = &outcome
    {
        assert!(
            selected
                .lock()
                .iter()
                .any(|(acquired, code, _)| *acquired == detail.acquired && *code == detail.code),
            "refusal must name the selected helper"
        );
    }
    outcome.unwrap();
    assert_eq!(session.observed(), [11, 997]);
    for (_, code, site) in selected.lock().iter() {
        let sources = session
            .resident
            .native_source_for_site_for_test(*code, *site)
            .unwrap();
        assert!(
            !sources.is_empty(),
            "selected protected group remains installed"
        );
        assert!(
            sources
                .iter()
                .all(|source| Arc::ptr_eq(source, &original_source)),
            "installed facts retain producer A"
        );
        assert!(
            sources
                .iter()
                .all(|source| !Arc::ptr_eq(source, &caller_source)),
            "caller B cannot restamp historical sites"
        );
    }
    let fence = original_source.source_admission().fence_if_idle().unwrap();
    // B admits work while A is fenced: the negative case cannot be explained
    // by an inherited source prerequisite or by an expired issuer object.
    original_source.validate_source_issuer().unwrap();
    let admitted_b = caller_source
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| owner.admit(None),
        )
        .unwrap();
    assert!(admitted_b.close().resources_retired());
    admitted_b.into_outcome().action.unwrap();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let native_before = session
        .resident
        .native_source_codes_in_for_test(session.public);
    let checked_int = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let int_observed = checked_int.clone();
    let int_installed = native_before.clone();
    let refused = session.execute_observed(
        "fenced_historical_result_demand",
        "blockedWaiting <- pure (unreachedIntAwait (Reply.Request (Reply.RequestId 18) (Ref.internalAgentRef 17 1))); segmentRecord (998 :: Int)",
        CellDeclarationExpectation::Total(0), SemanticChecks::None, &imports, None,
        move |program| {
            for item in program.items() {
                let Some(native) = item.native_products() else { continue };
                let products = native.native_source_products().unwrap();
                let linked = products.linked_native_target().unwrap();
                for row in products.groups() {
                    if row.group().group().binders().iter().any(|binder| binder.occurrence.contains("unreachedIntAwait"))
                        && !row.group().group().definitions().sites().is_empty() {
                        assert!(row.physical_current().is_none());
                        let acquired = linked.acquired().find(|acquired| matches!(acquired.grant(), NativeCodeGrant::Home { binding, .. } if binding == row.binding())).unwrap();
                        assert!(!int_installed.contains(&acquired.code().id()));
                        int_observed.store(true, std::sync::atomic::Ordering::Release);
                    }
                }
            }
            assert!(int_observed.load(std::sync::atomic::Ordering::Acquire));
        },
    ).unwrap_err();
    assert!(checked_int.load(std::sync::atomic::Ordering::Acquire));
    assert!(
        matches!(refused, ResidentError::Prepared(PreparedRuntimeError::SourceAdmission(
        crate::session::SourceAdmissionError::Closed { scope, phase: crate::session::SourceAdmissionPhase::Fenced { .. } }
    )) if scope == original_source.scope()),
        "fresh native installation requires A's actual admission: {refused:?}"
    );
    assert_eq!(session.observed(), [11, 997]);
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    assert_eq!(
        session
            .resident
            .native_source_codes_in_for_test(session.public),
        native_before
    );
    fence.reopen(&original_source).unwrap();
    session.resident.retire_scope(declaration_scope);
    session.resident.retire_scope(source_scope);
    assert!(
        source_records
            .iter()
            .all(|record| record.upgrade().is_none()),
        "retiring the declaration scope releases the runtime association records"
    );
}

#[test]
fn transitive_prior_home_chain_preserves_historical_and_produced_captures() {
    use tidepool_toolchain::compiler_world::{DependencyTerminalOrigin, WorldCellInputOrigin};

    let mut session = SemanticSession::new();
    session
        .execute(
            "chain_base",
            "chainBase <- segmentRecord (5 :: Int) >> pure (5 :: Int)",
            0,
        )
        .unwrap();
    let original = session
        .resident
        .current_binding_in(session.public, "chainBase")
        .unwrap();
    session
        .execute(
            "chain_historical",
            include_str!("fixtures/typed-segment-transitive-home-base.hs"),
            1,
        )
        .unwrap();
    session
        .execute("shadow_chain_base", "chainBase <- pure (900 :: Int)", 0)
        .unwrap();
    let replacement = session
        .resident
        .current_binding_in(session.public, "chainBase")
        .unwrap();
    assert_ne!(original.0, replacement.0);
    let before_effects = Arc::clone(&session.trace);
    session
        .observe_compiler_work(|session| {
            session.execute_observed(
                "transitive_home_chain",
                include_str!("fixtures/typed-segment-transitive-home-chain.hs"),
                CellDeclarationExpectation::Total(2),
                SemanticChecks::None,
                &SourceImports::new(),
                None,
                |program| {
                    assert_eq!(before_effects.lock().as_slice(), &[5]);
                    let declarations = program
                        .items()
                        .iter()
                        .filter(|item| item.checked_item().planned_declaration().is_some())
                        .map(|item| item.checked_item().index())
                        .collect::<Vec<_>>();
                    let [first, second] = declarations.as_slice() else {
                        panic!("the chain must cross two independently issued declaration stages");
                    };
                    assert!(
                        first + 1 < *second,
                        "a real binding separates the declarations"
                    );
                    let last = program.items().last().unwrap().checked_item();
                    assert!(*second < last.index());
                    let selected = last.world_selected_runtime_inputs();
                    assert!(
                    selected.inputs().iter().any(|input| {
                        input.occurrence() == "chainCurrentValue"
                            && matches!(input.origin(), WorldCellInputOrigin::PriorStage {
                            producer, consumer
                        } if producer < consumer && consumer == *first && consumer < last.index())
                    }),
                    "the final consumer inherits the first declaration's exact produced capture"
                );
                    let terminals = last
                        .world_stage_dependencies()
                        .terminals()
                        .collect::<Vec<_>>();
                    assert!(
                        terminals.iter().any(|terminal| {
                            terminal.origin() == DependencyTerminalOrigin::NativeOriginal
                                && terminal.identity().module == original.1.module_name()
                                && terminal.generation() == original.1.gen.0
                        }),
                        "the chain retains the historical declaration's old value terminal"
                    );
                    assert!(
                        terminals.iter().all(|terminal| {
                            terminal.identity().module != replacement.1.module_name()
                        }),
                        "the visible replacement cannot rebind the historical edge"
                    );
                },
            )
        })
        .unwrap();
    assert_eq!(session.observed(), [5, 11, 30]);
    session.assert_only_publication_join_since_last_effect();
    session
        .execute("reuse_transitive_chain", "segmentRecord (chainTail 3)", 0)
        .unwrap();
    assert_eq!(session.observed(), [5, 11, 30, 31]);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn checked_resume_uses_the_parked_owner_and_refuses_revocation_before_effects() {
    use crate::session::{
        ResidentHole, ResidentResumeError, SessionError, SessionTransitionReason,
    };
    #[derive(Clone, Copy)]
    enum Scenario {
        Complete,
        CompleteObservation,
        Abort,
        FenceBeforeCommit,
        RevokedScope,
        RevokedOwner,
    }
    for scenario in [
        Scenario::Complete,
        Scenario::CompleteObservation,
        Scenario::Abort,
        Scenario::FenceBeforeCommit,
        Scenario::RevokedScope,
        Scenario::RevokedOwner,
    ] {
        let mut session = SemanticSession::new();
        let original = session.public_source.original_source().clone();
        let execution = Arc::new(
            source_action_with_original(&mut session.resident, original.clone(), |resident, _| {
                resident.begin_private_execution(session.public)
            })
            .unwrap(),
        );
        let source = include_str!("fixtures/typed-segment-checked-resume.hs");
        let observing = matches!(scenario, Scenario::CompleteObservation);
        let source = if observing {
            source.strip_prefix("parkedValue <- ").unwrap()
        } else {
            source
        };
        let specification = fixture_cell_recipe(&session.recipe, source, &SourceImports::new());
        let admission =
            plan_fixture_specification_for(&mut session.resident, specification, execution.clone())
                .unwrap();
        let prepared = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| prepare_cell_program_admitted(owner, admission, report),
            )
            .unwrap();
        let (checked, program) = finish_cell_program_admitted(prepared).unwrap();
        let prefix = session
            .resident
            .begin_cell_program(program)
            .unwrap()
            .unwrap();
        let reservation =
            source_action_with_original(&mut session.resident, original.clone(), |resident, _| {
                resident.admit_checked_item(prefix.clone(), checked.checked_item(0).unwrap())
            })
            .unwrap();
        let TurnResult::Bind {
            bound, compiled, ..
        } = consume_cell_program_item(reservation.clone()).unwrap()
        else {
            panic!("checked fixture is one authored binding");
        };
        session
            .resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let parked = source_action_with_original(
            &mut session.resident,
            original.clone(),
            |resident, report| {
                if observing {
                    assert!(bound.is_empty());
                    return resident.run_discarding_result(compiled.code(), report);
                }
                resident.run_bind_with_sites(
                    "parkedValue",
                    compiled.code(),
                    &bound[0],
                    reservation.value_generation().unwrap(),
                    report,
                )
            },
        )
        .unwrap();
        let crate::session::ResidentOutcome::Suspended { hole, .. } = parked else {
            panic!("the real Console request must park the checked binding");
        };
        assert_eq!(session.observed(), [1]);
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
        let rewrapped = ResidentHole::plain(hole.cont_id());
        // The saved owner determines lexical scope; changing checkout context
        // cannot replace it with the caller's public lexical environment.
        session
            .resident
            .set_run_context(SessionRunContext {
                lexical_scope: session.public,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        match scenario {
            Scenario::Complete | Scenario::CompleteObservation => {
                let completed = source_action_with_original(
                    &mut session.resident,
                    original,
                    |resident, report| resident.resume_classified(rewrapped.clone(), (), report),
                )
                .unwrap();
                assert!(matches!(
                    (observing, completed),
                    (
                        true,
                        crate::session::ResidentOutcome::CompletedWithoutResult { .. }
                    ) | (false, crate::session::ResidentOutcome::Completed { .. })
                ));
                assert_eq!(session.observed(), [1, 2]);
                assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 1);
                assert_eq!(
                    session
                        .resident
                        .current_binding_in(execution.private_scope(), "parkedValue")
                        .is_some(),
                    !observing
                );
                let repeated = tidepool_testing::with_settlement(|report| {
                    session.resident.resume_classified(rewrapped, (), report)
                });
                assert!(matches!(
                    repeated,
                    Err(ResidentResumeError::Rejected(
                        ResidentError::WrongContinuation { .. }
                    ))
                ));
                assert_eq!(session.observed(), [1, 2]);
            }
            Scenario::Abort => {
                let aborted = session.resident.abort_continuation(hole.cont_id());
                assert!(aborted.is_ok());
                assert_eq!(session.observed(), [1]);
                assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
                assert!(session
                    .resident
                    .freeze_private_execution(&execution)
                    .is_err());
            }
            Scenario::FenceBeforeCommit => {
                let fenced = Arc::new(std::sync::Mutex::new(None));
                let observed_fence = fenced.clone();
                let gate = original.source_admission().clone();
                let pending_prefix = prefix.clone();
                let observer = Arc::new(move |event| {
                    if matches!(
                        event,
                        crate::session::resident::ResidentContinuationEvent::Retired(_)
                    ) {
                        assert_eq!(pending_prefix.snapshot().compiler_prefix().next_item(), 0);
                        let gate = gate.clone();
                        let fence = std::thread::spawn(move || gate.fence())
                            .join()
                            .unwrap()
                            .unwrap();
                        *observed_fence.lock().unwrap() = Some(fence);
                    }
                });
                let refused = session
                    .resident
                    .with_continuation_observer(observer, |resident| {
                        source_action_with_original(resident, original, |resident, report| {
                            resident.resume_classified(rewrapped, (), report)
                        })
                    });
                assert!(
                    fenced.lock().unwrap().is_some(),
                    "the actual consumed continuation reached capture"
                );
                let failure = refused.expect_err("fenced source cannot publish the capture");
                assert!(
                    matches!(
                        &failure,
                        ResidentResumeError::Consumed(ResidentError::TurnFinalization { source, .. })
                            if matches!(source.as_ref(), ResidentError::Session(
                                SessionError::SourceAdmission(crate::session::SourceAdmissionError::Closed { .. })
                            ))
                    ),
                    "{failure:?}"
                );
                assert_eq!(
                    session.observed(),
                    [1, 2],
                    "completed effects are not replayed or rolled back"
                );
                assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
                assert!(session
                    .resident
                    .current_binding_in(execution.private_scope(), "parkedValue")
                    .is_none());
                assert!(session
                    .resident
                    .retained_checked_value_artifact(tidepool_repr::SessionModule::val(
                        reservation.value_generation().unwrap()
                    ))
                    .is_none());
                assert!(session
                    .resident
                    .freeze_private_execution(&execution)
                    .is_err());
            }
            Scenario::RevokedScope | Scenario::RevokedOwner => {
                let expected = if matches!(scenario, Scenario::RevokedScope) {
                    session.resident.retire_scope(execution.private_scope());
                    SessionTransitionReason::ScopeRevoked
                } else {
                    let next = execution.owner.epoch().checked_add(1).unwrap();
                    execution
                        .owner
                        .with_source_transition(|transition| transition.advance_epoch(next));
                    SessionTransitionReason::OwnerChanged
                };
                let refused = tidepool_testing::with_settlement(|report| {
                    session.resident.resume_classified(rewrapped, (), report)
                });
                assert!(
                    matches!(refused, Err(ResidentResumeError::Rejected(ResidentError::Session(SessionError::TransitionRefused(reason)))) if reason == expected)
                );
                assert_eq!(
                    session.observed(),
                    [1],
                    "revocation must refuse before the second effect"
                );
                assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
                // Refusal leaves the continuation parked; explicit retirement
                // must release its captured owner without executing it.
                assert!(session.resident.abort_continuation(hole.cont_id()).is_ok());
            }
        }
        drop(hole);
        drop(reservation);
        drop(compiled);
        drop(prefix);
        drop(checked);
        drop(execution);
        assert_eq!(session.resident.outstanding_custody(), 0);
    }
}

#[test]
fn historical_native_captures_bind_the_original_value_after_shadowing() {
    use tidepool_toolchain::compiler_world::DependencyTerminalOrigin;
    for (label, source) in [
        (
            "inline_historical_capture",
            include_str!("fixtures/typed-segment-inline-native-capture.hs"),
        ),
        (
            "noinline_historical_capture",
            include_str!("fixtures/typed-segment-noinline-native-capture.hs"),
        ),
    ] {
        let mut session = SemanticSession::new();
        session
            .execute(label, "historyValue0 <- pure (23 :: Int)", 0)
            .unwrap();
        let original = session
            .resident
            .current_binding_in(session.public, "historyValue0")
            .unwrap();
        let original_interface = session
            .resident
            .retained_checked_value_artifact(original.1)
            .unwrap()
            .certified_interface()
            .artifact_id();
        session.execute(label, source, 1).unwrap();
        session
            .execute(label, "historyValue0 <- pure (91 :: Int)", 0)
            .unwrap();
        let replacement = session
            .resident
            .current_binding_in(session.public, "historyValue0")
            .unwrap();
        assert_ne!(original.0, replacement.0);
        assert_ne!(original.1, replacement.1);
        let before_effects = Arc::clone(&session.trace);
        session
            .execute_observed(
                label,
                "segmentRecord historicalCapture",
                CellDeclarationExpectation::Total(0),
                SemanticChecks::None,
                &SourceImports::new(),
                None,
                |program| {
                    assert!(before_effects.lock().is_empty());
                    let terminals = program
                        .items()
                        .iter()
                        .flat_map(|item| {
                            item.checked_item()
                                .world_stage_dependencies()
                                .terminals()
                        })
                        .collect::<Vec<_>>();
                    assert!(terminals.iter().any(|terminal| {
                        terminal.origin() == DependencyTerminalOrigin::NativeOriginal
                            && terminal.identity().module == original.1.module_name()
                            && terminal.generation() == original.1.gen.0
                            && terminal.binding().artifact == original_interface
                    }), "the actual selected NativeOriginal occurrence must retain the historical value");
                    assert!(terminals.iter().all(|terminal| {
                        terminal.identity().module != replacement.1.module_name()
                    }), "the new visible spelling cannot replace the captured dependency");
                },
            )
            .unwrap();
        assert_eq!(session.observed(), [23]);
        session.assert_no_compiler_since_last_effect();
        session
            .execute(label, "segmentRecord historyValue0", 0)
            .unwrap();
        assert_eq!(session.observed(), [23, 91]);
        let before_retirement = session.resident.residency().unwrap().persistent_roots;
        let retired = session.resident.retire_scope(session.public);
        assert!(retired.roots_released > 0);
        assert_eq!(
            session.resident.residency().unwrap().persistent_roots,
            before_retirement - retired.roots_released,
            "retiring the runtime owner releases its actual prepared binding roots"
        );
    }
}

struct NativeOpacityCase {
    label: &'static str,
    declaration: &'static str,
    instance: Option<&'static str>,
    observation: &'static str,
    strict_argument: Option<&'static str>,
    expected: &'static [i64],
}

fn assert_native_declaration_keeps_its_historical_capture(case: NativeOpacityCase) {
    use tidepool_toolchain::compiler_world::DependencyTerminalOrigin;

    let declarations = [
        include_str!("fixtures/typed-segment-opacity-oracle-seed.hs"),
        case.declaration,
        case.instance.unwrap_or(""),
    ]
    .join("\n");
    let oracle = [
        include_str!("fixtures/typed-segment-opacity-oracle-actions.hs"),
        case.observation,
        include_str!("fixtures/typed-segment-opacity-visible-seed.hs"),
    ]
    .join("\n");
    assert_eq!(
        ghc_trace_with_declarations(&declarations, &oracle),
        case.expected
    );

    let mut session = SemanticSession::new();
    session
        .execute(
            case.label,
            include_str!("fixtures/typed-segment-opacity-seed.hs"),
            0,
        )
        .unwrap();
    let original = session
        .resident
        .current_binding_in(session.public, "opacitySeed")
        .unwrap();
    let original_interface = session
        .resident
        .retained_checked_value_artifact(original.1)
        .unwrap()
        .certified_interface()
        .artifact_id();
    let mut declared = None;
    session
        .execute_observed(
            case.label,
            case.declaration,
            CellDeclarationExpectation::Total(1),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |program| {
                let certificates = program
                    .items()
                    .iter()
                    .filter_map(|item| item.checked_item().planned_declaration())
                    .collect::<Vec<_>>();
                let [certificate] = certificates.as_slice() else {
                    panic!("one actual native-authored declaration");
                };
                declared = Some(native_declaration_original(certificate));
            },
        )
        .unwrap();
    assert_eq!(
        session.observed(),
        [23],
        "declaration preparation cannot replay the seed effect"
    );
    session
        .execute(
            case.label,
            include_str!("fixtures/typed-segment-opacity-shadow.hs"),
            0,
        )
        .unwrap();
    let replacement = session
        .resident
        .current_binding_in(session.public, "opacitySeed")
        .unwrap();
    assert_ne!(original.0, replacement.0);
    assert_ne!(original.1, replacement.1);
    if let Some(instance) = case.instance {
        session.execute(case.label, instance, 1).unwrap();
    }
    assert_eq!(
        session.observed(),
        [23],
        "later instance preparation cannot replay the seed effect"
    );
    if let Some(strict_argument) = case.strict_argument {
        let oracle = [
            include_str!("fixtures/typed-segment-opacity-oracle-actions.hs"),
            strict_argument,
        ]
        .join("\n");
        let oracle = ghc_oracle_with_language("", &declarations, &oracle);
        assert!(!oracle.status.success());
        assert!(String::from_utf8_lossy(&oracle.stderr).contains("strict historical argument"));
        let error = session.execute(case.label, strict_argument, 0).unwrap_err();
        assert!(
            is_raised_exception(&error),
            "strict native argument must fail before observation: {error:?}"
        );
        assert_eq!(session.observed(), [23]);
    }
    let (artifact, issued_groups) = declared.unwrap();
    let before_effects = Arc::clone(&session.trace);
    session.execute_observed(
        case.label, case.observation, CellDeclarationExpectation::Total(0),
        SemanticChecks::None, &SourceImports::new(), None,
        |program| {
            assert_eq!(before_effects.lock().as_slice(), &[23], "compilation cannot execute the consumer");
            let terminals = program.items().iter().flat_map(|item| {
                item.checked_item().world_stage_dependencies().terminals()
            }).collect::<Vec<_>>();
            assert!(terminals.iter().any(|terminal| {
                terminal.origin() == DependencyTerminalOrigin::NativeOriginal
                    && terminal.identity().module == original.1.module_name()
                    && terminal.generation() == original.1.gen.0
                    && terminal.binding().artifact == original_interface
            }), "native code must retain the original seed's exact interface and generation");
            assert!(terminals.iter().all(|terminal| terminal.identity().module != replacement.1.module_name()),
                "the visible replacement cannot rebind the captured native dependency");
            let mut demanded_original = false;
            for products in program.items().iter().filter_map(|item| item.native_products()) {
                let selected = products.artifact_view().selected_native_groups();
                let selected_original = selected.iter().any(|group| group.artifact == artifact);
                demanded_original |= selected_original;
                if selected_original {
                    let groups = products.artifact_view().capture_graph_selection().native_groups.into_iter()
                        .filter(|group| group.binding.artifact() == artifact && selected.contains(&NativeGroupKey {
                            artifact, original_ordinal: group.original_ordinal,
                        })).collect::<BTreeSet<_>>();
                    assert!(!groups.is_empty());
                    assert!(groups.is_subset(&issued_groups), "later executable demand must keep the declaration's exact native issuers");
                }
            }
            assert!(demanded_original, "the later consumer must select that actual Original, including authored INLINE code");
        },
    ).unwrap();
    assert_eq!(session.observed(), case.expected[..case.expected.len() - 1]);
    session.assert_no_compiler_since_last_effect();
    session
        .execute(
            case.label,
            include_str!("fixtures/typed-segment-opacity-visible-seed.hs"),
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), case.expected);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn native_class_default_keeps_its_captured_seed_after_shadowing() {
    assert_native_declaration_keeps_its_historical_capture(NativeOpacityCase {
        label: "native_single_default_capture",
        declaration: include_str!("fixtures/typed-segment-opacity-default-class.hs"),
        instance: Some(include_str!(
            "fixtures/typed-segment-opacity-default-instance.hs"
        )),
        observation: include_str!("fixtures/typed-segment-opacity-default-observe.hs"),
        strict_argument: None,
        expected: &[23, 23, 91],
    });
}

#[test]
fn native_class_default_calls_its_explicit_sibling_after_shadowing() {
    assert_native_declaration_keeps_its_historical_capture(NativeOpacityCase {
        label: "native_sibling_default_capture",
        declaration: include_str!("fixtures/typed-segment-opacity-sibling-class.hs"),
        instance: Some(include_str!(
            "fixtures/typed-segment-opacity-sibling-instance.hs"
        )),
        observation: include_str!("fixtures/typed-segment-opacity-sibling-observe.hs"),
        strict_argument: None,
        expected: &[23, 28, 5, 91],
    });
}

#[test]
fn native_inline_specialized_function_keeps_its_strict_historical_capture() {
    assert_native_declaration_keeps_its_historical_capture(NativeOpacityCase {
        label: "native_inline_specialized_capture",
        declaration: include_str!("fixtures/typed-segment-opacity-specialized-function.hs"),
        instance: None,
        observation: include_str!("fixtures/typed-segment-opacity-specialized-observe.hs"),
        strict_argument: Some(include_str!(
            "fixtures/typed-segment-opacity-specialized-bottom.hs"
        )),
        expected: &[23, 23, 91],
    });
}

// Authored declarations retain their actual issued Original and graph identity;
// INLINE controls optimization but never grants lexical SOURCE authority.
fn native_declaration_original(
    certificate: &tidepool_toolchain::declaration_join::CertifiedAuthoredDeclaration,
) -> (
    tidepool_toolchain::artifact_inventory::ArtifactId,
    BTreeSet<tidepool_toolchain::artifact_inventory::NativeGroupBinding>,
) {
    let owner = certificate.product().owner();
    let view = certificate.artifact_view();
    let artifact = view
        .descriptors()
        .into_iter()
        .find(|descriptor| {
            descriptor.kind == ArtifactKind::OriginalModule
                && descriptor.owner.unit == owner.unit
                && descriptor.owner.module == owner.module
        })
        .expect("authored certificate retains its actual Original carrier")
        .id;
    let groups = view
        .capture_graph_selection()
        .native_groups
        .into_iter()
        .filter(|group| group.binding.artifact() == artifact)
        .collect::<BTreeSet<_>>();
    assert!(!groups.is_empty(), "the actual Original owns native groups");
    (artifact, groups)
}

#[test]
fn same_cell_native_capture_demands_only_the_referenced_prior_output() {
    use tidepool_toolchain::compiler_world::DependencyTerminalOrigin;
    let mut session = SemanticSession::new();
    session
        .execute("same_cell_native", "historyValue0 <- pure (23 :: Int)", 0)
        .unwrap();
    let original = session
        .resident
        .current_binding_in(session.public, "historyValue0")
        .unwrap();
    let original_interface = session
        .resident
        .retained_checked_value_artifact(original.1)
        .unwrap()
        .certified_interface()
        .artifact_id();
    let mut historical = None;
    session
        .execute_observed(
            "same_cell_native",
            include_str!("fixtures/typed-segment-inline-native-capture.hs"),
            CellDeclarationExpectation::Total(1),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |program| {
                let declarations = program
                    .items()
                    .iter()
                    .filter_map(|item| item.checked_item().planned_declaration())
                    .collect::<Vec<_>>();
                let [certificate] = declarations.as_slice() else {
                    panic!("one actual historical declaration");
                };
                historical = Some(native_declaration_original(certificate));
            },
        )
        .unwrap();
    let (historical_artifact, historical_groups) = historical.unwrap();
    session
        .execute("same_cell_native", "historyValue0 <- pure (91 :: Int)", 0)
        .unwrap();
    let replacement = session
        .resident
        .current_binding_in(session.public, "historyValue0")
        .unwrap();
    assert_ne!(original.0, replacement.0);
    assert_ne!(original.1, replacement.1);

    for (label, source, used) in [
        (
            "same_cell_native",
            include_str!("fixtures/typed-segment-same-cell-native-capture.hs"),
            true,
        ),
        (
            "unused_same_cell_native",
            include_str!("fixtures/typed-segment-unused-same-cell-native-capture.hs"),
            false,
        ),
    ] {
        let before_effects = Arc::clone(&session.trace);
        session.execute_observed(
            label, source, CellDeclarationExpectation::Total(1),
            SemanticChecks::None, &SourceImports::new(), None,
            |program| {
                assert_eq!(before_effects.lock().as_slice(), if used { &[][..] } else { &[23][..] },
                    "preparation cannot replay or execute the historical observation");
                let declarations = program.items().iter().filter_map(|item| item.checked_item().planned_declaration()).collect::<Vec<_>>();
                let [declaration] = declarations.as_slice() else { panic!("one actual same-cell declaration"); };
                let (same_cell_artifact, _) = native_declaration_original(declaration);
                let declaration_view = declaration.artifact_view();
                let retained = declaration_view.selected_native_groups();
                assert!(retained.iter().any(|group| group.artifact == historical_artifact),
                    "even an unused declaration retains the captured historical native closure");
                let retained_issuers = declaration_view.capture_graph_selection().native_groups.into_iter()
                    .filter(|group| group.binding.artifact() == historical_artifact && retained.contains(&NativeGroupKey {
                        artifact: historical_artifact, original_ordinal: group.original_ordinal,
                    })).collect::<BTreeSet<_>>();
                assert!(!retained_issuers.is_empty());
                assert!(retained_issuers.is_subset(&historical_groups),
                    "declaration custody preserves the old Original's exact native issuers");

                let executable = program.items().iter().filter(|item| item.native().is_some()).collect::<Vec<_>>();
                assert!(!executable.is_empty(), "the same cell has an actual executable observation");
                let terminals = executable.iter().flat_map(|item| item.checked_item().world_stage_dependencies().terminals()).collect::<Vec<_>>();
                assert_eq!(terminals.iter().any(|terminal| {
                    terminal.origin() == DependencyTerminalOrigin::NativeOriginal
                        && terminal.identity().module == original.1.module_name()
                        && terminal.generation() == original.1.gen.0
                        && terminal.binding().artifact == original_interface
                }), used, "only the used executable stage demands the exact historical native capture");
                assert!(terminals.iter().all(|terminal| terminal.identity().module != replacement.1.module_name()),
                    "the visible replacement never rebinds the captured dependency");
                if !used {
                    assert!(terminals.iter().all(|terminal| terminal.identity().module != original.1.module_name()),
                        "an unused declaration contributes no old value terminal to the executable stage");
                    assert!(executable.iter().all(|item| item.native().unwrap().required_native_imports().all(|(identity, generation)| {
                        identity.module != original.1.module_name() || generation != original.1.gen.0
                    })), "an unused declaration contributes no old runtime value import");
                }
                let selected = executable.iter().flat_map(|item| item.native_products().unwrap().artifact_view().selected_native_groups()).collect::<BTreeSet<_>>();
                for artifact in [historical_artifact, same_cell_artifact] {
                    assert_eq!(selected.iter().any(|group| group.artifact == artifact), used,
                        "executable group demand follows actual use, separately from retained declaration custody");
                }
                let issuers = executable.iter().flat_map(|item| item.native_products().unwrap().artifact_view().capture_graph_selection().native_groups)
                    .filter(|group| group.binding.artifact() == historical_artifact && selected.contains(&NativeGroupKey {
                        artifact: historical_artifact, original_ordinal: group.original_ordinal,
                    })).collect::<BTreeSet<_>>();
                assert!(issuers.is_subset(&historical_groups), "executable demand keeps the exact old native issuers");
                assert_eq!(!issuers.is_empty(), used, "exact old native issuer demand must be nonvacuous only when used");
            },
        ).unwrap();
        assert_eq!(
            session.observed(),
            if used { &[23][..] } else { &[23, 99][..] }
        );
        session.assert_no_compiler_since_last_effect();
    }
}

#[test]
fn compiler_issued_binding_survives_capture_and_releases_interface_and_root() {
    let mut session = SemanticSession::new();
    let roots = |resident: &ProbeSession| {
        resident
            .residency()
            .map_or(0, |counts| counts.persistent_roots)
    };
    let mut certificate = None;
    session
        .execute_observed(
            "binding_index_real_producer",
            "indexedValue <- pure (41 :: Int)",
            CellDeclarationExpectation::Total(0),
            SemanticChecks::None,
            &SourceImports::new(),
            None,
            |program| {
                let [item] = program.items() else {
                    panic!("producer admits one native binding");
                };
                certificate = Some(
                    item.native()
                        .unwrap()
                        .value_interface_certificate()
                        .unwrap(),
                );
            },
        )
        .unwrap();
    let certificate = certificate.unwrap();
    let original = session
        .resident
        .current_binding_in(session.public, "indexedValue")
        .unwrap();
    assert_eq!(original.1, certificate.owner());
    assert_eq!(
        session.resident.inject_val_modules(),
        [original.1.module_name()]
    );
    assert_eq!(
        session.resident.current_val_modules_in(session.public),
        [original.1.module_name()]
    );
    assert!(Arc::ptr_eq(
        session
            .resident
            .retained_checked_value_artifact(original.1)
            .unwrap(),
        &certificate,
    ));
    let produced_roots = roots(&session.resident);
    assert!(produced_roots > 0);

    // This retained lexical tip, rather than a new certificate or copied value,
    // owns the original root while its issuer's scope is retired.
    let consumer = session
        .resident
        .mint_detached_scope(session.public)
        .unwrap();
    let retired = session.resident.retire_scope(session.public);
    assert_eq!(retired.bindings_retired, 0);
    assert_eq!(retired.roots_released, 0);
    assert_eq!(roots(&session.resident), produced_roots);
    assert!(session
        .resident
        .current_binding_in(session.public, "indexedValue")
        .is_none());
    assert_eq!(
        session
            .resident
            .current_binding_in(consumer, "indexedValue"),
        Some(original.clone())
    );
    assert!(Arc::ptr_eq(
        session
            .resident
            .retained_checked_value_artifact(original.1)
            .unwrap(),
        &certificate,
    ));
    let certificate_lifetime = Arc::downgrade(&certificate);
    drop(certificate);
    session.public = consumer;
    session.public_source = session
        .resident
        .adopt_initial_notebook_scope(consumer)
        .unwrap();
    session
        .resident
        .set_run_context(SessionRunContext {
            lexical_scope: consumer,
            ..SessionRunContext::ROOT
        })
        .unwrap();
    bootstrap_world_for(
        &mut session.resident,
        &session.recipe,
        &session.public_source,
    );
    session
        .execute(
            "binding_index_real_consumer",
            "segmentRecord (indexedValue + 1)",
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [42]);
    // Cell capsules queue lease release outside checkout. Use the lifecycle
    // owner's checkpoint before testing the remaining captured scope's release.
    assert_eq!(session.resident.outstanding_custody(), 0);
    // The expression consumer adds no binding to the inherited value.
    let published = session
        .resident
        .public_visibility_snapshot_in(consumer)
        .unwrap();
    assert_eq!(published.bindings.len(), 1);
    assert!(published.bindings.iter().any(|(_, id)| *id == original.0));
    // Native installs also own package/CAF roots. Retirement must release the
    // binding root from this immediate ledger, rather than return to a cold
    // machine's total before those native artifacts were installed.
    let before_retirement = roots(&session.resident);
    assert!(before_retirement >= produced_roots);
    assert_eq!(
        session
            .resident
            .retained_checked_value_artifact(original.1)
            .map(Arc::as_ptr),
        Some(certificate_lifetime.as_ptr()),
        "the executed consumer retains the original issued certificate until retirement"
    );

    let retired = session.resident.retire_scope(consumer);
    assert_eq!(retired.bindings_retired, 1);
    assert_eq!(retired.roots_released, 1);
    assert_eq!(roots(&session.resident), before_retirement - 1);
    assert!(session
        .resident
        .retained_checked_value_artifact(original.1)
        .is_none());
    assert!(
        certificate_lifetime.upgrade().is_none(),
        "last binding releases the issued certificate"
    );
    assert!(session.resident.inject_val_modules().is_empty());
    assert!(session.resident.current_val_modules_in(consumer).is_empty());
    assert!(session
        .resident
        .current_binding_in(consumer, "indexedValue")
        .is_none());
    assert_eq!(
        session.resident.retire_scope(consumer),
        crate::session::ScopeRetirement::default()
    );
}

#[test]
fn warm_target_selects_previously_unselected_original_native_groups() {
    use tidepool_repr::execution_schema::{
        InventoryOperation, ModuleProductCoverage, ProjectedGroup, RawModuleProduct,
    };
    use tidepool_toolchain::{
        artifact_inventory::{ArtifactDescriptor, NativeRequirementRoot},
        checked_cell::CellProgramItem,
        declaration_join::ExactDeclarationContext,
        linked_native::{AcquiredNativeImport, NativeOccurrenceId},
        recovery_artifacts::CertifiedRecoveryProduct,
    };

    struct Carrier {
        product: CertifiedRecoveryProduct,
        descriptor: ArtifactDescriptor,
        coverage: ModuleProductCoverage,
        body: RawModuleProduct,
    }

    impl Carrier {
        fn read(item: &CellProgramItem) -> (Arc<ExactDeclarationContext>, Vec<Self>) {
            let context = item
                .native_products()
                .unwrap()
                .original_execution_context()
                .unwrap();
            let descriptors = context.artifact_view().descriptors();
            let operation = InventoryOperation::new(Default::default());
            let requirements =
                tidepool_toolchain::prepared_artifact::production_requirements().unwrap();
            let carriers = context
                .recovery_products()
                .into_iter()
                .filter(|product| {
                    product.owner().unit == "main"
                        && product.owner().module == "SegmentProbeSupport"
                })
                .map(|product| {
                    let digest: [u8; 32] = sha2::Sha256::digest(product.product_bytes()).into();
                    assert_eq!(product.owner().product_sha256, digest);
                    let descriptor = descriptors
                        .iter()
                        .find(|descriptor| {
                            descriptor.kind == ArtifactKind::OriginalModule
                                && descriptor.owner.unit == product.owner().unit
                                && descriptor.owner.module == product.owner().module
                                && descriptor.product_sha256 == Some(digest)
                        })
                        .expect("the exact original and its product digest")
                        .clone();
                    let (body, coverage) = operation
                        .parse_recovery_module_product(product.product_bytes(), &requirements)
                        .unwrap();
                    assert_eq!(body.interface, product.interface_bytes());
                    Self {
                        product,
                        descriptor,
                        coverage,
                        body,
                    }
                })
                .collect();
            (context, carriers)
        }

        fn group(&self, name: &str) -> Option<&ProjectedGroup> {
            self.body.groups.iter().find(|group| {
                group
                    .binders()
                    .iter()
                    .any(|binder| binder.module == self.body.module && binder.occurrence == name)
            })
        }

        fn key(&self, group: &ProjectedGroup) -> NativeGroupKey {
            NativeGroupKey {
                artifact: self.descriptor.id,
                original_ordinal: group.original_ordinal(),
            }
        }

        fn required_key(&self, name: &str) -> NativeGroupKey {
            self.key(
                self.group(name)
                    .unwrap_or_else(|| panic!("missing operation {name}")),
            )
        }

        // Follow the raw program independently of the linked target. The
        // private recursive helpers may be renamed or split during lowering.
        fn late_closure(&self) -> BTreeSet<NativeGroupKey> {
            let root = self.group("lateCarrierDouble").unwrap();
            let mut reached = BTreeSet::new();
            let mut pending = vec![root];
            while let Some(group) = pending.pop() {
                if !reached.insert(self.key(group)) {
                    continue;
                }
                for global in group.globals() {
                    let id = &global.identity;
                    if id.unit == self.body.unit && id.module == self.body.module {
                        pending.push(
                            self.body
                                .groups
                                .iter()
                                .find(|child| child.binders().contains(id))
                                .expect("each local import belongs to this exact carrier"),
                        );
                    }
                }
            }
            for name in ["lateCarrierIncrement", "lateCarrierTextLength"] {
                let leaf = self.group(name).unwrap();
                assert!(reached.contains(&self.key(leaf)));
                assert!(
                    !root
                        .globals()
                        .iter()
                        .any(|edge| leaf.binders().contains(&edge.identity)),
                    "{name} must be reached through the private implementation"
                );
            }
            reached
        }
    }

    // The context owns recovery products. Only the linked target can tell us which
    // groups the item acquired, including any supplied by an earlier publication.
    fn selected(item: &CellProgramItem, carriers: &[Carrier]) -> BTreeSet<NativeGroupKey> {
        let target = item
            .native_products()
            .unwrap()
            .linked_native_target()
            .unwrap();
        let Some(NativeOccurrenceId::Home(entry)) = target.entry_occurrence() else {
            panic!("the item must link a HOME entry")
        };
        assert_eq!(
            item.native()
                .unwrap()
                .typed_entry()
                .native_requirement_root()
                .expect("HOME fixture"),
            NativeRequirementRoot::Group {
                artifact: entry.binding.artifact(),
                original_ordinal: entry.original_ordinal,
            }
        );
        let mut saw_entry = false;
        let mut groups = BTreeSet::new();
        for (binding, acquired) in target.acquired_homes() {
            saw_entry |= binding == entry;
            let tidepool_repr::native_code::NativeCodeBody::Home(body) = acquired.code().body()
            else {
                panic!("HOME occurrence must have a HOME body")
            };
            if body.owner().module != "SegmentProbeSupport" {
                continue;
            }
            let carrier = carriers
                .iter()
                .find(|carrier| carrier.descriptor.id == binding.binding.artifact())
                .expect("an acquired probe group must have a retained product");
            assert_eq!(body.owner(), &carrier.product.home_code_owner());
            assert_eq!(acquired.home_code_owner(), Some(body.owner()));
            assert_eq!(body.original_ordinal(), binding.original_ordinal);
            let globals = body.definitions().globals();
            assert_eq!(globals.len(), acquired.imports().len());
            for (global, import) in globals.iter().zip(acquired.imports()) {
                let id = &global.identity;
                if id.unit != body.owner().unit || id.module != body.owner().module {
                    continue;
                }
                let AcquiredNativeImport::Code {
                    acquired: child,
                    value,
                } = import
                else {
                    panic!("local helper {id:?} must be a code import")
                };
                let NativeOccurrenceId::Home(child_binding) = child.occurrence() else {
                    panic!("local helper {id:?} must have a HOME issuer")
                };
                assert_eq!(child_binding.binding, binding.binding);
                assert!(child
                    .code()
                    .body()
                    .exported_values()
                    .any(|export| export == (id, value)));
            }
            assert!(groups.insert(NativeGroupKey {
                artifact: binding.binding.artifact(),
                original_ordinal: binding.original_ordinal,
            }));
        }
        assert!(saw_entry);
        groups
    }

    // A standalone action supplies a slice. A declaration also makes the unused
    // groups available, so this history tests availability separately from selection.
    let expected = ghc_trace("let seed = (2 :: Int)\nsegmentRecord (2 * seed + length \"tag\")");
    assert_eq!(expected, [7]);
    let mut first_selection = None;
    for (declarations, prefix, coverage) in [
        (0, "", ModuleProductCoverage::Selected),
        (
            1,
            "data WarmCarrierOwner = WarmCarrierOwner\n",
            ModuleProductCoverage::Complete,
        ),
    ] {
        let mut session = SemanticSession::new();
        let imports = SourceImports::from_specs(["qualified SegmentProbeSupport as Carrier"]);
        let mut cold = None;
        session
            .execute_observed(
                "warm_native_cold_baseline",
                &format!("{prefix}baselinePlannedValue <- pure (Carrier.carrierBaseline 2)"),
                CellDeclarationExpectation::Total(declarations),
                SemanticChecks::None,
                &imports,
                None,
                |program| {
                    for item in program.items() {
                        let Some(native) = item.native() else {
                            continue;
                        };
                        assert!(cold.is_none());
                        assert_eq!(native.item().binders(), ["baselinePlannedValue"]);
                        let (_, mut carriers) = Carrier::read(item);
                        assert_eq!(carriers.len(), 1);
                        let groups = selected(item, &carriers);
                        cold = Some((
                            carriers.pop().unwrap(),
                            groups,
                            native.value_interface_certificate().unwrap(),
                        ));
                    }
                },
            )
            .unwrap();
        assert!(session.observed().is_empty());
        let (original, initially_selected, baseline_proof) = cold.unwrap();
        let baseline_binding = session
            .resident
            .current_binding_in(session.public, "baselinePlannedValue")
            .unwrap();
        assert_eq!(baseline_binding.1, baseline_proof.owner());
        assert!(Arc::ptr_eq(
            session
                .resident
                .retained_checked_value_artifact(baseline_binding.1)
                .unwrap(),
            &baseline_proof
        ));
        assert_eq!(original.coverage, coverage);
        let baseline = original.required_key("carrierBaseline");
        assert_eq!(initially_selected, BTreeSet::from([baseline]));
        let late = [
            "lateCarrierIncrement",
            "lateCarrierDouble",
            "lateCarrierNegate",
            "lateCarrierTextLength",
        ];
        match coverage {
            ModuleProductCoverage::Selected => assert_eq!(original.body.groups.len(), 1),
            ModuleProductCoverage::Complete => {
                let mut available = BTreeSet::from([baseline]);
                for name in late {
                    assert!(available.insert(original.required_key(name)));
                }
                assert!(original.late_closure().is_disjoint(&initially_selected));
            }
        }

        let mut observed = 0;
        let mut warm = None;
        session
            .execute_observed(
                "warm_native_carrier_demand",
                include_str!("fixtures/typed-segment-warm-carrier.hs"),
                CellDeclarationExpectation::Total(0),
                SemanticChecks::None,
                &imports,
                None,
                |program| {
                    for item in program.items() {
                        let Some(native) = item.native() else {
                            continue;
                        };
                        observed += 1;
                        let (context, carriers) = Carrier::read(item);
                        assert_eq!(carriers.len(), 2);
                        let retained = carriers
                            .iter()
                            .find(|row| row.descriptor == original.descriptor)
                            .unwrap();
                        assert_eq!(retained.product.owner(), original.product.owner());
                        assert_eq!(
                            retained.product.product_bytes(),
                            original.product.product_bytes()
                        );
                        let added = carriers
                            .iter()
                            .find(|row| row.descriptor.id != original.descriptor.id)
                            .unwrap();
                        assert_eq!(added.coverage, ModuleProductCoverage::Selected);
                        assert_eq!(
                            added.product.interface_bytes(),
                            original.product.interface_bytes()
                        );
                        assert!(added.group("lateCarrierNegate").is_none());
                        assert!(added.group("carrierBaseline").is_none());
                        let demanded = added.late_closure();
                        assert_eq!(demanded.len(), added.body.groups.len());
                        let groups = selected(item, &carriers);
                        if native.item().binders() == ["warmCarrierResult"] {
                            assert_eq!(groups, demanded);
                            // Compare like selections across histories. An ordinal
                            // alone cannot identify a group in a different carrier.
                            let digest = added.product.owner().product_sha256;
                            if let Some(previous) = first_selection.replace(digest) {
                                assert_eq!(digest, previous);
                            }
                            assert!(warm.is_none());
                            warm = Some((context, native.value_interface_certificate().unwrap()));
                        } else {
                            assert!(groups.is_empty(), "the effect consumes the retained result");
                        }
                    }
                },
            )
            .unwrap();
        assert_eq!(observed, 2, "both warm authored actions must be observed");
        let (after, result_proof) = warm.unwrap();
        let result_binding = session
            .resident
            .current_binding_in(session.public, "warmCarrierResult")
            .unwrap();
        assert_eq!(result_binding.1, result_proof.owner());
        assert!(Arc::ptr_eq(
            session
                .resident
                .retained_checked_value_artifact(result_binding.1)
                .unwrap(),
            &result_proof
        ));
        assert_eq!(
            session
                .resident
                .current_binding_in(session.public, "baselinePlannedValue")
                .unwrap(),
            baseline_binding
        );
        let retained = after.recovery_products();
        assert!(retained
            .iter()
            .any(|row| row.owner() == original.product.owner()
                && row.product_bytes() == original.product.product_bytes()));
        assert!(after
            .artifact_view()
            .descriptors()
            .contains(&original.descriptor));
        assert_eq!(session.observed(), expected);
        session.assert_no_compiler_since_last_effect();
    }
}

#[test]
fn authentic_native_entries_refuse_root_and_order_substitution_before_effects() {
    let mut session = SemanticSession::new();
    session
        .execute(
            "native_entry_baseline",
            "baselinePlannedValue <- pure (2 :: Int)",
            0,
        )
        .unwrap();
    let source = include_str!("fixtures/typed-segment-native-entry.hs");
    let line = source
        .lines()
        .position(|line| line == "boundaryCapture :: Int")
        .expect("authored capture signature")
        + 1;
    session
        .execute_observed(
            "native_entry_refusal",
            source,
            CellDeclarationExpectation::CapturedAt {
                name: "boundaryCapture",
                line,
            },
            SemanticChecks::NativeEntries,
            &SourceImports::new(),
            None,
            |_| {},
        )
        .unwrap();
    assert_eq!(session.observed(), [4]);
}

#[test]
fn zero_capture_let_executes_without_publishing_a_dummy_binding() {
    let inline = include_str!("fixtures/typed-segment-zero-let-inline.hs");
    let newline = include_str!("fixtures/typed-segment-zero-let-newline.hs");
    assert_eq!(ghc_trace(inline), [1, 2]);
    assert_eq!(ghc_trace(newline), [1, 2]);
    let invalid = ghc_oracle_with_language(
        "",
        "",
        include_str!("fixtures/typed-segment-zero-let-invalid-layout.hs"),
    );
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("parse error"),
        "the implicit inline let must fail GHC's grammar: {}",
        String::from_utf8_lossy(&invalid.stderr)
    );
    let mut session = SemanticSession::new();
    let before = session.resident.binding_names_in(session.public);
    session
        .execute("zero_let", "let _ = (undefined :: Int)", 0)
        .unwrap();
    assert_eq!(session.resident.binding_names_in(session.public), before);
    assert!(session.observed().is_empty());
    session.execute("zero_let_order", inline, 0).unwrap();
    assert_eq!(session.observed(), [1, 2]);
}

#[test]
fn zero_capture_bang_let_preserves_forcing_and_prior_effects() {
    let mut session = SemanticSession::new();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    assert_eq!(before.machine_incarnation, None);
    let error = session.execute("zero_bang_let", "{-# LANGUAGE BangPatterns #-}\nsegmentRecord 1\nlet !_ = (error \"strict discarded let\" :: Int)\nsegmentRecord 2", 1).unwrap_err();
    assert!(
        is_raised_exception(&error),
        "the native strict wildcard must actually force: {error:?}"
    );
    assert_eq!(session.observed(), [1]);
    session.assert_no_compiler_since_last_effect();
    let failed = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    let incarnation = failed
        .machine_incarnation
        .expect("first native execution establishes a machine even when its cell fails");
    let mut initialized = before;
    initialized.machine_incarnation = Some(incarnation);
    assert_eq!(failed, initialized);
    session
        .execute("zero_bang_retry", "segmentRecord (3 :: Int)", 0)
        .unwrap();
    assert_eq!(session.observed(), [1, 3]);
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap()
            .machine_incarnation,
        Some(incarnation)
    );
}

#[test]
fn private_world_entry_binds_and_authenticates_each_live_slot_before_effects() {
    use tidepool_toolchain::linked_native::{LinkedNativeTargetImport, RetainedSlotOwner};
    let mut session = SemanticSession::new();
    let mut previous: Option<RetainedSlotOwner> = None;
    for (source, expected) in [
        ("actorSeed <- pure (41 :: Int)", Vec::new()),
        ("_ <- segmentRecord (actorSeed + 1)", vec!["actorSeed"]),
        (
            "other <- pure (actorSeed + 2); _ <- segmentRecord other",
            vec!["actorSeed", "other"],
        ),
    ] {
        session
            .execute_observed(
                "private_bind",
                source,
                CellDeclarationExpectation::Total(0),
                SemanticChecks::Resident,
                &SourceImports::new(),
                None,
                |program| {
                    let mut slots = Vec::new();
                    for item in program.items() {
                        let native = item.native().expect("executable World item");
                        assert!(native.typed_entry().native_requirement_root().is_none());
                        let products = item.native_products().unwrap();
                        let evidence = products.original_execution_evidence().unwrap();
                        evidence
                            .completed()
                            .expect("preview needs complete original custody");
                        assert!(!evidence
                            .context()
                            .artifact_view()
                            .descriptors()
                            .iter()
                            .any(|row| &row.owner == evidence.target()));
                        let target = products.linked_native_target().unwrap();
                        assert!(target.entry_occurrence().is_none());
                        for (index, import) in target.imports().iter().enumerate() {
                            let LinkedNativeTargetImport::RetainedCapture(capture) = import else {
                                continue;
                            };
                            let owner = capture.entry_owner().unwrap();
                            let leaf = capture.requirement();
                            assert_eq!(owner.global_index() as usize, index);
                            assert!(owner.owner().home().is_none());
                            assert!(target
                                .verify_slot_owner(
                                    owner.owner(),
                                    owner.global_index(),
                                    owner.binding(),
                                    leaf
                                )
                                .is_ok());
                            if let Some(foreign) = previous.replace(owner.owner().clone()) {
                                assert!(target
                                    .verify_slot_owner(
                                        &foreign,
                                        owner.global_index(),
                                        owner.binding(),
                                        leaf
                                    )
                                    .is_err());
                            }
                            assert!(target
                                .verify_slot_owner(owner.owner(), u32::MAX, owner.binding(), leaf)
                                .is_err());
                            slots.push(leaf.identity().occurrence.as_str());
                        }
                    }
                    assert_eq!(slots, expected);
                },
            )
            .unwrap();
    }
    assert_eq!(session.observed(), [42, 43]);
}

#[test]
fn zero_capture_action_runs_once_before_the_next_item() {
    let mut session = SemanticSession::new();
    session
        .execute("zero_action", "_ <- segmentRecord 1; segmentRecord 2", 0)
        .unwrap();
    assert_eq!(session.observed(), [1, 2]);
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn strict_let_group_forces_before_retaining_its_closure_capture() {
    let mut session = SemanticSession::new();
    session
        .execute(
            "strict_closure_prior",
            "let preservedStrictValue = (3 :: Int)",
            0,
        )
        .unwrap();
    let before = session
        .resident
        .public_visibility_snapshot_in(session.public)
        .unwrap();
    assert!(before.machine_incarnation.is_some());
    let error = session
        .execute(
            "strict_closure_let",
            include_str!("fixtures/typed-segment-strict-closure-let.hs"),
            1,
        )
        .unwrap_err();
    assert!(
        is_raised_exception(&error),
        "strict let group must force before returning its closure: {error:?}"
    );
    assert_eq!(session.observed(), [1]);
    session.assert_no_compiler_since_last_effect();
    assert_eq!(
        session
            .resident
            .public_visibility_snapshot_in(session.public)
            .unwrap(),
        before
    );
    session
        .execute(
            "strict_closure_retry",
            "segmentRecord preservedStrictValue",
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [1, 3]);
}

// The finite parser/worker contract has its own artifact-layout and stderr
// controls. These tests do not establish ordinary World-path acceptance.
mod world_component_controls {
    use super::*;

    struct WorldControlSession {
        resident: ProbeSession,
        public: ScopeId,
        _public_source: Arc<crate::session::RuntimeLexicalScopeLease>,
        trace: Arc<CaptureMutex<Vec<i64>>>,
        recipe: InputRecipe,
        effects: TestEffectSurface,
        images: Arc<ImageRegistry>,
        _root: tempfile::TempDir,
    }

    impl WorldControlSession {
        fn with_raw_result(raw_result: Option<Arc<CaptureMutex<Vec<String>>>>) -> Self {
            tidepool_testing::eval_harness::require_extract();
            let root = tempfile::tempdir().unwrap();
            std::fs::write(
                root.path().join("SegmentProbeSupport.hs"),
                include_str!("fixtures/typed-segment-probe-support.hs"),
            )
            .unwrap();
            let effects = TestEffectSurface::with_options(
                &[tidepool_mcp::console_decl()],
                tidepool_testing::effect_surface::TestEffectSurfaceOptions {
                    row_args: tidepool_mcp::RowArgs::default().importing(["SegmentProbeSupport"]),
                    ..Default::default()
                },
            )
            .unwrap();
            let mut roots = effects.include_paths().to_vec();
            roots.push(root.path().to_owned());
            let recipe = InputRecipe::capture(
                effects.preamble().to_owned(),
                effects.row().to_owned(),
                roots,
            );
            let images = Arc::new(ImageRegistry::new());
            let lib = SessionLib::open(
                SessionId(1010),
                root.path(),
                ModuleEnv::standalone_default(),
            )
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
            let mut persistent =
                PersistentSession::with_image_registry(Some(lib), 1024 * 1024, images.clone());
            let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
            let public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
            let trace = Arc::new(CaptureMutex::new(Vec::new()));
            let compiler_counts = Arc::new(CaptureMutex::new(Vec::new()));
            let cancel_after_record = Arc::new(CaptureMutex::new(None));
            let resident = ResidentSession::from_persistent_for_test(
                frunk::hlist![ProbeHandler {
                    trace: trace.clone(),
                    raw_result,
                    compiler_counts: compiler_counts.clone(),
                    cancel_after_record: cancel_after_record.clone()
                }],
                QuietOutput,
                persistent,
            );
            Self {
                resident,
                public,
                _public_source: public_source,
                trace,
                recipe,
                effects,
                images,
                _root: root,
            }
        }

        fn execute(
            &mut self,
            label: &str,
            source: &str,
            declarations: CellDeclarationExpectation,
            checks: AuthorityChecks<'_>,
            imports: &SourceImports,
            observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
        ) {
            try_execute_cell_with_recipe_observed(
                &mut self.resident,
                self.public,
                &self.recipe,
                &self.images,
                (0, 0),
                label,
                source,
                declarations,
                &ScalePublication::Ephemeral,
                checks,
                imports,
                None,
                observe,
            )
            .unwrap();
        }
    }

    #[test]
    fn world_checked_items_refuse_cross_item_mutations_before_effects() {
        let mut session = WorldControlSession::with_raw_result(None);
        session.execute(
            "world_receipt_baseline",
            "baselinePlannedValue <- pure (2 :: Int)",
            CellDeclarationExpectation::Total(0),
            AuthorityChecks::Configured,
            &SourceImports::new(),
            |_| {},
        );
        let source = include_str!("fixtures/typed-segment-native-entry.hs");
        let line = source
            .lines()
            .position(|line| line == "boundaryCapture :: Int")
            .unwrap()
            + 1;
        session.execute(
            "world_receipt_mutations",
            source,
            CellDeclarationExpectation::CapturedAt {
                name: "boundaryCapture",
                line,
            },
            AuthorityChecks::TypedEntryRefusalBranches(concat!(
                module_path!(),
                "::world_checked_items_refuse_cross_item_mutations_before_effects"
            )),
            &SourceImports::new(),
            |_| {},
        );
        assert_eq!(*session.trace.lock(), [4]);
    }

    #[test]
    fn world_inference_ledgers_record_single_pass_segments() {
        use super::super::super::tests::TestEnvGuard;
        let _timing = TestEnvGuard::set("TIDEPOOL_TIMING", "1");
        for count in [1, 4, 8] {
            let cache = tempfile::tempdir().unwrap();
            let _cache = TestEnvGuard::set("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
            let mut session = WorldControlSession::with_raw_result(None);
            let source = (1..=count)
                .map(|ordinal| {
                    let value = if ordinal == 1 {
                        "(1 :: Int)".to_owned()
                    } else {
                        format!("(count{count}Value{} + 1)", ordinal - 1)
                    };
                    format!("count{count}Value{ordinal} <- segmentRecord {value} >> pure {value}")
                })
                .collect::<Vec<_>>()
                .join("\n");
            session.execute(
                "world_inference_ledger",
                &source,
                CellDeclarationExpectation::Total(0),
                AuthorityChecks::SegmentWorkCounts(super::super::SegmentWorkShape::CaptureChain(
                    count,
                )),
                &SourceImports::new(),
                |_| {},
            );
            assert_eq!(
                *session.trace.lock(),
                (1..=count as i64).collect::<Vec<_>>()
            );
        }
        let results = Arc::new(CaptureMutex::new(Vec::new()));
        let mut session = WorldControlSession::with_raw_result(Some(results.clone()));
        let definitions = include_str!("fixtures/typed-segment-template-helpers.hs")
            .replace("__EFFECT_ROW__", session.effects.row());
        let preamble = crate::session::insert_preamble_imports(
            &crate::session::insert_preamble_imports(
                &format!("{}\n{definitions}", session.effects.preamble()),
                "qualified Control.Monad.Freer as SegmentHelperEff",
            ),
            "qualified Data.Text as SegmentHelperText",
        );
        let recipe = InputRecipe::capture(
            preamble,
            session.recipe.row.clone(),
            session.recipe.include.clone(),
        );
        try_execute_cell_with_recipe_observed(
            &mut session.resident,
            session.public,
            &recipe,
            &session.images,
            (0, 0),
            "world_signed_template_ledger",
            include_str!("fixtures/typed-segment-template-helper-use.hs"),
            CellDeclarationExpectation::Total(0),
            &ScalePublication::Ephemeral,
            AuthorityChecks::SegmentWorkCounts(super::super::SegmentWorkShape::IndependentActions(
                7,
            )),
            &SourceImports::new(),
            None,
            |_| {},
        )
        .unwrap();
        assert_eq!(results.lock().len(), 1);
    }

    #[test]
    fn world_warm_emission_excludes_previously_issued_owners() {
        let mut session = WorldControlSession::with_raw_result(None);
        let imports = SourceImports::from_specs(["qualified SegmentProbeSupport as Carrier"]);
        let mut old_owners = std::collections::BTreeSet::new();
        session.execute(
            "world_emission_baseline",
            "plannedCall <- pure (\\x -> Carrier.lateCarrierDouble (Carrier.lateCarrierIncrement x))",
            CellDeclarationExpectation::Total(0),
            AuthorityChecks::Configured,
            &imports,
            |program| {
                let context = program.items()[0]
                    .native_products()
                    .unwrap()
                    .original_execution_context()
                    .unwrap();
                old_owners.extend(
                    context.recovery_products().iter().map(|product| {
                        (product.owner().unit.clone(), product.owner().module.clone())
                    }),
                );
            },
        );
        assert!(old_owners.contains(&("main".to_owned(), "SegmentProbeSupport".to_owned())));
        // Only the retained closure calls these helpers. A new direct reference
        // can legitimately need a fresh selection from the same module.
        session.execute(
            "world_warm_emission",
            "say (tshow (plannedCall 1))",
            CellDeclarationExpectation::Total(0),
            AuthorityChecks::NativeEmissionOwnersAbsent(&old_owners),
            &imports,
            |_| {},
        );
        assert_eq!(*session.trace.lock(), [7]);
    }
}
