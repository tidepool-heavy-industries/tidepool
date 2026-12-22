//! Versioned transport for bound resident compiler endpoints.
//!
//! External wire: little-endian, length-prefixed frames over a Unix domain
//! socket. An ordinary connection carries one request; a transaction
//! connection carries ordered requests while retaining one worker. This
//! module owns both ends; the Haskell worker receives a private ordered stream per lane.
//!
//! ```text
//! frame     ::= u32-LE length, then that many raw bytes
//! preflight ::= "TPDPF001"
//! identity  ::= "TPDPI006" producer[32] consumed_worker[32] boot_epoch[32] source-association
//! body      ::= frame(cwd) frame(typed-request)
//! request   ::= "TPDRQ003" expected_epoch[32] body
//! transaction ::= "TPDTR009" expected_epoch[32] workload:u8 affinity
//!                 (request-tag body | native-tag exchange body)* end-tag
//! affinity ::= 0u8 | 1u8 slot:u32-LE worker_instance[32]
//! started ::= 3u8 epoch[32] slot:u32-LE worker_instance[32]
//! stop      ::= "TPDST001"
//! stop_ack  ::= 1u8
//! decision  ::= accepted:u8 admission_id:u64-LE | rejected:u8 frame(reason) | busy:u8
//! transaction_event ::= output:0u8 response | end_ack:2u8
//!                     | retired:1u8 epoch[32] admission_id:u64-LE slot:u32-LE
//!                       parsed_requests:u64-LE emitted_outputs:u64-LE
//!                       termination worker_retirement failure_cause
//! retirement causes use the bounded typed failure-END cause codec.
//! before_begin_failure ::= 7u8 epoch[32] admission_id:u64-LE
//! response  ::= i32-LE(exit_code) frame(stdout) frame(stderr)
//! A before_begin_failure can replace the first transaction event.
//! A one-shot failure with no report is "TPDF0001" followed by
//! before_begin_failure or a retired transaction event.
//! ```
//!
//! `stop` is unauthenticated and carries no epoch: any local caller with
//! socket access may ask the daemon to retire. It acks once, then retires
//! its socket and exits its accept loop exactly as it does on a watched-stamp
//! change. The control ack is sent while accepted worker requests are still
//! running; those requests finish before the endpoint drains its backlog.
//!
//! Connect failure or an explicit rejection proves the request was not
//! accepted and permits rebinding. Once the accepted marker is observed, EOF
//! or any other response failure is indeterminate and must never be replayed.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::num::NonZeroU64;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::de::{self, MapAccess, Visitor};
use serde::Deserialize;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

use crate::endpoint::DaemonUnstartedAdmission;
use crate::frontend::{DaemonConfig, FrontendError, PreparedWorker};
use crate::native_demand::{self, Exchange};
use crate::request::ExecutionGrant;
use crate::{CompileWorkload, ExtractRequest, ReceivedCompilerDiagnostic};

/// Bound on the daemon round-trip's I/O (connect itself is local and
/// near-instant over a UNIX domain socket, so this bounds the READ side — a
/// wedged or overloaded daemon must not hang the caller forever). Generous:
/// a COLD resident-session compile can legitimately take several seconds
/// so this is sized well above a cold compile, not
/// tuned to the warm case.
// Accepted requests may wait for a free worker slot. This bounds a genuinely
// wedged daemon without mistaking ordinary queueing for failure.
const IO_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub(crate) const MAX_REQUEST_FRAME_BYTES: u32 = 16 * 1024 * 1024;
// Compiler artifacts are file-backed; only complete diagnostics cross this boundary.
pub(crate) const MAX_RESPONSE_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024;
const UNCONFIRMED_RESPONSE: &[u8; 8] = b"TPCU0001";
const DAEMON_FAILURE: &[u8; 8] = b"TPDF0001";
const TRANSACTION_UNSTARTED: u8 = 7;
const MAX_END_CAUSE_BYTES: u32 = 64 * 1024;
const PREFLIGHT: &[u8; 8] = b"TPDPF001";
const PREFLIGHT_RESPONSE: &[u8; 8] = b"TPDPI006";
const REQUEST: &[u8; 8] = b"TPDRQ003";
/// A graceful-stop request: no epoch, no body. The daemon acks with a single
/// byte while accepted requests continue, then retires its socket exactly as
/// it does on a watched-stamp change. Unaccepted backlog clients receive an
/// explicit `REJECTED` and may safely rebind.
const STOP: &[u8; 8] = b"TPDST001";
const STOP_EPOCH: &[u8; 8] = b"TPDST002";
const STOP_ACK: u8 = 1;
pub(crate) const TRANSACTION: &[u8; 8] = b"TPDTR009";
// Direct exit0 confirms checked worker/scratch close, independently of
// the daemon's admission/BEGIN version and cleanup acknowledgement protocol.
pub(crate) const DIRECT_TRANSACTION: &[u8; 8] = b"TPDTR008";
pub(crate) const TRANSACTION_END: u8 = 0;
pub(crate) const TRANSACTION_REQUEST: u8 = 1;
pub(crate) const TRANSACTION_OUTPUT: u8 = 0;
pub(crate) const TRANSACTION_RETIRED: u8 = 1;
pub(crate) const TRANSACTION_END_ACK: u8 = 2;
pub(crate) const TRANSACTION_STARTED: u8 = 3;
/// Requests one worker serves before the daemon replaces it. Keep ordinary
/// request-count rotation out of the common session length; the RSS ceiling
/// remains the tighter bound when a worker grows quickly.
const DEFAULT_ROTATE_AFTER: u64 = 1024;
/// A worker replaced by RSS rotation after serving fewer than this many
/// requests never got the chance to pay off its cold-start cost: it logs as
/// memo loss, not ordinary rotation. Deliberately small — a worker that
/// serves a handful of requests before growing past the ceiling is the
/// three-3.2-GiB-slot failure this module's sizing exists to prevent, not
/// routine turnover.
const EARLY_REPLACEMENT_SERVED_THRESHOLD: u64 = 8;
/// A persistent raw daemon can host three independent warm workers within
/// the 21 GiB pool budget. The resident service selects one shared process.
const DEFAULT_WORKER_COUNT: usize = 3;
/// Maximum admitted foreground jobs per compiler request unless overridden.
pub(super) const DEFAULT_FOREGROUND_JOBS: usize = 2;
/// A warm compiler has reached 6.1–6.5 GiB RSS. Each full process needs
/// this much headroom regardless of how many lanes share it.
const WARM_WORKER_MB: u64 = crate::SESSION_WORKER_RSS_CEILING_MB;
const DEFAULT_MEMORY_BUDGET_MB: u64 = DEFAULT_WORKER_COUNT as u64 * WARM_WORKER_MB;

struct AdmittedPool {
    workers: usize,
    rss_ceiling_mb: u64,
    capacity: crate::resources::ResourceCapacity,
    resources: std::sync::Arc<ResourceAdmission>,
}

impl AdmittedPool {
    fn admit(
        config: &DaemonConfig,
        capacity: crate::resources::ResourceCapacity,
    ) -> Result<Self, FrontendError> {
        let lanes = config.allowances.lane_count();
        if lanes > 1 {
            if !config.persistent || lanes > capacity.cpus {
                return Err(FrontendError::Usage(format!(
                    "compiler lanes {lanes} require persistent mode and one available CPU per lane (available {})", capacity.cpus
                )));
            }
            if TransactionGc::configured() == TransactionGc::ForceMajor {
                return Err(FrontendError::Usage(
                    "transaction GC diagnostics require one lane per process".into(),
                ));
            }
        }
        let budget_mb = capacity.memory_mb.min(DEFAULT_MEMORY_BUDGET_MB);
        let workers = if config.persistent {
            config
                .workers
                .unwrap_or((budget_mb / WARM_WORKER_MB) as usize)
                .max(1)
        } else {
            // Rotation retires the entire short-lived endpoint.
            1
        };
        validate_worker_footprint(workers, budget_mb)?;
        Ok(Self {
            workers,
            rss_ceiling_mb: config.rss_ceiling_mb.unwrap_or(budget_mb / workers as u64),
            capacity,
            resources: ResourceAdmission::with_lanes(
                workers,
                lanes,
                capacity.cpus,
                budget_mb,
                config.allowances.foreground_limit(),
                config.allowances.preparation_limit(),
            ),
        })
    }
}

/// Absolute wall-clock bound on a single compiler request served by the
/// pinned GHC worker (begin_transaction/request/end_transaction are cheap;
/// this bounds the request itself). The daemon's accept loop is
/// single-threaded: a worker that stops replying — wedged GHC, an infinite
/// loop in the compiled program's desugaring, a stuck external tool — would
/// otherwise block every other client forever. `kill_process` reclaims the
/// worker at expiry and the request fails with a named deadline error; the
/// existing crash-recovery path (`persistent` mode) replaces the worker for
/// the next request the same way it recovers from any other worker failure.
/// Generous: a cold compile of the full stdlib can legitimately take
/// minutes, so this is sized well above any ordinary compile, not tuned to
/// the warm case.
pub(crate) const DEFAULT_REQUEST_DEADLINE: Duration = Duration::from_secs(15 * 60);
const ACCEPTED: u8 = 1;
const REJECTED: u8 = 0;
/// Capacity is transient and never permits rebinding to a direct worker.
const BUSY: u8 = 2;
const CAPACITY_REFUSAL: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CapacityRefusal {
    PreparationUnsupported,
    MemoryUnavailable,
}

impl CapacityRefusal {
    fn wire_tag(self) -> u8 {
        match self {
            Self::PreparationUnsupported => 0,
            Self::MemoryUnavailable => 1,
        }
    }
    fn read(reader: &mut impl Read) -> Result<Self, DaemonError> {
        match read_exact_or_crash(reader, 1)?[0] {
            0 => Ok(Self::PreparationUnsupported),
            1 => Ok(Self::MemoryUnavailable),
            other => Err(DaemonError::Protocol(format!(
                "unknown resource refusal {other}"
            ))),
        }
    }
}
const BUSY_RETRY_DELAY: Duration = Duration::from_millis(25);
const RAW_COMPILER_DETAIL_TARGET: &str = "tidepool_extract_cmd::daemon::compiler_detail";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Compiler-owned diagnostic detail selection shared by process launchers.
pub enum CompilerTraceProfile {
    Minimal,
    Full,
}

impl CompilerTraceProfile {
    fn parse(value: Option<&str>) -> Result<Option<Self>, FrontendError> {
        match value {
            None => Ok(None),
            Some("minimal") => Ok(Some(Self::Minimal)),
            Some("full") => Ok(Some(Self::Full)),
            Some(other) => Err(FrontendError::Daemon(format!(
                "unsupported TIDEPOOL_TEST_TRACE_PROFILE {other:?}"
            ))),
        }
    }

    /// Stable spelling retained in applied writer receipts.
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Full => "full",
        }
    }

    /// Resolve capture before launching either the compiler or its consumer.
    /// Explicit profiles own detail policy; low-level timing remains an opt-in.
    pub fn select(profile: Option<&str>, timing: Option<&str>) -> Result<Self, FrontendError> {
        Ok(Self::parse(profile)?.unwrap_or(if timing == Some("1") {
            Self::Full
        } else {
            Self::Minimal
        }))
    }

    /// Complete generation policy for a worker and its consumer.
    pub fn environment(self) -> [(&'static str, &'static str); 3] {
        [
            ("TIDEPOOL_TEST_TRACE_PROFILE", self.name()),
            (
                "TIDEPOOL_TIMING",
                if self == Self::Full { "1" } else { "0" },
            ),
            ("TIDEPOOL_TIMING_SUMMARY", "1"),
        ]
    }

    /// Explicit diagnostic profiles enable structured worker logging. An
    /// inherited `TIDEPOOL_LOG` remains authoritative so callers can request a
    /// quieter or more specific level without another switch.
    pub fn apply_logging_environment(self, command: &mut std::process::Command) {
        command.envs(self.environment());
        if std::env::var_os("TIDEPOOL_LOG").is_none()
            && !command.get_envs().any(|(name, _)| name == "TIDEPOOL_LOG")
        {
            command.env("TIDEPOOL_LOG", self.default_log_level());
        }
    }

    pub fn default_log_level(self) -> &'static str {
        match self {
            Self::Minimal => "off",
            Self::Full => "debug",
        }
    }

    fn raw_detail(self) -> &'static str {
        match self {
            Self::Minimal => "off",
            Self::Full => "debug",
        }
    }
}

fn emit_compiler_trace_profile(profile: Option<CompilerTraceProfile>, writer: Option<&Path>) {
    tracing::info!(target: "tidepool_extract_cmd::daemon", profile = profile.map(CompilerTraceProfile::name),
        raw_detail = profile.map(CompilerTraceProfile::raw_detail), span_events = "close",
        filter_contract = 1u64, writer = writer.map(|path| path.to_string_lossy().into_owned()),
        process_id = std::process::id(), "compiler trace profile applied");
}

fn pane_filter() -> tracing_subscriber::EnvFilter {
    tracing_subscriber::EnvFilter::new("warn,tidepool_extract_cmd::daemon=info")
}

fn tracing_subscriber<D, P, J>(
    detailed_writer: D,
    pane_writer: P,
    trace_writer: J,
    detailed_filter: tracing_subscriber::EnvFilter,
) -> impl tracing::Subscriber + Send + Sync
where
    D: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    P: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    J: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
{
    tracing_subscriber_with_trace_filter(
        detailed_writer,
        pane_writer,
        trace_writer,
        detailed_filter,
        compiler_trace_filter(
            std::env::var("RUST_LOG").ok().as_deref(),
            std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").ok().as_deref(),
        ),
    )
}

fn compiler_trace_filter(
    raw_filter: Option<&str>,
    trace_profile: Option<&str>,
) -> tracing_subscriber::EnvFilter {
    // The structured trace intentionally has its own stable defaults. The
    // compiler_log target is enabled at trace so every declared Haskell
    // severity stays in the retained trace by default, while the other
    // extract_cmd targets remain at debug. This filter is not RUST_LOG: the
    // directives below honor RUST_LOG only for the single raw-detail target.
    let mut filter = tracing_subscriber::EnvFilter::new(
        "info,tidepool_extract_cmd=debug,tidepool_extract_cmd::compiler_log=trace",
    );
    // The structured trace intentionally has its own stable defaults. Honor
    // only the standard RUST_LOG directive for this one high-volume target so
    // a matched A/B can disable raw compiler detail without losing request,
    // error, summary, or reuse events.
    for directive in raw_filter
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|directive| {
            directive
                .split_once('=')
                .is_some_and(|(target, _)| target.trim() == RAW_COMPILER_DETAIL_TARGET)
        })
    {
        if let Ok(directive) = directive.parse() {
            filter = filter.add_directive(directive);
        }
    }
    // An explicit measurement profile owns its detail policy. Ambient
    // RUST_LOG overrides remain available for ordinary daemon diagnostics.
    if let Some(profile) =
        CompilerTraceProfile::parse(trace_profile).expect("validated compiler trace profile")
    {
        filter = filter.add_directive(
            format!("{RAW_COMPILER_DETAIL_TARGET}={}", profile.raw_detail())
                .parse()
                .expect("static compiler detail target directive"),
        );
    }
    filter
}

fn tracing_subscriber_with_trace_filter<D, P, J>(
    detailed_writer: D,
    pane_writer: P,
    trace_writer: J,
    detailed_filter: tracing_subscriber::EnvFilter,
    trace_filter: tracing_subscriber::EnvFilter,
) -> impl tracing::Subscriber + Send + Sync
where
    D: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    P: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
    J: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
{
    let detailed = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(detailed_writer)
        .with_filter(detailed_filter);
    let pane = tracing_subscriber::fmt::layer()
        .compact()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_writer(pane_writer)
        .with_filter(pane_filter());
    // The structured sibling of the daemon's text log. Exact request joins
    // use daemon_epoch, admission_id and request_ordinal; compile_request
    // retains the content digest for comparing equivalent inputs.
    let trace = tracing_subscriber::fmt::layer()
        .json()
        .with_current_span(true)
        .with_span_list(true)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .with_ansi(false)
        .with_writer(trace_writer)
        .with_filter(trace_filter);
    tracing_subscriber::registry()
        .with(detailed)
        .with(pane)
        .with(trace)
}

/// The structured trace lands beside the daemon's text log, sharing its stem:
/// `<run_id>-compiler.log` gets `<run_id>-compiler.jsonl`.
pub(crate) fn trace_path(log_path: &Path) -> std::path::PathBuf {
    log_path.with_extension("jsonl")
}

/// The appender retries after backend IO failures. Retained evidence must be a
/// prefix: a failed work row must never be followed by a successful completion.
struct RetainedTraceWriter<W> {
    writer: W,
    failure: Option<io::ErrorKind>,
}

impl<W: Write> RetainedTraceWriter<W> {
    fn attempt<T>(&mut self, mut operation: impl FnMut(&mut W) -> io::Result<T>) -> io::Result<T> {
        if let Some(kind) = self.failure {
            return Err(io::Error::new(
                kind,
                "compiler trace writer previously failed",
            ));
        }
        loop {
            match operation(&mut self.writer) {
                Ok(result) => return Ok(result),
                // EINTR made no progress. Latching it would make write_all
                // retry a cached failure forever without reaching the file.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.failure = Some(error.kind());
                    return Err(error);
                }
            }
        }
    }
}

impl<W: Write> Write for RetainedTraceWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.attempt(|writer| match writer.write(bytes) {
            Ok(0) if !bytes.is_empty() => Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "compiler trace writer made no progress",
            )),
            result => result,
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.attempt(Write::flush)
    }
}

fn retained_trace_appender<W: Write + Send + 'static>(
    writer: W,
    buffered_lines_limit: usize,
) -> (
    tracing_appender::non_blocking::NonBlocking,
    tracing_appender::non_blocking::WorkerGuard,
) {
    // The writer thread owns only its file, without application locks or tracing
    // calls. Queue backpressure therefore has no application lock dependency.
    tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(buffered_lines_limit)
        .lossy(false)
        .finish(RetainedTraceWriter {
            writer,
            failure: None,
        })
}

/// The returned guard owns the trace appender's flush thread; the daemon's
/// entry point retains it through final logging. Its bounded shutdown wait is
/// not a durability guarantee: interrupted shutdown leaves incomplete evidence.
pub(crate) fn init_tracing(
    config: &DaemonConfig,
) -> Result<Option<tracing_appender::non_blocking::WorkerGuard>, FrontendError> {
    let selected = std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").ok();
    let profile = Some(CompilerTraceProfile::select(
        selected.as_deref(),
        std::env::var("TIDEPOOL_TIMING").ok().as_deref(),
    )?);
    let detailed: Box<dyn Write + Send> = match &config.log_path {
        Some(path) => {
            let parent = path.parent().ok_or_else(|| {
                FrontendError::Daemon("compiler log path has no parent directory".to_owned())
            })?;
            fs::create_dir_all(parent).map_err(FrontendError::Io)?;
            Box::new(
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(FrontendError::Io)?,
            )
        }
        None => Box::new(io::sink()),
    };
    let (trace, guard): (Box<dyn Write + Send>, _) = match &config.log_path {
        Some(path) => {
            let file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(trace_path(path))
                .map_err(FrontendError::Io)?;
            let (writer, guard) = retained_trace_appender(
                file,
                tracing_appender::non_blocking::DEFAULT_BUFFERED_LINES_LIMIT,
            );
            (Box::new(writer), Some(guard))
        }
        None => (Box::new(io::sink()), None),
    };
    let detailed_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("debug"));
    tracing_subscriber_with_trace_filter(
        Mutex::new(detailed),
        io::stderr,
        Mutex::new(trace),
        detailed_filter,
        compiler_trace_filter(
            std::env::var("RUST_LOG").ok().as_deref(),
            profile.map(CompilerTraceProfile::name),
        ),
    )
    .try_init()
    .map_err(|error| {
        FrontendError::Daemon(format!("could not initialize compiler tracing: {error}"))
    })?;
    let writer = config.log_path.as_deref().map(trace_path);
    emit_compiler_trace_profile(profile, writer.as_deref());
    Ok(guard)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DaemonEpoch([u8; 32]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmissionId(NonZeroU64);

impl AdmissionId {
    const FIRST: Self = Self(NonZeroU64::MIN);

    fn read(reader: &mut impl Read) -> Result<Self, DaemonError> {
        let mut bytes = [0; 8];
        reader.read_exact(&mut bytes).map_err(daemon_read_error)?;
        NonZeroU64::new(u64::from_le_bytes(bytes))
            .map(Self)
            .ok_or_else(|| DaemonError::Protocol("zero compiler admission identity".into()))
    }

    fn get(self) -> u64 {
        self.0.get()
    }
    fn successor(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RequestOrdinal(u64);

/// One accepted daemon admission. Ordered requests retain this identity even
/// when another slot rotates its worker. The daemon owns admission issuance.
#[derive(Debug)]
pub(crate) struct DaemonTransaction {
    pub(crate) stream: UnixStream,
    epoch: DaemonEpoch,
    admission_id: AdmissionId,
    next_request: RequestOrdinal,
    received_outputs: u64,
    worker_location: Option<crate::CompilerWorkerLocation>,
    terminal: Option<DaemonFailure>,
    framing_known: bool,
    end_sent: bool,
    request_abandoned: bool,
    cancellation: Option<crate::CompilerTransactionCancellation>,
}

#[derive(Clone, Debug)]
pub(crate) struct DaemonTerminal {
    epoch: [u8; 32],
    admission_id: AdmissionId,
    worker_slot: u32,
    parsed_requests: u64,
    emitted_outputs: u64,
    retirement: WorkerAbortRetirement,
    failure: crate::endpoint::CompilerIoCause,
}

enum TransactionEvent {
    Started(crate::CompilerWorkerLocation),
    Output(Output),
    NativeDemand(Exchange, u64, u64),
    Failed(DaemonFailure),
    EndAcknowledged,
}

#[derive(Debug)]
pub(crate) enum DaemonFailure {
    NotStarted(DaemonUnstartedAdmission),
    Retired(DaemonTerminal),
}

#[derive(Debug)]
pub(crate) enum DaemonClose {
    Clean(crate::endpoint::DaemonEndAcknowledgement),
    Retired(crate::endpoint::DaemonCompilerRetirement),
    NotStarted(DaemonUnstartedAdmission),
}

impl From<DaemonFailure> for DaemonClose {
    fn from(failure: DaemonFailure) -> Self {
        match failure {
            DaemonFailure::NotStarted(proof) => Self::NotStarted(proof),
            DaemonFailure::Retired(terminal) => {
                Self::Retired(crate::endpoint::DaemonCompilerRetirement {
                    epoch: terminal.epoch,
                    admission_id: terminal.admission_id.get(),
                    worker_slot: terminal.worker_slot,
                    worker: terminal.retirement.worker,
                    termination: terminal.retirement.termination,
                    failure: terminal.failure,
                })
            }
        }
    }
}

enum FailureBoundary<'a> {
    Single(&'a [u8; 32], AdmissionId),
    Ordered(&'a DaemonTransaction),
}

impl DaemonFailure {
    fn matches(&self, boundary: FailureBoundary<'_>) -> bool {
        // Only ordered transactions send START. A client can submit before
        // reading it, but the server cannot parse those requests before START.
        let (epoch, admission_id, location, parse_limit, received) = match boundary {
            FailureBoundary::Single(epoch, id) => (epoch, id, None, 1, 0),
            FailureBoundary::Ordered(tx) => {
                let location = tx.worker_location();
                let limit = location.map_or(0, |_| tx.next_request.0 - 1);
                (
                    &tx.epoch.0,
                    tx.admission_id,
                    location,
                    limit,
                    tx.received_outputs,
                )
            }
        };
        match self {
            Self::NotStarted(proof) => {
                location.is_none()
                    && received == 0
                    && &proof.epoch == epoch
                    && proof.admission_id == admission_id.0
            }
            Self::Retired(terminal) => {
                &terminal.epoch == epoch
                    && terminal.admission_id == admission_id
                    && location.is_none_or(|location| location.slot() == terminal.worker_slot)
                    && terminal.emitted_outputs == received
                    && (received..=parse_limit).contains(&terminal.parsed_requests)
                    && terminal.parsed_requests - received <= 1
            }
        }
    }

    fn error(&self) -> DaemonError {
        match self {
            Self::NotStarted(proof) => DaemonError::NotStarted(*proof),
            Self::Retired(terminal) => DaemonError::WorkerFailed(Box::new(terminal.clone())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransactionGc {
    Normal,
    ForceMajor,
}

impl TransactionGc {
    fn configured() -> Self {
        if std::env::var("TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC").as_deref() == Ok("1") {
            Self::ForceMajor
        } else {
            Self::Normal
        }
    }

    fn end_window(self, end_sent: bool) -> Duration {
        match (self, end_sent) {
            // A forced collection can exceed five seconds on the eight-actor
            // heap. It's a requested worker operation before the END receipt.
            // TransactionReader still enforces the cancellation deadline.
            (Self::ForceMajor, true) => IO_TIMEOUT,
            _ => crate::endpoint::DIRECT_CLOSE_TIMEOUT,
        }
    }
}

struct TransactionReader<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
    cancellation: Option<crate::CompilerTransactionCancellation>,
}

/// A local frame crosses the socket in either direction under the same
/// budget. A peer cannot hold the accept owner or a lane beyond the close
/// window by sending a byte just before each individual read times out.
fn client_frame_window(request_deadline: Duration) -> Duration {
    request_deadline.min(crate::endpoint::DIRECT_CLOSE_TIMEOUT)
}

impl<'a> TransactionReader<'a> {
    fn ingress(stream: &'a mut UnixStream, request_deadline: Duration) -> Self {
        Self {
            stream,
            deadline: Instant::now() + client_frame_window(request_deadline),
            cancellation: None,
        }
    }

    fn read_field<'b>(
        &mut self,
        bytes: &'b mut [u8],
    ) -> Result<(), crate::process::IncompleteRead<'b>> {
        let expired = || {
            self.cancellation
                .as_ref()
                .and_then(|cancel| cancel.retirement_deadline())
                .is_some_and(|deadline| Instant::now() >= deadline)
        };
        crate::process::read_field_until(self.stream, bytes, self.deadline, expired).map_err(
            |mut failure| {
                // Read::read_exact retries Interrupted. Here cancellation means the
                // absolute retirement deadline expired, so retry must not restart it.
                if failure.error.kind() == io::ErrorKind::Interrupted && expired() {
                    failure.error = io::Error::new(
                        io::ErrorKind::TimedOut,
                        "compiler cancellation retirement deadline exceeded",
                    );
                }
                failure
            },
        )
    }
}

impl Read for TransactionReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.read_field(bytes).map_err(|failure| failure.error)?;
        Ok(bytes.len())
    }
}

fn read_transaction_event(reader: &mut impl Read) -> Result<TransactionEvent, DaemonError> {
    let mut remaining = MAX_RESPONSE_PAYLOAD_BYTES;
    read_transaction_event_with_budget(reader, &mut remaining)
}

fn read_transaction_event_with_budget(
    reader: &mut impl Read,
    remaining: &mut u32,
) -> Result<TransactionEvent, DaemonError> {
    match read_exact_or_crash(reader, 1)?[0] {
        TRANSACTION_STARTED => {
            let epoch = read_exact_or_crash(reader, 32)?
                .try_into()
                .expect("fixed epoch width");
            let slot = read_u32(reader)?;
            let instance = read_exact_or_crash(reader, 32)?
                .try_into()
                .expect("fixed instance width");
            Ok(TransactionEvent::Started(
                crate::CompilerWorkerLocation::started(epoch, slot, instance),
            ))
        }
        TRANSACTION_OUTPUT => {
            decode_output_with_budget(reader, remaining).map(TransactionEvent::Output)
        }
        native_demand::DEMAND => {
            let exchange = Exchange::read(reader).map_err(DaemonError::Io)?;
            let (stage, sequence) =
                native_demand::read_coordinates(reader).map_err(DaemonError::Io)?;
            Ok(TransactionEvent::NativeDemand(exchange, stage, sequence))
        }
        TRANSACTION_END_ACK => Ok(TransactionEvent::EndAcknowledged),
        tag => read_daemon_failure(reader, tag).map(TransactionEvent::Failed),
    }
}

fn read_daemon_failure(reader: &mut impl Read, tag: u8) -> Result<DaemonFailure, DaemonError> {
    use crate::endpoint::{read_retirement_cause, CompilerWorkerRetirement};
    match tag {
        TRANSACTION_UNSTARTED => {
            let mut epoch = [0; 32];
            reader.read_exact(&mut epoch).map_err(daemon_read_error)?;
            Ok(DaemonFailure::NotStarted(DaemonUnstartedAdmission {
                epoch,
                admission_id: AdmissionId::read(reader)?.0,
            }))
        }
        TRANSACTION_RETIRED => {
            let epoch = read_exact_or_crash(reader, 32)?
                .try_into()
                .expect("exact epoch size");
            let admission_id = AdmissionId::read(reader)?;
            let worker_slot = read_u32(reader)?;
            let parsed_requests =
                u64::from_le_bytes(read_exact_or_crash(reader, 8)?.try_into().unwrap());
            let emitted_outputs =
                u64::from_le_bytes(read_exact_or_crash(reader, 8)?.try_into().unwrap());
            let termination = match read_exact_or_crash(reader, 1)?[0] {
                0 => Ok(()),
                1 => Err(read_retirement_cause(reader).map_err(DaemonError::Io)?),
                _ => {
                    return Err(DaemonError::Protocol(
                        "invalid retirement termination tag".into(),
                    ));
                }
            };
            let worker = match read_exact_or_crash(reader, 1)?[0] {
                1 => CompilerWorkerRetirement::Reaped(
                    crate::CompilerProcessExit::decode(read_u32(reader)? as i32)
                        .map_err(|error| DaemonError::Protocol(error.to_string()))?,
                ),
                3 => CompilerWorkerRetirement::LaneRetired(read_u32(reader)?),
                2 => CompilerWorkerRetirement::WaitUnconfirmed(
                    read_retirement_cause(reader).map_err(DaemonError::Io)?,
                ),
                _ => {
                    return Err(DaemonError::Protocol(
                        "invalid worker retirement tag".into(),
                    ));
                }
            };
            let failure = read_retirement_cause(reader).map_err(DaemonError::Io)?;
            Ok(DaemonFailure::Retired(DaemonTerminal {
                epoch,
                admission_id,
                worker_slot,
                parsed_requests,
                emitted_outputs,
                retirement: WorkerAbortRetirement {
                    termination,
                    worker,
                },
                failure,
            }))
        }
        _ => Err(DaemonError::Protocol("unknown daemon failure event".into())),
    }
}

pub(crate) fn write_worker_started(
    writer: &mut impl Write,
    epoch: &[u8; 32],
    slot: usize,
    instance: &[u8; 32],
) -> Result<(), FrontendError> {
    let slot = u32::try_from(slot)
        .map_err(|_| FrontendError::Daemon("worker slot exceeds transport coordinate".into()))?;
    writer
        .write_all(&[TRANSACTION_STARTED])
        .and_then(|()| writer.write_all(epoch))
        .and_then(|()| writer.write_all(&slot.to_le_bytes()))
        .and_then(|()| writer.write_all(instance))
        .and_then(|()| writer.flush())
        .map_err(FrontendError::Io)
}

fn write_retirement(
    writer: &mut impl Write,
    terminal: &DaemonTerminal,
) -> Result<(), FrontendError> {
    use crate::endpoint::{write_retirement_cause, CompilerWorkerRetirement};
    writer
        .write_all(&[TRANSACTION_RETIRED])
        .map_err(FrontendError::Io)?;
    writer
        .write_all(&terminal.epoch)
        .map_err(FrontendError::Io)?;
    writer
        .write_all(&terminal.admission_id.get().to_le_bytes())
        .map_err(FrontendError::Io)?;
    writer
        .write_all(&terminal.worker_slot.to_le_bytes())
        .map_err(FrontendError::Io)?;
    writer
        .write_all(&terminal.parsed_requests.to_le_bytes())
        .map_err(FrontendError::Io)?;
    writer
        .write_all(&terminal.emitted_outputs.to_le_bytes())
        .map_err(FrontendError::Io)?;
    match &terminal.retirement.termination {
        Ok(()) => writer.write_all(&[0]).map_err(FrontendError::Io)?,
        Err(cause) => {
            writer.write_all(&[1]).map_err(FrontendError::Io)?;
            write_retirement_cause(writer, cause).map_err(FrontendError::Io)?;
        }
    }
    match &terminal.retirement.worker {
        CompilerWorkerRetirement::Reaped(status) => {
            writer.write_all(&[1]).map_err(FrontendError::Io)?;
            writer
                .write_all(&status.exit_status().into_raw().to_le_bytes())
                .map_err(FrontendError::Io)?;
        }
        CompilerWorkerRetirement::LaneRetired(lane) => {
            writer
                .write_all(&[3])
                .and_then(|_| writer.write_all(&lane.to_le_bytes()))
                .map_err(FrontendError::Io)?;
        }
        CompilerWorkerRetirement::WaitUnconfirmed(cause) => {
            writer.write_all(&[2]).map_err(FrontendError::Io)?;
            write_retirement_cause(writer, cause).map_err(FrontendError::Io)?;
        }
    }
    write_retirement_cause(writer, &terminal.failure).map_err(FrontendError::Io)?;
    writer.flush().map_err(FrontendError::Io)
}

impl DaemonTransaction {
    pub(crate) fn worker_location(&self) -> Option<&crate::CompilerWorkerLocation> {
        self.worker_location.as_ref()
    }
    fn read_event(&mut self, deadline: Instant) -> Result<TransactionEvent, DaemonError> {
        let mut remaining = MAX_RESPONSE_PAYLOAD_BYTES;
        self.read_event_with_budget(deadline, &mut remaining)
    }
    fn read_event_with_budget(
        &mut self,
        deadline: Instant,
        remaining: &mut u32,
    ) -> Result<TransactionEvent, DaemonError> {
        loop {
            let mut reader = TransactionReader {
                stream: &mut self.stream,
                deadline,
                cancellation: self.cancellation.clone(),
            };
            let event = read_transaction_event_with_budget(&mut reader, remaining);
            if event.is_err() {
                self.framing_known = false;
            }
            let event = event?;
            if let TransactionEvent::Started(location) = event {
                if self.worker_location.is_some()
                    || self.received_outputs != 0
                    || self.terminal.is_some()
                    || location.epoch() != &self.epoch.0
                {
                    self.framing_known = false;
                    return Err(DaemonError::Protocol(
                        "worker start differs from accepted transaction".into(),
                    ));
                }
                self.worker_location = Some(location);
                continue;
            }
            if matches!(
                event,
                TransactionEvent::Output(_)
                    | TransactionEvent::NativeDemand(..)
                    | TransactionEvent::EndAcknowledged
            ) && self.worker_location.is_none()
            {
                self.framing_known = false;
                return Err(DaemonError::Protocol(
                    "worker result precedes actual BEGIN location".into(),
                ));
            }
            if let TransactionEvent::Failed(failure) = &event {
                if self.terminal.is_some() || !failure.matches(FailureBoundary::Ordered(self)) {
                    self.framing_known = false;
                    return Err(DaemonError::Protocol(
                        "failure differs from exact accepted transaction".into(),
                    ));
                }
            }
            return Ok(event);
        }
    }
}

#[cfg(test)]
impl DaemonTransaction {
    pub(crate) fn for_test(stream: UnixStream) -> Self {
        Self::for_test_with_cancellation(stream, None)
    }

    pub(crate) fn for_test_with_cancellation(
        stream: UnixStream,
        cancellation: Option<crate::CompilerTransactionCancellation>,
    ) -> Self {
        Self {
            stream,
            epoch: DaemonEpoch([0; 32]),
            admission_id: AdmissionId::FIRST,
            next_request: RequestOrdinal(1),
            received_outputs: 0,
            worker_location: None,
            terminal: None,
            framing_known: true,
            end_sent: false,
            request_abandoned: false,
            cancellation,
        }
    }
}

fn read_admission_id(stream: &mut impl Read) -> Result<AdmissionId, DaemonError> {
    AdmissionId::read(stream).map_err(|error| DaemonError::AfterAcceptance(Box::new(error)))
}

fn identify_request(
    epoch: DaemonEpoch,
    admission: AdmissionId,
    ordinal: RequestOrdinal,
    cwd: &Path,
    request: &ExtractRequest,
) {
    tracing::info!(
        target: "tidepool_extract_cmd::endpoint",
        execution_layer = "endpoint_submission",
        daemon_epoch = %hex(&epoch.0),
        admission_id = admission.get(),
        request_ordinal = ordinal.0,
        compile_request = %compile_request_correlation(cwd, request),
        transport = "daemon",
        "compiler request identified"
    );
}

pub(crate) struct DaemonBinding {
    pub(crate) producer: [u8; 32],
    pub(crate) consumed_worker: [u8; 32],
    pub(crate) epoch: [u8; 32],
    package_source: Option<crate::CompilerPackageSourceAssociation>,
}

impl DaemonBinding {
    pub(crate) fn identity(&self) -> crate::CompilerIdentity {
        crate::CompilerIdentity::daemon(self.producer, self.consumed_worker, self.epoch)
            .with_service_association(self.package_source.clone())
    }
}

#[derive(Debug)]
pub(crate) enum AdmissionWithdrawal {
    Failed(io::Error),
    Cancelled,
}

/// Failure while attempting one daemon request. The point of failure carries
/// settlement information. Only connect/setup failure or explicit rejection
/// proves nonacceptance. A failed write or missing marker is indeterminate.
#[derive(Debug)]
pub(crate) enum DaemonError {
    /// Local connection setup failed before submission. This includes
    /// installing the cancellation observer on a connected socket.
    Connect(io::Error),
    /// A read or write failed for a reason other than a clean EOF (a timeout,
    /// a reset connection, ...).
    Io(io::Error),
    /// EOF before a complete frame/response arrived. This proves loss of the
    /// response, not the cause of the peer's termination.
    IncompleteResponse,
    /// The daemon rejected the bound epoch or deployment before acknowledging
    /// acceptance. It guarantees this request will not execute.
    NotAccepted(String),
    /// No work was admitted before the caller's admission deadline.
    Busy,
    CapacityRefusal(CapacityRefusal),
    /// Cancellation before any attempt or after an explicit refusal.
    CancelledBeforeSubmission,
    /// The caller stopped waiting without evidence of non-submission.
    Cancelled,
    /// The daemon acknowledged acceptance before the enclosed response error.
    AfterAcceptance(Box<DaemonError>),
    /// No request can follow this late acceptance. An exact terminal still
    /// settles resources independently of the failed admission.
    Withdrawn {
        cause: AdmissionWithdrawal,
        retirement: Option<Box<DaemonFailure>>,
    },
    CompletionUnconfirmed(crate::CompilerCompletionFailure),
    WorkerFailed(Box<DaemonTerminal>),
    NotStarted(DaemonUnstartedAdmission),
    Protocol(String),
    ResponseTooLarge {
        declared: u64,
        remaining: u64,
    },
}

impl DaemonError {
    pub(crate) fn completion_failure(&self) -> Option<&crate::CompilerCompletionFailure> {
        match self {
            Self::CompletionUnconfirmed(failure) => Some(failure),
            Self::AfterAcceptance(error) => error.completion_failure(),
            _ => None,
        }
    }

    pub(crate) fn is_not_accepted(&self) -> bool {
        matches!(
            self,
            Self::Connect(_)
                | Self::NotAccepted(_)
                | Self::Busy
                | Self::CapacityRefusal(_)
                | Self::CancelledBeforeSubmission
        )
    }

    pub(crate) fn permits_rebind(&self) -> bool {
        matches!(self, Self::Connect(_) | Self::NotAccepted(_))
    }

    pub(crate) fn was_accepted(&self) -> bool {
        matches!(self, Self::AfterAcceptance(_) | Self::Withdrawn { .. })
    }
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DaemonError::Connect(e) => write!(f, "daemon connection setup failed: {e}"),
            DaemonError::Io(e) => write!(f, "daemon I/O error: {e}"),
            DaemonError::IncompleteResponse => {
                write!(f, "compiler response ended before a complete reply")
            }
            DaemonError::NotAccepted(message) => {
                write!(f, "daemon did not accept request: {message}")
            }
            DaemonError::Busy => {
                write!(f, "compiler daemon remained busy until admission deadline")
            }
            DaemonError::CapacityRefusal(CapacityRefusal::PreparationUnsupported) => write!(
                f,
                "compiler daemon has no separate preparation capacity; foreground work remains available"
            ),
            DaemonError::CapacityRefusal(CapacityRefusal::MemoryUnavailable) => write!(
                f,
                "compiler daemon cannot admit the retained worker footprint within current memory headroom"
            ),
            DaemonError::NotStarted(proof) => write!(
                f, "daemon admission {} ended before worker BEGIN", proof.admission_id
            ),
            DaemonError::WorkerFailed(terminal) => {
                write!(
                    f, "compiler request on worker {} failed: {}",
                    terminal.worker_slot, terminal.failure.message
                )?;
                if let crate::CompilerWorkerRetirement::WaitUnconfirmed(cause) =
                    &terminal.retirement.worker
                {
                    write!(f, ", worker wait unconfirmed: {}", cause.message)?;
                }
                Ok(())
            }
            DaemonError::CancelledBeforeSubmission => write!(f, "compiler daemon admission cancelled before submission"),
            DaemonError::Cancelled | DaemonError::Withdrawn { cause: AdmissionWithdrawal::Cancelled, .. } => {
                write!(f, "compiler daemon admission was cancelled")
            }
            DaemonError::Withdrawn { cause: AdmissionWithdrawal::Failed(cause), .. } => {
                write!(f, "compiler admission withdrawn after acceptance: {cause}")
            }
            DaemonError::AfterAcceptance(error) => {
                write!(f, "daemon response failed after acceptance: {error}")
            }
            DaemonError::CompletionUnconfirmed(failure) => write!(
                f,
                "compiler report received but transaction cleanup unconfirmed: {}",
                failure.end_cause()
            ),
            DaemonError::Protocol(message) => write!(f, "daemon protocol error: {message}"),
            DaemonError::ResponseTooLarge {
                declared,
                remaining,
            } => write!(
                f,
                "compiler response frame is {declared} bytes; remaining response payload budget is {remaining}"
            ),
        }
    }
}

impl std::error::Error for DaemonError {}

/// Send the typed request and its working directory to the daemon and
/// synthesize the child output from its response.
pub(crate) fn execute(
    socket_path: &Path,
    epoch: &[u8; 32],
    cwd: &Path,
    request: &ExtractRequest,
) -> Result<Output, DaemonError> {
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut busy_retries = 0u64;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            tracing::warn!(
                busy_retries,
                "compiler daemon admission timed out while busy"
            );
            return Err(DaemonError::Busy);
        }
        match execute_once(socket_path, epoch, cwd, request, remaining) {
            Err(DaemonError::Busy) => {
                busy_retries = busy_retries.saturating_add(1);
                wait_for_busy(deadline, None)?;
            }
            result => return result,
        }
    }
}

fn execute_once(
    socket_path: &Path,
    epoch: &[u8; 32],
    cwd: &Path,
    request: &ExtractRequest,
    admission_timeout: Duration,
) -> Result<Output, DaemonError> {
    let admission_started = Instant::now();
    let mut stream = UnixStream::connect(socket_path).map_err(DaemonError::Connect)?;
    stream
        .set_read_timeout(Some(admission_timeout))
        .map_err(|error| DaemonError::NotAccepted(error.to_string()))?;
    stream
        .set_write_timeout(Some(admission_timeout))
        .map_err(|error| DaemonError::NotAccepted(error.to_string()))?;

    let mut req = Vec::new();
    req.extend_from_slice(REQUEST);
    req.extend_from_slice(epoch);
    append_request(&mut req, cwd, request, request.execution_grant());
    if let Err(error) = stream.write_all(&req) {
        // The daemon may reject and close before reading every byte. Only a
        // rejection it already sent proves nonacceptance; any other loss after
        // bytes may have reached it stays indeterminate.
        return Err(match explicit_refusal(&mut stream) {
            Some(refusal) => refusal,
            None => DaemonError::Io(error),
        });
    }
    // A missing marker (including orderly EOF) does not prove the peer did
    // not accept. Only an explicit rejection permits rebinding after submission.
    let state = read_exact_or_crash(&mut stream, 1)?[0];
    if state != BUSY {
        tracing::info!(
            phase = "compiler_request_admission",
            elapsed_ms = u64::try_from(admission_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            accepted = state == ACCEPTED,
            "compiler phase finished"
        );
    }
    let admission_id = decode_admission(&mut stream, state)?;
    identify_request(
        DaemonEpoch(*epoch),
        admission_id,
        RequestOrdinal(1),
        cwd,
        request,
    );
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|error| DaemonError::AfterAcceptance(Box::new(DaemonError::Io(error))))?;
    let response_started = Instant::now();
    let response = decode_daemon_output(&mut stream, epoch, admission_id)
        .map_err(|error| DaemonError::AfterAcceptance(Box::new(error)));
    tracing::info!(
        phase = "compiler_response",
        elapsed_ms = u64::try_from(response_started.elapsed().as_millis()).unwrap_or(u64::MAX),
        success = response.is_ok(),
        "compiler phase finished"
    );
    response
}

fn wait_for_busy(
    deadline: Instant,
    cancellation: Option<&crate::CompilerTransactionCancellation>,
) -> Result<(), DaemonError> {
    if cancellation.is_some_and(crate::CompilerTransactionCancellation::is_cancelled) {
        return Err(DaemonError::CancelledBeforeSubmission);
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(DaemonError::Busy);
    }
    // Synchronous compiler callers have no async runtime to yield through.
    #[allow(
        clippy::disallowed_methods,
        reason = "bounded synchronous daemon admission retry"
    )]
    std::thread::sleep(BUSY_RETRY_DELAY.min(remaining));
    if cancellation.is_some_and(crate::CompilerTransactionCancellation::is_cancelled) {
        return Err(DaemonError::CancelledBeforeSubmission);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn begin_transaction(
    socket_path: &Path,
    epoch: &[u8; 32],
) -> Result<DaemonTransaction, DaemonError> {
    begin_transaction_with_cancellation(socket_path, epoch, None)
}

#[cfg(test)]
pub(crate) fn begin_transaction_with_cancellation(
    socket_path: &Path,
    epoch: &[u8; 32],
    cancellation: Option<&crate::CompilerTransactionCancellation>,
) -> Result<DaemonTransaction, DaemonError> {
    begin_transaction_for_workload(
        socket_path,
        epoch,
        CompileWorkload::Foreground,
        cancellation,
    )
}

#[cfg(test)]
pub(crate) fn begin_transaction_for_workload(
    socket_path: &Path,
    epoch: &[u8; 32],
    workload: CompileWorkload,
    cancellation: Option<&crate::CompilerTransactionCancellation>,
) -> Result<DaemonTransaction, DaemonError> {
    begin_transaction_for_workload_with_hint(
        socket_path,
        epoch,
        workload,
        cancellation,
        None,
        IO_TIMEOUT,
    )
}

pub(crate) fn begin_transaction_for_workload_with_hint(
    socket_path: &Path,
    epoch: &[u8; 32],
    workload: CompileWorkload,
    cancellation: Option<&crate::CompilerTransactionCancellation>,
    hint: Option<&crate::CompilerWorkerLocation>,
    timeout: Duration,
) -> Result<DaemonTransaction, DaemonError> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancellation.is_some_and(crate::CompilerTransactionCancellation::is_cancelled) {
            return Err(DaemonError::CancelledBeforeSubmission);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(DaemonError::Busy);
        }
        let result =
            begin_transaction_once(socket_path, epoch, workload, remaining, cancellation, hint);
        match result {
            Err(DaemonError::Busy) => {
                if let Some(cancellation) = cancellation {
                    cancellation.disarm();
                }
                wait_for_busy(deadline, cancellation)?;
            }
            Err(error) => {
                if let Some(cancellation) = cancellation {
                    cancellation.disarm();
                }
                if error.is_not_accepted()
                    && cancellation
                        .is_some_and(crate::CompilerTransactionCancellation::is_cancelled)
                {
                    return Err(DaemonError::CancelledBeforeSubmission);
                }
                return Err(error);
            }
            Ok(stream) => return Ok(stream),
        }
    }
}

fn begin_transaction_once(
    socket_path: &Path,
    epoch: &[u8; 32],
    workload: CompileWorkload,
    admission_timeout: Duration,
    cancellation: Option<&crate::CompilerTransactionCancellation>,
    hint: Option<&crate::CompilerWorkerLocation>,
) -> Result<DaemonTransaction, DaemonError> {
    let deadline = Instant::now() + admission_timeout;
    let mut stream = UnixStream::connect(socket_path).map_err(DaemonError::Connect)?;
    stream
        .set_read_timeout(Some(admission_timeout))
        .map_err(|error| DaemonError::NotAccepted(error.to_string()))?;
    stream
        .set_write_timeout(Some(admission_timeout))
        .map_err(|error| DaemonError::NotAccepted(error.to_string()))?;
    if let Some(cancellation) = cancellation {
        // Installing the observer is setup. Neither a failed descriptor
        // clone nor a cancellation seen here has submitted a header.
        cancellation
            .arm_daemon(&stream)
            .map_err(DaemonError::Connect)?;
        if cancellation.is_cancelled() {
            return Err(DaemonError::CancelledBeforeSubmission);
        }
    }
    let hint = hint.filter(|hint| hint.epoch() == epoch);
    let header = stream
        .write_all(TRANSACTION)
        .and_then(|()| stream.write_all(epoch))
        .and_then(|()| stream.write_all(&[workload.wire_tag()]))
        .and_then(|()| stream.write_all(&[u8::from(hint.is_some())]))
        .and_then(|()| match hint {
            Some(hint) => stream
                .write_all(&hint.slot().to_le_bytes())
                .and_then(|()| stream.write_all(hint.instance())),
            None => Ok(()),
        })
        .and_then(|()| stream.flush());
    transaction_admission(stream, epoch, deadline, cancellation, header).map_err(|error| {
        if !error.was_accepted()
            && !error.is_not_accepted()
            && cancellation.is_some_and(crate::CompilerTransactionCancellation::is_cancelled)
        {
            DaemonError::Cancelled
        } else {
            error
        }
    })
}

/// A failed header or expired admission withdraws the client once. Only the
/// unread suffix of the current field and the exact retirement can follow.
struct AdmissionReader<'a> {
    reader: TransactionReader<'a>,
    withdrawn: Option<AdmissionWithdrawal>,
}

impl AdmissionReader<'_> {
    fn withdraw(&mut self, cause: AdmissionWithdrawal, deadline: Instant) {
        self.reader.stream.shutdown(Shutdown::Write).ok();
        self.reader.deadline = deadline;
        self.withdrawn = Some(cause);
    }

    fn finish_field(&mut self, failure: crate::process::IncompleteRead<'_>) -> io::Result<()> {
        if self.withdrawn.is_some() || failure.error.kind() != io::ErrorKind::TimedOut {
            return Err(failure.error);
        }
        self.withdraw(
            AdmissionWithdrawal::Failed(failure.error),
            Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
        );
        self.reader.read_exact(failure.unread)
    }

    fn decision(&mut self) -> Result<AdmissionId, DaemonError> {
        let mut marker = [0];
        self.read_exact(&mut marker).map_err(daemon_read_error)?;
        decode_admission(self, marker[0])
    }
}

impl Read for AdmissionReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Err(failure) = self.reader.read_field(bytes) {
            self.finish_field(failure)?;
        }
        Ok(bytes.len())
    }
}

fn transaction_admission(
    mut stream: UnixStream,
    epoch: &[u8; 32],
    deadline: Instant,
    cancellation: Option<&crate::CompilerTransactionCancellation>,
    header: io::Result<()>,
) -> Result<DaemonTransaction, DaemonError> {
    let mut admission = AdmissionReader {
        reader: TransactionReader {
            stream: &mut stream,
            deadline,
            cancellation: cancellation.cloned(),
        },
        withdrawn: None,
    };
    if let Err(error) = header {
        admission.withdraw(
            AdmissionWithdrawal::Failed(error),
            deadline.min(Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT),
        );
    }
    let admission_id = admission
        .decision()
        .map_err(|error| match admission.withdrawn.take() {
            Some(cause) if error.was_accepted() => DaemonError::Withdrawn {
                cause,
                retirement: None,
            },
            Some(AdmissionWithdrawal::Failed(cause)) if !error.is_not_accepted() => {
                DaemonError::Io(cause)
            }
            _ => error,
        })?;
    if admission.withdrawn.is_none() {
        // Cancellation can close the write half while the ACK is in flight.
        // An already withdrawn admission cannot become a writable transaction.
        if let Some(deadline) =
            cancellation.and_then(crate::CompilerTransactionCancellation::retirement_deadline)
        {
            admission.withdraw(AdmissionWithdrawal::Cancelled, deadline);
        } else if let Err(error) = admission
            .reader
            .stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| admission.reader.stream.set_write_timeout(Some(IO_TIMEOUT)))
        {
            admission.withdraw(
                AdmissionWithdrawal::Failed(error),
                Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
            );
        }
    }
    let deadline = admission.reader.deadline;
    let withdrawn = admission.withdrawn;
    let cancellation = admission.reader.cancellation;
    let mut transaction = DaemonTransaction {
        stream,
        epoch: DaemonEpoch(*epoch),
        admission_id,
        next_request: RequestOrdinal(1),
        received_outputs: 0,
        worker_location: None,
        terminal: None,
        framing_known: true,
        end_sent: false,
        request_abandoned: false,
        cancellation,
    };
    if let Some(cause) = withdrawn {
        let retirement = match transaction.read_event(deadline) {
            Ok(TransactionEvent::Failed(failure)) => Some(Box::new(failure)),
            _ => None,
        };
        return Err(DaemonError::Withdrawn { cause, retirement });
    }
    Ok(transaction)
}

pub(crate) fn execute_transaction_request(
    transaction: &mut DaemonTransaction,
    cwd: &Path,
    request: &ExtractRequest,
) -> Result<Output, DaemonError> {
    execute_transaction_request_inner(transaction, cwd, request, None)
}

pub(crate) fn execute_native_transaction_request(
    transaction: &mut DaemonTransaction,
    cwd: &Path,
    request: &ExtractRequest,
    exchange: &mut Exchange,
    resolver: &mut dyn crate::NativeDemandResolver,
) -> Result<Output, DaemonError> {
    struct NativeRequestGuard<'a> {
        transaction: &'a mut DaemonTransaction,
        completed: bool,
    }
    impl Drop for NativeRequestGuard<'_> {
        fn drop(&mut self) {
            if !self.completed {
                // A consumed demand leaves the worker awaiting its reply on
                // normal failure or unwind. The existing close owner drains
                // retirement; END must not be mistaken for a native reply.
                self.transaction.request_abandoned = true;
                self.transaction.stream.shutdown(Shutdown::Write).ok();
            }
        }
    }
    let mut request_guard = NativeRequestGuard {
        transaction,
        completed: false,
    };
    let result = execute_transaction_request_inner(
        &mut *request_guard.transaction,
        cwd,
        request,
        Some((exchange, resolver)),
    );
    request_guard.completed = result.is_ok();
    result.map_err(|error| match error {
        accepted @ DaemonError::AfterAcceptance(_) => accepted,
        error => DaemonError::AfterAcceptance(Box::new(error)),
    })
}

fn execute_transaction_request_inner(
    transaction: &mut DaemonTransaction,
    cwd: &Path,
    request: &ExtractRequest,
    mut native: Option<(&mut Exchange, &mut dyn crate::NativeDemandResolver)>,
) -> Result<Output, DaemonError> {
    if !transaction.framing_known
        || transaction.terminal.is_some()
        || transaction.end_sent
        || transaction.request_abandoned
    {
        return Err(DaemonError::AfterAcceptance(Box::new(
            DaemonError::Protocol("compiler transaction no longer accepts requests".into()),
        )));
    }
    let ordinal = transaction.next_request;
    transaction.next_request = RequestOrdinal(ordinal.0.checked_add(1).ok_or_else(|| {
        DaemonError::AfterAcceptance(Box::new(DaemonError::Protocol(
            "compiler request ordinal exhausted".into(),
        )))
    })?);
    identify_request(
        transaction.epoch,
        transaction.admission_id,
        ordinal,
        cwd,
        request,
    );
    let started = Instant::now();
    let send = |writer: &mut dyn Write| -> io::Result<()> {
        writer.write_all(&[if native.is_some() {
            native_demand::REQUEST
        } else {
            TRANSACTION_REQUEST
        }])?;
        if let Some((exchange, _)) = native.as_ref() {
            exchange.write(writer)?;
        }
        writer.write_all(&encode_request(cwd, request))?;
        writer.flush()
    };
    let write = match native.as_ref() {
        Some((exchange, _)) => {
            let control = exchange.control(transaction.cancellation.clone());
            control
                .writer(&mut transaction.stream)
                .and_then(|mut writer| send(&mut writer))
        }
        None => send(&mut transaction.stream),
    };
    if let Err(error) = write {
        if !transaction
            .cancellation
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled())
        {
            if error.kind() == io::ErrorKind::BrokenPipe {
                // A process fault closes the daemon's read half to wake idle
                // clients. Its write half can still deliver exact retirement.
                // Leave the response decoder at its known event boundary.
                transaction.request_abandoned = true;
            } else {
                transaction.framing_known = false;
            }
            return Err(DaemonError::AfterAcceptance(Box::new(DaemonError::Io(
                error,
            ))));
        }
        // Explicit cancellation owns the write half. The decoder can still
        // observe the retirement event for a partially written request.
    }
    let mut protocol = native
        .as_ref()
        .map(|(exchange, _)| native_demand::Protocol::client((**exchange).clone()));
    let mut ordinary_budget = MAX_RESPONSE_PAYLOAD_BYTES;
    let response = loop {
        let deadline = match native.as_ref() {
            Some((exchange, _)) => exchange
                .control(transaction.cancellation.clone())
                .instant()
                .map_err(DaemonError::Io)?,
            None => Instant::now() + IO_TIMEOUT,
        };
        let remaining = match protocol.as_mut() {
            Some(protocol) => &mut protocol.budget.remaining,
            None => &mut ordinary_budget,
        };
        let event = transaction.read_event_with_budget(deadline, remaining);
        let Ok(TransactionEvent::NativeDemand(observed, stage, sequence)) = event else {
            break event;
        };
        transaction.framing_known = false;
        let Some((exchange, resolver)) = native.as_mut() else {
            transaction.framing_known = false;
            break Err(DaemonError::Protocol("unsolicited native demand".into()));
        };
        let protocol = protocol.as_mut().expect("native transport protocol");
        protocol
            .demand(&observed, stage, sequence)
            .map_err(DaemonError::Io)?;
        **exchange = protocol.exchange().clone();
        let control = protocol
            .exchange()
            .control(transaction.cancellation.clone());
        let mut reader = control
            .read(&mut transaction.stream)
            .map_err(DaemonError::Io)?;
        let payload = protocol
            .budget
            .frame(&mut reader)
            .map_err(DaemonError::Io)?;
        transaction.framing_known = true;
        let reply = protocol
            .resolve(
                *resolver,
                stage,
                sequence,
                payload,
                transaction.cancellation.clone(),
            )
            .map_err(DaemonError::Io)?;
        // The nonblocking writer owns the exchange deadline. Socket
        // timeouts would survive the reply and affect the next request.
        let mut writer = control
            .writer(&mut transaction.stream)
            .map_err(DaemonError::Io)?;
        native_demand::write_reply(&mut writer, exchange, stage, sequence, &reply)
            .map_err(DaemonError::Io)?;
    };
    tracing::info!(
        phase = "compiler_transaction_response",
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        success = matches!(&response, Ok(TransactionEvent::Output(_))),
        "compiler phase finished"
    );
    match response.map_err(|error| DaemonError::AfterAcceptance(Box::new(error)))? {
        TransactionEvent::Started(_) => unreachable!("read_event consumes worker start metadata"),
        TransactionEvent::Output(output) => {
            if let Some(protocol) = protocol.as_mut() {
                if let Err(error) = protocol.terminal(output.status.success()) {
                    transaction.framing_known = false;
                    return Err(DaemonError::Io(error));
                }
            }
            if ordinal.0 != transaction.received_outputs + 1 {
                transaction.framing_known = false;
                return Err(DaemonError::AfterAcceptance(Box::new(
                    DaemonError::Protocol("unexpected response ordinal".into()),
                )));
            }
            transaction.received_outputs += 1;
            Ok(output)
        }
        TransactionEvent::Failed(failure) => {
            let error = if transaction
                .cancellation
                .as_ref()
                .is_some_and(|cancel| cancel.is_cancelled())
            {
                DaemonError::Cancelled
            } else {
                failure.error()
            };
            transaction.terminal = Some(failure);
            Err(DaemonError::AfterAcceptance(Box::new(error)))
        }
        TransactionEvent::NativeDemand(..) | TransactionEvent::EndAcknowledged => {
            transaction.framing_known = false;
            Err(DaemonError::AfterAcceptance(Box::new(
                DaemonError::Protocol("unsolicited native demand or premature END".into()),
            )))
        }
    }
}

pub(crate) fn read_direct_native_output<R: Read + AsRawFd>(
    reader: &mut R,
    writer: &mut (impl Write + AsRawFd),
    exchange: &mut Exchange,
    resolver: &mut dyn crate::NativeDemandResolver,
    cancellation: Option<crate::CompilerTransactionCancellation>,
) -> Result<Output, DaemonError> {
    let mut protocol = native_demand::Protocol::client(exchange.clone());
    loop {
        let control = exchange.control(cancellation.clone());
        let mut input = control.read(reader).map_err(DaemonError::Io)?;
        match read_transaction_event_with_budget(&mut input, &mut protocol.budget.remaining)? {
            TransactionEvent::Output(output) => {
                protocol
                    .terminal(output.status.success())
                    .map_err(DaemonError::Io)?;
                control.checkpoint().map_err(DaemonError::Io)?;
                return Ok(output);
            }
            TransactionEvent::NativeDemand(observed, stage, sequence) => {
                protocol
                    .demand(&observed, stage, sequence)
                    .map_err(DaemonError::Io)?;
                *exchange = protocol.exchange().clone();
                let control = protocol.exchange().control(cancellation.clone());
                let mut input = control.read(reader).map_err(DaemonError::Io)?;
                let payload = protocol.budget.frame(&mut input).map_err(DaemonError::Io)?;
                let reply = protocol
                    .resolve(resolver, stage, sequence, payload, cancellation.clone())
                    .map_err(DaemonError::Io)?;
                let mut output = control.writer(writer).map_err(DaemonError::Io)?;
                native_demand::write_reply(&mut output, exchange, stage, sequence, &reply)
                    .map_err(DaemonError::Io)?;
            }
            _ => {
                return Err(DaemonError::Protocol(
                    "unexpected direct native exchange event".into(),
                ))
            }
        }
    }
}

fn write_transaction_end(stream: &mut UnixStream, deadline: Instant) -> io::Result<()> {
    let control = native_demand::NativeDemandControl::for_handoff(
        deadline.saturating_duration_since(Instant::now()),
        None,
    )?;
    let mut writer = control.writer(stream)?;
    writer.write_all(&[TRANSACTION_END])?;
    writer.flush()
}

pub(crate) fn end_transaction(
    transaction: &mut DaemonTransaction,
) -> Result<DaemonClose, DaemonError> {
    if !transaction.framing_known {
        return Err(DaemonError::AfterAcceptance(Box::new(
            DaemonError::Protocol("failed response framing cannot establish retirement".into()),
        )));
    }
    if let Some(terminal) = transaction.terminal.take() {
        return Ok(terminal.into());
    }
    // Sending END consumes the same close window as its acknowledgement.
    // A requested major collection can extend only the acknowledgement.
    let started = Instant::now();
    if !transaction.end_sent && !transaction.request_abandoned {
        if transaction
            .cancellation
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled())
        {
            transaction
                .stream
                .shutdown(Shutdown::Write)
                .map_err(DaemonError::Io)?;
        } else {
            match write_transaction_end(
                &mut transaction.stream,
                started + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
            ) {
                Ok(()) => transaction.end_sent = true,
                // A fault may have delivered retirement before we attempted
                // END. Without an END write, only retirement is admissible.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    transaction.request_abandoned = true;
                }
                Err(error) => return Err(DaemonError::Io(error)),
            }
        }
    }
    let window = TransactionGc::configured().end_window(transaction.end_sent);
    match transaction.read_event(started + window)? {
        TransactionEvent::Failed(failure) => Ok(failure.into()),
        TransactionEvent::EndAcknowledged if transaction.end_sent => Ok(DaemonClose::Clean(
            crate::endpoint::DaemonEndAcknowledgement {
                epoch: transaction.epoch.0,
                admission_id: transaction.admission_id.get(),
            },
        )),
        _ => {
            transaction.framing_known = false;
            Err(DaemonError::AfterAcceptance(Box::new(
                DaemonError::Protocol("unexpected event while closing transaction".into()),
            )))
        }
    }
}

fn decode_admission(reader: &mut impl Read, marker: u8) -> Result<AdmissionId, DaemonError> {
    match marker {
        ACCEPTED => read_admission_id(reader),
        REJECTED => {
            let message = String::from_utf8_lossy(&read_frame(reader)?).into_owned();
            Err(DaemonError::NotAccepted(message))
        }
        BUSY => Err(DaemonError::Busy),
        CAPACITY_REFUSAL => Err(DaemonError::CapacityRefusal(CapacityRefusal::read(reader)?)),
        other => Err(DaemonError::Protocol(format!(
            "unknown acceptance marker {other}"
        ))),
    }
}

fn explicit_refusal(stream: &mut impl Read) -> Option<DaemonError> {
    let marker = read_exact_or_crash(stream, 1).ok()?[0];
    if marker == ACCEPTED {
        return None;
    }
    decode_admission(stream, marker)
        .err()
        .filter(DaemonError::is_not_accepted)
}

pub(crate) fn preflight(socket_path: &Path) -> Result<DaemonBinding, DaemonError> {
    preflight_until(socket_path, Instant::now() + IO_TIMEOUT)
}

pub(crate) fn preflight_until(
    socket_path: &Path,
    deadline: Instant,
) -> Result<DaemonBinding, DaemonError> {
    let started = Instant::now();
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or_else(|| {
                DaemonError::Io(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "compiler preflight deadline expired",
                ))
            })
    };
    let mut stream = UnixStream::connect(socket_path).map_err(DaemonError::Connect)?;
    stream
        .set_write_timeout(Some(remaining()?))
        .map_err(DaemonError::Io)?;
    stream.write_all(PREFLIGHT).map_err(DaemonError::Io)?;
    let mut reader = DeadlineReader {
        stream: &mut stream,
        deadline,
    };
    let magic = read_exact_or_crash(&mut reader, PREFLIGHT_RESPONSE.len())?;
    if magic != PREFLIGHT_RESPONSE {
        return Err(DaemonError::Protocol(
            "invalid preflight response".to_owned(),
        ));
    }
    let producer: [u8; 32] = read_exact_or_crash(&mut reader, 32)?
        .try_into()
        .map_err(|_| DaemonError::IncompleteResponse)?;
    let consumed_worker: [u8; 32] = read_exact_or_crash(&mut reader, 32)?
        .try_into()
        .map_err(|_| DaemonError::IncompleteResponse)?;
    let epoch: [u8; 32] = read_exact_or_crash(&mut reader, 32)?
        .try_into()
        .map_err(|_| DaemonError::IncompleteResponse)?;
    let package_source =
        crate::CompilerPackageSourceAssociation::read_optional(&mut reader, &epoch)
            .map_err(DaemonError::Io)?;
    tracing::info!(
        phase = "compiler_preflight",
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "compiler phase finished"
    );
    Ok(DaemonBinding {
        producer,
        consumed_worker,
        epoch,
        package_source,
    })
}

/// Bound on the STOP round trip. The daemon writes its ack immediately,
/// before draining or retiring, so this only needs to cover local
/// round-trip time — never the in-flight compile the daemon may still be
/// finishing when `STOP` is sent.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// An owned STOP request is pumped alongside child retirement.
pub(crate) struct StopRequest {
    stream: UnixStream,
    written: usize,
    request: Vec<u8>,
}
impl StopRequest {
    pub(crate) fn start_epoch(path: &Path, epoch: &[u8; 32]) -> io::Result<Self> {
        let mut request = STOP_EPOCH.to_vec();
        request.extend_from_slice(epoch);
        Self::start_request(path, request)
    }
    fn start_request(path: &Path, request: Vec<u8>) -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if bytes.len() >= address.sun_path.len() {
            return Err(io::Error::other("STOP socket path exceeds Unix limit"));
        }
        address.sun_family = libc::AF_UNIX as _;
        for (out, byte) in address.sun_path.iter_mut().zip(bytes) {
            *out = *byte as _;
        }
        let fd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                0,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        if unsafe {
            libc::connect(
                stream.as_raw_fd(),
                (&address as *const libc::sockaddr_un).cast(),
                std::mem::size_of::<libc::sockaddr_un>() as _,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            stream,
            written: 0,
            request,
        })
    }
    pub(crate) fn poll(&mut self) -> io::Result<bool> {
        while self.written < self.request.len() {
            match self.stream.write(&self.request[self.written..]) {
                Ok(0) => return Err(io::Error::other("STOP write closed")),
                Ok(n) => self.written += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        let mut ack = [0];
        match self.stream.read(&mut ack) {
            Ok(1) if ack == [STOP_ACK] => Ok(true),
            Ok(_) => Err(io::Error::other("STOP acknowledgement missing or invalid")),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Ask a running daemon at `socket_path` to stop gracefully: it finishes any
/// request already accepted, retires its socket so queued clients rebind
/// direct, and exits its accept loop. Idempotent: no daemon listening (the
/// connect itself fails) is success, not failure, since the desired end
/// state — no daemon — already holds.
pub(crate) fn request_stop(socket_path: &Path) -> Result<(), DaemonError> {
    let mut stream = match UnixStream::connect(socket_path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(DaemonError::Connect(error)),
    };
    stream
        .set_read_timeout(Some(STOP_TIMEOUT))
        .map_err(DaemonError::Io)?;
    stream
        .set_write_timeout(Some(STOP_TIMEOUT))
        .map_err(DaemonError::Io)?;
    stream.write_all(STOP).map_err(DaemonError::Io)?;
    let mut ack = [0u8; 1];
    match stream.read_exact(&mut ack) {
        // A clean ack or an EOF (the daemon may exit before this client
        // drains the reply) both prove the daemon saw the request and is
        // stopping or gone; only a genuine I/O failure (e.g. a timeout) is
        // reported as one.
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        Err(error) => Err(DaemonError::Io(error)),
    }
}

fn push_frame(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(bytes);
}

/// Both request transports use the same body. The request encoder writes
/// directly into its frame, including after the one-shot epoch header.
pub(crate) fn encode_request(cwd: &Path, request: &ExtractRequest) -> Vec<u8> {
    let mut bytes = Vec::new();
    append_request(&mut bytes, cwd, request, request.execution_grant());
    bytes
}

fn append_request(
    bytes: &mut Vec<u8>,
    cwd: &Path,
    request: &ExtractRequest,
    grant: ExecutionGrant,
) {
    push_frame(bytes, cwd.as_os_str().as_bytes());
    let offset = bytes.len();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    request.encode_into_with_grant(bytes, grant);
    let len = (bytes.len() - offset - 4) as u32;
    bytes[offset..offset + 4].copy_from_slice(&len.to_le_bytes());
}

fn read_exact_or_crash<R: Read>(r: &mut R, n: usize) -> Result<Vec<u8>, DaemonError> {
    let mut buf = vec![0; n];
    r.read_exact(&mut buf).map_err(daemon_read_error)?;
    Ok(buf)
}

fn daemon_read_error(e: io::Error) -> DaemonError {
    if e.kind() == io::ErrorKind::UnexpectedEof {
        DaemonError::IncompleteResponse
    } else {
        DaemonError::Io(e)
    }
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, DaemonError> {
    let b = read_exact_or_crash(r, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_frame<R: Read>(r: &mut R) -> Result<Vec<u8>, DaemonError> {
    let mut remaining = MAX_RESPONSE_PAYLOAD_BYTES;
    read_response_frame(r, &mut remaining)
}

fn read_response_frame<R: Read>(r: &mut R, remaining: &mut u32) -> Result<Vec<u8>, DaemonError> {
    let length = read_u32(r)?;
    if length > *remaining {
        return Err(DaemonError::ResponseTooLarge {
            declared: u64::from(length),
            remaining: u64::from(*remaining),
        });
    }
    *remaining -= length;
    read_exact_or_crash(r, length as usize)
}

/// Decode the wire's `response` shape from any [`Read`] — a real
/// [`UnixStream`] in production, a plain byte slice in the unit tests below
/// (pinning the codec's round-trip and truncated-input behavior without a
/// real socket).
pub(crate) fn decode_response<R: Read>(
    r: &mut R,
) -> Result<ReceivedCompilerDiagnostic, DaemonError> {
    let mut remaining = MAX_RESPONSE_PAYLOAD_BYTES;
    decode_response_with_budget(r, &mut remaining)
}

fn decode_response_with_budget<R: Read>(
    r: &mut R,
    remaining: &mut u32,
) -> Result<ReceivedCompilerDiagnostic, DaemonError> {
    let code = read_u32(r)? as i32;
    decode_response_body(r, remaining, code)
}

/// Only the daemon can release an accepted one-shot request before BEGIN.
/// A worker payload has no authority to speak for a daemon admission.
fn decode_daemon_output(
    reader: &mut impl Read,
    epoch: &[u8; 32],
    admission_id: AdmissionId,
) -> Result<Output, DaemonError> {
    let code = read_u32(reader)? as i32;
    if code.to_le_bytes() == DAEMON_FAILURE[..4] {
        if read_exact_or_crash(reader, 4)? != DAEMON_FAILURE[4..] {
            return Err(DaemonError::Protocol(
                "unknown daemon failure version".into(),
            ));
        }
        let tag = read_exact_or_crash(reader, 1)?[0];
        let failure = read_daemon_failure(reader, tag)?;
        if !failure.matches(FailureBoundary::Single(epoch, admission_id)) {
            return Err(DaemonError::Protocol(
                "failure differs from one-shot admission".into(),
            ));
        }
        return Err(failure.error());
    }
    let mut remaining = MAX_RESPONSE_PAYLOAD_BYTES;
    decode_response_body(reader, &mut remaining, code).map(synthesize_output)
}

fn decode_response_body(
    r: &mut impl Read,
    remaining: &mut u32,
    code: i32,
) -> Result<ReceivedCompilerDiagnostic, DaemonError> {
    if code.to_le_bytes() == UNCONFIRMED_RESPONSE[..4] {
        let version = read_exact_or_crash(r, 4)?;
        if version.as_slice() != &UNCONFIRMED_RESPONSE[4..] {
            return Err(DaemonError::Protocol(
                "unsupported unconfirmed compiler response version".into(),
            ));
        }
        let code = read_u32(r)? as i32;
        let stdout = read_response_frame(r, remaining)?;
        let stderr = read_response_frame(r, remaining)?;
        let cause_length = read_u32(r)?;
        let cause_remaining = (*remaining).min(MAX_END_CAUSE_BYTES);
        if cause_length > cause_remaining {
            return Err(DaemonError::ResponseTooLarge {
                declared: u64::from(cause_length),
                remaining: u64::from(cause_remaining),
            });
        }
        let cause = read_exact_or_crash(r, cause_length as usize)?;
        let end_cause = String::from_utf8(cause)
            .map_err(|_| DaemonError::Protocol("compiler END cause is not UTF-8".into()))?;
        return Err(DaemonError::CompletionUnconfirmed(
            crate::CompilerCompletionFailure {
                diagnostic: crate::ReceivedCompilerDiagnostic {
                    code,
                    stdout,
                    stderr,
                },
                end_cause,
            },
        ));
    }
    let stdout = read_response_frame(r, remaining)?;
    let stderr = read_response_frame(r, remaining)?;
    Ok(ReceivedCompilerDiagnostic {
        code,
        stdout,
        stderr,
    })
}

/// Encode a plain exit code as the wait(2)-style status
/// [`ExitStatusExt::from_raw`] expects — NOT the bare code. On Linux, a
/// normal exit encodes as `code << 8` (the low byte clear signals
/// `WIFEXITED`, the next byte is `WEXITSTATUS`). Masking through `u8` first
/// mirrors how a real process's exit code is truncated to one byte by the
/// OS itself (e.g. `exit(-1)` becomes exit code 255 to a waiting shell) —
/// this is not a bug workaround, it is what `wait(2)` actually encodes.
fn encode_wait_status(code: i32) -> i32 {
    ((code as u8) as i32) << 8
}

fn synthesize_output(response: ReceivedCompilerDiagnostic) -> Output {
    Output {
        status: ExitStatus::from_raw(encode_wait_status(response.code)),
        stdout: response.stdout,
        stderr: response.stderr,
    }
}

pub(crate) fn decode_output<R: Read>(r: &mut R) -> Result<Output, DaemonError> {
    Ok(synthesize_output(decode_response(r)?))
}

fn decode_output_with_budget(
    r: &mut impl Read,
    remaining: &mut u32,
) -> Result<Output, DaemonError> {
    Ok(synthesize_output(decode_response_with_budget(
        r, remaining,
    )?))
}

/// Only the daemon reads this client stream. Between complete responses,
/// and while awaiting a native reply, its worker must remain suspended.
struct ClientInput<'a, R> {
    client: &'a mut R,
    worker: BorrowedFd<'a>,
    deadline: Instant,
}

impl<R: Read + AsRawFd> Read for ClientInput<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        crate::process::read_while_worker_quiet(self.client, bytes, self.deadline, self.worker)?;
        Ok(bytes.len())
    }
}

enum ClientRequests {
    Ordered,
    Single(Option<(PathBuf, PreparedRequest)>),
}

struct RequestStep {
    cwd: PathBuf,
    prepared: PreparedRequest,
    exchange: Option<Exchange>,
}

/// One policy per process. Transaction lanes never own a second memory
/// budget and cannot independently reboot the process.
struct ProcessPolicy<'a> {
    transaction_gc: TransactionGc,
    resources: &'a ResourceAdmission,
    slot: usize,
    run_id: &'a str,
    rotate_after: u64,
    rss_ceiling_mb: u64,
}

impl ProcessPolicy<'_> {
    fn boot(&self, worker: &Worker) {
        let rss = worker_rss_mb_logged(self.run_id, worker.pid());
        self.resources
            .publish_process(self.slot, worker.instance, rss);
    }

    fn settle(
        &self,
        pid: u32,
        served: u64,
        release: WorkerRelease,
        quiescent: bool,
        early_replacements: &mut u64,
    ) -> bool {
        let rss = worker_rss_mb(pid).map_err(|error| {
            tracing::warn!(run_id=self.run_id, pid, %error, "unknown settled worker RSS, draining");
        }).ok();
        if let (
            TransactionGc::ForceMajor,
            WorkerRelease::Ended {
                transaction_ordinal: Some(transaction_ordinal),
            },
        ) = (self.transaction_gc, release)
        {
            tracing::info!(
                run_id = self.run_id,
                worker_pid = pid,
                worker_slot = self.slot,
                transaction_ordinal,
                worker_rss_mb = rss,
                boundary = "orderly_end",
                "compiler worker RSS after transaction GC diagnostic"
            );
        }
        let count_limit = served >= self.rotate_after;
        let rotate = self.resources.settle_process(
            self.slot,
            rss,
            self.rss_ceiling_mb,
            count_limit,
            quiescent,
        );
        if rotate {
            tracing::info!(
                run_id = self.run_id,
                worker_slot = self.slot,
                worker_pid = pid,
                served,
                rotate_after = self.rotate_after,
                worker_rss_mb = rss,
                rss_ceiling_mb = self.rss_ceiling_mb,
                budget_mb = self.resources.memory_budget_mb,
                "replacing compiler worker"
            );
            if !count_limit && served < EARLY_REPLACEMENT_SERVED_THRESHOLD {
                *early_replacements += 1;
                tracing::warn!(
                    run_id = self.run_id,
                    served,
                    worker_rss_mb = rss,
                    rss_ceiling_mb = self.rss_ceiling_mb,
                    worker_slot = self.slot,
                    early_replacements = *early_replacements,
                    "memo loss: worker replaced for RSS after serving only a few requests"
                );
            }
        }
        rotate
    }
}

#[derive(Clone, Copy)]
enum WorkerRelease {
    // Only a serial worker issues an ordinal for joining process-wide
    // collection diagnostics to the acknowledged END.
    Ended { transaction_ordinal: Option<u64> },
    LaneRetired,
    Reaped(crate::CompilerProcessExit),
}

enum ConnectionOutcome {
    Released(WorkerRelease),
    Quarantine(WorkerAbortRetirement),
}

/// One write owner per accepted client. Bound a complete event, including
/// every header and payload, even when the client makes intermittent progress.
/// A failed partial frame has no boundary at which to deliver retirement.
pub(crate) struct ClientHandoff {
    window: Duration,
    partial: bool,
}

impl ClientHandoff {
    fn new(request_deadline: Duration) -> Self {
        Self {
            window: client_frame_window(request_deadline),
            partial: false,
        }
    }

    fn send(
        &mut self,
        stream: &mut UnixStream,
        exchange: Option<&Exchange>,
        deliver: impl FnOnce(
            &mut native_demand::ControlledWriter<'_, UnixStream>,
        ) -> Result<(), FrontendError>,
    ) -> Result<(), FrontendError> {
        if self.partial {
            return Err(FrontendError::Io(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "compiler client response framing lost",
            )));
        }
        let control = native_demand::NativeDemandControl::for_handoff(self.window, exchange)
            .map_err(FrontendError::Io)?;
        let mut writer = control.writer(stream).map_err(FrontendError::Io)?;
        let result = deliver(&mut writer);
        self.partial = result.is_err() && writer.wrote_bytes();
        result
    }
}

/// BEGIN through END or confirmed retirement. A one-shot job has one
/// request inside the same extent. Only the process owner can publish
/// memory, drain remaining transactions and replace the child.
#[allow(clippy::too_many_arguments)]
fn service_transaction(
    accepted: AwaitingBegin,
    worker: &mut impl WorkerTransport,
    worker_slot: usize,
    transaction_ordinal: Option<u64>,
    config: &DaemonConfig,
    run_id: &str,
    queue_wait: Duration,
    workload: CompileWorkload,
    grant: ExecutionGrant,
    request_deadline: Duration,
    served: &mut u64,
    followed_rotation: &mut bool,
) -> Result<ConnectionOutcome, FrontendError> {
    let DaemonEpoch(epoch) = accepted.epoch;
    let admission_id = accepted.admission_id;
    let transaction = matches!(accepted.job(), Job::Transaction(..));
    let compiler_workload = match workload {
        CompileWorkload::Foreground => "foreground",
        CompileWorkload::Preparation => "preparation",
    };
    tracing::info!(
        run_id,
        daemon_pid = std::process::id(),
        daemon_epoch = %hex(&epoch),
        worker_pid = worker.pid(),
        worker_slot, worker_lane=worker.lane(),
        admission_id = admission_id.get(),
        transaction_ordinal,
        compiler_workload,
        compiler_jobs = grant.jobs,
        compiler_capabilities = grant.capabilities,
        transaction,
        queue_ms = u64::try_from(queue_wait.as_millis()).unwrap_or(u64::MAX),
        phase = "compiler_queue",
        "compiler job dequeued"
    );
    let mut handoff = ClientHandoff::new(request_deadline);
    // The worker may consume BEGIN even if the call subsequently fails.
    // Only the worker owner can settle the transaction from this point.
    let (mut connection, mut client_requests) = match accepted.begin() {
        Job::Transaction(client, _) => (client, ClientRequests::Ordered),
        Job::Request(client, cwd, prepared) => {
            (client, ClientRequests::Single(Some((cwd, prepared))))
        }
    };
    let mut transaction_failed = worker
        .begin_transaction_while_connected(&connection, request_deadline, admission_id)
        .err();
    if transaction && transaction_failed.is_none() {
        transaction_failed = handoff
            .send(&mut connection, None, |writer| {
                write_worker_started(writer, &epoch, worker_slot, &worker.instance())
            })
            .err();
        if transaction_failed.is_none() {
            tracing::info!(run_id, daemon_epoch=%hex(&epoch),worker_pid=worker.pid(),worker_slot,worker_lane=worker.lane(),admission_id=admission_id.get(),"compiler transaction started");
        }
    }
    let mut one_shot_response = None;
    let mut request_ordinal = RequestOrdinal(0);
    let mut emitted_outputs = 0u64;
    while transaction_failed.is_none() {
        match client_requests.next_step(
            &mut connection,
            worker.stdout().as_fd(),
            workload,
            grant,
            request_deadline,
        ) {
            Ok(None) => break,
            Err(error) => {
                transaction_failed = Some(error);
                break;
            }
            Ok(Some(RequestStep {
                cwd,
                prepared: mut prepared_request,
                mut exchange,
            })) => {
                request_ordinal =
                    RequestOrdinal(request_ordinal.0.checked_add(1).ok_or_else(|| {
                        FrontendError::Daemon("compiler request ordinal exhausted".into())
                    })?);
                let correlation_started = Instant::now();
                let (compile_request, correlation_bytes) =
                    compile_request_correlation_with_bytes(&cwd, &prepared_request.request);
                let correlation_ns = elapsed_ns(correlation_started);
                let request_mode = prepared_request.request.mode();
                tracing::info!(
                    run_id,
                    %compile_request,
                    execution_layer = "request_preparation",
                    daemon_epoch = %hex(&epoch),
                    admission_id = admission_id.get(),
                    request_ordinal = request_ordinal.0,
                    phase = "compiler_request_preparation",
                    stage = "ingress_and_correlation",
                    ingress_argument_bytes = prepared_request.preparation.ingress_argument_bytes,
                    typed_decodes = prepared_request.preparation.typed_decodes,
                    cli_parses = prepared_request.preparation.cli_parses,
                    decode_ns = prepared_request.preparation.decode_ns,
                    grant_ns = prepared_request.preparation.grant_ns,
                    correlation_ns,
                    correlation_encoded_bytes = correlation_bytes,
                    "compiler request prepared"
                );
                let request_span = tracing::info_span!(
                    "compile_request",
                    run_id,
                    %compile_request,
                    execution_layer = "physical",
                    physical_execution = %format!("{}:{}:{}", hex(&epoch), admission_id.get(), request_ordinal.0),
                    request_mode = %request_mode,
                    admission_id = admission_id.get(),
                    compiler_workload,
                    compiler_jobs = grant.jobs,
                    compiler_capabilities = grant.capabilities,
                    request_ordinal = request_ordinal.0,
                    followed_rotation = *followed_rotation,
                    served = *served,
                    transaction,
                    worker = worker_slot, worker_lane=worker.lane(),
                    worker_pid = worker.pid(),
                    daemon_pid = std::process::id(),
                    daemon_epoch = %hex(&epoch),
                    transport = "daemon",
                );
                let _entered = request_span.enter();
                *followed_rotation = false;
                let started = Instant::now();
                tracing::info!(run_id, %compile_request, "compiler request started");
                tracing::debug!(run_id, %compile_request, source_root = %cwd.display(), "compiler request source");
                let response = match exchange.as_mut() {
                    Some(exchange) => worker.native_request_while_connected(
                        &connection,
                        &cwd,
                        &mut prepared_request.request,
                        request_deadline,
                        exchange,
                        &mut handoff,
                    ),
                    None => worker.request_while_connected(
                        &connection,
                        &cwd,
                        &mut prepared_request.request,
                        request_deadline,
                    ),
                };
                match response {
                    Ok(mut response) => {
                        *served += 1;
                        // Keep worker service separate from host-side parsing
                        // and trace formatting: the first duration stops when
                        // the complete worker response arrives.
                        let service_elapsed_ns = started.elapsed().as_nanos();
                        let worker_rss_mb = worker_rss_mb_logged(run_id, worker.pid());
                        tracing::info!(
                            run_id,
                            %compile_request,
                            elapsed_ns = u64::try_from(service_elapsed_ns).unwrap_or(u64::MAX),
                            elapsed_ms = u64::try_from(service_elapsed_ns / 1_000_000)
                                .unwrap_or(u64::MAX),
                            phase = "compiler_service",
                            exit_code = response.code,
                            worker_rss_mb,
                            stdout_bytes = response.stdout.len() as u64,
                            stderr_bytes = response.stderr.len() as u64,
                            transaction,
                            "compiler request finished"
                        );
                        let diagnostic_started = Instant::now();
                        let stderr_bytes = response.stderr.len() as u64;
                        log_compile_timing(run_id, &compile_request, &response.stderr);
                        response.stderr = diagnostic_stderr(&response.stderr);
                        let diagnostic_elapsed_ns = diagnostic_started.elapsed().as_nanos();
                        tracing::info!(
                            run_id,
                            %compile_request,
                            elapsed_ns = u64::try_from(diagnostic_elapsed_ns).unwrap_or(u64::MAX),
                            elapsed_ms = u64::try_from(diagnostic_elapsed_ns / 1_000_000)
                                .unwrap_or(u64::MAX),
                            stderr_bytes,
                            retained_stderr_bytes = response.stderr.len() as u64,
                            phase = "compiler_diagnostic_processing",
                            "compiler diagnostics processed"
                        );
                        if transaction {
                            let delivery =
                                handoff.send(&mut connection, exchange.as_ref(), |writer| {
                                    writer
                                        .write_all(&[TRANSACTION_OUTPUT])
                                        .map_err(FrontendError::Io)?;
                                    write_response_with_timing(
                                        writer,
                                        &response,
                                        run_id,
                                        &compile_request,
                                    )
                                });
                            if let Err(error) = delivery {
                                transaction_failed = Some(error);
                                break;
                            }
                            emitted_outputs += 1;
                        } else {
                            // The client may close and release its request inputs as
                            // soon as it receives this response. Keep it waiting
                            // until the worker finishes transaction cleanup.
                            one_shot_response =
                                Some((response, compile_request.clone(), request_span.clone()));
                        }
                    }
                    Err(error) => {
                        let elapsed_ms =
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                        if matches!(error, FrontendError::WorkerClientDisconnected) {
                            tracing::info!(
                                run_id,
                                %compile_request,
                                elapsed_ms,
                                phase = "compiler_service",
                                %error,
                                transaction,
                                "compiler request abandoned by client"
                            );
                        } else {
                            tracing::error!(
                                run_id,
                                %compile_request,
                                elapsed_ms,
                                phase = "compiler_service",
                                %error,
                                transaction,
                                "compiler request failed"
                            );
                        }
                        transaction_failed = Some(error);
                    }
                }
            }
        }
    }
    if transaction_failed.is_none() {
        transaction_failed = worker
            .end_transaction_while_connected(&connection, request_deadline)
            .err();
    }
    if let Some(error) = transaction_failed {
        if matches!(error, FrontendError::WorkerClientDisconnected) {
            tracing::info!(run_id, %error, transaction, "compiler transaction abandoned by client");
        } else {
            tracing::error!(run_id, %error, transaction, "compiler transaction failed");
        }
        // The accepted request(s) stay indeterminate; diagnostic bytes cannot
        // acknowledge END. Retire this worker before reporting that distinction.
        let retirement = worker.abort_transaction();
        if transaction || one_shot_response.is_none() {
            let terminal = DaemonTerminal {
                epoch,
                admission_id,
                worker_slot: worker_slot as u32,
                parsed_requests: request_ordinal.0,
                emitted_outputs,
                retirement: retirement.clone(),
                failure: match &error {
                    FrontendError::Io(source) => crate::endpoint::CompilerIoCause::from(source),
                    _ => crate::endpoint::CompilerIoCause {
                        raw_os_error: None,
                        kind: io::ErrorKind::Other,
                        message: error.to_string(),
                    },
                },
            };
            log_reject_failure(
                run_id,
                "transaction retirement",
                handoff.send(&mut connection, None, |writer| {
                    if !transaction {
                        writer
                            .write_all(DAEMON_FAILURE)
                            .map_err(FrontendError::Io)?;
                    }
                    write_retirement(writer, &terminal)
                }),
            );
        }
        let release = match retirement.worker {
            crate::CompilerWorkerRetirement::WaitUnconfirmed(_) => {
                return Ok(ConnectionOutcome::Quarantine(retirement));
            }
            crate::CompilerWorkerRetirement::LaneRetired(_) => WorkerRelease::LaneRetired,
            crate::CompilerWorkerRetirement::Reaped(status) => WorkerRelease::Reaped(status),
        };
        if let Some((response, _, _)) = &one_shot_response {
            let delivered = handoff.send(&mut connection, None, |writer| {
                write_unconfirmed_response(writer, response, &error.to_string())
            });
            log_reject_failure(run_id, "report with failed END evidence", delivered);
        }
        drop(connection);
        if !config.persistent {
            return Err(error);
        }
        return Ok(ConnectionOutcome::Released(release));
    }
    if transaction {
        log_reject_failure(
            run_id,
            "transaction accepted",
            handoff.send(&mut connection, None, |writer| {
                writer
                    .write_all(&[TRANSACTION_END_ACK])
                    .map_err(FrontendError::Io)
            }),
        );
    }
    if let Some((response, compile_request, request_span)) = one_shot_response {
        let _entered = request_span.enter();
        if let Err(error) = handoff.send(&mut connection, None, |writer| {
            write_response_with_timing(writer, &response, run_id, &compile_request)
        }) {
            tracing::debug!(run_id, %error, "compiler response delivery failed after cleanup");
        }
    }
    drop(connection);
    Ok(ConnectionOutcome::Released(WorkerRelease::Ended {
        transaction_ordinal,
    }))
}

fn validate_worker_footprint(workers: usize, budget_mb: u64) -> Result<(), FrontendError> {
    let footprint = (workers as u64).saturating_mul(WARM_WORKER_MB);
    if footprint > budget_mb {
        return Err(FrontendError::Daemon(format!(
            "configured compiler pool needs {footprint} MiB of retained worker capacity; actual admitted memory budget is {budget_mb} MiB"
        )));
    }
    Ok(())
}

enum ServicePreparation {
    NotAttempted,
    AttemptUnconfirmed,
    Completed,
}
impl ServicePreparation {
    fn acquire(
        &mut self,
        prepare: impl FnOnce() -> Result<PreparedWorker, FrontendError>,
    ) -> Result<PreparedWorker, FrontendError> {
        *self = Self::AttemptUnconfirmed;
        let prepared = prepare()?;
        *self = Self::Completed;
        Ok(prepared)
    }
    fn workers_retired(&self, slots: &[SlotRetirementOwner]) -> bool {
        match self {
            Self::NotAttempted => true,
            Self::AttemptUnconfirmed => false,
            Self::Completed => slots.iter().all(|slot| {
                slot.lock()
                    .map(|slot| slot.outstanding.is_empty())
                    .unwrap_or(false)
            }),
        }
    }
}

enum ServiceSocket {
    NotAttempted,
    Binding,
    Bound(OwnedSocket),
}
impl ServiceSocket {
    fn bind(&mut self, path: &Path) -> Result<&UnixListener, FrontendError> {
        *self = Self::Binding;
        let socket = OwnedSocket::bind(path)?;
        *self = Self::Bound(socket);
        match self {
            Self::Bound(socket) => Ok(&socket.listener),
            _ => unreachable!(),
        }
    }
    fn retire(self) -> (bool, Option<FrontendError>) {
        match self {
            Self::NotAttempted => (true, None),
            Self::Binding => (
                false,
                Some(FrontendError::Daemon(
                    "compiler socket acquisition remains unconfirmed".into(),
                )),
            ),
            Self::Bound(socket) => {
                let result = socket.retire();
                drop(socket);
                match result {
                    Ok(()) => (true, None),
                    Err(error) => (false, Some(error)),
                }
            }
        }
    }
}

pub(crate) fn serve(
    config: &DaemonConfig,
    owner: Option<std::sync::Arc<crate::frontend::OwnedServiceStartup>>,
    prepare: impl FnOnce() -> Result<PreparedWorker, FrontendError>,
) -> Result<u8, FrontendError> {
    let epoch = boot_epoch()?;
    let mut socket = ServiceSocket::NotAttempted;
    let mut preparation = ServicePreparation::NotAttempted;
    let mut retirement = Vec::new();
    let mut settlement = Vec::new();
    let result = (|| {
        if let Some(owner) = &owner {
            owner
                .send(crate::service::ServiceMessage::Boot { epoch })
                .map_err(FrontendError::Io)?;
        }
        let pool = AdmittedPool::admit(config, crate::resources::capacity())?;
        let prepared = preparation.acquire(prepare)?;
        serve_inner(
            config,
            pool,
            prepared,
            epoch,
            owner.as_ref(),
            &mut socket,
            &mut retirement,
        )
    })();
    let (socket_retired, socket_error) = socket.retire();
    if let Some(error) = socket_error {
        settlement.push(error);
    }
    let workers_retired = preparation.workers_retired(&retirement);
    let mut failures: Vec<String> = result
        .as_ref()
        .err()
        .map(ToString::to_string)
        .into_iter()
        .collect();
    failures.extend(settlement.iter().map(ToString::to_string));
    if let Some(owner) = &owner {
        if let Err(error) = owner.send(crate::service::ServiceMessage::Terminal {
            observation: crate::service::ServiceTerminal {
                epoch,
                workers_retired,
                socket_retired,
                failures,
            },
        }) {
            settlement.push(FrontendError::Io(error));
        }
    }
    if settlement.is_empty() {
        result
    } else {
        Err(FrontendError::OwnedService {
            action: result.map_err(Box::new),
            settlement,
            publication: vec![],
            service: vec![],
        })
    }
}
fn serve_inner(
    config: &DaemonConfig,
    pool: AdmittedPool,
    mut prepared: PreparedWorker,
    epoch: [u8; 32],
    owner: Option<&std::sync::Arc<crate::frontend::OwnedServiceStartup>>,
    owned_socket: &mut ServiceSocket,
    retirement: &mut Vec<SlotRetirementOwner>,
) -> Result<u8, FrontendError> {
    let producer = prepared.producer_identity()?;
    if let Some(parent) = config.socket.parent() {
        fs::create_dir_all(parent).map_err(FrontendError::Io)?;
    }
    let boot_stamp = config
        .watch_stamp
        .as_deref()
        .map(read_optional)
        .transpose()
        .map_err(FrontendError::Io)?;
    let listener = owned_socket.bind(&config.socket)?;
    if let Some(configuration) =
        crate::package_source::ConfiguredSource::from_environment().map_err(FrontendError::Io)?
    {
        let owner = owner.ok_or_else(|| {
            FrontendError::Daemon("configured compiler source requires actual service owner".into())
        })?;
        match configuration.acquire(epoch, owner.clone()) {
            Ok(source) => {
                owner
                    .send(crate::service::ServiceMessage::Acquisition {
                        outcome: source.acquisition_observation(),
                    })
                    .map_err(FrontendError::Io)?;
                prepared.service_source = Some(source);
            }
            Err(error) => {
                let observation = error.observation().clone();
                // The causal acquisition error survives carrier publication failure.
                if let Err(publication) = owner.send(crate::service::ServiceMessage::Acquisition {
                    outcome: observation,
                }) {
                    return Err(FrontendError::OwnedService {
                        action: Err(Box::new(FrontendError::Io(error.error))),
                        settlement: vec![],
                        publication: vec![publication],
                        service: vec![],
                    });
                }
                return Err(FrontendError::Io(error.error));
            }
        }
    } else if let Some(owner) = owner {
        owner
            .send(crate::service::ServiceMessage::Acquisition {
                outcome: crate::service::AcquisitionObservation::NotConfigured,
            })
            .map_err(FrontendError::Io)?;
    }
    retirement.extend(
        (0..pool.workers)
            .map(|_| std::sync::Arc::new(std::sync::Mutex::new(SlotRetirement::default()))),
    );
    serve_workers(
        config,
        &prepared,
        listener,
        &boot_stamp,
        &epoch,
        &producer,
        pool,
        retirement,
        owner.map(|o| o.as_ref()),
    )
}

/// One connection handed from the accept thread to a free worker slot. Only
/// the parts a slot's thread needs to keep servicing: the fence checks
/// (epoch, watched-stamp) and the initial binary decode already happened
/// on the accept thread, exactly as they did before pooling, so a rejection
/// never crosses into a worker thread.
enum Job {
    Transaction(UnixStream, Option<crate::CompilerWorkerLocation>),
    Request(UnixStream, std::path::PathBuf, PreparedRequest),
}

impl Job {
    fn client(&self) -> &UnixStream {
        match self {
            Job::Transaction(connection, _) | Job::Request(connection, ..) => connection,
        }
    }
}

/// A complete ACK transfers the job, its grants and responsibility for
/// settling the admission together. An empty lane handoff owns none of them.
struct PendingJob {
    queued_at: Instant,
    accepted: AwaitingBegin,
    permit: Option<AdmissionPermit>,
    resource_permit: ResourcePermit,
}

/// Until BEGIN, the client can release its inputs on proof that no worker
/// received this admission. Even a dropped queue must settle an issued ACK.
struct AwaitingBegin {
    epoch: DaemonEpoch,
    admission_id: AdmissionId,
    job: Option<Job>,
}

impl AwaitingBegin {
    fn new(job: Job, epoch: DaemonEpoch, admission_id: AdmissionId) -> Self {
        Self {
            job: Some(job),
            epoch,
            admission_id,
        }
    }

    fn cancelled(&self) -> bool {
        // A half-close withdraws either kind of queued job. The guard can
        // still prove no BEGIN without aborting a healthy worker.
        peer_disconnected(self.job().client())
    }

    fn job(&self) -> &Job {
        self.job.as_ref().expect("BEGIN consumes the admission")
    }

    fn begin(mut self) -> Job {
        self.job.take().expect("BEGIN consumes the admission")
    }
}

impl Drop for AwaitingBegin {
    fn drop(&mut self) {
        let Some(job) = &self.job else { return };
        let mut client = job.client();
        // The only preceding write was a nine-byte acceptance. Never wait
        // for a reader during queue destruction. A short or failed terminal
        // leaves the caller's input ownership unconfirmed.
        if let Err(error) = client.shutdown(Shutdown::Read) {
            tracing::debug!(admission_id=self.admission_id.get(), %error, "closing pre-BEGIN input failed");
        }
        let mut frame = [0; 49];
        frame[..8].copy_from_slice(DAEMON_FAILURE);
        frame[8] = TRANSACTION_UNSTARTED;
        frame[9..41].copy_from_slice(&self.epoch.0);
        frame[41..].copy_from_slice(&self.admission_id.get().to_le_bytes());
        let frame = match job {
            Job::Transaction(..) => &frame[8..],
            Job::Request(..) => &frame[..],
        };
        if let Err(error) = client
            .set_nonblocking(true)
            .and_then(|()| client.write_all(frame))
        {
            tracing::debug!(admission_id=self.admission_id.get(), %error, "pre-BEGIN failure delivery failed");
        }
    }
}

struct AdmissionPermit(std::sync::Arc<AtomicBool>);

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotOccupancy {
    Idle,
    Held(CompileWorkload),
    ForegroundWithPending,
}

/// Allocation is held from before ACCEPTED through transaction cleanup. The
/// existing worker pool owns its release, including failed acceptance and panic.
#[derive(Default)]
struct ResourceUsage {
    // Only the accept thread waits. Register a failed reservation under
    // the usage lock so a concurrent release cannot be missed.
    wake: Option<Arc<UnixStream>>,
    cpus: usize,
    preparation_cpus: usize,
    slots: Vec<SlotOccupancy>,
    processes: Vec<ProcessUsage>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ProcessState {
    #[default]
    Available,
    Draining,
    Quarantined,
    Released,
}

#[derive(Clone, Default)]
struct ProcessUsage {
    instance: Option<[u8; 32]>,
    state: ProcessState,
    rss_mb: u64,
    cpus: usize,
    preparation_cpus: usize,
}

impl ProcessUsage {
    fn alive(&self) -> bool {
        matches!(self.state, ProcessState::Available | ProcessState::Draining)
    }
}

/// A retiring process still owns its memory. Its replacement may remove
/// excess RSS, but no admission can spend that capacity before confirmed reap.
#[derive(Default)]
struct Footprint {
    charged_mb: u64,
    after_drain_mb: u64,
    growth_mb: u64,
}

impl ResourceUsage {
    fn notify_capacity(&mut self) {
        if let Some(wake) = self.wake.take() {
            // Nonblocking. A full socket already holds a wakeup.
            if let Err(error) = wake.as_ref().write_all(&[1]) {
                if error.kind() != io::ErrorKind::WouldBlock {
                    tracing::debug!(%error, "compiler capacity notification failed");
                }
            }
        }
    }

    #[cfg(test)]
    fn grant_count(&self, workload: Option<CompileWorkload>) -> usize {
        self.slots
            .iter()
            .map(|slot| match *slot {
                SlotOccupancy::Idle => 0,
                SlotOccupancy::Held(class) => {
                    usize::from(workload.is_none_or(|wanted| wanted == class))
                }
                SlotOccupancy::ForegroundWithPending => {
                    if workload == Some(CompileWorkload::Preparation) {
                        0
                    } else {
                        2
                    }
                }
            })
            .sum()
    }

    fn footprint(&self) -> Footprint {
        let mut total = Footprint::default();
        for process in &self.processes {
            if process.state == ProcessState::Released {
                continue;
            }
            let charge = process.rss_mb.max(WARM_WORKER_MB);
            total.charged_mb += charge;
            total.after_drain_mb += if process.state == ProcessState::Draining {
                WARM_WORKER_MB
            } else {
                charge
            };
            // A quarantined child's RSS cannot pay for a live sibling's
            // growth. Live headroom already excludes every resident page.
            if process.alive() {
                total.growth_mb += WARM_WORKER_MB.saturating_sub(process.rss_mb);
            }
        }
        total
    }
}

#[derive(Clone, Copy)]
enum CapacityWait {
    // Every change to occupancy or process availability signals a waiter.
    Pool,
    // Host quota can change without any worker event. One accept owner
    // rechecks it on the same interval as a single BUSY client.
    HostUntil(Instant),
}

enum AdmissionBlock {
    Busy(CapacityWait),
    Refuse(CapacityRefusal),
    Closed,
}

struct ResourceAdmission {
    usage: Mutex<ResourceUsage>,
    retire: AtomicBool,
    withdrawn: AtomicBool,
    lanes: usize,
    process_capabilities: usize,
    memory_budget_mb: u64,
    foreground_jobs: usize,
    preparation_jobs: usize,
}

struct ResourcePermit {
    owner: std::sync::Arc<ResourceAdmission>,
    workload: CompileWorkload,
    grant: ExecutionGrant,
    slot: usize,
    reserved_at: Instant,
    identity: Option<(DaemonEpoch, AdmissionId)>,
}

impl ResourcePermit {
    /// The last active transaction still holds its permit at this decision.
    /// Once admission stops, only another grant on this process can need a
    /// successor. Serial workers can have two grants on the same lane.
    fn successor_needed(&self) -> bool {
        if !self.owner.retire.load(Ordering::Acquire) {
            return true;
        }
        let usage = self.owner.usage.lock().unwrap_or_else(|p| p.into_inner());
        let lanes = self.owner.lanes;
        let first = self.slot / lanes * lanes;
        (first..first + lanes).any(|slot| match usage.slots[slot] {
            SlotOccupancy::Idle => false,
            SlotOccupancy::Held(_) => slot != self.slot,
            SlotOccupancy::ForegroundWithPending => true,
        })
    }
}

impl Drop for ResourcePermit {
    fn drop(&mut self) {
        let mut usage = self.owner.usage.lock().unwrap_or_else(|p| p.into_inner());
        // A cancelled pending send and a finished predecessor both leave
        // exactly one foreground grant in the slot.
        usage.slots[self.slot] = match usage.slots[self.slot] {
            SlotOccupancy::ForegroundWithPending => {
                SlotOccupancy::Held(CompileWorkload::Foreground)
            }
            SlotOccupancy::Held(_) => SlotOccupancy::Idle,
            SlotOccupancy::Idle => unreachable!("released an idle compiler slot"),
        };
        let process = self.slot / self.owner.lanes;
        let cpus = self.grant.capabilities as usize;
        usage.processes[process].cpus -= cpus;
        usage.cpus -= cpus;
        if self.workload == CompileWorkload::Preparation {
            usage.processes[process].preparation_cpus -= cpus;
            usage.preparation_cpus -= cpus;
        }
        usage.notify_capacity();
        drop(usage);
        if let Some((epoch, admission)) = self.identity {
            tracing::info!(
                daemon_epoch = %hex(&epoch.0),
                admission_id = admission.get(),
                worker_slot = self.slot / self.owner.lanes, worker_lane = self.slot % self.owner.lanes,
                compiler_workload = match self.workload {
                    CompileWorkload::Foreground => "foreground",
                    CompileWorkload::Preparation => "preparation",
                },
                compiler_jobs = self.grant.jobs,
                compiler_capabilities = self.grant.capabilities,
                elapsed_ns = self.reserved_at.elapsed().as_nanos() as u64,
                elapsed_ms = self.reserved_at.elapsed().as_millis() as u64,
                phase = "compiler_capacity_release",
                "compiler resources released"
            );
        }
    }
}

impl ResourceAdmission {
    #[cfg(test)]
    fn new(workers: usize, memory_budget_mb: u64) -> std::sync::Arc<Self> {
        Self::with_limits(workers, memory_budget_mb, 2, 4)
    }

    #[cfg(test)]
    fn with_limits(
        workers: usize,
        memory_budget_mb: u64,
        foreground_jobs: usize,
        preparation_jobs: usize,
    ) -> std::sync::Arc<Self> {
        Self::with_lanes(
            workers,
            1,
            usize::MAX,
            memory_budget_mb,
            foreground_jobs,
            preparation_jobs,
        )
    }

    fn with_lanes(
        workers: usize,
        lanes: usize,
        cpus: usize,
        memory_budget_mb: u64,
        foreground_jobs: usize,
        preparation_jobs: usize,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            retire: AtomicBool::new(false),
            withdrawn: AtomicBool::new(false),
            usage: Mutex::new(ResourceUsage {
                slots: vec![SlotOccupancy::Idle; workers * lanes],
                processes: vec![ProcessUsage::default(); workers],
                ..ResourceUsage::default()
            }),
            lanes,
            // Serial workers change their RTS grant per request. A shared
            // process has one fixed RTS pool for its entire lifetime.
            process_capabilities: if lanes == 1 {
                usize::MAX
            } else {
                cpus.min(foreground_jobs.saturating_mul(lanes).max(preparation_jobs))
            },
            memory_budget_mb,
            foreground_jobs,
            preparation_jobs,
        })
    }

    fn check_capacity(
        &self,
        usage: &ResourceUsage,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
    ) -> Result<(), AdmissionBlock> {
        // Quarantine can close the endpoint while the accept owner reads a
        // header or request body. Fence issuance under the same usage lock.
        if self.retire.load(Ordering::Acquire) {
            return Err(AdmissionBlock::Closed);
        }
        let live = usage
            .processes
            .iter()
            .filter(|process| process.alive())
            .count();
        if live == 0 {
            return Err(AdmissionBlock::Closed);
        }
        // More host CPUs cannot widen a shared worker's fixed RTS pool.
        // A second live process can still take preparation once it drains.
        let no_spare_capacity =
            live == 1 && (self.lanes == 1 || self.process_capabilities <= self.foreground_jobs);
        if workload == CompileWorkload::Preparation
            && (no_spare_capacity || capacity.cpus <= self.foreground_jobs)
        {
            return Err(AdmissionBlock::Refuse(
                CapacityRefusal::PreparationUnsupported,
            ));
        }
        let memory = usage.footprint();
        if memory.growth_mb > capacity.memory_mb || memory.after_drain_mb > self.memory_budget_mb {
            return Err(AdmissionBlock::Refuse(CapacityRefusal::MemoryUnavailable));
        }
        if memory.charged_mb > self.memory_budget_mb {
            return Err(AdmissionBlock::Busy(CapacityWait::Pool));
        }
        Ok(())
    }

    #[cfg(test)]
    fn refusal(
        &self,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
    ) -> Option<CapacityRefusal> {
        let usage = self.usage.lock().unwrap();
        match self.check_capacity(&usage, workload, capacity) {
            Err(AdmissionBlock::Refuse(reason)) => Some(reason),
            _ => None,
        }
    }

    #[cfg(test)]
    fn acquire_with_capacity(
        self: &std::sync::Arc<Self>,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
    ) -> Option<ResourcePermit> {
        self.acquire_with_affinity(workload, capacity, None)
    }

    #[cfg(test)]
    fn acquire_with_affinity(
        self: &std::sync::Arc<Self>,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
        hint: Option<&crate::CompilerWorkerLocation>,
    ) -> Option<ResourcePermit> {
        self.reserve(workload, capacity, hint).ok()
    }

    fn publish_process(&self, slot: usize, instance: [u8; 32], rss_mb: u64) {
        let mut usage = self.usage.lock().unwrap_or_else(|p| p.into_inner());
        let process = &mut usage.processes[slot];
        process.instance = Some(instance);
        process.rss_mb = rss_mb;
        process.state = ProcessState::Available;
        usage.notify_capacity();
    }

    fn retire_process(&self, slot: usize, state: ProcessState) {
        let mut usage = self.usage.lock().unwrap_or_else(|p| p.into_inner());
        let process = &mut usage.processes[slot];
        // Dropping a quarantined owner cannot establish a successful reap.
        if process.alive() {
            process.state = state;
            // A draining slot can still publish its successor. An unconfirmed
            // shared process retains its grants and closes the whole endpoint.
            if !process.alive() {
                if (state == ProcessState::Quarantined && self.lanes > 1)
                    || !usage.processes.iter().any(ProcessUsage::alive)
                {
                    self.retire.store(true, Ordering::Release);
                } else {
                    self.withdrawn.store(true, Ordering::Release);
                }
            }
            usage.notify_capacity();
        }
    }

    // Publish the process charge and its capacity decision together. An
    // explicit high ceiling can use slack in the pool, never strand it.
    // A sibling may be at the peak of an allocation. Stop new grants and
    // remeasure as the last transaction settles before discarding its memo.
    fn settle_process(
        &self,
        slot: usize,
        rss_mb: Option<u64>,
        ceiling_mb: u64,
        rotate: bool,
        quiescent: bool,
    ) -> bool {
        let mut usage = self.usage.lock().unwrap_or_else(|p| p.into_inner());
        let process = &mut usage.processes[slot];
        if let Some(rss) = rss_mb {
            process.rss_mb = rss;
        }
        if !quiescent && process.state == ProcessState::Draining {
            return rotate;
        }
        process.state = ProcessState::Available;
        let oversized = rss_mb.is_none_or(|rss| {
            rss > ceiling_mb
                || (rss > WARM_WORKER_MB
                    && usage.footprint().after_drain_mb > self.memory_budget_mb)
        });
        if rotate || oversized {
            usage.processes[slot].state = ProcessState::Draining;
        }
        // The settling lane still holds its grant. Its release wakes the
        // queue after publishing the final availability and memory charge.
        rotate || (oversized && quiescent)
    }

    fn reserve(
        self: &std::sync::Arc<Self>,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
        hint: Option<&crate::CompilerWorkerLocation>,
    ) -> Result<ResourcePermit, AdmissionBlock> {
        self.reserve_or_wait(workload, capacity, hint, None)
    }

    fn reserve_or_wait(
        self: &Arc<Self>,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
        hint: Option<&crate::CompilerWorkerLocation>,
        wake: Option<&Arc<UnixStream>>,
    ) -> Result<ResourcePermit, AdmissionBlock> {
        let mut usage = self.usage.lock().unwrap_or_else(|p| p.into_inner());
        let result = self
            .check_capacity(&usage, workload, capacity)
            .and_then(|()| self.assign(&mut usage, workload, capacity, hint));
        if let Some(wake) = wake {
            usage.wake = matches!(result, Err(AdmissionBlock::Busy(_))).then(|| Arc::clone(wake));
        }
        result
    }

    fn assign(
        self: &std::sync::Arc<Self>,
        usage: &mut ResourceUsage,
        workload: CompileWorkload,
        capacity: crate::resources::ResourceCapacity,
        hint: Option<&crate::CompilerWorkerLocation>,
    ) -> Result<ResourcePermit, AdmissionBlock> {
        let workers = usage.slots.len();
        // A drain can move the foreground reservation. Keep one available
        // stream for it, skipping lanes already occupied by preparation.
        // Occupancy itself bounds the queue, even across slot retirement.
        let reserved_slot = (0..workers)
            .find(|&slot| {
                usage.processes[slot / self.lanes].state == ProcessState::Available
                    && usage.slots[slot] != SlotOccupancy::Held(CompileWorkload::Preparation)
            })
            .ok_or(AdmissionBlock::Busy(CapacityWait::Pool))?;
        let foreground_cpus = capacity.cpus.min(self.foreground_jobs);
        let process_available = |slot: usize| {
            let process = &usage.processes[slot / self.lanes];
            if process.state != ProcessState::Available {
                return 0;
            }
            let free = self.process_capabilities.saturating_sub(process.cpus);
            if workload == CompileWorkload::Preparation
                && slot / self.lanes == reserved_slot / self.lanes
            {
                // Keep enough capabilities behind the reserved foreground
                // lane even when the host has surplus CPUs.
                free.min(
                    self.process_capabilities
                        .saturating_sub(foreground_cpus)
                        .saturating_sub(process.preparation_cpus),
                )
            } else {
                free
            }
        };
        let eligible = |slot| {
            (workload == CompileWorkload::Foreground || slot != reserved_slot)
                && process_available(slot) > 0
        };
        let preferred = hint.and_then(|hint| {
            let process = usize::try_from(hint.slot()).ok()?;
            (usage.processes.get(process)?.instance.as_ref() == Some(hint.instance()))
                .then_some(process)
        });
        let choose = |occupancy| {
            let eligible = |slot: &usize| eligible(*slot) && usage.slots[*slot] == occupancy;
            preferred
                .and_then(|p| (p * self.lanes..(p + 1) * self.lanes).find(eligible))
                .or_else(|| (0..workers).find(eligible))
        };
        // Always use a free lane. A shared process never pins pending work
        // behind a specific lane. Serial workers retain one pending foreground
        // grant across the pool, never behind preparation.
        // Retirement can change the live count during selection, so check
        // for an outstanding queue grant under the same lock as issuance.
        let (slot, occupancy) = if let Some(slot) = choose(SlotOccupancy::Idle) {
            (slot, SlotOccupancy::Held(workload))
        } else if workload == CompileWorkload::Foreground
            && self.lanes == 1
            && !usage.slots.contains(&SlotOccupancy::ForegroundWithPending)
        {
            (
                choose(SlotOccupancy::Held(CompileWorkload::Foreground))
                    .ok_or(AdmissionBlock::Busy(CapacityWait::Pool))?,
                SlotOccupancy::ForegroundWithPending,
            )
        } else {
            return Err(AdmissionBlock::Busy(CapacityWait::Pool));
        };
        let mut available = capacity
            .cpus
            .saturating_sub(usage.cpus)
            .min(process_available(slot));
        if workload == CompileWorkload::Preparation {
            // Accepted grants cannot change when another transaction finishes.
            // Keep preparation within its own budget even while a foreground
            // worker holds less than the full reserved foreground allowance.
            available = available.min(
                capacity
                    .cpus
                    .saturating_sub(foreground_cpus)
                    .saturating_sub(usage.preparation_cpus),
            );
        }
        let cpus = available.min(match workload {
            CompileWorkload::Foreground => self.foreground_jobs,
            CompileWorkload::Preparation => self.preparation_jobs,
        });
        if cpus == 0 {
            return Err(AdmissionBlock::Busy(CapacityWait::HostUntil(
                Instant::now() + BUSY_RETRY_DELAY,
            )));
        }
        let grant = ExecutionGrant {
            jobs: cpus as u32,
            capabilities: cpus as u32,
        };
        usage.slots[slot] = occupancy;
        let process = slot / self.lanes;
        usage.processes[process].cpus += cpus;
        usage.cpus += cpus;
        if workload == CompileWorkload::Preparation {
            usage.processes[process].preparation_cpus += cpus;
            usage.preparation_cpus += cpus;
        }
        Ok(ResourcePermit {
            owner: std::sync::Arc::clone(self),
            workload,
            grant,
            slot,
            reserved_at: Instant::now(),
            identity: None,
        })
    }
}

fn grant_worker_request(
    prepared: &mut PreparedRequest,
    workload: CompileWorkload,
    grant: ExecutionGrant,
) -> Result<(), crate::ProtocolError> {
    let started = Instant::now();
    if prepared.request.workload() != workload {
        return Err(crate::ProtocolError::InvalidExecutionGrant);
    }
    prepared.request.set_execution_grant(grant);
    prepared.preparation.grant_ns = elapsed_ns(started);
    Ok(())
}

struct QuarantinedSlot {
    worker: Worker,
    retirement: WorkerAbortRetirement,
    _resource_permit: Option<ResourcePermit>,
    _admission_permit: Option<AdmissionPermit>,
    prior: Option<Box<FrontendError>>,
}

struct RetainedAdmission {
    _resource_permit: ResourcePermit,
    _admission_permit: Option<AdmissionPermit>,
}

/// Failed daemon shutdown retains the actual child, namespace and grants.
/// Disposal retries exact retirement. Unconfirmed children and their enclosing
/// grants remain retained for this process's lifetime, never reused as capacity.
pub struct RetainedDaemonWorkers {
    workers: Vec<QuarantinedSlot>,
    admissions: Vec<RetainedAdmission>,
}

impl RetainedDaemonWorkers {
    fn new(workers: Vec<QuarantinedSlot>) -> Self {
        Self {
            workers,
            admissions: Vec::new(),
        }
    }

    fn retain_admission(
        &mut self,
        resource_permit: ResourcePermit,
        admission_permit: Option<AdmissionPermit>,
    ) {
        self.admissions.push(RetainedAdmission {
            _resource_permit: resource_permit,
            _admission_permit: admission_permit,
        });
    }
}

impl std::fmt::Debug for RetainedDaemonWorkers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(
                self.workers
                    .iter()
                    .map(|slot| (slot.worker.child.id(), &slot.retirement, &slot.prior)),
            )
            .finish()
    }
}

impl Drop for RetainedDaemonWorkers {
    fn drop(&mut self) {
        let mut unresolved = Vec::new();
        for mut owner in std::mem::take(&mut self.workers) {
            let observed = owner.worker.abort();
            if matches!(
                observed.worker,
                crate::CompilerWorkerRetirement::WaitUnconfirmed(_)
            ) {
                unresolved.push(owner);
            }
        }
        if !unresolved.is_empty() {
            let retained = Self {
                workers: unresolved,
                admissions: std::mem::take(&mut self.admissions),
            };
            tracing::warn!(workers = ?retained,
                "retaining unconfirmed compiler owners and grants for process lifetime");
            // Drop cannot return an unresolved owner. Preserve the same actual
            // children, scratch and permits rather than release live capacity.
            std::mem::forget(retained);
        }
    }
}

struct ResidentSlot {
    resources: std::sync::Arc<ResourceAdmission>,
    slot: usize,
}

impl ResidentSlot {
    fn quarantine(&mut self) {
        self.resources
            .retire_process(self.slot, ProcessState::Quarantined);
    }
}

impl Drop for ResidentSlot {
    fn drop(&mut self) {
        self.resources
            .retire_process(self.slot, ProcessState::Released);
    }
}

enum Admission {
    Continue,
    Closed,
}

// Dropping one group wakes all its idle lanes. Its supervisor can then
// finish when the last busy lane releases its rotation sender.
struct ProcessSenders {
    lanes: Vec<LaneSender>,
}

type LaneReceiver = mpsc::Receiver<mpsc::Receiver<PendingJob>>;
type ProcessReceivers = Vec<LaneReceiver>;

fn receive_accepted(lane: &LaneReceiver) -> Option<PendingJob> {
    // An empty handoff can disconnect when superseded or at shutdown.
    // Only closure of the lane itself ends the stream of accepted jobs.
    lane.iter().flatten().next()
}

struct LaneSender {
    queue: mpsc::SyncSender<mpsc::Receiver<PendingJob>>,
    vacant: Option<mpsc::SyncSender<PendingJob>>,
}

impl LaneSender {
    fn open() -> (Self, LaneReceiver) {
        let (queue, rx) = mpsc::sync_channel(1);
        (
            Self {
                queue,
                vacant: None,
            },
            rx,
        )
    }

    /// Check that the lane is still connected before acknowledging the job.
    /// A failed ACK can leave an empty handoff in the one-entry queue. Reuse
    /// it if still queued, or disconnect it if the lane already took it.
    fn reserve(&mut self) -> Option<(&mut Self, mpsc::SyncSender<PendingJob>)> {
        let (tx, rx) = mpsc::sync_channel(1);
        let vacant = self.vacant.take();
        let handoff = match self.queue.try_send(rx) {
            Ok(()) => tx,
            Err(mpsc::TrySendError::Full(_)) => vacant?,
            Err(mpsc::TrySendError::Disconnected(_)) => return None,
        };
        Some((self, handoff))
    }
}

// Only the accept thread can issue an admission. Both immediate and
// queued grants publish their identity before the lane may begin work.
struct JobDispatcher<'a> {
    senders: Vec<Option<ProcessSenders>>,
    resources: &'a Arc<ResourceAdmission>,
    ordinary_busy: Option<Arc<AtomicBool>>,
    epoch: DaemonEpoch,
    next: Option<AdmissionId>,
}

impl<'a> JobDispatcher<'a> {
    fn open(
        resources: &'a Arc<ResourceAdmission>,
        epoch: DaemonEpoch,
        persistent: bool,
    ) -> (Self, Vec<ProcessReceivers>) {
        let workers = resources
            .usage
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .processes
            .len();
        let (senders, receivers) = (0..workers)
            .map(|_| {
                let (lanes, receivers) = (0..resources.lanes).map(|_| LaneSender::open()).unzip();
                (Some(ProcessSenders { lanes }), receivers)
            })
            .unzip();
        (
            Self {
                senders,
                resources,
                epoch,
                ordinary_busy: (!persistent).then(|| Arc::new(AtomicBool::new(false))),
                next: Some(AdmissionId::FIRST),
            },
            receivers,
        )
    }

    fn close_withdrawn(&mut self) {
        // A single signal covers any number of permanent withdrawals.
        // Admission excludes them immediately under the same usage lock.
        if !self.resources.withdrawn.load(Ordering::Acquire) {
            return;
        }
        let usage = self
            .resources
            .usage
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let closed: Vec<_> = self
            .senders
            .iter_mut()
            .zip(&usage.processes)
            .filter(|(_, process)| !process.alive())
            .filter_map(|(group, _)| group.take())
            .collect();
        self.resources.withdrawn.store(false, Ordering::Release);
        drop(usage);
        // Queue teardown can release a permit and take the usage lock.
        drop(closed);
    }

    fn admit_now(
        &mut self,
        workload: CompileWorkload,
        job: Job,
        capacity: crate::resources::ResourceCapacity,
    ) -> Admission {
        let mut connection = job.client();
        let permit = if let Some(busy) = self.ordinary_busy.as_ref() {
            if busy
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                write_busy(&mut connection).ok();
                return Admission::Continue;
            }
            Some(AdmissionPermit(std::sync::Arc::clone(busy)))
        } else {
            None
        };
        let hint = match &job {
            Job::Transaction(_, hint) => hint.as_ref().filter(|hint| hint.epoch() == &self.epoch.0),
            Job::Request(..) => None,
        };
        let resource_permit = match self.resources.reserve(workload, capacity, hint) {
            Ok(permit) => permit,
            Err(AdmissionBlock::Refuse(reason)) => {
                connection
                    .write_all(&[CAPACITY_REFUSAL, reason.wire_tag()])
                    .ok();
                return Admission::Continue;
            }
            Err(AdmissionBlock::Closed) => {
                write_rejected(&mut connection, "compiler daemon stopping").ok();
                return Admission::Closed;
            }
            Err(AdmissionBlock::Busy(_)) => {
                if let Job::Request(_, cwd, prepared) = &job {
                    tracing::debug!(
                        compile_request = %compile_request_correlation(cwd, &prepared.request),
                        compiler_workload = match workload {
                            CompileWorkload::Foreground => "foreground",
                            CompileWorkload::Preparation => "preparation",
                        },
                        "compiler request waiting for capacity"
                    );
                }
                write_busy(&mut connection).ok();
                return Admission::Continue;
            }
        };
        self.deliver(job, permit, resource_permit)
    }

    fn deliver(
        &mut self,
        job: Job,
        permit: Option<AdmissionPermit>,
        mut resource_permit: ResourcePermit,
    ) -> Admission {
        let mut connection = job.client();
        let workload = resource_permit.workload;
        let worker_slot = resource_permit.slot / resource_permit.owner.lanes;
        let worker_lane = resource_permit.slot % resource_permit.owner.lanes;
        let epoch = self.epoch;
        let Some(admission_id) = self.next else {
            write_rejected(&mut connection, "compiler admission identity exhausted").ok();
            return Admission::Closed;
        };
        self.next = admission_id.successor();
        // Queue ownership includes the issued identity: receiver drop can release
        // an accepted permit before a worker ever observes the pending job.
        resource_permit.identity = Some((epoch, admission_id));
        tracing::info!(daemon_epoch = %hex(&epoch.0), admission_id = admission_id.get(),
        workload = ?workload, worker_slot, worker_lane,
        compiler_jobs = resource_permit.grant.jobs, compiler_capabilities = resource_permit.grant.capabilities,
        "compiler resources reserved");
        let queued_at = Instant::now();
        let Some((lane, handoff)) = self.senders[worker_slot]
            .as_mut()
            .and_then(|process| process.lanes[worker_lane].reserve())
        else {
            // A slot can disappear between reservation and delivery. Nothing
            // was accepted. Only the pool owner can decide the endpoint is lost.
            write_busy(&mut connection).ok();
            return Admission::Continue;
        };
        if connection
            .write_all(&[ACCEPTED])
            .and_then(|()| connection.write_all(&admission_id.get().to_le_bytes()))
            .and_then(|()| connection.flush())
            .is_ok()
        {
            // If the receiver retired during ACK, the returned job still
            // owns its terminal. Only accepted jobs take permits into the lane.
            drop(handoff.send(PendingJob {
                queued_at,
                accepted: AwaitingBegin::new(job, epoch, admission_id),
                permit,
                resource_permit,
            }));
        } else {
            lane.vacant = Some(handoff);
        }
        Admission::Continue
    }
}
// Bound open pre-admission sockets to eight simultaneous eight-actor
// cohorts. Overflow uses the existing unsubmitted BUSY response. Only
// transaction headers can wait here, never payload-bearing requests.
const MAX_WAITING_TRANSACTIONS: usize = 64;

struct WaitingTransaction {
    connection: UnixStream,
    hint: Option<crate::CompilerWorkerLocation>,
    since: Instant,
}

struct ForegroundQueue {
    pending: VecDeque<WaitingTransaction>,
    reader: UnixStream,
    wake: Arc<UnixStream>,
    blocked: Option<CapacityWait>,
}

impl ForegroundQueue {
    fn new() -> io::Result<Self> {
        let (reader, writer) = UnixStream::pair()?;
        writer.set_nonblocking(true)?;
        reader.set_nonblocking(true)?;
        Ok(Self {
            pending: VecDeque::new(),
            reader,
            wake: Arc::new(writer),
            blocked: None,
        })
    }

    fn push(&mut self, mut connection: UnixStream, hint: Option<crate::CompilerWorkerLocation>) {
        if self.pending.len() == MAX_WAITING_TRANSACTIONS {
            tracing::debug!(
                waiting = self.pending.len(),
                limit = MAX_WAITING_TRANSACTIONS,
                "compiler foreground queue full"
            );
            write_busy(&mut connection).ok();
            return;
        }
        self.pending.push_back(WaitingTransaction {
            connection,
            hint,
            since: Instant::now(),
        });
    }

    fn ready(&self, now: Instant) -> bool {
        !self.pending.is_empty()
            && match self.blocked {
                None => true,
                Some(CapacityWait::Pool) => false,
                Some(CapacityWait::HostUntil(at)) => now >= at,
            }
    }

    fn dispatch(
        &mut self,
        dispatcher: &mut JobDispatcher<'_>,
        capacity: crate::resources::ResourceCapacity,
    ) -> Admission {
        self.blocked = None;
        let Some(mut waiter) = self.pending.pop_front() else {
            return Admission::Continue;
        };
        let grant = dispatcher.resources.reserve_or_wait(
            CompileWorkload::Foreground,
            capacity,
            waiter.hint.as_ref(),
            Some(&self.wake),
        );
        let permit = match grant {
            Ok(permit) => permit,
            Err(AdmissionBlock::Busy(wait)) => {
                self.pending.push_front(waiter);
                self.blocked = Some(wait);
                return Admission::Continue;
            }
            Err(AdmissionBlock::Closed) => {
                self.pending.push_front(waiter);
                return Admission::Closed;
            }
            Err(AdmissionBlock::Refuse(reason)) => {
                waiter
                    .connection
                    .write_all(&[CAPACITY_REFUSAL, reason.wire_tag()])
                    .ok();
                return Admission::Continue;
            }
        };
        let mut connection = waiter.connection;
        // Cancellation before acceptance has no retirement to await.
        if peer_disconnected(&connection) {
            write_busy(&mut connection).ok();
            return Admission::Continue;
        }
        tracing::debug!(
            phase = "compiler_foreground_wait",
            elapsed_ns = elapsed_ns(waiter.since),
            waiting = self.pending.len(),
            "foreground capacity available"
        );
        dispatcher.deliver(Job::Transaction(connection, waiter.hint), None, permit)
    }

    fn reject_all(&mut self) {
        for mut waiter in self.pending.drain(..) {
            write_rejected(&mut waiter.connection, "compiler daemon stopping").ok();
        }
    }
}

#[cfg(test)]
fn accept_ready(
    listener: &UnixListener,
    retire: &AtomicBool,
    retirement_check_ms: u16,
) -> io::Result<Option<UnixStream>> {
    accept_or_wake(listener, retire, retirement_check_ms, None)
}

/// Wait in one place for new clients, available grants and cancellations.
/// Retirement without a client still needs a bounded wake.
fn accept_or_wake(
    listener: &UnixListener,
    retire: &AtomicBool,
    retirement_check_ms: u16,
    queue: Option<&mut ForegroundQueue>,
) -> io::Result<Option<UnixStream>> {
    let mut descriptors = [libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }; MAX_WAITING_TRANSACTIONS + 2];
    let mut count = 1;
    if let Some(queue) = queue.as_ref() {
        descriptors[1].fd = queue.reader.as_raw_fd();
        for (target, waiter) in descriptors[2..].iter_mut().zip(&queue.pending) {
            *target = hangup_descriptor(&waiter.connection);
        }
        count += 1 + queue.pending.len();
    }
    // SAFETY: the listener and queue retain every fd throughout poll.
    // Queue insertion bounds the initialized prefix to the array size.
    let ready = unsafe {
        libc::poll(
            descriptors.as_mut_ptr(),
            count as libc::nfds_t,
            retirement_check_ms.into(),
        )
    };
    if ready < 0 {
        let error = io::Error::last_os_error();
        return match error.kind() {
            io::ErrorKind::Interrupted => Ok(None),
            _ => Err(error),
        };
    }
    if ready == 0 || retire.load(Ordering::Acquire) {
        return Ok(None);
    }
    if let Some(queue) = queue {
        if descriptors[1].revents != 0 {
            // One notification consumes the sole registered waiter.
            queue.reader.read_exact(&mut [0])?;
            queue.blocked = None;
        }
        let mut clients = descriptors[2..count].iter();
        queue.pending.retain_mut(|waiter| {
            if clients.next().expect("one descriptor per waiter").revents == 0 {
                return true;
            }
            write_busy(&mut waiter.connection).ok();
            false
        });
        if queue.pending.is_empty() {
            queue.blocked = None;
        } else if queue.ready(Instant::now()) {
            // Give older transactions first use of capacity that became
            // available alongside a new connection.
            return Ok(None);
        }
    }
    let descriptor = &descriptors[0];
    if descriptor.revents == 0 {
        return Ok(None);
    }
    if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Err(listener.take_error()?.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "compiler listener closed")
        }));
    }
    match listener.accept() {
        Ok((connection, _)) => Ok(Some(connection)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// One accept thread handles fences and PREFLIGHT/STOP for both ordinary and
/// persistent modes. It reserves capacity with a nonblocking send, then
/// acknowledges acceptance before the worker may start. Shared workers
/// keep a bounded FIFO of foreground headers before reservation. Serial
/// persistent workers can accept one pending job with its grant.
///
/// A persistent slot replaces a rotated worker in place. An ordinary slot
/// signals retirement to the accept thread when its worker reaches a bound.
///
/// STOP and a watched-stamp change are handled the same way: the accept
/// thread stops accepting and drops the sender. Accepted jobs finish or are
/// skipped if their clients disconnected; then the endpoint drains its
/// unaccepted backlog.
#[allow(clippy::too_many_arguments)]
fn serve_workers(
    config: &DaemonConfig,
    prepared: &PreparedWorker,
    listener: &UnixListener,
    boot_stamp: &Option<Option<Vec<u8>>>,
    epoch: &[u8; 32],
    producer: &[u8; 32],
    pool: AdmittedPool,
    retirement: &[SlotRetirementOwner],
    owner: Option<&crate::frontend::OwnedServiceStartup>,
) -> Result<u8, FrontendError> {
    let rotate_after = config.rotate_after.unwrap_or(DEFAULT_ROTATE_AFTER);
    let AdmittedPool {
        workers: worker_count,
        rss_ceiling_mb,
        capacity,
        resources,
    } = pool;
    let budget_mb = resources.memory_budget_mb;
    let request_deadline = config
        .request_deadline_secs
        .map(|seconds| Duration::from_secs(seconds.get()))
        .unwrap_or(DEFAULT_REQUEST_DEADLINE);
    let executable = std::env::current_exe().map_err(FrontendError::Io)?;
    let run_id = config.run_id.as_deref().unwrap_or("standalone");
    if config.persistent && rss_ceiling_mb < WARM_WORKER_MB {
        tracing::warn!(
            run_id,
            budget_mb,
            workers = worker_count,
            rss_ceiling_mb,
            warm_worker_mb = WARM_WORKER_MB,
            explicit_workers = config.workers.is_some(),
            "worker sizing cannot keep a worker warm: rss_ceiling_mb is below warm_worker_mb, \
             so a worker rotates before it stays warm"
        );
    }

    let boot_deadline = owner.map_or_else(|| Instant::now() + IO_TIMEOUT, |owner| owner.deadline);
    let consumed_worker = prepared.consumed_worker_identity();
    listener.set_nonblocking(true).map_err(FrontendError::Io)?;
    // Preparation preserves one live foreground lane.
    let lanes = resources.lanes;
    let mut foreground = (config.persistent && lanes > 1)
        .then(ForegroundQueue::new)
        .transpose()
        .map_err(FrontendError::Io)?;
    let (mut dispatcher, job_rxs) =
        JobDispatcher::open(&resources, DaemonEpoch(*epoch), config.persistent);
    let retire = &resources.retire;
    std::thread::scope(|scope| -> Result<u8, FrontendError> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let mut slots = Vec::with_capacity(worker_count);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        for (slot, (retirement, receivers)) in retirement.iter().zip(job_rxs).enumerate() {
            let ready_tx = ready_tx.clone();
            let resources = std::sync::Arc::clone(&resources);
            let dispatch = dispatch.clone();
            let retirement = retirement.clone();
            slots.push(scope.spawn(move || -> Result<Option<QuarantinedSlot>, FrontendError> {
                let _dispatch = tracing::dispatcher::set_default(&dispatch);
                let mut resident = ResidentSlot { resources: std::sync::Arc::clone(&resources), slot };
                if lanes > 1 {
                    return serve_shared(
                        config, prepared, run_id, epoch, slot, rotate_after, rss_ceiling_mb,
                        request_deadline, retirement, Some(boot_deadline),
                        &resources, ready_tx, receivers, &mut resident,
                    );
                }
                let Some(job_rx) = receivers.into_iter().next() else {
                    return Err(FrontendError::Daemon("compiler slot has no lane".into()));
                };
                let mut worker=Worker::spawn_in_slot(prepared,epoch,slot,Some(retirement),Some(boot_deadline))?;
                let policy = ProcessPolicy { transaction_gc: TransactionGc::configured(), resources: &resources, slot, run_id, rotate_after, rss_ceiling_mb };
                policy.boot(&worker);
                tracing::info!(
                    run_id,
                    daemon_pid = std::process::id(),
                    daemon_epoch = %hex(epoch),
                    worker_pid = worker.child.id(),
                    worker_slot = slot,
                    lanes,
                    "compiler worker ready"
                );
                ready_tx.send(worker.package_boot.clone()).ok();
                drop(ready_tx);
                let mut served = 0u64;
                // The first request this slot ever serves is cold, exactly
                // like a freshly rotated single-worker daemon.
                let mut followed_rotation = true;
                // Counts this slot's RSS-driven replacements that lost a
                // fresh worker's memo before it warmed up.
                let mut early_replacements = 0u64;
                let mut transaction_ordinal = 0u64;
                while let Some(pending) = receive_accepted(&job_rx) {
                    let _permit = pending.permit;
                    let resource_permit = pending.resource_permit;
                    let workload = resource_permit.workload;
                    let grant = resource_permit.grant;
                    let accepted = pending.accepted;
                    // This admission remains independent of any incarnation
                    // until BEGIN. Never retry once handed to the worker.
                    let ready = if worker.is_running() {
                        Ok(())
                    } else {
                        if accepted.cancelled() {
                            continue;
                        }
                        transaction_ordinal = 0;
                        policy.resources.retire_process(slot, ProcessState::Draining);
                        worker.replace_serial(&policy, prepared, &mut served, &mut followed_rotation)
                    };
                    if ready.is_ok() && accepted.cancelled() {
                        continue;
                    }
                    let prior_worker_instance = worker.instance;
                    transaction_ordinal += 1;
                    let outcome = ready.and_then(|()| service_transaction(
                        accepted,
                        &mut worker,
                        slot,
                        Some(transaction_ordinal),
                        config,
                        run_id,
                        pending.queued_at.elapsed(),
                        workload,
                        grant,
                        request_deadline,
                        &mut served,
                        &mut followed_rotation,
                    ));
                    let outcome = match outcome {
                        Ok(ConnectionOutcome::Released(release)) if !resource_permit.successor_needed() => {
                            if let WorkerRelease::Reaped(status) = release {
                                return worker.discard_reaped(status).map(|()| None);
                            }
                            break;
                        }
                        Ok(ConnectionOutcome::Released(release)) => worker.settle_serial(
                            &policy, prepared, config.persistent, release, &mut served, &mut followed_rotation, &mut early_replacements,
                        ),
                        Err(error) => Err(error),
                        Ok(ConnectionOutcome::Quarantine(retirement)) => {
                            resident.quarantine();
                            drop(job_rx);
                            return Ok(Some(QuarantinedSlot {
                                worker, retirement, _resource_permit: Some(resource_permit),
                                _admission_permit: _permit, prior: None,
                            }));
                        }
                    };
                    if worker.instance != prior_worker_instance {
                        transaction_ordinal = 0;
                    }
                    match outcome {
                        Ok(std::ops::ControlFlow::Continue(())) => drop(resource_permit),
                        Ok(std::ops::ControlFlow::Break(())) => {
                            retire.store(true, Ordering::Release);
                            break;
                        }
                        Err(mut error) => {
                            if let FrontendError::UnconfirmedWorkers { retained, .. } = &mut error {
                                // The replacement, not this reaped old Worker,
                                // owns uncertain retirement. Preserve the exact
                                // enclosing acceptance with that returned owner.
                                resident.quarantine();
                                retained.retain_admission(resource_permit, _permit);
                                drop(job_rx);
                                return Err(error);
                            }
                            // The worker itself could not be replaced (e.g. the
                            // replacement process failed to spawn). This slot
                            // cannot keep serving; the remaining slots keep the
                            // daemon alive at reduced capacity rather than
                            // taking the whole endpoint down over one slot.
                            tracing::error!(run_id, slot, %error, "compiler worker slot failed and is retiring");
                            let retirement = worker.abort();
                            if matches!(&retirement.worker, crate::endpoint::CompilerWorkerRetirement::WaitUnconfirmed(_)) {
                                resident.quarantine();
                                drop(job_rx);
                                return Ok(Some(QuarantinedSlot {
                                    worker, retirement, _resource_permit: Some(resource_permit),
                                    _admission_permit: _permit, prior: Some(Box::new(error)),
                                }));
                            }
                            return Err(error);
                        }
                    }
                }
                if let Err(error)=worker.shutdown_confirmed() {
                    let retirement=worker.abort();
                    if matches!(&retirement.worker,crate::CompilerWorkerRetirement::WaitUnconfirmed(_)) {
                        resident.quarantine();
                        return Ok(Some(QuarantinedSlot {worker,retirement,_resource_permit:None,_admission_permit:None,prior:Some(Box::new(error))}));
                    }
                    return Err(error);
                }
                Ok(None)
            }));
        }
        drop(ready_tx);

        let startup = (|| -> Result<_, FrontendError> {
            let mut boot_receipts = Vec::with_capacity(worker_count);
            for started in 0..worker_count {
                let receipt = ready_rx
                    .recv_timeout(boot_deadline.saturating_duration_since(Instant::now()))
                    .map_err(|error| {
                        FrontendError::Daemon(format!(
                            "only {started} of {worker_count} compiler workers started: {error}"
                        ))
                    })?;
                boot_receipts.push(receipt);
            }
            let association = prepared
                .service_source
                .as_ref()
                .map(|source| source.association(&boot_receipts))
                .transpose()
                .map_err(FrontendError::Io)?;
            if let Some(owner) = owner {
                let identity = crate::CompilerIdentity::daemon(*producer, consumed_worker, *epoch);
                owner
                    .send(crate::service::ServiceMessage::Ready {
                        endpoint: identity.to_hex(),
                    })
                    .map_err(FrontendError::Io)?;
            }
            Ok(association)
        })();
        let service_association = match startup {
            Ok(association) => association,
            Err(error) => {
                drop(dispatcher);
                return collect_slot_retirement(
                    Err(error),
                    slots.into_iter().map(|slot| slot.join()),
                );
            }
        };
        tracing::info!(
            run_id,
            version = env!("CARGO_PKG_VERSION"),
            executable = %executable.display(),
            worker_path = %prepared.selection().display(),
            producer = %hex(producer),
            daemon_pid = std::process::id(),
            daemon_epoch = %hex(epoch),
            socket = %config.socket.display(),
            available_mb = capacity.available_mb.unwrap_or(0),
            available_cpus = capacity.cpus,
            headroom_mb = crate::resources::HOST_HEADROOM_MB,
            budget_mb,
            workers = worker_count,
            lanes = resources.lanes,
            rss_ceiling_mb,
            warm_worker_mb = WARM_WORKER_MB,
            detailed_log = %config
                .log_path
                .as_deref()
                .unwrap_or_else(|| Path::new("disabled"))
                .display(),
            "compiler daemon ready"
        );
        let outcome: Result<(), FrontendError> = 'accept: loop {
            if retire.load(Ordering::Acquire) {
                break 'accept Ok(());
            }
            dispatcher.close_withdrawn();
            if let Some(queue) = foreground.as_mut().filter(|q| q.ready(Instant::now())) {
                // A deployment can change between decoding a header and
                // the first available grant. Fence the actual admission.
                match stamp_changed(config, boot_stamp) {
                    Ok(false) => {}
                    Ok(true) => break 'accept Ok(()),
                    Err(error) => break 'accept Err(error),
                }
                if matches!(
                    queue.dispatch(&mut dispatcher, crate::resources::capacity()),
                    Admission::Closed
                ) {
                    break 'accept Ok(());
                }
                continue;
            }
            let mut connection = match accept_or_wake(listener, retire, 10, foreground.as_mut()) {
                Ok(Some(connection)) => connection,
                Ok(None) => continue,
                Err(error) => break 'accept Err(FrontendError::Io(error)),
            };
            let mut incoming = TransactionReader::ingress(&mut connection, request_deadline);
            if incoming
                .stream
                .set_read_timeout(Some(IO_TIMEOUT))
                .and_then(|()| {
                    incoming
                        .stream
                        .set_write_timeout(Some(crate::endpoint::DIRECT_CLOSE_TIMEOUT))
                })
                .is_err()
            {
                continue;
            }
            let mut kind = [0u8; 8];
            if incoming.read_exact(&mut kind).is_err() {
                continue;
            }
            if &kind == PREFLIGHT {
                match stamp_changed(config, boot_stamp) {
                    Ok(false) => {}
                    Ok(true) => break 'accept Ok(()),
                    Err(error) => break 'accept Err(error),
                }
                if retire.load(Ordering::Acquire) {
                    break 'accept Ok(());
                }
                let mut response = Vec::with_capacity(104);
                response.extend_from_slice(PREFLIGHT_RESPONSE);
                response.extend_from_slice(producer);
                response.extend_from_slice(&consumed_worker);
                response.extend_from_slice(epoch);
                crate::CompilerPackageSourceAssociation::write_optional(
                    service_association.as_ref(),
                    &mut response,
                )
                .expect("Vec writes cannot fail");
                log_reject_failure(
                    run_id,
                    "preflight response",
                    ClientHandoff::new(request_deadline).send(&mut connection, None, |writer| {
                        writer.write_all(&response).map_err(FrontendError::Io)
                    }),
                );
                continue;
            }
            if &kind == STOP || &kind == STOP_EPOCH {
                if &kind == STOP_EPOCH {
                    let expected = match read_exact_or_crash(&mut incoming, 32) {
                        Ok(expected) => expected,
                        Err(_) => continue,
                    };
                    if expected != *epoch {
                        log_reject_failure(
                            run_id,
                            "stale epoch (STOP)",
                            write_rejected(&mut connection, "daemon boot epoch changed"),
                        );
                        continue;
                    }
                }
                // A client may immediately release its last active transaction
                // once it receives the acknowledgement.
                retire.store(true, Ordering::Release);
                if let Some(owner) = owner {
                    if let Err(error) = owner.send(crate::service::ServiceMessage::StopRequested) {
                        break 'accept Err(FrontendError::Io(error));
                    }
                }
                tracing::info!(run_id, "compiler daemon stopping on request");
                log_send_failure(run_id, "stop ack", connection.write_all(&[STOP_ACK]));
                log_send_failure(run_id, "stop ack flush", connection.flush());
                break 'accept Ok(());
            }
            if &kind == TRANSACTION {
                let expected_epoch = match read_exact_or_crash(&mut incoming, 32) {
                    Ok(bytes) => bytes,
                    Err(_) => continue,
                };
                if expected_epoch != *epoch {
                    log_reject_failure(
                        run_id,
                        "stale epoch (transaction)",
                        write_rejected(&mut connection, "daemon boot epoch changed"),
                    );
                    continue;
                }
                match stamp_changed(config, boot_stamp) {
                    Ok(false) => {}
                    Ok(true) => {
                        log_reject_failure(
                            run_id,
                            "deployment changed (transaction)",
                            write_rejected(&mut connection, "watched deployment changed"),
                        );
                        break 'accept Ok(());
                    }
                    Err(error) => {
                        log_reject_failure(
                            run_id,
                            "daemon stopping (transaction)",
                            write_rejected(&mut connection, "daemon stopping"),
                        );
                        break 'accept Err(error);
                    }
                }
                let workload = match read_exact_or_crash(&mut incoming, 1)
                    .ok()
                    .and_then(|bytes| CompileWorkload::from_wire(bytes[0]).ok())
                {
                    Some(workload) => workload,
                    None => {
                        write_rejected(&mut connection, "invalid compiler workload").ok();
                        continue;
                    }
                };
                let hint = match read_exact_or_crash(&mut incoming, 1)
                    .ok()
                    .map(|bytes| bytes[0])
                {
                    Some(0) => None,
                    Some(1) => match read_u32(&mut incoming).and_then(|slot| {
                        let instance = read_exact_or_crash(&mut incoming, 32)?
                            .try_into()
                            .expect("fixed instance width");
                        Ok(crate::CompilerWorkerLocation::started(
                            *epoch, slot, instance,
                        ))
                    }) {
                        Ok(hint) => Some(hint),
                        Err(_) => {
                            write_rejected(&mut connection, "invalid worker affinity hint").ok();
                            continue;
                        }
                    },
                    _ => {
                        write_rejected(&mut connection, "invalid worker affinity hint").ok();
                        continue;
                    }
                };
                if workload == CompileWorkload::Foreground {
                    if let Some(queue) = foreground.as_mut() {
                        queue.push(connection, hint);
                        continue;
                    }
                }
                if matches!(
                    dispatcher.admit_now(
                        workload,
                        Job::Transaction(connection, hint),
                        crate::resources::capacity()
                    ),
                    Admission::Closed
                ) {
                    break 'accept Ok(());
                }
                continue;
            }
            if &kind != REQUEST {
                continue;
            }
            let expected_epoch = match read_exact_or_crash(&mut incoming, 32) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            if expected_epoch != *epoch {
                tracing::warn!(run_id, "rejected compiler request for stale daemon epoch");
                log_reject_failure(
                    run_id,
                    "stale epoch (request)",
                    write_rejected(&mut connection, "daemon boot epoch changed"),
                );
                continue;
            }
            let (cwd, payload) = match read_request(&mut incoming) {
                Ok(request) => request,
                Err(_) => {
                    tracing::warn!(run_id, "rejected malformed compiler request");
                    log_reject_failure(
                        run_id,
                        "malformed request",
                        write_rejected(&mut connection, "invalid compiler request"),
                    );
                    continue;
                }
            };
            let prepared_request = match prepare_worker_request(payload) {
                Ok(prepared) => prepared,
                Err(_) => {
                    tracing::warn!(run_id, "rejected invalid typed compiler request");
                    log_reject_failure(
                        run_id,
                        "invalid typed request",
                        write_rejected(&mut connection, "invalid typed worker request"),
                    );
                    continue;
                }
            };
            // The second stamp check is the acceptance fence. If it passes,
            // the acknowledgement is flushed before work begins; every later
            // transport failure is therefore indeterminate and never replayed.
            match stamp_changed(config, boot_stamp) {
                Ok(false) => {}
                Ok(true) => {
                    log_reject_failure(
                        run_id,
                        "deployment changed (request)",
                        write_rejected(&mut connection, "watched deployment changed"),
                    );
                    break 'accept Ok(());
                }
                Err(error) => {
                    log_reject_failure(
                        run_id,
                        "daemon stopping (request)",
                        write_rejected(&mut connection, "daemon stopping"),
                    );
                    break 'accept Err(error);
                }
            }
            // Payload-bearing requests cannot bypass an older foreground
            // transaction, and their complete frames are never retained.
            if prepared_request.request.workload() == CompileWorkload::Foreground
                && foreground.as_ref().is_some_and(|q| !q.pending.is_empty())
            {
                write_busy(&mut connection).ok();
                continue;
            }
            if matches!(
                dispatcher.admit_now(
                    prepared_request.request.workload(),
                    Job::Request(connection, cwd, prepared_request),
                    crate::resources::capacity()
                ),
                Admission::Closed
            ) {
                break 'accept Ok(());
            }
        };

        // Deployment changes and accept failures drain the same grants as STOP.
        retire.store(true, Ordering::Release);
        if let Some(queue) = foreground.as_mut() {
            queue.reject_all();
        }
        // Accepted jobs finish before the listener backlog is drained.
        drop(dispatcher);
        collect_slot_retirement(outcome, slots.into_iter().map(|slot| slot.join()))
    })
}

impl ClientRequests {
    fn next_step(
        &mut self,
        client: &mut UnixStream,
        worker: BorrowedFd<'_>,
        workload: CompileWorkload,
        grant: ExecutionGrant,
        request_deadline: Duration,
    ) -> Result<Option<RequestStep>, FrontendError> {
        let (cwd, mut prepared, exchange) = match self {
            Self::Single(request) => match request.take() {
                Some((cwd, prepared)) => (cwd, prepared, None),
                None => return Ok(None),
            },
            Self::Ordered => {
                // Host work can outlast a transfer. Keep the idle deadline
                // through the command byte and bound the whole frame thereafter.
                let mut input = ClientInput {
                    client,
                    worker,
                    deadline: Instant::now() + IO_TIMEOUT,
                };
                let mut command = [0u8; 1];
                input
                    .read_exact(&mut command)
                    .map_err(|error| match error.kind() {
                        io::ErrorKind::UnexpectedEof => FrontendError::WorkerClientDisconnected,
                        _ => FrontendError::Io(error),
                    })?;
                input.deadline = Instant::now() + client_frame_window(request_deadline);
                let exchange = match command[0] {
                    TRANSACTION_END => return Ok(None),
                    TRANSACTION_REQUEST => None,
                    native_demand::REQUEST => {
                        let exchange = Exchange::read(&mut input).map_err(FrontendError::Io)?;
                        input.deadline = input.deadline.min(
                            exchange
                                .control(None)
                                .instant()
                                .map_err(FrontendError::Io)?,
                        );
                        Some(exchange)
                    }
                    other => {
                        return Err(FrontendError::Daemon(format!(
                            "unknown compiler transaction command {other}"
                        )))
                    }
                };
                let (cwd, payload) = read_request(&mut input)?;
                (cwd, prepare_worker_request(payload)?, exchange)
            }
        };
        grant_worker_request(&mut prepared, workload, grant)?;
        Ok(Some(RequestStep {
            cwd,
            prepared,
            exchange,
        }))
    }
}

/// The daemon owns every transport. Give the child only its ends of the
/// socket pairs, leaving stdin/stdout for cancellation and package boot.
struct LaneChannels {
    rearm: UnixListener,
    child: Vec<UnixStream>,
    capabilities: usize,
}
impl LaneChannels {
    /// The control pipe is private to this process. The worker reports the
    /// installed streams and its live RTS capability count before
    /// this pipe can carry any cancellation acknowledgements.
    fn confirm_boot(&self, control: &mut ChildStdout, deadline: Instant) -> io::Result<()> {
        let mut frame = [0; 16];
        crate::process::read_exact_until(control, &mut frame, deadline, || false)?;
        if &frame[..8] != b"TPLANE05" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid shared compiler boot header",
            ));
        }
        let lanes = u32::from_le_bytes(frame[8..12].try_into().unwrap()) as usize;
        let capabilities = u32::from_le_bytes(frame[12..].try_into().unwrap()) as usize;
        if lanes != self.child.len() || capabilities != self.capabilities {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!(
                "shared compiler boot reported {lanes} lanes and {capabilities} capabilities, expected {} lanes and {} capabilities",
                self.child.len(), self.capabilities
            )));
        }
        Ok(())
    }

    fn install(&self, command: &mut std::process::Command) {
        use std::os::unix::process::CommandExt;
        let mut fds: Vec<_> = self.child.iter().map(AsRawFd::as_raw_fd).collect();
        command
            .arg("--worker-loop-v5")
            .env(
                "TIDEPOOL_WORKER_REARM_FD",
                self.rearm.as_raw_fd().to_string(),
            )
            .env(
                "TIDEPOOL_WORKER_FDS",
                fds.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            )
            // A single busy lane can consume its local 4 MiB while most
            // capabilities are idle. Let it draw 1 MiB chunks from the
            // same total nursery before triggering a process-wide GC.
            .args([
                "+RTS",
                &format!("-N{}", self.capabilities),
                "-A4m",
                "-n1m",
                "-RTS",
            ]);
        fds.push(self.rearm.as_raw_fd());
        // SAFETY: sockets stay live until spawn returns. After fork only
        // clear close-on-exec in the child, using async-signal-safe fcntl.
        unsafe {
            command.pre_exec(move || {
                for &fd in &fds {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }
}

struct SharedProcess {
    control: tempfile::TempDir,
    worker: Worker,
    sockets: Vec<UnixStream>,
    clients: BTreeMap<usize, UnixStream>,
    rotate: bool,
    aborted: Option<WorkerAbortRetirement>,
    served: u64,
    early_replacements: u64,
    failed: Option<FrontendError>,
    retained: Vec<RetainedAdmission>,
}

impl SharedProcess {
    fn fail(&mut self, policy: &ProcessPolicy<'_>, error: FrontendError) {
        if self.failed.is_some() {
            return;
        }
        // A failed successor can own an unreaped child independently of
        // the old worker. Neither kind of uncertainty may release capacity.
        let state = if matches!(error, FrontendError::UnconfirmedWorkers { .. })
            || matches!(
                self.abort().worker,
                crate::CompilerWorkerRetirement::WaitUnconfirmed(_)
            ) {
            ProcessState::Quarantined
        } else {
            ProcessState::Released
        };
        policy.resources.retire_process(policy.slot, state);
        tracing::error!(run_id = policy.run_id, worker_slot = policy.slot, ?state, %error,
            "shared compiler process failed and is retiring");
        self.failed = Some(error);
    }

    fn retain_if_unconfirmed(&mut self, admission: RetainedAdmission) {
        if let Some(FrontendError::UnconfirmedWorkers { retained, .. }) = &mut self.failed {
            retained.admissions.push(admission);
        } else if matches!(
            self.aborted.as_ref().map(|r| &r.worker),
            Some(crate::CompilerWorkerRetirement::WaitUnconfirmed(_))
        ) {
            self.retained.push(admission);
        }
    }

    fn spawn(
        prepared: &PreparedWorker,
        products: &mut BuildProductsNamespace,
        retirement: Option<SlotRetirementOwner>,
        deadline: Option<Instant>,
        resources: &ResourceAdmission,
    ) -> Result<Self, FrontendError> {
        let mut sockets = Vec::new();
        let mut child = Vec::new();
        for _ in 0..resources.lanes {
            let (daemon, worker) = UnixStream::pair().map_err(FrontendError::Io)?;
            sockets.push(daemon);
            child.push(worker);
        }
        let capabilities = resources.process_capabilities;
        // The private directory keeps the Unix path short even in deeply nested workspaces.
        use std::os::unix::fs::PermissionsExt;
        let control = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .map_err(FrontendError::Io)?;
        let rearm = UnixListener::bind(control.path().join("lanes")).map_err(FrontendError::Io)?;
        let worker = Worker::launch(
            prepared,
            products,
            retirement,
            deadline,
            Some(&LaneChannels {
                rearm,
                child,
                capabilities,
            }),
        )?;
        Ok(Self {
            worker,
            control,
            sockets,
            clients: BTreeMap::new(),
            rotate: false,
            aborted: None,
            served: 0,
            early_replacements: 0,
            failed: None,
            retained: Vec::new(),
        })
    }

    fn abort(&mut self) -> WorkerAbortRetirement {
        if let Some(confirmed) = &self.aborted {
            return confirmed.clone();
        }
        self.rotate = true;
        for client in self.clients.values() {
            client.shutdown(Shutdown::Read).ok();
        }
        for socket in &self.sockets {
            socket.shutdown(Shutdown::Both).ok();
        }
        let retirement = self.worker.abort();
        self.aborted = Some(retirement.clone());
        retirement
    }
}

/// The monitor and the request owner may both notice cancellation. A lane
/// retirement receipt belongs to this admission only, never its replacement.
pub(crate) struct LaneOwner {
    process: Arc<Mutex<SharedProcess>>,
    control: Arc<Mutex<()>>,
    lane: usize,
    pid: u32,
    receipt: OnceLock<WorkerAbortRetirement>,
}

impl LaneOwner {
    fn retire(&self) -> WorkerAbortRetirement {
        self.receipt.get_or_init(|| self.cancel()).clone()
    }
    fn rearm(&self, deadline: Instant) -> Result<UnixStream, FrontendError> {
        let mut state = self.process.lock().unwrap_or_else(|e| e.into_inner());
        // Duplicate only during cancellation. Persistent extra writers would
        // suppress stdin EOF at orderly process shutdown.
        let copy = |fd: std::os::fd::BorrowedFd<'_>| {
            fd.try_clone_to_owned()
                .map(fs::File::from)
                .map_err(FrontendError::Io)
        };
        let mut input = copy(state.worker.stdin()?.as_fd())?;
        let mut output = copy(state.worker.stdout().as_fd())?;
        let socket = state.control.path().join("lanes");
        drop(state);
        // Queue the clean socket before the child accepts its replacement.
        // The old socket may carry half a frame in either direction.
        let next = UnixStream::connect(socket).map_err(FrontendError::Io)?;
        let id = (self.lane as u32).to_be_bytes();
        crate::process::write_all_until(&mut input, &id, deadline).map_err(FrontendError::Io)?;
        let mut reply = [0u8; 4];
        crate::process::read_exact_until(&mut output, &mut reply, deadline, || false)
            .map_err(FrontendError::Io)?;
        if reply != id {
            return Err(FrontendError::Daemon(
                "unexpected worker lane cancellation receipt".into(),
            ));
        }
        Ok(next)
    }

    fn cancel(&self) -> WorkerAbortRetirement {
        // Only cancels serialize on the control pipe. Include waiting for an
        // earlier cancel in this deadline, and allow time to deliver retirement.
        let deadline = Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT / 2;
        let _control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        let result = self.rearm(deadline);
        let mut state = self.process.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(observed) = &state.aborted {
            return observed.clone();
        }
        match result {
            Ok(next) => {
                // Wait for child cleanup before generating EOF on the old
                // socket. This also interrupts any in-flight daemon IO.
                state.sockets[self.lane].shutdown(Shutdown::Both).ok();
                state.sockets[self.lane] = next;
                WorkerAbortRetirement {
                    termination: Ok(()),
                    worker: crate::CompilerWorkerRetirement::LaneRetired(self.lane as u32),
                }
            }
            Err(error) => {
                tracing::warn!(worker_pid=self.pid,worker_lane=self.lane,%error,"lane cleanup unconfirmed, retiring shared compiler");
                state.abort()
            }
        }
    }
}

struct Lane {
    owner: Arc<LaneOwner>,
    channel: UnixStream,
    pid: u32,
    instance: [u8; 32],
    profile: CompilerTraceProfile,
}

impl WorkerTransport for Lane {
    fn begin_admission(&mut self, admission: AdmissionId) -> Result<(), FrontendError> {
        // Cancellation can discard a BEGIN before GHC reads it. Send the
        // exact identity even after a lane has acquired a fresh stream.
        let mut frame = [0; 9];
        frame[0] = 2;
        frame[1..].copy_from_slice(&admission.get().to_le_bytes());
        self.begin_frame(&frame)
    }

    type Input = UnixStream;
    type Output = UnixStream;
    fn stdin(&mut self) -> Result<&mut UnixStream, FrontendError> {
        Ok(&mut self.channel)
    }
    fn stdout(&mut self) -> &mut UnixStream {
        &mut self.channel
    }
    fn pid(&self) -> u32 {
        self.pid
    }
    fn instance(&self) -> [u8; 32] {
        self.instance
    }
    fn lane(&self) -> usize {
        self.owner.lane
    }
    fn profile(&self) -> CompilerTraceProfile {
        self.profile
    }
    fn interrupt(&self) -> io::Result<Interrupt> {
        Ok(Interrupt::Lane(self.owner.clone()))
    }
    fn place(&mut self, cwd: &Path, request: &mut ExtractRequest) -> Vec<u8> {
        let mut state = self.owner.process.lock().unwrap_or_else(|e| e.into_inner());
        state
            .worker
            .build_products_namespace
            .place_for_lane(cwd, request, Some(self.owner.lane))
    }
    fn abort_transaction(&mut self) -> WorkerAbortRetirement {
        self.owner.retire()
    }
}
/// Each lane drives its own accepted connection through END. Only process
/// replacement, scratch ownership and cancellation use the process mutex.
#[allow(clippy::too_many_arguments)]
fn serve_shared(
    config: &DaemonConfig,
    prepared: &PreparedWorker,
    run_id: &str,
    epoch: &[u8; 32],
    slot: usize,
    rotate_after: u64,
    rss_ceiling_mb: u64,
    request_deadline: Duration,
    retirement: SlotRetirementOwner,
    deadline: Option<Instant>,
    resources: &ResourceAdmission,
    ready: std::sync::mpsc::Sender<Option<crate::package_source::WorkerPackageBootReceipt>>,
    receivers: ProcessReceivers,
    resident: &mut ResidentSlot,
) -> Result<Option<QuarantinedSlot>, FrontendError> {
    let path = PathBuf::from(format!("daemon-{}", hex(epoch))).join(slot.to_string());
    let mut products = BuildProductsNamespace::new(path, BuildProductsTransport::Daemon);
    let initial = match SharedProcess::spawn(
        prepared,
        &mut products,
        Some(retirement),
        deadline,
        resources,
    ) {
        Ok(initial) => initial,
        Err(primary) => {
            return match products.cleanup_checked() {
                Ok(()) => Err(primary),
                Err(failures) => Err(FrontendError::UnstartedWorker {
                    primary: Box::new(primary),
                    failures,
                    retained: RetainedCompilerScratch(products),
                }),
            }
        }
    };
    let policy = ProcessPolicy {
        transaction_gc: TransactionGc::Normal,
        resources,
        slot,
        run_id,
        rotate_after,
        rss_ceiling_mb,
    };
    let process = Arc::new(Mutex::new(initial));
    let control = Arc::new(Mutex::new(()));
    let drained = std::sync::Condvar::new();
    // Linux ties PDEATHSIG to the spawning thread. The same long-lived slot
    // owner must spawn every incarnation and stay alive through final reap.
    let (rotate_tx, rotate_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|threads| {
        for (index, rx) in receivers.into_iter().enumerate() {
            let rotate_tx = rotate_tx.clone();
            let policy = &policy;
            let process = &process;
            let control = &control;
            let drained = &drained;
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            threads.spawn(move || {
                let _dispatch = tracing::dispatcher::set_default(&dispatch);
                while let Some(pending) = receive_accepted(&rx) {
                    let accepted = pending.accepted;
                    let mut state = process.lock().unwrap_or_else(|e| e.into_inner());
                    // A grant remains independent of any process until BEGIN.
                    // Older clients may still be doing host work when the
                    // worker exits. Let their last release drive replacement.
                    if state.failed.is_none()
                        && state.aborted.is_none()
                        && !state.worker.is_running()
                    {
                        if accepted.cancelled() {
                            continue;
                        }
                        resources.retire_process(slot, ProcessState::Draining);
                        if !state.clients.is_empty() {
                            state.abort();
                        } else if !state.rotate {
                            state.rotate = true;
                            if rotate_tx.send(None).is_err() {
                                break;
                            }
                        }
                    }
                    let mut state = drained
                        .wait_while(state, |s| {
                            // Existing grants may still run during an orderly
                            // drain, but never on a process known to be lost.
                            s.failed.is_none()
                                && (s.aborted.is_some() || (s.rotate && s.clients.is_empty()))
                        })
                        .unwrap_or_else(|e| e.into_inner());
                    if state.failed.is_some() {
                        state.retain_if_unconfirmed(RetainedAdmission {
                            _resource_permit: pending.resource_permit,
                            _admission_permit: pending.permit,
                        });
                        break;
                    }
                    // Lock acquisition, sibling drain and successor startup
                    // can all outlive the client that requested this grant.
                    if accepted.cancelled() {
                        continue;
                    }
                    let Ok(client) = accepted.job().client().try_clone() else {
                        continue;
                    };
                    let Ok(channel) = state.sockets[index].try_clone() else {
                        continue;
                    };
                    state.clients.insert(index, client);
                    let mut lane = Lane {
                        owner: Arc::new(LaneOwner {
                            process: Arc::clone(process),
                            control: Arc::clone(control),
                            lane: index,
                            pid: state.worker.pid(),
                            receipt: OnceLock::new(),
                        }),
                        channel,
                        pid: state.worker.pid(),
                        instance: state.worker.instance,
                        profile: state.worker.profile(),
                    };
                    let prior_served = state.served;
                    let mut cold = prior_served == 0 && state.clients.len() == 1;
                    drop(state);
                    let permit = pending.resource_permit;
                    let (workload, grant) = (permit.workload, permit.grant);
                    let mut requests = prior_served;
                    let outcome = service_transaction(
                        accepted,
                        &mut lane,
                        slot,
                        None,
                        config,
                        run_id,
                        pending.queued_at.elapsed(),
                        workload,
                        grant,
                        request_deadline,
                        &mut requests,
                        &mut cold,
                    );
                    let mut state = process.lock().unwrap_or_else(|e| e.into_inner());
                    state.clients.remove(&index);
                    state.served = state
                        .served
                        .saturating_add(requests.saturating_sub(prior_served));
                    match outcome {
                        Ok(ConnectionOutcome::Released(_))
                            if state.failed.is_none()
                                && state.clients.is_empty()
                                && !permit.successor_needed() =>
                        {
                            break
                        }
                        Ok(ConnectionOutcome::Released(_)) if state.aborted.is_some() => {
                            resources.retire_process(slot, ProcessState::Draining);
                        }
                        Ok(ConnectionOutcome::Released(release)) => {
                            let rotate = policy.settle(
                                lane.pid,
                                state.served,
                                release,
                                state.clients.is_empty(),
                                &mut state.early_replacements,
                            );
                            state.rotate |= rotate;
                        }
                        Ok(ConnectionOutcome::Quarantine(_)) => {
                            state.fail(
                                policy,
                                FrontendError::Daemon(
                                    "shared worker retirement unconfirmed".into(),
                                ),
                            );
                        }
                        Err(error) => state.fail(policy, error),
                    }
                    if state.failed.is_some() {
                        state.retain_if_unconfirmed(RetainedAdmission {
                            _resource_permit: permit,
                            _admission_permit: pending.permit,
                        });
                        drained.notify_all();
                        break;
                    }
                    if state.rotate && state.clients.is_empty() {
                        // Only the last outstanding transaction delegates a
                        // rotation. No new BEGIN passes the gate until it finishes.
                        if rotate_tx
                            .send(Some(RetainedAdmission {
                                _resource_permit: permit,
                                _admission_permit: pending.permit,
                            }))
                            .is_err()
                        {
                            break;
                        }
                    } else {
                        // Settle occupancy before another lane can become the
                        // last client and inspect outstanding grants.
                        drop(permit);
                    }
                }
            });
        }
        // Both ends are installed before the accept owner publishes this slot.
        {
            let current = process.lock().unwrap_or_else(|e| e.into_inner());
            policy.boot(&current.worker);
            tracing::info!(
                run_id,
                daemon_pid = std::process::id(),
                daemon_epoch = %hex(epoch),
                worker_pid = current.worker.pid(),
                worker_slot = slot,
                lanes = resources.lanes,
                "compiler worker ready"
            );
            ready.send(current.worker.package_boot.clone()).ok();
        }
        drop(ready);
        drop(rotate_tx);
        for settled in rotate_rx {
            let mut state = process.lock().unwrap_or_else(|e| e.into_inner());
            let result = (|| {
                state.worker.shutdown_for_rotation()?;
                let retirement = state.worker.service_retirement.clone();
                SharedProcess::spawn(
                    prepared,
                    &mut state.worker.build_products_namespace,
                    retirement,
                    None,
                    resources,
                )
            })();
            match result {
                Ok(next) => {
                    policy.boot(&next.worker);
                    tracing::info!(
                        run_id,
                        worker_slot = slot,
                        worker_pid = next.worker.pid(),
                        lanes = resources.lanes,
                        "replaced shared compiler worker"
                    );
                    *state = next;
                }
                Err(error) => {
                    state.fail(&policy, error);
                    if let Some(admission) = settled {
                        state.retain_if_unconfirmed(admission);
                    }
                }
            }
            drained.notify_all();
        }
    });
    let mut state = Arc::into_inner(process)
        .ok_or_else(|| FrontendError::Daemon("worker lane outlived its supervisor".into()))?
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    if state.failed.is_none() {
        let result = match state.aborted.as_ref().map(|r| &r.worker) {
            Some(crate::CompilerWorkerRetirement::Reaped(status)) => {
                state.worker.discard_reaped(*status)
            }
            _ => state.worker.shutdown_confirmed(),
        };
        if let Err(error) = result {
            state.abort();
            state.failed = Some(error);
        }
    }
    if let Some(retirement) = state.aborted.filter(|r| {
        matches!(
            r.worker,
            crate::CompilerWorkerRetirement::WaitUnconfirmed(_)
        )
    }) {
        resident.quarantine();
        let worker = QuarantinedSlot {
            worker: state.worker,
            retirement,
            _resource_permit: None,
            _admission_permit: None,
            prior: None,
        };
        return Err(FrontendError::UnconfirmedWorkers {
            retained: RetainedDaemonWorkers {
                workers: vec![worker],
                admissions: state.retained,
            },
            prior: state.failed.map(Box::new),
        });
    }
    match state.failed {
        Some(error) => Err(error),
        None => Ok(None),
    }
}
fn collect_slot_retirement(
    outcome: Result<(), FrontendError>,
    outcomes: impl IntoIterator<
        Item = std::thread::Result<Result<Option<QuarantinedSlot>, FrontendError>>,
    >,
) -> Result<u8, FrontendError> {
    let mut errors: Vec<FrontendError> = outcome.err().into_iter().collect();
    let mut quarantined = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(Ok(None)) => {}
            Ok(Ok(Some(owner))) => quarantined.push(owner),
            Ok(Err(error)) => errors.push(error),
            Err(_) => errors.push(FrontendError::Daemon(
                "compiler worker slot thread panicked".into(),
            )),
        }
    }
    if !quarantined.is_empty() {
        return Err(FrontendError::UnconfirmedWorkers {
            retained: RetainedDaemonWorkers::new(quarantined),
            prior: if errors.is_empty() {
                None
            } else {
                Some(Box::new(FrontendError::DaemonSettlement(errors)))
            },
        });
    }
    if errors.is_empty() {
        Ok(0)
    } else {
        Err(FrontendError::DaemonSettlement(errors))
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    encoded
}

/// Record the worker's compile-cost lines in the detailed daemon log (debug
/// level: the file, never the tmux pane), so an Exomonad run's compiler log and a
/// test battery's daemon log show where each request's time went. The worker always writes one `tidepool-compile-summary` line and,
/// under `TIDEPOOL_TIMING=1`, one `tidepool-timing` line per phase and one
/// `tidepool-memo-miss` line per memoized module it recompiled. Structural
/// `tidepool-checked` and `tidepool-target` lines distinguish metadata-only
/// checks from executable target desugaring. The prefixes are the single
/// list in [`crate::diagnostics`], shared with `tidepool_toolchain::diag`.
fn diagnostic_stderr(stderr: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter(|line| !crate::diagnostics::is_machine_stderr_line(line))
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

fn write_response_with_timing(
    stream: impl Write,
    response: &ReceivedCompilerDiagnostic,
    run_id: &str,
    compile_request: &str,
) -> Result<(), FrontendError> {
    let started = Instant::now();
    let result = write_response(stream, response);
    let elapsed_ns = started.elapsed().as_nanos();
    tracing::info!(
        run_id,
        %compile_request,
        elapsed_ns = u64::try_from(elapsed_ns).unwrap_or(u64::MAX),
        elapsed_ms = u64::try_from(elapsed_ns / 1_000_000).unwrap_or(u64::MAX),
        stdout_bytes = response.stdout.len() as u64,
        stderr_bytes = response.stderr.len() as u64,
        delivered = result.is_ok(),
        phase = "compiler_response_handoff",
        "compiler response handoff finished"
    );
    result
}

fn is_raw_compiler_detail(line: &str) -> bool {
    matches!(
        line.split_ascii_whitespace().next(),
        Some(
            "tidepool-timing-detail"
                | "tidepool-timing-module-detail"
                | "tidepool-count"
                | "tidepool-module-counts"
        )
    )
}

fn is_structured_compiler_log(line: &str) -> bool {
    line.trim_start().starts_with("tidepool-log ")
}

const COMPILER_LOG_SCHEMA: u32 = 1;

/// The Haskell @tidepool-log@ severity carried on a worker diagnostic line.
/// This is closed to the renderer's emitted levels; `off` never reaches a sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CompilerLogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

/// Complete shape of the bounded record emitted by `Tidepool.Logging`.
///
/// Serde rejects duplicate top-level members and, with `deny_unknown_fields`,
/// unsupported members. `CompilerLogFields` applies the same duplicate rule to
/// diagnostic field names. The field vocabulary is the renderer's closed set.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuredCompilerLog {
    schema: u32,
    level: CompilerLogLevel,
    target: String,
    event: String,
    observed_ns: u64,
    fields: CompilerLogFields,
    #[serde(default)]
    fields_truncated: bool,
}

#[derive(Debug)]
struct CompilerLogFields(BTreeMap<String, CompilerLogValue>);

impl<'de> Deserialize<'de> for CompilerLogFields {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct FieldsVisitor;

        impl<'de> Visitor<'de> for FieldsVisitor {
            type Value = CompilerLogFields;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object of unique diagnostic field names")
            }

            fn visit_map<A>(self, mut entries: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut fields = BTreeMap::new();
                while let Some((name, value)) = entries.next_entry::<String, CompilerLogValue>()? {
                    if fields.insert(name.clone(), value).is_some() {
                        return Err(de::Error::custom(format!(
                            "duplicate compiler diagnostic field {name:?}"
                        )));
                    }
                }
                Ok(CompilerLogFields(fields))
            }
        }

        deserializer.deserialize_map(FieldsVisitor)
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CompilerLogValue {
    Text(String),
    Integer(i64),
    Unsigned(u64),
    Bool(bool),
    Null(()),
}

/// Decode and validate the complete `tidepool-log` record before selecting a
/// severity. JSON escaping is handled by serde. Duplicate members, malformed or
/// truncated input, unsupported schema and unknown levels all yield `None`; the
/// caller retains the raw line as a debug malformed diagnostic.
fn structured_log_level(line: &str) -> Option<CompilerLogLevel> {
    let json = line
        .trim_start()
        .strip_prefix("tidepool-log ")?
        .trim_start();
    let StructuredCompilerLog { schema, level, .. } =
        serde_json::from_str::<StructuredCompilerLog>(json).ok()?;
    (schema == COMPILER_LOG_SCHEMA).then_some(level)
}

fn log_structured_compiler_line(run_id: &str, compile_request: &str, line: &str) {
    match structured_log_level(line) {
        Some(CompilerLogLevel::Error) => tracing::error!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            "compiler trace"
        ),
        Some(CompilerLogLevel::Warn) => tracing::warn!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            "compiler trace"
        ),
        Some(CompilerLogLevel::Info) => tracing::info!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            "compiler trace"
        ),
        Some(CompilerLogLevel::Debug) => tracing::debug!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            "compiler trace"
        ),
        Some(CompilerLogLevel::Trace) => tracing::trace!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            "compiler trace"
        ),
        None => tracing::debug!(
            target: "tidepool_extract_cmd::compiler_log",
            run_id,
            %compile_request,
            line,
            malformed = true,
            "compiler trace (malformed)"
        ),
    }
}

fn log_compile_timing(run_id: &str, compile_request: &str, stderr: &[u8]) {
    for line in String::from_utf8_lossy(stderr).lines() {
        let line = line.trim();
        if crate::diagnostics::is_machine_stderr_line(line) {
            if is_structured_compiler_log(line) {
                log_structured_compiler_line(run_id, compile_request, line);
            } else if is_raw_compiler_detail(line) {
                tracing::debug!(
                    target: RAW_COMPILER_DETAIL_TARGET,
                    run_id,
                    %compile_request,
                    line,
                    "compiler timing"
                );
            } else {
                tracing::debug!(
                    target: "tidepool_extract_cmd::daemon",
                    run_id,
                    %compile_request,
                    line,
                    "compiler timing"
                );
            }
        }
    }
}

/// The logical request digest shared by the client and daemon compile spans.
/// Equivalent inputs have the same digest; exact executions are identified
/// separately by daemon epoch, admission ID and request ordinal.
/// The daemon replaces the typed execution grant before worker submission.
/// Normalize only that grant for diagnostic correlation; actual worker bytes
/// retain the admitted allowance, reported separately in the physical span.
/// Correlation observes the parsed logical request before late product placement.
/// This hash grants no authority and is not an artifact or endpoint identity.
pub(crate) fn compile_request_correlation(cwd: &Path, request: &ExtractRequest) -> String {
    compile_request_correlation_with_bytes(cwd, request).0
}

fn compile_request_correlation_with_bytes(cwd: &Path, request: &ExtractRequest) -> (String, u64) {
    let mut bytes = Vec::new();
    append_request(&mut bytes, cwd, request, ExecutionGrant::default());
    let digest = blake3::hash(&bytes);
    (hex(&digest.as_bytes()[..8]), bytes.len() as u64)
}

fn stamp_changed(
    config: &DaemonConfig,
    boot_stamp: &Option<Option<Vec<u8>>>,
) -> Result<bool, FrontendError> {
    match (&config.watch_stamp, boot_stamp) {
        (Some(path), Some(at_boot)) => {
            Ok(read_optional(path).map_err(FrontendError::Io)? != *at_boot)
        }
        _ => Ok(false),
    }
}

fn boot_epoch() -> Result<[u8; 32], FrontendError> {
    let mut epoch = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut epoch))
        .map_err(FrontendError::Io)?;
    Ok(epoch)
}

#[derive(Clone, Copy)]
enum BuildProductsTransport {
    Direct,
    Daemon,
}

/// Mutable output ownership follows the process owner, across reaped rotations.
/// Only the generated slot directories are reclaimed; logical roots and other
/// slots remain intact. An ungraceful frontend/daemon death can leave orphans.
pub(crate) struct BuildProductsNamespace {
    path: std::path::PathBuf,
    transport: BuildProductsTransport,
    directories: std::collections::BTreeSet<std::path::PathBuf>,
    empty_namespaces: std::collections::BTreeSet<std::path::PathBuf>,
}

/// Scratch still owned after failed checked cleanup with no live child.
/// There is no child that can write these paths; dropping retries only this
/// exact retained owner's cleanup, while the error keeps its prior failures.
pub struct RetainedCompilerScratch(BuildProductsNamespace);

impl std::fmt::Debug for RetainedCompilerScratch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedCompilerScratch")
            .field("directories", &self.0.directories)
            .field("empty_namespaces", &self.0.empty_namespaces)
            .finish()
    }
}

impl Drop for RetainedCompilerScratch {
    fn drop(&mut self) {
        self.0.cleanup();
    }
}

impl BuildProductsNamespace {
    fn new(path: std::path::PathBuf, transport: BuildProductsTransport) -> Self {
        Self {
            path,
            transport,
            directories: Default::default(),
            empty_namespaces: Default::default(),
        }
    }

    pub(crate) fn direct() -> Result<Self, FrontendError> {
        Ok(Self::new(
            std::path::PathBuf::from(format!("direct-{}", hex(&boot_epoch()?))).join("0"),
            BuildProductsTransport::Direct,
        ))
    }

    pub(crate) fn place(&mut self, cwd: &Path, request: &mut ExtractRequest) -> Vec<u8> {
        self.place_for_lane(cwd, request, None)
    }

    fn place_for_lane(
        &mut self,
        cwd: &Path,
        request: &mut ExtractRequest,
        lane: Option<usize>,
    ) -> Vec<u8> {
        // Keep lane directories directly under their epoch so ordinary
        // namespace retirement removes the shared parent on the last drop.
        let namespace = lane.map(|index| {
            let mut path = self.path.as_os_str().to_owned();
            path.push(format!("-lane-{index}"));
            PathBuf::from(path)
        });
        let mut diagnostics = Vec::new();
        for (logical, physical) in
            request.place_build_products(namespace.as_deref().unwrap_or(&self.path))
        {
            self.directories.insert(if physical.is_absolute() {
                physical.clone()
            } else {
                cwd.join(&physical)
            });
            if matches!(self.transport, BuildProductsTransport::Direct) {
                let line = format!(
                    "tidepool-build-products logical_root={logical:?} physical_dir={physical:?}\n"
                );
                diagnostics.extend_from_slice(line.as_bytes());
            }
        }
        diagnostics
    }

    /// Move the whole slot owner into its newly spawned child before boot IO.
    /// The previous, reaped Worker must retain no overlapping cleanup paths.
    fn take(&mut self) -> Self {
        let empty = Self::new(self.path.clone(), self.transport);
        std::mem::replace(self, empty)
    }

    /// Called only after the last owning child was reaped. Failed paths stay
    /// with this owner; retries never remove another slot's live products.
    pub(crate) fn cleanup_checked(
        &mut self,
    ) -> Result<(), Vec<crate::frontend::ScratchCleanupFailure>> {
        use crate::frontend::{ScratchCleanupFailure, ScratchCleanupPhase};
        let mut failures = Vec::new();
        for directory in self.directories.clone() {
            match fs::remove_dir_all(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    failures.push(ScratchCleanupFailure {
                        path: directory,
                        phase: ScratchCleanupPhase::Products,
                        source,
                    });
                    continue;
                }
            }
            self.directories.remove(&directory);
            if let Some(parent) = directory.parent() {
                self.empty_namespaces.insert(parent.to_owned());
            }
        }
        for namespace in self.empty_namespaces.clone() {
            // A sibling may still own this shared epoch directory. Only remove
            // it if empty, including on retries after a prior IO failure.
            match fs::remove_dir(&namespace) {
                Ok(()) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(source) => {
                    failures.push(ScratchCleanupFailure {
                        path: namespace,
                        phase: ScratchCleanupPhase::EmptyNamespace,
                        source,
                    });
                    continue;
                }
            }
            self.empty_namespaces.remove(&namespace);
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures)
        }
    }

    pub(crate) fn cleanup(&mut self) {
        if let Err(failures) = self.cleanup_checked() {
            for failure in failures {
                tracing::warn!(path = %failure.path.display(), phase = ?failure.phase, error = %failure.source, "compiler scratch cleanup remains unconfirmed");
            }
        }
    }
}

/// Owns only the socket inode created by this bind, under an advisory lock
/// beside the path that one daemon holds from bind until retirement. A second
/// daemon, starting or running, fails on the lock and never touches the path.
/// Holding the lock, a path that refuses connections is a dead daemon's, and
/// only the inode observed refusing is removed. Retirement cannot unlink a
/// replacement endpoint. The lock file itself is never removed: unlinking a
/// lock file lets two holders lock different inodes.
struct OwnedSocket {
    listener: UnixListener,
    path: std::path::PathBuf,
    identity: (u64, u64),
    endpoint_lock: Cell<Option<fs::File>>,
    retired: Cell<bool>,
}

fn endpoint_lock_path(path: &Path) -> std::path::PathBuf {
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    lock.into()
}

impl OwnedSocket {
    fn bind(path: &Path) -> Result<Self, FrontendError> {
        let endpoint_lock = Self::acquire_endpoint_lock(path)?;
        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                Self::remove_dead_endpoint(path)?;
                UnixListener::bind(path).map_err(FrontendError::Io)?
            }
            Err(error) => return Err(FrontendError::Io(error)),
        };
        let metadata = fs::symlink_metadata(path).map_err(FrontendError::Io)?;
        Ok(Self {
            listener,
            path: path.to_owned(),
            identity: (metadata.dev(), metadata.ino()),
            endpoint_lock: Cell::new(Some(endpoint_lock)),
            retired: Cell::new(false),
        })
    }

    fn acquire_endpoint_lock(path: &Path) -> Result<fs::File, FrontendError> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(endpoint_lock_path(path))
            .map_err(FrontendError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(fs::TryLockError::WouldBlock) => Err(FrontendError::Daemon(format!(
                "compiler socket {} is owned by another daemon",
                path.display()
            ))),
            Err(fs::TryLockError::Error(error)) => Err(FrontendError::Io(error)),
        }
    }

    fn remove_dead_endpoint(path: &Path) -> Result<(), FrontendError> {
        let observed = fs::symlink_metadata(path).map_err(FrontendError::Io)?;
        if !observed.file_type().is_socket() {
            return Err(FrontendError::Daemon(format!(
                "compiler socket path {} exists and is not a socket",
                path.display()
            )));
        }
        match UnixStream::connect(path) {
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
            _ => {
                return Err(FrontendError::Daemon(format!(
                    "compiler socket {} is live without the endpoint lock; stop its owner before starting",
                    path.display()
                )));
            }
        }
        let current = fs::symlink_metadata(path).map_err(FrontendError::Io)?;
        if (current.dev(), current.ino()) != (observed.dev(), observed.ino()) {
            return Err(FrontendError::Daemon(format!(
                "compiler socket {} was replaced while checking it",
                path.display()
            )));
        }
        fs::remove_file(path).map_err(FrontendError::Io)
    }

    fn unlink(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) if (metadata.dev(), metadata.ino()) == self.identity => {
                fs::remove_file(&self.path)
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn retire(&self) -> Result<(), FrontendError> {
        if self.retired.replace(true) {
            return Ok(());
        }
        self.unlink().map_err(FrontendError::Io)?;
        // The path is free: a replacement daemon may take the endpoint while
        // this one drains its own, now unlinked, listener.
        drop(self.endpoint_lock.take());
        self.listener
            .set_nonblocking(true)
            .map_err(FrontendError::Io)?;
        // Bound shutdown even when a queued client sends a partial request.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let (mut connection, _) = match self.listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(FrontendError::Io(error)),
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            connection
                .set_write_timeout(Some(remaining.min(Duration::from_millis(100))))
                .map_err(FrontendError::Io)?;
            let preflight = {
                let mut reader = DeadlineReader {
                    stream: &mut connection,
                    deadline: deadline.min(Instant::now() + Duration::from_millis(100)),
                };
                let mut kind = [0; 8];
                let kind_read = reader.read_exact(&mut kind).is_ok();
                if kind_read && &kind == REQUEST {
                    let mut epoch = [0; 32];
                    if reader.read_exact(&mut epoch).is_ok() {
                        // best-effort: draining the request during rotation only
                        // to advance past it; this connection is being rejected
                        // either way and the parsed request is discarded.
                        read_request(&mut reader).ok();
                    }
                }
                kind_read && &kind == PREFLIGHT
            };
            // A request, complete or partial, never infers its settlement
            // from a closed connection. A preflight has nothing to settle.
            if !preflight {
                // best-effort: the peer may already be gone during rotation drain.
                write_rejected(&mut connection, "daemon rotating").ok();
            }
        }
        Ok(())
    }
}

struct DeadlineReader<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "compiler transport deadline",
            ));
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(bytes)
    }
}

impl Drop for OwnedSocket {
    fn drop(&mut self) {
        // best-effort: Drop cannot propagate errors; a socket path already
        // gone (e.g. `retire` already unlinked it) is not a failure to report.
        self.unlink().ok();
    }
}

#[derive(Clone, Default)]
// Bounded scalar observations follow the parsed request through queueing. The
// request itself remains transport data, not compiler-operation admission.
struct RequestPreparation {
    ingress_argument_bytes: u64,
    typed_decodes: u64,
    cli_parses: u64,
    decode_ns: u64,
    grant_ns: u64,
}

#[derive(Clone)]
pub(crate) struct PreparedRequest {
    pub(crate) request: ExtractRequest,
    preparation: RequestPreparation,
}

fn elapsed_ns(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

pub(crate) fn prepare_worker_request(payload: Vec<u8>) -> Result<PreparedRequest, FrontendError> {
    let started = Instant::now();
    let request = ExtractRequest::decode(&payload)?;
    Ok(PreparedRequest {
        request,
        preparation: RequestPreparation {
            ingress_argument_bytes: payload.len() as u64,
            typed_decodes: 1,
            cli_parses: 0,
            decode_ns: elapsed_ns(started),
            grant_ns: 0,
        },
    })
}

pub(crate) fn read_request(stream: &mut impl Read) -> Result<(PathBuf, Vec<u8>), FrontendError> {
    let cwd = read_request_frame(stream, MAX_REQUEST_FRAME_BYTES as usize)?;
    let remaining = crate::request::remaining_worker_frame_bytes(0, cwd.len())?;
    let payload = read_request_frame(stream, remaining)?;
    Ok((OsString::from_vec(cwd).into(), payload))
}

fn read_request_frame(stream: &mut impl Read, remaining: usize) -> Result<Vec<u8>, FrontendError> {
    let length = read_u32(stream).map_err(daemon_frontend_error)? as usize;
    if length > remaining {
        return Err(FrontendError::Daemon(format!(
            "daemon request frame is {length} bytes, remaining request budget is {remaining}"
        )));
    }
    read_exact_or_crash(stream, length).map_err(daemon_frontend_error)
}

pub(crate) fn write_response(
    mut stream: impl Write,
    response: &ReceivedCompilerDiagnostic,
) -> Result<(), FrontendError> {
    if response.code.to_le_bytes() == UNCONFIRMED_RESPONSE[..4]
        || response.code.to_le_bytes() == DAEMON_FAILURE[..4]
    {
        return Err(FrontendError::Daemon(
            "compiler exit code is a reserved response control word".into(),
        ));
    }
    check_response_size(response.stdout.len() as u64 + response.stderr.len() as u64)?;
    let mut encoded = response.code.to_le_bytes().to_vec();
    push_frame(&mut encoded, &response.stdout);
    push_frame(&mut encoded, &response.stderr);
    stream.write_all(&encoded).map_err(FrontendError::Io)
}

/// Error-only envelope: a received report cannot confirm END or become Output.
/// The old decoder rejects its second word as an oversized frame, before allocation.
pub(crate) fn write_unconfirmed_response(
    mut stream: impl Write,
    response: &ReceivedCompilerDiagnostic,
    end_cause: &str,
) -> Result<(), FrontendError> {
    check_response_size(
        response.stdout.len() as u64 + response.stderr.len() as u64 + end_cause.len() as u64,
    )?;
    if end_cause.len() as u64 > u64::from(MAX_END_CAUSE_BYTES) {
        return Err(daemon_frontend_error(DaemonError::ResponseTooLarge {
            declared: end_cause.len() as u64,
            remaining: u64::from(MAX_END_CAUSE_BYTES),
        }));
    }
    stream
        .write_all(UNCONFIRMED_RESPONSE)
        .and_then(|()| stream.write_all(&response.code.to_le_bytes()))
        .map_err(FrontendError::Io)?;
    for bytes in [
        response.stdout.as_slice(),
        response.stderr.as_slice(),
        end_cause.as_bytes(),
    ] {
        stream
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .and_then(|()| stream.write_all(bytes))
            .map_err(FrontendError::Io)?;
    }
    stream.flush().map_err(FrontendError::Io)
}

fn check_response_size(total: u64) -> Result<(), FrontendError> {
    if total > u64::from(MAX_RESPONSE_PAYLOAD_BYTES) {
        return Err(daemon_frontend_error(DaemonError::ResponseTooLarge {
            declared: total,
            remaining: u64::from(MAX_RESPONSE_PAYLOAD_BYTES),
        }));
    }
    Ok(())
}

fn write_rejected(stream: &mut impl Write, message: &str) -> Result<(), FrontendError> {
    let mut response = vec![REJECTED];
    push_frame(&mut response, message.as_bytes());
    stream.write_all(&response).map_err(FrontendError::Io)?;
    stream.flush().map_err(FrontendError::Io)
}

fn write_busy(stream: &mut impl Write) -> Result<(), FrontendError> {
    stream.write_all(&[BUSY]).map_err(FrontendError::Io)?;
    stream.flush().map_err(FrontendError::Io)
}

/// Best-effort connection write: the caller already decided to drop this
/// connection (retire, continue, or break) regardless of the outcome, so a
/// failure cannot change control flow. It usually means the peer hung up
/// first; log it for diagnosis rather than discarding it silently.
fn log_send_failure(run_id: &str, context: &str, result: io::Result<()>) {
    if let Err(error) = result {
        tracing::debug!(run_id, %error, context, "daemon connection write failed");
    }
}

/// As [`log_send_failure`], for the typed rejection-write path.
fn log_reject_failure(run_id: &str, context: &str, result: Result<(), FrontendError>) {
    if let Err(error) = result {
        tracing::debug!(run_id, %error, context, "daemon rejection write failed");
    }
}

fn daemon_frontend_error(error: DaemonError) -> FrontendError {
    FrontendError::Daemon(error.to_string())
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Worker RSS for rotation, with an operator-visible warning when `/proc` is
/// unreadable. Reading `0` here must be distinguishable in the log from a
/// worker that is simply small: an unlogged `unwrap_or(0)` would silently
/// disable the RSS ceiling instead of reporting "unknown".
fn worker_rss_mb_logged(run_id: &str, pid: u32) -> u64 {
    match worker_rss_mb(pid) {
        Ok(rss) => rss,
        Err(error) => {
            tracing::warn!(
                run_id,
                pid,
                %error,
                "could not read compiler worker RSS from /proc"
            );
            0
        }
    }
}

fn worker_rss_mb(pid: u32) -> io::Result<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
    Ok(status
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing worker VmRSS"))?
        / 1024)
}

// Read-half closure must remain observable behind queued request bytes.
#[cfg(target_os = "linux")]
const READ_CLOSED: libc::c_short = libc::POLLRDHUP;
#[cfg(not(target_os = "linux"))]
const READ_CLOSED: libc::c_short = 0;

fn hangup_descriptor(stream: &UnixStream) -> libc::pollfd {
    libc::pollfd {
        fd: stream.as_raw_fd(),
        events: READ_CLOSED,
        revents: 0,
    }
}

#[cfg(target_os = "linux")]
fn peer_disconnected(stream: &UnixStream) -> bool {
    let mut descriptor = hangup_descriptor(stream);
    // SAFETY: the stream owns the descriptor throughout this call.
    let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
    if ready < 0 {
        io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
    } else {
        descriptor.revents != 0
    }
}

#[cfg(not(target_os = "linux"))]
fn peer_disconnected(_stream: &UnixStream) -> bool {
    false
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum WorkerOperation {
    BeginTransaction,
    Request,
    EndTransaction,
}

/// Observations of the exact aborted child. The namespace stays with its
/// existing Worker/slot owner; reaping alone does not authorize its deletion.
#[derive(Clone, Debug)]
pub(crate) struct WorkerAbortRetirement {
    pub(crate) termination: Result<(), crate::endpoint::CompilerIoCause>,
    pub(crate) worker: crate::endpoint::CompilerWorkerRetirement,
}

use crate::process::observe_child_until as observe_aborted_worker;

fn read_package_boot(stdout: &mut ChildStdout, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; 8 + 5 * 32];
    crate::process::read_exact_until(stdout, &mut bytes, deadline, || false)?;
    Ok(bytes)
}

#[derive(Default)]
struct SlotRetirement {
    current: Option<([u8; 32], u32)>,
    outstanding: std::collections::BTreeSet<([u8; 32], u32)>,
}
type SlotRetirementOwner = std::sync::Arc<std::sync::Mutex<SlotRetirement>>;
impl SlotRetirement {
    fn register(&mut self, instance: [u8; 32], pid: u32) {
        self.current = Some((instance, pid));
        self.outstanding.insert((instance, pid));
    }
    fn reaped(&mut self, instance: [u8; 32], pid: u32) {
        self.outstanding.remove(&(instance, pid));
        if self.current == Some((instance, pid)) {
            self.current = None;
        }
    }
}

// Observe the first positive read without splitting the worker's four-byte
// status read. A partial header is evidence even if decoding never finishes.
struct WorkerResponseReader<'a, R> {
    reader: &'a mut R,
    first: bool,
}

impl<R: Read> Read for WorkerResponseReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buf)?;
        if self.first && count != 0 {
            self.first = false;
            trace_first_response_bytes(count);
        }
        Ok(count)
    }
}

fn read_worker_response(
    reader: &mut impl Read,
    profile: CompilerTraceProfile,
) -> Result<ReceivedCompilerDiagnostic, DaemonError> {
    match profile {
        CompilerTraceProfile::Minimal => decode_response(reader),
        CompilerTraceProfile::Full => decode_response(&mut WorkerResponseReader {
            reader,
            first: true,
        }),
    }
}

fn trace_first_response_bytes(count: usize) {
    tracing::debug!(
        target: RAW_COMPILER_DETAIL_TARGET,
        observed_ns = native_demand::monotonic_nanos().ok(),
        bytes = count,
        "first worker response bytes"
    );
}

pub(crate) struct Worker {
    instance: [u8; 32],
    trace_profile: CompilerTraceProfile,
    child: Child,
    stdin: Option<ChildStdin>,
    build_products_namespace: BuildProductsNamespace,
    package_boot: Option<crate::package_source::WorkerPackageBootReceipt>,
    _package_source: Option<std::sync::Arc<crate::package_source::ServicePackageSource>>,
    service_retirement: Option<SlotRetirementOwner>,
}

impl Worker {
    pub(crate) fn spawn(prepared: &PreparedWorker) -> Result<Self, FrontendError> {
        Self::spawn_in_owned_namespace(prepared, BuildProductsNamespace::direct()?, None, None)
    }

    fn spawn_in_owned_namespace(
        prepared: &PreparedWorker,
        mut namespace: BuildProductsNamespace,
        service_retirement: Option<SlotRetirementOwner>,
        startup_deadline: Option<Instant>,
    ) -> Result<Self, FrontendError> {
        match Self::spawn_in_namespace(
            prepared,
            &mut namespace,
            service_retirement,
            startup_deadline,
        ) {
            Ok(worker) => Ok(worker),
            Err(primary) => match namespace.cleanup_checked() {
                Ok(()) => Err(primary),
                Err(failures) => Err(FrontendError::UnstartedWorker {
                    primary: Box::new(primary),
                    failures,
                    retained: RetainedCompilerScratch(namespace),
                }),
            },
        }
    }

    fn spawn_in_slot(
        prepared: &PreparedWorker,
        epoch: &[u8; 32],
        slot: usize,
        retirement: Option<SlotRetirementOwner>,
        startup_deadline: Option<Instant>,
    ) -> Result<Self, FrontendError> {
        let namespace =
            std::path::PathBuf::from(format!("daemon-{}", hex(epoch))).join(slot.to_string());
        Self::spawn_in_owned_namespace(
            prepared,
            BuildProductsNamespace::new(namespace, BuildProductsTransport::Daemon),
            retirement,
            startup_deadline,
        )
    }

    fn spawn_in_namespace(
        prepared: &PreparedWorker,
        build_products_namespace: &mut BuildProductsNamespace,
        service_retirement: Option<SlotRetirementOwner>,
        startup_deadline: Option<Instant>,
    ) -> Result<Self, FrontendError> {
        Self::launch(
            prepared,
            build_products_namespace,
            service_retirement,
            startup_deadline,
            None,
        )
    }

    fn launch(
        prepared: &PreparedWorker,
        build_products_namespace: &mut BuildProductsNamespace,
        service_retirement: Option<SlotRetirementOwner>,
        startup_deadline: Option<Instant>,
        channels: Option<&LaneChannels>,
    ) -> Result<Self, FrontendError> {
        let mut command = prepared.command()?;
        let worker_instance = boot_epoch()?;
        if let Some(source) = &prepared.service_source {
            source
                .configure_worker(&mut command, &worker_instance)
                .map_err(FrontendError::Io)?;
            let root = std::env::var_os("TIDEPOOL_BUILD_PRODUCTS_DIR").ok_or_else(|| {
                FrontendError::Daemon(
                    "rooted compiler requires its owned products directory".into(),
                )
            })?;
            let world_directory = PathBuf::from(root)
                .join(&build_products_namespace.path)
                .join(hex(&worker_instance))
                .join("worlds");
            if !world_directory.is_absolute() {
                return Err(FrontendError::Daemon(
                    "world products directory must be absolute".into(),
                ));
            }
            fs::create_dir_all(&world_directory).map_err(FrontendError::Io)?;
            build_products_namespace
                .directories
                .insert(world_directory.clone());
            command.env("TIDEPOOL_COMPILER_WORLD_DIRECTORY", world_directory);
        } else {
            for key in crate::package_source::worker_boot_environment_names() {
                command.env_remove(key);
            }
            command.env_remove("TIDEPOOL_COMPILER_WORLD_DIRECTORY");
        }
        let profile = CompilerTraceProfile::select(
            std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").ok().as_deref(),
            std::env::var("TIDEPOOL_TIMING").ok().as_deref(),
        )?;
        profile.apply_logging_environment(&mut command);
        if let Some(channels) = channels {
            channels.install(&mut command);
        } else {
            command.arg("--worker-loop-v3");
        }
        if matches!(
            build_products_namespace.transport,
            BuildProductsTransport::Daemon
        ) {
            // Idle major GC can occupy the retained heap when the next request
            // arrives. Allocation-driven GC and the daemon's memory limits
            // still govern this worker; finite direct compilers keep defaults.
            command.args(["+RTS", "-I0", "-RTS"]);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn().map_err(FrontendError::Io)?;
        // No fallible work or pipe extraction separates spawn from this owner.
        // Child retains its piped stdout; every later check unwinds through
        // Worker's bounded retirement and scratch-retention policy.
        let mut worker = Self {
            instance: worker_instance,
            trace_profile: profile,
            stdin: child.stdin.take(),
            child,
            build_products_namespace: build_products_namespace.take(),
            package_boot: None,
            _package_source: prepared.service_source.clone(),
            service_retirement,
        };
        if let Some(owner) = &worker.service_retirement {
            owner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .register(worker_instance, worker.child.id());
        }
        // One deadline covers the package proof and lane acknowledgement.
        // Rotation owns a fresh boot deadline after the old child is reaped.
        let deadline = startup_deadline.unwrap_or_else(|| Instant::now() + IO_TIMEOUT);
        let boot = (|| {
            let package = prepared
                .service_source
                .as_ref()
                .map(|source| {
                    let bytes = read_package_boot(worker.stdout(), deadline)?;
                    source.check_boot(&bytes, &worker_instance)
                })
                .transpose()?;
            if let Some(channels) = channels {
                channels.confirm_boot(worker.stdout(), deadline)?;
            }
            Ok(package)
        })();
        match boot {
            Ok(package) => worker.package_boot = package,
            Err(error) => return Err(worker.fail_boot(error)),
        }
        Ok(worker)
    }

    /// Keep boot refusal, exact process retirement and scratch settlement
    /// separate. A reaped child may still leave paths owned for cleanup retry.
    fn fail_boot(mut self, primary: io::Error) -> FrontendError {
        let retirement = self.abort();
        match retirement.worker {
            crate::CompilerWorkerRetirement::LaneRetired(_) => {
                unreachable!("boot owns the complete process")
            }
            crate::CompilerWorkerRetirement::WaitUnconfirmed(_) => {
                FrontendError::UnconfirmedWorkers {
                    retained: RetainedDaemonWorkers::new(vec![QuarantinedSlot {
                        worker: self,
                        retirement,
                        _resource_permit: None,
                        _admission_permit: None,
                        prior: Some(Box::new(FrontendError::Io(primary))),
                    }]),
                    prior: None,
                }
            }
            crate::CompilerWorkerRetirement::Reaped(status) => {
                let (failures, retained) = match self.build_products_namespace.cleanup_checked() {
                    Ok(()) => (Vec::new(), None),
                    Err(failures) => (
                        failures,
                        Some(RetainedCompilerScratch(
                            self.build_products_namespace.take(),
                        )),
                    ),
                };
                FrontendError::WorkerBoot {
                    primary,
                    status,
                    termination: retirement.termination,
                    failures,
                    retained,
                }
            }
        }
    }

    /// A slot may retain its warm disk products only after its former child
    /// has been reaped. Never start two writers in the same namespace.
    fn respawn(&mut self, prepared: &PreparedWorker) -> Result<(), FrontendError> {
        if self.observe_exit().map_err(FrontendError::Io)?.is_none() {
            return Err(FrontendError::Daemon(
                "cannot reuse compiler build products before worker is reaped".to_owned(),
            ));
        }
        // Pre-spawn failure leaves all paths with this reaped owner. Once
        // a child exists, even an unconfirmed boot carries the complete slot
        // namespace in that child; this old Worker then owns no cleanup paths.
        let replacement = Self::spawn_in_namespace(
            prepared,
            &mut self.build_products_namespace,
            self.service_retirement.clone(),
            None,
        )?;
        *self = replacement;
        Ok(())
    }

    #[allow(
        clippy::expect_used,
        reason = "the owning constructor configures Stdio::piped and retains stdout in Child"
    )]
    fn stdout(&mut self) -> &mut ChildStdout {
        self.child.stdout.as_mut().expect("worker stdout is piped")
    }
}

pub(crate) enum Interrupt {
    Process(u32),
    Lane(Arc<LaneOwner>),
}

impl Interrupt {
    fn stop(&self) -> io::Result<()> {
        match self {
            Self::Process(pid) => crate::process::kill_process(*pid),
            Self::Lane(task) => {
                task.retire();
                Ok(())
            }
        }
    }
}

pub(crate) trait WorkerTransport: Sized + Send {
    type Input: Write + AsRawFd;
    type Output: Read + AsFd + AsRawFd;
    fn stdin(&mut self) -> Result<&mut Self::Input, FrontendError>;
    fn stdout(&mut self) -> &mut Self::Output;
    fn pid(&self) -> u32;
    fn instance(&self) -> [u8; 32];
    fn lane(&self) -> usize;
    fn profile(&self) -> CompilerTraceProfile;
    fn interrupt(&self) -> io::Result<Interrupt>;
    fn place(&mut self, cwd: &Path, request: &mut ExtractRequest) -> Vec<u8>;
    fn abort_transaction(&mut self) -> WorkerAbortRetirement;

    fn begin_admission(&mut self, admission: AdmissionId) -> Result<(), FrontendError>;

    fn begin_frame(&mut self, frame: &[u8]) -> Result<(), FrontendError> {
        let stdin = self.stdin()?;
        stdin.write_all(frame).map_err(FrontendError::Io)?;
        stdin.flush().map_err(FrontendError::Io)?;
        let acknowledgement =
            read_exact_or_crash(self.stdout(), 1).map_err(daemon_frontend_error)?;
        if acknowledgement != [1] {
            return Err(FrontendError::Daemon(
                "worker rejected transaction protocol".to_owned(),
            ));
        }
        Ok(())
    }

    fn start_request(
        &mut self,
        cwd: &Path,
        request: &mut ExtractRequest,
        exchange: Option<&Exchange>,
    ) -> Result<Vec<u8>, FrontendError> {
        let placement_started = Instant::now();
        let diagnostics = self.place(cwd, request);
        let placement_ns = elapsed_ns(placement_started);
        let encoding_started = Instant::now();
        // Late product placement may lengthen paths. The worker checks actual
        // payload bytes, excluding both u32 length words.
        let bytes = encode_request(cwd, request);
        let payload_len = bytes.len() - 2 * std::mem::size_of::<u32>();
        if payload_len > MAX_REQUEST_FRAME_BYTES as usize {
            return Err(FrontendError::Daemon(format!(
                "worker request has {payload_len} payload bytes, limit is {MAX_REQUEST_FRAME_BYTES}"
            )));
        }
        tracing::info!(
            execution_layer = "request_preparation",
            phase = "compiler_request_preparation",
            stage = "worker_encoding",
            placement_ns,
            encoding_ns = elapsed_ns(encoding_started),
            worker_encoded_bytes = bytes.len() as u64,
            "compiler request prepared"
        );
        let stdin = self.stdin()?;
        let send = |writer: &mut dyn Write| -> io::Result<()> {
            writer.write_all(&[if exchange.is_some() {
                native_demand::REQUEST
            } else {
                TRANSACTION_REQUEST
            }])?;
            if let Some(exchange) = exchange {
                exchange.write(writer)?;
            }
            writer.write_all(&bytes)?;
            writer.flush()
        };
        match exchange {
            Some(exchange) => {
                let control = exchange.control(None);
                let mut writer = control.writer(stdin).map_err(FrontendError::Io)?;
                send(&mut writer).map_err(FrontendError::Io)?;
            }
            None => send(stdin).map_err(FrontendError::Io)?,
        }
        if self.profile() == CompilerTraceProfile::Full {
            tracing::debug!(
                target: RAW_COMPILER_DETAIL_TARGET,
                observed_ns = native_demand::monotonic_nanos().ok(),
                native_exchange = exchange.is_some(),
                "waiting for worker output"
            );
        }
        Ok(diagnostics)
    }

    fn request(
        &mut self,
        cwd: &Path,
        request: &mut ExtractRequest,
    ) -> Result<ReceivedCompilerDiagnostic, FrontendError> {
        if request.requires_native_demand() {
            return Err(FrontendError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "World preparation requires native demand exchange capability",
            )));
        }
        let diagnostics = self.start_request(cwd, request, None)?;
        let profile = self.profile();
        let response =
            read_worker_response(self.stdout(), profile).map_err(daemon_frontend_error)?;
        Self::finish_response(response, diagnostics)
    }

    fn finish_response(
        mut response: ReceivedCompilerDiagnostic,
        diagnostics: Vec<u8>,
    ) -> Result<ReceivedCompilerDiagnostic, FrontendError> {
        if diagnostics.is_empty() {
            return Ok(response);
        }
        check_response_size(
            response.stdout.len() as u64 + response.stderr.len() as u64 + diagnostics.len() as u64,
        )?;
        let mut combined = diagnostics;
        combined.extend_from_slice(&response.stderr);
        response.stderr = combined;
        Ok(response)
    }

    /// Relay only this active request's typed frames. The semantic resolver and
    /// input owner remain in the client; this worker owner only supervises IO.
    fn native_request<R: Read + AsRawFd>(
        &mut self,
        cwd: &Path,
        request: &mut ExtractRequest,
        exchange: &Exchange,
        client: &mut R,
        mut send_demand: impl FnMut(u64, u64, &[u8]) -> Result<(), FrontendError>,
    ) -> Result<ReceivedCompilerDiagnostic, FrontendError> {
        let control = exchange.control(None);
        control.checkpoint().map_err(FrontendError::Io)?;
        let diagnostics = self.start_request(cwd, request, Some(exchange))?;
        let trace_profile = self.profile();
        let mut protocol = native_demand::Protocol::relay(exchange.clone());
        protocol
            .budget
            .charge(diagnostics.len())
            .map_err(FrontendError::Io)?;
        loop {
            let mut reader = control.read(self.stdout()).map_err(FrontendError::Io)?;
            let mut tag = [0];
            reader.read_exact(&mut tag).map_err(FrontendError::Io)?;
            match tag[0] {
                TRANSACTION_OUTPUT => {
                    // Intermediate demand tags are not terminal response bytes.
                    if trace_profile == CompilerTraceProfile::Full {
                        trace_first_response_bytes(tag.len());
                    }
                    let response =
                        decode_response_with_budget(&mut reader, &mut protocol.budget.remaining)
                            .map_err(daemon_frontend_error)?;
                    control.checkpoint().map_err(FrontendError::Io)?;
                    protocol
                        .terminal(response.code == 0)
                        .map_err(FrontendError::Io)?;
                    return Self::finish_response(response, diagnostics);
                }
                native_demand::DEMAND => {
                    protocol
                        .ensure_demand_allowed()
                        .map_err(FrontendError::Io)?;
                    let observed = Exchange::read(&mut reader).map_err(FrontendError::Io)?;
                    let (stage, sequence) =
                        native_demand::read_coordinates(&mut reader).map_err(FrontendError::Io)?;
                    protocol
                        .demand(&observed, stage, sequence)
                        .map_err(FrontendError::Io)?;
                    let payload = protocol
                        .budget
                        .frame(&mut reader)
                        .map_err(FrontendError::Io)?;
                    send_demand(stage, sequence, &payload)?;
                    let output = self.stdout();
                    let mut client = ClientInput {
                        client,
                        worker: output.as_fd(),
                        deadline: control.instant().map_err(FrontendError::Io)?,
                    };
                    let reply = native_demand::read_reply(
                        &mut client,
                        exchange,
                        stage,
                        sequence,
                        &mut protocol.budget,
                    )
                    .map_err(FrontendError::Io)?;
                    protocol.reply(&reply);
                    control.checkpoint().map_err(FrontendError::Io)?;
                    native_demand::ensure_worker_quiet(self.stdout().as_fd())
                        .map_err(FrontendError::Io)?;
                    let stdin = self.stdin()?;
                    let mut writer = control.writer(stdin).map_err(FrontendError::Io)?;
                    native_demand::write_reply(&mut writer, exchange, stage, sequence, &reply)
                        .map_err(FrontendError::Io)?;
                }
                _ => {
                    return Err(FrontendError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected event during native demand request",
                    )))
                }
            }
        }
    }

    fn native_request_while_connected(
        &mut self,
        connection: &UnixStream,
        cwd: &Path,
        request: &mut ExtractRequest,
        deadline: Duration,
        exchange: &mut Exchange,
        handoff: &mut ClientHandoff,
    ) -> Result<ReceivedCompilerDiagnostic, FrontendError> {
        exchange
            .limit_deadline(deadline)
            .map_err(FrontendError::Io)?;
        let remaining = exchange
            .control(None)
            .remaining()
            .map_err(FrontendError::Io)?;
        let mut client = connection.try_clone().map_err(FrontendError::Io)?;
        let mut output = connection.try_clone().map_err(FrontendError::Io)?;
        let request_span = tracing::Span::current();
        let dispatcher = tracing::dispatcher::get_default(Clone::clone);
        self.operation_while_connected(connection, remaining, WorkerOperation::Request, |worker| {
            tracing::dispatcher::with_default(&dispatcher, || {
                let _entered = request_span.enter();
                worker.native_request(
                    cwd,
                    request,
                    exchange,
                    &mut client,
                    |stage, sequence, payload| {
                        handoff.send(&mut output, Some(exchange), |writer| {
                            native_demand::write_demand(writer, exchange, stage, sequence, payload)
                                .map_err(FrontendError::Io)
                        })
                    },
                )
            })
        })
    }

    fn begin_transaction_while_connected(
        &mut self,
        connection: &UnixStream,
        deadline: Duration,
        admission: AdmissionId,
    ) -> Result<(), FrontendError> {
        self.operation_while_connected(
            connection,
            deadline,
            WorkerOperation::BeginTransaction,
            |worker| worker.begin_admission(admission),
        )
    }

    fn request_while_connected(
        &mut self,
        connection: &UnixStream,
        cwd: &Path,
        request: &mut ExtractRequest,
        deadline: Duration,
    ) -> Result<ReceivedCompilerDiagnostic, FrontendError> {
        let request_span = tracing::Span::current();
        let dispatcher = tracing::dispatcher::get_default(Clone::clone);
        self.operation_while_connected(connection, deadline, WorkerOperation::Request, |worker| {
            tracing::dispatcher::with_default(&dispatcher, || {
                let _entered = request_span.enter();
                worker.request(cwd, request)
            })
        })
    }

    fn end_transaction_while_connected(
        &mut self,
        connection: &UnixStream,
        deadline: Duration,
    ) -> Result<(), FrontendError> {
        self.operation_while_connected(
            connection,
            deadline,
            WorkerOperation::EndTransaction,
            Self::end_transaction,
        )
    }

    /// Each worker operation has its own deadline and peer-disconnect monitor.
    /// Expiry or disconnect interrupts the transport and joins its blocked IO
    /// before the transaction owner replaces it. Other failures also settle
    /// through that owner's quarantine path. Waiting between client
    /// requests remains governed by the connection's existing idle policy.
    fn operation_while_connected<T: Send>(
        &mut self,
        connection: &UnixStream,
        deadline: Duration,
        operation: WorkerOperation,
        action: impl FnOnce(&mut Self) -> Result<T, FrontendError> + Send,
    ) -> Result<T, FrontendError> {
        let pid = self.pid();
        let interrupt = self.interrupt().map_err(FrontendError::Io)?;
        // Once a lane owns END, an EOF from the client cannot revoke its
        // cleanup. Interrupting a release while it waits on a sibling can
        // poison the shared compiler. Only the worker's ACK proves release;
        // the endpoint independently observes late cancellation.
        let draining_end = matches!(
            (&interrupt, operation),
            (Interrupt::Lane(_), WorkerOperation::EndTransaction)
        );
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            let (completed_tx, completed_rx) = std::sync::mpsc::sync_channel(1);
            scope.spawn(move || {
                // best-effort: the receiver may already have returned via the
                // deadline or disconnect branch below and dropped its end.
                completed_tx.send(action(self)).ok();
            });
            let mut disconnected_at = None;
            loop {
                match completed_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(result) => {
                        // A cancelled client can release request-local inputs
                        // before the worker's reply reaches this monitor.
                        // That reply does not make the abandoned request safe
                        // to reuse or classify as a normal completion.
                        if !draining_end && peer_disconnected(connection) {
                            if let Err(error) = interrupt.stop() {
                                tracing::warn!(pid, %error, "failed to interrupt disconnected worker transport");
                            }
                            return Err(FrontendError::WorkerClientDisconnected);
                        }
                        return result;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(FrontendError::Daemon(
                            "compiler worker operation monitor disconnected".to_owned(),
                        ));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                let elapsed = started.elapsed();
                if elapsed >= deadline {
                    if let Err(error) = interrupt.stop() {
                        tracing::warn!(pid, %error, "failed to interrupt deadline-exceeded compiler transport");
                    }
                    tracing::warn!(
                        ?operation,
                        worker_pid = pid,
                        elapsed_secs = elapsed.as_secs(),
                        deadline_secs = deadline.as_secs(),
                        "compiler worker operation deadline exceeded"
                    );
                    // Interruption unblocks whatever the worker was doing (a read
                    // or a write) so the monitor thread settles quickly; its
                    // own result is discarded in favor of a deadline error
                    // that names the bound, matching the disconnect branch's
                    // own definite report below.
                    // The relay may be waiting on this client, not the worker.
                    // Preserve the write half for exact retirement evidence.
                    connection.shutdown(Shutdown::Read).ok();
                    completed_rx.recv().ok();
                    return Err(FrontendError::Daemon(format!(
                        "compiler worker exceeded its {}s operation deadline ({operation:?})",
                        deadline.as_secs()
                    )));
                }
                if peer_disconnected(connection) {
                    // Use at most a quarter of the close budget for graceful
                    // release. A stuck END still needs half for lane retirement
                    // and the remainder for detection and terminal delivery.
                    let since = *disconnected_at.get_or_insert(elapsed);
                    if draining_end && elapsed - since < crate::endpoint::DIRECT_CLOSE_TIMEOUT / 4 {
                        continue;
                    }
                    if let Err(error) = interrupt.stop() {
                        tracing::warn!(pid, %error, "failed to interrupt disconnected worker transport");
                    }
                    // EOF caused by this retirement must not be classified as
                    // an independent worker failure. Drain the monitor before
                    // the slot replaces the pinned worker.
                    connection.shutdown(Shutdown::Read).ok();
                    completed_rx.recv().ok();
                    return Err(FrontendError::WorkerClientDisconnected);
                }
            }
        });
        result
    }

    fn end_transaction(&mut self) -> Result<(), FrontendError> {
        let stdin = self.stdin()?;
        stdin
            .write_all(&[TRANSACTION_END])
            .map_err(FrontendError::Io)?;
        stdin.flush().map_err(FrontendError::Io)?;
        let acknowledgement =
            read_exact_or_crash(self.stdout(), 1).map_err(daemon_frontend_error)?;
        if acknowledgement != [1] {
            return Err(FrontendError::Daemon(
                "worker did not close transaction".to_owned(),
            ));
        }
        Ok(())
    }
}

impl WorkerTransport for Worker {
    fn begin_admission(&mut self, _: AdmissionId) -> Result<(), FrontendError> {
        self.begin_transaction()
    }

    type Input = ChildStdin;
    type Output = ChildStdout;
    fn stdin(&mut self) -> Result<&mut Self::Input, FrontendError> {
        self.stdin
            .as_mut()
            .ok_or_else(|| FrontendError::Daemon("worker stdin is closed".into()))
    }
    fn stdout(&mut self) -> &mut Self::Output {
        Worker::stdout(self)
    }
    fn pid(&self) -> u32 {
        self.child.id()
    }
    fn instance(&self) -> [u8; 32] {
        self.instance
    }
    fn lane(&self) -> usize {
        0
    }
    fn profile(&self) -> CompilerTraceProfile {
        self.trace_profile
    }
    fn interrupt(&self) -> io::Result<Interrupt> {
        Ok(Interrupt::Process(self.pid()))
    }
    fn place(&mut self, cwd: &Path, request: &mut ExtractRequest) -> Vec<u8> {
        self.build_products_namespace.place(cwd, request)
    }
    fn abort_transaction(&mut self) -> WorkerAbortRetirement {
        self.abort()
    }
}

impl Worker {
    pub(crate) fn begin_transaction(&mut self) -> Result<(), FrontendError> {
        self.begin_frame(&[1])
    }

    fn settle_serial(
        &mut self,
        policy: &ProcessPolicy<'_>,
        prepared: &PreparedWorker,
        persistent: bool,
        release: WorkerRelease,
        served: &mut u64,
        followed_rotation: &mut bool,
        early_replacements: &mut u64,
    ) -> Result<std::ops::ControlFlow<()>, FrontendError> {
        use std::ops::ControlFlow;
        if matches!(release, WorkerRelease::Ended { .. }) {
            if !policy.settle(self.pid(), *served, release, true, early_replacements) {
                return Ok(ControlFlow::Continue(()));
            }
            if !persistent {
                return Ok(ControlFlow::Break(()));
            }
        } else {
            policy
                .resources
                .retire_process(policy.slot, ProcessState::Draining);
        }
        self.replace_serial(policy, prepared, served, followed_rotation)?;
        Ok(ControlFlow::Continue(()))
    }

    fn replace_serial(
        &mut self,
        policy: &ProcessPolicy<'_>,
        prepared: &PreparedWorker,
        served: &mut u64,
        followed_rotation: &mut bool,
    ) -> Result<(), FrontendError> {
        self.shutdown_for_rotation()?;
        self.respawn(prepared)?;
        policy.boot(self);
        *served = 0;
        *followed_rotation = true;
        Ok(())
    }

    fn observe_exit(&mut self) -> io::Result<Option<crate::CompilerProcessExit>> {
        self.child
            .try_wait()
            .and_then(crate::CompilerProcessExit::observed)
    }

    fn is_running(&mut self) -> bool {
        match self.observe_exit() {
            Ok(status) => status.is_none(),
            Err(error) => {
                // Failed observation can trigger a drain, never authorize reuse.
                tracing::warn!(worker_pid = self.child.id(), %error, "worker status unavailable, draining");
                false
            }
        }
    }

    fn record_reaped(&self) {
        if let Some(owner) = &self.service_retirement {
            owner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reaped(self.instance, self.child.id());
        }
    }

    pub(crate) fn abort(&mut self) -> WorkerAbortRetirement {
        use crate::endpoint::CompilerIoCause;
        drop(self.stdin.take());
        let termination = self.child.kill().map_err(|error| {
            tracing::warn!(%error, "failed to kill aborted compiler worker");
            CompilerIoCause::from(&error)
        });
        let worker = observe_aborted_worker(
            || self.child.try_wait(),
            Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
        );
        if matches!(&worker, crate::CompilerWorkerRetirement::Reaped(_)) {
            self.record_reaped();
        }
        let retirement = WorkerAbortRetirement {
            termination,
            worker,
        };
        tracing::debug!(termination = ?retirement.termination,
            worker_retirement = ?retirement.worker, "aborted compiler worker retirement observed");
        retirement
    }

    /// Close and reap this exact child without ending the slot's scratch owner.
    fn reap_confirmed(&mut self) -> Result<crate::CompilerProcessExit, FrontendError> {
        drop(self.stdin.take());
        match observe_aborted_worker(
            || self.child.try_wait(),
            Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
        ) {
            crate::CompilerWorkerRetirement::LaneRetired(_) => unreachable!("reaping a process"),
            crate::CompilerWorkerRetirement::Reaped(status) => {
                self.record_reaped();
                Ok(status)
            }
            crate::CompilerWorkerRetirement::WaitUnconfirmed(cause) => {
                Err(FrontendError::WorkerWait(match cause.raw_os_error {
                    Some(code) => io::Error::from_raw_os_error(code),
                    None => io::Error::new(cause.kind, cause.message),
                }))
            }
        }
    }

    /// Only a successful orderly shutdown can pass warm scratch to a
    /// successor. A lost or aborted child must first be reaped and cleaned.
    fn shutdown_for_rotation(&mut self) -> Result<(), FrontendError> {
        let orderly = self.is_running();
        let status = self.reap_confirmed()?;
        if !status.success() {
            tracing::warn!(worker_pid = self.child.id(), %status, "compiler worker failed during rotation");
        }
        if !status.success() || !orderly {
            self.discard_reaped(status)?;
        }
        Ok(())
    }

    /// The transaction has already reported this abort, or rotation handled
    /// the worker loss. Scratch settlement remains an independent obligation.
    fn discard_reaped(&mut self, status: crate::CompilerProcessExit) -> Result<(), FrontendError> {
        self.build_products_namespace
            .cleanup_checked()
            .map_err(|failures| {
                if status.success() {
                    FrontendError::ScratchCleanup { status, failures }
                } else {
                    FrontendError::WorkerClose {
                        status,
                        scratch: failures,
                    }
                }
            })
    }

    /// Direct frontend success and final slot shutdown prove both retirement
    /// of the exact worker and checked cleanup of this owner's scratch.
    pub(crate) fn shutdown_confirmed(&mut self) -> Result<(), FrontendError> {
        let status = self.reap_confirmed()?;
        self.discard_reaped(status)?;
        if !status.success() {
            return Err(FrontendError::WorkerClose {
                status,
                scratch: Vec::new(),
            });
        }
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.observe_exit(), Ok(Some(_))) {
            self.abort();
        }
        if matches!(self.observe_exit(), Ok(Some(_))) {
            self.record_reaped();
            self.build_products_namespace.cleanup();
        } else {
            tracing::warn!(
                worker_pid = self.child.id(),
                "retaining compiler scratch products because worker was not reaped"
            );
        }
    }
}

/// A `PathBuf` from raw wire bytes — used only by the fake-daemon test
/// harness (never on the hot path; every real caller builds `Path`/`PathBuf`
/// from Rust-side values, never from decoded wire bytes).
#[cfg(test)]
fn path_from_bytes(bytes: Vec<u8>) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStringExt;
    std::path::PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(test)]
#[path = "response_properties.rs"]
mod response_properties;

#[cfg(test)]
mod tests {
    fn test_admission(value: u64) -> AdmissionId {
        AdmissionId(NonZeroU64::new(value).unwrap())
    }

    use super::*;
    use crate::worker_test_inputs::{PRODUCER_SHAPE_LOG, WORKER_SERVER_SOURCE};

    fn test_request(argv: &[OsString]) -> ExtractRequest {
        ExtractRequest::from_cli(argv).unwrap()
    }

    fn execute_test_request(
        socket: &Path,
        epoch: &[u8; 32],
        cwd: &Path,
        argv: &[OsString],
    ) -> Result<Output, DaemonError> {
        super::execute(socket, epoch, cwd, &test_request(argv))
    }

    fn execute_test_transaction_request(
        transaction: &mut DaemonTransaction,
        cwd: &Path,
        argv: &[OsString],
    ) -> Result<Output, DaemonError> {
        super::execute_transaction_request(transaction, cwd, &test_request(argv))
    }

    #[test]
    fn listener_wakes_for_a_connection_before_its_retirement_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("listener.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let retire = AtomicBool::new(false);
        let (idle, waiting) = std::sync::mpsc::sync_channel(0);
        let server = std::thread::spawn(move || {
            assert!(accept_ready(&listener, &retire, 0).unwrap().is_none());
            idle.send(()).unwrap();
            // The client's guard expires before the idle retirement check.
            let mut connection = accept_ready(&listener, &retire, 15_000)
                .unwrap()
                .expect("connection woke the listener");
            connection.write_all(b"ready").unwrap();
        });
        waiting.recv().unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ack = [0; 5];
        client.read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"ready");
        server.join().unwrap();
    }

    #[test]
    fn listener_leaves_a_ready_connection_for_backlog_retirement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("listener.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let retire = AtomicBool::new(false);
        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(STOP).unwrap();
        retire.store(true, Ordering::Release);
        assert!(accept_ready(&listener, &retire, 0).unwrap().is_none());
        let (mut pending, _) = listener.accept().unwrap();
        let mut request = [0; 8];
        pending.read_exact(&mut request).unwrap();
        assert_eq!(&request, STOP);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn listener_hangup_is_an_error_instead_of_an_idle_retry() {
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("listener.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        // SAFETY: the listener owns the open socket throughout shutdown.
        assert_eq!(
            unsafe { libc::shutdown(listener.as_raw_fd(), libc::SHUT_RDWR) },
            0
        );
        let error = accept_ready(&listener, &AtomicBool::new(false), 0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn attempted_socket_acquisition_requires_positive_retirement() {
        let (complete, error) = ServiceSocket::NotAttempted.retire();
        assert!(complete);
        assert!(error.is_none());
        let (complete, error) = ServiceSocket::Binding.retire();
        assert!(!complete);
        assert!(
            error.is_some(),
            "missing returned owner after attempted bind is uncertainty"
        );
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("owned.sock");
        let mut owner = ServiceSocket::NotAttempted;
        owner.bind(&path).unwrap();
        assert!(path.exists());
        let (complete, error) = owner.retire();
        assert!(complete);
        assert!(error.is_none());
        assert!(!path.exists());
    }

    #[test]
    fn slot_replacement_preserves_unresolved_prior_obligations() {
        let mut slot = SlotRetirement::default();
        slot.register([1; 32], 10);
        slot.register([2; 32], 20);
        slot.reaped([2; 32], 20);
        assert_eq!(slot.current, None);
        assert_eq!(slot.outstanding.len(), 1);
        slot.reaped([1; 32], 11);
        assert_eq!(
            slot.outstanding.len(),
            1,
            "foreign process cannot settle prior obligation"
        );
        slot.reaped([1; 32], 10);
        assert!(slot.outstanding.is_empty());
        for n in 0..100 {
            slot.register([3; 32], n);
            slot.reaped([3; 32], n);
        }
        assert!(
            slot.outstanding.is_empty(),
            "successful rotations retain no history"
        );
    }

    #[test]
    fn compiler_capture_selection_defaults_to_summaries_and_preserves_full_opt_in() {
        for (profile, timing, expected) in [
            (None, None, CompilerTraceProfile::Minimal),
            (None, Some("0"), CompilerTraceProfile::Minimal),
            (None, Some("1"), CompilerTraceProfile::Full),
            (Some("minimal"), Some("1"), CompilerTraceProfile::Minimal),
            (Some("full"), Some("0"), CompilerTraceProfile::Full),
        ] {
            let selected = CompilerTraceProfile::select(profile, timing).unwrap();
            assert_eq!(selected, expected);
            let env = selected.environment();
            assert_eq!(env[0].1, selected.name());
            assert_eq!(
                env[1].1,
                if selected == CompilerTraceProfile::Full {
                    "1"
                } else {
                    "0"
                }
            );
            assert_eq!(env[2].1, "1");
            assert_eq!(
                selected.default_log_level(),
                if selected == CompilerTraceProfile::Full {
                    "debug"
                } else {
                    "off"
                }
            );
        }
        assert!(CompilerTraceProfile::select(Some("unknown"), None).is_err());
    }

    #[test]
    fn compiler_trace_profile_preserves_explicit_worker_log_level() {
        let mut command = crate::process::command("worker");
        command.env("TIDEPOOL_LOG", "trace");
        CompilerTraceProfile::Full.apply_logging_environment(&mut command);
        assert_eq!(
            command.get_envs().find(|(name, _)| *name == "TIDEPOOL_LOG"),
            Some((
                std::ffi::OsStr::new("TIDEPOOL_LOG"),
                Some(std::ffi::OsStr::new("trace"))
            ))
        );
    }

    #[test]
    fn retained_trace_backpressure_preserves_every_row_and_flushes_on_shutdown() {
        use std::sync::{atomic::AtomicUsize, mpsc, Arc};

        struct GatedWriter {
            bytes: Arc<Mutex<Vec<u8>>>,
            entered: Option<mpsc::Sender<()>>,
            release: mpsc::Receiver<()>,
            flushes: Arc<AtomicUsize>,
        }

        impl Write for GatedWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if let Some(entered) = self.entered.take() {
                    entered.send(()).unwrap();
                    self.release
                        .recv_timeout(Duration::from_secs(5))
                        .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error))?;
                }
                self.bytes.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                self.flushes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let flushes = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (mut writer, guard) = retained_trace_appender(
            GatedWriter {
                bytes: Arc::clone(&bytes),
                entered: Some(entered_tx),
                release: release_rx,
                flushes: Arc::clone(&flushes),
            },
            1,
        );
        let errors = writer.error_counter();
        writer.write_all(b"work:first\n").unwrap();
        entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        // The worker is blocked in the first write and this fills its one slot.
        writer.write_all(b"work:queued\n").unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let producer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            writer.write_all(b"complete\n").unwrap();
            // A burst also exercises repeated saturation after the gate opens.
            for _ in 0..256 {
                writer.write_all(b"retained\n").unwrap();
            }
            finished_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(
            finished_rx.recv_timeout(Duration::from_millis(30)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "the full queue must apply backpressure rather than discard rows"
        );
        release_tx.send(()).unwrap();
        finished_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        producer.join().unwrap();
        // Guard shutdown drains queued rows; NonBlocking::flush itself is a noop.
        drop(guard);
        let mut expected = b"work:first\nwork:queued\ncomplete\n".to_vec();
        for _ in 0..256 {
            expected.extend_from_slice(b"retained\n");
        }
        assert_eq!(*bytes.lock().unwrap(), expected);
        assert!(flushes.load(Ordering::SeqCst) > 0);
        assert_eq!(errors.dropped_lines(), 0);
    }

    #[test]
    fn retained_trace_resumes_interrupted_writes_and_flushes_without_duplicating_a_prefix() {
        #[derive(Default)]
        struct InterruptedOnce {
            bytes: Vec<u8>,
            writes: usize,
            flushes: usize,
        }

        impl Write for InterruptedOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                match self.writes {
                    1 => self.bytes.write(&bytes[..2]),
                    2 => Err(io::ErrorKind::Interrupted.into()),
                    _ => self.bytes.write(bytes),
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                self.flushes += 1;
                if self.flushes == 1 {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(())
                }
            }
        }

        let mut writer = RetainedTraceWriter {
            writer: InterruptedOnce::default(),
            failure: None,
        };
        // Raw writes make the regression bounded. A permanently interrupted
        // writer would keep write_all retrying the second prefix forever.
        assert_eq!(writer.write(b"work\n").unwrap(), 2);
        assert_eq!(writer.write(b"rk\n").unwrap(), 3);
        writer.flush().unwrap();
        assert_eq!(writer.write(b"done\n").unwrap(), 5);
        assert_eq!(writer.writer.flushes, 2);
        assert_eq!(writer.writer.bytes, b"work\ndone\n");
    }

    #[test]
    fn retained_trace_partial_failure_cannot_resume_with_a_completion() {
        struct PartialFailure {
            bytes: Vec<u8>,
            calls: usize,
        }

        impl Write for PartialFailure {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.calls += 1;
                match self.calls {
                    1 => {
                        self.bytes.extend_from_slice(&bytes[..2]);
                        Ok(2)
                    }
                    2 => Err(io::Error::other("injected write failure")),
                    _ => {
                        self.bytes.extend_from_slice(bytes);
                        Ok(bytes.len())
                    }
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut writer = RetainedTraceWriter {
            writer: PartialFailure {
                bytes: Vec::new(),
                calls: 0,
            },
            failure: None,
        };
        assert!(writer.write_all(b"work\n").is_err());
        assert!(writer.write_all(b"complete\n").is_err());
        assert!(writer.flush().is_err());
        assert_eq!(writer.writer.bytes, b"wo");
        assert_eq!(writer.writer.calls, 2);
    }

    #[test]
    fn retained_trace_zero_write_cannot_resume_with_a_completion() {
        struct ZeroOnce(bool);

        impl Write for ZeroOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, false) {
                    Ok(0)
                } else {
                    Ok(bytes.len())
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut writer = RetainedTraceWriter {
            writer: ZeroOnce(true),
            failure: None,
        };
        assert_eq!(
            writer.write_all(b"work\n").unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert!(writer.write_all(b"complete\n").is_err());
    }

    #[test]
    fn retained_trace_flush_failure_cannot_resume_with_a_completion() {
        struct FlushFailure(Vec<u8>);

        impl Write for FlushFailure {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("injected flush failure"))
            }
        }

        let mut writer = RetainedTraceWriter {
            writer: FlushFailure(Vec::new()),
            failure: None,
        };
        writer.write_all(b"work\n").unwrap();
        assert!(writer.flush().is_err());
        assert!(writer.write_all(b"complete\n").is_err());
        assert_eq!(writer.writer.0, b"work\n");
    }

    fn admission_capacity(cpus: usize, memory_mb: u64) -> crate::resources::ResourceCapacity {
        crate::resources::ResourceCapacity {
            cpus,
            memory_mb,
            available_mb: None,
        }
    }

    #[test]
    fn serial_configuration_progresses_foreground_and_refuses_preparation_immediately() {
        let resources = ResourceAdmission::new(1, WARM_WORKER_MB);
        let capacity = admission_capacity(1, WARM_WORKER_MB);
        assert_eq!(
            resources.refusal(CompileWorkload::Preparation, capacity),
            Some(CapacityRefusal::PreparationUnsupported)
        );
        assert_eq!(
            resources.refusal(CompileWorkload::Foreground, capacity),
            None
        );
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(
            foreground.grant,
            ExecutionGrant {
                jobs: 1,
                capabilities: 1
            }
        );
        drop(foreground);
        assert!(resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .is_some());
        let two_workers = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        assert_eq!(
            two_workers.refusal(
                CompileWorkload::Preparation,
                admission_capacity(1, 2 * WARM_WORKER_MB)
            ),
            Some(CapacityRefusal::PreparationUnsupported)
        );
        assert!(validate_worker_footprint(1, WARM_WORKER_MB).is_ok());
        assert!(validate_worker_footprint(1, WARM_WORKER_MB - 1).is_err());
        assert!(validate_worker_footprint(3, 2 * WARM_WORKER_MB).is_err());
    }

    #[test]
    fn preparation_distinguishes_a_draining_sibling_from_a_fixed_rts_limit() {
        let resources = ResourceAdmission::with_lanes(2, 2, 2, 2 * WARM_WORKER_MB, 2, 4);
        // The host gained two CPUs after both processes started with -N2.
        let capacity = admission_capacity(4, 2 * WARM_WORKER_MB);
        let prepare = || resources.reserve(CompileWorkload::Preparation, capacity, None);
        let foreground = || resources.acquire_with_capacity(CompileWorkload::Foreground, capacity);
        let background = prepare().ok().unwrap();
        assert_eq!((background.slot, background.grant.jobs), (2, 2));
        let first = foreground().unwrap();
        assert_eq!((first.slot, first.grant.jobs), (0, 2));
        resources.retire_process(1, ProcessState::Draining);
        drop((background, first));
        assert!(matches!(prepare(), Err(AdmissionBlock::Busy(_))));

        resources.retire_process(1, ProcessState::Released);
        assert!(matches!(
            prepare(),
            Err(AdmissionBlock::Refuse(
                CapacityRefusal::PreparationUnsupported
            ))
        ));
        assert_eq!(foreground().unwrap().grant.jobs, 2);
    }

    #[test]
    fn shared_lanes_charge_one_resident_and_follow_process_affinity() {
        let capacity = admission_capacity(6, 2 * WARM_WORKER_MB);
        let resources =
            ResourceAdmission::with_lanes(2, 2, capacity.cpus, 2 * WARM_WORKER_MB, 2, 4);
        resources.publish_process(1, [7; 32], 0);
        let hint = crate::CompilerWorkerLocation::started([0; 32], 1, [7; 32]);
        let acquire =
            || resources.acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint));
        let first = acquire().unwrap();
        let second = acquire().unwrap();
        let spill = acquire().unwrap();
        assert_eq!((first.slot, second.slot, spill.slot), (2, 3, 0));
        assert!(acquire().is_none());
        drop(second);
        assert_eq!(acquire().unwrap().slot, 3);

        // Plenty of CPU remains, but neither lane is available. Once the
        // second finishes it must be usable immediately by the next job.
        let resources = ResourceAdmission::with_lanes(1, 2, capacity.cpus, WARM_WORKER_MB, 1, 1);
        let acquire = |workload| resources.acquire_with_capacity(workload, capacity);
        let background = acquire(CompileWorkload::Preparation).unwrap();
        let first = acquire(CompileWorkload::Foreground).unwrap();
        assert_eq!((first.slot, background.slot), (0, 1));
        assert!(acquire(CompileWorkload::Foreground).is_none());
        drop(background);
        assert_eq!(acquire(CompileWorkload::Foreground).unwrap().slot, 1);
    }

    #[test]
    fn shared_lanes_obey_their_rts_pool_and_drain_as_one_process() {
        let capacity = admission_capacity(16, 2 * WARM_WORKER_MB);
        let resources =
            ResourceAdmission::with_lanes(2, 2, capacity.cpus, 2 * WARM_WORKER_MB, 2, 4);
        resources.publish_process(0, [1; 32], 0);
        resources.publish_process(1, [2; 32], 0);
        let acquire = |workload| resources.acquire_with_capacity(workload, capacity);
        let first = acquire(CompileWorkload::Preparation).unwrap();
        assert_eq!((first.slot, first.grant.jobs), (1, 2));
        let full = acquire(CompileWorkload::Preparation).unwrap();
        assert_eq!((full.slot, full.grant.jobs), (2, 4));
        let fg = acquire(CompileWorkload::Foreground).unwrap();
        assert_eq!((fg.slot, fg.grant.jobs), (0, 2));
        // The fourth lane has no capabilities and the host has eight to spare.
        assert!(acquire(CompileWorkload::Foreground).is_none());
        resources.retire_process(0, ProcessState::Draining);
        drop(first);
        assert!(acquire(CompileWorkload::Foreground).is_none());
        drop(full);
        let hint = crate::CompilerWorkerLocation::started([0; 32], 0, [1; 32]);
        let spill = resources
            .acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
            .unwrap();
        assert_eq!(spill.slot, 2);
        drop(fg);
        resources.publish_process(0, [3; 32], 0);
        assert_eq!(acquire(CompileWorkload::Foreground).unwrap().slot, 0);
    }

    #[test]
    fn affinity_prefers_matching_idle_workers_before_queueing() {
        let resources = ResourceAdmission::with_limits(3, 10 * WARM_WORKER_MB, 2, 4);
        let capacity = admission_capacity(16, 10 * WARM_WORKER_MB);
        for (slot, instance) in [[1; 32], [2; 32], [3; 32]].into_iter().enumerate() {
            resources.publish_process(slot, instance, 0);
        }
        let hint = crate::CompilerWorkerLocation::started([7; 32], 1, [2; 32]);
        let preferred = resources
            .acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
            .unwrap();
        assert_eq!(
            preferred.slot, 1,
            "an eligible hint precedes the idle foreground default"
        );
        let fallback = resources
            .acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
            .unwrap();
        assert_eq!(
            fallback.slot, 0,
            "busy affinity immediately uses ordinary admission"
        );
        assert_eq!(preferred.grant, fallback.grant);
        drop((preferred, fallback));
        for hint in [
            crate::CompilerWorkerLocation::started([7; 32], 1, [99; 32]),
            crate::CompilerWorkerLocation::started([7; 32], u32::MAX, [2; 32]),
        ] {
            let fallback = resources
                .acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
                .unwrap();
            assert_eq!(fallback.slot, 0);
        }
        let reserved = crate::CompilerWorkerLocation::started([7; 32], 0, [1; 32]);
        let preparation = resources
            .acquire_with_affinity(CompileWorkload::Preparation, capacity, Some(&reserved))
            .unwrap();
        assert_eq!(
            preparation.slot, 1,
            "affinity cannot consume the foreground reserve"
        );
        assert_eq!(preparation.grant.jobs, 4);
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(foreground.slot, 0);
        assert_eq!(foreground.grant.jobs, 2);
    }

    #[test]
    fn pending_affinity_requires_a_live_foreground_instance_and_one_global_grant() {
        let resources = ResourceAdmission::new(3, 3 * WARM_WORKER_MB);
        let capacity = admission_capacity(16, 3 * WARM_WORKER_MB);
        for slot in 0..3 {
            resources.publish_process(slot, [slot as u8; 32], 0);
        }
        let first = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        let spill = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        let preparation = resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .unwrap();
        assert_eq!((first.slot, spill.slot, preparation.slot), (0, 1, 2));
        let queued = |slot, instance| {
            let hint = crate::CompilerWorkerLocation::started([7; 32], slot, [instance; 32]);
            resources.acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
        };
        assert_eq!(queued(1, 99).unwrap().slot, 0, "stale instance");
        assert_eq!(
            queued(2, 2).unwrap().slot,
            0,
            "never wait behind preparation"
        );
        let pending = queued(1, 1).unwrap();
        assert_eq!(pending.slot, 1);
        assert_eq!(pending.grant, spill.grant);
        assert!(queued(0, 0).is_none(), "one pending grant across all slots");
        drop(first);
        let available = queued(1, 1).unwrap();
        assert_eq!(
            available.slot, 0,
            "the pending job cannot strand an idle worker"
        );
        drop(spill);
        assert_eq!(
            queued(1, 1).unwrap().slot,
            1,
            "predecessor release restores queue capacity"
        );
        drop((pending, preparation, available));
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
    }

    #[test]
    fn typed_resource_refusal_is_known_unsubmitted_without_retry_or_rebind() {
        let dir = tempfile::tempdir().unwrap();
        for transaction in [false, true] {
            let socket = dir.path().join(if transaction {
                "transaction.sock"
            } else {
                "request.sock"
            });
            let listener = UnixListener::bind(&socket).unwrap();
            let server = std::thread::spawn(move || {
                let (mut connection, _) = listener.accept().unwrap();
                let mut header = [0; 40];
                connection.read_exact(&mut header).unwrap();
                if transaction {
                    assert_eq!(&header[..8], TRANSACTION);
                    assert_eq!(read_exact_or_crash(&mut connection, 1).unwrap(), [1]);
                    assert_eq!(read_exact_or_crash(&mut connection, 1).unwrap(), [0]);
                } else {
                    assert_eq!(&header[..8], REQUEST);
                    read_request(&mut connection).unwrap();
                }
                connection
                    .write_all(&[
                        CAPACITY_REFUSAL,
                        CapacityRefusal::PreparationUnsupported.wire_tag(),
                    ])
                    .unwrap();
            });
            let error = if transaction {
                begin_transaction_for_workload(
                    &socket,
                    &[7; 32],
                    CompileWorkload::Preparation,
                    None,
                )
                .unwrap_err()
            } else {
                super::execute(
                    &socket,
                    &[7; 32],
                    Path::new("/tmp"),
                    &ExtractRequest::default(),
                )
                .unwrap_err()
            };
            server.join().unwrap();
            assert!(matches!(
                error,
                DaemonError::CapacityRefusal(CapacityRefusal::PreparationUnsupported)
            ));
            assert!(error.is_not_accepted());
            assert!(!error.permits_rebind());
            assert!(!error.was_accepted());
        }
    }

    #[test]
    fn preparation_reserves_stable_warm_foreground_slot_and_aggregate_cpus() {
        let resources = ResourceAdmission::with_limits(3, 3 * WARM_WORKER_MB, 2, 16);
        let capacity = admission_capacity(32, 3 * WARM_WORKER_MB);
        let first = resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .unwrap();
        let second = resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .unwrap();
        assert_eq!((first.slot, second.slot), (1, 2));
        assert_eq!((first.grant.jobs, second.grant.jobs), (16, 14));
        assert!(resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .is_none());
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(foreground.slot, 0);
        assert_eq!(foreground.grant.capabilities, 2);
        assert_eq!(resources.usage.lock().unwrap().cpus, 32);
        drop(foreground);
        assert!(resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .is_none());
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(foreground.slot, 0);
        drop((first, second, foreground));
        assert_eq!(resources.usage.lock().unwrap().cpus, 0);
    }

    #[test]
    fn queued_foreground_grants_cannot_loan_preparation_the_reserved_cpu_budget() {
        let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        let capacity = admission_capacity(5, 2 * WARM_WORKER_MB);
        let first = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        let spill = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        let queued = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!((first.slot, spill.slot, queued.slot), (0, 1, 0));
        assert_eq!(
            (
                first.grant.capabilities,
                spill.grant.capabilities,
                queued.grant.capabilities
            ),
            (2, 2, 1)
        );
        drop((first, spill));

        let preparation = resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .unwrap();
        assert_eq!(preparation.slot, 1);
        assert_eq!(
            preparation.grant.capabilities, 3,
            "preparation cannot borrow the CPU missing from an immutable foreground grant"
        );
        drop(queued);
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(foreground.slot, 0);
        assert_eq!(
            foreground.grant.capabilities, 2,
            "the full foreground allowance remains available after predecessor cleanup"
        );
        assert_eq!(resources.usage.lock().unwrap().cpus, 5);
        drop((preparation, foreground));
        let usage = resources.usage.lock().unwrap();
        assert_eq!(usage.cpus, 0);
        assert_eq!(usage.preparation_cpus, 0);
        assert_eq!(usage.grant_count(None), 0);
    }

    #[test]
    fn pool_pressure_drains_once_and_readmits_without_losing_the_sibling() {
        let budget = 3 * WARM_WORKER_MB;
        for lanes in [1, 2] {
            let resources = ResourceAdmission::with_lanes(3, lanes, 8, budget, 2, 4);
            for slot in 0..3 {
                resources.publish_process(slot, [slot as u8; 32], WARM_WORKER_MB);
            }
            let observe = |capacity| {
                let (connection, mut client) = UnixStream::pair().unwrap();

                let (mut dispatcher, _receivers) =
                    JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
                dispatcher.next = Some(test_admission(12));
                let admission = dispatcher.admit_now(
                    CompileWorkload::Foreground,
                    Job::Transaction(connection, None),
                    capacity,
                );
                assert_eq!(dispatcher.next, Some(test_admission(12)));
                assert!(matches!(admission, Admission::Continue));

                let mut bytes = Vec::new();
                client.read_to_end(&mut bytes).unwrap();
                bytes
            };
            let plenty = admission_capacity(8, budget);
            let high = WARM_WORKER_MB + 1;
            assert!(resources.settle_process(0, Some(high), 2 * WARM_WORKER_MB, false, true));
            assert_eq!(observe(plenty), [BUSY]);
            // The retiring process keeps its excess charge through reap.
            assert!(!resources.settle_process(
                1,
                Some(WARM_WORKER_MB),
                WARM_WORKER_MB,
                false,
                true
            ));
            assert!(resources
                .acquire_with_capacity(CompileWorkload::Preparation, plenty)
                .is_none());
            resources.publish_process(0, [9; 32], 100);
            assert_eq!(
                observe(admission_capacity(8, WARM_WORKER_MB - 101)),
                [
                    CAPACITY_REFUSAL,
                    CapacityRefusal::MemoryUnavailable.wire_tag()
                ]
            );
            let foreground = resources
                .acquire_with_capacity(CompileWorkload::Foreground, plenty)
                .unwrap();
            let prep = resources
                .acquire_with_capacity(CompileWorkload::Preparation, plenty)
                .unwrap();
            assert_ne!(foreground.slot, prep.slot);
        }
    }

    #[test]
    fn draining_process_cannot_hold_the_foreground_reservation() {
        let budget = 3 * WARM_WORKER_MB;
        let resources = ResourceAdmission::with_lanes(3, 1, 8, budget, 2, 2);
        let capacity = admission_capacity(8, budget);
        let occupied = resources
            .acquire_with_capacity(CompileWorkload::Preparation, capacity)
            .unwrap();
        assert_eq!(occupied.slot, 1);
        resources.retire_process(0, ProcessState::Draining);
        assert!(matches!(
            resources.reserve(CompileWorkload::Preparation, capacity, None),
            Err(AdmissionBlock::Busy(_))
        ));
        assert_eq!(
            resources
                .acquire_with_capacity(CompileWorkload::Foreground, capacity)
                .unwrap()
                .slot,
            2
        );
        drop(occupied);
        resources.retire_process(1, ProcessState::Draining);
        assert!(matches!(
            resources.reserve(CompileWorkload::Preparation, capacity, None),
            Err(AdmissionBlock::Busy(_))
        ));
        resources.publish_process(0, [1; 32], 0);
        assert_eq!(
            resources
                .acquire_with_capacity(CompileWorkload::Preparation, capacity)
                .unwrap()
                .slot,
            2
        );
    }

    #[test]
    fn shared_peak_is_rechecked_after_the_last_client_finishes() {
        let memory = 3 * WARM_WORKER_MB;
        let resources = ResourceAdmission::with_lanes(2, 2, 8, memory, 2, 4);
        let capacity = admission_capacity(8, memory);
        let hint = crate::CompilerWorkerLocation::started([0; 32], 0, [7; 32]);
        let acquire = || {
            resources
                .acquire_with_affinity(CompileWorkload::Foreground, capacity, Some(&hint))
                .unwrap()
                .slot
        };
        resources.publish_process(0, [7; 32], WARM_WORKER_MB);
        resources.publish_process(1, [8; 32], WARM_WORKER_MB);
        let ceiling = WARM_WORKER_MB + 1024;
        // An explicit asymmetric ceiling can spend genuine slack.
        assert!(!resources.settle_process(0, Some(ceiling), ceiling, false, true));
        assert_eq!(acquire(), 0);
        // A high sample blocks fresh grants to this process during drain.
        assert!(!resources.settle_process(0, Some(ceiling + 1), ceiling, false, false));
        assert_eq!(acquire(), 2);
        assert!(!resources.settle_process(0, Some(ceiling), ceiling, false, true));
        assert_eq!(acquire(), 0);
        // Unreadable settlement cannot establish a smaller footprint.
        assert!(resources.settle_process(0, None, ceiling, false, true));
        assert_eq!(resources.usage.lock().unwrap().processes[0].rss_mb, ceiling);
        assert_eq!(acquire(), 2);
    }

    #[test]
    fn a_disconnected_queue_refuses_the_unaccepted_grant_and_preserves_its_sibling() {
        let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        let capacity = admission_capacity(4, 2 * WARM_WORKER_MB);
        let (connection, mut peer) = UnixStream::pair().unwrap();
        let (mut dispatcher, mut receivers) =
            JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
        receivers[0].clear(); // The receiver can go away before ResidentSlot drops.
        let result = dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            capacity,
        );
        assert!(matches!(result, Admission::Continue));
        assert!(receivers[1][0].try_recv().is_err());
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);

        let mut response = Vec::new();
        peer.read_to_end(&mut response).unwrap();
        assert_eq!(response, [BUSY]);
        drop(ResidentSlot {
            resources: resources.clone(),
            slot: 0,
        });
        assert_eq!(
            resources
                .acquire_with_capacity(CompileWorkload::Foreground, capacity)
                .unwrap()
                .slot,
            1
        );
    }

    #[test]
    fn withdrawal_disconnects_only_lost_processes_and_drains_accepted_work() {
        use std::sync::mpsc::TryRecvError;
        let resources = ResourceAdmission::with_lanes(3, 2, 8, u64::MAX, 1, 4);
        let (mut dispatcher, receivers) =
            JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
        let (connection, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let capacity = admission_capacity(8, u64::MAX);
        dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            capacity,
        );
        let mut ack = [0; 9];
        peer.read_exact(&mut ack).unwrap();
        assert_eq!(ack[0], ACCEPTED);
        // Draining still permits a successor. Two permanent losses before
        // the next accept must close both groups, preserving the third.
        resources.retire_process(0, ProcessState::Draining);
        dispatcher.close_withdrawn();
        assert!(matches!(
            receivers[0][1].try_recv(),
            Err(TryRecvError::Empty)
        ));
        resources.retire_process(0, ProcessState::Released);
        resources.retire_process(1, ProcessState::Released);
        dispatcher.close_withdrawn();
        let pending = receivers[0][0].try_recv().unwrap();
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 1);
        for lane in receivers[..2].iter().flatten() {
            assert!(matches!(lane.try_recv(), Err(TryRecvError::Disconnected)));
        }
        for lane in &receivers[2] {
            assert!(matches!(lane.try_recv(), Err(TryRecvError::Empty)));
        }
        drop(pending);
        let mut terminal = Vec::new();
        peer.read_to_end(&mut terminal).unwrap();
        assert_eq!(terminal, [&[7][..], &[9; 32], &ack[1..]].concat());
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
    }

    #[test]
    fn shared_quarantine_fences_decoded_jobs_before_reservation() {
        let resources = ResourceAdmission::with_lanes(2, 2, 8, u64::MAX, 1, 1);
        let (mut dispatcher, receivers) =
            JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
        let capacity = admission_capacity(8, u64::MAX);
        let (connection, mut peer) = UnixStream::pair().unwrap();
        dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            capacity,
        );
        let mut ack = [0; 9];
        peer.read_exact(&mut ack).unwrap();
        assert_eq!(ack[0], ACCEPTED);

        // The accept owner already has a request in hand when the sibling
        // process loses retirement evidence. The earlier grant must survive.
        let (connection, mut client) = UnixStream::pair().unwrap();
        let request = prepare_worker_request(test_request(&["Cell.hs".into()]).encode()).unwrap();
        let one_shot = Job::Request(connection, PathBuf::from("/tmp"), request);
        let (connection, mut preparation) = UnixStream::pair().unwrap();
        resources.retire_process(1, ProcessState::Quarantined);
        for (workload, job, socket) in [
            (CompileWorkload::Foreground, one_shot, &mut client),
            (
                CompileWorkload::Preparation,
                Job::Transaction(connection, None),
                &mut preparation,
            ),
        ] {
            assert!(matches!(
                dispatcher.admit_now(workload, job, capacity),
                Admission::Closed
            ));
            assert_eq!(read_exact_or_crash(socket, 1).unwrap(), [REJECTED]);
        }
        assert_eq!(dispatcher.next, Some(test_admission(2)));
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 1);
        drop(dispatcher);
        let pending = receive_accepted(&receivers[0][0]).unwrap();
        assert_eq!(pending.accepted.admission_id, AdmissionId::FIRST);
        drop(pending);
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
    }

    #[test]
    fn losing_the_last_worker_stops_admission() {
        let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        resources.retire_process(0, ProcessState::Draining);
        let mut lost = ResidentSlot {
            resources: resources.clone(),
            slot: 1,
        };
        lost.quarantine();
        drop(lost);
        assert!(!resources.retire.load(Ordering::Acquire));
        drop(ResidentSlot {
            resources: resources.clone(),
            slot: 0,
        });
        assert!(resources.retire.load(Ordering::Acquire));
        let (connection, _peer) = UnixStream::pair().unwrap();

        let (mut dispatcher, _receivers) =
            JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
        dispatcher.next = Some(test_admission(8));
        let admission = dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            admission_capacity(4, WARM_WORKER_MB),
        );
        assert!(matches!(admission, Admission::Closed));
        assert_eq!(dispatcher.next, Some(test_admission(8)));
    }

    #[test]
    fn quarantined_process_cannot_finance_a_siblings_growth() {
        let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        let mut owner = ResidentSlot {
            resources: resources.clone(),
            slot: 0,
        };
        resources.publish_process(0, [0; 32], WARM_WORKER_MB);
        resources.publish_process(1, [1; 32], 100);
        owner.quarantine();
        drop(owner);
        let short = admission_capacity(8, WARM_WORKER_MB - 101);
        assert_eq!(
            resources.refusal(CompileWorkload::Foreground, short),
            Some(CapacityRefusal::MemoryUnavailable)
        );
        assert!(resources
            .acquire_with_capacity(CompileWorkload::Foreground, short)
            .is_none());
        let fits = admission_capacity(8, WARM_WORKER_MB - 100);
        let permit = resources
            .acquire_with_capacity(CompileWorkload::Foreground, fits)
            .unwrap();
        assert_eq!(permit.slot, 1);
    }

    #[test]
    fn live_memory_accounts_for_idle_residents_and_preserves_real_limits() {
        let resources = ResourceAdmission::new(3, 3 * WARM_WORKER_MB);
        assert!(resources
            .acquire_with_capacity(
                CompileWorkload::Foreground,
                admission_capacity(8, 3 * WARM_WORKER_MB - 1)
            )
            .is_none());
        for slot in 0..3 {
            resources.publish_process(slot, [slot as u8; 32], WARM_WORKER_MB);
        }
        let foreground = resources
            .acquire_with_capacity(CompileWorkload::Foreground, admission_capacity(8, 0))
            .unwrap();
        drop(foreground);
        // A retained oversized idle context consumes its own footprint and does
        // not become free memory because no request is currently using it.
        resources.publish_process(2, [2; 32], 2 * WARM_WORKER_MB);
        assert!(resources
            .acquire_with_capacity(
                CompileWorkload::Preparation,
                admission_capacity(8, 10 * WARM_WORKER_MB)
            )
            .is_none());
        assert!(resources
            .acquire_with_capacity(
                CompileWorkload::Foreground,
                admission_capacity(8, 10 * WARM_WORKER_MB)
            )
            .is_none());
    }

    fn admission_property_config() -> proptest::test_runner::Config {
        let mut config = proptest::test_runner::Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(
                proptest::test_runner::FileFailurePersistence::Direct(path),
            ));
        }
        config
    }

    proptest::proptest! {
        #![proptest_config(admission_property_config())]
        #[test]
        fn idle_preparation_tracks_host_changes_and_preserves_foreground_width(
            workers in 1usize..=3,
            lanes in 1usize..=4,
            extra_boot_cpus in 0usize..=4,
            foreground_jobs in 1usize..=4,
            preparation_jobs in 1usize..=8,
            capacities in proptest::collection::vec(1usize..=12, 1..=16),
        ) {
            let boot_cpus = lanes + extra_boot_cpus;
            let memory = workers as u64 * WARM_WORKER_MB;
            let resources = ResourceAdmission::with_lanes(
                workers, lanes, boot_cpus, memory, foreground_jobs, preparation_jobs,
            );
            // Place the foreground reservation in lane zero. A second lane
            // needs one CPU on its own process in addition to that reservation.
            let spare = (1..workers * lanes).any(|slot| {
                let reserved = if slot / lanes == 0 { foreground_jobs } else { 0 };
                reserved < boot_cpus
            });
            for cpus in capacities {
                let capacity = admission_capacity(cpus, memory);
                let foreground = || resources
                    .acquire_with_capacity(CompileWorkload::Foreground, capacity)
                    .unwrap();
                let baseline = foreground().grant;
                let preparation = match resources.reserve(CompileWorkload::Preparation, capacity, None) {
                    Ok(permit) => Some(permit),
                    Err(AdmissionBlock::Refuse(CapacityRefusal::PreparationUnsupported)) => None,
                    Err(_) => panic!("an idle pool must admit or refuse preparation immediately"),
                };
                proptest::prop_assert_eq!(preparation.is_some(), spare && cpus > foreground_jobs);
                proptest::prop_assert_eq!(foreground().grant, baseline);
                drop(preparation);
            }
        }

        #[test]
        fn admission_histories_never_loan_foreground_or_exceed_cpu_capacity(
            cpus in 1usize..=32,
            workers in 1usize..=5,
            foreground_jobs in 1usize..=4,
            preparation_jobs in 1usize..=8,
            history in proptest::collection::vec((0u8..3, 0usize..12), 1..100)
        ) {
            // The oracle recomputes occupancy/CPU from live permits. Shrinking
            // preserves explicit acquisition/release operations and logical handles.
            let resources = ResourceAdmission::with_limits(workers, workers as u64 * WARM_WORKER_MB, foreground_jobs, preparation_jobs);
            let capacity = admission_capacity(cpus, workers as u64 * WARM_WORKER_MB);
            for slot in 0..workers {
                resources.publish_process(slot, [slot as u8; 32], 0);
            }
            let mut held: Vec<ResourcePermit> = Vec::new();
            for (operation, index) in history {
                match operation {
                    0 if !held.is_empty() => { held.remove(index % held.len()); },
                    1 | 2 => {
                        let workload = if operation == 1 { CompileWorkload::Foreground } else { CompileWorkload::Preparation };
                        let slot = index % workers;
                        let hint = (index < 6).then(|| crate::CompilerWorkerLocation::started([7; 32], slot as u32, [slot as u8; 32]));
                        if let Some(permit) = resources.acquire_with_affinity(workload, capacity, hint.as_ref()) { held.push(permit); }
                    }
                    _ => {},
                }
                let used: usize = held.iter().map(|permit| permit.grant.capabilities as usize).sum();
                let preparation_cpus: usize = held.iter().filter(|permit| permit.workload == CompileWorkload::Preparation).map(|permit| permit.grant.capabilities as usize).sum();
                proptest::prop_assert!(used <= cpus);
                proptest::prop_assert!(held.iter().filter(|permit| permit.workload == CompileWorkload::Preparation).all(|permit| permit.slot != 0));
                proptest::prop_assert!(preparation_cpus <= cpus.saturating_sub(cpus.min(foreground_jobs)));
                proptest::prop_assert!(held.iter().all(|permit| {
                    let maximum = match permit.workload {
                        CompileWorkload::Foreground => foreground_jobs,
                        CompileWorkload::Preparation => preparation_jobs,
                    };
                    permit.grant.jobs > 0 && permit.grant.jobs as usize <= maximum
                        && permit.grant.jobs == permit.grant.capabilities
                }), "each grant must fit its workload allowance");
                if held.iter().all(|permit| permit.workload == CompileWorkload::Preparation) {
                    let foreground = resources.acquire_with_capacity(CompileWorkload::Foreground, capacity);
                    proptest::prop_assert!(foreground.is_some(), "preparation must preserve foreground progress");
                    let foreground = foreground.unwrap();
                    proptest::prop_assert_eq!(foreground.slot, 0);
                    proptest::prop_assert_eq!(foreground.grant.capabilities as usize, cpus.min(foreground_jobs));
                    drop(foreground);
                }
                let mut slots = vec![Vec::new(); workers];
                for permit in &held { slots[permit.slot].push(permit.workload); }
                proptest::prop_assert!(slots.iter().filter(|slot| slot.len() > 1).count() <= 1);
                let slots: Vec<_> = slots.iter().map(|slot| match slot.as_slice() {
                    [] => SlotOccupancy::Idle,
                    [workload] => SlotOccupancy::Held(*workload),
                    [CompileWorkload::Foreground, CompileWorkload::Foreground] => SlotOccupancy::ForegroundWithPending,
                    _ => panic!("invalid compiler slot occupancy: {slot:?}"),
                }).collect();
                let actual = resources.usage.lock().unwrap();
                proptest::prop_assert_eq!(actual.cpus, used);
                proptest::prop_assert_eq!(actual.preparation_cpus, preparation_cpus);
                proptest::prop_assert_eq!(actual.grant_count(None), held.len());
                proptest::prop_assert_eq!(actual.grant_count(Some(CompileWorkload::Foreground)), held.iter().filter(|permit| permit.workload == CompileWorkload::Foreground).count());
                proptest::prop_assert_eq!(actual.grant_count(Some(CompileWorkload::Preparation)), held.iter().filter(|permit| permit.workload == CompileWorkload::Preparation).count());
                proptest::prop_assert_eq!(&actual.slots, &slots);
            }
            drop(held);
            let actual = resources.usage.lock().unwrap();
            proptest::prop_assert_eq!((actual.cpus, actual.preparation_cpus, actual.grant_count(None)), (0, 0, 0));
            proptest::prop_assert!(actual.slots.iter().all(|used| *used == SlotOccupancy::Idle));
        }
    }

    #[test]
    fn failed_acceptance_leaves_the_serial_successor_available_before_drain() {
        let resources = ResourceAdmission::new(1, WARM_WORKER_MB);
        let capacity = admission_capacity(4, WARM_WORKER_MB);
        let active = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        let (mut dispatcher, receivers) =
            JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
        let (connection, peer) = UnixStream::pair().unwrap();
        peer.shutdown(Shutdown::Read).unwrap();
        dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            capacity,
        );
        assert_eq!(dispatcher.next, Some(test_admission(2)));
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 1);

        // The active worker has not touched its queue. The next caller can
        // already take the pending grant and must survive the STOP fence.
        let (connection, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        dispatcher.admit_now(
            CompileWorkload::Foreground,
            Job::Transaction(connection, None),
            capacity,
        );
        assert_eq!(read_exact_or_crash(&mut peer, 1).unwrap(), [ACCEPTED]);
        assert_eq!(read_admission_id(&mut peer).unwrap().get(), 2);
        resources.retire.store(true, Ordering::Release);
        drop(dispatcher);
        assert!(active.successor_needed());
        drop(receivers);
        assert!(
            matches!(read_transaction_event(&mut peer), Ok(TransactionEvent::Failed(DaemonFailure::NotStarted(proof))) if proof.epoch == [9; 32] && proof.admission_id.get() == 2)
        );
        assert!(!active.successor_needed());
        drop(active);
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
    }

    #[test]
    fn failed_acceptance_releases_slot_and_grant_without_worker_execution() {
        for (workload, workers, slot) in [
            (CompileWorkload::Foreground, 1, 0),
            (CompileWorkload::Preparation, 2, 1),
        ] {
            let memory = workers as u64 * WARM_WORKER_MB;
            let resources = ResourceAdmission::new(workers, memory);
            let capacity = admission_capacity(4, memory);
            let (connection, peer) = UnixStream::pair().unwrap();

            drop(peer);

            let (mut dispatcher, receivers) =
                JobDispatcher::open(&resources, DaemonEpoch([9; 32]), false);
            assert!(matches!(
                dispatcher.admit_now(workload, Job::Transaction(connection, None), capacity),
                Admission::Continue
            ));
            // Release capacity before the lane wakes.
            {
                let usage = resources.usage.lock().unwrap();
                assert_eq!(
                    (usage.grant_count(None), usage.cpus, usage.preparation_cpus),
                    (0, 0, 0)
                );
                assert!(usage.slots.iter().all(|used| *used == SlotOccupancy::Idle));
            }
            // An idle lane may have already taken the empty handoff.
            // Retry without draining it, including the ordinary busy permit.
            let lane = &receivers[slot][0];
            let prior = lane.try_recv().unwrap();
            let (connection, mut peer) = UnixStream::pair().unwrap();
            dispatcher.admit_now(workload, Job::Transaction(connection, None), capacity);
            drop(dispatcher);
            assert_eq!(read_exact_or_crash(&mut peer, 1).unwrap(), [ACCEPTED]);
            assert_eq!(read_admission_id(&mut peer).unwrap().get(), 2);
            assert!(prior.recv().is_err());
            let pending = receive_accepted(lane).unwrap();
            assert_eq!(pending.resource_permit.slot, slot);
            drop(pending);
            let foreground = resources
                .acquire_with_capacity(CompileWorkload::Foreground, capacity)
                .unwrap();
            assert_eq!(foreground.grant.capabilities, 2);
        }
    }

    #[test]
    fn worker_receives_owner_grant_and_refuses_transaction_class_switch() {
        let mut request = ExtractRequest::default();
        request.set_workload(CompileWorkload::Preparation);
        request.set_execution_grant(ExecutionGrant {
            jobs: 99,
            capabilities: 99,
        });
        request.input("Source.hs");
        let original_cli = request.cli_argv();
        let mut prepared = prepare_worker_request(request.encode()).unwrap();
        let grant = ExecutionGrant {
            jobs: 4,
            capabilities: 4,
        };
        grant_worker_request(&mut prepared, CompileWorkload::Preparation, grant).unwrap();
        let granted = ExtractRequest::decode(&prepared.request.encode()).unwrap();
        assert_eq!(granted.execution_grant(), grant);
        assert_eq!(granted.cli_argv(), original_cli);
        assert!(grant_worker_request(&mut prepared, CompileWorkload::Foreground, grant).is_err());
    }

    use std::io::Cursor;
    use std::os::unix::ffi::OsStringExt;

    fn build_products_fixture() -> &'static Path {
        static FIXTURE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        FIXTURE.get_or_init(|| {
            std::env::var_os("TIDEPOOL_TEST_WORKER_FIXTURE")
                .map(PathBuf::from)
                .expect("declared immutable build-products worker fixture is required")
        })
    }

    fn products_request(root: &Path, input: &Path) -> Vec<OsString> {
        let mut request = ExtractRequest::default();
        request.input(input);
        request.build_products_dir(root);
        request.cli_argv()
    }

    fn products_response(worker: &mut Worker, cwd: &Path, argv: &[OsString]) -> Vec<String> {
        worker.begin_transaction().unwrap();
        let response = worker.request(cwd, &mut test_request(argv)).unwrap();
        worker.end_transaction().unwrap();
        assert_eq!(response.code, 0);
        assert!(String::from_utf8(response.stderr)
            .unwrap()
            .lines()
            .all(crate::diagnostics::is_machine_stderr_line));
        String::from_utf8(response.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn scratch_failure_fixture() -> (tempfile::TempDir, Worker, std::path::PathBuf, Vec<String>) {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("Expr.hs");
        fs::write(&input, "completed body").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut worker = Worker::spawn(&prepared).unwrap();
        let response = products_response(
            &mut worker,
            directory.path(),
            &products_request(&directory.path().join("products"), &input),
        );
        let owned = worker
            .build_products_namespace
            .directories
            .iter()
            .next()
            .unwrap()
            .clone();
        // A filesystem obstruction at the real placed path makes cleanup fail
        // deterministically, without permissions depending on the test account.
        fs::remove_dir_all(&owned).unwrap();
        fs::write(&owned, b"owned scratch obstruction").unwrap();
        (directory, worker, owned, response)
    }

    #[test]
    fn reaped_worker_scratch_failure_preserves_completed_body_and_owned_retry_path() {
        let (_directory, mut worker, owned, response) = scratch_failure_fixture();
        let result = worker.shutdown_confirmed();
        assert!(
            worker.child.try_wait().unwrap().unwrap().success(),
            "scratch failure does not imply a live worker"
        );
        assert!(!response.is_empty(), "request completed before close");
        let Err(FrontendError::ScratchCleanup { status, failures }) = result else {
            panic!("scratch health must be separate from successful worker retirement");
        };
        assert!(status.success());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].path, owned);
        assert_eq!(
            failures[0].phase,
            crate::frontend::ScratchCleanupPhase::Products
        );
        assert!(worker.build_products_namespace.directories.contains(&owned));
        fs::remove_file(&owned).unwrap();
        worker.build_products_namespace.cleanup_checked().unwrap();
        assert!(worker.build_products_namespace.directories.is_empty());
        assert!(!owned.exists());
    }

    #[test]
    fn rotation_after_clean_early_exit_reports_only_scratch_failure() {
        let (_directory, mut worker, owned, _) = scratch_failure_fixture();
        // In the other ordering EOF wins before abort observes the child.
        assert!(worker.reap_confirmed().unwrap().success());
        assert!(
            matches!(worker.abort().worker,crate::CompilerWorkerRetirement::Reaped(status) if status.success())
        );
        let result = worker.shutdown_for_rotation();
        let Err(FrontendError::ScratchCleanup { status, failures }) = result else {
            panic!("wrong retirement evidence: {result:?}");
        };
        assert!(status.success());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].path, owned);
        assert!(worker.build_products_namespace.directories.contains(&owned));
        fs::remove_file(&owned).unwrap();
        worker.build_products_namespace.cleanup_checked().unwrap();
    }

    #[test]
    fn unsuccessful_worker_retirement_keeps_secondary_scratch_failure() {
        for (rotation, aborted) in [(false, false), (true, false), (true, true)] {
            let (_directory, mut worker, owned, response) = scratch_failure_fixture();
            if aborted {
                // The fixture exits cleanly on EOF. Keep a writer through
                // abort so this case observes unsuccessful retirement.
                let _input = worker
                    .stdin()
                    .unwrap()
                    .as_fd()
                    .try_clone_to_owned()
                    .unwrap();
                assert!(matches!(
                    worker.abort().worker,
                    crate::CompilerWorkerRetirement::Reaped(status) if !status.success()
                ));
            } else {
                worker.child.kill().unwrap();
            }
            let result = if rotation {
                worker.shutdown_for_rotation()
            } else {
                worker.shutdown_confirmed()
            };
            assert!(
                !response.is_empty(),
                "completed action is independent of worker retirement"
            );
            let Err(FrontendError::WorkerClose { status, scratch }) = result else {
                panic!("missing worker or scratch failure (rotation {rotation}, abort {aborted}): {result:?}");
            };
            assert!(!status.success());
            assert_eq!(scratch.len(), 1);
            assert_eq!(scratch[0].path, owned);
            assert!(worker.build_products_namespace.directories.contains(&owned));
            fs::remove_file(&owned).unwrap();
            worker.build_products_namespace.cleanup_checked().unwrap();
        }
    }

    #[test]
    fn reaped_boot_refusal_retains_primary_cleanup_failures_and_retry_owner() {
        for obstructed in [false, true] {
            let (_directory, mut previous, owned, response) = scratch_failure_fixture();
            fs::remove_file(&owned).unwrap();
            fs::create_dir(&owned).unwrap();
            fs::write(owned.join("product"), "clean control").unwrap();
            previous.shutdown_for_rotation().unwrap();
            let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
            let mut replacement = Worker::spawn_in_namespace(
                &prepared,
                &mut previous.build_products_namespace,
                None,
                None,
            )
            .unwrap();
            drop(previous);
            let expected_status = if obstructed {
                // Keep allocation valid through replacement creation. The
                // independent obstruction arises only after the child owns it.
                fs::remove_dir_all(&owned).unwrap();
                fs::write(&owned, "owned scratch obstruction").unwrap();
                replacement.child.kill().unwrap();
                Some(replacement.child.wait().unwrap())
            } else {
                None
            };
            // Test the boot-failure settlement owner, without fabricating a
            // package-source authority or claiming a rooted boot executed.
            let failure = replacement.fail_boot(io::Error::from_raw_os_error(libc::EPROTO));
            let FrontendError::WorkerBoot {
                primary,
                status,
                failures,
                retained,
                ..
            } = failure
            else {
                panic!("confirmed reap must remain distinct from boot and scratch failures");
            };
            assert_eq!(primary.raw_os_error(), Some(libc::EPROTO));
            if let Some(expected_status) = expected_status {
                assert_eq!(status.exit_status(), expected_status);
            }
            assert!(
                !response.is_empty(),
                "the original producer completed before replacement"
            );
            if obstructed {
                assert_eq!(failures.len(), 1);
                assert_eq!(failures[0].path, owned);
                assert_eq!(
                    failures[0].phase,
                    crate::frontend::ScratchCleanupPhase::Products
                );
                let mut retained = retained.expect("the exact failed cleanup owner must return");
                assert_eq!(
                    fs::read_to_string(&owned).unwrap(),
                    "owned scratch obstruction"
                );
                fs::remove_file(&owned).unwrap();
                retained.0.cleanup_checked().unwrap();
                assert!(!owned.exists());
            } else {
                assert!(failures.is_empty());
                assert!(retained.is_none());
                assert!(!owned.exists());
            }
        }
    }

    #[test]
    fn replacement_owns_ancestor_products_before_uncertain_settlement() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("Expr.hs");
        fs::write(&input, "original").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut previous = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let original = products_response(
            &mut previous,
            directory.path(),
            &products_request(&directory.path().join("products"), &input),
        );
        previous.shutdown_for_rotation().unwrap();
        // Enter the same constructor respawn uses. Boot failure must already
        // belong to this child owner, before the old reaped owner can drop.
        let mut replacement = Worker::spawn_in_namespace(
            &prepared,
            &mut previous.build_products_namespace,
            None,
            None,
        )
        .unwrap();
        fs::write(&input, "replacement").unwrap();
        let nested = products_response(
            &mut replacement,
            directory.path(),
            &products_request(&Path::new(&original[0]).join("replacement"), &input),
        );
        let product = Path::new(&nested[0]).join("Expr.hi");
        drop(previous);
        assert!(replacement.child.try_wait().unwrap().is_none());
        assert_eq!(fs::read_to_string(&product).unwrap(), "replacement");

        replacement.child.kill().unwrap();
        let pid = replacement.child.id();
        let mut status = 0;
        // Deliberate observation corruption: reap the actual child outside
        // Child to force ECHILD, without inventing a live-child observation.
        // SAFETY: waitpid targets only this exact owned, unreaped child.
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
            pid as libc::pid_t
        );
        let failure = replacement.fail_boot(io::Error::from_raw_os_error(libc::EPROTO));
        let FrontendError::UnconfirmedWorkers { retained, .. } = &failure else {
            panic!("unconfirmed boot disposal must retain the actual worker");
        };
        assert_eq!(retained.workers.len(), 1);
        assert!(matches!(retained.workers[0].retirement.worker,
            crate::CompilerWorkerRetirement::WaitUnconfirmed(ref cause)
                if cause.raw_os_error == Some(libc::ECHILD)));
        assert!(matches!(retained.workers[0].prior.as_deref(),
            Some(FrontendError::Io(cause)) if cause.raw_os_error() == Some(libc::EPROTO)));
        drop(failure);
        assert_eq!(fs::read_to_string(&product).unwrap(), "replacement");
        assert!(Path::new(&original[0]).join("Expr.hi").is_file());
    }

    #[test]
    fn respawn_prechild_failure_preserves_namespace_until_terminal_retirement() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("Expr.hs");
        fs::write(&input, "warm").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut worker = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let output = products_response(
            &mut worker,
            directory.path(),
            &products_request(&directory.path().join("products"), &input),
        );
        worker.shutdown_for_rotation().unwrap();
        let pid = worker.child.id();
        let denied = directory.path().join("not-executable");
        fs::write(&denied, "cannot execute").unwrap();
        let denied = PreparedWorker::for_test(denied).unwrap();
        let error = worker.respawn(&denied).unwrap_err();
        assert!(
            matches!(error, FrontendError::Io(ref cause) if cause.kind() == io::ErrorKind::PermissionDenied)
        );
        assert_eq!(worker.child.id(), pid);
        assert_eq!(
            fs::read_to_string(Path::new(&output[0]).join("Expr.hi")).unwrap(),
            "warm"
        );
        worker.shutdown_confirmed().unwrap();
        assert!(!Path::new(&output[0]).exists());
    }

    #[test]
    fn unstarted_worker_retains_primary_and_cleanup_owner() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("Expr.hs");
        fs::write(&input, "valid control").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut control = Worker::spawn(&prepared).unwrap();
        products_response(
            &mut control,
            directory.path(),
            &products_request(&directory.path().join("control"), &input),
        );
        control.shutdown_confirmed().unwrap();

        let mut namespace = BuildProductsNamespace::direct().unwrap();
        let root = directory.path().join("products");
        namespace.place(
            directory.path(),
            &mut test_request(&products_request(&root, &input)),
        );
        let owned = root.join(&namespace.path);
        fs::create_dir_all(owned.parent().unwrap()).unwrap();
        // A real obstruction at the owner's placed path makes checked cleanup
        // fail independently of the real EACCES child-spawn failure.
        fs::write(&owned, "cleanup obstruction").unwrap();
        let denied = directory.path().join("not-executable");
        fs::write(&denied, "cannot execute").unwrap();
        let denied = PreparedWorker::for_test(denied).unwrap();
        let Err(FrontendError::UnstartedWorker {
            primary,
            failures,
            mut retained,
        }) = Worker::spawn_in_owned_namespace(&denied, namespace, None, None)
        else {
            panic!("both pre-child action and cleanup must remain observable")
        };
        assert!(
            matches!(*primary, FrontendError::Io(ref cause) if cause.kind() == io::ErrorKind::PermissionDenied)
        );
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].path, owned);
        assert_eq!(fs::read_to_string(&owned).unwrap(), "cleanup obstruction");
        fs::remove_file(&owned).unwrap();
        retained.0.cleanup_checked().unwrap();
        assert!(!owned.exists());
    }

    #[test]
    fn build_products_isolate_concurrent_slots_and_daemon_epochs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("products");
        let a = dir.path().join("a/Expr.hs");
        let b = dir.path().join("b/Expr.hs");
        fs::create_dir_all(a.parent().unwrap()).unwrap();
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::write(&a, "alpha").unwrap();
        fs::write(&b, "beta").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut first = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let mut second = Worker::spawn_in_slot(&prepared, &[0; 32], 1, None, None).unwrap();
        let argv_a = products_request(&root, &a);
        let argv_b = products_request(&root, &b);
        let original = argv_a.clone();
        let (out_a, out_b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| products_response(&mut first, dir.path(), &argv_a));
            let b = scope.spawn(|| products_response(&mut second, dir.path(), &argv_b));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(out_a[2], "alpha");
        assert_eq!(out_b[2], "beta");
        assert_ne!(out_a[0], out_b[0]);
        assert_eq!(argv_a, original, "logical request must remain unchanged");
        let mut independent = Worker::spawn_in_slot(&prepared, &[1; 32], 0, None, None).unwrap();
        let out = products_response(&mut independent, dir.path(), &argv_b);
        assert_ne!(out[0], out_a[0]);
        assert_ne!(out[0], out_b[0]);
        assert_eq!(out[1], "", "independent daemon must start cold");
        first.shutdown_confirmed().unwrap();
        second.shutdown_confirmed().unwrap();
        independent.shutdown_confirmed().unwrap();
    }

    #[test]
    fn permanent_wait_error_quarantines_the_actual_service_without_respawn() {
        let dir = tempfile::tempdir().unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut worker = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let input = dir.path().join("Expr.hs");
        fs::write(&input, "retained after uncertain reap").unwrap();
        let products = products_response(
            &mut worker,
            dir.path(),
            &products_request(&dir.path().join("products"), &input),
        );
        let retained_product = Path::new(&products[0]).join("Expr.hi");
        let pid = worker.child.id();
        worker.child.kill().unwrap();
        let mut status = 0;
        // SAFETY: this test deliberately reaps only its exact owned child
        // outside Child's observation, to force a genuine permanent ECHILD.
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
            pid as libc::pid_t
        );
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: dir.path().join("unused.sock"),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let (server, mut client) = UnixStream::pair().unwrap();
        let mut served = 0;
        let mut rotated = false;
        client.write_all(&[TRANSACTION_END]).unwrap();
        let outcome = service_transaction(
            AwaitingBegin::new(
                Job::Transaction(server, None),
                DaemonEpoch([0; 32]),
                AdmissionId::FIRST,
            ),
            &mut worker,
            0,
            Some(1),
            &config,
            "wait-error",
            Duration::ZERO,
            CompileWorkload::Foreground,
            ExecutionGrant {
                jobs: 1,
                capabilities: 1,
            },
            Duration::from_secs(1),
            &mut served,
            &mut rotated,
        )
        .unwrap();
        let ConnectionOutcome::Quarantine(retirement) = outcome else {
            panic!("unobserved wait must quarantine the actual service owner")
        };
        assert!(
            matches!(retirement.worker, crate::CompilerWorkerRetirement::WaitUnconfirmed(ref cause) if cause.raw_os_error == Some(libc::ECHILD))
        );
        assert_eq!(
            worker.child.id(),
            pid,
            "uncertain worker cannot be replaced"
        );
        assert!(!rotated);
        assert_eq!(
            fs::read_to_string(retained_product).unwrap(),
            "retained after uncertain reap",
            "unconfirmed retirement must not remove the owner's products"
        );
        let TransactionEvent::Failed(DaemonFailure::Retired(terminal)) =
            read_transaction_event(&mut client).unwrap()
        else {
            panic!("negative retirement event required")
        };
        assert_eq!(terminal.retirement.worker, retirement.worker);
    }

    #[test]
    fn simultaneous_quarantines_retain_all_owners_and_release_only_queued_grants() {
        let dir = tempfile::tempdir().unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let resources = ResourceAdmission::with_limits(3, 10 * WARM_WORKER_MB, 1, 1);
        let capacity = admission_capacity(8, 10 * WARM_WORKER_MB);
        let mut owners = Vec::new();
        let mut busy = Vec::new();
        for expected_slot in 0..2 {
            let permit = resources
                .acquire_with_capacity(CompileWorkload::Foreground, capacity)
                .unwrap();
            assert_eq!(permit.slot, expected_slot);
            let marker = std::sync::Arc::new(AtomicBool::new(true));
            busy.push(std::sync::Arc::clone(&marker));
            let worker =
                Worker::spawn_in_slot(&prepared, &[7; 32], expected_slot, None, None).unwrap();
            owners.push(QuarantinedSlot {
                worker,
                retirement: WorkerAbortRetirement {
                    termination: Ok(()),
                    worker: crate::endpoint::CompilerWorkerRetirement::WaitUnconfirmed(
                        crate::endpoint::CompilerIoCause::from(&io::Error::from_raw_os_error(
                            libc::ECHILD,
                        )),
                    ),
                },
                _resource_permit: Some(permit),
                _admission_permit: Some(AdmissionPermit(marker)),
                prior: None,
            });
        }
        let third = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(third.slot, 2);
        let queued = resources
            .acquire_with_capacity(CompileWorkload::Foreground, capacity)
            .unwrap();
        assert_eq!(queued.slot, 0);
        let (client, server) = UnixStream::pair().unwrap();
        let queued_busy = std::sync::Arc::new(AtomicBool::new(true));
        let (mut lane, rx) = LaneSender::open();
        let (_, accepted) = lane.reserve().unwrap();
        let mut guards = (0..2)
            .map(|slot| ResidentSlot {
                resources: std::sync::Arc::clone(&resources),
                slot,
            })
            .collect::<Vec<_>>();
        for guard in &mut guards {
            guard.quarantine();
        }
        assert!(!resources.usage.lock().unwrap().processes[0].alive());
        assert!(!resources.usage.lock().unwrap().processes[1].alive());
        accepted
            .send(PendingJob {
                queued_at: Instant::now(),
                accepted: AwaitingBegin::new(
                    Job::Transaction(server, None),
                    DaemonEpoch([9; 32]),
                    test_admission(99),
                ),
                permit: Some(AdmissionPermit(std::sync::Arc::clone(&queued_busy))),
                resource_permit: queued,
            })
            .unwrap();
        drop(rx); // Accepted queued work is never executed by an unavailable slot.
        assert!(!queued_busy.load(Ordering::Acquire));
        let mut client = client;
        assert!(
            matches!(read_transaction_event(&mut client), Ok(TransactionEvent::Failed(DaemonFailure::NotStarted(proof))) if proof.epoch == [9; 32] && proof.admission_id.get() == 99)
        );
        assert_eq!(client.read(&mut [0u8; 1]).unwrap(), 0);
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 3);
        drop(third);
        let failure = std::thread::scope(|scope| {
            let handles = owners
                .into_iter()
                .map(|owner| scope.spawn(move || Ok(Some(owner))))
                .collect::<Vec<_>>();
            collect_slot_retirement(
                Err(FrontendError::Daemon("earlier failure".into())),
                handles.into_iter().map(|handle| handle.join()),
            )
            .unwrap_err()
        });
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 2);
        assert!(busy.iter().all(|owner| owner.load(Ordering::Acquire)));
        let FrontendError::UnconfirmedWorkers { retained, prior } = &failure else {
            panic!("all quarantined owners must survive the existing join path");
        };
        assert_eq!(retained.workers.len(), 2);
        assert!(prior.is_some());
        assert!(retained
            .workers
            .iter()
            .all(|owner| owner.worker.stdin.is_some()));
        drop(failure); // Explicit owner disposal; never a cleanup receipt.
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
        assert!(busy.iter().all(|owner| !owner.load(Ordering::Acquire)));
        drop(guards);
        drop(dir);
    }

    #[test]
    fn replacement_quarantine_keeps_enclosing_grants_after_unconfirmed_disposal() {
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let resources = ResourceAdmission::with_limits(2, 10 * WARM_WORKER_MB, 1, 1);
        let permit = resources
            .acquire_with_capacity(
                CompileWorkload::Foreground,
                admission_capacity(4, 10 * WARM_WORKER_MB),
            )
            .unwrap();
        let slot = permit.slot;
        let busy = std::sync::Arc::new(AtomicBool::new(true));
        let mut resident = ResidentSlot {
            resources: std::sync::Arc::clone(&resources),
            slot,
        };
        let mut worker = Worker::spawn_in_slot(&prepared, &[7; 32], slot, None, None).unwrap();
        worker.child.kill().unwrap();
        let pid = worker.child.id();
        let mut status = 0;
        // SAFETY: only the exact owned child is reaped here, deliberately
        // corrupting Child's observation to produce genuine permanent ECHILD.
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
            pid as libc::pid_t
        );
        let retirement = worker.abort();
        assert!(matches!(retirement.worker,
            crate::CompilerWorkerRetirement::WaitUnconfirmed(ref cause)
                if cause.raw_os_error == Some(libc::ECHILD)));
        let mut failure = collect_slot_retirement(
            Ok(()),
            [Ok(Ok(Some(QuarantinedSlot {
                worker,
                retirement,
                _resource_permit: None,
                _admission_permit: None,
                prior: None,
            })))],
        )
        .unwrap_err();
        let FrontendError::UnconfirmedWorkers { retained, .. } = &mut failure else {
            panic!("the actual uncertain child owner must survive joining");
        };
        resident.quarantine();
        retained.retain_admission(permit, Some(AdmissionPermit(std::sync::Arc::clone(&busy))));
        drop(resident);
        assert!(!resources.usage.lock().unwrap().processes[slot].alive());
        assert_eq!(resources.usage.lock().unwrap().grant_count(None), 1);
        drop(failure);
        assert_eq!(
            resources.usage.lock().unwrap().grant_count(None),
            1,
            "unconfirmed disposal must not free the enclosing acceptance"
        );
        assert!(busy.load(Ordering::Acquire));
    }

    #[test]
    fn abort_observation_preserves_permanent_wait_error_without_retry() {
        let mut observations = 0;
        let retired = observe_aborted_worker(
            || {
                observations += 1;
                Err(io::Error::from_raw_os_error(libc::ECHILD))
            },
            Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT,
        );
        assert_eq!(observations, 1);
        assert!(matches!(retired,
            crate::endpoint::CompilerWorkerRetirement::WaitUnconfirmed(cause)
                if cause.raw_os_error == Some(libc::ECHILD)));
    }

    #[test]
    fn build_products_stay_warm_only_after_reaped_slot_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("Expr.hs");
        let root = dir.path().join("products");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("caller-owned"), "retain").unwrap();
        fs::write(&input, "alpha").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let mut worker = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let argv = products_request(&root, &input);
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: dir.path().join("unused.sock"),
            rotate_after: Some(1),
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let service_response = |worker: &mut Worker| {
            let (server, mut client) = UnixStream::pair().unwrap();
            let request = prepare_worker_request(test_request(&argv).encode()).unwrap();
            let mut served = 0;
            let mut rotated = false;
            let mut replacements = 0;
            let outcome = service_transaction(
                AwaitingBegin::new(
                    Job::Request(server, dir.path().to_owned(), request),
                    DaemonEpoch([0; 32]),
                    AdmissionId::FIRST,
                ),
                worker,
                0,
                Some(1),
                &config,
                "products-rotation",
                Duration::ZERO,
                CompileWorkload::Foreground,
                ExecutionGrant {
                    jobs: 1,
                    capabilities: 1,
                },
                Duration::from_secs(5),
                &mut served,
                &mut rotated,
            )
            .unwrap();
            let ConnectionOutcome::Released(release) = outcome else {
                panic!("unexpected quarantine")
            };
            let resources = ResourceAdmission::new(1, WARM_WORKER_MB);
            let policy = ProcessPolicy {
                resources: &resources,
                slot: 0,
                run_id: "products-rotation",
                transaction_gc: TransactionGc::Normal,
                rotate_after: 1,
                rss_ceiling_mb: u64::MAX,
            };
            let result = worker
                .settle_serial(
                    &policy,
                    &prepared,
                    config.persistent,
                    release,
                    &mut served,
                    &mut rotated,
                    &mut replacements,
                )
                .unwrap();
            assert!(result.is_continue());
            assert!(
                rotated,
                "the production service must complete periodic rotation"
            );
            let output = decode_output(&mut client).unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let first = service_response(&mut worker);
        assert_eq!(first[1], "");
        assert_eq!(first[2], "alpha");
        assert!(Path::new(&first[0]).join("Expr.hi").is_file());
        assert!(
            worker.respawn(&prepared).is_err(),
            "live worker must prohibit directory reuse"
        );
        fs::write(&input, "beta").unwrap();
        let rotated = service_response(&mut worker);
        assert_eq!(first[0], rotated[0]);
        assert_eq!(
            rotated[1], "alpha",
            "the next worker must consume the previous worker's disk product"
        );
        assert_eq!(rotated[2], "beta");
        assert_ne!(first[3], rotated[3]);
        let retired = worker.abort();
        assert!(matches!(
            retired.worker,
            crate::endpoint::CompilerWorkerRetirement::Reaped(_)
        ));
        worker.respawn(&prepared).unwrap();
        assert_eq!(service_response(&mut worker)[1], "beta");
        worker.shutdown_confirmed().unwrap();
        assert!(!Path::new(&first[0]).exists());
        assert_eq!(
            fs::read_to_string(root.join("caller-owned")).unwrap(),
            "retain"
        );
        assert!(root.exists());
    }

    #[test]
    fn build_products_direct_invocations_have_private_namespaces() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("Expr.hs");
        fs::write(&input, "alpha").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let argv = products_request(&dir.path().join("products"), &input);
        let mut first = Worker::spawn(&prepared).unwrap();
        let mut second = Worker::spawn(&prepared).unwrap();
        let out_a = products_response(&mut first, dir.path(), &argv);
        let out_b = products_response(&mut second, dir.path(), &argv);
        assert_ne!(out_a[0], out_b[0]);
        assert_eq!(out_b[1], "");
        let mut cli_namespace = BuildProductsNamespace::direct().unwrap();
        let mut cli_request = test_request(&argv);
        let diagnostic = cli_namespace.place(dir.path(), &mut cli_request);
        assert_ne!(cli_request.cli_argv(), argv);
        assert!(String::from_utf8(diagnostic)
            .unwrap()
            .starts_with("tidepool-build-products "));
        assert_ne!(cli_namespace.path, first.build_products_namespace.path);
        assert_ne!(cli_namespace.path, second.build_products_namespace.path);
        first.shutdown_confirmed().unwrap();
        second.shutdown_confirmed().unwrap();
    }

    #[test]
    fn build_products_cleanup_reaps_owners_and_preserves_other_slots_and_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("products");
        fs::create_dir(&root).unwrap();
        let unrelated = root.join("caller-owned");
        fs::write(&unrelated, "retain").unwrap();
        let input = dir.path().join("Expr.hs");
        fs::write(&input, "alpha").unwrap();
        let prepared = PreparedWorker::for_test(build_products_fixture().to_owned()).unwrap();
        let argv = products_request(&root, &input);
        let mut first = Worker::spawn_in_slot(&prepared, &[0; 32], 0, None, None).unwrap();
        let mut second = Worker::spawn_in_slot(&prepared, &[0; 32], 1, None, None).unwrap();
        let out_a = products_response(&mut first, dir.path(), &argv);
        let out_b = products_response(&mut second, dir.path(), &argv);
        let pid_a = first.child.id();
        drop(first); // Drop must kill/reap before removing owned scratch.
        assert!(!Path::new(&out_a[0]).exists());
        assert!(!Path::new(&format!("/proc/{pid_a}")).exists());
        assert!(Path::new(&out_b[0]).join("Expr.hi").exists());
        second.abort();
        drop(second);
        assert!(!Path::new(&out_b[0]).exists());
        assert!(!Path::new(&out_a[0]).parent().unwrap().exists());
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "retain");
        assert!(root.exists());

        let mut direct = Worker::spawn(&prepared).unwrap();
        // The same owner can receive relative roots and several logical roots.
        let relative = products_request(Path::new("products"), &input);
        let direct_out = products_response(&mut direct, dir.path(), &relative);
        let other_root = dir.path().join("other-products");
        let other_out = products_response(
            &mut direct,
            dir.path(),
            &products_request(&other_root, &input),
        );
        direct.shutdown_confirmed().unwrap();
        drop(direct);
        assert!(!Path::new(&other_out[0]).exists());
        assert!(!dir.path().join(&direct_out[0]).exists());
        assert!(other_root.exists());
    }

    #[test]
    fn default_request_rotation_is_1024_with_existing_rss_ceiling() {
        assert_eq!(DEFAULT_ROTATE_AFTER, 1024);
        assert_eq!(DEFAULT_REQUEST_DEADLINE, Duration::from_secs(15 * 60));
        assert_eq!(DEFAULT_WORKER_COUNT, 3);
        assert_eq!(DEFAULT_MEMORY_BUDGET_MB, 21 * 1024);
        assert_eq!(
            DEFAULT_MEMORY_BUDGET_MB / DEFAULT_WORKER_COUNT as u64,
            7 * 1024,
            "the default per-worker RSS ceiling is the total budget split across the default worker count"
        );
    }

    fn pool_config() -> DaemonConfig {
        DaemonConfig {
            socket: test_socket("pool-sizing"),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: None,
            allowances: Default::default(),
        }
    }

    #[test]
    fn startup_pool_sizing_uses_effective_capacity_and_caps_default_processes() {
        for (available, workers, ceiling) in [
            (50 * 1024, 3, WARM_WORKER_MB),
            (2 * WARM_WORKER_MB, 2, WARM_WORKER_MB),
            (2 * WARM_WORKER_MB - 1, 1, 2 * WARM_WORKER_MB - 1),
            (9 * 1024 + 800, 1, 9 * 1024 + 800),
            (WARM_WORKER_MB, 1, WARM_WORKER_MB),
        ] {
            let mut capacity = admission_capacity(8, available);
            // Even if host RAM is plentiful, the enclosing limit wins.
            capacity.available_mb = Some(120 * 1024);
            let pool = AdmittedPool::admit(&pool_config(), capacity).unwrap();
            assert_eq!(pool.workers, workers);
            assert_eq!(pool.rss_ceiling_mb, ceiling);
            assert_eq!(pool.resources.memory_budget_mb, available.min(21 * 1024));
        }
    }

    #[test]
    fn startup_pool_refuses_insufficient_memory_instead_of_rotating_at_boot() {
        for memory_mb in [0, 2 * 1024, WARM_WORKER_MB - 1] {
            assert!(AdmittedPool::admit(&pool_config(), admission_capacity(8, memory_mb)).is_err());
        }
        let mut config = pool_config();
        config.workers = Some(3);
        let small = admission_capacity(8, 9 * 1024);
        assert!(AdmittedPool::admit(&config, small).is_err());
        config.persistent = false;
        let pool = AdmittedPool::admit(&config, small).unwrap();
        assert_eq!(pool.workers, 1);
        assert_eq!(pool.rss_ceiling_mb, 9 * 1024);
    }

    #[test]
    fn startup_charges_one_warm_process_for_four_lanes() {
        let mut config = pool_config();
        config.workers = Some(1);
        config.rss_ceiling_mb = Some(1234);
        config.allowances.lanes = std::num::NonZeroU32::new(4);
        let pool = AdmittedPool::admit(&config, admission_capacity(8, WARM_WORKER_MB)).unwrap();
        assert_eq!(pool.workers, 1);
        assert_eq!(pool.rss_ceiling_mb, 1234);
        assert_eq!(pool.resources.lanes, 4);
        assert_eq!(pool.resources.process_capabilities, 8);
        assert_eq!(pool.resources.usage.lock().unwrap().slots.len(), 4);
        assert!(AdmittedPool::admit(&config, admission_capacity(3, WARM_WORKER_MB)).is_err());
    }

    #[derive(Clone, Default)]
    struct CapturedWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    struct CapturedGuard(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for CapturedGuard {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'writer> tracing_subscriber::fmt::MakeWriter<'writer> for CapturedWriter {
        type Writer = CapturedGuard;

        fn make_writer(&'writer self) -> Self::Writer {
            CapturedGuard(std::sync::Arc::clone(&self.0))
        }
    }

    impl CapturedWriter {
        fn await_release(&self, epoch: &[u8; 32], admission: AdmissionId) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let observed = self.text();
                if observed
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .any(|row| {
                        row["fields"]["phase"] == "compiler_capacity_release"
                            && row["fields"]["admission_id"].as_u64() == Some(admission.get())
                            && row["fields"]["daemon_epoch"] == hex(epoch)
                    })
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "capacity release for admission {} absent: {observed}",
                    admission.get()
                );
                std::thread::park_timeout(Duration::from_millis(5));
            }
        }

        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    #[test]
    fn queued_receiver_drop_releases_issued_capacity_with_exact_identity() {
        for acknowledge in [true, false] {
            let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
            let capacity = admission_capacity(8, 2 * WARM_WORKER_MB);
            let (connection, peer) = UnixStream::pair().unwrap();

            let mut peer = acknowledge.then_some(peer);

            let trace = CapturedWriter::default();
            let subscriber = tracing_subscriber(
                CapturedWriter::default(),
                CapturedWriter::default(),
                trace.clone(),
                tracing_subscriber::EnvFilter::new("info"),
            );
            let (mut dispatcher, receivers) =
                JobDispatcher::open(&resources, DaemonEpoch([9; 32]), true);
            dispatcher.next = Some(test_admission(17));
            tracing::subscriber::with_default(subscriber, || {
                assert!(matches!(
                    dispatcher.admit_now(
                        CompileWorkload::Foreground,
                        Job::Transaction(connection, None),
                        capacity
                    ),
                    Admission::Continue
                ));
                assert_eq!(dispatcher.next, Some(test_admission(18)));
                if let Some(peer) = peer.as_mut() {
                    let mut acknowledgement = [0; 9];
                    peer.read_exact(&mut acknowledgement).unwrap();
                    assert_eq!(acknowledgement[0], ACCEPTED);
                    assert_eq!(&acknowledgement[1..], &17_u64.to_le_bytes());
                }
                assert_eq!(
                    resources.usage.lock().unwrap().grant_count(None),
                    usize::from(acknowledge)
                );
                // Only accepted jobs transfer their permits to the queue.
                drop(receivers);
                if let Some(peer) = peer.as_mut() {
                    let mut bytes = Vec::new();
                    peer.read_to_end(&mut bytes).unwrap();
                    assert_eq!(bytes, [&[7][..], &[9; 32], &17u64.to_le_bytes()].concat());
                }
                let usage = resources.usage.lock().unwrap();
                assert_eq!(
                    (
                        usage.grant_count(None),
                        usage.grant_count(Some(CompileWorkload::Foreground)),
                        usage.cpus
                    ),
                    (0, 0, 0)
                );
                assert!(usage.slots.iter().all(|held| *held == SlotOccupancy::Idle));
            });
            let events = trace
                .text()
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .collect::<Vec<_>>();
            let reservations = events
                .iter()
                .filter(|event| event["fields"]["message"] == "compiler resources reserved")
                .collect::<Vec<_>>();
            let releases = events
                .iter()
                .filter(|event| event["fields"]["phase"] == "compiler_capacity_release")
                .collect::<Vec<_>>();
            assert_eq!(reservations.len(), 1);
            assert_eq!(releases.len(), 1);
            for event in [reservations[0], releases[0]] {
                assert_eq!(event["fields"]["daemon_epoch"], hex(&[9; 32]));
                assert_eq!(event["fields"]["admission_id"], 17);
                assert_eq!(event["fields"]["worker_slot"], 0);
                assert_eq!(event["fields"]["compiler_jobs"], 2);
            }
            assert!(releases[0]["fields"]["elapsed_ns"].as_u64().unwrap() > 0);

            // Even an unused handoff cannot outlive the receiving lane.
            let (connection, mut next) = UnixStream::pair().unwrap();
            dispatcher.admit_now(
                CompileWorkload::Foreground,
                Job::Transaction(connection, None),
                capacity,
            );
            assert_eq!(read_exact_or_crash(&mut next, 1).unwrap(), [BUSY]);
            assert_eq!(resources.usage.lock().unwrap().grant_count(None), 0);
        }
    }

    #[test]
    fn capacity_release_timing_records_exact_owner_after_usage_is_released() {
        let resources = ResourceAdmission::new(2, 2 * WARM_WORKER_MB);
        let mut permit = resources
            .acquire_with_capacity(
                CompileWorkload::Foreground,
                admission_capacity(8, 2 * WARM_WORKER_MB),
            )
            .unwrap();
        permit.identity = Some((DaemonEpoch([9; 32]), test_admission(17)));
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("info"),
        );
        tracing::subscriber::with_default(subscriber, || {
            // The service owner retains this exact permit through cleanup and
            // rotation. Only dropping it changes the independent usage census.
            assert_eq!(
                resources
                    .usage
                    .lock()
                    .unwrap()
                    .grant_count(Some(CompileWorkload::Foreground)),
                1
            );
            assert!(trace.text().is_empty());
            drop(permit);
            let usage = resources.usage.lock().unwrap();
            assert_eq!(
                (
                    usage.grant_count(None),
                    usage.grant_count(Some(CompileWorkload::Foreground)),
                    usage.cpus
                ),
                (0, 0, 0)
            );
        });
        let events = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 1);
        let fields = &events[0]["fields"];
        assert_eq!(fields["phase"], "compiler_capacity_release");
        assert_eq!(fields["daemon_epoch"], hex(&[9; 32]));
        assert_eq!(fields["admission_id"], 17);
        assert_eq!(fields["worker_slot"], 0);
        assert_eq!(fields["compiler_workload"], "foreground");
        assert_eq!(fields["compiler_jobs"], 2);
        assert!(fields["elapsed_ns"].as_u64().unwrap() > 0);
    }

    #[test]
    fn socket_ownership_preserves_existing_and_replacement_endpoints() {
        let path = test_socket("ownership");
        let owner = OwnedSocket::bind(&path).unwrap();
        assert!(OwnedSocket::bind(&path).is_err());
        assert!(UnixStream::connect(&path).is_ok());
        owner.retire().unwrap();
        let replacement = OwnedSocket::bind(&path).unwrap();
        drop(owner);
        assert!(UnixStream::connect(&path).is_ok());
        drop(replacement);
        assert!(!path.exists());
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn a_dead_daemons_socket_is_replaced_under_the_endpoint_lock() {
        let path = test_socket("dead-endpoint");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let owner = OwnedSocket::bind(&path).unwrap();
        assert!(UnixStream::connect(&path).is_ok());
        drop(owner);
        assert!(!path.exists());
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn a_locked_endpoint_is_never_unlinked() {
        let path = test_socket("locked-endpoint");
        drop(UnixListener::bind(&path).unwrap());
        let starting_peer = OwnedSocket::acquire_endpoint_lock(&path).unwrap();
        assert!(OwnedSocket::bind(&path).is_err());
        assert!(
            path.exists(),
            "a starting peer's endpoint path must survive"
        );
        drop(starting_peer);
        fs::remove_file(&path).unwrap();
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn a_live_endpoint_without_the_lock_is_not_unlinked() {
        let path = test_socket("live-unlocked");
        let live = UnixListener::bind(&path).unwrap();
        assert!(OwnedSocket::bind(&path).is_err());
        assert!(UnixStream::connect(&path).is_ok());
        drop(live);
        fs::remove_file(&path).unwrap();
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn explicit_rejection_survives_a_failed_submission_write() {
        let path = test_socket("reject-before-read");
        let socket = OwnedSocket::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = socket.listener.accept().unwrap();
            let mut kind = [0; 8];
            connection.read_exact(&mut kind).unwrap();
            write_rejected(&mut connection, "daemon rotating").unwrap();
            drop(connection);
            drop(socket);
        });
        let large = OsString::from_vec(vec![b'x'; 8 << 20]);
        let error = execute_test_request(&path, &[1; 32], Path::new("/tmp"), &[large]).unwrap_err();
        server.join().unwrap();
        assert!(
            matches!(&error, DaemonError::NotAccepted(message) if message == "daemon rotating"),
            "{error}"
        );
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn transport_loss_during_submission_is_indeterminate() {
        let path = test_socket("lost-during-write");
        let socket = OwnedSocket::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = socket.listener.accept().unwrap();
            let mut kind = [0; 8];
            connection.read_exact(&mut kind).unwrap();
            drop(connection);
            drop(socket);
        });
        let large = OsString::from_vec(vec![b'x'; 8 << 20]);
        let error = execute_test_request(&path, &[1; 32], Path::new("/tmp"), &[large]).unwrap_err();
        server.join().unwrap();
        assert!(!error.is_not_accepted(), "{error}");
        assert!(!error.was_accepted(), "{error}");
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn rotation_explicitly_rejects_queued_requests() {
        let path = test_socket("queued-rotation");
        let socket = OwnedSocket::bind(&path).unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(REQUEST).unwrap();
        client.write_all(&[3; 32]).unwrap();
        client
            .write_all(&encode_request(
                Path::new("/tmp"),
                &test_request(&["Expr.hs".into()]),
            ))
            .unwrap();
        socket.retire().unwrap();
        assert!(!path.exists());
        assert_eq!(read_exact_or_crash(&mut client, 1).unwrap(), [REJECTED]);
        assert_eq!(read_frame(&mut client).unwrap(), b"daemon rotating");
    }

    #[test]
    fn rotation_does_not_wait_forever_for_partial_clients() {
        let path = test_socket("partial-rotation");
        let socket = OwnedSocket::bind(&path).unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(REQUEST).unwrap();
        let started = Instant::now();
        socket.retire().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(read_exact_or_crash(&mut client, 1).unwrap(), [REJECTED]);
        // best-effort: test cleanup of a temp path.
        fs::remove_file(endpoint_lock_path(&path)).ok();
    }

    #[test]
    fn lost_marker_before_acceptance_is_indeterminate() {
        let path = test_socket("missing-marker");
        let socket = OwnedSocket::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = socket.listener.accept().unwrap();
            let mut header = [0; 40];
            connection.read_exact(&mut header).unwrap();
            read_request(&mut connection).unwrap();
        });
        let error = execute_test_request(&path, &[1; 32], Path::new("/tmp"), &["request".into()])
            .unwrap_err();
        server.join().unwrap();
        assert!(!error.is_not_accepted());
        assert!(!error.was_accepted());
        assert!(matches!(error, DaemonError::IncompleteResponse));
    }

    #[test]
    fn request_frames_share_one_allocation_budget() {
        // A maximum-sized binary request and one extra byte of cwd must fail
        // before reading its declared body. Compute the bound independently.
        let limit = MAX_REQUEST_FRAME_BYTES as usize;
        let cwd = b"/dir";
        let capacity = (limit - cwd.len() - crate::request::WORKER_REQUEST_FLAG.len()) / 2;
        for (path, len) in [(cwd.as_slice(), capacity + 1), (b"/dirx", capacity)] {
            let mut wire = Vec::new();
            push_frame(&mut wire, path);
            wire.extend_from_slice(&(len as u32).to_le_bytes());
            let mut cursor = Cursor::new(wire);
            assert!(
                matches!(read_request(&mut cursor), Err(FrontendError::Daemon(message)) if message.contains("remaining request budget"))
            );
            assert_eq!(cursor.position() as usize, cursor.get_ref().len());
        }
        let mut wire = Vec::new();
        push_frame(&mut wire, cwd);
        push_frame(&mut wire, &vec![0u8; capacity]);
        assert_eq!(read_request(&mut &wire[..]).unwrap().1.len(), capacity);
        let mut oversized_cwd = Cursor::new((MAX_REQUEST_FRAME_BYTES + 1).to_le_bytes());
        assert!(
            matches!(read_request(&mut oversized_cwd), Err(FrontendError::Daemon(message)) if message.contains("remaining request budget"))
        );
    }

    #[test]
    fn daemon_tracing_fans_out_safe_info_but_keeps_source_debug_in_the_file() {
        let detailed = CapturedWriter::default();
        let pane = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            detailed.clone(),
            pane.clone(),
            CapturedWriter::default(),
            tracing_subscriber::EnvFilter::new("debug"),
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                target: "tidepool_extract_cmd::daemon",
                compile_request = "request-correlation",
                "compiler request visible"
            );
            tracing::debug!(
                target: "tidepool_extract_cmd::daemon",
                source_root = "/sensitive/source",
                "compiler request source"
            );
        });

        let detailed = detailed.text();
        let pane = pane.text();
        assert!(detailed.contains("compiler request visible"));
        assert!(pane.contains("compiler request visible"));
        assert!(detailed.contains("/sensitive/source"));
        assert!(!pane.contains("/sensitive/source"));
        assert!(!detailed.contains('\u{1b}'));
        assert!(!pane.contains('\u{1b}'));
    }

    #[test]
    fn the_client_and_the_daemon_name_one_compile_request_identically() {
        let cwd = Path::new("/tmp/work");
        for workload in [CompileWorkload::Foreground, CompileWorkload::Preparation] {
            let mut request =
                ExtractRequest::from_cli(&["Expr.hs".into(), "--turn".into()]).unwrap();
            request.set_workload(workload);
            let logical_digest = compile_request_correlation(cwd, &request);
            for jobs in [2, 4, 8, 16] {
                let grant = ExecutionGrant {
                    jobs,
                    capabilities: jobs + 1,
                };
                let mut prepared = prepare_worker_request(request.encode()).unwrap();
                grant_worker_request(&mut prepared, workload, grant).unwrap();
                assert_eq!(prepared.request.execution_grant(), grant);
                assert_eq!(
                    compile_request_correlation(cwd, &prepared.request),
                    logical_digest
                );
            }
        }
        let request = ExtractRequest::from_cli(&["Expr.hs".into(), "--turn".into()]).unwrap();
        let mut preparation = request.clone();
        preparation.set_workload(CompileWorkload::Preparation);
        assert_ne!(
            compile_request_correlation(cwd, &request),
            compile_request_correlation(cwd, &preparation)
        );
        let other = ExtractRequest::from_cli(&["Other.hs".into()]).unwrap();
        assert_ne!(
            compile_request_correlation(cwd, &request),
            compile_request_correlation(cwd, &other)
        );
    }

    #[test]
    fn typed_request_correlation_preserves_frozen_wire_and_field_order() {
        // Fixed current worker packets keep the expected correlation independent
        // of the grant-normalized encoder. These cover query, plan, prepare and
        // resident-acquisition modes, including source/template/receipt bodies.
        let packets = [
            "5450524551303336000100000001000000010000000107000000457870722e6873",
            "5450524551303336000100000001000000010000003a400000006161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616142000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e37000109000000446174612e4c69737401030000006d617001000000000000000c000000646973706c61792d6f6e6c790a000000616e737765722e62696e",
            "54505245513033360001000000010000000100000040aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa020000000b000000696d706f7274205a20282917000000696d706f7274207175616c69666965642041206173205101040000004c6962370b00000078203c2d20707572652031001e0000007b7b43454c4c5f494d504f5254537d7d0a7b7b43454c4c5f424f44597d7d0009000000706c616e2e63626f72",
            "5450524551303336000100000001000000010000003c400000006161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616142000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e370b00000078203c2d20707572652031001e0000007b7b43454c4c5f494d504f5254537d7d0a7b7b43454c4c5f424f44597d7d000c000000706c616e2d7265636569707462626262626262626262626262626262626262626262626262626262626262621300000000000000020000000000000000000000020700000000000000010000000000000003090000006f7065726174696f6e0d00000070726570617265642e63626f72020000002a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a01000100000000007f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f01100000000000000100000087878787878787878787878787878787878787878787878787878787878787875106000000000000",
            "5450524551303336000100000001000000010000003940000000616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161616161610042000000313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131312e37",
        ];
        for payload in packets.into_iter().flat_map(|payload| {
            [
                payload.to_owned(),
                format!("{}01{}", &payload[..16], &payload[18..]),
            ]
        }) {
            for cwd in [Path::new("/tmp/work"), Path::new("/tmp/λ work")] {
                let payload = payload
                    .as_bytes()
                    .chunks_exact(2)
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>();
                let mut expected_frame = Vec::new();
                for bytes in [cwd.as_os_str().as_bytes(), payload.as_slice()] {
                    expected_frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    expected_frame.extend_from_slice(bytes);
                }
                let expected = hex(&blake3::hash(&expected_frame).as_bytes()[..8]);
                let mut prepared = prepare_worker_request(payload).unwrap();
                assert_eq!(encode_request(cwd, &prepared.request), expected_frame);
                let workload = prepared.request.workload();
                for jobs in [1, 2, 16] {
                    grant_worker_request(
                        &mut prepared,
                        workload,
                        ExecutionGrant {
                            jobs,
                            capabilities: jobs + 1,
                        },
                    )
                    .unwrap();
                    assert_eq!(
                        compile_request_correlation(cwd, &prepared.request),
                        expected
                    );
                    let emitted = ExtractRequest::decode(&prepared.request.encode()).unwrap();
                    assert_eq!(
                        emitted.execution_grant(),
                        ExecutionGrant {
                            jobs,
                            capabilities: jobs + 1
                        }
                    );
                }
            }
        }
        let left = ExtractRequest::from_cli(&[
            "Expr.hs".into(),
            "--include".into(),
            "a".into(),
            "--include".into(),
            "b".into(),
        ])
        .unwrap();
        let right = ExtractRequest::from_cli(&[
            "Expr.hs".into(),
            "--include".into(),
            "b".into(),
            "--include".into(),
            "a".into(),
        ])
        .unwrap();
        assert_ne!(
            compile_request_correlation(Path::new("/tmp"), &left),
            compile_request_correlation(Path::new("/tmp"), &right)
        );
    }

    #[test]
    fn parsed_request_placement_keeps_grant_and_original_correlation_separate() {
        let cwd = Path::new("/tmp/work");
        let args = vec![
            "Expr.hs".into(),
            "--include".into(),
            "inc".into(),
            "--build-products-dir".into(),
            "products".into(),
        ];
        let typed = test_request(&args);
        let mut prepared = prepare_worker_request(typed.encode()).unwrap();
        assert_eq!(prepared.preparation.cli_parses, 0);
        assert_eq!(prepared.preparation.typed_decodes, 1);
        let original = compile_request_correlation(cwd, &typed);
        let grant = ExecutionGrant {
            jobs: 4,
            capabilities: 3,
        };
        grant_worker_request(&mut prepared, CompileWorkload::Foreground, grant).unwrap();
        assert_eq!(
            compile_request_correlation(cwd, &prepared.request),
            original
        );
        let mut placement =
            BuildProductsNamespace::new(PathBuf::from("epoch/0"), BuildProductsTransport::Daemon);
        assert!(placement.place(cwd, &mut prepared.request).is_empty());
        let emitted = ExtractRequest::decode(&prepared.request.encode()).unwrap();
        assert_eq!(emitted.execution_grant(), grant);
        let mut expected = ExtractRequest::from_cli(&[
            "Expr.hs".into(),
            "--include".into(),
            "inc".into(),
            "--build-products-dir".into(),
            "products/epoch/0".into(),
        ])
        .unwrap();
        expected.set_execution_grant(grant);
        assert_eq!(emitted.encode(), expected.encode());
        assert_eq!(
            typed.cli_argv(),
            ExtractRequest::from_cli(&[
                "Expr.hs".into(),
                "--include".into(),
                "inc".into(),
                "--build-products-dir".into(),
                "products".into()
            ])
            .unwrap()
            .cli_argv()
        );
        assert_ne!(compile_request_correlation(cwd, &emitted), original);
    }

    #[test]
    fn the_daemon_trace_carries_the_compile_request_span_as_json() {
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
        );

        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!(
                target: "tidepool_extract_cmd::daemon",
                "compile_request",
                run_id = "run-7",
                compile_request = "abcdef0123456789",
                followed_rotation = true,
                served = 256_u64,
            );
            let _entered = span.enter();
            tracing::info!(target: "tidepool_extract_cmd::daemon", "compiler request started");
        });

        let lines: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let started = lines
            .iter()
            .find(|line| line["fields"]["message"] == "compiler request started")
            .expect("the daemon trace holds the request event");
        assert_eq!(started["spans"][0]["name"], "compile_request");
        assert_eq!(started["spans"][0]["run_id"], "run-7");
        assert_eq!(started["spans"][0]["compile_request"], "abcdef0123456789");
        assert_eq!(started["spans"][0]["followed_rotation"], true);
        let closed = lines
            .iter()
            .find(|line| line["fields"]["message"] == "close")
            .expect("the request span closes with its duration");
        assert_eq!(closed["span"]["name"], "compile_request");
        assert!(closed["fields"]["time.busy"].is_string());
    }

    #[test]
    fn compiler_timings_and_structure_are_forwarded_to_the_daemon_trace() {
        let reuse = r#"tidepool-reuse {"schema":1,"cycle":621890506509752,"purpose":"general","stage":"source_frontend","decision":"hit","reason":"matched","items":1,"bytes":null,"observed_ns":621890512307275,"unit":"main","module":"CompilerWidthLeaf00","version_kind":"source_fingerprint","version":"cb94c89252fb7ccb94e11ddcdd6331e6"}"#;
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber_with_trace_filter(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
            compiler_trace_filter(None, None),
        );

        tracing::subscriber::with_default(subscriber, || {
            log_compile_timing(
                "run-7",
                "abcdef0123456789",
                b"tidepool-timing phase=cycle_modules_wall ms=14700\n\
tidepool-timing-detail parent=prepared_recover phase=lookup ms=5\n\
tidepool-timing-module module=Execute ms=17 interface_ms=4\n\
tidepool-timing-module-detail module=Execute parent=module_interface phase=make_iface ms=4\n\
tidepool-count name=prepared_recover_rounds count=2\n\
tidepool-meta-execution request=7 unit=\"main\" module=\"Original\"\n\
tidepool-canonical-frontend module=Original\n\
tidepool-canonical-finalization module=Original\n\
tidepool-checked module=Inspect target=False\n\
tidepool-target phase=desugar module=Execute\n",
            );
            log_compile_timing(
                "run-7",
                "abcdef0123456789",
                format!(
                    "  {reuse}\ntidepool-reuse-error: witness failed\nOriginal.hs:1: error: tidepool-reuse is not in scope\n"
                )
                .as_bytes(),
            );
        });

        let output = trace.text();
        let mut events = output
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap());
        let event = events.next().unwrap();
        assert_eq!(event["fields"]["message"], "compiler timing");
        assert_eq!(event["fields"]["run_id"], "run-7");
        assert_eq!(event["fields"]["compile_request"], "abcdef0123456789");
        assert_eq!(
            event["fields"]["line"],
            "tidepool-timing phase=cycle_modules_wall ms=14700"
        );
        let structural: Vec<_> = events
            .map(|event| event["fields"]["line"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            structural,
            [
                "tidepool-timing-detail parent=prepared_recover phase=lookup ms=5",
                "tidepool-timing-module module=Execute ms=17 interface_ms=4",
                "tidepool-timing-module-detail module=Execute parent=module_interface phase=make_iface ms=4",
                "tidepool-count name=prepared_recover_rounds count=2",
                "tidepool-meta-execution request=7 unit=\"main\" module=\"Original\"",
                "tidepool-canonical-frontend module=Original",
                "tidepool-canonical-finalization module=Original",
                "tidepool-checked module=Inspect target=False",
                "tidepool-target phase=desugar module=Execute",
                reuse,
            ]
        );
    }

    #[test]
    fn structured_compiler_logs_decode_typed_records_and_retain_failures() {
        let pane = CapturedWriter::default();
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber_with_trace_filter(
            CapturedWriter::default(),
            pane.clone(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
            compiler_trace_filter(None, None),
        );

        tracing::subscriber::with_default(subscriber, || {
            let mut worker_stderr = b"tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":1,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"warn\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":2,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"info\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":3,\"fields\":{\"admission_id\":18446744073709551615}}\n\
tidepool-log {\"schema\":1,\"level\":\"debug\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":4,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"trace\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":5,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"\\u006c\\u0065\\u0076\\u0065\\u006c\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":6,\"fields\":{\"text\":\"line\\nvalue\",\"negative\":-1,\"ok\":true,\"none\":null}}\n\
tidepool-log {\"schema\":1,\"level\":\"nope\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":7,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"error\"\n\
tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\"\n\
tidepool-log {\"schema\":2,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":8,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"error\",\"level\":\"trace\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":9,\"fields\":{}}\n\
tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":10,\"fields\":{},\"unknown\":true}\n\
tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":11,\"fields\":{\"x\":1,\"x\":2}}\n\
tidepool-log {not json}\n\
tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":12,\"fields\":{}} trailing\n"
                .to_vec();
            worker_stderr.extend_from_slice(PRODUCER_SHAPE_LOG.trim_end().as_bytes());
            worker_stderr.push(b'\n');
            log_compile_timing("run-severity", "request-severity", &worker_stderr);
        });

        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let compiler: Vec<_> = events
            .iter()
            .filter(|event| {
                event["fields"]["message"] == "compiler trace"
                    || event["fields"]["message"] == "compiler trace (malformed)"
            })
            .collect();
        assert_eq!(compiler.len(), 16);
        let levels: Vec<_> = compiler
            .iter()
            .map(|event| event["level"].as_str().unwrap())
            .collect();
        assert_eq!(
            &levels[..6],
            ["ERROR", "WARN", "INFO", "DEBUG", "TRACE", "ERROR"]
        );
        assert!(levels[6..15].iter().all(|level| *level == "DEBUG"));
        assert_eq!(levels[15], "TRACE");
        assert_eq!(compiler[7]["fields"]["malformed"], true);
        assert_eq!(compiler[8]["fields"]["malformed"], true);
        assert_eq!(compiler[9]["fields"]["malformed"], true);
        assert!(compiler[6]["fields"]["line"]
            .as_str()
            .unwrap()
            .contains("\"level\":\"nope\""));
        assert_eq!(
            compiler[7]["fields"]["line"],
            "tidepool-log {\"schema\":1,\"level\":\"error\""
        );
        assert_eq!(compiler[13]["fields"]["line"], "tidepool-log {not json}");
        assert_eq!(
            compiler[14]["fields"]["line"],
            "tidepool-log {\"schema\":1,\"level\":\"error\",\"target\":\"t\",\"event\":\"e\",\"observed_ns\":12,\"fields\":{}} trailing"
        );
        assert_eq!(
            compiler[15]["fields"]["line"],
            PRODUCER_SHAPE_LOG.trim_end()
        );

        // The pane keeps its independent warn threshold: Error and Warn surface,
        // while lower severities and malformed diagnostics stay in the trace.
        let pane = pane.text();
        assert_eq!(pane.matches("compiler trace").count(), 3);
        assert!(!pane.contains("compiler trace (malformed)"));

        // Malformed structured lines are measurements, never source errors:
        // the diagnostic renderer keeps the real GHC diagnostic and drops them.
        let rendered = String::from_utf8(
            diagnostic_stderr(
                b"tidepool-log {\"schema\":1,\"level\":\"error\"\n\
tidepool-log {not json}\n\
Original.hs:1:1: error: real diagnostic\n",
            )
            .to_vec(),
        )
        .unwrap();
        assert!(!rendered.contains("tidepool-log"));
        assert!(rendered.contains("Original.hs:1:1: error: real diagnostic"));
    }

    #[test]
    fn raw_compiler_detail_filter_preserves_request_errors_and_reuse_rows() {
        let detailed = CapturedWriter::default();
        let trace = CapturedWriter::default();
        let raw_filter = "debug,tidepool_extract_cmd::daemon::compiler_detail=off";
        let worker_stderr = b"tidepool-timing phase=cycle_modules_wall ms=7\n\
tidepool-timing-detail parent=prepared_recover phase=lookup ms=1\n\
tidepool-timing-module-detail module=Execute phase=interface ms=1\n\
tidepool-count name=prepared_recover_rounds count=2\n\
tidepool-reuse {\"decision\":\"hit\"}\n\
tidepool-reuse-error: witness failed\n";
        let subscriber = tracing_subscriber_with_trace_filter(
            detailed.clone(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new(raw_filter),
            compiler_trace_filter(Some(raw_filter), None),
        );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                target: "tidepool_extract_cmd::daemon",
                run_id = "run-filter",
                compile_request = "request-filter",
                "compiler request started"
            );
            log_compile_timing("run-filter", "request-filter", worker_stderr);
            tracing::error!(
                target: "tidepool_extract_cmd::daemon",
                run_id = "run-filter",
                compile_request = "request-filter",
                "compiler request failed"
            );
        });

        let events = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let retained_lines = events
            .iter()
            .filter(|event| event["fields"]["message"] == "compiler timing")
            .map(|event| event["fields"]["line"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(retained_lines.contains(&"tidepool-timing phase=cycle_modules_wall ms=7"));
        assert!(retained_lines.contains(&"tidepool-reuse {\"decision\":\"hit\"}"));
        assert!(retained_lines
            .iter()
            .all(|line| !is_raw_compiler_detail(line)));
        assert!(!retained_lines.contains(&"tidepool-reuse-error: witness failed"));
        assert!(String::from_utf8(diagnostic_stderr(worker_stderr).to_vec())
            .unwrap()
            .contains("tidepool-reuse-error: witness failed"));
        assert!(events.iter().any(|event| {
            event["fields"]["message"] == "compiler request started"
                && event["fields"]["run_id"] == "run-filter"
                && event["fields"]["compile_request"] == "request-filter"
        }));
        assert!(events.iter().any(|event| {
            event["fields"]["message"] == "compiler request failed"
                && event["fields"]["run_id"] == "run-filter"
                && event["fields"]["compile_request"] == "request-filter"
        }));

        let detailed_text = detailed.text();
        assert!(detailed_text.contains("compiler request started"));
        assert!(detailed_text.contains("compiler request failed"));
        assert!(!detailed_text.contains("tidepool-reuse-error: witness failed"));
        assert!(!detailed_text.contains("tidepool-timing-detail"));
        assert!(!detailed_text.contains("tidepool-timing-module-detail"));
        assert!(!detailed_text.contains("tidepool-count"));
    }

    #[test]
    fn minimal_compiler_profile_keeps_request_summary_and_excludes_raw_detail() {
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber_with_trace_filter(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("off"),
            compiler_trace_filter(None, Some("minimal")),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "tidepool_extract_cmd::daemon", run_id = "minimal",
                "compiler request started");
            log_compile_timing(
                "minimal",
                "request",
                b"tidepool-validation {\"schema\":1}\n",
            );
            let summary = b"tidepool-compiler-summary {\"schema\":1,\"owner\":\"WorldReceipt\",\"outcome\":\"returned\",\"wall_ns\":17,\"phases\":{}}\n";
            log_compile_timing("minimal", "request", summary);
            assert!(diagnostic_stderr(summary).is_empty());
            tracing::debug!(target: RAW_COMPILER_DETAIL_TARGET, detail = "large payload",
                "worker timing detail");
        });
        let output = trace.text();
        assert!(output.contains("compiler request started"));
        assert!(output.contains("tidepool-validation"));
        assert!(output.contains("tidepool-compiler-summary"));
        assert!(output.contains("WorldReceipt"));
        assert!(!output.contains("worker timing detail"));
        assert!(!output.contains("large payload"));
    }

    #[test]
    fn selected_compiler_profiles_own_detail_policy_over_ambient_overrides() {
        for profile in [CompilerTraceProfile::Minimal, CompilerTraceProfile::Full] {
            let trace = CapturedWriter::default();
            let contradictory = format!(
                "{RAW_COMPILER_DETAIL_TARGET}={}",
                if profile == CompilerTraceProfile::Minimal {
                    "debug"
                } else {
                    "off"
                }
            );
            let subscriber = tracing_subscriber_with_trace_filter(
                CapturedWriter::default(),
                CapturedWriter::default(),
                trace.clone(),
                tracing_subscriber::EnvFilter::new("off"),
                compiler_trace_filter(Some(&contradictory), Some(profile.name())),
            );
            tracing::subscriber::with_default(subscriber, || {
                emit_compiler_trace_profile(
                    Some(profile),
                    Some(Path::new("/owned/compiler.jsonl")),
                );
                for mut reply in [&[][..], &[1, 2][..]] {
                    assert!(matches!(
                        read_worker_response(&mut reply, profile),
                        Err(DaemonError::IncompleteResponse)
                    ));
                }
                identify_request(
                    DaemonEpoch([3; 32]),
                    test_admission(7),
                    RequestOrdinal(2),
                    Path::new("/owned/source"),
                    &ExtractRequest::default(),
                );
                log_compile_timing("owned", "digest", b"tidepool-validation {\"schema\":1,\"invocation_id\":2,\"worker_pid\":123,\"start_ns\":10,\"end_ns\":20,\"wall_ns\":10,\"cpu_ns\":9,\"clock_domain\":\"ghc_monotonic_ns\",\"outcome\":\"success\",\"counts\":{}}\ntidepool-timing-detail parent=prepared_recover phase=lookup ms=1\ntidepool-module-counts name=raw_projection_output owner_unit=main owner_module=Execute count_ns=21 successful_groups=2 original_encoding_bytes=70\n");
            });
            let output = trace.text();
            let rows = output
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .collect::<Vec<_>>();
            let receipt = rows
                .iter()
                .find(|row| row["fields"]["message"] == "compiler trace profile applied")
                .unwrap();
            assert_eq!(receipt["fields"]["profile"], profile.name());
            assert_eq!(receipt["fields"]["raw_detail"], profile.raw_detail());
            let reads: Vec<_> = rows
                .iter()
                .filter(|row| row["fields"]["message"] == "first worker response bytes")
                .map(|row| row["fields"]["bytes"].as_u64().unwrap())
                .collect();
            match profile {
                CompilerTraceProfile::Full => assert_eq!(reads, [2]),
                CompilerTraceProfile::Minimal => assert!(reads.is_empty()),
            }
            assert!(rows.iter().any(|row| row["fields"]["message"]
                == "compiler request identified"
                && row["fields"]["admission_id"] == 7
                && row["fields"]["request_ordinal"] == 2));
            assert!(output.contains("tidepool-validation"));
            assert_eq!(
                output.contains("tidepool-timing-detail"),
                profile == CompilerTraceProfile::Full
            );
            assert_eq!(
                output.contains("tidepool-module-counts"),
                profile == CompilerTraceProfile::Full
            );
        }
        assert!(CompilerTraceProfile::parse(Some("unknown")).is_err());
    }

    #[test]
    fn machine_stderr_is_kept_in_daemon_log_but_removed_from_diagnostics() {
        let stderr = b"ghc: panic!\ntidepool-timing phase=load ms=12\n  tidepool-meta-execution request=7 unit=\"main\" module=\"Original\"\n  tidepool-checked module=Foo target=True\ntidepool-dependency-witness nodes=3\n  tidepool-reuse {\"schema\":1}\ntidepool-reuse-error: witness failed\nOriginal.hs:1: error: tidepool-reuse is not in scope\nuseful detail\n";
        let diagnostic = String::from_utf8(diagnostic_stderr(stderr)).unwrap();
        assert_eq!(
            diagnostic,
            "ghc: panic!\ntidepool-reuse-error: witness failed\nOriginal.hs:1: error: tidepool-reuse is not in scope\nuseful detail"
        );
        let filtered = String::from_utf8_lossy(stderr);
        assert!(filtered.contains("tidepool-timing"));
        assert!(filtered.contains("tidepool-checked"));
    }

    #[test]
    fn the_daemon_trace_file_sits_beside_the_compiler_log() {
        assert_eq!(
            trace_path(Path::new("/tmp/project/.exomonad/logs/run-1-compiler.log")),
            Path::new("/tmp/project/.exomonad/logs/run-1-compiler.jsonl")
        );
    }

    fn test_socket(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("tp-daemon-wire-{name}-{}.sock", std::process::id()))
    }

    #[test]
    fn encode_request_matches_the_documented_wire_shape() {
        let cwd = Path::new("/tmp/work");
        let request = test_request(&["Expr.hs".into()]);
        let payload = b"TPREQ036\0\x01\0\0\0\x01\0\0\0\x01\0\0\0\x01\x07\0\0\0Expr.hs";
        let mut expected = b"\x09\0\0\0/tmp/work".to_vec();
        expected.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        expected.extend_from_slice(payload);
        assert_eq!(encode_request(cwd, &request), expected);
    }

    #[test]
    fn encode_request_round_trips_through_a_hand_rolled_decoder() {
        let cwd = path_from_bytes(b"/a/b c/\xff".to_vec());
        let request = test_request(&["Expr.hs".into(), "--include".into(), "x y".into()]);
        let bytes = encode_request(&cwd, &request);
        let mut cur = Cursor::new(&bytes);
        for expected in [cwd.as_os_str().as_bytes(), &request.encode()] {
            let mut count = [0; 4];
            cur.read_exact(&mut count).unwrap();
            let mut raw = vec![0; u32::from_le_bytes(count) as usize];
            cur.read_exact(&mut raw).unwrap();
            assert_eq!(raw, expected);
        }
        assert_eq!(cur.position() as usize, bytes.len());
        for cut in 0..bytes.len() {
            assert!(read_request(&mut &bytes[..cut]).is_err());
        }
        let (received_cwd, payload) = read_request(&mut &bytes[..]).unwrap();
        assert_eq!(received_cwd, cwd);
        assert_eq!(
            prepare_worker_request(payload).unwrap().request.encode(),
            request.encode()
        );
    }

    #[test]
    fn compiler_request_correlation_is_stable_and_content_addressed() {
        let request = ExtractRequest::from_cli(&["Expr.hs".into()]).unwrap();
        assert_ne!(
            compile_request_correlation(Path::new("/work"), &request),
            compile_request_correlation(Path::new("/other-work"), &request)
        );
    }

    #[test]
    fn malformed_typed_worker_request_is_rejected() {
        for payload in [b"Expr.hs".as_slice(), b"TPREQ036", b"--worker-request-v36"] {
            assert!(prepare_worker_request(payload.to_vec()).is_err());
        }
        let mut old = Vec::new();
        push_frame(&mut old, b"/tmp");
        old.extend_from_slice(&2u32.to_le_bytes());
        for arg in test_request(&["Expr.hs".into()]).worker_argv() {
            push_frame(&mut old, arg.as_bytes());
        }
        let (_, payload) = read_request(&mut &old[..]).unwrap();
        assert!(prepare_worker_request(payload).is_err());
    }

    fn encode_response_bytes(code: i32, stdout: &[u8], stderr: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&code.to_le_bytes());
        push_frame(&mut buf, stdout);
        push_frame(&mut buf, stderr);
        buf
    }

    #[test]
    fn response_payload_limit_refuses_forged_header_before_body_read() {
        let mut bytes = 0i32.to_le_bytes().to_vec();
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut input = Cursor::new(bytes);
        assert!(matches!(decode_response(&mut input),
            Err(DaemonError::ResponseTooLarge { declared, remaining })
            if declared == u64::from(u32::MAX) && remaining == u64::from(MAX_RESPONSE_PAYLOAD_BYTES)));
        assert_eq!(input.position(), 8);
        let mut rejection = Cursor::new(u32::MAX.to_le_bytes());
        assert!(matches!(
            read_frame(&mut rejection),
            Err(DaemonError::ResponseTooLarge { .. })
        ));
        assert_eq!(rejection.position(), 4);
    }

    #[test]
    fn response_payload_limit_accepts_exact_aggregate_and_refuses_overflow() {
        let half = (MAX_RESPONSE_PAYLOAD_BYTES / 2) as usize;
        let out = vec![b'o'; half];
        let err = vec![b'e'; half];
        let mut wire = Vec::new();
        write_response(
            &mut wire,
            &crate::ReceivedCompilerDiagnostic {
                code: 0,
                stdout: out.clone(),
                stderr: err.clone(),
            },
        )
        .unwrap();
        let decoded = decode_response(&mut Cursor::new(wire)).unwrap();
        assert_eq!(decoded.code, 0);
        assert_eq!(decoded.stdout, out);
        assert_eq!(decoded.stderr, err);

        let mut overflow = 0i32.to_le_bytes().to_vec();
        push_frame(&mut overflow, b"x");
        overflow.extend_from_slice(&MAX_RESPONSE_PAYLOAD_BYTES.to_le_bytes());
        let mut input = Cursor::new(overflow);
        assert!(matches!(decode_response(&mut input),
            Err(DaemonError::ResponseTooLarge { declared, remaining })
            if declared == u64::from(MAX_RESPONSE_PAYLOAD_BYTES)
                && remaining == u64::from(MAX_RESPONSE_PAYLOAD_BYTES - 1)));
        assert_eq!(input.position(), 13);
        let mut output = Vec::new();
        assert!(write_response(
            &mut output,
            &crate::ReceivedCompilerDiagnostic {
                code: 0,
                stdout: vec![0; MAX_RESPONSE_PAYLOAD_BYTES as usize],
                stderr: b"x".to_vec()
            }
        )
        .is_err());
        assert!(
            output.is_empty(),
            "oversized response must fail before output or encoding"
        );
    }

    #[test]
    fn unconfirmed_response_retains_diagnostics_without_completed_output() {
        let mut wire = Vec::new();
        write_unconfirmed_response(
            &mut wire,
            &crate::ReceivedCompilerDiagnostic {
                code: 0,
                stdout: b"primary report".to_vec(),
                stderr: b"original stderr".to_vec(),
            },
            "END lost",
        )
        .unwrap();
        let failure = decode_output(&mut Cursor::new(&wire)).unwrap_err();
        let original = failure.completion_failure().unwrap();
        assert_eq!(original.diagnostic().exit_code(), 0);
        assert_eq!(original.diagnostic().stdout(), b"primary report");
        assert_eq!(original.diagnostic().stderr(), b"original stderr");
        assert_eq!(original.end_cause(), "END lost");
        let failure = DaemonError::AfterAcceptance(Box::new(failure));
        assert!(failure.was_accepted());
        assert!(!failure.permits_rebind());
        let exposed = crate::SpawnError::indeterminate_daemon("bound compiler", failure);
        assert!(!exposed.definitely_unsubmitted());
        assert!(!exposed.permits_rebind());
        assert_eq!(
            exposed.completion_failure().unwrap().diagnostic().stdout(),
            b"primary report"
        );

        // The previous decoder reads a signed exit code then an output length.
        // Both interpretations must fail closed, including wait-status truncation.
        let old_code = i32::from_le_bytes(wire[..4].try_into().unwrap());
        let old_length = u32::from_le_bytes(wire[4..8].try_into().unwrap());
        assert_ne!(encode_wait_status(old_code), 0);
        assert!(old_length > MAX_RESPONSE_PAYLOAD_BYTES);
        let mut ordinary = Vec::new();
        assert!(write_response(
            &mut ordinary,
            &crate::ReceivedCompilerDiagnostic {
                code: old_code,
                stdout: b"".to_vec(),
                stderr: b"".to_vec()
            }
        )
        .is_err());
        assert!(ordinary.is_empty());

        for end in 0..wire.len() {
            let error = decode_output(&mut Cursor::new(&wire[..end])).unwrap_err();
            assert!(
                error.completion_failure().is_none(),
                "partial envelope issued evidence at {end}"
            );
        }
        wire[7] = b'2';
        assert!(matches!(
            decode_output(&mut Cursor::new(wire)),
            Err(DaemonError::Protocol(_))
        ));
    }

    #[test]
    fn unconfirmed_response_rejects_invalid_end_cause_and_failed_delivery() {
        let mut wire = UNCONFIRMED_RESPONSE.to_vec();
        wire.extend_from_slice(&1i32.to_le_bytes());
        push_frame(&mut wire, b"body report");
        push_frame(&mut wire, b"visible diagnostic");
        push_frame(&mut wire, &[0xff]);
        let error = decode_output(&mut Cursor::new(wire)).unwrap_err();
        assert!(matches!(error, DaemonError::Protocol(_)));
        assert!(error.completion_failure().is_none());

        struct Disconnected;
        impl Write for Disconnected {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "peer retired"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(
            write_unconfirmed_response(
                &mut Disconnected,
                &crate::ReceivedCompilerDiagnostic {
                    code: 1,
                    stdout: b"body report".to_vec(),
                    stderr: b"visible diagnostic".to_vec()
                },
                "END failed"
            )
            .is_err(),
            "diagnostic delivery loss became confirmed completion"
        );
    }

    #[test]
    fn unconfirmed_response_does_not_hide_final_flush_failure() {
        struct FlushLost(Vec<u8>);
        impl Write for FlushLost {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "diagnostic delivery lost",
                ))
            }
        }
        let mut output = FlushLost(Vec::new());
        assert!(
            matches!(write_unconfirmed_response(&mut output, &crate::ReceivedCompilerDiagnostic { code: 23, stdout: b"body report".to_vec(), stderr: b"visible diagnostic".to_vec() }, "original END failure"), Err(FrontendError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe)
        );
        // Even when all bytes reached the buffer, they issue only diagnostics.
        let error = decode_output(&mut Cursor::new(output.0)).unwrap_err();
        assert_eq!(
            error.completion_failure().unwrap().end_cause(),
            "original END failure"
        );
    }

    #[test]
    fn unconfirmed_response_bounds_combined_diagnostics_and_end_cause() {
        let mut wire = Vec::new();
        assert!(write_unconfirmed_response(
            &mut wire,
            &crate::ReceivedCompilerDiagnostic {
                code: 1,
                stdout: vec![0; MAX_RESPONSE_PAYLOAD_BYTES as usize],
                stderr: b"".to_vec()
            },
            "x"
        )
        .is_err());
        assert!(wire.is_empty(), "combined budget refused after encoding");
        assert!(write_unconfirmed_response(
            &mut wire,
            &crate::ReceivedCompilerDiagnostic {
                code: 1,
                stdout: b"".to_vec(),
                stderr: b"".to_vec()
            },
            &"x".repeat(MAX_END_CAUSE_BYTES as usize + 1)
        )
        .is_err());
        assert!(wire.is_empty(), "END cause budget refused after encoding");

        let mut header = UNCONFIRMED_RESPONSE.to_vec();
        header.extend_from_slice(&1i32.to_le_bytes());
        push_frame(&mut header, b"original");
        push_frame(&mut header, b"");
        header.extend_from_slice(&u32::MAX.to_le_bytes());
        let length = header.len();
        let mut reader = Cursor::new(header);
        assert!(
            matches!(decode_output(&mut reader), Err(DaemonError::ResponseTooLarge {
            declared, remaining
        }) if declared == u64::from(u32::MAX) && remaining == u64::from(MAX_END_CAUSE_BYTES))
        );
        assert_eq!(
            reader.position(),
            length as u64,
            "decoder read an oversized END body"
        );
    }

    #[test]
    fn response_payload_limit_matches_worker_capture_budget() {
        let definition = format!("maxResponsePayloadBytes = {}", MAX_RESPONSE_PAYLOAD_BYTES);
        assert!(WORKER_SERVER_SOURCE.lines().any(|line| line == definition));
    }

    #[test]
    fn response_payload_limit_after_acceptance_is_indeterminate() {
        let socket = test_socket("accepted-oversized");
        fs::remove_file(&socket).ok();
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut header = [0u8; 40];
            connection.read_exact(&mut header).unwrap();
            read_request(&mut connection).unwrap();
            connection.write_all(&[ACCEPTED]).unwrap();
            connection.write_all(&1u64.to_le_bytes()).unwrap();
            connection.write_all(&0i32.to_le_bytes()).unwrap();
            connection.write_all(&u32::MAX.to_le_bytes()).unwrap();
        });
        let error = execute_test_request(&socket, &[1; 32], Path::new("/tmp"), &["request".into()])
            .unwrap_err();
        server.join().unwrap();
        assert!(error.was_accepted());
        assert!(!error.permits_rebind());
        assert!(matches!(error,
            DaemonError::AfterAcceptance(inner) if matches!(*inner, DaemonError::ResponseTooLarge { .. })));
        fs::remove_file(socket).ok();
    }

    #[test]
    fn decode_response_round_trips() {
        let bytes = encode_response_bytes(2, b"out text", b"err text");
        let mut cur = Cursor::new(bytes);
        let response = decode_response(&mut cur).unwrap();
        assert_eq!(response.code, 2);
        assert_eq!(response.stdout, b"out text");
        assert_eq!(response.stderr, b"err text");
    }

    #[test]
    fn decode_response_negative_exit_code_round_trips() {
        let bytes = encode_response_bytes(-1, b"", b"");
        let mut cur = Cursor::new(bytes);
        let response = decode_response(&mut cur).unwrap();
        assert_eq!(response.code, -1);
    }

    #[test]
    fn decode_response_truncated_length_prefix_is_crashed() {
        // Only 2 of the 4 exit-code bytes.
        let bytes = vec![0u8, 1u8];
        let mut cur = Cursor::new(bytes);
        match decode_response(&mut cur) {
            Err(DaemonError::IncompleteResponse) => {}
            other => panic!("expected IncompleteResponse, got {other:?}"),
        }
    }

    #[test]
    fn decode_response_truncated_frame_body_is_crashed() {
        // Exit code is complete; stdout claims 100 bytes but only 3 follow.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&100u32.to_le_bytes());
        bytes.extend_from_slice(b"abc");
        let mut cur = Cursor::new(bytes);
        match decode_response(&mut cur) {
            Err(DaemonError::IncompleteResponse) => {}
            other => panic!("expected IncompleteResponse, got {other:?}"),
        }
    }

    #[test]
    fn decode_response_empty_stream_is_crashed() {
        let mut cur = Cursor::new(Vec::<u8>::new());
        match decode_response(&mut cur) {
            Err(DaemonError::IncompleteResponse) => {}
            other => panic!("expected IncompleteResponse, got {other:?}"),
        }
    }

    #[test]
    fn exit_status_round_trips_0_1_2() {
        for code in [0i32, 1, 2] {
            let status = ExitStatus::from_raw(encode_wait_status(code));
            assert_eq!(status.code(), Some(code), "code {code} did not round-trip");
            assert_eq!(status.success(), code == 0);
        }
    }

    #[test]
    fn exit_status_negative_code_truncates_like_a_real_process() {
        // A real process's exit(-1) is observed as exit code 255 by a
        // waiting shell/parent — encode_wait_status must match that, not
        // invent a different truncation.
        let status = ExitStatus::from_raw(encode_wait_status(-1));
        assert_eq!(status.code(), Some(255));
    }

    #[test]
    fn preflight_stalled_peer_obeys_readiness_deadline() {
        let socket = test_socket("preflight-deadline");
        let listener = UnixListener::bind(&socket).unwrap();
        let (release, held) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut request = [0u8; 8];
            connection.read_exact(&mut request).unwrap();
            connection.write_all(PREFLIGHT_RESPONSE).unwrap();
            held.recv().unwrap();
        });
        let started = Instant::now();
        let result = preflight_until(&socket, started + Duration::from_millis(50));
        release.send(()).unwrap();
        server.join().unwrap();
        assert!(
            matches!(result, Err(DaemonError::Io(error)) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        std::fs::remove_file(socket).unwrap();
    }

    #[test]
    fn preflight_returns_immutable_identity_material() {
        use std::os::unix::net::UnixListener;

        let socket = test_socket("preflight");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&socket).ok();
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut request = [0u8; 8];
            connection.read_exact(&mut request).unwrap();
            assert_eq!(&request, PREFLIGHT);
            connection.write_all(PREFLIGHT_RESPONSE).unwrap();
            connection.write_all(&[7; 32]).unwrap();
            connection.write_all(&[8; 32]).unwrap();
            connection.write_all(&[9; 32]).unwrap();
            connection.write_all(&[0]).unwrap();
        });
        let binding = preflight(&socket).unwrap();
        server.join().unwrap();
        assert_eq!(binding.producer, [7; 32]);
        assert_eq!(binding.consumed_worker, [8; 32]);
        assert_eq!(binding.epoch, [9; 32]);
        std::fs::remove_file(socket).ok();
    }

    #[test]
    fn binary_transaction_cannot_cross_a_legacy_daemon_acceptance_boundary() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("legacy.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let magic = read_exact_or_crash(&mut connection, 8).unwrap();
            // The predecessor owns a different grammar and never accepts this
            // connection. No response frame can be decoded as a current event.
            assert_ne!(magic, b"TPDTR006");
            drop(connection);
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        });
        let error = begin_transaction(&socket, &[0; 32]).unwrap_err();
        assert!(!error.was_accepted());
        assert!(
            !error.permits_rebind(),
            "lost acceptance evidence cannot authorize a replay"
        );
        server.join().unwrap();
    }

    fn retirement_fixture(parsed: u64, emitted: u64) -> DaemonTerminal {
        DaemonTerminal {
            epoch: [0; 32],
            admission_id: AdmissionId::FIRST,
            worker_slot: 2,
            parsed_requests: parsed,
            emitted_outputs: emitted,
            retirement: WorkerAbortRetirement {
                termination: Ok(()),
                worker: crate::CompilerWorkerRetirement::Reaped(
                    crate::CompilerProcessExit::decode(9).unwrap(),
                ),
            },
            failure: crate::CompilerIoCause::from(&io::Error::from_raw_os_error(libc::ECANCELED)),
        }
    }

    #[test]
    fn worker_started_is_required_once_and_matches_the_accepted_epoch() {
        for case in 0..5 {
            let (client, mut server) = UnixStream::pair().unwrap();
            let mut transaction = DaemonTransaction::for_test(client);
            if case != 3 {
                write_worker_started(&mut server, &[u8::from(case == 1); 32], 0, &[2; 32]).unwrap();
            }
            if case == 2 {
                write_worker_started(&mut server, &[0; 32], 0, &[2; 32]).unwrap();
            }
            server.write_all(&[TRANSACTION_OUTPUT]).unwrap();
            write_response(
                &mut server,
                &crate::ReceivedCompilerDiagnostic {
                    code: 0,
                    stdout: b"completed".to_vec(),
                    stderr: b"".to_vec(),
                },
            )
            .unwrap();
            let result = transaction.read_event(Instant::now() + Duration::from_secs(1));
            if case == 0 || case == 4 {
                assert!(
                    matches!(result, Ok(TransactionEvent::Output(output)) if output.stdout == b"completed")
                );
                let location = transaction.worker_location().unwrap();
                assert_eq!(location.epoch(), &[0; 32]);
                assert_eq!(location.instance(), &[2; 32]);
                if case == 4 {
                    write_worker_started(&mut server, &[0; 32], 0, &[3; 32]).unwrap();
                    assert!(matches!(
                        transaction.read_event(Instant::now() + Duration::from_secs(1)),
                        Err(DaemonError::Protocol(_))
                    ));
                    assert!(!transaction.framing_known);
                    assert!(end_transaction(&mut transaction).is_err());
                }
            } else {
                assert!(matches!(result, Err(DaemonError::Protocol(_))));
                assert!(!transaction.framing_known);
                assert!(end_transaction(&mut transaction).is_err());
            }
        }
    }

    #[test]
    fn pre_begin_failure_requires_a_complete_exact_admission_without_worker_start() {
        let mut wire = vec![7];
        wire.extend_from_slice(&[0; 32]);
        wire.extend_from_slice(&1u64.to_le_bytes());
        for n in 0..wire.len() {
            assert!(read_transaction_event(&mut &wire[..n]).is_err());
        }
        let one_shot = [b"TPDF0001".as_slice(), wire.as_slice()].concat();
        for n in 0..one_shot.len() {
            assert!(matches!(
                decode_daemon_output(&mut &one_shot[..n], &[0; 32], AdmissionId::FIRST),
                Err(DaemonError::IncompleteResponse)
            ));
        }
        assert!(matches!(
            decode_daemon_output(&mut &one_shot[..], &[0; 32], AdmissionId::FIRST),
            Err(DaemonError::NotStarted(_))
        ));
        assert!(matches!(
            decode_daemon_output(&mut &one_shot[..], &[0; 32], test_admission(2)),
            Err(DaemonError::Protocol(_))
        ));
        assert!(!matches!(
            decode_output(&mut &one_shot[..]),
            Err(DaemonError::NotStarted(_))
        ));
        for (started, epoch, id) in [
            (false, 0, 1u64),
            (false, 1, 1),
            (false, 0, 2),
            (false, 0, 0),
            (true, 0, 1),
        ] {
            let (client, mut server) = UnixStream::pair().unwrap();
            let mut txn = DaemonTransaction::for_test(client);
            if started {
                write_worker_started(&mut server, &[0; 32], 0, &[2; 32]).unwrap();
            }
            wire[1] = epoch;
            wire[33..].copy_from_slice(&id.to_le_bytes());
            server.write_all(&wire).unwrap();
            let close = end_transaction(&mut txn);
            if !started && epoch == 0 && id == 1 {
                assert!(matches!(close, Ok(DaemonClose::NotStarted(_))));
            } else {
                assert!(matches!(close, Err(DaemonError::Protocol(_))));
                assert!(!txn.framing_known);
            }
        }
    }

    #[test]
    fn one_shot_failure_preserves_unconfirmed_worker_wait() {
        let mut terminal = retirement_fixture(1, 0);
        terminal.retirement.worker = crate::CompilerWorkerRetirement::WaitUnconfirmed(
            crate::CompilerIoCause::from(&io::Error::from_raw_os_error(libc::ECHILD)),
        );
        let mut wire = b"TPDF0001".to_vec();
        write_retirement(&mut wire, &terminal).unwrap();
        let error = decode_daemon_output(&mut &wire[..], &[0; 32], AdmissionId::FIRST).unwrap_err();
        assert!(error.to_string().contains("unconfirmed"), "{error}");
        let DaemonError::WorkerFailed(observed) = error else {
            panic!("missing one-shot worker evidence")
        };
        assert_eq!(observed.retirement.worker, terminal.retirement.worker);
        assert_eq!(observed.failure, terminal.failure);
    }

    #[test]
    fn transaction_failure_before_start_cannot_have_parsed_a_submitted_request() {
        for started in [false, true] {
            for parsed in [0, 1] {
                let (client, mut server) = UnixStream::pair().unwrap();
                let mut transaction = DaemonTransaction::for_test(client);
                transaction.next_request = RequestOrdinal(2);
                if started {
                    write_worker_started(&mut server, &[0; 32], 2, &[1; 32]).unwrap();
                }
                write_retirement(&mut server, &retirement_fixture(parsed, 0)).unwrap();
                let result = transaction.read_event(Instant::now() + Duration::from_secs(1));
                if started || parsed == 0 {
                    assert!(matches!(
                        result,
                        Ok(TransactionEvent::Failed(DaemonFailure::Retired(_)))
                    ));
                } else {
                    assert!(matches!(result, Err(DaemonError::Protocol(_))));
                    assert!(!transaction.framing_known);
                }
            }
        }
    }

    #[test]
    fn one_shot_failure_requires_a_terminal_wait_status() {
        // Single requests have no START frame and may already have been parsed.
        let terminal = retirement_fixture(1, 0);
        let mut wire = DAEMON_FAILURE.to_vec();
        write_retirement(&mut wire, &terminal).unwrap();
        let mut cause = Vec::new();
        crate::endpoint::write_retirement_cause(&mut cause, &terminal.failure).unwrap();
        let end = wire.len() - cause.len();
        assert_eq!(&wire[end - 4..end], &9i32.to_le_bytes());
        for (raw, valid) in [
            (0x137fi32, false),
            (0xffff, false),
            (9, true),
            (0xff00, true),
        ] {
            wire[end - 4..end].copy_from_slice(&raw.to_le_bytes());
            let outcome = decode_daemon_output(&mut &wire[..], &[0; 32], AdmissionId::FIRST);
            if valid {
                assert!(
                    matches!(outcome, Err(DaemonError::WorkerFailed(_))),
                    "raw {raw:#x}"
                );
            } else {
                assert!(
                    matches!(outcome, Err(DaemonError::Protocol(_))),
                    "raw {raw:#x}"
                );
            }
        }
    }

    #[test]
    fn wait_observation_cannot_confirm_a_stopped_worker() {
        let observed =
            observe_aborted_worker(|| Ok(Some(ExitStatus::from_raw(0x137f))), Instant::now());
        assert!(
            matches!(observed, crate::CompilerWorkerRetirement::WaitUnconfirmed(ref cause) if cause.kind == io::ErrorKind::InvalidData)
        );
    }

    #[test]
    fn transaction_retirement_checks_exact_identity_and_response_boundary() {
        for case in 0..6 {
            let (client, mut server) = UnixStream::pair().unwrap();
            let mut transaction = DaemonTransaction::for_test(client);
            let mut terminal = retirement_fixture(0, 0);
            match case {
                0 => {}
                1 => terminal.epoch[0] = 1,
                2 => terminal.admission_id = test_admission(2),
                3 => terminal.parsed_requests = 1,
                4 => terminal.emitted_outputs = 1,
                5 => {
                    terminal.retirement.worker = crate::CompilerWorkerRetirement::WaitUnconfirmed(
                        crate::CompilerIoCause::from(&io::Error::from_raw_os_error(libc::ECHILD)),
                    )
                }
                _ => unreachable!(),
            }
            write_retirement(&mut server, &terminal).unwrap();
            let result = transaction.read_event(Instant::now() + Duration::from_secs(1));
            if case == 0 || case == 5 {
                let TransactionEvent::Failed(DaemonFailure::Retired(observed)) = result.unwrap()
                else {
                    panic!("wrong event")
                };
                assert_eq!(observed.retirement.worker, terminal.retirement.worker);
                assert_eq!(observed.failure, terminal.failure);
            } else {
                assert!(result.is_err());
                assert!(!transaction.framing_known);
            }
        }
    }

    #[test]
    fn broken_pipe_accepts_only_exact_retirement_without_replay() {
        for request in [false, true] {
            for case in 0..3 {
                let (client, mut server) = UnixStream::pair().unwrap();
                let mut transaction = DaemonTransaction::for_test(client);
                server.shutdown(Shutdown::Read).unwrap();
                write_worker_started(&mut server, &[0; 32], 2, &[1; 32]).unwrap();
                match case {
                    0 => write_retirement(&mut server, &retirement_fixture(0, 0)).unwrap(),
                    1 => {
                        let mut wrong = retirement_fixture(0, 0);
                        wrong.worker_slot = 1;
                        write_retirement(&mut server, &wrong).unwrap();
                    }
                    _ => server.write_all(&[TRANSACTION_END_ACK]).unwrap(),
                }
                if request {
                    let error = execute_test_transaction_request(
                        &mut transaction,
                        Path::new("/tmp"),
                        &["Cell.hs".into()],
                    )
                    .unwrap_err();
                    assert!(error.was_accepted());
                    assert!(!error.permits_rebind());
                }
                let result = end_transaction(&mut transaction);
                assert!(!transaction.end_sent);
                assert!(transaction.request_abandoned);
                if case == 0 {
                    assert!(matches!(result, Ok(DaemonClose::Retired(_))));
                } else {
                    assert!(result.is_err());
                }
            }
        }
    }

    #[test]
    fn transaction_cancellation_drains_before_during_and_after_response_without_replay() {
        for phase in 0..3 {
            let (client, mut server) = UnixStream::pair().unwrap();
            let cancellation = crate::CompilerTransactionCancellation::new();
            cancellation.arm_daemon(&client).unwrap();
            let mut transaction = DaemonTransaction::for_test(client);
            transaction.cancellation = Some(cancellation.clone());
            let server_cancel = cancellation.clone();
            let server_thread = std::thread::spawn(move || {
                write_worker_started(&mut server, &[0; 32], 2, &[1; 32]).unwrap();
                if phase != 0 {
                    assert_eq!(
                        read_exact_or_crash(&mut server, 1).unwrap(),
                        [TRANSACTION_REQUEST]
                    );
                    read_request(&mut server).unwrap();
                    if phase == 1 {
                        server_cancel.cancel();
                    } else {
                        server.write_all(&[TRANSACTION_OUTPUT]).unwrap();
                        write_response(
                            &mut server,
                            &crate::ReceivedCompilerDiagnostic {
                                code: 0,
                                stdout: b"completed output".to_vec(),
                                stderr: b"".to_vec(),
                            },
                        )
                        .unwrap();
                    }
                }
                let mut byte = [0];
                assert_eq!(
                    server.read(&mut byte).unwrap(),
                    0,
                    "cancellation must half-close only the request direction"
                );
                write_retirement(
                    &mut server,
                    &retirement_fixture(u64::from(phase != 0), u64::from(phase == 2)),
                )
                .unwrap();
            });
            if phase == 0 {
                cancellation.cancel();
            }
            let result = execute_test_transaction_request(
                &mut transaction,
                Path::new("/tmp"),
                &["one-request".into()],
            );
            if phase == 2 {
                assert_eq!(result.unwrap().stdout, b"completed output");
                cancellation.cancel();
            } else {
                assert!(
                    matches!(result, Err(DaemonError::AfterAcceptance(error)) if matches!(*error, DaemonError::Cancelled))
                );
            }
            let DaemonClose::Retired(observed) = end_transaction(&mut transaction).unwrap() else {
                panic!("cancelled work cannot acknowledge END")
            };
            assert!(matches!(
                observed.worker,
                crate::CompilerWorkerRetirement::Reaped(_)
            ));
            assert_eq!(observed.worker_slot, 2);
            assert!(!transaction.end_sent);
            server_thread.join().unwrap();
        }
    }

    #[test]
    fn transaction_truncated_output_never_resumes_at_a_retirement_frame() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut transaction = DaemonTransaction::for_test(client);
        // A complete event tag and partial Output cannot be mistaken for a
        // later terminal boundary. Its owner refuses all further decoding.
        write_worker_started(&mut server, &[0; 32], 0, &[1; 32]).unwrap();
        server.write_all(&[TRANSACTION_OUTPUT, 0]).unwrap();
        let started = Instant::now();
        assert!(transaction
            .read_event(started + Duration::from_millis(50))
            .is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        write_retirement(&mut server, &retirement_fixture(0, 0)).unwrap();
        assert!(end_transaction(&mut transaction).is_err());
        assert!(!transaction.framing_known);
        assert!(!transaction.end_sent);
    }

    #[test]
    fn only_orderly_end_budgets_an_explicit_major_collection() {
        let ordinary = crate::endpoint::DIRECT_CLOSE_TIMEOUT;
        assert_eq!(TransactionGc::Normal.end_window(true), ordinary);
        assert_eq!(TransactionGc::Normal.end_window(false), ordinary);
        assert_eq!(TransactionGc::ForceMajor.end_window(false), ordinary);
        assert!(TransactionGc::ForceMajor.end_window(true) > ordinary);
    }

    #[test]
    fn stalled_transaction_end_uses_its_close_deadline() {
        let (mut stream, _peer) = UnixStream::pair().unwrap();
        // Bound a regression to a blocking write even if the reader never
        // drains the socket. The close deadline must win independently.
        let ordinary = Some(Duration::from_secs(1));
        stream.set_write_timeout(ordinary).unwrap();
        stream.set_nonblocking(true).unwrap();
        loop {
            match stream.write(&[0; 4096]) {
                Ok(count) => assert_ne!(count, 0),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("failed to saturate client socket: {error}"),
            }
        }
        stream.set_nonblocking(false).unwrap();
        let deadline = Instant::now() + Duration::from_millis(30);
        let error = write_transaction_end(&mut stream, deadline).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(stream.write_timeout().unwrap(), ordinary);
    }

    struct FixedNativeReply(Vec<u8>);
    impl crate::NativeDemandResolver for FixedNativeReply {
        fn resolve_native_demand(
            &mut self,
            demand: &crate::NativeDemand,
            control: &crate::NativeDemandControl,
        ) -> io::Result<crate::NativeReply> {
            control.checkpoint()?;
            assert_eq!(demand.payload, b"need");
            Ok(crate::NativeReply::Resolved(std::mem::take(&mut self.0)))
        }
    }

    fn test_native_exchange() -> Exchange {
        Exchange::new(crate::NativeDemandOwner {
            admission: [1; 32],
            world: [2; 32],
            inputs: [3; 32],
        })
        .unwrap()
    }

    #[test]
    fn nonreading_daemon_cannot_extend_the_native_reply_deadline() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let ordinary = Some(Duration::from_secs(2));
        stream.set_write_timeout(ordinary).unwrap();
        peer.set_read_timeout(ordinary).unwrap();
        let mut txn = DaemonTransaction::for_test(stream);
        let mut reply = FixedNativeReply(vec![42; 1024 * 1024]);
        let mut exchange = test_native_exchange();
        exchange.limit_deadline(Duration::from_millis(100)).unwrap();
        write_worker_started(&mut peer, &[0; 32], 2, &[1; 32]).unwrap();
        native_demand::write_demand(&mut peer, &exchange, 0, 1, b"need").unwrap();
        let error = execute_native_transaction_request(
            &mut txn,
            Path::new("/tmp"),
            &test_request(&["Expr.hs".into()]),
            &mut exchange,
            &mut reply,
        )
        .unwrap_err();
        assert!(
            matches!(error, DaemonError::AfterAcceptance(ref cause)
            if matches!(**cause, DaemonError::Io(ref io) if io.kind() == io::ErrorKind::TimedOut)),
            "{error:?}"
        );
        assert_eq!(txn.stream.write_timeout().unwrap(), ordinary);
        assert!(txn.request_abandoned);
        // Prove expiry interrupted the reply itself, after its first byte.
        assert_eq!(
            read_exact_or_crash(&mut peer, 1).unwrap(),
            [native_demand::REQUEST]
        );
        assert_eq!(Exchange::read(&mut peer).unwrap(), exchange);
        read_request(&mut peer).unwrap();
        assert_eq!(
            read_exact_or_crash(&mut peer, 1).unwrap(),
            [native_demand::REPLY]
        );
        let mut partial = Vec::new();
        peer.read_to_end(&mut partial).unwrap();
        assert!(partial.len() < 1024 * 1024);
        write_retirement(&mut peer, &retirement_fixture(1, 0)).unwrap();
        assert!(matches!(
            end_transaction(&mut txn),
            Ok(DaemonClose::Retired(_))
        ));
        assert!(!txn.end_sent);
    }

    #[test]
    fn transaction_writes_do_not_inherit_admission_or_native_reply_deadlines() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("timeouts.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = [0; TRANSACTION.len() + 32 + 2];
            stream.read_exact(&mut header).unwrap();
            assert_eq!(&header[..TRANSACTION.len()], TRANSACTION);
            stream.write_all(&[ACCEPTED]).unwrap();
            stream.write_all(&1u64.to_le_bytes()).unwrap();
            write_worker_started(&mut stream, &[3; 32], 0, &[1; 32]).unwrap();
            for tag in [native_demand::REQUEST, TRANSACTION_REQUEST] {
                assert_eq!(read_exact_or_crash(&mut stream, 1).unwrap(), [tag]);
                if tag == native_demand::REQUEST {
                    let mut exchange = Exchange::read(&mut stream).unwrap();
                    read_request(&mut stream).unwrap();
                    exchange.limit_deadline(Duration::from_secs(2)).unwrap();
                    native_demand::write_demand(&mut stream, &exchange, 0, 1, b"need").unwrap();
                    let reply = native_demand::read_reply(
                        &mut stream,
                        &exchange,
                        0,
                        1,
                        &mut native_demand::ExchangeBudget::new(),
                    )
                    .unwrap();
                    assert!(
                        matches!(reply, crate::NativeReply::Resolved(bytes) if bytes == b"found")
                    );
                } else {
                    read_request(&mut stream).unwrap();
                }
                stream.write_all(&[TRANSACTION_OUTPUT]).unwrap();
                write_response(
                    &mut stream,
                    &crate::ReceivedCompilerDiagnostic {
                        code: 0,
                        stdout: vec![tag],
                        stderr: Vec::new(),
                    },
                )
                .unwrap();
            }
            assert_eq!(
                read_exact_or_crash(&mut stream, 1).unwrap(),
                [TRANSACTION_END]
            );
            stream.write_all(&[TRANSACTION_END_ACK]).unwrap();
        });
        let mut txn = begin_transaction_once(
            &socket,
            &[3; 32],
            CompileWorkload::Foreground,
            Duration::from_secs(4),
            None,
            None,
        )
        .unwrap();
        let admitted = txn.stream.write_timeout().unwrap();
        let mut exchange = test_native_exchange();
        let request = test_request(&["Expr.hs".into()]);
        let native = execute_native_transaction_request(
            &mut txn,
            root.path(),
            &request,
            &mut exchange,
            &mut FixedNativeReply(b"found".to_vec()),
        )
        .unwrap();
        let answered = txn.stream.write_timeout().unwrap();
        let plain = execute_transaction_request(&mut txn, root.path(), &request).unwrap();
        let ordinary = txn.stream.write_timeout().unwrap();
        assert!(matches!(
            end_transaction(&mut txn),
            Ok(DaemonClose::Clean(_))
        ));
        server.join().unwrap();
        assert_eq!(native.stdout, [native_demand::REQUEST]);
        assert_eq!(plain.stdout, [TRANSACTION_REQUEST]);
        assert_eq!([admitted, answered, ordinary], [Some(IO_TIMEOUT); 3]);
    }

    #[test]
    fn transaction_carries_ordered_requests_and_waits_for_close_acknowledgement() {
        let socket = test_socket("transaction");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&socket).ok();
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut header = [0u8; 40];
            connection.read_exact(&mut header).unwrap();
            assert_eq!(&header[..8], TRANSACTION);
            let mut workload = [0];
            connection.read_exact(&mut workload).unwrap();
            assert_eq!(workload, [0]);
            assert_eq!(read_exact_or_crash(&mut connection, 1).unwrap(), [0]);
            assert_eq!(&header[8..], &[3; 32]);
            connection.write_all(&[ACCEPTED]).unwrap();
            connection.write_all(&1u64.to_le_bytes()).unwrap();
            write_worker_started(&mut connection, &[3; 32], 0, &[1; 32]).unwrap();
            for expected in ["one", "one"] {
                let mut command = [0u8; 1];
                connection.read_exact(&mut command).unwrap();
                assert_eq!(command, [TRANSACTION_REQUEST]);
                let (_, payload) = read_request(&mut connection).unwrap();
                assert_eq!(
                    ExtractRequest::decode(&payload).unwrap().cli_argv(),
                    [OsString::from(expected)]
                );
                connection.write_all(&[TRANSACTION_OUTPUT]).unwrap();
                write_response(
                    &mut connection,
                    &crate::ReceivedCompilerDiagnostic {
                        code: 0,
                        stdout: expected.as_bytes().to_vec(),
                        stderr: b"".to_vec(),
                    },
                )
                .unwrap();
            }
            let mut command = [0u8; 1];
            connection.read_exact(&mut command).unwrap();
            assert_eq!(command, [TRANSACTION_END]);
            connection.write_all(&[TRANSACTION_END_ACK]).unwrap();
        });

        let mut transaction = begin_transaction(&socket, &[3; 32]).unwrap();
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
        );
        tracing::subscriber::with_default(subscriber, || {
            for expected in ["one", "one"] {
                let output = execute_test_transaction_request(
                    &mut transaction,
                    Path::new("/tmp"),
                    &[OsString::from(expected)],
                )
                .unwrap();
                assert_eq!(output.stdout, expected.as_bytes());
            }
        });
        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let identified: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request identified")
            .collect();
        assert_eq!(identified.len(), 2);
        for (row, ordinal) in identified.iter().zip([1, 2]) {
            assert_eq!(row["fields"]["admission_id"], 1);
            assert_eq!(row["fields"]["request_ordinal"], ordinal);
            assert_eq!(row["fields"]["daemon_epoch"], hex(&[3; 32]));
        }
        assert_eq!(
            identified[0]["fields"]["compile_request"],
            identified[1]["fields"]["compile_request"]
        );
        end_transaction(&mut transaction).unwrap();
        server.join().unwrap();
        std::fs::remove_file(socket).ok();
    }

    #[test]
    fn transaction_queue_and_repeated_requests_have_exact_identities() {
        let dir = tempfile::tempdir().unwrap();
        let argv = vec![OsString::from("Expr.hs")];
        let request = test_request(&argv);
        let client_digest = compile_request_correlation(dir.path(), &request);
        let grant = ExecutionGrant {
            jobs: 2,
            capabilities: 2,
        };
        let mut granted_request = prepare_worker_request(request.encode()).unwrap();
        grant_worker_request(&mut granted_request, CompileWorkload::Foreground, grant).unwrap();
        assert_eq!(granted_request.request.execution_grant(), grant);
        let worker_bin = compile_sleepy_fake_worker(dir.path(), &argv, 0);
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let mut worker = Worker::spawn(&prepared).unwrap();
        worker.trace_profile = CompilerTraceProfile::Full;
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: dir.path().join("unused.sock"),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber_with_trace_filter(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
            compiler_trace_filter(None, Some(worker.trace_profile.name())),
        );
        let resources = ResourceAdmission::new(1, WARM_WORKER_MB);
        let policy = ProcessPolicy {
            resources: &resources,
            slot: 0,
            run_id: "run-test",
            rotate_after: u64::MAX,
            rss_ceiling_mb: u64::MAX,
            transaction_gc: TransactionGc::ForceMajor,
        };
        policy.boot(&worker);
        let pid = worker.pid();
        let mut served = 0;
        let mut followed_rotation = false;
        tracing::subscriber::with_default(subscriber, || {
            for (transaction_ordinal, admission, request_count) in [(1, 41, 2), (2, 42, 0)] {
                let (connection, mut client) = UnixStream::pair().unwrap();
                for ordinal in 1..=request_count {
                    identify_request(
                        DaemonEpoch([9; 32]),
                        test_admission(admission),
                        RequestOrdinal(ordinal),
                        dir.path(),
                        &request,
                    );
                    client.write_all(&[TRANSACTION_REQUEST]).unwrap();
                    client
                        .write_all(&encode_request(dir.path(), &request))
                        .unwrap();
                }
                client.write_all(&[TRANSACTION_END]).unwrap();
                let outcome = service_transaction(
                    AwaitingBegin::new(
                        Job::Transaction(connection, None),
                        DaemonEpoch([9; 32]),
                        test_admission(admission),
                    ),
                    &mut worker,
                    0,
                    Some(transaction_ordinal),
                    &config,
                    "run-test",
                    Duration::from_millis(17),
                    CompileWorkload::Foreground,
                    grant,
                    Duration::from_secs(10),
                    &mut served,
                    &mut followed_rotation,
                )
                .unwrap();
                let ConnectionOutcome::Released(release) = outcome else {
                    panic!("orderly END must release the worker");
                };
                assert!(worker
                    .settle_serial(
                        &policy,
                        &prepared,
                        config.persistent,
                        release,
                        &mut served,
                        &mut followed_rotation,
                        &mut 0,
                    )
                    .unwrap()
                    .is_continue());
                assert!(
                    matches!(read_transaction_event(&mut client).unwrap(), TransactionEvent::Started(location)
                    if location.epoch() == &[9; 32] && location.slot() == 0 && location.instance() == &worker.instance)
                );
                for _ in 0..request_count {
                    assert!(
                        matches!(read_transaction_event(&mut client).unwrap(), TransactionEvent::Output(output) if output.status.code() == Some(0))
                    );
                }
                assert_eq!(
                    read_exact_or_crash(&mut client, 1).unwrap(),
                    [TRANSACTION_END_ACK]
                );
            }
        });
        worker.shutdown_confirmed().unwrap();
        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let queued: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler job dequeued")
            .collect();
        assert_eq!(queued.len(), 2);
        for (row, (ordinal, admission)) in queued.iter().zip([(1, 41), (2, 42)]) {
            assert_eq!(row["fields"]["admission_id"], admission);
            assert_eq!(row["fields"]["transaction_ordinal"], ordinal);
            assert_eq!(row["fields"]["queue_ms"], 17);
            assert_eq!(row["fields"]["compiler_workload"], "foreground");
            assert_eq!(row["fields"]["compiler_jobs"], 2);
            assert_eq!(row["fields"]["compiler_capabilities"], 2);
            assert!(row["fields"].get("request_ordinal").is_none());
        }
        // Both ENDs settle two cumulative requests. Only the BEGIN sequence
        // can join the RSS samples to the corresponding worker collections.
        let samples: Vec<_> = events
            .iter()
            .map(|event| &event["fields"])
            .filter(|row| row["message"] == "compiler worker RSS after transaction GC diagnostic")
            .collect();
        assert_eq!(samples.len(), queued.len());
        for (sample, begin) in samples.iter().zip(&queued) {
            assert_eq!(sample["worker_pid"], pid);
            assert_eq!(
                sample["transaction_ordinal"],
                begin["fields"]["transaction_ordinal"]
            );
            assert_eq!(sample["boundary"], "orderly_end");
            assert!(sample["worker_rss_mb"].is_u64());
        }
        let finished: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request finished")
            .collect();
        assert_eq!(finished.len(), 2);
        for ordinal in [1, 2] {
            let progress: Vec<_> = events
                .iter()
                .filter(|row| {
                    row["span"]["request_ordinal"] == ordinal
                        && row["target"] == RAW_COMPILER_DETAIL_TARGET
                })
                .collect();
            assert_eq!(progress.len(), 2);
            assert_eq!(
                progress[0]["fields"]["message"],
                "waiting for worker output"
            );
            assert_eq!(progress[0]["fields"]["native_exchange"], false);
            assert_eq!(
                progress[1]["fields"]["message"],
                "first worker response bytes"
            );
            assert!(matches!(
                progress[1]["fields"]["bytes"].as_u64(),
                Some(1..=4)
            ));
            for event in &progress {
                for key in ["daemon_epoch", "admission_id", "worker_pid"] {
                    assert_eq!(event["span"][key], queued[0]["fields"][key]);
                }
                assert!(event["fields"]["observed_ns"].is_u64());
            }
        }
        let identified: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request identified")
            .collect();
        assert_eq!(identified.len(), finished.len());
        for (client, physical) in identified.iter().zip(&finished) {
            assert_eq!(client["fields"]["execution_layer"], "endpoint_submission");
            for field in [
                "compile_request",
                "daemon_epoch",
                "admission_id",
                "request_ordinal",
            ] {
                assert_eq!(client["fields"][field], physical["span"][field]);
            }
        }
        for (row, ordinal) in finished.iter().zip([1, 2]) {
            assert_eq!(row["span"]["compile_request"], client_digest);
            assert_eq!(row["fields"]["compile_request"], client_digest);
            assert_eq!(row["span"]["admission_id"], 41);
            assert_eq!(row["span"]["request_ordinal"], ordinal);
            assert_eq!(row["span"]["daemon_epoch"], hex(&[9; 32]));
            assert_eq!(row["span"]["compiler_workload"], "foreground");
            assert_eq!(row["span"]["compiler_jobs"], 2);
            assert_eq!(row["span"]["compiler_capabilities"], 2);
        }
        assert_eq!(
            finished[0]["fields"]["compile_request"],
            finished[1]["fields"]["compile_request"]
        );
        let preparation: Vec<_> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| event["fields"]["stage"] == "ingress_and_correlation")
            .collect();
        assert_eq!(preparation.len(), 2);
        for ((index, event), ordinal) in preparation.iter().zip([1, 2]) {
            let fields = &event["fields"];
            assert_eq!(fields["compile_request"], client_digest);
            assert_eq!(fields["execution_layer"], "request_preparation");
            assert_eq!(fields["daemon_epoch"], hex(&[9; 32]));
            assert!(fields.get("physical_execution").is_none());
            assert_eq!(fields["admission_id"], 41);
            assert_eq!(fields["request_ordinal"], ordinal);
            assert_eq!(fields["typed_decodes"], 1);
            assert_eq!(fields["cli_parses"], 0);
            assert_eq!(fields["ingress_argument_bytes"], request.encode().len());
            assert_eq!(
                fields["correlation_encoded_bytes"],
                encode_request(dir.path(), &request).len()
            );
            for key in [
                "decode_ns",
                "grant_ns",
                "correlation_ns",
                "correlation_encoded_bytes",
                "ingress_argument_bytes",
            ] {
                assert!(
                    fields[key].as_u64().is_some(),
                    "missing bounded preparation metric {key}"
                );
            }
            let started = events
                .iter()
                .position(|row| {
                    row["fields"]["message"] == "compiler request started"
                        && row["span"]["request_ordinal"] == ordinal
                })
                .unwrap();
            assert!(
                *index < started,
                "ingress preparation precedes the physical timer"
            );
        }
        let encodings: Vec<_> = events
            .iter()
            .filter(|event| event["fields"]["stage"] == "worker_encoding")
            .collect();
        assert_eq!(encodings.len(), 2);
        for event in encodings {
            assert_eq!(event["span"]["compile_request"], client_digest);
            assert_eq!(event["span"]["execution_layer"], "physical");
            assert_eq!(event["fields"]["execution_layer"], "request_preparation");
            assert_eq!(event["span"]["daemon_epoch"], hex(&[9; 32]));
            assert_eq!(event["span"]["admission_id"], 41);
            for key in ["placement_ns", "encoding_ns", "worker_encoded_bytes"] {
                assert!(
                    event["fields"][key].as_u64().is_some(),
                    "missing bounded encoding metric {key}"
                );
            }
        }
        if let Some(artifacts) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
            // The bounded emitted trace lets the reporting owner replay these
            // actual request stages without another compiler or daemon run.
            fs::write(
                PathBuf::from(artifacts).join("request-preparation-trace.jsonl"),
                trace.text(),
            )
            .unwrap();
        }
        assert_eq!(served, 2);
    }

    #[test]
    fn accepted_partial_identity_is_indeterminate_for_plain_and_transaction_requests() {
        for transaction in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut header = [0; 40];
                stream.read_exact(&mut header).unwrap();
                if !transaction {
                    read_request(&mut stream).unwrap();
                }
                stream.write_all(&[ACCEPTED, 1, 2, 3]).unwrap();
            });
            let error = if transaction {
                begin_transaction(&socket, &[1; 32]).unwrap_err()
            } else {
                execute_test_request(&socket, &[1; 32], Path::new("/tmp"), &["request".into()])
                    .unwrap_err()
            };
            server.join().unwrap();
            assert!(error.was_accepted(), "{error}");
            assert!(!error.permits_rebind());
        }
    }

    #[test]
    fn malformed_accepted_identity_never_becomes_a_transaction_or_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.read_exact(&mut [0; 42]).unwrap();
            stream.write_all(&[ACCEPTED]).unwrap();
            stream.write_all(&0u64.to_le_bytes()).unwrap();
        });
        let result = begin_transaction(&path, &[7; 32]);
        server.join().unwrap();
        let Err(error) = result else {
            panic!("zero cannot identify an admission");
        };
        assert!(error.was_accepted());
        assert!(!error.is_not_accepted());
        assert!(!error.permits_rebind());
    }

    #[test]
    fn admitted_marker_consumed_at_deadline_never_reinterprets_the_identity() {
        struct LateRead<'a> {
            stream: &'a mut UnixStream,
            deadline: Instant,
        }
        impl AsRawFd for LateRead<'_> {
            fn as_raw_fd(&self) -> std::os::fd::RawFd {
                self.stream.as_raw_fd()
            }
        }
        impl Read for LateRead<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let result = self.stream.read(bytes)?;
                #[allow(
                    clippy::disallowed_methods,
                    reason = "expire only after consuming the marker"
                )]
                std::thread::sleep(self.deadline.saturating_duration_since(Instant::now()));
                Ok(result)
            }
        }
        // As fresh decisions, these little-endian IDs encode BUSY and
        // REJECTED with a one-byte reason. Both are valid admission IDs.
        let mut decisions = vec![];
        for id in [2u64, 256] {
            let (mut stream, mut daemon) = UnixStream::pair().unwrap();
            daemon.write_all(&[ACCEPTED]).unwrap();
            daemon.write_all(&id.to_le_bytes()).unwrap();
            daemon.shutdown(Shutdown::Write).unwrap();
            let deadline = Instant::now() + Duration::from_millis(50);
            let mut raw = LateRead {
                stream: &mut stream,
                deadline,
            };
            let mut marker = [0];
            let first = crate::process::read_field_until(&mut raw, &mut marker, deadline, || false)
                .unwrap_err();
            assert_eq!(first.error.kind(), io::ErrorKind::TimedOut);
            assert!(
                first.unread.is_empty(),
                "the marker must have been consumed"
            );
            let mut admission = AdmissionReader {
                reader: TransactionReader {
                    stream: &mut stream,
                    deadline,
                    cancellation: None,
                },
                withdrawn: None,
            };
            admission.finish_field(first).unwrap();
            let decision = decode_admission(&mut admission, marker[0]);
            assert!(
                matches!(admission.withdrawn, Some(AdmissionWithdrawal::Failed(error)) if error.kind() == io::ErrorKind::TimedOut)
            );
            decisions.push((id, decision));
        }
        assert!(
            decisions
                .iter()
                .all(|(id, decision)| matches!(decision, Ok(admission) if admission.get() == *id)),
            "admission identities were decoded as fresh decisions: {decisions:?}"
        );
    }

    #[test]
    fn timed_out_waiter_needs_a_decision_before_reporting_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        for reply in [Some(BUSY), None, Some(ACCEPTED)] {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    stream.read_exact(&mut [0; 42]).unwrap();
                    // A timed-out caller withdraws the same way as a
                    // cancelled waiter, before the peer sends any decision.
                    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                    if let Some(marker) = reply {
                        stream.write_all(&[marker]).unwrap();
                    }
                });
                let result = begin_transaction_once(
                    &path,
                    &[7; 32],
                    CompileWorkload::Foreground,
                    Duration::from_millis(50),
                    None,
                    None,
                );
                let Err(error) = result else {
                    panic!("timed-out client cannot start new work");
                };
                assert!(!error.permits_rebind());
                assert_eq!(error.is_not_accepted(), reply == Some(BUSY), "{error:?}");
                assert_eq!(error.was_accepted(), reply == Some(ACCEPTED), "{error:?}");
            });
        }
    }

    #[test]
    fn cancellation_while_arming_the_daemon_proves_no_submission() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("arm.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let cancellation = crate::CompilerTransactionCancellation::new();
        // Cancellation wins between the outer retry check and arming this
        // connection. No byte has been submitted, even to a silent peer.
        cancellation.cancel();
        let result = begin_transaction_once(
            &socket,
            &[0; 32],
            CompileWorkload::Foreground,
            Duration::from_millis(200),
            Some(&cancellation),
            None,
        );
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(
            matches!(result, Err(DaemonError::CancelledBeforeSubmission)),
            "{result:?}"
        );
    }

    #[test]
    fn failed_header_accepts_only_an_explicit_refusal_within_its_budget() {
        for marker in [Some(BUSY), Some(ACCEPTED), None] {
            let (stream, mut daemon) = UnixStream::pair().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            if let Some(marker) = marker {
                daemon.write_all(&[marker]).unwrap();
            }
            let started = Instant::now();
            let error = transaction_admission(
                stream,
                &[0; 32],
                started + Duration::from_millis(100),
                None,
                Err(io::ErrorKind::BrokenPipe.into()),
            )
            .unwrap_err();
            assert_eq!(error.is_not_accepted(), marker == Some(BUSY));
            assert_eq!(error.was_accepted(), marker == Some(ACCEPTED));
            assert!(!error.permits_rebind());
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }

    #[test]
    fn failed_header_after_worker_start_keeps_only_an_exact_retirement() {
        for (slot, parsed, send_ack) in [(2, 0, false), (1, 0, false), (2, 1, false), (2, 0, true)]
        {
            let (stream, mut daemon) = UnixStream::pair().unwrap();
            daemon.write_all(&[ACCEPTED]).unwrap();
            daemon.write_all(&1u64.to_le_bytes()).unwrap();
            write_worker_started(&mut daemon, &[0; 32], slot, &[8; 32]).unwrap();
            if send_ack {
                daemon.write_all(&[TRANSACTION_END_ACK]).unwrap();
            } else {
                write_retirement(&mut daemon, &retirement_fixture(parsed, 0)).unwrap();
            }
            daemon.shutdown(Shutdown::Write).unwrap();
            let error = transaction_admission(
                stream,
                &[0; 32],
                Instant::now() + Duration::from_secs(1),
                None,
                Err(io::ErrorKind::BrokenPipe.into()),
            )
            .unwrap_err();
            assert!(error.was_accepted());
            assert!(!error.permits_rebind());
            let DaemonError::Withdrawn { cause, retirement } = error else {
                panic!("{error:?}")
            };
            assert!(
                matches!(cause, AdmissionWithdrawal::Failed(error) if error.kind() == io::ErrorKind::BrokenPipe)
            );
            assert_eq!(
                matches!(retirement.as_deref(), Some(DaemonFailure::Retired(_))),
                slot == 2 && parsed == 0 && !send_ack
            );
            assert_eq!(
                daemon.read(&mut [0]).unwrap(),
                0,
                "withdrawal must never send END"
            );
        }
    }

    #[test]
    fn busy_retry_identifies_only_the_accepted_admission() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            for busy in [true, false] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut header = [0; 40];
                stream.read_exact(&mut header).unwrap();
                let (_, payload) = read_request(&mut stream).unwrap();
                assert_eq!(
                    ExtractRequest::decode(&payload).unwrap().cli_argv(),
                    [OsString::from("same-request")]
                );
                if busy {
                    write_busy(&mut stream).unwrap();
                } else {
                    stream.write_all(&[ACCEPTED]).unwrap();
                    stream.write_all(&77u64.to_le_bytes()).unwrap();
                    write_response(
                        &mut stream,
                        &crate::ReceivedCompilerDiagnostic {
                            code: 0,
                            stdout: b"".to_vec(),
                            stderr: b"".to_vec(),
                        },
                    )
                    .unwrap();
                }
            }
        });
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
        );
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                execute_test_request(
                    &socket,
                    &[9; 32],
                    Path::new("/tmp"),
                    &["same-request".into()]
                )
                .unwrap()
                .status
                .code(),
                Some(0)
            );
        });
        server.join().unwrap();
        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let identified: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request identified")
            .collect();
        assert_eq!(identified.len(), 1);
        assert_eq!(identified[0]["fields"]["admission_id"], 77);
        assert_eq!(identified[0]["fields"]["request_ordinal"], 1);
        assert_eq!(identified[0]["fields"]["daemon_epoch"], hex(&[9; 32]));
    }

    #[test]
    fn cancelling_an_identified_transaction_keeps_its_identity_without_replay() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (written_tx, written_rx) = std::sync::mpsc::sync_channel(1);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 40];
            stream.read_exact(&mut header).unwrap();
            assert_eq!(&header[..8], TRANSACTION);
            let mut workload = [0];
            stream.read_exact(&mut workload).unwrap();
            assert_eq!(workload, [0]);
            assert_eq!(read_exact_or_crash(&mut stream, 1).unwrap(), [0]);
            stream.write_all(&[ACCEPTED]).unwrap();
            stream.write_all(&81u64.to_le_bytes()).unwrap();
            let mut command = [0];
            stream.read_exact(&mut command).unwrap();
            assert_eq!(command, [TRANSACTION_REQUEST]);
            assert_eq!(
                ExtractRequest::decode(&read_request(&mut stream).unwrap().1)
                    .unwrap()
                    .cli_argv(),
                [OsString::from("same-request")]
            );
            written_tx.send(()).unwrap();
            assert_eq!(stream.read(&mut command).unwrap(), 0);
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        });
        let cancellation = crate::CompilerTransactionCancellation::new();
        let cancel = std::thread::spawn({
            let cancellation = cancellation.clone();
            move || {
                written_rx.recv().unwrap();
                cancellation.cancel();
            }
        });
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
        );
        tracing::subscriber::with_default(subscriber, || {
            let mut transaction =
                begin_transaction_with_cancellation(&socket, &[9; 32], Some(&cancellation))
                    .unwrap();
            let error = execute_test_transaction_request(
                &mut transaction,
                Path::new("/work"),
                &["same-request".into()],
            )
            .unwrap_err();
            assert!(error.was_accepted(), "{error}");
            assert!(!error.permits_rebind());
        });
        cancel.join().unwrap();
        server.join().unwrap();
        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let identified: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request identified")
            .collect();
        assert_eq!(identified.len(), 1);
        assert_eq!(identified[0]["fields"]["admission_id"], 81);
        assert_eq!(identified[0]["fields"]["request_ordinal"], 1);
        assert_eq!(identified[0]["fields"]["daemon_epoch"], hex(&[9; 32]));
    }

    #[test]
    fn transaction_disconnect_interrupts_an_inflight_worker_request() {
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: fakes a stuck compiler worker, not a production launch site"
        )]
        let mut child = crate::process::command("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut worker = Worker {
            instance: boot_epoch().unwrap(),
            trace_profile: CompilerTraceProfile::Minimal,
            child,
            stdin: Some(stdin),
            build_products_namespace: BuildProductsNamespace::direct().unwrap(),
            package_boot: None,
            _package_source: None,
            service_retirement: None,
        };
        let (connection, client) = UnixStream::pair().unwrap();
        drop(client);
        let started = Instant::now();
        let result = worker.request_while_connected(
            &connection,
            Path::new("/tmp"),
            &mut test_request(&[OsString::from("request")]),
            DEFAULT_REQUEST_DEADLINE,
        );
        assert!(matches!(
            result,
            Err(FrontendError::WorkerClientDisconnected)
        ));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "disconnect did not interrupt the worker promptly"
        );
        worker.abort();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn completed_worker_result_after_peer_shutdown_is_abandoned() {
        for disconnected in [false, true] {
            for code in [0, 1] {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test fixture: owns an idle worker and an unrelated live process"
                )]
                let mut children = (0..2)
                    .map(|_| {
                        crate::process::command("sleep")
                            .arg("30")
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .spawn()
                            .unwrap()
                    })
                    .collect::<Vec<_>>();
                let mut other = children.pop().unwrap();
                let mut child = children.pop().unwrap();
                let mut worker = Worker {
                    instance: boot_epoch().unwrap(),
                    trace_profile: CompilerTraceProfile::Minimal,
                    stdin: child.stdin.take(),
                    child,
                    build_products_namespace: BuildProductsNamespace::direct().unwrap(),
                    package_boot: None,
                    _package_source: None,
                    service_retirement: None,
                };
                let (connection, client) = UnixStream::pair().unwrap();
                let action_client = client.try_clone().unwrap();
                let result = worker.operation_while_connected(
                    &connection,
                    DEFAULT_REQUEST_DEADLINE,
                    WorkerOperation::Request,
                    move |_| {
                        // Shutdown precedes completion publication; either
                        // monitor branch must classify it as abandonment.
                        if disconnected {
                            action_client.shutdown(std::net::Shutdown::Both).unwrap();
                        }
                        Ok(ReceivedCompilerDiagnostic {
                            code,
                            stdout: vec![1],
                            stderr: vec![2],
                        })
                    },
                );
                let owned_status = worker.child.try_wait().unwrap();
                let other_alive = other.try_wait().unwrap().is_none();
                drop(client);
                worker.abort();
                let retired_status = worker.child.wait().unwrap();
                other.kill().unwrap();
                other.wait().unwrap();
                // Clean both owned fixtures before assertions, including a
                // failing regression against the original monitor body.
                if disconnected {
                    assert!(matches!(
                        result,
                        Err(FrontendError::WorkerClientDisconnected)
                    ));
                    assert!(!retired_status.success());
                } else {
                    let response = result.unwrap();
                    assert_eq!(response.code, code);
                    assert_eq!(response.stdout, vec![1]);
                    assert_eq!(response.stderr, vec![2]);
                    assert!(owned_status.is_none());
                }
                assert!(other_alive);
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn peer_disconnect_is_visible_behind_unread_request_bytes() {
        let (mut connection, mut client) = UnixStream::pair().unwrap();
        client.write_all(&[TRANSACTION_REQUEST]).unwrap();
        assert!(!peer_disconnected(&connection));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        assert!(peer_disconnected(&connection));
        let mut queued = [0];
        connection.read_exact(&mut queued).unwrap();
        assert_eq!(queued, [TRANSACTION_REQUEST]);
    }

    #[test]
    fn independently_exited_worker_is_not_a_client_disconnect() {
        let cwd = Path::new("/tmp");
        let argv = [OsString::from("request")];
        let request_bytes = encode_request(cwd, &test_request(&argv)).len() + 1;
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: consumes one worker request and exits without replying"
        )]
        let mut child = crate::process::command("dd")
            .args(["bs=1", &format!("count={request_bytes}"), "of=/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut worker = Worker {
            instance: boot_epoch().unwrap(),
            trace_profile: CompilerTraceProfile::Minimal,
            stdin: child.stdin.take(),
            child,
            build_products_namespace: BuildProductsNamespace::direct().unwrap(),
            package_boot: None,
            _package_source: None,
            service_retirement: None,
        };
        let (connection, client) = UnixStream::pair().unwrap();
        let result = worker.request_while_connected(
            &connection,
            cwd,
            &mut test_request(&argv),
            DEFAULT_REQUEST_DEADLINE,
        );
        assert!(
            matches!(result, Err(FrontendError::Daemon(_))),
            "{result:?}"
        );
        assert!(!peer_disconnected(&connection));
        drop(client);
        worker.abort();
    }

    #[test]
    fn epoch_rejection_is_known_not_accepted() {
        use std::os::unix::net::UnixListener;

        let socket = test_socket("reject");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&socket).ok();
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut header = [0u8; 40];
            connection.read_exact(&mut header).unwrap();
            assert_eq!(&header[..8], REQUEST);
            write_rejected(&mut connection, "epoch changed").unwrap();
        });
        let error = execute_test_request(&socket, &[1; 32], Path::new("/tmp"), &["request".into()])
            .unwrap_err();
        server.join().unwrap();
        assert!(error.is_not_accepted());
        std::fs::remove_file(socket).ok();
    }

    #[test]
    fn lost_response_after_acceptance_is_indeterminate() {
        use std::os::unix::net::UnixListener;

        let socket = test_socket("accepted-close");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&socket).ok();
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut header = [0u8; 40];
            connection.read_exact(&mut header).unwrap();
            read_request(&mut connection).unwrap();
            connection.write_all(&[ACCEPTED]).unwrap();
            connection.write_all(&1u64.to_le_bytes()).unwrap();
        });
        let error = execute_test_request(&socket, &[1; 32], Path::new("/tmp"), &["request".into()])
            .unwrap_err();
        server.join().unwrap();
        assert!(!error.is_not_accepted());
        assert!(error.was_accepted());
        assert!(matches!(
            error,
            DaemonError::AfterAcceptance(inner) if matches!(*inner, DaemonError::IncompleteResponse)
        ));
        std::fs::remove_file(socket).ok();
    }

    #[derive(Clone, Copy)]
    enum ControlRecovery {
        Deadline,
        Cancel,
        Stop,
    }

    fn compile_control_ack_worker(directory: &Path) -> std::path::PathBuf {
        let source = directory.join("worker.rs");
        std::fs::write(&source, include_str!("test_fixtures/control_ack_worker.rs")).unwrap();
        let fixture = directory.join("worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compile one immutable fake worker"
        )]
        let built = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&fixture)
            .status()
            .unwrap();
        assert!(built.success());
        fixture
    }

    struct SharedControlWorker {
        directory: tempfile::TempDir,
        socket: PathBuf,
        binding: DaemonBinding,
        server: std::thread::JoinHandle<Result<u8, FrontendError>>,
    }

    fn shared_control_worker(
        phase: u8,
        rotate_after: u64,
        rss_ceiling_mb: u64,
    ) -> SharedControlWorker {
        control_worker(phase, rotate_after, rss_ceiling_mb, 2, 10)
    }

    fn control_worker(
        phase: u8,
        rotate_after: u64,
        rss_ceiling_mb: u64,
        lanes: usize,
        request_deadline_secs: u64,
    ) -> SharedControlWorker {
        control_pool(
            phase,
            rotate_after,
            rss_ceiling_mb,
            1,
            lanes,
            request_deadline_secs,
        )
    }

    fn control_pool(
        phase: u8,
        rotate_after: u64,
        rss_ceiling_mb: u64,
        workers: usize,
        lanes: usize,
        request_deadline_secs: u64,
    ) -> SharedControlWorker {
        let directory = tempfile::tempdir().unwrap();
        let executable = compile_control_ack_worker(directory.path());
        std::fs::write(directory.path().join("phase"), [phase]).unwrap();
        let socket = directory.path().join("compiler.sock");
        let prepared = PreparedWorker::for_test(executable).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances {
                lanes: std::num::NonZeroU32::new(u32::try_from(lanes).unwrap()),
                foreground: std::num::NonZeroU32::new(1),
                ..Default::default()
            },
            socket: socket.clone(),
            rotate_after: Some(rotate_after),
            rss_ceiling_mb: Some(rss_ceiling_mb),
            request_deadline_secs: std::num::NonZeroU64::new(request_deadline_secs),
            watch_stamp: Some(directory.path().join("deployment")),
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(workers),
        };
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let server = std::thread::spawn(move || {
            tracing::dispatcher::with_default(&dispatch, || serve(&config, None, || Ok(prepared)))
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test waits for actual daemon readiness"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        }
    }

    #[test]
    fn idle_shared_queue_recovers_when_host_cpu_observation_returns() {
        let resources = ResourceAdmission::with_lanes(1, 2, 2, u64::MAX, 1, 1);
        let epoch = DaemonEpoch([7; 32]);

        let (server, mut client) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut queue = ForegroundQueue::new().unwrap();
        let (mut dispatcher, receivers) = JobDispatcher::open(&resources, epoch, true);
        queue.push(server, None);
        // An unreadable CPU controller reports zero even with idle lanes.
        // No active permit exists to signal a release in this case.
        let before = Instant::now();
        queue.dispatch(&mut dispatcher, admission_capacity(0, u64::MAX));
        assert_awaiting_grant(&client);
        assert!(!queue.ready(before));
        assert_eq!(dispatcher.next, Some(test_admission(1)));
        assert!(queue.ready(Instant::now() + BUSY_RETRY_DELAY));
        queue.dispatch(&mut dispatcher, admission_capacity(1, u64::MAX));
        let mut decision = [0];
        client.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [ACCEPTED]);
        assert_eq!(read_admission_id(&mut client).unwrap().get(), 1);
        drop(dispatcher);
        assert!(receive_accepted(&receivers[0][0]).is_some());
    }

    fn queue_foreground(worker: &SharedControlWorker) -> UnixStream {
        let mut client = UnixStream::connect(&worker.socket).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client.write_all(TRANSACTION).unwrap();
        client.write_all(&worker.binding.epoch).unwrap();
        client
            .write_all(&[CompileWorkload::Foreground.wire_tag(), 0])
            .unwrap();
        // The accept owner handles connections in order. A reply proves
        // the transaction frame was decoded, even when admission must wait.
        assert_eq!(
            preflight(&worker.socket).unwrap().epoch,
            worker.binding.epoch
        );
        client
    }

    fn assert_awaiting_grant(mut client: &UnixStream) {
        client.set_nonblocking(true).unwrap();
        let mut state = [0];
        let decision = client.read(&mut state);
        client.set_nonblocking(false).unwrap();
        assert!(
            matches!(&decision,Err(e) if e.kind()==io::ErrorKind::WouldBlock),
            "expected no decision before a grant, got {decision:?} and {state:?}"
        );
    }

    #[test]
    fn shared_waiters_keep_arrival_order_when_a_middle_caller_cancels() {
        let worker = shared_control_worker(19, 100, u64::MAX);
        let mut held = begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let mut sibling = begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let mut first = queue_foreground(&worker);
        let mut gone = queue_foreground(&worker);
        let mut second = queue_foreground(&worker);
        assert_awaiting_grant(&first);
        assert_awaiting_grant(&gone);
        assert_awaiting_grant(&second);
        // No job, permit or identity belongs to the cancelled caller.
        let cancellation = crate::CompilerTransactionCancellation::new();
        cancellation.arm_daemon(&gone).unwrap();
        cancellation.cancel();
        let mut state = [0];
        gone.read_exact(&mut state).unwrap();
        assert_eq!(state, [BUSY]);
        end_transaction(&mut held).unwrap();
        first.read_exact(&mut state).unwrap();
        assert_eq!(state, [ACCEPTED]);
        assert_eq!(
            read_admission_id(&mut first).unwrap().get(),
            sibling.admission_id.get() + 1
        );
        let mut late = queue_foreground(&worker);
        assert_awaiting_grant(&second);
        assert_awaiting_grant(&late);
        end_transaction(&mut sibling).unwrap();
        second.read_exact(&mut state).unwrap();
        assert_eq!(state, [ACCEPTED]);
        assert_eq!(
            read_admission_id(&mut second).unwrap().get(),
            sibling.admission_id.get() + 2
        );
        request_stop(&worker.socket).unwrap();
        late.read_exact(&mut state).unwrap();
        assert_eq!(state, [REJECTED]);
        read_frame(&mut late).unwrap();
        for mut client in [first, second] {
            client.write_all(&[TRANSACTION_END]).unwrap();
            assert!(matches!(
                read_transaction_event(&mut client).unwrap(),
                TransactionEvent::Started(_)
            ));
            assert!(matches!(
                read_transaction_event(&mut client).unwrap(),
                TransactionEvent::EndAcknowledged
            ));
        }
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn shared_queue_bounds_waiters_and_rechecks_deployment_at_handoff() {
        let worker = shared_control_worker(19, 100, u64::MAX);
        let mut held = begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let mut sibling = begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let pending = (0..MAX_WAITING_TRANSACTIONS)
            .map(|_| queue_foreground(&worker))
            .collect::<Vec<_>>();
        let mut excess = queue_foreground(&worker);
        let mut state = [0];
        excess.read_exact(&mut state).unwrap();
        assert_eq!(state, [BUSY]);
        for waiting in &pending {
            assert_awaiting_grant(waiting);
        }
        // No further connections arrive. Releasing a grant must wake the
        // accept owner and fence every still unaccepted transaction.
        std::fs::write(worker.directory.path().join("deployment"), b"next").unwrap();
        end_transaction(&mut held).unwrap();
        for mut waiting in pending {
            waiting.read_exact(&mut state).unwrap();
            assert_eq!(state, [REJECTED]);
            read_frame(&mut waiting).unwrap();
        }
        end_transaction(&mut sibling).unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    fn probe_shared_worker(directory: &Path, txn: &mut DaemonTransaction) -> (u32, u32) {
        let output =
            execute_test_transaction_request(txn, directory, &["Admission.hs".into()]).unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let (location, admission) = text.rsplit_once(':').unwrap();
        assert_eq!(admission.parse::<u64>().unwrap(), txn.admission_id.get());
        let (pid, lane) = location.split_once(':').unwrap();
        (pid.parse::<u32>().unwrap(), lane.parse::<u32>().unwrap())
    }

    fn kill_before_worker_use(pid: u32) {
        crate::process::kill_process(pid).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // The thread-group leader can be a zombie before the rest of
            // the process exits. Observe the same waitability as try_wait
            // without taking the worker owner's reap.
            // SAFETY: waitid receives initialized storage for one siginfo_t
            // and the exact child pid. WNOWAIT leaves the status available.
            let observed = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let status = libc::waitid(
                    libc::P_PID,
                    pid,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                );
                assert_eq!(status, 0, "{}", io::Error::last_os_error());
                info.si_pid()
            };
            if observed == pid as libc::pid_t {
                break;
            }
            assert!(Instant::now() < deadline, "child still running");
            std::thread::park_timeout(Duration::from_millis(5));
        }
    }

    fn check_worker_death(lanes: usize, idle: bool) {
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("info"),
        );
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = tracing::subscriber::with_default(subscriber, || {
            control_worker(29, 100, u64::MAX, lanes, 10)
        });
        let root = directory.path().join("products");
        let argv = products_request(&root, Path::new("Lifetime.hs"));
        let probe = |txn: &mut DaemonTransaction| {
            let output = execute_test_transaction_request(txn, directory.path(), &argv).unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let old = probe(&mut first);
        let (pid, lane) = old.split_once(':').unwrap();
        let pid = pid.parse().unwrap();
        let owned = root
            .join(format!("daemon-{}", hex(&binding.epoch)))
            .join(if lanes == 1 {
                "0".to_owned()
            } else {
                format!("0-lane-{lane}")
            });
        fs::create_dir_all(&owned).unwrap();
        let stale = owned.join("stale");
        fs::write(&stale, b"abandoned").unwrap();

        if idle {
            assert!(matches!(
                end_transaction(&mut first),
                Ok(DaemonClose::Clean(_))
            ));
            // END acknowledgement can precede the final RSS observation. Kill
            // only after the slot has actually returned its first permit.
            trace.await_release(&binding.epoch, first.admission_id);
        }
        assert!(stale.try_exists().unwrap());
        if idle {
            kill_before_worker_use(pid);
        } else {
            // No lane is waiting for a worker response. None of the clients
            // will send another command or END to drive retirement.
            let mut active = vec![first];
            for _ in 1..lanes {
                let mut sibling = begin_transaction(&socket, &binding.epoch).unwrap();
                assert_eq!(probe_shared_worker(directory.path(), &mut sibling).0, pid);
                active.push(sibling);
            }
            crate::process::kill_process(pid).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            for mut transaction in active {
                let TransactionEvent::Failed(DaemonFailure::Retired(terminal)) =
                    transaction.read_event(deadline).unwrap()
                else {
                    panic!("started work must retire on worker death");
                };
                assert_eq!((terminal.parsed_requests, terminal.emitted_outputs), (1, 1));
                assert!(matches!(
                    terminal.retirement.worker,
                    crate::CompilerWorkerRetirement::Reaped(_)
                ));
            }
        }
        let mut next = begin_transaction(&socket, &binding.epoch).unwrap();
        let fresh = probe(&mut next);
        assert_ne!(fresh.split_once(':').unwrap().0, pid.to_string());
        assert!(
            !stale.try_exists().unwrap(),
            "replacement inherited failed worker scratch"
        );
        assert!(matches!(
            end_transaction(&mut next),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
        assert_eq!(
            fs::read_to_string(directory.path().join("requests")).unwrap(),
            format!("{old}\n{fresh}\n")
        );
    }

    #[test]
    fn idle_serial_worker_death_preserves_the_next_admission() {
        check_worker_death(1, true)
    }
    #[test]
    fn idle_shared_worker_death_preserves_the_next_admission() {
        check_worker_death(2, true)
    }
    #[test]
    fn active_serial_worker_death_discards_products_without_replay() {
        check_worker_death(1, false)
    }
    #[test]
    fn active_shared_worker_death_discards_products_without_replay() {
        check_worker_death(2, false)
    }

    #[test]
    fn worker_loss_during_partial_command_retires_before_the_body_deadline() {
        let worker = shared_control_worker(19, 100, u64::MAX);
        let begin = || begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let mut partial = begin();
        let (pid, _) = probe_shared_worker(worker.directory.path(), &mut partial);
        // Leave one byte outstanding in a frame larger than the socket buffer.
        // The reader must notice worker loss while it waits for the tail.
        let payload = vec![0u8; 1024 * 1024];
        partial.stream.write_all(&[TRANSACTION_REQUEST]).unwrap();
        partial.stream.write_all(&1u32.to_le_bytes()).unwrap();
        partial.stream.write_all(b"/").unwrap();
        partial
            .stream
            .write_all(&(payload.len() as u32).to_le_bytes())
            .unwrap();
        partial.stream.write_all(&payload[1..]).unwrap();
        crate::process::kill_process(pid).unwrap();
        let TransactionEvent::Failed(DaemonFailure::Retired(terminal)) = partial
            .read_event(Instant::now() + Duration::from_secs(3))
            .unwrap()
        else {
            panic!("unfinished command did not retire");
        };
        assert_eq!((terminal.parsed_requests, terminal.emitted_outputs), (1, 1));
        assert!(matches!(
            terminal.retirement.worker,
            crate::CompilerWorkerRetirement::Reaped(_)
        ));
        let mut fresh = begin();
        assert_ne!(
            probe_shared_worker(worker.directory.path(), &mut fresh).0,
            pid
        );
        assert!(matches!(
            end_transaction(&mut fresh),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&worker.socket).unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn shared_end_drains_despite_late_cancellation() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = shared_control_worker(19, 100, u64::MAX);
        let request = |txn: &mut DaemonTransaction| probe_shared_worker(directory.path(), txn);

        let mut sibling = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, other_lane) = request(&mut sibling);
        let lane = 1 - other_lane;
        for acknowledge in [true, false] {
            let cancel = crate::CompilerTransactionCancellation::new();
            let mut first =
                begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancel))
                    .unwrap();
            assert_eq!(request(&mut first), (pid, lane));
            let path = directory.path().join(format!("end-{lane}"));
            let barrier = UnixListener::bind(&path).unwrap();
            let closing = std::thread::spawn(move || end_transaction(&mut first));
            let mut release = accept_ready(&barrier, &AtomicBool::new(false), 5000)
                .unwrap()
                .expect("worker did not receive END");
            std::fs::remove_file(path).unwrap();
            let control_path = directory.path().join("cancel-barrier");
            let control = UnixListener::bind(&control_path).unwrap();
            cancel.cancel();
            // Hold cleanup across several 50ms peer checks. A cancellation
            // command arriving at the worker here would interrupt release.
            assert!(accept_ready(&control, &AtomicBool::new(false), 150)
                .unwrap()
                .is_none());
            std::fs::remove_file(control_path).unwrap();
            assert_eq!(request(&mut sibling), (pid, other_lane));
            release.write_all(&[u8::from(acknowledge)]).unwrap();
            let close = closing.join().unwrap().unwrap();
            if acknowledge {
                // This is evidence of physical release. The endpoint separately
                // classifies the cancelled caller as retired, never publishable.
                assert!(
                    matches!(close, DaemonClose::Clean(_)),
                    "cancel interrupted END release"
                );
            } else {
                assert!(
                    matches!(close,DaemonClose::Retired(observed)
                    if observed.worker == crate::CompilerWorkerRetirement::LaneRetired(lane)),
                    "a stuck release must still retire its lane"
                );
            }
        }
        let mut next = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_eq!(request(&mut next), (pid, lane));
        assert!(matches!(
            end_transaction(&mut next),
            Ok(DaemonClose::Clean(_))
        ));
        assert!(matches!(
            end_transaction(&mut sibling),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn shared_compiler_can_use_the_whole_nursery_when_one_capability_is_busy() {
        let directory = tempfile::tempdir().unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        let lanes = LaneChannels {
            rearm: UnixListener::bind(directory.path().join("rearm")).unwrap(),
            child: vec![a, b],
            capabilities: 4,
        };
        let mut command = crate::process::command("worker");
        lanes.install(&mut command);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--worker-loop-v5", "+RTS", "-N4", "-A4m", "-n1m", "-RTS"]
        );
    }

    #[test]
    fn shared_boot_refuses_missing_or_wrong_lane_setup_and_reaps_the_exact_child() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("phase"), [19]).unwrap();
        let prepared = PreparedWorker::for_test(compile_control_ack_worker(root)).unwrap();
        let resources = ResourceAdmission::with_lanes(1, 2, 8, WARM_WORKER_MB, 1, 4);
        let malformed = io::ErrorKind::InvalidData;
        for (frame, expected) in [
            (b"TPLANE04\x02\0\0\0\x04\0\0\0".as_slice(), malformed),
            (b"TPLANE05\x01\0\0\0\x04\0\0\0", malformed),
            (b"TPLANE05\x02\0\0\0\x08\0\0\0", malformed),
            (b"", io::ErrorKind::TimedOut),
            (b"TPLANE05\x02", io::ErrorKind::UnexpectedEof),
        ] {
            fs::write(root.join("next-boot"), frame).unwrap();
            if expected == io::ErrorKind::UnexpectedEof {
                fs::write(root.join("exit-after-boot"), []).unwrap();
            }
            let scratch = root.join("owned");
            fs::create_dir(&scratch).unwrap();
            let mut namespace =
                BuildProductsNamespace::new("probe".into(), BuildProductsTransport::Daemon);
            namespace.directories.insert(scratch.clone());
            let owner = Arc::new(Mutex::new(SlotRetirement::default()));
            let deadline = Instant::now() + Duration::from_secs(1);
            let result = SharedProcess::spawn(
                &prepared,
                &mut namespace,
                Some(owner.clone()),
                Some(deadline),
                &resources,
            );
            let error = result.err().expect("admitted an unconfirmed shared worker");
            let FrontendError::WorkerBoot {
                primary,
                failures,
                retained,
                ..
            } = error
            else {
                panic!("boot lost primary or retirement confirmation: {error:?}");
            };
            assert_eq!(primary.kind(), expected, "frame {frame:?}");
            assert!(failures.is_empty() && retained.is_none());
            let retirement = owner.lock().unwrap();
            assert!(retirement.current.is_none() && retirement.outstanding.is_empty());
            assert!(!scratch.try_exists().unwrap());
        }
    }

    #[test]
    fn one_shot_worker_loss_before_output_reports_failure_after_acceptance() {
        let worker = control_worker(18, 100, u64::MAX, 1, 1);
        let run = || {
            execute_test_request(
                &worker.socket,
                &worker.binding.epoch,
                worker.directory.path(),
                &["Expr.hs".into()],
            )
        };
        let outcome = run();
        assert_eq!(
            fs::read(worker.directory.path().join("stalled")).unwrap(),
            b"request"
        );
        let next = run().unwrap();
        request_stop(&worker.socket).unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
        assert_eq!(next.stdout, b"1");
        let Err(DaemonError::AfterAcceptance(failure)) = outcome else {
            panic!("missing accepted failure: {outcome:?}")
        };
        let DaemonError::WorkerFailed(observed) = *failure else {
            panic!("missing one-shot retirement: {failure:?}")
        };
        assert!(matches!(
            observed.retirement.worker,
            crate::CompilerWorkerRetirement::Reaped(_)
        ));
    }

    fn traced_shared_pool(
        workers: usize,
        rotate_after: u64,
    ) -> (CapturedWriter, SharedControlWorker) {
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("info"),
        );
        let pool = tracing::subscriber::with_default(subscriber, || {
            control_pool(19, rotate_after, u64::MAX, workers, 2, 10)
        });
        (trace, pool)
    }

    #[test]
    fn unconfirmed_shared_worker_retires_the_endpoint_and_retains_its_grant() {
        let (
            trace,
            SharedControlWorker {
                directory,
                socket,
                binding,
                server,
            },
        ) = traced_shared_pool(2, 100);
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, _) = probe_shared_worker(directory.path(), &mut first);
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&binding.epoch, first.admission_id);
        kill_before_worker_use(pid);
        // SAFETY: deliberately reap only this idle test child outside
        // its owner, forcing ECHILD when the next grant discovers the loss.
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
            pid as libc::pid_t
        );
        let mut next = begin_transaction_for_workload_with_hint(
            &socket,
            &binding.epoch,
            CompileWorkload::Foreground,
            None,
            first.worker_location(),
            IO_TIMEOUT,
        )
        .unwrap();
        let failure = await_daemon_retirement(server, &socket).unwrap_err();
        let Ok(DaemonClose::NotStarted(proof)) = end_transaction(&mut next) else {
            panic!("a grant waiting for replacement must not have begun");
        };
        assert_eq!(proof.epoch, binding.epoch);
        assert_eq!(proof.admission_id.get(), next.admission_id.get());
        let FrontendError::DaemonSettlement(errors) = &failure else {
            panic!("missing shared retirement: {failure:?}");
        };
        let [FrontendError::UnconfirmedWorkers { retained, .. }] = errors.as_slice() else {
            panic!("missing quarantined worker: {failure:?}");
        };
        assert_eq!(retained.workers.len(), 1);
        assert_eq!(retained.workers[0].worker.pid(), pid);
        assert!(matches!(retained.workers[0].retirement.worker,
            crate::CompilerWorkerRetirement::WaitUnconfirmed(ref cause)
                if cause.raw_os_error == Some(libc::ECHILD)));
        assert_eq!(retained.admissions.len(), 1);
        let permit = &retained.admissions[0]._resource_permit;
        assert_eq!(
            permit.identity,
            Some((DaemonEpoch(binding.epoch), next.admission_id))
        );
        let usage = permit.owner.usage.lock().unwrap();
        let slot = first.worker_location().unwrap().slot() as usize;
        assert_eq!(permit.slot / permit.owner.lanes, slot);
        assert_eq!(usage.processes[slot].state, ProcessState::Quarantined);
        assert_eq!(usage.grant_count(None), 1);
    }

    #[test]
    fn cancellation_during_shared_replacement_spares_the_new_worker() {
        let (
            trace,
            SharedControlWorker {
                directory,
                socket,
                binding,
                server,
            },
        ) = traced_shared_pool(1, 100);
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, _) = probe_shared_worker(directory.path(), &mut first);
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&binding.epoch, first.admission_id);
        kill_before_worker_use(pid);

        let path = directory.path().join("boot-barrier");
        let barrier = UnixListener::bind(&path).unwrap();
        let cancel = crate::CompilerTransactionCancellation::new();
        let mut queued =
            begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancel)).unwrap();
        // This grant has left the queue and discovered the loss, but the
        // replacement has yet to acknowledge its lanes.
        let mut release = accept_ready(&barrier, &AtomicBool::new(false), 5000)
            .unwrap()
            .expect("the replacement did not reach startup");
        fs::remove_file(path).unwrap();
        cancel.cancel();
        queued.stream.shutdown(Shutdown::Write).unwrap();
        release.write_all(&[1]).unwrap();
        let result = end_transaction(&mut queued);
        trace.await_release(&binding.epoch, queued.admission_id);
        let mut recovered = begin_transaction(&socket, &binding.epoch).unwrap();
        let (next_pid, _) = probe_shared_worker(directory.path(), &mut recovered);
        assert!(matches!(
            end_transaction(&mut recovered),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);

        let Ok(DaemonClose::NotStarted(proof)) = result else {
            panic!("cancellation during boot must settle without BEGIN: {result:?}");
        };
        assert_eq!(proof.epoch, binding.epoch);
        assert_eq!(proof.admission_id.get(), queued.admission_id.get());
        assert_ne!(pid, next_pid);
        assert_eq!(
            trace
                .text()
                .matches("replaced shared compiler worker")
                .count(),
            1
        );
        assert_eq!(trace.text().matches("compiler job dequeued").count(), 2);
    }

    #[test]
    fn failed_shared_replacement_settles_the_accepted_admission_before_begin() {
        let (
            trace,
            SharedControlWorker {
                directory,
                socket,
                binding,
                server,
            },
        ) = traced_shared_pool(1, 100);
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, _) = probe_shared_worker(directory.path(), &mut first);
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&binding.epoch, first.admission_id);
        fs::write(
            directory.path().join("next-boot"),
            b"TPLANE05\x01\0\0\0\x04\0\0\0",
        )
        .unwrap();
        kill_before_worker_use(pid);

        // The daemon still accepts this operation. The shared process
        // discovers its dead worker before attempting BEGIN.
        let expected = first.admission_id.successor().unwrap();
        let epoch = binding.epoch;
        let endpoint =
            crate::CompilerEndpoint::from_daemon_binding(socket.clone(), binding, None).unwrap();
        let mut command = crate::ExtractCmd::with_bin(crate::ResolvedExtractBin::assume_resolved(
            directory.path().join("worker"),
        ));
        command.target("Admission.hs");
        let inputs = Arc::new(tempfile::tempdir().unwrap());
        let path = inputs.path().to_owned();
        let mut reported = None;
        let outcome = endpoint
            .execute_with_input_directories(&command, vec![inputs], |close| reported = Some(close));
        expect_shared_boot_refusal(server, &socket);
        trace.await_release(&epoch, expected);
        let error = outcome.action.unwrap_err();
        assert!(!error.definitely_unsubmitted() && !error.permits_rebind());
        assert_eq!(reported.as_ref(), Some(&outcome.close));
        assert!(
            !outcome.close.is_clean() && outcome.close.resources_retired(),
            "wrong pre-BEGIN settlement: {:?}",
            outcome.close
        );
        assert_eq!(
            outcome.close.diagnostic().retirement,
            Some(crate::CompilerRetirementDiagnostic::DaemonNotStarted {
                epoch,
                admission_id: expected.get()
            })
        );
        assert!(!path.try_exists().unwrap());
        let records = trace.text();
        assert_eq!(records.matches("compiler job dequeued").count(), 1);
    }

    #[test]
    fn shared_rotation_refuses_an_unconfirmed_successor_after_settling_prior_work() {
        let (
            trace,
            SharedControlWorker {
                directory,
                socket,
                binding,
                server,
            },
        ) = traced_shared_pool(1, 1);
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, lane) = probe_shared_worker(directory.path(), &mut first);
        assert!(pid > 0 && lane < 2);
        fs::write(
            directory.path().join("next-boot"),
            b"TPLANE05\x01\0\0\0\x04\0\0\0",
        )
        .unwrap();
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        expect_shared_boot_refusal(server, &socket);
        let records = trace.text();
        assert_eq!(records.matches("compiler daemon ready").count(), 1);
        assert_eq!(records.matches("compiler worker ready").count(), 1);
        assert!(!records.contains("replaced shared compiler worker"));
        let dequeue = records
            .lines()
            .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
            .find(|row| row["fields"]["phase"] == "compiler_queue")
            .unwrap();
        let fields = &dequeue["fields"];
        assert_eq!(fields["admission_id"], first.admission_id.get());
        assert_eq!(fields["worker_lane"], lane);
        assert!(fields.get("transaction_ordinal").is_none());
    }

    #[test]
    fn shared_worker_reports_ready_only_after_lane_boot() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("phase"), [19]).unwrap();
        fs::write(root.join("next-boot"), b"TPLANE05\x01\0\0\0\x04\0\0\0").unwrap();
        let worker = PreparedWorker::for_test(compile_control_ack_worker(root)).unwrap();
        let socket = root.join("compiler.sock");
        let mut config = pool_config();
        config.socket = socket.clone();
        config.workers = Some(1);
        config.allowances.lanes = std::num::NonZeroU32::new(2);
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("info"),
        );
        let server = std::thread::spawn(move || {
            tracing::subscriber::with_default(subscriber, || serve(&config, None, || Ok(worker)))
        });
        expect_shared_boot_refusal(server, &socket);
        let records = trace.text();
        assert!(!records.contains("compiler daemon ready"));
        assert!(!records.contains("compiler worker ready"));
    }

    #[test]
    fn shared_replacement_failure_withdraws_only_its_process_until_the_last_loss() {
        let (
            trace,
            SharedControlWorker {
                directory,
                socket,
                binding,
                server,
            },
        ) = traced_shared_pool(2, 1);
        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, _) = probe_shared_worker(directory.path(), &mut first);
        // Each replacement will advertise the wrong lane count. Both
        // original processes can finish work on their existing lanes.
        fs::write(
            directory.path().join("next-boot"),
            b"TPLANE05\x01\0\0\0\x04\0\0\0",
        )
        .unwrap();
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&binding.epoch, first.admission_id);
        assert_eq!(
            preflight_until(&socket, Instant::now() + Duration::from_secs(1))
                .unwrap()
                .epoch,
            binding.epoch
        );
        // The caller still prefers the exact retired incarnation.
        let mut sibling = begin_transaction_for_workload_with_hint(
            &socket,
            &binding.epoch,
            CompileWorkload::Foreground,
            None,
            first.worker_location(),
            IO_TIMEOUT,
        )
        .unwrap();
        let (other_pid, _) = probe_shared_worker(directory.path(), &mut sibling);
        assert_ne!(pid, other_pid);
        assert_ne!(
            first.worker_location().unwrap().slot(),
            sibling.worker_location().unwrap().slot()
        );
        assert!(matches!(
            end_transaction(&mut sibling),
            Ok(DaemonClose::Clean(_))
        ));
        let result = await_daemon_retirement(server, &socket);
        assert!(
            matches!(result, Err(FrontendError::DaemonSettlement(ref errors))
            if errors.len() == 2 && errors.iter().all(|error| matches!(error, FrontendError::WorkerBoot { primary, .. } if primary.kind() == io::ErrorKind::InvalidData))),
            "{result:?}"
        );
    }

    #[test]
    fn last_serial_slot_failure_retires_the_endpoint_without_another_request() {
        use std::os::unix::fs::PermissionsExt;
        let trace = CapturedWriter::default();
        let subscriber = tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("info"),
        );
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = tracing::subscriber::with_default(subscriber, || {
            control_pool(5, 1, u64::MAX, 2, 1, 10)
        });
        let probe = || {
            assert_eq!(preflight(&socket).unwrap().epoch, binding.epoch);
            let mut txn = begin_transaction(&socket, &binding.epoch).unwrap();
            let response =
                execute_test_transaction_request(&mut txn, directory.path(), &["Expr.hs".into()])
                    .unwrap();
            assert_eq!(response.stdout, b"1");
            txn
        };
        let mut first = probe();
        // Both running workers can still finish END. Only a fresh exec of
        // this private fixture inode will fail.
        fs::set_permissions(
            directory.path().join("worker"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&binding.epoch, first.admission_id);
        let mut sibling = probe();
        assert_ne!(
            first.worker_location().unwrap().slot(),
            sibling.worker_location().unwrap().slot()
        );
        assert!(matches!(
            end_transaction(&mut sibling),
            Ok(DaemonClose::Clean(_))
        ));
        let result = await_daemon_retirement(server, &socket);
        assert!(
            matches!(result, Err(FrontendError::DaemonSettlement(ref errors))
            if errors.len() == 2 && errors.iter().all(|e| matches!(e, FrontendError::Io(error) if error.kind() == io::ErrorKind::PermissionDenied))),
            "{result:?}"
        );
    }

    fn await_daemon_retirement(
        server: std::thread::JoinHandle<Result<u8, FrontendError>>,
        socket: &Path,
    ) -> Result<u8, FrontendError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !server.is_finished() && Instant::now() < deadline {
            std::thread::park_timeout(Duration::from_millis(10));
        }
        if !server.is_finished() {
            let stop = preflight_until(socket, Instant::now() + Duration::from_secs(1))
                .map(|_| request_stop(socket));
            panic!("daemon failed to retire after rejecting the worker boot, cleanup {stop:?}");
        }
        let result = server.join().unwrap();
        assert!(!socket.try_exists().unwrap());
        result
    }

    fn expect_shared_boot_refusal(
        server: std::thread::JoinHandle<Result<u8, FrontendError>>,
        socket: &Path,
    ) {
        let result = await_daemon_retirement(server, socket);
        assert!(
            matches!(result, Err(FrontendError::DaemonSettlement(ref errors))
            if errors.iter().any(|error| matches!(error, FrontendError::WorkerBoot { primary, .. } if primary.kind() == io::ErrorKind::InvalidData))),
            "{result:?}"
        );
    }

    #[test]
    fn shared_rotation_replaces_an_unsuccessfully_exited_worker_after_end() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = shared_control_worker(19, 1, u64::MAX);
        let request = |txn: &mut DaemonTransaction| probe_shared_worker(directory.path(), txn);

        let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, _) = request(&mut first);
        std::fs::write(directory.path().join("fail-on-stop"), []).unwrap();
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Path::new(&format!("/proc/{pid}")).try_exists().unwrap() {
            assert!(
                Instant::now() < deadline,
                "worker was not reaped on rotation"
            );
            std::thread::park_timeout(Duration::from_millis(10));
        }
        assert!(!directory.path().join("fail-on-stop").exists());
        let mut next = begin_transaction(&socket, &binding.epoch)
            .expect("persistent daemon must survive failed worker exit");
        assert_ne!(request(&mut next).0, pid);
        assert!(matches!(
            end_transaction(&mut next),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn shared_stop_during_the_last_transaction_reports_the_original_exit() {
        let (trace, worker) = traced_shared_pool(1, 1);
        let begin = || begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let probe = |txn: &mut DaemonTransaction| probe_shared_worker(worker.directory.path(), txn);
        let mut first = begin();
        let mut last = begin();
        let pid = probe(&mut first).0;
        let sibling = probe(&mut last);
        assert_eq!(sibling.0, pid);
        let mut waiter = queue_foreground(&worker);
        assert_awaiting_grant(&waiter);
        fs::write(worker.directory.path().join("fail-on-stop"), []).unwrap();
        request_stop(&worker.socket).unwrap();
        assert_eq!(read_exact_or_crash(&mut waiter, 1).unwrap(), [REJECTED]);
        // The first END crosses the rotation threshold while its sibling is
        // still live. Only that accepted sibling may finish on this worker.
        assert!(matches!(
            end_transaction(&mut first),
            Ok(DaemonClose::Clean(_))
        ));
        trace.await_release(&worker.binding.epoch, first.admission_id);
        assert_eq!(probe(&mut last), sibling);
        assert!(matches!(
            end_transaction(&mut last),
            Ok(DaemonClose::Clean(_))
        ));
        let result = worker.server.join().unwrap();
        assert!(!trace.text().contains("replaced shared compiler worker"));
        assert!(
            matches!(result,Err(FrontendError::DaemonSettlement(ref errors))
            if matches!(errors.as_slice(), [FrontendError::WorkerClose {status,..}] if status.exit_status().code()==Some(17))),
            "{result:?}"
        );
    }

    #[test]
    fn serial_stop_skips_rotation_after_failed_acceptance() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = control_worker(29, 1, u64::MAX, 1, 10);
        let mut active = begin_transaction(&socket, &binding.epoch).unwrap();
        execute_test_transaction_request(&mut active, directory.path(), &["Lifetime.hs".into()])
            .unwrap();

        // Send a valid transaction but refuse its ACK. The same accept
        // thread handles STOP only after the failed delivery has returned.
        let mut refused = UnixStream::connect(&socket).unwrap();
        refused.shutdown(Shutdown::Read).unwrap();
        refused.write_all(TRANSACTION).unwrap();
        refused.write_all(&binding.epoch).unwrap();
        refused
            .write_all(&[CompileWorkload::Foreground.wire_tag(), 0])
            .unwrap();
        request_stop(&socket).unwrap();
        assert!(matches!(
            end_transaction(&mut active),
            Ok(DaemonClose::Clean(_))
        ));
        assert_eq!(server.join().unwrap().unwrap(), 0);
        let launched = fs::read_to_string(directory.path().join("worker-pids")).unwrap();
        assert_eq!(
            launched.lines().count(),
            1,
            "unneeded successor: {launched}"
        );
    }

    #[test]
    fn serial_stop_rotates_only_for_the_accepted_successor() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = control_worker(29, 1, u64::MAX, 1, 10);
        let request = |txn: &mut DaemonTransaction| {
            execute_test_transaction_request(txn, directory.path(), &["Lifetime.hs".into()])
                .unwrap()
                .stdout
        };
        let mut active = begin_transaction(&socket, &binding.epoch).unwrap();
        let first = request(&mut active);
        let mut queued = begin_transaction(&socket, &binding.epoch).unwrap();
        request_stop(&socket).unwrap();
        assert!(matches!(
            end_transaction(&mut active),
            Ok(DaemonClose::Clean(_))
        ));
        assert_ne!(
            request(&mut queued),
            first,
            "the queued grant must see rotation"
        );
        assert!(matches!(
            end_transaction(&mut queued),
            Ok(DaemonClose::Clean(_))
        ));
        assert_eq!(server.join().unwrap().unwrap(), 0);
        let launched = fs::read_to_string(directory.path().join("worker-pids")).unwrap();
        assert_eq!(
            launched.lines().count(),
            2,
            "unneeded successor: {launched}"
        );
    }

    #[test]
    fn shared_final_stop_reports_failed_worker_cleanup() {
        let SharedControlWorker {
            directory,
            socket,
            server,
            ..
        } = shared_control_worker(19, 100, u64::MAX);
        std::fs::write(directory.path().join("fail-on-stop"), []).unwrap();
        request_stop(&socket).unwrap();
        let result = server.join().unwrap();
        assert!(
            matches!(result,Err(FrontendError::DaemonSettlement(ref errors))
            if matches!(errors.as_slice(), [FrontendError::WorkerClose {status,..}] if status.exit_status().code()==Some(17)))
        );
        assert!(!socket.exists());
    }

    #[test]
    fn a_cancelled_last_lane_still_observes_the_worker_rss_ceiling() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = shared_control_worker(28, 100, 2);
        let request = |txn: &mut DaemonTransaction| probe_shared_worker(directory.path(), txn);
        let cancellation = crate::CompilerTransactionCancellation::new();
        let mut first =
            begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancellation))
                .unwrap();
        let (pid, lane) = request(&mut first);
        cancellation.cancel();
        let close = end_transaction(&mut first).unwrap();
        assert!(matches!(close, DaemonClose::Retired(ref observed)
            if observed.worker == crate::CompilerWorkerRetirement::LaneRetired(lane)));
        // A cancellation receipt can precede settlement. Observe reap before
        // submitting work that might already have been admitted to the old PID.
        let until = Instant::now() + Duration::from_secs(5);
        while Path::new(&format!("/proc/{pid}")).try_exists().unwrap() && Instant::now() < until {
            std::thread::park_timeout(Duration::from_millis(10));
        }
        let mut next = begin_transaction(&socket, &binding.epoch).unwrap();
        let replacement = request(&mut next).0;
        assert!(matches!(
            end_transaction(&mut next),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
        assert_ne!(pid, replacement, "lost RSS rotation on lane cancellation");
    }

    #[test]
    fn trickled_initial_frame_cannot_hold_stop_behind_admission() {
        let worker = control_worker(19, 100, u64::MAX, 2, 1);
        let mut trickle = UnixStream::connect(&worker.socket).unwrap();
        trickle.write_all(&TRANSACTION[..1]).unwrap();
        let mut stop = UnixStream::connect(&worker.socket).unwrap();
        stop.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        stop.write_all(STOP).unwrap();
        // Keep one field on the wire for longer than the single frame window.
        // Renewing the timeout on each read would keep STOP behind this client.
        let producer = std::thread::spawn(move || {
            for byte in TRANSACTION[1..].iter().chain(worker.binding.epoch.iter()) {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "fixture deliberately trickles bytes within each per-read timeout"
                )]
                std::thread::sleep(Duration::from_millis(200));
                if trickle.write_all(&[*byte]).is_err() {
                    return;
                }
            }
        });
        let mut ack = [0];
        stop.read_exact(&mut ack)
            .expect("trickle held the accept owner past its deadline");
        assert_eq!(ack, [STOP_ACK]);
        producer.join().unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn incomplete_one_shot_expires_before_admission_and_large_valid_frames_still_work() {
        let worker = control_worker(19, 100, u64::MAX, 2, 1);
        let mut stalled = UnixStream::connect(&worker.socket).unwrap();
        stalled
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stalled.write_all(REQUEST).unwrap();
        stalled.write_all(&worker.binding.epoch).unwrap();
        stalled.write_all(&1u32.to_le_bytes()).unwrap();
        stalled.write_all(b"/").unwrap();
        stalled.write_all(&64u32.to_le_bytes()).unwrap();
        assert!(matches!(
            explicit_refusal(&mut stalled),
            Some(DaemonError::NotAccepted(_))
        ));

        // Larger than the socket buffer. Reading a frame can require many
        // readiness notifications without granting a new deadline.
        let output = execute_test_request(
            &worker.socket,
            &worker.binding.epoch,
            worker.directory.path(),
            &[
                "Expr.hs".into(),
                "--include".into(),
                "x".repeat(2 * 1024 * 1024).into(),
            ],
        )
        .unwrap();
        assert!(output.status.success());
        let mut next = begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        assert_eq!(next.admission_id, test_admission(2));
        assert!(matches!(
            end_transaction(&mut next),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&worker.socket).unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn command_frame_timeout_retires_only_the_incomplete_request_and_preserves_idle_time() {
        let worker = control_worker(19, 100, u64::MAX, 2, 1);
        let begin = || begin_transaction(&worker.socket, &worker.binding.epoch).unwrap();
        let mut quiet = begin();
        let identity = probe_shared_worker(worker.directory.path(), &mut quiet);
        let idle = Instant::now();
        let mut stalled = begin();
        // Once the command starts, neither the cwd nor payload gets a
        // fresh timeout. No request reaches the worker before a full body.
        stalled.stream.write_all(&[TRANSACTION_REQUEST]).unwrap();
        stalled.stream.write_all(&1u32.to_le_bytes()).unwrap();
        stalled.stream.write_all(b"/").unwrap();
        stalled.stream.write_all(&64u32.to_le_bytes()).unwrap();
        let assert_unstarted = |txn: &mut DaemonTransaction| {
            let TransactionEvent::Failed(DaemonFailure::Retired(terminal)) = txn
                .read_event(Instant::now() + Duration::from_secs(3))
                .unwrap()
            else {
                panic!("incomplete body did not retire");
            };
            assert_eq!((terminal.parsed_requests, terminal.emitted_outputs), (0, 0));
            assert!(
                matches!(terminal.retirement.worker,crate::CompilerWorkerRetirement::LaneRetired(lane) if lane != identity.1)
            );
        };
        assert_unstarted(&mut stalled);
        assert!(idle.elapsed() >= Duration::from_secs(1));
        assert_eq!(
            probe_shared_worker(worker.directory.path(), &mut quiet),
            identity
        );
        let mut expired = begin();
        let mut exchange = Exchange::new(crate::NativeDemandOwner {
            admission: [1; 32],
            world: [2; 32],
            inputs: [3; 32],
        })
        .unwrap();
        assert!(exchange.limit_deadline(Duration::ZERO).is_err());
        let mut frame = vec![native_demand::REQUEST];
        exchange.write(&mut frame).unwrap();
        frame.extend_from_slice(&encode_request(
            worker.directory.path(),
            &test_request(&["Expr.hs".into()]),
        ));
        expired.stream.write_all(&frame).unwrap();
        assert_unstarted(&mut expired);
        assert!(matches!(
            end_transaction(&mut quiet),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&worker.socket).unwrap();
        assert_eq!(worker.server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn client_handoff_only_delivers_retirement_at_a_frame_boundary() {
        for partial in [false, true] {
            let (mut reader, mut writer) = UnixStream::pair().unwrap();
            let mut handoff = ClientHandoff::new(DEFAULT_REQUEST_DEADLINE);
            let first = handoff.send(&mut writer, None, |stream| {
                if partial {
                    stream.write_all(&[TRANSACTION_OUTPUT]).unwrap();
                }
                Err(FrontendError::Io(io::ErrorKind::TimedOut.into()))
            });
            assert!(first.is_err());
            let retired = handoff.send(&mut writer, None, |stream| {
                write_retirement(stream, &retirement_fixture(0, 0))
            });
            drop(writer);
            if partial {
                assert!(retired.is_err());
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, [TRANSACTION_OUTPUT]);
            } else {
                retired.unwrap();
                assert!(matches!(
                    read_transaction_event(&mut reader),
                    Ok(TransactionEvent::Failed(DaemonFailure::Retired(_)))
                ));
            }
        }
    }

    #[test]
    fn stalled_response_cannot_block_shared_fault_recovery_or_stop() {
        let directory = tempfile::tempdir().unwrap();
        let executable = compile_control_ack_worker(directory.path());
        std::fs::write(directory.path().join("phase"), [19]).unwrap();
        let socket = directory.path().join("compiler.sock");
        let prepared = PreparedWorker::for_test(executable).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances {
                lanes: std::num::NonZeroU32::new(2),
                foreground: std::num::NonZeroU32::new(1),
                ..Default::default()
            },
            socket: socket.clone(),
            rotate_after: Some(100),
            rss_ceiling_mb: Some(u64::MAX),
            request_deadline_secs: std::num::NonZeroU64::new(1),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let result = serve(&config, None, || Ok(prepared));
            done_tx.send(()).unwrap();
            result
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test waits for actual daemon readiness"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        let request = |txn: &mut DaemonTransaction| {
            let output =
                execute_test_transaction_request(txn, directory.path(), &["Expr.hs".into()])
                    .unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            let (pid, lane) = text.split_once(':').unwrap();
            (pid.parse::<u32>().unwrap(), lane.parse::<u32>().unwrap())
        };
        let mut stalled = begin_transaction(&socket, &binding.epoch).unwrap();
        let (pid, lane) = request(&mut stalled);
        let mut peer = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_eq!(request(&mut peer), (pid, 1 - lane));
        let giant = test_request(&["Giant.hs".into()]);
        // The same response must arrive intact for a reader making progress.
        let valid = execute_transaction_request(&mut peer, directory.path(), &giant).unwrap();
        assert_eq!(valid.stdout.len(), 8 * 1024 * 1024);
        assert!(valid.stdout.iter().all(|b| *b == b'Q'));
        let stall = |stalled: &mut DaemonTransaction| {
            stalled.stream.write_all(&[TRANSACTION_REQUEST]).unwrap();
            stalled
                .stream
                .write_all(&encode_request(directory.path(), &giant))
                .unwrap();
            let mut header = [0u8; 9];
            stalled.stream.read_exact(&mut header).unwrap();
            assert_eq!(header[0], TRANSACTION_OUTPUT);
            assert_eq!(&header[1..5], &[0; 4]);
            assert_eq!(&header[5..], &(8 * 1024 * 1024u32).to_le_bytes());
        };
        stall(&mut stalled);
        // The daemon has the complete response. Leave this reader open
        // without draining the body, even across process loss and STOP.
        crate::process::kill_process(pid).unwrap();
        let DaemonClose::Retired(receipt) = end_transaction(&mut peer).unwrap() else {
            panic!("lost process must fail the sibling transaction")
        };
        assert!(matches!(
            receipt.worker,
            crate::CompilerWorkerRetirement::Reaped(_)
        ));
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut fresh = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "stalled response pinned the dead worker"
            );
            match begin_transaction_once(
                &socket,
                &binding.epoch,
                CompileWorkload::Foreground,
                remaining,
                None,
                None,
            ) {
                Err(DaemonError::Busy) => {
                    wait_for_busy(deadline, None).expect("stalled response blocked recovery");
                }
                result => break result.unwrap(),
            }
        };
        let replacement = request(&mut fresh).0;
        assert_ne!(replacement, pid);
        // This time the surviving lane is free. The only client is stalled
        // in the response handoff, so a fresh grant observes the exit first.
        stall(&mut fresh);
        kill_before_worker_use(replacement);
        let mut final_client = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_ne!(request(&mut final_client).0, replacement);
        assert!(matches!(
            end_transaction(&mut final_client),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(4))
            .expect("stalled response blocked STOP");
        assert_eq!(server.join().unwrap().unwrap(), 0);
        for mut stalled in [stalled, fresh] {
            let mut partial = Vec::new();
            stalled.stream.read_to_end(&mut partial).unwrap();
            assert!(partial.len() < 8 * 1024 * 1024);
            assert!(
                partial.iter().all(|b| *b == b'Q'),
                "terminal bytes spliced into partial output"
            );
        }
    }

    #[test]
    fn shared_lanes_settle_cancellation_without_interrupting_sibling() {
        let SharedControlWorker {
            directory,
            socket,
            binding,
            server,
        } = shared_control_worker(19, 100, u64::MAX);
        let request = |txn: &mut DaemonTransaction| probe_shared_worker(directory.path(), txn);
        let cancellation = crate::CompilerTransactionCancellation::new();
        let mut first =
            begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancellation))
                .unwrap();
        let (pid, lane) = request(&mut first);
        let mut second = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_eq!(request(&mut second), (pid, 1 - lane));
        assert_eq!(first.worker_location(), second.worker_location());
        // The peer must exchange a request while the cancellation receipt is
        // still withheld. Waiting for receipt under the process lock deadlocks.
        let barrier = UnixListener::bind(directory.path().join("cancel-barrier")).unwrap();
        cancellation.cancel();
        let mut release = accept_ready(&barrier, &AtomicBool::new(false), 5000)
            .unwrap()
            .expect("worker never received cancellation");
        assert_eq!(request(&mut second), (pid, 1 - lane));
        release.write_all(&[1]).unwrap();
        std::fs::remove_file(directory.path().join("cancel-barrier")).unwrap();
        let DaemonClose::Retired(observed) = end_transaction(&mut first).unwrap() else {
            panic!("cancel must not publish")
        };
        assert_eq!(
            observed.worker,
            crate::CompilerWorkerRetirement::LaneRetired(lane)
        );
        assert_eq!(request(&mut second), (pid, 1 - lane));
        let mut recovered = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_eq!(request(&mut recovered), (pid, lane));
        // Both lanes have unfinished work in the same process. Lose the
        // process, let one lane observe it, and check its sibling receives
        // explicit retirement without sending another request.
        let path = directory.path().join(format!("end-{}", 1 - lane));
        let barrier = UnixListener::bind(&path).unwrap();
        let closing = std::thread::spawn(move || end_transaction(&mut second));
        let _held = accept_ready(&barrier, &AtomicBool::new(false), 5000)
            .unwrap()
            .expect("worker did not receive END");
        std::fs::remove_file(path).unwrap();
        crate::process::kill_process(pid).unwrap();
        let DaemonClose::Retired(fault) = closing.join().unwrap().unwrap() else {
            panic!("a lost process cannot acknowledge END")
        };
        assert!(matches!(
            fault.worker,
            crate::CompilerWorkerRetirement::Reaped(_)
        ));
        let DaemonClose::Retired(sibling) = end_transaction(&mut recovered).unwrap() else {
            panic!("sibling did not receive retirement")
        };
        assert_eq!(fault.worker, sibling.worker);
        let mut fresh = begin_transaction(&socket, &binding.epoch).unwrap();
        assert_ne!(request(&mut fresh).0, pid);
        assert!(matches!(
            end_transaction(&mut fresh),
            Ok(DaemonClose::Clean(_))
        ));
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn daemon_stop_preserves_failed_worker_outer_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let executable = compile_control_ack_worker(directory.path());
        std::fs::write(directory.path().join("phase"), [19]).unwrap();
        let socket = directory.path().join("compiler.sock");
        let prepared = PreparedWorker::for_test(executable).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: Some(100),
            rss_ceiling_mb: Some(u64::MAX),
            request_deadline_secs: std::num::NonZeroU64::new(10),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let server = std::thread::spawn(move || serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if preflight(&socket).is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test waits for actual daemon readiness"
            )]
            std::thread::sleep(Duration::from_millis(10));
        }
        request_stop(&socket).unwrap();
        let result = server.join().unwrap();
        assert!(
            matches!(result,Err(FrontendError::DaemonSettlement(ref errors)) if matches!(
                errors.as_slice(), [FrontendError::WorkerClose {status,..}] if status.exit_status().code()==Some(17)
            )),
            "daemon must not advertise successful retirement after worker bracket failure"
        );
        assert!(!socket.exists());
    }

    #[test]
    fn accepted_queued_transaction_cancellation_spares_worker_without_replay() {
        let directory = tempfile::tempdir().unwrap();
        let worker_bin = compile_control_ack_worker(directory.path());
        // The first ordinary job holds the only worker at its real END
        // barrier. The second transaction is accepted but cannot yet start.
        std::fs::write(directory.path().join("phase"), [2]).unwrap();
        let socket = directory.path().join("daemon.sock");
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: Some(100),
            rss_ceiling_mb: Some(u64::MAX),
            request_deadline_secs: std::num::NonZeroU64::new(20),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let (settled_tx, settled_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let result = serve(&config, None, || Ok(prepared));
            settled_tx.send(()).unwrap();
            result
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test waits for actual daemon readiness"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        let request_dir = directory.path().to_owned();
        let first_socket = socket.clone();
        let first_epoch = binding.epoch;
        let first = std::thread::spawn(move || {
            execute_test_request(
                &first_socket,
                &first_epoch,
                &request_dir,
                &["Expr.hs".into()],
            )
        });
        while !directory.path().join("stalled").exists() {
            assert!(
                Instant::now() < deadline,
                "first worker never reached its END barrier"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test waits for exact worker control barrier"
            )]
            std::thread::sleep(Duration::from_millis(10));
        }
        let cancellation = crate::CompilerTransactionCancellation::new();
        let mut queued =
            begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancellation))
                .unwrap();
        assert_eq!(
            queued.admission_id,
            test_admission(2),
            "second actual admission is known before cancellation"
        );
        assert_eq!(
            queued.next_request,
            RequestOrdinal(1),
            "queued transaction has submitted no request"
        );
        cancellation.cancel();
        // Cancellation synchronously attempts this edge; the oracle also
        // checks successful half-close before allowing the slot to dequeue.
        queued.stream.shutdown(Shutdown::Write).expect(
            "accepted transaction write-half must close before releasing the worker barrier",
        );
        let cancelled = std::thread::spawn(move || end_transaction(&mut queued));
        std::fs::write(directory.path().join("release"), b"release first END").unwrap();
        assert_eq!(first.join().unwrap().unwrap().stdout, b"1");
        let result = cancelled.join().unwrap();
        // Settle the daemon before checking the receipt so a missing
        // terminal cannot leak a test-owned worker.
        let recovered = execute_test_request(
            &socket,
            &binding.epoch,
            directory.path(),
            &["Expr.hs".into()],
        )
        .unwrap();
        let pids = std::fs::read_to_string(directory.path().join("worker-pids")).unwrap();
        request_stop(&socket).unwrap();
        settled_rx
            .recv_timeout(Duration::from_secs(4))
            .expect("daemon did not settle");
        assert_eq!(server.join().unwrap().unwrap(), 0);
        let Ok(DaemonClose::NotStarted(proof)) = result else {
            panic!("queued cancellation must settle without BEGIN: {result:?}");
        };
        assert_eq!(proof.epoch, binding.epoch);
        assert_eq!(proof.admission_id.get(), 2);
        assert_eq!(
            recovered.stdout, b"2",
            "no cancelled work replay or worker reset"
        );
        assert_eq!(pids.lines().count(), 1, "the first worker must survive");
    }

    #[test]
    fn one_shot_response_commits_after_cleanup_and_only_early_disconnect_replaces_worker() {
        let scratch = tempfile::tempdir().unwrap();
        let fixture = compile_control_ack_worker(scratch.path());
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Reader {
            Drain,
            Cancel,
            Stalled,
        }
        for (phase, reader) in [2, 17].into_iter().flat_map(|phase| {
            [Reader::Drain, Reader::Cancel, Reader::Stalled].map(|reader| (phase, reader))
        }) {
            let cancel = reader == Reader::Cancel;
            let stalled = reader == Reader::Stalled;
            let dir = scratch.path().join(format!("phase-{phase}-{reader:?}"));
            std::fs::create_dir(&dir).unwrap();
            let worker_bin = dir.join("worker");
            std::fs::copy(&fixture, &worker_bin).unwrap();
            std::fs::write(dir.join("phase"), [phase]).unwrap();
            let socket = dir.join("daemon.sock");
            let prepared = PreparedWorker::for_test(worker_bin).unwrap();
            let config = DaemonConfig {
                allowances: crate::CompilerJobAllowances::default(),
                socket: socket.clone(),
                rotate_after: Some(100),
                rss_ceiling_mb: Some(u64::MAX),
                request_deadline_secs: std::num::NonZeroU64::new(if stalled { 1 } else { 10 }),
                watch_stamp: None,
                persistent: true,
                run_id: None,
                log_path: None,
                workers: Some(1),
            };
            let (settled_tx, settled_rx) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let result = serve(&config, None, || Ok(prepared));
                settled_tx.send(()).unwrap();
                result
            });
            let ready_deadline = Instant::now() + Duration::from_secs(10);
            let binding = loop {
                if let Ok(binding) = preflight(&socket) {
                    break binding;
                }
                assert!(Instant::now() < ready_deadline);
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test fixture: await owned daemon startup"
                )]
                std::thread::sleep(Duration::from_millis(10));
            };
            let argv = vec![OsString::from(if stalled { "Giant.hs" } else { "Expr.hs" })];
            let mut client = UnixStream::connect(&socket).unwrap();
            client.write_all(REQUEST).unwrap();
            client.write_all(&binding.epoch).unwrap();
            client
                .write_all(&encode_request(&dir, &test_request(&argv)))
                .unwrap();
            assert_eq!(read_exact_or_crash(&mut client, 1).unwrap(), [ACCEPTED]);
            read_exact_or_crash(&mut client, 8).unwrap();
            while !dir.join("stalled").exists() {
                assert!(
                    Instant::now() < ready_deadline,
                    "worker never reached END_ACK"
                );
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test fixture: await owned worker cleanup"
                )]
                std::thread::sleep(Duration::from_millis(10));
            }
            client
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            let observed = client.read(&mut [0; 1]);
            let response_pending = matches!(
                observed,
                Err(ref error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
            );
            if !cancel {
                std::fs::write(dir.join("release"), b"acknowledge cleanup").unwrap();
                if response_pending {
                    client
                        .set_read_timeout(Some(Duration::from_secs(4)))
                        .unwrap();
                    if stalled {
                        // Both the ordinary and failed-END envelopes can fill
                        // the socket after worker cleanup. STOP must still join
                        // this slot without another byte read by the client.
                        let prefix = read_exact_or_crash(&mut client, 4).unwrap();
                        assert_eq!(
                            prefix,
                            if phase == 17 {
                                &UNCONFIRMED_RESPONSE[..4]
                            } else {
                                &[0; 4]
                            }
                        );
                        request_stop(&socket).unwrap();
                        settled_rx
                            .recv_timeout(Duration::from_secs(4))
                            .expect("stalled one-shot response blocked STOP");
                        assert_eq!(server.join().unwrap().unwrap(), 0);
                        continue;
                    }
                    if phase == 17 {
                        let error = decode_output(&mut client).unwrap_err();
                        let retained = error.completion_failure().unwrap();
                        assert_eq!(retained.diagnostic().exit_code(), 23);
                        assert_eq!(retained.diagnostic().stdout(), b"body-report-v1");
                        assert_eq!(retained.diagnostic().stderr(), b"visible diagnostic v1");
                        assert!(!retained.end_cause().is_empty());
                        let pids = std::fs::read_to_string(dir.join("worker-pids")).unwrap();
                        let first = pids.lines().next().unwrap();
                        assert!(
                            !Path::new("/proc").join(first).exists(),
                            "diagnostic published before exact failed worker was reaped"
                        );
                    } else {
                        let output = decode_output(&mut client).unwrap();
                        assert_eq!(output.status.code(), Some(0));
                        assert_eq!(output.stdout, b"1");
                    }
                }
            }
            let started = Instant::now();
            drop(client);
            let output = execute_test_request(&socket, &binding.epoch, &dir, &argv).unwrap();
            let retained_count = output.stdout;
            request_stop(&socket).unwrap();
            settled_rx
                .recv_timeout(Duration::from_secs(4))
                .expect("daemon did not stop");
            assert_eq!(server.join().unwrap().unwrap(), 0);
            assert!(
                response_pending,
                "one-shot response was visible before END_ACK: {observed:?}"
            );
            assert_eq!(
                retained_count,
                if cancel || phase == 17 { b"1" } else { b"2" }
            );
            let pids = std::fs::read_to_string(dir.join("worker-pids")).unwrap();
            assert_eq!(
                pids.lines().count(),
                if cancel || phase == 17 { 2 } else { 1 },
                "failed/abandoned END reused or replayed into the old worker"
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "early disconnect waited for the 10s deadline"
            );
        }
    }

    fn control_ack_recovery_cases(recovery: ControlRecovery) {
        let scratch = tempfile::tempdir().unwrap();
        let fixture = compile_control_ack_worker(scratch.path());

        for operation in [
            WorkerOperation::BeginTransaction,
            WorkerOperation::Request,
            WorkerOperation::EndTransaction,
        ] {
            let dir = scratch.path().join(format!("{operation:?}"));
            std::fs::create_dir(&dir).unwrap();
            let worker_bin = dir.join("worker");
            std::fs::copy(&fixture, &worker_bin).unwrap();
            let phase = match operation {
                WorkerOperation::BeginTransaction => TRANSACTION_REQUEST,
                WorkerOperation::EndTransaction => TRANSACTION_END,
                WorkerOperation::Request => 18,
            };
            std::fs::write(dir.join("phase"), [phase]).unwrap();
            let socket = dir.join("daemon.sock");
            let prepared = PreparedWorker::for_test(worker_bin).unwrap();
            let config = DaemonConfig {
                allowances: crate::CompilerJobAllowances::default(),
                socket: socket.clone(),
                rotate_after: None,
                rss_ceiling_mb: None,
                request_deadline_secs: std::num::NonZeroU64::new(match recovery {
                    ControlRecovery::Cancel => 20,
                    _ => 1,
                }),
                watch_stamp: None,
                persistent: true,
                run_id: None,
                log_path: None,
                workers: Some(1),
            };
            let (settled_tx, settled_rx) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let result = crate::daemon::serve(&config, None, || Ok(prepared));
                settled_tx.send(()).unwrap();
                result
            });
            let ready_deadline = Instant::now() + Duration::from_secs(10);
            let binding = loop {
                if let Ok(binding) = preflight(&socket) {
                    break binding;
                }
                assert!(Instant::now() < ready_deadline);
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test fixture: await owned daemon startup"
                )]
                std::thread::sleep(Duration::from_millis(10));
            };
            let mut legacy = UnixStream::connect(&socket).unwrap();
            legacy
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            legacy.write_all(b"TPDTR006").unwrap();
            let mut refused = [0];
            assert_eq!(
                legacy.read(&mut refused).unwrap(),
                0,
                "old transaction grammar must close before acceptance"
            );
            drop(legacy);
            let cancellation = crate::CompilerTransactionCancellation::new();
            let mut transaction =
                begin_transaction_with_cancellation(&socket, &binding.epoch, Some(&cancellation))
                    .unwrap();
            let argv = vec![OsString::from("Expr.hs")];
            if matches!(operation, WorkerOperation::EndTransaction) {
                let output =
                    execute_test_transaction_request(&mut transaction, &dir, &argv).unwrap();
                assert_eq!(output.status.code(), Some(0));
            }
            let client_dir = dir.clone();
            let client_argv = argv.clone();
            let (client_settled_tx, client_settled_rx) = std::sync::mpsc::channel();
            let client = std::thread::spawn(move || {
                let result = match operation {
                    WorkerOperation::BeginTransaction | WorkerOperation::Request => {
                        let action = execute_test_transaction_request(
                            &mut transaction,
                            &client_dir,
                            &client_argv,
                        )
                        .map(|_| ());
                        (action, end_transaction(&mut transaction))
                    }
                    WorkerOperation::EndTransaction => (Ok(()), end_transaction(&mut transaction)),
                };
                client_settled_tx.send(()).unwrap();
                result
            });
            while !dir.join("stalled").exists() {
                assert!(
                    Instant::now() < ready_deadline,
                    "worker never stalled at {operation:?}"
                );
                #[allow(
                    clippy::disallowed_methods,
                    reason = "test fixture: await fake worker control phase"
                )]
                std::thread::sleep(Duration::from_millis(10));
            }
            let started = Instant::now();
            match recovery {
                ControlRecovery::Deadline => {}
                ControlRecovery::Cancel => cancellation.cancel(),
                ControlRecovery::Stop => {
                    request_stop(&socket).unwrap();
                    assert!(
                        started.elapsed() < Duration::from_secs(1),
                        "STOP waited on control acknowledgement"
                    );
                }
            }
            client_settled_rx
                .recv_timeout(Duration::from_secs(4))
                .expect("control operation did not settle");
            let (action, close) = client.join().unwrap();
            if !matches!(operation, WorkerOperation::EndTransaction) {
                let error = action.unwrap_err();
                assert!(error.was_accepted(), "{error}");
                assert!(!error.permits_rebind(), "{error}");
            }
            let DaemonClose::Retired(retirement) =
                close.expect("exact worker retirement must be reported on the original connection")
            else {
                panic!("failed/cancelled control work cannot become clean END");
            };
            assert!(matches!(
                retirement.worker,
                crate::CompilerWorkerRetirement::Reaped(_)
            ));
            let pids = std::fs::read_to_string(dir.join("worker-pids")).unwrap();
            let first = pids.lines().next().unwrap();
            assert!(
                !Path::new("/proc").join(first).exists(),
                "retirement receipt preceded exact worker reap"
            );
            if !matches!(recovery, ControlRecovery::Stop) {
                let next = preflight(&socket).unwrap();
                assert_eq!(next.epoch, binding.epoch);
                let output = execute_test_request(&socket, &binding.epoch, &dir, &argv).unwrap();
                assert_eq!(output.status.code(), Some(0));
                if matches!(recovery, ControlRecovery::Cancel) {
                    assert!(
                        started.elapsed() < Duration::from_secs(2),
                        "worker replacement waited for the 20s deadline"
                    );
                }
                request_stop(&socket).unwrap();
            }
            settled_rx
                .recv_timeout(Duration::from_secs(4))
                .expect("STOP did not drain the worker");
            assert_eq!(server.join().unwrap().unwrap(), 0);
            if matches!(recovery, ControlRecovery::Stop) {
                let launched = fs::read_to_string(dir.join("worker-pids")).unwrap();
                assert_eq!(
                    launched.lines().count(),
                    1,
                    "replacement after STOP: {launched}"
                );
            }
        }
    }

    #[test]
    fn worker_control_ack_deadlines_replace_hung_workers() {
        control_ack_recovery_cases(ControlRecovery::Deadline);
    }

    #[test]
    fn worker_control_ack_cancellation_replaces_hung_workers() {
        control_ack_recovery_cases(ControlRecovery::Cancel);
    }

    #[test]
    fn worker_control_ack_stop_drains_at_deadline() {
        control_ack_recovery_cases(ControlRecovery::Stop);
    }

    #[test]
    fn hung_worker_request_is_killed_at_the_deadline_and_the_next_request_uses_a_fresh_worker() {
        // A fake worker, playing the resident GHC worker's stdin/stdout
        // protocol directly (no real GHC): it acks `begin_transaction`
        // (a single `\x01` byte in, a single `\x01` byte back) and then,
        // on its first invocation only, never answers the request that
        // follows — exactly the "GHC worker that never replies" case the
        // request deadline exists for. A sentinel file makes its second
        // invocation (the daemon's replacement worker, spawned after the
        // deadline kills the first) answer immediately instead, so the
        // test can observe the daemon serving a subsequent request from a
        // fresh worker rather than staying wedged. `PreparedWorker::command`
        // execs the selected binary via `/proc/self/fd/N`, which only
        // resolves for a real ELF (a shebang script's interpreter re-opens
        // the path in its own, unrelated fd table) — so the fake worker is
        // a tiny Rust program, compiled once here with `rustc`.
        let dir = std::env::temp_dir().join(format!("tp-request-deadline-{}", std::process::id()));
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let sentinel = dir.join("spawned-once");
        let argv = vec![OsString::from("Expr.hs")];
        // The daemon normalizes the client's raw argv into the worker's own
        // typed wire form before it ever reaches the worker's stdin; the
        // fake worker's second invocation must drain exactly that many
        // bytes (never reading the frames' contents) so it neither blocks
        // on a partial read nor races its own exit against the daemon's
        // write.
        let payload_len = encode_request(&dir, &test_request(&argv)).len();
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            format!(
                r#"
use std::io::{{Read, Write}};

fn main() {{
    let sentinel = std::path::Path::new(r"{sentinel}");
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut one = [0u8; 1];

    if !sentinel.exists() {{
        std::fs::write(sentinel, b"").unwrap();
        stdin.read_exact(&mut one).unwrap(); // begin_transaction
        stdout.write_all(&[1]).unwrap();
        stdout.flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3600));
        return;
    }}

    if stdin.read(&mut one).unwrap() == 0 {{ return; }}
    assert_eq!(one, [1]); // begin_transaction
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();

    stdin.read_exact(&mut one).unwrap(); // request prefix
    let mut payload = vec![0u8; {payload_len}];
    stdin.read_exact(&mut payload).unwrap();
    stdout.write_all(&[0u8; 12]).unwrap(); // code=0, empty stdout/stderr frames
    stdout.flush().unwrap();

    stdin.read_exact(&mut one).unwrap(); // end_transaction
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();
    assert_eq!(stdin.read(&mut one).unwrap(), 0); // resident until owner shutdown
}}
"#,
                sentinel = sentinel.display(),
                payload_len = payload_len,
            ),
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");

        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(1),
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            // Pin one worker slot: this test relies on the single fake
            // worker's sentinel-file trick to deterministically hang on its
            // first invocation and answer on its second.
            workers: Some(1),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };

        let trace = CapturedWriter::default();
        let dispatch = tracing::Dispatch::new(tracing_subscriber(
            CapturedWriter::default(),
            CapturedWriter::default(),
            trace.clone(),
            tracing_subscriber::EnvFilter::new("debug"),
        ));
        let started = Instant::now();
        let error = tracing::dispatcher::with_default(&dispatch, || {
            execute_test_request(&socket, &binding.epoch, &dir, &argv)
        })
        .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the deadline did not bound the hung request: {:?}",
            started.elapsed()
        );
        assert!(error.was_accepted(), "{error}");

        // The daemon is still alive under the same boot epoch: the deadline
        // replaced the dead worker in place instead of the daemon exiting.
        let next = preflight(&socket).unwrap();
        assert_eq!(next.epoch, binding.epoch);

        // The replacement worker (second script invocation) serves the next
        // request normally.
        let output = tracing::dispatcher::with_default(&dispatch, || {
            execute_test_request(&socket, &binding.epoch, &dir, &argv)
        })
        .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let events: Vec<serde_json::Value> = trace
            .text()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let identified: Vec<_> = events
            .iter()
            .filter(|row| row["fields"]["message"] == "compiler request identified")
            .collect();
        assert_eq!(identified.len(), 2);
        assert_ne!(
            identified[0]["fields"]["admission_id"],
            identified[1]["fields"]["admission_id"]
        );
        assert_eq!(
            identified[0]["fields"]["compile_request"],
            identified[1]["fields"]["compile_request"]
        );
        for row in identified {
            assert_eq!(row["fields"]["request_ordinal"], 1);
            assert_eq!(row["fields"]["daemon_epoch"], hex(&binding.epoch));
        }

        std::fs::write(&stamp, b"changed").unwrap();
        assert!(preflight(&socket).is_err());
        assert_eq!(server.join().unwrap().unwrap(), 0);
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn one_worker_keeps_control_responsive_and_bounds_pending_admission() {
        let dir = std::env::temp_dir().join(format!("tp-control-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let started = dir.join("started");
        let release = dir.join("release");
        let second_started = dir.join("second-started");
        let argv = vec![OsString::from("Expr.hs")];
        let payload_len = encode_request(&dir, &test_request(&argv)).len();
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            format!(
                r#"
use std::io::{{Read, Write}};
fn main() {{
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut one = [0u8; 1];
    let mut requests = 0;
    while stdin.read_exact(&mut one).is_ok() {{
        stdout.write_all(&[1]).unwrap();
        stdout.flush().unwrap();
        stdin.read_exact(&mut one).unwrap();
        let mut payload = vec![0; {payload_len}];
        stdin.read_exact(&mut payload).unwrap();
        requests += 1;
        if requests == 1 {{
            std::fs::write(r"{started}", b"").unwrap();
            while !std::path::Path::new(r"{release}").exists() {{
                std::thread::sleep(std::time::Duration::from_millis(5));
            }}
        }} else {{
            std::fs::write(r"{second_started}", b"").unwrap();
        }}
        stdout.write_all(&[0u8; 12]).unwrap();
        stdout.flush().unwrap();
        stdin.read_exact(&mut one).unwrap();
        stdout.write_all(&[1]).unwrap();
        stdout.flush().unwrap();
    }}
}}
"#,
                payload_len = payload_len,
                started = started.display(),
                release = release.display(),
                second_started = second_started.display(),
            ),
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary"
        )]
        let rustc = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(rustc.success());
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(10),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let server = std::thread::spawn(move || serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test polls a fake daemon startup sentinel"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        let first_socket = socket.clone();
        let first_dir = dir.clone();
        let first_epoch = binding.epoch;
        let first_argv = argv.clone();
        let first = std::thread::spawn(move || {
            execute_test_request(&first_socket, &first_epoch, &first_dir, &first_argv)
        });
        while !started.exists() {
            assert!(Instant::now() < ready_deadline, "worker did not start");
            #[allow(
                clippy::disallowed_methods,
                reason = "test polls a fake worker barrier sentinel"
            )]
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut queued = UnixStream::connect(&socket).unwrap();
        queued.write_all(REQUEST).unwrap();
        queued.write_all(&binding.epoch).unwrap();
        queued
            .write_all(&encode_request(&dir, &test_request(&argv)))
            .unwrap();
        let mut decision = [0];
        queued.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [ACCEPTED]);

        let mut excess = UnixStream::connect(&socket).unwrap();
        excess.write_all(REQUEST).unwrap();
        excess.write_all(&binding.epoch).unwrap();
        excess
            .write_all(&encode_request(&dir, &test_request(&argv)))
            .unwrap();
        excess.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [BUSY]);
        drop(queued);

        let retrying = std::thread::spawn({
            let socket = socket.clone();
            let dir = dir.clone();
            let argv = argv.clone();
            let epoch = binding.epoch;
            move || execute_test_request(&socket, &epoch, &dir, &argv)
        });

        let control_started = Instant::now();
        assert_eq!(preflight(&socket).unwrap().epoch, binding.epoch);
        request_stop(&socket).unwrap();
        assert!(
            control_started.elapsed() < Duration::from_secs(1),
            "control messages waited on the held compile"
        );
        assert!(
            !release.exists(),
            "the compile was still held during control"
        );
        std::fs::write(&release, b"").unwrap();
        assert_eq!(first.join().unwrap().unwrap().status.code(), Some(0));
        assert_eq!(server.join().unwrap().unwrap(), 0);
        let refusal = retrying.join().unwrap().unwrap_err();
        assert!(refusal.is_not_accepted(), "{refusal}");
        assert!(!second_started.exists(), "disconnected queued job ran");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_drains_the_in_flight_request_then_exits_and_rejects_a_queued_client() {
        // A fake worker that acks `begin_transaction`, then on a request
        // touches a "started" sentinel before sleeping briefly and replying.
        // `STOP` sent during that sleep must let the accepted request finish.
        let dir = std::env::temp_dir().join(format!("tp-stop-drain-{}", std::process::id()));
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let started_sentinel = dir.join("started");
        let argv = vec![OsString::from("Expr.hs")];
        let payload_len = encode_request(&dir, &test_request(&argv)).len();
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            format!(
                r#"
use std::io::{{Read, Write}};

fn main() {{
    let started = std::path::Path::new(r"{started}");
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut one = [0u8; 1];

    if stdin.read(&mut one).unwrap() == 0 {{ return; }}
    assert_eq!(one, [1]); // begin_transaction
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();

    stdin.read_exact(&mut one).unwrap(); // request prefix
    let mut payload = vec![0u8; {payload_len}];
    stdin.read_exact(&mut payload).unwrap();

    std::fs::write(started, b"").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(800));

    stdout.write_all(&[0u8; 12]).unwrap(); // code=0, empty stdout/stderr frames
    stdout.flush().unwrap();

    stdin.read_exact(&mut one).unwrap(); // end_transaction
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();
    assert_eq!(stdin.read(&mut one).unwrap(), 0); // resident until owner shutdown
}}
"#,
                started = started_sentinel.display(),
                payload_len = payload_len,
            ),
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");

        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            // Pin one worker slot: this test dispatches the in-flight and
            // queued requests in a specific order relative to `STOP` and
            // relies on there being exactly one worker to serve them.
            workers: Some(1),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };

        // Submit the in-flight request from its own thread; it blocks on the
        // worker's sleep and is only expected to return once the worker
        // replies.
        let client_socket = socket.clone();
        let client_epoch = binding.epoch;
        let client_dir = dir.clone();
        let client_argv = argv.clone();
        let in_flight = std::thread::spawn(move || {
            execute_test_request(&client_socket, &client_epoch, &client_dir, &client_argv)
        });

        // Wait for the fake worker to confirm the daemon has dispatched the
        // request and the worker is blocked in `request_while_connected`.
        let dispatched_deadline = Instant::now() + Duration::from_secs(10);
        while !started_sentinel.exists() {
            assert!(
                Instant::now() < dispatched_deadline,
                "the in-flight request was never dispatched to the worker"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(5));
        }

        // Send `STOP` and then a second request. The stop path closes
        // admission while preserving the request already running.
        let mut stop_connection = UnixStream::connect(&socket).unwrap();
        stop_connection.write_all(STOP).unwrap();

        let queued = std::thread::spawn({
            let socket = socket.clone();
            let epoch = binding.epoch;
            let dir = dir.clone();
            move || execute_test_request(&socket, &epoch, &dir, &[OsString::from("Expr.hs")])
        });

        // The in-flight request completes successfully, unaffected by the
        // `STOP` queued behind it.
        let in_flight_result = in_flight.join().unwrap();
        assert!(
            matches!(&in_flight_result, Ok(output) if output.status.code() == Some(0)),
            "{in_flight_result:?}"
        );

        // `STOP` acks and the daemon exits normally.
        let mut ack = [0u8; 1];
        stop_connection.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [STOP_ACK]);
        assert_eq!(server.join().unwrap().unwrap(), 0);

        // The queued client, still waiting behind `STOP`, is drained with an
        // explicit rejection — known-unsubmitted, so it is safe to rebind
        // direct — rather than left to time out or observe a crash.
        let queued_result = queued.join().unwrap();
        let error = queued_result.unwrap_err();
        assert!(error.is_not_accepted(), "{error}");

        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Compile a fake worker (rustc, matching the style of the fixtures
    /// above) that acks `begin_transaction`, sleeps `sleep_ms` per request,
    /// and answers successfully. A `--workers 2`
    /// daemon spawns one of these per slot; two connections dispatched to
    /// two distinct slots therefore run this sleep concurrently in two
    /// separate OS processes.
    fn compile_sleepy_fake_worker(
        dir: &Path,
        argv: &[OsString],
        sleep_ms: u64,
    ) -> std::path::PathBuf {
        let payload_len = encode_request(dir, &test_request(argv)).len();
        let started = dir.join("started");
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            format!(
                r#"
use std::io::{{Read, Write}};

fn main() {{
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut one = [0u8; 1];

    while stdin.read_exact(&mut one).is_ok() {{ // begin_transaction
        stdout.write_all(&[1]).unwrap();
        stdout.flush().unwrap();

        loop {{
        stdin.read_exact(&mut one).unwrap(); // request or end prefix
        if one[0] == 0 {{ break; }}
        let mut payload = vec![0u8; {payload_len}];
        stdin.read_exact(&mut payload).unwrap();
        std::fs::write(r"{started}", b"").unwrap();

        std::thread::sleep(std::time::Duration::from_millis({sleep_ms}));

        stdout.write_all(&[0u8; 12]).unwrap(); // code=0, empty stdout/stderr frames
        stdout.flush().unwrap();

        }}
        stdout.write_all(&[1]).unwrap();
        stdout.flush().unwrap();
    }}
}}
"#,
                payload_len = payload_len,
                sleep_ms = sleep_ms,
                started = started.display(),
            ),
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");
        worker_bin
    }

    #[test]
    fn ordinary_one_worker_retires_after_rotation() {
        let dir = std::env::temp_dir().join(format!("tp-ordinary-rotate-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let argv = vec![OsString::from("Expr.hs")];
        let worker_bin = compile_sleepy_fake_worker(&dir, &argv, 500);
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: Some(1),
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(10),
            watch_stamp: None,
            persistent: false,
            run_id: None,
            log_path: None,
            workers: Some(2),
        };
        let server = std::thread::spawn(move || serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test polls a fake daemon startup sentinel"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut first = UnixStream::connect(&socket).unwrap();
        first.write_all(REQUEST).unwrap();
        first.write_all(&binding.epoch).unwrap();
        first
            .write_all(&encode_request(&dir, &test_request(&argv)))
            .unwrap();
        let mut decision = [0];
        first.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [ACCEPTED]);
        assert_eq!(read_admission_id(&mut first).unwrap(), AdmissionId::FIRST);
        let mut excess = UnixStream::connect(&socket).unwrap();
        excess.write_all(REQUEST).unwrap();
        excess.write_all(&binding.epoch).unwrap();
        excess
            .write_all(&encode_request(&dir, &test_request(&argv)))
            .unwrap();
        excess.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [BUSY]);
        let output = decode_output(&mut first).unwrap();
        assert_eq!(output.status.code(), Some(0), "first request: {output:?}");
        assert_eq!(server.join().unwrap().unwrap(), 0);
        assert!(!socket.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn saturated_daemon_serves_callers_beyond_its_pending_slot() {
        let dir = std::env::temp_dir().join(format!("tp-busy-retry-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let argv = vec![OsString::from("Expr.hs")];
        let worker_bin = compile_sleepy_fake_worker(&dir, &argv, 250);
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(10),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let server = std::thread::spawn(move || serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(clippy::disallowed_methods, reason = "test polls fake daemon startup")]
            std::thread::sleep(Duration::from_millis(10));
        };
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(5));
        let clients: Vec<_> = (0..4)
            .map(|index| {
                let socket = socket.clone();
                let dir = dir.clone();
                let argv = argv.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                let epoch = binding.epoch;
                std::thread::spawn(move || {
                    barrier.wait();
                    if index == 0 {
                        let mut stream = begin_transaction(&socket, &epoch)?;
                        let output = execute_test_transaction_request(&mut stream, &dir, &argv)?;
                        end_transaction(&mut stream)?;
                        Ok(output)
                    } else {
                        execute_test_request(&socket, &epoch, &dir, &argv)
                    }
                })
            })
            .collect();
        barrier.wait();
        let control_started = Instant::now();
        assert_eq!(preflight(&socket).unwrap().epoch, binding.epoch);
        assert!(control_started.elapsed() < Duration::from_secs(1));
        for client in clients {
            assert_eq!(client.join().unwrap().unwrap().status.code(), Some(0));
        }
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cancelling_a_busy_transaction_stops_waiting_without_admission() {
        let dir = std::env::temp_dir().join(format!("tp-busy-cancel-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let argv = vec![OsString::from("Expr.hs")];
        let worker_bin = compile_sleepy_fake_worker(&dir, &argv, 800);
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(10),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
        };
        let server = std::thread::spawn(move || serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(clippy::disallowed_methods, reason = "test polls fake daemon startup")]
            std::thread::sleep(Duration::from_millis(10));
        };
        let first = std::thread::spawn({
            let socket = socket.clone();
            let dir = dir.clone();
            let argv = argv.clone();
            let epoch = binding.epoch;
            move || execute_test_request(&socket, &epoch, &dir, &argv)
        });
        while !dir.join("started").exists() {
            assert!(Instant::now() < deadline, "worker did not start");
            #[allow(clippy::disallowed_methods, reason = "test polls fake worker sentinel")]
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut queued = UnixStream::connect(&socket).unwrap();
        queued.write_all(REQUEST).unwrap();
        queued.write_all(&binding.epoch).unwrap();
        queued
            .write_all(&encode_request(&dir, &test_request(&argv)))
            .unwrap();
        let mut decision = [0];
        queued.read_exact(&mut decision).unwrap();
        assert_eq!(decision, [ACCEPTED]);

        let cancellation = crate::CompilerTransactionCancellation::new();
        let waiting = std::thread::spawn({
            let socket = socket.clone();
            let cancellation = cancellation.clone();
            let epoch = binding.epoch;
            move || begin_transaction_with_cancellation(&socket, &epoch, Some(&cancellation))
        });
        #[allow(
            clippy::disallowed_methods,
            reason = "test lets the waiting client receive Busy"
        )]
        std::thread::sleep(Duration::from_millis(50));
        cancellation.cancel();
        let result = waiting.join().unwrap();
        assert!(
            matches!(result, Err(DaemonError::CancelledBeforeSubmission)),
            "{result:?}"
        );
        drop(queued);
        assert_eq!(first.join().unwrap().unwrap().status.code(), Some(0));
        assert_eq!(preflight(&socket).unwrap().epoch, binding.epoch);
        request_stop(&socket).unwrap();
        assert_eq!(server.join().unwrap().unwrap(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn idle_affinity_falls_back_and_queued_rotation_reports_actual_instance() {
        struct OwnedServer {
            socket: PathBuf,
            thread: Option<std::thread::JoinHandle<Result<u8, FrontendError>>>,
        }
        impl Drop for OwnedServer {
            fn drop(&mut self) {
                if let Some(thread) = self.thread.take() {
                    request_stop(&self.socket).unwrap();
                    assert_eq!(thread.join().unwrap().unwrap(), 0);
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let argv = vec![OsString::from("Expr.hs")];
        let worker_bin = compile_sleepy_fake_worker(dir.path(), &argv, 0);
        for rotate in [false, true] {
            let socket = dir.path().join(if rotate {
                "rotation.sock"
            } else {
                "affinity.sock"
            });
            let prepared = PreparedWorker::for_test(worker_bin.clone()).unwrap();
            let config = DaemonConfig {
                allowances: crate::CompilerJobAllowances {
                    foreground: std::num::NonZeroU32::new(1),
                    preparation: std::num::NonZeroU32::new(1),
                    ..Default::default()
                },
                socket: socket.clone(),
                rotate_after: rotate.then_some(1),
                rss_ceiling_mb: None,
                request_deadline_secs: std::num::NonZeroU64::new(10),
                watch_stamp: None,
                persistent: true,
                run_id: Some("actual-worker-affinity".into()),
                log_path: None,
                workers: Some(2),
            };
            let trace = CapturedWriter::default();
            let subscriber = tracing_subscriber(
                CapturedWriter::default(),
                CapturedWriter::default(),
                trace.clone(),
                tracing_subscriber::EnvFilter::new("info"),
            );
            let server = std::thread::spawn(move || {
                tracing::subscriber::with_default(subscriber, || {
                    serve(&config, None, || Ok(prepared))
                })
            });
            let _server = OwnedServer {
                socket: socket.clone(),
                thread: Some(server),
            };
            let ready_deadline = Instant::now() + Duration::from_secs(10);
            let binding = loop {
                if let Ok(binding) = preflight(&socket) {
                    break binding;
                }
                assert!(Instant::now() < ready_deadline, "daemon readiness deadline");
                #[allow(
                    clippy::disallowed_methods,
                    reason = "bounded test-owned daemon readiness polling"
                )]
                std::thread::sleep(Duration::from_millis(5));
            };
            let mut first = begin_transaction(&socket, &binding.epoch).unwrap();
            assert!(
                first.worker_location().is_none(),
                "acceptance does not invent an executing instance"
            );
            assert!(
                execute_test_transaction_request(&mut first, dir.path(), &argv)
                    .unwrap()
                    .status
                    .success()
            );
            let first_location = first.worker_location().unwrap().clone();
            let mut spill = begin_transaction(&socket, &binding.epoch).unwrap();
            assert!(
                execute_test_transaction_request(&mut spill, dir.path(), &argv)
                    .unwrap()
                    .status
                    .success()
            );
            let spill_location = spill.worker_location().unwrap().clone();
            assert_eq!((first_location.slot(), spill_location.slot()), (0, 1));
            let mut queued = begin_transaction_for_workload_with_hint(
                &socket,
                &binding.epoch,
                CompileWorkload::Foreground,
                None,
                Some(&spill_location),
                IO_TIMEOUT,
            )
            .unwrap();
            let accepted = queued.admission_id;
            assert!(queued.worker_location().is_none());
            end_transaction(&mut first).unwrap();
            trace.await_release(&binding.epoch, first.admission_id);
            // Slot 0 is now idle. The previously accepted job still belongs
            // to the hinted slot and retains its original CPU grant.
            queued.stream.set_nonblocking(true).unwrap();
            assert_eq!(
                queued.stream.read(&mut [0]).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            queued.stream.set_nonblocking(false).unwrap();
            end_transaction(&mut spill).unwrap();
            trace.await_release(&binding.epoch, spill.admission_id);
            assert!(
                execute_test_transaction_request(&mut queued, dir.path(), &argv)
                    .unwrap()
                    .status
                    .success()
            );
            assert_eq!(queued.admission_id, accepted);
            let actual = queued.worker_location().unwrap();
            assert_eq!(actual.slot(), spill_location.slot());
            assert_eq!(
                actual.instance() != spill_location.instance(),
                rotate,
                "queued execution reports the instance that actually started"
            );
            end_transaction(&mut queued).unwrap();
            trace.await_release(&binding.epoch, queued.admission_id);
            if rotate {
                let mut stale = begin_transaction_for_workload_with_hint(
                    &socket,
                    &binding.epoch,
                    CompileWorkload::Foreground,
                    None,
                    Some(&spill_location),
                    IO_TIMEOUT,
                )
                .unwrap();
                assert!(
                    execute_test_transaction_request(&mut stale, dir.path(), &argv)
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(
                    stale.worker_location().unwrap().slot(),
                    0,
                    "a rotated hint immediately falls back to ordinary admission"
                );
                end_transaction(&mut stale).unwrap();
            } else {
                let mut preferred = begin_transaction_for_workload_with_hint(
                    &socket,
                    &binding.epoch,
                    CompileWorkload::Foreground,
                    None,
                    Some(&spill_location),
                    IO_TIMEOUT,
                )
                .unwrap();
                assert!(
                    execute_test_transaction_request(&mut preferred, dir.path(), &argv)
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(
                    preferred.worker_location(),
                    Some(&spill_location),
                    "the same eligible idle worker wins over the foreground default"
                );
                let mut fallback = begin_transaction_for_workload_with_hint(
                    &socket,
                    &binding.epoch,
                    CompileWorkload::Foreground,
                    None,
                    Some(&spill_location),
                    IO_TIMEOUT,
                )
                .unwrap();
                assert!(
                    execute_test_transaction_request(&mut fallback, dir.path(), &argv)
                        .unwrap()
                        .status
                        .success()
                );
                assert_eq!(
                    fallback.worker_location(),
                    Some(&first_location),
                    "a busy hint does not wait for its preferred instance"
                );
                end_transaction(&mut fallback).unwrap();
                end_transaction(&mut preferred).unwrap();
            }
        }
    }

    /// Characterize the accepted connection's lease independently of compiler
    /// activity. The ready-worker FIFO comparison is a proposed policy, not the
    /// daemon's current contract.
    #[test]
    fn completed_transaction_host_barrier_exposes_fixed_slot_overtaking_and_cancel_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let argv = vec![OsString::from("Expr.hs")];
        let worker_bin = compile_sleepy_fake_worker(dir.path(), &argv, 0);
        for cancel_pending in [false, true] {
            let socket = dir.path().join(if cancel_pending {
                "cancel.sock"
            } else {
                "close.sock"
            });
            let prepared = PreparedWorker::for_test(worker_bin.clone()).unwrap();
            let config = DaemonConfig {
                allowances: crate::CompilerJobAllowances {
                    foreground: std::num::NonZeroU32::new(1),
                    preparation: std::num::NonZeroU32::new(1),
                    ..Default::default()
                },
                socket: socket.clone(),
                rotate_after: None,
                rss_ceiling_mb: None,
                request_deadline_secs: std::num::NonZeroU64::new(10),
                watch_stamp: None,
                persistent: true,
                run_id: Some("queue-host-barrier".into()),
                log_path: None,
                workers: Some(2),
            };
            let trace = CapturedWriter::default();
            let subscriber = tracing_subscriber(
                CapturedWriter::default(),
                CapturedWriter::default(),
                trace.clone(),
                tracing_subscriber::EnvFilter::new("info"),
            );
            let server = std::thread::spawn(move || {
                tracing::subscriber::with_default(subscriber, || {
                    serve(&config, None, || Ok(prepared))
                })
            });
            struct OwnedServer {
                socket: std::path::PathBuf,
                thread: Option<std::thread::JoinHandle<Result<u8, FrontendError>>>,
            }
            impl Drop for OwnedServer {
                fn drop(&mut self) {
                    request_stop(&self.socket).unwrap();
                    assert_eq!(self.thread.take().unwrap().join().unwrap().unwrap(), 0);
                }
            }
            // Declared before connections so unwind drops their leases first.
            let _server = OwnedServer {
                socket: socket.clone(),
                thread: Some(server),
            };
            let ready_deadline = Instant::now() + Duration::from_secs(10);
            let binding = loop {
                if let Ok(binding) = preflight(&socket) {
                    break binding;
                }
                assert!(Instant::now() < ready_deadline, "daemon readiness deadline");
                #[allow(
                    clippy::disallowed_methods,
                    reason = "bounded test-owned daemon readiness polling"
                )]
                std::thread::sleep(Duration::from_millis(5));
            };
            let mut host = begin_transaction(&socket, &binding.epoch).unwrap();
            let host_reply =
                execute_test_transaction_request(&mut host, dir.path(), &argv).unwrap();
            assert!(host_reply.status.success());
            let mut spill = begin_transaction(&socket, &binding.epoch).unwrap();
            assert!(
                execute_test_transaction_request(&mut spill, dir.path(), &argv)
                    .unwrap()
                    .status
                    .success()
            );
            let mut pending = begin_transaction(&socket, &binding.epoch).unwrap();
            let oldest = pending.admission_id.get();
            // Accepted on slot 0, but no physical request can execute there
            // until the completed predecessor sends END after its host work.
            let pending_control = pending.stream.try_clone().unwrap();
            let pending_directory = dir.path().to_owned();
            let pending_argv = argv.clone();
            let pending_request = std::thread::spawn(move || {
                let response = execute_test_transaction_request(
                    &mut pending,
                    &pending_directory,
                    &pending_argv,
                );
                let close = end_transaction(&mut pending);
                (response, close)
            });
            end_transaction(&mut spill).unwrap();
            drop(spill);
            let mut newer = Vec::new();
            for _ in 0..4 {
                let mut transaction = begin_transaction(&socket, &binding.epoch).unwrap();
                newer.push(transaction.admission_id.get());
                assert!(
                    execute_test_transaction_request(&mut transaction, dir.path(), &argv)
                        .unwrap()
                        .status
                        .success()
                );
                end_transaction(&mut transaction).unwrap();
            }
            let rows: Vec<serde_json::Value> = trace
                .text()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            let reserved = rows
                .iter()
                .find(|row| {
                    row["fields"]["message"] == "compiler resources reserved"
                        && row["fields"]["admission_id"] == oldest
                })
                .unwrap();
            assert_eq!(reserved["fields"]["worker_slot"], 0);
            let dequeued: Vec<_> = rows
                .iter()
                .filter(|row| row["fields"]["message"] == "compiler job dequeued")
                .map(|row| row["fields"]["admission_id"].as_u64().unwrap())
                .collect();
            assert!(!dequeued.contains(&oldest));
            assert!(newer.iter().all(|admission| dequeued.contains(admission)));
            // Independent oldest-ready countermodel: no actor affinity has
            // been declared, so the oldest accepted foreground connection
            // would take the first worker released by `spill`.
            let fifo_first = std::iter::once(oldest)
                .chain(newer.iter().copied())
                .min()
                .unwrap();
            assert_eq!(fifo_first, oldest);
            assert_ne!(fifo_first, newer[0]);
            if cancel_pending {
                pending_control.shutdown(std::net::Shutdown::Both).unwrap();
                end_transaction(&mut host).unwrap();
                let (response, close) = pending_request.join().unwrap();
                assert!(response.is_err());
                assert!(close.is_err());
            } else {
                end_transaction(&mut host).unwrap();
                let (response, close) = pending_request.join().unwrap();
                assert!(response.unwrap().status.success());
                assert!(matches!(close.unwrap(), DaemonClose::Clean(_)));
            }
            drop(pending_control);
            // END neither replaces a completed body nor changes the epoch.
            assert!(host_reply.status.success());
            assert_eq!(preflight(&socket).unwrap().epoch, binding.epoch);
            drop(host);
            drop(_server);
            let rows: Vec<serde_json::Value> = trace
                .text()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            let served = rows
                .iter()
                .filter(|row| {
                    row["fields"]["message"] == "compiler request started"
                        && row["span"]["admission_id"] == oldest
                })
                .count();
            assert_eq!(
                served,
                usize::from(!cancel_pending),
                "cancelled pending work must not execute"
            );
            assert_eq!(
                rows.iter()
                    .filter(|row| row["fields"]["phase"] == "compiler_capacity_release"
                        && row["fields"]["admission_id"] == oldest)
                    .count(),
                1
            );
            if let Some(root) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
                std::fs::write(
                    std::path::Path::new(&root).join(if cancel_pending {
                        "queue-cancel.jsonl"
                    } else {
                        "queue-close.jsonl"
                    }),
                    trace.text(),
                )
                .unwrap();
            }
        }
    }

    /// Two clients, two worker slots: each request is served by its own OS
    /// process, so the combined wall time for both is close to one sleep,
    /// not two — the daemon-wide serialization the redesign removes.
    #[test]
    fn two_requests_with_two_workers_are_served_in_parallel() {
        let dir = std::env::temp_dir().join(format!("tp-parallel-{}", std::process::id()));
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let argv = vec![OsString::from("Expr.hs")];
        const SLEEP_MS: u64 = 600;
        let worker_bin = compile_sleepy_fake_worker(&dir, &argv, SLEEP_MS);

        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(2),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };

        let started = Instant::now();
        let clients: Vec<_> = (0..2)
            .map(|_| {
                let socket = socket.clone();
                let epoch = binding.epoch;
                let dir = dir.clone();
                let argv = argv.clone();
                std::thread::spawn(move || execute_test_request(&socket, &epoch, &dir, &argv))
            })
            .collect();
        for client in clients {
            let output = client.join().unwrap().unwrap();
            assert_eq!(output.status.code(), Some(0));
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(SLEEP_MS * 3 / 2),
            "two concurrent requests on two worker slots took {elapsed:?}, \
             close to twice the {SLEEP_MS}ms sleep — they were not served in parallel"
        );

        assert!(request_stop(&socket).is_ok());
        assert_eq!(server.join().unwrap().unwrap(), 0);
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Idle slots must not replay a real request's source or compile-time IO.
    #[test]
    fn idle_pooled_slots_do_not_repeat_requests_or_mutate_outputs() {
        let dir = std::env::temp_dir().join(format!("tp-idle-pool-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            r#"
use std::io::{Read, Write};
fn read_u32(input: &mut impl Read) -> u32 {
    let mut bytes = [0u8; 4];
    input.read_exact(&mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}
fn read_frame(input: &mut impl Read) -> Vec<u8> {
    let length = read_u32(input) as usize;
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes).unwrap();
    bytes
}
fn main() {
    let mut input = std::io::stdin();
    let mut output = std::io::stdout();
    loop {
        let mut command = [0u8; 1];
        if input.read_exact(&mut command).is_err() { break; }
        output.write_all(&[1]).unwrap();
        output.flush().unwrap();
        input.read_exact(&mut command).unwrap();
        let cwd = std::path::PathBuf::from(String::from_utf8(read_frame(&mut input)).unwrap());
        let payload = read_frame(&mut input);
        assert!(payload.starts_with(b"TPREQ"));
        let log = cwd.join("dispatch.log");
        let mut dispatches = std::fs::read_to_string(&log).unwrap_or_default();
        dispatches.push_str(&format!("{}\n", std::process::id()));
        std::fs::write(&log, &dispatches).unwrap();
        let implicit_output = cwd.join("Expr_cbor");
        std::fs::create_dir_all(&implicit_output).unwrap();
        std::fs::write(implicit_output.join("result"), dispatches.lines().count().to_string()).unwrap();
        output.write_all(&[0u8; 12]).unwrap();
        output.flush().unwrap();
        input.read_exact(&mut command).unwrap();
        output.write_all(&[1]).unwrap();
        output.flush().unwrap();
    }
}
"#,
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compile its own worker"
        )]
        let built = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(built.success());
        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(2),
            watch_stamp: None,
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(2),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < ready_deadline);
            #[allow(
                clippy::disallowed_methods,
                reason = "test fixture: await own daemon startup"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        // No explicit output directory: compiler defaults also belong to the caller.
        let argv = vec![
            OsString::from("Expr.hs"),
            OsString::from("--target"),
            OsString::from("result"),
        ];
        let output = execute_test_request(&socket, &binding.epoch, &dir, &argv).unwrap();
        assert_eq!(output.status.code(), Some(0));
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: expose speculative idle dispatch"
        )]
        std::thread::sleep(Duration::from_secs(1));
        assert!(request_stop(&socket).is_ok());
        assert_eq!(server.join().unwrap().unwrap(), 0);
        let dispatches = std::fs::read_to_string(dir.join("dispatch.log")).unwrap();
        assert_eq!(
            dispatches.lines().count(),
            1,
            "idle worker repeated a request: {dispatches}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("Expr_cbor/result")).unwrap(),
            "1"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// STOP drains accepted requests across both worker slots.
    #[test]
    fn stop_with_two_workers_lets_both_in_flight_requests_finish() {
        let dir = std::env::temp_dir().join(format!("tp-stop-pool-{}", std::process::id()));
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let argv = vec![OsString::from("Expr.hs")];
        const SLEEP_MS: u64 = 500;
        let worker_bin = compile_sleepy_fake_worker(&dir, &argv, SLEEP_MS);

        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(2),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };

        // Both in-flight requests, on their own threads: each blocks on its
        // slot's sleep and is only expected to return once its worker
        // replies.
        let in_flight: Vec<_> = (0..2)
            .map(|_| {
                let socket = socket.clone();
                let epoch = binding.epoch;
                let dir = dir.clone();
                let argv = argv.clone();
                std::thread::spawn(move || execute_test_request(&socket, &epoch, &dir, &argv))
            })
            .collect();

        // Give both requests time to reach their worker slots before STOP is
        // sent — generous relative to the daemon's own local dispatch cost,
        // well short of the fake workers' own sleep.
        #[allow(
            clippy::disallowed_methods,
            reason = "test: bounded settle time before sending STOP, not a retry loop"
        )]
        std::thread::sleep(Duration::from_millis(100));

        let mut stop_connection = UnixStream::connect(&socket).unwrap();
        stop_connection.write_all(STOP).unwrap();

        // Both in-flight requests complete successfully, unaffected by the
        // `STOP` that arrived while they were still running.
        for client in in_flight {
            let output = client.join().unwrap().unwrap();
            assert_eq!(output.status.code(), Some(0));
        }

        let mut ack = [0u8; 1];
        stop_connection.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [STOP_ACK]);
        assert_eq!(server.join().unwrap().unwrap(), 0);

        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
    }

    /// One worker slot's hung request is killed at its own deadline without
    /// blocking the other slot: with two concurrent requests and exactly one
    /// hung worker process, one request finishes fast (its own slot was
    /// never touched by the other's hang) and the other is killed at the
    /// deadline — never serialized behind it.
    #[test]
    fn a_hung_worker_deadline_kill_does_not_block_the_other_slot() {
        let dir = std::env::temp_dir().join(format!("tp-deadline-pool-{}", std::process::id()));
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let sentinel = dir.join("hung-once");
        let argv = vec![OsString::from("Expr.hs")];
        let payload_len = encode_request(&dir, &test_request(&argv)).len();
        let source = dir.join("fake_worker.rs");
        std::fs::write(
            &source,
            format!(
                r#"
use std::io::{{Read, Write}};

fn main() {{
    let sentinel = std::path::Path::new(r"{sentinel}");
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut one = [0u8; 1];

    // Replacements, including idle ones, must acknowledge a clean shutdown.
    if stdin.read(&mut one).unwrap() == 0 {{ return; }}
    assert_eq!(one, [1]);
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();
    stdin.read_exact(&mut one).unwrap();
    assert_eq!(one, [1]);
    let mut payload = vec![0u8; {payload_len}];
    stdin.read_exact(&mut payload).unwrap();

    // Choose the first actual request, independent of worker boot order.
    let hang = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(sentinel)
        .is_ok();
    if hang {{
        std::thread::sleep(std::time::Duration::from_secs(3600));
        return;
    }}

    stdout.write_all(&[0u8; 12]).unwrap(); // code=0, empty stdout/stderr frames
    stdout.flush().unwrap();

    stdin.read_exact(&mut one).unwrap(); // end_transaction
    stdout.write_all(&[1]).unwrap();
    stdout.flush().unwrap();
    assert_eq!(stdin.read(&mut one).unwrap(), 0); // resident until owner shutdown
}}
"#,
                sentinel = sentinel.display(),
                payload_len = payload_len,
            ),
        )
        .unwrap();
        let worker_bin = dir.join("fake-worker");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = crate::process::command("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&worker_bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");

        let prepared = PreparedWorker::for_test(worker_bin).unwrap();
        let config = DaemonConfig {
            allowances: crate::CompilerJobAllowances::default(),
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: std::num::NonZeroU64::new(1),
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(2),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = preflight(&socket) {
                break binding;
            }
            assert!(
                Instant::now() < ready_deadline,
                "daemon did not become ready"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon/fake worker, not async code"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };

        let results: Vec<_> = (0..2)
            .map(|_| {
                let socket = socket.clone();
                let epoch = binding.epoch;
                let dir = dir.clone();
                let argv = argv.clone();
                std::thread::spawn(move || {
                    let started = Instant::now();
                    let result = execute_test_request(&socket, &epoch, &dir, &argv);
                    (started.elapsed(), result)
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|client| client.join().unwrap())
            .collect();

        let mut fast = None;
        let mut slow = None;
        for (elapsed, result) in results {
            if result.is_ok() {
                fast = Some((elapsed, result));
            } else {
                slow = Some((elapsed, result));
            }
        }
        let (fast_elapsed, fast_result) = fast.expect("the healthy slot's request must succeed");
        let (slow_elapsed, slow_result) =
            slow.expect("the hung slot's request must be killed at its deadline");

        assert_eq!(fast_result.unwrap().status.code(), Some(0));
        assert!(
            fast_elapsed < Duration::from_millis(800),
            "the healthy slot's request should not be delayed by the other \
             slot's hang: {fast_elapsed:?}"
        );

        let slow_error = slow_result.unwrap_err();
        assert!(slow_error.was_accepted(), "{slow_error}");
        assert!(
            (Duration::from_secs(1)..Duration::from_secs(8)).contains(&slow_elapsed),
            "the deadline did not bound the hung request: {slow_elapsed:?}"
        );

        assert!(request_stop(&socket).is_ok());
        assert_eq!(server.join().unwrap().unwrap(), 0);
        // best-effort: test cleanup of a temp path.
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn daemon_boot_epoch_contributes_to_endpoint_identity() {
        let a = crate::CompilerIdentity::daemon([3; 32], [2; 32], [4; 32]);
        let b = crate::CompilerIdentity::daemon([3; 32], [2; 32], [5; 32]);
        assert_eq!(a.producer_bytes(), b.producer_bytes());
        assert_ne!(a.as_bytes(), b.as_bytes());
    }
}
