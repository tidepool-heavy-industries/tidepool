//! Public lifecycle observations issued by the existing operation owners.

use super::{HostCommandError, RunCleanupFailure, RunCleanupStage, RunStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Check,
    Init,
    Restart,
    Stop,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Success {
    Started {
        run_id: String,
        run_root: PathBuf,
        workspace: PathBuf,
        session: String,
        status_path: PathBuf,
        operator_socket: PathBuf,
        runtime_inputs: PathBuf,
        status: RunStatus,
    },
    Stopped {
        run_id: String,
        run_root: PathBuf,
        cleanup: CleanupEvidence,
    },
    Checked {
        workspace: PathBuf,
        source_identity: String,
        recipes: bool,
        recipe: Option<String>,
        compiler_owner: Option<PathBuf>,
        compiler_retired: Option<bool>,
    },
}

impl Success {
    pub(super) fn started(root: &Path, status: RunStatus) -> Self {
        Self::Started {
            run_id: status.run_id.clone(),
            run_root: root.into(),
            workspace: status.workspace.clone(),
            session: status.session.clone(),
            status_path: root.join("status.json"),
            operator_socket: root.join("operator/operator.sock"),
            runtime_inputs: root.join("runtime-inputs.json"),
            status,
        }
    }
    fn run_id(&self) -> Option<&str> {
        match self {
            Self::Started { run_id, .. } | Self::Stopped { run_id, .. } => Some(run_id),
            Self::Checked { .. } => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CleanupEvidence {
    pub host_service_stopped: bool,
    pub host_lease_released: bool,
    pub compiler_retired: bool,
    pub tmux_removed: bool,
    pub compiler_owner: PathBuf,
    pub host_shutdown_receipt: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_slice_retired: Option<exomonad_node::systemd_slice::SystemdSlice>,
}
impl CleanupEvidence {
    pub(super) fn complete(compiler_owner: &Path) -> Self {
        Self {
            host_service_stopped: true,
            host_lease_released: true,
            compiler_retired: true,
            tmux_removed: true,
            compiler_owner: compiler_owner.into(),
            host_shutdown_receipt: None,
            run_slice_retired: None,
        }
    }
    pub(super) fn with_host_receipt(mut self, receipt: Option<PathBuf>) -> Self {
        self.host_shutdown_receipt = receipt;
        self
    }
    pub(super) fn with_run_slice(
        mut self,
        slice: Option<exomonad_node::systemd_slice::SystemdSlice>,
    ) -> Self {
        self.run_slice_retired = slice;
        self
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RuntimeInputFailureKind {
    MissingSelection,
    Read,
    Decode,
    UnsupportedFormat,
    InvalidPath,
    Invoke,
    OwnerInvalidInputs,
    OwnerIo,
    OwnerCommand,
    Protocol,
    InvalidProjection,
    AmbientOverride,
}

impl From<&super::runtime_inputs::RuntimeInputError> for RuntimeInputFailureKind {
    fn from(error: &super::runtime_inputs::RuntimeInputError) -> Self {
        use super::runtime_inputs::{RefusalKind, RuntimeInputError};
        match error {
            RuntimeInputError::MissingSelection => Self::MissingSelection,
            RuntimeInputError::Read { .. } => Self::Read,
            RuntimeInputError::Decode { .. } => Self::Decode,
            RuntimeInputError::UnsupportedFormat(_) => Self::UnsupportedFormat,
            RuntimeInputError::InvalidPath(_) => Self::InvalidPath,
            RuntimeInputError::Invoke(_) => Self::Invoke,
            RuntimeInputError::Refused { kind, .. } => match kind {
                RefusalKind::InvalidInputs => Self::OwnerInvalidInputs,
                RefusalKind::Io => Self::OwnerIo,
                RefusalKind::Command => Self::OwnerCommand,
            },
            RuntimeInputError::Protocol { .. } => Self::Protocol,
            RuntimeInputError::InvalidProjection(_) => Self::InvalidProjection,
            RuntimeInputError::AmbientOverride(_) => Self::AmbientOverride,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrelaunchRuntimeInputObservation {
    run_id: String,
    run_root: PathBuf,
    workspace: PathBuf,
    session: String,
    reason: RuntimeInputFailureKind,
    message: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Cause {
    PrelaunchRuntimeInputRefusal(PrelaunchRuntimeInputObservation),
    BootRefusal {
        stage: String,
        message: String,
    },
    StartupObservationLost {
        pane: String,
    },
    StartupObservationFailed {
        message: String,
    },
    StartupRootTerminated {
        root: exomonad_actor::ActorRef,
        terminal: exomonad_actor::ActorTerminal,
    },
    StartupHostExited {
        pane: String,
        exit_status: Option<i32>,
    },
    Cleanup {
        stage: RunCleanupStage,
        message: String,
    },
    CheckOwnerExit {
        code: i32,
        message: String,
    },
    CheckObservationFailed {
        message: String,
    },
    Other {
        message: String,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum Cleanup {
    NotRequested,
    CompilerUnconfirmed {
        compiler_owner: PathBuf,
        message: String,
    },
    CompilerRetired {
        compiler_owner: PathBuf,
    },
    Succeeded {
        compiler_owner: PathBuf,
    },
    Failed {
        stage: RunCleanupStage,
        confirmed_stages: Vec<RunCleanupStage>,
        message: String,
        compiler_owner: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        additional_failures: Vec<super::RunCleanupStageFailure>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_shutdown_receipt: Option<PathBuf>,
    },
}
#[derive(Debug, Serialize, Deserialize)]
struct Failure {
    primary: Cause,
    cleanup: Cleanup,
    status_publication_error: Option<String>,
    completed_action: Option<Success>,
    observation_error: Option<String>,
}
impl Failure {
    fn observe(error: &HostCommandError) -> Self {
        match error {
            HostCommandError::PrelaunchRuntimeInputRefusal(refusal) => Self::cause(
                Cause::PrelaunchRuntimeInputRefusal(PrelaunchRuntimeInputObservation {
                    run_id: refusal.run_id.clone(),
                    run_root: refusal.run_root.clone(),
                    workspace: refusal.workspace.clone(),
                    session: refusal.session.clone(),
                    reason: (&refusal.source).into(),
                    message: refusal.source.to_string(),
                }),
            ),
            HostCommandError::IntentionalDrain { receipt, .. } => Self::other(format!(
                "host intentionally drained; receipt: {}",
                receipt.display()
            )),
            HostCommandError::StartupSettlement(failure) => {
                let mut observed = Self::observe(&failure.primary);
                observed.cleanup = match &failure.cleanup {
                    Ok(()) => Cleanup::Succeeded {
                        compiler_owner: failure.compiler_owner.clone(),
                    },
                    Err(error) => cleanup_failure(error, Some(failure.compiler_owner.clone())),
                };
                observed.status_publication_error =
                    failure.status_publication.as_ref().map(ToString::to_string);
                observed
            }
            HostCommandError::ReportPublication(failure) => {
                if let Some(primary) = &failure.primary {
                    Self::observe(primary)
                } else {
                    Self::other(failure.to_string())
                }
            }
            HostCommandError::BootRefusal(error) => Self::cause(Cause::BootRefusal {
                stage: error.stage.into(),
                message: error.source.to_string(),
            }),
            HostCommandError::StartupObservationLost { pane } => {
                Self::cause(Cause::StartupObservationLost {
                    pane: format!("{pane:?}"),
                })
            }
            HostCommandError::StartupObservationFailed(error) => {
                Self::cause(Cause::StartupObservationFailed {
                    message: error.to_string(),
                })
            }
            HostCommandError::StartupRootTerminated { root, terminal } => {
                Self::cause(Cause::StartupRootTerminated {
                    root: *root,
                    terminal: terminal.clone(),
                })
            }
            HostCommandError::StartupHostExited { pane, exit_status } => {
                Self::cause(Cause::StartupHostExited {
                    pane: format!("{pane:?}"),
                    exit_status: *exit_status,
                })
            }
            HostCommandError::CheckOwnerExit { code, message } => {
                Self::cause(Cause::CheckOwnerExit {
                    code: *code,
                    message: message.clone(),
                })
            }
            HostCommandError::Cleanup(cleanup) => Self {
                primary: Cause::Cleanup {
                    stage: cleanup.stage,
                    message: cleanup.source.to_string(),
                },
                cleanup: cleanup_failure(cleanup, None),
                status_publication_error: None,
                completed_action: None,
                observation_error: None,
            },
            HostCommandError::Other(error) => Self::other(error.to_string()),
        }
    }
    fn cause(primary: Cause) -> Self {
        Self {
            primary,
            cleanup: Cleanup::NotRequested,
            status_publication_error: None,
            completed_action: None,
            observation_error: None,
        }
    }
    fn other(message: String) -> Self {
        Self::cause(Cause::Other { message })
    }
}
fn cleanup_failure(error: &RunCleanupFailure, compiler_owner: Option<PathBuf>) -> Cleanup {
    Cleanup::Failed {
        stage: error.stage,
        confirmed_stages: error.confirmed_stages.clone(),
        message: error.source.to_string(),
        compiler_owner: compiler_owner.or_else(|| Some(error.compiler_owner.clone())),
        additional_failures: error
            .additional_failures
            .iter()
            .map(|failure| super::RunCleanupStageFailure {
                stage: failure.stage,
                message: failure.message.clone(),
            })
            .collect(),
        host_shutdown_receipt: error.host_shutdown_receipt.clone(),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum ResultObservation<T> {
    Succeeded {
        value: T,
    },
    Failed {
        #[serde(flatten)]
        failure: Failure,
    },
}
#[derive(Debug, Serialize, Deserialize)]
struct Report<T> {
    schema: u32,
    kind: String,
    operation: Operation,
    result: ResultObservation<T>,
}

#[derive(Debug)]
pub struct ReportPublicationFailure {
    pub(super) run_id: Option<String>,
    pub(super) primary: Option<Box<HostCommandError>>,
    pub(super) source: Box<dyn std::error::Error>,
}
impl std::fmt::Display for ReportPublicationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(primary) = &self.primary {
            write!(f, "{primary}; additionally ")?;
        }
        write!(
            f,
            "lifecycle report publication failed for run {:?}: {}",
            self.run_id, self.source
        )
    }
}
impl std::error::Error for ReportPublicationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.primary {
            Some(primary) => Some(primary.as_ref()),
            None => Some(self.source.as_ref()),
        }
    }
}

pub(super) struct ReportSink {
    path: PathBuf,
}
impl ReportSink {
    /// Reserve before admission, so an existing receipt never causes effect replay.
    pub(super) fn reserve(path: &Path) -> Result<Self, HostCommandError> {
        if !path.is_absolute() {
            return Err(HostCommandError::other(std::io::Error::other(
                "lifecycle report path must be absolute",
            )));
        }
        if !tidepool_atomic_write::write_durable_new(path, b"").map_err(HostCommandError::other)? {
            return Err(HostCommandError::other(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "lifecycle report already exists",
            )));
        }
        Ok(Self { path: path.into() })
    }
    fn publish<T: Serialize>(&self, report: &Report<T>) -> Result<(), Box<dyn std::error::Error>> {
        let bytes = serde_json::to_vec_pretty(report)?;
        tidepool_atomic_write::write_durable(&self.path, &bytes)?;
        Ok(())
    }
    pub(super) fn finish(
        self,
        operation: Operation,
        result: Result<Success, HostCommandError>,
    ) -> Result<(), HostCommandError> {
        let observation = match &result {
            Ok(value) => ResultObservation::Succeeded { value },
            Err(error) => ResultObservation::Failed {
                failure: Failure::observe(error),
            },
        };
        let report = Report {
            schema: 1,
            kind: "exomonad-lifecycle".into(),
            operation,
            result: observation,
        };
        let publication = self.publish(&report);
        if let Err(source) = publication {
            let run_id = match &result {
                Ok(value) => value.run_id(),
                Err(HostCommandError::PrelaunchRuntimeInputRefusal(refusal)) => {
                    Some(refusal.run_id.as_str())
                }
                Err(_) => None,
            }
            .map(str::to_owned);
            return Err(HostCommandError::ReportPublication(Box::new(
                ReportPublicationFailure {
                    run_id,
                    primary: result.err().map(Box::new),
                    source,
                },
            )));
        }
        result.map(|_| ())
    }
}

// Budget entry may replace the process image. Only the admitted process may
// reserve a report; all launch effects still require that exclusive reservation.
async fn report_prepared<P, F>(
    operation: Operation,
    report: &Path,
    preparation: impl std::future::Future<Output = Result<P, HostCommandError>>,
    launch: impl FnOnce(P) -> F,
) -> Result<(), HostCommandError>
where
    F: std::future::Future<Output = Result<Success, HostCommandError>>,
{
    let prepared = preparation.await;
    let sink = ReportSink::reserve(report)?;
    let result = match prepared {
        Ok(prepared) => launch(prepared).await,
        Err(error) => Err(error),
    };
    sink.finish(operation, result)
}

pub async fn init(options: super::InitOptions, report: &Path) -> Result<(), HostCommandError> {
    report_prepared(
        Operation::Init,
        report,
        super::prepare_init(options),
        super::init_outcome,
    )
    .await
}
pub async fn restart(run_id: &str, report: &Path) -> Result<(), HostCommandError> {
    report_prepared(
        Operation::Restart,
        report,
        super::prepare_restart(run_id),
        super::restart_outcome,
    )
    .await
}
pub async fn stop(run_id: &str, report: &Path) -> Result<(), HostCommandError> {
    let sink = ReportSink::reserve(report)?;
    sink.finish(Operation::Stop, super::stop_outcome(run_id).await)
}

/// The frontend still owns compiler/action lifetime. This observer waits for its
/// final receipt and forwards interruption to that exact unreaped child only.
#[allow(
    clippy::disallowed_methods,
    reason = "observe the existing finite compiler owner and forward its CLI signals"
)]
pub async fn check(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
    report: &Path,
) -> Result<(), HostCommandError> {
    let sink = ReportSink::reserve(report)?;
    let workspace = match super::resolve_workspace(workspace) {
        Ok(workspace) => workspace,
        Err(error) => return sink.finish(Operation::Check, Err(HostCommandError::other(error))),
    };
    let worker_report =
        report.with_file_name(format!(".check-worker-{}.json", uuid::Uuid::new_v4()));
    let invocation = match super::compiler_service::check_invocation(
        &workspace,
        recipes,
        recipe.as_deref(),
        Some(&worker_report),
    ) {
        Ok(invocation) => invocation,
        Err(error) => return sink.finish(Operation::Check, Err(HostCommandError::other(error))),
    };
    use tokio::signal::unix::{signal, SignalKind};
    let signals = (|| -> std::io::Result<_> {
        Ok((
            signal(SignalKind::terminate())?,
            signal(SignalKind::interrupt())?,
            signal(SignalKind::hangup())?,
        ))
    })();
    let (mut terminate, mut interrupt, mut hangup) = match signals {
        Ok(signals) => signals,
        Err(error) => return sink.finish(Operation::Check, Err(HostCommandError::other(error))),
    };
    let mut command = tidepool_extract_cmd::compiler_process_command(&invocation.frontend);
    command.args(&invocation.arguments);
    let mut child = match tokio::process::Command::from(command).spawn() {
        Ok(child) => child,
        Err(error) => return sink.finish(Operation::Check, Err(HostCommandError::other(error))),
    };
    let pid = child
        .id()
        .and_then(|pid| rustix::process::Pid::from_raw(pid as i32))
        .expect("a newly spawned unreaped compiler owner has a PID");
    let status = loop {
        let selected = tokio::select! {
            status = child.wait() => match status {
                Ok(status) => break status,
                Err(error) => return unconfirmed_check(sink, &invocation.owner, &worker_report, error.into()),
            },
            _ = terminate.recv() => rustix::process::Signal::TERM,
            _ = interrupt.recv() => rustix::process::Signal::INT,
            _ = hangup.recv() => rustix::process::Signal::HUP,
        };
        if let Err(error) = rustix::process::kill_process(pid, selected) {
            if error != rustix::io::Errno::SRCH {
                return unconfirmed_check(sink, &invocation.owner, &worker_report, error.into());
            }
        }
    };
    let mut observed = match read_worker_report(&worker_report) {
        Ok(report) => report,
        Err(error) => Report {
            schema: 1,
            kind: "exomonad-lifecycle".into(),
            operation: Operation::Check,
            result: ResultObservation::Failed {
                failure: Failure::other(format!(
                    "compiler check outcome unavailable: {error}; owner: {}",
                    invocation.owner.display()
                )),
            },
        },
    };
    let retirement = tidepool_extract_cmd::read_owned_compiler_service_report(&invocation.owner)
        .and_then(|report| {
            if report.retirement_confirmed() {
                Ok(())
            } else {
                Err(std::io::Error::other("compiler retirement is unconfirmed"))
            }
        });
    observed.result = reconcile_check(
        observed.result,
        &invocation.owner,
        retirement,
        status.success(),
        status.code(),
    );
    let failed = matches!(observed.result, ResultObservation::Failed { .. });
    if let Err(source) = sink.publish(&observed) {
        return Err(HostCommandError::ReportPublication(Box::new(
            ReportPublicationFailure {
                run_id: None,
                primary: failed.then(|| {
                    Box::new(HostCommandError::CheckOwnerExit {
                        code: status.code().filter(|code| *code != 0).unwrap_or(1),
                        message: format!(
                            "check failed; child outcome retained at {}",
                            worker_report.display()
                        ),
                    })
                }),
                source,
            },
        )));
    }
    if failed {
        Err(HostCommandError::CheckOwnerExit {
            code: status.code().filter(|code| *code != 0).unwrap_or(1),
            message: format!(
                "check or compiler retirement failed; see {}",
                report.display()
            ),
        })
    } else {
        Ok(())
    }
}

fn unconfirmed_check(
    sink: ReportSink,
    owner: &Path,
    worker: &Path,
    error: Box<dyn std::error::Error>,
) -> Result<(), HostCommandError> {
    let action = read_worker_report(worker).ok().map(|report| report.result);
    let mut failure = match action {
        Some(ResultObservation::Failed { failure }) => failure,
        action => {
            let mut failure = Failure::cause(Cause::CheckObservationFailed {
                message: error.to_string(),
            });
            if let Some(ResultObservation::Succeeded { value }) = action {
                failure.completed_action = Some(value);
            }
            failure
        }
    };
    failure.observation_error = Some(error.to_string());
    failure.cleanup = Cleanup::CompilerUnconfirmed {
        compiler_owner: owner.into(),
        message: error.to_string(),
    };
    let observed: Report<Success> = Report {
        schema: 1,
        kind: "exomonad-lifecycle".into(),
        operation: Operation::Check,
        result: ResultObservation::Failed { failure },
    };
    if let Err(source) = sink.publish(&observed) {
        return Err(HostCommandError::ReportPublication(Box::new(
            ReportPublicationFailure {
                run_id: None,
                primary: Some(Box::new(HostCommandError::other(error))),
                source,
            },
        )));
    }
    Err(HostCommandError::other(error))
}

fn reconcile_check(
    action: ResultObservation<Success>,
    owner: &Path,
    retirement: std::io::Result<()>,
    owner_succeeded: bool,
    owner_exit_code: Option<i32>,
) -> ResultObservation<Success> {
    let cleanup = match retirement {
        Ok(()) => Cleanup::CompilerRetired {
            compiler_owner: owner.into(),
        },
        Err(error) => Cleanup::CompilerUnconfirmed {
            compiler_owner: owner.into(),
            message: error.to_string(),
        },
    };
    match action {
        ResultObservation::Failed { mut failure } => {
            failure.cleanup = cleanup;
            ResultObservation::Failed { failure }
        }
        ResultObservation::Succeeded { mut value } => {
            if !owner_succeeded || matches!(cleanup, Cleanup::CompilerUnconfirmed { .. }) {
                let mut failure = if owner_succeeded {
                    Failure::other(
                        "source checking ended but compiler cleanup is unconfirmed".into(),
                    )
                } else {
                    Failure::cause(Cause::CheckOwnerExit {
                        code: owner_exit_code.unwrap_or(1),
                        message: "compiler owner failed after its check child".into(),
                    })
                };
                failure.completed_action = Some(value);
                failure.cleanup = cleanup;
                ResultObservation::Failed { failure }
            } else {
                if let Success::Checked {
                    compiler_owner,
                    compiler_retired,
                    ..
                } = &mut value
                {
                    *compiler_owner = Some(owner.into());
                    *compiler_retired = Some(true);
                }
                ResultObservation::Succeeded { value }
            }
        }
    }
}

fn read_worker_report(path: &Path) -> Result<Report<Success>, Box<dyn std::error::Error>> {
    if std::fs::metadata(path)?.len() > 1024 * 1024 {
        return Err(std::io::Error::other("check report exceeds 1 MiB protocol bound").into());
    }
    let report: Report<Success> = serde_json::from_slice(&std::fs::read(path)?)?;
    if report.schema != 1
        || report.kind != "exomonad-lifecycle"
        || report.operation != Operation::Check
        || matches!(&report.result, ResultObservation::Succeeded { value } if !matches!(value, Success::Checked { .. }))
        || matches!(&report.result, ResultObservation::Failed { failure }
            if matches!(failure.primary, Cause::PrelaunchRuntimeInputRefusal(_)))
    {
        return Err(std::io::Error::other("check worker returned a different operation").into());
    }
    Ok(report)
}

pub async fn check_worker(
    workspace: Option<PathBuf>,
    recipes: bool,
    recipe: Option<String>,
    report: &Path,
) -> Result<(), HostCommandError> {
    let sink = ReportSink::reserve(report)?;
    let result = match super::compiler_service::admit_check_endpoint() {
        Ok(()) => super::check_recipe_outcome(workspace, recipes, recipe)
            .await
            .map_err(HostCommandError::other),
        Err(error) => Err(HostCommandError::other(error)),
    };
    sink.finish(Operation::Check, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn invalid_run_report_is_private_and_existing_receipts_refuse_before_admission() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stop.json");
        assert!(stop("not-a-run-id", &path).await.is_err());
        let retained = std::fs::read(&path).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&retained).unwrap();
        assert_eq!(report["operation"], "stop");
        assert_eq!(report["result"]["outcome"], "failed");
        assert_eq!(report["result"]["cleanup"]["outcome"], "not_requested");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
        assert!(stop("not-a-run-id", &path).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), retained);
    }

    #[tokio::test]
    async fn launch_report_reservation_follows_preparation_and_precedes_effects() {
        for operation in [Operation::Init, Operation::Restart] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("launch.json");
            let launched = std::cell::Cell::new(false);
            let result = report_prepared(
                operation,
                &path,
                async {
                    assert!(!path.exists(), "budget reentry must see no reserved report");
                    Ok(())
                },
                |()| async {
                    assert_eq!(std::fs::read(&path).unwrap(), b"");
                    launched.set(true);
                    Err(HostCommandError::other(std::io::Error::other(
                        "launch refused",
                    )))
                },
            )
            .await;
            assert!(result.is_err());
            assert!(launched.get());
            let retained = std::fs::read(&path).unwrap();
            let report: Report<Success> = serde_json::from_slice(&retained).unwrap();
            assert_eq!(report.operation, operation);
            assert!(matches!(report.result, ResultObservation::Failed { .. }));
            launched.set(false);
            assert!(
                report_prepared(operation, &path, async { Ok(()) }, |()| async {
                    launched.set(true);
                    Err(HostCommandError::other(std::io::Error::other(
                        "must not launch",
                    )))
                })
                .await
                .is_err()
            );
            assert!(
                !launched.get(),
                "duplicate report must refuse before launch or stop"
            );
            assert_eq!(std::fs::read(&path).unwrap(), retained);
        }
    }

    #[tokio::test]
    async fn init_reports_only_fresh_runtime_retention_with_the_issued_run() {
        use super::super::{
            admit_run_launch, runtime_inputs, write_scripted_fixture_project_config,
            ExomonadAgentDefaults, InitOptions, PreflightMode, RunLaunchCoordinates,
            RUN_LAUNCH_VERSION,
        };
        use crate::actor_host::test_campaign::hosted_test_settings;

        // The CLI family runs this case in its declared slice and a separate process.
        let files = tempfile::tempdir_in("/tmp").unwrap();
        let workspace = files.path().join("project");
        let state = files.path().join("state");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&state).unwrap();
        exomonad_worktree::GitCli::new()
            .init_repository(&workspace, &["--quiet"])
            .unwrap();
        write_scripted_fixture_project_config(&workspace.join(".exomonad"), "test-model", |cfg| {
            cfg.launch.systemd_slice = "tidepool-completion-build.slice"
                .to_owned()
                .try_into()
                .unwrap();
            cfg.launch.embedded = Some(hosted_test_settings(&files, 1));
        });
        std::env::set_var("XDG_STATE_HOME", &state);
        let owner = files.path().join("refusing-owner.py");
        std::fs::write(&owner, r#"import json, sys
from pathlib import Path
assert sys.argv[1] == "retain-run-runtime"
root = Path(sys.argv[sys.argv.index("--run-root") + 1])
(root / "partial-product").write_text("retained")
print(json.dumps({"schema": 1, "kind": "runtime-input-error",
                  "error": {"kind": "Command", "message": "fixture command failed"}}), file=sys.stderr)
sys.exit(1)
"#).unwrap();
        let python = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .find_map(|dir| dir.join("python3").canonicalize().ok())
            .unwrap();
        let local = files.path().join("local-runtime.json");
        std::fs::write(
            &local,
            serde_json::to_vec(&serde_json::json!({
                "schema":1, "kind":"exomonad-local-runtime",
                "issuer":{"python":python, "qualification":owner}
            }))
            .unwrap(),
        )
        .unwrap();
        std::env::set_var(runtime_inputs::RUNTIME_INPUTS_ENV, local);
        let session = format!("prelaunch-{}", uuid::Uuid::new_v4().simple());
        let report_path = files.path().join("init.json");
        let error = init(
            InitOptions {
                admission_socket: None,
                workspace: Some(workspace.clone()),
                session: Some(session.clone()),
                recreate: false,
                no_attach: true,
                model: None,
                reasoning: None,
                preflight: PreflightMode::Skip,
            },
            &report_path,
        )
        .await
        .unwrap_err();
        let runs: Vec<_> = state
            .join("tidepool/exomonad/runs")
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        let [run] = runs.as_slice() else {
            panic!("expected one issued run: {runs:?} ({error})")
        };
        let id = run.file_name().unwrap().to_str().unwrap();
        uuid::Uuid::parse_str(id).unwrap();
        assert_eq!(
            std::fs::read_to_string(run.join("partial-product")).unwrap(),
            "retained"
        );
        assert!(!run.join("launch.json").exists());
        let bytes = std::fs::read(&report_path).unwrap();
        let wire: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "schema":1, "kind":"exomonad-lifecycle", "operation":"init",
                "result":{"outcome":"failed",
                    "primary":{"kind":"prelaunch_runtime_input_refusal","run_id":id,
                        "run_root":run, "workspace":workspace,"session":session,"reason":"owner_command",
                        "message":"runtime input owner refused: Command: fixture command failed"},
                    "cleanup":{"outcome":"not_requested"},"observation_error":null,
                    "status_publication_error":null,"completed_action":null}
            }),
            "{error}"
        );
        let _: Report<Success> = serde_json::from_slice(&bytes).unwrap();
        for (field, value) in [("reason", "unknown_cause"), ("cleanup_confirmed", "yes")] {
            let mut malformed = wire.clone();
            malformed["result"]["primary"][field] = value.into();
            assert!(serde_json::from_value::<Report<Success>>(malformed).is_err());
        }
        let mut mismatched = wire;
        mismatched["operation"] = "check".into();
        let check = files.path().join("check.json");
        std::fs::write(&check, serde_json::to_vec(&mismatched).unwrap()).unwrap();
        assert!(read_worker_report(&check).is_err());

        // A second failure while writing the receipt preserves the original run.
        let lost = files.path().join("lost").join("report.json");
        std::fs::create_dir(lost.parent().unwrap()).unwrap();
        let sink = ReportSink::reserve(&lost).unwrap();
        std::fs::remove_file(&lost).unwrap();
        std::fs::remove_dir(lost.parent().unwrap()).unwrap();
        std::fs::write(lost.parent().unwrap(), "not a directory").unwrap();
        let Err(HostCommandError::ReportPublication(publication)) =
            sink.finish(Operation::Init, Err(error))
        else {
            panic!("expected publication failure")
        };
        assert_eq!(publication.run_id.as_deref(), Some(id));
        assert!(matches!(publication.primary.as_deref(),
        Some(HostCommandError::PrelaunchRuntimeInputRefusal(refusal))
            if matches!(refusal.source, runtime_inputs::RuntimeInputError::Refused {
                kind: runtime_inputs::RefusalKind::Command, ..
            })));

        // At launch admission the same runtime-input owner reopens durable state.
        let coordinates = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: id.into(),
            session,
            workspace,
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: None,
        };
        let later = admit_run_launch(run, &coordinates).await.unwrap_err();
        assert!(
            matches!(later.downcast_ref::<runtime_inputs::RuntimeInputError>(),
            Some(runtime_inputs::RuntimeInputError::Read { path, source })
                if path == &run.join("runtime-inputs.json") && source.kind() == std::io::ErrorKind::NotFound)
        );
        assert!(matches!(
            Failure::observe(&HostCommandError::from(later)).primary,
            Cause::Other { .. }
        ));

        let restart_report = files.path().join("restart.json");
        let restart_error = restart(id, &restart_report).await.unwrap_err();
        assert!(
            matches!(&restart_error, HostCommandError::BootRefusal(refusal)
            if refusal.source.downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound))
        );
        let restarted: Report<Success> =
            serde_json::from_slice(&std::fs::read(restart_report).unwrap()).unwrap();
        assert_eq!(restarted.operation, Operation::Restart);
        assert!(
            matches!(restarted.result, ResultObservation::Failed { failure }
            if matches!(&failure.primary, Cause::BootRefusal { stage, .. } if stage == "admission")
                && matches!(failure.cleanup, Cleanup::NotRequested))
        );
        assert_eq!(
            std::fs::read_to_string(run.join("partial-product")).unwrap(),
            "retained"
        );
    }

    #[tokio::test]
    async fn launch_preparation_failure_is_reported_without_launching() {
        let directory = tempfile::tempdir().unwrap();
        let init_report = directory.path().join("init.json");
        let options = super::super::InitOptions {
            admission_socket: None,
            workspace: Some(directory.path().join("missing-workspace")),
            session: None,
            recreate: false,
            no_attach: true,
            model: None,
            reasoning: None,
            preflight: super::super::PreflightMode::Skip,
        };
        assert!(init(options, &init_report).await.is_err());
        let restart_report = directory.path().join("restart.json");
        assert!(restart("not-a-run-id", &restart_report).await.is_err());
        for (path, operation) in [
            (init_report, Operation::Init),
            (restart_report, Operation::Restart),
        ] {
            let bytes = std::fs::read(&path).unwrap();
            let report: Report<Success> = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(report.operation, operation);
            assert!(matches!(report.result, ResultObservation::Failed { .. }));
        }
    }

    #[test]
    fn startup_report_keeps_primary_partial_cleanup_and_publication_independent() {
        let directory = tempfile::tempdir().unwrap();
        for root_failure in [false, true] {
            let path = directory
                .path()
                .join(format!("startup-{root_failure}.json"));
            let primary = if root_failure {
                HostCommandError::StartupRootTerminated {
                    root: exomonad_actor::ActorRef::first(exomonad_actor::ActorId(7)),
                    terminal: exomonad_actor::ActorTerminal {
                        kind: exomonad_actor::ActorExitKind::Failed,
                        summary: "root preparation failed".into(),
                        diagnostic: Some(tidepool_toolchain::failclass::FailureEnvelope::new(
                            tidepool_toolchain::failclass::FailureClass::UserHaskell,
                            tidepool_toolchain::failclass::Phase::Compile,
                            "Could not find module Missing.Authored.Module".into(),
                        )),
                    },
                }
            } else {
                HostCommandError::BootRefusal(super::super::boot_refusal("retained source absent"))
            };
            let failure = HostCommandError::StartupSettlement(Box::new(
                super::super::StartupSettlementFailure {
                    primary,
                    cleanup: Err(RunCleanupFailure {
                        additional_failures: Vec::new(),
                        host_shutdown_receipt: None,
                        stage: RunCleanupStage::CompilerRetirement,
                        confirmed_stages: vec![
                            RunCleanupStage::HostStop,
                            RunCleanupStage::HostRelease,
                        ],
                        compiler_owner: directory.path().join("compiler-owner"),
                        source: std::io::Error::other("STOP observer lost").into(),
                    }),
                    status_publication: Some(std::io::Error::other("status write failed").into()),
                    compiler_owner: directory.path().join("compiler-owner"),
                },
            ));
            let code = failure.exit_code();
            let result = ReportSink::reserve(&path)
                .unwrap()
                .finish(Operation::Init, Err(failure));
            assert_eq!(result.unwrap_err().exit_code(), code);
            let report: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(
                report["result"]["primary"]["kind"],
                if root_failure {
                    "startup_root_terminated"
                } else {
                    "boot_refusal"
                }
            );
            if root_failure {
                assert_eq!(
                    report["result"]["primary"]["terminal"]["diagnostic"]["message"],
                    "Could not find module Missing.Authored.Module"
                );
            }
            assert_eq!(report["result"]["cleanup"]["stage"], "compiler_retirement");
            assert_eq!(
                report["result"]["cleanup"]["confirmed_stages"],
                serde_json::json!(["host_stop", "host_release"])
            );
            assert_eq!(
                report["result"]["status_publication_error"],
                "status write failed"
            );
        }
    }

    #[test]
    fn check_report_refuses_another_operation_or_success_kind() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("worker.json");
        let stopped = Success::Stopped {
            run_id: "other".into(),
            run_root: directory.path().into(),
            cleanup: CleanupEvidence::complete(directory.path()),
        };
        ReportSink::reserve(&path)
            .unwrap()
            .finish(Operation::Stop, Ok(stopped))
            .unwrap();
        assert!(read_worker_report(&path)
            .unwrap_err()
            .to_string()
            .contains("different operation"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["operation"] = "check".into();
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(read_worker_report(&path)
            .unwrap_err()
            .to_string()
            .contains("different operation"));
    }
    #[test]
    fn check_projection_retains_action_and_cleanup_independently() {
        for action_ok in [false, true] {
            for retired in [false, true] {
                for owner_ok in [false, true] {
                    let action = if action_ok {
                        ResultObservation::Succeeded {
                            value: Success::Checked {
                                workspace: "/authored".into(),
                                source_identity: "selected-source".into(),
                                recipes: false,
                                recipe: None,
                                compiler_owner: None,
                                compiler_retired: None,
                            },
                        }
                    } else {
                        ResultObservation::Failed {
                            failure: Failure::other("original source failure".into()),
                        }
                    };
                    let result = reconcile_check(
                        action,
                        Path::new("/exact-owner"),
                        if retired {
                            Ok(())
                        } else {
                            Err(std::io::Error::other("retirement observer lost"))
                        },
                        owner_ok,
                        Some(if owner_ok { 0 } else { 7 }),
                    );
                    match result {
                        ResultObservation::Succeeded { value } => {
                            assert!(action_ok && retired && owner_ok);
                            assert!(matches!(
                                value,
                                Success::Checked {
                                    compiler_retired: Some(true),
                                    ..
                                }
                            ));
                        }
                        ResultObservation::Failed { failure } => {
                            assert_eq!(failure.completed_action.is_some(), action_ok);
                            if action_ok {
                                assert!(
                                    matches!(failure.completed_action, Some(Success::Checked { source_identity, .. }) if source_identity == "selected-source")
                                );
                            } else {
                                assert!(
                                    matches!(failure.primary, Cause::Other { message } if message == "original source failure")
                                );
                            }
                            assert_eq!(
                                matches!(failure.cleanup, Cleanup::CompilerRetired { .. }),
                                retired
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn unconfirmed_check_observer_does_not_fabricate_a_frontend_exit() {
        let directory = tempfile::tempdir().unwrap();
        let worker = directory.path().join("worker.json");
        let output = directory.path().join("public.json");
        let checked = Success::Checked {
            workspace: "/authored".into(),
            source_identity: "actual checked source".into(),
            recipes: false,
            recipe: None,
            compiler_owner: None,
            compiler_retired: None,
        };
        ReportSink::reserve(&worker)
            .unwrap()
            .finish(Operation::Check, Ok(checked))
            .unwrap();
        assert!(unconfirmed_check(
            ReportSink::reserve(&output).unwrap(),
            directory.path(),
            &worker,
            std::io::Error::other("wait observer lost").into()
        )
        .is_err());
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
        assert_eq!(
            report["result"]["primary"]["kind"],
            "check_observation_failed"
        );
        assert!(report["result"]["primary"].get("code").is_none());
        assert_eq!(
            report["result"]["completed_action"]["source_identity"],
            "actual checked source"
        );
        assert_eq!(report["result"]["observation_error"], "wait observer lost");
        assert_eq!(
            report["result"]["cleanup"]["outcome"],
            "compiler_unconfirmed"
        );
    }
    #[test]
    fn stop_cleanup_failure_reaches_the_report_as_a_typed_owner_failure() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stop.json");
        let error: HostCommandError = RunCleanupFailure {
            additional_failures: Vec::new(),
            host_shutdown_receipt: None,
            stage: RunCleanupStage::HostRelease,
            confirmed_stages: vec![RunCleanupStage::HostStop],
            compiler_owner: directory.path().join("selected-compiler"),
            source: std::io::Error::other("physical release observer lost").into(),
        }
        .into();
        assert!(matches!(&error, HostCommandError::Cleanup(_)));
        assert!(ReportSink::reserve(&path)
            .unwrap()
            .finish(Operation::Stop, Err(error))
            .is_err());
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(value["result"]["primary"]["kind"], "cleanup");
        assert_eq!(value["result"]["cleanup"]["stage"], "host_release");
        assert_eq!(
            value["result"]["cleanup"]["confirmed_stages"],
            serde_json::json!(["host_stop"])
        );
        let aggregate_path = directory.path().join("aggregate-stop.json");
        let receipt_path = directory.path().join("host-shutdown/1.json");
        let aggregate: HostCommandError = RunCleanupFailure {
            stage: RunCleanupStage::ResourceObservation,
            source: std::io::Error::other("optional observation publication failed").into(),
            additional_failures: vec![super::super::RunCleanupStageFailure {
                stage: RunCleanupStage::HostCleanup,
                message: "actor retained".into(),
            }],
            host_shutdown_receipt: Some(receipt_path.clone()),
            confirmed_stages: vec![
                RunCleanupStage::HostStop,
                RunCleanupStage::HostRelease,
                RunCleanupStage::CompilerRetirement,
            ],
            compiler_owner: directory.path().join("selected-compiler"),
        }
        .into();
        assert!(ReportSink::reserve(&aggregate_path)
            .unwrap()
            .finish(Operation::Stop, Err(aggregate))
            .is_err());
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(aggregate_path).unwrap()).unwrap();
        assert_eq!(
            value["result"]["cleanup"]["additional_failures"],
            serde_json::json!([
                {"stage":"host_cleanup", "message":"actor retained"}
            ])
        );
        assert_eq!(
            value["result"]["cleanup"]["host_shutdown_receipt"],
            serde_json::json!(receipt_path)
        );
        assert_eq!(
            value["result"]["cleanup"]["confirmed_stages"],
            serde_json::json!(["host_stop", "host_release", "compiler_retirement"])
        );
    }
}
