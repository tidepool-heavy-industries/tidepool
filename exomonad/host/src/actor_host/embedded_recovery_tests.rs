use super::test_campaign::persisted_root_owner;
use super::*;
use harness::transport::{ResponsesTurn, TransportError, Usage};
use serde_json::json;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct RecoveryPersonaJev {
    root: PathBuf,
    phase: String,
    calls: AtomicUsize,
}

impl exomonad_actor::JevBackend for RecoveryPersonaJev {
    fn ask(
        &self,
        _packet: String,
    ) -> futures_util::future::BoxFuture<'_, Result<String, exomonad_actor::JevCallFailure>> {
        Box::pin(async move {
            let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            std::fs::write(
                self.root.join(format!("{}.jev-calls", self.phase)),
                count.to_string(),
            )
            .unwrap();
            Err(exomonad_actor::JevCallFailure::JevTransport(
                "arrival and refresh must not ask Jev".into(),
            ))
        })
    }
}

const PROCESS_TEST: &str =
    "actor_host::embedded_recovery_tests::process_helpers::production_recovery_process";
const SECRET: &str = "offline-production-recovery-secret-is-long-enough";
const INTERRUPTED_CALL: &str = "interrupted-notebook";
const INTERRUPTED_SOURCE: &str = include_str!("fixtures/embedded_interrupted_effect.hs");

#[derive(Clone, Copy)]
enum RecoveryObservation {
    Cell(&'static str),
    Status(&'static str),
}

struct RecoveryTransport {
    root: PathBuf,
    phase: String,
    requests: std::sync::Mutex<Vec<harness::model::RequestId>>,
}
impl RecoveryTransport {
    fn assert_authored_value(&self, output: &serde_json::Value, expected: &str) {
        // Readiness carries the actor actually admitted in this process. The
        // display receipt selects its retained page, not the aggregate model text.
        let ready: serde_json::Value = serde_json::from_slice(
            &std::fs::read(self.root.join(format!("{}.ready", self.phase))).unwrap(),
        )
        .unwrap();
        let actor: ActorRef = serde_json::from_value(ready["actor"].clone()).unwrap();
        let run = self.root.join("run");
        let store = harness::store::Store::open(run.join("harness/store.sqlite")).unwrap();
        assert_eq!(
            super::test_campaign::retained_committed_display_text(
                &store,
                &super::test_campaign::actor_output_origin(&super::runtime_namespace(&run), actor),
                output,
            ),
            expected,
            "{output}"
        );
    }
}

#[async_trait::async_trait]
impl harness::engine::ResponsesTransport for RecoveryTransport {
    fn response_contract(
        &self,
    ) -> Result<
        (
            harness::transport::ResponsesRoute,
            harness::transport::ResponsesProtocol,
        ),
        harness::transport::TransportError,
    > {
        Ok((
            harness::transport::ResponsesRoute::ChatGptPlan,
            harness::transport::ResponsesProtocol::Standard,
        ))
    }

    async fn create(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        let request = prepared.request().clone();
        let count = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(prepared.request_id().clone());
            std::fs::write(
                self.root.join(format!("{}.calls", self.phase)),
                serde_json::to_vec(&*requests).unwrap(),
            )
            .unwrap();
            requests.len()
        };
        if matches!(
            self.phase.as_str(),
            "persona-original" | "persona-recovered"
        ) {
            std::fs::write(
                self.root.join(format!("{}.request.json", self.phase)),
                serde_json::to_vec(&request).unwrap(),
            )
            .unwrap();
        }
        if self.phase.starts_with("coherent-") {
            std::fs::write(
                self.root
                    .join(format!("{}.request-{count}.json", self.phase)),
                serde_json::to_vec(&(prepared.request_id(), &request)).unwrap(),
            )
            .unwrap();
            // Lose the first response before any output escapes. Harness retries
            // that exact input without a new Send or an extra application wake.
            let count = if self.phase == "coherent-recovered" {
                if count == 1 {
                    return harness::transport::sse::ResponseAssembly::default().finish();
                }
                count - 1
            } else {
                count
            };
            use RecoveryObservation::{Cell, Status};
            let sources: &[(&str, RecoveryObservation)] = if self.phase == "coherent-original" {
                &[
                    (
                        "stage-b",
                        Cell(include_str!("fixtures/coherent_recovery_stage_b.hs")),
                    ),
                    (
                        "publish-b",
                        Cell(include_str!("fixtures/coherent_recovery_publish_b.hs")),
                    ),
                    (
                        "bind-b",
                        Cell(include_str!("fixtures/coherent_recovery_bind_b.hs")),
                    ),
                    ("original-heap", Status("recovery")),
                ]
            } else {
                &[
                    ("before-values", Status("recovery")),
                    (
                        "observe-b",
                        Cell(include_str!("fixtures/coherent_recovery_observe_b.hs")),
                    ),
                    ("after-values", Status("recovery")),
                    ("live-values", Status("bindings")),
                ]
            };
            assert!(count <= sources.len() + 1);
            if count > 1 {
                let (previous, observation) = sources[count - 2];
                let item = request
                    .input
                    .iter()
                    .find(|item| {
                        item.0["type"] == "function_call_output" && item.0["call_id"] == previous
                    })
                    .unwrap();
                let output: serde_json::Value =
                    serde_json::from_str(item.0["output"].as_str().unwrap()).unwrap();
                assert_eq!(output["status"], "committed", "{output}");
                if matches!(observation, Cell(_)) {
                    self.assert_authored_value(&output, "True");
                }
                std::fs::write(
                    self.root.join(format!("{}.{previous}.json", self.phase)),
                    serde_json::to_vec(&output).unwrap(),
                )
                .unwrap();
            }
            let items = if count <= sources.len() {
                let (call, observation) = sources[count - 1];
                let (name, args) = match observation {
                    Cell(source) => (exomonad_actor::HASKELL_TOOL, json!({"source":source})),
                    Status(view) => ("status", json!({"view":view})),
                };
                vec![super::test_campaign::scripted_tool_call(
                    call,
                    name,
                    harness::item::ToolInput::Function(args),
                )]
            } else {
                vec![harness::item::Item(
                    json!({"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"retained coherent history"}]}),
                )]
            };
            return Ok(ResponsesTurn {
                response_id: format!("{}-{count}", self.phase),
                items,
                usage: Usage::default(),
            });
        }
        if self.phase == "persona-original" {
            let source = match count {
                1 => Some((
                    "persona-refresh",
                    include_str!("fixtures/startup_persona_refresh.hs"),
                )),
                2 | 3 => {
                    let call = if count == 2 {
                        "persona-refresh"
                    } else {
                        "persona-native-refusal"
                    };
                    let item = request
                        .input
                        .iter()
                        .find(|item| {
                            item.0["type"] == "function_call_output" && item.0["call_id"] == call
                        })
                        .expect("real synchronous persona call settled before next inference");
                    let output: serde_json::Value =
                        serde_json::from_str(item.0["output"].as_str().unwrap()).unwrap();
                    assert!(
                        matches!(output["status"].as_str(), Some("committed" | "completed")),
                        "{output}"
                    );
                    assert!(
                        output["items"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|item| item["status"] == "committed"),
                        "{output}"
                    );
                    self.assert_authored_value(&output, "True");
                    std::fs::write(
                        self.root.join(format!("{}.{call}.json", self.phase)),
                        serde_json::to_vec(&output).unwrap(),
                    )
                    .unwrap();
                    if count == 2 {
                        Some((
                            "persona-native-refusal",
                            include_str!("fixtures/startup_persona_refuse_native.hs"),
                        ))
                    } else {
                        None
                    }
                }
                _ => panic!("persona fixture exceeded its three-request history"),
            };
            let items = match source {
                Some((call, source)) => vec![super::test_campaign::scripted_tool_call(
                    call,
                    "haskell",
                    harness::item::ToolInput::Function(json!({"source":source})),
                )],
                None => vec![harness::item::Item(
                    json!({"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"retained persona history"}]}),
                )],
            };
            return Ok(ResponsesTurn {
                response_id: format!("{}-{count}", self.phase),
                items,
                usage: Usage::default(),
            });
        }
        if self.phase == "interrupt-original" && count >= 3 {
            if count > 3 {
                let outcome = request
                    .input
                    .iter()
                    .find(|item| {
                        item.0["type"] == "function_call_output"
                            && item.0["call_id"] == INTERRUPTED_CALL
                    })
                    .map(|item| &item.0["output"]);
                panic!("notebook returned before the host was stopped at the form: {outcome:?}");
            }
            return Ok(ResponsesTurn {
                response_id: format!("{}-{count}", self.phase),
                items: vec![super::test_campaign::haskell_call(
                    INTERRUPTED_CALL,
                    INTERRUPTED_SOURCE,
                )],
                usage: Usage::default(),
            });
        }
        let publish = matches!(
            self.phase.as_str(),
            "publish-original" | "interrupt-original"
        );
        if publish || self.phase == "execute-original" {
            assert!(
                count <= 2,
                "the first successor must already contain the final resident result"
            );
            let call = format!("{}-cell", self.phase);
            let items = if count == 1 {
                let source = if publish {
                    tidepool_testing::fixture_source(
                        "exomonad/host/src/actor_host/fixtures/embedded_cold_declaration.hs",
                    )
                } else {
                    "display (case coldAnswer of RecoveryBox value -> value)".to_owned()
                };
                vec![harness::item::Item(json!({
                    "type":"function_call", "call_id":call,
                    "name":"haskell", "arguments":{"source":source},
                }))]
            } else {
                let item = request
                    .input
                    .iter()
                    .find(|item| {
                        item.0["type"] == "function_call_output" && item.0["call_id"] == call
                    })
                    .expect("the first successor must contain the settled original result");
                let output: serde_json::Value =
                    serde_json::from_str(item.0["output"].as_str().unwrap()).unwrap();
                assert!(
                    matches!(output["status"].as_str(), Some("committed" | "completed")),
                    "real resident cell did not commit: {output}"
                );
                let receipts = output["items"].as_array().unwrap();
                assert!(
                    receipts.iter().all(|item| item["status"] == "committed"),
                    "resident item failed: {output}"
                );
                if publish {
                    assert!(
                        receipts.iter().any(|item| item["installedBindings"]
                            .as_array()
                            .is_some_and(|names| names.iter().any(|name| name == "coldAnswer"))),
                        "original declaration did not install its certified value: {output}"
                    );
                } else {
                    assert_eq!(output["total"], 1, "{output}");
                    assert_eq!(output["nextIndex"], 1, "{output}");
                    assert_eq!(receipts.len(), 1, "{output}");
                    self.assert_authored_value(&output, "42");
                }
                vec![harness::item::Item(
                    json!({"type":"message","role":"assistant",
                    "phase":"final_answer","content":[{"type":"output_text","text":"The resident cell settled."}]}),
                )]
            };
            return Ok(ResponsesTurn {
                response_id: format!("{}-{count}", self.phase),
                items,
                usage: Usage::default(),
            });
        }
        Ok(ResponsesTurn {
            response_id: format!("{}-{count}", self.phase),
            items: vec![harness::item::Item(
                json!({"type":"message","role":"assistant",
                "phase":"final_answer","content":[{"type":"output_text","text":"retained conversation"}]}),
            )],
            usage: Usage::default(),
        })
    }
}

fn configuration(root: &Path) -> ActorHostConfig {
    let startup_driver = root.join("startup-driver");
    ActorHostConfig {
        run_id: "run".into(),
        systemd_slice: None,
        source_exclude: vec![],
        source_import: Default::default(),
        command_resources: None,
        exomonad_executable: std::env::current_exe().unwrap(),
        workspace_inputs: None,
        haskell_root: if startup_driver.exists() {
            startup_driver
        } else {
            crate::haskell_sources::ensure_exomonad_haskell().unwrap()
        },
        workspace: root.join("project"),
        run_directory: tidepool_atomic_write::DirectoryAnchor::open_existing(root)
            .unwrap()
            .child("run")
            .unwrap(),
        root_binding_path: root.join("root-binding.json"),

        embedded: Some(crate::exomonad::EmbeddedLaunchConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Http,
            public_origin: None,
            asset_root: super::test_campaign::hosted_browser_assets(),
            browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
            session_secret_file: Some(root.join("secret")),
            provider: exomonad_actor::Backend::OpenAIPlan,
            inference_limits: Default::default(),
            credential_file: root.join("auth.json"),
            compaction_input_tokens: 1_000_000,
            concurrent_jobs: 1,
        }),
        inference_auth: None,
        tmux_session: "unused-for-embedded-recovery".into(),
        model: exomonad_actor::Model::for_backend(
            exomonad_actor::Backend::OpenAIPlan,
            "test-model",
        ),
        reasoning: Reasoning::OpenAIReasoning(exomonad_actor::OpenAIReasoning::OpenAILow),

        pane_environment: BTreeMap::new(),
        jev: Some(exomonad_actor::unconfigured_jev()),
    }
}

fn recovery_project(config: &ActorHostConfig) -> test_campaign::FixtureProject {
    let mut project = test_campaign::FixtureProject::new(
        config.workspace.clone(),
        config.run_directory.clone(),
        config.run_id.clone(),
        config.embedded.clone(),
    );
    project.jev = config.jev.clone();
    project
}

fn select_workspace(project: &mut test_campaign::FixtureProject) {
    test_campaign::finalize_fixture_workspace(
        project,
        test_campaign::WorkspacePreparation::FreshScripted,
    )
    .unwrap();
    crate::exomonad::source::SourceLayer::new(project.run_directory.path())
        .ensure_active(project.selected_workspace())
        .unwrap();
}

mod process_helpers {
    use super::*;

    #[test]
    #[ignore = "private subprocess entry for the owning production recovery test"]
    fn production_recovery_process() {
        let root = PathBuf::from(
            std::env::var_os("TIDEPOOL_RECOVERY_TEST_ROOT")
                .expect("production recovery parent must supply TIDEPOOL_RECOVERY_TEST_ROOT"),
        );
        let phase = std::env::var("TIDEPOOL_RECOVERY_TEST_PHASE")
            .expect("production recovery parent must supply TIDEPOOL_RECOVERY_TEST_PHASE");
        super::super::test_campaign::ensure_campaign_tracing();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let refusal = runtime.block_on(async {
            let mut config = configuration(&root);
            // These histories author/reopen source around an already admitted
            // journal fixture. They share configuration derivation with launch;
            // the deliberately broken bootstrap control retains its raw input.
            let mut project = recovery_project(&config);
            if matches!(phase.as_str(), "persona-original" | "persona-recovered") {
                if phase == "persona-original" {
                    super::super::startup_persona_acceptance_tests::configure_persona(&mut project, super::super::startup_persona_acceptance_tests::PersonaSpec::Companion, |_, _| {});
                }
                project.jev = Some(Arc::new(RecoveryPersonaJev { root: root.clone(), phase: phase.clone(), calls: AtomicUsize::new(0) }));
            }
            if phase.starts_with("coherent-") {
                if phase == "coherent-original" {
                    super::super::startup_persona_acceptance_tests::configure_persona(&mut project, super::super::startup_persona_acceptance_tests::PersonaSpec::Companion, |workspace, project| {
                        let authored = workspace.join(".exomonad");
                        std::fs::create_dir_all(authored.join("Project")).unwrap();
                        std::fs::create_dir_all(workspace.join("reload-inputs")).unwrap();
                        for (path, body) in [
                            (".exomonad/Project/Work.hs", include_str!("fixtures/coherent_reload_work_a.hs")),
                            (".exomonad/AgentSpec.hs", include_str!("fixtures/coherent_recovery_initializer.hs")),
                            ("reload-inputs/work-b.txt", include_str!("fixtures/coherent_reload_work_b.hs")),
                            ("reload-inputs/prompt-b.txt", include_str!("fixtures/coherent_reload_prompt_b.md")),
                            ("reload-inputs/extra-b.txt", include_str!("fixtures/coherent_recovery_extra_b.hs")),
                            ("initializer-count.txt", ""),
                        ] { std::fs::write(workspace.join(path), body).unwrap(); }
                        project.haskell.modules.push("Project.Work".into());
                    });
                }
                project.jev = Some(Arc::new(RecoveryPersonaJev { root: root.clone(), phase: phase.clone(), calls: AtomicUsize::new(0) }));
            }
            if phase != "authored-failure-before-bound" {
                if matches!(phase.as_str(), "persona-original" | "coherent-original") {
                    select_workspace(&mut project);
                } else {
                    project.reopen_selection().unwrap();
                }
                config = project.into_component_config().unwrap();
            }
            let lease = HostIncarnationLease::claim(&config.run_directory).unwrap();
            let (ready, mut incoming) = mpsc::unbounded_channel();
            let transport: Arc<dyn harness::engine::ResponsesTransport> = Arc::new(RecoveryTransport {
                root:root.clone(), phase:phase.clone(), requests: Default::default(),
            });
            let observed = async {
                let mut transfer = None;
                while let Some(update) = incoming.recv().await {
                    match update {
                        ActorHostReadiness::RecoveryObserved { root, conversation_predecessor, .. } => {
                            transfer = conversation_predecessor.map(|previous| (previous, root));
                        }
                        ActorHostReadiness::EmbeddedReady {root:actor, address} => {
                            std::fs::write(root.join(format!("{phase}.ready")), serde_json::to_vec(&json!({
                                "actor":actor, "address":address.to_string(), "pid":std::process::id(),
                                "transfer":transfer
                            })).unwrap()).unwrap();
                        }
                        ActorHostReadiness::CoordinationFailed {error,..} => panic!("production startup failed: {error}"),
                        _ => {},
                    }
                }
            };
            let host = run_with_test_transport(config, ready, lease, transport);
            tokio::pin!(host);
            // The sender can close before the host finishes releasing its lease.
            let result = tokio::select! {
                result = &mut host => result,
                () = observed => host.await,
            };
            match result {
                Err(error) | Ok(crate::exomonad::host_shutdown::HostCompletion::Failed {
                    cause: error, ..
                }) => error,
                Ok(completion) => panic!("production host exited: {completion:?}"),
            }
        });
        // The parent checks the same retry decision the service manager sees.
        let code = refusal.exit_code();
        eprintln!("production host failed: {refusal}");
        drop(refusal);
        drop(runtime);
        std::process::exit(code);
    }
}

fn recovery_command() -> Command {
    let mut command =
        tidepool_extract_cmd::compiler_process_command(std::env::current_exe().unwrap());
    command.args(["--exact", PROCESS_TEST, "--ignored", "--nocapture"]);
    command
}

#[test]
fn production_recovery_helper_refuses_missing_required_settings() {
    for missing in [
        "TIDEPOOL_RECOVERY_TEST_ROOT",
        "TIDEPOOL_RECOVERY_TEST_PHASE",
    ] {
        let root = tempfile::tempdir().unwrap();
        let output = recovery_command()
            .env("TIDEPOOL_RECOVERY_TEST_ROOT", root.path())
            .env("TIDEPOOL_RECOVERY_TEST_PHASE", "missing-settings-control")
            .env_remove(missing)
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "helper accepted missing {missing}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("production recovery parent must supply {missing}")),
            "helper did not reach the missing-setting refusal: {output:?}"
        );
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            0,
            "missing settings must refuse before host startup"
        );
    }
}

struct Process {
    child: Child,
    predecessor: Option<ActorRef>,
    root: PathBuf,
    phase: String,
}

impl Process {
    fn observation(&self, field: &str) -> PathBuf {
        self.root.join(format!("{}.{field}", self.phase))
    }

    fn diagnostic(&self) -> String {
        let log = self.observation("log");
        std::fs::read_to_string(&log)
            .unwrap_or_else(|error| format!("cannot read {}: {error}", log.display()))
    }

    fn assert_running(&mut self, description: &str) {
        if let Some(status) = self.child.try_wait().unwrap() {
            panic!(
                "production host exited with {status} while waiting for {description}: {}",
                self.diagnostic()
            );
        }
    }
}

async fn assert_retained_initial_context(
    run: &Path,
    actor: ActorRef,
    expected: exomonad_actor::InitialContextObservation,
) {
    let anchor = tidepool_atomic_write::DirectoryAnchor::open_existing(run).unwrap();
    let journal = exomonad_actor::ActorRecoveryJournal::open_existing(
        &anchor,
        "actor-lifecycle.v2.jsonl",
        Arc::new(anchor.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        journal.initial_context(actor).await.unwrap(),
        Some(expected)
    );
    let mut stopped = journal.owner_status();
    drop(journal);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(
            *stopped.borrow(),
            exomonad_actor::JournalOwnerStatus::Stopped { .. }
        ) {
            stopped.changed().await.unwrap();
        }
    })
    .await
    .expect("offline journal owner stops before fixture deletion");
    assert_eq!(
        *stopped.borrow(),
        exomonad_actor::JournalOwnerStatus::Stopped {
            clean: true,
            fenced: false
        }
    );
}

fn observed_root(root: &Path) -> Option<exomonad_actor::DurableActorRecord> {
    let journal = root.join("run/actor-lifecycle.v2.jsonl");
    if !journal.try_exists().unwrap() {
        return None;
    }
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(&journal).unwrap();
    latest_durable_root_application(&records).unwrap().cloned()
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

enum RecoveryExpectation {
    ObserveActor,
    RefuseStartup,
    CrashAt(StartupCheckpoint),
}

fn start(root: &Path, phase: &str) -> Process {
    launch(root, phase, RecoveryExpectation::ObserveActor)
}

fn launch(root: &Path, phase: &str, expectation: RecoveryExpectation) -> Process {
    let mut command = recovery_command();
    // Only actor observations need a predecessor. For malformed journals
    // the production process must be the first reader to attempt recovery.
    let previous = match expectation {
        RecoveryExpectation::ObserveActor => {
            observed_root(root).map(|record| record.admission.actor)
        }
        RecoveryExpectation::RefuseStartup => None,
        RecoveryExpectation::CrashAt(checkpoint) => {
            command.env("TIDEPOOL_STARTUP_CRASH_AT", checkpoint.name());
            None
        }
    };
    let log = root.join(format!("{phase}.log"));
    let output = std::fs::File::create(&log).unwrap();
    Process {
        child: command
            .env("TIDEPOOL_RECOVERY_TEST_ROOT", root)
            .env("TIDEPOOL_RECOVERY_TEST_PHASE", phase)
            .stdout(Stdio::from(output.try_clone().unwrap()))
            .stderr(Stdio::from(output))
            .spawn()
            .unwrap(),
        predecessor: previous,
        root: root.to_owned(),
        phase: phase.to_owned(),
    }
}

async fn ready(root: &Path, phase: &str, process: &mut Process) -> serde_json::Value {
    tokio::time::timeout(Duration::from_secs(360), async {
        loop {
            process.assert_running(phase);
            if let Some(current) = observed_root(root) {
                if Some(current.admission.actor) != process.predecessor {
                    assert!(
                        current.terminal.is_none(),
                        "production {phase} actor {} retired before readiness: {:?}",
                        current.admission.actor,
                        current.terminal
                    );
                }
            }
            if let Ok(bytes) = std::fs::read(root.join(format!("{phase}.ready"))) {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    assert_eq!(value["pid"].as_u64(), Some(u64::from(process.child.id())));
                    let ready_actor: ActorRef =
                        serde_json::from_value(value["actor"].clone()).unwrap();
                    assert_ne!(
                        Some(ready_actor),
                        process.predecessor,
                        "readiness cannot revive the predecessor"
                    );
                    let current =
                        observed_root(root).expect("readiness has its admitted journal owner");
                    assert_eq!(current.admission.actor, ready_actor);
                    assert!(
                        current.terminal.is_none(),
                        "production {phase} actor {ready_actor} retired before readiness: {:?}",
                        current.terminal
                    );
                    return value;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "production {phase} startup timed out: {}",
            process.diagnostic()
        )
    })
}

async fn input(
    address: &str,
    target: &harness::embedding::HostIdentity,
    cookie: Option<&str>,
) -> (String, harness::embedding::ClientOperationId) {
    browser_command(
        address,
        cookie,
        harness::server::HostCommand::Input {
            target: target.clone(),
            text: "continue retained conversation".into(),
        },
    )
    .await
}

async fn browser_command(
    address: &str,
    cookie: Option<&str>,
    command: harness::server::HostCommand,
) -> (String, harness::embedding::ClientOperationId) {
    let client = reqwest::Client::new();
    let api = format!("http://{address}/api");
    let origin = format!("http://{address}");
    let cookie = match cookie {
        Some(cookie) => cookie.to_owned(),
        None => {
            let response = client
                .post(format!("{api}/session"))
                .header("Origin", &origin)
                .json(&json!({"secret":SECRET}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::OK);
            response.headers()[reqwest::header::SET_COOKIE]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned()
        }
    };
    let operation_id = harness::embedding::ClientOperationId(uuid::Uuid::new_v4());
    let command = harness::server::browser_contract::ClientCommand::Host {
        operation_id,
        command: (&command).into(),
    };
    let response = client
        .post(format!("{api}/commands"))
        .header("Origin", origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&command)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::ACCEPTED);
    (cookie, operation_id)
}

impl Process {
    fn requests(&self) -> Vec<harness::model::RequestId> {
        serde_json::from_slice(&std::fs::read(self.observation("calls")).unwrap()).unwrap()
    }

    // The first request must contain this Send. Follow every provider attempt
    // through to the settled answer, including interrupted attempts and retries.
    async fn send_first_and_settle(
        &mut self,
        address: &str,
        identity: &harness::embedding::HostIdentity,
        expected_attempts: usize,
    ) -> String {
        use harness::embedding::{HostInferenceState, InputContinuation, InputObservation};
        use harness::server::CommandReceiptOutcome;

        assert!(
            !self.observation("calls").try_exists().unwrap(),
            "provider ran before Send"
        );
        let store =
            harness::store::Store::open(self.root.join("run/harness/store.sqlite")).unwrap();
        let before = store.embedded_round_frontier(identity).unwrap();
        assert!(before.pending_head.is_none());
        let (cookie, operation) = input(address, identity, None).await;
        let outcome = command_outcome(self, &store, &identity.run, operation).await;
        let CommandReceiptOutcome::Admitted {
            target: Some(ref target),
            wake_error: None,
            continuation: Some(InputContinuation::Queued),
            ..
        } = outcome
        else {
            panic!("expected an admitted Send with a queued continuation, got {outcome:?}");
        };
        assert_eq!(target, identity);
        let (first, answer) = wait_for(self, "this Send's settled answer", || {
            let command = store
                .embedded_command(&identity.run, operation)
                .unwrap()
                .unwrap();
            let InputObservation::Included(first) = command.input_observation? else {
                return None;
            };
            let frontier = store.embedded_round_frontier(identity).unwrap();
            if frontier.pending_head.is_some()
                || frontier.settled_head == before.settled_head
                || !matches!(
                    store.embedded_inference_state(identity).unwrap(),
                    HostInferenceState::Idle
                )
            {
                return None;
            }
            assert!(frontier.pending_interruption.is_none());
            Some((first, frontier.settled_head.unwrap()))
        })
        .await;
        let requests = self.requests();
        assert_eq!(requests.len(), expected_attempts, "{}", self.phase);
        assert_eq!(requests.first(), Some(&first));
        assert_eq!(requests.last(), Some(&answer));
        // A context edit can publish an intermediate history head without
        // consulting the provider. Compare only the issued attempts, in order.
        let mut head = Some(answer.clone());
        let mut seen = std::collections::HashSet::new();
        let mut issued = Vec::new();
        while head != before.settled_head {
            let id = head.expect("answer must extend the pre-Send history");
            assert!(seen.insert(id.clone()), "cycle in request ancestry");
            head = store.request(&id).unwrap().unwrap().parent;
            if store.provider_response_state(&id).unwrap().is_some() {
                issued.push(id);
            }
        }
        issued.reverse();
        assert_eq!(requests, issued);
        assert!(store
            .items(&answer)
            .unwrap()
            .iter()
            .any(|item| { item.0["role"] == "assistant" && item.0["phase"] == "final_answer" }));
        cookie
    }
}

async fn actor_refused(root: &Path, phase: &str, process: &mut Process, expected: &str) {
    tokio::time::timeout(Duration::from_secs(360), async {
        loop {
            assert!(!root.join(format!("{phase}.ready")).try_exists().unwrap());
            assert!(!root.join(format!("{phase}.calls")).try_exists().unwrap());
            if let Some(current) = observed_root(root) {
                if Some(current.admission.actor) != process.predecessor {
                    if let Some(terminal) = current.terminal {
                        assert_eq!(terminal.kind, exomonad_actor::ActorExitKind::Failed);
                        assert!(
                            terminal.summary.contains(expected),
                            "wrong actor refusal: {terminal:?}"
                        );
                        return;
                    }
                }
            }
            if let Some(status) = process.child.try_wait().unwrap() {
                panic!(
                    "production {phase} exited {status} without the expected actor refusal: {}",
                    process.diagnostic()
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("recovered actor did not publish its installer refusal");
    // Actor retirement does not require the host's administrative service to exit.
    if process.child.try_wait().unwrap().is_none() {
        process.child.kill().unwrap();
    }
    process.child.wait().unwrap();
}

async fn refused(
    root: &Path,
    phase: &str,
    process: &mut Process,
    expected: &str,
) -> std::process::ExitStatus {
    tokio::time::timeout(Duration::from_secs(360), async {
        loop {
            let exited = process.child.try_wait().unwrap();
            assert!(
                !root.join(format!("{phase}.ready")).try_exists().unwrap()
                    && !root.join(format!("{phase}.calls")).try_exists().unwrap(),
                "invalid recovery reached provider admission: {}",
                process.diagnostic()
            );
            if let Some(status) = exited {
                let log = process.diagnostic();
                assert!(
                    !status.success(),
                    "invalid recovery unexpectedly exited successfully: {log}"
                );
                assert!(log.contains(expected), "wrong recovery refusal: {log}");
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("invalid recovery did not refuse before provider readiness")
}

/// Ordinary recovery processes reopen the same frozen model permissions
/// and source on every launch, including the initial process.
async fn fixture() -> PathBuf {
    let root = unselected_fixture().await;
    select_workspace(&mut recovery_project(&configuration(&root)));
    root
}

async fn unselected_fixture() -> PathBuf {
    let artifacts = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/recovery-fixtures")
        });
    std::fs::create_dir_all(&artifacts).unwrap();
    let files = tempfile::Builder::new()
        .prefix("production-recovery-")
        .tempdir_in(artifacts)
        .unwrap();
    let retained_root = files.keep().canonicalize().unwrap();
    let root = retained_root.as_path();
    eprintln!("production recovery artifacts: {}", root.display());
    // Keep the test repository's local writer identity for the authored
    // configuration commit, even when the libtest process has an empty HOME.
    let repository = exomonad_worktree::testing::TestRepo::init_in(root).unwrap();
    repository
        .writer()
        .commit_file("README.md", "source\n", "seed")
        .unwrap();
    std::fs::rename(repository.path(), root.join("project")).unwrap();
    std::fs::write(root.join("secret"), SECRET).unwrap();
    std::fs::write(root.join("auth.json"), "{}").unwrap();
    let directory = tidepool_atomic_write::DirectoryAnchor::open_existing(root)
        .unwrap()
        .child("run")
        .unwrap();
    admit_run_journals(&directory, &root.join("project"), "run")
        .await
        .unwrap();
    retained_root
}

fn finish_fixture(root: PathBuf) {
    if std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT").is_some()
        || std::env::var("TIDEPOOL_KEEP_TEST_LOGS").ok().as_deref() == Some("1")
    {
        eprintln!("retained production recovery evidence: {}", root.display());
    } else {
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn production_startup_and_cold_successor_preserve_bound_conversation_without_replay() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    let mut first = start(root, "first");
    let first_pid = first.child.id();
    let first_ready = ready(root, "first", &mut first).await;
    assert_eq!(first_ready["transfer"], serde_json::Value::Null);
    let old_actor: ActorRef = serde_json::from_value(first_ready["actor"].clone()).unwrap();
    let old = embedded_recovery::host_identity(&root.join("run"), "/root", old_actor);
    first
        .send_first_and_settle(first_ready["address"].as_str().unwrap(), &old, 1)
        .await;
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    let old_calls = std::fs::read_to_string(root.join("first.calls")).unwrap();
    let retained_head = harness::store::Store::open(root.join("run/harness/store.sqlite"))
        .unwrap()
        .agent(&harness::model::AgentPath("/root".into()))
        .unwrap()
        .unwrap()
        .head_request
        .unwrap();
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(
        &root.join("run/actor-lifecycle.v2.jsonl"),
    )
    .unwrap();
    assert_eq!(
        latest_durable_root_application(&records)
            .unwrap()
            .unwrap()
            .application
            .as_ref()
            .unwrap()
            .conversation,
        Some(embedded_recovery::conversation(&old))
    );
    let mut second = start(root, "second");
    assert_ne!(
        first_pid,
        second.child.id(),
        "cold recovery requires a new process"
    );
    let second_ready = ready(root, "second", &mut second).await;
    let new_actor: ActorRef = serde_json::from_value(second_ready["actor"].clone()).unwrap();
    assert_eq!(second_ready["transfer"], json!([old_actor, new_actor]));
    assert_eq!(old_actor.id, new_actor.id);
    assert_eq!(new_actor.incarnation.0, old_actor.incarnation.0 + 1);
    let new = embedded_recovery::host_identity(&root.join("run"), "/root", new_actor);
    let store = harness::store::Store::open(root.join("run/harness/store.sqlite")).unwrap();
    assert!(store.embedded_binding_matches(&new).unwrap());
    assert!(!store.embedded_binding_matches(&old).unwrap());
    assert_eq!(
        store
            .agent(&harness::model::AgentPath("/root".into()))
            .unwrap()
            .unwrap()
            .head_request,
        Some(retained_head),
        "cold binding transfer must preserve the exact conversation head"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("first.calls")).unwrap(),
        old_calls
    );
    second
        .send_first_and_settle(second_ready["address"].as_str().unwrap(), &new, 1)
        .await;
    second.child.kill().unwrap();
    second.child.wait().unwrap();
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(
        &root.join("run/actor-lifecycle.v2.jsonl"),
    )
    .unwrap();
    assert_eq!(
        latest_durable_root_application(&records)
            .unwrap()
            .unwrap()
            .application
            .as_ref()
            .unwrap()
            .conversation,
        Some(embedded_recovery::conversation(&new))
    );
    drop(store);
    finish_fixture(retained_root);
}

fn user_texts<'a>(items: impl IntoIterator<Item = &'a harness::item::Item>) -> Vec<&'a str> {
    items
        .into_iter()
        .filter(|item| item.0["type"] == "message" && item.0["role"] == "user")
        .map(|item| item.0["content"].as_str().unwrap())
        .collect()
}

fn assert_recovery_notice<'a>(
    request: &'a harness::transport::ResponsesRequest,
    retained_users: &[&str],
) -> &'a str {
    let users = user_texts(&request.input);
    let (&notice, preceding) = users.split_last().expect("resumed provider request");
    assert_eq!(preceding, retained_users);
    assert!(
        notice.starts_with("[Notebook recovery] The host restarted."),
        "{notice}"
    );
    assert!(
        notice.contains("Check external effects before repeating them."),
        "{notice}"
    );
    assert_eq!(
        request.input.last(),
        Some(&harness::item::Item::user_text(notice))
    );
    assert_eq!(request.tools_allowed, None);
    notice
}

#[tokio::test]
async fn production_persona_crash_preserves_edited_context_without_reinitialization() {
    use std::os::unix::process::ExitStatusExt;
    tidepool_testing::eval_harness::require_extract();
    let retained_root = unselected_fixture().await;
    let root = retained_root.as_path();
    let run = root.join("run");
    let mut original = start(root, "persona-original");
    let original_pid = original.child.id();
    let initial = ready(root, "persona-original", &mut original).await;
    assert_eq!(initial["pid"].as_u64(), Some(u64::from(original_pid)));
    let original_actor: ActorRef = serde_json::from_value(initial["actor"].clone()).unwrap();
    let original_identity = embedded_recovery::host_identity(&run, "/root", original_actor);
    assert!(!root.join("persona-original.jev-calls").exists());
    original
        .send_first_and_settle(initial["address"].as_str().unwrap(), &original_identity, 3)
        .await;
    assert!(!root.join("persona-original.jev-calls").exists());
    let before =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    let bound = latest_durable_root_application(&before).unwrap().unwrap();
    assert_eq!(bound.admission.actor, original_actor);
    assert!(bound.terminal.is_none());
    let startup = bound.initial_context.clone().unwrap();
    assert_eq!(
        startup.state,
        exomonad_actor::InitialContextState::Published
    );
    let source = active_source_identity(&run, true).unwrap().unwrap();
    assert_eq!(
        bound
            .application
            .as_ref()
            .unwrap()
            .accepted_source
            .as_deref(),
        Some(source.as_str())
    );
    assert!(!root.join("project/.exomonad/state/notes").exists());
    let edited = ["persona", "human", "curiosities"]
        .map(|name| {
            format!(
                "[Memory file: .exomonad/state/memory/{name}.md]\n{}",
                std::fs::read_to_string(
                    root.join(format!("project/.exomonad/state/memory/{name}.md"))
                )
                .unwrap()
            )
        })
        .join("\n\n");
    let edited = edited.as_str();
    assert_ne!(edited, startup.result.as_ref().unwrap().sections[0].body);
    assert!(edited.contains("persona-memory-updated"));
    let store = harness::store::Store::open(run.join("harness/store.sqlite")).unwrap();
    let head = store
        .agent(&harness::model::AgentPath("/root".into()))
        .unwrap()
        .unwrap()
        .head_request
        .unwrap();
    let reference = startup
        .publication
        .as_ref()
        .unwrap()
        .authored_reference
        .as_deref()
        .unwrap();
    assert!(store.read_context(&head).unwrap().blocks.iter().any(|block| matches!(block,
        harness::context::ContextBlock::Text { reference: Some(current), role: harness::context::ContextRole::User, text, .. }
            if current.as_str() == reference && text == edited)));
    drop(store);
    original.child.kill().unwrap();
    assert_eq!(original.child.wait().unwrap().signal(), Some(9));
    drop(
        host_incarnation::HostRunLock::existing(&run)
            .expect("crashed process releases its actual run lock"),
    );
    let after_crash =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    assert!(latest_durable_root_application(&after_crash)
        .unwrap()
        .unwrap()
        .terminal
        .is_none());
    std::fs::write(
        root.join("project/.exomonad/state/memory/persona.md"),
        "changed-after-crash",
    )
    .unwrap();
    assert_eq!(
        active_source_identity(&run, true).unwrap().as_deref(),
        Some(source.as_str())
    );

    let mut recovered = start(root, "persona-recovered");
    assert_ne!(recovered.child.id(), original_pid);
    let resumed = ready(root, "persona-recovered", &mut recovered).await;
    assert_eq!(
        resumed["pid"].as_u64(),
        Some(u64::from(recovered.child.id()))
    );
    let current_actor: ActorRef = serde_json::from_value(resumed["actor"].clone()).unwrap();
    assert_eq!(current_actor.id, original_actor.id);
    assert_eq!(
        current_actor.incarnation.0,
        original_actor.incarnation.0 + 1
    );
    let current_identity = embedded_recovery::host_identity(&run, "/root", current_actor);
    let current_records =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    let current = latest_durable_root_application(&current_records)
        .unwrap()
        .unwrap();
    assert_eq!(
        current
            .application
            .as_ref()
            .unwrap()
            .accepted_source
            .as_deref(),
        Some(source.as_str())
    );
    assert_eq!(
        current.startup.as_ref().unwrap().predecessor,
        Some(original_actor)
    );
    let store = harness::store::Store::open(run.join("harness/store.sqlite")).unwrap();
    assert!(store.embedded_binding_matches(&current_identity).unwrap());
    assert!(!store.embedded_binding_matches(&original_identity).unwrap());
    assert_eq!(
        store
            .agent(&harness::model::AgentPath("/root".into()))
            .unwrap()
            .unwrap()
            .head_request
            .as_ref(),
        Some(&head)
    );
    assert!(!root.join("project/.exomonad/state/notes").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("project/.exomonad/state/memory/persona.md")).unwrap(),
        "changed-after-crash"
    );
    assert!(!root.join("persona-recovered.jev-calls").exists());
    recovered
        .send_first_and_settle(resumed["address"].as_str().unwrap(), &current_identity, 1)
        .await;
    let request: harness::transport::ResponsesRequest = serde_json::from_slice(
        &std::fs::read(root.join("persona-recovered.request.json")).unwrap(),
    )
    .unwrap();
    let projected = store
        .embedded_conversation_history(&current_identity)
        .unwrap();
    let actual_users = user_texts(projected.history.iter().map(|(_, _, item)| item));
    assert_eq!(actual_users.len(), 3);
    assert_recovery_notice(&request, &actual_users);
    assert!(actual_users[0].ends_with(edited));
    assert!(actual_users[0].contains("persona-memory-updated"));
    assert!(!actual_users[0].contains("changed-after-crash"));
    assert_eq!(
        &actual_users[1..],
        &[
            "continue retained conversation",
            "continue retained conversation"
        ]
    );
    assert!(store.read_context(projected.head.as_ref().unwrap()).unwrap().blocks.iter().any(|block| matches!(block,
        harness::context::ContextBlock::Text { reference: Some(current), text, .. } if current.as_str() == reference && text == edited)));
    assert!(!root.join("persona-recovered.jev-calls").exists());
    drop(store);
    recovered.child.kill().unwrap();
    assert_eq!(recovered.child.wait().unwrap().signal(), Some(9));
    assert_retained_initial_context(&run, current_actor, startup).await;
    finish_fixture(retained_root);
}

#[tokio::test]
async fn production_coherent_reload_recovers_published_configuration_without_recapturing_draft() {
    coherent_recovery_history(InstallerFault::Missing).await;
}

#[tokio::test]
async fn production_coherent_reload_recovery_refuses_corrupt_selected_installer() {
    coherent_recovery_history(InstallerFault::Corrupt).await;
}

enum InstallerFault {
    Missing,
    Corrupt,
}

async fn coherent_recovery_history(fault: InstallerFault) {
    use std::os::unix::process::ExitStatusExt;
    tidepool_testing::eval_harness::require_extract();
    let retained_root = unselected_fixture().await;
    let root = retained_root.as_path();
    let run = root.join("run");
    let mut original = start(root, "coherent-original");
    let first = ready(root, "coherent-original", &mut original).await;
    let actor_a: ActorRef = serde_json::from_value(first["actor"].clone()).unwrap();
    let identity_a = embedded_recovery::host_identity(&run, "/root", actor_a);
    original
        .send_first_and_settle(first["address"].as_str().unwrap(), &identity_a, 5)
        .await;
    let recorded_request = |phase: &str,
                            attempt: u32|
     -> (
        harness::model::RequestId,
        harness::transport::ResponsesRequest,
    ) {
        serde_json::from_slice(
            &std::fs::read(root.join(format!("coherent-{phase}.request-{attempt}.json"))).unwrap(),
        )
        .unwrap()
    };
    let (_, fresh) = recorded_request("original", 1);
    let fresh_users = user_texts(&fresh.input);
    assert_eq!(fresh_users.last(), Some(&"continue retained conversation"));
    assert!(fresh_users
        .iter()
        .all(|text| !text.starts_with("[Notebook recovery]")));
    let (_, request_b) = recorded_request("original", 4);
    assert!(request_b
        .instructions
        .contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
    let before =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    let startup = latest_durable_root_application(&before)
        .unwrap()
        .unwrap()
        .initial_context
        .clone()
        .unwrap();
    let selected_b = exomonad_actor::RootStartupManifestPin::capture_for_actor(
        &run.join("recovery.sqlite"),
        &persisted_root_owner(&before, actor_a),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("project/initializer-count.txt")).unwrap(),
        "x"
    );
    assert!(!root.join("coherent-original.jev-calls").exists());
    original.child.kill().unwrap();
    assert_eq!(original.child.wait().unwrap().signal(), Some(9));
    for (path, body) in [
        (
            ".exomonad/Project/Work.hs",
            include_str!("fixtures/coherent_reload_work_invalid.hs"),
        ),
        (
            ".exomonad/Project/ExtraCheck.hs",
            "module Project.ExtraCheck where\nextraCheck = missingFromDraftC\n",
        ),
        (
            ".exomonad/prompts/agent.md",
            "prompt-C must not be selected by recovery",
        ),
        (".exomonad/state/memory/human.md", "memory-C"),
    ] {
        std::fs::write(root.join("project").join(path), body).unwrap();
    }
    let mut recovered = start(root, "coherent-recovered");
    let resumed = ready(root, "coherent-recovered", &mut recovered).await;
    let actor_b: ActorRef = serde_json::from_value(resumed["actor"].clone()).unwrap();
    assert_eq!(actor_b.id, actor_a.id);
    assert_eq!(actor_b.incarnation.0, actor_a.incarnation.0 + 1);
    let identity_b = embedded_recovery::host_identity(&run, "/root", actor_b);
    let transferred_records =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    let admitted = transferred_records
        .iter()
        .find(|row| row.admission.actor == actor_b)
        .and_then(|row| row.startup.as_ref())
        .expect("recovered root startup intent");
    assert_eq!(admitted.manifest_predecessor, Some(actor_a));
    assert_eq!(admitted.manifest.as_ref(), Some(&selected_b),
        "startup transfers the predecessor's exact B state before publishing this heap's live scope");
    assert_eq!(
        std::fs::read_to_string(root.join("project/initializer-count.txt")).unwrap(),
        "x"
    );
    recovered
        .send_first_and_settle(resumed["address"].as_str().unwrap(), &identity_b, 6)
        .await;
    let status = |phase_and_call: &str| {
        let receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join(format!("{phase_and_call}.json"))).unwrap(),
        )
        .unwrap();
        receipt["items"][0]["output"].as_str().unwrap().to_owned()
    };
    let original = status("coherent-original.original-heap");
    let issued_session: u64 = original
        .lines()
        .next()
        .unwrap()
        .split(';')
        .find_map(|field| field.trim().strip_prefix("successor_session="))
        .unwrap()
        .parse()
        .unwrap();
    let loss = |report: &str| -> u64 {
        let prefix = format!("unavailable binding bOnly session {issued_session} variable ");
        let variables: Vec<u64> = report
            .lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .map(|number| number.parse().unwrap())
            .collect();
        assert_eq!(
            variables.len(),
            1,
            "one retained bOnly winner from the crashed heap: {report}"
        );
        variables[0]
    };
    let before_values = status("coherent-recovered.before-values");
    assert_eq!(
        loss(&before_values),
        loss(&status("coherent-recovered.after-values"))
    );
    let restored: u64 = before_values
        .lines()
        .next()
        .unwrap()
        .split(';')
        .find_map(|field| field.trim().strip_prefix("tip=restored:"))
        .unwrap_or_else(|| panic!("missing restored declaration tip: {before_values}"))
        .parse()
        .unwrap();
    let bindings = status("coherent-recovered.live-values");
    let names: Vec<_> = bindings
        .lines()
        .filter_map(|line| line.trim().split_once(" :: ").map(|(name, _)| name))
        .collect();
    assert!(
        names.contains(&"marker"),
        "the recovered cell published its own heap binding: {bindings}"
    );
    assert!(
        !names.contains(&"bOnly"),
        "the predecessor heap value is unavailable live: {bindings}"
    );
    let (interrupted_id, interrupted) = recorded_request("recovered", 1);
    let (completed_id, completed) = recorded_request("recovered", 2);
    let (_, following) = recorded_request("recovered", 3);
    let store = harness::store::Store::open(run.join("harness/store.sqlite")).unwrap();
    assert_ne!(interrupted_id, completed_id);
    assert_eq!(
        store.provider_response_state(&interrupted_id).unwrap(),
        Some(harness::store::ProviderResponseState::Interrupted)
    );
    assert_eq!(
        store.provider_response_state(&completed_id).unwrap(),
        Some(harness::store::ProviderResponseState::Completed)
    );
    let mut users = user_texts(&request_b.input);
    users.push("continue retained conversation");
    assert!(users.iter().all(|text| !text.contains("memory-C")));
    for request in [&interrupted, &completed] {
        assert_eq!(request.instructions, request_b.instructions);
        assert_eq!(request.tools, request_b.tools);
        assert_eq!(
            assert_recovery_notice(request, &users),
            format!(
                "[Notebook recovery] The host restarted. Restored declaration generation {restored}. \
                 One prior binding is unavailable. Check external effects before repeating them. \
                 See status views recovery and bindings."
            )
        );
    }
    assert_eq!(
        user_texts(&following.input),
        users,
        "notice retired after the first completed response"
    );
    let projected = store.embedded_conversation_history(&identity_b).unwrap();
    assert_eq!(
        user_texts(projected.history.iter().map(|(_, _, item)| item)),
        users,
        "only the real Send enters retained conversation history"
    );
    drop(store);
    let after =
        exomonad_actor::ActorRecoveryJournal::read_observed(&run.join("actor-lifecycle.v2.jsonl"))
            .unwrap();
    assert!(!root.join("coherent-recovered.jev-calls").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("project/initializer-count.txt")).unwrap(),
        "x"
    );
    recovered.child.kill().unwrap();
    assert_eq!(recovered.child.wait().unwrap().signal(), Some(9));
    assert_retained_initial_context(&run, actor_b, startup).await;
    // The recovery owner selects the installer; the draft and derived manifests
    // never locate an artifact for this refusal control.
    let owner = persisted_root_owner(&after, actor_b);
    let selected = tidepool_runtime::session::RunRecoveryStore::read_notebook_generation_at(
        &run.join("recovery.sqlite"),
        tidepool_runtime::session::RecoveryDomainId::Root,
        &owner,
    )
    .unwrap()
    .expect("cold B has a durable selected generation");
    let installation = exomonad_actor::PersistedActorInstallation::decode(
        &selected.references.installation,
        &selected.references.source,
    )
    .unwrap();
    let (recipe, original) = installation
        .acquisition()
        .completed_entry_selection()
        .unwrap();
    let mut config = configuration(root);
    config.workspace_inputs = Some(
        crate::exomonad::workspace::FrozenWorkspace::reopen(config.run_directory.path()).unwrap(),
    );
    let lease = Arc::new(HostIncarnationLease::claim(&config.run_directory).unwrap());
    let (worktrees, bindings, allocation) =
        actor_worktree_resources(&config.workspace, &config.run_directory, || {}).unwrap();
    let source_owner = source_service(
        &config,
        &run,
        worktrees,
        crate::exomonad::source::SourceRootOwner::Host(lease.clone()),
    )
    .unwrap()
    .unwrap();
    use exomonad_actor::ActorSourceLayers;
    let source = source_owner
        .restore_source_with_acquisition(&selected.references.source, installation.acquisition())
        .unwrap();
    let exomonad_actor::SourceEntryStorage::CompletedOriginal {
        directory,
        selections,
    } = source.prepared_entries().unwrap()
    else {
        panic!("selected installer must use completed source-owned storage");
    };
    assert_eq!(selections.get(recipe), Some(&original));
    let installer = directory.join(recipe).join(original.to_string());
    let output = installer.join("entry");
    let retained_output = installer.join("entry.retained-for-refusal");
    let wrapper = installer.join("Expr.hs");
    drop(source);
    drop(source_owner);
    drop(bindings);
    drop(allocation);
    drop(lease);
    let assert_configuration_preserved = || {
        let records = exomonad_actor::ActorRecoveryJournal::read_observed(
            &run.join("actor-lifecycle.v2.jsonl"),
        )
        .unwrap();
        let startup = latest_durable_root_application(&records).unwrap().unwrap();
        // Startup can commit an incarnation transfer before installer loading.
        // Observe the two exact owners named by its durable startup intent.
        let actors = std::iter::once(startup.admission.actor)
            .chain(startup.startup.as_ref().unwrap().manifest_predecessor);
        let heads = actors
            .filter_map(|actor| {
                let lookup = persisted_root_owner(&records, actor);
                tidepool_runtime::session::RunRecoveryStore::read_notebook_generation_at(
                    &run.join("recovery.sqlite"),
                    tidepool_runtime::session::RecoveryDomainId::Root,
                    &lookup,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            heads.len(),
            1,
            "startup retains one selected configuration owner"
        );
        assert_eq!(
            heads[0].references, selected.references,
            "installer refusal preserves exact B configuration through ownership transfer"
        );
    };
    // Each refusal retires its root permanently; another fault needs its own history.
    let (phase, expected) = match fault {
        InstallerFault::Missing => {
            std::fs::rename(&output, &retained_output).unwrap();
            (
                "coherent-missing-installer",
                "selected completed installer is unavailable",
            )
        }
        InstallerFault::Corrupt => {
            std::fs::write(
                &wrapper,
                b"module Expr where\ncorruptSelectedInstaller = ()\n",
            )
            .unwrap();
            (
                "coherent-corrupt-installer",
                "original purpose, target or configured source selection differs",
            )
        }
    };
    let mut rejected = start(root, phase);
    actor_refused(root, phase, &mut rejected, expected).await;
    assert_configuration_preserved();
    finish_fixture(retained_root);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartupCheckpoint {
    Admitted,
    Manifest,
    Store,
    Bound,
    Released,
}

impl StartupCheckpoint {
    fn name(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Manifest => "manifest",
            Self::Store => "store",
            Self::Bound => "bound",
            Self::Released => "released",
        }
    }

    pub(super) fn reached(self) {
        if self == Self::Manifest
            && std::env::var("TIDEPOOL_RECOVERY_TEST_PHASE").as_deref() == Ok("interrupt-recovered")
        {
            // A transfer preserves the exact surface until bootstrap publishes
            // the new machine's source leases. Capture it before startup release.
            let root = PathBuf::from(std::env::var_os("TIDEPOOL_RECOVERY_TEST_ROOT").unwrap());
            let record = observed_root(&root).unwrap();
            let owner = persisted_root_owner(std::slice::from_ref(&record), record.admission.actor);
            let transferred = exomonad_actor::RootStartupManifestPin::capture_for_actor(
                &root.join("run/recovery.sqlite"),
                &owner,
            )
            .unwrap();
            std::fs::write(
                root.join("interrupt-transfer.json"),
                serde_json::to_vec(&transferred).unwrap(),
            )
            .unwrap();
        }
        if std::env::var("TIDEPOOL_STARTUP_CRASH_AT").ok().as_deref() == Some(self.name()) {
            let root = PathBuf::from(std::env::var_os("TIDEPOOL_RECOVERY_TEST_ROOT").unwrap());
            let phase = std::env::var("TIDEPOOL_RECOVERY_TEST_PHASE").unwrap();
            std::fs::write(root.join(format!("{phase}.checkpoint")), self.name()).unwrap();
            std::process::exit(77);
        }
    }
}

#[tokio::test]
async fn production_authored_root_failure_is_not_evaluated_before_durable_binding() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = unselected_fixture().await;
    let root = retained_root.as_path();
    fn copy_actors(source: &Path, target: &Path) {
        std::fs::create_dir_all(target).unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let output = target.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_actors(&entry.path(), &output);
            } else {
                let bytes = std::fs::read(entry.path()).unwrap();
                tidepool_atomic_write::write_durable(&output, &bytes).unwrap();
            }
        }
    }
    copy_actors(
        &crate::haskell_sources::ensure_exomonad_haskell().unwrap(),
        &root.join("startup-driver"),
    );
    std::fs::write(
        root.join("startup-driver/Tidepool/Actors/Internal/ExomonadDriver.hs"),
        tidepool_testing::fixture_source(
            "exomonad/host/src/actor_host/fixtures/startup_authored_failure.hs",
        ),
    )
    .unwrap();
    crash_at(
        root,
        "authored-failure-before-bound",
        StartupCheckpoint::Bound,
    )
    .await;
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(
        &root.join("run/actor-lifecycle.v2.jsonl"),
    )
    .unwrap();
    let head = latest_durable_root_application(&records).unwrap().unwrap();
    assert!(head.application.as_ref().unwrap().conversation.is_some());
    assert!(
        !std::fs::read_to_string(root.join("authored-failure-before-bound.log"))
            .unwrap()
            .contains("startup authored failure sentinel")
    );
    finish_fixture(retained_root);
}

async fn crash_at(root: &Path, phase: &str, checkpoint: StartupCheckpoint) {
    let mut process = launch(root, phase, RecoveryExpectation::CrashAt(checkpoint));
    tokio::time::timeout(Duration::from_secs(360), async {
        loop {
            if let Some(status) = process.child.try_wait().unwrap() {
                assert_eq!(
                    status.code(),
                    Some(77),
                    "wrong startup crash: {}",
                    process.diagnostic()
                );
                assert_eq!(
                    std::fs::read_to_string(root.join(format!("{phase}.checkpoint"))).unwrap(),
                    checkpoint.name()
                );
                assert!(!root.join(format!("{phase}.ready")).try_exists().unwrap());
                assert!(!root.join(format!("{phase}.calls")).try_exists().unwrap());
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("startup crash did not reach its transition");
}

#[test]
fn startup_head_follows_predecessors_across_fresh_ids_and_lower_incarnations() {
    use super::test_campaign::unbound_root;

    let old = ActorRef {
        id: exomonad_actor::ActorId(41),
        incarnation: exomonad_actor::Incarnation(17),
    };
    let head = ActorRef {
        id: exomonad_actor::ActorId(9),
        incarnation: exomonad_actor::Incarnation(3),
    };
    let mut records = vec![unbound_root(old, None), unbound_root(head, Some(old))];
    assert_eq!(
        latest_durable_root_application(&records)
            .unwrap()
            .unwrap()
            .admission
            .actor,
        head
    );
    assert_eq!(
        root_startup_chain(&records)
            .unwrap()
            .iter()
            .map(|record| record.admission.actor)
            .collect::<Vec<_>>(),
        vec![head, old]
    );
    records[1].application.as_mut().unwrap().conversation = records[1]
        .application
        .as_ref()
        .unwrap()
        .intended_conversation
        .clone();
    assert_eq!(root_startup_chain(&records).unwrap().len(), 1);
    records.push(unbound_root(
        ActorRef::first(exomonad_actor::ActorId(55)),
        None,
    ));
    assert!(latest_durable_root_application(&records).is_err());
}

#[tokio::test]
async fn production_failed_binding_commit_requires_reopen_and_preserves_the_previous_store_owner() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    let run = root.join("run");
    let database = run.join("harness/store.sqlite");
    crash_at(root, "before-failure", StartupCheckpoint::Store).await;
    let original = observed_root(root).unwrap().admission.actor;
    let original_identity = embedded_recovery::host_identity(&run, "/root", original);
    assert!(harness::store::Store::open(&database)
        .unwrap()
        .embedded_binding_matches(&original_identity)
        .unwrap());

    // Exercise a real COMMIT failure. Only this disposable Store gets a
    // deferred constraint. All bindings are issued by production startup.
    let open = || {
        rusqlite::Connection::open_with_flags(
            &database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .unwrap()
    };
    open()
        .execute_batch(
            "CREATE TABLE required_commit(id INTEGER PRIMARY KEY);
             CREATE TABLE pending_commit(
                 id INTEGER REFERENCES required_commit(id) DEFERRABLE INITIALLY DEFERRED
             );
             CREATE TRIGGER fail_binding_commit AFTER UPDATE OF incarnation ON embedded_bindings
             BEGIN INSERT INTO pending_commit VALUES(1); END;",
        )
        .unwrap();
    let mut failed = launch(root, "failed-commit", RecoveryExpectation::RefuseStartup);
    let exit = refused(
        root,
        "failed-commit",
        &mut failed,
        "embedded admission requires recovery",
    )
    .await;
    assert_eq!(exit.code(), Some(1), "a fresh host can reopen the Store");
    let attempted = observed_root(root).unwrap();
    assert_ne!(attempted.admission.actor, original);
    assert!(attempted.terminal.is_none());
    assert!(attempted.application.unwrap().conversation.is_none());
    let store = harness::store::Store::open(&database).unwrap();
    assert!(store.embedded_binding_matches(&original_identity).unwrap());
    assert!(!store
        .embedded_binding_matches(&embedded_recovery::host_identity(
            &run,
            "/root",
            attempted.admission.actor,
        ))
        .unwrap());
    drop(store);

    // A reader may retain its old snapshot throughout a successful FULL
    // commit. Checkpoint progress is independent of binding durability.
    let mut reader = open();
    reader
        .execute_batch(
            "DROP TRIGGER fail_binding_commit;
             DROP TABLE pending_commit;
             DROP TABLE required_commit;",
        )
        .unwrap();
    let snapshot = reader.transaction().unwrap();
    let observed_owner = || {
        snapshot
            .query_row(
                "SELECT incarnation FROM embedded_bindings WHERE agent_path = '/root'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(observed_owner(), original_identity.incarnation);
    let mut successor = start(root, "reopened");
    let ready = ready(root, "reopened", &mut successor).await;
    let actor: ActorRef = serde_json::from_value(ready["actor"].clone()).unwrap();
    assert_eq!(ready["transfer"], json!([original, actor]));
    let bound = observed_root(root).unwrap();
    assert_eq!(bound.admission.actor, actor);
    let intent = bound.startup.unwrap();
    assert_eq!(intent.predecessor, Some(attempted.admission.actor));
    assert_eq!(intent.manifest_predecessor, Some(attempted.admission.actor));
    assert_eq!(
        intent.store_predecessor,
        Some(embedded_recovery::conversation(&original_identity))
    );
    let identity = embedded_recovery::host_identity(&run, "/root", actor);
    assert!(harness::store::Store::open(&database)
        .unwrap()
        .embedded_binding_matches(&identity)
        .unwrap());
    successor
        .send_first_and_settle(ready["address"].as_str().unwrap(), &identity, 1)
        .await;
    assert_eq!(observed_owner(), original_identity.incarnation);
    drop(snapshot);
    drop(reader);
    successor.child.kill().unwrap();
    successor.child.wait().unwrap();
    finish_fixture(retained_root);
}

#[tokio::test]
async fn production_old_startup_journal_is_refused_without_rewriting_evidence() {
    for version in [3, 4] {
        let retained_root = fixture().await;
        let root = retained_root.as_path();
        std::fs::create_dir_all(root.join("run")).unwrap();
        let journal = root.join("run/actor-lifecycle.v2.jsonl");
        let bytes = format!("{{\"version\":{version},\"sequence\":1,\"event\":\"created\"}}\n");
        std::fs::write(&journal, &bytes).unwrap();
        let mut process = launch(
            root,
            "old-startup-journal",
            RecoveryExpectation::RefuseStartup,
        );
        refused(
            root,
            "old-startup-journal",
            &mut process,
            "unsupported actor journal version",
        )
        .await;
        assert_eq!(std::fs::read(&journal).unwrap(), bytes.as_bytes());
        assert!(!root.join("run/root-declarations.json").exists());
        finish_fixture(retained_root);
    }
}

#[tokio::test]
async fn production_missing_recovery_store_refuses_bound_root_without_rewriting_journal() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    crash_at(root, "retained-bound-root", StartupCheckpoint::Bound).await;
    let journal = root.join("run/actor-lifecycle.v2.jsonl");
    let journal_bytes = std::fs::read(&journal).unwrap();
    let database = root.join("run/recovery.sqlite");
    assert!(tidepool_runtime::session::observe_declaration_domain(
        &database,
        tidepool_runtime::session::RecoveryDomainId::Root,
    )
    .unwrap()
    .is_some());
    // An openable but empty Store is just as much a loss as a missing file.
    // Keep the original database and its WAL together across both refusals.
    let harness = root.join("run/harness");
    let retained = root.join("run/retained-harness");
    let conversation_db = harness.join("store.sqlite");
    std::fs::rename(&harness, &retained).unwrap();
    std::fs::create_dir(&harness).unwrap();
    let require_refusal = async |phase: &str, diagnostic: &str| {
        let mut process = launch(root, phase, RecoveryExpectation::RefuseStartup);
        let exit = refused(root, phase, &mut process, diagnostic).await;
        assert_eq!(
            exit.code(),
            Some(crate::exomonad::HOST_BOOT_REFUSAL_EXIT),
            "{}",
            process.diagnostic()
        );
        assert_eq!(std::fs::read(&journal).unwrap(), journal_bytes);
    };
    const LOST_CONVERSATION: &str = "root startup lost its retained conversation";
    const LOST_NOTEBOOK: &str = "root startup lost its retained public recovery domain";
    drop(harness::store::Store::open(&conversation_db).unwrap());
    require_refusal("empty-conversation-store", LOST_CONVERSATION).await;
    assert!(harness::store::Store::open(&conversation_db)
        .unwrap()
        .agent(&harness::model::AgentPath("/root".into()))
        .unwrap()
        .is_none());
    std::fs::rename(&harness, root.join("run/empty-harness")).unwrap();
    require_refusal("missing-conversation-store", LOST_CONVERSATION).await;
    assert!(!conversation_db.try_exists().unwrap());
    std::fs::rename(retained, &harness).unwrap();

    let mut retained_files = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let original = root.join(format!("run/recovery.sqlite{suffix}"));
        if original.try_exists().unwrap() {
            let retained = root.join(format!("run/retained-recovery.sqlite{suffix}"));
            let bytes = std::fs::read(&original).unwrap();
            std::fs::rename(&original, &retained).unwrap();
            retained_files.push((retained, bytes));
        }
    }
    require_refusal("missing-recovery-store", LOST_NOTEBOOK).await;
    assert!(
        !database.try_exists().unwrap(),
        "refusal must not recreate a known-issued recovery store"
    );
    drop(tidepool_runtime::session::RunRecoveryStore::create(&database).unwrap());
    require_refusal("empty-recovery-store", LOST_NOTEBOOK).await;
    assert!(tidepool_runtime::session::observe_declaration_domain(
        &database,
        tidepool_runtime::session::RecoveryDomainId::Root,
    )
    .unwrap()
    .is_none());
    for (retained, bytes) in retained_files {
        assert_eq!(std::fs::read(&retained).unwrap(), bytes);
    }
    finish_fixture(retained_root);
}

#[tokio::test]
async fn production_repeated_startup_crashes_roll_split_owners_forward_without_replay() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    use StartupCheckpoint::{Admitted, Bound, Manifest, Released, Store};

    // Observe each owner only when the history actually crosses its commit.
    // Startup can advance the journal, notebook and conversation separately.
    #[derive(Default)]
    struct Owners {
        journal: Option<ActorRef>,
        notebook: Option<ActorRef>,
        conversation: Option<ActorRef>,
    }
    impl Owners {
        fn check(&self, root: &Path, intent: &exomonad_actor::RootStartupIntent) {
            assert_eq!(intent.predecessor, self.journal);
            assert_eq!(intent.manifest_predecessor, self.notebook);
            assert_eq!(intent.manifest.is_some(), self.notebook.is_some());
            assert_eq!(
                intent.store_predecessor,
                self.conversation
                    .map(|actor| embedded_recovery::conversation(
                        &embedded_recovery::host_identity(&root.join("run"), "/root", actor)
                    ))
            );
        }

        fn advance(&mut self, at: StartupCheckpoint, actor: ActorRef) {
            self.journal = Some(actor);
            match at {
                Admitted => {}
                Manifest => self.notebook = Some(actor),
                Store | Bound | Released => {
                    self.notebook = Some(actor);
                    self.conversation = Some(actor);
                }
            }
        }
    }

    let mut owners = Owners::default();
    for (index, checkpoint) in [
        Admitted, Manifest, Manifest, Store, Manifest, Manifest, Store, Bound, Released, Manifest,
        Admitted,
    ]
    .into_iter()
    .enumerate()
    {
        let phase = format!("crash-{index}-{}", checkpoint.name());
        crash_at(root, &phase, checkpoint).await;
        let records = exomonad_actor::ActorRecoveryJournal::read_observed(
            &root.join("run/actor-lifecycle.v2.jsonl"),
        )
        .unwrap();
        let head = latest_durable_root_application(&records).unwrap().unwrap();
        owners.check(root, head.startup.as_ref().unwrap());
        assert_eq!(
            records
                .iter()
                .filter(|record| record.startup.is_some())
                .count(),
            index + 1
        );
        assert_eq!(
            head.application.as_ref().unwrap().conversation.is_some(),
            matches!(checkpoint, Bound | Released)
        );
        owners.advance(checkpoint, head.admission.actor);
    }
    let mut final_process = start(root, "finally-ready");
    let final_ready = ready(root, "finally-ready", &mut final_process).await;
    let actor: ActorRef = serde_json::from_value(final_ready["actor"].clone()).unwrap();
    let conversation = owners.conversation.unwrap();
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(
        &root.join("run/actor-lifecycle.v2.jsonl"),
    )
    .unwrap();
    let head = latest_durable_root_application(&records).unwrap().unwrap();
    assert_eq!(head.admission.actor, actor);
    owners.check(root, head.startup.as_ref().unwrap());
    assert_eq!(final_ready["transfer"], json!([conversation, actor]));
    let identity = embedded_recovery::host_identity(&root.join("run"), "/root", actor);
    final_process
        .send_first_and_settle(final_ready["address"].as_str().unwrap(), &identity, 1)
        .await;
    final_process.child.kill().unwrap();
    final_process.child.wait().unwrap();
    finish_fixture(retained_root);
}

async fn wait_for<T>(
    process: &mut Process,
    description: &str,
    mut observe: impl FnMut() -> Option<T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(360), async {
        loop {
            process.assert_running(description);
            if let Some(value) = observe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {description}"))
}

async fn command_outcome(
    process: &mut Process,
    store: &harness::store::Store,
    run: &str,
    operation: harness::embedding::ClientOperationId,
) -> harness::server::CommandReceiptOutcome {
    wait_for(process, "durable browser receipt", || {
        let command = store.embedded_command(run, operation).unwrap()?;
        command.receipt.map(|receipt| receipt.outcome)
    })
    .await
}

#[tokio::test]
async fn production_interrupted_notebook_effect_blocks_continuation_without_replay() {
    use super::test_campaign::pending_notebook_call;
    use harness::embedding::{
        ContinuationRefusal::UncertainEffects, HostInferenceState, InferenceBlockReason,
        InputContinuation, InputObservation, RecoveryMode,
    };
    use harness::server::{CommandReceiptOutcome, HostCommand};
    use harness::store::{
        actor_output::ActorOutputExecution, forms::ActorFormState, presentation::FormNode, Store,
    };
    use std::os::unix::process::ExitStatusExt;

    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    let run = root.join("run");
    let journal = run.join("actor-lifecycle.v2.jsonl");
    let database = run.join("harness/store.sqlite");
    let marker = root.join("project/.exomonad/state/interrupted-effect");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, b"").unwrap();

    let mut original = start(root, "interrupt-original");
    let first = ready(root, "interrupt-original", &mut original).await;
    let actor: ActorRef = serde_json::from_value(first["actor"].clone()).unwrap();
    let identity = embedded_recovery::host_identity(&run, "/root", actor);
    let address = first["address"].as_str().unwrap();
    let cookie = original.send_first_and_settle(address, &identity, 2).await;
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(&journal).unwrap();
    let owner = persisted_root_owner(&records, actor);
    let pin = || {
        exomonad_actor::RootStartupManifestPin::capture_for_actor(
            &run.join("recovery.sqlite"),
            &owner,
        )
        .unwrap()
    };
    let published = pin();

    let store = Store::open(&database).unwrap();
    let origin = super::test_campaign::actor_output_origin(&identity.run, actor);
    let call = harness::model::CallId(INTERRUPTED_CALL.into());
    let (_, operation) = input(address, &identity, Some(&cookie)).await;
    let form = wait_for(&mut original, "open form after the notebook append", || {
        let forms = store.pending_actor_forms(&origin, 0, 2).unwrap().forms;
        let mount = &forms.first()?.mount_id;
        assert_eq!(forms.len(), 1);
        Some(store.actor_form(&origin, mount).unwrap())
    })
    .await;
    assert_eq!(form.state, ActorFormState::Open);
    assert_eq!(form.opening.origin, origin);
    assert!(matches!(form.opening.form.root, FormNode::Text { .. }));
    assert!(matches!(
        form.opening.execution,
        ActorOutputExecution::Notebook { .. }
    ));
    let command = store
        .embedded_command(&identity.run, operation)
        .unwrap()
        .unwrap();
    let Some(InputObservation::Included(issuer)) = command.input_observation else {
        panic!("open form must come from the second Send");
    };
    let attempts = original.requests();
    assert_eq!(attempts.len(), 3);
    assert_eq!(attempts.last(), Some(&issuer));
    let issued = store
        .recorded_operation_for_request(&issuer, &call)
        .unwrap()
        .unwrap();
    // A completed provider response advances history while the Haskell
    // call is still waiting on the form. Crash on that exact boundary.
    let head = wait_for(
        &mut original,
        "next request while the form remains open",
        || {
            store
                .embedded_round_frontier(&identity)
                .unwrap()
                .pending_head
                .filter(|id| id != &issuer)
        },
    )
    .await;
    assert_eq!(
        store.request(&head).unwrap().unwrap().parent.as_ref(),
        Some(&issuer)
    );
    assert!(store.items(&head).unwrap().is_empty());
    let pending = pending_notebook_call(&store, &identity, &call);
    assert_eq!(pending.history_head, head);
    let claim = &pending.claim;
    assert_eq!(claim.operation, issued);
    assert_eq!(claim.request, issuer);
    assert_eq!(
        claim.operation.origin,
        harness::model::ConversationIdentity::Embedded {
            run: identity.run.clone(),
            actor: identity.actor.clone(),
            incarnation: identity.incarnation.clone(),
        }
    );
    let invocation = store
        .invocation_item(&claim.request, &call)
        .unwrap()
        .unwrap();
    assert_eq!(invocation.name, exomonad_actor::HASKELL_TOOL);
    assert_eq!(
        invocation.input,
        harness::item::ToolInput::Function(json!({"source": INTERRUPTED_SOURCE}))
    );
    assert_eq!(
        store.embedded_inference_state(&identity).unwrap(),
        HostInferenceState::Running
    );
    assert_eq!(std::fs::read(&marker).unwrap(), b"x");
    drop(store);
    original.child.kill().unwrap();
    assert_eq!(original.child.wait().unwrap().signal(), Some(9));

    // The domain can retain an authored node for the private imports. The
    // exact public selection of declarations and bindings must stay put.
    let interrupted = pin();
    assert_eq!(interrupted.database_id, published.database_id);
    assert_eq!(interrupted.domain.lineage, published.domain.lineage);
    assert_eq!(interrupted.domain_id, published.domain_id);
    assert_eq!(interrupted.public_owner.owner, published.public_owner.owner);
    assert_eq!(
        interrupted.public_owner.surface_root,
        published.public_owner.surface_root
    );
    let mut recovered = start(root, "interrupt-recovered");
    let second = ready(root, "interrupt-recovered", &mut recovered).await;
    let successor: ActorRef = serde_json::from_value(second["actor"].clone()).unwrap();
    assert_eq!(second["transfer"], json!([actor, successor]));
    assert_ne!(actor, successor);
    let records = exomonad_actor::ActorRecoveryJournal::read_observed(&journal).unwrap();
    let startup = records
        .iter()
        .find(|r| r.admission.actor == successor)
        .and_then(|r| r.startup.as_ref())
        .unwrap();
    assert_eq!(startup.manifest_predecessor, Some(actor));
    assert_eq!(startup.manifest.as_ref(), Some(&interrupted));
    let transferred: exomonad_actor::RootStartupManifestPin =
        serde_json::from_slice(&std::fs::read(root.join("interrupt-transfer.json")).unwrap())
            .unwrap();
    let target = persisted_root_owner(&records, successor);
    let previous = &interrupted.public_owner;
    assert_eq!(transferred.database_id, interrupted.database_id);
    assert_eq!(transferred.domain_id, interrupted.domain_id);
    assert_eq!(transferred.domain.lineage, interrupted.domain.lineage);
    assert_eq!(
        transferred.public_owner.owner,
        target.for_notebook_generation(previous.owner.notebook_generation())
    );
    assert_eq!(transferred.public_owner.epoch, previous.epoch + 1);
    assert_eq!(transferred.public_owner.surface_root, previous.surface_root);
    let path = run.join("recovery.sqlite");
    let resumed =
        exomonad_actor::RootStartupManifestPin::capture_for_actor(&path, &target).unwrap();
    assert_eq!(resumed.database_id, transferred.database_id);
    assert_eq!(resumed.domain_id, transferred.domain_id);
    assert_eq!(resumed.domain.lineage, transferred.domain.lineage);
    assert_eq!(resumed.public_owner.owner, transferred.public_owner.owner);
    assert!(resumed.public_owner.epoch >= transferred.public_owner.epoch);
    let retired = tidepool_runtime::session::RunRecoveryStore::read_snapshot_at(
        &path,
        interrupted.domain_id,
        Some(&previous.owner),
    )
    .unwrap()
    .unwrap();
    assert!(retired.public_owner.is_none());

    let store = Store::open(&database).unwrap();
    let closed = store.actor_form(&origin, &form.opening.mount_id).unwrap();
    assert_eq!(closed.opening, form.opening);
    assert_eq!(closed.state, ActorFormState::Interrupted);
    let identity = embedded_recovery::host_identity(&run, "/root", successor);
    let blocked = || {
        let HostInferenceState::Blocked { block } =
            store.embedded_inference_state(&identity).unwrap()
        else {
            panic!("unfinished Haskell effect must block inference")
        };
        assert_eq!(block.request, pending.history_head);
        assert_eq!(block.reason, InferenceBlockReason::HostInterrupted);
        block
    };
    let initial_block = blocked();
    assert!(initial_block.continuation_refusal.is_none());
    let address = second["address"].as_str().unwrap();
    let (cookie, send) = browser_command(
        address,
        None,
        HostCommand::Input {
            target: identity.clone(),
            text: "Continue after an interrupted notebook".into(),
        },
    )
    .await;
    let CommandReceiptOutcome::Admitted {
        target: Some(target),
        envelope_id: _,
        wake_error: None,
        continuation:
            Some(InputContinuation::Refused {
                block,
                reason: UncertainEffects,
            }),
    } = command_outcome(&mut recovered, &store, &identity.run, send).await
    else {
        panic!("input must be admitted while continuation remains uncertain")
    };
    assert_eq!(target, identity);
    assert_eq!(block, blocked());
    assert!(block.generation > initial_block.generation);
    assert_eq!(block.continuation_refusal, Some(UncertainEffects));
    for mode in [RecoveryMode::Exact, RecoveryMode::VisibleHistory] {
        let (_, grant) = browser_command(
            address,
            Some(&cookie),
            HostCommand::Recover {
                target: identity.clone(),
                expected_block: block.clone(),
                mode,
            },
        )
        .await;
        assert_eq!(
            command_outcome(&mut recovered, &store, &identity.run, grant).await,
            CommandReceiptOutcome::ContinuationRefused {
                target: identity.clone(),
                block: block.clone(),
                reason: UncertainEffects,
            }
        );
        assert_eq!(blocked(), block);
    }
    let input = store
        .embedded_command(&identity.run, send)
        .unwrap()
        .unwrap();
    assert_eq!(input.input_observation, Some(InputObservation::Admitted));
    assert_eq!(pending_notebook_call(&store, &identity, &call), pending);
    drop(store);
    recovered.child.kill().unwrap();
    recovered.child.wait().unwrap();
    assert!(!root.join("interrupt-recovered.calls").try_exists().unwrap());
    assert_eq!(std::fs::read(&marker).unwrap(), b"x");
    finish_fixture(retained_root);
}

#[tokio::test]
async fn production_cold_successor_executes_retained_original_declaration_in_fresh_heap() {
    tidepool_testing::eval_harness::require_extract();
    let retained_root = fixture().await;
    let root = retained_root.as_path();
    let mut original = start(root, "publish-original");
    let original_pid = original.child.id();
    let initial = ready(root, "publish-original", &mut original).await;
    let initial_actor: ActorRef = serde_json::from_value(initial["actor"].clone()).unwrap();
    let initial_identity =
        embedded_recovery::host_identity(&root.join("run"), "/root", initial_actor);
    use tidepool_runtime::session::{
        observe_declaration_domain, RecoveryArtifactClosure, RecoveryDomainId, RecoveryExportKind,
        RecoveryNodeKind,
    };
    let recovery_path = root.join("run/recovery.sqlite");
    let before = observe_declaration_domain(&recovery_path, RecoveryDomainId::Root)
        .unwrap()
        .unwrap()
        .declaration_generations()
        .unwrap()
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    original
        .send_first_and_settle(initial["address"].as_str().unwrap(), &initial_identity, 2)
        .await;
    original.child.kill().unwrap();
    original.child.wait().unwrap();
    let original_calls = std::fs::read_to_string(root.join("publish-original.calls")).unwrap();
    let published = observe_declaration_domain(&recovery_path, RecoveryDomainId::Root)
        .unwrap()
        .unwrap();
    let authored = published
        .declaration_generations()
        .unwrap()
        .into_iter()
        .filter(|id| !before.contains(id))
        .filter_map(|id| published.declaration(id).unwrap())
        .find(|node| {
            node.kind == RecoveryNodeKind::Authored
                && node.exports.iter().any(|export| {
                    export.kind == RecoveryExportKind::Value
                        && export.identity.occurrence == "coldAnswer"
                })
        })
        .expect("coldAnswer original authored declaration was not retained");
    let answer = authored
        .exports
        .iter()
        .find(|export| export.identity.occurrence == "coldAnswer")
        .unwrap();
    let unit = &answer.identity.unit;
    let module = &answer.identity.module;
    assert!(!unit.is_empty());
    assert_eq!(
        *module,
        tidepool_repr::SessionModule::lib(authored.generation).module_name(),
        "authored owner does not match its original declaration generation"
    );
    assert!(
        authored
            .exports
            .iter()
            .any(|export| export.kind == RecoveryExportKind::Type
                && export.identity.occurrence == "RecoveryBox"
                && export.identity.unit == *unit
                && export.identity.module == *module
                && export
                    .children
                    .iter()
                    .any(|child| child.occurrence == "RecoveryBox"
                        && child.unit == *unit
                        && child.module == *module)),
        "original RecoveryBox type and constructor identities were not retained"
    );
    for class in ["Eq", "Show"] {
        assert!(
            authored
                .instances
                .classes
                .iter()
                .any(|instance| instance.selected
                    && instance.class.occurrence == class
                    && instance.dfun.unit == *unit
                    && instance.dfun.module == *module),
            "original {class} instance was not retained"
        );
    }
    let original_reference = authored
        .artifact_refs
        .iter()
        .find_map(|id| match published.artifact(*id).unwrap() {
            Some(RecoveryArtifactClosure::Home(reference))
                if reference.interface().unit == *unit
                    && reference.interface().module == *module =>
            {
                Some(reference)
            }
            _ => None,
        })
        .expect("authored original module product/interface was not retained");
    tidepool_toolchain::recovery_artifacts::verify_materialized_ref(
        &root.join("run/haskell-session"),
        &original_reference,
    )
    .expect("original interface/product bytes do not match their certified identity");
    let mut recovered = start(root, "execute-original");
    assert_ne!(recovered.child.id(), original_pid);
    let current = ready(root, "execute-original", &mut recovered).await;
    let current_actor: ActorRef = serde_json::from_value(current["actor"].clone()).unwrap();
    assert_eq!(current_actor.id, initial_actor.id);
    assert_eq!(current_actor.incarnation.0, initial_actor.incarnation.0 + 1);
    let current_identity =
        embedded_recovery::host_identity(&root.join("run"), "/root", current_actor);
    recovered
        .send_first_and_settle(current["address"].as_str().unwrap(), &current_identity, 2)
        .await;
    recovered.child.kill().unwrap();
    recovered.child.wait().unwrap();
    let recovered_domain = observe_declaration_domain(&recovery_path, RecoveryDomainId::Root)
        .unwrap()
        .unwrap();
    let original_id =
        tidepool_toolchain::artifact_inventory::ArtifactDescriptor::from_recovery_product(
            &original_reference,
        )
        .id;
    assert_eq!(
        recovered_domain.artifact(original_id).unwrap(),
        Some(RecoveryArtifactClosure::Home(original_reference.clone())),
        "cold successor replaced the original module/product identity"
    );
    tidepool_toolchain::recovery_artifacts::verify_materialized_ref(
        &root.join("run/haskell-session"),
        &original_reference,
    )
    .expect("cold successor changed the original retained product/interface bytes");
    assert_eq!(
        std::fs::read_to_string(root.join("publish-original.calls")).unwrap(),
        original_calls
    );
    finish_fixture(retained_root);
}
