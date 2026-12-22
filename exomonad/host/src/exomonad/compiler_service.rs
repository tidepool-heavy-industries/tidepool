//! Composition of the frontend-owned compiler service. The frontend owns
//! acquisition, child lifetime and retirement; the host selects and observes it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::runtime_error;
use serde::{Deserialize, Serialize};
use tidepool_extract_cmd::{CompilerIdentity, OwnedCompilerServiceReport};
use tidepool_toolchain::toolchain::CompilerDeploymentConfiguration;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn admit_check_endpoint() -> Result<()> {
    let required = std::env::var_os(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
        .ok_or_else(|| {
            runtime_error("check worker requires its frontend-owned compiler endpoint")
        })?;
    let socket = std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
        .ok_or_else(|| runtime_error("check worker requires its frontend-owned compiler socket"))?;
    let actual = tidepool_extract_cmd::preflight_compiler_daemon(Path::new(&socket))?;
    admit_check_identity(
        &required,
        &actual,
        &CompilerDeploymentConfiguration::from_env()?,
    )
}

fn admit_check_identity(
    required: &std::ffi::OsStr,
    actual: &CompilerIdentity,
    deployment: &CompilerDeploymentConfiguration,
) -> Result<()> {
    if required != std::ffi::OsStr::new(&actual.to_hex()) {
        return Err(runtime_error(
            "check worker compiler endpoint differs from its issued identity",
        ));
    }
    deployment.admit_service_preflight(actual)?;
    if actual.package_source_association().is_none() {
        return Err(runtime_error(
            "check worker requires rooted compiler service authority",
        ));
    }
    Ok(())
}

fn check_arguments(workspace: &Path, recipes: bool, recipe: Option<&str>) -> Vec<OsString> {
    let mut args = vec![
        "check-worker".into(),
        "--workspace".into(),
        workspace.into(),
    ];
    if recipes {
        args.push("--recipes".into());
    }
    if let Some(recipe) = recipe {
        args.extend(["--recipe".into(), recipe.into()]);
    }
    args
}

pub(super) struct CheckInvocation {
    pub(super) frontend: PathBuf,
    pub(super) arguments: Vec<OsString>,
    pub(super) owner: PathBuf,
}

#[allow(
    clippy::disallowed_methods,
    reason = "select the existing finite compiler workload owner"
)]
pub(super) fn check_invocation(
    workspace: &Path,
    recipes: bool,
    recipe: Option<&str>,
    report: Option<&Path>,
) -> Result<CheckInvocation> {
    let parent = super::durable_state_directory()?.child("exomonad/checks")?;
    let owner = parent.path().join(uuid::Uuid::new_v4().to_string());
    let frontend = tidepool_toolchain::toolchain::locate_extract()?.path;
    let executable = std::env::current_exe()?;
    let compiler = super::read_project_config(workspace)?.0.compiler;
    let mut args = vec![
        OsString::from("--owned-daemon-run"),
        owner.as_os_str().to_owned(),
        "--workers".into(),
        compiler.workers.to_string().into(),
    ];
    if let Some(lanes) = compiler.lanes {
        args.extend(["--lanes".into(), lanes.to_string().into()]);
    }
    if let Some(jobs) = compiler.foreground_jobs {
        args.extend(["--foreground-jobs".into(), jobs.to_string().into()]);
    }
    args.extend(["--".into(), executable.into_os_string()]);
    args.extend(check_arguments(workspace, recipes, recipe));
    if let Some(path) = report {
        args.extend(["--report".into(), path.as_os_str().to_owned()]);
    }
    eprintln!(
        "Compiler check ownership and retirement evidence: {}",
        owner.display()
    );
    Ok(CheckInvocation {
        frontend,
        arguments: args,
        owner,
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "replace the CLI with the compiler's existing process owner"
)]
pub(super) fn exec_check(workspace: &Path, recipes: bool, recipe: Option<&str>) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let invocation = check_invocation(workspace, recipes, recipe, None)?;
    Err(std::process::Command::new(invocation.frontend)
        .args(invocation.arguments)
        .exec()
        .into())
}

const SELECTION: &str = "compiler-owner.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: u32,
    owner: uuid::Uuid,
}

pub(super) struct CompilerService {
    owner: PathBuf,
    socket: PathBuf,
}

impl CompilerService {
    pub(super) fn read(run_root: &Path) -> Result<Self> {
        let selected: Selection =
            serde_json::from_slice(&std::fs::read(run_root.join(SELECTION))?)?;
        if selected.version != 1 {
            return Err(runtime_error("unsupported compiler owner selection"));
        }
        Ok(Self {
            owner: run_root
                .join("compiler-owners")
                .join(selected.owner.to_string()),
            socket: run_root.join("compiler.sock"),
        })
    }

    /// A new owner is selected only at first launch or after affirmative retirement.
    /// Missing/inaccessible prior evidence never authorizes a successor.
    pub(super) fn issue(run_root: &Path) -> Result<Self> {
        match std::fs::symlink_metadata(run_root.join(SELECTION)) {
            Ok(_) => {
                let prior = Self::read(run_root)?;
                let report = prior.report()?;
                if !report.is_retired_successfully() {
                    return Err(prior.refusal("predecessor compiler retirement is unconfirmed"));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let directory = tidepool_atomic_write::DirectoryAnchor::open_existing(run_root)?
            .child("compiler-owners")?;
        let selected = Selection {
            version: 1,
            owner: uuid::Uuid::new_v4(),
        };
        let service = Self {
            owner: directory.path().join(selected.owner.to_string()),
            socket: run_root.join("compiler.sock"),
        };
        // The frontend exclusively creates this fresh owner directory.
        tidepool_atomic_write::write_durable(
            &run_root.join(SELECTION),
            &serde_json::to_vec(&selected)?,
        )?;
        Ok(service)
    }

    pub(super) fn owner(&self) -> &Path {
        &self.owner
    }

    fn refusal(&self, reason: impl std::fmt::Display) -> Box<dyn std::error::Error> {
        runtime_error(format!("{reason}; compiler owner evidence retained at {}. Host restart supports a verified live compiler or a fully settled predecessor; unresolved compiler-service loss requires inspection", self.owner.display()))
    }

    fn report(&self) -> Result<OwnedCompilerServiceReport> {
        let report = tidepool_extract_cmd::read_owned_compiler_service_report(&self.owner)
            .map_err(|error| self.refusal(error))?;
        if report
            .socket_path
            .as_deref()
            .is_some_and(|socket| socket != self.socket)
        {
            return Err(self.refusal("compiler report selects a different socket"));
        }
        Ok(report)
    }

    fn admit(
        &self,
        report: &OwnedCompilerServiceReport,
        deployment: &CompilerDeploymentConfiguration,
    ) -> Result<CompilerIdentity> {
        let actual = tidepool_extract_cmd::preflight_compiler_daemon(&self.socket)
            .map_err(|error| self.refusal(error))?;
        if report.socket_path.as_deref() != Some(self.socket.as_path())
            || !report.is_ready()
            || !report.matches_endpoint(&actual)
        {
            return Err(self.refusal("compiler endpoint differs from its owning service report"));
        }
        deployment.admit_service_preflight(&actual)?;
        Ok(actual)
    }

    /// False means a positively settled predecessor, never a failed observation.
    pub(super) fn can_reuse(&self, deployment: &CompilerDeploymentConfiguration) -> Result<bool> {
        let report = self.report()?;
        if report.is_retired_successfully() {
            return Ok(false);
        }
        self.admit(&report, deployment)?;
        Ok(true)
    }

    pub(super) async fn wait_ready(
        &self,
        deployment: &CompilerDeploymentConfiguration,
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + super::COMPILER_DAEMON_START_TIMEOUT;
        let mut last_failure = None;
        loop {
            match tidepool_extract_cmd::read_owned_compiler_service_report(&self.owner) {
                Ok(report) => {
                    if report.is_finished() {
                        return Err(self.refusal(format!(
                            "compiler owner finished before readiness: {report:?}"
                        )));
                    }
                    if report.is_ready() {
                        match self.admit(&report, deployment) {
                            Ok(_) => return Ok(()),
                            Err(error) => last_failure = Some(error.to_string()),
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(self.refusal(error)),
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(self.refusal(format!(
                    "compiler owner readiness was not confirmed: {}",
                    last_failure.as_deref().unwrap_or("no ready report")
                )));
            }
            tokio::time::sleep(super::COMPILER_DAEMON_POLL_INTERVAL).await;
        }
    }

    pub(super) async fn verify_run_resources(
        &self,
        resources: &exomonad_node::systemd_slice::RunResourceSelection,
    ) -> Result<super::RunResourceSubject> {
        let selected = self.report()?;
        if !selected.is_ready() {
            return Err(self.refusal("compiler readiness is unconfirmed"));
        }
        let actual = tidepool_extract_cmd::preflight_compiler_daemon(&self.socket)?;
        if !selected.matches_endpoint(&actual) {
            return Err(self.refusal("compiler endpoint changed before resource verification"));
        }
        let pid = selected
            .daemon_pid()
            .ok_or_else(|| self.refusal("compiler owner lacks its process observation"))?;
        let observation = resources.verify_process(pid).await?;
        let current = self.report()?;
        let actual = tidepool_extract_cmd::preflight_compiler_daemon(&self.socket)?;
        if !selected.same_service_as(&current)
            || !current.is_ready()
            || !current.matches_endpoint(&actual)
        {
            return Err(self.refusal("compiler service changed during resource verification"));
        }
        Ok(super::RunResourceSubject::Compiler {
            process: observation,
            owner: self.owner.clone(),
            endpoint: actual.to_hex(),
        })
    }

    pub(super) async fn stop(&self) -> Result<()> {
        let selected = self.report()?;
        if selected.is_retired_successfully() {
            return Ok(());
        }
        if selected.is_finished() {
            return Err(self.refusal(format!(
                "compiler owner retained an unsettled terminal: {selected:?}"
            )));
        }
        let actual = tidepool_extract_cmd::preflight_compiler_daemon(&self.socket)
            .map_err(|error| self.refusal(error))?;
        if !selected.matches_endpoint(&actual) {
            return Err(self.refusal("compiler STOP target differs from selected service"));
        }
        let request = selected.clone();
        let stop = tidepool_runtime::spawn_blocking_in_span(move || {
            tidepool_extract_cmd::request_owned_compiler_service_stop(&request)
        })
        .await?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(45);
        loop {
            let report = self.report()?;
            if !selected.same_service_as(&report) {
                return Err(self.refusal("compiler service identity changed while stopping"));
            }
            if report.is_retired_successfully() {
                return Ok(());
            }
            if report.is_finished() || tokio::time::Instant::now() >= deadline {
                return Err(self.refusal(format!("compiler retirement was not confirmed; STOP request: {stop:?}; report: {report:?}")));
            }
            tokio::time::sleep(super::COMPILER_DAEMON_POLL_INTERVAL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the dedicated rooted compiler service execution target"]
    fn issued_check_endpoint_requires_exact_rooted_identity() {
        admit_check_endpoint()
            .expect("actual workload endpoint admits through rooted service authority");
        let socket = std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV).unwrap();
        let actual = tidepool_extract_cmd::preflight_compiler_daemon(Path::new(&socket)).unwrap();
        let deployment = CompilerDeploymentConfiguration::from_env().unwrap();
        let error = admit_check_identity(std::ffi::OsStr::new("unissued"), &actual, &deployment)
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("differs from its issued identity"));
    }

    #[test]
    fn check_child_preserves_workspace_and_recipe_arguments() {
        assert_eq!(
            check_arguments(
                Path::new("/project with spaces"),
                true,
                Some("Project.Checks.example")
            ),
            [
                "check-worker",
                "--workspace",
                "/project with spaces",
                "--recipes",
                "--recipe",
                "Project.Checks.example"
            ]
            .map(OsString::from)
        );
        assert_eq!(
            check_arguments(Path::new("/project"), false, None),
            ["check-worker", "--workspace", "/project"].map(OsString::from)
        );
    }

    #[test]
    fn successor_refuses_missing_or_invalid_predecessor_evidence() {
        let root = tempfile::tempdir().unwrap();
        let first = CompilerService::issue(root.path()).unwrap();
        let selection = std::fs::read(root.path().join(SELECTION)).unwrap();
        let missing = CompilerService::issue(root.path())
            .err()
            .unwrap()
            .to_string();
        assert!(missing.contains("retained"), "{missing}");
        assert_eq!(
            std::fs::read(root.path().join(SELECTION)).unwrap(),
            selection
        );
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(first.owner())
            .unwrap();
        let mut malformed = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(first.owner().join("owned-service.json"))
            .unwrap();
        malformed.write_all(b"{}").unwrap();
        let invalid = CompilerService::issue(root.path())
            .err()
            .unwrap()
            .to_string();
        assert!(invalid.contains("missing field"), "{invalid}");
        assert!(invalid.contains("retained"), "{invalid}");
        assert_eq!(
            std::fs::read(root.path().join(SELECTION)).unwrap(),
            selection
        );
    }

    #[test]
    fn owner_selection_reopens_exact_namespace_and_refuses_unknown_schema() {
        let root = tempfile::tempdir().unwrap();
        let selected = CompilerService::issue(root.path()).unwrap();
        let reopened = CompilerService::read(root.path()).unwrap();
        assert_eq!(selected.owner(), reopened.owner());
        assert_eq!(reopened.socket, root.path().join("compiler.sock"));
        assert!(
            !selected.owner().exists(),
            "only the native frontend creates the owner directory"
        );
        std::fs::write(
            root.path().join(SELECTION),
            serde_json::to_vec(&Selection {
                version: 2,
                owner: uuid::Uuid::new_v4(),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(CompilerService::read(root.path())
            .err()
            .unwrap()
            .to_string()
            .contains("unsupported compiler owner selection"));
    }
}
