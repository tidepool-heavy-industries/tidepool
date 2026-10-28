//! Exact checkpoint custody across idle-spec spawn and the workspace await.

use super::*;
use crate::fork_workspace::{
    PreparedWorkspaceAttachment, WorkspaceAdmission, WorkspaceAdmissionError,
    WorkspaceAdmissionFuture, WorkspaceCustody, WorkspaceSelection,
};
use crate::{ContextCheckpointBoundary, WorkbenchRequest};
use exomonad_tool::{ToolArguments, ToolInvocation};
use futures_util::{stream::FuturesUnordered, StreamExt};
use tidepool_bridge_effects::{
    WtBranchName, WtGitOid, WtWorktreeHandle, WtWorktreeId, WtWorktreeReceipt,
};
use tidepool_runtime::session::{insert_preamble_imports, ModuleEnv, SessionLib};
use tidepool_testing::eval_harness;

// Session-scoped fault injection observes real publication without issuing authority.
struct InstallationGate {
    published: bool,
    context: parking_lot::Mutex<Option<KernelContext>>,
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

fn installation_gates() -> &'static parking_lot::Mutex<
    std::collections::HashMap<tidepool_repr::SessionId, Arc<InstallationGate>>,
> {
    static GATES: std::sync::OnceLock<
        parking_lot::Mutex<
            std::collections::HashMap<tidepool_repr::SessionId, Arc<InstallationGate>>,
        >,
    > = std::sync::OnceLock::new();
    GATES.get_or_init(Default::default)
}

struct InstallationGateGuard(tidepool_repr::SessionId, Arc<InstallationGate>);
impl InstallationGateGuard {
    fn new(session: tidepool_repr::SessionId, published: bool) -> Self {
        let gate = Arc::new(InstallationGate {
            published,
            context: Default::default(),
            reached: Default::default(),
            release: Default::default(),
        });
        assert!(installation_gates()
            .lock()
            .insert(session, gate.clone())
            .is_none());
        Self(session, gate)
    }

    async fn reached(&self) -> KernelContext {
        tokio::time::timeout(
            std::time::Duration::from_secs(240),
            self.1.reached.notified(),
        )
        .await
        .expect("actual installation reaches gate");
        self.1.context.lock().clone().expect("real kernel context")
    }
}
impl Drop for InstallationGateGuard {
    fn drop(&mut self) {
        installation_gates().lock().remove(&self.0);
        self.1.release.notify_one();
    }
}

pub(super) async fn installation_gate(
    session: tidepool_repr::SessionId,
    kernel: &KernelContext,
    published: bool,
) {
    let gate = installation_gates().lock().get(&session).cloned();
    if let Some(gate) = gate.filter(|gate| gate.published == published) {
        *gate.context.lock() = Some(kernel.clone());
        gate.reached.notify_one();
        gate.release.notified().await;
    }
}

struct PausedWorkspace {
    entered: mpsc::UnboundedSender<String>,
    release: tokio::sync::Semaphore,
    reject: std::sync::atomic::AtomicBool,
}

struct TestWorkspaceCustody;
impl WorkspaceCustody for TestWorkspaceCustody {
    fn actor_stopped(&self, _: &ActorTerminal) {}
    fn process_may_exist(&self) {}
}

impl WorkspaceAdmission for PausedWorkspace {
    fn prepare(
        &self,
        _: ActorRef,
        selection: WorkspaceSelection,
        _: Option<crate::WorkspaceAccess>,
    ) -> WorkspaceAdmissionFuture<'_> {
        assert!(matches!(selection, WorkspaceSelection::ForkDirectory(_)));
        Box::pin(async move {
            let workspace = format!("capture-workspace-{}", uuid::Uuid::new_v4());
            self.entered
                .send(workspace.clone())
                .expect("workspace observer");
            self.release
                .acquire()
                .await
                .expect("workspace release")
                .forget();
            if self.reject.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(WorkspaceAdmissionError {
                    detail: "controlled parent continuation failure".into(),
                });
            }
            Ok(PreparedWorkspaceAttachment::new(
                WtWorktreeHandle {
                    handle_receipt: WtWorktreeReceipt {
                        tree_id: WtWorktreeId { raw: workspace },
                        cwd: "/fixture-checkpoint-workspace".into(),
                        branch: Some(WtBranchName {
                            raw: "checkpoint-readers".into(),
                        }),
                        source_head: WtGitOid {
                            raw: "0123456789012345678901234567890123456789".into(),
                        },
                        snapshot_ref: None,
                        created_at: 0,
                    },
                },
                |_| Ok(Arc::new(TestWorkspaceCustody)),
            ))
        })
    }
}

async fn run_host_cell(actor: LocalActorRef, text: String) -> serde_json::Value {
    run_host_cell_with_context(actor, text, None).await
}

async fn run_host_cell_with_context(
    actor: LocalActorRef,
    text: String,
    context: Option<exomonad_tool::ToolInvocationContext>,
) -> serde_json::Value {
    tokio::time::timeout(
        std::time::Duration::from_secs(240),
        crate::resident_tools::ResidentToolClient::local(actor)
            .dispatch_workbench(WorkbenchRequest::from_cell_input(&text), context),
    )
    .await
    .expect("production notebook admission bounded")
    .expect("production notebook admission")
}

fn assert_committed(reply: &serde_json::Value) {
    assert_eq!(reply["status"], "committed", "{reply:?}");
}

// Workspace and installation gates block launch completion. `child` acknowledges
// admission in the same poll that returns the installation, so launch completion
// cannot legitimately precede these progress observations. Borrowed launch handles
// remain available to the scenario when progress wins.
async fn await_launch_progress<P, L>(phase: &str, progress: P, launch: L) -> P::Output
where
    P: std::future::Future,
    L: std::future::Future,
    L::Output: std::fmt::Debug,
{
    tokio::pin!(progress, launch);
    tokio::select! {
        biased;
        outcome = &mut launch => panic!("launch completed before {phase}: {outcome:?}"),
        result = &mut progress => result,
    }
}

#[tokio::test]
#[should_panic(expected = "controlled launch refusal")]
async fn launch_failure_is_observed_before_pending_workspace_progress() {
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        await_launch_progress(
            "workspace preparation",
            std::future::pending::<()>(),
            std::future::ready(Err::<(), _>("controlled launch refusal")),
        ),
    )
    .await
    .expect("failed launch must be observed without waiting for workspace progress");
}

fn reader_source(token: &str, label: &str, lifetime: &str) -> String {
    tidepool_testing::fixture_source("exomonad/actor/src/resident_actor/capture_workspace_child.hs")
        .replace("CHECKPOINT_TOKEN", token)
        .replace("CHILD_LABEL", label)
        .replace("CHILD_LIFETIME", lifetime)
}

fn reader_steps(token: &str, children: &[(&str, &str)]) -> String {
    let mut source = String::from("do\n");
    for (label, lifetime) in children {
        source.push_str("  _ <- do\n");
        for line in reader_source(token, label, lifetime).lines().skip(1) {
            source.push_str("  ");
            source.push_str(line);
            source.push('\n');
        }
    }
    source.push_str("  pure True\n");
    source
}

fn capture_capabilities() -> crate::ActorCapabilities {
    let identity = crate::AdmittedModelIdentity::new(
        "capture-catalog".into(),
        "reader".into(),
        "capture-provider".into(),
        crate::Model::OpenAIModel(crate::OpenAIModel::Gpt61Sol),
    )
    .unwrap();
    let efforts = vec![crate::Reasoning::OpenAIReasoning(
        crate::OpenAIReasoning::OpenAILow,
    )];
    let permissions = crate::ModelPermissions::new(vec![crate::ModelGrant::new(
        crate::ModelPermission {
            operation: crate::ModelOperation::ForkAgent,
            family: crate::ModelFamily::OpenAI,
        },
        identity.clone(),
        efforts.clone(),
    )
    .unwrap()])
    .unwrap();
    crate::ActorCapabilities::admit(
        vec![
            crate::ActorEffectKey::AgentLaunch,
            crate::ActorEffectKey::ForkAgentOpenAI,
        ],
        permissions,
        Some(crate::ConversationPermission::new(identity, efforts).unwrap()),
    )
    .unwrap()
}

/// Retain the existing source issuer's captured graph through boot and child
/// admission. This adapter issues no source and delegates exact validation.
struct CaptureBootSource {
    selected: crate::CheckpointSourceLayer,
    owner: crate::ActorSourceLayerResolver,
}

impl crate::ActorSourceLayers for CaptureBootSource {
    fn inspection_services(self: Arc<Self>) -> crate::SourceInspectionServices {
        self.owner.clone().inspection_services()
    }
    fn validate_source_authority(
        &self,
        source: &crate::CheckpointSourceLayer,
    ) -> Result<(), String> {
        self.owner.validate_source_authority(source)
    }
    fn freeze_checkpoint_layer(
        &self,
        _: tidepool_repr::PrincipalId,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        Ok(self.selected.clone())
    }
    fn freeze_toolset_layer(
        &self,
        _: tidepool_repr::PrincipalId,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        Ok(self.selected.clone())
    }
    fn toolset_layer_from(
        &self,
        source: &crate::CheckpointSourceLayer,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        self.owner.toolset_layer_from(source)
    }
    fn admit_checkpoint_layer(
        &self,
        source: &crate::CheckpointSourceLayer,
        _: tidepool_repr::PrincipalId,
        _: &str,
    ) -> Result<Vec<std::path::PathBuf>, String> {
        self.owner.admit_retained_layer(source)
    }
    fn stage_reload(
        self: Arc<Self>,
        actor: tidepool_repr::PrincipalId,
        source: &crate::CheckpointSourceLayer,
        preserve: &[String],
    ) -> Result<Box<dyn crate::StagedActorSourceReload>, crate::SourceLayerReload> {
        self.owner.clone().stage_reload(actor, source, preserve)
    }
}

struct CaptureFixture {
    _root: Arc<tempfile::TempDir>,
    boot_source: crate::CheckpointSourceLayer,
    forest: ResidentForest<frunk::HNil, tidepool_mcp::CapturedOutput>,
    deployments: mpsc::Receiver<LocalResidentDeployment>,
    workspaces: Arc<PausedWorkspace>,
    entered: mpsc::UnboundedReceiver<String>,
    session: tidepool_repr::SessionId,
}

impl CaptureFixture {
    async fn new(case: u64, permits: usize) -> Self {
        eval_harness::require_extract();
        let declarations = [
            tidepool_mcp::agent_tools_decl(),
            tidepool_mcp::agent_launch_decl(),
            tidepool_mcp::fork_agent_decl().for_model_permission(crate::ModelPermission {
                operation: crate::ModelOperation::ForkAgent,
                family: crate::ModelFamily::OpenAI,
            }),
            tidepool_mcp::actor_decl(),
            tidepool_mcp::actor_kernel_decl(),
            tidepool_mcp::actor_local_decl(),
            tidepool_mcp::fs_read_decl(),
            tidepool_mcp::worktree_decl(),
        ];
        let effects = tidepool_mcp::ensure_effects_module(&declarations).expect("effect module");
        let mut include = effects.include_paths().to_vec();
        include.push(eval_harness::prelude_path());
        include.push(eval_harness::actor_sources_path());
        let preamble = insert_preamble_imports(
            &tidepool_mcp::build_notebook_preamble(&declarations, false),
            "Tidepool.Agent.Contract",
        );
        let preamble =
            insert_preamble_imports(&preamble, "qualified Tidepool.Effects.Core as Core");
        let preamble = insert_preamble_imports(
            &preamble,
            "qualified Tidepool.Actors.Internal.Agent as Agents",
        );
        let preamble =
            insert_preamble_imports(&preamble, "qualified Tidepool.Model.Selection as Selection");
        let root = Arc::new(tempfile::tempdir().expect("session root"));
        let session = tidepool_repr::SessionId(u64::from(std::process::id()) * 10_000 + case);
        let lib = SessionLib::open(session, root.path(), ModuleEnv::standalone_default())
            .expect("declaration plane")
            .with_validation_include(include.clone());
        let machine = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let (entered, entered_rx) = mpsc::unbounded_channel();
        let workspaces = Arc::new(PausedWorkspace {
            entered,
            release: tokio::sync::Semaphore::new(permits),
            reject: std::sync::atomic::AtomicBool::new(false),
        });
        let source = ActorWorkbenchSource::new(preamble, include)
            .with_installed_effect_support(vec![exomonad_tool::ToolEffectKey::ContextReadWrite]);
        let (boot_source, source_owner) =
            crate::resident_workbench::request_tests::generation_source_fixture(
                &source,
                root.clone(),
            );
        let layers = Arc::new(CaptureBootSource {
            selected: boot_source.clone(),
            owner: source_owner,
        });
        let (mut forest, deployments) = ResidentForest::new(
            source,
            session,
            machine,
            Some(workspaces.clone()),
            crate::Incarnation::FIRST,
        )
        .await
        .expect("actual run-control owner");
        forest.set_source_layers(layers);
        Self {
            _root: root,
            boot_source,
            forest,
            deployments,
            workspaces,
            entered: entered_rx,
            session,
        }
    }

    async fn parent(&self, label: &str) -> LocalActorRef {
        let parent = self
            .forest
            .new_workbench(label.into(), capture_capabilities())
            .await
            .expect("capture fixture parent");
        assert_committed(
            &run_host_cell(
                parent.clone(),
                include_str!("capture_workspace_declarations.hs").into(),
            )
            .await,
        );
        parent
    }

    async fn checkpoint(
        &self,
        issuer: &LocalActorRef,
        source: Option<crate::CheckpointSourceLayer>,
    ) -> (String, tidepool_codegen::scope::ScopeId) {
        assert_committed(
            &run_host_cell(issuer.clone(), "let capturedValue = 41 :: Int".into()).await,
        );
        let context = self
            .forest
            .directory
            .session_context(issuer.identity())
            .await
            .expect("directory context observation")
            .expect("issuer context");
        let capabilities = self
            .forest
            .environment
            .actors
            .lock()
            .get(&issuer.identity())
            .expect("checkpoint issuer's admitted descriptor")
            .descriptor
            .capabilities()
            .clone();
        let conversation = capabilities.conversation_permission().unwrap();
        let model = conversation.model().model().clone();
        let reasoning = conversation.efforts()[0];
        let registry = self.forest.environment.actor_admissions.clone();
        let token = self
            .forest
            .environment
            .runner
            .capture_checkpoint(
                context,
                registry.clone(),
                crate::CheckpointCaptureMetadata {
                    session: self.session,
                    name: "completed-private".into(),
                    issuer: issuer.identity(),
                    issuer_capabilities: capabilities,
                    issuer_model: Some(model),
                    issuer_reasoning: Some(reasoning),
                    issuer_source_layer: source.unwrap_or_else(|| self.boot_source.clone()),
                    boundary: ContextCheckpointBoundary::external(
                        "native-capture".into(),
                        "capture-request".into(),
                        "completed-capture".into(),
                    ),
                    issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
                },
            )
            .await
            .expect("real native checkpoint capture");
        let scope = registry.checkpoint(&token, self.session).unwrap().scope;
        self.forest
            .environment
            .actor_admissions
            .settle_checkpoint(&token, self.session, true)
            .expect("checkpoint publication");
        (token.to_string(), scope)
    }

    async fn release_checkpoint(&self, token: &str, scope: tidepool_codegen::scope::ScopeId) {
        let registry = &self.forest.environment.actor_admissions;
        let token = registry
            .parse_checkpoint_token(token)
            .expect("canonical token");
        let retired = registry
            .release_checkpoint(&token, self.session)
            .expect("token release")
            .expect("original root");
        assert_eq!(retired.scope(), scope);
        self.forest
            .environment
            .runner
            .retire_checkpoint_cleanup(vec![retired])
            .await
            .expect("original root retirement and receipt");
    }

    async fn workspace_wait(&mut self) -> String {
        tokio::time::timeout(std::time::Duration::from_secs(240), self.entered.recv())
            .await
            .expect("workspace admission reaches its explicit wait")
            .expect("workspace observer remains live")
    }

    async fn child(&mut self, label: &str) -> Box<LocalResidentInstallation> {
        self.child_matching(&[label]).await
    }

    async fn child_matching(&mut self, labels: &[&str]) -> Box<LocalResidentInstallation> {
        tokio::time::timeout(std::time::Duration::from_secs(240), async {
            loop {
                match self.deployments.recv().await.expect("deployment observer") {
                    LocalResidentDeployment::PolicyInstalled(child) => {
                        assert!(
                            labels.contains(&child.label.as_str()),
                            "unexpected child policy: {}",
                            child.label
                        );
                        child
                            .spawn_admission
                            .as_ref()
                            .expect("exact idle spawn admission")
                            .acknowledge(child.actor.identity())
                            .expect("attachment acknowledgement");
                        return child;
                    }
                    LocalResidentDeployment::Retired { actor, terminal } => {
                        assert!(
                            !self
                                .forest
                                .environment
                                .actors
                                .lock()
                                .get(&actor)
                                .is_some_and(|record| labels
                                    .contains(&record.descriptor.display_label().as_ref())),
                            "child retired before installation: {terminal:?}"
                        );
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("child readiness")
    }

    async fn finish(self) {
        assert!(self
            .forest
            .shutdown()
            .await
            .iter()
            .all(crate::ForestRootShutdown::is_confirmed));
        assert_eq!(
            self.forest
                .measurement_snapshot()
                .expect("shared native session")
                .parked,
            Some(0)
        );
    }
}

async fn assert_captured_reader(child: &LocalResidentInstallation) {
    assert!(child.capabilities.model_permissions().grants().is_empty());
    let conversation = child.capabilities.conversation_permission().unwrap();
    assert_eq!(conversation.model().catalog_identity(), "capture-catalog");
    assert_eq!(conversation.model().provider(), "capture-provider");
    assert_eq!(conversation.model().key(), "reader");
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(240),
        child.policy.dispatch_boxed(ToolInvocation {
            context: None,
            name: "ping".into(),
            arguments: ToolArguments::Structured(serde_json::json!({})),
        }),
    )
    .await
    .expect("handler request bounded")
    .expect("captured handler request");
    let crate::ResidentToolResponse::Workbench(reply) = reply else {
        panic!("installed handler retains a typed workbench receipt: {reply:?}");
    };
    assert_eq!(reply.status, WorkbenchRunStatus::Committed, "{reply:?}");
    let [item] = reply.items.as_slice() else {
        panic!("one captured handler result: {reply:?}");
    };
    assert_eq!(item.status, WorkbenchItemStatus::Committed, "{reply:?}");
    assert_eq!(item.output.trim(), "52", "{reply:?}");
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(240),
        child.policy.dispatch_boxed(ToolInvocation {
            context: None,
            name: crate::HASKELL_TOOL.into(),
            arguments: ToolArguments::Raw(
                concat!(
                    "if capturedValue + 1 == (42 :: Int) ",
                    "then (pure () :: Eff '[] ()) ",
                    "else Tidepool.Effects.error \"reader lost the original checkpoint value 41\""
                )
                .into(),
            ),
        }),
    )
    .await
    .expect("checkpoint notebook request bounded")
    .expect("checkpoint notebook executes the original-value assertion")
    .into_json()
    .expect("notebook receipt");
    assert_committed(&reply);
    let [item] = reply["items"].as_array().expect("item receipts").as_slice() else {
        panic!("one original-value assertion receipt: {reply:?}");
    };
    assert_eq!(item["status"], "committed", "{reply:?}");
}

async fn stop_reader(child: Box<LocalResidentInstallation>) {
    let stopped = child
        .actor
        .shutdown_with_cleanup(ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "captured reader done".into(),
            diagnostic: None,
        })
        .await
        .expect("reader retirement");
    assert!(stopped.cleanup.is_confirmed(), "{:?}", stopped.cleanup);
}

#[tokio::test]
async fn two_checkpoint_children_remint_after_workspace_wait_token_release_and_issuer_failure() {
    let mut fixture = CaptureFixture::new(184, 0).await;
    let issuer = fixture.parent("checkpoint-issuer").await;
    let (token, scope) = fixture.checkpoint(&issuer, None).await;
    let first_launcher = fixture.parent("first-launcher").await;
    let second_launcher = fixture.parent("second-launcher").await;
    let observer = fixture.parent("checkout-observer").await;
    let mut calls = FuturesUnordered::new();
    for (label, launcher) in [("first", first_launcher), ("second", second_launcher)] {
        // Each caller has one pending cell, so their publication bases remain
        // independent while both children wait on workspace preparation.
        assert_committed(
            &run_host_cell(launcher.clone(), "let capturedValue = 900 :: Int".into()).await,
        );
        calls.push(tokio::spawn(run_host_cell_with_context(
            launcher,
            reader_source(&token, label, "Core.ActorOwned"),
            Some(exomonad_tool::ToolInvocationContext::external(
                "capture-fixture".into(),
                label.into(),
                "haskell".into(),
                None,
                None,
            )),
        )));
    }
    let first_workspace = await_launch_progress(
        "first workspace preparation",
        fixture.workspace_wait(),
        calls.next(),
    )
    .await;
    let second_workspace = await_launch_progress(
        "second workspace preparation",
        fixture.workspace_wait(),
        calls.next(),
    )
    .await;
    assert_ne!(first_workspace, second_workspace);
    assert!(calls.iter().all(|call| !call.is_finished()));
    assert_committed(&run_host_cell(observer, "pure (42 :: Int)".into()).await);
    assert!(calls.iter().all(|call| !call.is_finished()));
    fixture.release_checkpoint(&token, scope).await;
    let stopped = issuer
        .shutdown_with_cleanup(ActorTerminal {
            kind: ActorExitKind::Failed,
            summary: "issuer failed after admission".into(),
            diagnostic: None,
        })
        .await
        .expect("issuer failure");
    assert!(stopped.cleanup.is_confirmed(), "{:?}", stopped.cleanup);
    assert_eq!(issuer.terminal().wait().await.kind, ActorExitKind::Failed);
    fixture.workspaces.release.add_permits(2);
    let mut children = Vec::new();
    let mut completed_calls = 0;
    // Readiness can arrive in either order. A failed launch caller or matching
    // child retirement must report its cause instead of consuming the wait bound.
    tokio::time::timeout(std::time::Duration::from_secs(240), async {
        while children.len() < 2 {
            tokio::select! {
                biased;
                child = fixture.child_matching(&["first", "second"]) => {
                    children.push(child);
                }
                outcome = calls.next(), if !calls.is_empty() => {
                    let reply = outcome
                        .expect("pending launch caller")
                        .expect("launch caller failed before child readiness");
                    assert_committed(&reply);
                    completed_calls += 1;
                }
            }
        }
    })
    .await
    .expect("both independently admitted children become ready");
    while let Some(outcome) = calls.next().await {
        assert_committed(&outcome.expect("launch caller"));
        completed_calls += 1;
    }
    assert_eq!(
        completed_calls, 2,
        "both launch callers settle successfully"
    );
    assert_ne!(children[0].actor.identity(), children[1].actor.identity());
    for child in &children {
        assert_captured_reader(child).await;
    }
    for child in children {
        stop_reader(child).await;
    }
    fixture.finish().await;
}

#[tokio::test]
async fn two_captured_readers_reply_before_parent_failure_and_survive_final_checkpoint_release() {
    let mut fixture = CaptureFixture::new(185, 2).await;
    let parent = fixture.parent("private-capture-parent").await;
    let (token, scope) = fixture.checkpoint(&parent, None).await;
    let source = reader_steps(
        &token,
        &[
            ("first", "Core.ActorOwned"),
            ("second", "Core.ActorOwned"),
            ("failure-barrier", "Core.ActorOwned"),
        ],
    );
    let client = crate::resident_tools::ResidentToolClient::local(parent.clone());
    let mut call = tokio::spawn(async move {
        client
            .dispatch_workbench(WorkbenchRequest::from_cell_input(&source), None)
            .await
    });
    let first = await_launch_progress(
        "first child installation",
        fixture.child("first"),
        &mut call,
    )
    .await;
    let second = await_launch_progress(
        "second child installation",
        fixture.child("second"),
        &mut call,
    )
    .await;
    assert_ne!(first.actor.identity(), second.actor.identity());
    for child in [&first, &second] {
        assert_captured_reader(child).await;
        assert!(
            !call.is_finished(),
            "reader replies precede the parent cell failure"
        );
    }
    for _ in 0..3 {
        fixture.workspace_wait().await;
    }
    assert!(!call.is_finished());
    fixture
        .workspaces
        .reject
        .store(true, std::sync::atomic::Ordering::SeqCst);
    fixture.workspaces.release.add_permits(1);
    let failure = tokio::time::timeout(std::time::Duration::from_secs(30), call)
        .await
        .expect("workspace refusal settles caller")
        .expect("caller task")
        .expect_err("controlled workspace refusal fails the cell");
    assert!(
        format!("{failure:?}").contains("controlled parent continuation failure"),
        "{failure:?}"
    );
    assert!(parent.terminal().get().is_none());
    fixture
        .forest
        .environment
        .actor_admissions
        .checkpoint(
            &fixture
                .forest
                .environment
                .actor_admissions
                .parse_checkpoint_token(&token)
                .unwrap(),
            fixture.session,
        )
        .expect("completed capture survives cell failure");
    for child in [&first, &second] {
        assert_captured_reader(child).await;
    }
    fixture
        .workspaces
        .reject
        .store(false, std::sync::atomic::Ordering::SeqCst);
    fixture.workspaces.release.add_permits(1);
    let mut reuse = tokio::spawn(run_host_cell(
        parent.clone(),
        reader_source(&token, "reused", "Core.ActorOwned"),
    ));
    let reused = await_launch_progress(
        "reused child installation",
        fixture.child("reused"),
        &mut reuse,
    )
    .await;
    assert_committed(&reuse.await.unwrap());
    fixture.release_checkpoint(&token, scope).await;
    for child in [&first, &second, &reused] {
        assert_captured_reader(child).await;
    }
    stop_reader(first).await;
    assert_captured_reader(&second).await;
    stop_reader(second).await;
    assert_captured_reader(&reused).await;
    stop_reader(reused).await;
    fixture.finish().await;
}

#[tokio::test]
async fn partial_idle_spawn_failure_cleans_invocation_child_and_preserves_capture() {
    let mut fixture = CaptureFixture::new(186, 1).await;
    let parent = fixture.parent("partial-capture-parent").await;
    let (token, scope) = fixture.checkpoint(&parent, None).await;
    let mut launch = tokio::spawn(run_host_cell(
        parent.clone(),
        reader_source(&token, "survivor", "Core.ActorOwned"),
    ));
    let survivor = await_launch_progress(
        "surviving child installation",
        fixture.child("survivor"),
        &mut launch,
    )
    .await;
    assert_committed(&launch.await.unwrap());
    fixture.workspace_wait().await;
    assert_captured_reader(&survivor).await;
    fixture.workspaces.release.add_permits(1);
    let source = reader_steps(
        &token,
        &[
            ("partial-first", "Core.InvocationOwned"),
            ("partial-second", "Core.InvocationOwned"),
        ],
    );
    let client = crate::resident_tools::ResidentToolClient::local(parent.clone());
    let mut call = tokio::spawn(async move {
        client
            .dispatch_workbench(WorkbenchRequest::from_cell_input(&source), None)
            .await
    });
    let first = await_launch_progress(
        "partial child installation",
        fixture.child("partial-first"),
        &mut call,
    )
    .await;
    fixture.workspace_wait().await;
    fixture.workspace_wait().await;
    assert!(!call.is_finished());
    assert!(first.actor.terminal().get().is_none());
    assert_captured_reader(&first).await;
    fixture
        .workspaces
        .reject
        .store(true, std::sync::atomic::Ordering::SeqCst);
    fixture.workspaces.release.add_permits(1);
    let failure = tokio::time::timeout(std::time::Duration::from_secs(30), call)
        .await
        .expect("second independent refusal settles caller")
        .unwrap()
        .expect_err("second independent start refuses");
    assert!(
        format!("{failure:?}").contains("controlled parent continuation failure"),
        "{failure:?}"
    );
    assert!(parent.terminal().get().is_none());
    assert_eq!(
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            first.actor.terminal().wait(),
        )
        .await
        .expect("invocation child actually retires")
        .kind,
        ActorExitKind::Cancelled
    );
    let cleanup = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let Some(cleanup) = first.actor.terminal().cleanup() {
                break cleanup;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("invocation child cleanup retained");
    assert!(cleanup.is_confirmed(), "{cleanup:?}");
    fixture
        .forest
        .environment
        .actor_admissions
        .checkpoint(
            &fixture
                .forest
                .environment
                .actor_admissions
                .parse_checkpoint_token(&token)
                .unwrap(),
            fixture.session,
        )
        .expect("completed capture remains admitted");
    assert_captured_reader(&survivor).await;
    fixture
        .workspaces
        .reject
        .store(false, std::sync::atomic::Ordering::SeqCst);
    fixture.workspaces.release.add_permits(1);
    let mut reuse = tokio::spawn(run_host_cell(
        parent.clone(),
        reader_source(&token, "fresh-reader", "Core.ActorOwned"),
    ));
    let fresh = await_launch_progress(
        "fresh reader installation",
        fixture.child("fresh-reader"),
        &mut reuse,
    )
    .await;
    assert_committed(&reuse.await.unwrap());
    assert_ne!(fresh.actor.identity(), first.actor.identity());
    fixture.release_checkpoint(&token, scope).await;
    assert_captured_reader(&survivor).await;
    assert_captured_reader(&fresh).await;
    stop_reader(survivor).await;
    assert_captured_reader(&fresh).await;
    stop_reader(fresh).await;
    fixture.finish().await;
}

#[tokio::test]
async fn forged_spec_metadata_cannot_bypass_actual_installation_and_retains_cleanup() {
    let mut fixture = CaptureFixture::new(188, 1).await;
    let parent = fixture.parent("forged-spec-parent").await;
    let (token, scope) = fixture.checkpoint(&parent, None).await;
    let source =
        include_str!("capture_workspace_forged_spec.hs").replace("CHECKPOINT_TOKEN", &token);
    let reply = run_host_cell(parent.clone(), source).await;
    assert_committed(&reply);
    // The authored continuation matches the actual typed failure and cleanup
    // constructors. Observe physical cleanup from the native lifecycle owner;
    // expression feedback may retain the diagnostic behind a binding handle.
    let (failed, terminal) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            match fixture
                .deployments
                .recv()
                .await
                .expect("deployment owner remains live")
            {
                LocalResidentDeployment::Retired { actor, terminal }
                    if actor != parent.identity() =>
                {
                    break (actor, terminal)
                }
                LocalResidentDeployment::PolicyInstalled(child) => panic!(
                    "invalid installer published a tool policy for {}",
                    child.actor.identity()
                ),
                _ => {}
            }
        }
    })
    .await
    .expect("failed child retires");
    assert_eq!(terminal.kind, ActorExitKind::Failed);
    let lifecycle = fixture
        .forest
        .environment
        .actors
        .lock()
        .get(&failed)
        .expect("failed child retains its native lifecycle record")
        .lifecycle
        .clone();
    let cleanup = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let Some(cleanup) = lifecycle.retained_terminal().cleanup() {
                break cleanup;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("failed child retains its cleanup receipt");
    assert!(cleanup.is_confirmed(), "{cleanup:?}");
    eprintln!("failed installer actor={failed} terminal={terminal:?} cleanup={cleanup:?}");
    fixture.workspace_wait().await;
    assert!(
        fixture.entered.try_recv().is_err(),
        "one attempted workspace attachment"
    );
    assert!(parent.terminal().get().is_none());
    fixture.release_checkpoint(&token, scope).await;
    fixture.finish().await;
}

struct EmptyRetainedSource;
impl crate::RetainedSourceLayer for EmptyRetainedSource {
    fn catalog_selection(&self) -> tidepool_toolchain::toolchain::CatalogSelection {
        tidepool_toolchain::toolchain::CatalogSelection::Acquired(None)
    }

    fn identities(&self) -> &[String] {
        &[]
    }
    fn include_paths(&self) -> &[std::path::PathBuf] {
        &[]
    }
}

#[tokio::test]
async fn checkpoint_issuer_source_authority_is_checked_before_workspace_effects() {
    let mut fixture = CaptureFixture::new(187, 1).await;
    let parent = fixture.parent("source-authority-parent").await;
    // The launcher keeps the real boot source owner. The checkpoint alone
    // carries another issuer, which must refuse before workspace effects.
    let foreign = crate::SourceLayerIssuer::default().issue(Arc::new(EmptyRetainedSource));
    assert!(fixture
        .forest
        .environment
        .source_layers
        .as_ref()
        .unwrap()
        .validate_source_authority(&foreign)
        .is_err());
    let (token, scope) = fixture.checkpoint(&parent, Some(foreign)).await;
    let failure = tokio::time::timeout(
        std::time::Duration::from_secs(240),
        crate::resident_tools::ResidentToolClient::local(parent).dispatch_workbench(
            WorkbenchRequest::from_cell_input(&reader_source(
                &token,
                "foreign-source-reader",
                "Core.ActorOwned",
            )),
            None,
        ),
    )
    .await
    .expect("checkpoint source refusal settles without child readiness")
    .expect_err("foreign checkpoint source refuses this launch");
    assert!(
        matches!(
            &failure,
            crate::resident_tools::ResidentToolError::Invocation(
                KernelInvocationFailure::Workbench(crate::KernelWorkbenchFailure {
                    execution_failure_kind: Some(
                        tidepool_runtime::session::PreparedFailureKind::Language
                    ),
                    ..
                })
            )
        ),
        "{failure:?}"
    );
    assert!(
        matches!(
            fixture.entered.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ),
        "workspace preparation must not run before checkpoint source authentication"
    );
    assert_eq!(fixture.workspaces.release.available_permits(), 1);
    fixture.release_checkpoint(&token, scope).await;
    fixture.finish().await;
}

#[tokio::test]
async fn supplied_child_publication_has_executor_admission_before_consumer_acknowledges() {
    let mut fixture = CaptureFixture::new(194, 1).await;
    let parent = fixture.parent("publication-ready-parent").await;
    let (token, scope) = fixture.checkpoint(&parent, None).await;
    let gate = InstallationGateGuard::new(fixture.session, true);
    let mut call = tokio::spawn(run_host_cell(
        parent,
        reader_source(&token, "publication-ready", "Core.ActorOwned"),
    ));
    let _kernel = await_launch_progress("publication gate", gate.reached(), &mut call).await;
    // The publisher remains suspended. In the old inline pre_start path the
    // actual lifecycle is still Starting here and refuses this exact operation.
    let child = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let LocalResidentDeployment::PolicyInstalled(child) =
                fixture.deployments.recv().await.expect("deployment owner")
            {
                break child;
            }
        }
    })
    .await
    .expect("real child installation");
    assert_eq!(child.label, "publication-ready");
    let admission = child.actor.admit_transaction().await;
    let admitted = admission.is_ok();
    let diagnostic = format!("{:?}", admission.as_ref().err());
    drop(admission);
    child
        .spawn_admission
        .as_ref()
        .expect("actual spawn admission")
        .acknowledge(child.actor.identity())
        .expect("successful attachment acknowledgement");
    drop(gate);
    let reply = call.await.expect("spawn caller task");
    assert_committed(&reply);
    assert_captured_reader(&child).await;
    stop_reader(child).await;
    fixture.release_checkpoint(&token, scope).await;
    fixture.finish().await;
    assert!(
        admitted,
        "published child must admit the consumer transaction: {diagnostic}"
    );
}

#[tokio::test]
async fn supplied_child_cancelled_before_publication_preserves_first_terminal_and_cleanup() {
    let mut fixture = CaptureFixture::new(195, 1).await;
    let parent = fixture.parent("publication-cancel-parent").await;
    let (token, scope) = fixture.checkpoint(&parent, None).await;
    let gate = InstallationGateGuard::new(fixture.session, false);
    let parent_id = parent.identity();
    let source = reader_source(&token, "publication-cancel", "Core.ActorOwned");
    let mut call = tokio::spawn(async move {
        let client = crate::resident_tools::ResidentToolClient::local(parent);
        client
            .dispatch_prepared_workbench(
                crate::ActorWorkbenchInvocation::unbound(WorkbenchRequest::from_cell_input(
                    &source,
                )),
                client.issue_workbench_call(None),
            )
            .await
    });
    let kernel = await_launch_progress("cancellation gate", gate.reached(), &mut call).await;
    let retained = kernel.retained_exit();
    let first = ActorTerminal::new(ActorExitKind::Cancelled, "cancel before child publication");
    assert_eq!(retained.request_shutdown(first.clone()), first);
    assert_eq!(
        retained.request_shutdown(ActorTerminal::new(ActorExitKind::Failed, "later failure")),
        first
    );
    drop(gate);
    let terminal = tokio::time::timeout(std::time::Duration::from_secs(30), retained.wait())
        .await
        .expect("cancelled bootstrap retires");
    assert_eq!(terminal, first);
    let reply = call.await.expect("failed spawn caller task");
    let (retired, observed) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            match fixture.deployments.recv().await.expect("deployment owner") {
                LocalResidentDeployment::PolicyInstalled(child) => {
                    panic!("cancelled child published {}", child.actor.identity())
                }
                LocalResidentDeployment::Retired { actor, terminal }
                    if actor == kernel.identity() =>
                {
                    break (actor, terminal)
                }
                _ => {}
            }
        }
    })
    .await
    .expect("cancelled child retirement event");
    assert_eq!(retired, kernel.identity());
    assert_eq!(observed, first);
    assert!(retained
        .cleanup()
        .expect("actual cleanup receipt")
        .is_confirmed());
    fixture.release_checkpoint(&token, scope).await;
    fixture.finish().await;
    let Err(crate::resident_tools::ResidentToolError::Invocation(
        KernelInvocationFailure::Workbench(failure),
    )) = reply
    else {
        panic!("cancelled spawn must fail the parent notebook: {reply:?}");
    };
    assert_eq!(failure.actor, parent_id);
    assert_eq!(
        failure.point,
        tidepool_runtime::session::WorkbenchFailurePoint::InputUnit { index: 0 }
    );
    assert_eq!(failure.total, 1);
    assert_eq!(failure.receipts.len(), 1, "{failure:?}");
    assert_eq!(
        failure.receipts[0].status,
        WorkbenchItemStatus::Rejected,
        "{failure:?}"
    );
    assert_eq!(failure.receipts[0].operations.len(), 1, "{failure:?}");
    assert_eq!(
        failure.receipts[0].operations[0].disposition,
        tidepool_runtime::session::WorkbenchOperationDisposition::Committed,
        "{failure:?}"
    );
    assert!(
        matches!(
            failure.publication,
            Some(
                tidepool_runtime::session::WorkbenchPublicationOutcome::NotPublished {
                    reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Failed,
                }
            )
        ),
        "{failure:?}"
    );
}
