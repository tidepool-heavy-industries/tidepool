//! Source-only authored workspace, created through the bundle's public CLI.
use serde_json::Value;
use std::io::Write;
use std::{
    fs,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

enum PersonaFixture {
    Commands,
    RetainedReply,
    MissingModule,
}

pub struct Workspace {
    pub root: PathBuf,
    pub path: PathBuf,
    pub executable: PathBuf,
    pub state: PathBuf,
    git: PathBuf,
}
fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            assert!(entry.file_type().unwrap().is_file());
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
impl Workspace {
    pub async fn prepare_commands(endpoint: &str) -> Self {
        Self::prepare_persona(endpoint, PersonaFixture::Commands).await
    }
    pub async fn prepare_reply(endpoint: &str) -> Self {
        Self::prepare_persona(endpoint, PersonaFixture::RetainedReply).await
    }
    pub async fn prepare_missing_module(endpoint: &str) -> Self {
        let workspace = Self::prepare_persona(endpoint, PersonaFixture::MissingModule).await;
        fs::write(
            workspace.path.join(".exomonad/AgentSpec.hs"),
            include_str!("startup_missing_module.hs"),
        )
        .unwrap();
        workspace.git(&["add", ".exomonad/AgentSpec.hs"]);
        workspace.git(&[
            "-c",
            "user.name=Protocol fixture",
            "-c",
            "user.email=protocol@invalid",
            "commit",
            "--quiet",
            "-m",
            "Author missing startup dependency",
        ]);
        workspace
    }
    async fn prepare_persona(endpoint: &str, fixture: PersonaFixture) -> Self {
        let retained_reply_spec = matches!(fixture, PersonaFixture::RetainedReply);
        let temporary = tempfile::Builder::new().prefix("hp-").tempdir().unwrap();
        let root = temporary.keep();
        eprintln!(
            "public protocol workspace retained until confirmed cleanup: {}",
            root.display()
        );
        let path = root.join("work");
        let state = root.join("state");
        fs::create_dir(&path).unwrap();
        fs::create_dir(&state).unwrap();
        let bundle = PathBuf::from(
            std::env::var_os("EXOMONAD_TEST_RUNTIME_BUNDLE")
                .expect("declared matched runtime bundle"),
        );
        let executable = bundle.join("bin/exomonad");
        let record: Value = serde_json::from_slice(
            &fs::read(bundle.join("share/exomonad/runtime-inputs.json")).unwrap(),
        )
        .unwrap();
        let git = PathBuf::from(record["runtime_tools"].as_str().unwrap()).join("bin/git");
        assert!(executable.is_file());
        let workspace = Self {
            root,
            path,
            executable,
            state,
            git,
        };
        workspace.git(&["init", "--quiet"]);
        // The workspace supplies Jev.Operators to every notebook. Pin its
        // core through the same flake admission as a new project.
        let source = PathBuf::from(
            std::env::var_os("TIDEPOOL_JEV_SOURCE_DIR")
                .expect("declared Jev source parcel for Persona"),
        )
        .canonicalize()
        .expect("declared Jev source directory");
        assert!(
            source.join("core/Jev/Core/Json.hs").is_file(),
            "declared Jev parcel contains the imported core module"
        );
        let url = serde_json::to_string(&format!("path:{}", source.display()))
            .unwrap()
            .replace("${", "\\${");
        let flake = format!(
            "{{ inputs.jev-dsl = {{ url = {url}; flake = false; }}; outputs = _: {{}}; }}\n"
        );
        fs::write(workspace.path.join("flake.nix"), flake).unwrap();
        workspace.cli(&["new"], None).await;
        let seed = PathBuf::from(
            std::env::var_os("EXOMONAD_PERSONA_SEED").expect("declared Persona source parcel"),
        );
        copy_tree(&seed.join(".exomonad"), &workspace.path.join(".exomonad"));
        let authored = workspace.path.join(".exomonad");
        if retained_reply_spec {
            // The reply history exercises the authored full tool row, hook and
            // startup policy, rather than substituting the current seed spec.
            fs::write(
                authored.join("Persona/Memory.hs"),
                include_str!("reply_persona_memory.hs"),
            )
            .unwrap();
            fs::write(
                authored.join("Persona/Orientation.hs"),
                include_str!("reply_persona_orientation.hs"),
            )
            .unwrap();
            fs::write(
                authored.join("Persona/Context.hs"),
                include_str!("reply_persona_context.hs"),
            )
            .unwrap();
            fs::write(
                authored.join("Persona/Reentry.hs"),
                include_str!("reply_persona_reentry.hs"),
            )
            .unwrap();
            fs::write(
                authored.join("Persona/Spec.hs"),
                include_str!("reply_persona_spec.hs"),
            )
            .unwrap();
            fs::write(
                authored.join("Persona/Workbench.hs"),
                include_str!("reply_persona_workbench.hs"),
            )
            .unwrap();
            // Root admission instantiates the catalog row; the child fixtures
            // separately select their authored delegable rows.
            fs::write(
                authored.join("AgentSpec.hs"),
                "module AgentSpec (agentSpec) where\nimport Persona.Spec (agentSpec)\n",
            )
            .unwrap();
        } else {
            fs::write(authored.join("AgentSpec.hs"), "{-# LANGUAGE FlexibleContexts, NoMonomorphismRestriction #-}\nmodule AgentSpec (agentSpec) where\nimport qualified Persona.Spec as Persona\nagentSpec = Persona.runtimeSpec\n").unwrap();
        }
        let key = workspace.root.join("provider-key");
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&key)
            .unwrap();
        writeln!(file, "{}", super::provider_http::KEY).unwrap();
        let secret = workspace.root.join("browser-secret");
        fs::write(&secret, "public-protocol-session-secret-32-bytes").unwrap();
        let q = |path: &Path| toml::Value::String(path.to_string_lossy().into_owned()).to_string();
        // The public CLI owns its compiler. This test has no outer daemon.
        let compiler = match fixture {
            PersonaFixture::Commands => "[compiler]\nworkers = 1\nlanes = 2\nforeground_jobs = 2\n",
            PersonaFixture::RetainedReply | PersonaFixture::MissingModule => "",
        };
        let config = format!(
            r#"[defaults]
model = {{ backend = "deepseek", model = "deepseek-flash" }}
reasoning = {{ backend = "deepseek", effort = "high" }}
{compiler}[haskell]
source_roots = [".", "workspace"]
modules = ["AgentSpec", "Persona.FileTools", "Persona.Patch", "Persona.Memory", "Persona.Spec", "Persona.Orientation", "Persona.Context"]
spec = "AgentSpec.agentSpec"
[haskell.flake_sources]
jev-dsl = ["core"]
[prompts]
base = "prompts/base.md"
agent = "prompts/agent.md"
api_guide = "prompts/api-guide.md"
[launch]
systemd_slice = "tidepool-completion-build.slice"
[launch.embedded]
listen = "127.0.0.1:0"
public_origin_scheme = "http"
credential_file = {key}
session_secret_file = {secret}
provider = "deepseek"
concurrent_jobs = 2
[inference]
profile = "offline"
[inference.providers.offline]
backend = "deepseek"
endpoint = {endpoint}
credential_file = {key}
[inference.models.primary]
provider = "offline"
model = "deepseek-flash"
allowed_efforts = ["high"]
effort = "high"
[inference.profiles.offline]
default = "primary"
allowed = ["primary"]
"#,
            key = q(&key),
            secret = q(&secret),
            endpoint = toml::Value::String(endpoint.into())
        );
        fs::write(authored.join("config.toml"), config).unwrap();
        let memory = authored.join("state/memory");
        fs::create_dir_all(&memory).unwrap();
        fs::write(memory.join("persona.md"), "public-protocol-persona-memory").unwrap();
        fs::write(memory.join("human.md"), "public-protocol-human-memory").unwrap();
        fs::write(
            memory.join("curiosities.md"),
            "public-protocol-curiosity-memory",
        )
        .unwrap();
        workspace.git(&["add", "."]);
        workspace.git(&[
            "-c",
            "user.name=Protocol fixture",
            "-c",
            "user.email=protocol@invalid",
            "commit",
            "--quiet",
            "-m",
            "Authored public protocol workspace",
        ]);
        workspace
    }
    pub fn revision(&self) -> String {
        self.git(&["rev-parse", "--verify", "HEAD"])
            .trim()
            .to_owned()
    }
    pub fn has_uncommitted_changes(&self) -> bool {
        !self
            .git(&["status", "--porcelain", "--untracked-files=normal"])
            .is_empty()
    }
    fn git(&self, args: &[&str]) -> String {
        let output = Command::new(&self.git)
            .current_dir(&self.path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    pub async fn command(&self, args: &[&str], report: Option<&Path>) -> std::process::Output {
        let mut command = Command::new(&self.executable);
        command
            .current_dir(&self.path)
            .args(args)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CACHE_HOME", self.root.join("cache"));
        if let Some(report) = report {
            command.arg("--report").arg(report);
        }
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }
    pub fn report(output: &std::process::Output, path: &Path) -> Value {
        let value: Value =
            serde_json::from_slice(&fs::read(path).expect("CLI writes typed lifecycle report"))
                .unwrap();
        assert!(
            output.status.success(),
            "CLI: report={value}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(value["schema"], 1);
        assert_eq!(value["kind"], "exomonad-lifecycle");
        assert_eq!(value["result"]["outcome"], "succeeded", "{value}");
        value
    }
    pub async fn cli(&self, args: &[&str], report: Option<&Path>) -> Option<Value> {
        let output = self.command(args, report).await;
        match report {
            Some(path) => Some(Self::report(&output, path)),
            None => {
                assert!(
                    output.status.success(),
                    "CLI {args:?}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                None
            }
        }
    }
}
