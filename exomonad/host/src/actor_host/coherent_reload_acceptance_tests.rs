//! One history through provider issuance, ordinary workspace edits and coherent reload.
use super::hosted_test_context::HostedTestRuntime;
use super::test_campaign::{
    hosted_script_provider, hosted_test_settings, next_hosted_script_round,
    select_hosted_script_round, HostedScriptRound, HostedScriptSelection,
};
use exomonad_actor::HasSourceInspection;
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct UnexpectedJudgment(AtomicUsize);
impl exomonad_actor::JevBackend for UnexpectedJudgment {
    fn ask(
        &self,
        _packet: String,
    ) -> futures_util::future::BoxFuture<'_, Result<String, exomonad_actor::JevCallFailure>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(exomonad_actor::JevCallFailure::JevTransport(
                "this history requires no semantic judgment".into(),
            ))
        })
    }
}

/// Hold only the real source owner's blocking preparation boundary. Other
/// interpreters and actors retain their production scheduling paths.
#[derive(Default)]
struct ReloadGate {
    armed: std::sync::atomic::AtomicBool,
    staged: AtomicUsize,
    entered: tokio::sync::Notify,
    released: std::sync::Mutex<bool>,
    release: std::sync::Condvar,
}
impl ReloadGate {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
    fn wait_if_armed(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            let mut released = self.released.lock().unwrap();
            while !*released {
                released = self.release.wait(released).unwrap();
            }
        }
    }
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.release.notify_all();
    }
}
struct ReleaseReloadGate(Arc<ReloadGate>);
impl Drop for ReleaseReloadGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

struct GatedSourceLayers {
    owner: exomonad_actor::ActorSourceLayerResolver,
    gate: Arc<ReloadGate>,
    observe_gate: Option<Arc<ReloadGate>>,
    captured_gate: Option<Arc<ReloadGate>>,
}
impl exomonad_actor::SourceInspection for GatedSourceLayers {
    fn read_from(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
        module: &str,
    ) -> Result<(String, String), exomonad_actor::SourceInspectionError> {
        self.owner
            .clone()
            .inspection_services()
            .source_inspection()
            .read_from(source, module)
    }
    fn revision(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<tidepool_bridge_effects::SrRevision, exomonad_actor::SourceInspectionError> {
        self.owner
            .clone()
            .inspection_services()
            .source_inspection()
            .revision(source)
    }
    fn observe(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<tidepool_bridge_effects::SrStatus, exomonad_actor::SourceInspectionError> {
        if let Some(gate) = &self.observe_gate {
            gate.wait_if_armed();
        }
        self.owner
            .clone()
            .inspection_services()
            .source_inspection()
            .observe(source)
    }
}

impl exomonad_actor::ActorSourceLayers for GatedSourceLayers {
    fn inspection_services(self: std::sync::Arc<Self>) -> exomonad_actor::SourceInspectionServices {
        exomonad_actor::SourceInspectionServices::new(self)
    }
    fn freeze_toolset_layer(
        &self,
        actor: tidepool_repr::PrincipalId,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.owner.freeze_toolset_layer(actor)
    }
    fn toolset_layer_from(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.owner.toolset_layer_from(source)
    }
    fn fresh_toolset_layer_from(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.owner.fresh_toolset_layer_from(source)
    }
    fn validate_source_authority(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<(), String> {
        self.owner.validate_source_authority(source)
    }
    fn freeze_checkpoint_layer(
        &self,
        actor: tidepool_repr::PrincipalId,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.owner.freeze_checkpoint_layer(actor)
    }
    fn admit_checkpoint_layer(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
        actor: tidepool_repr::PrincipalId,
        branch: &str,
    ) -> Result<Vec<std::path::PathBuf>, String> {
        self.owner.admit_checkpoint_layer(source, actor, branch)
    }
    fn admit_retained_layer(
        &self,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<Vec<std::path::PathBuf>, String> {
        self.owner.admit_retained_layer(source)
    }
    fn bind_checkpoint_for(
        &self,
        actor: tidepool_repr::PrincipalId,
        branch: &str,
        source: &exomonad_actor::CheckpointSourceLayer,
    ) -> Result<(), String> {
        self.owner.bind_checkpoint_for(actor, branch, source)
    }
    fn retain_helpers(&self, actor: tidepool_repr::PrincipalId) -> Result<String, String> {
        self.owner.retain_helpers(actor)
    }
    fn layer_include_for(&self, branch: &str) -> Result<Vec<std::path::PathBuf>, String> {
        self.owner.layer_include_for(branch)
    }
    fn bind_for(&self, actor: tidepool_repr::PrincipalId, branch: &str) {
        self.owner.bind_for(actor, branch)
    }
    fn restore_source(
        &self,
        reference: &tidepool_runtime::session::GenerationArtifactReference,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, String> {
        self.owner.restore_source(reference)
    }
    fn restore_source_with_acquisition(
        &self,
        reference: &tidepool_runtime::session::GenerationArtifactReference,
        acquisition: &exomonad_actor::ToolsetAcquisition,
    ) -> Result<exomonad_actor::CheckpointSourceLayer, exomonad_actor::SourceInspectionError> {
        self.owner
            .restore_source_with_acquisition(reference, acquisition)
    }
    fn stage_reload(
        self: Arc<Self>,
        actor: tidepool_repr::PrincipalId,
        source: &exomonad_actor::CheckpointSourceLayer,
        checks: &[String],
    ) -> Result<Box<dyn exomonad_actor::StagedActorSourceReload>, exomonad_actor::SourceLayerReload>
    {
        self.gate.staged.fetch_add(1, Ordering::SeqCst);
        self.gate.wait_if_armed();
        let staged = self.owner.clone().stage_reload(actor, source, checks)?;
        if let Some(gate) = &self.captured_gate {
            gate.wait_if_armed();
        }
        Ok(staged)
    }
}

/// Compare the authored page through its exact receipt and retained Store owner.
fn assert_true_page(host: &HostedTestRuntime, result: &Value) {
    let actor = host.context.actor.identity();
    assert_eq!(
        super::test_campaign::retained_committed_display_text(
            &host.runtime.store(),
            &harness::store::actor_output::ActorOutputOrigin {
                run: host.runtime.run_identity().to_owned(),
                native_actor: actor.id.0,
                incarnation: actor.incarnation.0,
            },
            result,
        ),
        "True",
    );
}

fn assert_use_b_with_constituents(host: &HostedTestRuntime, result: &Value) {
    let actor = host.context.actor.identity();
    let pages = super::test_campaign::retained_committed_display_texts(
        &host.runtime.store(),
        &harness::store::actor_output::ActorOutputOrigin {
            run: host.runtime.run_identity().to_owned(),
            native_actor: actor.id.0,
            incarnation: actor.incarnation.0,
        },
        result,
    );
    let [constituents, verdict] = pages.as_slice() else {
        panic!("expected constituent page followed by the original verdict: {pages:?}");
    };
    eprintln!("COHERENT_USE_B_CONSTITUENTS {constituents}");
    eprintln!(
        "COHERENT_USE_B_EXPECTED_BODY_BLAKE3 {}",
        blake3::hash(include_bytes!("fixtures/coherent_reload_work_b.hs"))
    );
    assert_eq!(verdict, "True");
}

fn assert_reload_disposition(
    result: &Value,
    expected: tidepool_runtime::session::WorkbenchOperationDisposition,
) {
    let operations: Vec<_> = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| item["operations"].as_array().into_iter().flatten())
        .filter(|operation| operation["effect"] == "reloadSource")
        .collect();
    assert_eq!(
        operations.len(),
        1,
        "one authored reload must retain its own receipt: {result}"
    );
    assert_eq!(
        operations[0]["disposition"],
        serde_json::to_value(expected).unwrap(),
        "{result}"
    );
}

async fn selected_root_generation(
    host: &HostedTestRuntime,
) -> tidepool_runtime::session::ActiveNotebookGeneration {
    let actor = host.context.actor.identity();
    let placement = host
        .context
        .forest
        .root_recovery_placement(actor)
        .await
        .expect("live actor incarnation");
    tidepool_runtime::session::RunRecoveryStore::read_notebook_generation_at(
        host.context.recovery_store.path(),
        tidepool_runtime::session::RecoveryDomainId::Root,
        placement.owner(),
    )
    .expect("read exact active notebook generation")
    .expect("published actor generation has a durable selected head")
}

fn assert_reload_tool(result: &Value, outcome: &str) {
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{result}");
    assert_eq!(result["status"], "committed", "{result}");
    assert_eq!(items[0]["value"]["Right"]["tag"], outcome, "{result}");
}

fn configure_workshop(
    config: &mut super::test_campaign::FixtureProject,
    judgments: Arc<UnexpectedJudgment>,
    spec: Option<&str>,
) {
    configure_workshop_inventory(config, judgments, spec, 0);
}

fn configure_workshop_inventory(
    config: &mut super::test_campaign::FixtureProject,
    judgments: Arc<UnexpectedJudgment>,
    spec: Option<&str>,
    inventory_modules: usize,
) {
    config.jev = Some(judgments.clone());
    super::startup_persona_acceptance_tests::configure_persona(
        config,
        super::startup_persona_acceptance_tests::PersonaSpec::Companion,
        |workspace, project| {
            let authored = workspace.join(".exomonad");
            std::fs::create_dir_all(authored.join("Project")).unwrap();
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_a.hs"),
            )
            .unwrap();
            project.haskell.modules.push("Project.Work".into());
            let inputs = workspace.join("reload-inputs");
            std::fs::create_dir_all(&inputs).unwrap();
            if let Some(spec) = spec {
                std::fs::write(authored.join("AgentSpec.hs"), spec).unwrap();
            }
            if inventory_modules != 0 {
                let inventory = authored.join("Inventory");
                std::fs::create_dir_all(&inventory).unwrap();
                for ordinal in 0..inventory_modules {
                    let name = format!("M{ordinal:04}");
                    std::fs::write(
                        inventory.join(format!("{name}.hs")),
                        format!("module Inventory.{name} where\nvalue :: Int\nvalue = {ordinal}\n"),
                    )
                    .unwrap();
                }
            }
            for (name, body) in [
                ("spec-b.txt", include_str!("fixtures/sync_reload_spec_b.hs")),
                (
                    "also-check-broken.txt",
                    include_str!("fixtures/coherent_reload_also_check_broken.hs"),
                ),
                (
                    "work-a.txt",
                    include_str!("fixtures/coherent_reload_work_a.hs"),
                ),
                (
                    "work-b.txt",
                    include_str!("fixtures/coherent_reload_work_b.hs"),
                ),
                (
                    "work-c.txt",
                    include_str!("fixtures/coherent_reload_work_c.hs"),
                ),
                (
                    "work-invalid.txt",
                    include_str!("fixtures/coherent_reload_work_invalid.hs"),
                ),
                (
                    "prompt-b.txt",
                    include_str!("fixtures/coherent_reload_prompt_b.md"),
                ),
            ] {
                std::fs::write(inputs.join(name), body).unwrap();
            }
        },
    );
}

fn assert_workshop_sources(config: &super::ActorHostConfig) {
    let selected = config.workspace_inputs.as_ref().unwrap();
    assert!(selected
        .modules
        .iter()
        .any(|module| module == "Project.Work"));
    let work = selected
        .captured_source_roots()
        .iter()
        .map(|root| root.join("Project/Work.hs"))
        .find(|path| path.is_file())
        .expect("the selected immutable graph contains Work");
    assert_eq!(
        std::fs::read_to_string(work).unwrap(),
        include_str!("fixtures/coherent_reload_work_a.hs")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn coherent_reload_replaces_the_notebook_and_prompts_without_rewriting_issued_work() {
    let files = tempfile::tempdir().unwrap();
    let host_trace = super::test_campaign::retain_campaign_trace(files.path());
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let observe_gate = Arc::new(ReloadGate::default());
    let transform = {
        let observe_gate = observe_gate.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: Default::default(),
                observe_gate: Some(observe_gate.clone()),
                captured_gate: None,
            }) as exomonad_actor::ActorSourceLayerResolver
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(config, judgments.clone(), None);
        },
        transform,
    )
    .await
    .unwrap();
    assert_workshop_sources(&host.context.config);
    host.run_scenario(|host| {
        Box::pin(async move {
            let _release_observation_on_failure = ReleaseReloadGate(observe_gate.clone());
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            let retained = host
                .context
                .forest
                .initial_context_observation(host.context.actor.identity())
                .await
                .unwrap();
            assert_eq!(
                retained.state,
                exomonad_actor::InitialContextState::Published
            );
            let context = retained.result.as_ref().unwrap().rendered.clone();
            let installation = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let original_placement = host.context.forest.root_recovery_placement(host.context.actor.identity()).await.unwrap();
            let old_request = installation
                .policy
                .snapshot_for_request()
                .expect("issued generation A");
            host.input("Keep our workshop conversation through this edit.")
                .await
                .unwrap();
            let mut round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
            let session = round.request.session_id.clone();
            let instructions_a = round.request.instructions.clone();
            assert_eq!(
                old_request.request_instructions(),
                Some(instructions_a.as_str())
            );
            let operation = round.operation("bind-a");
            round.sync_call_named(
                "bind-a",
                "haskell",
                concat!("import qualified Tidepool.Effects.Authored as Files\n", include_str!("fixtures/coherent_reload_bind_a.hs")),
            );
            round = host
                .while_operation_succeeds(
                    &operation,
                    next_hosted_script_round(&mut requests, &mut pending, &root),
                )
                .await
                .unwrap();
            let bound_a = round.settled_output("bind-a");
            assert_true_page(host, &bound_a);
            let bind_execution =
                &super::test_campaign::explicit_display_operation(&bound_a)["id"]["execution"];
            assert!(bind_execution.is_string(), "the checked display carries its execution");
            assert!(
                std::fs::read_to_string(&host_trace)
                    .expect("retained host trace")
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .any(|row| row["fields"]["message"] == "call timing"
                        && row["fields"]["execution"] == *bind_execution
                        && row["fields"]["outcome"] == "Committed"),
                "the real post-startup cell terminal must survive stdout truncation"
            );
            let baseline = super::test_campaign::dispatch_status(old_request.as_ref(), "revisions").await;
            assert_eq!(baseline["status"], "committed");
            let observed_a = installation.runtime_observation.snapshot().source_drift.layer.current().expect("explicit baseline capture").sample.clone();
            observe_gate.arm();
            let refresh_policy = old_request.clone();
            let refresh = tokio::spawn(async move { super::test_campaign::dispatch_status(refresh_policy.as_ref(), "revisions").await });
            host.context.while_root_live("source observation captured generation A", observe_gate.entered.notified()).await.unwrap();
            let operation = round.operation("publish-b");
            round.sync_call_named(
                "publish-b",
                "haskell",
                include_str!("fixtures/coherent_reload_publish_b.hs"),
            );
            round = host
                .while_operation_succeeds(
                    &operation,
                    next_hosted_script_round(&mut requests, &mut pending, &root),
                )
                .await
                .unwrap();
            assert_true_page(host, &round.settled_output("publish-b"));
            assert_reload_disposition(
                &round.settled_output("publish-b"),
                tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
            );
            let durable_b = selected_root_generation(host).await;
            observe_gate.release();
            let refresh_result = host.context.while_root_live("superseded source observation rejoins", refresh).await.unwrap().unwrap();
            assert_eq!(refresh_result["status"], "committed", "inspection reports unavailability as data");
            assert!(matches!(installation.runtime_observation.snapshot().source_drift.layer,
                exomonad_actor::SourceObservation::Unavailable { last_known: Some(previous), .. } if previous.sample == observed_a),
                "capture A cannot publish current after generation B");
            let current_observation = super::test_campaign::dispatch_status(old_request.as_ref(), "revisions").await;
            assert_eq!(current_observation["status"], "committed");
            let observed_b = installation.runtime_observation.snapshot().source_drift.layer.current().unwrap().sample.clone();
            assert_eq!(observed_b.issued_notebook_generation, old_request.request_generation().map(|id| id.get()));
            assert_ne!(observed_b.issued_notebook_generation, observed_b.active_notebook_generation);
            assert_eq!(observed_b.issued_identity.as_ref(), Some(&observed_a.active_identity));
            assert_ne!(observed_b.issued_identity.as_ref(), Some(&observed_b.active_identity));
            assert_eq!(observed_b.active_identity, observed_b.disk_identity);
            assert_eq!(
                old_request.request_instructions(),
                Some(instructions_a.as_str()),
                "issued A prompt bytes remain immutable after B"
            );
            let instructions_b = serde_json::to_value(&round.request).unwrap()["instructions"]
                .as_str()
                .unwrap()
                .to_owned();
            assert_ne!(instructions_b, instructions_a);
            assert!(instructions_b.contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
            let refusal = super::test_campaign::dispatch_haskell_script_response(
                old_request.as_ref(), include_str!("fixtures/coherent_reload_late_a.hs"),
            ).await.expect_err("a fresh invocation through the retired snapshot is refused");
            super::test_campaign::assert_retired_source_refusal(refusal, &original_placement, durable_b.generation());
            assert_eq!(selected_root_generation(host).await, durable_b);
            let current = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let missing =
                super::tests::dispatch_haskell_script(current.policy.as_ref(), "display aOnly")
                    .await;
            assert_eq!(
                missing["status"], "rejected",
                "fresh B must not inherit A names: {missing}"
            );
            for (id, source) in [
                ("use-b", include_str!("fixtures/coherent_reload_use_b.hs")),
                ("noop", include_str!("fixtures/coherent_reload_noop.hs")),
                ("reject", include_str!("fixtures/coherent_reload_reject.hs")),
                (
                    "after-rejection",
                    include_str!("fixtures/coherent_reload_after_rejection.hs"),
                ),
            ] {
                assert_eq!(round.request.session_id, session);
                assert_eq!(round.request.instructions, instructions_b);
                super::startup_context_acceptance_tests::assert_request_user_texts(
                    host,
                    host.context.actor.identity(),
                    &round.request,
                    &[
                        context.as_str(),
                        "Keep our workshop conversation through this edit.",
                    ],
                )
                .await;
                let operation = round.operation(id);
                round.sync_call_named(id, "haskell", source);
                round = host
                    .while_operation_succeeds(
                        &operation,
                        next_hosted_script_round(&mut requests, &mut pending, &root),
                    )
                    .await
                    .unwrap();
                if id == "use-b" {
                    assert_use_b_with_constituents(host, &round.settled_output(id));
                } else {
                    assert_true_page(host, &round.settled_output(id));
                }
                match id {
                    "noop" => assert_reload_disposition(
                        &round.settled_output(id),
                        tidepool_runtime::session::WorkbenchOperationDisposition::Read,
                    ),
                    "reject" => assert_reload_disposition(
                        &round.settled_output(id),
                        tidepool_runtime::session::WorkbenchOperationDisposition::Rejected,
                    ),
                    _ => {}
                }
                if matches!(id, "noop" | "reject") {
                    let authored = super::tests::dispatch_structured_tool(
                        current.policy.as_ref(),
                        "reload",
                        serde_json::json!({"also_check": []}),
                    )
                    .await;
                    assert_reload_tool(
                        &authored,
                        if id == "noop" {
                            "ReloadUnchanged"
                        } else {
                            "ReloadRejected"
                        },
                    );
                }
            }
            assert_eq!(round.request.instructions, instructions_b);
            assert_eq!(
                host.context
                    .forest
                    .initial_context_observation(host.context.actor.identity())
                    .await
                    .unwrap(),
                retained
            );
            assert_eq!(
                judgments.0.load(Ordering::SeqCst),
                0,
                "startup and reload must not invoke Jev"
            );
            drop(old_request);
            round.finish();
        })
    })
    .await;
}

fn authored_tool_names(request: &harness::transport::ResponsesRequest) -> Vec<String> {
    request
        .tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| !matches!(*name, "status" | "yield"))
        .map(str::to_owned)
        .collect()
}

async fn authored_cell(
    host: &HostedTestRuntime,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: &mut VecDeque<HostedScriptRound>,
    root: &harness::model::AgentPath,
    round: HostedScriptRound,
    id: &str,
    source: &str,
) -> HostedScriptRound {
    let operation = round.operation(id);
    round.sync_call_named(id, "haskell", source);
    let next = host
        .while_operation_succeeds(
            &operation,
            next_hosted_script_round(requests, pending, root),
        )
        .await
        .unwrap();
    if matches!(id, "use-b" | "execute-frozen-b" | "use-b-after-reload") {
        assert_use_b_with_constituents(host, &next.settled_output(id));
    } else {
        assert_true_page(host, &next.settled_output(id));
    }
    next
}

async fn authored_reload(
    host: &HostedTestRuntime,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<HostedScriptRound>,
    pending: &mut VecDeque<HostedScriptRound>,
    root: &harness::model::AgentPath,
    round: HostedScriptRound,
    id: &str,
    name: &str,
    arguments: Value,
) -> HostedScriptRound {
    let operation = round.operation(id);
    round.function(id, name, arguments);
    host.while_operation_succeeds(
        &operation,
        next_hosted_script_round(requests, pending, root),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_rejects_authored_error_in_additional_checked_module() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        configure_workshop(
            config,
            judgments.clone(),
            Some(include_str!("fixtures/sync_reload_spec_a.hs")),
        );
    })
    .await
    .unwrap();
    host.run_scenario(|host| {
        Box::pin(async move {
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.input("Check an additional draft module without losing this notebook.")
                .await
                .unwrap();
            let round = host
                .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
                .await
                .unwrap();
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "bind-sentinel",
                include_str!("fixtures/coherent_reload_sentinel.hs"),
            )
            .await;
            let generation = selected_root_generation(host).await;
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "write-additional-module",
                include_str!("fixtures/coherent_reload_also_check_draft.hs"),
            )
            .await;
            let operation = round.operation("reject-additional-module");
            let context = super::embedded_harness::embedded_invocation_context(
                &round.host_identity(),
                &operation,
            )
            .unwrap();
            let installation = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let round = authored_reload(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "reject-additional-module",
                "apply_draft",
                serde_json::json!({"also_check":["Project.BrokenProbe"]}),
            )
            .await;
            let model = round.settled_output("reject-additional-module");
            assert_reload_disposition(
                &model,
                tidepool_runtime::session::WorkbenchOperationDisposition::Rejected,
            );
            let retained = installation.policy.retained_operation(context).unwrap();
            let reply = retained.reply().unwrap().unwrap();
            let value = reply.items[0].value.as_ref().unwrap();
            assert_eq!(value["Right"]["tag"], "ReloadRejected", "{value}");
            let contents = value["Right"]["contents"].as_array().unwrap();
            let modules = |revision: &Value| {
                revision["revisionModules"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|module| module["sourceModuleName"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            assert!(!modules(&contents[0]).contains(&"Project.BrokenProbe".to_owned()));
            assert!(modules(&contents[1]).contains(&"Project.BrokenProbe".to_owned()));
            assert_ne!(
                contents[0]["revisionIdentity"],
                contents[1]["revisionIdentity"]
            );
            assert!(
                contents[2].as_str().unwrap().contains("Num Text"),
                "{value}"
            );
            assert_eq!(selected_root_generation(host).await, generation);
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "after-rejected-additional-module",
                include_str!("fixtures/coherent_reload_also_check_after_rejection.hs"),
            )
            .await;
            assert_eq!(selected_root_generation(host).await, generation);
            round.finish();
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn named_reload_skips_only_its_superseded_hook_before_provider_delivery() {
    use tidepool_runtime::session::workbench::{
        WorkbenchAfterToolAnnotation as Annotation, WorkbenchAfterToolSkipReason,
    };
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let spec = include_str!("fixtures/reload_after_tool_spec.hs");
    let host = HostedTestRuntime::start_configured(&settings, &provider, |config| {
        configure_workshop(
            config,
            judgments.clone(),
            Some(&spec.replace("HOOK_GENERATION", "A")),
        );
        std::fs::write(
            config
                .workspace
                .join(".exomonad/state/reload-hook-entries.txt"),
            "",
        )
        .unwrap();
    })
    .await
    .unwrap();
    host.run_scenario(|host| Box::pin(async move {
        let root = harness::model::AgentPath("/root".into());
        let mut pending = VecDeque::new();
        host.input("Retain each named result across hook settlement and source reload.").await.unwrap();
        let mut round = host.while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root)).await.unwrap();
        let mut previous_hook = None;
        let mut generation_a = None;
        for (id, name, entries) in [
            ("probe-a", "probe", "A:probe\n"),
            ("publish-b", "apply_draft", "A:probe\n"),
            ("unchanged-b", "apply_draft", "A:probe\nB:apply_draft\n"),
            ("probe-b", "probe", "A:probe\nB:apply_draft\nB:probe\n"),
            ("failure-b", "fail_probe", "A:probe\nB:apply_draft\nB:probe\nB:fail_probe\n"),
        ] {
            if id == "publish-b" {
                std::fs::write(host.context.config.workspace.join(".exomonad/AgentSpec.hs"),
                    spec.replace("HOOK_GENERATION", "B")).unwrap();
                generation_a = Some(selected_root_generation(host).await);
            }
            let operation = round.operation(id);
            let context = super::embedded_harness::embedded_invocation_context(
                &round.host_identity(), &operation).unwrap();
            let installation = host.context.observer.installation(host.context.actor.identity()).await;
            round = authored_reload(host, &mut requests, &mut pending, &root, round,
                id, name, serde_json::json!({})).await;
            // Reload cannot assign an already issued decision to its replacement.
            let decisions = host.runtime.store().decisions(Some(&operation.request)).unwrap();
            let outcomes = decisions.iter()
                .filter(|row| row.decision.hook == "after-turn")
                .map(|row| &row.decision.decision)
                .collect::<Vec<_>>();
            let expected = if id == "publish-b" { "superseded" } else { "succeeded" };
            assert_eq!(outcomes, [&serde_json::json!(expected)], "{id}");
            let generation = std::fs::read_to_string(
                host.context.config.workspace.join(".exomonad/state/last-turn.txt")).unwrap();
            assert_eq!(generation, if matches!(id, "probe-a" | "publish-b") { "A" } else { "B" }, "{id}");
            let retained = installation.policy.retained_operation(context).unwrap();
            let reply = retained.reply().unwrap().unwrap();
            assert_eq!(reply.items.len(), 1);
            let item = &reply.items[0];
            let hook = item.after_tool.as_ref().expect("one retained hook disposition");
            if let Some(previous) = &previous_hook {
                let previous: &tidepool_runtime::session::workbench::WorkbenchAfterTool = previous;
                assert_eq!(hook.ordinal, previous.ordinal + 1, "one settlement per tool result");
                if id == "publish-b" {
                    assert_eq!(hook.revision, previous.revision, "skip retains A's selected hook");
                    assert_eq!(hook.provenance, previous.provenance);
                }
            }
            let presented = round.settled_output(id);
            assert_eq!(presented["status"], "committed");
            assert!(presented["items"][0].get("afterTool").is_none(), "projection consumes metadata once");
            match id {
                "publish-b" => {
                    assert_eq!(hook.annotation, Annotation::Skipped { reason: WorkbenchAfterToolSkipReason::GenerationSuperseded });
                    let encoded = serde_json::to_value(&hook.annotation).unwrap();
                    assert_eq!(encoded, serde_json::json!({"kind":"skipped", "reason":"generationSuperseded"}));
                    assert_eq!(serde_json::from_value::<Annotation>(encoded).unwrap(), hook.annotation);
                    let value = item.value.as_ref().unwrap();
                    assert_eq!(value["Right"]["tag"], "ReloadRetirement");
                    assert_eq!(value["Right"]["contents"]["reloadRetirementState"]["tag"], "ReloadBPublished");
                    assert_eq!(value["Right"]["contents"]["reloadOperationalSettlement"]["tag"], "ReloadOperationalSettled");
                    assert_ne!(Some(selected_root_generation(host).await), generation_a);
                    assert_eq!(presented["items"][0]["output"], item.output);
                }
                "failure-b" => {
                    assert!(matches!(&hook.annotation, Annotation::Failed { reason } if reason.contains("actual hook failure")), "{:?}", hook.annotation);
                    assert_eq!(item.value.as_ref().unwrap(), "kept");
                    assert_eq!(presented["items"][0]["output"], "kept");
                }
                _ => {
                    let expected = if id == "probe-a" { "A hook" } else { "B hook" };
                    assert_eq!(hook.annotation, Annotation::Annotated { text: expected.into() });
                    assert!(presented["items"][0]["output"].as_str().unwrap().contains(expected));
                    if id == "unchanged-b" {
                        assert_eq!(item.value.as_ref().unwrap()["Right"]["tag"], "ReloadUnchanged");
                    }
                }
            }
            assert_eq!(std::fs::read_to_string(host.context.config.workspace.join(".exomonad/state/reload-hook-entries.txt")).unwrap(), entries,
                "the next provider request observes hook settlement; skipped hook executes neither A nor B");
            let finalization = host.while_host_running(tokio::time::timeout(
                super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                async {
                    loop {
                        let observed = retained.finalization();
                        if matches!(observed, exomonad_actor::HostedOperationFinalization::Settled(_)) {
                            break observed;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                },
            )).await.unwrap().expect("the exact original provider finalization settles");
            assert_eq!(finalization, exomonad_actor::HostedOperationFinalization::Settled(Ok(
                exomonad_actor::ProviderFinalizationKind::Completed)));
            previous_hook = Some(hook.clone());
        }
        round.finish();
    })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn standard_reload_retains_complete_large_source_receipts_after_publication() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let stages = Arc::new(ReloadGate::default());
    let transform = {
        let stages = stages.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: stages.clone(),
                observe_gate: None,
                captured_gate: None,
            }) as exomonad_actor::ActorSourceLayerResolver
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            // Source inventory is issued by the production capture owner. These
            // unchanged modules enlarge the receipt without adding compilation work.
            configure_workshop_inventory(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
                450,
            );
        },
        transform,
    )
    .await
    .unwrap();
    host.run_scenario(|host| Box::pin(async move {
        let root = harness::model::AgentPath("/root".into());
        let mut pending = VecDeque::new();
        host.input("Publish this source edit once and retain its complete receipt.").await.unwrap();
        let round = host.while_host_running(
            next_hosted_script_round(&mut requests, &mut pending, &root),
        ).await.unwrap();
        let round = {
            // Helper seeds begin as unpublished drafts. Publish them before
            // installing bindings whose survival an unchanged reload checks.
            let operation = round.operation("publish-initial-helpers");
            let context = super::embedded_harness::embedded_invocation_context(
                &round.host_identity(), &operation,
            ).unwrap();
            let installation = host.context.observer
                .installation(host.context.actor.identity()).await;
            let round = authored_reload(
                host, &mut requests, &mut pending, &root, round,
                "publish-initial-helpers", "apply_draft",
                serde_json::json!({
                    "accept_cache_invalidation":false,
                    "also_check":["Project.Work"], "force":false,
                }),
            ).await;
            let retained = installation.policy.retained_operation(context).unwrap();
            assert_eq!(retained.finalization(),
                exomonad_actor::HostedOperationFinalization::Settled(Ok(
                    exomonad_actor::ProviderFinalizationKind::Completed)));
            let reply = retained.reply().unwrap().unwrap();
            let value = reply.items[0].value.as_ref().unwrap();
            assert_eq!(value["Right"]["tag"], "ReloadRetirement");
            let receipt = &value["Right"]["contents"];
            assert_eq!(receipt["reloadRetirementState"]["tag"], "ReloadBPublished");
            assert_eq!(receipt["reloadOperationalSettlement"]["tag"], "ReloadOperationalSettled");
            assert!(receipt["reloadBlockers"].as_array().unwrap().is_empty());
            let modules = |revision: &Value| {
                revision["revisionModules"].as_array().unwrap().iter().map(|module| {
                    (module["sourceModuleName"].as_str().unwrap().to_owned(),
                     module["sourceModuleDigest"].as_str().unwrap().to_owned())
                }).collect::<std::collections::BTreeMap<_, _>>()
            };
            let previous = modules(&receipt["reloadPrevious"]);
            let candidate = modules(&receipt["reloadCandidate"]);
            let added = candidate.keys().filter(|name| !previous.contains_key(*name))
                .map(String::as_str).collect::<Vec<_>>();
            assert_eq!(added, ["SessionHelpers", "SessionHelpers.TestEvidence"]);
            let changed = previous.iter().filter(|(name, digest)| candidate.get(*name) != Some(*digest))
                .map(|(name, _)| name.as_str()).collect::<Vec<_>>();
            assert_eq!(changed, ["Exomonad.Source.Revision"]);
            assert_eq!(previous.get("Project.Work"), candidate.get("Project.Work"));
            assert_eq!(previous.get("AgentSpec"), candidate.get("AgentSpec"));
            round
        };
        let round = authored_cell(
            host,
            &mut requests,
            &mut pending,
            &root,
            round,
            "bind-before-unchanged",
            include_str!("fixtures/coherent_reload_bind_a.hs"),
        )
        .await;
        let generation_before_unchanged = selected_root_generation(host).await;
        let unchanged_operation = round.operation("unchanged-reload");
        let unchanged_context = super::embedded_harness::embedded_invocation_context(
            &round.host_identity(),
            &unchanged_operation,
        )
        .unwrap();
        let unchanged_installation = host
            .context
            .observer
            .installation(host.context.actor.identity())
            .await;
        let unchanged_instructions = round.request.instructions.clone();
        let round = authored_reload(
            host,
            &mut requests,
            &mut pending,
            &root,
            round,
            "unchanged-reload",
            "apply_draft",
            serde_json::json!({
                "accept_cache_invalidation":false, "also_check":["Project.Work"], "force":false,
            }),
        )
        .await;
        let unchanged = round.settled_output("unchanged-reload");
        assert_eq!(unchanged["status"], "committed", "{unchanged}");
        assert_reload_disposition(
            &unchanged,
            tidepool_runtime::session::WorkbenchOperationDisposition::Read,
        );
        assert!(unchanged["items"][0]["output"]
            .as_str()
            .unwrap()
            .contains("Configuration unchanged; notebook bindings preserved."));
        assert_eq!(
            selected_root_generation(host).await,
            generation_before_unchanged
        );
        assert_eq!(round.request.instructions, unchanged_instructions);
        let retained_unchanged = unchanged_installation
            .policy
            .retained_operation(unchanged_context)
            .unwrap();
        assert_eq!(
            retained_unchanged.finalization(),
            exomonad_actor::HostedOperationFinalization::Settled(Ok(
                exomonad_actor::ProviderFinalizationKind::Completed
            ))
        );
        let unchanged_reply = retained_unchanged.reply().unwrap().unwrap();
        assert_eq!(
            unchanged_reply.items[0].value.as_ref().unwrap()["Right"]["tag"],
            "ReloadUnchanged"
        );
        let round = authored_cell(
            host,
            &mut requests,
            &mut pending,
            &root,
            round,
            "names-survive-unchanged",
            "display (aOnly == 7 && aClosure 1 == 2)",
        )
        .await;
        assert_eq!(
            stages.staged.load(Ordering::SeqCst),
            2,
            "initial helper publication and unchanged reload each prepare once"
        );
        let operation = round.operation("large-reload");
        let context = super::embedded_harness::embedded_invocation_context(
            &round.host_identity(), &operation,
        ).unwrap();
        let tools_a = authored_tool_names(&round.request);
        let instructions_a = round.request.instructions.clone();
        let generation_a = selected_root_generation(host).await;
        let installation_a = host.context.observer.installation(host.context.actor.identity()).await;
        let authored = host.context.config.workspace.join(".exomonad");
        std::fs::write(authored.join("Project/Work.hs"),
            include_str!("fixtures/coherent_reload_work_b.hs")).unwrap();
        std::fs::write(authored.join("prompts/agent.md"),
            include_str!("fixtures/coherent_reload_prompt_b.md")).unwrap();
        round.function("large-reload", "apply_draft", serde_json::json!({
            "accept_cache_invalidation":false, "also_check":["Project.Work"], "force":false,
        }));
        let round = host.while_operation_succeeds(&operation,
            next_hosted_script_round(&mut requests, &mut pending, &root)).await.unwrap();
        let model = round.settled_output("large-reload");
        assert_eq!(model["status"], "committed");
        assert_eq!(model["publication"]["status"], "notPublished");
        assert_eq!(model["publication"]["reason"], "generationReset");
        assert_reload_disposition(&model,
            tidepool_runtime::session::WorkbenchOperationDisposition::Committed);
        let shown = model["items"][0]["output"].as_str().unwrap();
        assert!(shown.starts_with("Published source "), "{shown}");
        assert!(shown.len() < 1024);
        assert!(model["items"][0].get("value").is_none());
        let original = context.model_operation().expect("original model operation");
        let exomonad_tool::ConversationOrigin::Embedded { run, actor, incarnation } =
            &original.origin else { panic!("hosted reload has an embedded origin") };
        assert_eq!(model["resultRef"], serde_json::json!({
            "resultRun":run, "resultActor":actor, "resultIncarnation":incarnation,
            "resultRequest":original.request_id, "resultCall":original.call_id,
        }));
        assert!(serde_json::to_vec(&model).unwrap().len() < 28 * 1024,
            "the provider sees the compact presentation and exact result reference, not the full inventories");
        let retained = installation_a.policy.retained_operation(context.clone()).unwrap();
        assert_eq!(retained.finalization(), exomonad_actor::HostedOperationFinalization::Settled(
            Ok(exomonad_actor::ProviderFinalizationKind::Completed)));
        let native = retained.terminal();
        let exomonad_actor::HostedOperationTerminal::Settled(
            exomonad_actor::WorkbenchCancellationOutcome::PublicationSettled {
                reply: Ok(receipt), ..
            },
        ) = native else { panic!("the issued native reload must retain its successful terminal receipt") };
        let value = receipt.items[0].value.as_ref().expect("full native semantic value");
        let bytes = serde_json::to_vec(value).unwrap().len();
        assert!(bytes > 100_000, "receipt must exceed the former display observation budget: {bytes}");
        let contents = &value["Right"]["contents"];
        assert_eq!(value["Right"]["tag"], "ReloadRetirement");
        assert_eq!(contents["reloadRetirementState"]["tag"], "ReloadBPublished");
        assert_eq!(contents["reloadOperationalSettlement"]["tag"], "ReloadOperationalSettled");
        assert!(contents["reloadBlockers"].as_array().unwrap().is_empty());
        assert!(contents["reloadResourceOutcomes"].as_array().unwrap().is_empty());
        for revision in ["reloadPrevious", "reloadCandidate"] {
            let modules = contents[revision]["revisionModules"].as_array().unwrap();
            assert!(modules.len() >= 450);
            assert!(modules.iter().any(|module| module["sourceModuleName"] == "Inventory.M0449"));
        }
        assert_ne!(contents["reloadPrevious"]["revisionIdentity"], contents["reloadCandidate"]["revisionIdentity"]);
        assert!(contents["reloadRetirementState"]["contents"][0].as_array().unwrap().contains(&serde_json::json!("Project.Work")));
        let generation_b = selected_root_generation(host).await;
        assert_ne!(generation_b, generation_a);
        let retained_reply = serde_json::to_value(retained.reply().unwrap().unwrap()).unwrap();
        let retry = host.while_host_running(installation_a.policy.dispatch_boxed(
            exomonad_tool::ToolInvocation {
                context: Some(context.clone()), name: "apply_draft".into(),
                arguments: exomonad_tool::ToolArguments::Structured(serde_json::json!({
                    "accept_cache_invalidation":false, "also_check":["Project.Work"], "force":false,
                })),
            },
        )).await.unwrap().unwrap().into_json().unwrap();
        assert_eq!(retry, retained_reply, "the exact invocation reuses its original terminal");
        assert_eq!(selected_root_generation(host).await, generation_b);
        assert_eq!(stages.staged.load(Ordering::SeqCst), 3,
            "exact terminal replay cannot prepare another reload");
        assert_eq!(authored_tool_names(&round.request), tools_a);
        assert_ne!(round.request.instructions, instructions_a);
        assert!(round.request.instructions.contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
        assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
        let round = authored_cell(host, &mut requests, &mut pending, &root, round,
            "use-b-after-reload", include_str!("fixtures/coherent_reload_use_b.hs")).await;
        assert_use_b_with_constituents(host, &round.settled_output("use-b-after-reload"));
        assert_eq!(selected_root_generation(host).await, generation_b);
        assert_eq!(serde_json::to_value(retained.reply().unwrap().unwrap()).unwrap(), retained_reply);
        round.finish();
    })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_rejects_staged_binding_without_trailing_units() {
    reload_supersession_history(
        include_str!("fixtures/reload_supersession_binding.hs"),
        Some((
            "stagedReloadValue",
            "stagedReloadValue",
            "stagedReloadValue",
        )),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_rejects_staged_declaration_without_trailing_units() {
    reload_supersession_history(
        include_str!("fixtures/reload_supersession_declaration.hs"),
        Some((
            "StagedReloadDeclaration",
            "undefined :: StagedReloadDeclaration",
            "declarations: true",
        )),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_rejects_bound_result_without_trailing_units() {
    reload_supersession_history(
        include_str!("fixtures/reload_supersession_bound_result.hs"),
        Some((
            "stagedReloadReceipt",
            "stagedReloadReceipt",
            "stagedReloadReceipt",
        )),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bindingless_reload_rejects_trailing_effects_without_replaying_reload() {
    reload_supersession_history(include_str!("fixtures/reload_supersession_empty.hs"), None).await;
}

async fn reload_supersession_history(
    script: &'static str,
    absent: Option<(&'static str, &'static str, &'static str)>,
) {
    use exomonad_tool::{ConversationOrigin, OriginalOperation, ToolArguments, ToolInvocation};
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let stages = Arc::new(ReloadGate::default());
    let transform = {
        let stages = stages.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: stages.clone(),
                observe_gate: None,
                captured_gate: None,
            }) as exomonad_actor::ActorSourceLayerResolver
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
            )
        },
        transform,
    )
    .await
    .unwrap();
    assert_workshop_sources(&host.context.config);
    host.run_scenario(|host| {
        Box::pin(async move {
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.input("Observe one source replacement and preserve its exact terminal.")
                .await
                .unwrap();
            let round = host
                .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
                .await
                .unwrap();
            let installation = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let policy = installation.policy.clone();
            let generation_a = selected_root_generation(host).await;
            let authored = host.context.config.workspace.join(".exomonad");
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_b.hs"),
            )
            .unwrap();
            std::fs::write(
                authored.join("prompts/agent.md"),
                include_str!("fixtures/coherent_reload_prompt_b.md"),
            )
            .unwrap();
            let (invocation, completion) =
                super::test_campaign::original_tool_call(OriginalOperation {
                    origin: ConversationOrigin::External {
                        thread_id: "reload-supersession".into(),
                    },
                    request_id: "one-source-replacement".into(),
                    call_id: "reload-once".into(),
                });
            let response = host
                .while_host_running(policy.dispatch_boxed(ToolInvocation {
                    context: Some(invocation.clone()),
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw(script.into()),
                }))
                .await
                .unwrap()
                .expect("supersession returns its retained rejected response");
            let response = response.into_json().unwrap();
            assert_eq!(response["status"], "rejected", "{response}");
            assert_eq!(response["publication"]["status"], "rejected", "{response}");
            assert_reload_disposition(
                &response,
                tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
            );
            let items = response["items"].as_array().unwrap();
            if let Some((_, _, discarded_detail)) = absent {
                assert_eq!(
                    response["nextIndex"].as_u64().unwrap(),
                    response["total"].as_u64().unwrap(),
                    "{response}"
                );
                assert!(
                    items.iter().all(|item| item["status"] != "notRun"),
                    "{response}"
                );
                let detail = response["publication"]["detail"].as_str().unwrap();
                assert!(
                    detail.contains("DiscardedPrivateWrites") && detail.contains(discarded_detail),
                    "the no-tail rejection must retain actual staged writes: {response}"
                );
            } else {
                assert!(
                    response["nextIndex"].as_u64().unwrap() < response["total"].as_u64().unwrap()
                );
                assert_eq!(items.last().unwrap()["status"], "notRun", "{response}");
                assert!(items.last().unwrap()["operations"]
                    .as_array()
                    .is_none_or(Vec::is_empty));
            }
            assert!(!host
                .context
                .config
                .workspace
                .join("reload-tail-ran.txt")
                .exists());
            let retained = policy.retained_operation(invocation.clone()).unwrap();
            assert_eq!(
                serde_json::to_value(retained.reply().unwrap().unwrap()).unwrap(),
                response
            );
            policy.complete_boxed(completion.clone()).await.unwrap();
            assert!(
                matches!(
                    retained.finalization(),
                    exomonad_actor::HostedOperationFinalization::Settled(Ok(_))
                ),
                "negative publication still needs confirmed finalization"
            );
            let generation_b = selected_root_generation(host).await;
            assert_ne!(generation_b, generation_a);
            let replay = host
                .while_host_running(policy.dispatch_boxed(ToolInvocation {
                    context: Some(invocation),
                    name: exomonad_actor::HASKELL_TOOL.into(),
                    arguments: ToolArguments::Raw(script.into()),
                }))
                .await
                .unwrap()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(
                replay, response,
                "the original action body reuses the exact terminal"
            );
            policy.complete_boxed(completion).await.unwrap();
            assert_eq!(selected_root_generation(host).await, generation_b);
            assert_eq!(stages.staged.load(Ordering::SeqCst), 1);
            assert!(!host
                .context
                .config
                .workspace
                .join("reload-tail-ran.txt")
                .exists());
            let fresh = policy.snapshot_for_request().unwrap();
            let used = super::tests::dispatch_haskell_script(
                fresh.as_ref(),
                include_str!("fixtures/coherent_reload_use_b.hs"),
            )
            .await;
            assert_use_b_with_constituents(host, &used);
            if let Some((name, probe, _)) = absent {
                let missing = super::tests::dispatch_haskell_script(fresh.as_ref(), probe).await;
                assert_eq!(missing["status"], "rejected", "{missing}");
                let diagnostic = missing.to_string();
                assert!(
                    diagnostic.contains(name) && diagnostic.to_lowercase().contains("not in scope"),
                    "B must reject the absent authored name, not inaccessible source: {missing}"
                );
            }
            // Runtime settlement controls observe A's retained public snapshot and
            // actual private-scope retirement; this host observes B through fresh calls.
            assert_eq!(selected_root_generation(host).await, generation_b);
            assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
            round.finish();
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn staged_reload_publishes_frozen_b_and_executes_it_after_disk_moves_to_c() {
    frozen_source_reload_history(FrozenReloadControl::Publish).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_staged_reload_preserves_a_for_a_later_default_reload() {
    frozen_source_reload_history(FrozenReloadControl::CancelBeforePublication).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn staged_reload_retains_confirmed_b_when_the_caller_reply_is_lost() {
    use exomonad_tool::{ConversationOrigin, OriginalOperation, ToolArguments, ToolInvocation};

    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let captured = Arc::new(ReloadGate::default());
    let stages = Arc::new(ReloadGate::default());
    let transform = {
        let captured = captured.clone();
        let stages = stages.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: stages.clone(),
                observe_gate: None,
                captured_gate: Some(captured.clone()),
            }) as exomonad_actor::ActorSourceLayerResolver
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
            );
        },
        transform,
    )
    .await
    .unwrap();
    assert_workshop_sources(&host.context.config);
    host.run_scenario(|host| {
        Box::pin(async move {
            let _release = ReleaseReloadGate(captured.clone());
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.input("Keep the published workshop when its caller disappears.")
                .await
                .unwrap();
            let round = host
                .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
                .await
                .unwrap();
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "bind-a",
                include_str!("fixtures/coherent_reload_bind_a.hs"),
            )
            .await;
            let installation = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let policy = installation.policy.clone();
            let issued_a = policy.snapshot_for_request().unwrap();
            let durable_a = selected_root_generation(host).await;
            let authored = host.context.config.workspace.join(".exomonad");
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_b.hs"),
            )
            .unwrap();
            std::fs::write(
                authored.join("prompts/agent.md"),
                include_str!("fixtures/coherent_reload_prompt_b.md"),
            )
            .unwrap();
            let (invocation, completion) =
                super::test_campaign::original_tool_call(OriginalOperation {
                    origin: ConversationOrigin::External {
                        thread_id: "reload-caller-loss".into(),
                    },
                    request_id: "staged-b".into(),
                    call_id: "publish-b".into(),
                });
            captured.arm();
            let mut caller = policy.dispatch_boxed(ToolInvocation {
                context: Some(invocation.clone()),
                name: "apply_draft".into(),
                arguments: ToolArguments::Structured(serde_json::json!({})),
            });
            host.while_host_running(async {
                tokio::select! {
                    result = &mut caller => match result {
                        Ok(_) => panic!("reload caller returned before its actual source capture"),
                        Err(error) => panic!("reload caller refused before capture: {error}"),
                    },
                    _ = captured.entered.notified() => {},
                }
            })
            .await
            .unwrap();
            let retained = policy.retained_operation(invocation).unwrap();
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_c.hs"),
            )
            .unwrap();
            std::fs::write(authored.join("prompts/agent.md"), "Unpublished draft C.\n").unwrap();
            captured.release();
            // The actor owns admitted execution. Leave the real caller suspended
            // on its reply channel while the independent retained owner settles.
            let terminal = host
                .while_host_running(tokio::time::timeout(
                    super::test_campaign::COLD_DEBUG_CELL_SETTLEMENT_BUDGET,
                    async {
                        loop {
                            match retained.terminal() {
                                exomonad_actor::HostedOperationTerminal::Pending => {
                                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                                }
                                terminal => break terminal,
                            }
                        }
                    },
                ))
                .await
                .unwrap()
                .expect("the actual staged reload reaches its terminal");
            let exomonad_actor::HostedOperationTerminal::Settled(
                exomonad_actor::WorkbenchCancellationOutcome::PublicationSettled {
                    reply: Ok(receipt),
                    ..
                },
            ) = terminal
            else {
                panic!("caller loss needs confirmed publication, observed {terminal:?}");
            };
            let native = serde_json::to_value(&receipt).unwrap();
            assert_reload_tool(&native, "ReloadRetirement");
            assert_reload_disposition(
                &native,
                tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
            );
            let contents = &native["items"][0]["value"]["Right"]["contents"];
            assert_eq!(contents["reloadRetirementState"]["tag"], "ReloadBPublished");
            assert_eq!(
                contents["reloadOperationalSettlement"]["tag"],
                "ReloadOperationalSettled"
            );
            let confirmed_b = policy.snapshot_for_request().unwrap();
            assert_ne!(
                confirmed_b.request_generation(),
                issued_a.request_generation()
            );
            assert!(confirmed_b
                .request_instructions()
                .unwrap()
                .contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
            assert!(!confirmed_b
                .request_instructions()
                .unwrap()
                .contains("Unpublished draft C."));
            let durable_b = selected_root_generation(host).await;
            assert_ne!(durable_b, durable_a);
            // Only now close the unpolled caller receiver. This is distinct from
            // losing a worker's body result before owner confirmation.
            drop(caller);
            assert_eq!(
                serde_json::to_value(retained.reply().unwrap().unwrap()).unwrap(),
                native
            );
            policy.complete_boxed(completion.clone()).await.unwrap();
            policy.complete_boxed(completion).await.unwrap();
            assert_eq!(
                policy.snapshot_for_request().unwrap().request_generation(),
                confirmed_b.request_generation()
            );
            let missing_a =
                super::tests::dispatch_haskell_script(policy.as_ref(), "display aOnly").await;
            assert_eq!(missing_a["status"], "rejected", "{missing_a}");
            let used = super::tests::dispatch_haskell_script(
                policy.as_ref(),
                include_str!("fixtures/coherent_reload_frozen_b.hs"),
            )
            .await;
            assert_use_b_with_constituents(host, &used);
            assert_eq!(selected_root_generation(host).await, durable_b);
            assert_eq!(
                serde_json::to_value(retained.reply().unwrap().unwrap()).unwrap(),
                native
            );
            assert_eq!(
                stages.staged.load(Ordering::SeqCst),
                1,
                "caller loss and repeated acknowledgement cannot replay source preparation"
            );
            assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
            round.finish();
        })
    })
    .await;
}

#[derive(Clone, Copy)]
enum FrozenReloadControl {
    Publish,
    CancelBeforePublication,
}

async fn frozen_source_reload_history(control: FrozenReloadControl) {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let captured_gate = Arc::new(ReloadGate::default());
    let transform = {
        let captured_gate = captured_gate.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: Default::default(),
                observe_gate: None,
                captured_gate: Some(captured_gate.clone()),
            }) as exomonad_actor::ActorSourceLayerResolver
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
            );
        },
        transform,
    )
    .await
    .unwrap();
    assert_workshop_sources(&host.context.config);
    host.run_scenario(|host| {
        Box::pin(async move {
            let _release_on_failure = ReleaseReloadGate(captured_gate.clone());
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.input("Publish the captured draft, even if another edit arrives.")
                .await
                .unwrap();
            let round = host
                .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
                .await
                .unwrap();
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "bind-a",
                include_str!("fixtures/coherent_reload_bind_a.hs"),
            )
            .await;
            let durable_a = selected_root_generation(host).await;
            let authored = host.context.config.workspace.join(".exomonad");
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_b.hs"),
            )
            .unwrap();
            std::fs::write(
                authored.join("prompts/agent.md"),
                include_str!("fixtures/coherent_reload_prompt_b.md"),
            )
            .unwrap();
            captured_gate.arm();
            let issuer = round.host_identity();
            let operation = round.operation("frozen-b");
            let invocation = super::embedded_harness::embedded_invocation_context(
                &round.host_identity(),
                &operation,
            )
            .unwrap();
            let installation_a = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let instructions_a = round.request.instructions.clone();
            round.function("frozen-b", "apply_draft", serde_json::json!({}));
            host.while_operation_succeeds(&operation, captured_gate.entered.notified())
                .await
                .unwrap();
            // stage_reload has returned the actual immutable B product to the
            // delegating owner. Changing the draft cannot replace that product.
            std::fs::write(
                authored.join("Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_c.hs"),
            )
            .unwrap();
            std::fs::write(authored.join("prompts/agent.md"), "Unpublished draft C.\n").unwrap();
            let (round, published_operation) = match control {
                FrozenReloadControl::Publish => {
                    captured_gate.release();
                    let round = host
                        .while_operation_succeeds(
                            &operation,
                            next_hosted_script_round(&mut requests, &mut pending, &root),
                        )
                        .await
                        .unwrap();
                    (round, operation)
                }
                FrozenReloadControl::CancelBeforePublication => {
                    installation_a
                        .policy
                        .retained_operation(invocation.clone())
                        .expect("the actual held reload has its issued native owner");
                    let mut cancellation = installation_a.policy.cancel_workbench_boxed(
                        invocation,
                        exomonad_actor::WorkbenchCancellationCause::ExplicitCancellation,
                    );
                    // ResidentInteractivePolicy delegates directly to the retained
                    // owner: cancel_workbench admits cancellation synchronously before
                    // its first await on settlement. Pending is not a cleanup receipt.
                    let first = futures_util::poll!(&mut cancellation);
                    assert!(
                        first.is_pending(),
                        "the held actual stage cannot already have settled: {first:?}"
                    );
                    captured_gate.release();
                    let outcome = host
                        .while_host_running(tokio::time::timeout(
                            std::time::Duration::from_secs(180),
                            cancellation,
                        ))
                        .await
                        .unwrap()
                        .expect("the real cancellation owner settles")
                        .expect("the exact native operation accepts cancellation");
                    eprintln!("STAGED_RELOAD_CANCELLATION {outcome:?}");
                    assert!(
                        matches!(
                            outcome,
                            exomonad_actor::WorkbenchCancellationOutcome::Cancelled { .. }
                        ),
                        "prepublication cancellation must retain its actual terminal: {outcome:?}"
                    );
                    assert_eq!(selected_root_generation(host).await, durable_a);
                    let round = host
                        .while_host_running(next_hosted_script_round(
                            &mut requests,
                            &mut pending,
                            &root,
                        ))
                        .await
                        .unwrap();
                    eprintln!(
                        "STAGED_RELOAD_CANCELLED_RECEIPT {}",
                        round.settled_output("frozen-b")
                    );
                    assert_eq!(round.request.instructions, instructions_a);
                    let round = authored_cell(
                        host,
                        &mut requests,
                        &mut pending,
                        &root,
                        round,
                        "a-after-cancel",
                        "display (aOnly == (7 :: Int) && aClosure 1 == 2)",
                    )
                    .await;
                    assert_eq!(selected_root_generation(host).await, durable_a);
                    std::fs::write(
                        authored.join("Project/Work.hs"),
                        include_str!("fixtures/coherent_reload_work_b.hs"),
                    )
                    .unwrap();
                    std::fs::write(
                        authored.join("prompts/agent.md"),
                        include_str!("fixtures/coherent_reload_prompt_b.md"),
                    )
                    .unwrap();
                    let retry = round.operation("ordinary-after-cancel");
                    let round = authored_reload(
                        host,
                        &mut requests,
                        &mut pending,
                        &root,
                        round,
                        "ordinary-after-cancel",
                        "apply_draft",
                        serde_json::json!({}),
                    )
                    .await;
                    // The retry has settled. Compare its published B with a
                    // later editable C through the shared frozen-source oracle.
                    std::fs::write(
                        authored.join("Project/Work.hs"),
                        include_str!("fixtures/coherent_reload_work_c.hs"),
                    )
                    .unwrap();
                    std::fs::write(authored.join("prompts/agent.md"), "Unpublished draft C.\n")
                        .unwrap();
                    (round, retry)
                }
            };
            let receipt = round.retained_workbench_receipt(
                &host.runtime.store(),
                &issuer,
                &published_operation,
            );
            super::test_campaign::settled_reload_candidate(&receipt);
            assert_reload_disposition(
                &receipt,
                tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
            );
            let durable_b = selected_root_generation(host).await;
            assert_ne!(durable_b, durable_a);
            assert!(round
                .request
                .instructions
                .contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
            assert!(!round.request.instructions.contains("Unpublished draft C."));
            let current = host
                .context
                .observer
                .installation(host.context.actor.identity())
                .await;
            let missing_a =
                super::tests::dispatch_haskell_script(current.policy.as_ref(), "display aOnly")
                    .await;
            assert_eq!(
                missing_a["status"], "rejected",
                "B does not inherit A notebook bindings: {missing_a}"
            );
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "execute-frozen-b",
                include_str!("fixtures/coherent_reload_frozen_b.hs"),
            )
            .await;
            assert_eq!(selected_root_generation(host).await, durable_b);
            assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
            round.finish();
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unsupported_force_preserves_the_original_generation_for_a_later_default_reload() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 1);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let gate = Arc::new(ReloadGate::default());
    let transform: super::hosted_test_context::HostSourceLayersTransform = {
        let gate = gate.clone();
        Arc::new(move |owner| {
            Arc::new(GatedSourceLayers {
                owner,
                gate: gate.clone(),
                observe_gate: None,
                captured_gate: None,
            })
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
            )
        },
        transform,
    )
    .await
    .unwrap();
    assert_workshop_sources(&host.context.config);
    host.run_scenario(|host| {
        Box::pin(async move {
            let root = harness::model::AgentPath("/root".into());
            let mut pending = VecDeque::new();
            host.input("Refuse unsupported force without changing the live workshop.")
                .await
                .unwrap();
            let round = host
                .while_host_running(next_hosted_script_round(&mut requests, &mut pending, &root))
                .await
                .unwrap();
            let issuer = round.host_identity();
            let generation_a = selected_root_generation(host).await;
            let instructions_a = round.request.instructions.clone();
            let tools_a = authored_tool_names(&round.request);
            std::fs::write(
                host.context
                    .config
                    .workspace
                    .join(".exomonad/Project/Work.hs"),
                include_str!("fixtures/coherent_reload_work_b.hs"),
            )
            .unwrap();
            let force_operation = round.operation("force-refused");
            let round = authored_reload(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "force-refused",
                "apply_draft",
                serde_json::json!({"force":true}),
            )
            .await;
            let refused =
                round.retained_workbench_receipt(&host.runtime.store(), &issuer, &force_operation);
            assert_reload_disposition(
                &refused,
                tidepool_runtime::session::WorkbenchOperationDisposition::Rejected,
            );
            assert_eq!(
                refused["items"][0]["value"]["Left"]["tag"],
                "ReloadUnavailable"
            );
            assert_eq!(
                gate.staged.load(Ordering::SeqCst),
                0,
                "unsupported force must not prepare or publish a candidate"
            );
            assert_eq!(selected_root_generation(host).await, generation_a);
            assert_eq!(round.request.instructions, instructions_a);
            assert_eq!(authored_tool_names(&round.request), tools_a);
            let round = authored_cell(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "still-a",
                "display True",
            )
            .await;
            assert_eq!(selected_root_generation(host).await, generation_a);
            let retry_operation = round.operation("ordinary-after-force");
            let round = authored_reload(
                host,
                &mut requests,
                &mut pending,
                &root,
                round,
                "ordinary-after-force",
                "apply_draft",
                serde_json::json!({}),
            )
            .await;
            let published =
                round.retained_workbench_receipt(&host.runtime.store(), &issuer, &retry_operation);
            assert_reload_disposition(
                &published,
                tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
            );
            super::test_campaign::settled_reload_candidate(&published);
            assert_ne!(selected_root_generation(host).await, generation_a);
            assert_eq!(gate.staged.load(Ordering::SeqCst), 1);
            assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
            round.finish();
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn authored_sync_reload_publishes_an_opted_in_surface_and_waits_for_settlement() {
    let files = tempfile::tempdir().unwrap();
    let settings = hosted_test_settings(&files, 2);
    let (provider, mut requests) = hosted_script_provider();
    let judgments = Arc::new(UnexpectedJudgment(AtomicUsize::new(0)));
    let gate = Arc::new(ReloadGate::default());
    let source_owner = Arc::new(std::sync::OnceLock::new());
    let transform: super::hosted_test_context::HostSourceLayersTransform = {
        let gate = gate.clone();
        let source_owner = source_owner.clone();
        Arc::new(move |owner| {
            assert!(source_owner.set(owner.clone()).is_ok());
            Arc::new(GatedSourceLayers {
                owner,
                gate: gate.clone(),
                observe_gate: None,
                captured_gate: None,
            })
        })
    };
    let host = HostedTestRuntime::start_configured_with_source_layers(
        &settings,
        &provider,
        |config| {
            configure_workshop(
                config,
                judgments.clone(),
                Some(include_str!("fixtures/sync_reload_spec_a.hs")),
            )
        },
        transform,
    )
    .await
    .unwrap();
    host.run_scenario(|host| Box::pin(async move {
        let _release_on_failure = ReleaseReloadGate(gate.clone());
        let root = harness::model::AgentPath("/root".into());
        let mut pending = VecDeque::new();
        host.input("Keep working while our tool interface evolves.").await.unwrap();
        let mut round = next_hosted_script_round(&mut requests, &mut pending, &root).await;
        let root_identity = round.host_identity();
        let tools_a = authored_tool_names(&round.request);
        assert_eq!(tools_a, ["haskell", "apply_draft"]);
        let instructions_a = round.request.instructions.clone();
        let installation = host.context.observer.installation(host.context.actor.identity()).await;
        let original_placement = host.context.forest.root_recovery_placement(host.context.actor.identity()).await.unwrap();
        let issued_a = installation.policy.snapshot_for_request().unwrap();
        let durable_a = selected_root_generation(host).await;
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "bind-a",
            include_str!("fixtures/coherent_reload_bind_a.hs")).await;
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "invalid-draft",
            include_str!("fixtures/sync_reload_invalid_draft.hs")).await;
        let invalid_operation = round.operation("invalid-refusal");
        round = authored_reload(host, &mut requests, &mut pending, &root, round,
            "invalid-refusal", "apply_draft", serde_json::json!({})).await;
        assert_reload_tool(&round.retained_workbench_receipt(&host.runtime.store(), &root_identity, &invalid_operation), "ReloadRejected");
        assert_eq!(selected_root_generation(host).await, durable_a);
        assert_eq!(authored_tool_names(&round.request), tools_a);
        assert_eq!(round.request.instructions, instructions_a);
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "draft-b",
            include_str!("fixtures/sync_reload_publish_b_draft.hs")).await;
        let surface_operation = round.operation("surface-refusal");
        round = authored_reload(host, &mut requests, &mut pending, &root, round,
            "surface-refusal", "apply_draft", serde_json::json!({})).await;
        let refused = round.retained_workbench_receipt(&host.runtime.store(), &root_identity, &surface_operation);
        assert_reload_tool(&refused, "ReloadRefused");
        let refusal = &refused["items"][0]["value"]["Right"]["contents"][2];
        assert_eq!(refusal["refusalCategory"], "SurfaceIncompatible");
        let diff = &refusal["refusalSurface"];
        let added = diff["surfaceAdded"].as_array().unwrap();
        assert!(added.contains(&serde_json::json!("web_search")), "{diff}");
        assert!(added.contains(&serde_json::json!("activate_draft")), "{diff}");
        assert!(diff["surfaceRemoved"].as_array().unwrap().contains(&serde_json::json!("apply_draft")), "{diff}");
        assert_eq!(selected_root_generation(host).await, durable_a);
        assert_eq!(authored_tool_names(&round.request), tools_a);
        assert_eq!(round.request.instructions, instructions_a);
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "progress-child",
            include_str!("fixtures/sync_reload_child_progress.hs")).await;
        let child = host.while_host_running(select_hosted_script_round(
            &mut requests, &mut pending, HostedScriptSelection::OtherThan(&root))).await.unwrap();
        let child_path = child.host_identity().actor;
        let reload_operation = round.operation("accept-surface");
        let mut settlements = host.runtime.scheduler().operation_settlements();
        gate.arm();
        round.function("accept-surface", "apply_draft", serde_json::json!({"accept_cache_invalidation":true}));
        host.while_operation_succeeds(&reload_operation, gate.entered.notified()).await.unwrap();
        let input = host.input("This input arrived while synchronous reload was preparing.").await.unwrap();
        let before = host.runtime.store().embedded_round_frontier(&root_identity).unwrap();
        assert_eq!(before.pending_head.as_ref(), Some(&reload_operation.request));
        let child_operation = child.operation("child-progress");
        child.sync_call_named("child-progress", "haskell", "respond (73 :: Int)");
        let child_done = host.while_operation_succeeds(&child_operation,
            next_hosted_script_round(&mut requests, &mut pending, &child_path)).await.unwrap();
        child_done.finish();
        let store = host.runtime.store();
        assert!(store.claims_for_operation(&reload_operation).unwrap().iter()
            .any(|claim| claim.operation == reload_operation && claim.state == harness::store::ClaimState::Pending));
        assert!(store.replay_output_operation(&reload_operation).unwrap().is_none());
        assert_eq!(store.embedded_round_frontier(&root_identity).unwrap(), before,
            "input admission and another actor's real progress cannot advance the held synchronous root request");
        let admitted_input = store.envelope(input.envelope_id).unwrap().unwrap();
        assert!(admitted_input.delivered_request.is_none());
        assert!(pending.iter().all(|queued| queued.host_identity().actor != root));
        gate.release();
        host.while_host_running(async {
            loop {
                if settlements.recv().await.unwrap() == reload_operation { break; }
            }
        }).await.unwrap();
        round = host.while_operation_succeeds(&reload_operation,
            next_hosted_script_round(&mut requests, &mut pending, &root)).await.unwrap();
        let receipt = round.retained_workbench_receipt(&store, &root_identity, &reload_operation);
        let candidate = super::test_campaign::settled_reload_candidate(&receipt);
        assert_eq!(authored_tool_names(&round.request), ["web_search", "activate_draft", "haskell"]);
        assert!(round.request.instructions.contains(include_str!("fixtures/coherent_reload_prompt_b.md")));
        assert_ne!(round.request.instructions, instructions_a);
        assert_eq!(issued_a.request_instructions(), Some(instructions_a.as_str()));
        let durable_b = selected_root_generation(host).await;
        assert_ne!(durable_b, durable_a);
        let selected_b = source_owner.get().expect("running source owner")
            .restore_source(&durable_b.references.source).expect("published source graph");
        assert_eq!(selected_b.source_revision_identity(), Some(candidate));
        let refusal = super::test_campaign::dispatch_haskell_script_response(issued_a.as_ref(),
            include_str!("fixtures/coherent_reload_late_a.hs")).await.expect_err("new work on A is closed");
        super::test_campaign::assert_retired_source_refusal(refusal, &original_placement, durable_b.generation());
        assert_eq!(selected_root_generation(host).await, durable_b);
        let current = host.context.observer.installation(host.context.actor.identity()).await;
        let missing = super::tests::dispatch_haskell_script(current.policy.as_ref(), "display aOnly").await;
        assert_eq!(missing["status"], "rejected");
        let search_operation = round.operation("new-tool");
        round.function("new-tool", "web_search", serde_json::json!({"query":"needle"}));
        round = host.while_operation_succeeds(&search_operation,
            next_hosted_script_round(&mut requests, &mut pending, &root)).await.unwrap();
        assert_eq!(round.retained_workbench_receipt(&store, &root_identity, &search_operation)["items"][0]["value"], "B:needle:42");
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "use-b",
            include_str!("fixtures/coherent_reload_use_b.hs")).await;
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "memory-only",
            include_str!("fixtures/sync_reload_noop_draft.hs")).await;
        let unchanged_operation = round.operation("no-change");
        round = authored_reload(host, &mut requests, &mut pending, &root, round,
            "no-change", "activate_draft", serde_json::json!({"accept_cache_invalidation":false})).await;
        assert_reload_tool(&round.retained_workbench_receipt(&host.runtime.store(), &root_identity, &unchanged_operation), "ReloadUnchanged");
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "names-survive-noop",
            include_str!("fixtures/sync_reload_after_noop.hs")).await;
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "invalid-b-draft",
            include_str!("fixtures/sync_reload_invalid_b_draft.hs")).await;
        let invalid_b_operation = round.operation("invalid-b-refusal");
        round = authored_reload(host, &mut requests, &mut pending, &root, round,
            "invalid-b-refusal", "activate_draft", serde_json::json!({})).await;
        assert_reload_tool(&round.retained_workbench_receipt(&host.runtime.store(), &root_identity, &invalid_b_operation), "ReloadRejected");
        round = authored_cell(host, &mut requests, &mut pending, &root, round, "after-refusal",
            include_str!("fixtures/coherent_reload_after_rejection.hs")).await;
        assert_eq!(selected_root_generation(host).await, durable_b);
        assert_eq!(judgments.0.load(Ordering::SeqCst), 0);
        drop(issued_a);
        round.finish();
    })).await;
}
