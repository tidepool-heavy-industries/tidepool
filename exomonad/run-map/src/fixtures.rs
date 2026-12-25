use exomonad_actor::{Backend, Model};
use exomonad_run_state::{
    decode_run_status,
    trace::{json_layer, CONTENT_TARGET},
    AgentInferenceDefaults, RunPhase, RunStatus,
};
use std::path::Path;
use tracing_subscriber::layer::SubscriberExt;

#[derive(Default, Clone)]
struct CapturedWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn test_agent_defaults() -> AgentInferenceDefaults {
    AgentInferenceDefaults {
        model: Model::for_backend(Backend::OpenAIPlan, "test-model"),
        reasoning: exomonad_actor::Reasoning::OpenAIReasoning(
            exomonad_actor::OpenAIReasoning::OpenAIMedium,
        ),
    }
}

// Read-only status data: this does not admit an actor or launch a provider.
pub(crate) fn run_status_fixture(
    run_id: &str,
    workspace: &Path,
    session: &str,
    phase: RunPhase,
) -> RunStatus {
    let status = RunStatus::new(run_id, workspace, session, test_agent_defaults(), phase);
    assert_eq!(
        decode_run_status(&serde_json::to_vec(&status).unwrap()).unwrap(),
        status,
    );
    status
}

// The real production formatter and scoped dispatcher supply run-map tests;
// input acquisition/formatting happens outside their decoder allocation window.
pub(crate) fn run_map_trace_action(action: impl FnOnce()) -> String {
    let trace = CapturedWriter::default();
    let subscriber = tracing_subscriber::registry().with(json_layer({
        let trace = trace.clone();
        move || trace.clone()
    }));
    tracing::subscriber::with_default(subscriber, action);
    let bytes = trace.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

pub(crate) fn run_map_trace_fixture(source: &str) -> String {
    run_map_trace_action(|| {
        let actor = tracing::info_span!("actor", actor = "3@1");
        let _actor = actor.enter();
        let cell = tracing::info_span!("cell", execution = "projection-execution");
        let _cell = cell.enter();
        tracing::info!(target: CONTENT_TARGET, source, "cell input unit source");
        tracing::info!(target: CONTENT_TARGET, status = "Committed", output = "42", "input unit receipt");
        tracing::info!(target: "exomonad_actor::resident_actor",
            actor = "3@1", target = "4@1", from_slot = true,
            reason = "λ notification", "actor notification sent");
    })
}
