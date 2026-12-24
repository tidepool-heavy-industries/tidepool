//! Host measurements within the dispatched execution of each scripted display.
use super::{ClientRequests, CompilerInvocation, MeasurementProfile, OperationId};
use crate::run_map::{InvocationOutcome, InvocationSummary};
use serde::Serialize;
use std::fs::File;
use std::io::Write;
use tracing_subscriber::fmt::format::{FormatFields, JsonFields, Writer};

#[derive(Default, Serialize)]
pub(super) struct OperationTimings {
    boundaries_unix_ns: std::collections::BTreeMap<&'static str, u64>,
    checked_world_request: Option<CompilerInvocation>,
    #[serde(skip)]
    pending: PendingAdmission,
    compiler_admissions: Vec<CompilerAdmission>,
    prepare: Option<InvocationSummary>,
    seal: Option<InvocationSummary>,
    native: Option<InvocationSummary>,
    // The bootstrap checkout is already retained in native.
    resident_checkouts: Vec<InvocationSummary>,
    image_registry: Vec<ImageBucket>,
    // Pressure checks and completion in the order seen by this operation.
    collection_events: Vec<serde_json::Value>,
}

/// Client elapsed times are truncated to integer milliseconds by the issuer.
/// They include transport time and must not be added to daemon queue time.
#[derive(Serialize)]
struct CompilerAdmission {
    first_request: CompilerInvocation,
    preflight_ms: u64,
    admission_ms: u64,
}

#[derive(Default)]
enum PendingAdmission {
    #[default]
    Idle,
    Preflight(u64),
    Admitted {
        preflight_ms: u64,
        admission_ms: u64,
    },
}

#[derive(serde::Deserialize)]
#[serde(tag = "phase")]
enum CompilerPhase {
    #[serde(rename = "compiler_preflight")]
    Preflight { elapsed_ms: u64 },
    #[serde(rename = "compiler_transaction_admission")]
    Admission { elapsed_ms: u64, transport: String },
    #[serde(other)]
    Other,
}

pub(super) fn is_compiler_phase(meta: &tracing::Metadata<'_>) -> bool {
    meta.is_event()
        && matches!(
            meta.target(),
            "tidepool_extract_cmd::daemon" | "tidepool_extract_cmd::endpoint"
        )
        && meta.fields().field("phase").is_some()
}

#[derive(Default, Serialize, PartialEq, Eq)]
struct ImageDecision {
    during_bootstrap: bool,
    process_id: u64,
    image_registry: u64,
    operation: String,
    key_domain: String,
    disposition: String,
    outcome: String,
}

#[derive(Serialize)]
struct ImageBucket {
    #[serde(flatten)]
    decision: ImageDecision,
    count: u64,
    wall_ns: u64,
    shared_wait_count: u64,
    shared_wait_ns: u64,
}

#[derive(Default)]
struct ImageObservation {
    decision: ImageDecision,
    schema: Option<u64>,
    wall_ns: Option<u64>,
    shared_wait_count: Option<u64>,
    shared_wait_ns: Option<u64>,
}

// The image registry can make thousands of decisions in one native turn.
// Observe only its aggregate fields before dropping the event.
impl tracing::field::Visit for ImageObservation {
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        if field.name() == "schema" {
            self.schema = value.try_into().ok();
        }
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        match field.name() {
            "schema" => self.schema = Some(value),
            "process_id" => self.decision.process_id = value,
            "image_registry" => self.decision.image_registry = value,
            "wall_ns" => self.wall_ns = Some(value),
            "shared_wait_count" => self.shared_wait_count = Some(value),
            "shared_wait_ns" => self.shared_wait_ns = Some(value),
            _ => {}
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "operation" => self.decision.operation.push_str(value),
            "key_domain" => self.decision.key_domain.push_str(value),
            "disposition" => self.decision.disposition.push_str(value),
            "outcome" => self.decision.outcome.push_str(value),
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl OperationTimings {
    // Each scripted display makes serial compiler transactions. The client
    // emits these two observations before identifying its first request.
    fn compiler_phase(&mut self, target: &str, phase: CompilerPhase) {
        self.pending = match (target, &self.pending, phase) {
            (_, _, CompilerPhase::Other) => return,
            (
                "tidepool_extract_cmd::daemon",
                PendingAdmission::Idle,
                CompilerPhase::Preflight { elapsed_ms },
            ) => PendingAdmission::Preflight(elapsed_ms),
            (
                "tidepool_extract_cmd::endpoint",
                PendingAdmission::Preflight(ms),
                CompilerPhase::Admission {
                    elapsed_ms,
                    transport,
                },
            ) if transport == "daemon" => PendingAdmission::Admitted {
                preflight_ms: *ms,
                admission_ms: elapsed_ms,
            },
            _ => panic!("unexpected compiler admission phase or owner"),
        };
    }

    pub(super) fn identified(&mut self, request: &CompilerInvocation) {
        if request.request_ordinal == 1 {
            let PendingAdmission::Admitted {
                preflight_ms,
                admission_ms,
            } = self.pending
            else {
                panic!("missing client preflight or transaction admission");
            };
            self.compiler_admissions.push(CompilerAdmission {
                first_request: request.clone(),
                preflight_ms,
                admission_ms,
            });
            self.pending = PendingAdmission::Idle;
        } else {
            let first = &self
                .compiler_admissions
                .last()
                .expect("missing first request")
                .first_request;
            assert!(matches!(self.pending, PendingAdmission::Idle));
            assert_eq!(first.daemon_epoch, request.daemon_epoch);
            assert_eq!(first.admission_id, request.admission_id);
        }
    }

    fn summary(&mut self, summary: InvocationSummary) {
        assert!(matches!(summary.outcome, InvocationOutcome::Complete));
        let start = summary.start_ns.expect("monotonic start");
        let end = summary.end_ns.expect("monotonic end");
        assert_eq!(
            end.checked_sub(start),
            Some(summary.wall_ns),
            "invalid host interval"
        );
        let slot = match summary.sequence.as_str() {
            "cell.prepare" => &mut self.prepare,
            "cell.seal" => &mut self.seal,
            "runtime.native_turn" | "runtime.resident_checkout"
                if summary
                    .phases
                    .iter()
                    .any(|p| p.sequence == "runtime.native_turn") =>
            {
                &mut self.native
            }
            "runtime.resident_checkout" => {
                self.resident_checkouts.push(summary);
                return;
            }
            _ => return,
        };
        assert!(slot.is_none(), "unexpected repeated display timing owner");
        *slot = Some(summary);
    }

    fn image(&mut self, mut event: ImageObservation) {
        event.decision.during_bootstrap = self
            .boundaries_unix_ns
            .contains_key("native_item_bootstrap_started")
            && !self
                .boundaries_unix_ns
                .contains_key("native_item_bootstrap_completed");
        assert_eq!(event.schema, Some(1), "unsupported image registry schema");
        assert!(
            event.decision.process_id > 0
                && event.decision.image_registry > 0
                && !event.decision.operation.is_empty()
                && !event.decision.key_domain.is_empty()
                && !event.decision.disposition.is_empty()
                && !event.decision.outcome.is_empty()
        );
        let bucket = if let Some(bucket) = self
            .image_registry
            .iter_mut()
            .find(|b| b.decision == event.decision)
        {
            bucket
        } else {
            self.image_registry.push(ImageBucket {
                decision: event.decision,
                count: 0,
                wall_ns: 0,
                shared_wait_count: 0,
                shared_wait_ns: 0,
            });
            self.image_registry.last_mut().expect("new image bucket")
        };
        bucket.count += 1;
        bucket.wall_ns += event.wall_ns.expect("registry wall time");
        bucket.shared_wait_count += event.shared_wait_count.expect("registry wait count");
        bucket.shared_wait_ns += event.shared_wait_ns.expect("registry wait time");
    }
}

#[derive(Default)]
struct SummaryHeader {
    selected: bool,
    kind: TimingKind,
}

#[derive(Default)]
enum TimingKind {
    Invocation,
    Collection,
    #[default]
    Other,
}

impl tracing::field::Visit for SummaryHeader {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "timing_kind" => {
                self.kind = match value {
                    "invocation_summary" => TimingKind::Invocation,
                    "collection_pressure" | "native_collection" => TimingKind::Collection,
                    _ => TimingKind::Other,
                }
            }
            "sequence" => {
                self.selected = matches!(
                    value,
                    "cell.prepare"
                        | "cell.seal"
                        | "runtime.native_turn"
                        | "runtime.resident_checkout"
                )
            }
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

#[derive(Default)]
struct Boundary {
    phase: Option<&'static str>,
    request: Option<String>,
}

impl tracing::field::Visit for Boundary {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "phase" => {
                self.phase = match value {
                    "private_begin_started" => Some("private_begin_started"),
                    "private_begin_completed" => Some("private_begin_completed"),
                    "private_publish_started" => Some("private_publish_started"),
                    "private_publish_completed" => Some("private_publish_completed"),
                    "cell_prepare_started" => Some("cell_prepare_started"),
                    "cell_prepare_completed" => Some("cell_prepare_completed"),
                    "native_item_bootstrap_started" => Some("native_item_bootstrap_started"),
                    "native_item_bootstrap_completed" => Some("native_item_bootstrap_completed"),
                    _ => None,
                }
            }
            "compile_request" => self.request = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "compile_request" {
            self.request = Some(format!("{value:?}"));
        }
    }
}

pub(super) fn record(
    clients: &ClientRequests,
    operation: OperationId,
    execution: &str,
    event: &tracing::Event<'_>,
) {
    let meta = event.metadata();
    if meta.target() == "exomonad_actor::workbench_phase"
        || meta.fields().field("output_certificate").is_some()
    {
        let mut boundary = Boundary::default();
        event.record(&mut boundary);
        let phase = if boundary.request.is_some() {
            "world_output_admitted"
        } else if let Some(phase) = boundary.phase {
            phase
        } else {
            return;
        };
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("valid host wall clock")
            .as_nanos()
            .try_into()
            .expect("host nanoseconds");
        let mut state = clients.0.lock();
        let request = boundary.request.map(|digest| {
            let current = state
                .requests
                .get(&operation)
                .and_then(|r| r.last())
                .expect("issued World request");
            assert_eq!(
                current.compile_request, digest,
                "World output must match its most recent issued request"
            );
            current.clone()
        });
        if let Some(timings) = state.timings.get_mut(&operation) {
            assert!(
                timings.boundaries_unix_ns.insert(phase, time).is_none(),
                "duplicate display boundary {phase}"
            );
            if let Some(request) = request {
                timings.checked_world_request = Some(request);
            }
        }
        return;
    }
    let timing = meta.target() == "exomonad_harness::timing";
    let mut header = SummaryHeader::default();
    if timing {
        event.record(&mut header);
        match header.kind {
            TimingKind::Collection => {}
            TimingKind::Invocation if header.selected => {}
            _ => return,
        }
    }
    if timing || is_compiler_phase(meta) {
        let mut fields = String::new();
        JsonFields::new()
            .format_fields(Writer::new(&mut fields), event)
            .expect("JSON measurement fields");
        if !timing {
            let phase =
                serde_json::from_str(&fields).expect("typed compiler phase in milliseconds");
            if let Some(timings) = clients.0.lock().timings.get_mut(&operation) {
                timings.compiler_phase(meta.target(), phase);
            }
            return;
        }
        if matches!(header.kind, TimingKind::Collection) {
            if let Some(timings) = clients.0.lock().timings.get_mut(&operation) {
                timings
                    .collection_events
                    .push(serde_json::from_str(&fields).expect("native collection event"));
            }
            return;
        }
        let observation = InvocationSummary::from_measurement_fields(&fields, execution)
            .expect("valid host invocation summary");
        if let Some(timings) = clients.0.lock().timings.get_mut(&operation) {
            timings.summary(observation);
        }
    } else {
        let mut observation = ImageObservation::default();
        event.record(&mut observation);
        if let Some(timings) = clients.0.lock().timings.get_mut(&operation) {
            timings.image(observation);
        }
    }
}

pub(in super::super) struct TimingFile(pub(super) Option<File>);

impl TimingFile {
    pub(in super::super) fn open(profile: MeasurementProfile) -> Self {
        let file = profile.host_timings().then(|| {
            let root = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
                .expect("owned measurement artifacts");
            File::create_new(std::path::Path::new(&root).join("operation-timings.jsonl"))
                .expect("new operation timings")
        });
        Self(file)
    }

    pub(in super::super) fn retain(&mut self, clients: &ClientRequests, operation: &OperationId) {
        let Some(file) = self.0.as_mut() else { return };
        let observation = clients
            .0
            .lock()
            .timings
            .remove(operation)
            .expect("owned operation timings");
        let phases = &observation.boundaries_unix_ns;
        assert!(
            matches!(observation.pending, PendingAdmission::Idle),
            "unmatched compiler phase"
        );
        assert!(
            !observation.compiler_admissions.is_empty(),
            "missing compiler admissions"
        );
        assert!(
            phases["cell_prepare_started"] <= phases["world_output_admitted"]
                && phases["world_output_admitted"] <= phases["cell_prepare_completed"]
                && phases["cell_prepare_completed"] <= phases["native_item_bootstrap_started"]
                && phases["native_item_bootstrap_started"]
                    <= phases["native_item_bootstrap_completed"]
        );
        observation
            .checked_world_request
            .as_ref()
            .expect("checked World request");
        let prepare = observation.prepare.as_ref().expect("cell prepared");
        let seal = observation.seal.as_ref().expect("cell sealed");
        let native = observation.native.as_ref().expect("native turn completed");
        let execution = prepare.execution.as_ref().expect("actual cell execution");
        assert_eq!(seal.execution.as_ref(), Some(execution));
        assert_eq!(native.execution.as_ref(), Some(execution));
        let mut previous_end = None;
        for checkout in &observation.resident_checkouts {
            assert_eq!(checkout.execution.as_ref(), Some(execution));
            assert!(
                previous_end <= checkout.start_ns,
                "overlapping resident checkouts"
            );
            assert!(
                checkout.end_ns <= native.start_ns || checkout.start_ns >= native.end_ns,
                "repeated bootstrap checkout"
            );
            previous_end = checkout.end_ns;
        }
        assert!(observation
            .resident_checkouts
            .first()
            .is_some_and(|checkout| checkout.end_ns <= native.start_ns));
        assert!(observation
            .resident_checkouts
            .last()
            .is_some_and(|checkout| checkout.start_ns >= native.end_ns));
        assert!(
            !observation.image_registry.is_empty(),
            "native image decisions for this operation"
        );
        let record = serde_json::json!({"schema":1, "operation_id":operation, "execution":execution,
            "process_id":std::process::id(), "timing":observation});
        serde_json::to_writer(&mut *file, &record).expect("write owned operation timing");
        file.write_all(b"\n").expect("finish operation timing");
    }
}
