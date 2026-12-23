//! Two ordinary bindings in one checked private World. Measure the compiler
//! and native stages separately, then verify both results and their adoption.
//! World bootstrap precedes the measurements. This session has no actor queue,
//! model request or public notebook publication.
//!
//! Use the counted runner's full trace to include per-owner reuse decisions.
//! A minimal trace retains compile summaries and executed request identities.
//!
//! ```text
//! just test-target tidepool-runtime session \
//!   --exact service_cell_warm_timing::two_ordinary_cells_report_checked_world_reuse \
//!   --expected-count 1 --output-dir "$(mktemp -d)" --retain-artifacts --trace-profile full
//! ```
//!
//! Schema 2 records one JSONL row per cell and one summary in
//! `$TIDEPOOL_TEST_ARTIFACT_ROOT/warm-timing.jsonl` or `$TIDEPOOL_WARM_TIMING_OUT`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tidepool_extract_cmd::{CompilerRequestMode, CompilerTraceProfile};
use tidepool_toolchain::timing::{CompileSummary, COMPILE_SUMMARY_PREFIX};

use super::compiler_test_support::{BenchmarkNotebook, MeasuredBind};

const ROUTE: &str = "checked-private-world";
const SCHEMA: u8 = 2;

// Diagnostic budgets for two small cells. Fail explicitly on incomplete
// evidence, including a worker stream that never reaches response handoff.
const MAX_CAPTURE_BYTES: usize = 64 << 20;
const MAX_DAEMON_LINE_BYTES: u64 = 8 << 20;
const MAX_LOG_LINES: usize = 500_000;
const MAX_REUSE_ROWS: usize = 20_000;
const MAX_REQUESTS_PER_CELL: usize = 64;

#[derive(Clone)]
struct CapturedLog {
    bytes: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
}

impl CapturedLog {
    fn new() -> Self {
        Self {
            bytes: Arc::new(Mutex::new(Vec::new())),
            truncated: Arc::new(AtomicBool::new(false)),
        }
    }

    fn offset(&self) -> usize {
        self.bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    fn slice_from(&self, start: usize) -> Vec<u8> {
        let guard = self
            .bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get(start..).unwrap_or_default().to_vec()
    }

    fn truncated(&self) -> bool {
        self.truncated.load(Ordering::Relaxed)
    }
}

impl std::io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut guard = self
            .bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let room = MAX_CAPTURE_BYTES.saturating_sub(guard.len());
        if room < bytes.len() {
            guard.extend_from_slice(&bytes[..room]);
            self.truncated.store(true, Ordering::Relaxed);
        } else {
            guard.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
    type Writer = CapturedLog;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Process-wide capture: native install/compile events can be emitted from the
/// blocking pool, so a thread-local default would lose them.
fn install_event_capture() -> CapturedLog {
    let log = CapturedLog::new();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            "warn,tidepool_extract_cmd::endpoint=info,tidepool_codegen::prepared_compile=info,\
             tidepool_codegen::image_registry=debug",
        ))
        .with_writer(log.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect(
        "the isolated timing case owns the process tracing subscriber; run it as an exact \
         single case",
    );
    log
}

/// Correlation alone can repeat. Join each endpoint submission to its precise
/// physical admission and ordinal in this runner's daemon.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Request {
    daemon_epoch: String,
    admission_id: u64,
    request_ordinal: u64,
    compile_request: String,
}

#[derive(Default)]
struct Events {
    requests: BTreeSet<Request>,
    image_decisions: BTreeMap<String, u64>,
    image_group_units: BTreeSet<(String, String)>,
    prepared_compile_totals_ms: Vec<u64>,
    prepared_functions_defined: u64,
    prepared_code_bytes: u64,
}

impl Events {
    fn parse(log: &CapturedLog, start: usize) -> Self {
        assert!(
            !log.truncated(),
            "host events exceeded {MAX_CAPTURE_BYTES} bytes"
        );
        let mut events = Self::default();
        let bytes = log.slice_from(start);
        for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
            let event: Value = serde_json::from_slice(line).expect("complete host event");
            let fields = &event["fields"];
            let message = fields["message"].as_str().unwrap_or_default();
            match (event["target"].as_str(), message) {
                (Some("tidepool_extract_cmd::endpoint"), "compiler request identified")
                    if fields["transport"] == "daemon" =>
                {
                    assert!(events.requests.len() < MAX_REQUESTS_PER_CELL);
                    let request = serde_json::from_value(fields.clone()).unwrap();
                    assert!(events.requests.insert(request), "duplicate submission");
                }
                (Some("tidepool_codegen::prepared_compile"), "prepared compile") => {
                    events
                        .prepared_compile_totals_ms
                        .push(fields["total_ms"].as_u64().unwrap());
                    events.prepared_functions_defined +=
                        fields["functions_defined"].as_u64().unwrap();
                    events.prepared_code_bytes += fields["code_bytes"].as_u64().unwrap();
                }
                (Some("tidepool_codegen::image_registry"), "native image registry decision") => {
                    let decision = fields["disposition"].as_str().unwrap();
                    *events
                        .image_decisions
                        .entry(decision.to_owned())
                        .or_default() += 1;
                }
                // A group association repeats the decision's disposition.
                // Count it once above, retain its owner here.
                (Some("tidepool_codegen::image_registry"), "native group image association") => {
                    events.image_group_units.insert((
                        fields["group_unit"].as_str().unwrap().to_owned(),
                        fields["group_module"].as_str().unwrap().to_owned(),
                    ));
                }
                _ => {}
            }
        }
        assert!(!events.requests.is_empty(), "missing daemon requests");
        events
    }

    fn prepared_compile_ms(&self) -> u64 {
        self.prepared_compile_totals_ms.iter().sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct ReuseIdentity {
    stage: String,
    unit: String,
    module: String,
    version_kind: String,
    version: String,
}

impl ReuseIdentity {
    fn owner(&self) -> (&str, &str, &str, &str) {
        (&self.unit, &self.module, &self.version_kind, &self.version)
    }
}

#[derive(Default)]
struct Reuse {
    work: BTreeSet<ReuseIdentity>,
    misses: BTreeSet<ReuseIdentity>,
    hits: BTreeSet<ReuseIdentity>,
    seen: BTreeSet<ReuseIdentity>,
    decisions: BTreeMap<String, u64>,
    rows: usize,
}

impl Reuse {
    fn observe(&mut self, payload: &str) {
        assert!(self.rows < MAX_REUSE_ROWS, "too many compiler reuse rows");
        self.rows += 1;
        let row: Value = serde_json::from_str(payload).expect("compiler reuse decision");
        let decision = row["decision"].as_str().unwrap();
        *self.decisions.entry(decision.to_owned()).or_default() += 1;
        // Stage totals and image events have no module owner.
        if row["module"].is_null() {
            return;
        }
        let unit: ReuseIdentity = serde_json::from_value(row.clone()).unwrap();
        self.seen.insert(unit.clone());
        match decision {
            "work" => self.work.insert(unit),
            "miss" => self.misses.insert(unit),
            "hit" => self.hits.insert(unit),
            _ => false,
        };
    }

    fn to_json(&self) -> Value {
        json!({
            "units_source": "tidepool-reuse",
            "reuse_rows": self.rows,
            "reuse_decisions": self.decisions,
            "units_compiled": self.work.len(),
            "units_compiled_identities": self.work,
            "units_missed": self.misses.len(),
            "units_missed_identities": self.misses,
            "units_hit": self.hits.len(),
            "units_hit_identities": self.hits,
            "units_seen": self.seen.len(),
            "units_seen_identities": self.seen,
        })
    }

    fn compare(&self, next: &Reuse) -> Value {
        let hits: Vec<_> = next.hits.intersection(&self.work).collect();
        let repeated: Vec<_> = next.work.intersection(&self.work).collect();
        let owners: BTreeSet<_> = self.work.iter().map(ReuseIdentity::owner).collect();
        let owner_hits: Vec<_> = next
            .hits
            .iter()
            .filter(|row| owners.contains(&row.owner()))
            .collect();
        json!({
            "cross_cell_reuse_count": hits.len(),
            "cross_cell_reuse_units": hits,
            "cross_cell_owner_reuse_count": owner_hits.iter().map(|row| row.owner()).collect::<BTreeSet<_>>().len(),
            "cross_cell_owner_reuse_units": owner_hits,
            "cross_cell_recompiled_count": repeated.len(),
            "cross_cell_recompiled_units": repeated,
            "identity": "stage, unit, module, version_kind, version. Owner matches ignore stage.",
        })
    }
}

#[derive(Serialize)]
struct Delivery {
    #[serde(flatten)]
    request: Request,
    mode: CompilerRequestMode,
    service_ns: u64,
}

struct Worker {
    deliveries: Vec<Delivery>,
    summaries: Vec<CompileSummary>,
    reuse: Option<Reuse>,
}

impl Worker {
    fn compile_ms(&self) -> u64 {
        self.summaries.iter().map(|row| row.wall_ms).sum()
    }
}

/// Machine diagnostics are consumed by the daemon before it hands the result
/// back to Rust. Read the declared worker stream once, in physical order.
struct WorkerLog {
    reader: BufReader<std::fs::File>,
    profile: CompilerTraceProfile,
}

fn read_record(reader: &mut BufReader<std::fs::File>, deadline: Instant) -> Value {
    let mut record = String::new();
    loop {
        let left = MAX_DAEMON_LINE_BYTES - record.len() as u64;
        assert!(
            left > 0,
            "daemon event exceeded {MAX_DAEMON_LINE_BYTES} bytes"
        );
        let bytes = (&mut *reader).take(left).read_line(&mut record).unwrap();
        if record.ends_with('\n') {
            return serde_json::from_str(&record).expect("complete daemon event");
        }
        if bytes == 0 {
            assert!(
                Instant::now() < deadline,
                "missing compiler response handoff"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl WorkerLog {
    fn open(root: &Path) -> Self {
        let path = root.join("compiler/compiler.jsonl");
        let mut reader = BufReader::new(std::fs::File::open(path).expect("owned compiler log"));
        let header = read_record(&mut reader, Instant::now() + Duration::from_secs(5));
        assert_eq!(
            header["fields"]["message"],
            "compiler trace profile applied"
        );
        let profile =
            CompilerTraceProfile::select(Some(header["fields"]["profile"].as_str().unwrap()), None)
                .unwrap();
        Self { reader, profile }
    }

    fn cell(&mut self, requests: &BTreeSet<Request>, measured: &MeasuredBind) -> Worker {
        let mut worker = Worker {
            deliveries: Vec::new(),
            summaries: Vec::new(),
            reuse: (self.profile == CompilerTraceProfile::Full).then(Reuse::default),
        };
        let mut pending = requests.clone();
        let mut service_times = BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        for _ in 0..MAX_LOG_LINES {
            let row = read_record(&mut self.reader, deadline);
            let span = &row["span"];
            if span["execution_layer"] != "physical" {
                continue;
            }
            let request: Request = serde_json::from_value(span.clone()).unwrap();
            if !requests.contains(&request) {
                continue;
            }
            let mode: CompilerRequestMode =
                serde_json::from_value(span["request_mode"].clone()).unwrap();
            let fields = &row["fields"];
            if mode == CompilerRequestMode::WorldCellPrepare {
                if let Some(line) = fields["line"].as_str() {
                    if line.starts_with(COMPILE_SUMMARY_PREFIX) {
                        worker
                            .summaries
                            .push(CompileSummary::parse(line).expect("compiler summary"));
                    }
                    if let (Some(reuse), Some(payload)) =
                        (&mut worker.reuse, line.strip_prefix("tidepool-reuse "))
                    {
                        reuse.observe(payload);
                    }
                }
            }
            match fields["phase"].as_str() {
                Some("compiler_service") => {
                    assert_eq!(fields["exit_code"], 0);
                    assert!(service_times
                        .insert(request, fields["elapsed_ns"].as_u64().unwrap())
                        .is_none());
                }
                Some("compiler_response_handoff") => {
                    assert_eq!(fields["delivered"], true);
                    assert!(pending.remove(&request), "duplicate compiler handoff");
                    let service_ns = service_times
                        .remove(&request)
                        .expect("compiler service time");
                    worker.deliveries.push(Delivery {
                        request,
                        mode,
                        service_ns,
                    });
                    if pending.is_empty() {
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(pending.is_empty(), "missing compiler handoffs: {pending:?}");
        assert_eq!(
            worker
                .deliveries
                .iter()
                .filter(|d| d.mode == CompilerRequestMode::WorldCellPrepare)
                .count(),
            1
        );
        assert!(!worker.summaries.is_empty(), "missing World compile timing");
        if let Some(reuse) = &worker.reuse {
            assert!(
                reuse.work.iter().any(|row| {
                    row.unit == measured.entry.unit && row.module == measured.entry.module
                }),
                "no compiler work for checked entry {:?}",
                measured.entry
            );
        }
        worker
    }
}

struct Cell {
    ordinal: u8,
    source: &'static str,
    measured: MeasuredBind,
    events: Events,
    worker: Worker,
}

impl Cell {
    fn run(
        ordinal: u8,
        source: &'static str,
        notebook: &mut BenchmarkNotebook,
        log: &CapturedLog,
        compiler: &mut WorkerLog,
    ) -> Self {
        let start = log.offset();
        let measured = notebook.measure_bind(source, |_| {});
        assert_eq!(
            measured.result,
            json!(ordinal),
            "checked result of {source}"
        );
        let events = Events::parse(log, start);
        let worker = compiler.cell(&events.requests, &measured);
        Self {
            ordinal,
            source,
            measured,
            events,
            worker,
        }
    }

    fn report(&self, revision: Option<&str>) -> Value {
        let checked = &self.measured;
        let worker = &self.worker;
        let events = &self.events;
        let modules: Vec<_> = worker.summaries.iter().map(|row| row.modules).collect();
        let summaries: Vec<_> = worker
            .summaries
            .iter()
            .map(|row| {
                json!({
                    "modules": row.modules,
                    "wall_ms": row.wall_ms,
                    "typecheck_ms": row.typecheck_ms,
                    "lowering_ms": row.lowering_ms,
                    "interface_ms": row.interface_ms,
                    "typecheck_modules": row.typecheck_modules,
                    "lowering_modules": row.lowering_modules,
                    "interface_modules": row.interface_modules,
                })
            })
            .collect();
        json!({
            "kind": "cell", "schema": SCHEMA, "route": ROUTE,
            "source_revision": revision,
            "cell": self.ordinal, "source": self.source, "result": checked.result,
            "entry": {"unit": checked.entry.unit, "module": checked.entry.module, "name": checked.entry.occurrence},
            "harness_wall_ms": {
                "world_plan_prepare_reserve": checked.compile.as_millis(),
                "native_images": checked.images.as_millis(),
                "install_run": checked.install_run.as_millis(),
            },
            "compile_ms": worker.compile_ms(),
            "compile_ms_source": "tidepool-compile-summary.wall_ms",
            "compile_count": summaries.len(),
            "compile_summary_modules": modules,
            "compiler_summaries": summaries,
            "physical_requests": worker.deliveries,
            "prepared_compile_ms": events.prepared_compile_ms(),
            "prepared_compile_count": events.prepared_compile_totals_ms.len(),
            "prepared_compile_totals_ms": events.prepared_compile_totals_ms,
            "prepared_functions_defined": events.prepared_functions_defined,
            "prepared_code_bytes": events.prepared_code_bytes,
            "codegen": {
                "functions": checked.functions,
                "code_bytes": checked.code_bytes,
                "imports": checked.imports,
            },
            "image_decisions": events.image_decisions,
            "image_live_hits": events.image_decisions.get("live_hit").copied().unwrap_or_default(),
            "image_group_units": events.image_group_units,
            "reuse": worker.reuse.as_ref().map(Reuse::to_json),
        })
    }
}

fn delta(first: u64, second: u64) -> Value {
    json!({
        "cell1": first,
        "cell2": second,
        "delta": i128::from(second) - i128::from(first),
    })
}

#[test]
#[serial_test::serial]
fn two_ordinary_cells_report_checked_world_reuse() {
    let root = PathBuf::from(
        std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT").expect("owned test artifacts"),
    );
    let output = std::env::var_os("TIDEPOOL_WARM_TIMING_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("warm-timing.jsonl"));
    let log = install_event_capture();
    let mut notebook = BenchmarkNotebook::new();
    let mut compiler = WorkerLog::open(&root);
    let first = Cell::run(
        1,
        "warmCellOne <- pure (1 :: Int)",
        &mut notebook,
        &log,
        &mut compiler,
    );
    let second = Cell::run(
        2,
        "warmCellTwo <- pure (2 :: Int)",
        &mut notebook,
        &log,
        &mut compiler,
    );
    let revision = std::env::var("TIDEPOOL_SOURCE_REVISION").ok();
    let summary = json!({
        "kind": "summary", "schema": SCHEMA, "route": ROUTE,
        "source_revision": revision,
        "trace_profile": compiler.profile.name(),
        "compile_ms_delta": delta(first.worker.compile_ms(), second.worker.compile_ms()),
        "compile_count_delta": delta(first.worker.summaries.len() as u64, second.worker.summaries.len() as u64),
        "prepared_compile_ms_delta": delta(first.events.prepared_compile_ms(), second.events.prepared_compile_ms()),
        "reuse": first.worker.reuse.as_ref().zip(second.worker.reuse.as_ref())
            .map(|(one, two)| one.compare(two)),
        "measurement_scope": "one private World, bootstrap excluded. Worker summaries and prepared compilation events overlap the harness phases.",
    });
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut file = std::fs::File::create(&output).expect("warm timing JSONL");
    for row in [
        first.report(revision.as_deref()),
        second.report(revision.as_deref()),
        summary,
    ] {
        writeln!(file, "{row}").unwrap();
        println!("[warm-timing] {row}");
    }
    println!("[warm-timing] jsonl {}", output.display());
}
