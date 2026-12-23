//! Shared ownership controls for genuine compiler integration cases.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tidepool_runtime::session::resident::{CheckedItemImages, CheckedStep};
use tidepool_runtime::session::turn::{
    consume_cell_program_item, finish_cell_program_admitted, prepare_cell_program_admitted,
};
use tidepool_runtime::session::{
    BoundBinder, CellAdmissionWork, CompiledTurn, PrivateExecutionAdmission, ResidentError,
    ResidentOutcome, ResidentSession, RuntimeCheckedItemAdmission, RuntimeLexicalScopeLease,
    SessionLib, SessionRunContext, TurnResult,
};
use tidepool_runtime::CompilerTransactionCancellation;
use tidepool_toolchain::artifacts::{CompileWorkload, CompiledArtifacts};
use tidepool_toolchain::declaration_join::{ExactLexicalNode, ExactModuleIdentity};

pub(super) struct OwnedEnvironment {
    name: &'static str,
    previous: Option<OsString>,
}

impl OwnedEnvironment {
    pub(super) fn set(name: &'static str, value: Option<&Path>) -> Self {
        let previous = std::env::var_os(name);
        // This test is serial and owns these compiler environment inputs.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        Self { name, previous }
    }
}

impl Drop for OwnedEnvironment {
    fn drop(&mut self) {
        // Restore the same serial test's original compiler environment.
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }
}

/// Preserve the selected compiler graph when retaining a source owner.
pub(super) fn selected_lexical_closure(
    original: &CompiledArtifacts,
    roots: Vec<ExactModuleIdentity>,
) -> BTreeMap<ExactModuleIdentity, ExactLexicalNode> {
    let inventory = original
        .module_inventory
        .as_ref()
        .expect("original compiler graph");
    let mut pending = roots;
    let mut lexical = BTreeMap::new();
    while let Some(selected) = pending.pop() {
        if lexical.contains_key(&selected) {
            continue;
        }
        let module = inventory
            .iter()
            .find(|module| {
                !module.boot && module.unit == selected.unit && module.module == selected.module
            })
            .expect("selected original has consumed compiler evidence");
        let imports = module
            .imports
            .iter()
            .filter_map(|import| {
                let path = import.selected.as_ref()?;
                let imported = inventory
                    .iter()
                    .find(|candidate| {
                        candidate.source == *path
                            && candidate.module == import.module
                            && candidate.boot == import.boot
                    })
                    .expect("selected home import has an exact consumed owner");
                Some(ExactModuleIdentity {
                    unit: imported.unit.clone(),
                    module: imported.module.clone(),
                })
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        pending.extend(imports.iter().cloned());
        lexical.insert(
            selected.clone(),
            ExactLexicalNode {
                owner: selected,
                imports,
            },
        );
    }
    lexical
}

pub(super) fn capture_world_sources(
    includes: &[PathBuf],
    preamble: &str,
    row: &str,
) -> (
    tidepool_runtime::session::GenerationArtifactReference,
    Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>,
) {
    use std::io::Read;
    use tidepool_toolchain::compiler_world::{CapturedCompilerSourceRoot, CapturedCompilerSources};
    let owner = Arc::new(tempfile::tempdir().unwrap());
    let mut remaining = CapturedCompilerSources::capture_byte_allowance().unwrap();
    let mut roots = Vec::new();
    for (ordinal, include) in includes.iter().enumerate() {
        remaining = remaining
            .checked_sub(4)
            .expect("compiler source root framing fits capture allowance");
        let files = tidepool_toolchain::cache::source_root_manifest(include).unwrap();
        let destination = owner.path().join(format!("root-{ordinal}"));
        std::fs::create_dir_all(&destination).unwrap();
        let mut bodies = std::collections::BTreeMap::new();
        for (relative, digest) in &files {
            let input = include.join(relative);
            let length = std::fs::metadata(&input).unwrap().len();
            let framed = 8u64
                .checked_add(relative.as_os_str().len() as u64)
                .and_then(|size| size.checked_add(length))
                .unwrap();
            remaining = remaining
                .checked_sub(framed)
                .expect("compiler source bytes fit capture allowance before allocation");
            let mut body = Vec::new();
            std::fs::File::open(&input)
                .unwrap()
                .take(length.checked_add(1).unwrap())
                .read_to_end(&mut body)
                .unwrap();
            assert_eq!(
                body.len() as u64,
                length,
                "compiler source changed during capture"
            );
            assert_eq!(
                blake3::hash(&body).to_hex().as_str(),
                digest,
                "compiler source differs from its observed manifest"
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
    }
    let manifests = roots
        .iter()
        .map(|root| root.manifest.clone())
        .collect::<Vec<_>>();
    let identity = tidepool_toolchain::cache::source_manifests_identity(
        b"integration-world-source",
        &manifests,
    );
    let reference = tidepool_runtime::session::GenerationArtifactReference::capture(
        serde_json::to_vec(&(preamble, row, identity)).unwrap(),
    );
    let captured =
        CapturedCompilerSources::from_captured_roots(roots, Arc::from(reference.bytes()), owner)
            .unwrap();
    (reference, Arc::new(captured))
}

pub(super) type FixtureSession = ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>;

pub(super) fn install_world(
    session: &mut FixtureSession,
    source_owner: &Arc<RuntimeLexicalScopeLease>,
    includes: &[PathBuf],
    preamble: &str,
    row: &str,
) {
    let public = source_owner.scope();
    let (reference, sources) = capture_world_sources(includes, preamble, row);
    let admitted = session
        .capture_inspection_world_in(public, &reference, source_owner.original_source())
        .unwrap();
    let settled = source_owner
        .with_source_compiler_transaction(
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                tidepool_runtime::session::run_admitted_compiler_world(owner, admitted, || {
                    Ok(Some(sources))
                })
            },
        )
        .unwrap();
    let completed = tidepool_runtime::session::finish_admitted_compiler_world(settled).unwrap();
    assert!(session.install_compiler_world_if_current(
        &completed,
        &reference,
        source_owner.original_source()
    ));
}

pub(super) fn plan_checked_cell(
    session: &mut FixtureSession,
    source_owner: &Arc<RuntimeLexicalScopeLease>,
    execution: Arc<PrivateExecutionAdmission>,
    specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
) -> CellAdmissionWork {
    use tidepool_runtime::session::turn::{
        finish_world_cell_plan_admitted, prepare_world_cell_plan_admitted, WorldCellPreparation,
    };
    let preparation = source_action(session, source_owner, |session, _| {
        session.prepare_private_execution(execution.clone(), None)
    })
    .unwrap();
    assert!(!preparation.has_input());

    let settled = source_owner
        .with_source_compiler_transaction(
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                prepare_world_cell_plan_admitted(
                    owner,
                    WorldCellPreparation::Private(preparation),
                    specification,
                )
            },
        )
        .unwrap();
    let plan = finish_world_cell_plan_admitted(settled).unwrap();
    source_action(session, source_owner, |session, _| {
        session.admit_world_planned_cell_with_input(execution, plan, None)
    })
    .unwrap()
}

/// Use the source owner of the admitted scope for each machine operation.
pub(super) fn source_action<T>(
    session: &mut FixtureSession,
    source: &RuntimeLexicalScopeLease,
    action: impl FnOnce(
        &mut FixtureSession,
        &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
    ) -> T,
) -> T {
    let settled = session
        .with_source_compiler_transaction(
            source.original_source().clone(),
            CompileWorkload::Foreground,
            CompilerTransactionCancellation::new(),
            None,
            |_| {},
            action,
        )
        .expect("admit the fixture's live source owner");
    assert!(
        matches!(
            settled.close(),
            tidepool_runtime::CompilerTransactionClose::Clean
                | tidepool_runtime::CompilerTransactionClose::NotStarted
        ),
        "source transaction did not retire cleanly: {:?}",
        settled.close()
    );
    settled.into_outcome().action
}

/// The compiler World and runtime prefix advance together in this private scope.
pub(super) struct CheckedExecution {
    pub(super) execution: Arc<PrivateExecutionAdmission>,
    pub(super) source: Arc<RuntimeLexicalScopeLease>,
    pub(super) preamble: String,
    pub(super) row: String,
}

impl CheckedExecution {
    pub(super) fn start(
        session: &mut FixtureSession,
        includes: &[PathBuf],
        preamble: &str,
        row: &str,
    ) -> Self {
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let public = source.scope();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: public,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        install_world(session, &source, includes, preamble, row);
        let execution = Arc::new(
            source_action(session, &source, |session, _| {
                session.begin_ephemeral_private_execution(public)
            })
            .unwrap(),
        );
        session
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        Self {
            execution,
            source,
            preamble: preamble.to_owned(),
            row: row.to_owned(),
        }
    }

    pub(super) fn specification(
        &self,
        text: &str,
        extra_imports: &str,
    ) -> Arc<tidepool_extract_cmd::WorldCellRecipe> {
        use tidepool_runtime::session::{resident_cell_check_template, SourceImports};
        let imports = SourceImports::from_specs(extra_imports.lines()).template_text();
        Arc::new(tidepool_extract_cmd::WorldCellRecipe {
            source: text.to_owned(),
            environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(
                resident_cell_check_template(&self.preamble, &self.row, &imports),
            ),
        })
    }

    fn plan(
        &self,
        session: &mut FixtureSession,
        text: &str,
        extra_imports: &str,
    ) -> CellAdmissionWork {
        plan_checked_cell(
            session,
            &self.source,
            self.execution.clone(),
            self.specification(text, extra_imports),
        )
    }

    fn reserve(
        &self,
        session: &mut FixtureSession,
        admission: CellAdmissionWork,
        label: &str,
    ) -> Arc<RuntimeCheckedItemAdmission> {
        let settled = self
            .source
            .with_source_compiler_transaction(
                CompileWorkload::Foreground,
                CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| prepare_cell_program_admitted(owner, admission, report),
            )
            .unwrap();
        let (checked, program) = finish_cell_program_admitted(settled)
            .unwrap_or_else(|error| panic!("checked fixture {label:?}: {error:?}"));
        assert_eq!(checked.items.len(), 1, "one checked fixture item");
        source_action(session, &self.source, |session, _| {
            let prefix = session.begin_cell_program(program).unwrap().unwrap();
            session.admit_checked_item(prefix, checked.checked_item(0).unwrap())
        })
        .unwrap()
    }

    pub(super) fn adopt_declaration(
        &self,
        session: &mut FixtureSession,
        text: &str,
        extra_imports: &str,
    ) {
        let admission = self.plan(session, text, extra_imports);
        let reserved = self.reserve(session, admission, text);
        source_action(session, &self.source, |session, _| {
            session.adopt_checked_declaration(reserved)
        })
        .unwrap();
    }

    pub(super) fn compile(
        &self,
        session: &mut FixtureSession,
        text: &str,
        extra_imports: &str,
    ) -> (
        Vec<BoundBinder>,
        CompiledTurn,
        Arc<RuntimeCheckedItemAdmission>,
    ) {
        let admission = self.plan(session, text, extra_imports);
        self.consume(session, admission, text)
    }

    pub(super) fn consume(
        &self,
        session: &mut FixtureSession,
        admission: CellAdmissionWork,
        label: &str,
    ) -> (
        Vec<BoundBinder>,
        CompiledTurn,
        Arc<RuntimeCheckedItemAdmission>,
    ) {
        let reserved = self.reserve(session, admission, label);
        let TurnResult::Bind {
            bound, compiled, ..
        } = consume_cell_program_item(reserved.clone()).unwrap()
        else {
            panic!("checked fixture {label:?} requires an executable item");
        };
        (bound, compiled, reserved)
    }
}

pub(super) fn run_checked_turn(
    session: &mut FixtureSession,
    source: &RuntimeLexicalScopeLease,
    reservation: &RuntimeCheckedItemAdmission,
    compiled: &CompiledTurn,
    bound: &[BoundBinder],
) -> Result<ResidentOutcome, ResidentError> {
    let images = prepare_images(session, reservation)?;
    install_checked_turn(session, source, compiled, bound, images)
}

fn prepare_images(
    session: &mut FixtureSession,
    reservation: &RuntimeCheckedItemAdmission,
) -> Result<CheckedItemImages, ResidentError> {
    let CheckedStep::Executable(request) =
        session.checked_step(reservation.prefix(), reservation.item())?
    else {
        panic!("expected an executable checked item")
    };
    Ok(request.prepare()?)
}

fn install_checked_turn(
    session: &mut FixtureSession,
    source: &RuntimeLexicalScopeLease,
    compiled: &CompiledTurn,
    bound: &[BoundBinder],
    images: CheckedItemImages,
) -> Result<ResidentOutcome, ResidentError> {
    source_action(session, source, |session, _| {
        session.run_checked_item_with_images(compiled.code(), bound, images)
    })
}

/// Repeated measurements use a single private World and the standard MCP surface.
/// World acquisition happens before the first measured cell.
pub(super) struct BenchmarkNotebook {
    session: FixtureSession,
    checked: CheckedExecution,
    _root: tempfile::TempDir,
}

pub(super) struct MeasuredBind {
    pub(super) compile: Duration,
    pub(super) images: Duration,
    pub(super) install_run: Duration,
    pub(super) functions: u64,
    pub(super) code_bytes: u64,
    pub(super) imports: usize,
    pub(super) entry: tidepool_repr::execution_schema::SymbolIdentity,
    pub(super) result: serde_json::Value,
}

impl BenchmarkNotebook {
    pub(super) fn new() -> Self {
        use tidepool_testing::eval_harness;
        eval_harness::require_extract();
        let decls = tidepool_mcp::standard_decls();
        let preamble = tidepool_mcp::build_preamble(&decls, false);
        let row = tidepool_mcp::build_effect_stack_type(&decls);
        let mut includes = eval_harness::effects_include().to_vec();
        includes.push(eval_harness::prelude_path());
        let root = tempfile::tempdir().expect("session root");
        let lib = SessionLib::open(tidepool_repr::SessionId(1), root.path().join("decl-lib"))
            .expect("open declaration plane")
            .with_validation_include(includes.clone());
        let mut session = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let checked = CheckedExecution::start(&mut session, &includes, &preamble, &row);
        Self {
            session,
            checked,
            _root: root,
        }
    }

    pub(super) fn measure_bind(
        &mut self,
        text: &str,
        inspect: impl FnOnce(&tidepool_repr::execution_schema::PreparedProgram),
    ) -> MeasuredBind {
        let started = Instant::now();
        let (bound, compiled, reservation) = self.checked.compile(&mut self.session, text, "");
        let compile = started.elapsed();
        let [binder] = bound.as_slice() else {
            panic!("expected one capture from {text:?}");
        };
        let entry = compiled
            .certification()
            .unwrap()
            .checked_execution()
            .unwrap()
            .typed_entry()
            .entry()
            .clone();
        let imports = compiled.prepared().globals().len();
        inspect(compiled.prepared());
        let before = self.session.codegen_totals().unwrap_or_default();

        let started = Instant::now();
        let images = prepare_images(&mut self.session, &reservation).unwrap();
        let image_time = started.elapsed();
        let started = Instant::now();
        let outcome = install_checked_turn(
            &mut self.session,
            &self.checked.source,
            &compiled,
            &bound,
            images,
        )
        .unwrap_or_else(|error| panic!("{text:?} failed to run: {error}"));
        let install_run = started.elapsed();
        let ResidentOutcome::Completed { result, .. } = outcome else {
            panic!("{text:?} did not complete: {outcome:?}");
        };
        let after = self
            .session
            .codegen_totals()
            .expect("installed prepared machine");
        assert_eq!(
            reservation
                .prefix()
                .snapshot()
                .compiler_prefix()
                .next_item(),
            1
        );
        let (id, ..) = self
            .session
            .current_binding_in(self.checked.execution.private_scope(), &binder.name)
            .expect("the checked capture is visible in the next cell");
        assert_eq!(id, tidepool_repr::SessionVarId::from_extract(binder.var_id));
        MeasuredBind {
            compile,
            images: image_time,
            install_run,
            functions: after.0 - before.0,
            code_bytes: after.1 - before.1,
            imports,
            entry,
            result: tidepool_runtime::value_to_json(result.value(), result.table(), 0),
        }
    }
}
