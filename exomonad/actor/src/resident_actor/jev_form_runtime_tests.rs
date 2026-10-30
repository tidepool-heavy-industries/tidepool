//! Production Form and Jev boundaries retain original typed action closures.
//! The response was encoded by upstream Proto.stub from the prepared request;
//! see jev_form_runtime_request.json and upstream Jev revision 2883fdc38cc7.
use super::*;
use crate::{FormHost, FormPublication, JevBackend, JevCallFailure};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tidepool_bridge_effects::{FormAttempt, FormAttemptId, FormCause, FormTransition};
use tidepool_runtime::session::{insert_preamble_imports, ModuleEnv, SessionLib};
use tidepool_testing::eval_harness;

mod composed;
mod recording;

struct MountedForm {
    actor: ActorRef,
    descriptor: serde_json::Value,
    committed: bool,
}

#[derive(Clone, Copy, Debug)]
enum AuthoredCase {
    Success,
    Doubt,
    Missing,
}

#[derive(Default)]
struct HostState {
    waiting_for_submission: bool,
    authored: Option<AuthoredCase>,
    forms: BTreeMap<String, MountedForm>,
    committed: Vec<String>,
    views: Vec<serde_json::Value>,
}

#[derive(Default)]
struct Host(Mutex<HostState>, Arc<tokio::sync::Notify>);

impl FormHost for Host {
    fn changed(&self) -> futures_util::future::BoxFuture<'static, Result<(), FormCause>> {
        let mut changed = Box::pin(self.1.clone().notified_owned());
        changed.as_mut().enable();
        Box::pin(async move {
            changed.await;
            Ok(())
        })
    }

    fn open(
        &self,
        publication: &FormPublication,
        mount: &str,
        descriptor: &serde_json::Value,
    ) -> Result<(), FormCause> {
        assert_eq!(descriptor["version"], 1);
        let _ = control(&descriptor["root"]);
        assert!(self
            .0
            .lock()
            .forms
            .insert(
                mount.into(),
                MountedForm {
                    actor: publication.actor,
                    descriptor: descriptor.clone(),
                    committed: false,
                }
            )
            .is_none());
        Ok(())
    }

    fn attempt(&self, actor: ActorRef, mount: &str) -> Result<Option<FormAttempt>, FormCause> {
        let state = self.0.lock();
        let form = state.forms.get(mount).expect("actual mounted form");
        assert_eq!(form.actor, actor);
        assert!(!form.committed, "settled forms must not be awaited again");
        if state.waiting_for_submission {
            return Ok(None);
        }
        // Draft identities come from the production descriptor, rather than
        // duplicating Form's occurrence-ID encoding in the scripted host.
        let root = control(&form.descriptor["root"]);
        let field = root["id"].as_str().expect("actual control occurrence ID");
        let value = match root["kind"].as_str().unwrap() {
            "choice" => root["options"][0]["id"].clone(),
            "text" if state.committed.is_empty() => serde_json::json!("A delivery"),
            "text" if matches!(state.authored, Some(AuthoredCase::Missing)) => {
                serde_json::json!("Tomorrow, budget 8")
            }
            "text" => serde_json::json!("Retained note"),
            other => panic!("unexpected authored control {other}"),
        };
        let draft = serde_json::Value::Object(serde_json::Map::from_iter([(field.into(), value)]));
        Ok(Some(FormAttempt::FormSubmitted(
            FormAttemptId::FormAttemptToken(format!("{mount}:attempt")),
            draft,
        )))
    }

    fn reject(
        &self,
        _: ActorRef,
        _: &str,
        _: &str,
        _: &serde_json::Value,
    ) -> Result<FormTransition, FormCause> {
        panic!("descriptor-derived first option must pass the real Form decoder")
    }

    fn commit(
        &self,
        actor: ActorRef,
        mount: &str,
        attempt: &str,
        presentation: &serde_json::Value,
    ) -> Result<FormTransition, FormCause> {
        assert_eq!(attempt, format!("{mount}:attempt"));
        assert!(
            presentation.is_object(),
            "committed answer has a rich presentation"
        );
        let mut state = self.0.lock();
        let form = state.forms.get_mut(mount).expect("actual mounted form");
        assert_eq!(form.actor, actor);
        assert!(!form.committed, "each native form commits once");
        form.committed = true;
        let label = control(&form.descriptor["root"])["label"]
            .as_str()
            .unwrap()
            .to_owned();
        state.committed.push(label);
        Ok(FormTransition::FormApplied)
    }

    fn close(&self, _: ActorRef, _: &str) -> Result<(), FormCause> {
        panic!("successful form answers must stay in history")
    }

    fn display(
        &self,
        _: &FormPublication,
        _: u64,
        view: &serde_json::Value,
    ) -> Result<(), FormCause> {
        self.0.lock().views.push(view.clone());
        Ok(())
    }
}

// Only active scalar controls are submitted. IDs always come from the
// production descriptor, including controls nested under presentation groups.
fn control(root: &serde_json::Value) -> &serde_json::Value {
    optional_control(root).expect("authored question contains one active control")
}
fn optional_control(root: &serde_json::Value) -> Option<&serde_json::Value> {
    match root["kind"].as_str().expect("form node kind") {
        "pure" | "view" => None,
        "text" | "choice" => Some(root),
        "group" => {
            let controls = root["children"]
                .as_array()
                .expect("group children")
                .iter()
                .filter_map(optional_control)
                .collect::<Vec<_>>();
            assert!(
                controls.len() <= 1,
                "authored questions have one independent control"
            );
            controls.first().copied()
        }
        other => panic!("unsupported authored form node {other}"),
    }
}

struct Jev {
    requests: Mutex<Vec<serde_json::Value>>,
    failure: bool,
    authored: Option<AuthoredCase>,
}

impl JevBackend for Jev {
    fn ask(
        &self,
        request: String,
    ) -> futures_util::future::BoxFuture<'_, Result<String, JevCallFailure>> {
        let request: serde_json::Value =
            serde_json::from_str(&request).expect("production Jev request encoder emits JSON");
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("jev_form_runtime_request.json")).unwrap();
        let question_key = if self.authored.is_some() {
            assert_eq!(request["model"], "jev-latest");
            assert_eq!(
                request["state"],
                serde_json::json!({"criteria":"A delivery"})
            );
            let questions = request["questions"]
                .as_object()
                .expect("authored query emits a question map");
            assert_eq!(questions.len(), 1, "one authored route observation");
            let (key, question) = questions.iter().next().unwrap();
            assert_eq!(key, "0.route", "query occurrence qualifies the route key");
            assert_eq!(question["type"], "choice");
            let criteria = question["criteria"]
                .as_object()
                .expect("route choice retains its semantic criteria");
            assert_eq!(
                criteria.keys().map(String::as_str).collect::<Vec<_>>(),
                ["economy", "express", "missing"]
            );
            key.clone()
        } else {
            assert_eq!(
                request, expected,
                "prepared request preserves exact wire contract"
            );
            "route".to_owned()
        };
        self.requests.lock().push(request);
        let response = if self.failure {
            Err(JevCallFailure::JevCircuitOpen(503, 987))
        } else if let Some(case) = self.authored {
            // A deterministic provider fixture in the documented response
            // protocol, decoded by the actual native JSON/Response anchors.
            let (selected, confidence, probabilities) = match case {
                AuthoredCase::Success => (
                    "express",
                    0.9,
                    serde_json::json!({"express":0.8,"economy":0.15,"missing":0.05}),
                ),
                AuthoredCase::Doubt => (
                    "express",
                    0.4,
                    serde_json::json!({"express":0.8,"economy":0.15,"missing":0.05}),
                ),
                AuthoredCase::Missing => (
                    "missing",
                    0.9,
                    serde_json::json!({"express":0.1,"economy":0.1,"missing":0.8}),
                ),
            };
            Ok(serde_json::json!({"answers":{question_key:{"type":"choice","choice":selected,"confidence":confidence,"probabilities":probabilities}},"model":"authored-fixture","usage":{"input_tokens":0,"output_tokens":0}}).to_string())
        } else {
            Ok(include_str!("jev_form_runtime_response.json").to_owned())
        };
        Box::pin(async move { response })
    }
}

struct Fixture {
    _directory: Arc<tempfile::TempDir>,
    forest: ResidentForest<frunk::HNil, tidepool_mcp::CapturedOutput>,
    host: Arc<Host>,
    jev: Arc<Jev>,
}

impl Fixture {
    async fn new(case: u64, failure: bool) -> Self {
        Self::configured(case, failure, None).await
    }
    async fn configured(case: u64, failure: bool, authored: Option<AuthoredCase>) -> Self {
        eval_harness::require_extract();
        let declarations = vec![
            tidepool_mcp::console_decl(),
            tidepool_mcp::askuser_decl(),
            tidepool_mcp::jev_decl(),
        ];
        let effects =
            tidepool_mcp::ensure_effects_module(&declarations).expect("declared effect module");
        let mut include = crate::resident_workbench::request_tests::fixture_include_roots(&effects);
        let jev_sources = std::env::var_os("TIDEPOOL_JEV_SOURCE_DIR")
            .expect("owning native test action must declare pinned Jev sources");
        let core = PathBuf::from(jev_sources)
            .join("core")
            .canonicalize()
            .expect("pinned Core source root");
        assert!(core.join("Jev/Core.hs").is_file());
        include.push(core);
        let workspace = PathBuf::from(
            std::env::var_os("TIDEPOOL_JEV_WORKSPACE_DIR")
                .expect("owning native action must declare the public Jev workspace sources"),
        )
        .canonicalize()
        .expect("declared Jev workspace root");
        assert!(workspace.join("Jev/Operators.hs").is_file());
        include.push(workspace);
        let mut preamble = tidepool_mcp::build_notebook_preamble(&declarations, false);
        for import in [
            "qualified Jev.Operators as J",
            "qualified Jev.Recording as Recording",
            "qualified Tidepool.Form as F",
            "qualified Tidepool.View as V",
            "Data.List.NonEmpty (NonEmpty(..))",
            "Control.Monad (foldM, forM_)",
            "Tidepool.Inspection.Display (Display(..))",
            "Tidepool.Inspection.Tree (DisplayTree(..))",
            "qualified Fixture.JevFormWorkflow as Workflow",
            "qualified Examples.JevComposedWorkflow as Composed",
            "qualified Jev.Recording as Recording",
        ] {
            preamble = insert_preamble_imports(&preamble, import);
        }
        let directory = Arc::new(tempfile::tempdir().expect("session source directory"));
        // Compile the owned workflow fixture from the native target's immutable
        // source input; shared examples have their own namespace.
        let examples = directory.path().join("Fixture");
        std::fs::create_dir(&examples).unwrap();
        std::fs::write(
            examples.join("JevFormWorkflow.hs"),
            include_str!("../../../../bridge/haskell/test-model-turn/Fixture/JevFormWorkflow.hs"),
        )
        .unwrap();
        include.insert(0, directory.path().to_path_buf());
        let session = tidepool_repr::SessionId(u64::from(std::process::id()) * 10_000 + case);
        let lib = SessionLib::open(session, directory.path(), ModuleEnv::standalone_default())
            .expect("session declaration environment")
            .with_validation_include(include.clone());
        let machine = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let source = ActorWorkbenchSource::new(preamble, include);
        let (_, layers) = test_forest::captured_boot_source(&source, directory.clone());
        let (mut forest, _deployments) =
            ResidentForest::new(source, session, machine, None, crate::Incarnation::FIRST)
                .await
                .expect("actual run-control owner");
        forest.set_source_layers(layers);
        let host = Arc::new(Host(
            Mutex::new(HostState {
                authored,
                ..HostState::default()
            }),
            Arc::new(tokio::sync::Notify::new()),
        ));
        let jev = Arc::new(Jev {
            requests: Mutex::new(Vec::new()),
            failure,
            authored,
        });
        forest.set_jev_backend(jev.clone());
        Self {
            _directory: directory,
            forest: forest.with_form_host(host.clone()),
            host,
            jev,
        }
    }

    async fn execute(&self, source: &str) {
        let actor = self
            .forest
            .new_workbench(
                "jev-form-native-fixture".into(),
                crate::ActorCapabilities::default().with_effect_keys(vec![
                    crate::ActorEffectKey::Console,
                    crate::ActorEffectKey::AskUser,
                    crate::ActorEffectKey::Jev,
                ]),
            )
            .await
            .expect("native actor admission");
        let context = self
            .forest
            .directory
            .session_context(actor.identity())
            .await
            .expect("actual actor directory")
            .expect("admitted actor context");
        let source_lease = context
            .source_dependency()
            .source_lease()
            .expect("workbench issuer adopted its final canonical source scope");
        assert_eq!(source_lease.scope(), context.placement.lexical_scope);
        source_lease
            .validate_lexical_issuer()
            .expect("actual workbench source issuer remains live");
        let (reply, receive) = tokio::sync::oneshot::channel();
        actor
            .address()
            .send_message(KernelMessage::Workbench {
                invocation: crate::ActorWorkbenchInvocation::unbound(
                    WorkbenchRequest::from_cell_input(source),
                ),
                control: None,
                reply: reply.into(),
            })
            .expect("actual native workbench admission");
        let response = tokio::time::timeout(Duration::from_secs(300), receive)
            .await
            .expect("bounded native Jev/Form fixture")
            .expect("resident settlement")
            .expect("compiled native fixture");
        assert_eq!(
            response.status,
            WorkbenchRunStatus::Committed,
            "{response:?}"
        );
        assert_eq!(
            response.items.last().map(|item| item.output.trim()),
            Some("True"),
            "{response:?}"
        );
        assert!(
            self.forest
                .environment
                .form_registry
                .lock()
                .values()
                .all(|form| form.upgrade().is_none()),
            "settled native frame releases all retained form decoders"
        );
    }

    async fn finish(self) {
        assert!(self
            .forest
            .shutdown()
            .await
            .iter()
            .all(crate::ForestRootShutdown::is_confirmed));
    }
}

#[tokio::test]
async fn compiled_form_choice_preserves_prepared_jev_decoder_and_selected_action() {
    let fixture = Fixture::new(752, false).await;
    fixture
        .execute(include_str!("jev_form_runtime_success.hs"))
        .await;
    assert_eq!(fixture.jev.requests.lock().len(), 1);
    {
        let state = fixture.host.0.lock();
        assert_eq!(state.committed, ["Prepared plan", "Selected follow-up"]);
        assert_eq!(
            state.views.len(),
            1,
            "only the selected action emits a view"
        );
        let view = state.views[0].to_string();
        assert!(view.contains("original-quick"), "{view}");
        assert!(!view.contains("unselected"), "{view}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn compiled_form_wait_observation_belongs_to_interpreter_and_clears_on_resume() {
    let fixture = Fixture::new(757, false).await;
    fixture.host.0.lock().waiting_for_submission = true;
    let wait = {
        let execution = fixture.execute(include_str!("jev_form_runtime_success.hs"));
        tokio::pin!(execution);
        let wait = tokio::time::timeout(Duration::from_secs(300), async {
            loop {
                tokio::select! {
                    () = &mut execution => panic!("authored form must await a submission"),
                    () = tokio::time::sleep(Duration::from_millis(10)) => {},
                }
                let nodes = fixture
                    .forest
                    .inspect_host_graph()
                    .await
                    .expect("directory graph observation");
                if let Some((actor, wait)) = nodes.iter().find_map(|node| {
                    node.form_waits
                        .first()
                        .map(|wait| (node.actor, wait.clone()))
                }) {
                    let state = fixture.host.0.lock();
                    assert_eq!(state.forms[&wait.mount_id].actor, actor);
                    assert!(state.committed.is_empty());
                    drop(state);
                    assert!(wait.since_unix_ms > 0);
                    assert_eq!(
                        fixture
                            .forest
                            .inspect_host_graph()
                            .await
                            .expect("directory graph observation")
                            .iter()
                            .find(|node| node.actor == actor)
                            .unwrap()
                            .form_waits[0],
                        wait
                    );
                    break wait;
                }
            }
        })
        .await
        .expect("actual suspended native form");
        fixture.host.0.lock().waiting_for_submission = false;
        fixture.host.1.notify_waiters();
        execution.await;
        wait
    };
    assert!(fixture
        .forest
        .inspect_host_graph()
        .await
        .expect("directory graph observation")
        .iter()
        .all(|node| node.form_waits.is_empty()));
    assert!(fixture.host.0.lock().forms[&wait.mount_id].committed);
    fixture.finish().await;
}

#[tokio::test]
async fn compiled_form_jev_transport_refusal_preserves_cause_and_runs_no_action() {
    let fixture = Fixture::new(753, true).await;
    fixture
        .execute(include_str!("jev_form_runtime_failure.hs"))
        .await;
    assert_eq!(fixture.jev.requests.lock().len(), 1);
    {
        let state = fixture.host.0.lock();
        assert_eq!(state.committed, ["Prepared plan"]);
        assert_eq!(state.views.len(), 1);
        let view = state.views[0].to_string();
        assert!(view.contains("typed-circuit-open"), "{view}");
        assert!(!view.contains("unselected"), "{view}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn compiled_public_jev_response_histories_preserve_evidence_and_explicit_effect_counts() {
    let fixture = Fixture::new(754, false).await;
    fixture
        .execute(include_str!("jev_response_semantics.hs"))
        .await;
    // Forty-nine two-operation histories, plus the deliberate Execute/Run/Run
    // sequence: only explicit Execute operations issue provider requests.
    assert_eq!(fixture.jev.requests.lock().len(), 15);
    {
        let state = fixture.host.0.lock();
        assert!(
            state.forms.is_empty(),
            "inspection and actions do not ask for forms"
        );
        assert_eq!(
            state.views.len(),
            16,
            "only explicit Run operations execute actions"
        );
        assert!(state
            .views
            .iter()
            .all(|view| view.to_string().contains("selected-action")));
    }
    fixture.finish().await;
}

#[tokio::test]
async fn compiled_authored_jev_form_dialogue_retains_success_doubt_and_missing_information() {
    for (index, case) in [
        AuthoredCase::Success,
        AuthoredCase::Doubt,
        AuthoredCase::Missing,
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::configured(755 + index as u64, false, Some(case)).await;
        fixture
            .execute(include_str!("jev_authored_dialogue.hs"))
            .await;
        assert_eq!(
            fixture.jev.requests.lock().len(),
            1,
            "later inspection and policy reuse perform no requests: {case:?}"
        );
        {
            let state = fixture.host.0.lock();
            let expected_forms = if matches!(case, AuthoredCase::Doubt) {
                3
            } else {
                2
            };
            assert_eq!(
                state.committed.len(),
                expected_forms,
                "only explicit fallback adds a human question: {case:?}"
            );
            assert!(state.forms.values().all(|form| form.committed));
            assert_eq!(
                state.views.len(),
                2,
                "one retained response view and one final result: {case:?}"
            );
        }
        fixture.finish().await;
    }
}
