//! Exact tmux-pane ownership for interactive actor applications.
//!
//! Tmux is a deployment and observability adapter here, never a message
//! transport. Model input goes through the backend's supported push channel.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use tokio::process::Command;

/// A tmux session name safe to use as an exact target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TmuxSessionName(String);

impl TmuxSessionName {
    pub fn parse(value: impl Into<String>) -> Result<Self, TmuxNodeError> {
        let value = value.into();
        if !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            Ok(Self(value))
        } else {
            Err(TmuxNodeError::InvalidSessionName(value))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TmuxSessionName {
    type Error = TmuxNodeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<TmuxSessionName> for String {
    fn from(value: TmuxSessionName) -> Self {
        value.0
    }
}

/// Stable tmux pane identity, immune to window names and base-index changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TmuxPaneId(String);

impl TmuxPaneId {
    pub fn parse(value: impl Into<String>) -> Result<Self, TmuxNodeError> {
        let value = value.into();
        let suffix = value.strip_prefix('%').unwrap_or_default();
        if !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            Ok(Self(value))
        } else {
            Err(TmuxNodeError::InvalidPaneId(value))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TmuxPaneId {
    type Error = TmuxNodeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<TmuxPaneId> for String {
    fn from(value: TmuxPaneId) -> Self {
        value.0
    }
}

/// One interactive actor application launched in a fresh tmux window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxLaunch {
    pub window_name: String,
    pub cwd: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    /// Values are passed as literal arguments to env after tmux constructs the
    /// pane environment. No login shell may rewrite the selected inputs.
    pub environment: BTreeMap<String, String>,
    /// Names removed from the inherited tmux-server environment for this
    /// process, removed by env before executing the exact program.
    pub unset_environment: BTreeSet<String>,
}

/// A tmux session selected by name and optional dedicated server socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxSession {
    name: TmuxSessionName,
    socket: Option<String>,
}

/// Runtime-owned liveness of one exact pane retained for exit diagnosis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxPaneStatus {
    pub dead: bool,
    pub exit_status: Option<i32>,
}

impl TmuxSession {
    pub fn new(name: impl Into<String>) -> Result<Self, TmuxNodeError> {
        Ok(Self {
            name: TmuxSessionName::parse(name)?,
            socket: None,
        })
    }

    pub fn with_socket(
        name: impl Into<String>,
        socket: impl Into<String>,
    ) -> Result<Self, TmuxNodeError> {
        Ok(Self {
            name: TmuxSessionName::parse(name)?,
            socket: Some(socket.into()),
        })
    }

    #[must_use]
    pub fn name(&self) -> &TmuxSessionName {
        &self.name
    }

    pub async fn exists(&self) -> Result<bool, TmuxNodeError> {
        let output = self
            .command()
            .args(["has-session", "-t", self.name.as_str()])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "has-session",
                source,
            })?;
        Ok(output.status.success())
    }

    /// Create the session and run its initial process directly in the first
    /// pane. Existing sessions are an error; callers choose recreation
    /// explicitly rather than racing through an implicit ensure operation.
    pub async fn create(&self, launch: &TmuxLaunch) -> Result<TmuxPaneId, TmuxNodeError> {
        validate_launch(launch)?;
        let output = self
            .create_command(launch)
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "new-session",
                source,
            })?;
        if !output.status.success() {
            return Err(TmuxNodeError::Command {
                operation: "new-session",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        TmuxPaneId::parse(String::from_utf8_lossy(&output.stdout).trim())
    }

    /// Kill this exact session. Absence is already the desired state.
    pub async fn kill(&self) -> Result<(), TmuxNodeError> {
        if !self.exists().await? {
            return Ok(());
        }
        let output = self
            .command()
            .args(["kill-session", "-t", self.name.as_str()])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "kill-session",
                source,
            })?;
        if output.status.success() || !self.exists().await? {
            Ok(())
        } else {
            Err(TmuxNodeError::Command {
                operation: "kill-session",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })
        }
    }

    /// Enter the session from either a plain terminal or an existing tmux
    /// client. This avoids tmux's nested-session refusal.
    pub async fn attach_or_switch(&self) -> Result<(), TmuxNodeError> {
        let operation = if std::env::var_os("TMUX").is_some() {
            "switch-client"
        } else {
            "attach-session"
        };
        let status = self
            .command()
            .args([operation, "-t", self.name.as_str()])
            .status()
            .await
            .map_err(|source| TmuxNodeError::Io { operation, source })?;
        if status.success() {
            Ok(())
        } else {
            Err(TmuxNodeError::Command {
                operation,
                status,
                stderr: "tmux did not attach or switch the client".into(),
            })
        }
    }

    pub async fn spawn_window(&self, launch: &TmuxLaunch) -> Result<TmuxPaneId, TmuxNodeError> {
        validate_launch(launch)?;
        let output = self
            .spawn_window_command(launch)
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "new-window",
                source,
            })?;
        if !output.status.success() {
            return Err(TmuxNodeError::Command {
                operation: "new-window",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        TmuxPaneId::parse(String::from_utf8_lossy(&output.stdout).trim())
    }

    /// Keep the exact pane after its process exits so the owner can observe
    /// the exit status and capture its final diagnostic output.
    pub async fn retain_pane_on_exit(&self, pane: &TmuxPaneId) -> Result<(), TmuxNodeError> {
        if !self.contains_pane(pane).await? {
            return Err(TmuxNodeError::PaneNotOwned(pane.as_str().into()));
        }
        let output = self
            .command()
            .args([
                "set-option",
                "-p",
                "-t",
                pane.as_str(),
                "remain-on-exit",
                "on",
            ])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "set-option remain-on-exit",
                source,
            })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(TmuxNodeError::Command {
                operation: "set-option remain-on-exit",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })
        }
    }

    /// Observe an exact pane. `None` means it no longer belongs to this
    /// session; a retained dead pane carries the child process exit status.
    pub async fn pane_status(
        &self,
        pane: &TmuxPaneId,
    ) -> Result<Option<TmuxPaneStatus>, TmuxNodeError> {
        if !self.contains_pane(pane).await? {
            return Ok(None);
        }
        let output = self
            .command()
            .args([
                "display-message",
                "-p",
                "-t",
                pane.as_str(),
                "#{pane_dead}|#{pane_dead_status}",
            ])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "display-message pane status",
                source,
            })?;
        if !output.status.success() {
            return Err(TmuxNodeError::Command {
                operation: "display-message pane status",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        parse_pane_status(String::from_utf8_lossy(&output.stdout).trim()).map(Some)
    }

    /// Capture the retained pane's bounded visible history for a failure log.
    pub async fn capture_pane(
        &self,
        pane: &TmuxPaneId,
        history_lines: usize,
    ) -> Result<String, TmuxNodeError> {
        if !self.contains_pane(pane).await? {
            return Err(TmuxNodeError::PaneNotOwned(pane.as_str().into()));
        }
        let start = format!("-{}", history_lines.max(1));
        let output = self
            .command()
            .args(["capture-pane", "-p", "-t", pane.as_str(), "-S", &start])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "capture-pane",
                source,
            })?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(TmuxNodeError::Command {
                operation: "capture-pane",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })
        }
    }

    /// Select the window containing an exact pane owned by this session.
    ///
    /// A detached session retains this selection, so a later attach lands on
    /// the actor application rather than its background host window.
    pub async fn select_window_for_pane(&self, pane: &TmuxPaneId) -> Result<(), TmuxNodeError> {
        if !self.contains_pane(pane).await? {
            return Err(TmuxNodeError::PaneNotOwned(pane.as_str().into()));
        }
        let output = self
            .command()
            .args(["select-window", "-t", pane.as_str()])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "select-window",
                source,
            })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(TmuxNodeError::Command {
                operation: "select-window",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })
        }
    }

    pub async fn kill_pane(&self, pane: &TmuxPaneId) -> Result<(), TmuxNodeError> {
        // Pane ids are server-global. Prove that this exact pane is still in
        // the owned session before issuing a destructive tmux command.
        if !self.contains_pane(pane).await? {
            return Ok(());
        }
        let output = self
            .command()
            .args(["kill-pane", "-t", pane.as_str()])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "kill-pane",
                source,
            })?;
        if output.status.success() {
            Ok(())
        } else {
            // Exact-pane teardown is idempotent: a process that exits between
            // the membership check and kill may remove its pane first.
            if !self.contains_pane(pane).await? {
                Ok(())
            } else {
                Err(TmuxNodeError::Command {
                    operation: "kill-pane",
                    status: output.status,
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                })
            }
        }
    }

    pub async fn list_panes(&self) -> Result<HashSet<TmuxPaneId>, TmuxNodeError> {
        let output = self
            .command()
            .args([
                "list-panes",
                "-s",
                "-t",
                self.name.as_str(),
                "-F",
                "#{pane_id}",
            ])
            .output()
            .await
            .map_err(|source| TmuxNodeError::Io {
                operation: "list-panes",
                source,
            })?;
        if !output.status.success() {
            return Err(TmuxNodeError::Command {
                operation: "list-panes",
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| TmuxPaneId::parse(line.trim()))
            .collect()
    }

    async fn contains_pane(&self, pane: &TmuxPaneId) -> Result<bool, TmuxNodeError> {
        if !self.exists().await? {
            return Ok(false);
        }
        match self.list_panes().await {
            Ok(panes) => Ok(panes.contains(pane)),
            Err(error) => {
                if self.exists().await? {
                    Err(error)
                } else {
                    Ok(false)
                }
            }
        }
    }

    fn command(&self) -> Command {
        #[allow(clippy::disallowed_methods, reason = "the process launcher")]
        let mut command = Command::new("tmux");
        command.kill_on_drop(true);
        if let Some(socket) = &self.socket {
            command.arg("-L").arg(socket);
        }
        command
    }

    fn spawn_window_command(&self, launch: &TmuxLaunch) -> Command {
        let mut command = self.command();
        command
            .arg("new-window")
            .arg("-d")
            .arg("-a")
            .arg("-t")
            .arg(self.name.as_str())
            .arg("-n")
            .arg(tmux_argument(&launch.window_name))
            .arg("-c")
            .arg(tmux_argument(&launch.cwd));
        command
            .arg("-P")
            .arg("-F")
            .arg("#{pane_id}")
            .arg("--")
            .args(launch_arguments(launch));
        command
    }

    fn create_command(&self, launch: &TmuxLaunch) -> Command {
        let mut command = self.command();
        command
            .arg("new-session")
            .arg("-d")
            .arg("-s")
            .arg(self.name.as_str())
            .arg("-n")
            .arg(tmux_argument(&launch.window_name))
            .arg("-c")
            .arg(tmux_argument(&launch.cwd));
        command
            .arg("-P")
            .arg("-F")
            .arg("#{pane_id}")
            .arg("--")
            .args(launch_arguments(launch));
        command
    }
}

fn validate_launch(launch: &TmuxLaunch) -> Result<(), TmuxNodeError> {
    // env treats any word containing '=' as an assignment, even after --.
    // Refuse that executable spelling before launching, rather than running a
    // different command or printing the inherited environment.
    if launch.program.is_empty()
        || launch.program.as_bytes().contains(&0)
        || launch.program.contains('=')
    {
        return Err(TmuxNodeError::InvalidProgram);
    }
    for name in launch
        .environment
        .keys()
        .chain(launch.unset_environment.iter())
    {
        if !valid_environment_name(name) {
            return Err(TmuxNodeError::InvalidEnvironmentName(name.clone()));
        }
    }
    if let Some(name) = launch
        .environment
        .keys()
        .find(|name| launch.unset_environment.contains(*name))
    {
        return Err(TmuxNodeError::ConflictingEnvironmentName(name.clone()));
    }
    Ok(())
}

fn valid_environment_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

fn parse_pane_status(value: &str) -> Result<TmuxPaneStatus, TmuxNodeError> {
    let (dead, exit_status) = value
        .split_once('|')
        .ok_or_else(|| TmuxNodeError::InvalidPaneStatus(value.into()))?;
    let dead = match dead {
        "0" => false,
        "1" => true,
        _ => return Err(TmuxNodeError::InvalidPaneStatus(value.into())),
    };
    let exit_status = if exit_status.is_empty() {
        None
    } else {
        Some(
            exit_status
                .parse()
                .map_err(|_| TmuxNodeError::InvalidPaneStatus(value.into()))?,
        )
    };
    Ok(TmuxPaneStatus { dead, exit_status })
}

fn launch_arguments(launch: &TmuxLaunch) -> Vec<std::ffi::OsString> {
    // Multiple command arguments make tmux exec directly. Always using env
    // also handles a program with no arguments and restores PATH after tmux's
    // own PATH selection, which can override its -e options.
    let mut arguments = vec!["env".to_owned()];
    for name in &launch.unset_environment {
        arguments.extend(["-u".into(), name.clone()]);
    }
    arguments.push("--".into());
    arguments.extend(
        launch
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    arguments.push(launch.program.clone());
    arguments.extend(launch.args.iter().cloned());
    arguments.into_iter().map(tmux_argument).collect()
}

fn tmux_argument(value: impl AsRef<std::ffi::OsStr>) -> std::ffi::OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    // tmux parses a final semicolon as its own command separator even in an
    // argv invocation. It removes one immediately preceding escape.
    let mut bytes = value.as_ref().as_bytes().to_vec();
    if bytes.ends_with(b";") {
        bytes.insert(bytes.len() - 1, b'\\');
    }
    std::ffi::OsString::from_vec(bytes)
}

#[derive(Debug, thiserror::Error)]
pub enum TmuxNodeError {
    #[error("invalid tmux session name {0:?}")]
    InvalidSessionName(String),
    #[error("invalid tmux pane id {0:?}")]
    InvalidPaneId(String),
    #[error("invalid tmux pane status {0:?}")]
    InvalidPaneStatus(String),
    #[error("tmux pane {0:?} does not belong to the owned session")]
    PaneNotOwned(String),
    #[error("tmux launch program must be nonempty and contain neither NUL nor '='")]
    InvalidProgram,
    #[error("invalid tmux launch environment name {0:?}")]
    InvalidEnvironmentName(String),
    #[error("tmux launch environment name {0:?} is both set and unset")]
    ConflictingEnvironmentName(String),
    #[error("tmux {operation} could not run: {source}")]
    Io {
        operation: &'static str,
        source: std::io::Error,
    },
    #[error("tmux {operation} failed ({status}): {stderr}")]
    Command {
        operation: &'static str,
        status: std::process::ExitStatus,
        stderr: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_identity_is_exact_and_serde_checked() {
        let pane = TmuxPaneId::parse("%42").expect("valid pane");
        assert_eq!(serde_json::to_string(&pane).unwrap(), r#""%42""#);
        assert_eq!(
            serde_json::from_str::<TmuxPaneId>(r#""%7""#)
                .unwrap()
                .as_str(),
            "%7"
        );
        assert!(TmuxPaneId::parse("42").is_err());
        assert!(serde_json::from_str::<TmuxPaneId>(r#""%bad""#).is_err());
    }

    #[test]
    fn launch_sets_and_unsets_environment_without_interpolating_values() {
        let launch = TmuxLaunch {
            window_name: "🤖 actor.1".into(),
            cwd: PathBuf::from("/tmp/work tree"),
            program: "/tmp/exomonad node".into(),
            args: vec!["host".into(), "apostrophe's".into()],
            environment: BTreeMap::from([
                ("EXOMONAD_ACTOR".into(), "1:2 with spaces".into()),
                ("TOKEN".into(), "not shell-expanded: $HOME".into()),
            ]),
            unset_environment: BTreeSet::from(["STALE_TOOL".into()]),
        };
        validate_launch(&launch).unwrap();
        let session = TmuxSession::with_socket("swarm", "sock").unwrap();
        let command = session.spawn_window_command(&launch);
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(&args[..2], ["-L", "sock"]);
        assert!(args.contains(&"EXOMONAD_ACTOR=1:2 with spaces".into()));
        assert!(args.contains(&"TOKEN=not shell-expanded: $HOME".into()));
        assert_eq!(
            &args[args.len() - 3..],
            ["/tmp/exomonad node", "host", "apostrophe's"]
        );
    }

    #[tokio::test]
    async fn pane_launch_preserves_exact_environment_and_literal_arguments() {
        struct Server(String);
        impl Drop for Server {
            fn drop(&mut self) {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test owns this isolated tmux server"
                )]
                let _ = std::process::Command::new("tmux")
                    .args(["-L", &self.0, "kill-server"])
                    .output();
            }
        }
        let server = Server(format!("exomonad-env-{}", uuid::Uuid::new_v4().simple()));
        let session = TmuxSession::with_socket("environment", &server.0).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let cwd = directory.path().join("work;");
        std::fs::create_dir(&cwd).unwrap();
        let shell = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join("sh"))
            .find(|path| path.is_file())
            .expect("declared test tools include sh");
        let literal = [
            "",
            ";",
            "ends;",
            "\\;",
            "ends\\;",
            "\\\\;",
            "tail\\",
            "apostrophe's",
            "$HOME",
            "x=y",
            "line\nbreak",
        ];
        let selected_path = "/selected/runtime/tools:/selected/run/bin";
        let token = "literal $HOME ' \\;";
        let mut launch = TmuxLaunch {
            window_name: "initial;".into(),
            cwd: cwd.clone(),
            program: shell.to_str().unwrap().into(),
            args: vec!["-c".into(), "printf '%s\\0' \"$PATH\" \"$TOKEN\" \"${STALE_TOOL-unset}\" \"$@\" > \"$REPORT\"; read -r ignored".into(), "probe".into()],
            environment: BTreeMap::from([
                ("PATH".into(), selected_path.into()),
                ("TOKEN".into(), token.into()),
            ]),
            unset_environment: BTreeSet::from(["STALE_TOOL".into()]),
        };
        launch
            .args
            .extend(literal.iter().map(|value| (*value).into()));
        for index in 0..3 {
            let report = directory.path().join(format!("report-{index}"));
            launch
                .environment
                .insert("REPORT".into(), report.to_str().unwrap().into());
            if index == 0 {
                session.create(&launch).await.unwrap();
            } else {
                assert!(session
                    .command()
                    .args(["set-environment", "-g", "STALE_TOOL", "inherited"])
                    .status()
                    .await
                    .unwrap()
                    .success());
                launch.window_name = "next;".into();
                if index == 2 {
                    use std::os::unix::fs::PermissionsExt;
                    let executable = directory.path().join("unary-probe");
                    std::fs::write(
                        &executable,
                        format!("#!{}\n{}\n", shell.display(), launch.args[1]),
                    )
                    .unwrap();
                    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
                        .unwrap();
                    launch.program = executable.to_str().unwrap().into();
                    launch.args.clear();
                }
                session.spawn_window(&launch).await.unwrap();
            }
            let expected = [selected_path, token, "unset"]
                .into_iter()
                .chain(
                    literal
                        .iter()
                        .copied()
                        .take(if index == 2 { 0 } else { literal.len() }),
                )
                .map(|value| format!("{value}\0"))
                .collect::<String>();
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let observed = std::fs::read(&report).unwrap_or_default();
                if observed == expected.as_bytes() {
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "pane {index} changed selected environment/argv: {observed:?}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
        session.kill().await.unwrap();
    }

    #[test]
    fn pane_status_is_closed_and_preserves_exit_status() {
        assert_eq!(
            parse_pane_status("0|").unwrap(),
            TmuxPaneStatus {
                dead: false,
                exit_status: None,
            }
        );
        assert_eq!(
            parse_pane_status("1|17").unwrap(),
            TmuxPaneStatus {
                dead: true,
                exit_status: Some(17),
            }
        );
        assert!(parse_pane_status("maybe|17").is_err());
    }

    #[test]
    fn invalid_environment_names_fail_before_tmux() {
        let mut launch = TmuxLaunch {
            window_name: "actor".into(),
            cwd: PathBuf::from("/tmp"),
            program: "node".into(),
            args: Vec::new(),
            environment: BTreeMap::from([("BAD-NAME".into(), "x".into())]),
            unset_environment: BTreeSet::new(),
        };
        assert!(matches!(
            validate_launch(&launch),
            Err(TmuxNodeError::InvalidEnvironmentName(_))
        ));

        launch.environment.clear();
        launch.unset_environment.insert("BAD-NAME".into());
        assert!(matches!(
            validate_launch(&launch),
            Err(TmuxNodeError::InvalidEnvironmentName(_))
        ));

        launch.unset_environment = BTreeSet::from(["SAME".into()]);
        launch.environment.insert("SAME".into(), "value".into());
        assert!(matches!(
            validate_launch(&launch),
            Err(TmuxNodeError::ConflictingEnvironmentName(name)) if name == "SAME"
        ));

        launch.environment.clear();
        launch.unset_environment.clear();
        launch.program = "/tmp/program=assignment".into();
        assert!(matches!(
            validate_launch(&launch),
            Err(TmuxNodeError::InvalidProgram)
        ));
    }

    #[test]
    fn session_names_are_exact_validated_targets() {
        assert_eq!(
            TmuxSessionName::parse("exomonad-tidepool_2")
                .unwrap()
                .as_str(),
            "exomonad-tidepool_2"
        );
        for invalid in ["", "has:target", "has.dot", "has space", "🐟"] {
            assert!(TmuxSessionName::parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[tokio::test]
    async fn dedicated_socket_session_has_exact_create_and_kill_lifecycle() {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let session = TmuxSession::with_socket(
            format!("exomonad_test_{}", &suffix[..8]),
            format!("exomonad-test-{}", &suffix[..8]),
        )
        .unwrap();
        let neighbor = TmuxSession::with_socket(
            format!("exomonad_neighbor_{}", &suffix[..8]),
            format!("exomonad-test-{}", &suffix[..8]),
        )
        .unwrap();
        let launch = TmuxLaunch {
            window_name: "Host".into(),
            cwd: std::env::temp_dir(),
            program: "sleep".into(),
            args: vec!["60".into()],
            environment: BTreeMap::new(),
            unset_environment: BTreeSet::new(),
        };

        let pane = session.create(&launch).await.unwrap();
        assert!(session.exists().await.unwrap());
        assert!(session.list_panes().await.unwrap().contains(&pane));
        assert!(session.create(&launch).await.is_err());

        let mut actor_launch = launch.clone();
        actor_launch.window_name = "RootActor".into();
        let actor_pane = session.spawn_window(&actor_launch).await.unwrap();
        let concurrent = (0..8)
            .map(|index| {
                let session = session.clone();
                let mut launch = launch.clone();
                launch.window_name = format!("ConcurrentActor{index}");
                tokio::spawn(async move { session.spawn_window(&launch).await })
            })
            .collect::<Vec<_>>();
        let mut concurrent_panes = HashSet::new();
        for task in concurrent {
            assert!(concurrent_panes.insert(task.await.unwrap().unwrap()));
        }
        assert!(session
            .list_panes()
            .await
            .unwrap()
            .is_superset(&concurrent_panes));
        session.select_window_for_pane(&actor_pane).await.unwrap();
        let selected = session
            .command()
            .args([
                "display-message",
                "-p",
                "-t",
                session.name.as_str(),
                "#{window_name}",
            ])
            .output()
            .await
            .unwrap();
        assert!(selected.status.success());
        assert_eq!(
            String::from_utf8_lossy(&selected.stdout).trim(),
            "RootActor"
        );

        let foreign_pane = neighbor.create(&launch).await.unwrap();
        assert!(matches!(
            session.select_window_for_pane(&foreign_pane).await,
            Err(TmuxNodeError::PaneNotOwned(_))
        ));
        session.kill_pane(&foreign_pane).await.unwrap();
        assert!(neighbor.list_panes().await.unwrap().contains(&foreign_pane));

        let mut diagnostic_launch = launch.clone();
        diagnostic_launch.window_name = "FailedActor".into();
        diagnostic_launch.program = "sh".into();
        diagnostic_launch.args = vec![
            "-c".into(),
            "sleep 1; printf 'actor launch diagnostic\\n'; exit 17".into(),
        ];
        let diagnostic_pane = session.spawn_window(&diagnostic_launch).await.unwrap();
        session.retain_pane_on_exit(&diagnostic_pane).await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let status = loop {
            let status = session
                .pane_status(&diagnostic_pane)
                .await
                .unwrap()
                .unwrap();
            if status.dead {
                break status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "diagnostic pane did not exit"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        };
        assert_eq!(status.exit_status, Some(17));
        assert!(session
            .capture_pane(&diagnostic_pane, 20)
            .await
            .unwrap()
            .contains("actor launch diagnostic"));
        session.kill_pane(&diagnostic_pane).await.unwrap();

        session.kill().await.unwrap();
        assert!(!session.exists().await.unwrap());
        session.kill().await.unwrap();
        neighbor.kill().await.unwrap();
    }
}
