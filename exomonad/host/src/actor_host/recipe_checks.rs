//! An ordinary Haskell check program drives the same resident host as native actors.
//! Only this entry point installs RecipeCheck; it never starts native providers.

use super::model_free::ModelFreeSession;
use super::*;
use crate::exomonad::workspace::FrozenWorkspace;
use crate::generated::recipe_check::RecipeCheckReq;
use exomonad_tool::{
    ConversationOrigin, OriginalOperation, ToolArguments, ToolInvocation, ToolInvocationContext,
};
use std::collections::HashSet;
use std::collections::VecDeque;
use std::future::Future;
use tidepool_bridge::FromHaskell;
use tidepool_bridge::HaskellValue;
use tidepool_bridge_effects::RecipeTurnResult;
use tidepool_effect::dispatch::{DispatchEffect, EffectContext, EffectDispatch, Response};
use tidepool_effect::error::EffectError;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type CheckActor = (String, i64, i64);

pub(crate) async fn run(
    workspace: &Path,
    selected: &FrozenWorkspace,
    recipe: Option<&str>,
) -> Result<()> {
    if selected.checks.is_empty() {
        return Err(runtime_error(
            "no Haskell recipe checks configured in haskell.checks",
        ));
    }
    let entries = select_checks(&selected.checks, recipe)?;
    for entry in entries {
        println!("Recipe {entry}; definitions {}", selected.identity());
        let prepared = tokio::task::block_in_place(|| prepare_recipe(entry, selected))?;
        #[cfg(test)]
        let diagnostics =
            super::hosted_test_context::HostedTestDiagnostics::root_from_environment()
                .map_err(runtime_error)?;
        let mut driver = Driver::start(workspace, selected.clone()).await?;
        let result = driver.execute(&prepared);
        let assertions = driver.assertions;
        let Shutdown { cleanup, retained } = driver.finish().await;
        #[cfg(test)]
        let cleanup_detail = format!("{cleanup:?}");
        let result = result.map_err(|mut error| {
            error.detail.push_str(&format!(
                "\nRetained actor lifecycle after recipe shutdown (includes shutdown retirement):\n{}",
                retained.join("\n")
            ));
            error
        });
        let result = counted_check_outcome(entry, result, assertions, cleanup);
        #[cfg(test)]
        if let Some(root) = diagnostics {
            use super::hosted_test_context::{
                CleanupOutcome, HostedTestDiagnostics, ScenarioOutcome, ScenarioPhase,
            };
            let scenario = match &result {
                Ok(_) => ScenarioOutcome::Passed,
                Err(error) if error.primary.is_none() => ScenarioOutcome::Passed,
                Err(error) => ScenarioOutcome::Failed {
                    phase: ScenarioPhase::Scenario,
                    message: error.to_string(),
                },
            };
            let cleanup = result
                .as_ref()
                .err()
                .and_then(|failure| failure.cleanup.as_ref());
            let outcome = match cleanup {
                None => CleanupOutcome::Confirmed,
                Some(error) => CleanupOutcome::Failed {
                    message: error.to_string(),
                },
            };
            HostedTestDiagnostics::report_model_free(
                &root,
                &scenario,
                &outcome,
                Some(cleanup_detail),
            )
            .map_err(runtime_error)?;
        }
        let count = result?;
        println!("Recipe {entry}: {count} assertions passed");
    }
    Ok(())
}

/// The configured check boundary owns assertion coverage and retains execution
/// and cleanup failures independently. Generic preparation and execution remain
/// valid without assertions.
#[derive(Debug)]
enum CheckFailure {
    NoAssertions { entry: String },
    Execution(RecipeCompilationFailure),
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAssertions { entry } => write!(
                formatter,
                "recipe {entry} completed without counted assertions. Use Tidepool.Check.check or a cell assertion such as assertCell"
            ),
            Self::Execution(error) => error.fmt(formatter),
        }
    }
}

#[derive(Debug)]
struct ConfiguredCheckFailure {
    primary: Option<CheckFailure>,
    cleanup: Option<Box<dyn std::error::Error>>,
}

impl std::fmt::Display for ConfiguredCheckFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(primary) = &self.primary {
            primary.fmt(formatter)?;
            if self.cleanup.is_some() {
                formatter.write_str("; ")?;
            }
        }
        if let Some(cleanup) = &self.cleanup {
            write!(formatter, "resident cleanup failed: {cleanup}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfiguredCheckFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.primary {
            Some(CheckFailure::Execution(error)) => Some(error),
            _ => self.cleanup.as_deref(),
        }
    }
}

fn counted_check_outcome<T>(
    entry: &str,
    execution: std::result::Result<(), RecipeCompilationFailure>,
    assertions: usize,
    cleanup: Result<T>,
) -> std::result::Result<usize, ConfiguredCheckFailure> {
    let primary = match execution {
        Err(error) => Some(CheckFailure::Execution(error)),
        Ok(()) if assertions == 0 => Some(CheckFailure::NoAssertions {
            entry: entry.into(),
        }),
        Ok(()) => None,
    };
    let cleanup = cleanup.err();
    if primary.is_some() || cleanup.is_some() {
        Err(ConfiguredCheckFailure { primary, cleanup })
    } else {
        Ok(assertions)
    }
}

/// Render a recipe's compile failure with the same per-diagnostic text a
/// rejected interactive cell shows the model (`session::render_turn_compile_error`),
/// not just the `CompileError` `Display`'s one-line diagnostic count — the
/// summary line is kept in front of it. Every other `RuntimeError` variant
/// (a Jit/Prepared failure once compilation succeeded) keeps its own
/// `Display`; diagnostics only exist on the compile path.
fn render_recipe_compile_error(
    error: tidepool_runtime::RuntimeError,
    source: &str,
    entry: &str,
) -> RecipeCompilationFailure {
    let detail = match &error {
        tidepool_runtime::RuntimeError::Compile(compile_error) => {
            let detail = tidepool_runtime::session::render_turn_compile_error(
                compile_error,
                Some(source),
                entry,
                entry,
            );
            format!("recipe {entry} compilation failed: {error}\n{detail}")
        }
        other => other.to_string(),
    };
    RecipeCompilationFailure { error, detail }
}

#[derive(Debug)]
struct RecipeCompilationFailure {
    error: tidepool_runtime::RuntimeError,
    detail: String,
}
impl std::fmt::Display for RecipeCompilationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}
impl std::error::Error for RecipeCompilationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

fn classify_turn(
    receipt: tidepool_runtime::session::WorkbenchResponse,
) -> Result<RecipeTurnResult> {
    use tidepool_runtime::session::{
        WorkbenchFailureLayer, WorkbenchItemStatus, WorkbenchRunStatus,
    };
    Ok(match receipt.status {
        WorkbenchRunStatus::Committed => {
            RecipeTurnResult::RecipeCommitted(serde_json::to_value(receipt)?)
        }
        WorkbenchRunStatus::Replied => {
            RecipeTurnResult::RecipeReplied(serde_json::to_value(receipt)?)
        }
        // A reload can commit and still reject the publication of a
        // private write. Only an actual compiler refusal proves refuseCell.
        WorkbenchRunStatus::Rejected
            if receipt.items.iter().any(|item| {
                item.status == WorkbenchItemStatus::Rejected
                    && item.failure_layer == Some(WorkbenchFailureLayer::Compile)
            }) =>
        {
            RecipeTurnResult::RecipeRejected(serde_json::to_string(&receipt)?)
        }
        WorkbenchRunStatus::Rejected
        | WorkbenchRunStatus::Backgrounded
        | WorkbenchRunStatus::RequestCancelled
        | WorkbenchRunStatus::Completed => {
            RecipeTurnResult::RecipeIncomplete(serde_json::to_string(&receipt)?)
        }
    })
}

#[derive(Debug)]
struct RecipeTurnFailure {
    error: exomonad_actor::ResidentToolError,
    detail: String,
}

impl RecipeTurnFailure {
    fn new(
        boundary: &str,
        source: &str,
        error: exomonad_actor::ResidentToolError,
        retained: String,
    ) -> Self {
        let detail = format!("resident recipe {boundary} failed:\n{source}\n{error}\n{retained}");
        Self { error, detail }
    }
}

impl std::fmt::Display for RecipeTurnFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl std::error::Error for RecipeTurnFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

fn select_checks<'a>(checks: &'a [String], recipe: Option<&str>) -> Result<Vec<&'a String>> {
    match recipe {
        None => Ok(checks.iter().collect()),
        Some(requested) => match checks.iter().find(|entry| entry.as_str() == requested) {
            Some(entry) => Ok(vec![entry]),
            None => Err(runtime_error(format!(
                "recipe {requested:?} is not configured; choose one of: {}",
                checks.join(", ")
            ))),
        },
    }
}

/// Issued only after recipe compilation and confirmed transaction close.
/// It retains the original source owner for each fresh installation.
struct PreparedRecipe {
    artifacts: tidepool_runtime::RuntimePreparedTargets,
    source: String,
    entry: String,
}

fn prepare_recipe(entry: &str, selected: &FrozenWorkspace) -> Result<PreparedRecipe> {
    let (module, _) = entry
        .rsplit_once('.')
        .ok_or("invalid configured check entry")?;
    let mut declarations = exomonad_effect_declarations();
    declarations.push(tidepool_mcp::recipe_check_decl());
    let effects = tidepool_mcp::ensure_effects_module(&declarations)?;
    let mut includes = effects.include_paths().to_vec();
    includes.push(selected.runtime_actors());
    includes.push(selected.runtime_stdlib());
    includes.extend(selected.include.iter().cloned());
    // Assemble the same prepared-STG scaffold as ordinary one-shot runs.
    let preamble = format!(
        "{{-# LANGUAGE DataKinds #-}}\nmodule RecipeMain where\n\
         import Control.Monad.Freer\nimport Tidepool.Check\n\
         import qualified {module}\n"
    );
    let source = tidepool_runtime::session::assemble_expression_module(
        &preamble,
        "result",
        "'[RecipeCheck]",
        entry,
        tidepool_runtime::session::ExpressionLift::Effectful,
    );
    let target = tidepool_runtime::session::PREPARED_SCAFFOLD_TARGET;
    let mut preparation = exomonad_actor::CompilerPreparationOwner::new();
    let outcome = preparation.compile_runtime_targets(
        &tidepool_toolchain::artifacts::CompileInvocation {
            source: &source,
            targets: &[target],
            include: &includes,
            fallback_module_name: "Input",
        },
        |_, _, _| {},
    );
    let artifacts =
        super::finish_preparation(outcome)?.map_err(|error| -> Box<dyn std::error::Error> {
            Box::new(render_recipe_compile_error(error, &source, entry))
        })?;
    Ok(PreparedRecipe {
        artifacts,
        source,
        entry: entry.to_owned(),
    })
}

/// The repository and the assertion count span restarts. Everything that can
/// address a live actor or a particular run belongs to one recipe session.
struct Driver {
    swarm: Swarm,
    repository: tempfile::TempDir,
    assertions: usize,
    executor: tokio::runtime::Handle,
}

enum Swarm {
    Running(Box<RecipeSession>),
    Closed(Shutdown),
}

struct Shutdown {
    cleanup: Result<Vec<exomonad_actor::ForestRootShutdown>>,
    retained: Vec<String>,
}

impl Shutdown {
    fn add_failure(&mut self, detail: String) {
        self.cleanup = Err(match &self.cleanup {
            Ok(_) => runtime_error(detail),
            Err(previous) => runtime_error(format!("{previous}; {detail}")),
        });
    }
}

impl Driver {
    async fn start(workspace: &Path, selected: FrozenWorkspace) -> Result<Self> {
        let repository = tempfile::tempdir()?;
        let git = exomonad_worktree::GitCli::new();
        git.init_repository(repository.path(), &["--quiet"])?;
        git.try_run(
            repository.path(),
            &["config", "user.name", "Exomonad recipe check"],
        )?;
        git.try_run(
            repository.path(),
            &["config", "user.email", "recipe-check@localhost"],
        )?;
        git.try_run(repository.path(), &["config", "commit.gpgsign", "false"])?;
        git.try_run(
            repository.path(),
            &["config", "core.hooksPath", "/dev/null"],
        )?;
        crate::exomonad::workspace::copy_authored(workspace, repository.path())?;
        // The pin travels with the package: `nix` resolves a project's pinned
        // Haskell source from its tracked `flake.nix`.
        git.try_run(repository.path(), &["add", "--all", "--", "."])?;
        git.try_run(
            repository.path(),
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "candidate workspace",
            ],
        )?;
        let root = RecipeSession::new_root()?;
        let session = RecipeSession::start(repository.path(), root, selected).await?;
        Ok(Self {
            swarm: Swarm::Running(Box::new(session)),
            repository,
            assertions: 0,
            executor: tokio::runtime::Handle::current(),
        })
    }

    fn active(&mut self) -> Result<&mut RecipeSession> {
        match &mut self.swarm {
            Swarm::Running(session) => Ok(session),
            Swarm::Closed(_) => Err(runtime_error("recipe session is closed")),
        }
    }

    async fn close(&mut self) -> &mut Shutdown {
        // Keep the directory until the last owner settles. Drop all policy
        // and session handles before waiting for physical lease release.
        let release = if let Swarm::Running(live) = &mut self.swarm {
            let mut released = live.session.host_incarnation.release_observation();
            let _storage = Arc::clone(&live.session.session_root);
            self.swarm = Swarm::Closed(live.retire().await);
            await_host_lease_release(&mut released, APPLICATION_SHUTDOWN_TIMEOUT).await
        } else {
            Ok(())
        };
        let Swarm::Closed(report) = &mut self.swarm else {
            unreachable!()
        };
        if let Err(detail) = release {
            report.add_failure(detail);
        }
        report
    }

    async fn restart(&mut self) -> Result<String> {
        let previous = self.close().await;
        if let Err(error) = &previous.cleanup {
            return Err(runtime_error(format!(
                "cannot restart after unconfirmed recipe shutdown: {error}"
            )));
        }
        let root = RecipeSession::new_root()?;
        let selected = FrozenWorkspace::capture_for_check(self.repository.path(), root.path())?;
        let identity = selected.identity().to_owned();
        let session = match RecipeSession::start(self.repository.path(), root, selected).await {
            Ok(session) => session,
            Err(error) => {
                if let Some(refusal) = error.downcast_ref::<model_free::UnconfirmedRootStart>() {
                    self.close().await.add_failure(refusal.cleanup.clone());
                }
                return Err(error);
            }
        };
        self.swarm = Swarm::Running(Box::new(session));
        Ok(identity)
    }

    async fn finish(mut self) -> Shutdown {
        self.close().await;
        let Swarm::Closed(report) = self.swarm else {
            unreachable!()
        };
        report
    }

    fn execute(
        &mut self,
        prepared: &PreparedRecipe,
    ) -> std::result::Result<(), RecipeCompilationFailure> {
        tokio::task::block_in_place(|| {
            prepared.artifacts.run(
                tidepool_runtime::session::PREPARED_SCAFFOLD_TARGET,
                tidepool_runtime::DEFAULT_NURSERY_SIZE,
                self,
                &(),
                |_| {},
            )
        })
        .map_err(|error| render_recipe_compile_error(error, &prepared.source, &prepared.entry))?;
        Ok(())
    }

    fn service(&mut self, request: RecipeCheckReq, cx: &EffectContext<'_>) -> Result<Response> {
        use RecipeCheckReq::*;
        let executor = self.executor.clone();
        let swarm = self.active()?;
        Ok(match request {
            RecipeRoot => cx.respond(swarm.actor_key(swarm.session.actor.identity())?)?,
            RecipeTurn(actor, source) => {
                cx.respond(executor.block_on(swarm.turn(actor, source))?)?
            }
            RecipeActivation => {
                let activation =
                    executor.block_on(swarm.next(|pending| pending.activations.pop_front()))?;
                let actor = swarm
                    .installations
                    .get(&activation.id.actor())
                    .ok_or("activation without installation")?;
                let model = actor
                    .capabilities
                    .conversation_permission()
                    .map(|permission| permission.model().model().value().to_owned());
                cx.respond((
                    swarm.actor_key(actor.actor.identity())?,
                    (actor.label.clone(), activation.message, model),
                ))?
            }
            RecipeGit(actor, arguments) => cx.respond(
                exomonad_worktree::GitCli::new()
                    .try_run(&swarm.directory(actor)?, &arguments)?
                    .trimmed()
                    .to_owned(),
            )?,
            RecipeWrite(actor, path, contents) => {
                let path = swarm.path(actor, &path)?;
                std::fs::create_dir_all(path.parent().ok_or("recipe file has no parent")?)?;
                tidepool_atomic_write::write_durable(&path, contents.as_bytes())?;
                cx.respond(())?
            }
            RecipeRead(actor, path) => {
                cx.respond(std::fs::read_to_string(swarm.path(actor, &path)?)?)?
            }
            RecipePresent | RecipeNotPresented(_) | RecipeUnconfirmed(_) => {
                let delivery =
                    executor.block_on(swarm.next(|pending| pending.updates.pop_front()))?;
                let presentation = delivery
                    .begin()
                    .ok_or("request update was no longer presentable")?;
                let message = presentation.message().to_owned();
                match request {
                    RecipePresent => presentation.presented(),
                    RecipeNotPresented(reason) => presentation.not_presented(reason),
                    RecipeUnconfirmed(reason) => presentation.unconfirmed(reason),
                    _ => unreachable!(),
                }
                cx.respond(message)?
            }
            RecipeAssert(name, holds) => {
                if !holds {
                    return Err(runtime_error(format!(
                        "recipe assertion failed: {name}; expected: True; observed: {holds}"
                    )));
                }
                println!("  passed: {name}");
                self.assertions += 1;
                cx.respond(())?
            }
            RecipeRestart => cx.respond(executor.block_on(self.restart())?)?,
        })
    }
}

#[derive(Default)]
struct Pending {
    activations: VecDeque<exomonad_actor::ResidentActivation>,
    updates: VecDeque<exomonad_actor::RequestUpdateDelivery>,
}

enum Inbox {
    Open(Pending),
    Draining,
}

struct RecipeSession {
    config: ActorHostConfig,
    session: ModelFreeSession,
    output_store: Option<Arc<harness::store::Store>>,
    installations: HashMap<ActorRef, LocalResidentInstallation>,
    inbox: Inbox,
    resource_policy: exomonad_node::command_resources::CommandResourcePolicy,
    command_resources: Option<Arc<exomonad_node::command_resources::CommandResourceClient>>,
    command_producers: HashSet<ActorRef>,
}

impl RecipeSession {
    fn new_root() -> Result<Arc<tempfile::TempDir>> {
        // The basename is also the journal, display and command run identity.
        // Generate it with the command owner's alphanumeric spelling.
        Ok(Arc::new(
            tempfile::Builder::new()
                .prefix("recipe-")
                .rand_bytes(24)
                .tempdir()?,
        ))
    }

    async fn start(
        repository: &Path,
        root: Arc<tempfile::TempDir>,
        selected: FrozenWorkspace,
    ) -> Result<Self> {
        let defaults = selected.config()?;
        let resource_policy = defaults.resources.clone();
        let config = crate::exomonad::run_admission::HostRuntimeBindings {
            systemd_slice: None,
            command_resources: None,
            executable: std::env::current_exe()?,
            session: "unused-in-recipe-check".into(),
            pane_environment: crate::exomonad::pane_environment(),
            jev: None,
            inference_auth: None,
        }
        .bind(
            selected,
            runtime_namespace(root.path()),
            repository.to_path_buf(),
            tidepool_atomic_write::DirectoryAnchor::open_existing(root.path())?,
            defaults.defaults,
        )?;
        let session = ModelFreeSession::start_recipe(&config, root).await?;
        let installations =
            HashMap::from([(session.actor.identity(), session.root_installation.clone())]);
        Ok(Self {
            config,
            session,
            output_store: None,
            installations,
            inbox: Inbox::Open(Pending::default()),
            resource_policy,
            command_resources: None,
            command_producers: HashSet::new(),
        })
    }

    fn actor_key(&self, actor: ActorRef) -> Result<CheckActor> {
        Ok((
            self.config.run_id.clone(),
            actor.id.0.try_into()?,
            actor.incarnation.0.try_into()?,
        ))
    }

    fn installation(&self, key: CheckActor) -> Result<&LocalResidentInstallation> {
        if key.0 != self.config.run_id {
            return Err(runtime_error("check actor belongs to an earlier swarm"));
        }
        let actor = ActorRef {
            id: exomonad_actor::ActorId(key.1.try_into()?),
            incarnation: exomonad_actor::Incarnation(key.2.try_into()?),
        };
        self.installations
            .get(&actor)
            .ok_or_else(|| runtime_error("check actor has no installed resident policy"))
    }

    fn directory(&self, key: CheckActor) -> Result<PathBuf> {
        let installation = self.installation(key)?;
        if installation.actor.identity() == self.session.actor.identity() {
            return Ok(self.config.workspace.clone());
        }
        let [worktree] = installation.launch_worktrees.as_slice() else {
            return Err(runtime_error("check operation requires one owned worktree"));
        };
        Ok(self
            .session
            .worktrees
            .lookup(&exomonad_worktree::WorktreeId::from_raw(worktree))?
            .ok_or("check worktree disappeared")?
            .cwd()
            .to_path_buf())
    }

    fn path(&self, actor: CheckActor, path: &str) -> Result<PathBuf> {
        tidepool_handlers::FsReadHandler::new(self.directory(actor)?)
            .resolve(path)
            .map_err(|error| runtime_error(format!("recipe file operation: {error:?}")))
    }

    async fn turn(&mut self, key: CheckActor, source: String) -> Result<RecipeTurnResult> {
        use exomonad_actor::{ResidentToolError, ResidentToolResponse, HASKELL_TOOL};
        use exomonad_tool::{HostedTool, ToolImplementation};
        let installation = self.installation(key)?;
        let actor = installation.actor.clone();
        let failure = |boundary: &str, error| {
            Box::new(RecipeTurnFailure::new(
                boundary,
                &source,
                error,
                retained_actor_evidence(&actor),
            )) as Box<dyn std::error::Error>
        };
        // A raw handler can also be called 'haskell'. Use the same installed
        // snapshot for checking its implementation, dispatch and completion.
        let endpoint = installation
            .policy
            .snapshot_for_request()
            .map_err(|error| failure("turn", error))?;
        let mut named = endpoint
            .tools()
            .iter()
            .filter(|tool| tool.name() == HASKELL_TOOL);
        if !matches!((named.next(), named.next()), (Some(HostedTool::Text(tool)), None)
            if tool.implementation == ToolImplementation::HaskellCell)
        {
            return Err(failure(
                "turn",
                ResidentToolError::InvalidInvocation(
                    "recipe turns require a Haskell notebook tool named 'haskell'".into(),
                ),
            ));
        }
        let call_id = uuid::Uuid::new_v4().simple().to_string();
        let operation = OriginalOperation {
            origin: ConversationOrigin::External {
                thread_id: "recipe-check".into(),
            },
            request_id: call_id.clone(),
            call_id,
        };
        let result = self
            .pump(endpoint.dispatch_boxed(ToolInvocation {
                context: Some(ToolInvocationContext::original(operation.clone())),
                name: HASKELL_TOOL.into(),
                arguments: ToolArguments::Raw(source.clone()),
            }))
            .await?;
        // Complete the actual admitting tool boundary before another actor is driven.
        let completion = self
            .pump(
                endpoint
                    .complete_boxed(exomonad_actor::ContextCheckpointBoundary::Hosted(operation)),
            )
            .await?;
        let response = result.map_err(|error| failure("turn", error))?;
        completion.map_err(|error| failure("turn completion", error))?;
        let ResidentToolResponse::Workbench(receipt) = response else {
            return Err(failure(
                "turn",
                ResidentToolError::InvalidInvocation(
                    "recipe turn did not produce a notebook receipt".into(),
                ),
            ));
        };
        classify_turn(receipt)
    }

    async fn next<T>(&mut self, take: impl Fn(&mut Pending) -> Option<T>) -> Result<T> {
        tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let Inbox::Open(pending) = &mut self.inbox else {
                    return Err(runtime_error("recipe session is draining"));
                };
                if let Some(value) = take(pending) {
                    return Ok(value);
                }
                let event = self
                    .session
                    .deployments
                    .recv()
                    .await
                    .ok_or("check deployment stream closed")?;
                self.handle_deployment(event).await?;
            }
        })
        .await
        .map_err(|_| runtime_error("recipe timed out waiting for the requested resident event"))?
    }

    async fn pump<F: Future>(&mut self, future: F) -> Result<F::Output> {
        tokio::pin!(future);
        loop {
            let event = tokio::select! {
                output = &mut future => return Ok(output),
                event = self.session.deployments.recv() =>
                    event.ok_or("check deployment stream closed")?,
            };
            self.handle_deployment(event).await?;
        }
    }

    async fn retire(&mut self) -> Shutdown {
        let cleanup = self.shutdown().await;
        let mut retained = self
            .installations
            .values()
            .map(|installation| retained_actor_evidence(&installation.actor))
            .collect::<Vec<_>>();
        retained.sort();
        Shutdown { cleanup, retained }
    }

    async fn shutdown(&mut self) -> Result<Vec<exomonad_actor::ForestRootShutdown>> {
        if let Inbox::Open(pending) = std::mem::replace(&mut self.inbox, Inbox::Draining) {
            for delivery in pending.updates {
                Self::decline(delivery);
            }
        }
        let forest = Arc::clone(&self.session.forest);
        // Delivery failures must not cancel the shutdown future. Once the
        // channel closes the forest and its host still owe their own receipts.
        let mut issues = Vec::new();
        let shutdown = forest.shutdown();
        tokio::pin!(shutdown);
        let outcomes = loop {
            tokio::select! {
                biased;
                report = &mut shutdown => break report,
                event = self.session.deployments.recv() => match event {
                    Some(event) => self.drain(event, &mut issues).await,
                    None => break shutdown.await,
                }
            }
        };
        if outcomes.is_empty()
            || !outcomes
                .iter()
                .all(exomonad_actor::ForestRootShutdown::is_confirmed)
        {
            issues.push(format!("resident forest cleanup unconfirmed: {outcomes:?}"));
        }
        self.join_host(&mut issues, APPLICATION_SHUTDOWN_TIMEOUT)
            .await;
        if let Err(error) = self.finish_resources().await {
            issues.push(format!("command resource cleanup: {error}"));
        }
        if issues.is_empty() {
            Ok(outcomes)
        } else {
            Err(runtime_error(issues.join("; ")))
        }
    }

    async fn drain(&mut self, event: LocalResidentDeployment, issues: &mut Vec<String>) {
        if let Err(error) = self.handle_deployment(event).await {
            issues.push(format!("recipe deployment during shutdown: {error}"));
        }
    }

    async fn join_host(&mut self, issues: &mut Vec<String>, timeout: Duration) {
        let joined = tokio::time::timeout(timeout, async {
            loop {
                tokio::select! {
                    biased;
                    joined = &mut self.session.hosted => break joined,
                    event = self.session.deployments.recv() => match event {
                        Some(event) => self.drain(event, issues).await,
                        None => break (&mut self.session.hosted).await,
                    }
                }
            }
        })
        .await;
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(error)) => issues.push(format!("joining hosted recipe root: {error}")),
            Err(_) => {
                issues.push(format!(
                    "hosted recipe root did not join within {timeout:?}; cleanup unconfirmed"
                ));
                if let Err(detail) = model_free::abort_hosted(&mut self.session.hosted).await {
                    issues.push(detail);
                }
            }
        }
        while let Ok(event) = self.session.deployments.try_recv() {
            self.drain(event, issues).await;
        }
    }

    fn decline(delivery: exomonad_actor::RequestUpdateDelivery) {
        if let Some(presentation) = delivery.begin() {
            presentation.not_presented("recipe session is shutting down".into());
        }
    }

    async fn handle_deployment(&mut self, event: LocalResidentDeployment) -> Result<()> {
        match event {
            LocalResidentDeployment::DisplayPublished(request) => {
                if self.output_store.is_none() {
                    match display_output::open_run_store(self.session.session_root.path()) {
                        Ok(store) => self.output_store = Some(store),
                        Err(error) => {
                            request.answer(exomonad_actor::DisplayPublicationOutcome::Unconfirmed(
                                format!("recipe output store is unavailable: {error}"),
                            ));
                            return Ok(());
                        }
                    }
                }
                let session = &self.session;
                display_output::publish(
                    &session.forest,
                    self.output_store
                        .as_ref()
                        .expect("recipe output store was opened"),
                    &runtime_namespace(session.session_root.path()),
                    None,
                    None,
                    &request,
                );
                Ok(())
            }
            LocalResidentDeployment::PolicyInstalled(installation) => {
                let session = &self.session;
                let workspace_ready = (|| -> Result<()> {
                    if let [worktree] = installation.launch_worktrees.as_slice() {
                        let tree = session
                            .worktrees
                            .lookup(&exomonad_worktree::WorktreeId::from_raw(worktree))?
                            .ok_or("admitted check worktree missing")?;
                        let principal = WorktreePrincipal::exact_actor(
                            &runtime_namespace(session.session_root.path()),
                            installation.actor.identity().id.0,
                            installation.actor.identity().incarnation.0,
                        );
                        if session
                            .bindings
                            .lock()
                            .membership(tree.id(), &principal)
                            .is_none()
                            || installation.worktree_custody.is_none()
                        {
                            return Err(runtime_error(
                                "recipe actor lacks exact admitted worktree custody",
                            ));
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = workspace_ready {
                    if let Some(admission) = &installation.spawn_admission {
                        admission.fail(error.to_string());
                    }
                    return Err(error);
                }
                if installation.creator.is_none() {
                    session.authority.install_grant(
                        installation.actor.identity().into(),
                        ActorWorktreeGrant::Repository,
                    );
                }
                let actor = installation.actor.identity();
                let admission = installation.spawn_admission.clone();
                self.installations.insert(actor, *installation);
                if let Some(admission) = admission {
                    admission.acknowledge(actor)?;
                }
                Ok(())
            }
            LocalResidentDeployment::CommandBackend(request) => {
                let resources = match &self.command_resources {
                    Some(resources) => Ok(Arc::clone(resources)),
                    None => crate::exomonad::resources::connect_existing(
                        self.resource_policy.clone(),
                        exomonad_node::command_resources::CommandRunIdentity::new(
                            self.config.run_id.clone(),
                            self.session.host_incarnation.incarnation().0,
                        )?,
                    )
                    .await
                    .map(|resources| {
                        self.command_resources = Some(Arc::clone(&resources));
                        resources
                    }),
                };
                let backend = resources
                    .map_err(|error| {
                        tidepool_bridge_effects::CommandError::CommandUnavailable(format!(
                            "recipe command resources unavailable: {error}"
                        ))
                    })
                    .and_then(|resources| {
                        let bubblewrap = resolve_scope_bubblewrap(&self.config.pane_environment)
                            .map_err(|error| {
                                tidepool_bridge_effects::CommandError::CommandUnavailable(format!(
                                    "cannot resolve bubblewrap for recipe commands: {error}"
                                ))
                            })?;
                        let session = &self.session;
                        Ok(Arc::new(commands::HostCommandBackend::new(
                            resources,
                            request.owner,
                            resident_command_roots(
                                &session.authority,
                                &session.worktrees,
                                &self.config.workspace,
                                request.owner,
                            )
                            .map_err(|error| {
                                tidepool_bridge_effects::CommandError::CommandUnavailable(format!(
                                    "cannot resolve recipe command authority: {error}"
                                ))
                            })?,
                            bubblewrap,
                        ))
                            as Arc<dyn exomonad_actor::command_jobs::CommandBackend>)
                    });
                if backend.is_ok() {
                    self.command_producers.insert(request.owner);
                }
                request.supply(backend);
                Ok(())
            }
            LocalResidentDeployment::NotificationSend(command) => {
                command.rejected(exomonad_actor::NotificationError::Unavailable);
                Ok(())
            }
            LocalResidentDeployment::NotificationPoll(command) => {
                command.observed(Err(exomonad_actor::NotificationError::Unavailable));
                Ok(())
            }
            LocalResidentDeployment::ReleaseAwait(request) => {
                let release = match self.seal_actor(request.actor).await {
                    Ok(()) => exomonad_actor::ResourceRelease::Released,
                    Err(error) => exomonad_actor::ResourceRelease::Retained(format!(
                        "command resource producer cleanup remains unconfirmed: {error}"
                    )),
                };
                request.answer(release);
                Ok(())
            }
            LocalResidentDeployment::Retired { actor, terminal } => {
                tracing::info!(target: "exomonad_actor::lifecycle", ?actor, ?terminal,
                    cleanup = ?self.installations.get(&actor).and_then(|installation| installation.actor.terminal().cleanup()),
                    "recipe actor retired");
                self.session.authority.remove_grant(actor.into());
                if let Err(error) = self.seal_actor(actor).await {
                    tracing::warn!(?actor, %error, "recipe command producer retirement remains unconfirmed");
                }
                Ok(())
            }
            LocalResidentDeployment::RequestUpdate { delivery } => {
                match &mut self.inbox {
                    Inbox::Open(pending) => pending.updates.push_back(delivery),
                    Inbox::Draining => Self::decline(delivery),
                }
                Ok(())
            }
            LocalResidentDeployment::SessionReady { activation } => {
                if let Inbox::Open(pending) = &mut self.inbox {
                    pending.activations.push_back(activation);
                }
                Ok(())
            }
            LocalResidentDeployment::ChildExited { notice } => {
                tracing::info!(target: "exomonad_actor::lifecycle", owner = ?notice.owner,
                    child = ?notice.child.identity(), terminal = ?notice.terminal,
                    cleanup = ?notice.child.terminal().cleanup(), "recipe child exited");
                Ok(())
            }
            LocalResidentDeployment::ModelNotice(_)
            | LocalResidentDeployment::RequestCancellation { .. } => {
                // Recipe effects observe the actor/request owners directly. These
                // notices neither acknowledge requests nor certify target cleanup.
                Ok(())
            }
        }
    }

    async fn seal_actor(&mut self, actor: ActorRef) -> std::io::Result<()> {
        if self.command_producers.contains(&actor) {
            let resources = self
                .command_resources
                .as_ref()
                .ok_or_else(|| std::io::Error::other("command resource owner is unavailable"))?;
            resources.seal_producer(&producer(actor)).await?;
            self.command_producers.remove(&actor);
        }
        Ok(())
    }

    async fn finish_resources(&mut self) -> Result<()> {
        let mut failures = Vec::new();
        if let Some(resources) = &self.command_resources {
            for actor in self.command_producers.clone() {
                match resources.seal_producer(&producer(actor)).await {
                    Ok(()) => {
                        self.command_producers.remove(&actor);
                    }
                    Err(error) => failures.push(format!("{actor:?}: {error}")),
                }
            }
        } else if !self.command_producers.is_empty() {
            return Err(runtime_error(
                "command resource producers remain unsealed: resource owner unavailable",
            ));
        }
        if failures.is_empty() {
            self.command_resources = None;
            Ok(())
        } else {
            Err(runtime_error(format!(
                "command resource producers remain unsealed: {}",
                failures.join("; ")
            )))
        }
    }
}

fn producer(actor: ActorRef) -> exomonad_node::command_resources::CommandActorIdentity {
    exomonad_node::command_resources::CommandActorIdentity::new(actor.id.0, actor.incarnation.0)
}

fn retained_actor_evidence(actor: &exomonad_actor::LocalActorRef) -> String {
    let terminal = actor.terminal();
    let retained = match terminal.get() {
        Some(terminal) => format!("{terminal:?}"),
        None => "not yet published (does not establish liveness)".into(),
    };
    let cleanup = match terminal.cleanup() {
        Some(cleanup) => format!("{cleanup:?}"),
        None => "not yet observed (does not establish release)".into(),
    };
    format!(
        "actor {}; retained terminal: {retained}; retained cleanup: {cleanup}",
        actor.identity()
    )
}

impl DispatchEffect for Driver {
    fn dispatch(
        &mut self,
        request: &HaskellValue,
        cx: &EffectContext<'_>,
    ) -> std::result::Result<Option<Response>, EffectError> {
        let request = RecipeCheckReq::from_value(request, cx.table())?;
        self.service(request, cx)
            .map(Some)
            .map_err(|error| EffectError::Handler(error.to_string()))
    }

    fn prepare_dispatch(
        &mut self,
        request: &HaskellValue,
        cx: &EffectContext<'_>,
    ) -> std::result::Result<EffectDispatch, EffectError> {
        // RecipeCheck runs a private one-shot machine whose driver owns the
        // mutable check session; no shared actor checkout waits on service.
        self.dispatch(request, cx)
            .map(|response| response.map_or(EffectDispatch::Unhandled, EffectDispatch::Immediate))
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_scope_bubblewrap;
    use super::select_checks;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[test]
    fn recipe_turn_diagnostics_preserve_original_transport_error() {
        let error = super::RecipeTurnFailure::new(
            "turn completion",
            "pure ()",
            exomonad_actor::ResidentToolError::Unavailable("original completion failure".into()),
            "actor 2@1; retained terminal: not yet published".into(),
        );
        let original = std::error::Error::source(&error)
            .unwrap()
            .downcast_ref::<exomonad_actor::ResidentToolError>()
            .unwrap();
        assert!(
            matches!(original, exomonad_actor::ResidentToolError::Unavailable(detail)
            if detail == "original completion failure")
        );
        let detail = error.to_string();
        assert!(detail.contains(&original.to_string()), "{detail}");
        assert!(
            detail.contains("actor 2@1; retained terminal: not yet published"),
            "{detail}"
        );
    }

    #[test]
    fn preparation_result_reaches_execution_only_after_confirmed_close() {
        let events = RefCell::new(Vec::new());
        let prepared = super::super::run_compiler_preparation(|settlement| {
            events.borrow_mut().push("compile");
            settlement(tidepool_runtime::CompilerTransactionClose::Clean);
            events.borrow_mut().push("closed");
            Ok(42)
        })
        .unwrap();
        events.borrow_mut().push("execute");
        assert_eq!(prepared, 42);
        assert_eq!(*events.borrow(), ["compile", "closed", "execute"]);
    }

    #[test]
    fn preparation_refusal_and_unconfirmed_cancellation_never_authorize_execution() {
        type Action = Result<i32, Box<dyn std::error::Error>>;
        for refuses in [false, true] {
            for confirmed in [false, true] {
                let mut executed = false;
                let result = super::super::run_compiler_preparation(|settlement| -> Action {
                    settlement(if confirmed {
                        tidepool_runtime::CompilerTransactionClose::Clean
                    } else {
                        tidepool_runtime::CompilerTransactionClose::Unconfirmed(
                            tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                                tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                                tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                                    disconnect: None,
                                },
                            ),
                        )
                    });
                    if refuses {
                        Err(super::runtime_error("recipe source refused"))
                    } else {
                        Ok(42)
                    }
                });
                let result = result.map(|prepared| {
                    executed = true;
                    prepared
                });
                assert_eq!(executed, confirmed && !refuses);
                assert_eq!(result.is_ok(), confirmed && !refuses);
                if !confirmed {
                    let withheld = result
                        .unwrap_err()
                        .downcast::<super::super::PreparationCleanupUnconfirmed<Action>>()
                        .expect("cleanup takes precedence over the action");
                    assert!(!withheld.outcome.cleanup.observation().is_confirmed());
                    assert_eq!(withheld.outcome.action.unwrap().is_err(), refuses);
                }
            }
        }
    }

    #[tokio::test]
    async fn cancelled_preparation_closes_admission_without_publishing_its_result() {
        let mut owner = exomonad_actor::CompilerPreparationOwner::new();
        let cleanup = owner.cleanup();
        let (entered, admitted) = tokio::sync::oneshot::channel();
        let mut operation = Box::pin(owner.scope(async {
            let prepared = exomonad_actor::ActorCompilerCloseOwner::current()
                .unwrap()
                .run(|settlement| {
                    settlement(tidepool_runtime::CompilerTransactionClose::Clean);
                    42
                })
                .unwrap();
            entered.send(()).unwrap();
            std::future::pending::<()>().await;
            prepared.action
        }));
        tokio::select! {
            _ = &mut operation => panic!("preparation must still be pending"),
            ready = admitted => ready.unwrap(),
        }
        assert!(!cleanup.observation().admission_closed);
        drop(operation);
        assert!(cleanup.observation().admission_closed);
        assert!(cleanup.observation().is_confirmed());
        assert_eq!(
            cleanup.observation().work,
            vec![exomonad_actor::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::Clean
            ),]
        );
    }

    #[test]
    fn recipe_preparation_uses_one_runtime_source_transaction() {
        use super::*;
        let workspace = tempfile::tempdir().unwrap();
        crate::actor_host::test_campaign::scaffold_workspace(workspace.path());
        let authored = workspace.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(
            authored.join("Project/EpochStartupChecks.hs"),
            include_str!("fixtures/recipe_fresh_original_epoch.hs"),
        )
        .unwrap();
        crate::exomonad::edit_fixture_project_config(&authored, |project| {
            project.haskell.modules.clear();
            project.haskell.checks =
                vec!["Project.EpochStartupChecks.installedOriginalEpoch".into()];
        });
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        // This is the production recipe issuer, including its lifecycle ticket.
        // An enclosing raw compiler transaction would refuse ForeignTransaction.
        let prepared = prepare_recipe(
            "Project.EpochStartupChecks.installedOriginalEpoch",
            &selected,
        )
        .unwrap();
        assert!(prepared
            .artifacts
            .artifacts()
            .targets
            .contains_key(tidepool_runtime::session::PREPARED_SCAFFOLD_TARGET));
        assert!(!prepared.artifacts.artifacts().warnings.has_io);
    }

    async fn run_epoch_recipe(entry: &str) -> super::Result<()> {
        use super::*;
        let workspace = tempfile::tempdir().unwrap();
        crate::actor_host::test_campaign::scaffold_workspace(workspace.path());
        let authored = workspace.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(
            authored.join("Project/EpochStartupChecks.hs"),
            include_str!("fixtures/recipe_fresh_original_epoch.hs"),
        )
        .unwrap();
        crate::exomonad::edit_fixture_project_config(&authored, |project| {
            project.haskell.modules.clear();
            project.haskell.checks = vec![entry.into()];
        });
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        run(workspace.path(), &selected, Some(entry)).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recipe_fresh_worker_publishes_installed_originals_before_typed_request() {
        run_epoch_recipe("Project.EpochStartupChecks.installedOriginalEpoch")
            .await
            .expect(
                "the real fresh worker must publish its installed source before request execution",
            );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recipe_terminal_reply_cannot_certify_an_interrupted_predicate() {
        let failure = run_epoch_recipe("Project.EpochStartupChecks.interruptedPredicate")
            .await
            .unwrap_err()
            .downcast::<super::ConfiguredCheckFailure>()
            .unwrap();
        assert!(failure.cleanup.is_none(), "{failure}");
        assert!(
            matches!(failure.primary, Some(super::CheckFailure::Execution(_))),
            "{failure}"
        );
        assert!(
            failure
                .to_string()
                .contains("actor replied before the assertion returned"),
            "{failure}"
        );
    }

    #[test]
    fn recipe_publication_refusal_does_not_establish_a_compiler_refusal() {
        use tidepool_runtime::session::{
            WorkbenchPublicationOutcome, WorkbenchResponse, WorkbenchRunStatus,
        };
        let receipt = WorkbenchResponse {
            status: WorkbenchRunStatus::Rejected,
            summary: None,
            items: Vec::new(),
            next_index: 0,
            total: 1,
            publication: Some(WorkbenchPublicationOutcome::Rejected {
                detail: "generation retired".into(),
            }),
        };
        assert!(matches!(
            super::classify_turn(receipt).unwrap(),
            super::RecipeTurnResult::RecipeIncomplete(_)
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recipe_turn_refuses_a_raw_handler_named_haskell() {
        use super::*;
        let workspace = tempfile::tempdir().unwrap();
        crate::actor_host::test_campaign::scaffold_workspace(workspace.path());
        let authored = workspace.path().join(".exomonad");
        std::fs::write(
            authored.join("AgentSpec.hs"),
            include_str!("fixtures/recipe_non_notebook_spec.hs"),
        )
        .unwrap();
        crate::exomonad::edit_fixture_project_config(&authored, |project| {
            project.haskell.modules.clear();
        });
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        let mut driver = Driver::start(workspace.path(), selected).await.unwrap();
        let live = driver.active().unwrap();
        let key = live.actor_key(live.session.actor.identity()).unwrap();
        let implementations: Vec<_> = live
            .installation(key.clone())
            .unwrap()
            .policy
            .snapshot_for_request()
            .unwrap()
            .tools()
            .iter()
            .filter(|tool| tool.name() == exomonad_actor::HASKELL_TOOL)
            .map(exomonad_tool::HostedTool::implementation)
            .collect();
        let result = live
            .turn(key, "Tidepool.Check.assertThat \"never run\" False".into())
            .await;
        driver.finish().await.cleanup.unwrap();
        assert_eq!(
            implementations,
            [exomonad_tool::ToolImplementation::ResidentHandler]
        );
        let failure = result.unwrap_err().downcast::<RecipeTurnFailure>().unwrap();
        assert!(
            matches!(
                &failure.error,
                exomonad_actor::ResidentToolError::InvalidInvocation(_)
            ),
            "{failure}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recipe_display_commits_and_reopens_in_each_restarted_session() {
        use super::*;
        use harness::store::actor_output::ActorOutputOrigin;

        let workspace = tempfile::tempdir().unwrap();
        crate::actor_host::test_campaign::scaffold_workspace(workspace.path());
        let authored = workspace.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(
            authored.join("Project/RecipeBoundaryChecks.hs"),
            include_str!("fixtures/recipe_unbound_restart.hs"),
        )
        .unwrap();
        crate::exomonad::edit_fixture_project_config(&authored, |project| {
            project.haskell.modules.clear();
            project.haskell.checks = vec!["Project.RecipeBoundaryChecks.displayPublication".into()];
        });
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        let prepared = tokio::task::block_in_place(|| {
            prepare_recipe("Project.RecipeBoundaryChecks.displayPublication", &selected)
        })
        .unwrap();
        let mut driver = Driver::start(workspace.path(), selected).await.unwrap();
        let mut origins = Vec::new();
        for round in 0..2 {
            let result = driver.execute(&prepared);
            if let Err(error) = result {
                driver.finish().await.cleanup.unwrap();
                panic!("actual display recipe failed: {error}");
            }
            assert_eq!(driver.assertions, round + 1);
            let live = driver.active().unwrap();
            let session = &live.session;
            let root = Arc::clone(&session.session_root);
            let actor = session.actor.identity();
            assert_eq!(runtime_namespace(root.path()), live.config.run_id);
            exomonad_node::command_resources::CommandRunIdentity::new(
                live.config.run_id.clone(),
                session.host_incarnation.incarnation().0,
            )
            .unwrap();
            let released = session.host_incarnation.release_observation();
            let origin = ActorOutputOrigin {
                run: runtime_namespace(root.path()),
                native_actor: actor.id.0,
                incarnation: actor.incarnation.0,
            };
            let history = live
                .output_store
                .as_ref()
                .unwrap()
                .actor_output_page(&origin, 0, 10)
                .unwrap();
            assert_eq!(history.outputs.len(), 1);
            assert_eq!(history.outputs[0].emission().page.text, "True");
            origins.push(origin.clone());
            if round == 0 {
                let previous = live.actor_key(actor).unwrap();
                let previous_journal = crate::exomonad::exomonad_journal_path(
                    &live.config.workspace,
                    &live.config.run_id,
                );
                crate::exomonad::edit_fixture_project_config(
                    &driver.repository.path().join(".exomonad"),
                    |project| {
                        project
                            .launch
                            .source_exclude
                            .push("extra-build-output".into())
                    },
                );
                let selection = driver.restart().await.unwrap();
                let next = driver.active().unwrap();
                assert!(next.output_store.is_none());
                assert!(next.installation(previous).is_err());
                assert_eq!(
                    next.config.workspace_inputs.as_ref().unwrap().identity(),
                    selection
                );
                assert_eq!(
                    next.config.source_exclude.last().unwrap(),
                    "extra-build-output"
                );
                let next_journal = crate::exomonad::exomonad_journal_path(
                    &next.config.workspace,
                    &next.config.run_id,
                );
                assert_ne!(previous_journal, next_journal);
                assert!(previous_journal.is_file() && next_journal.is_file());
            } else {
                let actor = session.actor.clone();
                let key = live.actor_key(actor.identity()).unwrap();
                let refusal = live
                    .turn(key.clone(), "pure (1 :: Bool)".into())
                    .await
                    .unwrap();
                assert!(
                    matches!(refusal, RecipeTurnResult::RecipeRejected(_)),
                    "{refusal:?}"
                );
                let retained = retained_actor_evidence(&actor);
                assert!(
                    retained.contains("retained terminal: not yet published"),
                    "{retained}"
                );
                assert!(
                    retained.contains("retained cleanup: not yet observed"),
                    "{retained}"
                );
                assert!(actor.terminal().get().is_none());
                let continued = live.turn(key.clone(), "pure ()".into()).await.unwrap();
                assert!(
                    matches!(continued, RecipeTurnResult::RecipeCommitted(_)),
                    "{continued:?}"
                );
                let terminal = exomonad_actor::ActorTerminal::new(
                    exomonad_actor::ActorExitKind::Cancelled,
                    "exact recipe diagnostic retirement",
                );
                live.pump(actor.retire_by(actor.identity(), terminal.clone()))
                    .await
                    .unwrap()
                    .unwrap();
                let failure = live
                    .turn(key, "pure ()".into())
                    .await
                    .unwrap_err()
                    .downcast::<RecipeTurnFailure>()
                    .expect("the retired actor must refuse tool dispatch");
                assert!(
                    matches!(
                        &failure.error,
                        exomonad_actor::ResidentToolError::Unavailable(_)
                    ),
                    "{failure}"
                );
                let rejection = failure.to_string();
                assert!(
                    rejection.contains(&failure.error.to_string()),
                    "{rejection}"
                );
                assert!(
                    rejection.contains(&format!("actor {}; retained terminal:", actor.identity())),
                    "{rejection}"
                );
                assert!(rejection.contains(&terminal.summary), "{rejection}");
                assert!(
                    rejection.contains("retained cleanup: ResidentCleanupOutcome"),
                    "{rejection}"
                );
                assert!(actor.terminal().cleanup().unwrap().is_confirmed());
                std::fs::write(
                    driver.repository.path().join(".exomonad/config.toml"),
                    "invalid = [",
                )
                .unwrap();
                assert!(driver.restart().await.is_err());
                assert!(driver.active().is_err());
            }
            assert!(matches!(
                *released.borrow(),
                host_incarnation::HostLeaseRelease::Released
            ));
            let reopened = display_output::open_run_store(root.path()).unwrap();
            let recovered = reopened.actor_output_page(&origin, 0, 10).unwrap();
            assert_eq!(recovered.outputs.len(), 1);
            assert_eq!(
                recovered.outputs[0].reference(),
                history.outputs[0].reference()
            );
            assert_eq!(
                recovered.outputs[0].emission(),
                history.outputs[0].emission()
            );
        }
        let cleanup = driver.finish().await.cleanup.unwrap();
        assert!(!cleanup.is_empty());
        assert!(cleanup
            .iter()
            .all(exomonad_actor::ForestRootShutdown::is_confirmed));
        assert_ne!(origins[0].run, origins[1].run);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recipe_restart_requires_the_previous_physical_host_release() {
        use super::*;

        let workspace = tempfile::tempdir().unwrap();
        crate::actor_host::test_campaign::scaffold_workspace(workspace.path());
        crate::exomonad::edit_fixture_project_config(
            &workspace.path().join(".exomonad"),
            |project| project.haskell.modules.clear(),
        );
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        let mut driver = Driver::start(workspace.path(), selected).await.unwrap();
        let live = driver.active().unwrap();
        let _storage = Arc::clone(&live.session.session_root);
        let lease = Arc::clone(&live.session.host_incarnation);
        let mut released = lease.release_observation();
        let refusal = driver.restart().await.unwrap_err();
        assert!(
            refusal.to_string().contains("physical host lease"),
            "{refusal}"
        );
        assert!(driver.active().is_err());
        assert!(matches!(
            *released.borrow(),
            host_incarnation::HostLeaseRelease::Pending
        ));
        drop(lease);
        await_host_lease_release(&mut released, APPLICATION_SHUTDOWN_TIMEOUT)
            .await
            .unwrap();
        // A later release cannot rewrite the refused transition.
        let retained = driver.finish().await.cleanup.unwrap_err();
        assert!(
            refusal.to_string().contains(&retained.to_string()),
            "{retained}"
        );
    }

    #[test]
    fn recipe_commands_use_the_frozen_declared_environment() {
        let environment = crate::exomonad::pane_environment();
        let path = environment
            .get("PATH")
            .expect("recipe commands require the frozen command PATH");
        assert_eq!(std::env::var("PATH").unwrap(), *path);
        let bubblewrap = resolve_scope_bubblewrap(&environment)
            .expect("declared recipe command tools include executable bubblewrap");
        assert!(bubblewrap.is_absolute());

        let unavailable = tempfile::tempdir().unwrap();
        let unavailable_environment =
            BTreeMap::from([("PATH".into(), unavailable.path().to_str().unwrap().into())]);
        assert_eq!(
            resolve_scope_bubblewrap(&unavailable_environment)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound,
            "an explicit frozen selection cannot fall back to ambient tools"
        );
    }

    #[test]
    fn counted_check_preserves_zero_coverage_and_cleanup_causes() {
        use super::*;
        let failure = counted_check_outcome::<()>(
            "Project.Checks.empty",
            Ok(()),
            0,
            Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "cleanup sentinel",
            ))),
        )
        .unwrap_err();
        assert!(matches!(
            failure.primary,
            Some(CheckFailure::NoAssertions { .. })
        ));
        let cleanup = failure.cleanup.unwrap();
        assert_eq!(cleanup.to_string(), "cleanup sentinel");
        assert_eq!(
            cleanup.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            counted_check_outcome("counted", Ok(()), 2, Ok(())).unwrap(),
            2
        );
    }

    #[test]
    fn counted_check_keeps_failed_execution_primary_before_cleanup() {
        use super::*;
        let original = RecipeCompilationFailure {
            error: tidepool_runtime::RuntimeError::Jit(EffectError::Handler(
                "assertion sentinel".into(),
            )),
            detail: "original failed assertion".into(),
        };
        let failure = counted_check_outcome::<()>(
            "failed",
            Err(original),
            0,
            Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "cleanup sentinel",
            ))),
        )
        .unwrap_err();
        let Some(CheckFailure::Execution(original)) = &failure.primary else {
            panic!("failed execution must not become NoAssertions");
        };
        assert!(matches!(&original.error,
            tidepool_runtime::RuntimeError::Jit(EffectError::Handler(detail)) if detail == "assertion sentinel"));
        let cleanup = failure.cleanup.as_ref().unwrap();
        assert_eq!(cleanup.to_string(), "cleanup sentinel");
        assert_eq!(
            cleanup.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            std::error::Error::source(&failure).unwrap().to_string(),
            "original failed assertion"
        );
        assert!(failure.to_string().contains("cleanup sentinel"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn configured_checks_require_counted_assertions_after_confirmed_cleanup() {
        use super::*;
        let workspace = tempfile::tempdir().unwrap();
        let authored = workspace.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(
            authored.join("config.toml"),
            "[defaults]\nmodel = 'gpt-6.1-sol'\neffort = 'low'\n[haskell]\nsource_roots = ['.']\nmodules = []\nchecks = ['Project.AssertionCoverage.empty']\n",
        ).unwrap();
        std::fs::write(
            authored.join("Project/AssertionCoverage.hs"),
            include_str!("fixtures/recipe_assertion_coverage.hs"),
        )
        .unwrap();
        let selection = tempfile::tempdir().unwrap();
        let selected =
            FrozenWorkspace::capture_for_check(workspace.path(), selection.path()).unwrap();
        // Source capture and preparation do not require runtime assertions.
        let refusal = run(workspace.path(), &selected, None).await.unwrap_err();
        let refusal = refusal
            .downcast_ref::<ConfiguredCheckFailure>()
            .unwrap_or_else(|| {
                panic!("configured check failed before its counted outcome: {refusal}")
            });
        assert!(matches!(
            refusal.primary,
            Some(CheckFailure::NoAssertions { .. })
        ));
        assert!(
            refusal.cleanup.is_none(),
            "real shutdown must be confirmed: {refusal}"
        );

        for (name, expected) in [("generic", 0), ("counted", 2), ("failed", 0)] {
            let entry = format!("Project.AssertionCoverage.{name}");
            let prepared =
                tokio::task::block_in_place(|| prepare_recipe(&entry, &selected)).unwrap();
            let mut driver = Driver::start(workspace.path(), selected.clone())
                .await
                .unwrap();
            let execution = driver.execute(&prepared);
            assert_eq!(driver.assertions, expected);
            let count = driver.assertions;
            let cleanup = driver.finish().await.cleanup.unwrap();
            assert!(!cleanup.is_empty());
            assert!(cleanup
                .iter()
                .all(exomonad_actor::ForestRootShutdown::is_confirmed));
            let outcome = counted_check_outcome(&entry, execution, count, Ok(cleanup));
            match name {
                "generic" => assert!(matches!(
                    outcome.unwrap_err().primary,
                    Some(CheckFailure::NoAssertions { .. })
                )),
                "counted" => assert_eq!(outcome.unwrap(), 2),
                "failed" => {
                    let failure = outcome.unwrap_err();
                    assert!(matches!(failure.primary, Some(CheckFailure::Execution(_))));
                    assert!(
                        failure.to_string().contains("original failed assertion"),
                        "{failure}"
                    );
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn recipe_selector_matches_one_configured_entry_exactly() {
        let checks = vec![
            "Project.Checks.workbench".to_owned(),
            "Project.JevChecks.reflex".to_owned(),
        ];

        assert_eq!(
            select_checks(&checks, Some("Project.JevChecks.reflex")).unwrap(),
            vec![&checks[1]]
        );
        assert_eq!(
            select_checks(&checks, None).unwrap(),
            vec![&checks[0], &checks[1]]
        );
    }

    #[test]
    fn recipe_selector_rejects_unconfigured_entries() {
        let checks = vec!["Project.Checks.workbench".to_owned()];
        let error = select_checks(&checks, Some("Project.Checks.missing")).unwrap_err();
        assert!(error.to_string().contains("Project.Checks.missing"));
        assert!(error.to_string().contains("Project.Checks.workbench"));
    }
}

#[cfg(test)]
mod prepared_contract_tests;
