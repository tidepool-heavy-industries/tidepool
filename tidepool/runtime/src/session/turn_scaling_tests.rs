//! Complete compiled-cell measurements. Each row reports owning counters; compiler
//! interface I/O remains in the independent `TIDEPOOL_TIMING=1` worker trace.

use super::*;
use crate::session::{
    resident_cell_check_template, resident_workbench_templates, CertifiedDeclarationPublication,
    ExecutionPublication, ModuleEnv, OutputSink, PersistentSession, PreparedRuntimeError,
    PublicManifestCommit, PublicationDecision, RecoveryPublicOwner, ResidentError, ResidentSession,
    SessionLib, SessionRunContext, SourceImports,
};
use parking_lot::Mutex as CaptureMutex;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};
use tidepool_codegen::{prepared_program::ImageRegistry, scope::ScopeId};
use tidepool_repr::SessionId;
use tidepool_testing::effect_surface::TestEffectSurface;
use tidepool_toolchain::checked_cell::{CheckedItemKind, CheckedItemRequirement};
use tracing_subscriber::prelude::*;

const MAX_CAPTURED_CELLS: usize = 512;
const MAX_REQUESTS_PER_CELL: usize = 64;
const MAX_CAPTURED_SOURCE_BYTES: usize = 64 * 1024;
const MAX_HOST_TIMINGS_PER_CELL: usize = 512;
const MAX_HOST_TIMING_LABEL_BYTES: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
struct CompilerRequest {
    daemon_epoch: String,
    admission_id: u64,
    request_ordinal: u64,
    compile_request: String,
}

impl CompilerRequest {
    fn key(&self) -> (String, u64, u64) {
        (
            self.daemon_epoch.clone(),
            self.admission_id,
            self.request_ordinal,
        )
    }
}

#[derive(Default)]
struct RequestFields(std::collections::HashMap<String, String>);

impl tracing::field::Visit for RequestFields {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().into(), value.into());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().into(), format!("{value:?}"));
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CompilerModeObservation {
    mode: String,
    publication_generation: Option<u64>,
}

impl CompilerModeObservation {
    fn is_publication_join(&self, generation: u64) -> bool {
        self.mode == "declaration_interface" && self.publication_generation == Some(generation)
    }
}

#[derive(Clone, Default)]
struct CompilerModeObserver(Arc<CaptureMutex<Vec<CompilerModeObservation>>>);

struct PublicationGeneration(u64);

impl<S> tracing_subscriber::Layer<S> for CompilerModeObserver
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_new_span(
        &self,
        attributes: &tracing::span::Attributes<'_>,
        id: &tracing::span::Id,
        context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = RequestFields::default();
        attributes.record(&mut fields);
        if attributes.metadata().name() == "publication_declaration_certification" {
            let generation = fields.0["reserved_generation"].parse().unwrap();
            context
                .span(id)
                .unwrap()
                .extensions_mut()
                .insert(PublicationGeneration(generation));
            return;
        }
        if attributes.metadata().target() != "tidepool_extract_cmd::endpoint"
            || attributes.metadata().name() != "compile_request"
        {
            return;
        }
        match fields.0.get("execution_layer").map(String::as_str) {
            Some("transaction_wrapper") => return,
            Some("physical" | "endpoint_submission") => {}
            other => panic!("unclassified compiler execution layer: {other:?}"),
        }
        let publication_generation = context.span(id).unwrap().scope().find_map(|span| {
            span.extensions()
                .get::<PublicationGeneration>()
                .map(|generation| generation.0)
        });
        let mut requests = self.0.lock();
        assert!(requests.len() < MAX_REQUESTS_PER_CELL);
        requests.push(CompilerModeObservation {
            mode: fields
                .0
                .get("request_mode")
                .expect("typed request mode")
                .clone(),
            publication_generation,
        });
    }
}

fn with_compiler_mode_capture<T>(action: impl FnOnce() -> T) -> (T, Vec<CompilerModeObservation>) {
    let observer = CompilerModeObserver::default();
    let result = tracing::subscriber::with_default(
        tracing_subscriber::registry().with(observer.clone()).with(
            tracing_subscriber::fmt::layer()
                .with_test_writer()
                .with_filter(tracing_subscriber::EnvFilter::from_default_env()),
        ),
        action,
    );
    let requests = observer.0.lock().clone();
    (result, requests)
}

pub(super) fn with_expected_cell_requests<T>(expected: &[&str], action: impl FnOnce() -> T) -> T {
    let (result, requests) = with_compiler_mode_capture(action);
    let cell_requests = requests
        .iter()
        .map(|request| request.mode.as_str())
        .filter(|mode| *mode != "ensure_exact_inputs")
        .collect::<Vec<_>>();
    assert_eq!(cell_requests, expected, "physical requests: {requests:?}");
    result
}

#[derive(Default)]
struct RequestState {
    active: Option<CellCaptureState>,
    next_cell: u64,
    owners: HashSet<(String, u64, u64)>,
}

struct CellCaptureState {
    index: u64,
    label: String,
    compiler_requests: Vec<CompilerRequest>,
    host_timings: Vec<HostTimingObservation>,
    dropped_host_timings: u64,
}

impl CellCaptureState {
    fn new(index: u64, label: &str) -> Self {
        Self {
            index,
            label: label.into(),
            compiler_requests: Vec::new(),
            host_timings: Vec::new(),
            dropped_host_timings: 0,
        }
    }
}

#[derive(Debug, PartialEq, serde::Serialize)]
struct HostTimingObservation {
    ordinal: u64,
    // This orders host events against physical submissions without assigning
    // pre-submission work to a previous or speculative future request.
    identified_request_count: usize,
    measurement: HostTimingMeasurement,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum HostTimingMeasurement {
    ToolchainStage {
        stage: String,
        elapsed_ms: u64,
        payload_bytes: u64,
        owners: Option<u64>,
        node: String,
        round: String,
    },
    InvocationSummary {
        #[serde(flatten)]
        summary: InvocationSummaryMeasurement,
    },
    CompilerPhase {
        phase: String,
        elapsed_ms: u64,
        accepted: Option<bool>,
        success: Option<bool>,
    },
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum InvocationOutcome {
    Complete,
    Error,
    EarlyExit,
    Panic,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct InvocationSummaryMeasurement {
    sequence: String,
    outcome: InvocationOutcome,
    clock_domain: String,
    inclusive: bool,
    start_ns: Option<u64>,
    end_ns: Option<u64>,
    wall_ns: u64,
    phase_count: u64,
    phase_wall_ns: u64,
    unaccounted_wall_ns: Option<u64>,
    cpu_scope: String,
    thread_cpu_ns: Option<u64>,
    phase_thread_cpu_ns: Option<u64>,
    unaccounted_thread_cpu_ns: Option<u64>,
    phases: Vec<InvocationPhaseMeasurement>,
    work: BTreeMap<String, u64>,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InvocationPhaseMeasurement {
    sequence: String,
    phase: String,
    count: u64,
    wall_ns: u64,
    thread_cpu_ns: Option<u64>,
    complete: u64,
    error: u64,
    early_exit: u64,
    panic: u64,
}

impl HostTimingFields {
    fn invocation_summary(&mut self) -> Option<InvocationSummaryMeasurement> {
        if self.summary.remove("schema")? != serde_json::json!(2) {
            return None;
        }
        let phases: Vec<InvocationPhaseMeasurement> =
            serde_json::from_str(self.summary.remove("phases_json")?.as_str()?).ok()?;
        if phases.len() > 256
            || phases.iter().any(|phase| {
                phase.sequence.len() > MAX_HOST_TIMING_LABEL_BYTES
                    || phase.phase.len() > MAX_HOST_TIMING_LABEL_BYTES
                    || phase
                        .complete
                        .checked_add(phase.error)
                        .and_then(|n| n.checked_add(phase.early_exit))
                        .and_then(|n| n.checked_add(phase.panic))
                        != Some(phase.count)
            })
        {
            return None;
        }
        let work: BTreeMap<String, u64> =
            serde_json::from_str(self.summary.remove("work_json")?.as_str()?).ok()?;
        let known = tidepool_toolchain::timing::HostWorkCounter::ALL
            .into_iter()
            .map(|counter| format!("{counter:?}"))
            .collect::<BTreeSet<_>>();
        if work.len() != known.len() || work.keys().any(|name| !known.contains(name)) {
            return None;
        }
        self.summary
            .insert("phases".into(), serde_json::to_value(phases).ok()?);
        self.summary
            .insert("work".into(), serde_json::to_value(work).ok()?);
        let summary: InvocationSummaryMeasurement =
            serde_json::from_value(serde_json::Value::Object(std::mem::take(&mut self.summary)))
                .ok()?;
        if summary.clock_domain != "CLOCK_MONOTONIC"
            || summary.cpu_scope != "current_thread"
            || !summary.inclusive
            || summary.sequence.is_empty()
            || summary.sequence.len() > MAX_HOST_TIMING_LABEL_BYTES
        {
            return None;
        }
        Some(summary)
    }
}

#[derive(Default)]
struct HostTimingFields {
    timing_kind: Option<String>,
    summary: serde_json::Map<String, serde_json::Value>,
    stage: Option<String>,
    phase: Option<String>,
    node: Option<String>,
    round: Option<String>,
    ms: Option<u64>,
    elapsed_ms: Option<u64>,
    bytes: Option<u64>,
    owners: Option<u64>,
    owners_known: Option<bool>,
    accepted: Option<bool>,
    success: Option<bool>,
    phase_present: bool,
    stage_present: bool,
    timing_kind_present: bool,
    unreadable_field: bool,
}

impl HostTimingFields {
    fn reject_type(&mut self, field: &tracing::field::Field) {
        self.phase_present |= field.name() == "phase";
        self.stage_present |= field.name() == "stage";
        self.timing_kind_present |= field.name() == "timing_kind";
        self.unreadable_field |= matches!(
            field.name(),
            "timing_kind"
                | "schema"
                | "sequence"
                | "outcome"
                | "clock_domain"
                | "inclusive"
                | "start_ns"
                | "end_ns"
                | "wall_ns"
                | "phase_count"
                | "phase_wall_ns"
                | "unaccounted_wall_ns"
                | "cpu_scope"
                | "thread_cpu_ns"
                | "phase_thread_cpu_ns"
                | "unaccounted_thread_cpu_ns"
                | "phases_json"
                | "work_json"
                | "stage"
                | "phase"
                | "node"
                | "round"
                | "ms"
                | "elapsed_ms"
                | "bytes"
                | "owners"
                | "owners_known"
                | "accepted"
                | "success"
        );
    }
}

impl tracing::field::Visit for HostTimingFields {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.phase_present |= field.name() == "phase";
        self.stage_present |= field.name() == "stage";
        self.timing_kind_present |= field.name() == "timing_kind";
        if matches!(
            field.name(),
            "phases_json" | "work_json" | "sequence" | "outcome" | "clock_domain" | "cpu_scope"
        ) {
            let bound = if matches!(field.name(), "phases_json" | "work_json") {
                256 * 1024
            } else {
                MAX_HOST_TIMING_LABEL_BYTES
            };
            if value.len() > bound {
                self.unreadable_field = true;
            } else {
                self.summary.insert(field.name().into(), value.into());
            }
            return;
        }
        let slot = match field.name() {
            "timing_kind" => &mut self.timing_kind,
            "stage" => &mut self.stage,
            "phase" => &mut self.phase,
            "node" => &mut self.node,
            "round" => &mut self.round,
            _ => return self.reject_type(field),
        };
        if value.len() > MAX_HOST_TIMING_LABEL_BYTES {
            self.unreadable_field = true;
        } else {
            *slot = Some(value.into());
        }
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        match field.name() {
            "schema"
            | "start_ns"
            | "end_ns"
            | "wall_ns"
            | "phase_count"
            | "phase_wall_ns"
            | "unaccounted_wall_ns"
            | "thread_cpu_ns"
            | "phase_thread_cpu_ns"
            | "unaccounted_thread_cpu_ns" => {
                self.summary.insert(field.name().into(), value.into());
            }
            "ms" => self.ms = Some(value),
            "elapsed_ms" => self.elapsed_ms = Some(value),
            "bytes" => self.bytes = Some(value),
            "owners" => self.owners = Some(value),
            _ => self.reject_type(field),
        }
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        match field.name() {
            "inclusive" => {
                self.summary.insert(field.name().into(), value.into());
            }
            "owners_known" => self.owners_known = Some(value),
            "accepted" => self.accepted = Some(value),
            "success" => self.success = Some(value),
            _ => self.reject_type(field),
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, _: &dyn std::fmt::Debug) {
        self.reject_type(field);
    }
}

#[derive(Clone, Default)]
struct CellRequestObserver(Arc<CaptureMutex<RequestState>>);

struct CapturedCell {
    index: u64,
    label: String,
    source_sha256: String,
    source_path: PathBuf,
    compiler_requests: Vec<CompilerRequest>,
    host_timings: Vec<HostTimingObservation>,
    dropped_host_timings: u64,
}

struct ActiveCell<'a> {
    observer: &'a CellRequestObserver,
    index: u64,
    label: String,
    source_sha256: String,
    source_path: PathBuf,
    completed: bool,
}

impl CellRequestObserver {
    fn capture_host_timing(&self, event: &tracing::Event<'_>) -> bool {
        let mut fields = HostTimingFields::default();
        event.record(&mut fields);
        let toolchain_stage = event.metadata().target() == "exomonad_harness::timing";
        if toolchain_stage && !fields.stage_present && !fields.timing_kind_present {
            return true;
        }
        if !toolchain_stage && !fields.phase_present {
            return false;
        }
        let mut state = self.0.lock();
        let Some(active) = state.active.as_mut() else {
            return true;
        };
        let ordinal =
            (active.host_timings.len() as u64).saturating_add(active.dropped_host_timings);
        let measurement = (|| {
            if fields.unreadable_field {
                return None;
            }
            Some(
                if toolchain_stage && fields.timing_kind.as_deref() == Some("invocation_summary") {
                    HostTimingMeasurement::InvocationSummary {
                        summary: fields.invocation_summary()?,
                    }
                } else if toolchain_stage && fields.stage.is_some() {
                    HostTimingMeasurement::ToolchainStage {
                        stage: fields.stage?,
                        elapsed_ms: fields.ms?,
                        payload_bytes: fields.bytes?,
                        owners: match fields.owners_known? {
                            true => Some(fields.owners?),
                            false => None,
                        },
                        node: fields.node?,
                        round: fields.round?,
                    }
                } else if !toolchain_stage {
                    HostTimingMeasurement::CompilerPhase {
                        phase: fields.phase?,
                        elapsed_ms: fields.elapsed_ms?,
                        accepted: fields.accepted,
                        success: fields.success,
                    }
                } else {
                    return None;
                },
            )
        })();
        if active.host_timings.len() == MAX_HOST_TIMINGS_PER_CELL || measurement.is_none() {
            active.dropped_host_timings = active.dropped_host_timings.saturating_add(1);
            return true;
        }
        active.host_timings.push(HostTimingObservation {
            ordinal,
            identified_request_count: active.compiler_requests.len(),
            measurement: measurement.expect("validated typed host timing fields"),
        });
        true
    }

    fn begin(&self, label: &str, source: &str) -> ActiveCell<'_> {
        assert!(
            source.len() <= MAX_CAPTURED_SOURCE_BYTES,
            "bounded authored source"
        );
        let artifact_root = PathBuf::from(
            std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
                .expect("isolated test runner must retain TIDEPOOL_TEST_ARTIFACT_ROOT"),
        );
        assert!(artifact_root.is_absolute());
        let mut state = self.0.lock();
        assert!(state.active.is_none(), "fixture submits cells sequentially");
        assert!(
            state.next_cell < MAX_CAPTURED_CELLS as u64,
            "bounded cell capture"
        );
        let index = state.next_cell;
        state.next_cell += 1;
        let run_root = tempfile::Builder::new()
            .prefix("resident-cell-correlation-")
            .tempdir_in(&artifact_root)
            .unwrap()
            .keep();
        let source_path = run_root.join(format!("cell-{index:04}.hs"));
        std::fs::write(&source_path, source.as_bytes()).unwrap();
        let source_sha256 = format!("{:x}", sha2::Sha256::digest(source.as_bytes()));
        state.active = Some(CellCaptureState::new(index, label));
        ActiveCell {
            observer: self,
            index,
            label: label.into(),
            source_sha256,
            source_path,
            completed: false,
        }
    }
}

fn with_cell_request_capture<T>(
    observer: &CellRequestObserver,
    phase: &str,
    label: &str,
    source: &str,
    action: impl FnOnce() -> Result<T, ResidentError>,
) -> (Result<T, ResidentError>, CapturedCell) {
    let active = observer.begin(label, source);
    let span = tracing::info_span!("resident_compiler_cell", label = %label);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || span.in_scope(action),
        )
    }));
    let captured = active.finish();
    eprintln!(
        "resident-cell-correlation {}",
        serde_json::json!({
            "schema": 1, "index": captured.index, "label": &captured.label,
            "source_path": captured.source_path.display().to_string(),
            "source_sha256": &captured.source_sha256,
            "source_blake3": blake3::hash(source.as_bytes()).to_hex().to_string(),
            "compiler_requests": &captured.compiler_requests,
            "host_timings": &captured.host_timings,
            "host_timings_dropped": captured.dropped_host_timings,
            "host_timings_complete": captured.dropped_host_timings == 0,
            "completed": matches!(&result, Ok(Ok(_))), "phase": phase,
        })
    );
    match result {
        Ok(result) => (result, captured),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

impl ActiveCell<'_> {
    fn finish(mut self) -> CapturedCell {
        let mut state = self.observer.0.lock();
        let captured = state.active.take().expect("active measured cell");
        assert_eq!(captured.index, self.index);
        assert_eq!(captured.label, self.label);
        self.completed = true;
        CapturedCell {
            index: captured.index,
            label: captured.label,
            source_sha256: self.source_sha256.clone(),
            source_path: self.source_path.clone(),
            compiler_requests: captured.compiler_requests,
            host_timings: captured.host_timings,
            dropped_host_timings: captured.dropped_host_timings,
        }
    }
}

impl Drop for ActiveCell<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.observer.0.lock().active = None;
        }
    }
}

impl<S> tracing_subscriber::Layer<S> for CellRequestObserver
where
    S: tracing::Subscriber,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if matches!(
            event.metadata().target(),
            "exomonad_harness::timing" | "tidepool_extract_cmd::daemon"
        ) {
            self.capture_host_timing(event);
            return;
        }
        if event.metadata().target() != "tidepool_extract_cmd::endpoint" {
            return;
        }
        if self.capture_host_timing(event) {
            return;
        }
        let mut fields = RequestFields::default();
        event.record(&mut fields);
        let get = |name: &str| fields.0.get(name).map(String::as_str);
        if get("message") != Some("compiler request identified")
            || get("transport") != Some("daemon")
        {
            return;
        }
        if self.0.lock().active.is_none() {
            return;
        }
        let request = CompilerRequest {
            daemon_epoch: fields
                .0
                .get("daemon_epoch")
                .expect("daemon epoch field")
                .clone(),
            admission_id: fields
                .0
                .get("admission_id")
                .expect("admission field")
                .parse()
                .unwrap(),
            request_ordinal: fields
                .0
                .get("request_ordinal")
                .expect("request ordinal field")
                .parse()
                .unwrap(),
            compile_request: fields
                .0
                .get("compile_request")
                .expect("compile request field")
                .clone(),
        };
        assert!(request.admission_id > 0 && request.request_ordinal > 0);
        assert!(
            request.daemon_epoch.len() == 64
                && request.daemon_epoch.bytes().all(|b| b.is_ascii_hexdigit())
        );
        assert!(
            request.compile_request.len() == 16
                && request
                    .compile_request
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
        );
        let mut state = self.0.lock();
        if state.active.is_none() {
            return;
        }
        assert!(
            state.owners.insert(request.key()),
            "physical daemon request has one cell owner"
        );
        let Some(active) = state.active.as_mut() else {
            return;
        };
        assert!(
            active.compiler_requests.len() < MAX_REQUESTS_PER_CELL,
            "bounded requests per measured cell"
        );
        active.compiler_requests.push(request);
    }
}

#[cfg(test)]
mod cell_request_observer_tests {
    use super::*;

    #[test]
    fn publication_mode_capture_requires_scoped_join_and_excludes_transaction_wrappers() {
        let (_, requests) = with_compiler_mode_capture(|| {
            let outside = tracing::info_span!(target: "tidepool_extract_cmd::endpoint",
                "compile_request", request_mode = "declaration_interface",
                execution_layer = "physical");
            drop(outside);
            let publication = tracing::info_span!(
                "publication_declaration_certification",
                reserved_generation = 7_u64
            );
            let _entered = publication.enter();
            for mode in ["declaration_interface", "cell_program", "unknown"] {
                let wrapper = tracing::info_span!(target: "tidepool_extract_cmd::endpoint",
                    "compile_request", request_mode = mode,
                    execution_layer = "transaction_wrapper");
                let _wrapper = wrapper.enter();
                let physical = tracing::info_span!(target: "tidepool_extract_cmd::endpoint",
                    "compile_request", request_mode = mode,
                    execution_layer = "endpoint_submission");
                drop(physical);
            }
        });
        assert_eq!(requests.len(), 4);
        assert!(!requests[0].is_publication_join(7));
        assert!(requests[1].is_publication_join(7));
        assert!(!requests[1].is_publication_join(8));
        assert!(!requests[2].is_publication_join(7));
        assert!(!requests[3].is_publication_join(7));
    }

    fn active<'a>(observer: &'a CellRequestObserver, label: &str) -> ActiveCell<'a> {
        let mut state = observer.0.lock();
        assert!(state.active.is_none());
        let index = state.next_cell;
        state.next_cell += 1;
        state.active = Some(CellCaptureState::new(index, label));
        drop(state);
        ActiveCell {
            observer,
            index,
            label: label.into(),
            source_sha256: "a".repeat(64),
            source_path: PathBuf::from(format!("cell-{index}.hs")),
            completed: false,
        }
    }

    fn identified(admission_id: u64, request_ordinal: u64) {
        tracing::info!(target: "tidepool_extract_cmd::endpoint",
            daemon_epoch = %"a".repeat(64), admission_id, request_ordinal,
            compile_request = "0123456789abcdef", transport = "daemon",
            "compiler request identified");
    }

    #[test]
    fn cell_capture_retains_existing_typed_host_timings_in_logical_order() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                let stage = || {
                    tidepool_toolchain::timing::record_stage(
                        tidepool_toolchain::timing::NO_NODE,
                        tidepool_toolchain::timing::NO_ROUND,
                        "future.context_stage",
                        Duration::from_millis(7),
                        123,
                    )
                };
                stage();
                let cell = active(&observer, "host-timings");
                stage();
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "compiler_preflight", elapsed_ms = 2_u64,
                    "unparsed event wording");
                tracing::info!(target: "tidepool_extract_cmd::endpoint",
                    phase = "compiler_transaction_admission", elapsed_ms = 3_u64,
                    "unparsed admission wording");
                identified(1, 1);
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "compiler_response", elapsed_ms = 11_u64,
                    success = true, "unparsed response wording");
                let captured = cell.finish();
                assert_eq!(captured.host_timings.len(), 4);
                assert_eq!(captured.dropped_host_timings, 0);
                assert_eq!(captured.host_timings[0].ordinal, 0);
                assert_eq!(captured.host_timings[0].identified_request_count, 0);
                assert!(matches!(
                    &captured.host_timings[0].measurement,
                    HostTimingMeasurement::ToolchainStage {
                        stage, elapsed_ms: 7, payload_bytes: 123, owners: None, ..
                    } if stage == "future.context_stage"
                ));
                assert_eq!(captured.host_timings[2].ordinal, 2);
                assert_eq!(captured.host_timings[2].identified_request_count, 0);
                assert!(matches!(
                    &captured.host_timings[2].measurement,
                    HostTimingMeasurement::CompilerPhase {
                        phase, elapsed_ms: 3, success: None, accepted: None,
                    } if phase == "compiler_transaction_admission"
                ));
                assert_eq!(captured.compiler_requests.len(), 1);
                assert_eq!(captured.host_timings[3].ordinal, 3);
                assert_eq!(captured.host_timings[3].identified_request_count, 1);
                assert!(matches!(
                    &captured.host_timings[3].measurement,
                    HostTimingMeasurement::CompilerPhase {
                        phase, elapsed_ms: 11, success: Some(true), accepted: None,
                    } if phase == "compiler_response"
                ));
                stage();
                let next = active(&observer, "next").finish();
                assert!(next.host_timings.is_empty());
            },
        );
    }

    #[test]
    fn cell_capture_decodes_info_invocation_summaries_and_refuses_unknown_schema() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry()
                .with(observer.clone())
                .with(tracing_subscriber::filter::LevelFilter::INFO),
            || {
                let cell = active(&observer, "summaries");
                let timing = tidepool_toolchain::timing::InvocationTiming::start_summary(
                    "cell.prepare",
                    "admit",
                );
                tidepool_toolchain::timing::record_host_work(
                    tidepool_toolchain::timing::HostWorkCounter::CellItemVisit,
                    3,
                );
                timing.finish(true);
                identified(1, 1);
                tidepool_toolchain::timing::InvocationTiming::start_summary("cell.seal", "refuse")
                    .finish(false);
                tidepool_toolchain::timing::InvocationTiming::start_summary(
                    "runtime.declaration_adoption",
                    "validate_item",
                )
                .finish(true);
                tidepool_toolchain::timing::InvocationTiming::start_summary(
                    "new.owner_scope",
                    "work",
                )
                .finish(true);
                tracing::info!(target: "exomonad_harness::timing", timing_kind = "invocation_summary", schema = 99_u64, "unknown summary");
                tracing::info!(target: "exomonad_harness::timing", timing_kind = "invocation_summary", schema = 2_u64, sequence = "cell.prepare", outcome = "complete", phases_json = "[]", work_json = "{}", "incomplete summary");
                let captured = cell.finish();
                assert_eq!(captured.host_timings.len(), 4);
                assert_eq!(captured.dropped_host_timings, 2);
                assert_eq!(captured.host_timings[0].identified_request_count, 0);
                assert_eq!(captured.host_timings[1].identified_request_count, 1);
                let HostTimingMeasurement::InvocationSummary { summary } =
                    &captured.host_timings[0].measurement
                else {
                    panic!("typed summary")
                };
                assert_eq!(summary.sequence, "cell.prepare");
                assert_eq!(summary.outcome, InvocationOutcome::Complete);
                assert_eq!(summary.work["CellItemVisit"], 3);
                assert_eq!(summary.phases.len(), 1);
                assert_eq!(summary.phases[0].count, 1);
                let HostTimingMeasurement::InvocationSummary { summary } =
                    &captured.host_timings[1].measurement
                else {
                    panic!("typed refusal summary")
                };
                assert_eq!(summary.sequence, "cell.seal");
                assert_eq!(summary.outcome, InvocationOutcome::Error);
                assert_eq!(summary.work["CellItemVisit"], 0);
                for (row, expected) in captured.host_timings[2..]
                    .iter()
                    .zip(["runtime.declaration_adoption", "new.owner_scope"])
                {
                    let HostTimingMeasurement::InvocationSummary { summary } = &row.measurement
                    else {
                        panic!("owner scope summary")
                    };
                    assert_eq!(summary.sequence, expected);
                    assert_eq!(summary.outcome, InvocationOutcome::Complete);
                }
            },
        );
    }

    #[test]
    fn invocation_summary_decoder_preserves_missing_clocks_and_refuses_unknown_work() {
        let work = tidepool_toolchain::timing::HostWorkCounter::ALL
            .into_iter()
            .map(|counter| (format!("{counter:?}"), 0_u64))
            .collect::<BTreeMap<_, _>>();
        let fields = || HostTimingFields {
            summary: serde_json::json!({
                "schema": 2, "sequence": "cell.prepare", "outcome": "early_exit",
                "clock_domain": "CLOCK_MONOTONIC", "inclusive": true,
                "wall_ns": 7, "phase_count": 0, "phase_wall_ns": 0,
                "unaccounted_wall_ns": 7, "cpu_scope": "current_thread",
                "phases_json": "[]", "work_json": serde_json::to_string(&work).unwrap(),
            })
            .as_object()
            .unwrap()
            .clone(),
            ..Default::default()
        };
        let summary = fields().invocation_summary().unwrap();
        assert_eq!(summary.start_ns, None);
        assert_eq!(summary.end_ns, None);
        assert_eq!(summary.thread_cpu_ns, None);
        assert_eq!(summary.phase_thread_cpu_ns, None);
        assert_eq!(summary.unaccounted_thread_cpu_ns, None);
        assert_eq!(summary.wall_ns, 7);
        for sequence in [String::new(), "x".repeat(MAX_HOST_TIMING_LABEL_BYTES + 1)] {
            let mut invalid = fields();
            invalid.summary.insert("sequence".into(), sequence.into());
            assert!(invalid.invocation_summary().is_none());
        }
        let mut unknown = fields();
        let mut unknown_work = work.clone();
        unknown_work.insert("UnissuedCounter".into(), 0);
        unknown.summary.insert(
            "work_json".into(),
            serde_json::to_string(&unknown_work).unwrap().into(),
        );
        assert!(unknown.invocation_summary().is_none());
        let mut malformed = fields();
        malformed
            .summary
            .insert("phases_json".into(), "[{\"sequence\":\"nested\"}]".into());
        assert!(malformed.invocation_summary().is_none());
    }

    #[test]
    fn cell_capture_marks_wrong_typed_present_fields_incomplete() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                let cell = active(&observer, "wrong-types");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = 1_i64, elapsed_ms = 2_u64, "signed phase");
                tracing::info!(target: "tidepool_extract_cmd::endpoint",
                    phase = %"compiler_transaction_admission", elapsed_ms = 2_u64,
                    "display phase");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = 2_i64, "signed elapsed");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = 2_f64, "float elapsed");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = "2", "string elapsed");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = 2_u64, accepted = "true",
                    "string optional bool");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = 2_u64, success = 1_i64,
                    "signed optional bool");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", elapsed_ms = 2_u64,
                    "valid absent optional bools");
                let captured = cell.finish();
                assert_eq!(captured.dropped_host_timings, 7);
                assert_eq!(captured.host_timings.len(), 1);
                assert_eq!(captured.host_timings[0].ordinal, 7);
                assert!(matches!(
                    &captured.host_timings[0].measurement,
                    HostTimingMeasurement::CompilerPhase {
                        elapsed_ms: 2,
                        accepted: None,
                        success: None,
                        ..
                    }
                ));
            },
        );
    }

    #[test]
    fn cell_capture_reports_bounded_or_unreadable_host_timings() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                let cell = active(&observer, "bounded");
                tracing::info!(target: "tidepool_extract_cmd::daemon",
                    phase = "future.phase", "missing typed elapsed field");
                for _ in 0..MAX_HOST_TIMINGS_PER_CELL + 3 {
                    tidepool_toolchain::timing::record_stage(
                        tidepool_toolchain::timing::NO_NODE,
                        tidepool_toolchain::timing::NO_ROUND,
                        "context.stage",
                        Duration::ZERO,
                        0,
                    );
                }
                let captured = cell.finish();
                assert_eq!(captured.host_timings.len(), MAX_HOST_TIMINGS_PER_CELL);
                assert_eq!(captured.dropped_host_timings, 4);
                assert_eq!(captured.host_timings[0].ordinal, 1);
                assert_eq!(
                    captured.host_timings.last().unwrap().ordinal,
                    MAX_HOST_TIMINGS_PER_CELL as u64
                );
            },
        );
    }

    #[test]
    fn cell_requests_belong_to_the_sequential_active_cell() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                let first = active(&observer, "first");
                identified(1, 1);
                let first = first.finish();
                assert_eq!(first.compiler_requests.len(), 1);
                assert_eq!(first.compiler_requests[0].admission_id, 1);

                let second = active(&observer, "second");
                identified(2, 1);
                let second = second.finish();
                assert_eq!(second.compiler_requests.len(), 1);
                assert_eq!(second.compiler_requests[0].admission_id, 2);
            },
        );
    }

    #[test]
    fn cell_capture_preserves_empty_and_rejects_malformed_or_duplicate_requests() {
        let observer = CellRequestObserver::default();
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                let empty = active(&observer, "empty");
                assert!(empty.finish().compiler_requests.is_empty());

                let malformed = active(&observer, "malformed");
                let malformed_event = || {
                    tracing::info!(target: "tidepool_extract_cmd::endpoint",
                        daemon_epoch = %"a".repeat(64), admission_id = 2_u64,
                        transport = "daemon", "compiler request identified");
                };
                assert!(
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(malformed_event))
                        .is_err()
                );
                drop(malformed);

                let duplicate = active(&observer, "duplicate");
                identified(3, 1);
                assert!(
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identified(3, 1)))
                        .is_err()
                );
                let captured = duplicate.finish();
                assert_eq!(captured.compiler_requests.len(), 1);
            },
        );
    }
}

#[derive(Clone)]
pub(in crate::session) struct QuietOutput;

impl OutputSink for QuietOutput {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }

    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

pub(in crate::session) type ScaleSession<H = frunk::HNil> = ResidentSession<H, QuietOutput>;

#[path = "typed_segment_tests.rs"]
mod typed_segment_tests;

/// Choose the existing publication owner; durable measurements never use the
/// ephemeral publication shortcut.
pub(in crate::session) enum ScalePublication {
    Ephemeral,
    Durable {
        owner: RecoveryPublicOwner,
        recovery: crate::session::recovery_test_fixture::RecoveryFixture,
    },
}

fn scale_workspace(durable: bool) -> (PathBuf, Option<tempfile::TempDir>) {
    let root = if durable {
        let parent = PathBuf::from(
            std::env::var_os("TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT")
                .expect("durable evidence requires an explicit retained workspace parent"),
        );
        assert!(parent.is_absolute());
        tempfile::Builder::new()
            .prefix("durable-workspace-")
            .tempdir_in(parent)
            .unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let path = root.path().to_path_buf();
    if durable {
        eprintln!("durable-workspace retained={}", root.keep().display());
        (path, None)
    } else {
        (path, Some(root))
    }
}

fn counters<H>(resident: &ScaleSession<H>, images: &ImageRegistry) -> serde_json::Value
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    let residency = resident.residency().unwrap_or_default();
    let (functions, code_bytes) = resident.codegen_totals().unwrap_or_default();
    serde_json::json!({
        "compiler_submissions": tidepool_extract_cmd::extract_spawn_count(),
        "image_elections": images.misses(), "image_hits": images.hits(),
        "codegen_functions": functions, "codegen_bytes": code_bytes,
        "programs": residency.programs, "block_words": residency.block_words,
        "persistent_roots": residency.persistent_roots, "handles": residency.handles,
        "parked": residency.parked,
        "static_regions": residency.static_regions,
        "descriptor_rows": residency.descriptor_rows,
        "callable_rows": residency.callable_rows, "enter_rows": residency.enter_rows,
    })
}

fn measured_duration<T, H>(
    resident: &mut ScaleSession<H>,
    images: &ImageRegistry,
    scenario: (usize, usize),
    phase: &str,
    item: Option<usize>,
    action: impl FnOnce(&mut ScaleSession<H>) -> T,
) -> (T, u128)
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    let before = counters(resident, images);
    let started = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(resident)));
    let elapsed_ns = started.elapsed().as_nanos();
    eprintln!(
        "protected-scale {}",
        serde_json::json!({
            "schema": 1, "prefix": scenario.0, "baseline": scenario.1,
            "phase": phase, "item": item, "elapsed_ns": elapsed_ns,
            "completed": result.is_ok(),
            "before": before, "after": counters(resident, images),
        })
    );
    match result {
        Ok(value) => (value, elapsed_ns),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn measured<T, H>(
    resident: &mut ScaleSession<H>,
    images: &ImageRegistry,
    scenario: (usize, usize),
    phase: &str,
    item: Option<usize>,
    action: impl FnOnce(&mut ScaleSession<H>) -> T,
) -> T
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    measured_duration(resident, images, scenario, phase, item, action).0
}

pub(in crate::session) fn execute_cell<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: usize,
    publication_target: &ScalePublication,
) -> Duration
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    execute_cell_with_authority_checks(
        resident,
        public,
        effects,
        images,
        scenario,
        label,
        source,
        declarations,
        publication_target,
        AuthorityChecks::Configured,
    )
}

#[derive(Clone, Copy)]
pub(super) enum AuthorityChecks<'a> {
    Configured,
    RefusalBranches,
    TypedEntryRefusalBranches(&'static str),
    CompilerWork(&'a dyn Fn(&tidepool_toolchain::checked_cell::CellProgram, &str)),
    PrivateAuthoredLifetime(tidepool_repr::SessionModule),
    SegmentWorkCounts(SegmentWorkShape),
    NativeEmissionOwnersAbsent(&'a std::collections::BTreeSet<(String, String)>),
}

#[derive(Clone, Copy)]
pub(super) enum SegmentWorkShape {
    CaptureChain(usize),
    IndependentActions(usize),
}

impl SegmentWorkShape {
    fn item_count(self) -> usize {
        match self {
            Self::CaptureChain(count) | Self::IndependentActions(count) => count,
        }
    }
}

pub(super) enum CellDeclarationExpectation {
    Total(usize),
    CapturedAt { name: &'static str, line: usize },
}

fn assert_checked_native_entries<H>(
    resident: &ScaleSession<H>,
    public: ScopeId,
    checked: &CellCheck,
    program: &tidepool_toolchain::checked_cell::CellProgram,
) where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    assert!(
        checked.pins.is_empty(),
        "PROGRAM4 must not issue legacy pins"
    );
    assert!(
        !checked.expression_plans.is_empty(),
        "the native control must include an actual observation"
    );
    assert!(
        !checked.items[0].verdict.binders.is_empty(),
        "the native control must start with a captured binding"
    );
    let before = tidepool_extract_cmd::extract_spawn_count();
    let visibility = resident.public_visibility_snapshot_in(public).unwrap();
    let refuse = |edited: CellCheck| {
        for index in 0..checked.items.len() {
            checked.checked_item(index).unwrap();
        }
        assert!(matches!(
            edited.checked_item(0),
            Err(CompileError::ExtractFailed(message))
                if message == "checked cell: checked item body, verdict, pins or expression plan was edited"
        ));
        assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before);
        assert_eq!(
            resident.public_visibility_snapshot_in(public).unwrap(),
            visibility
        );
    };
    let mut edited = checked.clone();
    edited.expression_plans.clear();
    refuse(edited);
    let mut edited = checked.clone();
    edited
        .expression_plans
        .push(edited.expression_plans[0].clone());
    refuse(edited);
    let mut edited = checked.clone();
    let mut extra = edited.expression_plans[0].clone();
    extra.key.push_str("_extra");
    edited.expression_plans.push(extra);
    refuse(edited);
    let mut edited = checked.clone();
    edited.expression_plans[0].key.push_str("_edited");
    refuse(edited);
    let mut edited = checked.clone();
    edited.expression_plans[0].type_display.push_str(" edited");
    refuse(edited);
    let mut edited = checked.clone();
    edited.expression_plans[0].lift = match edited.expression_plans[0].lift {
        ExpressionLift::Pure => ExpressionLift::Effectful,
        ExpressionLift::Effectful => ExpressionLift::Pure,
    };
    refuse(edited);
    let mut edited = checked.clone();
    edited.expression_plans[0].heads.push(NominalHead {
        unit: "foreign-unit".into(),
        module: "Foreign.Module".into(),
        name: "ForeignType".into(),
    });
    refuse(edited);
    let mut edited = checked.clone();
    edited.pins.push(CheckedBinderPin {
        key: "__tidepool_cell_pin_0_firstPlannedValue".into(),
        ty: "Int".into(),
        heads: Vec::new(),
    });
    refuse(edited);
    let mut edited = checked.clone();
    edited.items[0].source.push_str(" edited");
    refuse(edited);
    let mut edited = checked.clone();
    edited.items[0].verdict.binders.clear();
    refuse(edited);
    for index in 0..checked.items.len() {
        checked.checked_item(index).unwrap();
    }
    assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before);
    let native_items = program
        .items()
        .iter()
        .filter(|item| item.native().is_some())
        .collect::<Vec<_>>();
    assert!(
        native_items.len() >= 2,
        "the root substitution control needs two actually compiled roots"
    );
    let first = native_items[0];
    let second = native_items[1];
    let first_native = first.native().unwrap();
    let second_target = second.native().unwrap().target_owned();
    assert_ne!(
        first_native.typed_entry().entry(),
        second.native().unwrap().typed_entry().entry()
    );
    let table = first_native.table();
    let turn: ciborium::value::Value =
        ciborium::de::from_reader(first.native_turn_bytes().unwrap()).unwrap();
    let fields = turn.as_array().unwrap()[1].as_array().unwrap();
    let sites = tidepool_toolchain::artifacts::decode_turn_yield_sites(&fields[3]).unwrap();
    let context = first_native
        .original_execution_context(&first_native.target_owned(), table, &sites)
        .unwrap();
    let requirements = context
        .artifact_view()
        .native_requirements_from_roots(&[first_native
            .typed_entry()
            .native_requirement_root()
            .expect("HOME fixture")])
        .unwrap();
    assert!(
        !requirements.bindings.is_empty(),
        "the first entry requires an actual admitted baseline binding"
    );
    assert!(
        requirements
            .bindings
            .iter()
            .all(
                |requirement| Some(requirement.generation) != first_native.generation()
                    && Some(requirement.generation) != second.native().unwrap().generation()
            ),
        "selected first entry must exclude later captures in the same complete original"
    );
    assert!(
        first_native
            .original_execution_context(&second_target, &table, &sites)
            .is_err(),
        "a genuine other item root cannot substitute for the sealed native entry"
    );
}

pub(super) fn assert_checked_capture_refusals(
    compiled: &CompiledTurn,
    reservation: &Arc<crate::session::RuntimeCheckedItemAdmission>,
) {
    let proof = compiled
        .certification
        .as_ref()
        .unwrap()
        .checked_execution()
        .unwrap();
    let actual = reservation
        .snapshot()
        .actual_retained_imports()
        .collect::<Vec<_>>();
    proof
        .validate_required_native_imports(actual.iter().copied())
        .unwrap();
    proof
        .validate_settled_native_bindings(reservation.snapshot().settled_native_bindings())
        .unwrap();
    let context = proof
        .original_execution_context(&compiled.prepared(), &compiled.table(), &compiled.asks)
        .unwrap();
    let requirements = context
        .artifact_view()
        .native_requirements_from_roots(&[proof
            .typed_entry()
            .native_requirement_root()
            .expect("HOME fixture")])
        .unwrap();
    let settled = reservation
        .snapshot()
        .settled_native_bindings()
        .collect::<Vec<_>>();
    let required = requirements
        .bindings
        .iter()
        .find(|requirement| {
            settled.iter().any(|(_, identity, generation, _)| {
                *identity == &requirement.identity && *generation == requirement.generation
            })
        })
        .expect("the second entry requires a genuinely completed earlier capture");
    // The compiler may also emit this capture as a direct global.
    // This control checks missing and stale completed bindings at
    // the authenticated entry; transitive-only closure selection
    // is covered by the artifact inventory's deterministic graph.

    let missing = actual
        .iter()
        .copied()
        .filter(|(identity, generation)| {
            *identity != &required.identity || *generation != required.generation
        })
        .collect::<Vec<_>>();
    assert!(missing.len() < actual.len());
    assert!(matches!(proof.validate_required_native_imports(missing),
                    Err(CompileError::CompilerEvidence(error))
                    if matches!(error.as_ref(), tidepool_toolchain::certified_products::CertificationError::Mismatch(_))));
    let stale = actual
        .iter()
        .map(|(identity, generation)| {
            (
                *identity,
                *generation ^ u64::from(*identity == &required.identity),
            )
        })
        .collect::<Vec<_>>();
    assert!(matches!(proof.validate_required_native_imports(stale),
                    Err(CompileError::CompilerEvidence(error))
                    if matches!(error.as_ref(), tidepool_toolchain::certified_products::CertificationError::Mismatch(_))));
    let edited = settled
        .iter()
        .map(|(name, identity, generation, identifier)| {
            (
                *name,
                *identity,
                *generation,
                *identifier ^ u64::from(*identity == &required.identity),
            )
        })
        .collect::<Vec<_>>();
    assert!(
        matches!(proof.validate_settled_native_bindings(edited),
            Err(CompileError::ExtractFailed(reason))
                if reason == "checked cell: prepared import lacks its exact completed native binding"),
        "transitive same-cell capture must retain its exact settled native identifier"
    );
    proof.validate_required_native_imports(actual).unwrap();
    proof.validate_settled_native_bindings(settled).unwrap();
}

fn assert_segment_shape(
    program: &tidepool_toolchain::checked_cell::CellProgram,
    shape: SegmentWorkShape,
) {
    use tidepool_toolchain::checked_cell::CheckedTypedSegmentBody;
    let count = shape.item_count();
    assert_eq!(program.typed_segments().len(), 1);
    let segment = &program.typed_segments()[0];
    assert_eq!(segment.items().len(), count);
    assert_eq!(program.items().len(), count);
    assert!(segment
        .items()
        .iter()
        .all(|item| matches!(item.body(), CheckedTypedSegmentBody::Action { .. })));
    let entries = program
        .items()
        .iter()
        .map(|item| item.native().unwrap().typed_entry().entry())
        .map(|entry| (&entry.unit, &entry.module, &entry.occurrence))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        entries.len(),
        count,
        "each item must have its own actual entry"
    );
    for (index, item) in program.items().iter().enumerate() {
        let native = item.native().unwrap();
        let target = native.target_owned();
        let table = native.table();
        let turn: ciborium::value::Value =
            ciborium::de::from_reader(item.native_turn_bytes().unwrap()).unwrap();
        let fields = turn.as_array().unwrap()[1].as_array().unwrap();
        let sites = tidepool_toolchain::artifacts::decode_turn_yield_sites(&fields[3]).unwrap();
        let context = native
            .original_execution_context(&target, table, &sites)
            .unwrap();
        // The entry stub can call a selected original helper that demands
        // a live capture. Inspect that sealed group closure, not the
        // stub's direct globals or every group in the source capsule.
        let root = native
            .typed_entry()
            .native_requirement_root()
            .expect("HOME fixture");
        assert!(matches!(
            root,
            tidepool_toolchain::artifact_inventory::NativeRequirementRoot::Group { .. }
        ));
        let dependencies = context
            .artifact_view()
            .native_binding_requirements_from_roots(&[root])
            .unwrap();
        let prior_captures = program.items()[..index]
            .iter()
            .flat_map(|prior| {
                let DecodedTurnOut::Bind { bound, .. } = decode_checked_turn_out(prior).unwrap()
                else {
                    panic!("the count gate's prior action must issue actual bindings");
                };
                let prior_native = prior.native().unwrap();
                let unit = prior_native.typed_entry().entry().unit.clone();
                bound.into_iter().map(move |binder| {
                    (
                        unit.clone(),
                        binder.module,
                        binder.name,
                        prior_native.value_generation().unwrap(),
                    )
                })
            })
            .collect::<Vec<_>>();
        assert!(
            dependencies.iter().all(|global| {
                prior_captures
                    .iter()
                    .any(|(unit, module, name, generation)| {
                        global.identity.unit == *unit
                            && global.identity.module == *module
                            && global.identity.namespace == "value"
                            && global.identity.occurrence == *name
                            && global.identity.record_parent.is_none()
                            && global.generation == *generation
                    })
            }),
            "the actual item target must demand only exact captures from its prior plan prefix"
        );
        if index == 0 {
            assert!(
                dependencies.is_empty(),
                "the first action has no produced inputs"
            );
        } else if matches!(shape, SegmentWorkShape::CaptureChain(_)) {
            let prior = &program.items()[index - 1];
            let DecodedTurnOut::Bind { bound, .. } = decode_checked_turn_out(prior).unwrap() else {
                panic!("the count gate's prior action must issue an actual binding");
            };
            assert_eq!(bound.len(), 1);
            let matching = dependencies
                .iter()
                .filter(|global| {
                    global.identity.unit == prior.native().unwrap().typed_entry().entry().unit
                        && global.identity.module == bound[0].module
                        && global.identity.namespace == "value"
                        && global.identity.occurrence == bound[0].name
                        && global.identity.record_parent.is_none()
                        && Some(global.generation) == prior.native().unwrap().generation()
                })
                .count();
            assert_eq!(
                    matching, 1,
                    "the actual item root must retain the exact prior compiler-issued capture generation"
                );
        }
    }
}

fn world_prepare_ledger(requests: &[CompilerRequest]) -> String {
    use std::io::BufRead;
    let path = PathBuf::from(std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT").unwrap())
        .join("compiler/compiler.jsonl");
    let mut reader = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut record = String::new();
    let mut ledger = String::new();
    let mut handed_off = BTreeSet::new();
    let mut preparations = 0;
    while handed_off.len() < requests.len() {
        reader.read_line(&mut record).unwrap();
        if !record.ends_with('\n') {
            assert!(
                Instant::now() < deadline,
                "missing physical World response for {requests:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let row: serde_json::Value = serde_json::from_str(&record).unwrap();
        record.clear();
        let span = &row["span"];
        if span["execution_layer"] != "physical" {
            continue;
        }
        let Some(index) = requests.iter().position(|request| {
            span["compile_request"] == request.compile_request
                && span["daemon_epoch"] == request.daemon_epoch
                && span["admission_id"] == request.admission_id
                && span["request_ordinal"] == request.request_ordinal
        }) else {
            continue;
        };
        let preparing = span["request_mode"] == "world_cell_prepare";
        let fields = &row["fields"];
        if let Some(line) = fields["line"].as_str().filter(|_| preparing) {
            ledger.push_str(line);
            ledger.push('\n');
        }
        if fields["phase"] == "compiler_response_handoff" {
            assert_eq!(fields["delivered"], true);
            assert!(handed_off.insert(index), "duplicate physical handoff");
            preparations += usize::from(preparing);
        }
    }
    assert_eq!(
        preparations, 1,
        "expected exactly one physical World preparation for {requests:?}"
    );
    ledger
}

fn assert_compiler_work(
    program: &tidepool_toolchain::checked_cell::CellProgram,
    ledger: &str,
    expected_shape: Option<SegmentWorkShape>,
) {
    if let Some(shape) = expected_shape {
        assert_segment_shape(program, shape);
    }

    let mut owners = std::collections::BTreeMap::new();
    for item in program.items() {
        let owner = match item.checked_item().requirement() {
            CheckedItemRequirement::PureDiscard => {
                assert!(item.native().is_none());
                continue;
            }
            CheckedItemRequirement::Executable => {
                let entry = item.native().unwrap().typed_entry().entry();
                (entry.unit.clone(), entry.module.clone(), "typed_segment")
            }
            CheckedItemRequirement::Declaration => {
                let declaration = item.checked_item().planned_declaration().unwrap();
                let owner = declaration.product().owner();
                (
                    owner.unit.clone(),
                    owner.module.clone(),
                    "world_original_declaration",
                )
            }
        };
        if let Some(previous) = owners.insert((owner.0, owner.1), owner.2) {
            assert_eq!(previous, owner.2);
        }
    }
    assert!(!owners.is_empty());
    if expected_shape.is_some() {
        assert_eq!(
            owners.len(),
            1,
            "one segment must retain one original source owner"
        );
    }
    let rows = ledger
        .lines()
        .filter_map(|line| line.strip_prefix("tidepool-reuse "))
        .map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap())
        .collect::<Vec<_>>();
    for ((unit, module), purpose) in &owners {
        let mut cycle = None;
        for stage in ["source_frontend", "finalized_core"] {
            let work = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    row["unit"] == *unit
                        && row["module"] == *module
                        && row["purpose"] == *purpose
                        && row["stage"] == stage
                        && row["decision"] == "work"
                })
                .collect::<Vec<_>>();
            assert_eq!(
                work.len(),
                1,
                "expected fresh {unit}:{module} {stage} work for {purpose}"
            );
            let (work_index, row) = work[0];
            assert_eq!(row["schema"], 1);
            assert_eq!(row["items"], 1);
            assert_eq!(row["version_kind"], "source_fingerprint");
            assert!(!row["version"].as_str().unwrap().is_empty());
            let actual_cycle = row["cycle"].as_u64().unwrap();
            if let Some(previous) = cycle.replace(actual_cycle) {
                assert_eq!(actual_cycle, previous, "stages must belong to one attempt");
            }
            let complete = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    row["cycle"] == actual_cycle
                        && row["purpose"] == *purpose
                        && row["stage"] == stage
                        && row["decision"] == "complete"
                })
                .collect::<Vec<_>>();
            assert_eq!(complete.len(), 1, "missing or repeated stage completion");
            assert!(complete[0].0 > work_index);
            assert_eq!(complete[0].1["reason"], "stage_complete");
            assert!(complete[0].1["unit"].is_null() && complete[0].1["module"].is_null());
        }
        let cycle = cycle.unwrap();
        let dependency_counts = ["source_frontend", "finalized_core"].map(|stage| {
            rows.iter()
                .filter(|row| {
                    row["cycle"] == cycle
                        && row["purpose"] == *purpose
                        && row["stage"] == stage
                        && row["decision"] == "work"
                        && !(row["unit"] == *unit && row["module"] == *module)
                })
                .count()
        });
        eprintln!(
            "typed-segment-work {}",
            serde_json::json!({
                "admission": program.admission_digest(), "unit": unit, "module": module,
                "cycle": cycle, "purpose": purpose, "target_frontends": 1,
                "target_finalizations": 1, "dependency_frontends": dependency_counts[0],
                "dependency_finalizations": dependency_counts[1],
                "items": expected_shape.map(SegmentWorkShape::item_count),
            })
        );
    }
    for (unit, module) in owners.keys() {
        let prefix =
            format!("tidepool-count name=world.cell.source_frontends.{unit}:{module} count=");
        let counts = ledger
            .lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .map(|rest| {
                rest.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(counts, [1], "one actual World frontend for {unit}:{module}");
    }
}

fn execute_cell_with_authority_checks<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: usize,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
) -> Duration
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    try_execute_cell_with_authority_checks(
        resident,
        public,
        effects,
        images,
        scenario,
        label,
        source,
        declarations,
        publication_target,
        authority_checks,
    )
    .unwrap()
}

fn try_execute_cell_with_authority_checks<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: usize,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
) -> Result<Duration, ResidentError>
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    try_execute_cell_with_template_imports(
        resident,
        public,
        effects,
        images,
        scenario,
        label,
        source,
        declarations,
        publication_target,
        authority_checks,
        &SourceImports::new(),
    )
    .map(|(elapsed, _)| elapsed)
}

fn try_execute_cell_with_template_imports<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: usize,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
    template_imports: &SourceImports,
) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError>
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    try_execute_cell_with_template_imports_expectation(
        resident,
        public,
        effects,
        images,
        scenario,
        label,
        source,
        CellDeclarationExpectation::Total(declarations),
        publication_target,
        authority_checks,
        template_imports,
        None,
    )
}

fn try_execute_cell_with_template_imports_expectation<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: CellDeclarationExpectation,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
    template_imports: &SourceImports,
    expected_observation: Option<i64>,
) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError>
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    try_execute_cell_with_template_imports_expectation_observed(
        resident,
        public,
        effects,
        images,
        scenario,
        label,
        source,
        declarations,
        publication_target,
        authority_checks,
        template_imports,
        expected_observation,
        |_| {},
    )
}

fn try_execute_cell_with_template_imports_expectation_observed<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: CellDeclarationExpectation,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
    template_imports: &SourceImports,
    expected_observation: Option<i64>,
    observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError>
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    let recipe = crate::session::world_cell_test_support::InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    try_execute_cell_with_recipe_observed(
        resident,
        public,
        &recipe,
        images,
        scenario,
        label,
        source,
        declarations,
        publication_target,
        authority_checks,
        template_imports,
        expected_observation,
        observe,
    )
}

pub(super) fn try_execute_cell_with_recipe_observed<H>(
    resident: &mut ScaleSession<H>,
    public: ScopeId,
    recipe: &crate::session::world_cell_test_support::InputRecipe,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: CellDeclarationExpectation,
    publication_target: &ScalePublication,
    authority_checks: AuthorityChecks<'_>,
    template_imports: &SourceImports,
    expected_observation: Option<i64>,
    observe: impl FnOnce(&tidepool_toolchain::checked_cell::CellProgram),
) -> Result<(Duration, Vec<Arc<PreparedProgram>>), ResidentError>
where
    H: crate::DispatchEffect<QuietOutput> + Send,
{
    use crate::session::resident::world_cell_test_support::{
        adopt_fixture_pure_discard, bootstrap_world_for, fixture_cell_recipe,
        plan_fixture_specification_for, source_action_with_original,
    };
    let cell_started = Instant::now();
    let previous_context = resident.run_context();
    let public_source = resident.adopt_initial_notebook_scope(public)?;
    let original = public_source.original_source().clone();
    measured(
        resident,
        images,
        scenario,
        &format!("{label}.world_bootstrap"),
        None,
        |resident| {
            bootstrap_world_for(resident, recipe, &public_source);
        },
    );
    let mut expected_public_winners: std::collections::BTreeMap<_, _> = resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings
        .into_iter()
        .collect();
    let execution = Arc::new(source_action_with_original(
        resident,
        original.clone(),
        |resident, _| match publication_target {
            ScalePublication::Ephemeral => resident.begin_private_execution(public),
            ScalePublication::Durable { owner, .. } => {
                resident.begin_durable_private_execution(owner, public)
            }
        },
    )?);
    let result = (|| {
        // The plan helper supplies the actual predecessor and captured inputs
        // from this execution's prepared snapshot.
        let specification = fixture_cell_recipe(recipe, source, template_imports);
        let admission = measured(
            resident,
            images,
            scenario,
            &format!("{label}.parse"),
            None,
            |resident| plan_fixture_specification_for(resident, specification, execution.clone()),
        )
        .map_err(|error| match error {
            crate::session::WorldInspectionError::Runtime(crate::RuntimeError::Compile(error)) => {
                ResidentError::Session(crate::session::SessionError::Compile(error))
            }
            crate::session::WorldInspectionError::Runtime(error) => ResidentError::Run(error),
            other => panic!("scaling fixture World observation failed: {other:?}"),
        })?;
        let plan = admission.world_reservation().plan();
        use tidepool_toolchain::cell_plan::ParsedCellPlanKind;
        match declarations {
            CellDeclarationExpectation::Total(expected) => assert_eq!(
                plan.items()
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.kind(),
                            ParsedCellPlanKind::Prologue | ParsedCellPlanKind::Declaration
                        )
                    })
                    .count(),
                expected
            ),
            CellDeclarationExpectation::CapturedAt { name, line } => {
                let declarations = plan
                    .items()
                    .iter()
                    .filter(|item| item.kind() == ParsedCellPlanKind::Declaration)
                    .collect::<Vec<_>>();
                let [declaration] = declarations.as_slice() else {
                    panic!("capture requires one authored declaration group: {declarations:?}");
                };
                assert_eq!(declaration.binders(), [name]);
                assert_eq!(declaration.span().start_line(), line);
                assert_eq!(declaration.span().end_line(), line + 1);
                assert_eq!(
                    declaration.source_ordinals().len(),
                    2,
                    "the adjacent authored signature and equation must share a declaration group"
                );
                let prologues = plan
                    .items()
                    .iter()
                    .filter(|item| item.kind() == ParsedCellPlanKind::Prologue)
                    .collect::<Vec<_>>();
                assert!(prologues.len() <= 1);
                for prologue in prologues {
                    assert!(prologue.index() < declaration.index());
                    assert_eq!(prologue.span().start_line(), 1);
                    assert!(prologue.source().is_empty() && prologue.binders().is_empty());
                }
            }
        }
        let compile_cell = || match authority_checks {
            AuthorityChecks::NativeEmissionOwnersAbsent(old_owners) => {
                compile_cell_program_admitted_native_emission_controls(
                    admission.clone(),
                    old_owners,
                )
            }
            AuthorityChecks::TypedEntryRefusalBranches(test_name) => {
                compile_cell_program_admitted_receipt_controls(admission.clone(), test_name)
            }
            AuthorityChecks::CompilerWork(_) | AuthorityChecks::SegmentWorkCounts(_) => {
                let observer = CellRequestObserver::default();
                let active = observer.begin(label, source);
                let result = tracing::subscriber::with_default(
                    tracing_subscriber::registry().with(observer.clone()),
                    || {
                        tidepool_testing::with_settlement(|settlement| {
                            compile_cell_program_admitted(admission.clone(), settlement)
                        })
                    },
                );
                let capture = active.finish();
                if let Ok((_, program)) = &result {
                    let ledger = world_prepare_ledger(&capture.compiler_requests);
                    let shape = match authority_checks {
                        AuthorityChecks::SegmentWorkCounts(shape) => Some(shape),
                        _ => None,
                    };
                    assert_compiler_work(program, &ledger, shape);
                    if let AuthorityChecks::CompilerWork(observe) = authority_checks {
                        observe(program, &ledger);
                    }
                }
                result
            }
            _ => tidepool_testing::with_settlement(|settlement| {
                compile_cell_program_admitted(admission.clone(), settlement)
            }),
        };
        if matches!(authority_checks, AuthorityChecks::RefusalBranches) {
            struct RestoreDeployment(std::ffi::OsString);
            impl Drop for RestoreDeployment {
                fn drop(&mut self) {
                    std::env::set_var("TIDEPOOL_COMPILER_DEPLOYMENT", &self.0);
                }
            }
            let configured = std::env::var_os("TIDEPOOL_COMPILER_DEPLOYMENT")
                .expect("vertical test requires configured deployment");
            let guard = RestoreDeployment(configured.clone());
            let before = tidepool_extract_cmd::extract_spawn_count();
            std::env::remove_var("TIDEPOOL_COMPILER_DEPLOYMENT");
            assert!(
                compile_cell().is_err(),
                "unconfigured planned compile must refuse admission"
            );
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before);
            let mut mismatch: serde_json::Value =
                serde_json::from_slice(&std::fs::read(configured).unwrap()).unwrap();
            let producer = mismatch["producer_identity"].as_array_mut().unwrap();
            producer[0] = serde_json::json!(producer[0].as_u64().unwrap() ^ 1);
            let wrong = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(wrong.path(), serde_json::to_vec(&mismatch).unwrap()).unwrap();
            std::env::set_var("TIDEPOOL_COMPILER_DEPLOYMENT", wrong.path());
            assert!(
                compile_cell().is_err(),
                "wrong producer planned compile must refuse admission"
            );
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before);
            drop(guard);
        }
        let (checked, program) = measured(
            resident,
            images,
            scenario,
            &format!("{label}.compile_cell"),
            None,
            |_| compile_cell(),
        )
        .map_err(|failure| match failure.cause {
            crate::session::CellCheckCause::Compiler(error) => {
                crate::session::SessionError::Compile(error)
            }
            crate::session::CellCheckCause::SourceAdmission(error) => {
                crate::session::SessionError::SourceAdmission(error)
            }
            crate::session::CellCheckCause::Session(error) => *error,
        })?;
        observe(&program);
        assert!(!checked.items.is_empty());
        if matches!(
            authority_checks,
            AuthorityChecks::TypedEntryRefusalBranches(_)
        ) {
            assert_checked_native_entries(resident, public, &checked, &program);
        }

        eprintln!(
            "protected-scale {}",
            serde_json::json!({
                "schema": 1, "prefix": scenario.0, "baseline": scenario.1,
                "phase": format!("{label}.checked_inventory"),
                "binder_counts": (0..checked.items.len())
                    .map(|index| checked.checked_item(index).unwrap().binders().len())
                    .collect::<Vec<_>>(),
            })
        );
        // Keep the actual compiler products for owner tests that inspect structural
        // link contracts. These are observations of admitted output, not authority.
        let native_targets = program
            .items()
            .iter()
            .filter_map(|item| item.native().map(|native| native.target_owned()))
            .collect();

        let output = program.world_program();
        eprintln!(
            "protected-scale {}",
            serde_json::json!({
                "schema": 1, "prefix": scenario.0, "baseline": scenario.1,
                "phase": format!("{label}.world_output_observation"),
                "items": output.items().len(),
                "response_diagnostic_bytes": output.compiler_observation().stderr().len(),
                "warnings": output.compiler_observation().diagnostics().len(),
            })
        );
        let prefix = resident
            .begin_cell_program(program)
            .unwrap()
            .expect("nonempty compiled cell has an ordered prefix");
        if matches!(
            authority_checks,
            AuthorityChecks::TypedEntryRefusalBranches(_)
        ) {
            assert!(checked.items.len() >= 2);
            let before = resident.public_visibility_snapshot_in(public).unwrap();
            let wrong = checked.checked_item(1).unwrap();
            assert!(matches!(
                source_action_with_original(resident, original.clone(), |resident, _| resident
                    .admit_checked_item(prefix.clone(), wrong)),
                Err(crate::session::SessionError::StaleStagedDeclaration)
            ));
            assert_eq!(
                resident.public_visibility_snapshot_in(public).unwrap(),
                before
            );
        }
        let submissions_before_effects = tidepool_extract_cmd::extract_spawn_count();
        let mut expected_observation_seen = false;
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..Default::default()
            })
            .unwrap();
        for index in 0..checked.items.len() {
            let item = checked.checked_item(index).unwrap();
            let reservation =
                source_action_with_original(resident, original.clone(), |resident, _| {
                    resident.admit_checked_item(prefix.clone(), item.clone())
                })?;
            if item.requirement() == CheckedItemRequirement::PureDiscard {
                measured(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.pure_discard"),
                    Some(index),
                    |resident| {
                        source_action_with_original(resident, original.clone(), |resident, _| {
                            adopt_fixture_pure_discard(resident, reservation)
                        })
                    },
                )?;
            } else if item.requirement() == CheckedItemRequirement::Declaration {
                let generation = reservation
                    .generation()
                    .expect("authored declaration generation");
                measured(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.adopt"),
                    Some(index),
                    |resident| {
                        source_action_with_original(resident, original.clone(), |resident, _| {
                            resident.adopt_checked_declaration(reservation)
                        })
                        .unwrap();
                    },
                );
                if let AuthorityChecks::PrivateAuthoredLifetime(binding_module) = authority_checks {
                    let context = resident
                        .compile_view_in(execution.private_scope())
                        .unwrap()
                        .exact_declaration_context()
                        .unwrap()
                        .clone();
                    let original = context.authored_native_root(generation.0).unwrap();
                    assert!(context.artifact_view().artifact_ids().contains(&original));
                    assert!(
                    context
                        .artifact_view()
                        .selected_native_groups()
                        .iter()
                        .all(|group| group.artifact != original),
                    "the lexical projection retains authored custody without selecting its body"
                );
                    let ScalePublication::Durable { recovery, .. } = publication_target else {
                        panic!("private authored lifetime requires durable recovery");
                    };
                    let domain = crate::session::RecoveryDomainId::Root;
                    let state = recovery.store.read_domain(domain).unwrap().unwrap();
                    let graph = crate::session::recovery::RecoveryGraph::hydrate_domain(
                        recovery.store.clone(),
                        domain,
                        &state,
                    )
                    .unwrap();
                    let node = graph.node(generation).unwrap().unwrap();
                    assert_eq!(
                        node.kind,
                        crate::session::recovery::RecoveryNodeKind::Authored
                    );
                    assert!(matches!(
                        node.state,
                        crate::session::recovery::RecoveryNodeState::LiveValueDependency { .. }
                    ));
                    assert!(node
                        .live_dependencies
                        .iter()
                        .any(|dependency| matches!(dependency,
                    crate::session::recovery::RecoveryLiveDependency::NativeBinding {
                        binding, generation, ..
                    } if binding.unit == "main"
                        && binding.module == binding_module.module_name()
                        && binding.occurrence == "x"
                        && *generation == binding_module.gen().0)));
                    super::super::recovery_hydration::validate_recovery_native_markers(
                        &node, &context,
                    )
                    .unwrap();
                    let mut missing = (*node).clone();
                    missing.live_dependencies.clear();
                    missing.state =
                        crate::session::recovery::RecoveryNodeState::ExactArtifactClosure;
                    assert!(
                        super::super::recovery_hydration::validate_recovery_native_markers(
                            &missing, &context,
                        )
                        .is_err(),
                        "hydration must independently reject omitted authored lifetime markers"
                    );
                }
            } else {
                let TurnResult::Bind {
                    bound, compiled, ..
                } = measured(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.native_materialize"),
                    Some(index),
                    |_| consume_cell_program_item(reservation.clone()).unwrap(),
                )
                else {
                    panic!("checked native item did not return its binding recipe")
                };
                if matches!(
                    authority_checks,
                    AuthorityChecks::TypedEntryRefusalBranches(_)
                ) && index == 1
                {
                    assert_checked_capture_refusals(&compiled, &reservation);
                }

                if item.kind() == CheckedItemKind::Bind {
                    assert_eq!(
                        bound
                            .iter()
                            .map(|binder| binder.name.as_str())
                            .collect::<Vec<_>>(),
                        item.binders()
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>(),
                        "native recipe must preserve the complete checked binder inventory"
                    );
                    let outcome = measured(
                        resident,
                        images,
                        scenario,
                        &format!("{label}.native_bind"),
                        Some(index),
                        |resident| {
                            if bound.is_empty() {
                                source_action_with_original(
                                    resident,
                                    original.clone(),
                                    |resident, settlement| {
                                        resident.run_discarding_result(compiled.code(), settlement)
                                    },
                                )
                            } else if bound.len() == 1 {
                                source_action_with_original(
                                    resident,
                                    original.clone(),
                                    |resident, settlement| {
                                        resident.run_bind_with_sites(
                                            &bound[0].name,
                                            compiled.code(),
                                            &bound[0],
                                            reservation.value_generation().unwrap(),
                                            settlement,
                                        )
                                    },
                                )
                            } else {
                                source_action_with_original(
                                    resident,
                                    original.clone(),
                                    |resident, settlement| {
                                        resident.run_projected_bind_with_sites(
                                            label,
                                            compiled.code(),
                                            &bound,
                                            reservation.value_generation().unwrap(),
                                            settlement,
                                        )
                                    },
                                )
                            }
                        },
                    )?;
                    if bound.len() != 1 {
                        assert!(matches!(
                            outcome,
                            crate::session::ResidentOutcome::CompletedWithoutResult { .. }
                        ), "empty and projected binds must complete without presentation: {outcome:?}");
                    }
                } else {
                    let observed = measured(
                        resident,
                        images,
                        scenario,
                        &format!("{label}.native_observe"),
                        Some(index),
                        |resident| {
                            source_action_with_original(
                                resident,
                                original.clone(),
                                |resident, settlement| {
                                    resident.run_discarding_result(compiled.code(), settlement)
                                },
                            )
                        },
                    );
                    assert_eq!(
                        tidepool_extract_cmd::extract_spawn_count(),
                        submissions_before_effects
                    );
                    let outcome = observed?;
                    if let Some(expected) = expected_observation {
                        assert!(
                            matches!(
                                outcome,
                                crate::session::ResidentOutcome::CompletedWithoutResult { .. }
                            ),
                            "guarded integer {expected} capture did not complete: {outcome:?}"
                        );
                        assert!(bound.is_empty(), "expressions have no result binder");
                        assert!(reservation.generation().is_none());
                        expected_observation_seen = true;
                    }
                }
            }
            assert_eq!(prefix.snapshot().compiler_prefix().next_item(), index + 1);
            assert_eq!(
                tidepool_extract_cmd::extract_spawn_count(),
                submissions_before_effects,
                "native execution must consume the immutable cell without compiler requests"
            );
        }
        if expected_observation.is_some() {
            assert!(
                expected_observation_seen,
                "expected source to execute through the native observation path"
            );
        }
        let private_winners = resident
            .public_visibility_snapshot_in(execution.private_scope())
            .unwrap()
            .bindings;
        let intent = measured(
            resident,
            images,
            scenario,
            &format!("{label}.freeze"),
            None,
            |resident| resident.freeze_private_execution(&execution).unwrap(),
        );
        for id in intent.native_write_ids() {
            let (name, _) = private_winners
                .iter()
                .find(|(_, winner)| winner == id)
                .expect("sealed native write must be a final private winner");
            expected_public_winners.insert(name.clone(), *id);
        }
        let publication =
            source_action_with_original(resident, original.clone(), |resident, _| {
                match publication_target {
                    ScalePublication::Ephemeral => {
                        resident.restage_ephemeral_execution_publication(intent)
                    }
                    ScalePublication::Durable { owner, .. } => {
                        resident.restage_execution_publication(owner.clone(), intent)
                    }
                }
            })?;
        let submissions_before_publication = tidepool_extract_cmd::extract_spawn_count();
        assert_eq!(
            submissions_before_publication, submissions_before_effects,
            "freezing and restaging completed native execution must issue no compiler requests"
        );
        let mut certification_requests = 0;
        let (ticket, certification_ns, stage_ns, certified_generation) = match publication {
            ExecutionPublication::Bindings(base) => {
                let (ticket, stage_ns) = measured_duration(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.metadata_stage_blocks"),
                    None,
                    |_| base.stage().unwrap(),
                );
                (ticket, None, stage_ns, None)
            }
            ExecutionPublication::Declarations(base) => {
                let reserved = base.reserved_generation();
                let (certified, certification_ns) = measured_duration(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.declaration_certification"),
                    None,
                    |resident| {
                        let span = tracing::info_span!(
                            "publication_declaration_certification",
                            reserved_generation = reserved.0,
                        );
                        let _entered = span.enter();
                        source_action_with_original(resident, original.clone(), |_, settlement| {
                            base.certify(settlement)
                        })
                        .unwrap()
                    },
                );
                let CertifiedDeclarationPublication::Accepted(accepted) = certified else {
                    panic!("actual original declaration/prefix publication was rejected")
                };
                assert_eq!(accepted.reserved_generation(), reserved);
                certification_requests = tidepool_extract_cmd::extract_spawn_count()
                    .checked_sub(submissions_before_publication)
                    .unwrap();
                assert!(
                    certification_requests <= 1,
                    "certification reuses an issued projection or issues one source-less join"
                );
                let (ticket, stage_ns) = measured_duration(
                    resident,
                    images,
                    scenario,
                    &format!("{label}.metadata_stage_blocks"),
                    None,
                    |_| accepted.stage().unwrap(),
                );
                (ticket, Some(certification_ns), stage_ns, Some(reserved))
            }
        };
        let recovery_work = ticket.recovery_work();
        let (_, publication_ns) = measured_duration(
            resident,
            images,
            scenario,
            &format!("{label}.publication_transaction_commit"),
            None,
            |resident| {
                let result = resident
                    .attempt_public_manifest(ticket, &PublicationDecision::new())
                    .map(crate::session::settled_manifest_attempt)
                    .unwrap();
                assert!(matches!(
                    (publication_target, result),
                    (ScalePublication::Ephemeral, PublicManifestCommit::Ephemeral)
                        | (
                            ScalePublication::Durable { .. },
                            PublicManifestCommit::Durable
                        )
                ));
            },
        );
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            submissions_before_publication + certification_requests,
            "staging and publishing an accepted interface must issue no compiler requests"
        );
        if let Some(generation) = certified_generation {
            assert_eq!(
                resident
                    .public_visibility_snapshot_in(public)
                    .unwrap()
                    .declaration_tip,
                generation,
                "publication installs the accepted join reservation"
            );
        }
        assert_eq!(
            resident
                .public_visibility_snapshot_in(public)
                .unwrap()
                .bindings,
            expected_public_winners.into_iter().collect::<Vec<_>>(),
            "publication must preserve prior public winners and publish sealed native writes"
        );
        // Retained snapshots and diagnostic reads do not belong to cell latency.
        let elapsed = cell_started.elapsed();
        let inventory = resident.compile_view_in(public).and_then(|view| {
            view.exact_declaration_context()
                .map(|context| context.artifact_view().inventory().metrics())
        });
        if let ScalePublication::Durable { recovery, .. } = publication_target {
            let state = recovery.state();
            let snapshot = recovery
                .store
                .path()
                .with_file_name(format!("domain-{label}.json"));
            let diagnostic = serde_json::to_vec(&state).unwrap();
            std::fs::write(&snapshot, &diagnostic).unwrap();
            eprintln!(
                "durable-performance {}",
                serde_json::json!({
                    "schema": 2, "composition": "durable-publication", "cell": label,
                    "prefix": scenario.0, "baseline": scenario.1, "completed": true,
                    "elapsed_ns": elapsed.as_nanos(), "certification_ns": certification_ns,
                    "metadata_stage_blocks_ns": stage_ns,
                    "publication_transaction_commit_ns": publication_ns,
                    "domain_state_path": snapshot, "domain_state_bytes": diagnostic.len(),
                    "domain_root": state.snapshot_root.cid().to_string(),
                    "domain_revision": state.revision.0,
                    "domain_content_revision": state.content_revision.0,
                    "allocation_ceiling": state.allocation_ceiling.0,
                    "changed_entries": recovery_work.changed_entries,
                    "staged_blocks": recovery_work.staged_blocks,
                    "staged_bytes": recovery_work.staged_bytes,
                    "offered_bytes": recovery_work.offered_bytes,
                    "serialized_value_bytes": recovery_work.serialized_bytes,
                    "cid_validation_bytes": recovery_work.cid_validation_bytes,
                    "counter_scope": "immutable-metadata-materializers",
                    "artifact_inventory": inventory,
                    "inventory_counter_scope": "shared-artifact-inventory-owner",
                })
            );
        }
        eprintln!(
            "protected-scale {}",
            serde_json::json!({
                "schema": 1, "prefix": scenario.0, "baseline": scenario.1,
                "phase": format!("{label}.artifact_inventory"), "inventory": inventory,
            })
        );
        Ok((elapsed, native_targets))
    })();
    resident.set_run_context(previous_context).unwrap();
    resident.retire_scope(execution.private_scope());
    result
}

fn execute_growth_cell(
    resident: &mut ScaleSession,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    scenario: (usize, usize),
    label: &str,
    source: &str,
    declarations: usize,
    publication: &ScalePublication,
    observer: Option<&CellRequestObserver>,
) -> Duration {
    let Some(observer) = observer else {
        return execute_cell(
            resident,
            public,
            effects,
            images,
            scenario,
            label,
            source,
            declarations,
            publication,
        );
    };
    let (elapsed, _) = with_cell_request_capture(observer, "binding_growth", label, source, || {
        Ok(execute_cell(
            resident,
            public,
            effects,
            images,
            scenario,
            label,
            source,
            declarations,
            publication,
        ))
    });
    elapsed.unwrap()
}

fn growing_prefix_with_publication(prefix: usize, baseline: usize, durable: bool) {
    tidepool_testing::eval_harness::require_extract();
    let no_daemon = std::env::var("TIDEPOOL_EXTRACT_NO_DAEMON");
    if durable {
        assert_ne!(
            no_daemon.as_deref(),
            Ok("1"),
            "durable scaling requires the resident compiler"
        );
        let socket = PathBuf::from(
            std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
                .expect("resident scaling socket"),
        );
        tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap();
    } else {
        assert_eq!(
            no_daemon.as_deref(),
            Ok("1"),
            "the historical comparison uses isolated compiler submissions"
        );
    };
    let (root_path, root_guard) = scale_workspace(durable);
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut lib = SessionLib::open(SessionId(999), &root_path, ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(effects.include_paths().to_vec());
    let publication = if durable {
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(&root_path);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        ScalePublication::Durable {
            owner: RecoveryPublicOwner::new(
                &tidepool_repr::ActorPath::parse("root/performance").unwrap(),
                1,
            )
            .unwrap(),
            recovery,
        }
    } else {
        ScalePublication::Ephemeral
    };
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let observer = durable.then(CellRequestObserver::default);
    let scenario = (prefix, baseline);
    if let ScalePublication::Durable { owner, .. } = &publication {
        measured(
            &mut resident,
            &images,
            scenario,
            "durable_initialization",
            None,
            |resident| {
                assert!(matches!(
                    resident
                        .initialize_durable_public_scope(owner.clone(), public)
                        .unwrap(),
                    PublicManifestCommit::Durable
                ));
            },
        );
    }
    execute_growth_cell(
        &mut resident,
        public,
        &effects,
        &images,
        scenario,
        "foundation",
        include_str!("fixtures/protected-scale-foundation.hs"),
        1,
        &publication,
        observer.as_ref(),
    );
    let original = resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .recovery_products()
        .to_vec();
    if baseline != 0 {
        // GHC tuples permit at most 62 fields; two 50-field items provide
        // 100 real bindings without 100 separately compiled setup items.
        let source = (0..baseline)
            .collect::<Vec<_>>()
            .chunks(50)
            .map(|indices| {
                let names = indices
                    .iter()
                    .map(|index| format!("baseline_{index:04}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let values = indices
                    .iter()
                    .map(|index| format!("({index} :: Int)"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("let ({names}) = ({values})\n")
            })
            .collect::<String>();
        execute_growth_cell(
            &mut resident,
            public,
            &effects,
            &images,
            scenario,
            "baseline",
            &source,
            0,
            &publication,
            observer.as_ref(),
        );
    }
    let mut source = String::new();
    for index in 1..=prefix {
        let previous = if index == 1 {
            "0".to_owned()
        } else {
            format!("scale_value_{:04}", index - 1)
        };
        source.push_str(
            &include_str!("fixtures/protected-scale-bind.hs")
                .replace("SCALE_BINDING", &format!("scale_value_{index:04}"))
                .replace("SCALE_PREVIOUS", &previous),
        );
    }
    if baseline == 0 {
        source.push_str(&format!("scale_value_{prefix:04}\n"));
    } else {
        source.push_str(&format!(
            "scale_value_{prefix:04} + baseline_0000 + (baseline_{:04} - {})\n",
            baseline - 1,
            baseline - 1,
        ));
    }
    execute_growth_cell(
        &mut resident,
        public,
        &effects,
        &images,
        scenario,
        "prefix",
        &source,
        0,
        &publication,
        observer.as_ref(),
    );
    let visible = resident.binding_names_in(public);
    assert_eq!(
        visible
            .iter()
            .filter(|name| name.starts_with("scale_value_"))
            .count(),
        prefix
    );
    assert_eq!(
        visible
            .iter()
            .filter(|name| name.starts_with("baseline_"))
            .count(),
        baseline
    );
    let final_view = resident.compile_view_in(public).unwrap();
    let retained = final_view
        .exact_declaration_context()
        .unwrap()
        .recovery_products();
    for product in &original {
        assert!(
            retained.contains(product),
            "the compiled original product changed during settlement"
        );
    }
    drop(resident);
    drop(root_guard);
}

fn growing_prefix(prefix: usize, baseline: usize) {
    growing_prefix_with_publication(prefix, baseline, false);
}

// The source action checks its integer before returning; expression completion
// discards the result without introducing a binding.
fn guarded_integer_capture_source(expression: &str, expected: i64) -> String {
    include_str!("fixtures/guarded-integer-capture.hs")
        .replace("__EXPRESSION__", expression)
        .replace("__EXPECTED__", &expected.to_string())
}

#[test]
fn guarded_integer_capture_rejects_wrong_native_result() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1002),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let before = resident
        .public_visibility_snapshot_in(public)
        .unwrap()
        .bindings;
    let source = guarded_integer_capture_source("41", 42);
    let error = try_execute_cell_with_template_imports_expectation(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "wrong_integer_guard",
        &source,
        CellDeclarationExpectation::Total(0),
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::new(),
        Some(42),
    )
    .expect_err("native 41 must fail its authored 42 guard before capture");
    let ResidentError::Prepared(PreparedRuntimeError::Run(
        tidepool_codegen::prepared_program::ExecutionError::Runtime(failure),
    )) = error
    else {
        panic!("wrong integer guard did not fail during native execution: {error:?}");
    };
    assert!(
        matches!(
            failure.cause,
            tidepool_codegen::host_fns::RuntimeError::RaisedException
                | tidepool_codegen::host_fns::RuntimeError::RaisedExceptionMessage(_)
        ),
        "wrong integer guard did not raise its language exception: {failure:?}"
    );
    assert_eq!(
        resident
            .public_visibility_snapshot_in(public)
            .unwrap()
            .bindings,
        before,
        "failed integer guard must publish no captured binding"
    );
}

// Only the bounded diagnostic capture emits grants. Keep the timing series
// free of per-occurrence traversal and serialization.
fn report_integer_grants(
    program: &tidepool_toolchain::checked_cell::CellProgram,
    scaffolds: &mut BTreeSet<[u8; 32]>,
) {
    use tidepool_toolchain::linked_native::NativeCodeGrant;

    let mut targets = program
        .items()
        .iter()
        .filter_map(|item| item.native_products());
    let products = targets.next().unwrap();
    let target = products.linked_native_target().unwrap();
    assert!(targets.next().is_none());
    let mut home = Vec::new();
    let mut packages = Vec::new();
    for code in target.acquired() {
        match code.grant() {
            NativeCodeGrant::Home { binding, product } => {
                let owner = product.owner();
                home.push((
                    owner.unit.clone(),
                    owner.module.clone(),
                    binding.original_ordinal,
                    target.entry_occurrence() == Some(code.occurrence()),
                    owner.product_sha256,
                ));
            }
            NativeCodeGrant::Package {
                stage_id,
                occurrence,
                ..
            } => {
                packages.push((*stage_id, occurrence));
            }
        }
    }
    assert_eq!(home.iter().filter(|row| row.3).count(), 1);
    let entry = home.iter().find(|row| row.3).unwrap().4;
    assert!(home.iter().all(|row| row.4 == entry));
    // Recovery can retain earlier cells. Only this history's actual entry
    // products may be present, even if additional bodies would go unlinked.
    scaffolds.insert(entry);
    let prepared = products
        .original_execution_context()
        .unwrap()
        .recovery_products();
    assert!(prepared
        .iter()
        .any(|body| body.owner().product_sha256 == entry));
    for body in prepared {
        assert!(
            scaffolds.contains(&body.owner().product_sha256),
            "unexpected integer support module {}",
            body.owner().module
        );
    }
    eprintln!(
        "resident-integer-grants {}",
        serde_json::json!({"home": home, "packages": packages})
    );
}

/// Compiler/native attribution only; the packaged Engine/Store gate is separate.
fn resident_capture_cells(
    count: usize,
    durable: bool,
    mut observe: impl FnMut(&tidepool_toolchain::checked_cell::CellProgram),
) {
    tidepool_testing::eval_harness::require_extract();
    assert_ne!(
        std::env::var("TIDEPOOL_EXTRACT_NO_DAEMON").as_deref(),
        Ok("1")
    );
    let socket = PathBuf::from(
        std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .expect("resident measurement requires its owned compiler socket"),
    );
    let identity = tidepool_extract_cmd::preflight_compiler_daemon(&socket)
        .expect("resident measurement cannot use direct fallback");
    let (root_path, root_guard) = scale_workspace(durable);
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut lib = SessionLib::open(SessionId(1000), &root_path, ModuleEnv::standalone_default())
        .unwrap()
        .with_validation_include(effects.include_paths().to_vec());
    let publication = if durable {
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(&root_path);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        ScalePublication::Durable {
            owner: RecoveryPublicOwner::new(
                &tidepool_repr::ActorPath::parse("root/performance").unwrap(),
                1,
            )
            .unwrap(),
            recovery,
        }
    } else {
        ScalePublication::Ephemeral
    };
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let observer = CellRequestObserver::default();
    if let ScalePublication::Durable { owner, .. } = &publication {
        measured(
            &mut resident,
            &images,
            (0, 0),
            "durable_initialization",
            None,
            |resident| {
                assert!(matches!(
                    resident
                        .initialize_durable_public_scope(owner.clone(), public)
                        .unwrap(),
                    PublicManifestCommit::Durable
                ));
            },
        );
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            "foundation",
            include_str!("fixtures/protected-scale-foundation.hs"),
            1,
            &publication,
        );
    }
    // The observer is scoped to each real source submission and associates its
    // physical requests with the one sequential active cell.
    let warm_source = guarded_integer_capture_source("42", 42);
    let (warm_result, warm_capture) =
        with_cell_request_capture(&observer, "warmup", "warmup", &warm_source, || {
            try_execute_cell_with_template_imports_expectation_observed(
                &mut resident,
                public,
                &effects,
                &images,
                (0, 0),
                "warmup",
                &warm_source,
                CellDeclarationExpectation::Total(0),
                &publication,
                AuthorityChecks::Configured,
                &SourceImports::new(),
                Some(42),
                &mut observe,
            )
        });
    let warm_elapsed = warm_result.unwrap().0;
    eprintln!(
        "resident-performance-warmup {}",
        serde_json::json!({
            "schema": 1, "composition": "private-session", "kind": "warmup_cell",
            "counters": counters(&resident, &images),
            "source_instances": resident.public_visibility_snapshot_in(public).unwrap().source_instances.len(),
            "heap_live_bytes": resident.heap_stats().map(|stats| stats.live_bytes),
            "index": warm_capture.index, "label": warm_capture.label,
            "elapsed_ns": warm_elapsed.as_nanos(), "completed": true, "captured": true,
            "workload": "guarded-integer-capture", "expected_result": 42,
            "value_check": "native-integer-guard-before-opaque-capture",
            "source_blake3": blake3::hash(warm_source.as_bytes()).to_hex().to_string(),
            "source_sha256": warm_capture.source_sha256,
            "source_path": warm_capture.source_path,
            "compiler_requests": warm_capture.compiler_requests,
            "endpoint": identity.to_hex(), "producer": identity.producer_hex(),
        })
    );
    for index in 0..count {
        let source = guarded_integer_capture_source(
            &format!("{index} + ({})", 42_i64 - i64::try_from(index).unwrap()),
            42,
        );
        assert_eq!(
            tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap(),
            identity
        );
        let label = format!("resident_cell_{index}");
        let (result, captured) =
            with_cell_request_capture(&observer, "measured", &label, &source, || {
                try_execute_cell_with_template_imports_expectation_observed(
                    &mut resident,
                    public,
                    &effects,
                    &images,
                    (0, 0),
                    &label,
                    &source,
                    CellDeclarationExpectation::Total(0),
                    &publication,
                    AuthorityChecks::Configured,
                    &SourceImports::new(),
                    Some(42),
                    &mut observe,
                )
            });
        let elapsed = result.unwrap().0;
        assert_eq!(
            tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap(),
            identity
        );
        eprintln!(
            "resident-performance {}",
            serde_json::json!({
                "schema": 1, "composition": "private-session", "kind": "warm_cell",
                "counters": counters(&resident, &images),
                "source_instances": resident.public_visibility_snapshot_in(public).unwrap().source_instances.len(),
                "heap_live_bytes": resident.heap_stats().map(|stats| stats.live_bytes),
                "index": index, "label": captured.label,
                "elapsed_ns": elapsed.as_nanos(), "completed": true, "captured": true,
                "workload": "guarded-integer-addition-capture", "expected_result": 42,
                "value_check": "native-integer-guard-before-opaque-capture",
                "source_blake3": blake3::hash(source.as_bytes()).to_hex().to_string(),
                "source_sha256": captured.source_sha256,
                "source_path": captured.source_path,
                "compiler_requests": captured.compiler_requests,
                "endpoint": identity.to_hex(), "producer": identity.producer_hex(),
            })
        );
    }
    drop(resident);
    drop(root_guard);
}

#[test]
#[ignore = "requires an admitted real resident compiler and 50 compiled capture cells"]
fn resident_warm_capture_cells_50() {
    resident_capture_cells(50, false, |_| {});
}

#[test]
#[ignore = "requires an admitted real resident compiler for a bounded baseline"]
fn resident_capture_cells_2_baseline() {
    let mut scaffolds = BTreeSet::new();
    resident_capture_cells(2, false, |program| {
        report_integer_grants(program, &mut scaffolds)
    });
}

fn simple_cell_vertical(
    label: &str,
    source: &str,
    declarations: usize,
    authority_checks: AuthorityChecks<'_>,
) -> Vec<String> {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1001),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    execute_cell_with_authority_checks(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        label,
        source,
        declarations,
        &ScalePublication::Ephemeral,
        authority_checks,
    );
    resident.binding_names_in(public)
}

#[test]
fn complete_cell_admits_native_segment_after_initial_declaration() {
    let names = simple_cell_vertical(
        "declaration_before_native",
        include_str!("fixtures/compiled-cell-declaration-before-native.hs"),
        1,
        AuthorityChecks::RefusalBranches,
    );
    assert!(names.iter().any(|name| name == "admittedAfterDeclaration"));
}

#[test]
fn complete_cell_consumes_native_items_without_compiler_requests() {
    simple_cell_vertical(
        "complete_cell",
        include_str!("fixtures/compiled-cell-simple.hs"),
        0,
        AuthorityChecks::RefusalBranches,
    );
}

#[test]
fn generic_program_admission_preserves_delayed_capture_prefix() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1014),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    // The pure observation occupies a real position before the action that
    // forces the delayed value and verifies its result.
    let source = format!(
        "{}\n{}",
        include_str!("fixtures/compiled-cell-delayed-capture.hs"),
        guarded_integer_capture_source("later", 29),
    );
    try_execute_cell_with_template_imports_expectation_observed(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "delayed_capture_prefix",
        &source,
        CellDeclarationExpectation::Total(0),
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::new(),
        Some(29),
        |program| {
            use tidepool_toolchain::artifact_inventory::NativeRequirementRoot;
            assert_eq!(program.typed_segments().len(), 1);
            assert_eq!(program.items().len(), 8);
            assert_eq!(
                program.items()[6].checked_item().requirement(),
                CheckedItemRequirement::PureDiscard
            );
            assert!(program.items()[6].native().is_none());
            assert!(program.items()[7].native().is_some());
            let captures = program.items()[..6]
                .iter()
                .map(|item| {
                    let DecodedTurnOut::Bind { bound, .. } = decode_checked_turn_out(item).unwrap()
                    else {
                        panic!("action must have a bind recipe")
                    };
                    bound
                })
                .collect::<Vec<_>>();
            assert_eq!(
                captures.iter().map(Vec::len).collect::<Vec<_>>(),
                [1, 0, 0, 1, 0, 1]
            );
            assert_eq!(captures[3][0].name, "delayed");
            assert_eq!(captures[3][0].module, "Tidepool.Session.Val.G4");
            for index in [0, 1, 2, 5] {
                let item = &program.items()[index];
                let native = item.native().unwrap();
                let table = native.table();
                let turn: ciborium::value::Value =
                    ciborium::de::from_reader(item.native_turn_bytes().unwrap()).unwrap();
                let fields = turn.as_array().unwrap()[1].as_array().unwrap();
                let sites =
                    tidepool_toolchain::artifacts::decode_turn_yield_sites(&fields[3]).unwrap();
                let context = native
                    .original_execution_context(&native.target_owned(), table, &sites)
                    .unwrap();
                let entry = native.typed_entry();
                let requirements = context
                    .artifact_view()
                    .native_binding_requirements_from_roots(&[entry
                        .native_requirement_root()
                        .expect("HOME fixture")])
                    .unwrap();
                if index < 3 {
                    assert!(
                        requirements.is_empty(),
                        "early independent item demanded a future capture"
                    );
                    let NativeRequirementRoot::Group { artifact, .. } =
                        entry.native_requirement_root().expect("HOME fixture")
                    else {
                        panic!("typed entry must select one exact group")
                    };
                    assert!(
                        context
                            .artifact_view()
                            .native_binding_requirements_from_roots(&[
                                NativeRequirementRoot::AllGroups(artifact)
                            ],)
                            .is_err(),
                        "whole scaffold demand must still refuse unavailable later groups"
                    );
                } else {
                    let delayed = &captures[3][0];
                    assert!(
                        requirements.iter().any(|requirement| {
                            requirement.identity.unit == entry.entry().unit
                                && requirement.identity.module == delayed.module
                                && requirement.identity.occurrence == delayed.name
                                && requirement.generation
                                    == program.items()[3]
                                        .native()
                                        .unwrap()
                                        .value_generation()
                                        .unwrap()
                        }),
                        "later reader lost the exact prior compiler-issued capture"
                    );
                }
            }
        },
    )
    .expect("generic sealing must admit independent items before their delayed capture");
    assert_eq!(
        resident.binding_names_in(public),
        ["delayed", "first", "later"]
    );
}

#[test]
fn following_declaration_retains_original_native_binding_inventory() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1004),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "original_binding",
        "x <- pure (1 :: Int)",
        0,
        &ScalePublication::Ephemeral,
    );
    let original = resident.current_binding_in(public, "x").unwrap();
    assert_eq!(
        original.1,
        tidepool_repr::SessionModule::val(tidepool_repr::Generation(1))
    );
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "following_declaration",
        include_str!("fixtures/compiled-cell-native-binding-declaration.hs"),
        1,
        &ScalePublication::Ephemeral,
    );
    assert_eq!(resident.current_binding_in(public, "x").unwrap(), original);
    std::fs::write(
        root.path().join("HiddenValSupport.hs"),
        include_str!("fixtures/checked-native-support.hs"),
    )
    .unwrap();
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "following_support_declaration",
        include_str!("fixtures/compiled-cell-native-binding-support.hs"),
        2,
        &ScalePublication::Ephemeral,
    );
    assert_eq!(resident.current_binding_in(public, "x").unwrap(), original);
    let public_view = resident.compile_view_in(public).unwrap();
    let context = public_view.exact_declaration_context().unwrap();
    assert!(context
        .artifact_view()
        .descriptors()
        .iter()
        .any(|descriptor| descriptor.owner.module == original.1.module_name()));
    assert!(!context.lexical_graph().iter().any(|node| {
        node.owner.module == original.1.module_name()
            || node
                .imports
                .iter()
                .any(|owner| owner.module == original.1.module_name())
    }));
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "following_support_consumer",
        "if dependentThroughSupport == 1 then pure () else error \"original support value changed\"",
        0,
        &ScalePublication::Ephemeral,
    );
    assert_eq!(resident.current_binding_in(public, "x").unwrap(), original);
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "support_rebind_x",
        "let x = (2 :: Int)",
        0,
        &ScalePublication::Ephemeral,
    );
    assert_ne!(resident.current_binding_in(public, "x").unwrap(), original);
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "support_original_after_rebind",
        "if dependentThroughSupport == 1 then pure () else error \"support followed rebound value\"",
        0,
        &ScalePublication::Ephemeral,
    );
}

#[test]
fn following_declaration_publishes_current_source_selected_originals() {
    let subscriber = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "tidepool_toolchain::planned_source_admission=debug",
        ))
        .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("CheckedHomeValue.hs"),
        include_str!("fixtures/checked-home-value.hs"),
    )
    .unwrap();
    std::fs::write(
        root.path().join("UnrelatedHomeValue.hs"),
        include_str!("fixtures/unrelated-home-value.hs"),
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1006),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "retained_hidden_home",
        "let home = CheckedHomeValue.homeValue",
        0,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::from_specs(["qualified CheckedHomeValue"]),
    )
    .unwrap();
    try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "retained_unrelated_home",
        "let unrelated = UnrelatedHomeValue.unrelatedValue",
        0,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::from_specs(["qualified UnrelatedHomeValue"]),
    )
    .unwrap();
    assert!(resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .is_none_or(|context| !context
            .lexical_graph()
            .iter()
            .any(|node| node.owner.module == "CheckedHomeValue")));
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "source_selected_declaration",
        include_str!("fixtures/compiled-cell-source-selected-declaration.hs"),
        2,
        &ScalePublication::Ephemeral,
    );
    let view = resident.compile_view_in(public).unwrap();
    let context = view.exact_declaration_context().unwrap();
    assert!(context
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == "CheckedHomeValue"));
    assert!(!context
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == "UnrelatedHomeValue"));
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "source_selected_consumer",
        "sourceSelected home",
        0,
        &ScalePublication::Ephemeral,
    );
    assert!(!resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == "UnrelatedHomeValue"));
}

#[test]
fn historical_and_current_originals_execute_on_their_issued_worlds_after_recovery() {
    crate::session::resident::run_historical_original_recovery_fixture();
}

#[test]
fn same_cell_authored_import_retains_completed_quasiquote_support() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("SameCellImportSupport.hs"),
        include_str!("fixtures/same-cell-import-support.hs"),
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1008),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "same_cell_authored_import",
        include_str!("fixtures/compiled-cell-same-source-import.hs"),
        2,
        &ScalePublication::Ephemeral,
    );
    assert!(resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .lexical_graph()
        .iter()
        .any(|node| node.owner.module == "SameCellImportSupport"));
    let public_bindings = resident.workbench_bindings_in(public);
    let declared = public_bindings
        .iter()
        .filter(|binding| binding.name == "sameCellOriginal")
        .collect::<Vec<_>>();
    let [declared] = declared.as_slice() else {
        panic!("published source must have exactly one declaration winner");
    };
    assert_eq!(
        declared.kind,
        crate::session::WorkbenchBindingKind::Declaration
    );
    assert!(declared.defining_generation().is_some());
    assert!(!resident.binding_names_in(public).contains(&declared.name));
    let original_support = resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .recovery_products()
        .into_iter()
        .find(|product| product.owner().module == "SameCellImportSupport")
        .expect("completed source import must retain its original native owner")
        .owner()
        .clone();
    std::fs::remove_file(root.path().join("SameCellImportSupport.hs")).unwrap();
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "published_same_cell_original",
        "if sameCellOriginal == 42 then pure () else error \"published original returned the wrong value\"",
        0,
        &ScalePublication::Ephemeral,
    );
    assert!(resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .unwrap()
        .recovery_products()
        .iter()
        .any(|product| product.owner() == &original_support));
}

#[test]
fn following_cells_reprove_template_imports_of_retained_rich_originals() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1007),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let imports = SourceImports::from_specs(["qualified Tidepool.Aeson as Aeson"]);
    for (label, source) in [
        ("original_rich_value", "let originalJSON = Aeson.object []"),
        (
            "following_rich_value",
            "let nextJSON = Aeson.object []\n(42 :: Int)",
        ),
        ("following_rich_consumer", "(42 :: Int)"),
    ] {
        try_execute_cell_with_template_imports(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            label,
            source,
            0,
            &ScalePublication::Ephemeral,
            AuthorityChecks::Configured,
            &imports,
        )
        .unwrap();
        assert!(resident
            .compile_view_in(public)
            .unwrap()
            .exact_declaration_context()
            .is_none_or(|context| !context
                .lexical_graph()
                .iter()
                .any(|node| node.owner.module == "Tidepool.Aeson")));
    }
    try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "following_without_rich_import",
        "let independent = 42",
        0,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::default(),
    )
    .unwrap();
    assert!(resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .is_none_or(|context| !context
            .lexical_graph()
            .iter()
            .any(|node| node.owner.module == "Tidepool.Aeson")));
}

#[test]
fn same_cell_private_support_survives_late_type_error_retry() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("QuotedTemplateSupport.hs"),
        include_str!("fixtures/quoted-template-support.hs"),
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1018),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let imports = SourceImports::from_specs(["QuotedTemplateSupport"]);
    let before = resident.binding_names_in(public);
    let refused = try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "private_support_late_type_error",
        "let privateSupportFirst = taskValue 41\nlet privateSupportSecond = (True :: Int)",
        0,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &imports,
    );
    assert!(
        matches!(
            &refused,
            Err(ResidentError::Session(
                crate::session::SessionError::Compile(crate::CompileError::Diagnostics(diagnostics))
            )) if !diagnostics.is_empty()
        ),
        "the deliberate True :: Int must reach GHC diagnostics: {refused:?}"
    );
    assert_eq!(resident.binding_names_in(public), before);
    try_execute_cell_with_template_imports(
        &mut resident, public, &effects, &images, (0, 0), "private_support_successful_retry",
        "let privateSupportFirst = taskValue 41\nlet privateSupportSecond = privateSupportFirst + 1",
        0, &ScalePublication::Ephemeral, AuthorityChecks::Configured, &imports,
    ).unwrap();
    for name in ["privateSupportFirst", "privateSupportSecond"] {
        assert!(resident.current_binding_in(public, name).is_some());
    }
    try_execute_cell_with_template_imports_expectation(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "private_support_retained_result",
        &guarded_integer_capture_source("privateSupportSecond", 43),
        CellDeclarationExpectation::Total(0),
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &imports,
        Some(43),
    )
    .unwrap();
}

#[test]
fn following_cells_preserve_quoted_template_original_without_lexical_promotion() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let support = root.path().join("QuotedTemplateSupport.hs");
    std::fs::write(
        &support,
        include_str!("fixtures/quoted-template-support.hs"),
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1017),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "before_quoted_template_value",
        "let smokeValue = (6 * 7 :: Int)",
        0,
        &ScalePublication::Ephemeral,
    );
    let imports = SourceImports::from_specs(["QuotedTemplateSupport"]);
    try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "quoted_template_value",
        "let retainedTask = taskValue 41",
        0,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &imports,
    )
    .unwrap();
    let view = resident.compile_view_in(public).unwrap();
    eprintln!(
        "quoted-template public declaration inventory: {:?}; lexical: {:?}; reachable values: {:?}",
        view.exact_declaration_context()
            .map(|context| context.artifact_view().descriptors()),
        view.exact_declaration_context()
            .map(|context| context.lexical_graph()),
        view.reachable_values(),
    );
    assert!(resident
        .current_binding_in(public, "retainedTask")
        .is_some());
    // A value-only publication may have no declaration tip. Its checked value
    // artifact supplies original support when the next compiler request is
    // admitted; that request's retained diagnostic inputs expose the inventory.
    assert!(view.exact_declaration_context().is_none_or(|context| {
        context
            .lexical_graph()
            .iter()
            .all(|node| node.owner.module != "QuotedTemplateSupport")
    }));
    for (label, expression, expected) in [
        ("unrelated_cell_after_quoted_template", "smokeValue + 1", 43),
        ("retained_quoted_template_value", "retainedTask", 42),
    ] {
        let view = resident.compile_view_in(public).unwrap();
        eprintln!(
            "quoted-template {label} current template: {}",
            resident_cell_check_template(
                effects.preamble(),
                effects.row(),
                &view.turn_imports(&imports),
            ),
        );
        try_execute_cell_with_template_imports_expectation(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            label,
            &guarded_integer_capture_source(expression, expected),
            CellDeclarationExpectation::Total(0),
            &ScalePublication::Ephemeral,
            AuthorityChecks::Configured,
            &imports,
            Some(expected),
        )
        .unwrap();
    }
    let before_refusal = resident.binding_names_in(public);
    let refused = try_execute_cell_with_template_imports(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "authored_import_still_demands_current_quoted_source",
        "import QuotedTemplateSupport\nlet forbiddenTask = taskValue 0",
        1,
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &SourceImports::default(),
    );
    assert!(matches!(
        refused,
        Err(ResidentError::Session(
            crate::session::SessionError::Compile(_)
        ))
    ));
    assert_eq!(resident.binding_names_in(public), before_refusal);
    std::fs::write(
        &support,
        include_str!("fixtures/quoted-template-support.hs").replace("[fmt|x|]", "[fmt|xx|]"),
    )
    .unwrap();
    try_execute_cell_with_template_imports_expectation(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "changed_source_keeps_quoted_template_original",
        &guarded_integer_capture_source("taskValue 41", 42),
        CellDeclarationExpectation::Total(0),
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &imports,
        Some(42),
    )
    .unwrap();
    std::fs::remove_file(&support).unwrap();
    try_execute_cell_with_template_imports_expectation(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "source_absent_quoted_template_original",
        &guarded_integer_capture_source("taskValue 41", 42),
        CellDeclarationExpectation::Total(0),
        &ScalePublication::Ephemeral,
        AuthorityChecks::Configured,
        &imports,
        Some(42),
    )
    .unwrap();
    assert!(resident
        .compile_view_in(public)
        .unwrap()
        .exact_declaration_context()
        .is_none_or(|context| context
            .lexical_graph()
            .iter()
            .all(|node| node.owner.module != "QuotedTemplateSupport")));
}

#[test]
fn late_record_selector_replaces_earlier_cell_value() {
    let names = simple_cell_vertical(
        "record_selector",
        include_str!("fixtures/compiled-cell-record-selector.hs"),
        1,
        AuthorityChecks::Configured,
    );
    assert!(
        !names.iter().any(|name| name == "f"),
        "old heap f must not survive its exact declaration selector"
    );
}

#[test]
#[ignore = "local fixity guard remains until production prepared-cell native8 passes"]
fn complete_cell_preserves_exact_local_fixity() {
    simple_cell_vertical(
        "local_fixity",
        include_str!("fixtures/compiled-cell-local-fixity.hs"),
        0,
        AuthorityChecks::Configured,
    );
}

fn persisted_root_state(
    publication: &ScalePublication,
    owner: &RecoveryPublicOwner,
) -> crate::session::recovery::RecoveryNodeState {
    let ScalePublication::Durable { recovery, .. } = publication else {
        panic!("persisted state requires a durable publication");
    };
    let domain = crate::session::RecoveryDomainId::Root;
    assert!(recovery
        .store
        .read_public_owner(domain, owner)
        .unwrap()
        .is_some());
    let state = recovery.store.read_domain(domain).unwrap().unwrap();
    let graph = crate::session::recovery::RecoveryGraph::hydrate_domain(
        recovery.store.clone(),
        domain,
        &state,
    )
    .unwrap();
    let root = graph
        .surface(owner)
        .unwrap()
        .unwrap()
        .declaration_root
        .unwrap();
    graph.node(root).unwrap().unwrap().state.clone()
}

#[test]
#[ignore = "requires the matched compiler and native authored publication"]
fn private_authored_projection_retains_exact_live_binding_before_publication() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/private-lifetime").unwrap(),
        1,
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut lib = SessionLib::open(
        SessionId(1004),
        &root.path().join("compiler"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let publication = ScalePublication::Durable {
        owner: owner.clone(),
        recovery,
    };
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner, public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "live_x",
        "x <- pure (1 :: Int)",
        0,
        &publication,
    );
    let view = resident.compile_view_in(public).unwrap();
    assert_eq!(view.visible_values().len(), 1);
    let binding_module = view.visible_values()[0];
    execute_cell_with_authority_checks(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "private_dependent",
        include_str!("fixtures/compiled-cell-mixed-original.hs"),
        1,
        &publication,
        AuthorityChecks::PrivateAuthoredLifetime(binding_module),
    );
}

#[test]
#[ignore = "requires the matched compiler and native authored publication"]
fn ordinary_exact_scope_retains_transitive_original_binding_capture() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let owner = RecoveryPublicOwner::new(
        &tidepool_repr::ActorPath::parse("root/original-binding-capture").unwrap(),
        1,
    )
    .unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let mut lib = SessionLib::open(
        SessionId(1005),
        &root.path().join("compiler"),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
        .unwrap();
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let publication = ScalePublication::Durable {
        owner: owner.clone(),
        recovery,
    };
    assert!(matches!(
        resident
            .initialize_durable_public_scope(owner, public)
            .unwrap(),
        PublicManifestCommit::Durable
    ));
    use crate::session::world_cell_test_support::{bootstrap_world_for, InputRecipe};
    let initial_recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "live_x",
        "x <- pure (41 :: Int)",
        0,
        &publication,
    );
    let view = resident.compile_view_in(public).unwrap();
    assert_eq!(view.visible_values().len(), 1);
    let binding_module = view.visible_values()[0];
    execute_cell_with_authority_checks(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "private_dependent",
        include_str!("fixtures/original-binding-capture-j.hs"),
        1,
        &publication,
        AuthorityChecks::PrivateAuthoredLifetime(binding_module),
    );

    let j_view = resident.compile_view_in(public).unwrap();
    let j_context = j_view.exact_declaration_context().unwrap().clone();
    let j = j_context
        .recovery_products()
        .iter()
        .find(|product| {
            product.owner().module.starts_with("Tidepool.Session.")
                && product.owner().module.contains(".Lib.")
        })
        .expect("authored J original")
        .owner()
        .clone();
    let retained_recipe = InputRecipe::capture(
        effects.preamble().to_owned(),
        effects.row().to_owned(),
        effects.include_paths().to_vec(),
    );
    assert_eq!(
        initial_recipe.reference.bytes(),
        retained_recipe.reference.bytes()
    );
    assert_eq!(
        initial_recipe.sources.seal(),
        retained_recipe.sources.seal()
    );
    let source = resident.adopt_initial_notebook_scope(public).unwrap();
    let submissions = tidepool_extract_cmd::extract_spawn_count();
    bootstrap_world_for(&mut resident, &retained_recipe, &source);
    assert_eq!(
        tidepool_extract_cmd::extract_spawn_count(),
        submissions,
        "publishing generated modules must not trigger a fresh World bootstrap"
    );
    let j_import = j_view.library_import_module().expect("J lexical facade");
    assert_ne!(
        j_import, j.module,
        "native J is carried through its lexical facade"
    );
    assert!(
        j_view
            .turn_imports(&SourceImports::new())
            .contains(&j_import),
        "the published lexical facade supplies the automatic prefix import"
    );
    execute_cell(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "original_k",
        include_str!("fixtures/original-binding-capture-k.hs"),
        1,
        &publication,
    );
    let view = resident.compile_view_in(public).unwrap();
    let context = view.exact_declaration_context().unwrap().clone();
    let new_originals = context
        .recovery_products()
        .iter()
        .filter(|product| {
            !j_context
                .recovery_products()
                .iter()
                .any(|prior| prior.owner() == product.owner())
                && product.owner().module.starts_with("Tidepool.Session.Lib.")
        })
        .map(|product| product.owner().clone())
        .collect::<Vec<_>>();
    assert_eq!(new_originals.len(), 1, "one separately issued authored K");
    let k = new_originals[0].clone();
    let j_artifact = context
        .artifact_view()
        .descriptors()
        .into_iter()
        .find(|descriptor| {
            descriptor.owner.unit == j.unit
                && descriptor.owner.module == j.module
                && descriptor.kind
                    == tidepool_toolchain::artifact_inventory::ArtifactKind::OriginalModule
        })
        .unwrap()
        .id;
    // Inspect the actual persisted HOME witness. Raw native products do not
    // distinguish OriginalBinding ownership from other global import kinds.
    let artifacts = tempfile::tempdir().unwrap();
    let references = context
        .materialize_recovery_artifacts(
            artifacts.path(),
            &context.artifact_view().artifact_ids().into_iter().collect(),
        )
        .unwrap();
    use ciborium::value::Value;
    fn array(value: &Value) -> &[Value] {
        value.as_array().expect("issued HOME array")
    }
    fn text(value: &Value) -> &str {
        value.as_text().expect("issued HOME text")
    }
    let mut retained_x = None;
    let mut original_j_edges = 0;
    for reference in references {
        let tidepool_toolchain::declaration_join::RecoveryPayloadReference::Original(reference) =
            reference
        else {
            continue;
        };
        let bytes = std::fs::read(artifacts.path().join(&reference.certification_path)).unwrap();
        assert_eq!(
            <[u8; 32]>::from(sha2::Sha256::digest(&bytes)),
            reference.certification_sha256
        );
        let witness: Value = ciborium::from_reader(bytes.as_slice()).unwrap();
        let witness = array(&witness);
        assert_eq!(text(&witness[0]), "TPHOMEOWNERS");
        for group in array(&witness[3]) {
            for global in array(&array(group)[2]) {
                let global = array(global);
                let owner = array(&global[4]);
                if reference.module == j.module && text(&owner[0]) == "retained" {
                    let identity = array(&owner[1]);
                    if text(&identity[3]) == "x" {
                        let identity = tidepool_repr::execution_schema::SymbolIdentity {
                            unit: text(&identity[0]).into(),
                            module: text(&identity[1]).into(),
                            namespace: text(&identity[2]).into(),
                            occurrence: text(&identity[3]).into(),
                            record_parent: identity[4].as_text().map(str::to_owned),
                        };
                        let generation = u64::try_from(owner[2].as_integer().unwrap()).unwrap();
                        assert_eq!(identity.module, binding_module.module_name());
                        assert_eq!(generation, binding_module.gen().0);
                        retained_x = Some((identity, generation));
                    }
                }
                if reference.module == k.module
                    && text(&owner[0]) == "original-binding"
                    && text(&owner[1]) == j.unit
                    && text(&owner[2]) == j.module
                    && text(&array(&global[0])[3]) == "j"
                {
                    assert_eq!(
                        array(&owner[4])[0].as_bytes().unwrap().as_slice(),
                        &j_artifact.0
                    );
                    original_j_edges += 1;
                }
            }
        }
    }
    assert!(
        original_j_edges > 0,
        "K must physically retain an OriginalBinding to J"
    );
    let retained_x = retained_x.expect("J physically captures the checked x identity/generation");
    let include = view.include_paths(effects.include_paths());
    let include = include
        .iter()
        .map(std::path::PathBuf::as_path)
        .collect::<Vec<_>>();
    let injected = view.injected_module_names();
    let ordinary_preamble = format!(
        "{{-# LANGUAGE DataKinds #-}}\nmodule Expr where\nimport Control.Monad.Freer (Eff)\nimport {} (k)\n",
        view.library_import_module().expect("K lexical facade"),
    );
    let templates = vec![TurnTemplate {
        kind: TemplateSelector::Expr,
        source: format!(
            "{}\n__result :: Eff '[] Int\n__result = pure ({{{{TURN}}}})\n{}",
            with_resume_import(&ordinary_preamble),
            prepared_scaffold_binding("__result")
        ),
    }];
    let original_source = resident
        .adopt_initial_notebook_scope(public)
        .unwrap()
        .original_source()
        .clone();
    let observer = CellRequestObserver::default();
    let (compiled, ordinary_requests) =
        with_cell_request_capture(
            &observer,
            "ordinary_exact_scope",
            "original_k_consumer",
            "k",
            || {
                Ok(original_source
                    .with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        |_| {},
                        |_, settlement| {
                            run_turn(
                    TurnRequest {
                        exact_context: Some(Arc::new(
                            tidepool_toolchain::declaration_join::ExactCompileContext::new(context),
                        )),
                        session_id: Some(view.session()),
                        turn_text: "k",
                        templates: &templates,
                        include: &include,
                        session_root: view.session_root(),
                        inject_modules: &injected,
                        gen: view.next_value_generation().0,
                        verdict: None,
                        retained_imports: &[],
                    },
                    settlement,
                )
                        },
                    )
                    .unwrap())
            },
        );
    assert!(
        !ordinary_requests.compiler_requests.is_empty(),
        "observe the actual ordinary compiler request"
    );
    let compiled = compiled.unwrap();
    assert!(compiled.close().resources_retired());
    let compiled = compiled.into_outcome().action.unwrap();
    let TurnResult::Expr { compiled, .. } = compiled else {
        panic!("ordinary K expression")
    };
    let certification = compiled.certification().unwrap();
    assert!(certification.groups.iter().flat_map(|group| group.imports()).chain(certification.target_owners.iter())
        .any(|owner| matches!(owner, tidepool_toolchain::certified_products::PendingImportOwner::Retained { identity, generation }
            if (identity, *generation) == (&retained_x.0, retained_x.1))),
        "ordinary compiler closure must keep J's exact retained x through K");
    resident
        .set_actor_execution(
            SessionRunContext {
                lexical_scope: public,
                ..SessionRunContext::ROOT
            },
            tidepool_effect::EffectRunPolicy::HandleOrSuspend,
            tidepool_effect::LivePayloadPolicy::HASKELL_EFFECT_VALUE,
        )
        .unwrap();
    // Ordinary ExactScope compilation carries native facts, but does not
    // issue the checked original required for runtime installation.
    let before_refusal = resident.public_visibility_snapshot_in(public).unwrap();
    let observed = crate::session::world_cell_test_support::source_action_with_original(
        &mut resident,
        original_source,
        |resident, settlement| resident.run_with_sites("ordinary_k", compiled.code(), settlement),
    );
    assert!(matches!(observed,
        Err(ResidentError::Prepared(PreparedRuntimeError::CertifiedTargetOwners { .. }))),
        "ordinary compiler evidence must not substitute for checked installation authority: {observed:?}");
    assert_eq!(
        resident.public_visibility_snapshot_in(public).unwrap(),
        before_refusal
    );

    // This separate checked World program executes K through its real published
    // lineage. It does not install or execute the ordinary artifact above.
    try_execute_cell_with_template_imports_expectation(
        &mut resident,
        public,
        &effects,
        &images,
        (0, 0),
        "checked_k_observation",
        &guarded_integer_capture_source("k", 42),
        CellDeclarationExpectation::Total(0),
        &publication,
        AuthorityChecks::Configured,
        &SourceImports::new(),
        Some(42),
    )
    .unwrap();
}

/// Any compile, authority, source, or unrelated runtime failure fails this test.
/// Only the native resolver's exact missing retained owner counts as refusal.
fn demand_missing_retained(
    resident: &mut ScaleSession,
    public: ScopeId,
    effects: &TestEffectSurface,
    images: &ImageRegistry,
    label: &str,
    publication: &ScalePublication,
) -> (tidepool_repr::execution_schema::SymbolIdentity, u64) {
    let error = try_execute_cell_with_authority_checks(
        resident,
        public,
        effects,
        images,
        (0, 0),
        label,
        "dependent",
        0,
        publication,
        AuthorityChecks::Configured,
    )
    .expect_err("demanding the old retained x must refuse native installation");
    let ResidentError::Prepared(PreparedRuntimeError::MissingRetainedCertifiedOwner {
        identity,
        generation,
    }) = error
    else {
        panic!("expected exact retained native refusal, got {error:?}");
    };
    eprintln!("durable-recovery exact_missing_retained={identity:?} generation={generation}");
    (identity, generation)
}

struct BodyDemandFixture {
    _support: tempfile::TempDir,
    recipe: crate::session::world_cell_test_support::InputRecipe,
    imports: SourceImports,
}

impl BodyDemandFixture {
    fn new(effects: &TestEffectSurface) -> Self {
        let support = tempfile::tempdir().unwrap();
        std::fs::write(
            support.path().join("SessionBodyDemandSupport.hs"),
            include_str!("fixtures/session-body-demand-support.hs"),
        )
        .unwrap();
        let mut roots = effects.include_paths().to_vec();
        roots.push(support.path().to_owned());
        let recipe = crate::session::world_cell_test_support::InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            roots,
        );
        Self {
            _support: support,
            recipe,
            imports: SourceImports::from_specs(["qualified SessionBodyDemandSupport"]),
        }
    }
}

/// Bind and declaration consumers select the same retained seed and reuse the
/// source version finalized by its cold World preparation.
#[test]
#[serial_test::serial]
fn checked_cell_retained_policy_reuses_finalized_dependencies() {
    use super::tests::TestEnvGuard;

    tidepool_testing::eval_harness::require_extract();
    let _timing = TestEnvGuard::set("TIDEPOOL_TIMING", "1");
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let _cache = TestEnvGuard::set("TIDEPOOL_COMPILE_CACHE_DIR", cache.path());
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1018),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let fixture = BodyDemandFixture::new(&effects);
    let execute = |resident: &mut ScaleSession,
                   label: &str,
                   source: &str,
                   declarations,
                   checks,
                   imports: &SourceImports| {
        try_execute_cell_with_recipe_observed(
            resident,
            public,
            &fixture.recipe,
            &images,
            (0, 0),
            label,
            source,
            CellDeclarationExpectation::Total(declarations),
            &ScalePublication::Ephemeral,
            checks,
            imports,
            None,
            |_| {},
        )
        .unwrap();
    };
    let cold_version = std::cell::OnceCell::new();
    let cold_probe = |_: &tidepool_toolchain::checked_cell::CellProgram, ledger: &str| {
        cold_version
            .set(assert_dependency_work(
                ledger,
                "SessionBodyDemandSupport",
                false,
                ["source_frontend", "finalized_core"],
            ))
            .unwrap();
    };
    execute(
        &mut resident,
        "memo_policy_seed",
        "memoSeed <- pure (SessionBodyDemandSupport.retainedFunction (40 :: Int))",
        0,
        AuthorityChecks::CompilerWork(&cold_probe),
        &fixture.imports,
    );
    let seed = resident.current_binding_in(public, "memoSeed").unwrap().0;
    let warm_probe = |program: &tidepool_toolchain::checked_cell::CellProgram, ledger: &str| {
        assert!(
            program.items().iter().any(|item| item
                .checked_item()
                .world_selected_runtime_inputs()
                .inputs()
                .iter()
                .any(|input| input.session_var() == seed && input.occurrence() == "memoSeed")),
            "the checked stage must demand the genuine retained seed"
        );
        assert_eq!(
            &assert_dependency_work(
                ledger,
                "SessionBodyDemandSupport",
                true,
                ["source_frontend", "finalized_core"]
            ),
            cold_version.get().unwrap()
        );
    };
    execute(&mut resident, "memo_policy_native",
        "memoChecked <- if SessionBodyDemandSupport.retainedFunction memoSeed == 42 then pure () else error \"checked/native value mismatch\"",
        0, AuthorityChecks::CompilerWork(&warm_probe), &fixture.imports);
    assert!(resident.current_binding_in(public, "memoChecked").is_some());
    execute(
        &mut resident,
        "memo_policy_declaration",
        "memoDeclared :: Int\nmemoDeclared = SessionBodyDemandSupport.retainedFunction memoSeed",
        1,
        AuthorityChecks::CompilerWork(&warm_probe),
        &fixture.imports,
    );
    execute(&mut resident, "memo_policy_declaration_value",
        "memoDeclarationChecked <- if memoDeclared == 42 then pure () else error \"retained declaration value mismatch\"",
        0, AuthorityChecks::Configured, &SourceImports::new());
    assert!(resident
        .current_binding_in(public, "memoDeclarationChecked")
        .is_some());
}

pub(super) fn assert_dependency_work<const N: usize>(
    ledger: &str,
    module: &str,
    warm: bool,
    stages: [&str; N],
) -> [String; N] {
    let rows = ledger
        .lines()
        .filter_map(|line| line.strip_prefix("tidepool-reuse "))
        .map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap())
        .filter(|row| row["unit"] == "main" && row["module"] == module)
        .collect::<Vec<_>>();
    stages.map(|stage| {
        let completed = rows
            .iter()
            .filter(|row| {
                row["stage"] == stage && (row["decision"] == "work" || row["decision"] == "hit")
            })
            .collect::<Vec<_>>();
        let [row] = completed.as_slice() else {
            panic!("expected one {stage} outcome, got {completed:?}")
        };
        assert_eq!(row["decision"], if warm { "hit" } else { "work" }, "{row}");
        assert_eq!(
            row["reason"],
            if warm {
                "matched"
            } else if stage == "raw_projection" {
                "recovery"
            } else {
                "absent"
            },
            "{row}"
        );
        let observed = row["version"].as_str().unwrap();
        assert!(!observed.is_empty());
        observed.to_owned()
    })
}

/// Real retained values and a callable cross the checked-cell compiler boundary.
/// Rebinding changes the public winner while previously admitted declarations
/// continue to demand the exact original native owners.
#[test]
fn checked_cell_retained_imports_preserve_value_callable_and_generation() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1010),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    let fixture = BodyDemandFixture::new(&effects);
    let execute = |resident: &mut ScaleSession,
                   label: &str,
                   source: &str,
                   declarations,
                   imports: &SourceImports| {
        try_execute_cell_with_recipe_observed(
            resident,
            public,
            &fixture.recipe,
            &images,
            (0, 0),
            label,
            source,
            CellDeclarationExpectation::Total(declarations),
            &ScalePublication::Ephemeral,
            AuthorityChecks::Configured,
            imports,
            None,
            |_| {},
        )
    };
    execute(
        &mut resident,
        "session_body_demand_unused_import",
        "pure (0 :: Int)",
        0,
        &fixture.imports,
    )
    .expect("an unused selected source owner still typechecks");
    execute(
        &mut resident,
        "session_body_demand_later_call",
        "if SessionBodyDemandSupport.retainedFunction 41 == 42 then pure () else error \"later source body returned the wrong value\"",
        0,
        &fixture.imports,
    )
    .expect("a later checked cell prepares and executes the previously unused source body");
    execute(
        &mut resident,
        "retained_producer",
        include_str!("fixtures/retained-import-producer.hs"),
        0,
        &SourceImports::new(),
    )
    .unwrap();
    let value_owner = resident
        .current_binding_in(public, "producerValue")
        .unwrap();
    let callable_owner = resident.current_binding_in(public, "producerFn").unwrap();
    assert_ne!(value_owner.0, callable_owner.0);
    execute(
        &mut resident,
        "retained_consumer_declaration",
        include_str!("fixtures/retained-import-consumer.hs"),
        1,
        &SourceImports::new(),
    )
    .unwrap();

    // The producer fixture returns this exact list. Its callable adds the
    // list length, so applying it to that length yields 3 + 3.
    let expected_value = [1_i64, 2, 3];
    let expected_result = 6_i64;
    let check_original = format!(
        "if consumerValue == {expected_value:?} && consumerResult == {expected_result} then pure () else error \"retained import oracle mismatch\""
    );
    execute(
        &mut resident,
        "retained_original_consumer",
        &check_original,
        0,
        &SourceImports::new(),
    )
    .unwrap();

    let retained = resident.prepared_retained();
    for owner in [&value_owner, &callable_owner] {
        assert!(retained.iter().any(|(identity, generation)| identity.module
            == owner.1.module_name()
            && *generation == owner.1.gen().0));
    }
    execute(
        &mut resident,
        "retained_replacement",
        include_str!("fixtures/retained-import-replacement.hs"),
        0,
        &SourceImports::new(),
    )
    .unwrap();
    assert_ne!(
        resident
            .current_binding_in(public, "producerValue")
            .unwrap(),
        value_owner
    );
    assert_ne!(
        resident.current_binding_in(public, "producerFn").unwrap(),
        callable_owner
    );
    execute(
        &mut resident,
        "retained_original_after_rebind",
        &check_original,
        0,
        &SourceImports::new(),
    )
    .unwrap();
    // This expression imports live bindings directly. The earlier expression
    // imports a compiled declaration whose own inputs carry the generations.
    let (_, targets) = execute(
        &mut resident,
        "retained_current_after_rebind",
        "if producerValue == [10,20] && producerFn (length producerValue) == 102 then pure () else error \"current import mismatch\"",
        0,
        &SourceImports::new(),
    ).unwrap();
    assert_authentic_retained_link_rejects_wrong_generation(&targets);
    let roots_before = resident.persistent_roots_count();
    let retirement = resident.retire_scope(public);
    assert!(retirement.bindings_retired >= 4);
    assert!(retirement.roots_released > 0);
    assert_eq!(
        resident.persistent_roots_count(),
        roots_before - retirement.roots_released
    );
    assert!(resident
        .current_binding_in(public, "producerValue")
        .is_none());
    assert!(resident.current_binding_in(public, "producerFn").is_none());
    assert!(!resident
        .prepared_retained()
        .iter()
        .any(
            |(identity, _)| identity.module == value_owner.1.module_name()
                || identity.module == callable_owner.1.module_name()
        ));
    assert_eq!(resident.parked_count(), 0);
}

/// Structural negative only: correct shape metadata is taken from actual
/// compiler output. No product certification or machine installation is minted
/// here. The valid link control must pass before its generation is changed.
fn assert_authentic_retained_link_rejects_wrong_generation(targets: &[Arc<PreparedProgram>]) {
    use tidepool_repr::execution_schema::{link_program, ImportedValue, LinkError, MachineImports};
    let mut tested = false;
    for target in targets {
        let Some(retained) = target
            .globals()
            .iter()
            .find(|global| global.required_generation.is_some())
        else {
            continue;
        };
        let mut imports = MachineImports::default();
        for global in target.globals() {
            imports.values.insert(
                global.identity.clone(),
                ImportedValue {
                    identity: global.identity.clone(),
                    rep: global.rep,
                    entry_signature: global
                        .entry_signature
                        .map(|signature| target.signatures()[signature.0 as usize].clone()),
                    evaluated: global.required_evaluated,
                    generation: global.required_generation.unwrap_or(0),
                },
            );
        }
        assert!(link_program(target.as_ref().clone(), &imports).is_ok());
        let correct = imports.clone();
        let imported = imports.values.get_mut(&retained.identity).unwrap();
        imported.generation = imported.generation.checked_add(1).unwrap();
        assert_eq!(
            link_program(target.as_ref().clone(), &imports).unwrap_err(),
            LinkError::ImportContract(retained.identity.clone())
        );
        let mut missing = correct;
        missing.values.remove(&retained.identity);
        assert_eq!(
            link_program(target.as_ref().clone(), &missing).unwrap_err(),
            LinkError::MissingImport(retained.identity.clone())
        );
        tested = true;
    }
    assert!(
        tested,
        "production consumer must retain a generation-stamped global import"
    );
}

#[test]
fn later_cells_retain_more_than_128_distinct_value_owners() {
    tidepool_testing::eval_harness::require_extract();
    let root = tempfile::tempdir().unwrap();
    let effects = TestEffectSurface::minimal(&[]).unwrap();
    let images = Arc::new(ImageRegistry::new());
    let lib = SessionLib::open(
        SessionId(1010),
        root.path(),
        ModuleEnv::standalone_default(),
    )
    .unwrap()
    .with_validation_include(effects.include_paths().to_vec());
    let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
    persistent.set_image_registry(images.clone());
    let public = persistent.mint_scope(ScopeId::ROOT).unwrap();
    let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
    let mut resident =
        ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
    for (start, end, label) in [(0, 125, "first_125_owners"), (125, 129, "cross_128_owners")] {
        // Every capture is its own item and therefore earns its own Val owner.
        let source = (start..end)
            .map(|index| format!("owner{index:03} <- pure ({index} :: Int)\n"))
            .collect::<String>();
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            label,
            &source,
            0,
            &ScalePublication::Ephemeral,
        );
        let owners = (0..end)
            .map(|index| {
                resident
                    .current_binding_in(public, &format!("owner{index:03}"))
                    .unwrap()
                    .1
            })
            .collect::<HashSet<_>>();
        assert_eq!(
            owners.len(),
            end,
            "bindings must belong to distinct compiler-issued Val owners"
        );
        let selected = resident
            .compile_view_in(public)
            .unwrap()
            .injected_module_names();
        assert_eq!(selected.len(), end);
        assert_eq!(
            selected.into_iter().collect::<HashSet<_>>(),
            owners
                .iter()
                .map(tidepool_repr::SessionModule::module_name)
                .collect()
        );
    }
    execute_cell(&mut resident, public, &effects, &images, (0, 0), "read_after_129_owners",
        "if owner000 + owner124 + owner125 + owner128 == (377 :: Int) then pure () else error \"lost selected value owner\"",
        0, &ScalePublication::Ephemeral);
    execute_cell(&mut resident, public, &effects, &images, (0, 0), "later_capture_after_129_owners",
        "laterOwner <- pure (owner001 + owner128)\nif laterOwner == (129 :: Int) then pure () else error \"lost later capture\"",
        0, &ScalePublication::Ephemeral);
}

mod direct_measurements {
    use super::*;

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_1_baseline_0() {
        growing_prefix(1, 0);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_10_baseline_0() {
        growing_prefix(10, 0);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_100_baseline_0() {
        growing_prefix(100, 0);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_1_baseline_100() {
        growing_prefix(1, 100);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_1_baseline_2() {
        growing_prefix(1, 2);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_10_baseline_100() {
        growing_prefix(10, 100);
    }

    #[test]
    #[ignore = "historical isolated compiler cost cohort; requires TIDEPOOL_EXTRACT_NO_DAEMON=1"]
    fn protected_growing_prefix_100_baseline_100() {
        growing_prefix(100, 100);
    }
}

mod durable_measurements {
    use super::*;

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_1_baseline_0() {
        growing_prefix_with_publication(1, 0, true);
    }

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_100_baseline_0() {
        growing_prefix_with_publication(100, 0, true);
    }

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_1_baseline_100() {
        growing_prefix_with_publication(1, 100, true);
    }

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_100_baseline_100() {
        growing_prefix_with_publication(100, 100, true);
    }

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_10_baseline_0() {
        growing_prefix_with_publication(10, 0, true);
    }

    #[test]
    #[ignore = "resident durable scaling attribution; run after the two-cell baseline"]
    fn resident_durable_growing_prefix_10_baseline_100() {
        growing_prefix_with_publication(10, 100, true);
    }

    #[test]
    #[ignore = "requires an admitted real resident compiler and retains its durable workspace"]
    fn resident_durable_capture_cells_2_baseline() {
        resident_capture_cells(2, true, |_| {});
    }

    #[test]
    #[ignore = "requires an admitted real compiler, retained durable workspace, and fresh native test process"]
    fn durable_mixed_originals_recover_independent_native_entry() {
        tidepool_testing::eval_harness::require_extract();
        let child_root = std::env::var_os("TIDEPOOL_RECOVERY_CHILD_WORKSPACE").map(PathBuf::from);
        let (root_path, root_guard) = if let Some(root) = &child_root {
            (root.clone(), None)
        } else {
            scale_workspace(true)
        };
        let recovery = if child_root.is_some() {
            crate::session::recovery_test_fixture::RecoveryFixture::reopen(
                crate::session::recovery_test_fixture::run_owner(&root_path),
            )
        } else {
            crate::session::recovery_test_fixture::RecoveryFixture::create(&root_path)
        };
        let owner = RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/performance").unwrap(),
            1,
        )
        .unwrap();
        let effects = TestEffectSurface::minimal(&[]).unwrap();
        let images = Arc::new(ImageRegistry::new());
        let source_root = root_path.join("compiler");
        let mut lib = SessionLib::open(
            SessionId(if child_root.is_some() { 1003 } else { 1002 }),
            &source_root,
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(effects.include_paths().to_vec());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
        persistent.set_image_registry(images.clone());
        let public = if child_root.is_some() {
            persistent.recover_public_scope(&owner).unwrap()
        } else {
            persistent.mint_scope(ScopeId::ROOT).unwrap()
        };
        let _public_source = persistent.adopt_initial_notebook_scope(public).unwrap();
        let mut resident =
            ResidentSession::from_persistent_for_test(frunk::HNil, QuietOutput, persistent);
        let publication = ScalePublication::Durable {
            owner: owner.clone(),
            recovery,
        };
        if child_root.is_some() {
            assert!(!resident
                .binding_names_in(public)
                .iter()
                .any(|name| name == "x"));
            eprintln!("durable-recovery fresh_process_pid={}", std::process::id());
            // One original owns both entries. Hydration must retain its complete
            // typed interface while native demand enforces the exact old x lease.
            execute_cell(
                &mut resident,
                public,
                &effects,
                &images,
                (0, 0),
                "recovered_independent",
                "independent",
                0,
                &publication,
            );
            execute_cell(
                &mut resident,
                public,
                &effects,
                &images,
                (0, 0),
                "later_capture_after_fresh_recovery",
                "recoveredCapture <- pure (independent + 1)\nif recoveredCapture == (43 :: Int) then pure () else error \"lost recovered native capture\"",
                0,
                &publication,
            );
            let missing_before = demand_missing_retained(
                &mut resident,
                public,
                &effects,
                &images,
                "lost_dependent_before_rebind",
                &publication,
            );
            execute_cell(
                &mut resident,
                public,
                &effects,
                &images,
                (0, 0),
                "rebind_x",
                "let x = (2 :: Int)",
                0,
                &publication,
            );
            assert!(resident
                .binding_names_in(public)
                .iter()
                .any(|name| name == "x"));
            let missing_after = demand_missing_retained(
                &mut resident,
                public,
                &effects,
                &images,
                "lost_dependent_after_rebind",
                &publication,
            );
            assert_eq!(
                missing_after, missing_before,
                "same-spelled x must not satisfy the original's exact old Val import"
            );
            return;
        }
        assert!(matches!(
            resident
                .initialize_durable_public_scope(owner.clone(), public)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            "live_x",
            "x <- pure (1 :: Int)",
            0,
            &publication,
        );
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            "independent_original",
            include_str!("fixtures/compiled-cell-independent-original.hs"),
            1,
            &publication,
        );
        assert!(matches!(
            persisted_root_state(&publication, &owner),
            crate::session::recovery::RecoveryNodeState::ExactArtifactClosure
        ));
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            "mixed_original",
            include_str!("fixtures/compiled-cell-mixed-original.hs"),
            1,
            &publication,
        );
        assert!(matches!(
            persisted_root_state(&publication, &owner),
            crate::session::recovery::RecoveryNodeState::LiveValueDependency { .. }
        ));
        execute_cell(
            &mut resident,
            public,
            &effects,
            &images,
            (0, 0),
            "later_capture_before_fresh_recovery",
            "beforeRecoveryCapture <- pure (independent + 1)\nif beforeRecoveryCapture == (43 :: Int) then pure () else error \"lost continued native capture\"",
            0,
            &publication,
        );
        drop(resident);
        drop(publication);
        // Execute the already-built native test binary in a fresh process. The
        // battery still owns the one compiler daemon and configured endpoint.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["session::turn::scaling_tests::durable_measurements::durable_mixed_originals_recover_independent_native_entry", "--ignored", "--exact", "--nocapture"])
            .env("TIDEPOOL_RECOVERY_CHILD_WORKSPACE", &root_path).output().unwrap();
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        println!("{}", String::from_utf8_lossy(&output.stdout));
        assert!(
            output.status.success(),
            "fresh process must execute the mixed original independent entry and refuse its exact lost dependency"
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
            "fresh process must select exactly its one test"
        );
        drop(root_guard);
    }
}
