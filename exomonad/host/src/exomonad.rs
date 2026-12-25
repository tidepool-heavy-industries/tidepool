//! Exomonad process composition and one-command tmux bootstrap.
//!
//! One host process owns resident Haskell actors and native Harness conversations.
//! Tmux displays host and compiler diagnostics.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use exomonad_actor::ActorRef;
use exomonad_actor::{Backend, Model, Reasoning};

use exomonad_node::{TmuxLaunch, TmuxPaneId, TmuxSession};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tracing::Instrument;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

pub(crate) const STATUS_VERSION: u32 = 5;
// Root startup includes up to five minutes of resource admission before launch.
const INTERACTIVE_START_TIMEOUT: Duration = Duration::from_secs(420);
mod compiler_service;
mod execution_policy;
pub(crate) mod host_shutdown;
pub use host_shutdown::PublishedReceipt as PublishedHostShutdownReceipt;
mod inference_selection;
mod launch_preflight;
pub mod lifecycle_outcome;
pub(crate) mod model_catalog;
pub use inference_selection::AgentInferenceDefaults as ExomonadAgentDefaults;
pub mod resources;
pub(crate) mod run_admission;
mod runtime_inputs;
mod scaffold;
pub(crate) mod source;
pub mod workspace;

pub use launch_preflight::PreflightMode;
pub use scaffold::{FlakeLock, NewRefusal, NixLock};

const EXOMONAD_CONFIG: &str = ".exomonad/config.toml";

/// The `nix` executable that fetches the project's flake inputs when
/// `[haskell.flake_sources]` pins Haskell source outside the workspace. Set by
/// the packaged `exomonad` wrapper and the dev shell; otherwise the one on `PATH`.
const ENV_NIX_BIN: &str = "EXOMONAD_NIX_BIN";
/// When present, source admission uses only already available pinned inputs.
const ENV_NIX_OFFLINE: &str = "EXOMONAD_NIX_OFFLINE";

const BOUNDARY_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const BOUNDARY_PROBE_ERROR_LIMIT: usize = 16 * 1024;
const COMPILER_DAEMON_START_TIMEOUT: Duration = Duration::from_secs(30);
const COMPILER_DAEMON_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub struct NewOptions {
    pub path: Option<PathBuf>,
    /// How the `flake.nix` the scaffolding writes is locked. Production locks
    /// it with `nix`; a caller that must not reach the network supplies its
    /// own.
    pub lock: Box<dyn FlakeLock>,
}

impl Default for NewOptions {
    fn default() -> Self {
        Self {
            path: None,
            lock: Box::new(NixLock),
        }
    }
}

pub struct InitOptions {
    pub workspace: Option<PathBuf>,
    pub session: Option<String>,
    pub recreate: bool,
    pub no_attach: bool,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub preflight: PreflightMode,
}

pub struct HostOptions {
    pub run_id: String,
    pub run_root: PathBuf,
}

/// Immutable coordinates only; captured source/configuration and Store remain
/// owned by their existing run selections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunLaunchCoordinates {
    version: u32,
    run_id: String,
    workspace: PathBuf,
    session: String,
    agent: ExomonadAgentDefaults,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_resources: Option<exomonad_node::systemd_slice::RunResourceSelection>,
}

struct AdmittedHost {
    workspace: PathBuf,
    session: String,
    run_id: String,
    run_root: PathBuf,
    status_path: PathBuf,
    agent: ExomonadAgentDefaults,
    run_resources: Option<exomonad_node::systemd_slice::RunResourceSelection>,
}

const RUN_LAUNCH_VERSION: u32 = 2;

impl RunLaunchCoordinates {
    fn read(root: &Path, expected: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let bytes = std::fs::read(root.join("launch.json")).map_err(|error| {
            std::io::Error::new(error.kind(), format!("cannot read admitted launch coordinates: {error}; legacy runs require their retained matching binary"))
        })?;
        let wire: serde_json::Value = serde_json::from_slice(&bytes)?;
        let agent = wire
            .get("agent")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| runtime_error("run launch coordinates have no agent selection"))?;
        match wire.get("version").and_then(serde_json::Value::as_u64) {
            Some(1)
                if agent.get("model").is_some_and(serde_json::Value::is_string)
                    && !agent.contains_key("reasoning") => {}
            Some(version)
                if version == u64::from(RUN_LAUNCH_VERSION)
                    && agent.get("model").is_some_and(serde_json::Value::is_object)
                    && agent
                        .get("reasoning")
                        .is_some_and(serde_json::Value::is_object)
                    && !agent.contains_key("effort") => {}
            _ => {
                return Err(runtime_error(
                    "unsupported run launch selection format; use its matching binary",
                ));
            }
        }
        let value: Self = serde_json::from_value(wire)?;
        if value.run_id != expected || !value.workspace.is_absolute() {
            return Err(runtime_error(
                "run launch coordinates do not match requested identity",
            ));
        }
        TmuxSession::new(value.session.clone())?;
        if let Some(resources) = &value.run_resources {
            resources.validate_record(&value.run_id, root)?;
        }
        Ok(value)
    }
    fn publish(&self, root: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if self.version != RUN_LAUNCH_VERSION {
            return Err(runtime_error(
                "new launch publication requires the current selection format",
            ));
        }
        self.agent.validate().map_err(runtime_error)?;
        let bytes = serde_json::to_vec_pretty(self)?;
        if !tidepool_atomic_write::write_durable_new(&root.join("launch.json"), &bytes)? {
            return Err(runtime_error("run launch coordinates already published"));
        }
        Ok(())
    }
    fn admit(self, run_root: PathBuf) -> AdmittedHost {
        AdmittedHost {
            workspace: self.workspace,
            session: self.session,
            run_id: self.run_id,
            status_path: run_root.join("status.json"),
            run_root,
            agent: self.agent,
            run_resources: self.run_resources,
        }
    }
}

/// Permanent admission failures require operator action, not a service retry.
#[derive(Debug)]
pub struct HostBootRefusal {
    stage: &'static str,
    source: Box<dyn std::error::Error>,
}
impl std::fmt::Display for HostBootRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host {} refused: {}", self.stage, self.source)
    }
}
impl std::error::Error for HostBootRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}
pub use exomonad_node::systemd_slice::HOST_BOOT_REFUSAL_EXIT;

/// A fresh run was issued, but its runtime-input owner refused retention.
#[derive(Debug, thiserror::Error)]
#[error("runtime inputs refused before launch for run {run_id} at {run_root}: {source}", run_root = .run_root.display())]
pub struct PrelaunchRuntimeInputRefusal {
    run_id: String,
    run_root: PathBuf,
    workspace: PathBuf,
    session: String,
    #[source]
    source: runtime_inputs::RuntimeInputError,
}

/// Host admission policy survives until the process reporting boundary.
#[derive(Debug, thiserror::Error)]
pub enum HostCommandError {
    #[error("host intentionally drained; shutdown evidence: {}", receipt.display())]
    IntentionalDrain {
        receipt: PublishedHostShutdownReceipt,
        #[source]
        retained: Option<Box<dyn std::error::Error>>,
    },
    #[error("{0}")]
    BootRefusal(#[from] HostBootRefusal),
    #[error("{0}")]
    PrelaunchRuntimeInputRefusal(#[source] Box<PrelaunchRuntimeInputRefusal>),
    #[error("{0}")]
    StartupSettlement(#[source] Box<StartupSettlementFailure>),
    #[error("startup observation lost for Host pane {pane:?}; host outcome is unknown")]
    StartupObservationLost { pane: TmuxPaneId },
    #[error("startup observation failed: {0}")]
    StartupObservationFailed(#[source] Box<dyn std::error::Error>),
    #[error("Host pane {pane:?} exited before becoming interactive (exit status {exit_status:?})")]
    StartupHostExited {
        pane: TmuxPaneId,
        exit_status: Option<i32>,
    },
    #[error("root actor {root:?} terminated before becoming interactive: {}", terminal.summary)]
    StartupRootTerminated {
        root: ActorRef,
        terminal: exomonad_actor::ActorTerminal,
    },
    #[error("{0}")]
    Cleanup(#[from] RunCleanupFailure),
    #[error("{message}")]
    CheckOwnerExit { code: i32, message: String },
    #[error("{0}")]
    ReportPublication(#[source] Box<lifecycle_outcome::ReportPublicationFailure>),
    #[error("{0}")]
    Other(#[from] Box<dyn std::error::Error>),
}

impl HostCommandError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::IntentionalDrain { .. } => exomonad_node::systemd_slice::HOST_EXPECTED_DRAIN_EXIT,
            Self::BootRefusal(_) => HOST_BOOT_REFUSAL_EXIT,
            Self::CheckOwnerExit { code, .. } => *code,
            Self::StartupSettlement(failure) => failure.primary.exit_code(),
            Self::ReportPublication(failure) => failure
                .primary
                .as_ref()
                .map_or(1, |primary| primary.exit_code()),
            Self::Cleanup(_)
            | Self::PrelaunchRuntimeInputRefusal(_)
            | Self::StartupObservationLost { .. }
            | Self::StartupObservationFailed(_)
            | Self::StartupHostExited { .. }
            | Self::StartupRootTerminated { .. }
            | Self::Other(_) => 1,
        }
    }

    pub fn other(error: impl Into<Box<dyn std::error::Error>>) -> Self {
        Self::Other(error.into())
    }
}

/// A shutdown observation. A service failure can coexist with confirmed retirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunCleanupStage {
    ResourceObservation,
    HostStop,
    HostRelease,
    HostCleanup,
    CompilerRetirement,
    CompilerService,
    TmuxRemoval,
    RunSliceRetirement,
}

impl std::fmt::Display for RunCleanupStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ResourceObservation => "diagnostic resource observation publication",
            Self::HostStop => "host stop",
            Self::HostRelease => "physical host release",
            Self::HostCleanup => "host cleanup receipt",
            Self::CompilerRetirement => "compiler retirement",
            Self::CompilerService => "compiler service outcome",
            Self::TmuxRemoval => "tmux removal",
            Self::RunSliceRetirement => "run slice retirement",
        })
    }
}

#[derive(Debug)]
pub struct RunCleanupFailure {
    pub stage: RunCleanupStage,
    pub confirmed_stages: Vec<RunCleanupStage>,
    pub compiler_owner: PathBuf,
    pub source: Box<dyn std::error::Error>,
    pub additional_failures: Vec<RunCleanupStageFailure>,
    pub host_shutdown_receipt: Option<PathBuf>,
}

impl std::fmt::Display for RunCleanupFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.stage, self.source)?;
        for failure in &self.additional_failures {
            write!(
                formatter,
                "; additionally {}: {}",
                failure.stage, failure.message
            )?;
        }
        if let Some(receipt) = &self.host_shutdown_receipt {
            write!(formatter, "; host shutdown receipt: {}", receipt.display())?;
        }
        write!(
            formatter,
            "; compiler owner evidence: {}",
            self.compiler_owner.display()
        )
    }
}

impl std::error::Error for RunCleanupFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RunCleanupStageFailure {
    pub stage: RunCleanupStage,
    pub message: String,
}

#[derive(Default)]
struct RunCleanupLedger {
    confirmed: Vec<RunCleanupStage>,
    failures: Vec<(RunCleanupStage, Box<dyn std::error::Error>)>,
    host_shutdown_receipt: Option<PathBuf>,
}
impl RunCleanupLedger {
    fn record(
        &mut self,
        stage: RunCleanupStage,
        result: Result<(), Box<dyn std::error::Error>>,
    ) -> bool {
        match result {
            Ok(()) => {
                self.confirmed.push(stage);
                true
            }
            Err(error) => {
                self.failures.push((stage, error));
                false
            }
        }
    }
    /// Only an unresolved retirement keeps the controller and run slice
    /// live. A failed service still fails the operation after physical cleanup.
    fn record_compiler(
        &mut self,
        result: Result<tidepool_extract_cmd::CompilerServiceRetirement, Box<dyn std::error::Error>>,
    ) -> bool {
        use tidepool_extract_cmd::CompilerServiceRetirement;
        let retirement = match result {
            Ok(retirement) => retirement,
            Err(error) => return self.record(RunCleanupStage::CompilerRetirement, Err(error)),
        };
        self.record(RunCleanupStage::CompilerRetirement, Ok(()));
        let failure = match retirement {
            CompilerServiceRetirement::Successful => return true,
            CompilerServiceRetirement::ActionFailed => "compiler owner action failed",
            CompilerServiceRetirement::DaemonFailed => "compiler daemon failed",
        };
        self.record(
            RunCleanupStage::CompilerService,
            Err(runtime_error(format!(
                "{failure} before retirement, see owned-service.json"
            ))),
        );
        true
    }

    fn finish(self, compiler_owner: &Path) -> Result<Option<PathBuf>, RunCleanupFailure> {
        let mut failures = self.failures.into_iter();
        match failures.next() {
            None => Ok(self.host_shutdown_receipt),
            Some((stage, source)) => Err(RunCleanupFailure {
                stage,
                source,
                confirmed_stages: self.confirmed,
                compiler_owner: compiler_owner.into(),
                additional_failures: failures
                    .map(|(stage, error)| RunCleanupStageFailure {
                        stage,
                        message: error.to_string(),
                    })
                    .collect(),
                host_shutdown_receipt: self.host_shutdown_receipt,
            }),
        }
    }
}

/// Startup policy and settlement evidence remain independent until reporting.
#[derive(Debug)]
pub struct StartupSettlementFailure {
    pub primary: HostCommandError,
    pub cleanup: Result<(), RunCleanupFailure>,
    pub status_publication: Option<Box<dyn std::error::Error>>,
    pub compiler_owner: PathBuf,
}

impl std::fmt::Display for StartupSettlementFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.primary)?;
        match &self.cleanup {
            Ok(()) => write!(
                f,
                "; startup resources settled; compiler owner evidence: {}",
                self.compiler_owner.display()
            )?,
            Err(cleanup) => write!(
                f,
                "; additionally startup cleanup failed during {cleanup}; remaining processes and compiler owner evidence retained at {}",
                self.compiler_owner.display()
            )?,
        }
        if let Some(publication) = &self.status_publication {
            write!(
                f,
                "; additionally could not publish startup failure: {publication}"
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for StartupSettlementFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.primary)
    }
}

impl From<std::io::Error> for HostCommandError {
    fn from(error: std::io::Error) -> Self {
        Self::other(error)
    }
}

impl From<&str> for HostCommandError {
    fn from(error: &str) -> Self {
        Self::other(error)
    }
}

impl From<String> for HostCommandError {
    fn from(error: String) -> Self {
        Self::other(error)
    }
}

fn boot_refusal(error: impl Into<Box<dyn std::error::Error>>) -> HostBootRefusal {
    boot_stage_refusal("admission", error)
}
pub(crate) fn boot_stage_refusal(
    stage: &'static str,
    error: impl Into<Box<dyn std::error::Error>>,
) -> HostBootRefusal {
    HostBootRefusal {
        stage,
        source: error.into(),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExomonadBackend {
    Codex,
    #[default]
    Embedded,
}

impl std::fmt::Display for ExomonadBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Codex => "codex",
            Self::Embedded => "embedded",
        })
    }
}

/// Early CLI boundary for the private per-launch process supervisor.
///
/// This dispatch is called by the binary before it constructs Tokio, compiler,
/// provider, or actor-host state. The node helper owns exactly one manifest and
/// never falls back to pane/PID supervision.
pub fn process_supervisor(manifest: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    exomonad_node::run_process_supervisor(&manifest).map_err(Into::into)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(try_from = "ExomonadConfigInput")]
pub(crate) struct ExomonadConfig {
    pub(crate) launch: LaunchConfig,
    compiler: CompilerConfig,
    pub(crate) resources: exomonad_node::command_resources::CommandResourcePolicy,
    pub(crate) execution: execution_policy::ExecutionPolicy,
    pub(crate) defaults: ExomonadAgentDefaults,
    pub(crate) inference: Option<model_catalog::InferenceConfig>,
    #[serde(with = "inference_selection::models_config")]
    pub(crate) models: std::collections::BTreeMap<String, Model>,
    pub(crate) haskell: workspace::HaskellConfig,
    pub(crate) prompts: workspace::PromptConfig,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExomonadConfigInput {
    #[serde(default)]
    launch: LaunchConfig,
    #[serde(default)]
    compiler: CompilerConfig,
    #[serde(default)]
    resources: exomonad_node::command_resources::CommandResourcePolicy,
    #[serde(default)]
    execution: execution_policy::ExecutionPolicy,
    defaults: Option<ExomonadAgentDefaults>,
    inference: Option<model_catalog::InferenceConfig>,
    #[serde(default, with = "inference_selection::models_config")]
    models: std::collections::BTreeMap<String, Model>,
    #[serde(default)]
    haskell: workspace::HaskellConfig,
    #[serde(default)]
    prompts: workspace::PromptConfig,
}

impl TryFrom<ExomonadConfigInput> for ExomonadConfig {
    type Error = String;

    fn try_from(input: ExomonadConfigInput) -> Result<Self, Self::Error> {
        let defaults = match input.defaults {
            Some(defaults) => defaults,
            None => {
                let inference = input.inference.as_ref().ok_or(
                    "declare [defaults] model/reasoning or select an [inference] profile; provider credentials do not select a default model",
                )?;
                Self::catalog_defaults(&inference.resolve()?)
            }
        };
        Ok(Self {
            launch: input.launch,
            compiler: input.compiler,
            resources: input.resources,
            execution: input.execution,
            defaults,
            inference: input.inference,
            models: input.models,
            haskell: input.haskell,
            prompts: input.prompts,
        })
    }
}

impl ExomonadConfig {
    fn catalog_defaults(catalog: &model_catalog::ResolvedCatalog) -> ExomonadAgentDefaults {
        let primary = &catalog.models[&catalog.primary];
        ExomonadAgentDefaults {
            model: primary.model.clone(),
            reasoning: primary.reasoning,
        }
    }

    pub(crate) fn apply_inference(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(inference) = &self.inference {
            let catalog = inference.resolve().map_err(runtime_error)?;
            let primary = &catalog.models[&catalog.primary];
            self.defaults = Self::catalog_defaults(&catalog);
            let provider = &catalog.providers[&primary.provider];
            if let Some(embedded) = &mut self.launch.embedded {
                embedded.provider = provider.backend;
                embedded.credential_file = provider.credential_file.clone().unwrap_or_default();
                embedded.inference_limits = provider.inference_limits;
            }
        }
        Ok(())
    }
    pub(crate) fn resolved_catalog(
        &self,
    ) -> Result<Option<model_catalog::ResolvedCatalog>, String> {
        match &self.inference {
            Some(config) => config.resolve().map(Some),
            None => self
                .launch
                .embedded
                .as_ref()
                .map(|embedded| {
                    model_catalog::InferenceConfig::synthesize_legacy(
                        &self.defaults,
                        &self.models,
                        embedded,
                    )?
                    .resolve()
                })
                .transpose(),
        }
    }
}

/// Author the exact catalog used by scripted fixtures before source capture.
/// Provider attachment remains scripted; retain its owned credential reference.
#[cfg(test)]
pub(crate) fn author_scripted_model_catalog(project: &mut ExomonadConfig) {
    use std::collections::BTreeMap;

    use model_catalog::{InferenceConfig, ModelConfig, ProfileConfig, ProviderConfig};
    if project.inference.is_some() {
        return;
    }
    let backend = project.defaults.model.backend();
    let credential_file = project
        .launch
        .embedded
        .as_ref()
        .map(|embedded| embedded.credential_file.clone())
        .filter(|path| !path.as_os_str().is_empty());
    // Catalog-only fixtures do not attach a provider or read this reference.
    let credential_env = credential_file
        .is_none()
        .then(|| "TIDEPOOL_SCRIPTED_PROVIDER_CREDENTIAL".into());
    let reasoning = project.defaults.reasoning;
    let primary = project.defaults.model.clone();
    let mut models = BTreeMap::new();
    let mut add = |key: &str, model: &str| {
        models.insert(
            key.into(),
            ModelConfig {
                provider: "scripted".into(),
                model: model.into(),
                effort: reasoning.value().into(),
                allowed_efforts: match backend {
                    exomonad_actor::Backend::OpenAIPlan => {
                        vec!["low".into(), "medium".into(), "high".into()]
                    }
                    exomonad_actor::Backend::DeepSeek => {
                        vec!["low".into(), "high".into(), "max".into()]
                    }
                    exomonad_actor::Backend::GeminiInteractions => {
                        vec!["low".into(), "medium".into(), "high".into()]
                    }
                },
            },
        );
    };
    add("primary", primary.value());
    for (key, model) in &project.models {
        assert_eq!(
            model.backend(),
            backend,
            "fixture alias retains the provider family"
        );
        add(key, model.value());
    }
    if backend == exomonad_actor::Backend::OpenAIPlan {
        add("sol", "gpt-6-sol");
        add("luna", "gpt-6-luna");
        add("child-preparation-model", "child-preparation-model");
    }
    let allowed = models.keys().cloned().collect();
    project.inference = Some(InferenceConfig {
        profile: "scripted".into(),
        providers: BTreeMap::from([(
            "scripted".into(),
            ProviderConfig {
                backend,
                credential_file,
                credential_env,
                endpoint: None,
                inference_limits: Default::default(),
            },
        )]),
        models,
        profiles: BTreeMap::from([(
            "scripted".into(),
            ProfileConfig {
                default: "primary".into(),
                allowed,
            },
        )]),
    });
    project.apply_inference().unwrap();
}

/// Valid fixture configurations use the production schema and its defaults.
#[cfg(test)]
pub(crate) fn write_fixture_project_config(
    authored: &Path,
    model: &str,
    configure: impl FnOnce(&mut ExomonadConfig),
) {
    let mut config = ExomonadConfig {
        launch: LaunchConfig::default(),
        compiler: CompilerConfig::default(),
        resources: exomonad_node::command_resources::CommandResourcePolicy::default(),
        execution: execution_policy::ExecutionPolicy::default(),
        defaults: ExomonadAgentDefaults {
            model: Model::for_backend(Backend::OpenAIPlan, model),
            reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
                exomonad_actor::OpenAIReasoning::OpenAILow,
            ),
        },
        inference: None,
        models: std::collections::BTreeMap::new(),
        haskell: workspace::HaskellConfig::default(),
        prompts: workspace::PromptConfig::default(),
    };
    configure(&mut config);
    write_fixture_config(authored, &config);
}

/// A catalog-only fixture explicitly selects its scripted provider before capture.
#[cfg(test)]
pub(crate) fn write_scripted_fixture_project_config(
    authored: &Path,
    model: &str,
    configure: impl FnOnce(&mut ExomonadConfig),
) {
    write_fixture_project_config(authored, model, |project| {
        configure(project);
        author_scripted_model_catalog(project);
    });
}

#[cfg(test)]
pub(crate) fn edit_fixture_project_config(
    authored: &Path,
    configure: impl FnOnce(&mut ExomonadConfig),
) {
    let text = std::fs::read_to_string(authored.join("config.toml"))
        .expect("read existing project configuration");
    let mut config: ExomonadConfig = toml::from_str(&text).expect("parse project configuration");
    configure(&mut config);
    write_fixture_config(authored, &config);
}

#[cfg(test)]
fn write_fixture_config(authored: &Path, config: &ExomonadConfig) {
    let text = toml::to_string_pretty(&config).expect("serialize production project configuration");
    let _: ExomonadConfig = toml::from_str(&text).expect("read serialized project configuration");
    std::fs::create_dir_all(authored).expect("create authored workspace directory");
    std::fs::write(authored.join("config.toml"), text).expect("write project configuration");
}

/// Per-worker rotation is separate from the enclosing systemd memory bound.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct CompilerConfig {
    workers: std::num::NonZeroUsize,
    rss_ceiling_mb: std::num::NonZeroU64,
    lanes: Option<std::num::NonZeroU32>,
    foreground_jobs: Option<std::num::NonZeroU32>,
}

impl CompilerConfig {
    fn allowances(&self) -> tidepool_extract_cmd::CompilerJobAllowances {
        tidepool_extract_cmd::CompilerJobAllowances {
            lanes: self.lanes,
            foreground: self.foreground_jobs,
            preparation: None,
        }
    }
}

impl Default for CompilerConfig {
    fn default() -> Self {
        Self {
            workers: std::num::NonZeroUsize::new(1).unwrap(),
            rss_ceiling_mb: std::num::NonZeroU64::new(
                tidepool_extract_cmd::SESSION_WORKER_RSS_CEILING_MB,
            )
            .unwrap(),
            lanes: None,
            foreground_jobs: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct LaunchConfig {
    pub(crate) systemd_slice: exomonad_node::systemd_slice::SystemdSlice,
    pub(crate) run_resource_profile: exomonad_node::systemd_slice::RunResourceProfile,
    pub(crate) host_filesystem: exomonad_node::systemd_slice::HostFilesystemPolicy,
    pub(crate) source_exclude: Vec<String>,
    pub(crate) source: SourceImportPolicy,
    pub(crate) backend: ExomonadBackend,
    pub(crate) embedded: Option<EmbeddedLaunchConfig>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedLaunchConfig {
    pub(crate) listen: std::net::SocketAddr,
    #[serde(default)]
    pub(crate) public_origin_scheme: EmbeddedPublicOriginScheme,
    pub(crate) public_origin: Option<String>,
    #[serde(default = "default_embedded_asset_root")]
    pub(crate) asset_root: PathBuf,
    #[serde(default)]
    pub(crate) browser_auth: EmbeddedBrowserAuth,
    pub(crate) session_secret_file: Option<PathBuf>,
    #[serde(
        default = "legacy_openai_backend",
        with = "inference_selection::backend_config"
    )]
    pub(crate) provider: Backend,
    #[serde(default)]
    pub(crate) credential_file: PathBuf,
    #[serde(default)]
    pub(crate) inference_limits: inference_selection::InferenceLimitOverrides,
    #[serde(default = "default_embedded_compaction_input_tokens")]
    pub(crate) compaction_input_tokens: u64,
    #[serde(default = "default_embedded_concurrent_jobs")]
    pub(crate) concurrent_jobs: usize,
}

impl std::fmt::Debug for EmbeddedLaunchConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedLaunchConfig")
            .field("listen", &self.listen)
            .field("provider", &self.provider)
            .field("credential_reference", &"[redacted]")
            .field("inference_limits", &self.inference_limits)
            .field("compaction_input_tokens", &self.compaction_input_tokens)
            .field("concurrent_jobs", &self.concurrent_jobs)
            .finish_non_exhaustive()
    }
}

fn legacy_openai_backend() -> Backend {
    Backend::OpenAIPlan
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum EmbeddedBrowserAuth {
    #[default]
    Secret,
    Tailscale {
        allowed_user_ids: Vec<std::num::NonZeroU64>,
        #[serde(default = "default_tailscale_localapi_socket")]
        localapi_socket: PathBuf,
    },
}

fn default_tailscale_localapi_socket() -> PathBuf {
    PathBuf::from("/var/run/tailscale/tailscaled.sock")
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum EmbeddedBrowserConfigurationError {
    #[error("embedded Tailscale authentication requires an exact public_origin")]
    MissingPublicOrigin,
    #[error("{0}")]
    InvalidPublicOrigin(&'static str),
    #[error("embedded secret authentication requires session_secret_file")]
    MissingSessionSecret,
    #[error("embedded session_secret_file must be absolute")]
    RelativeSessionSecret,
    #[error("embedded Tailscale authentication does not use session_secret_file")]
    UnexpectedSessionSecret,
}

impl EmbeddedBrowserAuth {
    fn validate_configuration(
        &self,
        secret_file: Option<&Path>,
    ) -> Result<(), EmbeddedBrowserConfigurationError> {
        match (self, secret_file) {
            (Self::Secret, None) => Err(EmbeddedBrowserConfigurationError::MissingSessionSecret),
            (Self::Secret, Some(path)) if !path.is_absolute() => {
                Err(EmbeddedBrowserConfigurationError::RelativeSessionSecret)
            }
            (Self::Tailscale { .. }, Some(_)) => {
                Err(EmbeddedBrowserConfigurationError::UnexpectedSessionSecret)
            }
            _ => Ok(()),
        }
    }

    fn validate(&self, secret_file: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
        self.validate_configuration(secret_file)?;
        match self {
            Self::Secret => {
                let path = secret_file.expect("validated secret file reference");
                let secret = std::fs::read_to_string(path)?;
                harness::server::SessionSecret::new(
                    secret.trim_end_matches(['\r', '\n']).to_owned(),
                )
                .map_err(runtime_error)?;
            }
            Self::Tailscale {
                allowed_user_ids,
                localapi_socket,
            } => {
                exomonad_node::network::TailscalePeerVerifier::new(
                    localapi_socket.clone(),
                    allowed_user_ids.clone(),
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EmbeddedPublicOriginScheme {
    Http,
    #[default]
    Https,
}

impl EmbeddedPublicOriginScheme {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

fn default_embedded_asset_root() -> PathBuf {
    std::env::var_os("EXOMONAD_EMBEDDED_ASSET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn default_embedded_compaction_input_tokens() -> u64 {
    500_000
}

fn default_embedded_concurrent_jobs() -> usize {
    4
}

impl EmbeddedLaunchConfig {
    // These facts do not depend on run capture, asset materialization or the
    // availability of credentials/network interfaces. Reject them before issuing
    // the run and its compiler; the host still verifies the concrete inputs.
    fn validate_browser_configuration(&self) -> Result<(), EmbeddedBrowserConfigurationError> {
        if matches!(self.browser_auth, EmbeddedBrowserAuth::Tailscale { .. })
            && self.public_origin.is_none()
        {
            return Err(EmbeddedBrowserConfigurationError::MissingPublicOrigin);
        }
        if let Some(origin) = &self.public_origin {
            harness::server::ServerConfig::new(self.asset_root.clone())
                .with_public_origin(origin.clone())
                .map_err(EmbeddedBrowserConfigurationError::InvalidPublicOrigin)?;
        }
        self.browser_auth
            .validate_configuration(self.session_secret_file.as_deref())
    }

    pub(crate) fn validate(&self) -> Result<(), Box<dyn std::error::Error>> {
        if matches!(self.browser_auth, EmbeddedBrowserAuth::Tailscale { .. })
            && !exomonad_node::network::tailnet_address_is_local(self.listen.ip())?
        {
            return Err(runtime_error(
                "embedded Tailscale authentication requires a listener assigned to tailscale0",
            ));
        }
        self.validate_browser_configuration()?;
        if !self.listen.ip().is_loopback()
            && !exomonad_node::network::tailnet_address_is_local(self.listen.ip())?
        {
            return Err(runtime_error(
                "embedded browser listener must use loopback or an address assigned to tailscale0",
            ));
        }
        if self.compaction_input_tokens == 0 || self.concurrent_jobs == 0 {
            return Err(runtime_error(
                "embedded compaction input tokens and concurrent jobs must be positive",
            ));
        }
        if self.asset_root.as_os_str().is_empty() {
            return Err(runtime_error(
                "embedded browser asset_root is required unless EXOMONAD_EMBEDDED_ASSET_ROOT is set",
            ));
        }
        for path in std::iter::once(&self.asset_root)
            .chain((!self.credential_file.as_os_str().is_empty()).then_some(&self.credential_file))
        {
            if !path.is_absolute() {
                return Err(runtime_error(format!(
                    "embedded path must be absolute: {}",
                    path.display()
                )));
            }
        }
        if !self.asset_root.join("index.html").is_file() {
            return Err(runtime_error(format!(
                "embedded browser assets missing index.html: {}",
                self.asset_root.display()
            )));
        }
        if self.provider == Backend::OpenAIPlan && !self.credential_file.is_file() {
            return Err(runtime_error(format!(
                "embedded provider credential file is missing: {}",
                self.credential_file.display()
            )));
        }
        self.browser_auth
            .validate(self.session_secret_file.as_deref())?;
        Ok(())
    }
}

/// Disk admission for a private source import. Values are conservative
/// operational defaults, not measurements of a particular filesystem.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceImportPolicy {
    pub max_import_bytes: u64,
    pub min_free_bytes: u64,
}

impl Default for SourceImportPolicy {
    fn default() -> Self {
        Self {
            max_import_bytes: exomonad_node::copy_admission::DEFAULT_MAX_COPY_BYTES,
            min_free_bytes: exomonad_node::copy_admission::DEFAULT_MIN_FREE_BYTES,
        }
    }
}

impl LaunchConfig {
    pub(crate) fn validate(&self) -> std::io::Result<()> {
        if self.source.max_import_bytes == 0 || self.source.min_free_bytes == 0 {
            return Err(std::io::Error::other(
                "[launch.source] import limits must be positive",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for name in &self.source_exclude {
            if name.is_empty()
                || matches!(name.as_str(), "." | ".." | ".git" | ".exomonad")
                || name.contains(['/', '\0', '*', '?', '[', ']'])
                || !seen.insert(name)
            {
                return Err(std::io::Error::other(format!(
                    "invalid [launch].source_exclude directory name {name:?}"
                )));
            }
        }
        Ok(())
    }
}

fn validate_tracked_exclusions(workspace: &Path, excluded: &[String]) -> std::io::Result<()> {
    if excluded.is_empty() {
        return Ok(());
    }
    let git = exomonad_worktree::GitCli::new();
    for name in excluded {
        if source_directory_has_tracked(&git, workspace, name)? {
            return Err(std::io::Error::other(format!(
                "[launch].source_exclude {name:?} contains tracked source"
            )));
        }
    }
    Ok(())
}

pub(crate) fn source_directory_has_tracked(
    git: &exomonad_worktree::GitCli,
    workspace: &Path,
    name: &str,
) -> std::io::Result<bool> {
    let path = format!("{name}/");
    let staged = git
        .try_run(workspace, &["ls-files", "--cached", "-z", "--", &path])
        .map_err(std::io::Error::other)?;
    if !staged.stdout.is_empty() {
        return Ok(true);
    }
    if git
        .try_run(workspace, &["rev-parse", "--verify", "HEAD"])
        .is_err()
    {
        return Ok(false);
    }
    let committed = git
        .try_run(
            workspace,
            &["ls-tree", "-r", "-z", "--name-only", "HEAD", "--", &path],
        )
        .map_err(std::io::Error::other)?;
    Ok(!committed.stdout.is_empty())
}

/// Scaffold an Exomonad workspace package.
///
/// This is the one command that writes a `.exomonad/config.toml`. It takes an
/// empty directory, which it makes a repository and commits, or the root of an
/// existing one, which it stages and leaves for the project to commit.
/// Authored configuration is committed normally; only runtime artifacts are
/// excluded locally through Git metadata.
pub fn new(options: NewOptions) -> Result<(), Box<dyn std::error::Error>> {
    let workspace = match options.path {
        Some(path) => path,
        None => std::env::current_dir()?,
    };
    let report = scaffold::scaffold(&workspace, options.lock.as_ref())?;
    let workspace = std::fs::canonicalize(&workspace)?;
    println!("Exomonad workspace package at {}", workspace.display());
    for path in &report.written {
        println!("  {}", path.display());
    }
    match report.jev {
        scaffold::JevPin::Locked => {}
        scaffold::JevPin::Unlocked(error) => {
            print!("{}", scaffold::unlocked_message(&workspace, error.as_ref()))
        }
        scaffold::JevPin::ProjectFlake => print!("{}", scaffold::project_flake_hint(&workspace)),
    }
    if report.target == scaffold::Target::Repository {
        println!(
            "The package is staged, not committed. Child actors are launched from committed checkouts, so commit it before delegating."
        );
    }
    println!("Next: exomonad check --workspace {}", workspace.display());
    println!("Then: exomonad init");
    Ok(())
}

/// Why a project's Exomonad configuration could not be read.
#[derive(Debug)]
pub enum ConfigError {
    /// The path carries no Exomonad workspace. Every command but `exomonad new`
    /// stops here rather than inventing one.
    NoWorkspace {
        workspace: PathBuf,
        config: PathBuf,
        /// The launch `cwd`, set only when `workspace` was auto-detected (no
        /// `--workspace` given) by walking up from it — so a failure caused
        /// by the walk settling on an unrelated ancestor names both the
        /// directory the operator was actually in and the one Exomonad decided
        /// to use, instead of only the latter.
        searched_from: Option<PathBuf>,
    },
    /// A workspace whose configuration is unreadable, or describes a run that
    /// cannot start.
    Rejected(Box<dyn std::error::Error>),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWorkspace {
                workspace,
                config,
                searched_from,
            } => {
                write!(
                    formatter,
                    "no Exomonad workspace in {}: there is no {}. `exomonad new` creates one.",
                    workspace.display(),
                    config.display()
                )?;
                if let Some(cwd) = searched_from {
                    if cwd != workspace {
                        write!(
                            formatter,
                            " (searched upward from {} and settled on {}; pass --workspace to target a specific directory)",
                            cwd.display(),
                            workspace.display()
                        )?;
                    }
                }
                Ok(())
            }
            Self::Rejected(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoWorkspace { .. } => None,
            Self::Rejected(error) => Some(error.as_ref()),
        }
    }
}

/// Read a project's configuration. A pure read: a project without one is a
/// project `exomonad new` has not been run in, not a project to scaffold here.
fn read_project_config(workspace: &Path) -> Result<(ExomonadConfig, String), ConfigError> {
    let path = workspace.join(EXOMONAD_CONFIG);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ConfigError::NoWorkspace {
                workspace: workspace.to_path_buf(),
                config: path,
                // This call site only ever sees an already-resolved
                // workspace path (explicit `--workspace`, or one
                // `resolve_workspace` has already vetted); the cwd-detection
                // gap this field exists for is caught earlier, in
                // `resolve_workspace` itself.
                searched_from: None,
            });
        }
        Err(error) => {
            return Err(ConfigError::Rejected(runtime_error(format!(
                "cannot read Exomonad configuration {}: {error}",
                path.display()
            ))));
        }
    };
    parse_project_config(workspace, &path, text).map_err(ConfigError::Rejected)
}

fn parse_project_config(
    workspace: &Path,
    path: &Path,
    text: String,
) -> Result<(ExomonadConfig, String), Box<dyn std::error::Error>> {
    let mut config: ExomonadConfig = toml::from_str(&text).map_err(|error| {
        runtime_error(format!(
            "invalid Exomonad configuration {}: {error}",
            path.display()
        ))
    })?;
    config.apply_inference()?;
    config.launch.validate()?;
    validate_tracked_exclusions(workspace, &config.launch.source_exclude)?;
    config.resources.validate().map_err(|error| {
        runtime_error(format!(
            "invalid command resources in {}: {error}",
            path.display()
        ))
    })?;
    config.defaults = validate_agent_defaults(
        config.defaults,
        &format!("Exomonad configuration {}", path.display()),
    )?;
    if let Some(embedded) = &config.launch.embedded {
        if embedded.provider != config.defaults.model.backend() {
            return Err(runtime_error(
                "embedded provider and model select different run backends",
            ));
        }
    }
    Ok((config, text))
}

fn validate_agent_defaults(
    defaults: ExomonadAgentDefaults,
    source: &str,
) -> Result<ExomonadAgentDefaults, Box<dyn std::error::Error>> {
    defaults
        .validate()
        .map_err(|error| runtime_error(format!("{source}: {error}")))?;
    Ok(defaults)
}

fn resolve_agent_defaults(
    configured: ExomonadAgentDefaults,
    aliases: &std::collections::BTreeMap<String, Model>,
    model: Option<String>,
    reasoning: Option<String>,
) -> Result<ExomonadAgentDefaults, Box<dyn std::error::Error>> {
    let backend = configured.model.backend();
    let resolved = ExomonadAgentDefaults {
        model: model
            .map(|id| {
                aliases
                    .get(id.trim())
                    .cloned()
                    .unwrap_or_else(|| Model::for_backend(backend, id.trim()))
            })
            .unwrap_or(configured.model),
        reasoning: reasoning
            .map(|effort| Reasoning::for_backend(backend, &effort))
            .transpose()
            .map_err(runtime_error)?
            .unwrap_or(configured.reasoning),
    };
    validate_agent_defaults(resolved, "resolved Exomonad agent defaults")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStatus {
    pub version: u32,
    #[serde(default)]
    pub host_generation: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable_actors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Confirmed conversation transfers. Readiness and continuity of live
    /// Haskell bindings are separate observations.
    pub recovered_actors: Vec<RecoveredActorObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Latest host-owned observation, retained after host exit.
    pub actors: Option<Vec<harness::server::HostActorProjection>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<RunRootObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost_state: Vec<String>,
    #[serde(default)]
    pub resource_service: ResourceServiceObservation,
    #[serde(default)]
    pub run_storage: BoundedStorageObservation,
    pub run_id: String,
    pub workspace: PathBuf,
    pub session: String,
    pub agent: ExomonadAgentDefaults,
    pub phase: RunPhase,
}

/// Readiness is admitted for this exact selection; replacement resets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRootObservation {
    pub actor: ActorRef,
    pub terminal: Option<exomonad_actor::ActorTerminal>,
    pub readiness: RootReadiness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootReadiness {
    Awaiting,
    Interactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredActorObservation {
    pub predecessor: ActorRef,
    pub actor: ActorRef,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceServiceObservation {
    /// `None` means no observation was attempted for this status record.
    pub healthy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<exomonad_node::command_resources::CommandResourceObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedStorageObservation {
    pub bytes: u64,
    pub entries: u64,
    pub unreadable: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunPhase {
    Starting,
    Recovering {
        stage: RecoveryStage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restored_source: Option<String>,
    },
    AwaitingBinding {
        root_actor: ActorRef,
    },
    Ready {
        root_actor: ActorRef,
        root_thread: String,
    },
    EmbeddedReady {
        root_actor: ActorRef,
        browser_address: std::net::SocketAddr,
    },
    Failed {
        error: String,
    },
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStage {
    ReopeningSource,
    StoppingPredecessors,
    ReconcilingResources,
    RestoringActors,
}

/// Replace this CLI process with the compiler's finite workload owner. The
/// frontend owns the actual check child and its compiler retirement evidence.
pub fn check_with_owned_compiler(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let workspace = resolve_workspace(workspace)?;
    compiler_service::exec_check(&workspace, recipes, recipe.as_deref())
}

/// Check the authored next-swarm selection through its issued compiler service.
/// The temporary capture never starts actors or provider work.
pub async fn check(
    workspace: Option<PathBuf>,
    recipes: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    check_recipe(workspace, recipes, None).await
}

/// Child entry for the public finite check owner. Endpoint issuance is
/// required here before entering the ordinary compiler transaction consumer.
pub async fn check_worker(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    compiler_service::admit_check_endpoint()?;
    check_recipe(workspace, recipes, recipe).await
}

/// Check a workspace, optionally running one configured recipe by its exact
/// `MODULE.FUNCTION` entry.
pub async fn check_recipe(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    check_recipe_outcome(workspace, recipes, recipe)
        .await
        .map(|_| ())
}

async fn check_recipe_outcome(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
) -> Result<lifecycle_outcome::Success, Box<dyn std::error::Error>> {
    let workspace = resolve_workspace(workspace)?;
    let scratch = tempfile::tempdir()?;
    let selected = workspace::FrozenWorkspace::capture_for_check(&workspace, scratch.path())?;
    let run_recipes = recipes || recipe.is_some();
    let capabilities = if run_recipes {
        crate::actor_host::recipe_capabilities(&selected)?
    } else {
        crate::actor_host::admitted_capabilities(Some(&selected))?
    };
    let missing_effects = crate::actor_host::run_compiler_preparation(|settlement| {
        crate::actor_host::validate_workspace_program(&selected, scratch.path(), settlement)?;
        crate::actor_host::spec_effect_preflight(
            &selected,
            &capabilities,
            scratch.path(),
            settlement,
        )
    })?;
    println!("Workspace definitions compile: {}", selected.identity());
    println!(
        "Modules: {}",
        selected.import_modules().collect::<Vec<_>>().join(", ")
    );
    if !missing_effects.is_empty() {
        return Err(runtime_error(missing_effects.join("\n")));
    }
    println!(
        "Agent spec installability: every public child profile compiles the selected spec installation."
    );
    if run_recipes {
        crate::actor_host::recipe_checks::run(&workspace, &selected, recipe.as_deref()).await?;
        println!(
            "Recipe checks finished in isolated resident sessions; no native workers or providers launched."
        );
    } else {
        println!("No actors or providers launched; edits activate at the next swarm boundary.");
    }
    Ok(lifecycle_outcome::Success::Checked {
        workspace,
        source_identity: selected.identity().to_owned(),
        recipes,
        recipe,
        compiler_owner: None,
        compiler_retired: None,
    })
}

fn resolve_workspace(workspace: Option<PathBuf>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    // Auto-detection (no `--workspace`) walks up from the launch cwd looking
    // for an Exomonad workspace: `.exomonad/`, NOT `tidepool_toolchain::paths`'s own
    // `.tidepool/` project marker. Reusing that marker previously meant a
    // workspace nested under an unrelated ancestor that happens to carry a
    // `.tidepool/` (the user-global legacy `~/.tidepool`, in particular)
    // silently resolved to that ancestor instead of the intended cwd, with no
    // `.exomonad/` in sight — see `find_root_with_marker`'s doc comment.
    let (workspace, searched_from) = match workspace {
        Some(workspace) => (workspace, None),
        None => {
            let cwd = std::env::current_dir()?;
            let root = tidepool_toolchain::paths::find_root_with_marker(&cwd, ".exomonad")
                .unwrap_or_else(|| cwd.clone());
            (root, Some(cwd))
        }
    };
    let workspace = std::fs::canonicalize(workspace)?;
    // Auto-detection can still climb to an ancestor `.exomonad/` that carries no
    // `config.toml` (a directory that predates `exomonad new`, or a `.exomonad/`
    // left by something else entirely). Catch that here, with full context,
    // rather than letting a downstream `read_project_config` raise the same
    // error without knowing a walk-up ever happened.
    if let Some(cwd) = searched_from {
        let config = workspace.join(EXOMONAD_CONFIG);
        if !config.is_file() {
            return Err(Box::new(ConfigError::NoWorkspace {
                workspace,
                config,
                searched_from: Some(cwd),
            }));
        }
    }
    Ok(workspace)
}

async fn enter_workspace_budget(
    slice: &exomonad_node::systemd_slice::SystemdSlice,
) -> Result<(), Box<dyn std::error::Error>> {
    let limits = slice.inspect().await?;
    if slice.current_membership().is_err() {
        use std::os::unix::process::CommandExt;
        let executable = std::env::current_exe()?;
        let command = slice.scope(slice.verified_command(
            &executable,
            exomonad_node::ProcessInvocation {
                program: executable.display().to_string(),
                args: std::env::args().skip(1).collect(),
            },
        ));
        #[allow(
            clippy::disallowed_methods,
            reason = "exec() replaces this process image; there is no child to route through the launcher"
        )]
        return Err(std::process::Command::new(command.program)
            .args(command.args)
            .exec()
            .into());
    }
    tracing::info!(slice = slice.as_str(), ?limits, "selected swarm budget");
    Ok(())
}

struct PreparedInit {
    options: InitOptions,
    workspace: PathBuf,
    configuration: ExomonadConfig,
}

async fn prepare_init(mut options: InitOptions) -> Result<PreparedInit, HostCommandError> {
    let workspace = resolve_workspace(options.workspace.take())?;
    let configuration = read_project_config(&workspace)
        .map_err(HostCommandError::other)?
        .0;
    if configuration.launch.backend == ExomonadBackend::Codex {
        return Err(runtime_error(
            "the Codex backend is retired; historical runs cannot be resumed",
        )
        .into());
    }
    configuration
        .launch
        .embedded
        .as_ref()
        .ok_or_else(|| runtime_error("native host requires [launch.embedded]"))?
        .validate_browser_configuration()
        .map_err(HostCommandError::other)?;
    enter_workspace_budget(&configuration.launch.systemd_slice).await?;
    Ok(PreparedInit {
        options,
        workspace,
        configuration,
    })
}

pub async fn init(options: InitOptions) -> Result<(), HostCommandError> {
    init_outcome(prepare_init(options).await?).await.map(|_| ())
}

async fn init_outcome(
    prepared: PreparedInit,
) -> Result<lifecycle_outcome::Success, HostCommandError> {
    let PreparedInit {
        options,
        workspace,
        configuration,
    } = prepared;
    let (state_boundary, state_relative) = durable_state_scope()?;
    let slice = configuration.launch.systemd_slice;
    if options.preflight != PreflightMode::Skip {
        let observation = launch_preflight::LaunchObservation::observe(&workspace);
        let lines = launch_preflight::assess(&observation, options.preflight);
        for line in &lines {
            println!("{line}");
        }
        let failed: Vec<_> = lines
            .iter()
            .filter(|line| line.verdict == launch_preflight::Verdict::Fail)
            .map(|line| line.check)
            .collect();
        if !failed.is_empty() {
            return Err(
                (runtime_error(format!("launch preflight failed: {}", failed.join(", ")))).into(),
            );
        }
    }

    exomonad_worktree::GitCli::new()
        .ensure_exomonad_local_exclude(&workspace)
        .map_err(HostCommandError::other)?;
    let agent = resolve_agent_defaults(
        configuration.defaults,
        &configuration.models,
        options.model,
        options.reasoning,
    )?;
    let session_name = options
        .session
        .unwrap_or_else(|| default_session_name(&workspace));
    let tmux = TmuxSession::new(session_name.clone()).map_err(HostCommandError::other)?;

    if tmux.exists().await.map_err(HostCommandError::other)? && !options.recreate {
        return Err(runtime_error(format!(
            "tmux session {session_name:?} already exists; attach with `tmux attach -t {session_name}` or replace it with `exomonad init --recreate`"
        )).into());
    }
    let session_directory = tidepool_atomic_write::DirectoryAnchor::open_existing(&workspace)
        .map_err(HostCommandError::other)?
        .child(Path::new(".exomonad/sessions").join(&session_name))
        .map_err(HostCommandError::other)?;
    let session_root = session_directory.path();
    preflight(&workspace).await?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let log_path = exomonad_log_path(&workspace, &run_id);
    let compiler_log_path = exomonad_compiler_log_path(&workspace, &run_id);
    let run_directory = state_boundary
        .child(&state_relative)
        .map_err(HostCommandError::other)?
        .child(Path::new("exomonad/runs").join(&run_id))
        .map_err(HostCommandError::other)?;
    let run_root = run_directory.path().to_path_buf();
    let administration = crate::actor_host::HostRunLock::administrative(&run_root)
        .map_err(HostCommandError::other)?;
    ensure_private_run_root(&run_directory)?;
    let compiler_socket = run_root.join("compiler.sock");
    std::os::unix::net::SocketAddr::from_pathname(&compiler_socket).map_err(|error| {
        runtime_error(format!(
            "invalid compiler socket path {}: {error}; select a shorter XDG_STATE_HOME",
            compiler_socket.display()
        ))
    })?;
    let inputs = runtime_inputs::RunRuntimeInputs::retain(&run_root)
        .await
        .map_err(|source| {
            HostCommandError::PrelaunchRuntimeInputRefusal(Box::new(PrelaunchRuntimeInputRefusal {
                run_id: run_id.clone(),
                run_root: run_root.clone(),
                workspace: workspace.clone(),
                session: session_name.clone(),
                source,
            }))
        })?;
    let executable = inputs.programs.host.clone();
    let compiler_bin = inputs.programs.frontend.clone();
    let authority = inputs
        .compiler_authority()
        .map_err(HostCommandError::other)?;
    let compiler_deployment =
        tidepool_toolchain::toolchain::CompilerDeploymentConfiguration::Configured(authority);
    let selected_environment = inputs.environment();
    let coordinates = RunLaunchCoordinates {
        run_resources: configuration
            .launch
            .run_resource_profile
            .select(&slice, &run_id, &run_root)?,
        version: RUN_LAUNCH_VERSION,
        run_id: run_id.clone(),
        workspace: workspace.clone(),
        session: session_name.clone(),
        agent: agent.clone(),
    };
    admit_run_launch(&run_root, &coordinates).await?;
    if let Some(resources) = &coordinates.run_resources {
        let observation = resources
            .admit()
            .await
            .map_err(|error| boot_stage_refusal("run resource admission", error))?;
        retain_run_resource_observation(&run_root, Ok(observation.into()))?;
    }
    let workload_slice = coordinates
        .run_resources
        .as_ref()
        .map_or(&slice, |resources| resources.slice());
    if options.recreate {
        let previous_run = std::fs::read_to_string(session_root.join("run-id")).map_err(|error| {
            runtime_error(format!(
                "cannot safely replace supervised session {session_name:?} without its recorded run identity: {error}"
            ))
        })?;
        uuid::Uuid::parse_str(previous_run.trim()).map_err(HostCommandError::other)?;
        let previous_root = state_boundary
            .path()
            .join(&state_relative)
            .join("exomonad/runs")
            .join(previous_run.trim());
        let previous = RunLaunchCoordinates::read(&previous_root, previous_run.trim())?;
        if previous.workspace != workspace || previous.session != session_name {
            return Err(
                runtime_error("recorded previous run does not own this workspace session").into(),
            );
        }
        stop_admitted_run(&previous_root, &previous).await?;
    }
    crate::actor_host::ensure_actor_workspace_available(&workspace)
        .map_err(HostCommandError::other)?;
    tidepool_atomic_write::write_durable(&session_root.join("run-id"), run_id.as_bytes())
        .map_err(HostCommandError::other)?;
    let status_path = run_root.join("status.json");
    write_status(
        &status_path,
        &RunStatus::new(
            &run_id,
            &workspace,
            &session_name,
            agent.clone(),
            RunPhase::Starting,
        ),
    )?;
    println!(
        "launch: backend=embedded model={} effort={} extractor={}",
        agent.model,
        agent.reasoning,
        compiler_bin.display()
    );
    let compiler_program = compiler_bin
        .to_str()
        .ok_or_else(|| runtime_error("compiler executable path is not UTF-8"))?
        .to_owned();
    let compiler_service = compiler_service::CompilerService::issue(&run_root)?;
    let mut compiler_launch = prepare_compiler_window(
        &run_root,
        &coordinates,
        &compiler_service,
        compiler_program,
        &compiler_socket,
        &compiler_log_path,
        &configuration.compiler,
        &selected_environment,
    )
    .await?;
    let compiler_command = workload_slice.verified_command(
        &executable,
        exomonad_node::ProcessInvocation {
            program: compiler_launch.program,
            args: compiler_launch.args,
        },
    );
    let scoped_compiler = match &coordinates.run_resources {
        Some(resources) => resources.compiler_scope(compiler_command),
        None => slice.scope(compiler_command),
    };
    compiler_launch.program = scoped_compiler.program;
    compiler_launch.args = scoped_compiler.args;
    if let Err(error) = tmux.create(&compiler_launch).await {
        return Err(settle_startup_failure(
            &run_root,
            &coordinates,
            &compiler_service,
            HostCommandError::other(error),
        )
        .await);
    }
    if let Err(error) = compiler_service.wait_ready(&compiler_deployment).await {
        return Err(settle_startup_failure(
            &run_root,
            &coordinates,
            &compiler_service,
            HostCommandError::other(error),
        )
        .await);
    }
    if let Some(resources) = &coordinates.run_resources {
        let observation = match compiler_service.verify_run_resources(resources).await {
            Ok(observation) => observation,
            Err(error) => {
                return Err(settle_startup_failure(
                    &run_root,
                    &coordinates,
                    &compiler_service,
                    HostCommandError::other(error),
                )
                .await);
            }
        };
        retain_run_resource_observation(&run_root, Ok(observation))?;
    }
    let host_pane = match launch_host_window(
        &coordinates,
        &run_root,
        &executable,
        &compiler_socket,
        selected_environment,
        &slice,
        &configuration.launch.host_filesystem,
        &tmux,
    )
    .await
    {
        Ok(pane) => pane,
        Err(error) => {
            return Err(
                settle_startup_failure(&run_root, &coordinates, &compiler_service, error).await,
            );
        }
    };
    println!("log:    {}", log_path.display());
    println!(
        "compiler: {} (tmux window Compiler)",
        compiler_socket.display()
    );

    let interactive = match wait_until_interactive(
        &tmux,
        &host_pane,
        &status_path,
        &run_id,
        1,
        INTERACTIVE_START_TIMEOUT,
    )
    .await
    {
        Ok(interactive) => interactive,
        Err(failure) => {
            return Err(settle_startup_failure(
                &run_root,
                &coordinates,
                &compiler_service,
                failure,
            )
            .await);
        }
    };
    match &interactive.phase {
        RunPhase::AwaitingBinding { root_actor } => println!(
            "Exomonad launched in tmux session {session_name:?}: actor {root_actor:?} is waiting for its queue-ready session handshake"
        ),
        RunPhase::Ready {
            root_actor,
            root_thread,
        } => println!(
            "Exomonad ready in tmux session {session_name:?}: actor {root_actor:?}, thread {}",
            root_thread
        ),
        RunPhase::EmbeddedReady {
            root_actor,
            browser_address,
        } => println!(
            "Exomonad embedded service ready in tmux session {session_name:?}: actor {root_actor:?}, browser listener {browser_address}"
        ),
        RunPhase::Starting
        | RunPhase::Recovering { .. }
        | RunPhase::Failed { .. }
        | RunPhase::Exited => {
            unreachable!("wait_until_interactive returns only interactive phases")
        }
    }
    println!("status: {}", status_path.display());
    println!(
        "operator socket: {}",
        run_root.join("operator/operator.sock").display()
    );
    println!("agent:  model={} effort={}", agent.model, agent.reasoning);
    println!("config: {}", workspace.join(EXOMONAD_CONFIG).display());
    let outcome = lifecycle_outcome::Success::started(&run_root, interactive);
    drop(administration);
    if options.no_attach {
        println!("attach: tmux attach -t {session_name}");
        println!("stop:   exomonad stop --run-id {run_id}");
    } else {
        tmux.attach_or_switch()
            .await
            .map_err(HostCommandError::other)?;
    }
    Ok(outcome)
}

/// Complete initial source/product admission before publishing the launch coordinates.
async fn admit_run_launch(
    root: &Path,
    coordinates: &RunLaunchCoordinates,
) -> Result<(), Box<dyn std::error::Error>> {
    runtime_inputs::RunRuntimeInputs::reopen(root).await?;
    let admission = run_admission::RunSourceAdmission::fresh(
        tidepool_atomic_write::DirectoryAnchor::open_existing(root)?,
        coordinates.workspace.clone(),
        coordinates.run_id.clone(),
    )
    .await?;
    let frozen = admission.frozen().config()?;
    validate_run_resource_selection(
        &coordinates.run_resources,
        &frozen.launch.systemd_slice,
        &coordinates.run_id,
        frozen.launch.run_resource_profile,
        root,
    )?;
    coordinates.publish(root)
}

struct PreparedRestart {
    run_root: PathBuf,
    coordinates: RunLaunchCoordinates,
    configuration: ExomonadConfig,
}

async fn prepare_restart(run_id: &str) -> Result<PreparedRestart, HostCommandError> {
    uuid::Uuid::parse_str(run_id).map_err(HostCommandError::other)?;
    let (state_boundary, state_relative) = durable_state_scope()?;
    let run_root = state_boundary
        .path()
        .join(state_relative)
        .join("exomonad/runs")
        .join(run_id);
    let coordinates = RunLaunchCoordinates::read(&run_root, run_id).map_err(boot_refusal)?;
    let frozen = workspace::FrozenWorkspace::reopen(&run_root).map_err(boot_refusal)?;
    let configuration = frozen.config().map_err(boot_refusal)?;
    enter_workspace_budget(&configuration.launch.systemd_slice).await?;
    validate_run_resource_selection(
        &coordinates.run_resources,
        &configuration.launch.systemd_slice,
        run_id,
        configuration.launch.run_resource_profile,
        &run_root,
    )
    .map_err(boot_refusal)?;
    Ok(PreparedRestart {
        run_root,
        coordinates,
        configuration,
    })
}

/// Relaunch the same admitted run. Validation happens before stopping its host.
pub async fn restart(run_id: &str) -> Result<(), HostCommandError> {
    restart_outcome(prepare_restart(run_id).await?)
        .await
        .map(|_| ())
}

async fn restart_outcome(
    prepared: PreparedRestart,
) -> Result<lifecycle_outcome::Success, HostCommandError> {
    let PreparedRestart {
        run_root,
        coordinates,
        configuration,
    } = prepared;
    let run_id = coordinates.run_id.as_str();
    if let Some(resources) = &coordinates.run_resources {
        retain_run_resource_observation(&run_root, resources.observe().await.map(Into::into))?;
    }
    source::SourceLayer::new(&run_root)
        .reopen_active()
        .map_err(boot_refusal)?;
    let inputs = runtime_inputs::RunRuntimeInputs::reopen(&run_root)
        .await
        .map_err(boot_refusal)?;
    let executable = inputs.programs.host.clone();
    let compiler = inputs.programs.frontend.clone();
    let authority = inputs.compiler_authority().map_err(boot_refusal)?;
    let selected_environment = inputs.environment();
    let slice = &configuration.launch.systemd_slice;
    let _administration = crate::actor_host::HostRunLock::administrative(&run_root)
        .map_err(HostCommandError::other)?;
    crate::actor_host::HostIncarnationLease::last_issued(&run_root).map_err(boot_refusal)?;
    let compiler_socket = run_root.join("compiler.sock");
    let deployment =
        tidepool_toolchain::toolchain::CompilerDeploymentConfiguration::Configured(authority);
    let mut compiler_service =
        compiler_service::CompilerService::read(&run_root).map_err(boot_refusal)?;
    let compiler_ready = compiler_service
        .can_reuse(&deployment)
        .map_err(boot_refusal)?;
    if let Some(resources) = &coordinates.run_resources {
        if compiler_ready {
            compiler_service
                .verify_run_resources(resources)
                .await
                .map_err(boot_refusal)?;
        } else {
            let observation = resources.admit().await.map_err(boot_refusal)?;
            retain_run_resource_observation(&run_root, Ok(observation.into()))?;
        }
    }
    let workload_slice = coordinates
        .run_resources
        .as_ref()
        .map_or(slice, |resources| resources.slice());
    stop_host_unit(
        Path::new("systemctl"),
        &format!("exomonad-host-{run_id}.service"),
    )
    .await?;
    wait_for_host_release(&run_root).await?;
    let prior_generation = crate::actor_host::HostIncarnationLease::last_issued(&run_root)
        .map_err(boot_refusal)?
        .map_or(0, |epoch| epoch.0);
    let minimum_generation = prior_generation
        .checked_add(1)
        .ok_or_else(|| boot_refusal("host epoch exhausted"))?;
    let tmux = TmuxSession::new(coordinates.session.clone()).map_err(HostCommandError::other)?;
    if !compiler_ready {
        compiler_service =
            compiler_service::CompilerService::issue(&run_root).map_err(boot_refusal)?;
        let mut launch = prepare_compiler_window(
            &run_root,
            &coordinates,
            &compiler_service,
            compiler.display().to_string(),
            &compiler_socket,
            &exomonad_compiler_log_path(&coordinates.workspace, run_id),
            &configuration.compiler,
            &selected_environment,
        )
        .await?;
        let compiler_command = workload_slice.verified_command(
            &executable,
            exomonad_node::ProcessInvocation {
                program: launch.program,
                args: launch.args,
            },
        );
        let scoped = match &coordinates.run_resources {
            Some(resources) => resources.compiler_scope(compiler_command),
            None => slice.scope(compiler_command),
        };
        launch.program = scoped.program;
        launch.args = scoped.args;
        let launched = match tmux.exists().await {
            Ok(true) => tmux.spawn_window(&launch).await,
            Ok(false) => tmux.create(&launch).await,
            Err(error) => Err(error),
        };
        if let Err(error) = launched {
            return Err(settle_startup_failure(
                &run_root,
                &coordinates,
                &compiler_service,
                HostCommandError::other(error),
            )
            .await);
        }
        if let Err(error) = compiler_service.wait_ready(&deployment).await {
            return Err(settle_startup_failure(
                &run_root,
                &coordinates,
                &compiler_service,
                HostCommandError::other(error),
            )
            .await);
        }
    }
    if let Some(resources) = &coordinates.run_resources {
        let observation = match compiler_service.verify_run_resources(resources).await {
            Ok(observation) => observation,
            Err(error) => {
                return Err(settle_startup_failure(
                    &run_root,
                    &coordinates,
                    &compiler_service,
                    HostCommandError::other(error),
                )
                .await);
            }
        };
        retain_run_resource_observation(&run_root, Ok(observation))?;
    }
    let host_pane = match launch_host_window(
        &coordinates,
        &run_root,
        &executable,
        &compiler_socket,
        selected_environment,
        slice,
        &configuration.launch.host_filesystem,
        &tmux,
    )
    .await
    {
        Ok(pane) => pane,
        Err(error) => {
            return Err(
                settle_startup_failure(&run_root, &coordinates, &compiler_service, error).await,
            );
        }
    };
    let interactive = match wait_until_interactive(
        &tmux,
        &host_pane,
        &run_root.join("status.json"),
        run_id,
        minimum_generation,
        INTERACTIVE_START_TIMEOUT,
    )
    .await
    {
        Ok(interactive) => interactive,
        Err(error) => {
            return Err(
                settle_startup_failure(&run_root, &coordinates, &compiler_service, error).await,
            );
        }
    };
    Ok(lifecycle_outcome::Success::started(&run_root, interactive))
}

async fn launch_host_window(
    coordinates: &RunLaunchCoordinates,
    run_root: &Path,
    executable: &Path,
    compiler_socket: &Path,
    selected: std::collections::BTreeMap<String, String>,
    slice: &exomonad_node::systemd_slice::SystemdSlice,
    filesystem: &exomonad_node::systemd_slice::HostFilesystemPolicy,
    tmux: &TmuxSession,
) -> Result<TmuxPaneId, HostCommandError> {
    let frozen = workspace::FrozenWorkspace::reopen(run_root).map_err(boot_refusal)?;
    let catalog = frozen
        .config()
        .map_err(boot_refusal)?
        .resolved_catalog()
        .map_err(runtime_error)?;
    let (credentials, absent_credentials) =
        provider_credential_environment_from(catalog.as_ref(), |name| std::env::var(name).ok());
    let mut environment = host_environment(compiler_socket);
    environment.extend(selected);
    environment.extend(credentials);
    let mut unset_environment = deployment_environment_unsets(&environment);
    unset_environment.extend(absent_credentials);
    let workload_slice = coordinates
        .run_resources
        .as_ref()
        .map_or(slice, |resources| resources.slice());
    let failure_policy = coordinates.run_resources.as_ref().map_or(
        exomonad_node::systemd_slice::HostFailurePolicy::Automatic,
        |resources| resources.host_failure_policy(),
    );
    let command = workload_slice.supervised_service(
        &format!("exomonad-host-{}", coordinates.run_id),
        workload_slice.verified_command(
            executable,
            exomonad_node::ProcessInvocation {
                program: executable.display().to_string(),
                args: vec![
                    "host".into(),
                    "--run-id".into(),
                    coordinates.run_id.clone(),
                    "--run-root".into(),
                    run_root.display().to_string(),
                ],
            },
        ),
        &environment,
        &unset_environment,
        filesystem,
        failure_policy,
    );
    let command = coordinates.run_resources.as_ref().map_or_else(
        || command.clone(),
        |resources| resources.failure_coupled_host(command.clone()),
    );
    tracing::info!(present = ?environment.keys().collect::<Vec<_>>(), absent = ?unset_environment, "host startup environment names");
    let launch = TmuxLaunch {
        window_name: "Host".into(),
        cwd: coordinates.workspace.clone(),
        program: command.program,
        args: command.args,
        environment,
        unset_environment,
    };
    let pane = if tmux.exists().await.map_err(HostCommandError::other)? {
        tmux.spawn_window(&launch).await
    } else {
        tmux.create(&launch).await
    }
    .map_err(HostCommandError::other)?;
    retain_startup_pane(tmux, &pane).await?;
    Ok(pane)
}

async fn retain_startup_pane(
    tmux: &TmuxSession,
    pane: &TmuxPaneId,
) -> Result<(), HostCommandError> {
    if let Err(error) = tmux.retain_pane_on_exit(pane).await {
        // The process can exit before retention is registered. A missing pane
        // establishes lost observation, never a host exit status or boot refusal.
        if tmux
            .pane_status(pane)
            .await
            .map_err(|source| HostCommandError::StartupObservationFailed(source.into()))?
            .is_none()
        {
            return Err(HostCommandError::StartupObservationLost { pane: pane.clone() });
        }
        return Err(HostCommandError::StartupObservationFailed(error.into()));
    }
    Ok(())
}

pub fn init_run_host_tracing(
    root: &Path,
    run_id: &str,
) -> Result<(PathBuf, HostTraceGuard), HostCommandError> {
    let coordinates = RunLaunchCoordinates::read(root, run_id).map_err(boot_refusal)?;
    init_host_tracing(&coordinates.workspace, run_id).map_err(HostCommandError::other)
}

fn validate_run_resource_selection(
    selection: &Option<exomonad_node::systemd_slice::RunResourceSelection>,
    parent: &exomonad_node::systemd_slice::SystemdSlice,
    run_id: &str,
    profile: exomonad_node::systemd_slice::RunResourceProfile,
    run_root: &Path,
) -> std::io::Result<()> {
    match selection {
        Some(selection) => selection.validate(parent, run_id, profile, run_root),
        None if profile == exomonad_node::systemd_slice::RunResourceProfile::Ordinary => Ok(()),
        None => Err(std::io::Error::other(
            "diagnostic launch lacks its issued run resource selection",
        )),
    }
}

#[derive(Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum RunResourceSubject {
    Budget {
        observation: exomonad_node::systemd_slice::RunResourceObservation,
    },
    Host {
        process: exomonad_node::systemd_slice::RunProcessObservation,
    },
    Compiler {
        process: exomonad_node::systemd_slice::RunProcessObservation,
        owner: PathBuf,
        endpoint: String,
    },
}

impl From<exomonad_node::systemd_slice::RunResourceObservation> for RunResourceSubject {
    fn from(observation: exomonad_node::systemd_slice::RunResourceObservation) -> Self {
        Self::Budget { observation }
    }
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum RunResourceEvidence {
    Observed {
        subject: RunResourceSubject,
    },
    Unavailable {
        kind: RunResourceObservationFailure,
        message: String,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum RunResourceObservationFailure {
    Missing,
    Inaccessible,
    Other,
}

fn retain_run_resource_observation(
    root: &Path,
    observation: std::io::Result<RunResourceSubject>,
) -> Result<(), Box<dyn std::error::Error>> {
    // The CLI can publish this observation after host death. Observation failure
    // remains explicit and never certifies compiler or native retirement.
    let evidence = match observation {
        Ok(subject) => RunResourceEvidence::Observed { subject },
        Err(error) => RunResourceEvidence::Unavailable {
            kind: match error.kind() {
                std::io::ErrorKind::NotFound => RunResourceObservationFailure::Missing,
                std::io::ErrorKind::PermissionDenied => RunResourceObservationFailure::Inaccessible,
                _ => RunResourceObservationFailure::Other,
            },
            message: error.to_string(),
        },
    };
    let directory = tidepool_atomic_write::DirectoryAnchor::open_existing(root)?
        .child("run-resource-observations")?;
    let name = format!("{}.json", uuid::Uuid::new_v4());
    let path = directory.path().join(&name);
    if !tidepool_atomic_write::write_durable_new(&path, &serde_json::to_vec_pretty(&evidence)?)? {
        return Err(HostCommandError::other("resource observation identity already exists").into());
    }
    // A late failed observation cannot erase earlier peak/OOM evidence.
    tidepool_atomic_write::write_durable(
        &root.join("run-resource-observation.json"),
        &serde_json::to_vec_pretty(
            &serde_json::json!({"path":Path::new("run-resource-observations").join(name)}),
        )?,
    )?;
    Ok(())
}

pub async fn stop(run_id: &str) -> Result<(), HostCommandError> {
    stop_outcome(run_id).await.map(|_| ())
}

async fn stop_outcome(run_id: &str) -> Result<lifecycle_outcome::Success, HostCommandError> {
    uuid::Uuid::parse_str(run_id).map_err(HostCommandError::other)?;
    let root = durable_state_directory()?
        .path()
        .join("exomonad/runs")
        .join(run_id);
    let coordinates = RunLaunchCoordinates::read(&root, run_id).map_err(boot_refusal)?;
    stop_admitted_run_outcome(&root, &coordinates).await
}

async fn stop_admitted_run(
    root: &Path,
    coordinates: &RunLaunchCoordinates,
) -> Result<(), HostCommandError> {
    stop_admitted_run_outcome(root, coordinates)
        .await
        .map(|_| ())
}

async fn stop_admitted_run_outcome(
    root: &Path,
    coordinates: &RunLaunchCoordinates,
) -> Result<lifecycle_outcome::Success, HostCommandError> {
    let _administration = crate::actor_host::HostRunLock::administrative(root)?;
    let compiler = compiler_service::CompilerService::read(root)?;
    let observation = match &coordinates.run_resources {
        Some(resources) => Some(retain_run_resource_observation(
            root,
            resources.observe().await.map(Into::into),
        )),
        None => None,
    };
    let host_shutdown_receipt =
        stop_run_resources(root, coordinates, &compiler, observation).await?;
    Ok(lifecycle_outcome::Success::Stopped {
        run_id: coordinates.run_id.clone(),
        run_root: root.into(),
        cleanup: lifecycle_outcome::CleanupEvidence::complete(compiler.owner())
            .with_host_receipt(host_shutdown_receipt)
            .with_run_slice(
                coordinates
                    .run_resources
                    .as_ref()
                    .map(|resources| resources.slice().clone()),
            ),
    })
}

async fn stop_run_resources(
    root: &Path,
    coordinates: &RunLaunchCoordinates,
    compiler: &compiler_service::CompilerService,
    resource_observation: Option<Result<(), Box<dyn std::error::Error>>>,
) -> Result<Option<PathBuf>, RunCleanupFailure> {
    let mut observations = RunCleanupLedger::default();
    if let Some(observation) = resource_observation {
        observations.record(RunCleanupStage::ResourceObservation, observation);
    }
    let host_stopped = observations.record(
        RunCleanupStage::HostStop,
        stop_host_unit(
            Path::new("systemctl"),
            &format!("exomonad-host-{}.service", coordinates.run_id),
        )
        .await,
    );
    // Both confirmed process stop and released lifetime lease gate compiler
    // closure. A lease can be free before startup claims it or before exit.
    let host_released = observations.record(
        RunCleanupStage::HostRelease,
        wait_for_host_release(root).await,
    );
    if !host_stopped || !host_released {
        return observations.finish(compiler.owner());
    }
    // Failed actor cleanup is retained while independent resource owners settle.
    let host_cleanup = match crate::actor_host::HostIncarnationLease::last_issued(root) {
        Ok(Some(generation)) => host_shutdown::read(root, &coordinates.run_id, generation.0)
            .map_err(Box::<dyn std::error::Error>::from)
            .and_then(|(path, cleanup)| {
                observations.host_shutdown_receipt = Some(path);
                if cleanup.is_confirmed() {
                    Ok(())
                } else {
                    Err(runtime_error(format!(
                        "host shutdown retained cleanup: {cleanup:?}"
                    )))
                }
            }),
        Ok(None) => Ok(()), // No host epoch was ever admitted.
        Err(error) => Err(error.into()),
    };
    observations.record(RunCleanupStage::HostCleanup, host_cleanup);
    let compiler_retired = observations.record_compiler(compiler.stop().await);
    // The compiler's tmux controller and run slice both carry its process
    // lifetime. Neither is independent cleanup while retirement is unconfirmed.
    if compiler_retired {
        let tmux_result = async {
            let tmux = TmuxSession::new(coordinates.session.clone())?;
            if tmux.exists().await? {
                tmux.kill().await?;
            }
            Ok(())
        }
        .await;
        observations.record(RunCleanupStage::TmuxRemoval, tmux_result);
        if let Some(resources) = &coordinates.run_resources {
            observations.record(
                RunCleanupStage::RunSliceRetirement,
                resources.stop().await.map_err(Into::into),
            );
        }
    }
    observations.finish(compiler.owner())
}

async fn wait_for_host_release(run_root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        match crate::actor_host::HostIncarnationLease::verify_released(run_root) {
            Ok(()) => break,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && tokio::time::Instant::now() < deadline =>
            {
                tracing::debug!(%error, "waiting for exact host lease release");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn stop_host_unit(systemctl: &Path, unit: &str) -> Result<(), Box<dyn std::error::Error>> {
    #[allow(
        clippy::disallowed_methods,
        reason = "short systemd stop request, awaited directly"
    )]
    let stopped = tokio::process::Command::new(systemctl)
        .args(["--user", "stop", unit])
        .output()
        .await?;
    if stopped.status.success() {
        return Ok(());
    }

    // A collected failed service may already be absent while its compiler and
    // diagnostic panes remain. Only authoritative absence permits cleanup after
    // a failed stop; permission, bus and live-unit failures still retain them.
    #[allow(
        clippy::disallowed_methods,
        reason = "short systemd property query, awaited directly"
    )]
    let observed = tokio::process::Command::new(systemctl)
        .args(["--user", "show", unit, "--property=LoadState,ActiveState"])
        .output()
        .await?;
    let properties = String::from_utf8_lossy(&observed.stdout);
    if observed.status.success()
        && properties.lines().any(|line| line == "LoadState=not-found")
        && properties
            .lines()
            .any(|line| line == "ActiveState=inactive")
    {
        return Ok(());
    }
    Err(runtime_error(format!(
        "could not stop supervised host unit {unit}: {}; state query: {} {}",
        String::from_utf8_lossy(&stopped.stderr).trim(),
        properties.trim(),
        String::from_utf8_lossy(&observed.stderr).trim(),
    )))
}

/// Once compiler ownership is issued, fallible launch preparation settles
/// through the same ordered owner as failures after process creation.
async fn prepare_compiler_window(
    run_root: &Path,
    coordinates: &RunLaunchCoordinates,
    service: &compiler_service::CompilerService,
    program: String,
    socket: &Path,
    log_path: &Path,
    compiler: &CompilerConfig,
    selected_environment: &std::collections::BTreeMap<String, String>,
) -> Result<TmuxLaunch, HostCommandError> {
    match compiler_daemon_launch(
        &coordinates.workspace,
        socket,
        service.owner(),
        program,
        &coordinates.run_id,
        log_path,
        compiler,
        selected_environment,
    ) {
        Ok(launch) => Ok(launch),
        Err(error) => Err(settle_startup_failure(
            run_root,
            coordinates,
            service,
            HostCommandError::other(error),
        )
        .await),
    }
}

fn compiler_daemon_launch(
    workspace: &Path,
    socket: &Path,
    owner: &Path,
    program: String,
    run_id: &str,
    log_path: &Path,
    compiler: &CompilerConfig,
    selected_environment: &std::collections::BTreeMap<String, String>,
) -> Result<TmuxLaunch, Box<dyn std::error::Error>> {
    let mut environment = pane_environment();
    environment.extend(selected_environment.clone());
    let profile = tidepool_extract_cmd::CompilerTraceProfile::select(
        environment
            .get("TIDEPOOL_TEST_TRACE_PROFILE")
            .map(String::as_str),
        environment.get("TIDEPOOL_TIMING").map(String::as_str),
    )?;
    environment.extend(
        profile
            .environment()
            .map(|(key, value)| (key.into(), value.into())),
    );
    environment
        .entry("TIDEPOOL_LOG".into())
        .or_insert_with(|| profile.default_log_level().into());
    let fresh_owner_keys: std::collections::BTreeSet<_> =
        tidepool_extract_cmd::fresh_compiler_owner_environment_keys().collect();
    environment.retain(|name, _| !fresh_owner_keys.contains(name.as_str()));
    let mut unset_environment = deployment_environment_unsets(&environment);
    unset_environment.extend(fresh_owner_keys.into_iter().map(str::to_owned));
    Ok(TmuxLaunch {
        window_name: "Compiler".into(),
        cwd: workspace.into(),
        program,
        args: tidepool_extract_cmd::owned_daemon_serve_arguments(
            owner,
            socket,
            log_path,
            run_id,
            compiler.workers.get(),
            Some(compiler.rss_ceiling_mb.get()),
            compiler.allowances(),
        )
        .into_iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect(),
        environment,
        unset_environment,
    })
}

fn provider_credential_environment_from(
    catalog: Option<&model_catalog::ResolvedCatalog>,
    read: impl Fn(&str) -> Option<String>,
) -> (
    std::collections::BTreeMap<String, String>,
    std::collections::BTreeSet<String>,
) {
    let names: std::collections::BTreeSet<_> = catalog
        .into_iter()
        .flat_map(|catalog| catalog.providers.values())
        .filter_map(|provider| provider.credential_env.as_deref())
        .collect();
    let mut environment = std::collections::BTreeMap::new();
    let mut absent = std::collections::BTreeSet::new();
    for name in names {
        if let Some(value) = read(name) {
            environment.insert(name.to_owned(), value);
        } else {
            absent.insert(name.to_owned());
        }
    }
    (environment, absent)
}

fn host_environment(compiler_socket: &Path) -> std::collections::BTreeMap<String, String> {
    let mut environment = pane_environment();
    environment.insert(
        tidepool_extract_cmd::DAEMON_SOCKET_ENV.into(),
        compiler_socket.display().to_string(),
    );
    environment
}

/// Settle in the same order as intentional shutdown. Any failed observation
/// retains the remaining processes and the exact owner evidence for inspection.
async fn settle_startup_failure(
    run_root: &Path,
    coordinates: &RunLaunchCoordinates,
    compiler: &compiler_service::CompilerService,
    primary: HostCommandError,
) -> HostCommandError {
    let cleanup = stop_run_resources(run_root, coordinates, compiler, None)
        .await
        .map(|_| ());
    publish_startup_settlement_failure(
        &run_root.join("status.json"),
        &coordinates.run_id,
        primary,
        cleanup,
        compiler.owner().to_path_buf(),
    )
}

fn publish_startup_settlement_failure(
    status_path: &Path,
    run_id: &str,
    primary: HostCommandError,
    cleanup: Result<(), RunCleanupFailure>,
    compiler_owner: PathBuf,
) -> HostCommandError {
    let mut failure = StartupSettlementFailure {
        primary,
        cleanup,
        status_publication: None,
        compiler_owner,
    };
    failure.status_publication = write_startup_failure(status_path, run_id, &failure).err();
    HostCommandError::StartupSettlement(Box::new(failure))
}

fn write_startup_failure(
    status_path: &Path,
    run_id: &str,
    error: &dyn std::fmt::Display,
) -> Result<(), Box<dyn std::error::Error>> {
    let status = decode_run_status(&std::fs::read(status_path)?)?;
    write_coordination_failure(status_path, run_id, status.host_generation, None, error)
}

fn write_coordination_failure(
    status_path: &Path,
    run_id: &str,
    host_generation: u64,
    actors: Option<crate::actor_host::HostActorObservation>,
    error: &dyn std::fmt::Display,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut status = decode_run_status(&std::fs::read(status_path)?)?;
    if status.run_id != run_id || status.host_generation != host_generation {
        return Err(runtime_error(
            "coordination failure belongs to another run or host generation",
        ));
    }
    if let Some(actors) = actors {
        status.replace_actor_observations(host_generation, actors);
    }
    status.phase = RunPhase::Failed {
        error: error.to_string(),
    };
    persist_status(status_path, &status)
}

fn write_actor_recovery(
    status_path: &Path,
    run_id: &str,
    host_generation: u64,
    root: ActorRef,
    conversation_predecessor: Option<ActorRef>,
    unavailable: Vec<ActorRef>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let mut status = decode_run_status(&std::fs::read(status_path)?)?;
    if status.run_id != run_id || status.host_generation != host_generation {
        return Ok(false);
    }
    status.recovered_actors = conversation_predecessor
        .map(|predecessor| RecoveredActorObservation {
            predecessor,
            actor: root,
        })
        .into_iter()
        .collect();
    status.unavailable_actors = unavailable
        .into_iter()
        .map(|actor| format!("{}-{}", actor.id.0, actor.incarnation.0))
        .collect();
    status.unavailable_actors.sort();
    persist_status(status_path, &status)?;
    Ok(true)
}

fn write_actor_observations(
    status_path: &Path,
    run_id: &str,
    host_generation: u64,
    actors: crate::actor_host::HostActorObservation,
) -> Result<bool, Box<dyn std::error::Error>> {
    let mut status = decode_run_status(&std::fs::read(status_path)?)?;
    if status.run_id != run_id || !status.replace_actor_observations(host_generation, actors) {
        return Ok(false);
    }
    persist_status(status_path, &status)?;
    Ok(true)
}

async fn read_bounded_diagnostics(
    reader: impl tokio::io::AsyncRead + Unpin,
    limit: usize,
    operation: &'static str,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{operation} diagnostics exceeded {limit} bytes"),
        ));
    }
    Ok(bytes)
}

pub async fn host(options: HostOptions) -> Result<(), HostCommandError> {
    runtime_inputs::RunRuntimeInputs::reopen(&options.run_root)
        .await
        .map_err(boot_refusal)?
        .validate_host_environment()
        .map_err(boot_refusal)?;
    host_owned(
        options,
        #[cfg(test)]
        None,
        #[cfg(test)]
        None,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn host_with_test_hooks(
    options: HostOptions,
    hooks: crate::actor_host::HostTestHooks,
    resource_endpoint: PathBuf,
) -> Result<(), HostCommandError> {
    host_owned(options, Some(hooks), Some(resource_endpoint)).await
}

async fn host_owned(
    options: HostOptions,
    #[cfg(test)] hooks: Option<crate::actor_host::HostTestHooks>,
    #[cfg(test)] resource_endpoint: Option<PathBuf>,
) -> Result<(), HostCommandError> {
    // `init` establishes this root. An explicit host/recovery invocation must
    // supply an existing durable root; it cannot adopt a partially created tree.
    let run_directory = reopen_run_directory(&options.run_root).map_err(boot_refusal)?;
    let options = RunLaunchCoordinates::read(&options.run_root, &options.run_id)
        .map_err(boot_refusal)?
        .admit(options.run_root);
    let host_incarnation = crate::actor_host::HostIncarnationLease::claim(&run_directory)?;
    let generation = host_incarnation.incarnation().0;
    write_host_startup_status(&options, &host_incarnation)?;
    let log_path = exomonad_log_path(&options.workspace, &options.run_id);

    tracing::info!(
        run_id = %options.run_id,
        session = %options.session,
        workspace = %options.workspace.display(),
        model = %options.agent.model,
        effort = %options.agent.reasoning,
        detailed_log = %log_path.display(),
        host_generation = generation,
        "starting Exomonad actor host"
    );
    let result = run_host(
        &options,
        generation,
        host_incarnation,
        run_directory,
        #[cfg(test)]
        hooks,
        #[cfg(test)]
        resource_endpoint,
    )
    .await;
    let settled = settle_host_completion(result, &options, generation);
    if let Err(HostCommandError::IntentionalDrain { receipt, retained }) = &settled {
        if let Some(error) = retained {
            tracing::warn!(run_id = %options.run_id, receipt = %receipt.display(), %error, "Exomonad actor host intentionally drained after a failure");
        } else {
            tracing::info!(run_id = %options.run_id, receipt = %receipt.display(), "Exomonad actor host intentionally drained");
        }
    } else if let Err(error) = &settled {
        tracing::error!(run_id = %options.run_id, error = %error, "Exomonad actor host failed");
    } else {
        tracing::info!(run_id = %options.run_id, "Exomonad actor host stopped");
    }
    settled
}

fn settle_host_completion(
    result: Result<host_shutdown::HostCompletion, HostCommandError>,
    options: &AdmittedHost,
    generation: u64,
) -> Result<(), HostCommandError> {
    match result {
        Ok(host_shutdown::HostCompletion::Failed {
            stage,
            cleanup,
            cause,
        }) => {
            let phase = RunPhase::Failed {
                error: cause.to_string(),
            };
            if let Err(source) = write_host_terminal_status(options, generation, phase) {
                return Err(HostCommandError::other(host_shutdown::PublicationFailure {
                    stage: host_shutdown::PublicationStage::TerminalStatus,
                    source,
                    cleanup,
                    retained: Some(cause.into()),
                }));
            }
            if let Err(source) = host_shutdown::publish_receipt(
                &options.run_root,
                &options.run_id,
                generation,
                match stage {
                    host_shutdown::FailedHostStage::RootPreparation => {
                        host_shutdown::Termination::RootPreparationFailed
                    }
                    host_shutdown::FailedHostStage::HostRun => {
                        host_shutdown::Termination::HostRunFailed
                    }
                },
                cleanup.clone(),
            ) {
                return Err(HostCommandError::other(host_shutdown::PublicationFailure {
                    stage: host_shutdown::PublicationStage::Receipt,
                    source: source.into(),
                    cleanup,
                    retained: Some(cause.into()),
                }));
            }
            Err(cause)
        }
        Ok(host_shutdown::HostCompletion::Completed { cleanup }) => {
            match write_host_terminal_status(&options, generation, RunPhase::Exited) {
                Err(source) => Err(HostCommandError::other(host_shutdown::PublicationFailure {
                    stage: host_shutdown::PublicationStage::TerminalStatus,
                    source,
                    cleanup,
                    retained: None,
                })),
                Ok(()) => match host_shutdown::publish_natural(
                    &options.run_root,
                    &options.run_id,
                    generation,
                    cleanup.clone(),
                ) {
                    Ok(_) => Ok(()),
                    Err(source) => {
                        Err(HostCommandError::other(host_shutdown::PublicationFailure {
                            stage: host_shutdown::PublicationStage::Receipt,
                            source: source.into(),
                            cleanup,
                            retained: None,
                        }))
                    }
                },
            }
        }
        Ok(host_shutdown::HostCompletion::IntentionalDrain { cleanup, retained }) => {
            let failed = retained.is_some() || !cleanup.is_confirmed();
            let phase = if !failed {
                RunPhase::Exited
            } else {
                RunPhase::Failed {
                    error: retained
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "intentional host drain retained cleanup".into()),
                }
            };
            match write_host_terminal_status(&options, generation, phase) {
                Err(source) => Err(HostCommandError::other(host_shutdown::PublicationFailure {
                    stage: host_shutdown::PublicationStage::TerminalStatus,
                    source,
                    cleanup,
                    retained,
                })),
                Ok(()) => match host_shutdown::publish_intentional(
                    &options.run_root,
                    &options.run_id,
                    generation,
                    cleanup.clone(),
                    failed,
                ) {
                    Ok(receipt) => Err(HostCommandError::IntentionalDrain { receipt, retained }),
                    Err(source) => {
                        Err(HostCommandError::other(host_shutdown::PublicationFailure {
                            stage: host_shutdown::PublicationStage::Receipt,
                            source: source.into(),
                            cleanup,
                            retained,
                        }))
                    }
                },
            }
        }
        Err(error) => settle_host_result(Err(error), &options, generation),
    }
}

async fn run_host(
    options: &AdmittedHost,
    host_generation: u64,
    host_incarnation: crate::actor_host::HostIncarnationLease,
    run_directory: tidepool_atomic_write::DirectoryAnchor,
    #[cfg(test)] hooks: Option<crate::actor_host::HostTestHooks>,
    #[cfg(test)] resource_endpoint: Option<PathBuf>,
) -> Result<host_shutdown::HostCompletion, HostCommandError> {
    let admission = run_admission::RunSourceAdmission::reopen(
        run_directory,
        options.workspace.clone(),
        options.run_id.clone(),
    )
    .map_err(boot_refusal)?;
    let accepted_source = admission.active_source().to_owned();
    let lost_state = recovery_lost_state(host_generation);
    let configuration = admission.frozen().config().map_err(boot_refusal)?;
    if configuration.launch.backend != ExomonadBackend::Embedded {
        return Err(
            (boot_refusal("workspace backend differs from the admitted run backend")).into(),
        );
    }
    configuration
        .launch
        .embedded
        .as_ref()
        .ok_or_else(|| runtime_error("native host requires [launch.embedded]"))?
        .validate()
        .map_err(boot_refusal)?;
    let slice = configuration.launch.systemd_slice;
    validate_run_resource_selection(
        &options.run_resources,
        &slice,
        &options.run_id,
        configuration.launch.run_resource_profile,
        &options.run_root,
    )
    .map_err(boot_refusal)?;
    if let Some(resources) = &options.run_resources {
        let observation = resources
            .verify_process(std::process::id())
            .await
            .map_err(boot_refusal)?;
        retain_run_resource_observation(
            &options.run_root,
            Ok(RunResourceSubject::Host {
                process: observation,
            }),
        )?;
    }
    slice.current_membership()?;
    let parent_limits = slice.inspect().await?;
    let limits = match &options.run_resources {
        Some(resources) => resources.slice().inspect().await?,
        None => parent_limits,
    };
    tidepool_atomic_write::write_best_effort(
        &options.run_root.join("resource-budget.json"),
        &serde_json::to_vec_pretty(&limits).map_err(HostCommandError::other)?,
    )
    .map_err(HostCommandError::other)?;
    if host_generation > 1 {
        let mut status = RunStatus::new(
            &options.run_id,
            &options.workspace,
            &options.session,
            options.agent.clone(),
            RunPhase::Recovering {
                stage: RecoveryStage::ReconcilingResources,
                restored_source: Some(accepted_source.clone()),
            },
        )
        .at_generation(host_generation);
        status.lost_state = lost_state.clone();
        write_status(&options.status_path, &status)?;
    }
    let resource_identity = exomonad_node::command_resources::CommandRunIdentity::new(
        options.run_id.clone(),
        host_generation,
    )?;
    let command_resources = {
        #[cfg(test)]
        if let Some(endpoint) = resource_endpoint {
            exomonad_node::command_resources::CommandResourceClient::connect(
                endpoint,
                resource_identity,
                &configuration.resources,
            )
            .await?
        } else {
            resources::connect(configuration.resources, resource_identity, &slice).await?
        }
        #[cfg(not(test))]
        resources::connect(configuration.resources, resource_identity, &slice).await?
    };
    if host_generation > 1 {
        let notice = format!(
            "Host replacement attempt [{}:{}]. Reopened accepted source {} after the command resource owner confirmed predecessor cleanup. Prior process-local computations and bindings, if any, are unavailable. Unresolved tool calls are not replayed. See status.json for confirmed conversation transfers, unavailable actors and command observations for this generation.",
            options.run_id, host_generation, accepted_source
        );
        tidepool_atomic_write::write_durable(
            &options.run_root.join("host-recovery-notice.txt"),
            notice.as_bytes(),
        )
        .map_err(HostCommandError::other)?;
        let mut status = RunStatus::new(
            &options.run_id,
            &options.workspace,
            &options.session,
            options.agent.clone(),
            RunPhase::Recovering {
                stage: RecoveryStage::RestoringActors,
                restored_source: Some(accepted_source.clone()),
            },
        )
        .at_generation(host_generation);
        status.lost_state = lost_state;
        status.resource_service = observe_resource_service(&command_resources).await;
        write_status(&options.status_path, &status)?;
    }
    let (readiness_tx, readiness_rx) = mpsc::unbounded_channel();
    let actor_config = admission
        .into_host_config(
            options.agent.clone(),
            run_admission::HostRuntimeBindings {
                systemd_slice: Some(slice),
                command_resources: Some(std::sync::Arc::clone(&command_resources)),
                executable: std::env::current_exe()?,
                session: options.session.clone(),
                pane_environment: pane_environment(),
                jev: None,
                inference_auth: None,
            },
        )
        .map_err(boot_refusal)?;
    let run = async move {
        #[cfg(test)]
        if let Some(hooks) = hooks {
            return crate::actor_host::run_with_test_hooks(
                actor_config,
                readiness_tx,
                host_incarnation,
                hooks,
            )
            .await;
        }
        crate::actor_host::run(actor_config, readiness_tx, host_incarnation).await
    }
    .instrument(tracing::info_span!(
        "exomonad_host",
        run_id = %options.run_id
    ));

    observe_host_run(
        &options.status_path,
        &options.run_id,
        host_generation,
        readiness_rx,
        run,
        || observe_resource_service(&command_resources),
    )
    .await
}

async fn observe_host_run<T, F: std::future::Future<Output = ResourceServiceObservation>>(
    status_path: &Path,
    run_id: &str,
    host_generation: u64,
    mut readiness_rx: mpsc::UnboundedReceiver<crate::actor_host::ActorHostReadiness>,
    run: impl std::future::Future<Output = T>,
    observe_resources: impl Fn() -> F,
) -> T {
    use crate::actor_host::{ActorHostReadiness, HostActorObservation};
    let mut actor_observer: Option<tokio::sync::watch::Receiver<HostActorObservation>> = None;
    let publish = |observer: &mut tokio::sync::watch::Receiver<HostActorObservation>| {
        let actors = observer.borrow_and_update().clone();
        if let Err(error) = write_actor_observations(status_path, run_id, host_generation, actors) {
            tracing::error!(%error, "could not publish actor availability");
        }
    };
    tokio::pin!(run);
    let mut finished = None;
    loop {
        let event = tokio::select! {
            result = &mut run, if finished.is_none() => {
                // The host can publish a transfer and finish in one poll.
                // Drain accepted facts, but never promote a stopped listener.
                finished = Some(result);
                readiness_rx.close();
                continue;
            }
            changed = async {
                match actor_observer.as_mut() {
                    Some(observer) => observer.changed().await,
                    None => std::future::pending().await,
                }
            }, if finished.is_none() => {
                match (changed, &mut actor_observer) {
                    (Ok(()), Some(actors)) => publish(actors),
                    _ => actor_observer = None,
                }
                continue;
            }
            Some(event) = readiness_rx.recv() => event,
            else => {
                // A final watch update may race the end of the event stream.
                if let Some(actors) = &mut actor_observer {
                    publish(actors);
                }
                return finished.expect("the run is polled until completion");
            }
        };
        match event {
            ActorHostReadiness::ActorsObserved { mut actors } => {
                publish(&mut actors);
                actor_observer = Some(actors);
            }
            ActorHostReadiness::CoordinationFailed { root, error } => {
                tracing::error!(actor = ?root, %error, "root coordination failed; preserving native application");
                let latest_actors = actor_observer
                    .as_mut()
                    .map(|observer| observer.borrow_and_update().clone());
                if let Err(error) = write_coordination_failure(
                    status_path,
                    run_id,
                    host_generation,
                    latest_actors,
                    &error,
                ) {
                    tracing::error!(%error, "could not publish root failure");
                }
            }
            ActorHostReadiness::EmbeddedReady { root, address } => {
                if finished.is_some() {
                    continue;
                }
                // Select both the generation and the actor after the resource wait.
                let resources = observe_resources().await;
                let mut status = match read_retained_run_status(status_path) {
                    Ok(Some(status))
                        if status.run_id == run_id && status.host_generation == host_generation =>
                    {
                        status
                    }
                    Ok(_) => continue,
                    Err(error) => {
                        tracing::error!(%error, "could not read status for embedded readiness");
                        continue;
                    }
                };
                status.resource_service = resources;
                if let Some(actors) = actor_observer.as_mut() {
                    status.replace_actor_observations(
                        host_generation,
                        actors.borrow_and_update().clone(),
                    );
                }
                let admitted = status.admit_embedded_ready(root, address);
                if let Err(error) = write_status(status_path, &status) {
                    tracing::error!(%error, "could not publish embedded readiness");
                } else if admitted {
                    tracing::info!(run_id, actor = ?root, %address, "Exomonad embedded browser service is ready");
                }
            }
            ActorHostReadiness::RecoveryObserved {
                root,
                conversation_predecessor,
                unavailable,
            } => {
                if let Err(error) = write_actor_recovery(
                    status_path,
                    run_id,
                    host_generation,
                    root,
                    conversation_predecessor,
                    unavailable,
                ) {
                    tracing::error!(%error, "could not publish actor recovery");
                }
            }
        }
    }
}

fn recovery_lost_state(host_generation: u64) -> Vec<String> {
    if host_generation <= 1 {
        return Vec::new();
    }
    vec![
        "prior process-local Haskell computations, if any".into(),
        "prior resident requests and watches, if any".into(),
        "prior live Haskell bindings, if any".into(),
        "prior interrupted native work, if any".into(),
    ]
}

/// The configured XDG root or HOME must already exist and have a durable parent
/// link. Creation below that explicit user-owned boundary never touches its
/// infrastructure ancestors.
pub(crate) fn durable_state_directory() -> std::io::Result<tidepool_atomic_write::DirectoryAnchor> {
    let (directory, relative) = durable_state_scope()?;
    directory.child(relative).map_err(std::io::Error::from)
}

fn durable_state_scope() -> std::io::Result<(tidepool_atomic_write::DirectoryAnchor, PathBuf)> {
    let state = tidepool_toolchain::paths::state_dir()?;
    durable_state_scope_from(
        &state,
        std::env::var_os("HOME").map(PathBuf::from),
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
    )
}

fn durable_state_scope_from(
    state: &Path,
    home: Option<PathBuf>,
    xdg: Option<PathBuf>,
) -> std::io::Result<(tidepool_atomic_write::DirectoryAnchor, PathBuf)> {
    let (anchor, relative) = if let Some(root) = xdg {
        (root, PathBuf::from("tidepool"))
    } else {
        let home = home.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "durable state requires HOME or an established XDG_STATE_HOME",
            )
        })?;
        let relative = state
            .strip_prefix(&home)
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "state root is outside HOME",
                )
            })?
            .to_path_buf();
        (home, relative)
    };
    let directory = tidepool_atomic_write::DirectoryAnchor::open_existing(anchor)?;
    Ok((directory, relative))
}

fn ensure_private_run_root(
    directory: &tidepool_atomic_write::DirectoryAnchor,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    directory.create_dir_all("")?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
}

fn reopen_run_directory(root: &Path) -> std::io::Result<tidepool_atomic_write::DirectoryAnchor> {
    let directory = tidepool_atomic_write::DirectoryAnchor::open_existing(root)?;
    ensure_private_run_root(&directory)?;
    Ok(directory)
}

fn settle_host_result(
    result: Result<(), HostCommandError>,
    options: &AdmittedHost,
    host_generation: u64,
) -> Result<(), HostCommandError> {
    let phase = match &result {
        Ok(()) => RunPhase::Exited,
        Err(failure) => RunPhase::Failed {
            error: failure.to_string(),
        },
    };
    match (
        result,
        write_host_terminal_status(options, host_generation, phase),
    ) {
        (result, Ok(())) => result,
        (Ok(()), Err(status_error)) => Err(status_error.into()),
        (Err(run_error), Err(status_error)) => {
            tracing::error!(error = %status_error, "could not publish terminal Exomonad status");
            Err(run_error)
        }
    }
}

fn read_retained_run_status(path: &Path) -> Result<Option<RunStatus>, Box<dyn std::error::Error>> {
    match std::fs::read(path) {
        Ok(bytes) => decode_run_status(&bytes).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_host_startup_status(
    options: &AdmittedHost,
    lease: &crate::actor_host::HostIncarnationLease,
) -> Result<(), Box<dyn std::error::Error>> {
    if !lease.owns_run(&options.run_root)? {
        return Err(runtime_error(
            "startup status belongs to another host lease",
        ));
    }
    let generation = lease.incarnation().0;
    if let Some(previous) = read_retained_run_status(&options.status_path)? {
        if previous.run_id != options.run_id || previous.host_generation >= generation {
            return Err(runtime_error(
                "startup status belongs to another run or an already observed host generation",
            ));
        }
    }
    let mut status = RunStatus::new(
        &options.run_id,
        &options.workspace,
        &options.session,
        options.agent.clone(),
        if generation == 1 {
            RunPhase::Starting
        } else {
            RunPhase::Recovering {
                stage: RecoveryStage::ReopeningSource,
                restored_source: None,
            }
        },
    )
    .at_generation(generation);
    status.lost_state = recovery_lost_state(generation);
    write_status(&options.status_path, &status)
}

fn write_host_terminal_status(
    options: &AdmittedHost,
    host_generation: u64,
    phase: RunPhase,
) -> Result<(), Box<dyn std::error::Error>> {
    let previous = read_retained_run_status(&options.status_path)?;
    if previous.as_ref().is_some_and(|status| {
        status.run_id != options.run_id || status.host_generation > host_generation
    }) {
        return Err(runtime_error(
            "terminal status belongs to another run or a newer host generation",
        ));
    }
    let mut status = match previous {
        Some(status) if status.host_generation == host_generation => status,
        _ => RunStatus::new(
            &options.run_id,
            &options.workspace,
            &options.session,
            options.agent.clone(),
            phase.clone(),
        )
        .at_generation(host_generation),
    };
    status.phase = phase;
    write_status(&options.status_path, &status)
}

async fn preflight(workspace: &Path) -> Result<(), Box<dyn std::error::Error>> {
    #[allow(
        clippy::disallowed_methods,
        reason = "short synchronous probe: Bubblewrap capability check, timeout-bounded and immediately .wait()-ed"
    )]
    let mut boundary = tokio::process::Command::new(exomonad_node::BUBBLEWRAP_PROGRAM);
    boundary
        .args(["--bind", "/", "/", "--ro-bind"])
        .arg(workspace)
        .arg(workspace)
        .args(["--chdir"])
        .arg(workspace)
        // Resolve through the dev/runtime PATH. NixOS deliberately does not
        // provide the FHS `/bin/true` path.
        .args(["--", "true"])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut boundary = boundary.spawn().map_err(|source| {
        runtime_error(format!(
            "Bubblewrap is required for Exomonad actor worktrees: {source}. Launch through `just exomonad-console` or `just exomonad-init` to enter the supported environment."
        ))
    })?;
    let stderr = boundary.stderr.take().ok_or_else(|| {
        runtime_error("Bubblewrap capability probe did not expose its diagnostic stream")
    })?;
    let result = tokio::time::timeout(BOUNDARY_PROBE_TIMEOUT, async {
        tokio::try_join!(
            read_bounded_diagnostics(
                stderr,
                BOUNDARY_PROBE_ERROR_LIMIT,
                "Bubblewrap capability probe"
            ),
            boundary.wait()
        )
    })
    .await
    .map_err(|_| {
        runtime_error(format!(
            "Bubblewrap capability probe exceeded {BOUNDARY_PROBE_TIMEOUT:?}"
        ))
    })?;
    let (stderr, status) = result.map_err(|source| {
        runtime_error(format!(
            "Bubblewrap capability probe could not complete: {source}"
        ))
    })?;
    if !status.success() {
        return Err(runtime_error(format!(
            "Bubblewrap cannot establish the Exomonad process boundary: {}",
            String::from_utf8_lossy(&stderr).trim()
        )));
    }
    Ok(())
}

async fn read_matching_startup_status(
    status_path: &Path,
    run_id: &str,
    minimum_generation: u64,
) -> Result<Option<RunStatus>, HostCommandError> {
    let status = match tokio::fs::read(status_path).await {
        Ok(bytes) => {
            Some(decode_run_status(&bytes).map_err(HostCommandError::StartupObservationFailed)?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(HostCommandError::StartupObservationFailed(error.into())),
    };
    Ok(status
        .filter(|status| status.run_id == run_id && status.host_generation >= minimum_generation))
}

async fn observe_startup(
    status_path: &Path,
    run_id: &str,
    minimum_generation: u64,
    pane: &TmuxPaneId,
    pane_observation: impl std::future::Future<
        Output = Result<Option<exomonad_node::TmuxPaneStatus>, exomonad_node::TmuxNodeError>,
    >,
) -> Result<Option<RunStatus>, HostCommandError> {
    let initial = read_matching_startup_status(status_path, run_id, minimum_generation).await?;
    if let Some(failure) = initial.as_ref().and_then(RunStatus::startup_root_failure) {
        return Err(failure);
    }
    let fallback = match pane_observation.await {
        Ok(Some(observed)) if !observed.dead => None,
        Ok(Some(observed)) => Some(HostCommandError::StartupHostExited {
            pane: pane.clone(),
            exit_status: observed.exit_status,
        }),
        Ok(None) => Some(HostCommandError::StartupObservationLost { pane: pane.clone() }),
        Err(error) => Some(HostCommandError::StartupObservationFailed(error.into())),
    };
    if let Some(fallback) = fallback {
        // A terminal may have been published while pane observation was pending.
        // Failed refresh is not evidence against the original observation error.
        let terminal = read_matching_startup_status(status_path, run_id, minimum_generation)
            .await
            .ok()
            .flatten()
            .and_then(|status| status.startup_root_failure());
        return Err(terminal.unwrap_or(fallback));
    }
    // Readiness can also change during pane observation, including replacement
    // of the selected root. Never return cached predecessor readiness.
    let Some(status) =
        read_matching_startup_status(status_path, run_id, minimum_generation).await?
    else {
        return Ok(None);
    };
    if let Some(failure) = status.startup_root_failure() {
        return Err(failure);
    }
    match &status.phase {
        RunPhase::AwaitingBinding { .. }
        | RunPhase::Ready { .. }
        | RunPhase::EmbeddedReady { .. } => Ok(Some(status)),
        RunPhase::Failed { error } => Err(HostCommandError::other(runtime_error(format!(
            "Exomonad host failed: {error}"
        )))),
        RunPhase::Exited => Err(HostCommandError::other(runtime_error(
            "Exomonad host exited before becoming interactive",
        ))),
        RunPhase::Starting | RunPhase::Recovering { .. } => Ok(None),
    }
}

async fn wait_until_interactive(
    tmux: &TmuxSession,
    pane: &TmuxPaneId,
    status_path: &Path,
    run_id: &str,
    minimum_generation: u64,
    timeout: Duration,
) -> Result<RunStatus, HostCommandError> {
    tokio::time::timeout(timeout, async {
        loop {
            if let Some(status) = observe_startup(
                status_path,
                run_id,
                minimum_generation,
                pane,
                tmux.pane_status(pane),
            )
            .await?
            {
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| {
        HostCommandError::other(runtime_error(format!(
            "Exomonad did not become interactive within {timeout:?}"
        )))
    })?
}

pub(crate) fn decode_run_status(bytes: &[u8]) -> Result<RunStatus, Box<dyn std::error::Error>> {
    let status: RunStatus = serde_json::from_slice(bytes)?;
    if status.version != STATUS_VERSION {
        return Err(runtime_error(format!(
            "unsupported Exomonad run status version {} (expected {STATUS_VERSION})",
            status.version
        )));
    }
    Ok(status)
}

impl RunStatus {
    fn new(
        run_id: &str,
        workspace: &Path,
        session: &str,
        agent: ExomonadAgentDefaults,
        phase: RunPhase,
    ) -> Self {
        Self {
            version: STATUS_VERSION,
            host_generation: 0,
            unavailable_actors: Vec::new(),
            recovered_actors: Vec::new(),
            actors: None,
            root: None,
            lost_state: Vec::new(),
            resource_service: ResourceServiceObservation::default(),
            run_storage: BoundedStorageObservation::default(),
            run_id: run_id.into(),
            workspace: workspace.into(),
            session: session.into(),
            agent,
            phase,
        }
    }

    fn at_generation(mut self, generation: u64) -> Self {
        self.host_generation = generation;
        self
    }

    fn replace_actor_observations(
        &mut self,
        host_generation: u64,
        observation: crate::actor_host::HostActorObservation,
    ) -> bool {
        if self.host_generation != host_generation {
            return false;
        }
        let before_root = self.root.clone();
        let before_phase = self.phase.clone();
        let actors_changed = self.actors.as_ref() != Some(&observation.actors);
        let incoming = observation.root;
        let same_root = self
            .root
            .as_ref()
            .is_some_and(|root| root.actor == incoming.actor);
        if !same_root {
            let phase_root = match self.phase {
                RunPhase::Ready { root_actor, .. }
                | RunPhase::EmbeddedReady { root_actor, .. }
                | RunPhase::AwaitingBinding { root_actor } => Some(root_actor),
                _ => None,
            };
            let previous_ready = self.root.is_none()
                && matches!(self.phase,
                RunPhase::Ready { root_actor, .. } | RunPhase::EmbeddedReady { root_actor, .. }
                if root_actor == incoming.actor);
            if self
                .root
                .as_ref()
                .map(|root| root.actor)
                .or(phase_root)
                .is_some_and(|previous| previous != incoming.actor)
            {
                self.phase = RunPhase::Starting;
            }
            self.root = Some(RunRootObservation {
                actor: incoming.actor,
                terminal: incoming.terminal,
                readiness: if previous_ready {
                    RootReadiness::Interactive
                } else {
                    RootReadiness::Awaiting
                },
            });
        } else if let Some(root) = &mut self.root {
            if root.terminal.is_none() {
                root.terminal = incoming.terminal;
            }
        }
        if let Some(root) = &self.root {
            if let Some(terminal) = &root.terminal {
                if root.readiness == RootReadiness::Awaiting
                    || matches!(
                        terminal.kind,
                        exomonad_actor::ActorExitKind::Failed
                            | exomonad_actor::ActorExitKind::Interrupted
                    )
                {
                    self.phase = RunPhase::Failed {
                        error: terminal.summary.clone(),
                    };
                }
            }
        }
        self.actors = Some(observation.actors);
        actors_changed || before_root != self.root || before_phase != self.phase
    }

    fn admit_embedded_ready(&mut self, root: ActorRef, address: std::net::SocketAddr) -> bool {
        let Some(observed) = &mut self.root else {
            return false;
        };
        if observed.actor != root
            || observed.terminal.is_some()
            || matches!(self.phase, RunPhase::Failed { .. } | RunPhase::Exited)
        {
            return false;
        }
        observed.readiness = RootReadiness::Interactive;
        self.phase = RunPhase::EmbeddedReady {
            root_actor: root,
            browser_address: address,
        };
        true
    }

    fn startup_root_failure(&self) -> Option<HostCommandError> {
        let root = self.root.as_ref()?;
        if root.readiness != RootReadiness::Awaiting {
            return None;
        }
        Some(HostCommandError::StartupRootTerminated {
            root: root.actor,
            terminal: root.terminal.clone()?,
        })
    }
}

async fn observe_resource_service(
    resources: &std::sync::Arc<exomonad_node::command_resources::CommandResourceClient>,
) -> ResourceServiceObservation {
    match tokio::time::timeout(Duration::from_secs(2), resources.observation()).await {
        Ok(Ok(observation)) => ResourceServiceObservation {
            healthy: Some(true),
            resources: Some(observation),
            detail: None,
        },
        Ok(Err(error)) => ResourceServiceObservation {
            healthy: Some(false),
            resources: None,
            detail: Some(format!(
                "resource service unavailable; accepted commands remain retained: {error}"
            )),
        },
        Err(_) => ResourceServiceObservation {
            healthy: Some(false),
            resources: None,
            detail: Some(
                "resource service observation timed out; accepted commands remain retained".into(),
            ),
        },
    }
}

fn write_status(path: &Path, status: &RunStatus) -> Result<(), Box<dyn std::error::Error>> {
    let mut status = status.clone();
    if let Some(run_root) = path.parent() {
        status.run_storage = observe_storage(run_root, 8_192);
    }
    persist_status(path, &status)
}

fn persist_status(path: &Path, status: &RunStatus) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = serde_json::to_vec_pretty(status)?;
    tidepool_atomic_write::write_best_effort(path, &bytes)?;
    Ok(())
}

fn observe_storage(root: &Path, maximum_entries: usize) -> BoundedStorageObservation {
    let mut observation = BoundedStorageObservation::default();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        if observation.entries as usize >= maximum_entries {
            observation.truncated = true;
            break;
        }
        observation.entries += 1;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                observation.bytes = observation.bytes.saturating_add(metadata.len());
            }
            Ok(metadata) if metadata.is_dir() => match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry)
                                if observation.entries as usize + pending.len()
                                    < maximum_entries =>
                            {
                                pending.push(entry.path());
                            }
                            Ok(_) => {
                                observation.truncated = true;
                                break;
                            }
                            Err(_) => observation.unreadable += 1,
                        }
                    }
                }
                Err(_) => observation.unreadable += 1,
            },
            Ok(_) => {}
            Err(_) => observation.unreadable += 1,
        }
    }
    observation
}

fn exomonad_state_root(workspace: &Path) -> PathBuf {
    workspace.join(".exomonad")
}

pub fn exomonad_log_path(workspace: &Path, run_id: &str) -> PathBuf {
    exomonad_state_root(workspace)
        .join("logs")
        .join(format!("{run_id}.log"))
}

pub fn exomonad_compiler_log_path(workspace: &Path, run_id: &str) -> PathBuf {
    exomonad_state_root(workspace)
        .join("logs")
        .join(format!("{run_id}-compiler.log"))
}

/// The run-local structured trace: one JSON object per line, holding the span
/// tree (run, actor, tool call, cell, input unit) and the `exomonad::content`
/// target that carries cell source, receipts, inspection traffic and diagnostics.
pub fn exomonad_trace_path(workspace: &Path, run_id: &str) -> PathBuf {
    exomonad_state_root(workspace)
        .join("logs")
        .join(format!("{run_id}.jsonl"))
}

pub fn exomonad_trace_health_path(workspace: &Path, run_id: &str) -> PathBuf {
    exomonad_state_root(workspace)
        .join("logs")
        .join(format!("{run_id}-trace-health.json"))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum TraceHealthSnapshotKind {
    Startup,
    Interval,
    OwnerDropped,
}

#[derive(Serialize)]
struct TraceHealthSnapshot {
    schema: u32,
    snapshot: TraceHealthSnapshotKind,
    observed_at_unix_ms: u64,
    queue_dropped_records: u64,
    write_errors: u64,
    flush_errors: u64,
}

struct TraceHealthPublication {
    last_written: std::time::Instant,
    owner_dropped: bool,
}

struct TraceHealth {
    path: PathBuf,
    queue: std::sync::OnceLock<tracing_appender::non_blocking::ErrorCounter>,
    write_errors: std::sync::atomic::AtomicU64,
    flush_errors: std::sync::atomic::AtomicU64,
    publication: Mutex<TraceHealthPublication>,
    owner_drop_requested: std::sync::atomic::AtomicBool,
    warned: std::sync::atomic::AtomicBool,
}

impl TraceHealth {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            queue: std::sync::OnceLock::new(),
            write_errors: std::sync::atomic::AtomicU64::new(0),
            flush_errors: std::sync::atomic::AtomicU64::new(0),
            publication: Mutex::new(TraceHealthPublication {
                last_written: std::time::Instant::now(),
                owner_dropped: false,
            }),
            owner_drop_requested: std::sync::atomic::AtomicBool::new(false),
            warned: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn publish(&self, kind: TraceHealthSnapshotKind) -> std::io::Result<()> {
        use std::sync::atomic::Ordering;
        let mut publication = self.publication.lock().unwrap_or_else(|e| e.into_inner());
        if publication.owner_dropped
            || (matches!(kind, TraceHealthSnapshotKind::Interval)
                && publication.last_written.elapsed() < Duration::from_secs(1))
        {
            return Ok(());
        }
        publication.owner_dropped = matches!(kind, TraceHealthSnapshotKind::OwnerDropped);
        publication.last_written = std::time::Instant::now();
        let snapshot = TraceHealthSnapshot {
            schema: 1,
            snapshot: kind,
            observed_at_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)?
                .as_millis()
                .try_into()
                .map_err(std::io::Error::other)?,
            queue_dropped_records: self
                .queue
                .get()
                .map_or(0, |queue| queue.dropped_lines() as u64),
            write_errors: self.write_errors.load(Ordering::Acquire),
            flush_errors: self.flush_errors.load(Ordering::Acquire),
        };
        // This sidecar bypasses the lossy trace channel. Replacement keeps readers
        // from observing a half-written snapshot; it is diagnostic, not durable authority.
        let bytes = serde_json::to_vec(&snapshot)?;
        tidepool_atomic_write::write_best_effort(&self.path, &bytes)?;
        Ok(())
    }

    fn observe(&self, kind: TraceHealthSnapshotKind) {
        if let Err(error) = self.publish(kind) {
            if !self.warned.swap(true, std::sync::atomic::Ordering::AcqRel) {
                eprintln!(
                    "could not record trace coverage at {}: {error}",
                    self.path.display()
                );
            }
        }
    }

    fn observe_worker(&self) {
        self.observe(
            if self
                .owner_drop_requested
                .load(std::sync::atomic::Ordering::Acquire)
            {
                TraceHealthSnapshotKind::OwnerDropped
            } else {
                TraceHealthSnapshotKind::Interval
            },
        );
    }
}

struct ObservedTraceWriter<W> {
    writer: W,
    health: std::sync::Arc<TraceHealth>,
}

impl<W: std::io::Write> std::io::Write for ObservedTraceWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let result = self.writer.write(bytes);
        if result.is_err() {
            self.health
                .write_errors
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.health.observe_worker();
        }
        result
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let result = self.writer.flush();
        if result.is_err() {
            self.health
                .flush_errors
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        self.health.observe_worker();
        result
    }
}

/// Owns the appender and an independent coverage observation. An owner-drop
/// snapshot does not certify a complete flush: the appender has a bounded wait.
pub struct HostTraceGuard {
    worker: Option<tracing_appender::non_blocking::WorkerGuard>,
    health: std::sync::Arc<TraceHealth>,
}

impl Drop for HostTraceGuard {
    fn drop(&mut self) {
        // Only the appender worker publishes the final observation. Never wait
        // on its health mutex or filesystem after the bounded shutdown wait.
        self.health
            .owner_drop_requested
            .store(true, std::sync::atomic::Ordering::Release);
        drop(self.worker.take());
    }
}

/// The write-only actor journal for one run.
pub fn exomonad_journal_path(workspace: &Path, run_id: &str) -> PathBuf {
    exomonad_state_root(workspace)
        .join("logs")
        .join(format!("{run_id}-journal.jsonl"))
}

/// Target for the text a cell actually carried. It is written to the run-local
/// JSONL file and to nothing else: the human log and the tmux pane switch it
/// off explicitly, and no request-update payload is ever routed here.
pub const CONTENT_TARGET: &str = "exomonad::content";

fn host_pane_filter() -> tracing_subscriber::EnvFilter {
    tracing_subscriber::EnvFilter::new(
        "warn,exomonad_host=info,tidepool::exomonad=info,tidepool::actor_host=info,exomonad::content=off",
    )
}

/// Directives for the JSON trace. Spans and their fields at `info`, the
/// content target in full. `EXOMONAD_TRACE` replaces the whole set when a run
/// wants more (or less).
fn host_trace_filter() -> tracing_subscriber::EnvFilter {
    let configured = std::env::var("EXOMONAD_TRACE").ok();
    let directives = configured
        .as_deref()
        .filter(|value| !value.is_empty())
        // Cranelift logs the full text of every function it defines at
        // `info`, hundreds of kilobytes each; one cell wrote 390 MB of it.
        .unwrap_or("info,cranelift_jit=warn,cranelift_codegen=warn,exomonad::content=trace");
    tracing_subscriber::EnvFilter::new(directives)
}

fn host_tracing_subscriber<D, P, J>(
    detailed_writer: D,
    pane_writer: P,
    trace_writer: J,
    detailed_filter: tracing_subscriber::EnvFilter,
) -> impl tracing::Subscriber + Send + Sync
where
    D: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    P: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    J: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
{
    let detailed = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(detailed_writer)
        .with_filter(detailed_filter);
    let pane = tracing_subscriber::fmt::layer()
        .compact()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_writer(pane_writer)
        .with_filter(host_pane_filter());
    // Span close carries the duration and every field recorded during the
    // span, which is what makes one cell reconstructable from this file
    // alone.
    let trace = tracing_subscriber::fmt::layer()
        .json()
        .with_current_span(true)
        .with_span_list(true)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .with_ansi(false)
        .with_writer(trace_writer)
        .with_filter(host_trace_filter());
    tracing_subscriber::registry()
        .with(detailed)
        .with(pane)
        .with(trace)
}

/// The returned guard owns the trace appender's flush thread. Bind it for the
/// host process's whole life: dropping it closes the channel and every later
/// span is lost.
pub fn init_host_tracing(
    workspace: &Path,
    run_id: &str,
) -> Result<(PathBuf, HostTraceGuard), Box<dyn std::error::Error>> {
    let path = exomonad_log_path(workspace, run_id);
    let parent = path
        .parent()
        .ok_or_else(|| runtime_error("Exomonad log path has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    let trace_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(exomonad_trace_path(workspace, run_id))?;
    let health = std::sync::Arc::new(TraceHealth::new(exomonad_trace_health_path(
        workspace, run_id,
    )));
    let (trace_writer, worker) = tracing_appender::non_blocking(ObservedTraceWriter {
        writer: trace_file,
        health: health.clone(),
    });
    let _ = health.queue.set(trace_writer.error_counter());
    let guard = HostTraceGuard {
        worker: Some(worker),
        health,
    };
    guard.health.publish(TraceHealthSnapshotKind::Startup)?;
    // Added after the environment's own directives so that content stays out
    // of the human log even when `RUST_LOG` asks for it.
    let detailed_filter = tidepool_codegen::debug::tracing_env_filter("info").add_directive(
        format!("{CONTENT_TARGET}=off")
            .parse()
            .map_err(|error| runtime_error(format!("invalid content directive: {error}")))?,
    );
    host_tracing_subscriber(
        Mutex::new(file),
        std::io::stderr,
        trace_writer,
        detailed_filter,
    )
    .try_init()
    .map_err(|error| runtime_error(format!("could not initialize Exomonad tracing: {error}")))?;
    tidepool_codegen::debug::init_logging();
    Ok((path, guard))
}

fn default_session_name(workspace: &Path) -> String {
    let source = workspace
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("workspace");
    let mut slug = String::new();
    let mut separator = false;
    for character in source.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else if !separator && !slug.is_empty() {
            slug.push('-');
            separator = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("workspace");
    }
    format!("exomonad-{slug}")
}

/// Variables whose current values must override a possibly older tmux server
/// environment. Tmux supplies fresh `TMUX`/`TMUX_PANE` identities itself.
pub(crate) fn pane_environment() -> std::collections::BTreeMap<String, String> {
    pane_environment_from(|name| std::env::var(name).ok())
}

fn pane_environment_from(
    read: impl Fn(&str) -> Option<String>,
) -> std::collections::BTreeMap<String, String> {
    FORWARDED_ENV_NAMES
        .iter()
        .filter_map(|name| read(name).map(|value| ((*name).into(), value)))
        .collect()
}

const FORWARDED_ENV_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TMUX_TMPDIR",
    "XDG_RUNTIME_DIR",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_CONFIG_HOME",
    "TIDEPOOL_COMPILE_CACHE_DIR",
    "TIDEPOOL_BUILD_PRODUCTS_DIR",
    "EXOMONAD_INTERACTIVE_CODEX_BIN",
    "EXOMONAD_CODEX_CLOSURE",
    "EXOMONAD_NIX_OFFLINE",
    "CODEX_HOME",
    "CODEX_ROLLOUT_TRACE_ROOT",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "TYPESAFE_API_KEY",
    "TAVILY_API_KEY",
    "SSL_CERT_FILE",
    "NIX_SSL_CERT_FILE",
    "SSH_AUTH_SOCK",
    "RUST_LOG",
    "TIDEPOOL_OWNERSHIP_CENSUS_ROWS",
    "TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC",
    "EXOMONAD_TRACE",
    "TIDEPOOL_LOG",
    "TIDEPOOL_TIMING",
    "TIDEPOOL_TIMING_SUMMARY",
    "TIDEPOOL_TEST_TRACE_PROFILE",
    "TIDEPOOL_KEEP_TEST_LOGS",
    "TIDEPOOL_TEST_ARTIFACT_ROOT",
    "TIDEPOOL_TEST_DIAGNOSTIC_SCOPE",
    "TIDEPOOL_TEST_COMPILER_DIAGNOSTICS",
];
fn deployment_environment_unsets(
    environment: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeSet<String> {
    FORWARDED_ENV_NAMES
        .iter()
        .copied()
        .chain(runtime_inputs::environment_names())
        .chain(runtime_inputs::FORBIDDEN_OVERRIDES.iter().copied())
        .filter(|name| !environment.contains_key(*name))
        .map(str::to_owned)
        .collect()
}

fn runtime_error(message: impl Into<String>) -> Box<dyn std::error::Error> {
    Box::new(std::io::Error::other(message.into()))
}

#[cfg(test)]
pub(crate) use tests::{run_map_trace_action, run_map_trace_fixture, run_status_fixture};

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test: launches short-lived process fixtures (a disposable runner, git one-shots) directly"
    )]
    #[test]
    fn scripted_catalog_preserves_owned_embedded_credential_through_application() {
        let files = tempfile::tempdir().unwrap();
        let credential = files.path().join("chatgpt-auth.json");
        std::fs::write(&credential, "{}").unwrap();
        let authored = files.path().join(".exomonad");
        write_scripted_fixture_project_config(&authored, "test-model", |project| {
            let mut embedded: EmbeddedLaunchConfig =
                toml::from_str("listen='127.0.0.1:0'\ncompaction_input_tokens=2_048").unwrap();
            embedded.credential_file = credential.clone();
            project.launch.embedded = Some(embedded);
        });
        let mut config: ExomonadConfig =
            toml::from_str(&std::fs::read_to_string(authored.join("config.toml")).unwrap())
                .unwrap();
        config.apply_inference().unwrap();
        assert_eq!(
            config.launch.embedded.as_ref().unwrap().credential_file,
            credential
        );
        let catalog = config.resolved_catalog().unwrap().unwrap();
        let provider = &catalog.providers["scripted"];
        assert_eq!(provider.credential_file.as_ref(), Some(&credential));
        assert!(provider.credential_env.is_none());
        assert_eq!(provider.backend, Backend::OpenAIPlan);
        assert_eq!(catalog.primary, "primary");
        assert_eq!(catalog.models["primary"].model.value(), "test-model");
        assert_eq!(catalog.models["sol"].model.value(), "gpt-6-sol");
        assert_eq!(catalog.models["luna"].model.value(), "gpt-6-luna");
        assert_eq!(std::fs::read(&credential).unwrap(), b"{}");
    }

    #[test]
    fn scripted_catalog_without_embedded_provider_uses_explicit_unread_environment_reference() {
        let files = tempfile::tempdir().unwrap();
        write_scripted_fixture_project_config(files.path(), "test-model", |_| {});
        let config: ExomonadConfig =
            toml::from_str(&std::fs::read_to_string(files.path().join("config.toml")).unwrap())
                .unwrap();
        let catalog = config.resolved_catalog().unwrap().unwrap();
        let provider = &catalog.providers["scripted"];
        assert!(config.launch.embedded.is_none());
        assert!(provider.credential_file.is_none());
        assert_eq!(
            provider.credential_env.as_deref(),
            Some("TIDEPOOL_SCRIPTED_PROVIDER_CREDENTIAL")
        );
    }

    #[test]
    fn default_state_creation_uses_the_established_home_boundary() {
        let home = tempfile::tempdir().unwrap();
        let state = home.path().join(".local/state/tidepool");
        let (boundary, relative) =
            super::durable_state_scope_from(&state, Some(home.path().to_path_buf()), None).unwrap();
        assert_eq!(boundary.path(), home.path().canonicalize().unwrap());
        assert_eq!(relative, std::path::Path::new(".local/state/tidepool"));
        assert!(!state.exists(), "scope admission does not create storage");
        let directory = boundary.child(relative).unwrap();
        assert_eq!(directory.path(), state.canonicalize().unwrap());
        assert!(directory
            .child("exomonad/runs/new-run")
            .unwrap()
            .path()
            .is_dir());
    }

    #[test]
    fn configured_state_boundary_must_exist_before_creation() {
        let parent = tempfile::tempdir().unwrap();
        let missing = parent.path().join("missing-state-root");
        let error =
            super::durable_state_scope_from(&missing.join("tidepool"), None, Some(missing.clone()))
                .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(error.to_string().contains("missing-state-root"));
        assert!(!missing.exists());
    }

    #[test]
    fn configured_state_boundary_retries_from_the_same_established_root() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("tidepool");
        let (boundary, relative) =
            super::durable_state_scope_from(&state, None, Some(root.path().to_path_buf())).unwrap();
        std::fs::write(&state, "blocked by a file").unwrap();
        assert!(boundary.child(&relative).is_err());
        std::fs::remove_file(&state).unwrap();
        let directory = boundary.child(&relative).unwrap();
        assert_eq!(directory.path(), state.canonicalize().unwrap());
        assert_eq!(boundary.path(), root.path().canonicalize().unwrap());
    }

    #[test]
    fn custom_host_root_admission_refuses_missing_storage() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing-run");
        let error = super::reopen_run_directory(&missing).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(!missing.exists());
    }

    use super::*;

    #[test]
    fn launch_host_filesystem_configuration_is_optional_and_validated() {
        let omitted: LaunchConfig = toml::from_str("").unwrap();
        assert_eq!(omitted.host_filesystem, Default::default());
        let configured: LaunchConfig = toml::from_str(
            "[host_filesystem]\ninaccessible_paths = ['/srv/swarm/checkouts', '/srv/build']\n",
        )
        .unwrap();
        assert_eq!(
            configured.host_filesystem,
            exomonad_node::systemd_slice::HostFilesystemPolicy::try_new(vec![
                PathBuf::from("/srv/swarm/checkouts"),
                PathBuf::from("/srv/build")
            ])
            .unwrap()
        );
        for path in ["relative", "/a b", "/a%b", "/a\\b"] {
            let config = format!("[host_filesystem]\ninaccessible_paths = ['{path}']\n");
            assert!(toml::from_str::<LaunchConfig>(&config).is_err(), "{path:?}");
        }
    }

    #[test]
    fn embedded_compaction_uses_explicit_input_tokens_and_defaults_to_500000() {
        let fields =
            "provider='deepseek'\nlisten='127.0.0.1:0'\nsession_secret_file='/unused/secret'\n";
        let default: EmbeddedLaunchConfig = toml::from_str(fields).unwrap();
        assert_eq!(default.compaction_input_tokens, 500_000);
        let low: EmbeddedLaunchConfig =
            toml::from_str(&format!("{fields}compaction_input_tokens=17\n")).unwrap();
        assert_eq!(low.compaction_input_tokens, 17);
        let zero: EmbeddedLaunchConfig =
            toml::from_str(&format!("{fields}compaction_input_tokens=0\n")).unwrap();
        assert!(zero
            .validate()
            .unwrap_err()
            .to_string()
            .contains("compaction input tokens"));
        assert!(toml::from_str::<EmbeddedLaunchConfig>(&format!(
            "{fields}context_capacity_tokens=131072\n"
        ))
        .unwrap_err()
        .to_string()
        .contains("context_capacity_tokens"));
    }

    #[test]
    fn embedded_provider_defaults_public_and_refuses_legacy_config() {
        let fields = "listen = '127.0.0.1:0'\nasset_root = '/tmp/assets'\ncredential_file = '/tmp/exomonad-auth'\ncompaction_input_tokens = 2_048\n";
        let public: EmbeddedLaunchConfig =
            toml::from_str(&format!("provider = 'chatgpt_plan'\n{fields}")).unwrap();
        assert_eq!(public.provider, Backend::OpenAIPlan);
        assert_eq!(public.credential_file, PathBuf::from("/tmp/exomonad-auth"));
        let default: EmbeddedLaunchConfig = toml::from_str(fields).unwrap();
        assert_eq!(default.provider, Backend::OpenAIPlan);
        assert!(
            toml::from_str::<EmbeddedLaunchConfig>(&format!("provider = 'codex'\n{fields}"))
                .unwrap_err()
                .to_string()
                .contains("private Codex credential bridge has been retired")
        );
        let legacy = format!(
            "provider = 'chatgpt_plan'\n{}",
            fields.replace("credential_file", "codex_auth_file")
        );
        assert!(toml::from_str::<EmbeddedLaunchConfig>(&legacy)
            .unwrap_err()
            .to_string()
            .contains("codex_auth_file"));
    }

    #[test]
    fn embedded_asset_root_uses_packaged_default_when_omitted() {
        const ASSET_ROOT: &str = "EXOMONAD_EMBEDDED_ASSET_ROOT";
        let previous = std::env::var_os(ASSET_ROOT);
        let packaged = "/nix/store/web-assets/share/exomonad/web";
        std::env::set_var(ASSET_ROOT, packaged);
        let omitted: Result<EmbeddedLaunchConfig, _> = toml::from_str(
            "provider = 'chatgpt_plan'\nlisten = '127.0.0.1:0'\nsession_secret_file = '/tmp/secret'\ncredential_file = '/tmp/auth'\ncompaction_input_tokens = 2_048\n",
        );
        let explicit: Result<EmbeddedLaunchConfig, _> = toml::from_str(
            "provider = 'chatgpt_plan'\nlisten = '127.0.0.1:0'\nasset_root = '/tmp/override'\nsession_secret_file = '/tmp/secret'\ncredential_file = '/tmp/auth'\ncompaction_input_tokens = 2_048\n",
        );
        match previous {
            Some(value) => std::env::set_var(ASSET_ROOT, value),
            None => std::env::remove_var(ASSET_ROOT),
        }
        assert_eq!(omitted.unwrap().asset_root, PathBuf::from(packaged));
        assert_eq!(explicit.unwrap().asset_root, PathBuf::from("/tmp/override"));
    }

    #[test]
    fn embedded_browser_auth_requires_explicit_valid_authority() {
        let secret: EmbeddedBrowserAuth = toml::from_str("mode = 'secret'").unwrap();
        assert!(secret.validate(None).is_err());
        let tailnet: EmbeddedBrowserAuth =
            toml::from_str("mode = 'tailscale'\nallowed_user_ids = [123]\n").unwrap();
        assert!(tailnet.validate(None).is_ok());
        assert!(tailnet.validate(Some(Path::new("/unused/secret"))).is_err());
        for source in [
            "mode = 'tailscale'\nallowed_user_ids = []\n",
            "mode = 'tailscale'\nallowed_user_ids = [123, 123]\n",
            "mode = 'tailscale'\nallowed_user_ids = [123]\nlocalapi_socket = 'relative.sock'\n",
        ] {
            let auth: EmbeddedBrowserAuth = toml::from_str(source).unwrap();
            assert!(auth.validate(None).is_err());
        }
        for source in [
            "mode = 'tailscale'\nallowed_user_ids = [0]\n",
            "mode = 'tailscale'\nallowed_user_ids = [123]\nlogin_name = 'ignored-policy'\n",
            "mode = 'guess-from-host'\n",
        ] {
            assert!(toml::from_str::<EmbeddedBrowserAuth>(source).is_err());
        }
    }

    #[test]
    fn embedded_tailscale_auth_rejects_loopback_listener_before_files() {
        let config: EmbeddedLaunchConfig = toml::from_str(
            "provider = 'chatgpt_plan'\nlisten = '127.0.0.1:8080'\nasset_root = '/tmp/assets'\ncredential_file = '/tmp/auth'\ncompaction_input_tokens = 2_048\n[browser_auth]\nmode = 'tailscale'\nallowed_user_ids = [123]\n",
        ).unwrap();
        assert!(config.session_secret_file.is_none());
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("tailscale0"));
    }

    #[test]
    fn embedded_browser_configuration_validates_origin_and_secret_references_without_runtime_files()
    {
        let mut config: EmbeddedLaunchConfig = toml::from_str(
            "provider='deepseek'\nlisten='127.0.0.1:49379'\npublic_origin='http://localhost:49379/path'\nsession_secret_file='/not-materialized/session-secret'\nasset_root='/not-materialized/browser-assets'\n",
        ).unwrap();
        assert!(matches!(
            config.validate_browser_configuration(),
            Err(EmbeddedBrowserConfigurationError::InvalidPublicOrigin(_))
        ));
        config.public_origin = Some("http://localhost:49379".into());
        config.session_secret_file = Some("relative-secret".into());
        assert_eq!(
            config.validate_browser_configuration(),
            Err(EmbeddedBrowserConfigurationError::RelativeSessionSecret)
        );
        config.session_secret_file = Some("/not-materialized/session-secret".into());
        assert_eq!(config.validate_browser_configuration(), Ok(()));
    }

    #[test]
    fn embedded_origin_scheme_preserves_https_and_accepts_explicit_http() {
        let config = "provider = 'chatgpt_plan'\nlisten = '127.0.0.1:0'\nasset_root = '/tmp/assets'\nsession_secret_file = '/tmp/secret'\ncredential_file = '/tmp/auth'\ncompaction_input_tokens = 2_048\n";
        let existing: EmbeddedLaunchConfig = toml::from_str(config).unwrap();
        assert!(matches!(existing.browser_auth, EmbeddedBrowserAuth::Secret));
        assert_eq!(
            existing.session_secret_file,
            Some(PathBuf::from("/tmp/secret"))
        );
        assert_eq!(
            existing.public_origin_scheme,
            EmbeddedPublicOriginScheme::Https
        );
        let direct: EmbeddedLaunchConfig =
            toml::from_str(&format!("{config}public_origin_scheme = 'http'\n")).unwrap();
        assert_eq!(direct.public_origin_scheme.as_str(), "http");
        assert!(toml::from_str::<EmbeddedLaunchConfig>(&format!(
            "{config}public_origin_scheme = 'ftp'\n"
        ))
        .is_err());
    }

    #[test]
    fn embedded_listener_rejects_wildcard_and_unassigned_addresses() {
        for listen in ["0.0.0.0:8080", "[::]:8080", "192.0.2.1:8080"] {
            let config: EmbeddedLaunchConfig = toml::from_str(&format!(
                "provider = 'chatgpt_plan'\nlisten = '{listen}'\nasset_root = '/tmp/assets'\nsession_secret_file = '/tmp/secret'\ncredential_file = '/tmp/auth'\ncompaction_input_tokens = 2_048\n"
            ))
            .unwrap();
            assert!(config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("tailscale0"));
        }
    }

    fn test_agent_defaults() -> ExomonadAgentDefaults {
        ExomonadAgentDefaults {
            model: Model::for_backend(Backend::OpenAIPlan, "test-model"),
            reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
                exomonad_actor::OpenAIReasoning::OpenAIMedium,
            ),
        }
    }

    async fn git_stdout(workspace: &Path, arguments: &[&str]) -> String {
        let output = tokio::process::Command::new("git")
            .args(arguments)
            .current_dir(workspace)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "git {}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn fixture_constructor_authors_catalog_after_custom_defaults() {
        for (backend, model, reasoning) in [
            (
                Backend::OpenAIPlan,
                "fixture-openai-model",
                Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAIHigh),
            ),
            (
                Backend::GeminiInteractions,
                "gemini-4-argon",
                Reasoning::ArgonReasoning(exomonad_actor::ArgonEffort::EffortMedium),
            ),
            (
                Backend::DeepSeek,
                "fixture-deepseek-model",
                Reasoning::DeepSeekReasoning(exomonad_actor::DeepSeekReasoning::DeepSeekMax),
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let authored = root.path().join(".exomonad");
            let expected = Model::for_backend(backend, model);
            write_scripted_fixture_project_config(&authored, "constructor-default", |project| {
                project.defaults.model = expected.clone();
                project.defaults.reasoning = reasoning;
                project.models.insert("custom".into(), expected.clone());
            });
            let parsed: ExomonadConfig =
                toml::from_str(&std::fs::read_to_string(authored.join("config.toml")).unwrap())
                    .unwrap();
            assert_eq!(parsed.defaults.model, expected);
            assert_eq!(parsed.defaults.reasoning, reasoning);
            let catalog = parsed.resolved_catalog().unwrap().unwrap();
            let primary = &catalog.models[&catalog.primary];
            assert_eq!(primary.model, expected);
            assert_eq!(primary.reasoning, reasoning);
            assert!(primary.allowed_efforts.contains(&reasoning));
            assert_eq!(catalog.models["custom"].model, expected);
            assert_eq!(catalog.providers[&primary.provider].backend, backend);
        }
    }

    #[test]
    fn fixture_constructor_preserves_explicit_inference_profile() {
        let mut explicit: ExomonadConfig = toml::from_str(include_str!(
            "../../../exomonad/examples/persona/.exomonad/config.argon.toml"
        ))
        .unwrap();
        explicit.apply_inference().unwrap();
        let expected = explicit.inference.unwrap();
        let expected_json = serde_json::to_value(&expected).unwrap();
        let root = tempfile::tempdir().unwrap();
        let authored = root.path().join(".exomonad");
        write_scripted_fixture_project_config(&authored, "constructor-default", |project| {
            project.defaults = explicit.defaults;
            project.inference = Some(expected);
        });
        let parsed: ExomonadConfig =
            toml::from_str(&std::fs::read_to_string(authored.join("config.toml")).unwrap())
                .unwrap();
        assert_eq!(
            serde_json::to_value(parsed.inference.as_ref().unwrap()).unwrap(),
            expected_json
        );
        let catalog = parsed.resolved_catalog().unwrap().unwrap();
        let primary = &catalog.models[&catalog.primary];
        assert_eq!(primary.model, parsed.defaults.model);
        assert_eq!(primary.reasoning, parsed.defaults.reasoning);
    }

    #[test]
    fn config_effort_defaults_low_and_preserves_explicit_values() {
        let absent: ExomonadConfig = toml::from_str("[defaults]\nmodel = \"test\"\n").unwrap();
        assert_eq!(
            absent.defaults.reasoning,
            exomonad_actor::Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAILow)
        );
        for effort in [
            exomonad_actor::Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAILow),
            exomonad_actor::Reasoning::OpenAIReasoning(
                exomonad_actor::OpenAIReasoning::OpenAIMedium,
            ),
            exomonad_actor::Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAIHigh),
        ] {
            let config: ExomonadConfig = toml::from_str(&format!(
                "[defaults]\nmodel = \"test\"\neffort = \"{}\"\n",
                effort.value()
            ))
            .unwrap();
            assert_eq!(config.defaults.reasoning, effort);
        }
        assert!(toml::from_str::<ExomonadConfig>(
            "[defaults]\nmodel = \"test\"\neffort = \"invalid\"\n"
        )
        .is_err());
    }

    #[test]
    fn config_default_comes_from_the_selected_profile_or_explicit_legacy_model() {
        let mut authored: toml::Value = toml::from_str(include_str!(
            "../../../exomonad/examples/persona/.exomonad/config.argon.toml"
        ))
        .unwrap();
        for (key, expected) in [
            ("argon", Model::GeminiArgon),
            ("flash", Model::DeepSeekFlash),
            ("pro", Model::DeepSeekPro),
        ] {
            authored["inference"]["profiles"]["argon"]["default"] = key.into();
            let config: ExomonadConfig =
                toml::from_str(&toml::to_string(&authored).unwrap()).unwrap();
            assert_eq!(config.defaults.model, expected);
            assert_eq!(config.defaults.reasoning.backend(), expected.backend());
            let round_trip: ExomonadConfig =
                toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(round_trip.defaults, config.defaults);
        }
        for source in [
            "",
            "[launch.embedded]\nprovider = 'chatgpt_plan'\nlisten = '127.0.0.1:0'\ncompaction_input_tokens = 2_048\n",
        ] {
            let error = toml::from_str::<ExomonadConfig>(source).unwrap_err();
            assert!(error.to_string().contains("declare [defaults]"), "{error}");
        }
        let config: ExomonadConfig =
            toml::from_str("[defaults]\nmodel = 'gpt-6-astra'\neffort = 'medium'\n").unwrap();
        assert_eq!(config.defaults.model.backend(), Backend::OpenAIPlan);
        assert_eq!(config.defaults.model.value(), "gpt-6-astra");
        assert_eq!(config.defaults.reasoning.value(), "medium");
    }

    /// A lock step that produces what `nix flake lock` would, so scaffolding
    /// is exercised on a machine with neither `nix` nor a network.
    struct StubLock;

    impl FlakeLock for StubLock {
        fn lock(&self, workspace: &Path) -> Result<(), Box<dyn std::error::Error>> {
            std::fs::write(
                workspace.join("flake.lock"),
                "{\n  \"nodes\": { \"root\": {} },\n  \"root\": \"root\",\n  \"version\": 7\n}\n",
            )?;
            Ok(())
        }
    }

    /// A machine that cannot lock: no `nix`, or no network.
    struct UnavailableLock;

    impl FlakeLock for UnavailableLock {
        fn lock(&self, _workspace: &Path) -> Result<(), Box<dyn std::error::Error>> {
            Err("cannot start nix to lock the project's flake".into())
        }
    }

    fn scaffold_workspace(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        new(NewOptions {
            path: Some(path.to_path_buf()),
            lock: Box::new(StubLock),
        })
    }

    fn example_skills() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.exomonad/workspace/skills")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_workspace_installed_shared_modules_compile() {
        let workspace = tempfile::tempdir().unwrap();
        scaffold_workspace(workspace.path()).unwrap();
        let shared = workspace.path().join(".exomonad/workspace");
        assert_eq!(
            git_stdout(&shared, &["rev-parse", "HEAD"]).await.trim(),
            scaffold::DEFAULT_WORKSPACE_REV
        );
        assert_eq!(
            std::fs::read_to_string(shared.join("Project/Work.hs")).unwrap(),
            git_stdout(&shared, &["show", "HEAD:Project/Work.hs"]).await,
        );
        assert!(
            !workspace.path().join(".exomonad/Project/Work.hs").exists(),
            "the local source root must not shadow installed Project.Work"
        );
        // StubLock is for scaffold-only checks. Compilation uses the existing
        // declared pinned flake inputs; no installed shared source is replaced.
        let authored = PathBuf::from(
            std::env::var_os("TIDEPOOL_RECIPE_WORKSPACE").expect("declared recipe workspace"),
        );
        let package = authored.parent().unwrap();
        for name in ["flake.nix", "flake.lock"] {
            std::fs::copy(package.join(name), workspace.path().join(name)).unwrap();
        }
        let git = exomonad_worktree::GitCli::new();
        git.try_run(workspace.path(), &["add", "--", "flake.nix", "flake.lock"])
            .unwrap();
        git.try_run(
            workspace.path(),
            &[
                "-c",
                "user.name=Exomonad compile check",
                "-c",
                "user.email=compile-check@localhost",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "Select declared pinned compiler inputs",
            ],
        )
        .unwrap();
        assert_eq!(
            git_stdout(&shared, &["rev-parse", "HEAD"]).await.trim(),
            scaffold::DEFAULT_WORKSPACE_REV
        );
        let configured = read_project_config(workspace.path()).unwrap().0;
        assert!(configured
            .haskell
            .source_roots
            .iter()
            .any(|root| root == Path::new("workspace")));
        assert!(configured
            .haskell
            .modules
            .iter()
            .any(|module| module == "Project.Work"));
        check(Some(workspace.path().to_owned()), false)
            .await
            .expect(
                "the installed shared workspace source closure compiles through production check",
            );
    }

    #[tokio::test]
    async fn new_commits_a_whole_package_into_a_fresh_repository() {
        let parent = tempfile::tempdir().unwrap();
        let workspace = parent.path().join("project");

        scaffold_workspace(&workspace).unwrap();

        assert!(workspace.join(".exomonad/logs").is_dir());
        assert!(workspace.join(".exomonad/sessions").is_dir());
        let config = read_project_config(&workspace).unwrap().0;
        assert_eq!(config.defaults, ExomonadAgentDefaults::deepseek_default());
        assert_eq!(
            config.haskell.flake_sources.get("jev-dsl").unwrap(),
            &[PathBuf::from("core")]
        );
        assert_eq!(
            config.haskell.source_roots,
            [PathBuf::from("."), PathBuf::from("workspace")]
        );
        let installed = std::fs::read_to_string(workspace.join(".git/info/exclude")).unwrap();
        for exclusion in exomonad_worktree::git::EXOMONAD_LOCAL_EXCLUDES {
            assert!(installed.lines().any(|line| line == *exclusion));
        }
        assert!(!installed.lines().any(|line| line == "/.exomonad/"));
        assert_eq!(git_stdout(&workspace, &["status", "--short"]).await, "");
        assert_eq!(
            git_stdout(&workspace, &["show", "--format=%s", "--no-patch", "HEAD"])
                .await
                .trim(),
            "Initialize Exomonad workspace"
        );
        assert_eq!(
            git_stdout(&workspace, &["ls-tree", "--name-only", "HEAD"]).await,
            ".agents\n.exomonad\n.gitmodules\nflake.lock\nflake.nix\n"
        );
        let gitmodules = std::fs::read_to_string(workspace.join(".gitmodules")).unwrap();
        assert!(
            gitmodules.contains("path = .exomonad/workspace"),
            "unexpected default-workspace submodule config: {gitmodules}"
        );
        let pinned = exomonad_worktree::GitCli::new()
            .try_run(
                &workspace.join(".exomonad/workspace"),
                &["rev-parse", "HEAD"],
            )
            .unwrap();
        assert_eq!(pinned.trimmed(), scaffold::DEFAULT_WORKSPACE_REV);
        let project_work = workspace.join(".agents/skills/exomonad-project-work/SKILL.md");
        assert!(
            project_work.is_file(),
            "advertised project-work skill must be readable through its installed client link"
        );
        assert_eq!(
            std::fs::read(project_work).unwrap(),
            std::fs::read(
                workspace.join(".exomonad/workspace/skills/exomonad-project-work/SKILL.md")
            )
            .unwrap(),
        );
        assert_eq!(
            git_stdout(&workspace, &["ls-tree", "HEAD", ".exomonad/workspace"]).await,
            format!(
                "160000 commit {}\t.exomonad/workspace\n",
                scaffold::DEFAULT_WORKSPACE_REV,
            ),
        );
    }

    /// The project layer is copied from the default workspace source, while
    /// generic Haskell remains in the pinned submodule.
    #[test]
    fn the_scaffolded_haskell_is_the_repositorys_own() {
        let workspace = tempfile::tempdir().unwrap();
        scaffold_workspace(workspace.path()).unwrap();
        let (relative, expected) = (
            ".exomonad/AgentSpec.hs",
            tidepool_testing::fixture_source("exomonad/examples/workspace/.exomonad/AgentSpec.hs"),
        );
        assert_eq!(
            std::fs::read_to_string(workspace.path().join(relative)).unwrap(),
            expected,
            "{relative}"
        );
        let spec =
            std::fs::read_to_string(workspace.path().join(".exomonad/AgentSpec.hs")).unwrap();
        assert!(spec.contains("specTools = Tools.tools"), "{spec}");
        let tools = std::fs::read_to_string(
            workspace
                .path()
                .join(".exomonad/workspace/Project/Tools.hs"),
        )
        .unwrap();
        assert!(
            tools.contains("shell :: Command.ShellTools mode"),
            "{tools}"
        );
        assert_eq!(
            std::fs::read_to_string(
                workspace
                    .path()
                    .join(".exomonad/workspace/Jev/Operators.hs")
            )
            .unwrap(),
            tidepool_testing::fixture_source(".exomonad/workspace/Jev/Operators.hs")
        );
        let config =
            std::fs::read_to_string(workspace.path().join(".exomonad/config.toml")).unwrap();
        for expected in [
            "executor = { backend = \"deepseek\", model = \"deepseek-flash\" }",
            "planner = { backend = \"deepseek\", model = \"deepseek-v4-pro\" }",
            "task = \"prompts/task.md\"",
            "review = \"prompts/review.md\"",
        ] {
            assert!(config.contains(expected), "missing {expected} in {config}");
        }
        for prompt in ["task", "review", "repair", "incorporate"] {
            assert!(
                workspace
                    .path()
                    .join(format!(".exomonad/prompts/{prompt}.md"))
                    .is_file(),
                "missing scaffold prompt {prompt}"
            );
        }
    }

    /// Every workspace skill lands, and the links a client discovers them
    /// through resolve inside the new workspace.
    #[test]
    fn every_workspace_skill_lands_and_its_client_link_resolves() {
        let workspace = tempfile::tempdir().unwrap();
        scaffold_workspace(workspace.path()).unwrap();
        let source = example_skills();
        let installed_workspace = workspace.path().join(".exomonad/workspace");
        let git = exomonad_worktree::GitCli::new();
        let installed_revision = git
            .try_run(&installed_workspace, &["rev-parse", "HEAD"])
            .unwrap();
        // The declared source projection contains skill bytes, not Git metadata.
        // The scaffold checks out the pin verified against the declared bundle.
        assert_eq!(
            installed_revision.trimmed(),
            scaffold::DEFAULT_WORKSPACE_REV
        );
        let roster = git
            .try_read(
                &installed_workspace,
                &["ls-tree", "--name-only", "HEAD:skills"],
            )
            .unwrap();
        let expected_links: std::collections::BTreeSet<_> = roster
            .trimmed()
            .lines()
            .map(std::ffi::OsString::from)
            .collect();
        assert!(
            !expected_links.is_empty(),
            "the pinned skill roster is empty"
        );
        let actual_links: std::collections::BTreeSet<_> =
            std::fs::read_dir(workspace.path().join(".agents/skills"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
        assert_eq!(actual_links, expected_links);
        for name in &expected_links {
            let link = workspace.path().join(".agents/skills").join(name);
            assert_eq!(
                std::fs::read_link(&link).unwrap(),
                Path::new("../../.exomonad/workspace/skills").join(name),
                "{}",
                link.display()
            );
            assert_eq!(
                std::fs::canonicalize(&link).unwrap(),
                std::fs::canonicalize(installed_workspace.join("skills").join(name)).unwrap()
            );
            assert!(link.join("SKILL.md").is_file(), "{}", link.display());
        }
        let pinned_files = git
            .try_read(
                &installed_workspace,
                &["ls-tree", "-r", "--name-only", "HEAD", "skills"],
            )
            .unwrap();
        let mut checked = 0;
        for relative in pinned_files.trimmed().lines() {
            let object = format!("HEAD:{relative}");
            assert_eq!(
                std::fs::read(installed_workspace.join(relative)).unwrap(),
                git.stdout_bytes(&installed_workspace, &["show", object.as_str()])
                    .unwrap(),
                "installed skill differs from pinned object {relative}"
            );
            checked += 1;
        }
        assert!(checked > 0, "the pinned skill file inventory is empty");
        // The declared source projection is a subset used by other tests.
        // Retain its independent byte oracle without treating it as the roster.
        let mut projected = 0;
        for file in walk_files(&source) {
            let relative = file.strip_prefix(&source).unwrap();
            let installed = installed_workspace.join("skills").join(relative);
            assert_eq!(
                std::fs::read(&installed).unwrap(),
                std::fs::read(&file).unwrap(),
                "pinned skill bytes differ for {}",
                relative.display()
            );
            projected += 1;
        }
        assert!(
            projected > 0,
            "the declared skill source projection is empty"
        );
    }

    fn walk_files(directory: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(walk_files(&path));
            } else {
                found.push(path);
            }
        }
        found
    }

    /// An existing repository keeps its files and its history: the package is
    /// written and staged, and the project makes the commit.
    #[test]
    fn new_stages_but_does_not_commit_inside_an_existing_repository() {
        let repo = exomonad_worktree::testing::TestRepo::init().unwrap();
        repo.writer()
            .commit_file("src/main.rs", "fn main() {}\n", "seed")
            .unwrap();
        let head = repo.path().to_path_buf();

        scaffold_workspace(&head).unwrap();

        assert_eq!(
            std::fs::read_to_string(head.join("src/main.rs")).unwrap(),
            "fn main() {}\n"
        );
        let git = exomonad_worktree::GitCli::new();
        let committed = git
            .try_run(&head, &["ls-tree", "--name-only", "HEAD"])
            .unwrap();
        assert_eq!(committed.trimmed(), "src");
        let staged = git
            .try_run(&head, &["diff", "--cached", "--name-only"])
            .unwrap();
        for path in [
            ".exomonad/config.toml",
            ".exomonad/AgentSpec.hs",
            ".exomonad/workspace",
            ".gitmodules",
            ".agents/skills/exomonad-jev",
            "flake.nix",
            "flake.lock",
        ] {
            assert!(
                staged.lines().contains(&path),
                "{path} in {}",
                staged.trimmed()
            );
        }
    }

    #[test]
    fn new_refuses_a_directory_that_is_already_a_exomonad_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        scaffold_workspace(workspace.path()).unwrap();
        let before = std::fs::read_to_string(workspace.path().join(EXOMONAD_CONFIG)).unwrap();
        std::fs::remove_dir_all(workspace.path().join(".agents")).unwrap();

        let error = scaffold_workspace(workspace.path()).unwrap_err();

        assert!(
            matches!(
                error.downcast_ref::<NewRefusal>(),
                Some(NewRefusal::AlreadyAWorkspace(_))
            ),
            "{error}"
        );
        assert!(error.to_string().contains(EXOMONAD_CONFIG), "{error}");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join(EXOMONAD_CONFIG)).unwrap(),
            before
        );
        assert!(!workspace.path().join(".agents").exists());
    }

    #[test]
    fn new_refuses_a_nonempty_directory_that_git_does_not_own() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("owned.txt"), "user data").unwrap();

        let error = scaffold_workspace(workspace.path()).unwrap_err();

        assert!(
            matches!(
                error.downcast_ref::<NewRefusal>(),
                Some(NewRefusal::NotARepositoryRoot(_))
            ),
            "{error}"
        );
        assert!(!workspace.path().join(".git").exists());
        assert!(!workspace.path().join(".exomonad").exists());
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("owned.txt")).unwrap(),
            "user data"
        );
    }

    /// A project that brought its own flake keeps it exactly, and is told the
    /// one input and the one command that install Jev.
    #[test]
    fn an_existing_flake_is_left_alone_and_its_project_is_told_what_to_add() {
        let repo = exomonad_worktree::testing::TestRepo::init().unwrap();
        let authored = "{ outputs = _: { }; }\n";
        repo.writer()
            .commit_file("flake.nix", authored, "seed")
            .unwrap();

        let report = scaffold::scaffold(repo.path(), &StubLock).unwrap();

        assert!(matches!(report.jev, scaffold::JevPin::ProjectFlake));
        assert_eq!(
            std::fs::read_to_string(repo.path().join("flake.nix")).unwrap(),
            authored
        );
        assert!(!repo.path().join("flake.lock").exists());
        let hint = scaffold::project_flake_hint(repo.path());
        assert!(hint.contains("inputs.jev-dsl"), "{hint}");
        assert!(hint.contains("nix flake lock"), "{hint}");
        assert!(hint.contains("Jev is unavailable"), "{hint}");
        assert!(repo.path().join(".exomonad/config.toml").is_file());
    }

    /// Locking is the one step that needs a network. When it fails the pin is
    /// still on disk and the message says what finishing it takes.
    #[test]
    fn a_failed_lock_keeps_the_pin_and_says_jev_is_unavailable() {
        let workspace = tempfile::tempdir().unwrap();

        let report = scaffold::scaffold(workspace.path(), &UnavailableLock).unwrap();

        let scaffold::JevPin::Unlocked(error) = &report.jev else {
            panic!("an unavailable lock leaves the flake unlocked");
        };
        let message = scaffold::unlocked_message(workspace.path(), error.as_ref());
        assert!(message.contains("Jev is unavailable"), "{message}");
        assert!(message.contains("nix flake lock"), "{message}");
        let flake = std::fs::read_to_string(workspace.path().join("flake.nix")).unwrap();
        assert!(flake.contains("inputs.jev-dsl"), "{flake}");
        assert!(!workspace.path().join("flake.lock").exists());
        assert!(workspace.path().join(".exomonad/config.toml").is_file());
    }

    /// `exomonad init` starts a run; it does not create a workspace. A project
    /// that has none is told which command does, and keeps its directory.
    #[tokio::test]
    async fn init_without_a_workspace_names_the_command_that_creates_one() {
        let workspace = tempfile::tempdir().unwrap();

        let error = init(InitOptions {
            workspace: Some(workspace.path().to_path_buf()),
            session: None,
            recreate: false,
            no_attach: true,
            model: None,
            reasoning: None,
            preflight: PreflightMode::Warn,
        })
        .await
        .unwrap_err();

        assert!(
            matches!(
                &error,
                HostCommandError::Other(cause)
                    if matches!(cause.downcast_ref::<ConfigError>(), Some(ConfigError::NoWorkspace { .. }))
            ),
            "{error}"
        );
        assert!(error.to_string().contains("exomonad new"), "{error}");
        assert_eq!(std::fs::read_dir(workspace.path()).unwrap().count(), 0);
    }

    // Native CLI cases run in separate processes, so this manager observation
    // fixture can replace PATH without affecting another case or a real unit.
    #[tokio::test]
    async fn init_validates_browser_configuration_before_budget_or_compiler_admission() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let probe = root.path().join("manager-arguments");
        let executable = root.path().join("systemctl");
        let bash = std::env::var("TIDEPOOL_TEST_BASH").expect("declared Bash is required");
        std::fs::write(
            &executable,
            format!("#!{bash}\nprintf '%s\\n' \"$@\" >> \"$EARLY_BROWSER_MANAGER_ARGUMENTS\"\nexit 77\n"),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let old_path = std::env::var_os("PATH").expect("declared action PATH is required");
        let old_probe = std::env::var_os("EARLY_BROWSER_MANAGER_ARGUMENTS");
        let old_state = std::env::var_os("XDG_STATE_HOME");
        let mut paths = vec![root.path().to_path_buf()];
        paths.extend(std::env::split_paths(&old_path));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        std::env::set_var("EARLY_BROWSER_MANAGER_ARGUMENTS", &probe);
        std::env::set_var("XDG_STATE_HOME", root.path().join("state"));

        for (name, origin, secret_mode, expected) in [
            (
                "missing-origin",
                "",
                false,
                Some(EmbeddedBrowserConfigurationError::MissingPublicOrigin),
            ),
            (
                "missing-secret",
                "",
                true,
                Some(EmbeddedBrowserConfigurationError::MissingSessionSecret),
            ),
            (
                "fixed-origin",
                "public_origin='http://swarm-01:49379'\n",
                false,
                None,
            ),
        ] {
            let workspace = root.path().join(name);
            let config = workspace.join(EXOMONAD_CONFIG);
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            let auth = if secret_mode { "secret" } else { "tailscale" };
            let allowlist = if secret_mode {
                ""
            } else {
                "allowed_user_ids=[123]\n"
            };
            std::fs::write(
                &config,
                format!(
                    "[defaults]\nmodel={{backend='deepseek',model='deepseek-flash'}}\nreasoning={{backend='deepseek',effort='high'}}\n[launch]\nbackend='embedded'\nsystemd_slice='early-browser-test.slice'\n[launch.embedded]\nprovider='deepseek'\nlisten='100.64.0.1:49379'\nasset_root='/not-materialized/browser-assets'\n{origin}[launch.embedded.browser_auth]\nmode='{auth}'\n{allowlist}"
                ),
            )
            .unwrap();
            let report = root.path().join(format!("{name}.json"));
            let error = lifecycle_outcome::init(
                InitOptions {
                    workspace: Some(workspace.clone()),
                    session: Some(name.into()),
                    recreate: false,
                    no_attach: true,
                    model: None,
                    reasoning: None,
                    preflight: PreflightMode::Skip,
                },
                &report,
            )
            .await
            .unwrap_err();
            let HostCommandError::Other(cause) = error else {
                panic!("unexpected launch result: {error}");
            };
            if let Some(expected) = expected {
                assert_eq!(
                    cause.downcast_ref::<EmbeddedBrowserConfigurationError>(),
                    Some(&expected)
                );
                assert!(
                    !probe.exists(),
                    "invalid browser policy reached resource admission"
                );
            } else {
                assert!(cause.downcast_ref::<std::io::Error>().is_some());
                assert_eq!(
                    std::fs::read_to_string(&probe)
                        .unwrap()
                        .lines()
                        .collect::<Vec<_>>(),
                    [
                        "--user",
                        "show",
                        "early-browser-test.slice",
                        "--property=LoadState,ControlGroup,MemoryHigh,MemoryMax,MemorySwapMax"
                    ]
                );
            }
            let retained: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
            assert_eq!(retained["result"]["outcome"], "failed");
            assert_eq!(retained["result"]["cleanup"]["outcome"], "not_requested");
            assert!(!workspace.join(".exomonad/sessions").exists());
            assert!(!workspace.join(".exomonad/logs").exists());
            assert!(!root.path().join("state").exists());
        }
        std::env::set_var("PATH", old_path);
        for (name, previous) in [
            ("EARLY_BROWSER_MANAGER_ARGUMENTS", old_probe),
            ("XDG_STATE_HOME", old_state),
        ] {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }

    /// `resolve_workspace`'s cwd auto-detection (no `--workspace`) must look
    /// for `.exomonad/`, not `tidepool_toolchain::paths`'s own `.tidepool/`
    /// project marker — regression coverage for `exomonad init` silently
    /// resolving to an unrelated ancestor (often `$HOME`, via its
    /// `~/.tidepool` legacy config dir) instead of the intended cwd. Mutates
    /// the process cwd, which is safe only because the native runner gives each test
    /// its own process.
    #[test]
    fn resolve_workspace_auto_detection_uses_the_exomonad_marker_not_tidepool() {
        let original_cwd = std::env::current_dir().unwrap();
        let root = tempfile::tempdir().unwrap();
        // An unrelated `.tidepool/` sits closer (at `root`) than any `.exomonad/`
        // — the OLD (`.tidepool`-marker) walk would have stopped here.
        std::fs::create_dir_all(root.path().join(".tidepool")).unwrap();
        let workspace = root.path().join("project");
        scaffold_workspace(&workspace).unwrap();
        let nested = workspace.join("deep").join("nested");
        std::fs::create_dir_all(&nested).unwrap();

        let restore = |dir: &Path| std::env::set_current_dir(dir).unwrap();

        // From the workspace root itself: resolves to the workspace, not the
        // `.tidepool`-carrying `root` two levels up.
        std::env::set_current_dir(&workspace).unwrap();
        assert_eq!(
            resolve_workspace(None).unwrap(),
            std::fs::canonicalize(&workspace).unwrap()
        );

        // From a subdirectory: walks up to find the workspace's `.exomonad/`,
        // same as git-style discovery — not past it to `root`.
        std::env::set_current_dir(&nested).unwrap();
        assert_eq!(
            resolve_workspace(None).unwrap(),
            std::fs::canonicalize(&workspace).unwrap()
        );

        // From `root` itself: no `.exomonad/` anywhere in reach (its own
        // `.tidepool/` is irrelevant to Exomonad), so resolution stays at `root`
        // and fails with a self-explaining error rather than silently
        // inventing a workspace.
        std::env::set_current_dir(root.path()).unwrap();
        let error = resolve_workspace(None).unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<ConfigError>(),
                Some(ConfigError::NoWorkspace { .. })
            ),
            "{error}"
        );
        assert!(error.to_string().contains("exomonad new"), "{error}");

        restore(&original_cwd);
    }

    #[tokio::test]
    async fn local_excludes_work_in_linked_worktrees() {
        let parent = tempfile::tempdir().unwrap();
        let workspace = parent.path().join("project");
        scaffold_workspace(&workspace).unwrap();
        let linked = parent.path().join("linked");
        git_stdout(
            &workspace,
            &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
        )
        .await;
        let exclude = workspace.join(".git/info/exclude");
        std::fs::write(&exclude, "/user-local-file\n/.exomonad/\n").unwrap();
        let git = exomonad_worktree::GitCli::new();
        git.ensure_exomonad_local_exclude(&linked).unwrap();
        let first = std::fs::read_to_string(&exclude).unwrap();
        assert!(first.contains("/user-local-file\n"));
        for exclusion in exomonad_worktree::git::EXOMONAD_LOCAL_EXCLUDES {
            assert!(first.lines().any(|line| line == *exclusion));
        }
        assert!(!first.lines().any(|line| line == "/.exomonad/"));
        git.ensure_exomonad_local_exclude(&linked).unwrap();
        assert_eq!(first, std::fs::read_to_string(&exclude).unwrap());
        assert!(linked.join(".git").is_file());
    }

    #[test]
    fn project_names_become_valid_stable_session_names() {
        assert_eq!(
            default_session_name(Path::new("/tmp/My Project...")),
            "exomonad-my-project"
        );
        assert_eq!(
            default_session_name(Path::new("/tmp/🐟")),
            "exomonad-workspace"
        );
    }

    #[test]
    fn project_agent_defaults_are_explicit_and_cli_overrides_are_per_field() {
        let workspace = tempfile::tempdir().unwrap();
        scaffold_workspace(workspace.path()).unwrap();
        let configured = read_project_config(workspace.path()).unwrap().0.defaults;
        assert!(workspace.path().join(EXOMONAD_CONFIG).is_file());

        assert_eq!(
            resolve_agent_defaults(
                configured.clone(),
                &std::collections::BTreeMap::new(),
                None,
                None
            )
            .unwrap(),
            configured
        );
        assert_eq!(
            resolve_agent_defaults(
                configured,
                &std::collections::BTreeMap::new(),
                Some("  override-model  ".into()),
                Some("high".into()),
            )
            .unwrap(),
            ExomonadAgentDefaults {
                model: Model::for_backend(Backend::DeepSeek, "override-model"),
                reasoning: exomonad_actor::Reasoning::DeepSeekReasoning(
                    exomonad_actor::DeepSeekReasoning::DeepSeekHigh
                ),
            }
        );
    }

    #[test]
    fn retired_research_and_preparation_config_is_denied() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(EXOMONAD_CONFIG);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let base = "[defaults]\nmodel = \"test-model\"\neffort = \"low\"\n";
        for retired in [
            "[preparation]\nroles = ['research']\n",
            "[research]\nmaximum_depth = 3\n",
            "[prompts]\nroot = 'root.md'\n",
            "[prompts]\nresearch = 'research.md'\n",
            "[prompts]\ncoding = 'coding.md'\n",
            "[prompts]\nscaffolding = 'scaffolding.md'\n",
            "[prompts]\nintegration = 'integration.md'\n",
            "[prompts]\ncore = 'core.md'\n",
        ] {
            std::fs::write(&path, format!("{base}{retired}")).unwrap();
            assert!(read_project_config(workspace.path())
                .unwrap_err()
                .to_string()
                .contains("invalid Exomonad configuration"));
        }
    }

    #[test]
    fn source_exclusion_rejects_tracked_files_at_config_load() {
        let repo = exomonad_worktree::testing::TestRepo::init().unwrap();
        repo.writer()
            .commit_file("tracked/file", "source", "seed")
            .unwrap();
        let config = repo.path().join(EXOMONAD_CONFIG);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let write_config = |excluded: &str| {
            std::fs::write(
                &config,
                format!(
                    "[defaults]\nmodel = \"test-model\"\n[launch]\nsource_exclude = [\"{excluded}\"]\n"
                ),
            )
            .unwrap();
        };
        write_config("tracked");
        assert!(read_project_config(repo.path())
            .unwrap_err()
            .to_string()
            .contains("contains tracked source"));
        write_config("scratch");
        assert_eq!(
            read_project_config(repo.path())
                .unwrap()
                .0
                .launch
                .source_exclude,
            ["scratch"]
        );
        write_config("../outside");
        assert!(read_project_config(repo.path()).is_err());
    }

    #[test]
    fn invalid_project_agent_defaults_fail_at_the_configuration_boundary() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(EXOMONAD_CONFIG);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[defaults]\nmodel = \"\"\neffort = \"low\"\n").unwrap();
        let error = read_project_config(workspace.path()).unwrap_err();
        assert!(error.to_string().contains("selects an empty model"));

        std::fs::write(
            &path,
            "[defaults]\nmodel = \"test-model\"\neffort = \"furious\"\n",
        )
        .unwrap();
        let error = read_project_config(workspace.path()).unwrap_err();
        assert!(error.to_string().contains("invalid Exomonad configuration"));
    }

    #[test]
    fn exomonad_logs_live_under_the_repository_local_state_directory() {
        assert_eq!(
            exomonad_log_path(Path::new("/tmp/project"), "run-1"),
            Path::new("/tmp/project/.exomonad/logs/run-1.log")
        );
        assert_eq!(
            exomonad_compiler_log_path(Path::new("/tmp/project"), "run-1"),
            Path::new("/tmp/project/.exomonad/logs/run-1-compiler.log")
        );
        assert_eq!(
            exomonad_trace_path(Path::new("/tmp/project"), "run-1"),
            Path::new("/tmp/project/.exomonad/logs/run-1.jsonl")
        );
    }

    #[derive(Clone, Default)]
    struct CapturedWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    struct CapturedGuard(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for CapturedGuard {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'writer> tracing_subscriber::fmt::MakeWriter<'writer> for CapturedWriter {
        type Writer = CapturedGuard;

        fn make_writer(&'writer self) -> Self::Writer {
            CapturedGuard(std::sync::Arc::clone(&self.0))
        }
    }

    impl CapturedWriter {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn detailed_filter_without_content() -> tracing_subscriber::EnvFilter {
        tracing_subscriber::EnvFilter::new("debug")
            .add_directive(format!("{CONTENT_TARGET}=off").parse().unwrap())
    }

    fn trace_lines(trace: &CapturedWriter) -> Vec<serde_json::Value> {
        trace
            .text()
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|error| {
                    panic!("trace line is not JSON ({error}): {line}");
                })
            })
            .collect()
    }

    fn span_names(line: &serde_json::Value) -> Vec<String> {
        line["spans"]
            .as_array()
            .expect("a trace line carries its span list")
            .iter()
            .map(|span| span["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    // Read-only status data: this does not admit an actor or launch a provider.
    pub(crate) fn run_status_fixture(
        run_id: &str,
        workspace: &Path,
        session: &str,
        phase: RunPhase,
    ) -> RunStatus {
        let status = RunStatus::new(run_id, workspace, session, test_agent_defaults(), phase);
        assert_eq!(
            decode_run_status(&serde_json::to_vec(&status).unwrap()).unwrap(),
            status,
        );
        status
    }

    // The real production formatter and scoped dispatcher supply run-map tests;
    // input acquisition/formatting happens outside their decoder allocation window.
    pub(crate) fn run_map_trace_action(action: impl FnOnce()) -> String {
        let detailed = CapturedWriter::default();
        let pane = CapturedWriter::default();
        let trace = CapturedWriter::default();
        let subscriber = host_tracing_subscriber(
            detailed,
            pane,
            trace.clone(),
            detailed_filter_without_content(),
        );
        tracing::subscriber::with_default(subscriber, action);
        trace.text()
    }

    pub(crate) fn run_map_trace_fixture(source: &str) -> String {
        run_map_trace_action(|| {
            let actor = tracing::info_span!("actor", actor = "3@1");
            let _actor = actor.enter();
            let cell = tracing::info_span!("cell", execution = "projection-execution");
            let _cell = cell.enter();
            tracing::info!(target: CONTENT_TARGET, source, "cell input unit source");
            tracing::info!(target: CONTENT_TARGET, status = "Committed", output = "42", "input unit receipt");
            tracing::info!(target: "exomonad_actor::resident_actor",
                actor = "3@1", target = "4@1", from_slot = true,
                reason = "λ notification", "actor notification sent");
        })
    }

    #[test]
    fn host_trace_nests_one_cell_and_keeps_content_out_of_the_human_log() {
        let detailed = CapturedWriter::default();
        let pane = CapturedWriter::default();
        let trace = CapturedWriter::default();
        let subscriber = host_tracing_subscriber(
            detailed.clone(),
            pane.clone(),
            trace.clone(),
            detailed_filter_without_content(),
        );

        tracing::subscriber::with_default(subscriber, || {
            let run = tracing::info_span!("exomonad_host", run_id = "run-1");
            let _run = run.enter();
            let actor = tracing::info_span!("actor", actor = "3@1", incarnation = 1_u64);
            let _actor = actor.enter();
            let call = tracing::info_span!("tool_call", call_id = "call-x", tool = "haskell");
            let _call = call.enter();
            let cell = tracing::info_span!("cell", execution = "exec-9");
            let _cell = cell.enter();
            let unit = tracing::info_span!("unit", index = 0_u64, kind = "cell");
            let _unit = unit.enter();
            tracing::info!(
                target: CONTENT_TARGET,
                source = "putStrLn \"secret cell source\"",
                "cell input unit source"
            );
        });

        let lines = trace_lines(&trace);
        let content = lines
            .iter()
            .find(|line| line["target"] == CONTENT_TARGET)
            .expect("the content event reaches the run-local trace");
        assert_eq!(
            span_names(content),
            ["exomonad_host", "actor", "tool_call", "cell", "unit"]
        );
        assert_eq!(content["spans"][0]["run_id"], "run-1");
        assert_eq!(content["spans"][2]["call_id"], "call-x");
        assert_eq!(content["spans"][3]["execution"], "exec-9");
        assert_eq!(content["span"]["kind"], "cell");
        assert_eq!(
            content["fields"]["source"],
            "putStrLn \"secret cell source\""
        );

        let closed: Vec<String> = lines
            .iter()
            .filter(|line| line["fields"]["message"] == "close")
            .map(|line| line["span"]["name"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(
            closed,
            ["unit", "cell", "tool_call", "actor", "exomonad_host"]
        );

        assert!(!detailed.text().contains("secret cell source"));
        assert!(!pane.text().contains("secret cell source"));
    }

    /// The request-update proxy keeps its payload private by never passing it
    /// to a logging call site: `not_presented` logs a bounded failure reason
    /// and nothing else (`actor_host.rs`, the "Private baseline
    /// clarification" assertion). That test runs against a `debug`-filtered
    /// log; the trace layer added here is `info`-filtered over the same
    /// events, so it can never show more. This pins the shape: what the call
    /// site passes is what every layer gets.
    #[test]
    fn the_json_trace_shows_only_what_the_failure_call_site_passed_it() {
        let detailed = CapturedWriter::default();
        let pane = CapturedWriter::default();
        let trace = CapturedWriter::default();
        let subscriber = host_tracing_subscriber(
            detailed.clone(),
            pane.clone(),
            trace.clone(),
            detailed_filter_without_content(),
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(
                target: "tidepool::actor_host",
                actor = "3@1",
                update = 1,
                error = "connecting update proxy: controlled transport failure",
                "request update not presented"
            );
        });

        let line = trace_lines(&trace)
            .into_iter()
            .find(|line| line["fields"]["message"] == "request update not presented")
            .expect("the failure reaches the run-local trace");
        assert_eq!(
            line["fields"]["error"],
            "connecting update proxy: controlled transport failure"
        );
        for rendered in [detailed.text(), pane.text(), trace.text()] {
            assert!(rendered.contains("connecting update proxy"));
            assert!(!rendered.contains("Private baseline clarification"));
        }
    }

    #[test]
    fn host_trace_reaches_the_jsonl_file_once_the_appender_guard_drops() {
        let directory = tempfile::tempdir().unwrap();
        let path = exomonad_trace_path(directory.path(), "run-flush");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        let (writer, guard) = tracing_appender::non_blocking(file);
        let subscriber = host_tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            writer,
            detailed_filter_without_content(),
        );
        tracing::subscriber::with_default(subscriber, || {
            let run = tracing::info_span!("exomonad_host", run_id = "run-flush");
            let _run = run.enter();
            tracing::info!(target: CONTENT_TARGET, receipt = "committed", "input unit receipt");
        });
        drop(guard);

        let written = std::fs::read_to_string(&path).unwrap();
        let line: serde_json::Value =
            serde_json::from_str(written.lines().next().unwrap()).unwrap();
        assert_eq!(line["target"], CONTENT_TARGET);
        assert_eq!(line["spans"][0]["run_id"], "run-flush");
    }

    #[test]
    fn trace_health_retains_queue_loss_outside_the_saturated_trace() {
        use std::io::Write;
        struct GatedWriter {
            started: Option<std::sync::mpsc::Sender<()>>,
            release: std::sync::mpsc::Receiver<()>,
        }
        impl Write for GatedWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if let Some(started) = self.started.take() {
                    started.send(()).unwrap();
                    self.release.recv_timeout(Duration::from_secs(10)).unwrap();
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("health.json");
        let health = std::sync::Arc::new(TraceHealth::new(path.clone()));
        let (started, observing) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let (mut writer, worker) = tracing_appender::non_blocking::NonBlockingBuilder::default()
            .buffered_lines_limit(1)
            .finish(ObservedTraceWriter {
                writer: GatedWriter {
                    started: Some(started),
                    release: waiting,
                },
                health: health.clone(),
            });
        assert!(health.queue.set(writer.error_counter()).is_ok());
        health.publish(TraceHealthSnapshotKind::Startup).unwrap();
        let guard = HostTraceGuard {
            worker: Some(worker),
            health: health.clone(),
        };
        writer.write_all(b"first\n").unwrap();
        observing.recv_timeout(Duration::from_secs(10)).unwrap();
        writer.write_all(b"queued\n").unwrap();
        for _ in 0..10 {
            writer.write_all(b"dropped\n").unwrap();
        }
        release.send(()).unwrap();
        drop(guard);
        let snapshot: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(snapshot["schema"], 1);
        assert_eq!(snapshot["snapshot"], "owner_dropped");
        assert_eq!(snapshot["queue_dropped_records"], 10);
        assert_eq!(snapshot["write_errors"], 0);
        assert_eq!(snapshot["flush_errors"], 0);
        assert!(snapshot.get("complete").is_none());
        // A late worker flush must not overwrite the terminal observation.
        health.observe(TraceHealthSnapshotKind::Interval);
    }

    #[test]
    fn trace_health_distinguishes_writer_failures_from_queue_loss() {
        use std::io::Write;
        struct FailingWriter;
        impl Write for FailingWriter {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("injected write failure"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("injected flush failure"))
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("health.json");
        let health = std::sync::Arc::new(TraceHealth::new(path.clone()));
        let mut writer = ObservedTraceWriter {
            writer: FailingWriter,
            health: health.clone(),
        };
        assert!(writer.write_all(b"event").is_err());
        assert!(writer.flush().is_err());
        health
            .publish(TraceHealthSnapshotKind::OwnerDropped)
            .unwrap();
        let snapshot: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(snapshot["queue_dropped_records"], 0);
        assert_eq!(snapshot["write_errors"], 1);
        assert_eq!(snapshot["flush_errors"], 1);
    }

    #[test]
    fn trace_health_guard_drop_does_not_wait_for_the_observer_lock() {
        let directory = tempfile::tempdir().unwrap();
        let health = std::sync::Arc::new(TraceHealth::new(directory.path().join("health.json")));
        let (_writer, worker) = tracing_appender::non_blocking(ObservedTraceWriter {
            writer: std::io::sink(),
            health: health.clone(),
        });
        let guard = HostTraceGuard {
            worker: Some(worker),
            health: health.clone(),
        };
        let publication = health.publication.lock().unwrap();
        let (done, observed) = std::sync::mpsc::channel();
        let dropping = std::thread::spawn(move || {
            drop(guard);
            done.send(()).unwrap();
        });
        // Force the worker's final publication to wait while its owner's bounded
        // shutdown completes. Release before asserting, including on failure.
        let result = observed.recv_timeout(Duration::from_secs(3));
        drop(publication);
        dropping.join().unwrap();
        assert!(
            result.is_ok(),
            "trace health extended the worker shutdown wait"
        );
    }

    #[test]
    fn host_tracing_fans_out_safe_info_but_keeps_source_debug_in_the_file() {
        let detailed = CapturedWriter::default();
        let pane = CapturedWriter::default();
        let subscriber = host_tracing_subscriber(
            detailed.clone(),
            pane.clone(),
            CapturedWriter::default(),
            tracing_subscriber::EnvFilter::new("debug"),
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                target: "tidepool::exomonad",
                run_id = "run-visible",
                "host lifecycle visible"
            );
            tracing::debug!(
                target: "tidepool::exomonad",
                source = "sensitive Haskell source",
                "host diagnostic detail"
            );
        });

        let detailed = detailed.text();
        let pane = pane.text();
        assert!(detailed.contains("host lifecycle visible"));
        assert!(pane.contains("host lifecycle visible"));
        assert!(detailed.contains("sensitive Haskell source"));
        assert!(!pane.contains("sensitive Haskell source"));
        assert!(!detailed.contains('\u{1b}'));
        assert!(!pane.contains('\u{1b}'));
    }

    #[test]
    fn run_status_round_trips_as_a_closed_sum() {
        let root_actor = ActorRef::first(exomonad_actor::ActorId(9));
        for phase in [
            RunPhase::AwaitingBinding { root_actor },
            RunPhase::Ready {
                root_actor,
                root_thread: "thread".into(),
            },
        ] {
            let status = RunStatus::new(
                "run-1",
                Path::new("/tmp/work"),
                "exomonad-work",
                test_agent_defaults(),
                phase,
            );
            let encoded = serde_json::to_vec(&status).unwrap();
            assert_eq!(status.version, STATUS_VERSION);
            assert_eq!(decode_run_status(&encoded).unwrap(), status);
        }

        let current = RunStatus::new(
            "run-1",
            Path::new("/tmp/work"),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::AwaitingBinding { root_actor },
        );
        let mut value = serde_json::to_value(&current).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("recovered_actors");
        object.remove("lost_state");
        object.remove("resource_service");
        object.remove("root");
        let decoded = decode_run_status(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(decoded, current);
        assert_eq!(decoded.resource_service.healthy, None);
        for version in [0, 3, 4, 6] {
            value["version"] = version.into();
            let bytes = serde_json::to_vec(&value).unwrap();
            assert!(decode_run_status(&bytes)
                .unwrap_err()
                .to_string()
                .contains(&format!(
                    "unsupported Exomonad run status version {version}"
                )));
        }
    }

    fn root_observation(
        root: ActorRef,
        terminal: Option<exomonad_actor::ActorTerminal>,
        actors: Vec<harness::server::HostActorProjection>,
    ) -> crate::actor_host::HostActorObservation {
        crate::actor_host::HostActorObservation {
            root: crate::actor_host::RootActorObservation {
                actor: root,
                terminal,
            },
            actors,
        }
    }

    #[test]
    fn actor_availability_remains_distinct_from_host_readiness_and_fences_generations() {
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let mut status = RunStatus::new(
            "run-1",
            Path::new("/tmp/work"),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::EmbeddedReady {
                root_actor: root,
                browser_address: "127.0.0.1:1234".parse().unwrap(),
            },
        )
        .at_generation(2);
        let lost =
            serde_json::from_value::<harness::server::HostActorProjection>(serde_json::json!({
                "identity": {"run":"run-1", "actor":"/root", "incarnation":"1"},
                "parent":null,
                "kind":"model",
                "lifecycle":"lost",
                "modelConversation":"/root",
                "modelHeadRequest":"retained-failed-head",
            }))
            .unwrap();
        assert!(status.actors.is_none());
        assert!(serde_json::to_value(&status)
            .unwrap()
            .get("actors")
            .is_none());
        assert!(status.replace_actor_observations(2, root_observation(root, None, Vec::new())));
        assert_eq!(
            serde_json::to_value(&status).unwrap()["actors"],
            serde_json::json!([])
        );
        assert!(
            status.replace_actor_observations(2, root_observation(root, None, vec![lost.clone()]))
        );
        assert!(matches!(status.phase, RunPhase::EmbeddedReady { .. }));
        assert!(!status.replace_actor_observations(1, root_observation(root, None, Vec::new())));
        assert!(
            !status.replace_actor_observations(2, root_observation(root, None, vec![lost.clone()]))
        );
        let restored = decode_run_status(&serde_json::to_vec(&status).unwrap()).unwrap();
        assert_eq!(restored.actors, Some(vec![lost]));
        assert!(matches!(restored.phase, RunPhase::EmbeddedReady { .. }));
    }

    #[test]
    fn root_terminal_failure_updates_persisted_phase_and_preserves_cause() {
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        for (kind, fails_ready) in [
            (exomonad_actor::ActorExitKind::Failed, true),
            (exomonad_actor::ActorExitKind::Interrupted, true),
            (exomonad_actor::ActorExitKind::Completed, false),
            (exomonad_actor::ActorExitKind::Cancelled, false),
        ] {
            for phase in [
                RunPhase::Starting,
                RunPhase::Recovering {
                    stage: RecoveryStage::RestoringActors,
                    restored_source: Some("retained source".into()),
                },
                RunPhase::EmbeddedReady {
                    root_actor: root,
                    browser_address: "127.0.0.1:1234".parse().unwrap(),
                },
            ] {
                let ready = matches!(phase, RunPhase::EmbeddedReady { .. });
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("status.json");
                let status = RunStatus::new(
                    "run-1",
                    directory.path(),
                    "test",
                    test_agent_defaults(),
                    phase,
                )
                .at_generation(2);
                write_status(&path, &status).unwrap();
                let terminal = exomonad_actor::ActorTerminal {
                    kind,
                    summary: "original terminal cause".into(),
                    diagnostic: None,
                };
                let observed = root_observation(root, Some(terminal.clone()), vec![]);
                assert!(!write_actor_observations(&path, "run-1", 1, observed.clone()).unwrap());
                assert!(
                    !write_actor_observations(&path, "another-run", 2, observed.clone()).unwrap()
                );
                // This is the initial snapshot: no browser attachment or later watch event is required.
                assert!(write_actor_observations(&path, "run-1", 2, observed).unwrap());
                let mut retained = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
                assert_eq!(retained.actors, Some(vec![]));
                assert_eq!(
                    matches!(retained.phase, RunPhase::Failed { .. }),
                    !ready || fails_ready
                );
                assert_eq!(retained.startup_root_failure().is_some(), !ready);
                assert!(!retained.admit_embedded_ready(root, "127.0.0.1:1234".parse().unwrap()));
                retained.replace_actor_observations(2, root_observation(root, None, vec![]));
                assert_eq!(retained.root.as_ref().unwrap().terminal, Some(terminal));
                let next = ActorRef {
                    incarnation: exomonad_actor::Incarnation(root.incarnation.0 + 1),
                    ..root
                };
                retained.replace_actor_observations(2, root_observation(next, None, vec![]));
                assert_eq!(retained.phase, RunPhase::Starting);
                assert!(retained.startup_root_failure().is_none());
                assert!(!retained.admit_embedded_ready(root, "127.0.0.1:1234".parse().unwrap()));
                assert!(retained.admit_embedded_ready(next, "127.0.0.1:1234".parse().unwrap()));
            }
        }
    }

    #[test]
    fn first_host_generation_admits_root_observation_and_terminal_status_retains_it() {
        let directory = tempfile::tempdir().unwrap();
        let anchor = reopen_run_directory(directory.path()).unwrap();
        let coordinates = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: "run-1".into(),
            workspace: directory.path().into(),
            session: "test-startup".into(),
            agent: test_agent_defaults(),
            run_resources: None,
        };
        coordinates.publish(directory.path()).unwrap();
        let options = RunLaunchCoordinates::read(directory.path(), "run-1")
            .unwrap()
            .admit(directory.path().into());
        let initial = RunStatus::new(
            "run-1",
            directory.path(),
            "test-startup",
            test_agent_defaults(),
            RunPhase::Starting,
        );
        write_status(&options.status_path, &initial).unwrap();
        let lease = crate::actor_host::HostIncarnationLease::claim(&anchor).unwrap();
        assert_eq!(lease.incarnation().0, 1);
        write_host_startup_status(&options, &lease).unwrap();
        let started = decode_run_status(&std::fs::read(&options.status_path).unwrap()).unwrap();
        assert_eq!(started.host_generation, 1);
        assert_eq!(started.phase, RunPhase::Starting);
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let terminal = exomonad_actor::ActorTerminal {
            kind: exomonad_actor::ActorExitKind::Failed,
            summary: "root preparation failed".into(),
            diagnostic: Some("Missing.Authored.Module".into()),
        };
        let observation = root_observation(root, Some(terminal), vec![]);
        assert!(!write_actor_observations(
            &options.status_path,
            "another-run",
            1,
            observation.clone()
        )
        .unwrap());
        assert!(
            !write_actor_observations(&options.status_path, "run-1", 0, observation.clone())
                .unwrap()
        );
        assert!(write_actor_observations(&options.status_path, "run-1", 1, observation).unwrap());
        let mut expected =
            decode_run_status(&std::fs::read(&options.status_path).unwrap()).unwrap();
        assert!(expected.startup_root_failure().is_some());
        expected.lost_state.push("retained observation".into());
        write_status(&options.status_path, &expected).unwrap();
        write_host_terminal_status(&options, 1, RunPhase::Exited).unwrap();
        let terminal_status =
            decode_run_status(&std::fs::read(&options.status_path).unwrap()).unwrap();
        expected.phase = RunPhase::Exited;
        expected.run_storage = terminal_status.run_storage.clone();
        assert_eq!(
            terminal_status, expected,
            "terminal publication retains the entire matching observation"
        );
        assert!(terminal_status.startup_root_failure().is_some());
        assert!(write_host_terminal_status(&options, 0, RunPhase::Exited).is_err());
        drop(lease);
        let lease = crate::actor_host::HostIncarnationLease::claim(&anchor).unwrap();
        assert_eq!(lease.incarnation().0, 2);
        write_host_startup_status(&options, &lease).unwrap();
        let recovered = decode_run_status(&std::fs::read(&options.status_path).unwrap()).unwrap();
        assert!(matches!(
            recovered.phase,
            RunPhase::Recovering {
                stage: RecoveryStage::ReopeningSource,
                ..
            }
        ));
        assert!(recovered.root.is_none());
        assert_eq!(recovered.lost_state, recovery_lost_state(2));
        let successor = ActorRef {
            id: root.id,
            incarnation: lease.incarnation(),
        };
        assert!(write_actor_recovery(
            &options.status_path,
            "run-1",
            2,
            successor,
            Some(root),
            vec![]
        )
        .unwrap());
        write_host_terminal_status(&options, 2, RunPhase::Exited).unwrap();
        let stopped = read_retained_run_status(&options.status_path)
            .unwrap()
            .unwrap();
        assert_eq!(
            stopped.recovered_actors,
            [RecoveredActorObservation {
                predecessor: root,
                actor: successor
            }]
        );
        for wrong_run in [false, true] {
            let mut conflicting = recovered.clone();
            if wrong_run {
                conflicting.run_id = "another-run".into();
            } else {
                conflicting.host_generation = 3;
            }
            write_status(&options.status_path, &conflicting).unwrap();
            let before = std::fs::read(&options.status_path).unwrap();
            assert!(write_host_startup_status(&options, &lease).is_err());
            assert!(write_host_terminal_status(&options, 2, RunPhase::Exited).is_err());
            assert_eq!(std::fs::read(&options.status_path).unwrap(), before);
        }
        std::fs::write(&options.status_path, b"corrupt JSON").unwrap();
        assert!(write_host_startup_status(&options, &lease).is_err());
        assert!(write_host_terminal_status(&options, 2, RunPhase::Exited).is_err());
        assert_eq!(
            std::fs::read(&options.status_path).unwrap(),
            b"corrupt JSON"
        );
        std::fs::remove_file(&options.status_path).unwrap();
        std::fs::create_dir(&options.status_path).unwrap();
        assert!(write_host_terminal_status(&options, 2, RunPhase::Exited).is_err());
        std::fs::remove_dir(&options.status_path).unwrap();
        write_host_startup_status(&options, &lease).unwrap();
        assert_eq!(
            decode_run_status(&std::fs::read(&options.status_path).unwrap())
                .unwrap()
                .host_generation,
            2
        );
    }

    #[test]
    fn legacy_ready_status_is_invalidated_by_new_selected_root() {
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let next = ActorRef::first(exomonad_actor::ActorId(8));
        let mut status = RunStatus::new(
            "run-1",
            Path::new("/tmp/work"),
            "test",
            test_agent_defaults(),
            RunPhase::EmbeddedReady {
                root_actor: root,
                browser_address: "127.0.0.1:1234".parse().unwrap(),
            },
        )
        .at_generation(2);
        assert!(status.root.is_none());
        status.replace_actor_observations(2, root_observation(next, None, vec![]));
        assert_eq!(status.phase, RunPhase::Starting);
        assert_eq!(
            status.root.as_ref().unwrap().readiness,
            RootReadiness::Awaiting
        );
        assert!(!status.admit_embedded_ready(root, "127.0.0.1:1234".parse().unwrap()));
        assert!(status.admit_embedded_ready(next, "127.0.0.1:1234".parse().unwrap()));
    }

    #[tokio::test]
    async fn host_exit_preserves_transfer_and_final_actors_without_admitting_queued_readiness() {
        use crate::actor_host::ActorHostReadiness;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let status = RunStatus::new(
            "run-1",
            directory.path(),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::Starting,
        )
        .at_generation(2);
        persist_status(&path, &status).unwrap();
        let read = || read_retained_run_status(&path).unwrap().unwrap();
        let root = ActorRef::first(exomonad_actor::ActorId(8));
        let predecessor = ActorRef::first(exomonad_actor::ActorId(7));
        let terminal = exomonad_actor::ActorTerminal {
            kind: exomonad_actor::ActorExitKind::Interrupted,
            summary: "root interrupted".into(),
            diagnostic: None,
        };
        let (actor_tx, actors) = tokio::sync::watch::channel(root_observation(root, None, vec![]));
        let (tx, rx) = mpsc::unbounded_channel();
        let run = async {
            tx.send(ActorHostReadiness::ActorsObserved { actors })
                .unwrap();
            // Install the watch before completing with both queues nonempty.
            while read().root.is_none() {
                tokio::task::yield_now().await;
            }
            tx.send(ActorHostReadiness::RecoveryObserved {
                root,
                conversation_predecessor: Some(predecessor),
                unavailable: vec![],
            })
            .unwrap();
            tx.send(ActorHostReadiness::EmbeddedReady {
                root,
                address: "127.0.0.1:1234".parse().unwrap(),
            })
            .unwrap();
            actor_tx.send_replace(root_observation(root, Some(terminal.clone()), vec![]));
            7u8
        };
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            observe_host_run(&path, "run-1", 2, rx, run, || async {
                panic!("a stopped host must not refresh listener readiness")
            }),
        )
        .await
        .unwrap();
        assert_eq!(result, 7);
        let observed = read();
        assert_eq!(
            observed.recovered_actors,
            [RecoveredActorObservation {
                predecessor,
                actor: root
            }]
        );
        assert_eq!(
            observed.phase,
            RunPhase::Failed {
                error: terminal.summary.clone()
            }
        );
        let observed = observed.root.unwrap();
        assert_eq!(observed.actor, root);
        assert_eq!(observed.terminal, Some(terminal));
        assert_eq!(observed.readiness, RootReadiness::Awaiting);
    }

    #[tokio::test]
    async fn readiness_rechecks_generation_after_resource_observation() {
        use crate::actor_host::ActorHostReadiness;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let status = RunStatus::new(
            "run-1",
            directory.path(),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::Starting,
        )
        .at_generation(2);
        persist_status(&path, &status).unwrap();
        let root = ActorRef::first(exomonad_actor::ActorId(8));
        let (_actor_tx, actors) = tokio::sync::watch::channel(root_observation(root, None, vec![]));
        let (tx, rx) = mpsc::unbounded_channel();
        let observed = tokio::sync::Notify::new();
        let run = async {
            tx.send(ActorHostReadiness::ActorsObserved { actors })
                .unwrap();
            tx.send(ActorHostReadiness::EmbeddedReady {
                root,
                address: "127.0.0.1:1234".parse().unwrap(),
            })
            .unwrap();
            observed.notified().await;
        };
        let next = status.at_generation(3);
        tokio::time::timeout(
            Duration::from_secs(5),
            observe_host_run(&path, "run-1", 2, rx, run, || async {
                persist_status(&path, &next).unwrap();
                observed.notify_one();
                ResourceServiceObservation::default()
            }),
        )
        .await
        .unwrap();
        assert_eq!(read_retained_run_status(&path).unwrap().unwrap(), next);
    }

    #[test]
    fn conversation_transfer_is_generation_scoped_and_independent_of_readiness() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let phase = RunPhase::Recovering {
            stage: RecoveryStage::RestoringActors,
            restored_source: None,
        };
        let status = RunStatus::new(
            "run-1",
            directory.path(),
            "exomonad-work",
            test_agent_defaults(),
            phase.clone(),
        )
        .at_generation(4);
        persist_status(&path, &status).unwrap();
        let root = ActorRef::first(exomonad_actor::ActorId(8));
        let predecessor = ActorRef::first(exomonad_actor::ActorId(7));
        let other = ActorRef {
            id: predecessor.id,
            incarnation: exomonad_actor::Incarnation(2),
        };
        let publish = |run: &str, generation| {
            write_actor_recovery(&path, run, generation, root, Some(predecessor), vec![other])
                .unwrap()
        };
        let read = || decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        assert!(!publish("run-2", 4));
        assert!(!publish("run-1", 3));
        assert_eq!(read(), status);
        assert!(publish("run-1", 4));
        let observed = read();
        assert_eq!(observed.phase, phase);
        assert_eq!(observed.unavailable_actors, ["7-2"]);
        assert_eq!(
            observed.recovered_actors,
            [RecoveredActorObservation {
                predecessor,
                actor: root
            }]
        );
        write_coordination_failure(&path, "run-1", 4, None, &"startup interrupted").unwrap();
        assert_eq!(read().recovered_actors, observed.recovered_actors);
    }

    #[test]
    fn published_coordination_failure_preserves_generation_and_later_actor_updates() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let mut status = RunStatus::new(
            "run-1",
            directory.path(),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::EmbeddedReady {
                root_actor: root,
                browser_address: "127.0.0.1:1234".parse().unwrap(),
            },
        )
        .at_generation(2);
        let actor =
            serde_json::from_value::<harness::server::HostActorProjection>(serde_json::json!({
                "identity":{"run":"run-1","actor":"/root","incarnation":"1"},
                "parent":null,"kind":"model","lifecycle":"waiting",
                "modelConversation":"/root","modelHeadRequest":"retained-head",
            }))
            .unwrap();
        status.actors = Some(vec![actor.clone()]);
        status.unavailable_actors = vec!["9-1".into()];
        status.lost_state = recovery_lost_state(2);
        status.resource_service.healthy = Some(false);
        write_status(&path, &status).unwrap();
        let previous = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        write_coordination_failure(&path, "run-1", 2, None, &"coordination stopped").unwrap();
        let failed = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(failed.host_generation, 2);
        assert_eq!(failed.actors, previous.actors);
        assert_eq!(failed.unavailable_actors, previous.unavailable_actors);
        assert_eq!(failed.lost_state, previous.lost_state);
        assert_eq!(failed.resource_service, previous.resource_service);
        assert_eq!(failed.run_storage, previous.run_storage);
        assert!(matches!(failed.phase, RunPhase::Failed { .. }));
        let mut lost = actor;
        lost.lifecycle = harness::server::HostActorLifecycle::Lost;
        assert!(write_actor_observations(
            &path,
            "run-1",
            2,
            root_observation(root, None, vec![lost.clone()])
        )
        .unwrap());
        let latest = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(latest.actors, Some(vec![lost]));
        assert_eq!(latest.host_generation, 2);
        assert!(matches!(latest.phase, RunPhase::Failed { .. }));
        let retained = std::fs::read(&path).unwrap();
        assert!(!write_actor_observations(
            &path,
            "run-1",
            1,
            root_observation(root, None, Vec::new())
        )
        .unwrap());
        assert!(write_coordination_failure(&path, "run-1", 1, None, &"stale host").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), retained);
    }

    struct StartupTmux {
        socket: Option<String>,
        session: TmuxSession,
        directory: tempfile::TempDir,
    }

    impl Drop for StartupTmux {
        fn drop(&mut self) {
            #[allow(
                clippy::disallowed_methods,
                reason = "test owns this isolated tmux server"
            )]
            let mut command = std::process::Command::new("tmux");
            if let Some(socket) = &self.socket {
                command.args(["-L", socket, "kill-server"]);
            } else {
                command.args([
                    "kill-session",
                    "-t",
                    &format!("={}", self.session.name().as_str()),
                ]);
            }
            let _ = command.output();
        }
    }

    impl StartupTmux {
        async fn new() -> Self {
            Self::create(true).await
        }

        async fn create(isolated: bool) -> Self {
            let name = format!("exomonad-startup-{}", uuid::Uuid::new_v4().simple());
            let socket = isolated.then(|| name.clone());
            let session = match &socket {
                Some(socket) => TmuxSession::with_socket(&name, socket).unwrap(),
                None => TmuxSession::new(&name).unwrap(),
            };
            let fixture = Self {
                socket,
                session,
                directory: tempfile::tempdir().unwrap(),
            };
            fixture
                .session
                .create(&fixture.launch("Compiler", "sleep 60"))
                .await
                .unwrap();
            fixture
        }

        fn launch(&self, name: &str, script: &str) -> TmuxLaunch {
            TmuxLaunch {
                window_name: name.into(),
                cwd: self.directory.path().into(),
                program: "sh".into(),
                args: vec!["-c".into(), script.into()],
                environment: Default::default(),
                unset_environment: Default::default(),
            }
        }

        async fn host(&self, script: &str) -> TmuxPaneId {
            let pane = self
                .session
                .spawn_window(&self.launch("Host", script))
                .await
                .unwrap();
            retain_startup_pane(&self.session, &pane).await.unwrap();
            pane
        }

        fn status(&self, run: &str, generation: u64, phase: RunPhase) -> PathBuf {
            let path = self.directory.path().join("status.json");
            write_status(
                &path,
                &RunStatus::new(
                    run,
                    self.directory.path(),
                    self.session.name().as_str(),
                    test_agent_defaults(),
                    phase,
                )
                .at_generation(generation),
            )
            .unwrap();
            path
        }
    }

    #[tokio::test]
    async fn startup_observation_refreshes_terminal_and_root_selection_after_pane_await() {
        #[derive(Clone, Copy)]
        enum Refresh {
            Terminal,
            OtherRun,
            StaleGeneration,
            Missing,
            Malformed,
            Unreadable,
        }
        let pane = TmuxPaneId::parse("%1").unwrap();
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let terminal = exomonad_actor::ActorTerminal {
            kind: exomonad_actor::ActorExitKind::Failed,
            summary: "root preparation failed".into(),
            diagnostic: None,
        };
        for pane_failure in 0..3 {
            for refresh in [
                Refresh::Terminal,
                Refresh::OtherRun,
                Refresh::StaleGeneration,
                Refresh::Missing,
                Refresh::Malformed,
                Refresh::Unreadable,
            ] {
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("status.json");
                let initial = RunStatus::new(
                    "run-1",
                    directory.path(),
                    "test",
                    test_agent_defaults(),
                    RunPhase::Starting,
                )
                .at_generation(2);
                write_status(&path, &initial).unwrap();
                let failure = observe_startup(&path, "run-1", 2, &pane, async {
                    let mut published = initial;
                    published.replace_actor_observations(
                        2,
                        root_observation(root, Some(terminal.clone()), vec![]),
                    );
                    match refresh {
                        Refresh::Terminal => write_status(&path, &published).unwrap(),
                        Refresh::OtherRun => {
                            published.run_id = "other-run".into();
                            write_status(&path, &published).unwrap();
                        }
                        Refresh::StaleGeneration => {
                            published.host_generation = 1;
                            write_status(&path, &published).unwrap();
                        }
                        Refresh::Missing => std::fs::remove_file(&path).unwrap(),
                        Refresh::Malformed => std::fs::write(&path, b"not JSON").unwrap(),
                        Refresh::Unreadable => {
                            std::fs::remove_file(&path).unwrap();
                            std::fs::create_dir(&path).unwrap();
                        }
                    }
                    match pane_failure {
                        0 => Ok(Some(exomonad_node::TmuxPaneStatus {
                            dead: true,
                            exit_status: Some(37),
                        })),
                        1 => Ok(None),
                        _ => Err(exomonad_node::TmuxNodeError::Io {
                            operation: "test pane observation",
                            source: std::io::Error::other("original pane failure"),
                        }),
                    }
                })
                .await
                .unwrap_err();
                if matches!(refresh, Refresh::Terminal) {
                    assert!(
                        matches!(failure, HostCommandError::StartupRootTerminated { root: observed, terminal: retained } if observed == root && retained == terminal)
                    );
                } else {
                    match pane_failure {
                        0 => assert!(matches!(
                            failure,
                            HostCommandError::StartupHostExited {
                                exit_status: Some(37),
                                ..
                            }
                        )),
                        1 => assert!(matches!(
                            failure,
                            HostCommandError::StartupObservationLost { .. }
                        )),
                        _ => assert!(
                            matches!(failure, HostCommandError::StartupObservationFailed(error) if error.to_string().contains("original pane failure"))
                        ),
                    }
                }
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let mut initial = RunStatus::new(
            "run-1",
            directory.path(),
            "test",
            test_agent_defaults(),
            RunPhase::EmbeddedReady {
                root_actor: root,
                browser_address: "127.0.0.1:1234".parse().unwrap(),
            },
        )
        .at_generation(2);
        initial.replace_actor_observations(2, root_observation(root, None, vec![]));
        write_status(&path, &initial).unwrap();
        let next = ActorRef {
            incarnation: exomonad_actor::Incarnation(root.incarnation.0 + 1),
            ..root
        };
        let observed = observe_startup(&path, "run-1", 2, &pane, async {
            write_actor_observations(&path, "run-1", 2, root_observation(next, None, vec![]))
                .unwrap();
            Ok(Some(exomonad_node::TmuxPaneStatus {
                dead: false,
                exit_status: None,
            }))
        })
        .await
        .unwrap();
        assert!(
            observed.is_none(),
            "replacement while pane observation awaited invalidates old readiness"
        );
        assert_eq!(
            decode_run_status(&std::fs::read(&path).unwrap())
                .unwrap()
                .root
                .unwrap()
                .actor,
            next
        );
    }

    #[tokio::test]
    async fn startup_root_terminal_wins_over_dead_pane() {
        let fixture = StartupTmux::new().await;
        let pane = fixture
            .host("while [ ! -f exit-now ]; do sleep 0.01; done; exit 37")
            .await;
        let path = fixture.status("run-1", 2, RunPhase::Starting);
        let root = ActorRef::first(exomonad_actor::ActorId(7));
        let terminal = exomonad_actor::ActorTerminal {
            kind: exomonad_actor::ActorExitKind::Failed,
            summary: "root preparation failed: Missing.Authored.Module".into(),
            diagnostic: None,
        };
        write_actor_observations(
            &path,
            "run-1",
            2,
            root_observation(root, Some(terminal.clone()), vec![]),
        )
        .unwrap();
        std::fs::write(fixture.directory.path().join("exit-now"), b"").unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if fixture
                    .session
                    .pane_status(&pane)
                    .await
                    .unwrap()
                    .unwrap()
                    .dead
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let failure = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            2,
            Duration::from_secs(3),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&failure, HostCommandError::StartupRootTerminated { root: observed, terminal: retained } if *observed == root && *retained == terminal)
        );
        assert_eq!(failure.exit_code(), 1);
        // The same terminal from another run or an older host is not authoritative.
        let stale = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            3,
            Duration::from_secs(3),
        )
        .await
        .unwrap_err();
        assert!(matches!(stale, HostCommandError::StartupHostExited { .. }));
    }

    #[tokio::test]
    async fn startup_observer_detects_pregeneration_exit_with_compiler_alive() {
        let fixture = StartupTmux::new().await;
        let pane = fixture
            .host("while [ ! -f exit-now ]; do sleep 0.01; done; exit 37")
            .await;
        std::fs::write(fixture.directory.path().join("exit-now"), b"").unwrap();
        let started = tokio::time::Instant::now();
        let failure = wait_until_interactive(
            &fixture.session,
            &pane,
            &fixture.directory.path().join("status.json"),
            "run-1",
            1,
            Duration::from_secs(3),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                failure,
                HostCommandError::StartupHostExited {
                    exit_status: Some(37),
                    ..
                }
            ),
            "{failure:?}"
        );
        assert_eq!(failure.exit_code(), 1);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(fixture.session.exists().await.unwrap());
    }

    #[tokio::test]
    async fn startup_observer_lost_pane_does_not_claim_host_death() {
        let fixture = StartupTmux::new().await;
        let pane = fixture.host("sleep 60").await;
        let neighbor =
            TmuxSession::with_socket("neighbor", fixture.socket.as_deref().unwrap()).unwrap();
        let target = neighbor
            .create(&fixture.launch("Neighbor", "sleep 60"))
            .await
            .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "test moves its exact pane between isolated sessions"
        )]
        let moved = tokio::process::Command::new("tmux")
            .args([
                "-L",
                fixture.socket.as_deref().unwrap(),
                "move-pane",
                "-s",
                pane.as_str(),
                "-t",
                target.as_str(),
            ])
            .output()
            .await
            .unwrap();
        assert!(moved.status.success(), "{:?}", moved);
        assert!(!neighbor.pane_status(&pane).await.unwrap().unwrap().dead);
        let path = fixture.status(
            "run-1",
            1,
            RunPhase::Ready {
                root_actor: ActorRef::first(exomonad_actor::ActorId(7)),
                root_thread: "thread".into(),
            },
        );
        let failure = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            1,
            Duration::from_secs(3),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(failure, HostCommandError::StartupObservationLost { .. }),
            "{failure:?}"
        );
        assert_eq!(failure.exit_code(), 1);
        assert!(!neighbor.pane_status(&pane).await.unwrap().unwrap().dead);
    }

    #[tokio::test]
    async fn startup_observer_classifies_exit_before_retention_honestly() {
        let fixture = StartupTmux::new().await;
        let pane = fixture
            .session
            .spawn_window(&fixture.launch("Host", "exit 37"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while fixture.session.list_panes().await.unwrap().contains(&pane) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let failure = retain_startup_pane(&fixture.session, &pane)
            .await
            .unwrap_err();
        assert!(
            matches!(failure, HostCommandError::StartupObservationLost { .. }),
            "{failure:?}"
        );
        assert_eq!(failure.exit_code(), 1);
        assert!(fixture.session.exists().await.unwrap());
    }

    #[tokio::test]
    async fn startup_observer_fences_ready_and_failed_by_run_and_generation() {
        let fixture = StartupTmux::new().await;
        let pane = fixture.host("sleep 60").await;
        let ready = RunPhase::Ready {
            root_actor: ActorRef::first(exomonad_actor::ActorId(7)),
            root_thread: "thread".into(),
        };
        for (run, generation) in [("run-1", 1), ("another-run", 2)] {
            for phase in [
                ready.clone(),
                RunPhase::Failed {
                    error: "stale failure".into(),
                },
            ] {
                let path = fixture.status(run, generation, phase);
                let failure = wait_until_interactive(
                    &fixture.session,
                    &pane,
                    &path,
                    "run-1",
                    2,
                    Duration::from_millis(150),
                )
                .await
                .unwrap_err();
                assert!(
                    failure.to_string().contains("did not become interactive"),
                    "{failure:?}"
                );
            }
        }
        let path = fixture.status("run-1", 2, ready.clone());
        let observed = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            2,
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        assert_eq!(observed.host_generation, 2);
        assert_eq!(observed.phase, ready);
        let path = fixture.status(
            "run-1",
            2,
            RunPhase::Failed {
                error: "matching failure".into(),
            },
        );
        let failure = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            2,
            Duration::from_secs(3),
        )
        .await
        .unwrap_err();
        assert!(failure.to_string().contains("matching failure"));
    }

    #[tokio::test]
    async fn startup_observer_missing_status_waits_but_invalid_observation_fails() {
        let fixture = StartupTmux::new().await;
        let pane = fixture.host("sleep 60").await;
        let path = fixture.directory.path().join("status.json");
        let failure = wait_until_interactive(
            &fixture.session,
            &pane,
            &path,
            "run-1",
            1,
            Duration::from_millis(150),
        )
        .await
        .unwrap_err();
        assert!(failure.to_string().contains("did not become interactive"));
        for malformed in [false, true] {
            if malformed {
                std::fs::remove_dir(&path).unwrap();
                std::fs::write(&path, b"{}").unwrap();
            } else {
                std::fs::create_dir(&path).unwrap();
            }
            let failure = wait_until_interactive(
                &fixture.session,
                &pane,
                &path,
                "run-1",
                1,
                Duration::from_secs(3),
            )
            .await
            .unwrap_err();
            assert!(
                matches!(failure, HostCommandError::StartupObservationFailed(_)),
                "{failure:?}"
            );
        }
    }

    #[tokio::test]
    async fn startup_observer_cleanup_refusal_retains_release_stage_and_compiler() {
        // Production reconstructs this exact unique session on the default server.
        let fixture = StartupTmux::create(false).await;
        let diagnostic = fixture.host("sleep 60").await;
        let root = fixture.directory.path();
        let run_id = uuid::Uuid::new_v4().to_string();
        let compiler = compiler_service::CompilerService::issue(root).unwrap();
        let selection = std::fs::read(root.join("compiler-owner.json")).unwrap();
        // An issued epoch whose lock is missing cannot prove physical release.
        std::fs::write(
            root.join("host-incarnation.json"),
            br#"{"version":1,"last_incarnation":1}"#,
        )
        .unwrap();
        fixture.status(&run_id, 0, RunPhase::Starting);
        let coordinates = RunLaunchCoordinates {
            run_resources: None,
            version: RUN_LAUNCH_VERSION,
            run_id,
            workspace: root.into(),
            session: fixture.session.name().as_str().into(),
            agent: test_agent_defaults(),
        };
        let primary = HostCommandError::StartupObservationLost {
            pane: TmuxPaneId::parse("%999999").unwrap(),
        };
        let failure = settle_startup_failure(root, &coordinates, &compiler, primary).await;
        let HostCommandError::StartupSettlement(settlement) = failure else {
            panic!("missing settlement")
        };
        assert!(matches!(
            settlement.primary,
            HostCommandError::StartupObservationLost { .. }
        ));
        assert_eq!(
            settlement.cleanup.unwrap_err().stage,
            RunCleanupStage::HostRelease
        );
        assert!(settlement.status_publication.is_none());
        // This is retained compiler selection evidence, not a live compiler.
        assert_eq!(
            std::fs::read(root.join("compiler-owner.json")).unwrap(),
            selection
        );
        assert!(
            !fixture
                .session
                .pane_status(&diagnostic)
                .await
                .unwrap()
                .unwrap()
                .dead
        );
    }

    #[tokio::test]
    async fn startup_compiler_preparation_refusal_settles_issued_owner() {
        let fixture = StartupTmux::create(false).await;
        let diagnostic = fixture.host("sleep 60").await;
        let root = fixture.directory.path();
        let run_id = uuid::Uuid::new_v4().to_string();
        let compiler = compiler_service::CompilerService::issue(root).unwrap();
        let selection = std::fs::read(root.join("compiler-owner.json")).unwrap();
        fixture.status(&run_id, 0, RunPhase::Starting);
        let coordinates = RunLaunchCoordinates {
            run_resources: None,
            version: RUN_LAUNCH_VERSION,
            run_id,
            workspace: root.into(),
            session: fixture.session.name().as_str().into(),
            agent: test_agent_defaults(),
        };
        let failure = prepare_compiler_window(
            root,
            &coordinates,
            &compiler,
            "not-launched".into(),
            &root.join("compiler.sock"),
            &root.join("compiler.log"),
            &CompilerConfig::default(),
            &std::collections::BTreeMap::from([(
                "TIDEPOOL_TEST_TRACE_PROFILE".into(),
                "invalid-selected-profile".into(),
            )]),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.exit_code(), 1);
        let HostCommandError::StartupSettlement(settlement) = &failure else {
            panic!("launch preparation bypassed settlement: {failure:?}")
        };
        assert!(settlement
            .primary
            .to_string()
            .contains("invalid-selected-profile"));
        // No frontend was launched to confirm this fresh owner's retirement.
        // Missing retirement evidence remains a refusal, not invented success.
        assert_eq!(
            settlement.cleanup.as_ref().unwrap_err().stage,
            RunCleanupStage::CompilerRetirement
        );
        assert!(settlement.status_publication.is_none());
        assert_eq!(
            std::fs::read(root.join("compiler-owner.json")).unwrap(),
            selection
        );
        assert!(
            !fixture
                .session
                .pane_status(&diagnostic)
                .await
                .unwrap()
                .unwrap()
                .dead
        );
        let published =
            decode_run_status(&std::fs::read(root.join("status.json")).unwrap()).unwrap();
        assert_eq!(
            published.phase,
            RunPhase::Failed {
                error: failure.to_string()
            }
        );
    }

    #[tokio::test]
    async fn startup_settlement_preserves_primary_policy_with_successful_cleanup() {
        for permanent in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("status.json");
            write_status(
                &path,
                &RunStatus::new(
                    "run-1",
                    directory.path(),
                    "session",
                    test_agent_defaults(),
                    RunPhase::Starting,
                ),
            )
            .unwrap();
            let primary = if permanent {
                let coordinates = RunLaunchCoordinates {
                    run_resources: None,
                    version: RUN_LAUNCH_VERSION,
                    run_id: "run-1".into(),
                    workspace: directory.path().to_path_buf(),
                    session: "session".into(),
                    agent: test_agent_defaults(),
                };
                // Missing retained workspace inputs refuse before any launcher runs.
                launch_host_window(
                    &coordinates,
                    directory.path(),
                    Path::new("not-launched"),
                    &directory.path().join("compiler.sock"),
                    Default::default(),
                    &Default::default(),
                    &Default::default(),
                    &TmuxSession::new("session").unwrap(),
                )
                .await
                .unwrap_err()
            } else {
                HostCommandError::other(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "selected primary",
                ))
            };
            let owner = directory.path().join("compiler-owners/selected");
            let failure =
                publish_startup_settlement_failure(&path, "run-1", primary, Ok(()), owner.clone());
            assert_eq!(
                failure.exit_code(),
                if permanent { HOST_BOOT_REFUSAL_EXIT } else { 1 }
            );
            let HostCommandError::StartupSettlement(settlement) = &failure else {
                panic!("startup failure did not retain its settlement fields: {failure:?}");
            };
            assert_eq!(
                matches!(settlement.primary, HostCommandError::BootRefusal(_)),
                permanent
            );
            assert!(settlement.cleanup.is_ok());
            assert!(settlement.status_publication.is_none());
            assert_eq!(settlement.compiler_owner, owner);
            let published = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                published.phase,
                RunPhase::Failed {
                    error: failure.to_string()
                }
            );
        }
    }

    #[test]
    fn startup_settlement_retains_cleanup_and_publication_failures() {
        use std::os::unix::fs::PermissionsExt;
        #[derive(Debug, Clone, Copy)]
        enum PublicationFault {
            Read,
            Decode,
            Write,
        }
        for fault in [
            PublicationFault::Read,
            PublicationFault::Decode,
            PublicationFault::Write,
        ] {
            for permanent in [false, true] {
                for cleanup_failed in [false, true] {
                    let directory = tempfile::tempdir().unwrap();
                    let path = directory.path().join("status.json");
                    match fault {
                        PublicationFault::Read => {}
                        PublicationFault::Decode => std::fs::write(&path, b"{}").unwrap(),
                        PublicationFault::Write => {
                            write_status(
                                &path,
                                &RunStatus::new(
                                    "run-1",
                                    directory.path(),
                                    "session",
                                    test_agent_defaults(),
                                    RunPhase::Starting,
                                ),
                            )
                            .unwrap();
                            std::fs::set_permissions(
                                directory.path(),
                                std::fs::Permissions::from_mode(0o500),
                            )
                            .unwrap();
                        }
                    }
                    let cause =
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "selected primary");
                    let primary = if permanent {
                        HostCommandError::BootRefusal(boot_stage_refusal("runtime", cause))
                    } else {
                        HostCommandError::other(cause)
                    };
                    let cleanup = if cleanup_failed {
                        Err(RunCleanupFailure {
                            additional_failures: Vec::new(),
                            host_shutdown_receipt: None,
                            stage: RunCleanupStage::CompilerRetirement,
                            confirmed_stages: Vec::new(),
                            compiler_owner: PathBuf::from("/retained/compiler-owner"),
                            source: std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "selected cleanup",
                            )
                            .into(),
                        })
                    } else {
                        Ok(())
                    };
                    let owner = directory.path().join("compiler-owners/selected");
                    let failure = publish_startup_settlement_failure(
                        &path,
                        "run-1",
                        primary,
                        cleanup,
                        owner.clone(),
                    );
                    std::fs::set_permissions(
                        directory.path(),
                        std::fs::Permissions::from_mode(0o700),
                    )
                    .unwrap();
                    assert_eq!(
                        failure.exit_code(),
                        if permanent { HOST_BOOT_REFUSAL_EXIT } else { 1 }
                    );
                    let HostCommandError::StartupSettlement(settlement) = &failure else {
                        panic!("startup failure did not retain its settlement fields: {failure:?}");
                    };
                    assert_eq!(
                        matches!(settlement.primary, HostCommandError::BootRefusal(_)),
                        permanent
                    );
                    assert!(
                        settlement.status_publication.is_some(),
                        "missing {fault:?} failure"
                    );
                    assert_eq!(settlement.compiler_owner, owner);
                    match &settlement.cleanup {
                        Ok(()) => assert!(!cleanup_failed),
                        Err(cleanup) => {
                            assert!(cleanup_failed);
                            assert_eq!(cleanup.stage, RunCleanupStage::CompilerRetirement);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn startup_failure_preserves_recovered_generation_and_observations() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.json");
        let predecessor = ActorRef::first(exomonad_actor::ActorId(7));
        let successor = ActorRef {
            id: predecessor.id,
            incarnation: exomonad_actor::Incarnation(2),
        };
        let mut status = RunStatus::new(
            "run-1",
            directory.path(),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::Recovering {
                stage: RecoveryStage::RestoringActors,
                restored_source: Some("accepted-source".into()),
            },
        )
        .at_generation(2);
        status.actors = Some(vec![serde_json::from_value(serde_json::json!({
            "identity":{"run":"run-1","actor":"/root","incarnation":"2"},
            "parent":null,"kind":"model","lifecycle":"waiting","modelConversation":"/root"
        }))
        .unwrap()]);
        status.unavailable_actors = vec!["9-1".into()];
        status.recovered_actors = vec![RecoveredActorObservation {
            predecessor,
            actor: successor,
        }];
        status.lost_state = recovery_lost_state(2);
        status.resource_service.healthy = Some(false);
        status.run_storage.bytes = 42;
        write_status(&path, &status).unwrap();
        let mut expected = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        let failure = publish_startup_settlement_failure(
            &path,
            "run-1",
            HostCommandError::BootRefusal(boot_refusal("selected primary")),
            Err(RunCleanupFailure {
                additional_failures: Vec::new(),
                host_shutdown_receipt: None,
                stage: RunCleanupStage::HostRelease,
                confirmed_stages: Vec::new(),
                compiler_owner: PathBuf::from("/retained/compiler-owner"),
                source: std::io::Error::new(std::io::ErrorKind::WouldBlock, "retained owner")
                    .into(),
            }),
            directory.path().join("compiler-owners/selected"),
        );
        assert_eq!(failure.exit_code(), HOST_BOOT_REFUSAL_EXIT);
        expected.phase = RunPhase::Failed {
            error: failure.to_string(),
        };
        let observed = decode_run_status(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(observed).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        let retained = std::fs::read(&path).unwrap();
        assert!(write_startup_failure(&path, "different-run", &"wrong run").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), retained);
    }

    #[test]
    fn recovery_status_retains_lost_actor_and_resource_evidence() {
        let predecessor = ActorRef::first(exomonad_actor::ActorId(7));
        let actor = ActorRef {
            id: predecessor.id,
            incarnation: exomonad_actor::Incarnation(2),
        };
        let mut status = RunStatus::new(
            "run-1",
            Path::new("/tmp/work"),
            "exomonad-work",
            test_agent_defaults(),
            RunPhase::Recovering {
                stage: RecoveryStage::RestoringActors,
                restored_source: Some("source-revision".into()),
            },
        )
        .at_generation(2);
        status.recovered_actors = vec![RecoveredActorObservation { predecessor, actor }];
        status.lost_state = recovery_lost_state(2);
        status.resource_service = ResourceServiceObservation {
            healthy: Some(true),
            resources: Some(
                exomonad_node::command_resources::CommandResourceObservation {
                    active: 2,
                    historical: 9,
                    retained_allocations: 1,
                    cleanup_failures: 1,
                    ..Default::default()
                },
            ),
            detail: None,
        };

        let decoded = decode_run_status(&serde_json::to_vec(&status).unwrap()).unwrap();
        assert_eq!(decoded, status);
        assert_eq!(decoded.lost_state.len(), 4);
        let resources = decoded.resource_service.resources.unwrap();
        assert_eq!((resources.active, resources.historical), (2, 9));
        assert_eq!(
            (resources.retained_allocations, resources.cleanup_failures),
            (1, 1)
        );
    }

    #[test]
    fn run_storage_observation_is_bounded_and_does_not_follow_symlinks() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("one"), b"1234").unwrap();
        std::fs::create_dir(root.path().join("nested")).unwrap();
        std::fs::write(root.path().join("nested/two"), b"12").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.path(), root.path().join("loop")).unwrap();

        let complete = observe_storage(root.path(), 16);
        assert_eq!(complete.bytes, 6);
        assert!(!complete.truncated);
        let bounded = observe_storage(root.path(), 2);
        assert!(bounded.truncated);
        assert_eq!(bounded.entries, 2);
    }

    mod measurements {
        use super::*;

        #[test]
        #[ignore = "measurement harness; run explicitly at integration boundaries"]
        fn run_storage_observation_measurement() {
            let root = tempfile::tempdir().unwrap();
            for ordinal in 0..8_000 {
                std::fs::write(root.path().join(format!("entry-{ordinal}")), b"12345678").unwrap();
            }
            let iterations = 100_u128;
            let started = std::time::Instant::now();
            let mut observation = BoundedStorageObservation::default();
            for _ in 0..iterations {
                observation = observe_storage(root.path(), 8_192);
            }
            eprintln!(
                "run_storage entries={} bytes={} sample_micros={}",
                observation.entries,
                observation.bytes,
                started.elapsed().as_micros() / iterations,
            );
            assert!(!observation.truncated);
        }
    }

    #[test]
    fn pane_environment_preserves_explicit_structured_trace_filter() {
        let selected = std::collections::BTreeMap::from([
            (
                "EXOMONAD_TRACE".to_owned(),
                "info,tidepool_toolchain::module_candidates=debug".to_owned(),
            ),
            ("RUST_LOG".to_owned(), "warn".to_owned()),
            (
                "TIDEPOOL_OWNERSHIP_CENSUS_ROWS".to_owned(),
                "4096".to_owned(),
            ),
            ("TIDEPOOL_TIMING".to_owned(), "1".to_owned()),
            ("TIDEPOOL_KEEP_TEST_LOGS".to_owned(), "1".to_owned()),
            (
                "TIDEPOOL_TEST_ARTIFACT_ROOT".to_owned(),
                "/tmp/owned-compiler-evidence".to_owned(),
            ),
        ]);
        assert_eq!(
            pane_environment_from(|name| selected.get(name).cloned()),
            selected
        );
        let unset = pane_environment_from(|_| None);
        assert!(!unset.contains_key("EXOMONAD_TRACE"));
        assert!(!unset.contains_key("TIDEPOOL_OWNERSHIP_CENSUS_ROWS"));
        assert!(deployment_environment_unsets(&unset).contains("TIDEPOOL_OWNERSHIP_CENSUS_ROWS"));
    }

    #[test]
    fn pane_environment_preserves_explicit_compiler_diagnostic_scope() {
        let selected = std::collections::BTreeMap::from([
            ("TIDEPOOL_TEST_DIAGNOSTIC_SCOPE".to_owned(), "1".to_owned()),
            (
                "TIDEPOOL_TEST_COMPILER_DIAGNOSTICS".to_owned(),
                "off".to_owned(),
            ),
            (
                "TIDEPOOL_TEST_ARTIFACT_ROOT".to_owned(),
                "/tmp/owned-compiler-evidence".to_owned(),
            ),
        ]);
        assert_eq!(
            pane_environment_from(|name| selected.get(name).cloned()),
            selected
        );
        let unset = pane_environment_from(|name| {
            (name == "TIDEPOOL_TEST_ARTIFACT_ROOT")
                .then(|| "/tmp/owned-compiler-evidence".to_owned())
        });
        assert!(!unset.contains_key("TIDEPOOL_TEST_DIAGNOSTIC_SCOPE"));
        assert!(!unset.contains_key("TIDEPOOL_TEST_COMPILER_DIAGNOSTICS"));
        assert_eq!(
            unset.get("TIDEPOOL_TEST_ARTIFACT_ROOT").map(String::as_str),
            Some("/tmp/owned-compiler-evidence")
        );
        assert!(pane_environment_from(|_| None).is_empty());
    }

    #[test]
    fn host_credentials_follow_selected_catalog_and_clear_absent_tmux_values() {
        let config: model_catalog::InferenceConfig = serde_json::from_value(serde_json::json!({
            "profile": "work",
            "providers": {
                "present": {"backend": "deepseek", "credential_env": "CUSTOM_PROVIDER_KEY"},
                "absent": {"backend": "deepseek", "credential_env": "DEEPSEEK_API_KEY"},
                "excluded": {"backend": "deepseek", "credential_env": "EXCLUDED_KEY"}
            },
            "models": {
                "primary": {"provider": "present", "model": "deepseek-flash", "effort": "high"},
                "other": {"provider": "absent", "model": "deepseek-pro", "effort": "high"},
                "excluded": {"provider": "excluded", "model": "deepseek-flash", "effort": "high"}
            },
            "profiles": {"work": {"default": "primary", "allowed": ["primary", "other"]}}
        }))
        .unwrap();
        let catalog = config.resolve().unwrap();
        let (environment, unset) =
            provider_credential_environment_from(Some(&catalog), |name| match name {
                "CUSTOM_PROVIDER_KEY" => Some("test-current-secret".into()),
                "DEEPSEEK_API_KEY" => None,
                other => panic!("read unselected credential {other}"),
            });
        assert_eq!(
            environment,
            std::collections::BTreeMap::from([(
                "CUSTOM_PROVIDER_KEY".into(),
                "test-current-secret".into()
            )])
        );
        assert_eq!(
            unset,
            std::collections::BTreeSet::from(["DEEPSEEK_API_KEY".into()])
        );
        let mut tmux = std::collections::BTreeMap::from([
            ("CUSTOM_PROVIDER_KEY".into(), "stale-present".into()),
            ("DEEPSEEK_API_KEY".into(), "stale-absent".into()),
        ]);
        tmux.retain(|name, _| !unset.contains(name));
        tmux.extend(environment);
        assert_eq!(
            tmux.get("CUSTOM_PROVIDER_KEY").map(String::as_str),
            Some("test-current-secret")
        );
        assert!(!tmux.contains_key("DEEPSEEK_API_KEY"));
        assert!(!serde_json::to_string(&config)
            .unwrap()
            .contains("test-current-secret"));
        let (empty, absent) = provider_credential_environment_from(None, |_| panic!("no catalog"));
        assert!(empty.is_empty() && absent.is_empty());
    }

    #[test]
    fn runtime_environment_comes_from_retained_selection_and_clears_absent_tmux_values() {
        let ambient = std::collections::BTreeMap::from([
            ("TIDEPOOL_EXTRACT".to_owned(), "/caller/compiler".to_owned()),
            (
                "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG".to_owned(),
                "/caller/source".to_owned(),
            ),
            (
                "EXOMONAD_EMBEDDED_ASSET_ROOT".to_owned(),
                "/caller/assets".to_owned(),
            ),
        ]);
        let mut environment = pane_environment_from(|name| ambient.get(name).cloned());
        assert!(environment.is_empty());
        let selected = std::collections::BTreeMap::from([
            (
                "TIDEPOOL_EXTRACT".to_owned(),
                "/run/bin/compiler".to_owned(),
            ),
            (
                "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG".to_owned(),
                "/run/compiler-service/source".to_owned(),
            ),
        ]);
        environment.extend(selected.clone());
        let unset = deployment_environment_unsets(&environment);
        assert!(unset.contains("EXOMONAD_EMBEDDED_ASSET_ROOT"));
        assert!(!unset.contains("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"));
        let mut tmux = ambient;
        tmux.retain(|key, _| !unset.contains(key));
        tmux.extend(environment);
        assert_eq!(tmux, selected);

        let poisoned = tidepool_extract_cmd::fresh_compiler_owner_environment_keys()
            .map(|name| (name.to_owned(), "predecessor".to_owned()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let launch = compiler_daemon_launch(
            Path::new("/tmp/workspace"),
            Path::new("/tmp/compiler.sock"),
            Path::new("/tmp/compiler-owner"),
            "/tmp/compiler".into(),
            "run",
            Path::new("/tmp/compiler.log"),
            &CompilerConfig::default(),
            &selected,
        )
        .unwrap();
        let mut inherited = poisoned;
        inherited.retain(|name, _| !launch.unset_environment.contains(name));
        assert!(
            inherited.is_empty(),
            "fresh compiler launch must clear every inherited ownership coordinate"
        );
        assert!(
            tidepool_extract_cmd::fresh_compiler_owner_environment_keys()
                .all(|name| !launch.environment.contains_key(name))
        );
        let socket = Path::new("/tmp/compiler.sock");
        let host = host_environment(socket);
        assert!(
            !deployment_environment_unsets(&host).contains(tidepool_extract_cmd::DAEMON_SOCKET_ENV),
            "the host's selected daemon socket remains legitimate"
        );
    }

    #[test]
    fn transaction_gc_diagnostic_is_forwarded_only_when_selected() {
        let key = "TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC";
        let selected = pane_environment_from(|name| (name == key).then(|| "1".into()));
        assert_eq!(selected.get(key).map(String::as_str), Some("1"));
        assert!(!deployment_environment_unsets(&selected).contains(key));

        let absent = pane_environment_from(|_| None);
        assert!(!absent.contains_key(key));
        assert!(deployment_environment_unsets(&absent).contains(key));
    }

    #[test]
    fn compiler_daemon_full_capture_is_explicit_and_survives_recovery_selection() {
        let selected = std::collections::BTreeMap::from([
            ("TIDEPOOL_TEST_TRACE_PROFILE".into(), "full".into()),
            ("TIDEPOOL_TIMING".into(), "0".into()),
            ("TIDEPOOL_LOG".into(), "trace".into()),
        ]);
        let launch = compiler_daemon_launch(
            Path::new("/tmp/workspace"),
            Path::new("/tmp/compiler.sock"),
            Path::new("/tmp/compiler-owner"),
            "/tmp/compiler".into(),
            "run",
            Path::new("/tmp/compiler.log"),
            &CompilerConfig::default(),
            &selected,
        )
        .unwrap();
        assert_eq!(launch.environment["TIDEPOOL_TEST_TRACE_PROFILE"], "full");
        assert_eq!(launch.environment["TIDEPOOL_TIMING"], "1");
        assert_eq!(launch.environment["TIDEPOOL_TIMING_SUMMARY"], "1");
        assert_eq!(launch.environment["TIDEPOOL_LOG"], "trace");
        let explicit = std::collections::BTreeMap::from([
            ("TIDEPOOL_TEST_TRACE_PROFILE".into(), "full".into()),
            ("TIDEPOOL_TIMING".into(), "0".into()),
            ("TIDEPOOL_LOG".into(), "debug".into()),
        ]);
        let explicit_launch = compiler_daemon_launch(
            Path::new("/tmp/workspace"),
            Path::new("/tmp/compiler.sock"),
            Path::new("/tmp/compiler-owner"),
            "/tmp/compiler".into(),
            "run",
            Path::new("/tmp/compiler.log"),
            &CompilerConfig::default(),
            &explicit,
        )
        .unwrap();
        assert_eq!(explicit_launch.environment["TIDEPOOL_LOG"], "debug");
        let invalid = std::collections::BTreeMap::from([(
            "TIDEPOOL_TEST_TRACE_PROFILE".into(),
            "unknown".into(),
        )]);
        assert!(compiler_daemon_launch(
            Path::new("/tmp/workspace"),
            Path::new("/tmp/compiler.sock"),
            Path::new("/tmp/compiler-owner"),
            "/tmp/compiler".into(),
            "run",
            Path::new("/tmp/compiler.log"),
            &CompilerConfig::default(),
            &invalid,
        )
        .is_err());
    }

    #[test]
    fn compiler_daemon_is_tmux_owned_and_only_the_host_receives_its_socket() {
        let workspace = Path::new("/tmp/workspace");
        let socket = Path::new("/tmp/run/compiler.sock");
        let log_path = Path::new("/tmp/workspace/.exomonad/logs/run-1-compiler.log");
        let launch = compiler_daemon_launch(
            workspace,
            socket,
            Path::new("/tmp/run/compiler-owners/selected"),
            "/tmp/tidepool-extract".into(),
            "run-1",
            log_path,
            &CompilerConfig::default(),
            &std::collections::BTreeMap::from([(
                "TIDEPOOL_TEST_TRACE_PROFILE".into(),
                "minimal".into(),
            )]),
        )
        .unwrap();

        assert_eq!(
            launch
                .environment
                .get("TIDEPOOL_TIMING")
                .map(String::as_str),
            Some("0")
        );
        assert!(launch
            .unset_environment
            .is_disjoint(&launch.environment.keys().cloned().collect()));
        assert_eq!(launch.window_name, "Compiler");
        assert_eq!(launch.cwd, workspace);
        assert_eq!(launch.program, "/tmp/tidepool-extract");
        assert_eq!(
            launch.args,
            [
                "--owned-daemon-serve",
                "/tmp/run/compiler-owners/selected",
                "--socket",
                "/tmp/run/compiler.sock",
                "--persistent",
                "--workers",
                "1",
                "--rss-ceiling-mb",
                "7168",
                "--run-id",
                "run-1",
                "--log-path",
                "/tmp/workspace/.exomonad/logs/run-1-compiler.log"
            ]
        );
        let configured: ExomonadConfig = toml::from_str(
            "[defaults]\nmodel = \"test\"\n[compiler]\nworkers = 2\nlanes = 3\nrss_ceiling_mb = 10240\nforeground_jobs = 8\n",
        )
        .unwrap();
        let configured_launch = compiler_daemon_launch(
            workspace,
            socket,
            Path::new("/tmp/run/compiler-owners/selected"),
            "/tmp/tidepool-extract".into(),
            "run-1",
            log_path,
            &configured.compiler,
            &std::collections::BTreeMap::from([
                ("TIDEPOOL_TIMING".to_owned(), "0".to_owned()),
                (
                    tidepool_toolchain::toolchain::ENV_COMPILER_DEPLOYMENT.to_owned(),
                    "/bundle/compiler.json".to_owned(),
                ),
            ]),
        )
        .unwrap();
        assert_eq!(
            configured_launch
                .environment
                .get("TIDEPOOL_TIMING")
                .map(String::as_str),
            Some("0")
        );
        assert_eq!(
            configured_launch
                .environment
                .get(tidepool_toolchain::toolchain::ENV_COMPILER_DEPLOYMENT)
                .map(String::as_str),
            Some("/bundle/compiler.json")
        );
        assert!(configured_launch
            .unset_environment
            .is_disjoint(&configured_launch.environment.keys().cloned().collect()));
        assert!(configured_launch
            .args
            .windows(2)
            .any(|pair| pair == ["--workers", "2"]));
        assert!(configured_launch
            .args
            .windows(2)
            .any(|pair| pair == ["--lanes", "3"]));
        assert!(configured_launch
            .args
            .windows(2)
            .any(|pair| pair == ["--rss-ceiling-mb", "10240"]));
        assert!(configured_launch
            .args
            .windows(2)
            .any(|pair| pair == ["--foreground-jobs", "8"]));
        for setting in [
            "workers = 0",
            "lanes = 0",
            "rss_ceiling_mb = 0",
            "foreground_jobs = 0",
            "lanes = 4294967296",
            "foreground_jobs = 4294967296",
            "unknown = 2",
        ] {
            assert!(toml::from_str::<ExomonadConfig>(&format!(
                "[defaults]\nmodel = \"test\"\n[compiler]\n{setting}\n"
            ))
            .is_err());
        }
        assert!(!launch
            .environment
            .contains_key(tidepool_extract_cmd::DAEMON_SOCKET_ENV));
        assert_eq!(
            host_environment(socket)
                .get(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
                .map(String::as_str),
            Some("/tmp/run/compiler.sock")
        );
    }

    #[tokio::test]
    async fn compiler_owner_can_follow_fully_settled_worker_replacement_failure() {
        use std::os::unix::fs::PermissionsExt;
        use tidepool_extract_cmd as compiler;
        use tidepool_toolchain::toolchain::CompilerDeploymentConfiguration;

        let root = tempfile::tempdir_in("/tmp").unwrap();
        let run = root.path();
        let socket = run.join("compiler.sock");
        let frontend = std::env::var_os("TIDEPOOL_EXTRACT").unwrap();
        let worker = run.join("worker");
        std::fs::copy(
            std::env::var_os("TIDEPOOL_EXTRACT_WORKER").unwrap(),
            &worker,
        )
        .unwrap();
        let deployment = CompilerDeploymentConfiguration::from_env().unwrap();
        let source = run.join("OwnerRecovery.hs");
        let mut prior = None;
        for (first, value) in [(true, 41), (false, 42)] {
            let service = compiler_service::CompilerService::issue(run).unwrap();
            std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut command = compiler::compiler_process_command(&frontend);
            for key in compiler::fresh_compiler_owner_environment_keys() {
                command.env_remove(key);
            }
            command.env("TIDEPOOL_EXTRACT_WORKER", &worker).args(
                compiler::owned_daemon_serve_arguments(
                    service.owner(),
                    &socket,
                    &run.join(format!("{value}.log")),
                    "owner-recovery",
                    1,
                    Some(if first {
                        1
                    } else {
                        compiler::SESSION_WORKER_RSS_CEILING_MB
                    }),
                    compiler::CompilerJobAllowances {
                        lanes: std::num::NonZeroU32::new(2),
                        ..Default::default()
                    },
                ),
            );
            let mut child = tokio::process::Command::from(command)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            service.wait_ready(&deployment).await.unwrap();
            let live = compiler::read_owned_compiler_service_report(service.owner()).unwrap();
            assert!(service.can_reuse(&deployment).unwrap());
            if let Some(previous) = &prior {
                assert!(!live.same_service_as(previous));
            }
            if first {
                // The one-MiB RSS ceiling forces rotation after END. Only the
                // replacement exec of this private worker inode will fail.
                std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            std::fs::write(
                &source,
                format!("module OwnerRecovery where\nimport Tidepool.Prelude\nresult :: Int\nresult = {value}\n"),
            ).unwrap();
            let products = run.join(format!("products-{value}"));
            let output = tokio::process::Command::new(&frontend)
                .arg("--connect")
                .arg(&socket)
                .arg(&source)
                .arg("--output-dir")
                .arg(&products)
                .args(["--target", "result", "--include"])
                .arg(std::env::var_os("TIDEPOOL_PRELUDE_DIR").unwrap())
                .kill_on_drop(true)
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(products.join("result.prepared.cbor").is_file());
            if !first {
                assert_eq!(
                    service.stop().await.unwrap(),
                    compiler::CompilerServiceRetirement::Successful
                );
            }
            let status = tokio::time::timeout(Duration::from_secs(45), child.wait())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status.success(), !first);
            let terminal = compiler::read_owned_compiler_service_report(service.owner()).unwrap();
            assert!(live.same_service_as(&terminal));
            assert!(terminal.is_finished());
            assert_eq!(terminal.is_retired_successfully(), !first);
            assert!(!socket.try_exists().unwrap());
            if first {
                let mut cleanup = RunCleanupLedger::default();
                assert!(cleanup.record_compiler(service.stop().await));
                let failure = cleanup.finish(service.owner()).unwrap_err();
                assert_eq!(failure.stage, RunCleanupStage::CompilerService);
                assert_eq!(
                    failure.confirmed_stages,
                    [RunCleanupStage::CompilerRetirement]
                );
            }
            assert!(!service.can_reuse(&deployment).unwrap(), "{terminal:?}");
            prior = Some(terminal);
        }
    }

    #[tokio::test]
    #[ignore = "requires the declared rooted compiler and isolated tmux resources"]
    async fn fresh_compiler_owner_clears_poisoned_tmux_coordinates_and_keeps_strict_refusal() {
        struct Server(String);
        impl Drop for Server {
            fn drop(&mut self) {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "this test owns its dedicated tmux server"
                )]
                let _ = std::process::Command::new("tmux")
                    .args(["-L", &self.0, "kill-server"])
                    .output();
            }
        }
        let server = Server(format!(
            "compiler-owner-env-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let tmux = TmuxSession::with_socket("compiler-owner-environment", &server.0).unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let evidence = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| temporary.path().to_path_buf())
            .join("compiler-owner-environment");
        std::fs::create_dir(&evidence).unwrap();
        let shell = std::env::var("TIDEPOOL_TEST_BASH").expect("declared test shell");
        tmux.create(&TmuxLaunch {
            window_name: "keeper".into(),
            cwd: temporary.path().into(),
            program: shell,
            args: vec!["-c".into(), "read -r ignored".into()],
            environment: Default::default(),
            unset_environment: Default::default(),
        })
        .await
        .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "controlled mutations of this test's dedicated tmux server"
        )]
        async fn configure_server(server: &str, arguments: &[&str]) {
            let output = tokio::process::Command::new("tmux")
                .args(["-L", server])
                .args(arguments)
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        configure_server(&server.0, &["set-option", "-g", "remain-on-exit", "on"]).await;
        let rejected =
            tidepool_extract_cmd::fresh_compiler_owner_environment_keys().collect::<Vec<_>>();
        for name in &rejected {
            configure_server(
                &server.0,
                &["set-environment", "-g", name, "predecessor-coordinate"],
            )
            .await;
        }
        let selected = runtime_inputs::environment_names()
            .filter_map(|name| {
                std::env::var(name)
                    .ok()
                    .map(|value| (name.to_owned(), value))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let frontend = selected.get("TIDEPOOL_EXTRACT").expect("declared frontend");
        let owner = evidence.join("owner");
        let socket = temporary.path().join("compiler.sock");
        let launch = compiler_daemon_launch(
            temporary.path(),
            &socket,
            &owner,
            frontend.clone(),
            "poisoned-tmux-control",
            &evidence.join("compiler.log"),
            &CompilerConfig::default(),
            &selected,
        )
        .unwrap();
        let pane = tmux.spawn_window(&launch).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        let live = loop {
            match tidepool_extract_cmd::read_owned_compiler_service_report(&owner) {
                Ok(report) if report.is_ready() => break report,
                Ok(report) => assert!(!report.is_finished(), "owner failed: {report:?}"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("owner observation failed: {error}"),
            }
            assert!(
                tmux.pane_status(&pane)
                    .await
                    .unwrap()
                    .is_some_and(|status| !status.dead),
                "fresh owner refused: {}",
                tmux.capture_pane(&pane, 80).await.unwrap_or_default()
            );
            assert!(
                tokio::time::Instant::now() < deadline,
                "fresh owner readiness expired"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let endpoint = tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap();
        assert!(live.matches_endpoint(&endpoint));
        assert!(
            endpoint.package_source_association().is_some(),
            "actual worker boot must retain rooted source authority"
        );
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(owner.join("owned-service.json")).unwrap())
                .unwrap();
        let daemon_pid = raw["daemon_pid"].as_u64().unwrap();
        let process = std::fs::read_to_string(format!("/proc/{daemon_pid}/status")).unwrap();
        let parent: u32 = process
            .lines()
            .find_map(|line| line.strip_prefix("PPid:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let actual_environment = std::fs::read(format!("/proc/{parent}/environ"))
            .unwrap()
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let (key, value) =
                    entry.split_at(entry.iter().position(|byte| *byte == b'=').unwrap());
                (
                    String::from_utf8(key.to_vec()).unwrap(),
                    value[1..].to_vec(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        for name in &rejected {
            assert!(
                !actual_environment.contains_key(*name),
                "fresh frontend inherited {name}"
            );
        }
        for name in [
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256",
        ] {
            assert_eq!(
                actual_environment[name],
                selected[name].as_bytes(),
                "retained declaration must survive reset"
            );
        }
        tidepool_extract_cmd::request_owned_compiler_service_stop(&live).unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        loop {
            let report = tidepool_extract_cmd::read_owned_compiler_service_report(&owner).unwrap();
            assert!(live.same_service_as(&report));
            if report.is_finished() {
                assert!(report.is_retired_successfully(), "{report:?}");
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "exact compiler retirement expired"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let refused_owner = evidence.join("bypassed-owner");
        let mut bypass = compiler_daemon_launch(
            temporary.path(),
            &socket,
            &refused_owner,
            frontend.clone(),
            "bypass-control",
            &evidence.join("bypass.log"),
            &CompilerConfig::default(),
            &selected,
        )
        .unwrap();
        bypass.window_name = "bypass".into();
        bypass
            .unset_environment
            .retain(|name| !rejected.contains(&name.as_str()));
        let refused_pane = tmux.spawn_window(&bypass).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let status = tmux
                .pane_status(&refused_pane)
                .await
                .unwrap()
                .expect("retained bypass pane");
            if status.dead {
                assert_eq!(status.exit_status, Some(2));
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "bypass was not refused"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let refusal = tmux.capture_pane(&refused_pane, 40).await.unwrap();
        std::fs::write(evidence.join("bypass-refusal.txt"), &refusal).unwrap();
        assert!(refusal.contains("refuses inherited"), "{refusal}");
        assert!(
            !refused_owner.exists(),
            "bypass cannot issue an owner or acquire source roots"
        );
        tmux.kill().await.unwrap();
    }

    #[test]
    fn launch_coordinates_refuse_wrong_identity_and_legacy_runs() {
        let root = tempfile::tempdir().unwrap();
        assert!(RunLaunchCoordinates::read(root.path(), "run").is_err());
        let selected = RunLaunchCoordinates {
            run_resources: None,
            version: RUN_LAUNCH_VERSION,
            run_id: "run".into(),
            workspace: PathBuf::from("/workspace"),
            session: "session".into(),
            agent: ExomonadAgentDefaults {
                model: Model::for_backend(Backend::OpenAIPlan, "test"),
                reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
                    exomonad_actor::OpenAIReasoning::OpenAIMedium,
                ),
            },
        };
        selected.publish(root.path()).unwrap();
        assert_eq!(
            RunLaunchCoordinates::read(root.path(), "run").unwrap(),
            selected
        );
        assert!(RunLaunchCoordinates::read(root.path(), "different").is_err());
        assert!(selected.publish(root.path()).is_err());
    }

    #[test]
    fn retained_launch_selection_preserves_legacy_openai_without_rewriting() {
        let root = tempfile::tempdir().unwrap();
        let bytes = br#"{"version":1,"run_id":"run","workspace":"/workspace","session":"session","agent":{"model":"gpt-6-luna","effort":"high"}}"#;
        std::fs::write(root.path().join("launch.json"), bytes).unwrap();
        let retained = RunLaunchCoordinates::read(root.path(), "run").unwrap();
        assert_eq!(
            retained.agent.model,
            Model::for_backend(Backend::OpenAIPlan, "gpt-6-luna")
        );
        assert_eq!(
            retained.agent.reasoning,
            Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAIHigh)
        );
        assert_ne!(retained.agent, ExomonadAgentDefaults::deepseek_default());
        assert!(
            retained.run_resources.is_none(),
            "historical launches remain ordinary"
        );
        assert_eq!(
            std::fs::read(root.path().join("launch.json")).unwrap(),
            bytes
        );
        assert!(retained.publish(root.path()).is_err());
    }

    #[test]
    fn resource_observation_failure_keeps_prior_evidence_and_failure_distinctions() {
        let root = tempfile::tempdir().unwrap();
        retain_run_resource_observation(
            root.path(),
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing cgroup",
            )),
        )
        .unwrap();
        let first: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join("run-resource-observation.json")).unwrap(),
        )
        .unwrap();
        let first_path = root.path().join(first["path"].as_str().unwrap());
        let first_bytes = std::fs::read(&first_path).unwrap();
        let first_evidence: serde_json::Value = serde_json::from_slice(&first_bytes).unwrap();
        assert_eq!(first_evidence["outcome"], "unavailable");
        assert_eq!(first_evidence["kind"], "missing");
        retain_run_resource_observation(
            root.path(),
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "inaccessible cgroup",
            )),
        )
        .unwrap();
        let second: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join("run-resource-observation.json")).unwrap(),
        )
        .unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first_path).unwrap(), first_bytes);
        let evidence: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join(second["path"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
        assert_eq!(evidence["kind"], "inaccessible");
    }

    #[test]
    fn diagnostic_run_selection_is_recorded_and_historical_absence_is_ordinary() {
        use exomonad_node::systemd_slice::{RunResourceProfile, SystemdSlice};
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        let normal: LaunchConfig = toml::from_str("").unwrap();
        assert_eq!(normal.run_resource_profile, RunResourceProfile::Ordinary);
        let diagnostic: LaunchConfig =
            toml::from_str("run_resource_profile = \"diagnostic\"").unwrap();
        assert_eq!(
            diagnostic.run_resource_profile,
            RunResourceProfile::Diagnostic
        );
        let run = "01234567-89ab-4cde-8123-456789abcdef";
        let root = tempfile::tempdir().unwrap();
        let selected = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: run.into(),
            workspace: PathBuf::from("/workspace"),
            session: "diagnostic".into(),
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: RunResourceProfile::Diagnostic
                .select(&parent, run, root.path())
                .unwrap(),
        };
        validate_run_resource_selection(
            &selected.run_resources,
            &parent,
            run,
            diagnostic.run_resource_profile,
            root.path(),
        )
        .unwrap();
        assert!(validate_run_resource_selection(
            &None,
            &parent,
            run,
            diagnostic.run_resource_profile,
            root.path(),
        )
        .is_err());
        assert!(validate_run_resource_selection(
            &selected.run_resources,
            &parent,
            run,
            normal.run_resource_profile,
            root.path(),
        )
        .is_err());
        selected.publish(root.path()).unwrap();
        assert_eq!(
            RunLaunchCoordinates::read(root.path(), run).unwrap(),
            selected
        );
        let mut wire = serde_json::to_value(&selected).unwrap();
        wire.as_object_mut().unwrap().remove("run_resources");
        let bytes = serde_json::to_vec(&wire).unwrap();
        std::fs::write(root.path().join("launch.json"), &bytes).unwrap();
        let historical = RunLaunchCoordinates::read(root.path(), run).unwrap();
        assert!(historical.run_resources.is_none());
        assert_eq!(
            std::fs::read(root.path().join("launch.json")).unwrap(),
            bytes
        );
    }

    #[test]
    fn launch_version_and_selection_shape_must_agree() {
        let root = tempfile::tempdir().unwrap();
        let qualified = serde_json::to_value(ExomonadAgentDefaults::deepseek_default()).unwrap();
        let legacy = serde_json::json!({"model":"gpt-6-luna","effort":"high"});
        for (version, agent) in [(1, qualified.clone()), (2, legacy), (3, qualified)] {
            let wire = serde_json::json!({"version":version,"run_id":"run","workspace":"/workspace","session":"session","agent":agent});
            let bytes = serde_json::to_vec(&wire).unwrap();
            std::fs::write(root.path().join("launch.json"), &bytes).unwrap();
            assert!(RunLaunchCoordinates::read(root.path(), "run").is_err());
            assert_eq!(
                std::fs::read(root.path().join("launch.json")).unwrap(),
                bytes
            );
        }
    }

    #[tokio::test]
    async fn incomplete_launch_refuses_before_claiming_host_epoch() {
        let root = tempfile::tempdir().unwrap();
        let error = host(HostOptions {
            run_id: "run".into(),
            run_root: root.path().to_owned(),
        })
        .await
        .unwrap_err();
        assert!(matches!(error, HostCommandError::BootRefusal(_)));
        assert!(!root.path().join("host-incarnation.json").exists());
    }

    #[tokio::test]
    async fn launch_admission_refuses_missing_products_without_publishing_coordinates() {
        let root = tempfile::tempdir().unwrap();
        let coordinates = RunLaunchCoordinates {
            run_resources: None,
            version: RUN_LAUNCH_VERSION,
            run_id: "run".into(),
            workspace: PathBuf::from("/workspace"),
            session: "session".into(),
            agent: ExomonadAgentDefaults {
                model: Model::for_backend(Backend::OpenAIPlan, "test"),
                reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
                    exomonad_actor::OpenAIReasoning::OpenAIMedium,
                ),
            },
        };
        assert!(admit_run_launch(root.path(), &coordinates).await.is_err());
        assert!(!root.path().join("launch.json").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_host_unit_accepts_stopped_or_collected_units_only() {
        use std::os::unix::fs::PermissionsExt;

        for (stop_status, show_status, properties, allowed) in [
            (0, 99, "", true),
            (5, 0, "LoadState=not-found\nActiveState=inactive", true),
            (5, 0, "LoadState=loaded\nActiveState=active", false),
            (5, 0, "LoadState=loaded\nActiveState=inactive", false),
            (5, 1, "LoadState=not-found\nActiveState=inactive", false),
            (5, 0, "LoadState=not-found", false),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let executable = directory.path().join("systemctl");
            std::fs::write(
                &executable,
                format!(
                    "#!/bin/sh\ncase \"$2\" in\nstop) echo 'stop failed' >&2; exit {stop_status};;\nshow) printf '%s\\n' '{properties}'; exit {show_status};;\n*) exit 99;;\nesac\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let result = stop_host_unit(&executable, "exomonad-host-test.service").await;
            assert_eq!(result.is_ok(), allowed, "{properties}: {result:?}");
        }
    }
}

#[cfg(test)]
#[path = "exomonad/production_restart_acceptance_tests.rs"]
mod production_restart_acceptance_tests;
