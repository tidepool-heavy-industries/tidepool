//! Run-owned native inputs. The package owner issues and verifies their bytes;
//! the host consumes its typed launch projection without rediscovering inputs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub(super) const RUNTIME_INPUTS_ENV: &str = "EXOMONAD_RUNTIME_INPUTS";

pub(super) const FORBIDDEN_OVERRIDES: &[&str] = &[
    "TIDEPOOL_CONFIG_DIR",
    "TIDEPOOL_TOOLCHAIN_STAMP",
    "TIDEPOOL_TOOLCHAIN_HANDSHAKE",
    "TIDEPOOL_OWNED_COMPILER_SERVICE",
    "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "LD_AUDIT",
];

// The serialized names are process environment syntax, not open-ended launch
// policy. Credentials remain with the provider's external credential owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, serde::Serialize)]
enum RuntimeVariable {
    #[serde(rename = "PATH")]
    Path,
    #[serde(rename = "TIDEPOOL_EXTRACT")]
    Frontend,
    #[serde(rename = "TIDEPOOL_EXTRACT_WORKER")]
    Worker,
    #[serde(rename = "TIDEPOOL_GHC_LIBDIR")]
    GhcLibdir,
    #[serde(rename = "TIDEPOOL_COMPILER_DEPLOYMENT")]
    Deployment,
    #[serde(rename = "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG")]
    ServiceSource,
    #[serde(rename = "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256")]
    ServiceSourceDigest,
    #[serde(rename = "TIDEPOOL_PRELUDE_DIR")]
    Prelude,
    #[serde(rename = "EXOMONAD_EMBEDDED_ASSET_ROOT")]
    Assets,
    #[serde(rename = "EXOMONAD_WORKSPACE_GITLINK")]
    WorkspaceGitlink,
    #[serde(rename = "EXOMONAD_WORKSPACE_GIT_BUNDLE")]
    WorkspaceBundle,
    #[serde(rename = "EXOMONAD_NIX_BIN")]
    Nix,
    #[serde(rename = "EXOMONAD_RUNTIME_INPUTS")]
    Inputs,
}

impl RuntimeVariable {
    const ALL: [Self; 13] = [
        Self::Path,
        Self::Frontend,
        Self::Worker,
        Self::GhcLibdir,
        Self::Deployment,
        Self::ServiceSource,
        Self::ServiceSourceDigest,
        Self::Prelude,
        Self::Assets,
        Self::WorkspaceGitlink,
        Self::WorkspaceBundle,
        Self::Nix,
        Self::Inputs,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Path => "PATH",
            Self::Frontend => "TIDEPOOL_EXTRACT",
            Self::Worker => "TIDEPOOL_EXTRACT_WORKER",
            Self::GhcLibdir => "TIDEPOOL_GHC_LIBDIR",
            Self::Deployment => "TIDEPOOL_COMPILER_DEPLOYMENT",
            Self::ServiceSource => "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
            Self::ServiceSourceDigest => "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256",
            Self::Prelude => "TIDEPOOL_PRELUDE_DIR",
            Self::Assets => "EXOMONAD_EMBEDDED_ASSET_ROOT",
            Self::WorkspaceGitlink => "EXOMONAD_WORKSPACE_GITLINK",
            Self::WorkspaceBundle => "EXOMONAD_WORKSPACE_GIT_BUNDLE",
            Self::Nix => "EXOMONAD_NIX_BIN",
            Self::Inputs => RUNTIME_INPUTS_ENV,
        }
    }
}

pub(super) fn environment_names() -> impl Iterator<Item = &'static str> {
    RuntimeVariable::ALL.into_iter().map(RuntimeVariable::name)
}

#[derive(Debug, thiserror::Error)]
pub(super) enum RuntimeInputError {
    #[error("launch through the local runtime entrypoint: {RUNTIME_INPUTS_ENV} is missing")]
    MissingSelection,
    #[error("cannot read runtime inputs at {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid runtime input record at {path}: {source}")]
    Decode {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("unsupported runtime input format at {0}")]
    UnsupportedFormat(PathBuf),
    #[error("runtime input path is not its canonical owned path: {0}")]
    InvalidPath(PathBuf),
    #[error("cannot execute the runtime input owner: {0}")]
    Invoke(#[source] std::io::Error),
    #[error("runtime input owner refused: {kind:?}: {message}")]
    Refused { kind: RefusalKind, message: String },
    #[error("runtime input owner returned an invalid response (exit {code:?}): {source}")]
    Protocol {
        code: Option<i32>,
        source: serde_json::Error,
    },
    #[error("runtime input owner returned an invalid launch projection: {0}")]
    InvalidProjection(&'static str),
    #[error("retained runtime refuses ambient override {0}")]
    AmbientOverride(&'static str),
}

#[derive(Debug, Deserialize)]
pub(super) enum RefusalKind {
    InvalidInputs,
    Io,
    Command,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    schema: u32,
    kind: String,
    error: RefusalDetail,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefusalDetail {
    kind: RefusalKind,
    message: String,
}

// This is only the bootstrap projection. Inventory validation belongs to the
// issuer, so it is deliberately not duplicated in this decoder.
#[derive(Deserialize)]
struct Bootstrap {
    schema: u32,
    kind: RuntimeKind,
    issuer: Issuer,
}

#[derive(Deserialize, PartialEq)]
enum RuntimeKind {
    #[serde(rename = "exomonad-local-runtime")]
    Local,
    #[serde(rename = "exomonad-run-runtime")]
    Run,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Issuer {
    python: PathBuf,
    qualification: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Programs {
    pub host: PathBuf,
    pub view_helper: PathBuf,
    pub frontend: PathBuf,
    pub worker: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunRuntimeInputs {
    schema: u32,
    run_root: PathBuf,
    pub programs: Programs,
    environment: BTreeMap<RuntimeVariable, String>,
    pub compiler_deployment: PathBuf,
    issuer: Issuer,
}

impl RunRuntimeInputs {
    pub fn environment(&self) -> BTreeMap<String, String> {
        self.environment
            .iter()
            .map(|(key, value)| (key.name().to_owned(), value.clone()))
            .collect()
    }

    pub fn compiler_authority(
        &self,
    ) -> Result<tidepool_toolchain::toolchain::CompilerDeploymentAuthority, RuntimeInputError> {
        let path = &self.compiler_deployment;
        let bytes = std::fs::read(path).map_err(|source| RuntimeInputError::Read {
            path: path.clone(),
            source,
        })?;
        serde_json::from_slice(&bytes).map_err(|source| RuntimeInputError::Decode {
            path: path.clone(),
            source,
        })
    }

    pub fn validate_host_environment(&self) -> Result<(), RuntimeInputError> {
        if canonical(&std::env::current_exe().map_err(RuntimeInputError::Invoke)?)?
            != self.programs.host
        {
            return Err(RuntimeInputError::InvalidProjection("host executable"));
        }
        validate_environment(&self.run_root, &self.environment, |name| {
            std::env::var_os(name)
        })
    }

    pub async fn retain(root: &Path) -> Result<Self, RuntimeInputError> {
        let selected = std::env::var_os(RUNTIME_INPUTS_ENV)
            .map(PathBuf::from)
            .ok_or(RuntimeInputError::MissingSelection)?;
        let issuer = read_issuer(&selected, RuntimeKind::Local)?;
        let current = std::env::current_exe().map_err(RuntimeInputError::Invoke)?;
        let output = invoke(
            &issuer,
            &[
                Path::new("retain-run-runtime"),
                Path::new("--runtime"),
                &selected,
                Path::new("--run-root"),
                root,
                Path::new("--expect-host"),
                &current,
            ],
        )
        .await?;
        Self::decode(&output, root)
    }

    pub async fn reopen(root: &Path) -> Result<Self, RuntimeInputError> {
        let issuer = read_issuer(&root.join("runtime-inputs.json"), RuntimeKind::Run)?;
        if issuer.qualification != root.join("runtime/qualification.py") {
            return Err(RuntimeInputError::InvalidPath(issuer.qualification));
        }
        let output = invoke(
            &issuer,
            &[
                Path::new("verify-run-runtime"),
                Path::new("--run-root"),
                root,
            ],
        )
        .await?;
        Self::decode(&output, root)
    }

    fn decode(bytes: &[u8], root: &Path) -> Result<Self, RuntimeInputError> {
        let result: Self =
            serde_json::from_slice(bytes).map_err(|source| RuntimeInputError::Protocol {
                code: Some(0),
                source,
            })?;
        if result.schema != 1 || result.run_root != canonical(root)? {
            return Err(RuntimeInputError::InvalidProjection("run identity"));
        }
        for (actual, name) in [
            (&result.programs.host, "exomonad"),
            (&result.programs.view_helper, "exomonad-view-helper"),
            (&result.programs.frontend, "tidepool-extract"),
            (&result.programs.worker, "tidepool-extract-worker"),
        ] {
            if *actual != result.run_root.join("bin").join(name) {
                return Err(RuntimeInputError::InvalidPath(actual.clone()));
            }
        }
        if result.compiler_deployment != result.run_root.join("compiler-deployment.json")
            || result.issuer.qualification != result.run_root.join("runtime/qualification.py")
        {
            return Err(RuntimeInputError::InvalidProjection(
                "retained issuer or compiler deployment",
            ));
        }
        validate_issuer(&result.issuer)?;
        if RuntimeVariable::ALL
            .iter()
            .any(|key| !result.environment.contains_key(key))
        {
            return Err(RuntimeInputError::InvalidProjection(
                "missing runtime environment",
            ));
        }
        for (key, path) in [
            (RuntimeVariable::Frontend, &result.programs.frontend),
            (RuntimeVariable::Worker, &result.programs.worker),
            (RuntimeVariable::Deployment, &result.compiler_deployment),
            (
                RuntimeVariable::Inputs,
                &result.run_root.join("runtime-inputs.json"),
            ),
        ] {
            if result.environment.get(&key).map(Path::new) != Some(path.as_path()) {
                return Err(RuntimeInputError::InvalidProjection(key.name()));
            }
        }
        Ok(result)
    }
}

fn validate_environment(
    run_root: &Path,
    selected: &BTreeMap<RuntimeVariable, String>,
    read: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), RuntimeInputError> {
    if read("TIDEPOOL_EXTRACT_DAEMON_SOCKET").as_deref()
        != Some(run_root.join("compiler.sock").as_os_str())
    {
        return Err(RuntimeInputError::InvalidProjection(
            "TIDEPOOL_EXTRACT_DAEMON_SOCKET",
        ));
    }
    for name in FORBIDDEN_OVERRIDES {
        if read(name).is_some() {
            return Err(RuntimeInputError::AmbientOverride(name));
        }
    }
    for (key, value) in selected {
        if read(key.name()).as_deref() != Some(std::ffi::OsStr::new(value)) {
            return Err(RuntimeInputError::InvalidProjection(key.name()));
        }
    }
    Ok(())
}

fn canonical(path: &Path) -> Result<PathBuf, RuntimeInputError> {
    path.canonicalize()
        .map_err(|source| RuntimeInputError::Read {
            path: path.into(),
            source,
        })
}

fn read_issuer(path: &Path, kind: RuntimeKind) -> Result<Issuer, RuntimeInputError> {
    if canonical(path)? != path {
        return Err(RuntimeInputError::InvalidPath(path.into()));
    }
    let bytes = std::fs::read(path).map_err(|source| RuntimeInputError::Read {
        path: path.into(),
        source,
    })?;
    let record: Bootstrap =
        serde_json::from_slice(&bytes).map_err(|source| RuntimeInputError::Decode {
            path: path.into(),
            source,
        })?;
    if record.schema != 1 || record.kind != kind {
        return Err(RuntimeInputError::UnsupportedFormat(path.into()));
    }
    validate_issuer(&record.issuer)?;
    Ok(record.issuer)
}

fn validate_issuer(issuer: &Issuer) -> Result<(), RuntimeInputError> {
    for path in [&issuer.python, &issuer.qualification] {
        if canonical(path)? != *path {
            return Err(RuntimeInputError::InvalidPath(path.clone()));
        }
    }
    if !issuer.python.starts_with("/nix/store") {
        return Err(RuntimeInputError::InvalidPath(issuer.python.clone()));
    }
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "CLI invokes the package-owned runtime admission and validation boundary"
)]
async fn invoke(issuer: &Issuer, args: &[&Path]) -> Result<Vec<u8>, RuntimeInputError> {
    let output = tokio::process::Command::new(&issuer.python)
        .arg("-I")
        .arg(&issuer.qualification)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(RuntimeInputError::Invoke)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let refusal: Refusal =
        serde_json::from_slice(&output.stderr).map_err(|source| RuntimeInputError::Protocol {
            code: output.status.code(),
            source,
        })?;
    if refusal.schema != 1 || refusal.kind != "runtime-input-error" {
        return Err(RuntimeInputError::InvalidProjection("refusal protocol"));
    }
    Err(RuntimeInputError::Refused {
        kind: refusal.error.kind,
        message: refusal.error.message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_retained_inputs_never_become_fresh_admission() {
        let directory = tempfile::tempdir().unwrap();
        let error = RunRuntimeInputs::reopen(directory.path())
            .await
            .unwrap_err();
        assert!(matches!(error, RuntimeInputError::Read { source, .. }
            if source.kind() == std::io::ErrorKind::NotFound));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn launch_projection_refuses_credentials_and_unmanaged_toolchain_overrides() {
        for key in [
            "OPENAI_API_KEY",
            "DEEPSEEK_API_KEY",
            "LD_LIBRARY_PATH",
            "TIDEPOOL_TOOLCHAIN_HANDSHAKE",
        ] {
            let json = serde_json::json!({key: "unexpected"});
            assert!(
                serde_json::from_value::<BTreeMap<RuntimeVariable, String>>(json).is_err(),
                "{key}"
            );
        }
        for variable in RuntimeVariable::ALL {
            let json = serde_json::to_value(variable).unwrap();
            assert_eq!(json, variable.name());
        }
    }

    #[test]
    fn run_bootstrap_refuses_local_runtime_record() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("runtime-inputs.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "schema": 1,
                "kind": "exomonad-local-runtime",
                "issuer": {"python": "/not-executed/python", "qualification": "/not-executed/owner"}
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            read_issuer(&path, RuntimeKind::Run),
            Err(RuntimeInputError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn matching_selected_inputs_do_not_admit_ambient_authority_overrides() {
        let root = Path::new("/run");
        let selected = BTreeMap::from([(RuntimeVariable::Frontend, "/run/bin/compiler".into())]);
        let matching = |key: &str| {
            if key == "TIDEPOOL_EXTRACT_DAEMON_SOCKET" {
                return Some(root.join("compiler.sock").into_os_string());
            }
            selected
                .iter()
                .find(|(k, _)| k.name() == key)
                .map(|(_, value)| std::ffi::OsString::from(value))
        };
        assert!(validate_environment(root, &selected, matching).is_ok());
        assert!(matches!(
            validate_environment(root, &selected, |key| {
                if key == "TIDEPOOL_EXTRACT" {
                    None
                } else {
                    matching(key)
                }
            }),
            Err(RuntimeInputError::InvalidProjection("TIDEPOOL_EXTRACT"))
        ));
        for name in FORBIDDEN_OVERRIDES {
            assert!(matches!(validate_environment(root, &selected, |key| {
                if key == *name { Some("override".into()) } else { matching(key) }
            }), Err(RuntimeInputError::AmbientOverride(actual)) if actual == *name));
        }
    }

    #[test]
    fn host_requires_its_run_owned_compiler_socket() {
        let root = Path::new("/run/current");
        let selected = BTreeMap::new();
        for socket in [None, Some("/run/another/compiler.sock")] {
            assert!(matches!(
                validate_environment(root, &selected, |_| socket.map(Into::into)),
                Err(RuntimeInputError::InvalidProjection(
                    "TIDEPOOL_EXTRACT_DAEMON_SOCKET"
                ))
            ));
        }
        assert!(
            validate_environment(root, &selected, |key| {
                (key == "TIDEPOOL_EXTRACT_DAEMON_SOCKET")
                    .then(|| root.join("compiler.sock").into_os_string())
            })
            .is_ok()
        );
    }
}
