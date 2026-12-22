//! Actual production HTTP/Engine/Store warm-cell measurement.

use super::*;
use harness::model::{CallId, ConversationIdentity, OperationId, RequestId};
use std::collections::{BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Seek};
use std::time::Instant;
use tokio::sync::oneshot;
use tracing_subscriber::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MeasurementProfile {
    Minimal,
    /// Attribute the host path with the same worker settings as latency runs.
    Host,
    Full,
}

impl MeasurementProfile {
    fn host_timings(self) -> bool {
        matches!(self, Self::Host | Self::Full)
    }

    pub(super) fn check_compiler_profile(self) {
        let expected = match self {
            Self::Minimal | Self::Host => "minimal",
            Self::Full => "full",
        };
        assert_eq!(
            std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").as_deref(),
            Ok(expected),
            "measurement belongs to its canonical trace family"
        );
    }
}

#[path = "m1_operation_timings.rs"]
mod operation_timings;
use operation_timings::OperationTimings;
pub(super) use operation_timings::TimingFile;

const WARM_UP: usize = 10;
const MEASURED: usize = 50;
const MAX_PENDING_PREPARATION: usize = 128;

#[derive(Clone, serde::Deserialize)]
pub(super) struct Workload {
    pub(super) workload: String,
    pub(super) source: String,
    pub(super) expected: String,
    pub(super) source_digest: String,
}

impl Workload {
    pub(super) fn retained_source(
        &self,
        store: &harness::store::Store,
        operation: &OperationId,
    ) -> String {
        let turns = store.replay_turns(&operation.request).unwrap();
        let mut calls = turns
            .iter()
            .flat_map(|turn| &turn.model_response.items)
            .filter_map(|item| item.tool_call().expect("valid stored tool call"))
            .filter(|call| call.call_id == operation.call);
        let call = calls
            .next()
            .expect("original request contains its issued call");
        assert!(
            calls.next().is_none(),
            "repeated call ID in original request"
        );
        assert_eq!(call.name, "haskell");
        let harness::item::ToolInput::Function(arguments) = call.input else {
            panic!("original operation {operation:?} did not issue a function call");
        };
        assert_eq!(
            arguments,
            json!({"source": self.source}),
            "wrong workload for {operation:?}"
        );
        arguments["source"].as_str().unwrap().to_owned()
    }
}

#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
)]
pub(super) struct CompilerInvocation {
    daemon_epoch: String,
    admission_id: u64,
    request_ordinal: u64,
    compile_request: String,
}

impl CompilerInvocation {
    fn key(&self) -> (String, u64, u64) {
        (
            self.daemon_epoch.clone(),
            self.admission_id,
            self.request_ordinal,
        )
    }

    pub(super) fn from_trace(row: &Value) -> Self {
        let request: Self =
            serde_json::from_value(row.clone()).expect("complete exact compiler invocation");
        request.validate();
        request
    }

    fn validate(&self) {
        assert!(
            self.admission_id > 0 && self.request_ordinal > 0,
            "one-based daemon invocation counters"
        );
        for (value, length) in [(&self.daemon_epoch, 64), (&self.compile_request, 16)] {
            assert!(
                value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "complete compiler invocation digests"
            );
        }
    }
}

#[derive(Default)]
struct CompilerAttribution {
    issued: HashMap<(String, String), OperationId>,
    executions: HashMap<String, OperationId>,
    requests: HashMap<OperationId, Vec<CompilerInvocation>>,
    owners: HashMap<(String, u64, u64), OperationId>,
    collect_timings: bool,
    timings: HashMap<OperationId, OperationTimings>,
}

#[derive(Clone, Default)]
pub(super) struct ClientRequests(Arc<Mutex<CompilerAttribution>>);

impl ClientRequests {
    pub(super) fn for_profile(profile: MeasurementProfile) -> Self {
        Self(Arc::new(Mutex::new(CompilerAttribution {
            collect_timings: profile.host_timings(),
            ..Default::default()
        })))
    }

    pub(super) fn issue_display(&self, operation: &OperationId, measured: bool) {
        self.issue(operation);
        let mut state = self.0.lock();
        if measured && state.collect_timings {
            state
                .timings
                .insert(operation.clone(), OperationTimings::default());
        }
    }

    pub(super) fn subscriber(
        &self,
        write_phase_log: bool,
    ) -> impl tracing::Subscriber + Send + Sync {
        let collect_timings = self.0.lock().collect_timings;
        let write_phase_log = collect_timings && write_phase_log;
        let logged_phase = |meta: &tracing::Metadata<'_>| {
            meta.target() == "exomonad_actor::workbench_phase"
                && *meta.level() <= tracing::Level::INFO
        };
        tracing_subscriber::registry()
            .with(self.clone())
            .with(write_phase_log.then(|| {
                tracing_subscriber::fmt::layer()
                    .with_test_writer()
                    .with_filter(tracing_subscriber::filter::filter_fn(logged_phase))
            }))
            // A blocking worker re-enters only its captured current span. Apply
            // the union of interests globally so the collector can walk that
            // span's registry parents, including through a formatter-only span.
            .with(tracing_subscriber::filter::filter_fn(move |meta| {
                if write_phase_log && logged_phase(meta) {
                    return true;
                }
                if collect_timings && operation_timings::is_compiler_phase(meta) {
                    return true;
                }
                let fields = meta.fields();
                match meta.target() {
                    "exomonad_actor::resident_actor" => {
                        meta.is_span()
                            && meta.name() == "cell"
                            && fields.field("execution").is_some()
                    }
                    "exomonad_actor::resident_tools" => {
                        meta.is_event()
                            && fields.field("turn_id").is_some()
                            && fields.field("context_call_id").is_some()
                            && fields.field("execution").is_some()
                    }
                    "tidepool_extract_cmd::endpoint" => {
                        meta.is_event()
                            && fields.field("admission_id").is_some()
                            && fields.field("request_ordinal").is_some()
                            && fields.field("compile_request").is_some()
                    }
                    "exomonad_harness::timing" if collect_timings => {
                        // InvocationTiming checks INFO/DEBUG interest before installing its scoped counters.
                        (!meta.is_span() && !meta.is_event())
                            || (meta.is_event()
                                && (fields.field("timing_kind").is_some()
                                    || (fields.field("output_certificate").is_some()
                                        && fields.field("compile_request").is_some())))
                    }
                    "exomonad_actor::workbench_phase" if collect_timings => {
                        meta.is_event()
                            && fields.field("phase").is_some()
                            && fields.field("step").is_none()
                    }
                    "tidepool_codegen::image_registry" if collect_timings => {
                        meta.is_event()
                            && fields.field("shared_wait_ns").is_some()
                            && fields.field("disposition").is_some()
                    }
                    _ => false,
                }
            }))
    }

    pub(super) fn issue(&self, operation: &OperationId) {
        let mut state = self.0.lock();
        assert!(
            state.issued.len() < 10_000,
            "bounded operation observations"
        );
        assert!(
            state
                .issued
                .insert(
                    (operation.request.0.clone(), operation.call.0.clone()),
                    operation.clone()
                )
                .is_none(),
            "exact operation issued once"
        );
    }

    pub(super) fn requests(&self, operation: &OperationId) -> Vec<CompilerInvocation> {
        self.0
            .lock()
            .requests
            .get(operation)
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Default)]
struct TraceFields(HashMap<String, String>);
impl tracing::field::Visit for TraceFields {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().into(), value.into());
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().into(), format!("{value:?}"));
    }
}

#[derive(Clone)]
struct CellExecution(String);

impl<S> tracing_subscriber::Layer<S> for ClientRequests
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if operation_timings::is_compiler_phase(event.metadata())
            || matches!(
                event.metadata().target(),
                "exomonad_harness::timing"
                    | "tidepool_codegen::image_registry"
                    | "exomonad_actor::workbench_phase"
            )
        {
            let execution = context.event_scope(event).and_then(|mut scope| {
                scope.find_map(|ancestor| ancestor.extensions().get::<CellExecution>().cloned())
            });
            if let Some(execution) = execution {
                let operation = {
                    let state = self.0.lock();
                    state
                        .executions
                        .get(&execution.0)
                        .filter(|op| state.timings.contains_key(*op))
                        .cloned()
                };
                if let Some(operation) = operation {
                    operation_timings::record(self, operation, &execution.0, event);
                }
            }
            return;
        }
        let mut fields = TraceFields::default();
        event.record(&mut fields);
        let message = fields.0.get("message").map(String::as_str);
        if message == Some("workbench cell dispatched to its actor") {
            let Some(request) = fields.0.get("turn_id") else {
                return;
            };
            let Some(call) = fields.0.get("context_call_id") else {
                return;
            };
            let mut state = self.0.lock();
            // Startup and non-model cells are outside the authored measurement set.
            let Some(operation) = state.issued.get(&(request.clone(), call.clone())).cloned()
            else {
                return;
            };
            let execution = fields
                .0
                .get("execution")
                .expect("actual dispatch execution identity");
            assert!(!execution.is_empty());
            assert!(
                !state.executions.contains_key(execution),
                "one dispatch per exact execution"
            );
            if state.timings.contains_key(&operation) {
                assert!(
                    !state
                        .executions
                        .values()
                        .any(|observed| observed == &operation),
                    "one execution per timed display"
                );
            }
            state.executions.insert(execution.clone(), operation);
            return;
        }
        if message != Some("compiler request identified")
            || event.metadata().target() != "tidepool_extract_cmd::endpoint"
            || fields.0.get("transport").map(String::as_str) != Some("daemon")
        {
            return;
        }
        let execution = context.event_scope(event).and_then(|mut scope| {
            scope.find_map(|ancestor| ancestor.extensions().get::<CellExecution>().cloned())
        });
        let Some(execution) = execution else { return };
        let mut state = self.0.lock();
        let Some(operation) = state.executions.get(&execution.0).cloned() else {
            return;
        };
        let request = CompilerInvocation {
            daemon_epoch: fields
                .0
                .get("daemon_epoch")
                .expect("actual daemon epoch")
                .clone(),
            admission_id: fields
                .0
                .get("admission_id")
                .expect("accepted daemon admission")
                .parse()
                .expect("numeric daemon admission"),
            request_ordinal: fields
                .0
                .get("request_ordinal")
                .expect("actual request ordinal")
                .parse()
                .expect("numeric request ordinal"),
            compile_request: fields
                .0
                .get("compile_request")
                .expect("compiler input digest")
                .clone(),
        };
        request.validate();
        assert!(
            !state.owners.contains_key(&request.key()),
            "exact compiler invocation already belongs to an operation"
        );
        assert!(
            state.requests.get(&operation).map_or(0, Vec::len) < 100,
            "bounded per-operation compiler observations"
        );
        if let Some(timing) = state.timings.get_mut(&operation) {
            timing.identified(&request);
        }
        state.owners.insert(request.key(), operation.clone());
        state.requests.entry(operation).or_default().push(request);
    }

    fn on_new_span(
        &self,
        attributes: &tracing::span::Attributes<'_>,
        id: &tracing::Id,
        context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if attributes.metadata().target() != "exomonad_actor::resident_actor"
            || attributes.metadata().name() != "cell"
        {
            return;
        }
        let mut fields = TraceFields::default();
        attributes.record(&mut fields);
        if let Some(execution) = fields.0.get("execution").filter(|value| !value.is_empty()) {
            context
                .span(id)
                .unwrap()
                .extensions_mut()
                .insert(CellExecution(execution.clone()));
        }
    }
}

pub(super) fn require_owned_daemon(startup: &Value) {
    assert_eq!(
        startup["daemon_pid"].as_u64().unwrap().to_string(),
        std::env::var("TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID")
            .expect("owned measurement daemon PID")
    );
    assert_eq!(
        startup["producer"].as_str().unwrap(),
        std::env::var("TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER")
            .expect("owned measurement daemon producer")
    );
    assert_eq!(
        startup["daemon_epoch"].as_str().unwrap(),
        std::env::var("TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH")
            .expect("actual owned ready epoch")
    );
}

struct PendingCell {
    sequence: usize,
    operation: OperationId,
    started: Instant,
}

struct DisplayedCell {
    pending: PendingCell,
    displayed: Instant,
    response: Value,
    release: oneshot::Sender<()>,
}

#[derive(Default)]
struct DisplayPhase {
    elapsed: Duration,
    operations: Vec<OperationId>,
}

/// Keep provider windows separate from the fixture's verification and placement
/// barriers. Concurrent cells form one wave from first issue to last display.
pub(super) struct HostedCampaign {
    started: Instant,
    last_display: Instant,
    setup_elapsed: Option<Duration>,
    pub(super) setup: Vec<OperationId>,
    seed: DisplayPhase,
    measured: DisplayPhase,
    pub(super) replies: Vec<OperationId>,
}

impl HostedCampaign {
    pub(super) fn start() -> Self {
        let started = Instant::now();
        Self {
            started,
            last_display: started,
            setup_elapsed: None,
            setup: Vec::new(),
            seed: DisplayPhase::default(),
            measured: DisplayPhase::default(),
            replies: Vec::new(),
        }
    }

    pub(super) fn wave<'a>(
        &mut self,
        measured: bool,
        first_issue: Instant,
        last_display: Instant,
        operations: impl Iterator<Item = &'a OperationId>,
    ) {
        assert!(self.last_display <= first_issue && first_issue <= last_display);
        self.setup_elapsed.get_or_insert(first_issue - self.started);
        self.last_display = last_display;
        let phase = if measured {
            assert!(!self.seed.operations.is_empty());
            &mut self.measured
        } else {
            assert!(self.measured.operations.is_empty());
            &mut self.seed
        };
        phase.elapsed += last_display - first_issue;
        phase.operations.extend(operations.cloned());
    }

    pub(super) fn report(
        self,
        clients: &ClientRequests,
        epoch: &str,
        runner: &str,
        arm: impl serde::Serialize,
        replies_started: Instant,
        stopping: Instant,
    ) {
        let stopped = Instant::now();
        assert!(self.last_display <= replies_started && replies_started <= stopping);
        assert!(!self.measured.operations.is_empty());
        let mut remaining = stopped - self.started;
        let mut seen = HashSet::new();
        let mut phase = |name: &str, elapsed: Duration, operations: Vec<OperationId>| {
            remaining -= elapsed;
            let operations = operations
                .into_iter()
                .map(|operation| {
                    assert!(seen.insert(operation.clone()));
                    let requests = clients.requests(&operation);
                    assert!(
                        !requests.is_empty(),
                        "no attributed compiler work for {operation:?}"
                    );
                    assert!(requests.iter().all(|request| request.daemon_epoch == epoch));
                    json!({"operation_id": operation, "compiler_requests": requests})
                })
                .collect::<Vec<_>>();
            json!({"phase": name, "elapsed_ns": elapsed.as_nanos(), "operations": operations})
        };
        // Operations belong to the phase that issued them. The launch operation
        // spans the children, and its own compiler requests retain its identity.
        let phases = [
            phase("setup", self.setup_elapsed.unwrap(), self.setup),
            phase("seed", self.seed.elapsed, self.seed.operations),
            phase("measured", self.measured.elapsed, self.measured.operations),
            phase("reply", stopping - replies_started, self.replies),
            phase("stop", stopped - stopping, Vec::new()),
        ];
        assert_eq!(seen.len(), clients.0.lock().issued.len());
        eprintln!(
            "hosted-campaign-phases {}",
            json!({
                "schema": 1, "runner_id": runner, "arm": arm, "daemon_epoch": epoch,
                "elapsed_ns": (stopped - self.started).as_nanos(),
                "between_waves_ns": remaining.as_nanos(), "phases": phases,
            })
        );
    }
}

enum Campaign {
    Catalog,
    Smoke,
    Messages,
    Bindings,
    MessagesAndBindings,
}

const CONTEXT_WIDTH: usize = 128;

fn history_message(index: usize) -> String {
    format!("resident-history-{index:03} {}", "context ".repeat(128))
}

pub(super) fn transaction_gc_diagnostic() -> bool {
    std::env::var("TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC").as_deref() == Ok("1")
}

struct WarmTransport {
    history_messages: usize,
    warmup: usize,
    workloads: Vec<Workload>,
    clients: ClientRequests,
    pending: Mutex<Option<PendingCell>>,
    next: AtomicUsize,
    displayed: mpsc::UnboundedSender<DisplayedCell>,
}

impl WarmTransport {
    async fn turn(
        &self,
        request_id: &RequestId,
        request: ResponsesRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        let completed = {
            let mut pending = self.pending.lock();
            if let Some(cell) = pending.as_ref() {
                let call_id = &cell.operation.call.0;
                request
                    .input
                    .iter()
                    .filter(|item| item.0["call_id"] == *call_id)
                    .find_map(|item| {
                        let displayed = Instant::now();
                        explicit_cell_display_response(item, call_id)
                            .map(|response| (displayed, response))
                    })
                    .map(|(displayed, response)| (pending.take().unwrap(), displayed, response))
            } else {
                None
            }
        };
        if let Some((pending, displayed, response)) = completed {
            if self.history_messages > 0 {
                // Check the actual successor provider input after stopping the timer.
                let retained = request
                    .input
                    .iter()
                    .filter_map(|item| item.0["content"][0]["text"].as_str())
                    .filter(|text| text.starts_with("resident-history-"));
                assert!(
                    retained.eq((0..self.history_messages).map(history_message)),
                    "history was compacted, reordered or dropped"
                );
            }
            let (release, released) = oneshot::channel();
            self.displayed
                .send(DisplayedCell {
                    pending,
                    displayed,
                    response,
                    release,
                })
                .unwrap();
            released
                .await
                .expect("measurement checks release the next real cell");
        }
        let mut items = Vec::new();
        let item = if self.pending.lock().is_some() {
            final_message("Waiting for the actual resident display.")
        } else {
            let sequence = self.next.fetch_add(1, Ordering::SeqCst);
            if sequence >= self.workloads.len() {
                final_message("All actual warm-cell displays were checked.")
            } else {
                if sequence == 0 && self.history_messages > 0 {
                    items.extend((0..self.history_messages).map(|index| {
                        harness::item::Item(json!({
                            "type": "message", "role": "assistant", "phase": "commentary",
                            "content": [{"type": "output_text", "text": history_message(index)}],
                        }))
                    }));
                }
                let workload = &self.workloads[sequence];
                let (prefix, incarnation) = request.session_id.thread().rsplit_once(':').unwrap();
                let (run, actor) = prefix.rsplit_once(':').unwrap();
                let call_id = format!("warm-resident-cell-{sequence}");
                let operation = OperationId {
                    origin: ConversationIdentity::Embedded {
                        run: run.into(),
                        actor: AgentPath(actor.into()),
                        incarnation: incarnation.into(),
                    },
                    request: request_id.clone(),
                    call: CallId(call_id.clone()),
                };
                self.clients
                    .issue_display(&operation, sequence >= self.warmup);
                *self.pending.lock() = Some(PendingCell {
                    sequence,
                    operation,
                    started: Instant::now(),
                });
                haskell_call(&call_id, &workload.source)
            }
        };
        items.push(item);
        Ok(ResponsesTurn {
            response_id: format!("warm-production-response-{}", uuid::Uuid::new_v4()),
            items,
            usage: Usage::default(),
        })
    }
}

fn final_message(text: &str) -> harness::item::Item {
    harness::item::Item(
        json!({"type":"message", "role":"assistant", "phase":"final_answer", "content":[{"type":"output_text", "text":text}]}),
    )
}

#[async_trait]
impl ResponsesTransport for WarmTransport {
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
        _: harness::transport::PreparedProviderRequest,
    ) -> Result<ResponsesTurn, TransportError> {
        panic!("performance fixture requires the Engine's durable request identity")
    }

    async fn create_streaming(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
        sink: mpsc::Sender<harness::transport::sse::StreamEvent>,
    ) -> Result<ResponsesTurn, TransportError> {
        let request_id = prepared.request_id();
        let request = prepared.request().clone();
        let turn = self.turn(request_id, request).await?;
        let mut assembly = harness::transport::sse::ResponseAssembly::default();
        for (index, item) in turn.items.iter().enumerate() {
            let event = assembly
                .accept(
                    &serde_json::json!({
                        "type": "response.output_item.done", "output_index": index, "item": item,
                    })
                    .to_string(),
                )?
                .expect("indexed done item emits its completed event");
            let _ = sink.send(event).await;
        }
        Ok(turn)
    }
}

fn validate_daemon_identity(row: &Value, epoch: &str, daemon_pid: &Value) {
    assert_eq!(
        row["daemon_epoch"], epoch,
        "daemon rotated during production campaign"
    );
    assert_eq!(&row["daemon_pid"], daemon_pid);
}

fn compiler_workload(row: &Value) -> &str {
    let workload = row["compiler_workload"]
        .as_str()
        .unwrap_or_else(|| panic!("compiler request trace lacks typed compiler_workload: {row}"));
    assert!(
        matches!(workload, "foreground" | "preparation"),
        "unknown compiler workload invalidates attribution: {row}"
    );
    workload
}

fn grant_and_slot(row: &Value) -> (u64, u64, u64) {
    let jobs = row["compiler_jobs"]
        .as_u64()
        .unwrap_or_else(|| panic!("compiler trace lacks a numeric compiler_jobs grant: {row}"));
    let capabilities = row["compiler_capabilities"].as_u64().unwrap_or_else(|| {
        panic!("compiler trace lacks a numeric compiler_capabilities grant: {row}")
    });
    let slot = row["worker"]
        .as_u64()
        .unwrap_or_else(|| panic!("compiler trace lacks a numeric worker slot: {row}"));
    assert!(
        jobs > 0 && capabilities > 0,
        "compiler request requires a positive grant: {row}"
    );
    (jobs, capabilities, slot)
}

fn validate_terminal(row: &Value) {
    assert_eq!(row["transport"], "daemon");
    assert_eq!(row["exit_code"], 0);
    assert!(row["worker_pid"].as_u64().is_some_and(|pid| pid > 0));
    grant_and_slot(row);
}

fn validate_request_pair(started: &Value, finished: &Value) {
    assert_eq!(
        CompilerInvocation::from_trace(started),
        CompilerInvocation::from_trace(finished)
    );
    assert_eq!(compiler_workload(started), compiler_workload(finished));
    assert_eq!(started["daemon_epoch"], finished["daemon_epoch"]);
    assert_eq!(started["daemon_pid"], finished["daemon_pid"]);
    assert_eq!(started["worker_pid"], finished["worker_pid"]);
    assert_eq!(grant_and_slot(started), grant_and_slot(finished));
}

fn preparation_opt_in_value(value: Option<&str>) -> bool {
    match value {
        None => false,
        Some(value) => {
            assert_eq!(
                value, "1",
                "preparation attribution opt-in must be exactly `1`"
            );
            true
        }
    }
}

fn preparation_opt_in() -> bool {
    let value = std::env::var("TIDEPOOL_PERFORMANCE_ALLOW_PREPARATION").ok();
    preparation_opt_in_value(value.as_deref())
}

// The cursor reads each trace byte once, retaining an unfinished trailing line.
pub(super) struct DaemonTrace {
    input: BufReader<std::fs::File>,
    partial: String,
    completion_timeout: Duration,
    preparation_pending: HashMap<CompilerInvocation, PendingPreparation>,
    preparation_seen: HashSet<CompilerInvocation>,
}

#[derive(Clone, Debug)]
struct PendingPreparation {
    started: Value,
    start_index: usize,
}

#[derive(Default)]
pub(super) struct CompilerCompletion {
    pub(super) foreground: Vec<Value>,
    pub(super) preparation_background: Vec<PreparationBackground>,
}

#[derive(Clone, Debug)]
pub(super) struct PreparationBackground {
    pub(super) invocation: CompilerInvocation,
    pub(super) start_index: usize,
    pub(super) terminal_index: usize,
    pub(super) started: Value,
    pub(super) finished: Value,
}

impl DaemonTrace {
    pub(super) fn open(path: &std::path::Path) -> Self {
        Self {
            input: BufReader::new(std::fs::File::open(path).expect("retained owned-daemon JSONL")),
            partial: String::new(),
            completion_timeout: Duration::from_secs(30),
            preparation_pending: HashMap::new(),
            preparation_seen: HashSet::new(),
        }
    }

    pub(super) fn read(&mut self) -> Vec<Value> {
        let mut rows = Vec::new();
        loop {
            let mut line = String::new();
            if self.input.read_line(&mut line).unwrap() == 0 {
                break;
            }
            self.partial.push_str(&line);
            if !self.partial.ends_with('\n') {
                break;
            }
            let event: Value =
                serde_json::from_str(&self.partial).expect("complete actual daemon trace row");
            self.partial.clear();
            let mut fields = serde_json::Map::new();
            for value in event["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(std::iter::once(&event["span"]))
                .chain(std::iter::once(&event["fields"]))
            {
                if let Some(object) = value.as_object() {
                    fields.extend(object.clone());
                }
            }
            // Preserve the existing logger's time evidence for cross-request
            // service overlap. Missing timestamps remain absent, never inferred.
            if let Some(timestamp) = event.get("timestamp") {
                fields.insert("trace_timestamp".into(), timestamp.clone());
            }
            rows.push(Value::Object(fields));
        }
        rows
    }

    async fn completion(
        &mut self,
        expected: &BTreeSet<CompilerInvocation>,
        epoch: &str,
        daemon_pid: &Value,
        warm: bool,
    ) -> Vec<Value> {
        self.completion_with_preparation(expected, epoch, daemon_pid, warm, None, false)
            .await
            .foreground
    }

    async fn completion_with_preparation(
        &mut self,
        expected: &BTreeSet<CompilerInvocation>,
        epoch: &str,
        daemon_pid: &Value,
        warm: bool,
        sample_index: Option<usize>,
        allow_preparation_background: bool,
    ) -> CompilerCompletion {
        assert!(
            !expected.is_empty(),
            "actual displayed cell must submit compiler work"
        );
        let mut foreground_started = HashMap::<CompilerInvocation, Value>::new();
        let mut foreground = HashMap::new();
        let mut preparation_background = Vec::new();
        tokio::time::timeout(self.completion_timeout, async {
            loop {
                for row in self.read() {
                    let message = row["message"].as_str().unwrap_or_default();
                    assert_ne!(message, "compiler request abandoned by client", "compiler request abandoned during the measured campaign: {row}");
                    assert_ne!(message, "compiler request failed", "compiler request failed during the measured campaign: {row}");
                    if matches!(message, "compiler request started" | "compiler request finished") {
                        let correlation = CompilerInvocation::from_trace(&row);
                        validate_daemon_identity(&row, epoch, daemon_pid);
                        let workload = compiler_workload(&row);
                        let expected_foreground = expected.contains(&correlation);
                        if expected_foreground {
                            assert_eq!(workload, "foreground", "an authored cell request must retain foreground classification: {row}");
                        } else {
                            assert!(allow_preparation_background && workload == "preparation", "foreign/concurrent compiler request invalidates exclusive attribution: {row}");
                        }
                        if message == "compiler request started" {
                            grant_and_slot(&row);
                            if expected_foreground {
                                assert!(foreground_started.insert(correlation, row).is_none(), "duplicate foreground compiler start");
                            } else {
                                let start_index = sample_index.expect("preparation attribution requires a measured sample");
                                assert!(self.preparation_pending.len() < MAX_PENDING_PREPARATION, "bounded preparation background observations");
                                assert!(self.preparation_seen.len() < MAX_PENDING_PREPARATION, "bounded total preparation observations");
                                assert!(self.preparation_seen.insert(correlation.clone()), "physical preparation request started more than once");
                                assert!(self.preparation_pending.insert(correlation, PendingPreparation {
                                    started: row,
                                    start_index,
                                }).is_none(), "duplicate preparation compiler start");
                            }
                        } else {
                            validate_terminal(&row);
                            if expected_foreground {
                                let start = foreground_started.remove(&correlation)
                                    .unwrap_or_else(|| panic!("foreground completion has no exact start: {row}"));
                                validate_request_pair(&start, &row);
                                if warm {
                                    assert!(row["served"].as_u64().is_some_and(|served| served >= 1), "cold foreground request cannot count as warm: {row}");
                                    assert_eq!(row["followed_rotation"], false, "rotated foreground request cannot count as warm");
                                }
                                assert!(foreground.insert(correlation, row).is_none(), "duplicate foreground completion");
                            } else {
                                let pending = self.preparation_pending.remove(&correlation)
                                    .unwrap_or_else(|| panic!("preparation completion has no exact start: {row}"));
                                validate_request_pair(&pending.started, &row);
                                preparation_background.push(PreparationBackground {
                                    invocation: correlation,
                                    start_index: pending.start_index,
                                    terminal_index: sample_index.expect("preparation terminal requires a measured sample"),
                                    started: pending.started,
                                    finished: row,
                                });
                            }
                        }
                    }
                }
                if foreground.len() == expected.len() && foreground_started.is_empty() { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("actual compiler trace must flush every consumed request");
        for (correlation, row) in foreground_started {
            panic!(
                "foreground compiler request has no terminal evidence for {correlation:?}: {row}"
            );
        }
        assert!(
            expected
                .iter()
                .all(|request| foreground.contains_key(request)),
            "foreground compiler request is missing terminal evidence"
        );
        CompilerCompletion {
            foreground: foreground.into_values().collect(),
            preparation_background,
        }
    }

    async fn startup_drain(&mut self, epoch: &str, daemon_pid: &Value) {
        let mut started = HashMap::<CompilerInvocation, Value>::new();
        let quiet = Duration::from_millis(50);
        let deadline = tokio::time::Instant::now() + self.completion_timeout;
        let mut quiet_since = tokio::time::Instant::now();
        loop {
            let rows = self.read();
            if !rows.is_empty() {
                quiet_since = tokio::time::Instant::now();
            }
            for row in rows {
                let message = row["message"].as_str().unwrap_or_default();
                assert_ne!(
                    message, "compiler request abandoned by client",
                    "fixed startup compiler request was abandoned: {row}"
                );
                assert_ne!(
                    message, "compiler request failed",
                    "fixed startup compiler request failed: {row}"
                );
                if !matches!(
                    message,
                    "compiler request started" | "compiler request finished"
                ) {
                    continue;
                }
                let invocation = CompilerInvocation::from_trace(&row);
                validate_daemon_identity(&row, epoch, daemon_pid);
                compiler_workload(&row);
                if message == "compiler request started" {
                    grant_and_slot(&row);
                    assert!(
                        started.insert(invocation, row).is_none(),
                        "duplicate fixed startup compiler request start"
                    );
                } else {
                    validate_terminal(&row);
                    let start = started.remove(&invocation).unwrap_or_else(|| {
                        panic!("fixed startup compiler completion has no exact start: {row}")
                    });
                    validate_request_pair(&start, &row);
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fixed startup compiler work did not settle: {started:?}"
            );
            if started.is_empty()
                && tokio::time::Instant::now().duration_since(quiet_since) >= quiet
            {
                assert!(
                    self.partial.is_empty(),
                    "fixed startup trace ended with a partial row"
                );
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn final_preparation_drain(
        &mut self,
        epoch: &str,
        daemon_pid: &Value,
        final_sample: usize,
    ) -> Vec<PreparationBackground> {
        let mut settled = Vec::new();
        let deadline = tokio::time::Instant::now() + self.completion_timeout;
        while !self.preparation_pending.is_empty() {
            for row in self.read() {
                let message = row["message"].as_str().unwrap_or_default();
                assert_ne!(
                    message, "compiler request abandoned by client",
                    "preparation background request was abandoned: {row}"
                );
                assert_ne!(
                    message, "compiler request failed",
                    "preparation background request failed: {row}"
                );
                assert_ne!(
                    message, "compiler request started",
                    "new compiler work started after the final sample: {row}"
                );
                if message == "compiler request finished" {
                    let invocation = CompilerInvocation::from_trace(&row);
                    validate_daemon_identity(&row, epoch, daemon_pid);
                    assert_eq!(compiler_workload(&row), "preparation");
                    validate_terminal(&row);
                    let pending =
                        self.preparation_pending
                            .remove(&invocation)
                            .unwrap_or_else(|| {
                                panic!("final preparation terminal has no retained start: {row}")
                            });
                    validate_request_pair(&pending.started, &row);
                    settled.push(PreparationBackground {
                        invocation,
                        start_index: pending.start_index,
                        terminal_index: final_sample,
                        started: pending.started,
                        finished: row,
                    });
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "preparation background did not reach terminal evidence: {:?}",
                self.preparation_pending.keys()
            );
            if !self.preparation_pending.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        for row in self.read() {
            assert!(
                !is_compiler_request_event(&row),
                "compiler activity appeared after the final preparation drain: {row}"
            );
        }
        assert!(
            self.partial.is_empty(),
            "final compiler trace ended with a partial row"
        );
        settled.sort_by_key(|background| background.invocation.clone());
        settled
    }
}

#[tokio::test]
#[ignore = "requires exclusive owned matched daemon and retained TIDEPOOL_PERFORMANCE_COMPILER_TRACE"]
async fn production_engine_store_warm_display_cells_50() {
    measure_warm_display_cells(MeasurementProfile::Full, Campaign::Catalog).await
}

#[tokio::test]
#[ignore = "requires the minimal-profile owned measurement daemon"]
async fn production_engine_store_warm_display_cells_50_minimal() {
    measure_warm_display_cells(MeasurementProfile::Minimal, Campaign::Catalog).await
}

#[tokio::test]
#[ignore = "requires the full-profile owned measurement daemon"]
async fn production_engine_store_display_attribution_smoke() {
    measure_warm_display_cells(MeasurementProfile::Full, Campaign::Smoke).await
}

#[tokio::test]
#[ignore = "requires the minimal-profile owned measurement daemon"]
async fn production_engine_store_display_attribution_smoke_minimal() {
    measure_warm_display_cells(MeasurementProfile::Host, Campaign::Smoke).await
}

#[tokio::test]
#[ignore = "requires the full-profile owned measurement daemon"]
async fn production_engine_store_display_after_128_messages() {
    measure_warm_display_cells(MeasurementProfile::Full, Campaign::Messages).await
}

#[tokio::test]
#[ignore = "requires the full-profile owned measurement daemon"]
async fn production_engine_store_display_after_128_bindings() {
    measure_warm_display_cells(MeasurementProfile::Full, Campaign::Bindings).await
}

#[tokio::test]
#[ignore = "requires the full-profile owned measurement daemon"]
async fn production_engine_store_display_after_128_messages_and_bindings() {
    measure_warm_display_cells(MeasurementProfile::Full, Campaign::MessagesAndBindings).await
}

async fn measure_warm_display_cells(profile: MeasurementProfile, campaign: Campaign) {
    let (warmup, measured_cells, messages, bindings) = match campaign {
        Campaign::Catalog => (WARM_UP, MEASURED, 0, 0),
        Campaign::Smoke => (1, 1, 0, 0),
        Campaign::Messages => (1, 1, CONTEXT_WIDTH, 0),
        Campaign::Bindings => (1, 1, 0, CONTEXT_WIDTH),
        Campaign::MessagesAndBindings => (1, 1, CONTEXT_WIDTH, CONTEXT_WIDTH),
    };
    let gc = transaction_gc_diagnostic();
    let prefix = if gc || messages > 0 || bindings > 0 {
        "resident-performance-diagnostic"
    } else {
        "resident-performance"
    };
    profile.check_compiler_profile();
    let allow_preparation = preparation_opt_in();
    let trace_path = std::path::PathBuf::from(
        std::env::var_os("TIDEPOOL_PERFORMANCE_COMPILER_TRACE")
            .expect("explicit actual daemon trace"),
    );
    assert!(trace_path.is_absolute());
    let socket = std::path::PathBuf::from(
        std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .expect("owned production compiler daemon"),
    );
    let endpoint = tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap();
    let mut trace = DaemonTrace::open(&trace_path);
    let startup_rows = trace.read();
    assert!(
        startup_rows
            .iter()
            .all(|row| !is_compiler_request_event(row)),
        "compiler activity before fixture warm-up is stale and invalidates the campaign"
    );
    let startups = startup_rows
        .into_iter()
        .filter(|row| row["message"] == "compiler daemon ready")
        .collect::<Vec<_>>();
    assert_eq!(
        startups.len(),
        1,
        "one owned daemon boot per retained trace"
    );
    let startup = &startups[0];
    assert_eq!(startup["producer"], endpoint.producer_hex());
    require_owned_daemon(startup);
    let epoch = startup["daemon_epoch"].as_str().unwrap().to_owned();
    let daemon_pid = startup["daemon_pid"].clone();
    assert!(daemon_pid.as_u64().is_some_and(|pid| pid > 0));
    let clients = ClientRequests::for_profile(profile);
    clients
        .subscriber(profile == MeasurementProfile::Full)
        .try_init()
        .expect("isolated fixture owns the process tracing subscriber");
    let mut workloads: Vec<Workload> =
        serde_json::from_str(include_str!("m1_warm_cell_workloads.json")).unwrap();
    assert_eq!(workloads.len(), WARM_UP + MEASURED);
    assert!(
        workloads
            .iter()
            .map(|row| &row.workload)
            .collect::<HashSet<_>>()
            .len()
            >= 10
    );
    assert_eq!(
        workloads
            .iter()
            .skip(WARM_UP)
            .map(|row| &row.source)
            .collect::<HashSet<_>>()
            .len(),
        MEASURED
    );
    workloads.truncate(warmup + measured_cells);
    if bindings > 0 {
        // One declaration group keeps the number of model turns and displays
        // fixed. Demand every declared name before timing the unrelated cell.
        let names: Vec<_> = (1..=bindings).map(|i| format!("historyValue{i}")).collect();
        let declarations = names
            .iter()
            .enumerate()
            .map(|(i, name)| format!("{name} = {} :: Int", i + 1))
            .collect::<Vec<_>>()
            .join("\n    ");
        workloads[0] = Workload {
            workload: "binding-warmup".into(),
            source: format!(
                "let {declarations}\n_ <- display (sum [{}] :: Int)",
                names.join(", ")
            ),
            expected: (1..=bindings).sum::<usize>().to_string(),
            // Only the measured catalog entry publishes a source digest.
            source_digest: String::new(),
        };
    }
    let (displayed, mut observations) = mpsc::unbounded_channel();
    let transport = Arc::new(WarmTransport {
        history_messages: messages,
        warmup,
        workloads,
        clients: clients.clone(),
        pending: Mutex::new(None),
        next: AtomicUsize::new(0),
        displayed,
    });
    let files = tempfile::tempdir().unwrap();
    let assets = files.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("index.html"), "<!doctype html>").unwrap();
    let secret_file = files.path().join("browser-secret");
    let secret = "offline-warm-production-cell-secret-is-long-enough";
    std::fs::write(&secret_file, secret).unwrap();
    let auth_file = files.path().join("chatgpt-auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 1_000_000,
        concurrent_jobs: 1,
    };
    let provider: Arc<dyn ResponsesTransport> = transport.clone();
    let mut phases = HostedCampaign::start();
    let fixture = HostedTestRuntime::start(&settings, &provider)
        .await
        .unwrap();
    // Fixed startup fixture compilations are validated and drained outside the campaign.
    trace.startup_drain(&epoch, &daemon_pid).await;
    let api = format!("http://{}/api", fixture.address);
    let origin = format!("https://{}", fixture.address);
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{api}/session"))
        .header("Origin", &origin)
        .json(&json!({"secret":secret}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), reqwest::StatusCode::OK);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let submission = browser_input(
        &browser_target(&fixture.context),
        "Measure fifty actual varied Haskell displays.",
    );
    let accepted = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, &cookie)
        .json(&submission)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);
    let output_origin = actor_output_origin(
        fixture.runtime.run_identity(),
        fixture.context.actor.identity(),
    );
    let mut workers: HashMap<u64, HashSet<usize>> = HashMap::new();
    let mut timings = TimingFile::open(profile);
    for sequence in 0..warmup + measured_cells {
        let observation = tokio::time::timeout(Duration::from_secs(300), observations.recv()).await;
        if observation.is_err() {
            let diagnostic = fixture
                .cell_settlement_diagnostic(&format!("warm-resident-cell-{sequence}"))
                .await;
            panic!("actual warm cell {sequence} timed out: {diagnostic}");
        }
        let observed = observation
            .unwrap()
            .expect("actual provider display observation");
        assert_eq!(observed.pending.sequence, sequence);
        let operation = &observed.pending.operation;
        let store = fixture.runtime.store();
        let claims = store.claims_for_operation(operation).unwrap();
        assert_eq!(
            claims.len(),
            1,
            "one exact original operation per actual cell"
        );
        assert_eq!(&claims[0].operation, operation);
        assert_eq!(claims[0].state, harness::store::ClaimState::Settled);
        assert_eq!(
            observed.response,
            fixture.retained_success_projection(fixture.context.actor.identity(), operation),
            "measured display must be the projection of this exact operation"
        );
        let workload = &transport.workloads[sequence];
        let source = workload.retained_source(&store, operation);
        assert_eq!(
            retained_committed_display_text(&store, &output_origin, &observed.response),
            workload.expected,
            "source-backed display for {}",
            workload.source
        );
        let correlations = clients.requests(operation);
        let expected = correlations.iter().cloned().collect::<BTreeSet<_>>();
        assert_eq!(
            expected.len(),
            correlations.len(),
            "one exact invocation per compiler request"
        );
        let measured = sequence >= warmup;
        let elapsed_ns = (observed.displayed - observed.pending.started).as_nanos();
        phases.wave(
            measured,
            observed.pending.started,
            observed.displayed,
            std::iter::once(operation),
        );
        let index = sequence.saturating_sub(warmup);
        let completion = trace
            .completion_with_preparation(
                &expected,
                &epoch,
                &daemon_pid,
                measured,
                measured.then_some(index),
                measured && allow_preparation,
            )
            .await;
        if measured {
            timings.retain(&clients, operation);
            for request in completion.foreground {
                workers
                    .entry(request["worker_pid"].as_u64().unwrap())
                    .or_default()
                    .insert(index);
            }
            eprintln!(
                "{prefix} {}",
                json!({
                    "transaction_gc_diagnostic":gc, "history_messages":messages, "history_bindings":bindings,
                    "schema":1, "runner_id":"warm_cell", "composition":"engine-store", "kind":"warm_cell", "index":index,
                    "elapsed_ns":elapsed_ns, "completed":true, "displayed":true,
                    "workload":workload.workload, "source":source, "source_digest":workload.source_digest,
                    "daemon_epoch":epoch, "compiler_requests":correlations, "operation_id":operation,
                    "boundary":"raw-tool-submission-to-engine-returned-display", "compiler_trace":trace_path,
                    "trace_cursor":trace.input.stream_position().unwrap(),
                })
            );
            for background in completion.preparation_background {
                eprintln!(
                    "resident-performance-background {}",
                    json!({
                        "schema":1,
                        "runner_id":"warm_cell",
                        "kind":"compiler_preparation_background",
                        "index":background.start_index,
                        "terminal_index":background.terminal_index,
                        "daemon_epoch":epoch,
                        "daemon_pid":daemon_pid,
                        "physical_identity":background.invocation,
                        "started":background.started,
                        "terminal":background.finished,
                        "service_evidence":{
                            "worker_pid":background.finished["worker_pid"],
                            "worker_slot":background.finished["worker"],
                            "compiler_jobs":background.finished["compiler_jobs"],
                            "compiler_capabilities":background.finished["compiler_capabilities"],
                            "served":background.finished["served"],
                            "elapsed_ms":background.finished["elapsed_ms"],
                            "exit_code":background.finished["exit_code"],
                            "followed_rotation":background.finished["followed_rotation"]
                        },
                        "attribution":"separate-from-foreground-cell"
                    })
                );
            }
        } else {
            eprintln!(
                "resident-performance-warmup {}",
                json!({"sequence":sequence, "elapsed_ns":elapsed_ns, "operation_id":operation, "compiler_requests":correlations})
            );
        }
        observed.release.send(()).unwrap();
    }
    assert!(!workers.is_empty());
    assert!(
        measured_cells == 1 || workers.values().all(|cells| cells.len() >= 2),
        "every participating worker must have measured reuse: {workers:?}"
    );
    let stopping = Instant::now();
    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .expect("production host and owned resident actors cleanly stop");
    phases.report(
        &clients,
        &epoch,
        "warm_cell",
        Value::Null,
        stopping,
        stopping,
    );
    for background in trace
        .final_preparation_drain(&epoch, &daemon_pid, measured_cells - 1)
        .await
    {
        eprintln!(
            "resident-performance-background {}",
            json!({
                "schema":1,
                "runner_id":"warm_cell",
                "kind":"compiler_preparation_background",
                "index":background.start_index,
                "terminal_index":background.terminal_index,
                "daemon_epoch":epoch,
                "daemon_pid":daemon_pid,
                "physical_identity":background.invocation,
                "started":background.started,
                "terminal":background.finished,
                "service_evidence":{
                    "worker_pid":background.finished["worker_pid"],
                    "worker_slot":background.finished["worker"],
                    "compiler_jobs":background.finished["compiler_jobs"],
                    "compiler_capabilities":background.finished["compiler_capabilities"],
                    "served":background.finished["served"],
                    "elapsed_ms":background.finished["elapsed_ms"],
                    "exit_code":background.finished["exit_code"],
                    "followed_rotation":background.finished["followed_rotation"]
                },
                "attribution":"separate-from-foreground-cell"
            })
        );
    }
}

fn is_compiler_request_event(row: &Value) -> bool {
    matches!(
        row["message"].as_str(),
        Some(
            "compiler request started"
                | "compiler request finished"
                | "compiler request abandoned by client"
                | "compiler request failed"
        )
    )
}

#[path = "m1_compiler_attribution_tests.rs"]
mod attribution_tests;
