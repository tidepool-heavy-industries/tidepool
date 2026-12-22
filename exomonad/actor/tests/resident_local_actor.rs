//! The real resident MCP policy driven directly by the canonical local actor.

use exomonad_actor::WorkbenchRequest;
use exomonad_actor::{ActorWorkbenchSource, LocalResidentDeployment, ResidentForest};
use exomonad_tool::{ToolArguments, ToolInvocation, ToolInvocationContext};
use tidepool_bridge::HaskellValue;
use tidepool_effect::dispatch::{DispatchEffect, EffectContext};
use tidepool_effect::error::EffectError;
use tidepool_effect::Response;
use tidepool_runtime::session::{
    insert_preamble_imports, resident_workbench_templates, run_turn, ModuleEnv, OutputSink,
    ResidentSession, SessionLib, TurnRequest as HaskellTurnRequest, TurnResult,
};
use tidepool_runtime::DEFAULT_NURSERY_SIZE;
use tidepool_testing::eval_harness;

use super::support;

trait ResidentToolEndpointTestProjection {
    fn dispatch_json_boxed(&self, invocation: ToolInvocation)
        -> exomonad_actor::ResidentToolFuture;
}

impl<T: exomonad_actor::ResidentToolEndpoint + ?Sized> ResidentToolEndpointTestProjection for T {
    fn dispatch_json_boxed(
        &self,
        invocation: ToolInvocation,
    ) -> exomonad_actor::ResidentToolFuture {
        let response = exomonad_actor::ResidentToolEndpoint::dispatch_boxed(self, invocation);
        Box::pin(async move {
            response
                .await?
                .into_json()
                .map_err(exomonad_actor::ResidentToolError::Encoding)
        })
    }
}

#[path = "resident_local_actor/completion_progress.rs"]
mod completion_progress;
#[path = "resident_local_actor/reload_progress.rs"]
mod reload_progress;
#[path = "resident_local_actor/reload_uncertainty.rs"]
mod reload_uncertainty;

#[derive(Clone, Default)]
struct TestSink;

impl OutputSink for TestSink {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }

    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

struct NoHandlers;

impl DispatchEffect<TestSink> for NoHandlers {
    fn dispatch(
        &mut self,
        _request: &HaskellValue,
        _context: &EffectContext<'_, TestSink>,
    ) -> Result<Option<Response>, EffectError> {
        Ok(None)
    }

    fn prepare_dispatch(
        &mut self,
        _: &HaskellValue,
        _: &EffectContext<'_, TestSink>,
    ) -> Result<tidepool_effect::dispatch::EffectDispatch, EffectError> {
        Ok(tidepool_effect::dispatch::EffectDispatch::Unhandled)
    }
}

#[derive(Default)]
struct DelayedCommandBackend {
    started: tokio::sync::Notify,
    completed: tokio::sync::Notify,
    manual_release: bool,
    release: tokio::sync::Notify,
    completion_count: std::sync::atomic::AtomicUsize,
    cancellation_count: std::sync::atomic::AtomicUsize,
    output: std::sync::Mutex<std::collections::HashMap<String, String>>,
    keyed: Option<KeyedCommandGates>,
}

struct KeyedCommandGates {
    started: tokio::sync::mpsc::UnboundedSender<(String, String)>,
    release: std::collections::HashMap<String, tokio::sync::Semaphore>,
    completed: std::sync::Mutex<Vec<(String, String)>>,
}

impl DelayedCommandBackend {
    fn page(text: String) -> tidepool_bridge_effects::CommandPage {
        let end = i64::try_from(text.len()).expect("fixture output length");
        tidepool_bridge_effects::CommandPage {
            text,
            start: 0,
            end,
            available_end: end,
            retained_start: 0,
            lost_bytes: 0,
            finished: true,
            lossy: false,
            leading_fragment: false,
            trailing_fragment: false,
        }
    }
}

impl exomonad_actor::command_jobs::CommandBackend for DelayedCommandBackend {
    fn execute<'a>(
        &'a self,
        id: &'a str,
        spec: tidepool_bridge_effects::CommandSpec,
        phase: tokio::sync::watch::Sender<tidepool_bridge_effects::CommandStatus>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = tidepool_bridge_effects::CommandResult> + Send + 'a>,
    > {
        Box::pin(async move {
            // The discard hold can prefix the probe script. Its explicit shell
            // argument identifies this fixture request without parsing script bytes.
            let is_probe = spec.argv.last().is_some_and(|arg| arg == "exomonad-source");
            let seconds = if is_probe {
                0
            } else {
                spec.argv
                    .last()
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(1)
            };
            phase.send_replace(tidepool_bridge_effects::CommandStatus::CommandRunning);
            if is_probe {
                self.output
                    .lock()
                    .expect("backend output lock")
                    .insert(id.to_owned(), "/test-workspace\n".into());
            } else {
                self.started.notify_one();
                if let Some(keyed) = &self.keyed {
                    let marker = spec.argv.last().expect("keyed command marker");
                    let gate = keyed.release.get(marker).expect("known command marker");
                    keyed
                        .started
                        .send((marker.clone(), id.to_owned()))
                        .expect("test retains command admission receiver");
                    gate.acquire()
                        .await
                        .expect("command gate remains live")
                        .forget();
                    keyed
                        .completed
                        .lock()
                        .expect("keyed completion lock")
                        .push((marker.clone(), id.to_owned()));
                } else if self.manual_release {
                    self.release.notified().await;
                } else {
                    tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                }
                self.output
                    .lock()
                    .expect("backend output lock")
                    .insert(id.to_owned(), String::new());
                self.completion_count
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                self.completed.notify_one();
            }
            tidepool_bridge_effects::CommandResult {
                outcome: tidepool_bridge_effects::CommandOutcome::CommandExited(0),
                cleanup: tidepool_bridge_effects::CommandCleanup::CommandClean,
            }
        })
    }

    fn control<'a>(
        &'a self,
        _id: &'a str,
        operation: exomonad_actor::command_jobs::CommandControl,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<(), tidepool_bridge_effects::CommandError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            if matches!(
                operation,
                exomonad_actor::command_jobs::CommandControl::Cancel
            ) {
                self.cancellation_count
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
            Ok(())
        })
    }

    fn output<'a>(
        &'a self,
        id: &'a str,
        _bytes: usize,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        tidepool_bridge_effects::CommandOutput,
                        tidepool_bridge_effects::CommandError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let text = self
                .output
                .lock()
                .expect("backend output lock")
                .get(id)
                .cloned()
                .unwrap_or_default();
            Ok(tidepool_bridge_effects::CommandOutput {
                stdout: Self::page(text),
                stderr: Self::page(String::new()),
            })
        })
    }

    fn read<'a>(
        &'a self,
        id: &'a str,
        stream: tidepool_bridge_effects::CommandStream,
        _position: tidepool_bridge_effects::CommandPosition,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        tidepool_bridge_effects::CommandPage,
                        tidepool_bridge_effects::CommandError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let text = if stream == tidepool_bridge_effects::CommandStream::Stdout {
                self.output
                    .lock()
                    .expect("backend output lock")
                    .get(id)
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Ok(Self::page(text))
        })
    }

    fn cleanup<'a>(
        &'a self,
        _id: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = tidepool_bridge_effects::CommandCleanup> + Send + 'a>,
    > {
        Box::pin(async { tidepool_bridge_effects::CommandCleanup::CommandClean })
    }
}

async fn supply_command_until_started(
    deployments: &mut tokio::sync::mpsc::Receiver<LocalResidentDeployment>,
    backend: std::sync::Arc<DelayedCommandBackend>,
    owner: exomonad_actor::ActorRef,
) {
    let started = backend.started.notified();
    tokio::pin!(started);
    loop {
        tokio::select! {
            () = &mut started => return,
            deployment = deployments.recv() => match deployment {
                Some(LocalResidentDeployment::CommandBackend(request)) => {
                    assert_eq!(request.owner, owner);
                    let backend: std::sync::Arc<dyn exomonad_actor::command_jobs::CommandBackend> =
                        backend.clone();
                    request.supply(Ok(backend));
                }
                Some(LocalResidentDeployment::ModelNotice(delivery)) => match delivery.notice() {
                    exomonad_actor::ModelNotice::Watch(notification) => {
                        assert_eq!(notification.owner, owner);
                        assert_eq!(notification.current, exomonad_actor::WatchStateProjection::Ready);
                    }
                    exomonad_actor::ModelNotice::Settlement(notification) => {
                        assert_command_settlement(notification, owner, &backend);
                    }
                },
                Some(other) => panic!("unexpected deployment while awaiting command start: {}", other.kind()),
                None => panic!("resident forest closed before starting the command"),
            }
        }
    }
}

fn assert_command_settlement(
    notification: &exomonad_actor::SettlementNotification,
    owner: exomonad_actor::ActorRef,
    backend: &DelayedCommandBackend,
) {
    assert_eq!(notification.owner, owner);
    assert_eq!(
        notification.transition,
        exomonad_actor::SettlementTransition::Ready
    );
    let job = notification
        .command_job
        .as_ref()
        .expect("fixture command settlement");
    assert!(
        backend
            .output
            .lock()
            .expect("backend output lock")
            .contains_key(job),
        "settlement belongs to an actually completed fixture command: {notification:?}"
    );
}

async fn wait_for_command_completions(backend: &DelayedCommandBackend, count: usize) {
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if backend
                .completion_count
                .load(std::sync::atomic::Ordering::Acquire)
                >= count
            {
                return;
            }
            backend.completed.notified().await;
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "expected {count} command completions, observed {} ({} cancellations)",
        backend
            .completion_count
            .load(std::sync::atomic::Ordering::Acquire),
        backend
            .cancellation_count
            .load(std::sync::atomic::Ordering::Acquire),
    );
}

#[tokio::test]
async fn local_actor_owns_resident_policy_children_and_terminal_reply() {
    resident_cleanup_case(false).await;
}

#[tokio::test]
async fn authored_failed_shutdown_hook_remains_unconfirmed_in_parent_cleanup() {
    resident_cleanup_case(true).await;
}

#[tokio::test]
async fn resident_local_actor_await_watch_parks_resumes_and_cancels() {
    resident_await_watch_case(WatchCase::PrimaryRoundTrip).await;
}

#[tokio::test]
async fn resident_structured_tool_await_watch_resumes() {
    resident_await_watch_case(WatchCase::StructuredRoundTrip).await;
}

#[tokio::test]
async fn resident_structured_tool_command_presentation_retains_job_and_resumes() {
    resident_await_watch_case(WatchCase::StructuredCommandPresentation).await;
}

#[tokio::test]
async fn resident_explicit_command_binding_returns_reference_without_command_presentation() {
    resident_await_watch_case(WatchCase::PrimaryCommandRetainBinding).await;
}

#[tokio::test]
#[ignore = "requires the dedicated rooted notebook contract execution group"]
async fn resident_captured_source_retains_the_parked_job_for_a_later_cell() {
    // The shared cell's final command argument is the keyed backend marker.
    let markers = ["1"];
    let mut fixture = ConcurrentResident::new(193, &markers).await;
    let result = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(async {
        let mut parked = fixture.spawn_cell(
            markers[0],
            include_str!("resident_local_actor/command_retain_binding_cell.hs").into(),
        );
        let execution = fixture.wait_started(markers[0], &mut parked).await;
        fixture.release(markers[0]);
        let settled = ConcurrentResident::settle(parked)
            .await
            .expect("the parked cell retains its Job before publication");
        assert_eq!(committed_execution(&settled), execution);
        let installed = settled["items"][0]["installedBindings"]
            .as_array()
            .expect("the committed cell installs its result and retained Job");
        let job = installed
            .last()
            .and_then(serde_json::Value::as_str)
            .expect("the retained Job binding");
        assert_eq!(
            installed,
            &[serde_json::json!("retainedCommand")],
            "explicit binding only: {settled:?}"
        );
        let later = fixture
            .read(
                "captured-job-later",
                &format!("_ <- do {{ completed <- Cmd.await {job}; if Cmd.stdout completed == Right (pack \"\") then pure () else error \"retained command result changed\" }}\ncapturedJobValue <- pure (42 :: Int)\npure capturedJobValue"),
            )
            .await;
        let operations = later["items"][0]["operations"].as_array().expect("retained-job await operations");
        assert!(operations.iter().any(|operation| operation["effect"] == "awaitWatch"), "{later:?}");
        assert!(operations.iter().any(|operation| operation["effect"] == "command job"), "{later:?}");
        assert!(operations.iter().all(|operation| operation["disposition"] == "committed"), "{later:?}");
        assert_eq!(later["items"][1]["installedBindings"], serde_json::json!(["capturedJobValue"]));
        assert_eq!(later["items"][2]["kind"], "expression");
        assert!(later["items"][2].get("installedBindings").is_none(), "{later:?}");
        fixture.check_value("captured-job-value", "capturedJobValue == (42 :: Int)").await;
        assert_eq!(
            fixture
                .backend
                .completion_count
                .load(std::sync::atomic::Ordering::Acquire),
            1,
            "the later captured-source cell observes the retained Job without replay"
        );
    }))
    .await;
    fixture.shutdown(&markers).await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn resident_failed_cell_discards_command_binding_and_retains_job_output() {
    resident_await_watch_case(WatchCase::PrimaryCommandRetainBindingFailure).await;
}

#[tokio::test]
async fn resident_primary_await_watch_cancels_an_unpublished_cell() {
    resident_await_watch_case(WatchCase::PrimaryCancellation).await;
}

#[tokio::test]
async fn resident_primary_sleep_parks_and_cancels_the_same_owned_step() {
    resident_await_watch_case(WatchCase::PrimarySleepCancellation).await;
}

#[tokio::test]
async fn resident_primary_unbounded_command_observation_cancels_without_cancelling_job() {
    resident_await_watch_case(WatchCase::PrimaryCommandAwaitCancellation).await;
}

#[tokio::test]
async fn resident_primary_native_command_observation_cancels_without_cancelling_job() {
    resident_await_watch_case(WatchCase::PrimaryCommandRenderCancellation).await;
}

#[tokio::test]
async fn resident_primary_foreground_command_observation_cancels_without_cancelling_job() {
    resident_await_watch_case(WatchCase::PrimaryCommandForegroundCancellation).await;
}

#[tokio::test]
async fn resident_primary_command_notice_wait_cancels_before_notice_handoff() {
    resident_await_watch_case(WatchCase::PrimaryCommandNotifyCancellation).await;
}

#[tokio::test]
async fn resident_parked_cell_publishes_into_latest_environment() {
    resident_await_watch_case(WatchCase::PrimaryInterleavedPublication).await;
}

type ResidentCellCall =
    tokio::task::JoinHandle<Result<serde_json::Value, exomonad_actor::ResidentToolError>>;

async fn dispatch_unbound_workbench_cell(
    actor: &exomonad_actor::LocalActorRef,
    source: &str,
) -> Result<serde_json::Value, exomonad_actor::ResidentToolError> {
    let (reply, receive) = tokio::sync::oneshot::channel();
    actor
        .submit_workbench(
            exomonad_actor::ActorWorkbenchInvocation::unbound(WorkbenchRequest::from_cell_input(
                source,
            )),
            None,
            reply.into(),
        )
        .await
        .expect("admit owned workbench cell");
    match receive.await.map_err(|_| {
        exomonad_actor::ResidentToolError::Unavailable(
            "actor stopped before workbench cell completion".into(),
        )
    })? {
        Ok(response) => {
            serde_json::to_value(response).map_err(exomonad_actor::ResidentToolError::Encoding)
        }
        Err(error) => Err(exomonad_actor::ResidentToolError::Invocation(error)),
    }
}

async fn wait_for_armed_call<T: std::fmt::Debug>(
    actor: &exomonad_actor::LocalActorRef,
    context: &ToolInvocationContext,
    call: &mut tokio::task::JoinHandle<Result<T, exomonad_actor::ResidentToolError>>,
) -> tidepool_runtime::session::WorkbenchExecutionId {
    tokio::time::timeout(std::time::Duration::from_secs(180), async {
        tokio::select! {
            execution = async {
                loop {
                    if let Some(execution) = actor.hosted_workbench_waiting(context) {
                        break execution;
                    }
                    tokio::task::yield_now().await;
                }
            } => execution,
            reply = &mut *call => panic!("call settled before arming its exact workbench wait: {context:?}: {reply:?}"),
        }
    })
    .await
    .expect("original workbench wait arms within the preparation bound")
}

#[derive(Debug, PartialEq, Eq)]
struct FixtureServiceStopped;

async fn while_fixture_service_live<T>(
    mut service: tokio::sync::watch::Receiver<()>,
    operation: impl std::future::Future<Output = T>,
) -> Result<T, FixtureServiceStopped> {
    tokio::select! {
        biased;
        stopped = service.changed() => {
            assert!(stopped.is_err(), "service lifetime carries no updates");
            Err(FixtureServiceStopped)
        }
        result = operation => Ok(result),
    }
}

#[tokio::test]
async fn fixture_service_failure_interrupts_pending_operation() {
    let (lifetime, service) = tokio::sync::watch::channel(());
    assert_eq!(
        while_fixture_service_live(service.clone(), async { 42 }).await,
        Ok(42)
    );
    let owner = tokio::spawn(async move {
        let _lifetime = lifetime;
        panic!("fixture service failure");
    });
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        while_fixture_service_live(service, std::future::pending::<()>()),
    )
    .await
    .expect("service failure must interrupt an unsettled operation");
    assert_eq!(result, Err(FixtureServiceStopped));
    assert!(owner.await.expect_err("service failed").is_panic());
}

struct ConcurrentResident {
    forest: ResidentForest<NoHandlers, TestSink>,
    actor: exomonad_actor::LocalActorRef,
    policy: std::sync::Arc<dyn exomonad_actor::ResidentToolEndpoint>,
    backend: std::sync::Arc<DelayedCommandBackend>,
    started: tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
    deployment_task: tokio::task::JoinHandle<()>,
    deployment_lifetime: tokio::sync::watch::Receiver<()>,
    _root: tempfile::TempDir,
}

struct NotebookSourceSnapshot {
    _root: std::sync::Arc<tempfile::TempDir>,
    paths: Vec<std::path::PathBuf>,
    identities: Vec<String>,
    evidence: exomonad_actor::SourceGenerationEvidence,
    entries: exomonad_actor::SourceEntryStorage,
    sources: std::sync::Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>,
}

impl exomonad_actor::RetainedSourceLayer for NotebookSourceSnapshot {
    fn identities(&self) -> &[String] {
        &self.identities
    }
    fn include_paths(&self) -> &[std::path::PathBuf] {
        &self.paths
    }
    fn generation_evidence(&self) -> Option<&exomonad_actor::SourceGenerationEvidence> {
        Some(&self.evidence)
    }
    fn prepared_entries(&self) -> Option<&exomonad_actor::SourceEntryStorage> {
        Some(&self.entries)
    }
    fn capture_compiler_sources(
        &self,
    ) -> Result<
        Option<std::sync::Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>>,
        exomonad_actor::SourceInspectionError,
    > {
        Ok(Some(self.sources.clone()))
    }
}

enum NotebookEffects {
    Commands,
    CommandsAndWatches,
    CommandsWatchesAndSleep,
}

struct NotebookSourceOwner {
    issuer: exomonad_actor::SourceLayerIssuer,
    snapshot: std::sync::Arc<NotebookSourceSnapshot>,
    source: exomonad_actor::CheckpointSourceLayer,
    observation: std::sync::Arc<reload_uncertainty::SourceObservation>,
}

impl NotebookSourceOwner {
    fn capture(
        include: &[std::path::PathBuf],
        preamble: &str,
        effects: NotebookEffects,
        observation: std::sync::Arc<reload_uncertainty::SourceObservation>,
    ) -> (std::sync::Arc<Self>, String) {
        use std::io::Read;
        use tidepool_toolchain::compiler_world::{
            CapturedCompilerSourceRoot, CapturedCompilerSources,
        };
        // The policy entry and the private cell driver import the same named
        // row. Only the captured support module owns the type declaration.
        let (row, watch_imports) = match effects {
            NotebookEffects::Commands => ("'[AgentSession, ActorLocal Maybe, Commands]", false),
            NotebookEffects::CommandsAndWatches => (
                "'[AgentSession, ActorLocal Maybe, Commands, Watch.Watches]",
                true,
            ),
            NotebookEffects::CommandsWatchesAndSleep => (
                "'[AgentSession, ActorLocal Maybe, Commands, Watch.Watches, Sleep]",
                true,
            ),
        };
        let preamble = insert_preamble_imports(
            preamble,
            "Tidepool.Agent.Contract\nNotebookEffects (ActorEffects)",
        );
        let (preamble, watch) = if watch_imports {
            (
                insert_preamble_imports(
                    &preamble,
                    "qualified Tidepool.Agent.Watch as Watch\nTidepool.Agent.Watch (Watches)",
                ),
                "import qualified Tidepool.Agent.Watch as Watch\n",
            )
        } else {
            (preamble, "")
        };
        let support = tempfile::tempdir().expect("notebook support module");
        std::fs::write(
            support.path().join("NotebookEffects.hs"),
            format!(
                "{{-# LANGUAGE DataKinds #-}}\nmodule NotebookEffects (ActorEffects) where\n\
                     import Tidepool.Effects\n{watch}type ActorEffects = {row}\n"
            ),
        )
        .unwrap();
        let root = std::sync::Arc::new(tempfile::tempdir().expect("retained notebook source root"));
        let mut paths = Vec::new();
        let mut roots = Vec::new();
        let mut remaining = CapturedCompilerSources::capture_byte_allowance().unwrap();
        for (ordinal, input) in include
            .iter()
            .map(std::path::PathBuf::as_path)
            .chain([support.path()])
            .enumerate()
        {
            remaining = remaining
                .checked_sub(4)
                .expect("source root framing fits capture allowance");
            let manifest = tidepool_toolchain::cache::source_root_manifest(input)
                .expect("capture the declared notebook include root");
            let destination = root.path().join(format!("root-{ordinal}"));
            std::fs::create_dir_all(&destination).unwrap();
            let mut bodies = std::collections::BTreeMap::new();
            for (relative, expected) in &manifest {
                let path = input.join(relative);
                let length = std::fs::metadata(&path).unwrap().len();
                let framed = 8u64
                    .checked_add(u64::try_from(relative.as_os_str().len()).unwrap())
                    .and_then(|size| size.checked_add(length))
                    .expect("notebook source frame length fits u64");
                remaining = remaining
                    .checked_sub(framed)
                    .expect("notebook source capture fits the compiler allowance before retention");
                let mut bytes = Vec::new();
                std::fs::File::open(&path)
                    .unwrap()
                    .take(length.checked_add(1).unwrap())
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(
                    bytes.len() as u64,
                    length,
                    "source changed during notebook capture"
                );
                assert_eq!(
                    blake3::hash(&bytes).to_hex().as_str(),
                    expected.as_str(),
                    "source changed after its manifest was captured"
                );
                let target = destination.join(relative);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, &bytes).unwrap();
                bodies.insert(relative.clone(), std::sync::Arc::<[u8]>::from(bytes));
            }
            roots.push(CapturedCompilerSourceRoot {
                manifest: tidepool_toolchain::cache::SourceRootManifest::from_file_digests(
                    manifest,
                )
                .unwrap(),
                bodies,
            });
            paths.push(destination);
        }
        let policy = include_str!("resident_local_actor/notebook_policy.hs").as_bytes();
        let reference =
            tidepool_runtime::session::GenerationArtifactReference::capture(policy.to_vec());
        let sources = std::sync::Arc::new(
            CapturedCompilerSources::from_captured_roots(
                roots,
                std::sync::Arc::from(reference.bytes()),
                root.clone(),
            )
            .unwrap(),
        );
        let entry_directory = root.path().join("entries");
        std::fs::create_dir_all(&entry_directory).unwrap();
        let snapshot = std::sync::Arc::new(NotebookSourceSnapshot {
            _root: root,
            paths,
            identities: vec!["notebook policy source".into()],
            evidence: exomonad_actor::SourceGenerationEvidence {
                reference,
                configuration_digest: *blake3::hash(policy).as_bytes(),
            },
            entries: exomonad_actor::SourceEntryStorage::FreshCompilation {
                directory: entry_directory,
                preparation: uuid::Uuid::new_v4(),
            },
            sources,
        });
        let issuer = exomonad_actor::SourceLayerIssuer::default();
        let source = issuer.issue(snapshot.clone());
        (
            std::sync::Arc::new(Self {
                issuer,
                snapshot,
                source,
                observation,
            }),
            preamble,
        )
    }
}

impl exomonad_actor::ActorSourceLayers for NotebookSourceOwner {
    fn inspection_services(self: std::sync::Arc<Self>) -> exomonad_actor::SourceInspectionServices {
        exomonad_actor::SourceInspectionServices::new(self.observation.clone())
    }
    fn validate_source_authority(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<(), String> {
        if !self.issuer.owns(source)
            || source.include_paths() != self.snapshot.paths
            || source.identities() != self.snapshot.identities
            || !source
                .generation_evidence()
                .is_some_and(|evidence| std::ptr::eq(evidence, &self.snapshot.evidence))
        {
            return Err("source is not the retained notebook policy selection".into());
        }
        if !source
            .capture_compiler_sources()
            .map_err(|error| error.to_string())?
            .is_some_and(|sources| std::sync::Arc::ptr_eq(&sources, &self.snapshot.sources))
        {
            return Err("source differs from the captured notebook compiler bytes".into());
        }
        Ok(())
    }
    fn freeze_checkpoint_layer(
        &self,
        _: tidepool_repr::PrincipalId,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.observation.observe_freeze()?;
        Ok(self.source.clone())
    }
    fn toolset_layer_from(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.validate_source_authority(source)?;
        Ok(self.source.clone())
    }
    fn stage_reload(
        self: std::sync::Arc<Self>,
        _: tidepool_repr::PrincipalId,
        _: &exomonad_actor::CheckpointSourceLayer,
        _: &[String],
    ) -> Result<Box<dyn exomonad_actor::StagedActorSourceReload>, exomonad_actor::SourceLayerReload>
    {
        Err(exomonad_actor::SourceLayerReload::Unavailable(
            "the notebook source snapshot has no editable reload configuration".into(),
        ))
    }
}

fn compile_notebook_entry(
    machine: &ResidentSession<NoHandlers, TestSink>,
    preamble: &str,
    include: &[std::path::PathBuf],
    root: &std::path::Path,
) -> tidepool_runtime::session::CompiledTurn {
    let preamble = insert_preamble_imports(preamble, "Tidepool.Agent.Session (attachAgent)");
    let preamble = insert_preamble_imports(&preamble, "Tidepool.Actor (receive)");
    let templates = resident_workbench_templates(&preamble, "ActorEffects", "");
    let include_refs = include
        .iter()
        .map(std::path::PathBuf::as_path)
        .collect::<Vec<_>>();
    let retained = machine.prepared_retained();
    let source = include_str!("resident_local_actor/notebook_policy.hs");
    match tidepool_testing::with_settlement(|settlement| {
        run_turn(
            HaskellTurnRequest {
                exact_context: None,
                session_id: None,
                turn_text: source,
                templates: &templates,
                include: &include_refs,
                session_root: root,
                inject_modules: &[],
                gen: 1,
                verdict: None,
                retained_imports: &retained,
            },
            settlement,
        )
    })
    .expect("compile selected notebook installation")
    {
        TurnResult::Expr { compiled, .. } => compiled,
        other => panic!("notebook installation should be an expression, got {other:?}"),
    }
}

impl ConcurrentResident {
    async fn new(bucket: u32, markers: &[&str]) -> Self {
        Self::new_with_source(bucket, markers, None).await
    }

    async fn new_with_source(
        bucket: u32,
        markers: &[&str],
        observation: Option<std::sync::Arc<reload_uncertainty::SourceObservation>>,
    ) -> Self {
        Self::new_configured(
            bucket,
            markers,
            observation,
            exomonad_actor::DEFAULT_CELL_CPU_LIMIT,
        )
        .await
    }

    async fn new_with_cpu_limit(bucket: u32, markers: &[&str], limit: std::time::Duration) -> Self {
        Self::new_configured(bucket, markers, None, limit).await
    }

    async fn new_configured(
        bucket: u32,
        markers: &[&str],
        observation: Option<std::sync::Arc<reload_uncertainty::SourceObservation>>,
        cpu_limit: std::time::Duration,
    ) -> Self {
        if std::env::var_os("TIDEPOOL_ACTOR_TEST_TRACE").is_some() {
            tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
                .with_writer(std::io::stderr)
                .try_init()
                .expect("one test tracing subscriber");
        }
        eval_harness::require_extract();
        let declarations = vec![
            tidepool_mcp::agent_tools_decl(),
            tidepool_mcp::context_read_write_decl(),
            tidepool_mcp::agent_session_decl(),
            tidepool_mcp::actor_decl(),
            tidepool_mcp::actor_kernel_decl(),
            tidepool_mcp::actor_local_decl(),
            tidepool_mcp::commands_decl(),
            tidepool_mcp::fs_read_decl(),
            tidepool_mcp::sleep_decl(),
        ];
        let actor_effects = vec![
            exomonad_actor::ActorEffectKey::Commands,
            exomonad_actor::ActorEffectKey::Watches,
        ];
        let effects = tidepool_mcp::ensure_effects_module(&declarations).expect("actor effects");
        let mut include = effects.include_paths().to_vec();
        include.push(eval_harness::prelude_path());
        let (layers, preamble) = NotebookSourceOwner::capture(
            &include,
            &tidepool_mcp::build_preamble(&declarations, false),
            NotebookEffects::CommandsAndWatches,
            observation.unwrap_or_default(),
        );
        assert!(
            exomonad_actor::ActorSourceLayers::validate_source_authority(
                layers.as_ref(),
                &exomonad_actor::CheckpointSourceLayer::default(),
            )
            .is_err(),
            "an empty capsule cannot authorize the captured notebook inputs"
        );
        let include = layers.snapshot.paths.clone();
        let session = support::process_unique_session(bucket);
        let root = tempfile::tempdir().expect("concurrent actor session root");
        let lib = SessionLib::open(session, root.path(), ModuleEnv::standalone_default())
            .expect("declaration plane")
            .with_validation_include(include.clone());
        let machine =
            ResidentSession::unbootstrapped(NoHandlers, TestSink, DEFAULT_NURSERY_SIZE, Some(lib));
        let compiled = compile_notebook_entry(&machine, &preamble, &include, root.path());
        let (mut forest, mut deployments) = ResidentForest::new(
            ActorWorkbenchSource::new(preamble, include)
                .with_cell_cpu_limit(cpu_limit)
                .expect("valid notebook CPU policy")
                .with_spec("Tidepool.Agent.Contract.defaultWorkbenchSpec")
                .with_installed_effect_support(
                    std::iter::once(exomonad_tool::ToolEffectKey::ContextReadWrite).chain(
                        actor_effects
                            .iter()
                            .copied()
                            .map(exomonad_tool::ToolEffectKey::Actor),
                    ),
                ),
            session,
            machine,
            None,
            exomonad_actor::Incarnation::FIRST,
        )
        .await
        .expect("start resident forest");
        let source_effect =
            exomonad_tool::ToolEffectKey::Actor(exomonad_actor::ActorEffectKey::Source);
        assert!(!forest
            .installed_intrinsic_effect_support()
            .contains(&source_effect));
        // Immutable compiler input ownership is available even though this
        // snapshot cannot publish reloads or grant authored Source operations.
        forest.set_source_layers(layers);
        assert!(forest
            .installed_intrinsic_effect_support()
            .contains(&source_effect));
        assert!(!actor_effects.contains(&exomonad_actor::ActorEffectKey::Source));
        let mut preparation = exomonad_actor::CompilerPreparationOwner::new();
        let prepared = preparation
            .scope(forest.new_program_root(
                "concurrent-publication".into(),
                exomonad_actor::ActorCapabilities::default().with_effect_keys(actor_effects),
                std::sync::Arc::new(compiled),
            ))
            .await;
        assert!(
            prepared.cleanup.observation().is_confirmed(),
            "root preparation cleanup: {:?}",
            prepared.cleanup
        );
        let (actor, _task) = prepared.action.expect("concurrent workbench");
        let deployment =
            tokio::time::timeout(std::time::Duration::from_secs(600), deployments.recv())
                .await
                .expect("selected notebook installation progresses")
                .expect("selected notebook policy installation");
        let installation = match deployment {
            LocalResidentDeployment::PolicyInstalled(installation) => installation,
            LocalResidentDeployment::Retired { terminal, .. } => {
                panic!("notebook retired before policy installation: {terminal:?}")
            }
            other => panic!("notebook installation received {}", other.kind()),
        };
        assert_eq!(installation.actor.identity(), actor.identity());
        let policy = installation.policy;
        let (entered, started) = tokio::sync::mpsc::unbounded_channel();
        let backend = std::sync::Arc::new(DelayedCommandBackend {
            keyed: Some(KeyedCommandGates {
                started: entered,
                release: markers
                    .iter()
                    .map(|marker| ((*marker).to_owned(), tokio::sync::Semaphore::new(0)))
                    .collect(),
                completed: Default::default(),
            }),
            ..Default::default()
        });
        let owner = actor.identity();
        let supplied = backend.clone();
        let (deployment_owner, deployment_lifetime) = tokio::sync::watch::channel(());
        let deployment_task = tokio::spawn(async move {
            let _deployment_owner = deployment_owner;
            while let Some(deployment) = deployments.recv().await {
                match deployment {
                    LocalResidentDeployment::CommandBackend(request) => {
                        assert_eq!(request.owner, owner);
                        let backend: std::sync::Arc<
                            dyn exomonad_actor::command_jobs::CommandBackend,
                        > = supplied.clone();
                        request.supply(Ok(backend));
                    }
                    LocalResidentDeployment::ModelNotice(delivery) => match delivery.notice() {
                        exomonad_actor::ModelNotice::Watch(notification) => {
                            assert_eq!(notification.owner, owner)
                        }
                        exomonad_actor::ModelNotice::Settlement(notification) => {
                            assert_command_settlement(notification, owner, &supplied)
                        }
                    },
                    LocalResidentDeployment::Retired { actor: retired, .. } => {
                        assert_eq!(retired, owner);
                        break;
                    }
                    other => panic!("unexpected concurrency deployment: {}", other.kind()),
                }
            }
        });
        Self {
            forest,
            actor,
            policy,
            backend,
            started,
            deployment_task,
            deployment_lifetime,
            _root: root,
        }
    }

    fn spawn_cell(&self, key: &str, source: String) -> ResidentCellCall {
        let policy = self.policy.clone();
        let context = Self::cell_context(key);
        let service = self.deployment_lifetime.clone();
        tokio::spawn(async move {
            while_fixture_service_live(
                service,
                policy.dispatch_json_boxed(ToolInvocation {
                    context: Some(context),
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw(source),
                }),
            )
            .await
            .expect("deployment owner stopped while a cell was pending")
        })
    }

    fn cell_context(key: &str) -> ToolInvocationContext {
        ToolInvocationContext::external(
            "concurrent-publication".into(),
            key.into(),
            key.into(),
            Some(key.into()),
            None,
        )
    }

    async fn wait_started(&mut self, marker: &str, call: &mut ResidentCellCall) -> String {
        let (actual, job) =
            tokio::time::timeout(std::time::Duration::from_secs(180), async {
                tokio::select! {
                    started = self.started.recv() => started,
                    reply = &mut *call => panic!("{marker} settled before command admission: {reply:?}"),
                }
            })
                .await
                .expect("real cell reaches its command")
                .expect("command owner remains live");
        assert_eq!(actual, marker);
        assert!(!job.is_empty());
        let context = Self::cell_context(marker);
        let execution = wait_for_armed_call(&self.actor, &context, call).await;
        assert!(
            !call.is_finished(),
            "{marker} retains its independent continuation"
        );
        execution.as_str().into()
    }

    fn release(&self, marker: &str) {
        self.backend
            .keyed
            .as_ref()
            .expect("keyed backend")
            .release
            .get(marker)
            .expect("known marker")
            .add_permits(1);
    }

    async fn settle(
        call: ResidentCellCall,
    ) -> Result<serde_json::Value, exomonad_actor::ResidentToolError> {
        tokio::time::timeout(std::time::Duration::from_secs(600), call)
            .await
            .expect("real cell settles after gate release")
            .expect("cell dispatch task")
    }

    async fn read(&self, key: &str, source: &str) -> serde_json::Value {
        let reply = Self::settle(self.spawn_cell(key, source.into()))
            .await
            .expect("public read");
        assert_eq!(reply["status"], "committed", "{reply:?}");
        reply
    }

    async fn check_value(&self, key: &str, condition: &str) -> serde_json::Value {
        self.read(
            key,
            &format!("if ({condition}) then pure () else error \"fixture value changed\""),
        )
        .await
    }

    async fn shutdown(self, markers: &[&str]) {
        self.forest.shutdown().await;
        assert_eq!(
            self.actor.terminal().wait().await.kind,
            exomonad_actor::ActorExitKind::Cancelled,
        );
        let cleanup = self.actor.terminal().cleanup().expect("retained cleanup");
        assert!(cleanup.is_confirmed(), "{cleanup:?}");
        {
            let completed = self
                .backend
                .keyed
                .as_ref()
                .expect("keyed backend")
                .completed
                .lock()
                .expect("keyed completion lock");
            assert_eq!(
                completed.len(),
                markers.len(),
                "each command executes once: {completed:?}"
            );
            for marker in markers {
                assert_eq!(
                    completed
                        .iter()
                        .filter(|(actual, _)| actual == marker)
                        .count(),
                    1
                );
            }
            assert_eq!(
                completed
                    .iter()
                    .map(|(_, job)| job)
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                markers.len()
            );
        }
        assert_eq!(
            self.backend
                .cancellation_count
                .load(std::sync::atomic::Ordering::Acquire),
            0
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), self.deployment_task)
            .await
            .expect("retirement reaches the deployment owner")
            .expect("deployment owner succeeds");
    }
}

fn committed_execution(reply: &serde_json::Value) -> String {
    assert_eq!(reply["status"], "committed", "{reply:?}");
    let operations: Vec<_> = reply["items"]
        .as_array()
        .expect("item receipts")
        .iter()
        .filter_map(|item| item["operations"].as_array())
        .flatten()
        .collect();
    assert!(
        !operations.is_empty(),
        "real command/watch effects have receipts"
    );
    let execution = operations[0]["id"]["execution"]
        .as_str()
        .expect("execution identity");
    let mut addresses = std::collections::HashSet::new();
    for operation in &operations {
        assert_eq!(operation["disposition"], "committed");
        assert_eq!(operation["id"]["execution"], execution);
        assert!(
            addresses.insert((
                operation["id"]["inputUnitIndex"].as_u64().unwrap(),
                operation["id"]["effectOrdinal"].as_u64().unwrap()
            )),
            "no duplicated operation receipt"
        );
    }
    execution.into()
}

#[tokio::test]
async fn resident_same_name_shadowing_follows_completion_order() {
    let markers = ["shadow-0-A", "shadow-0-B", "shadow-1-A", "shadow-1-B"];
    let mut fixture = ConcurrentResident::new(185, &markers).await;
    for round in 0..2 {
        fixture
            .read(&format!("seed-{round}"), "x <- pure (0 :: Int)")
            .await;
        let source = include_str!("resident_local_actor/shadow_cell.hs");
        let mut a = fixture.spawn_cell(
            markers[round * 2],
            source
                .replace("OLD_BINDING", "oldA")
                .replace("MARKER", markers[round * 2])
                .replace("RESULT_VALUE", "11"),
        );
        let a_execution = fixture.wait_started(markers[round * 2], &mut a).await;
        let mut b = fixture.spawn_cell(
            markers[round * 2 + 1],
            source
                .replace("OLD_BINDING", "oldB")
                .replace("MARKER", markers[round * 2 + 1])
                .replace("RESULT_VALUE", "22"),
        );
        let b_execution = fixture.wait_started(markers[round * 2 + 1], &mut b).await;
        assert!(!a.is_finished() && !b.is_finished());
        fixture
            .check_value(&format!("parked-read-{round}"), "x == 0")
            .await;
        let (
            first,
            last,
            first_index,
            last_index,
            first_value,
            last_value,
            first_execution,
            last_execution,
        ) = if round == 0 {
            (
                a,
                b,
                round * 2,
                round * 2 + 1,
                "11",
                "22",
                a_execution,
                b_execution,
            )
        } else {
            (
                b,
                a,
                round * 2 + 1,
                round * 2,
                "22",
                "11",
                b_execution,
                a_execution,
            )
        };
        fixture.release(markers[first_index]);
        let first = ConcurrentResident::settle(first)
            .await
            .expect("first publication");
        assert_eq!(committed_execution(&first), first_execution);
        assert!(!last.is_finished(), "other cell remains parked");
        fixture
            .check_value(
                &format!("first-read-{round}"),
                &format!("x == {first_value}"),
            )
            .await;
        fixture.release(markers[last_index]);
        let last = ConcurrentResident::settle(last)
            .await
            .expect("last publication");
        assert_eq!(committed_execution(&last), last_execution);
        assert_ne!(committed_execution(&first), committed_execution(&last));
        fixture
            .check_value(&format!("last-read-{round}"), &format!("x == {last_value}"))
            .await;
        fixture
            .check_value(&format!("captured-read-{round}"), "oldA == 0 && oldB == 0")
            .await;
    }
    fixture.shutdown(&markers).await;
}

#[tokio::test]
async fn resident_invalid_concurrent_declaration_join_publishes_nothing_from_loser() {
    let markers = ["join-A", "join-B"];
    let mut fixture = ConcurrentResident::new(186, &markers).await;
    fixture
        .read(
            "join-base",
            include_str!("resident_local_actor/join_base.hs"),
        )
        .await;
    let source = include_str!("resident_local_actor/conflicting_join_cell.hs");
    let mut a = fixture.spawn_cell(
        markers[0],
        source
            .replace("SIDE", "A")
            .replace("MARKER", markers[0])
            .replace("RESULT_VALUE", "11"),
    );
    let a_execution = fixture.wait_started(markers[0], &mut a).await;
    let mut b = fixture.spawn_cell(
        markers[1],
        source
            .replace("SIDE", "B")
            .replace("MARKER", markers[1])
            .replace("RESULT_VALUE", "22"),
    );
    let b_execution = fixture.wait_started(markers[1], &mut b).await;
    assert!(
        !a.is_finished() && !b.is_finished(),
        "both complete cells admitted before publication"
    );
    fixture.release(markers[1]);
    let winner = ConcurrentResident::settle(b)
        .await
        .expect("B publishes its valid instance");
    let winner_execution = committed_execution(&winner);
    assert_eq!(winner_execution, b_execution);
    fixture.release(markers[0]);
    let failure = ConcurrentResident::settle(a)
        .await
        .expect_err("A's concurrent instance conflicts");
    let exomonad_actor::ResidentToolError::Invocation(
        exomonad_actor::KernelInvocationFailure::Workbench(failure),
    ) = failure
    else {
        panic!("expected publication workbench failure: {failure:?}");
    };
    assert!(
        failure.detail.contains("private publication rejected"),
        "{failure:?}"
    );
    assert!(
        failure.detail.contains("ClassInstanceConflict"),
        "the real compiler join refuses the concurrent instances: {failure:?}"
    );
    let operations: Vec<_> = failure
        .receipts
        .iter()
        .flat_map(|receipt| &receipt.operations)
        .collect();
    assert!(
        !operations.is_empty(),
        "completed effects survive publication rejection"
    );
    let loser_execution = &operations[0].id.execution;
    assert_eq!(loser_execution.as_str(), a_execution);
    assert_ne!(loser_execution.as_str(), winner_execution);
    for operation in &operations {
        assert_eq!(&operation.id.execution, loser_execution);
        assert_eq!(
            operation.disposition,
            tidepool_runtime::session::WorkbenchOperationDisposition::Committed
        );
    }
    fixture
        .check_value(
            "join-winner-read",
            "joinValue False + onlyB + joinedB == 66",
        )
        .await;
    fixture
        .check_value(
            "join-winner-constructor",
            "case OnlyB of OnlyB -> (22 :: Int) == 22",
        )
        .await;
    for (key, source) in [
        ("join-no-loser-early-native", "onlyA"),
        ("join-no-loser-late-native", "joinedA"),
        (
            "join-no-loser-declaration",
            "case OnlyA of OnlyA -> (11 :: Int)",
        ),
    ] {
        let refused = ConcurrentResident::settle(fixture.spawn_cell(key, source.into()))
            .await
            .expect("invalid fresh source has a structured rejection");
        assert_eq!(
            refused["status"], "rejected",
            "loser publishes nothing: {refused:?}"
        );
    }
    fixture.shutdown(&markers).await;
}

enum WatchCase {
    PrimaryRoundTrip,
    PrimaryInterleavedPublication,
    StructuredRoundTrip,
    StructuredCommandPresentation,
    PrimaryCommandRetainBinding,
    PrimaryCommandRetainBindingFailure,
    PrimaryCancellation,
    PrimarySleepCancellation,
    PrimaryCommandAwaitCancellation,
    PrimaryCommandForegroundCancellation,
    PrimaryCommandRenderCancellation,
    PrimaryCommandNotifyCancellation,
}

async fn resident_await_watch_case(case: WatchCase) {
    let interleaved = matches!(case, WatchCase::PrimaryInterleavedPublication);
    let structured_command = matches!(case, WatchCase::StructuredCommandPresentation);
    let binding_failure = matches!(case, WatchCase::PrimaryCommandRetainBindingFailure);
    let retain_command_binding = matches!(case, WatchCase::PrimaryCommandRetainBinding);
    let direct_binding_cell = binding_failure || retain_command_binding;
    let primary = !matches!(
        case,
        WatchCase::StructuredRoundTrip | WatchCase::StructuredCommandPresentation
    );
    let command_observation = match case {
        WatchCase::PrimaryCommandAwaitCancellation => {
            Some("Cmd.observe (Cmd.Observation Cmd.UntilFinished 0) job")
        }
        WatchCase::PrimaryCommandForegroundCancellation => Some("Cmd.await job"),
        WatchCase::PrimaryCommandRenderCancellation => Some("do { completed <- Watch.await (Cmd.awaitFinished job); case completed of { Left issue -> error (show issue); Right terminal -> case job of { NativeJob.Job key -> send (CommandRenderWith key (RenderCommandCompletion terminal 1024)) } } }"),
        WatchCase::PrimaryCommandNotifyCancellation => {
            Some("Cmd.observeCompletion (Cmd.Observation Cmd.UntilFinished 0) job")
        }
        _ => None,
    };
    let cancel_first = command_observation.is_some()
        || matches!(
            case,
            WatchCase::PrimaryCancellation | WatchCase::PrimarySleepCancellation
        );
    let cancel_sleep = matches!(case, WatchCase::PrimarySleepCancellation);
    if std::env::var_os("TIDEPOOL_ACTOR_TEST_TRACE").is_some() {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_writer(std::io::stderr)
            .try_init()
            .expect("one test tracing subscriber");
    }
    eval_harness::require_extract();

    let session = support::process_unique_session(if retain_command_binding {
        185
    } else if binding_failure {
        186
    } else if command_observation.is_some() {
        184
    } else if cancel_sleep {
        183
    } else if cancel_first {
        182
    } else if primary {
        180
    } else {
        181
    });
    let mut declarations = if direct_binding_cell {
        vec![
            tidepool_mcp::agent_tools_decl(),
            tidepool_mcp::actor_local_decl(),
            tidepool_mcp::commands_decl(),
        ]
    } else {
        vec![
            tidepool_mcp::agent_tools_decl(),
            tidepool_mcp::actor_decl(),
            tidepool_mcp::actor_kernel_decl(),
            tidepool_mcp::actor_local_decl(),
            tidepool_mcp::commands_decl(),
            tidepool_mcp::fs_read_decl(),
            tidepool_mcp::sleep_decl(),
        ]
    };
    if primary {
        declarations.push(tidepool_mcp::context_read_write_decl());
        declarations.push(tidepool_mcp::agent_session_decl());
    }
    let effects = tidepool_mcp::ensure_effects_module(&declarations).expect("actor effects");
    let mut include = effects.include_paths().to_vec();
    include.push(eval_harness::prelude_path());
    let preamble = tidepool_mcp::build_preamble(&declarations, false);
    let (source_layers, preamble) = if primary {
        let row = if direct_binding_cell {
            NotebookEffects::Commands
        } else {
            NotebookEffects::CommandsWatchesAndSleep
        };
        let (layers, preamble) =
            NotebookSourceOwner::capture(&include, &preamble, row, Default::default());
        include = layers.snapshot.paths.clone();
        (Some(layers), preamble)
    } else {
        // The structured dispatcher is compiled as a complete policy module.
        let preamble = insert_preamble_imports(
            &preamble,
            "Tidepool.Agent.Contract\nqualified Tidepool.Agent.Watch as Watch\nTidepool.Agent.Watch (Watches)",
        );
        (None, format!(
            "{preamble}\
             type ActorEffects = '[AgentTools, Actor, Commands, Watch.Watches, Sleep]\n\
             data WaitInput = WaitInput {{ delay :: Int }} deriving (Generic, FromJSON, JsonSchema)\n\
             data WaitOutput = WaitOutput {{ settled :: Bool }} deriving (Generic, ToJSON, JsonSchema)\n\
             data ResidentTools mode = ResidentTools {{ waitForCommand :: mode :- Call WaitInput WaitOutput }} deriving (Generic)\n"
        ))
    };
    let preamble = if matches!(case, WatchCase::PrimaryCommandRenderCancellation) {
        insert_preamble_imports(&preamble, "qualified Tidepool.Command.Types as NativeJob")
    } else {
        preamble
    };
    let templates = resident_workbench_templates(&preamble, "ActorEffects", "");
    let include_refs: Vec<_> = include.iter().map(std::path::PathBuf::as_path).collect();
    let session_root = tempfile::tempdir().expect("session root");
    let lib = SessionLib::open(
        session,
        session_root.path(),
        ModuleEnv::standalone_default(),
    )
    .expect("declaration plane")
    .with_validation_include(include.clone());
    let machine =
        ResidentSession::unbootstrapped(NoHandlers, TestSink, DEFAULT_NURSERY_SIZE, Some(lib));
    let notebook =
        primary.then(|| compile_notebook_entry(&machine, &preamble, &include, session_root.path()));
    let structured_program = if primary {
        None
    } else {
        let retained = machine.prepared_retained();
        let compiled = match tidepool_testing::with_settlement(|settlement| {
            run_turn(
                HaskellTurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: if structured_command {
                        include_str!("resident_local_actor/await_command_policy.hs")
                    } else {
                        include_str!("resident_local_actor/await_watch_policy.hs")
                    },
                    templates: &templates,
                    include: &include_refs,
                    session_root: session_root.path(),
                    inject_modules: &[],
                    gen: 1,
                    verdict: None,
                    retained_imports: &retained,
                },
                settlement,
            )
        })
        .expect("compile awaitWatch policy")
        {
            TurnResult::Expr { compiled, .. } => compiled,
            other => panic!("policy should be an expression, got {other:?}"),
        };
        Some(std::sync::Arc::new(compiled))
    };
    let mut source = ActorWorkbenchSource::new(preamble, include);
    if primary {
        source = source
            .with_spec("Tidepool.Agent.Contract.defaultWorkbenchSpec")
            .with_installed_effect_support([
                exomonad_tool::ToolEffectKey::ContextReadWrite,
                exomonad_tool::ToolEffectKey::Actor(exomonad_actor::ActorEffectKey::Commands),
                exomonad_tool::ToolEffectKey::Actor(exomonad_actor::ActorEffectKey::Watches),
                exomonad_tool::ToolEffectKey::Actor(exomonad_actor::ActorEffectKey::Sleep),
            ]);
    }
    let (mut forest, mut deployments) = ResidentForest::new(
        source,
        session,
        machine,
        None,
        exomonad_actor::Incarnation::FIRST,
    )
    .await
    .expect("start resident forest");
    if let Some(layers) = source_layers {
        forest.set_source_layers(layers);
    }
    let (actor, task, policy): (
        _,
        _,
        std::sync::Arc<dyn exomonad_actor::ResidentToolEndpoint>,
    ) = if primary {
        let mut preparation = exomonad_actor::CompilerPreparationOwner::new();
        let prepared = preparation
            .scope(forest.new_program_root(
                "resident-await-watch".into(),
                exomonad_actor::ActorCapabilities::default().with_effect_keys(
                    if direct_binding_cell {
                        vec![exomonad_actor::ActorEffectKey::Commands]
                    } else {
                        vec![
                            exomonad_actor::ActorEffectKey::Commands,
                            exomonad_actor::ActorEffectKey::Watches,
                            exomonad_actor::ActorEffectKey::Sleep,
                        ]
                    },
                ),
                std::sync::Arc::new(notebook.expect("primary notebook installation")),
            ))
            .await;
        assert!(
            prepared.cleanup.observation().is_confirmed(),
            "root preparation cleanup: {:?}",
            prepared.cleanup
        );
        let (actor, task) = prepared.action.expect("spawn primary workbench");
        let deployment = deployments
            .recv()
            .await
            .expect("primary notebook policy installation");
        let installation = match deployment {
            LocalResidentDeployment::PolicyInstalled(installation) => installation,
            LocalResidentDeployment::Retired { terminal, .. } => {
                panic!("primary notebook retired before installation: {terminal:?}")
            }
            other => panic!(
                "primary notebook expected installation, received {}",
                other.kind()
            ),
        };
        assert_eq!(installation.actor.identity(), actor.identity());
        (actor, Some(task), installation.policy)
    } else {
        let mut preparation = exomonad_actor::CompilerPreparationOwner::new();
        let prepared = preparation
            .scope(forest.new_program_root(
                "resident-await-watch".into(),
                exomonad_actor::ActorCapabilities::default(),
                structured_program.expect("structured program"),
            ))
            .await;
        assert!(
            prepared.cleanup.observation().is_confirmed(),
            "structured root preparation: {:?}",
            prepared.cleanup
        );
        let (actor, task) = prepared.action.expect("spawn local resident root");
        let LocalResidentDeployment::PolicyInstalled(installation) =
            deployments.recv().await.expect("policy installation")
        else {
            panic!("root retired before installing policy");
        };
        assert_eq!(installation.actor.identity(), actor.identity());
        (actor, Some(task), installation.policy)
    };
    let command_backend = std::sync::Arc::new(DelayedCommandBackend {
        manual_release: interleaved,
        ..DelayedCommandBackend::default()
    });
    let settled = if cancel_first {
        None
    } else {
        let settled_context = ToolInvocationContext::external(
            "await-watch-test".into(),
            "turn-settled".into(),
            "call-settled".into(),
            Some("call-settled".into()),
            None,
        );
        let mut settled_call = {
            let actor = actor.clone();
            let policy = policy.clone();
            let context = settled_context.clone();
            tokio::spawn(async move {
                let arguments = if primary {
                    ToolArguments::Raw(if retain_command_binding {
                        include_str!("resident_local_actor/command_retain_binding_cell.hs").into()
                    } else if binding_failure {
                        include_str!("resident_local_actor/command_retain_binding_failure_cell.hs")
                            .into()
                    } else if interleaved {
                        include_str!("resident_local_actor/interleaved_bind_cell.hs").into()
                    } else {
                        include_str!("resident_local_actor/await_watch_cell.hs")
                            .replace("DELAY", "1")
                    })
                } else {
                    ToolArguments::Structured(serde_json::json!({"delay": 1}))
                };
                if direct_binding_cell {
                    let ToolArguments::Raw(source) = arguments else {
                        unreachable!("binding tests always dispatch source cells")
                    };
                    dispatch_unbound_workbench_cell(&actor, &source).await
                } else {
                    policy
                        .dispatch_boxed(ToolInvocation {
                            context: Some(context),
                            name: if primary {
                                exomonad_actor::HASKELL_TOOL
                            } else {
                                "wait_for_command"
                            }
                            .into(),
                            arguments,
                        })
                        .await
                        .map(|response| {
                            response
                                .into_json()
                                .expect("serialize typed resident tool response")
                        })
                }
            })
        };
        tokio::time::timeout(std::time::Duration::from_secs(180), async {
        tokio::select! {
            () = supply_command_until_started(&mut deployments, command_backend.clone(), actor.identity()) => {},
            reply = &mut settled_call => panic!("watch cell settled before starting its command: {reply:?}"),
        }
    }).await.expect("command start is bounded");
        if primary && !direct_binding_cell {
            wait_for_armed_call(&actor, &settled_context, &mut settled_call).await;
        }
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut settled_call)
                .await
                .is_err(),
            "awaitWatch must keep the hosted workbench parked while its exact command is live"
        );
        if interleaved {
            let second_context = ToolInvocationContext::external(
                "await-watch-test".into(),
                "turn-settled".into(),
                "publish-B".into(),
                Some("publish-B".into()),
                None,
            );
            let second = tokio::time::timeout(
                std::time::Duration::from_secs(180),
                policy.dispatch_boxed(ToolInvocation {
                    context: Some(second_context),
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw("b :: Int\nb = 40".into()),
                }),
            )
            .await
            .expect("B publishes while A remains parked")
            .expect("B publication")
            .into_json()
            .expect("serialize B publication");
            assert_eq!(second["status"], "committed", "{second:?}");
            assert!(
                !settled_call.is_finished(),
                "A still owns its parked continuation"
            );
            command_backend.release.notify_one();
        }
        if primary && !direct_binding_cell {
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while !actor.hosted_cell_computing() && !settled_call.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("ready watch resumes promptly into the same cell");
        }
        // The resumed expression retains its effect receipts; structured tools
        // additionally return their semantic JSON result.
        let settled = tokio::time::timeout(
            std::time::Duration::from_secs(if primary { 600 } else { 5 }),
            settled_call,
        )
        .await
        .expect("watch settles")
        .expect("watch call task");
        if binding_failure {
            let Err(error) = settled else {
                panic!("the deliberately failing post-effect cell must fail: {settled:?}");
            };
            let exomonad_actor::ResidentToolError::Invocation(
                exomonad_actor::KernelInvocationFailure::Workbench(failure),
            ) = error
            else {
                panic!("post-effect failure should retain a workbench receipt: {error:?}");
            };
            let receipt = failure
                .receipts
                .last()
                .expect("failed unit receipt is retained");
            assert!(
                receipt.installed_bindings.is_empty(),
                "failed expression installs no automatic Job: {receipt:?}"
            );
            let binding = "unpublishedCommand";
            assert!(
                matches!(
                    failure.publication.as_ref(),
                    Some(
                        tidepool_runtime::session::WorkbenchPublicationOutcome::NotPublished {
                            reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed
                        }
                    )
                ),
                "a failed cell publishes no names: {:?}",
                failure.publication
            );
            assert!(!binding.contains("session_id:"), "{receipt:?}");
            assert_eq!(
                receipt.operations.len(),
                2,
                "start and await committed before the later cell failure: {receipt:?}"
            );
            assert_eq!(
                receipt
                    .operations
                    .iter()
                    .map(|operation| operation.effect.as_str())
                    .collect::<Vec<_>>(),
                ["command start", "command wait"],
                "start and await remain distinct Commands operations: {receipt:?}"
            );
            for (ordinal, operation) in receipt.operations.iter().enumerate() {
                assert_eq!(operation.id.effect_ordinal, ordinal);
                assert_eq!(
                    operation.disposition,
                    tidepool_runtime::session::WorkbenchOperationDisposition::Committed
                );
            }
            assert!(
                receipt
                    .operations
                    .iter()
                    .all(|operation| !operation.effect.contains("Present")),
                "starting a command does not implicitly present command output: {receipt:?}"
            );
            assert!(
                receipt
                    .operations
                    .iter()
                    .all(|operation| operation.display.is_none()),
                "starting the command job produces no display output: {receipt:?}"
            );
            let binding_read =
                dispatch_unbound_workbench_cell(&actor, &format!("Cmd.await {binding} >> pure ()"))
                    .await
                    .expect("discarded name produces a structured rejection");
            assert_eq!(binding_read["status"], "rejected", "{binding_read:?}");
            let job = command_backend
                .output
                .lock()
                .expect("backend output lock")
                .iter()
                .find_map(|(job, text)| text.is_empty().then(|| job.clone()))
                .expect("the completed command retains its output by session id");
            let recovered = exomonad_actor::command_jobs::CommandBackend::output(
                command_backend.as_ref(),
                &job,
                1024,
            )
            .await
            .expect("same session id recovers output after the cell fails");
            assert!(recovered.stdout.finished);
            assert_eq!(
                command_backend
                    .completion_count
                    .load(std::sync::atomic::Ordering::SeqCst),
                1,
                "recovering by session id observes the original command without replay"
            );
            forest.shutdown().await;
            return;
        }
        let settled = settled.expect("watch tool call");
        if primary {
            assert_eq!(settled["status"], "committed", "{settled:?}");
            if interleaved {
                let read_context = ToolInvocationContext::external(
                    "await-watch-test".into(),
                    "turn-settled".into(),
                    "read-joined".into(),
                    Some("read-joined".into()),
                    None,
                );
                let joined = policy
                    .dispatch_boxed(ToolInvocation {
                        context: Some(read_context),
                        name: exomonad_actor::HASKELL_TOOL.into(),
                        arguments: ToolArguments::Raw(
                            "if a + b == 42 then pure () else error \"joined binding changed\""
                                .into(),
                        ),
                    })
                    .await
                    .expect("read joined values")
                    .into_json()
                    .expect("serialize joined values");
                assert_eq!(joined["status"], "committed", "{joined:?}");
                forest.shutdown().await;
                return;
            }
            if retain_command_binding {
                let installed_bindings = settled["items"][0]["installedBindings"]
                    .as_array()
                    .expect("host binding references");
                assert_eq!(
                    installed_bindings,
                    &[serde_json::json!("retainedCommand")],
                    "explicit binder only: {settled:?}"
                );
                let binding = "retainedCommand";
                let operations = settled["items"][0]["operations"]
                    .as_array()
                    .expect("retained binding effect receipts");
                assert_eq!(operations.len(), 2, "{settled:?}");
                assert_eq!(
                    operations
                        .iter()
                        .map(|operation| operation["effect"].as_str().unwrap())
                        .collect::<Vec<_>>(),
                    ["command start", "command wait"],
                    "start and await do not emit a presentation operation: {settled:?}"
                );
                assert!(
                    operations
                        .iter()
                        .all(|operation| operation["display"].is_null()),
                    "the effect receipt carries no display output: {settled:?}"
                );
                let binding_read = dispatch_unbound_workbench_cell(
                    &actor,
                    &format!("Cmd.await {binding} >> pure ()"),
                )
                .await
                .expect("the retained binding can be used by a later cell");
                assert_eq!(binding_read["status"], "committed", "{binding_read:?}");
                assert_eq!(
                    binding_read["items"][0]["operations"][0]["effect"], "command wait",
                    "{binding_read:?}"
                );
                forest.shutdown().await;
                return;
            }
            let operations = settled["items"][0]["operations"]
                .as_array()
                .expect("operation receipts");
            assert_eq!(
                operations
                    .iter()
                    .map(|operation| operation["effect"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "command start",
                    "watch",
                    "watch",
                    "awaitWatch",
                    "observed decision",
                    "pollWatch command",
                    "forgetWatch"
                ],
                "{settled:?}",
            );
            for (ordinal, operation) in operations.iter().enumerate() {
                assert_eq!(operation["id"]["effectOrdinal"], ordinal, "{settled:?}");
                assert_eq!(operation["id"]["inputUnitIndex"], 0, "{settled:?}");
                assert_eq!(operation["disposition"], "committed", "{settled:?}");
            }
        } else {
            assert_eq!(settled, serde_json::json!({"settled": true}));
            forest.shutdown().await;
            task.expect("structured actor task")
                .await
                .expect("actor task");
            return;
        }
        Some(settled)
    };

    let cancelled_context = ToolInvocationContext::external(
        "await-watch-test".into(),
        "turn-cancelled".into(),
        "call-cancelled".into(),
        Some("call-cancelled".into()),
        None,
    );
    let mut cancelled_call = {
        let policy = policy.clone();
        let context = cancelled_context.clone();
        tokio::spawn(async move {
            policy
                .dispatch_json_boxed(ToolInvocation {
                    context: Some(context),
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw(if cancel_sleep {
                        include_str!("resident_local_actor/await_sleep_cell.hs").into()
                    } else if let Some(observation) = command_observation {
                        include_str!("resident_local_actor/await_command_cell.hs")
                            .replace("OBSERVATION", observation)
                    } else {
                        include_str!("resident_local_actor/await_watch_cell.hs")
                            .replace("DELAY", "3")
                    }),
                })
                .await
        })
    };
    if cancel_sleep {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !actor.hosted_cell_computing() {
                assert!(
                    !cancelled_call.is_finished(),
                    "sleep must admit its hosted control"
                );
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("hosted sleep admission is prompt");
    } else {
        let cancellation_start_bound = 180;
        tokio::time::timeout(std::time::Duration::from_secs(cancellation_start_bound), async {
        tokio::select! {
            () = supply_command_until_started(&mut deployments, command_backend.clone(), actor.identity()) => {},
            reply = &mut cancelled_call => panic!("cancellable watch cell settled before starting its command: {reply:?}"),
        }
    }).await.expect("cancellable command start is bounded");
    }
    let armed_execution =
        wait_for_armed_call(&actor, &cancelled_context, &mut cancelled_call).await;
    if cancel_sleep {
        if let Ok(reply) =
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut cancelled_call).await
        {
            panic!("captured sleep settled before cancellation: {reply:?}");
        }
    }
    let cancellation = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match policy
                .cancel_workbench_boxed(
                    cancelled_context.clone(),
                    exomonad_actor::WorkbenchCancellationCause::Unknown,
                )
                .await
                .expect("cancel awaitWatch")
            {
                exomonad_actor::WorkbenchCancellationOutcome::NotSleeping { .. } => {
                    tokio::task::yield_now().await;
                }
                outcome => break outcome,
            }
        }
    })
    .await
    .expect("awaitWatch cancellation is prompt");
    let retained_reply = match cancellation {
        exomonad_actor::WorkbenchCancellationOutcome::Cancelled { execution, reply } => {
            assert_eq!(execution, armed_execution);
            reply
        }
        other => panic!("exact native continuation was not cancelled: {other:?}"),
    };
    let returned_reply =
        tokio::time::timeout(std::time::Duration::from_secs(2), &mut cancelled_call)
            .await
            .expect("cancelled workbench settles")
            .expect("cancelled workbench task");
    match (retained_reply, returned_reply) {
        (Ok(retained), Ok(returned)) => {
            assert_eq!(serde_json::to_value(retained).unwrap(), returned)
        }
        (Err(retained), Err(exomonad_actor::ResidentToolError::Invocation(returned))) => {
            assert_eq!(retained, returned)
        }
        other => panic!("cancellation and original terminal reply differ: {other:?}"),
    }
    if !cancel_sleep {
        if command_observation.is_some() {
            assert_eq!(
                command_backend
                    .completion_count
                    .load(std::sync::atomic::Ordering::Acquire),
                0,
                "the observation cancels before the independent job finishes"
            );
        }
        wait_for_command_completions(&command_backend, if cancel_first { 1 } else { 2 }).await;
        if command_observation.is_some() {
            assert_eq!(
                command_backend
                    .cancellation_count
                    .load(std::sync::atomic::Ordering::Acquire),
                0,
                "cancelling the cell's observation does not cancel the command job"
            );
        }
    }

    if matches!(case, WatchCase::PrimaryRoundTrip) {
        if let Some(settled) = &settled {
            assert_eq!(settled["items"][0]["kind"], "expression");
            assert!(
                settled["items"][0].get("installedBindings").is_none(),
                "resumed bare expressions do not publish capture names: {settled:?}"
            );
        }
    }
    forest.shutdown().await;
    assert_eq!(
        actor.terminal().wait().await.kind,
        exomonad_actor::ActorExitKind::Cancelled
    );
    loop {
        match deployments
            .recv()
            .await
            .expect("actor retirement is published")
        {
            LocalResidentDeployment::ModelNotice(delivery) => match delivery.notice() {
                exomonad_actor::ModelNotice::Watch(notification) => {
                    assert_eq!(notification.owner, actor.identity());
                    assert_eq!(
                        notification.current,
                        exomonad_actor::WatchStateProjection::Ready
                    );
                }
                exomonad_actor::ModelNotice::Settlement(notification) => {
                    assert_command_settlement(notification, actor.identity(), &command_backend);
                }
            },
            LocalResidentDeployment::Retired { actor: retired, .. } => {
                assert_eq!(retired, actor.identity());
                break;
            }
            other => panic!("unexpected final deployment: {}", other.kind()),
        }
    }
    if !primary {
        if let Some(settled) = settled {
            assert_eq!(settled["items"][0]["output"], "True", "{settled:?}");
        }
    }
}

#[tokio::test]
async fn compiled_tool_replies_and_finishes_with_unjoined_green_children() {
    resident_cleanup_case_mode(false, true).await;
}

async fn resident_cleanup_case(fail_hook: bool) {
    resident_cleanup_case_mode(fail_hook, false).await;
}

async fn bounded_compiled_policy_call(
    endpoint: &dyn exomonad_actor::ResidentToolEndpoint,
    name: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        endpoint.dispatch_json_boxed(ToolInvocation {
            context: None,
            name: name.into(),
            arguments: ToolArguments::Structured(arguments),
        }),
    )
    .await
    .expect("compiled tool makes progress after policy preparation")
    .expect("compiled tool reply")
}

async fn resident_cleanup_case_mode(fail_hook: bool, unjoined_green: bool) {
    eval_harness::require_extract();

    let session = support::process_unique_session(if unjoined_green {
        176
    } else if fail_hook {
        178
    } else {
        177
    });
    let mut declarations = vec![
        tidepool_mcp::agent_tools_decl(),
        tidepool_mcp::actor_decl(),
        tidepool_mcp::actor_kernel_decl(),
        tidepool_mcp::actor_local_decl(),
        tidepool_mcp::fs_read_decl(),
    ];
    if unjoined_green {
        declarations.push(tidepool_mcp::green_decl());
    }
    let effects = tidepool_mcp::ensure_effects_module(&declarations).expect("actor effects");
    let mut include = effects.include_paths().to_vec();
    include.push(eval_harness::prelude_path());
    let preamble = insert_preamble_imports(
        &tidepool_mcp::build_preamble(&declarations, false),
        "Tidepool.Agent.Contract",
    );
    let preamble = insert_preamble_imports(&preamble, "Tidepool.Effects.Row (knownEffects)");
    let preamble = if unjoined_green {
        insert_preamble_imports(&preamble, "qualified Tidepool.Async as Async")
    } else {
        preamble
    };
    let actor_effects = if unjoined_green {
        "'[AgentTools, Actor, Green]"
    } else {
        "'[AgentTools, Actor]"
    };
    let preamble = format!(
        "{preamble}\
         type ActorEffects = {actor_effects}\n\
         data EchoInput = EchoInput {{ value :: Int }} deriving (Generic, FromJSON, JsonSchema)\n\
         data EchoOutput = EchoOutput {{ doubled :: Int }} deriving (Generic, ToJSON, JsonSchema)\n\
         data SpawnInput = SpawnInput {{ seed :: Int }} deriving (Generic, FromJSON, JsonSchema)\n\
         data SpawnOutput = SpawnOutput {{ started :: Bool }} deriving (Generic, ToJSON, JsonSchema)\n\
         data StateInput = StateInput {{ next :: Int }} deriving (Generic, FromJSON, JsonSchema)\n\
         data StateQuery = StateQuery deriving (Generic, FromJSON, JsonSchema)\n\
         data FinishInput = FinishInput {{ confirm :: Bool }} deriving (Generic, FromJSON, JsonSchema)\n\
         data StateOutput = StateOutput {{ current :: Int }} deriving (Generic, ToJSON, JsonSchema)\n\
         data ResidentTools mode = ResidentTools {{ doubleValue :: mode :- Call EchoInput EchoOutput, spawnChild :: mode :- Call SpawnInput SpawnOutput, currentValue :: mode :- Call StateQuery StateOutput, setValue :: mode :- Update StateInput StateOutput, finishValue :: mode :- Finish FinishInput StateOutput }} deriving (Generic)\n"
    );
    let templates = resident_workbench_templates(&preamble, "ActorEffects", "");
    let include_refs: Vec<_> = include.iter().map(std::path::PathBuf::as_path).collect();
    let session_root = tempfile::tempdir().expect("session root");
    let lib = SessionLib::open(
        session,
        session_root.path(),
        ModuleEnv::standalone_default(),
    )
    .expect("declaration plane")
    .with_validation_include(include.clone());
    let machine =
        ResidentSession::unbootstrapped(NoHandlers, TestSink, DEFAULT_NURSERY_SIZE, Some(lib));
    let retained = machine.prepared_retained();
    let compiled = match tidepool_testing::with_settlement(|settlement| {
        run_turn(
            HaskellTurnRequest {
                exact_context: None,
                session_id: None,
                turn_text: if unjoined_green {
                    include_str!("resident_local_actor/green_reply_policy.hs")
                } else if fail_hook {
                    include_str!("resident_local_actor/policy_failed_hook.hs")
                } else {
                    include_str!("resident_local_actor/policy.hs")
                },
                templates: &templates,
                include: &include_refs,
                session_root: session_root.path(),
                inject_modules: &[],
                gen: 1,
                verdict: None,
                retained_imports: &retained,
            },
            settlement,
        )
    })
    .expect("compile resident policy")
    {
        TurnResult::Expr { compiled, .. } => compiled,
        other => panic!("policy should be an expression, got {other:?}"),
    };
    let compiled = std::sync::Arc::new(compiled);
    let (forest, mut deployments) = ResidentForest::new(
        ActorWorkbenchSource::new(preamble, include),
        session,
        machine,
        None,
        exomonad_actor::Incarnation::FIRST,
    )
    .await
    .expect("start resident forest");
    let mut preparation = exomonad_actor::CompilerPreparationOwner::new();
    let prepared = preparation
        .scope(forest.new_program_root(
            "resident-local-policy".into(),
            exomonad_actor::ActorCapabilities::default(),
            std::sync::Arc::clone(&compiled),
        ))
        .await;
    assert!(
        prepared.cleanup.observation().is_confirmed(),
        "root preparation: {:?}",
        prepared.cleanup
    );
    let (actor, task) = prepared.action.expect("spawn local resident root");

    let LocalResidentDeployment::PolicyInstalled(installation) =
        deployments.recv().await.expect("policy installation")
    else {
        panic!("root retired before installing policy");
    };
    assert_eq!(installation.actor.identity(), actor.identity());
    let policy = installation.policy;
    let mut sibling_preparation = exomonad_actor::CompilerPreparationOwner::new();
    let sibling_prepared = sibling_preparation
        .scope(forest.new_program_root(
            "sibling".into(),
            exomonad_actor::ActorCapabilities::default(),
            compiled,
        ))
        .await;
    assert!(
        sibling_prepared.cleanup.observation().is_confirmed(),
        "sibling preparation: {:?}",
        sibling_prepared.cleanup
    );
    let (sibling, sibling_task) = sibling_prepared.action.expect("admit independent sibling");
    let LocalResidentDeployment::PolicyInstalled(sibling_installation) = deployments
        .recv()
        .await
        .expect("sibling policy installation")
    else {
        panic!("sibling retired before installation")
    };
    assert_eq!(sibling_installation.actor.identity(), sibling.identity());
    assert_eq!(sibling_installation.supervisor_parent, None);
    assert_eq!(sibling_installation.context_parent, None);

    if unjoined_green {
        assert_eq!(
            bounded_compiled_policy_call(
                policy.as_ref(),
                "double_value",
                serde_json::json!({"value": 6})
            )
            .await,
            serde_json::json!({"doubled": 12})
        );
        assert_eq!(
            bounded_compiled_policy_call(policy.as_ref(), "current_value", serde_json::json!({}))
                .await,
            serde_json::json!({"current": 0}),
            "reply continuation reaches another tool admission despite an unjoined child"
        );
        assert_eq!(
            bounded_compiled_policy_call(
                policy.as_ref(),
                "finish_value",
                serde_json::json!({"confirm": true})
            )
            .await,
            serde_json::json!({"current": 0})
        );
        task.await.expect("completed parent task");
        assert_eq!(
            actor.terminal().wait().await.kind,
            exomonad_actor::ActorExitKind::Completed
        );
        assert!(actor
            .terminal()
            .cleanup()
            .expect("original parent cleanup")
            .is_confirmed());
        assert_eq!(
            bounded_compiled_policy_call(
                sibling_installation.policy.as_ref(),
                "finish_value",
                serde_json::json!({"confirm": true})
            )
            .await,
            serde_json::json!({"current": 0})
        );
        sibling_task.await.expect("completed sibling task");
        assert_eq!(
            sibling.terminal().wait().await.kind,
            exomonad_actor::ActorExitKind::Completed
        );
        assert!(sibling
            .terminal()
            .cleanup()
            .expect("original sibling cleanup")
            .is_confirmed());
        assert!(forest
            .shutdown()
            .await
            .iter()
            .all(exomonad_actor::ForestRootShutdown::is_confirmed));
        return;
    }

    let changed = sibling_installation
        .policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "set_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"next": 73})),
        })
        .await
        .expect("change sibling state");
    assert_eq!(changed, serde_json::json!({"current": 73}));

    // Malformed state transitions and completion calls must refuse without
    // changing state or terminating the actor. The next valid call still runs.
    for (name, arguments) in [
        ("double_value", serde_json::json!({"value": "bad"})),
        ("set_value", serde_json::json!({"next": "bad"})),
        ("finish_value", serde_json::json!({"confirm": "bad"})),
    ] {
        let error = policy
            .dispatch_json_boxed(ToolInvocation {
                context: None,
                name: name.into(),
                arguments: ToolArguments::Structured(arguments),
            })
            .await
            .expect_err("malformed tool input is a refusal");
        assert!(
            matches!(
                error,
                exomonad_actor::ResidentToolError::Invocation(
                    exomonad_actor::KernelInvocationFailure::Rejected { .. }
                )
            ),
            "{error}"
        );
    }
    let unchanged = policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "current_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({})),
        })
        .await
        .expect("state remains available after refused transitions");
    assert_eq!(unchanged, serde_json::json!({"current": 0}));

    let doubled = policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "double_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"value": 6})),
        })
        .await
        .expect("double value");
    assert_eq!(doubled, serde_json::json!({"doubled": 12}));

    let spawned = policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "spawn_child".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"seed": 19})),
        })
        .await
        .expect("spawn and await child");
    // Q2-B (aad9f184b): a failed shutdown hook never rewrites the exit kind
    // the actor itself requested by completing normally. The child's own
    // program ran to completion regardless of `fail_hook`, so `awaitExit`
    // sees `Completed` both times and the hook's failure surfaces only as
    // this actor's own (parent's) cleanup confirmation below, never as the
    // child's reported exit kind.
    assert_eq!(spawned, serde_json::json!({"started": true}));
    let child_retired = deployments.recv().await.expect("child retirement");
    assert!(matches!(
        child_retired,
        LocalResidentDeployment::Retired { ref terminal, .. }
            if terminal.kind == exomonad_actor::ActorExitKind::Completed
    ));
    let finished = policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "finish_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"confirm": true})),
        })
        .await
        .expect("finish value");
    assert_eq!(finished, serde_json::json!({"current": 0}));
    task.await.expect("root actor task");
    let cleanup = actor.terminal().cleanup().expect("retained cleanup");
    assert_eq!(cleanup.actor(), actor.identity());
    assert_eq!(cleanup.is_confirmed(), !fail_hook, "{cleanup:?}");
    assert!(matches!(
        cleanup.realm(),
        exomonad_actor::CleanupComponentOutcome::Confirmed
    ));
    if fail_hook {
        assert!(matches!(
            cleanup.children(),
            exomonad_actor::CleanupComponentOutcome::Unconfirmed(_)
        ));
    }

    assert_eq!(
        actor.terminal().wait().await.kind,
        exomonad_actor::ActorExitKind::Completed
    );
    assert!(matches!(
        deployments.recv().await,
        Some(LocalResidentDeployment::Retired { actor: retired, .. })
            if retired == actor.identity()
    ));
    // External host composition can construct the canonical projection, but a
    // terminal actor cannot silently retarget its independently live sibling.
    let canonical = exomonad_actor::ResidentInteractivePolicy::local(actor.clone());
    let error = exomonad_actor::ResidentToolEndpoint::seal_hosted_work_boxed(&canonical)
        .await
        .expect_err("terminal canonical projection remains terminal");
    assert!(matches!(error,
        exomonad_actor::ResidentToolError::Invocation(
            exomonad_actor::KernelInvocationFailure::ActorExited(identity))
                if identity == actor.identity()));

    // The first tree's retirement must preserve the sibling's live closures.
    let retained = sibling_installation
        .policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "current_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({})),
        })
        .await
        .expect("sibling survives root retirement");
    assert_eq!(retained, serde_json::json!({"current": 73}));
    sibling_installation
        .policy
        .dispatch_json_boxed(ToolInvocation {
            context: None,
            name: "finish_value".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"confirm": true})),
        })
        .await
        .expect("retire sibling");
    sibling_task.await.expect("sibling task");
    assert_eq!(
        sibling.terminal().wait().await.kind,
        exomonad_actor::ActorExitKind::Completed
    );
}
