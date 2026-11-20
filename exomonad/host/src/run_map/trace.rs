//! Bounded projection of host trace metadata and the review owner's selected prefixes.
use super::trace_projection::{Atom, Fields, Record};
use super::{Evidence, Limits, TimeWindow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct RunProvenance {
    pub run_id: Evidence<String>,
    pub workspace: Evidence<String>,
    pub model: Evidence<String>,
    pub effort: Evidence<String>,
    pub host_generation: Evidence<u64>,
    pub trace: Evidence<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct DurationSummary {
    pub count: u64,
    pub total_ms: u64,
    pub min_ms: Option<u64>,
    pub max_ms: Option<u64>,
}
impl DurationSummary {
    fn add(&mut self, ms: u64) {
        self.count += 1;
        self.total_ms = self.total_ms.saturating_add(ms);
        self.min_ms = Some(self.min_ms.map_or(ms, |old| old.min(ms)));
        self.max_ms = Some(self.max_ms.map_or(ms, |old| old.max(ms)));
    }
}

/// These are inclusive span observations, not distinct request identities.
/// Endpoint submissions and their transaction wrappers overlap; never add layers.
#[derive(Debug, Default, Serialize)]
pub struct CompileLayerTimings {
    pub endpoint_submissions: DurationSummary,
    pub transaction_wrappers: DurationSummary,
    pub physical: DurationSummary,
    pub legacy_or_unknown: DurationSummary,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompileExecutionLayer {
    EndpointSubmission,
    TransactionWrapper,
    Physical,
    Unavailable,
    Other { raw: String, truncated: bool },
}
impl CompileExecutionLayer {
    fn from_recorded(raw: Option<&str>) -> Self {
        match raw {
            Some("endpoint_submission") => Self::EndpointSubmission,
            Some("transaction_wrapper") => Self::TransactionWrapper,
            Some("physical") => Self::Physical,
            None => Self::Unavailable,
            Some(raw) => Self::Other {
                raw: raw.chars().take(128).collect(),
                truncated: raw.chars().count() > 128,
            },
        }
    }
}
impl CompileLayerTimings {
    fn add(&mut self, layer: &CompileExecutionLayer, ms: u64) {
        match layer {
            CompileExecutionLayer::EndpointSubmission => &mut self.endpoint_submissions,
            CompileExecutionLayer::TransactionWrapper => &mut self.transaction_wrappers,
            CompileExecutionLayer::Physical => &mut self.physical,
            CompileExecutionLayer::Unavailable | CompileExecutionLayer::Other { .. } => {
                &mut self.legacy_or_unknown
            }
        }
        .add(ms);
    }
}

#[derive(Debug, Serialize)]
pub struct TraceSummary {
    pub producer_health: ProducerTraceHealth,
    /// Schema-2 observations stay separate from legacy inclusive timing rows.
    pub invocations: Vec<InvocationSummary>,
    pub failures: Vec<FailureObservation>,
    pub read_health: TraceReadHealth,
    pub host_tools: BTreeMap<String, DurationSummary>,
    /// Named implementation phases. These overlap their parent tool spans.
    pub phases: BTreeMap<String, DurationSummary>,
    pub compile_layers: CompileLayerTimings,
    pub prepared_compiles: DurationSummary,
    pub jev_calls: DurationSummary,
    pub input_units: BTreeMap<String, u64>,
    pub typed_refusals: BTreeMap<String, u64>,
    pub typed_refusal_coverage: Evidence<String>,
    pub dispatch_failures: BTreeMap<String, u64>,
    pub unclassified_dispatch_failures: u64,
    pub actor_lifecycle: BTreeMap<String, ActorLifecycle>,
    pub timing_correlations: CorrelationCounts,
    pub timing_links: Vec<TimingLink>,
    pub omitted_timing_links: u64,
    /// Bounded event projection for Perfetto export. These are observations,
    /// not causal edges; missing correlation identifiers remain absent.
    pub timeline: Vec<TimelineEvent>,
    pub omitted_timeline_events: u64,
    pub timeline_filtered_events: u64,
    pub timeline_outside_window_events: u64,
    pub timeline_unclassified_events: u64,
}
/// A sidecar observation cannot certify all trace records were retained: even
/// owner drop follows a bounded worker shutdown and is not a flush receipt.
#[derive(Debug, Serialize)]
#[serde(tag = "availability", rename_all = "snake_case")]
pub enum ProducerTraceHealth {
    UnknownPath,
    Missing {
        source: String,
    },
    Inaccessible {
        source: String,
        error_kind: String,
    },
    Invalid {
        source: String,
        reason: String,
    },
    Observed {
        source: String,
        observation: TraceProducerObservation,
    },
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TraceProducerObservation {
    pub schema: u64,
    pub observed_at_unix_ms: u64,
    pub snapshot: TraceSnapshot,
    pub queue_dropped_records: u64,
    pub write_errors: u64,
    pub flush_errors: u64,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceSnapshot {
    Startup,
    Interval,
    OwnerDropped,
}
impl ProducerTraceHealth {
    fn read(trace: &Path) -> Self {
        let Some(stem) = trace.file_stem().and_then(|stem| stem.to_str()) else {
            return Self::UnknownPath;
        };
        let path = trace.with_file_name(format!("{stem}-trace-health.json"));
        let source = path.display().to_string();
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::Missing { source }
            }
            Err(error) => {
                return Self::Inaccessible {
                    source,
                    error_kind: format!("{:?}", error.kind()),
                }
            }
        };
        // Fixed seven-scalar producer schema; 4KiB is a reader allocation budget.
        let mut bytes = Vec::new();
        if let Err(error) = file.take(4097).read_to_end(&mut bytes) {
            return Self::Inaccessible {
                source,
                error_kind: format!("{:?}", error.kind()),
            };
        }
        if bytes.len() > 4096 {
            return Self::Invalid {
                source,
                reason: "health observation exceeds 4096-byte budget".into(),
            };
        }
        match serde_json::from_slice::<TraceProducerObservation>(&bytes) {
            Ok(observation) if observation.schema == 1 => Self::Observed {
                source,
                observation,
            },
            Ok(_) => Self::Invalid {
                source,
                reason: "unsupported health schema".into(),
            },
            Err(_) => Self::Invalid {
                source,
                reason: "malformed health observation".into(),
            },
        }
    }
}

/// Reader observations are independent of producer queue/write health.
#[derive(Debug, Default, Serialize)]
pub struct TraceReadHealth {
    pub records: u64,
    pub invalid_json: u64,
    pub invalid_timestamp: u64,
    pub rejected_summaries: u64,
    pub filtered_summaries: u64,
    pub omitted_summaries: u64,
    pub omitted_failures: u64,
    pub end: TraceReadEnd,
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceReadEnd {
    #[default]
    Unobserved,
    Eof,
    Missing,
    Inaccessible,
    ReadFailed,
    OversizedRecord,
    IncompleteTail,
    RecordLimit,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationOutcome {
    Complete,
    Error,
    EarlyExit,
    Panic,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhaseObservation {
    pub sequence: String,
    pub phase: String,
    pub count: u64,
    pub wall_ns: u64,
    pub thread_cpu_ns: Option<u64>,
    pub complete: u64,
    pub error: u64,
    pub early_exit: u64,
    pub panic: u64,
}
#[derive(Debug, Serialize)]
pub struct InvocationSummary {
    pub at_unix_ms: u64,
    pub source: String,
    pub actor: Option<String>,
    pub execution: Option<String>,
    pub call_id: Option<String>,
    pub run_id: Option<String>,
    pub request_id: Option<String>,
    pub sequence: String,
    pub outcome: InvocationOutcome,
    pub wall_ns: u64,
    pub start_ns: Option<u64>,
    pub end_ns: Option<u64>,
    pub phase_count: u64,
    pub phase_wall_ns: u64,
    pub unaccounted_wall_ns: Option<u64>,
    pub thread_cpu_ns: Option<u64>,
    pub phase_thread_cpu_ns: Option<u64>,
    pub unaccounted_thread_cpu_ns: Option<u64>,
    pub coverage: &'static str,
    pub aggregate_coverage: &'static str,
    pub phases: Vec<PhaseObservation>,
    /// Only owner-declared counters are admitted. An absent key is not zero.
    pub work: BTreeMap<String, u64>,
}
#[derive(Debug, Serialize)]
/// Multiple projections of one operation are observations, not execution attempts.
pub struct FailureObservation {
    pub observation_stage: Option<String>,
    pub schema: Option<u64>,
    pub run_id: Option<String>,
    pub request_id: Option<String>,
    pub at_unix_ms: u64,
    pub source: String,
    pub execution: Option<String>,
    pub call_id: Option<String>,
    pub class: Option<String>,
    pub phase: Option<String>,
    pub cause_kind: Option<String>,
    pub compiler_close_kind: Option<String>,
    pub compiler_resources_retired: Option<bool>,
    pub compiler_close_reason: Option<String>,
    pub cancellation_cause: Option<String>,
}
fn recorded_id(record: &Record<'_>, name: &str) -> Option<String> {
    trace_id(
        record.fields[name]
            .as_str()
            .or_else(|| span_field(record, name)),
    )
}
fn matches_selection(
    filter: &TimelineFilter,
    actor: Option<&str>,
    execution: Option<&str>,
    call: Option<&str>,
) -> bool {
    filter
        .actor
        .as_deref()
        .is_none_or(|wanted| Some(wanted) == actor)
        && filter
            .execution
            .as_deref()
            .is_none_or(|wanted| Some(wanted) == execution)
        && filter
            .call_id
            .as_deref()
            .is_none_or(|wanted| Some(wanted) == call)
}
impl InvocationSummary {
    /// Parse a live measurement through the same bounded schema as a saved host trace.
    #[cfg(test)]
    pub(crate) fn from_measurement_fields(fields: &str, execution: &str) -> Result<Self, String> {
        let span = serde_json::json!({"name":"cell", "execution":execution});
        let row = format!(r#"{{"fields":{fields},"span":{span}}}"#);
        let record =
            serde_json::from_str(&row).map_err(|error| format!("measurement row: {error}"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?;
        Self::read(&record, now.as_millis() as u64, "host".into())
    }

    fn read(record: &Record<'_>, at_unix_ms: u64, source: String) -> Result<Self, String> {
        let f = &record.fields;
        let number = |key: &str| {
            f[key]
                .as_u64()
                .ok_or_else(|| format!("missing or invalid {key}"))
        };
        let optional = |key: &str| match &f[key] {
            Atom::Missing => Ok(None),
            Atom::Number(n) => n.as_u64().map(Some).ok_or_else(|| format!("invalid {key}")),
            _ => Err(format!("invalid {key}")),
        };
        if number("schema")? != 2 {
            return Err("unsupported invocation summary schema".into());
        }
        if f["clock_domain"] != "CLOCK_MONOTONIC"
            || f["cpu_scope"] != "current_thread"
            || f["inclusive"].as_bool() != Some(true)
            || f["coverage"] != "sequential_phase_intervals"
            || f["aggregate_coverage"] != "inclusive_nested_intervals"
        {
            return Err("unsupported invocation summary coverage".into());
        }
        let sequence = f["sequence"]
            .as_str()
            // Sequences name diagnostic scopes, not a closed execution policy.
            // The shared emitter also owns runtime and opt-in nested summaries.
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or("invalid invocation sequence")?
            .to_owned();
        let outcome = match f["outcome"].as_str() {
            Some("complete") => InvocationOutcome::Complete,
            Some("error") => InvocationOutcome::Error,
            Some("early_exit") => InvocationOutcome::EarlyExit,
            Some("panic") => InvocationOutcome::Panic,
            _ => return Err("invalid invocation outcome".into()),
        };
        // The outer line budget bounds allocation before decoding selected payloads.
        let phases_text = f["phases_json"].as_str().ok_or("missing phases_json")?;
        let work_text = f["work_json"].as_str().ok_or("missing work_json")?;
        // Operational retention budgets: at most 256 summaries, each with 256 phase
        // keys and a small fixed counter roster. Refusal never means zero work.
        if phases_text.len() > 131_072 || work_text.len() > 16_384 {
            return Err("summary payload budget exceeded (phases 131072, work 16384 bytes)".into());
        }
        let phases: Vec<PhaseObservation> =
            serde_json::from_str(phases_text).map_err(|_| "invalid phases_json")?;
        if phases.len() > 256
            || phases
                .iter()
                .any(|p| p.sequence.len() > 128 || p.phase.len() > 128)
        {
            return Err("phase observation budget exceeded".into());
        }
        let mut keys = std::collections::BTreeSet::new();
        for p in &phases {
            if !keys.insert((&p.sequence, &p.phase))
                || p.complete
                    .checked_add(p.error)
                    .and_then(|n| n.checked_add(p.early_exit))
                    .and_then(|n| n.checked_add(p.panic))
                    != Some(p.count)
            {
                return Err("inconsistent phase observation".into());
            }
        }
        let work: BTreeMap<String, u64> =
            serde_json::from_str(work_text).map_err(|_| "invalid work_json")?;
        let declared: std::collections::BTreeSet<_> =
            tidepool_toolchain::timing::HostWorkCounter::ALL
                .into_iter()
                .map(|counter| format!("{counter:?}"))
                .collect();
        if work.keys().any(|key| !declared.contains(key)) {
            return Err("unknown work counter".into());
        }
        let start_ns = optional("start_ns")?;
        let end_ns = optional("end_ns")?;
        if start_ns.zip(end_ns).is_some_and(|(start, end)| end < start) {
            return Err("reversed monotonic interval".into());
        }
        Ok(Self {
            at_unix_ms,
            source,
            actor: record.fields["actor"]
                .as_str()
                .or_else(|| span_field(record, "actor"))
                .and_then(actor_key),
            execution: recorded_id(record, "execution"),
            call_id: recorded_id(record, "call_id"),
            run_id: recorded_id(record, "run_id"),
            request_id: recorded_id(record, "request_id"),
            sequence,
            outcome,
            wall_ns: number("wall_ns")?,
            start_ns,
            end_ns,
            phase_count: number("phase_count")?,
            phase_wall_ns: number("phase_wall_ns")?,
            unaccounted_wall_ns: optional("unaccounted_wall_ns")?,
            thread_cpu_ns: optional("thread_cpu_ns")?,
            phase_thread_cpu_ns: optional("phase_thread_cpu_ns")?,
            unaccounted_thread_cpu_ns: optional("unaccounted_thread_cpu_ns")?,
            coverage: "sequential_phase_intervals",
            aggregate_coverage: "inclusive_nested_intervals",
            phases,
            work,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TimelineEvent {
    pub compile_request: Option<String>,
    pub compile_layer: Option<CompileExecutionLayer>,
    pub name: String,
    pub category: String,
    pub at_unix_ms: u64,
    pub duration_ms: Option<u64>,
    /// Present only when the source record is a known span close event.
    pub interval_start_unix_ms: Option<u64>,
    pub actor: Option<String>,
    pub execution: Option<String>,
    pub call_id: Option<String>,
    pub certainty: &'static str,
    pub source: String,
}

#[derive(Debug, Clone, Default)]
pub struct TimelineFilter {
    pub actor: Option<String>,
    pub execution: Option<String>,
    pub call_id: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct TimingLink {
    pub compile_layer: Option<CompileExecutionLayer>,
    pub kind: &'static str,
    pub id: String,
    pub elapsed_ms: u64,
    pub source: String,
}
impl Default for TraceSummary {
    fn default() -> Self {
        Self {
            producer_health: ProducerTraceHealth::UnknownPath,
            invocations: Vec::new(),
            failures: Vec::new(),
            read_health: TraceReadHealth::default(),
            host_tools: BTreeMap::new(),
            phases: BTreeMap::new(),
            compile_layers: CompileLayerTimings::default(),
            prepared_compiles: DurationSummary::default(),
            jev_calls: DurationSummary::default(),
            input_units: BTreeMap::new(),
            typed_refusals: BTreeMap::new(),
            typed_refusal_coverage: unknown("No complete structured typed-refusal source consumed"),
            dispatch_failures: BTreeMap::new(),
            unclassified_dispatch_failures: 0,
            actor_lifecycle: BTreeMap::new(),
            timing_correlations: CorrelationCounts::default(),
            timing_links: Vec::new(),
            omitted_timing_links: 0,
            timeline: Vec::new(),
            omitted_timeline_events: 0,
            timeline_filtered_events: 0,
            timeline_outside_window_events: 0,
            timeline_unclassified_events: 0,
        }
    }
}
/// Counts records carrying identifiers, not distinct executions or requests.
#[derive(Debug, Default, Serialize)]
pub struct CorrelationCounts {
    pub host_call_id: u64,
    pub compile_request_id: u64,
    pub jev_execution_id: u64,
}
#[derive(Debug, Serialize)]
pub struct ActorLifecycle {
    pub launched: Evidence<String>,
    pub retired: Evidence<String>,
    pub parent: Evidence<String>,
    pub transcript: Evidence<String>,
}
impl Default for ActorLifecycle {
    fn default() -> Self {
        Self {
            launched: unknown("No matching structured launch record"),
            retired: unknown("No matching structured retirement record"),
            parent: unknown("No structured parent edge in consumed artifacts"),
            transcript: unknown("No authoritative transcript path in consumed artifacts"),
        }
    }
}

impl TraceSummary {
    fn link(
        &mut self,
        kind: &'static str,
        id: &str,
        elapsed_ms: u64,
        source: &str,
        compile_layer: Option<CompileExecutionLayer>,
    ) {
        if id.is_empty() || id.len() > 128 || !id.is_ascii() {
            return;
        }
        if self.timing_links.len() < 256 {
            self.timing_links.push(TimingLink {
                compile_layer,
                kind,
                id: id.into(),
                elapsed_ms,
                source: source.into(),
            });
        } else {
            self.omitted_timing_links += 1;
        }
    }
}

/// Trace prefix read per run. Reaching this budget with an unread suffix is
/// reported; neither tail contents nor newest-event coverage are inferred.
const MAX_TRACE_RECORDS: usize = 2_000_000;
/// Per-kind bound on retained review events; overflow is counted, not dropped silently.
const MAX_EVENTS_PER_KIND: usize = 50_000;
/// Characters of model-written text retained per notification or nudge.
pub(super) const TEXT_PREFIX_CHARS: usize = 80;

/// Typed projections of the host trace lines the review sections consume.
/// Each carries its own UTC Unix-millisecond timestamp.
#[derive(Debug, Default)]
pub(super) struct TraceEvents {
    pub standing: Vec<StandingTransition>,
    pub launched: Vec<(u64, String)>,
    pub first_dispatch: BTreeMap<String, u64>,
    pub effects: Vec<EffectSettled>,
    pub reply_rejections: Vec<ReplyRejection>,
    /// Rejected input-unit receipts keyed by (execution, input unit index),
    /// valued by the reply rejection class when the receipt names one.
    pub rejected_units: BTreeMap<(String, u64), Option<String>>,
    pub calls: Vec<CallTiming>,
    pub notifications: Vec<NotificationSent>,
    pub slot_invocations: Vec<SlotInvocation>,
    pub cancellations: Vec<Cancellation>,
    pub omitted: u64,
}

#[derive(Debug, Clone)]
pub(super) struct StandingTransition {
    pub at: u64,
    pub actor: String,
    pub to: String,
    pub to_request: Option<u64>,
}

#[derive(Debug, Clone)]
pub(super) struct EffectSettled {
    pub at: u64,
    pub actor: Option<String>,
    pub effect: String,
    pub disposition: String,
    pub execution: Option<String>,
    pub input_unit_index: Option<u64>,
}

#[derive(Debug, Clone)]
pub(super) struct ReplyRejection {
    pub actor: Option<String>,
    pub execution: Option<String>,
    pub rejection: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallTiming {
    pub at_unix_ms: u64,
    pub actor: String,
    pub tool: String,
    pub total_ms: u64,
    pub checkout_wait_ms: u64,
    pub checkout_hold_ms: u64,
    pub compile_ms: u64,
    pub compile_count: u64,
    pub preparation_wait_ms: Option<u64>,
    pub preparation_wait_count: Option<u64>,
    pub jev_ms: u64,
    pub jev_count: u64,
    pub exec_ms: u64,
    pub outcome: String,
}

#[derive(Debug, Clone)]
pub(super) struct NotificationSent {
    pub at: u64,
    pub sender: String,
    pub target: String,
    pub from_slot: bool,
    pub text_prefix: String,
}

#[derive(Debug, Clone)]
pub(super) struct SlotInvocation {
    pub at: u64,
    pub actor: String,
    /// The disposition's variant name, e.g. `Annotated` or `Abstained`.
    pub disposition: String,
    pub detail_prefix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cancellation {
    pub at_unix_ms: u64,
    pub thread_id: String,
    pub call_id: String,
    pub execution: Option<String>,
    pub outcome: String,
}

fn push_bounded<T>(items: &mut Vec<T>, omitted: &mut u64, item: T) {
    if items.len() < MAX_EVENTS_PER_KIND {
        items.push(item);
    } else {
        *omitted += 1;
    }
}

/// The first `TEXT_PREFIX_CHARS` characters of model-written text.
pub(super) fn text_prefix(text: &str) -> String {
    text.chars().take(TEXT_PREFIX_CHARS).collect()
}

/// Tracing renders integers wider than 64 bits as strings.
fn lenient_u64(value: &Atom<'_>) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// The innermost span field named `name`, falling back to the current span.
fn span_field<'a>(record: &'a Record<'_>, name: &str) -> Option<&'a str> {
    record
        .spans
        .as_deref()
        .and_then(|spans| spans.iter().rev().find_map(|span| span[name].as_str()))
        .or_else(|| record.span[name].as_str())
}

/// The Rust variant name that leads a `Debug` rendering such as `Abstained("..")`.
fn variant_name(debug: &str) -> Option<String> {
    let name = debug
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()?;
    (!name.is_empty() && name.len() <= 64).then(|| name.to_owned())
}

impl TraceEvents {
    fn observe(&mut self, at: u64, record: &Record<'_>) {
        let fields = &record.fields;
        let actor_field = || fields["actor"].as_str().and_then(actor_key);
        match fields["message"].as_str().unwrap_or("") {
            "resident actor standing transition" => {
                if let (Some(actor), Some(to)) = (actor_field(), fields["to"].as_str()) {
                    let to_request = fields["to_request"]
                        .as_str()
                        .and_then(|text| text.strip_prefix("Some(RequestId("))
                        .and_then(|text| text.strip_suffix("))"))
                        .and_then(|text| text.parse().ok());
                    let transition = StandingTransition {
                        at,
                        actor,
                        to: to.to_owned(),
                        to_request,
                    };
                    push_bounded(&mut self.standing, &mut self.omitted, transition);
                }
            }
            "interactive application launched" => {
                if let Some(actor) = actor_field() {
                    push_bounded(&mut self.launched, &mut self.omitted, (at, actor));
                }
            }
            "workbench cell dispatched to its actor" => {
                if let Some(actor) = actor_field() {
                    self.first_dispatch.entry(actor).or_insert(at);
                }
            }
            "effect settled" => {
                if let (Some(effect), Some(disposition)) = (
                    fields["effect"].as_str(),
                    fields["disposition"].as_str().and_then(variant_name),
                ) {
                    let settled = EffectSettled {
                        at,
                        actor: span_field(record, "actor").and_then(actor_key),
                        effect: effect.to_owned(),
                        disposition,
                        execution: span_field(record, "execution").map(str::to_owned),
                        input_unit_index: fields["input_unit_index"].as_u64(),
                    };
                    push_bounded(&mut self.effects, &mut self.omitted, settled);
                }
            }
            "reply rejected" => {
                if let Some(rejection) = fields["rejection"].as_str().and_then(variant_name) {
                    let rejected = ReplyRejection {
                        actor: span_field(record, "actor").and_then(actor_key),
                        execution: span_field(record, "execution").map(str::to_owned),
                        rejection,
                    };
                    push_bounded(&mut self.reply_rejections, &mut self.omitted, rejected);
                }
            }
            "input unit receipt" if fields["status"] == "Rejected" => {
                if let (Some(execution), Some(index)) =
                    (span_field(record, "execution"), fields["index"].as_u64())
                {
                    // Only the fixed receipt prefix the reply boundary renders is
                    // read; any other output stays unread.
                    let class = fields["output"]
                        .as_str()
                        .and_then(|output| output.strip_prefix("reply rejected: "))
                        .and_then(variant_name);
                    self.rejected_units
                        .insert((execution.to_owned(), index), class);
                }
            }
            "call timing" => {
                let number = |name: &str| lenient_u64(&fields[name]).unwrap_or(0);
                if let (Some(actor), Some(incarnation), Some(tool)) = (
                    lenient_u64(&fields["actor"]),
                    lenient_u64(&fields["incarnation"]),
                    fields["tool"].as_str(),
                ) {
                    let call = CallTiming {
                        at_unix_ms: at,
                        actor: format!("{actor}@{incarnation}"),
                        tool: tool.to_owned(),
                        total_ms: number("total_ms"),
                        checkout_wait_ms: number("checkout_wait_ms"),
                        checkout_hold_ms: number("checkout_hold_ms"),
                        compile_ms: number("compile_ms"),
                        compile_count: number("compile_count"),
                        preparation_wait_ms: lenient_u64(&fields["preparation_wait_ms"]),
                        preparation_wait_count: lenient_u64(&fields["preparation_wait_count"]),
                        jev_ms: number("jev_ms"),
                        jev_count: number("jev_count"),
                        exec_ms: number("exec_ms"),
                        outcome: fields["outcome"].as_str().unwrap_or("").to_owned(),
                    };
                    push_bounded(&mut self.calls, &mut self.omitted, call);
                }
            }
            "actor notification sent" => {
                if let (Some(sender), Some(target)) =
                    (actor_field(), fields["target"].as_str().and_then(actor_key))
                {
                    let sent = NotificationSent {
                        at,
                        sender,
                        target,
                        from_slot: fields["from_slot"].as_bool().unwrap_or(false),
                        text_prefix: text_prefix(fields["reason"].as_str().unwrap_or("")),
                    };
                    push_bounded(&mut self.notifications, &mut self.omitted, sent);
                }
            }
            "after-tool slot invoked" | "after-tool slot skipped" => {
                if let (Some(actor), Some(disposition)) = (
                    actor_field(),
                    fields["disposition"].as_str().and_then(variant_name),
                ) {
                    let invocation = SlotInvocation {
                        at,
                        actor,
                        disposition,
                        detail_prefix: text_prefix(fields["detail"].as_str().unwrap_or("")),
                    };
                    push_bounded(&mut self.slot_invocations, &mut self.omitted, invocation);
                }
            }
            "hosted workbench cancellation" => {
                if let (Some(thread_id), Some(outcome)) =
                    (fields["thread_id"].as_str(), fields["outcome"].as_str())
                {
                    let cancellation = Cancellation {
                        at_unix_ms: at,
                        thread_id: thread_id.to_owned(),
                        call_id: fields["call_id"].as_str().unwrap_or("").to_owned(),
                        execution: fields["execution"].as_str().map(str::to_owned),
                        outcome: outcome.to_owned(),
                    };
                    push_bounded(&mut self.cancellations, &mut self.omitted, cancellation);
                }
            }
            _ => (),
        }
    }
}

/// Only fixed event names from known trace owners enter the timeline. In
/// particular, the arbitrary `message` string is never copied into exports.
fn timeline_label(
    target: &str,
    message: &str,
    record: &Record<'_>,
) -> Option<(&'static str, &'static str)> {
    let span_name = record.span["name"].as_str().unwrap_or("");
    Some(match (target, message, span_name) {
        ("tidepool::host_dynamic_tools", "close", "tool_call") => ("hosted tool call", "host_tool"),
        ("tidepool_extract_cmd::endpoint", "close", "compile_request") => {
            ("compile request", "compile")
        }
        ("tidepool_codegen::prepared_compile", "prepared compile", _) => {
            ("prepared compile", "compile")
        }
        ("exomonad_actor::resident_actor", "jev call answered", _) => ("Jev call answered", "jev"),
        ("exomonad_actor::call_timing", "call timing", _) => ("hosted call timing", "host_call"),
        ("exomonad_actor::resident_actor", "resident actor standing transition", _) => {
            ("actor standing transition", "actor")
        }
        ("tidepool::actor_host", "interactive application launched", _) => {
            ("actor launched", "actor")
        }
        ("tidepool::actor_host", "interactive application retired", _) => {
            ("actor retired", "actor")
        }
        ("exomonad_actor::resident_tools", "workbench cell dispatched to its actor", _) => {
            ("cell dispatched", "execution")
        }
        ("exomonad_actor::resident_actor", "actor notification sent", _) => {
            ("notification sent", "delivery")
        }
        ("exomonad::content", "input unit receipt", _) => ("input unit receipt", "execution"),
        ("exomonad_actor::resident_actor", "effect settled", _) => ("effect settled", "execution"),
        ("exomonad_actor::resident_actor", "reply rejected", _) => ("reply rejected", "execution"),
        (
            "exomonad_actor::resident_actor" | "exomonad_actor::resident_actor::owned_workbench",
            "after-tool slot invoked",
            _,
        ) => ("after-tool slot invoked", "actor"),
        ("exomonad_actor::resident_actor::owned_workbench", "after-tool slot skipped", _) => {
            ("after-tool slot skipped", "actor")
        }
        ("tidepool::host_dynamic_tools", "hosted workbench cancellation", _) => {
            ("hosted workbench cancelled", "host_call")
        }
        ("tidepool::host_dynamic_tools", "resident tool dispatch failed", _) => {
            ("tool dispatch failed", "host_tool")
        }
        ("exomonad_actor::resident_actor", "typed refusal", _) => ("typed refusal", "execution"),
        ("tidepool_extract_cmd::daemon", "compiler request finished", _) => {
            ("compiler request finished", "compile")
        }
        _ => return None,
    })
}

fn trace_id(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
        })
        .map(str::to_owned)
}

fn unknown<T>(reason: &str) -> Evidence<T> {
    Evidence::Unknown {
        reason: reason.into(),
    }
}

fn read_status(run: &Path, bound: u64) -> Option<(crate::exomonad::RunStatus, String)> {
    let path = run.join("status.json");
    let mut bytes = Vec::new();
    File::open(&path)
        .ok()?
        .take(bound)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 >= bound {
        return None;
    }
    Some((
        crate::exomonad::decode_run_status(&bytes).ok()?,
        path.display().to_string(),
    ))
}

pub(super) fn provenance(run: &Path, bound: u64) -> (RunProvenance, Option<PathBuf>) {
    let status = read_status(run, bound);
    let trace = status.as_ref().map(|(status, _)| {
        status
            .workspace
            .join(".exomonad/logs")
            .join(format!("{}.jsonl", status.run_id))
    });
    let field = |value: Option<String>| match (&status, value) {
        (Some((_, source)), Some(value)) => Evidence::Observed {
            value,
            source: source.clone(),
        },
        _ => unknown("No valid bounded status.json evidence"),
    };
    let provenance = RunProvenance {
        run_id: field(status.as_ref().map(|(value, _)| value.run_id.clone())),
        workspace: field(
            status
                .as_ref()
                .map(|(value, _)| value.workspace.display().to_string()),
        ),
        model: field(
            status
                .as_ref()
                .map(|(value, _)| value.agent.model.to_string()),
        ),
        effort: field(
            status
                .as_ref()
                .map(|(value, _)| value.agent.reasoning.to_string()),
        ),
        host_generation: status.as_ref().map_or_else(
            || unknown("No valid bounded status.json evidence"),
            |(value, source)| Evidence::Observed {
                value: value.host_generation,
                source: source.clone(),
            },
        ),
        trace: trace.as_ref().map_or_else(
            || unknown("No validated trace location"),
            |path| {
                if path.is_file() {
                    Evidence::Observed {
                        value: path.display().to_string(),
                        source: run.join("status.json").display().to_string(),
                    }
                } else {
                    unknown("Host trace file absent at recorded workspace location")
                }
            },
        ),
    };
    (provenance, trace)
}

fn duration_ms(text: &str) -> Option<u64> {
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let number: f64 = text[..split].parse().ok()?;
    let multiplier = match &text[split..] {
        "s" => 1000.0,
        "ms" => 1.0,
        "µs" | "us" => 0.001,
        "ns" => 0.000_001,
        _ => return None,
    };
    let ms = number * multiplier;
    (ms.is_finite() && ms >= 0.0 && ms <= u64::MAX as f64).then(|| ms.round() as u64)
}

fn elapsed_ms(fields: &Fields<'_>) -> Option<u64> {
    let busy = duration_ms(fields["time.busy"].as_str()?)?;
    let idle = duration_ms(fields["time.idle"].as_str()?)?;
    busy.checked_add(idle)
}

// ISO UTC timestamps emitted by tracing. Offset timestamps are deliberately unclassified.
fn timestamp_ms(value: &str) -> Option<u64> {
    let (date, clock) = value.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let clock = clock.strip_suffix('Z')?;
    let (h, rest) = clock.split_once(':')?;
    let (m, s) = rest.split_once(':')?;
    let (s, fraction) = s.split_once('.').unwrap_or((s, ""));
    let (h, m, s) = (
        h.parse::<i64>().ok()?,
        m.parse::<i64>().ok()?,
        s.parse::<i64>().ok()?,
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || h > 23
        || m > 59
        || s > 60
        || h < 0
        || m < 0
        || s < 0
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    let fraction = fraction.chars().take(3).collect::<String>();
    let millis = format!("{fraction:0<3}").parse::<i64>().ok()?;
    u64::try_from((days * 86400 + h * 3600 + m * 60 + s) * 1000 + millis).ok()
}

fn actor_key(raw: &str) -> Option<String> {
    if let Some((id, incarnation)) = raw.split_once('@') {
        return (id.parse::<u64>().is_ok() && incarnation.parse::<u64>().is_ok())
            .then(|| raw.into());
    }
    let id = raw
        .strip_prefix("ActorRef { id: ActorId(")?
        .split_once(')')?
        .0
        .parse::<u64>()
        .ok()?;
    let incarnation = raw
        .split("incarnation: Incarnation(")
        .nth(1)?
        .split_once(')')?
        .0
        .parse::<u64>()
        .ok()?;
    Some(format!("{id}@{incarnation}"))
}

fn class_label(raw: &str) -> Option<&str> {
    (!raw.is_empty()
        && raw.len() <= 64
        && raw.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        }))
    .then_some(raw)
}

fn known_phase(raw: &str) -> Option<&str> {
    matches!(
        raw,
        "git_capture_wait"
            | "git_capture"
            | "build_snapshot"
            | "compiler_request_admission"
            | "compiler_response"
            | "compiler_transaction_response"
            | "compiler_preflight"
            | "compiler_service"
            | "compiler_diagnostic_processing"
            | "compiler_response_handoff"
            | "compiler_transaction_admission"
    )
    .then_some(raw)
}

/// Reads the host trace once. The summary covers only the window; the review
/// events cover the whole trace, each carrying its own timestamp, so sections
/// can apply the window themselves and the actor tree keeps first occurrences.
pub(super) fn read_trace(
    path: &Path,
    limits: Limits,
    window: TimeWindow,
    diagnostics: &mut Vec<String>,
    timeline_filter: &TimelineFilter,
) -> (TraceSummary, TraceEvents) {
    let mut summary = TraceSummary {
        producer_health: ProducerTraceHealth::read(path),
        ..TraceSummary::default()
    };
    let mut events = TraceEvents::default();
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            summary.read_health.end = if error.kind() == std::io::ErrorKind::NotFound {
                TraceReadEnd::Missing
            } else {
                TraceReadEnd::Inaccessible
            };
            diagnostics.push(format!(
                "{}: host trace absent or unreadable",
                path.display()
            ));
            return (summary, events);
        }
    };
    let mut reader = BufReader::new(file);
    let max_records = limits
        .records_per_actor
        .saturating_mul(limits.actors)
        .min(MAX_TRACE_RECORDS);
    let bound = limits.bytes_per_record.saturating_add(1) as u64;
    for index in 0..max_records {
        let mut bytes = Vec::new();
        let count = match reader.by_ref().take(bound).read_until(b'\n', &mut bytes) {
            Ok(count) => count,
            Err(_) => {
                summary.read_health.end = TraceReadEnd::ReadFailed;
                diagnostics.push(format!(
                    "{}:{}: trace read failed",
                    path.display(),
                    index + 1
                ));
                return (summary, events);
            }
        };
        if count == 0 {
            summary.read_health.end = TraceReadEnd::Eof;
            return (summary, events);
        }
        summary.read_health.records += 1;
        if count > limits.bytes_per_record {
            summary.read_health.end = TraceReadEnd::OversizedRecord;
            diagnostics.push(format!(
                "{}:{}: oversized trace record; remaining trace not read",
                path.display(),
                index + 1
            ));
            return (summary, events);
        }
        if bytes.last() != Some(&b'\n') {
            summary.read_health.end = TraceReadEnd::IncompleteTail;
            diagnostics.push(format!(
                "{}:{}: incomplete trace tail ignored",
                path.display(),
                index + 1
            ));
            return (summary, events);
        }
        let Ok(record) = serde_json::from_slice::<Record<'_>>(&bytes) else {
            summary.read_health.invalid_json += 1;
            diagnostics.push(format!(
                "{}:{}: invalid trace JSON",
                path.display(),
                index + 1
            ));
            continue;
        };
        let Some(time) = record.timestamp.as_str().and_then(timestamp_ms) else {
            summary.read_health.invalid_timestamp += 1;
            continue;
        };
        events.observe(time, &record);
        if !window.contains(time) {
            summary.timeline_outside_window_events =
                summary.timeline_outside_window_events.saturating_add(1);
            continue;
        }
        let source = format!("{}:{}", path.display(), index + 1);
        let fields = &record.fields;
        let message = fields["message"].as_str().unwrap_or("");
        let target = record.target.as_str().unwrap_or("");
        if target == "exomonad_harness::timing" && fields["timing_kind"] == "invocation_summary" {
            match InvocationSummary::read(&record, time, source.clone()) {
                Ok(row)
                    if !matches_selection(
                        timeline_filter,
                        row.actor.as_deref(),
                        row.execution.as_deref(),
                        row.call_id.as_deref(),
                    ) =>
                {
                    summary.read_health.filtered_summaries += 1
                }
                Ok(row) if summary.invocations.len() < 256 => summary.invocations.push(row),
                Ok(_) => summary.read_health.omitted_summaries += 1,
                Err(error) => {
                    summary.read_health.rejected_summaries += 1;
                    diagnostics.push(format!("{source}: {error}"));
                }
            }
        }
        if target == "tidepool::host_dynamic_tools" && message == "resident tool dispatch failed" {
            if !matches!(fields["failure_schema"], Atom::Missing)
                && fields["failure_schema"].as_u64() != Some(1)
            {
                diagnostics.push(format!("{source}: unsupported failure observation schema"));
                continue;
            }
            let label = |key: &str| {
                fields[key]
                    .as_str()
                    .and_then(class_label)
                    .map(str::to_owned)
            };
            let execution = recorded_id(&record, "execution");
            let call_id = recorded_id(&record, "call_id");
            let actor = fields["actor"]
                .as_str()
                .or_else(|| span_field(&record, "actor"))
                .and_then(actor_key);
            if matches_selection(
                timeline_filter,
                actor.as_deref(),
                execution.as_deref(),
                call_id.as_deref(),
            ) {
                if summary.failures.len() < MAX_EVENTS_PER_KIND {
                    summary.failures.push(FailureObservation {
                        observation_stage: label("observation_stage"),
                        schema: fields["failure_schema"].as_u64(),
                        run_id: recorded_id(&record, "run_id"),
                        request_id: recorded_id(&record, "request_id"),
                        at_unix_ms: time,
                        source: source.clone(),
                        execution,
                        call_id,
                        class: label("failure_class"),
                        phase: label("failure_phase"),
                        cause_kind: label("cause_kind"),
                        compiler_close_kind: label("compiler_close_kind"),
                        compiler_resources_retired: fields["compiler_resources_retired"].as_bool(),
                        compiler_close_reason: label("compiler_close_reason"),
                        cancellation_cause: label("cancellation_cause"),
                    });
                } else {
                    summary.read_health.omitted_failures += 1;
                }
            }
        }
        let span = &record.span;
        let spans = record.spans.as_deref();
        if !message.is_empty() {
            let label = timeline_label(target, message, &record);
            if label.is_none() {
                summary.timeline_unclassified_events =
                    summary.timeline_unclassified_events.saturating_add(1);
            }
            if let Some((name, category)) = label {
                let actor = fields["actor"]
                    .as_str()
                    .and_then(actor_key)
                    .or_else(|| {
                        Some(format!(
                            "{}@{}",
                            lenient_u64(&fields["actor"])?,
                            lenient_u64(&fields["incarnation"])?
                        ))
                    })
                    .or_else(|| span_field(&record, "actor").and_then(actor_key));
                let execution = trace_id(span_field(&record, "execution"))
                    .or_else(|| trace_id(fields["execution"].as_str()));
                let call_id = trace_id(span_field(&record, "call_id"))
                    .or_else(|| trace_id(fields["call_id"].as_str()));
                let matches = timeline_filter
                    .actor
                    .as_ref()
                    .is_none_or(|want| actor.as_ref() == Some(want))
                    && timeline_filter
                        .execution
                        .as_ref()
                        .is_none_or(|want| execution.as_ref() == Some(want))
                    && timeline_filter
                        .call_id
                        .as_ref()
                        .is_none_or(|want| call_id.as_ref() == Some(want));
                if matches {
                    if summary.timeline.len() < 100_000 {
                        let duration_ms = match message {
                            "close" => elapsed_ms(fields),
                            "call timing" => lenient_u64(&fields["total_ms"]),
                            "prepared compile" => lenient_u64(&fields["total_ms"]),
                            "jev call answered"
                            | "compiler request finished"
                            | "after-tool slot invoked"
                            | "after-tool slot skipped" => lenient_u64(&fields["elapsed_ms"]),
                            _ => None,
                        };
                        // Only tracing's close records carry an end timestamp for
                        // the span named in the record. Other durations are values
                        // in event args; their timestamp is left untouched.
                        let interval_start_unix_ms = (message == "close")
                            .then(|| duration_ms.and_then(|duration| time.checked_sub(duration)))
                            .flatten();
                        let compile_close = target == "tidepool_extract_cmd::endpoint"
                            && message == "close"
                            && record.span["name"] == "compile_request";
                        summary.timeline.push(TimelineEvent {
                            compile_request: compile_close
                                .then(|| trace_id(record.span["compile_request"].as_str()))
                                .flatten(),
                            compile_layer: compile_close.then(|| {
                                CompileExecutionLayer::from_recorded(
                                    record.span["execution_layer"].as_str(),
                                )
                            }),
                            name: name.into(),
                            category: category.into(),
                            at_unix_ms: time,
                            duration_ms,
                            interval_start_unix_ms,
                            actor,
                            execution,
                            call_id,
                            certainty: "observed",
                            source: source.clone(),
                        });
                    } else {
                        summary.omitted_timeline_events += 1;
                    }
                } else {
                    summary.timeline_filtered_events =
                        summary.timeline_filtered_events.saturating_add(1);
                }
            }
        }
        if let (Some(phase), Some(ms)) = (
            fields["phase"].as_str().and_then(known_phase),
            fields["elapsed_ms"].as_u64(),
        ) {
            summary.phases.entry(phase.into()).or_default().add(ms);
            if let Some(id) = span["compile_request"].as_str().or_else(|| {
                spans.and_then(|items| {
                    items
                        .iter()
                        .find_map(|item| item["compile_request"].as_str())
                })
            }) {
                summary.link("phase", id, ms, &source, None);
            }
        }
        match (target, message) {
            ("tidepool::host_dynamic_tools", "close") if span["name"] == "tool_call" => {
                if let (Some(tool), Some(ms)) = (span["tool"].as_str(), elapsed_ms(fields)) {
                    summary.host_tools.entry(tool.into()).or_default().add(ms);
                    if let Some(id) = span["call_id"].as_str() {
                        summary.timing_correlations.host_call_id += 1;
                        summary.link("host_tool", id, ms, &source, None);
                    }
                }
            }
            ("tidepool_extract_cmd::endpoint", "close") if span["name"] == "compile_request" => {
                if let Some(ms) = elapsed_ms(fields) {
                    let layer =
                        CompileExecutionLayer::from_recorded(span["execution_layer"].as_str());
                    summary.compile_layers.add(&layer, ms);
                    if let Some(id) = span["compile_request"].as_str() {
                        summary.link("compile_request", id, ms, &source, Some(layer));
                    }
                }
                if span["compile_request"].as_str().is_some() {
                    summary.timing_correlations.compile_request_id += 1;
                }
            }
            ("tidepool_codegen::prepared_compile", "prepared compile") => {
                if let Some(ms) = fields["total_ms"].as_u64() {
                    summary.prepared_compiles.add(ms);
                }
            }
            ("exomonad_actor::resident_actor", "jev call answered") => {
                if let Some(ms) = fields["elapsed_ms"]
                    .as_u64()
                    .or_else(|| fields["elapsed_ms"].as_str().and_then(|s| s.parse().ok()))
                {
                    summary.jev_calls.add(ms);
                }
                if spans.is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["execution"].as_str().is_some())
                }) {
                    summary.timing_correlations.jev_execution_id += 1;
                    if let (Some(id), Some(ms)) = (
                        spans.and_then(|items| {
                            items.iter().find_map(|item| item["execution"].as_str())
                        }),
                        fields["elapsed_ms"].as_u64().or_else(|| {
                            fields["elapsed_ms"]
                                .as_str()
                                .and_then(|value| value.parse().ok())
                        }),
                    ) {
                        summary.link("jev_execution", id, ms, &source, None);
                    }
                }
            }
            ("exomonad::content", "input unit receipt") => {
                if let Some(status) = fields["status"]
                    .as_str()
                    .filter(|value| matches!(*value, "Committed" | "Rejected" | "NotRun"))
                {
                    *summary.input_units.entry(status.into()).or_default() += 1;
                }
            }
            ("tidepool::host_dynamic_tools", "resident tool dispatch failed") => {
                if let Some(class) = fields["failure_class"].as_str().and_then(class_label) {
                    *summary.dispatch_failures.entry(class.into()).or_default() += 1;
                } else {
                    summary.unclassified_dispatch_failures += 1;
                }
            }
            (_, "typed refusal") => {
                if let Some(class) = fields["refusal_kind"].as_str().and_then(class_label) {
                    *summary.typed_refusals.entry(class.into()).or_default() += 1;
                }
            }
            (
                "tidepool::actor_host",
                "interactive application launched" | "interactive application retired",
            ) => {
                if let Some(actor) = fields["actor"].as_str().and_then(actor_key) {
                    let lifecycle = summary.actor_lifecycle.entry(actor).or_default();
                    let observation = Evidence::Observed {
                        value: record.timestamp.as_str().unwrap_or_default().to_owned(),
                        source,
                    };
                    if message.ends_with("launched") {
                        lifecycle.launched = observation;
                    } else {
                        lifecycle.retired = observation;
                    }
                }
            }
            _ => (),
        }
    }
    match reader.fill_buf() {
        Ok([]) => summary.read_health.end = TraceReadEnd::Eof,
        Ok(_) => {
            summary.read_health.end = TraceReadEnd::RecordLimit;
            diagnostics.push(format!(
                "{}: trace record limit reached; unread suffix not inspected",
                path.display()
            ));
        }
        Err(_) => {
            summary.read_health.end = TraceReadEnd::ReadFailed;
            diagnostics.push(format!(
                "{}: trace read failed at record boundary",
                path.display()
            ));
        }
    }
    (summary, events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn projected_spans_and_rejection_prefix_keep_existing_semantics() {
        let bytes =
            br#"{"span":{"execution":"current"},"spans":[{"execution":"outer"},{"execution":7}]}"#;
        let record: Record<'_> = serde_json::from_slice(bytes).unwrap();
        assert_eq!(span_field(&record, "execution"), Some("outer"));
        let record: Record<'_> =
            serde_json::from_slice(br#"{"span":{"execution":"current"},"spans":[{}]}"#).unwrap();
        assert_eq!(span_field(&record, "execution"), Some("current"));
        let mut events = TraceEvents::default();
        for (index, length) in [(1, 64), (2, 65)] {
            let bytes = serde_json::to_vec(&serde_json::json!({
                "fields":{"message":"input unit receipt","status":"Rejected","index":index,
                    "output":format!("reply rejected: {}(private suffix λ)","A".repeat(length))},
                "span":{"execution":"rejected-execution"}
            }))
            .unwrap();
            let record: Record<'_> = serde_json::from_slice(&bytes).unwrap();
            events.observe(0, &record);
        }
        assert_eq!(
            events.rejected_units.get(&("rejected-execution".into(), 1)),
            Some(&Some("A".repeat(64)))
        );
        assert_eq!(
            events.rejected_units.get(&("rejected-execution".into(), 2)),
            Some(&None)
        );
        let record: Record<'_> = serde_json::from_slice(br#"{"fields":{"total_ms":"19","preparation_wait_ms":null,"actor":3,"incarnation":"1"}}"#).unwrap();
        assert_eq!(lenient_u64(&record.fields["total_ms"]), Some(19));
        assert_eq!(lenient_u64(&record.fields["preparation_wait_ms"]), None);
        assert_eq!(lenient_u64(&record.fields["incarnation"]), Some(1));
    }

    #[test]
    fn production_invocation_summary_roundtrips_through_host_formatter_and_reader() {
        use tidepool_toolchain::timing::{record_host_work, HostWorkCounter, InvocationTiming};
        let encoded = crate::exomonad::run_map_trace_action(|| {
            let span = tracing::info_span!(
                "cell",
                execution = "actual-execution",
                call_id = "actual-call"
            );
            let _entered = span.enter();
            let mut timing = InvocationTiming::start_summary("cell.prepare", "admit");
            for _ in 0..3 {
                let nested = InvocationTiming::start_scoped("products.item", "decode");
                record_host_work(HostWorkCounter::PreparedInputByte, 17);
                nested.finish(true);
            }
            timing.advance("publish");
            timing.finish(true);
            InvocationTiming::start_summary("cell.seal", "refuse").finish(false);
            InvocationTiming::start_summary("runtime.declaration_adoption", "validate_item")
                .finish(true);
            InvocationTiming::start_summary("new.owner_scope", "work").finish(true);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, encoded).unwrap();
        let mut diagnostics = Vec::new();
        let (report, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut diagnostics,
            &TimelineFilter {
                execution: Some("actual-execution".into()),
                call_id: Some("actual-call".into()),
                ..Default::default()
            },
        );
        assert_eq!(report.read_health.rejected_summaries, 0, "{diagnostics:?}");
        assert_eq!(report.invocations.len(), 4, "{diagnostics:?}");
        assert_eq!(
            report.invocations[2].sequence,
            "runtime.declaration_adoption"
        );
        assert_eq!(report.invocations[3].sequence, "new.owner_scope");
        let prepare = &report.invocations[0];
        assert!(matches!(prepare.outcome, InvocationOutcome::Complete));
        assert!(matches!(
            report.invocations[1].outcome,
            InvocationOutcome::Error
        ));
        assert_eq!(prepare.execution.as_deref(), Some("actual-execution"));
        assert_eq!(prepare.work.get("PreparedInputByte"), Some(&51));
        assert_eq!(
            report.invocations[1].work.get("PreparedInputByte"),
            Some(&0)
        );
        assert_eq!(prepare.work.len(), HostWorkCounter::ALL.len());
        let nested = prepare
            .phases
            .iter()
            .find(|p| p.sequence == "products.item" && p.phase == "decode")
            .unwrap();
        assert_eq!(nested.count, 3);
        assert_eq!(nested.complete, 3);
        assert_eq!(
            prepare.phase_count, 2,
            "sequential phases exclude nested aggregate intervals"
        );
        if let Some(unaccounted) = prepare.unaccounted_wall_ns {
            assert_eq!(
                prepare.phase_wall_ns.checked_add(unaccounted),
                Some(prepare.wall_ns)
            );
        }
        assert!(matches!(report.read_health.end, TraceReadEnd::Eof));
    }

    #[test]
    fn trace_record_bound_distinguishes_exact_eof_from_unread_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let fixture = invocation_fixture();
        let limits = Limits {
            actors: 1,
            records_per_actor: 1,
            ..Limits::default()
        };
        fs::write(&path, format!("{fixture}\n")).unwrap();
        let read = || {
            read_trace(
                &path,
                limits,
                TimeWindow::default(),
                &mut vec![],
                &TimelineFilter::default(),
            )
            .0
        };
        assert!(matches!(read().read_health.end, TraceReadEnd::Eof));
        fs::write(&path, format!("{fixture}\n{{truncated suffix")).unwrap();
        let report = read();
        assert!(matches!(report.read_health.end, TraceReadEnd::RecordLimit));
        assert_eq!(report.read_health.records, 1);
        assert_eq!(
            report.read_health.invalid_json, 0,
            "unread suffix was not classified"
        );
    }

    #[test]
    fn producer_health_observations_never_imply_complete_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let trace = dir.path().join("run.jsonl");
        let path = dir.path().join("run-trace-health.json");
        assert!(matches!(
            ProducerTraceHealth::read(&trace),
            ProducerTraceHealth::Missing { .. }
        ));
        for snapshot in ["startup", "interval", "owner_dropped"] {
            fs::write(
                &path,
                serde_json::json!({"schema":1,"observed_at_unix_ms":123,"snapshot":snapshot,
                "queue_dropped_records":7,"write_errors":2,"flush_errors":1})
                .to_string(),
            )
            .unwrap();
            let ProducerTraceHealth::Observed {
                observation,
                source,
            } = ProducerTraceHealth::read(&trace)
            else {
                panic!("valid health observation");
            };
            assert_eq!(observation.queue_dropped_records, 7);
            assert_eq!(observation.observed_at_unix_ms, 123);
            assert_eq!(source, path.display().to_string());
        }
        for payload in [
            r#"{"schema":2}"#,
            r#"{"schema":1,"snapshot":"owner_dropped"}"#,
            "not JSON",
        ] {
            fs::write(&path, payload).unwrap();
            assert!(matches!(
                ProducerTraceHealth::read(&trace),
                ProducerTraceHealth::Invalid { .. }
            ));
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            ProducerTraceHealth::read(&trace),
            ProducerTraceHealth::Inaccessible { .. }
        ));
    }

    fn invocation_fixture() -> serde_json::Value {
        serde_json::json!({"timestamp":"2026-09-23T10:00:00Z","target":"exomonad_harness::timing",
            "span":{"name":"cell","execution":"exec-1","call_id":"call-1"},
            "fields":{"message":"cell timing summary","timing_kind":"invocation_summary","schema":2,
                "sequence":"cell.prepare","outcome":"error","clock_domain":"CLOCK_MONOTONIC","inclusive":true,
                "coverage":"sequential_phase_intervals","aggregate_coverage":"inclusive_nested_intervals",
                "cpu_scope":"current_thread","wall_ns":100,"phase_count":1,"phase_wall_ns":80,
                "unaccounted_wall_ns":20,"thread_cpu_ns":0,
                "phases_json":r#"[{"sequence":"prepare","phase":"compile","count":1,"wall_ns":80,"thread_cpu_ns":null,"complete":0,"error":1,"early_exit":0,"panic":0}]"#,
                "work_json":r#"{"CompileViewCapture":0}"#}})
    }

    #[test]
    fn invocation_summary_preserves_missing_zero_nested_coverage_and_exact_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let first = invocation_fixture();
        let mut second = first.clone();
        second["span"]["execution"] = "exec-2".into();
        second["span"].as_object_mut().unwrap().remove("call_id");
        let legacy = serde_json::json!({"timestamp":"2026-09-23T10:00:00Z","target":"exomonad_actor::call_timing",
            "fields":{"message":"call timing","actor":1,"incarnation":1,"tool":"haskell","total_ms":1}});
        fs::write(&path, format!("{first}\n{second}\n{legacy}\n")).unwrap();
        let (summary, events) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut vec![],
            &TimelineFilter {
                call_id: Some("call-1".into()),
                ..Default::default()
            },
        );
        assert_eq!(summary.invocations.len(), 1);
        assert_eq!(summary.read_health.filtered_summaries, 1);
        assert_eq!(
            events.calls.len(),
            1,
            "legacy review remains a separate projection"
        );
        let row = &summary.invocations[0];
        assert_eq!(row.thread_cpu_ns, Some(0));
        assert_eq!(row.phase_thread_cpu_ns, None);
        assert_eq!(row.start_ns, None);
        assert_eq!(row.work.get("CompileViewCapture"), Some(&0));
        assert_eq!(row.work.get("CompileViewBuild"), None);
        assert_eq!(row.phases[0].error, 1);
        assert_eq!(row.source, format!("{}:1", path.display()));
        assert_eq!(row.aggregate_coverage, "inclusive_nested_intervals");
        assert!(matches!(summary.read_health.end, TraceReadEnd::Eof));
    }

    #[test]
    fn invocation_summary_refuses_unknown_schema_wrong_types_and_inconsistent_counts() {
        for (key, value) in [
            ("schema", serde_json::json!(3)),
            ("sequence", serde_json::json!("")),
            ("sequence", serde_json::json!("x".repeat(129))),
            ("sequence", serde_json::json!(42)),
            ("thread_cpu_ns", serde_json::json!("0")),
            ("thread_cpu_ns", serde_json::json!({"invalid":0})),
            ("work_json", serde_json::json!(r#"{"UnknownCounter":0}"#)),
            (
                "work_json",
                serde_json::json!(r#"{"CompileViewCapture":-1}"#),
            ),
            (
                "phases_json",
                serde_json::json!(
                    r#"[{"sequence":"s","phase":"p","count":2,"wall_ns":0,"thread_cpu_ns":null,"complete":1,"error":0,"early_exit":0,"panic":0}]"#
                ),
            ),
        ] {
            let mut fixture = invocation_fixture();
            fixture["fields"][key] = value;
            let encoded = serde_json::to_vec(&fixture).unwrap();
            let record: Record<'_> = serde_json::from_slice(&encoded).unwrap();
            assert!(
                InvocationSummary::read(&record, 0, "test:1".into()).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn invocation_summary_retention_and_payload_budgets_report_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let fixture = invocation_fixture();
        let mut bounded_label = fixture.clone();
        bounded_label["fields"]["sequence"] = "x".repeat(128).into();
        let encoded = serde_json::to_vec(&bounded_label).unwrap();
        let record: Record<'_> = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            InvocationSummary::read(&record, 0, "bounded:1".into())
                .unwrap()
                .sequence
                .len(),
            128
        );
        fs::write(&path, format!("{fixture}\n").repeat(257)).unwrap();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut vec![],
            &TimelineFilter::default(),
        );
        assert_eq!(summary.invocations.len(), 256);
        assert_eq!(summary.read_health.omitted_summaries, 1);
        let mut large = fixture;
        large["fields"]["phases_json"] = " ".repeat(131_073).into();
        let encoded = serde_json::to_vec(&large).unwrap();
        let record: Record<'_> = serde_json::from_slice(&encoded).unwrap();
        assert!(InvocationSummary::read(&record, 0, "large:1".into())
            .unwrap_err()
            .contains("budget"));
    }

    #[test]
    fn trace_health_and_failure_facts_preserve_partial_and_unavailable_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let read = |path: &Path| {
            read_trace(
                path,
                Limits::default(),
                TimeWindow::default(),
                &mut vec![],
                &TimelineFilter::default(),
            )
            .0
        };
        assert!(matches!(read(&path).read_health.end, TraceReadEnd::Missing));
        let inaccessible = dir.path().join("not-a-directory");
        fs::write(&inaccessible, "file").unwrap();
        assert!(matches!(
            read(&inaccessible.join("trace")).read_health.end,
            TraceReadEnd::Inaccessible
        ));
        let failure = serde_json::json!({"timestamp":"2026-09-23T10:00:00Z","target":"tidepool::host_dynamic_tools",
            "span":{"name":"cell","execution":"exec-1"},"fields":{"message":"resident tool dispatch failed",
            "failure_class":"compile","failure_phase":"prepare","compiler_close_kind":"unconfirmed",
            "cancellation_cause":"explicit_cancellation","error":"secret source must not classify"}});
        fs::write(&path, format!("{{bad}}\n{{}}\n{failure}\n{{")).unwrap();
        let report = read(&path);
        assert_eq!(report.read_health.invalid_json, 1);
        assert_eq!(report.read_health.invalid_timestamp, 1);
        assert!(matches!(
            report.read_health.end,
            TraceReadEnd::IncompleteTail
        ));
        assert_eq!(report.failures.len(), 1);
        assert_eq!(
            report.failures[0].compiler_close_kind.as_deref(),
            Some("unconfirmed")
        );
        assert_eq!(report.failures[0].cause_kind, None);
        assert_eq!(report.failures[0].call_id, None);
        assert!(!serde_json::to_string(&report)
            .unwrap()
            .contains("secret source"));
    }

    #[test]
    fn compiler_layer_observations_do_not_add_nested_request_spans() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        // Actual startup shape: a submission closes while the identically named
        // wrapper remains in the span stack; both carry the same input digest.
        let close = |id: &str, layer: Option<&str>, busy: &str| {
            let mut row = serde_json::json!({"timestamp":"2026-10-30T08:42:46.208782Z",
                "target":"tidepool_extract_cmd::endpoint","fields":{"message":"close","time.busy":busy,"time.idle":"0ms"},
                "span":{"name":"compile_request","compile_request":id},
                "spans":[{"name":"compile_request","compile_request":id,"execution_layer":"transaction_wrapper"}]});
            if let Some(layer) = layer {
                row["span"]["execution_layer"] = layer.into();
            }
            row
        };
        let rows = [
            close("66578a230a083429", Some("endpoint_submission"), "21.9s"),
            close("66578a230a083429", Some("transaction_wrapper"), "21.9s"),
            close("544aa8bcc6cc6df7", Some("endpoint_submission"), "5.00s"),
            close("544aa8bcc6cc6df7", Some("transaction_wrapper"), "5.02s"),
            close("direct", Some("physical"), "7ms"),
            close("legacy", None, "3ms"),
            close("new-layer", Some("future-layer"), "4ms"),
        ];
        fs::write(
            &path,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut vec![],
            &TimelineFilter::default(),
        );
        assert_eq!(summary.compile_layers.endpoint_submissions.count, 2);
        assert_eq!(summary.compile_layers.endpoint_submissions.total_ms, 26_900);
        assert_eq!(summary.compile_layers.transaction_wrappers.count, 2);
        assert_eq!(summary.compile_layers.transaction_wrappers.total_ms, 26_920);
        assert_eq!(summary.compile_layers.physical.count, 1);
        assert_eq!(summary.compile_layers.physical.total_ms, 7);
        assert_eq!(summary.compile_layers.legacy_or_unknown.count, 2);
        assert_eq!(summary.compile_layers.legacy_or_unknown.total_ms, 7);
        assert_eq!(summary.timing_links[0].id, summary.timing_links[1].id);
        assert_eq!(
            summary.timing_links[0].compile_layer,
            Some(CompileExecutionLayer::EndpointSubmission)
        );
        assert_eq!(
            summary.timing_links[1].compile_layer,
            Some(CompileExecutionLayer::TransactionWrapper)
        );
        assert_eq!(
            summary.timeline[5].compile_layer,
            Some(CompileExecutionLayer::Unavailable),
            "missing own layer must not borrow its parent's layer"
        );
        assert_eq!(
            summary.timeline[6].compile_layer,
            Some(CompileExecutionLayer::Other {
                raw: "future-layer".into(),
                truncated: false
            })
        );
        assert_eq!(
            summary.timeline[0].compile_request.as_deref(),
            Some("66578a230a083429")
        );
        let json = serde_json::to_value(&summary).unwrap();
        assert!(
            json.get("compile_requests").is_none(),
            "ambiguous cross-layer total is removed"
        );
        let mut report = super::super::read_run(dir.path(), Limits::default()).unwrap();
        report.trace = summary;
        let export = report.perfetto_trace();
        assert_eq!(
            export["traceEvents"][0]["args"]["compile_layer"]["kind"],
            "endpoint_submission"
        );
        assert!(report
            .concise()
            .contains("layers overlap and are not additive"));
    }

    #[test]
    fn compiler_layer_unknown_labels_remain_bounded_and_unclassified() {
        let raw = format!("endpoint_submission{}", "λ".repeat(200));
        let layer = CompileExecutionLayer::from_recorded(Some(&raw));
        let CompileExecutionLayer::Other {
            raw: retained,
            truncated,
        } = &layer
        else {
            panic!("not an exact declared layer");
        };
        assert!(*truncated);
        assert_eq!(retained.chars().count(), 128);
        let mut summary = CompileLayerTimings::default();
        summary.add(&layer, 0);
        assert_eq!(summary.legacy_or_unknown.count, 1);
        assert_eq!(summary.legacy_or_unknown.total_ms, 0);
        assert_eq!(summary.endpoint_submissions.count, 0);
    }

    #[test]
    fn structured_trace_counts_without_classifying_output_or_error_prose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let records = [
            serde_json::json!({"timestamp":"2026-09-23T10:00:00.000Z","target":"tidepool::host_dynamic_tools","fields":{"message":"close","time.busy":"1.5s","time.idle":"500ms"},"span":{"name":"tool_call","tool":"haskell","call_id":"call-1"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:01.000Z","target":"tidepool_extract_cmd::endpoint","fields":{"message":"close","time.busy":"120ms","time.idle":"2ms"},"span":{"name":"compile_request","compile_request":"compile-1"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:02.000Z","target":"tidepool_codegen::prepared_compile","fields":{"message":"prepared compile","total_ms":91}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:03.000Z","target":"exomonad_actor::resident_actor","fields":{"message":"jev call answered","elapsed_ms":"73"},"spans":[{"name":"cell","execution":"exec-1"}]}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:04.000Z","target":"exomonad::content","fields":{"message":"input unit receipt","status":"Rejected","output":"secret ReplyUnauthorized"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:05.000Z","target":"tidepool::host_dynamic_tools","fields":{"message":"resident tool dispatch failed","error":"secret ReplyUnauthorized"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:06.000Z","target":"exomonad_actor::resident_actor","fields":{"message":"typed refusal","refusal_kind":"reply_unauthorized"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:07.000Z","target":"tidepool::actor_host","fields":{"message":"interactive application launched","actor":"ActorRef { id: ActorId(2), incarnation: Incarnation(1) }"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:08.000Z","target":"tidepool::host_dynamic_tools","fields":{"message":"close","time.busy":"10s","time.idle":"0ms"},"span":{"name":"tool_call","tool":"bash"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:07.500Z","target":"tidepool_extract_cmd::daemon","fields":{"message":"compiler request finished","phase":"compiler_service","elapsed_ms":830,"worker_source":"secret"},"span":{"name":"compile_request","compile_request":"compile-1"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:07.600Z","target":"tidepool_extract_cmd::daemon","fields":{"message":"compiler diagnostics processed","phase":"compiler_diagnostic_processing","elapsed_ms":21},"span":{"name":"compile_request","compile_request":"compile-1"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:07.700Z","target":"tidepool_extract_cmd::daemon","fields":{"message":"compiler response handoff finished","phase":"compiler_response_handoff","elapsed_ms":4},"span":{"name":"compile_request","compile_request":"compile-1"}}),
        ];
        fs::write(
            &path,
            records
                .iter()
                .map(|record| format!("{record}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut diagnostics = Vec::new();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow {
                from_unix_ms: Some(1790157600000),
                until_unix_ms: Some(1790157608000),
            },
            &mut diagnostics,
            &TimelineFilter::default(),
        );
        assert_eq!(summary.phases["compiler_service"].count, 1);
        assert_eq!(summary.phases["compiler_service"].total_ms, 830);
        assert_eq!(
            summary.phases["compiler_diagnostic_processing"].total_ms,
            21
        );
        assert_eq!(summary.phases["compiler_response_handoff"].total_ms, 4);
        assert_eq!(summary.host_tools["haskell"].total_ms, 2000);
        assert_eq!(summary.compile_layers.legacy_or_unknown.total_ms, 122);
        assert_eq!(summary.prepared_compiles.count, 1);
        assert_eq!(summary.jev_calls.count, 1);
        assert_eq!(summary.input_units["Rejected"], 1);
        assert_eq!(summary.typed_refusals["reply_unauthorized"], 1);
        assert_eq!(summary.unclassified_dispatch_failures, 1);
        assert_eq!(summary.timing_links.len(), 6);
        assert_eq!(summary.timing_links[0].id, "call-1");
        assert_eq!(summary.timing_links[1].id, "compile-1");
        assert_eq!(summary.timing_links[2].id, "exec-1");
        assert_eq!(summary.timing_links[3].id, "compile-1");
        assert!(summary.dispatch_failures.is_empty());
        assert!(summary.actor_lifecycle.contains_key("2@1"));
        assert!(!summary.host_tools.contains_key("bash"));
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn call_timing_preserves_preparation_wait_presence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let records =
            [(None, None), (Some(0), Some(0)), (Some(31), Some(1))].map(|(wait_ms, wait_count)| {
                let mut fields = serde_json::json!({
                    "message": "call timing", "actor": 1, "incarnation": 1,
                    "tool": "haskell", "total_ms": 40, "outcome": "Committed"
                });
                if let Some(value) = wait_ms {
                    fields["preparation_wait_ms"] = value.into();
                }
                if let Some(value) = wait_count {
                    fields["preparation_wait_count"] = value.into();
                }
                serde_json::json!({"timestamp": "2026-09-23T10:00:00Z", "fields": fields})
            });
        fs::write(
            &path,
            records
                .iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut diagnostics = Vec::new();
        let (_, events) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut diagnostics,
            &TimelineFilter::default(),
        );
        let observed = events
            .calls
            .iter()
            .map(|call| (call.preparation_wait_ms, call.preparation_wait_count))
            .collect::<Vec<_>>();
        assert_eq!(
            observed,
            [(None, None), (Some(0), Some(0)), (Some(31), Some(1))]
        );
        let serialized = serde_json::to_value(&events.calls).unwrap();
        assert!(serialized[0]["preparation_wait_ms"].is_null());
        assert_eq!(serialized[1]["preparation_wait_ms"], 0);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn trace_limit_reports_incomplete_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(
            &path,
            "{\"timestamp\":\"2026-09-23T10:00:00Z\"}\n{\"incomplete\":",
        )
        .unwrap();
        let mut diagnostics = Vec::new();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut diagnostics,
            &TimelineFilter::default(),
        );
        assert!(summary.host_tools.is_empty());
        assert!(diagnostics
            .iter()
            .any(|line| line.contains("incomplete trace tail")));
    }

    #[test]
    fn timeline_filter_keeps_recorded_refs_and_does_not_join_missing_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let records = [
            serde_json::json!({"timestamp":"2026-09-23T10:00:00Z","target":"exomonad_actor::call_timing","fields":{"message":"call timing","actor":2,"incarnation":1,"tool":"haskell","total_ms":40,"outcome":"ok"}}),
            serde_json::json!({"timestamp":"2026-09-23T10:00:01Z","target":"exomonad_actor::resident_actor","fields":{"message":"jev call answered","elapsed_ms":12},"spans":[{"name":"cell","execution":"exec-1"}]}),
        ];
        fs::write(
            &path,
            records
                .iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut diagnostics = Vec::new();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut diagnostics,
            &TimelineFilter {
                actor: Some("2@1".into()),
                ..TimelineFilter::default()
            },
        );
        assert_eq!(summary.timeline.len(), 1);
        assert_eq!(summary.timeline[0].actor.as_deref(), Some("2@1"));
        assert!(summary.timeline[0].call_id.is_none());
        assert!(summary.timeline[0].source.ends_with("trace.jsonl:1"));
        assert_eq!(summary.timeline[0].certainty, "observed");
    }

    #[test]
    fn sanitized_wave_fixture_exports_overlapping_observations_without_flow_edges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, include_str!("fixtures/review-trace.jsonl")).unwrap();
        let mut diagnostics = Vec::new();
        let (summary, _) = read_trace(
            &path,
            Limits::default(),
            TimeWindow::default(),
            &mut diagnostics,
            &TimelineFilter::default(),
        );
        assert!(summary
            .timeline
            .iter()
            .any(|event| event.execution.as_deref() == Some("exec-root-1")));
        assert!(summary
            .timeline
            .iter()
            .any(|event| event.actor.as_deref() == Some("2@1") && event.duration_ms.is_some()));
        assert!(summary.timeline.iter().any(|event| event.call_id.is_none()));
        let export = serde_json::to_value(&summary.timeline).unwrap();
        assert!(!export.to_string().contains("flow"));
        assert!(export.to_string().contains("trace.jsonl:"));
    }
}
