//! Public process boundary for the Haskell compiler worker.
//!
//! What lives here:
//!
//! - [`resolve_bin`] — strict binary resolution: a SET-but-unreadable
//!   `$TIDEPOOL_EXTRACT` is a hard error, never a silent fall-through to
//!   `PATH`; an UNSET one falls back to the bare `tidepool-extract` name.
//! - [`ExtractCmd`] — construction and encoding of typed compiler requests.
//! - [`CompilerEndpoint`] — an opaque identity bound to the exact producer
//!   that will execute one request.
//! - CLI/daemon infrastructure and the process-global [`extract_spawn_count`].
//!
//! This is a small process-boundary leaf because proc-macro crates depend on
//! it. Its only non-std mechanism is BLAKE3, used to report strong immutable
//! producer identity. Parsing JSON diagnostics and CBOR output belongs to
//! callers; the content-addressed compile cache belongs to `tidepool-toolchain`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Exact argument used by the versioned extractor-role probe.
pub const EXTRACTOR_ROLE_PROBE_FLAG: &str = "--print-tidepool-role-v1";
/// Exact successful stdout response identifying the Rust CLI frontend.
pub const EXTRACTOR_FRONTEND_ROLE_RESPONSE: &[u8] = b"tidepool-extractor-role-v1 frontend\n";
/// Exact successful stdout response identifying the Haskell compiler worker.
pub const EXTRACTOR_WORKER_ROLE_RESPONSE: &[u8] = b"tidepool-extractor-role-v1 worker\n";

mod daemon;
pub use daemon::CompilerTraceProfile;
pub mod diagnostics;
mod endpoint;
pub mod exec_check;
pub mod frontend;
mod native_demand;
pub use native_demand::{
    NativeDemand, NativeDemandControl, NativeDemandOwner, NativeDemandResolver,
    NativeDemandSession, NativeReply,
};
mod package_source;
mod process;
/// Construct an extractor-chain child with the existing parent-death policy.
pub use process::command as compiler_process_command;
pub use process::CompilerProcessExit;
mod request;
mod resources;
mod service;
#[cfg(test)]
mod worker_test_inputs;
pub use endpoint::{
    compiler_host_checkpoint, reject_compiler_response, reject_compiler_response_with_cause,
    retain_compiler_input_directory, retain_compiler_input_file,
    settle_compiler_transaction_cancellable, settle_compiler_transaction_cancellable_for_workload,
    with_compiler_transaction, with_compiler_transaction_cancellable,
    with_compiler_transaction_cancellable_for_workload, with_compiler_transaction_for_workload,
    CompilerCloseDiagnostic, CompilerCloseKind, CompilerCloseReasonDiagnostic, CompilerEndpoint,
    CompilerFrontendCloseReport, CompilerIdentity, CompilerInputResources, CompilerIoCause,
    CompilerIoDiagnostic, CompilerPackageSourceAssociation, CompilerResponseFailure,
    CompilerResponseRejection, CompilerRetirementDiagnostic, CompilerScratchFailure,
    CompilerScratchRetirement, CompilerTermination, CompilerTransaction,
    CompilerTransactionCancellation, CompilerTransactionClose, CompilerTransactionCloseEvidence,
    CompilerTransactionCloseFailure, CompilerTransactionClosePhase, CompilerTransactionCloseReason,
    CompilerTransactionOrigin, CompilerTransactionOutcome, CompilerTransactionPublicationError,
    CompilerTransactionRetirement, CompilerTransactionSettled, CompilerWorkerDiagnostic,
    CompilerWorkerLocation, CompilerWorkerRetirement, DirectCompilerRetirement,
    HostAdmissionCancellation,
};
use exec_check::is_readable_executable_file;
pub use request::{
    CompileWorkload, EnsureExactInputsOutcome, ExactInputsAcquisition, ExactInputsRejection,
    ExactInputsRequest, ExtractRequest, InspectionNamespace, InspectionScope, PlannedCellSlot,
    ProtocolError, RequestMode as CompilerRequestMode, StructuredInspection, SymbolIdentity,
    WorldAcquisitionMiss, WorldCellEnvironment, WorldCellOperandRequest, WorldCellPlanRequest,
    WorldCellPrepareRequest, WorldCellRecipe, WorldNonRetentionReason, WorldQueryQuestion,
    WorldQueryRequest, WorldRealizationRef, WorldResidency,
};
pub use service::{
    read_owned_compiler_service_report, request_owned_compiler_service_stop,
    CompilerServiceRetirement, OwnedCompilerServiceReport,
};

/// Verify that `socket` is served by a compatible resident compiler daemon.
///
/// This performs the daemon protocol preflight rather than merely checking
/// that a Unix socket path exists. Composition roots use it to gate dependent
/// process startup without reproducing the compiler endpoint wire protocol.
/// Returns the daemon's identity, whose producer half is comparable with a
/// directly bound extractor's (see [`ExtractCmd::bind_direct`]).
pub fn preflight_compiler_daemon(socket: &Path) -> std::io::Result<CompilerIdentity> {
    daemon::preflight(socket)
        .map(|binding| binding.identity())
        .map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                format!("compiler daemon preflight failed: {error}"),
            )
        })
}

/// The bare binary name, used when `$TIDEPOOL_EXTRACT` is unset (resolved
/// through `PATH` by the OS at spawn time).
pub const DEFAULT_BIN: &str = "tidepool-extract";

/// Environment variable selecting a resident compiler daemon socket.
pub const DAEMON_SOCKET_ENV: &str = "TIDEPOOL_EXTRACT_DAEMON_SOCKET";
/// An explicitly owned campaign binds every request to this exact daemon identity.
pub const REQUIRED_DAEMON_ENDPOINT_ENV: &str = "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT";
const FRESH_OWNER_COORDINATES: &[&str] = &[
    "TIDEPOOL_OWNED_COMPILER_SERVICE",
    DAEMON_SOCKET_ENV,
    REQUIRED_DAEMON_ENDPOINT_ENV,
    "TIDEPOOL_EXTRACT_NO_DAEMON",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH",
];

/// Coordinates a fresh frontend owner must never inherit from another workload
/// or worker. Launchers remove these before starting the owner; the owner still
/// refuses them if a caller bypasses that preparation. This reset does not apply
/// to daemon-owned worker launches, which issue their own package boot values.
pub fn fresh_compiler_owner_environment_keys() -> impl Iterator<Item = &'static str> {
    FRESH_OWNER_COORDINATES
        .iter()
        .copied()
        .chain(package_source::worker_boot_environment_names())
}
/// Per-worker rotation ceiling for the production session's default single worker.
pub const SESSION_WORKER_RSS_CEILING_MB: u64 = 7 * 1024;

/// Transaction concurrency and per-request maxima within each resident worker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompilerJobAllowances {
    /// Concurrent transactions sharing one GHC process.
    pub lanes: Option<std::num::NonZeroU32>,
    pub foreground: Option<std::num::NonZeroU32>,
    pub preparation: Option<std::num::NonZeroU32>,
}

impl CompilerJobAllowances {
    fn lane_count(self) -> usize {
        self.lanes.map_or(1, |n| n.get() as usize)
    }
    fn foreground_limit(self) -> usize {
        self.foreground
            .map_or(daemon::DEFAULT_FOREGROUND_JOBS, |n| n.get() as usize)
    }
    fn preparation_limit(self) -> usize {
        self.preparation.map_or(4, |n| n.get() as usize)
    }

    /// The check command and resident service share the same width grammar.
    pub fn append_arguments(self, args: &mut Vec<OsString>) {
        for (flag, width) in [
            ("--lanes", self.lanes),
            ("--foreground-jobs", self.foreground),
            ("--preparation-jobs", self.preparation),
        ] {
            if let Some(width) = width {
                args.extend([OsString::from(flag), width.to_string().into()]);
            }
        }
    }
}

/// Shared persistent daemon command for production and isolated qualification.
/// Omitted allowances preserve daemon defaults independently of worker count.
pub fn persistent_daemon_arguments(
    socket: &Path,
    log: &Path,
    run_id: &str,
    workers: usize,
    rss_ceiling_mb: Option<u64>,
    allowances: CompilerJobAllowances,
) -> Vec<OsString> {
    let mut args = vec![
        "--daemon".into(),
        "--socket".into(),
        socket.as_os_str().to_owned(),
        "--persistent".into(),
        "--workers".into(),
        workers.to_string().into(),
    ];
    if let Some(ceiling) = rss_ceiling_mb {
        args.extend([
            OsString::from("--rss-ceiling-mb"),
            ceiling.to_string().into(),
        ]);
    }
    allowances.append_arguments(&mut args);
    args.extend([
        OsString::from("--run-id"),
        run_id.into(),
        OsString::from("--log-path"),
        log.as_os_str().to_owned(),
    ]);
    args
}

/// Start the frontend's persistent service owner without a finite workload.
/// The owner directory must be fresh; the selected socket and log are explicit.
pub fn owned_daemon_serve_arguments(
    owner: &Path,
    socket: &Path,
    log: &Path,
    run_id: &str,
    workers: usize,
    rss_ceiling_mb: Option<u64>,
    allowances: CompilerJobAllowances,
) -> Vec<OsString> {
    let mut args =
        persistent_daemon_arguments(socket, log, run_id, workers, rss_ceiling_mb, allowances);
    args[0] = "--owned-daemon-serve".into();
    args.insert(1, owner.as_os_str().to_owned());
    args
}

/// Process-global count of compiler invocations submitted through a bound
/// endpoint. Tests asserting on it require process isolation.
static EXTRACT_SPAWNS: AtomicU64 = AtomicU64::new(0);

/// Number of compiler invocations this process has submitted so far.
/// `Ordering::SeqCst` so a reader on another thread (the acceptance test's
/// snapshot, taken from inside a model-provider callback running on a
/// different thread than the compiling turn) is guaranteed to see every
/// increment a compiling thread has performed before this call.
pub fn extract_spawn_count() -> u64 {
    EXTRACT_SPAWNS.load(Ordering::SeqCst)
}

/// Reset the process-global spawn counter to zero. For test isolation within
/// a single test binary that drives more than one spawn-reaching launch and
/// wants each launch's count in isolation.
pub fn reset_extract_spawn_count() {
    EXTRACT_SPAWNS.store(0, Ordering::SeqCst);
}

/// Run the extractor's versioned role probe through the process-boundary owner.
///
/// A probe performs no compilation and therefore does not increment
/// [`extract_spawn_count`]. It captures stdout for the caller's exact protocol
/// check and keeps stderr separate from machine identity.
pub fn probe_binary(path: &Path) -> std::io::Result<Output> {
    process::command(path)
        .arg(EXTRACTOR_ROLE_PROBE_FLAG)
        .stdin(std::process::Stdio::null())
        .output()
}

// ---------------------------------------------------------------------------
// Binary resolution
// ---------------------------------------------------------------------------

/// Where a resolved extract binary name came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinSource {
    /// `$TIDEPOOL_EXTRACT` was set (and named a readable file).
    Env,
    /// `$TIDEPOOL_EXTRACT` was unset — the bare [`DEFAULT_BIN`] name, to be
    /// resolved through `PATH` by the OS. This is the ONLY source for which a
    /// caller may bind the explicit Nix fallback when direct endpoint binding
    /// reports not-found.
    PathLookup,
    /// The caller supplied the binary itself ([`ExtractCmd::with_bin`]) —
    /// it resolved the env once at construction and holds the result.
    Explicit,
}

/// A resolved extract binary plus where it came from.
#[derive(Clone, Debug)]
pub struct ResolvedBin {
    pub path: PathBuf,
    pub source: BinSource,
}

impl ResolvedBin {
    /// Discard [`BinSource`] and keep just the resolved path, typed as the
    /// one thing [`ExtractCmd::with_bin`] and `EngineConfig::extract_bin`
    /// accept. The source is irrelevant past this point: a caller that
    /// resolved once and threads the binary through many spawns treats it as
    /// [`BinSource::Explicit`] from here on, same as [`ExtractCmd::with_bin`]
    /// always has.
    #[must_use]
    pub fn into_extract_bin(self) -> ResolvedExtractBin {
        ResolvedExtractBin(self.path)
    }
}

/// A `tidepool-extract` binary path that came from [`resolve_bin`] (via
/// [`ResolvedBin::into_extract_bin`]) or from the explicit
/// [`ResolvedExtractBin::assume_resolved`] escape hatch — the ONLY two ways
/// to construct one.
///
/// This is what [`ExtractCmd::with_bin`] and `EngineConfig::extract_bin`
/// require, instead of an arbitrary string: an adapter that catches a
/// [`BinError`] can no longer paper over it by substituting a guessed
/// binary name, because there is no `From<String>`/`FromStr` impl to reach
/// for — only a real resolution or a call to the named escape hatch, which
/// shows up in review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedExtractBin(PathBuf);

impl ResolvedExtractBin {
    /// Bypass resolution entirely. For tests, fixtures, and callers that
    /// already hold a pre-verified path — NOT a general-purpose way to turn a
    /// guessed string into a "resolved" binary. Every call site is a
    /// deliberate, reviewable exception to "only `resolve_bin` decides".
    #[must_use]
    pub fn assume_resolved(path: impl Into<PathBuf>) -> Self {
        ResolvedExtractBin(path.into())
    }

    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    #[must_use]
    pub fn into_os_string(self) -> OsString {
        self.0.into_os_string()
    }
}

/// Read-only path access — `.display()`, `.is_file()`, and friends work
/// without every caller reaching for [`ResolvedExtractBin::as_path`] first.
/// This does not weaken construction: `Deref` only exposes `Path`'s
/// existing shared-reference methods, none of which can produce a new
/// `ResolvedExtractBin`.
impl std::ops::Deref for ResolvedExtractBin {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ResolvedExtractBin {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for ResolvedExtractBin {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

/// Renders as the selected frontend path for diagnostics.
impl std::fmt::Display for ResolvedExtractBin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

/// `$TIDEPOOL_EXTRACT` is set but does not name a readable file.
#[derive(Clone, Debug)]
pub struct BinError {
    path: PathBuf,
}

impl BinError {
    /// The unreadable path `$TIDEPOOL_EXTRACT` named.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl std::fmt::Display for BinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "$TIDEPOOL_EXTRACT is set to {} but that is not a readable file",
            self.path.display()
        )
    }
}

impl std::error::Error for BinError {}

/// A misconfigured toolchain reads as "the extractor isn't there", which is
/// what every caller's `NotFound` arm already says — so callers whose error
/// type is (or wraps) [`std::io::Error`] can map with a plain `.into()`.
impl From<BinError> for std::io::Error {
    fn from(e: BinError) -> Self {
        std::io::Error::new(std::io::ErrorKind::NotFound, e.to_string())
    }
}

/// Resolve the `tidepool-extract` binary, STRICTLY.
///
/// `$TIDEPOOL_EXTRACT` (the same override every test tier honors) wins over
/// `PATH` — a repo with a freshly built extract must never be trumped by a
/// stale installed one. A SET-but-unreadable `$TIDEPOOL_EXTRACT` is a hard
/// error, not a silent fall-through to `PATH`: falling through would run a
/// DIFFERENT binary than the caller believes it is running.
/// An UNSET env falls back to the bare [`DEFAULT_BIN`] name.
pub fn resolve_bin() -> Result<ResolvedBin, BinError> {
    match std::env::var_os("TIDEPOOL_EXTRACT") {
        Some(v) => {
            let path = PathBuf::from(v);
            if !is_readable_executable_file(&path) {
                return Err(BinError { path });
            }
            Ok(ResolvedBin {
                path,
                source: BinSource::Env,
            })
        }
        None => Ok(ResolvedBin {
            path: PathBuf::from(DEFAULT_BIN),
            source: BinSource::PathLookup,
        }),
    }
}

// ---------------------------------------------------------------------------
// Spawn result / error
// ---------------------------------------------------------------------------

/// Binding or executing a compiler endpoint failed.
#[derive(Debug)]
pub struct SpawnError {
    /// The frontend, Nix launcher, or daemon socket involved.
    pub bin: OsString,
    pub source: SpawnErrorCause,
    settlement: SubmissionStatus,
}

/// The compiler boundary's cause, retaining domain failures without I/O erasure.
#[derive(Debug)]
pub struct SpawnErrorCause {
    inner: SpawnErrorCauseKind,
}

#[derive(Debug)]
enum SpawnErrorCauseKind {
    Io(std::io::Error),
    ExecutableLaunch(std::io::Error),
    Daemon(daemon::DaemonError),
    ResponseRejection(CompilerResponseRejection),
    ResponseFailure(CompilerResponseFailure),
}

impl SpawnErrorCause {
    /// The effective I/O kind used by endpoint cancellation and diagnostics.
    pub fn kind(&self) -> std::io::ErrorKind {
        match &self.inner {
            SpawnErrorCauseKind::Io(cause) | SpawnErrorCauseKind::ExecutableLaunch(cause) => {
                cause.kind()
            }
            SpawnErrorCauseKind::Daemon(_) => std::io::ErrorKind::Other,
            SpawnErrorCauseKind::ResponseRejection(_) => std::io::ErrorKind::InvalidData,
            SpawnErrorCauseKind::ResponseFailure(failure) => failure.cause().kind(),
        }
    }

    fn as_error(&self) -> &(dyn std::error::Error + 'static) {
        match &self.inner {
            SpawnErrorCauseKind::Io(cause) | SpawnErrorCauseKind::ExecutableLaunch(cause) => cause,
            SpawnErrorCauseKind::Daemon(cause) => cause,
            SpawnErrorCauseKind::ResponseRejection(cause) => cause,
            SpawnErrorCauseKind::ResponseFailure(cause) => cause,
        }
    }
}

impl std::fmt::Display for SpawnErrorCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let SpawnErrorCauseKind::ExecutableLaunch(cause) = &self.inner {
            if cause.kind() == std::io::ErrorKind::NotFound {
                return write!(
                    f,
                    "compiler launch could not find its executable, interpreter, or loader (set TIDEPOOL_EXTRACT or install the Tidepool compiler tooling): {cause}"
                );
            }
        }
        std::fmt::Display::fmt(self.as_error(), f)
    }
}

impl std::error::Error for SpawnErrorCause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.as_error())
    }
}

/// A received compiler report, independent of transaction cleanup confirmation.
/// These bytes alone do not establish a completed `ExtractRun`.
pub struct ReceivedCompilerDiagnostic {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl ReceivedCompilerDiagnostic {
    pub fn exit_code(&self) -> i32 {
        self.code
    }

    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }
}

impl std::fmt::Debug for ReceivedCompilerDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReceivedCompilerDiagnostic")
            .field("code", &self.code)
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .finish()
    }
}

/// Failed END and the report received before it are independent observations.
#[derive(Debug)]
pub struct CompilerCompletionFailure {
    diagnostic: ReceivedCompilerDiagnostic,
    end_cause: String,
}

impl CompilerCompletionFailure {
    pub fn diagnostic(&self) -> &ReceivedCompilerDiagnostic {
        &self.diagnostic
    }

    pub fn end_cause(&self) -> &str {
        &self.end_cause
    }
}

/// Submission evidence for one failed attempt. A caller may rebind only
/// on an explicit transport refusal. Neither cancellation nor capacity
/// can be escaped by starting a different compiler.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionStatus {
    RebindPermitted,
    UnsubmittedCapacity,
    UnsubmittedCancellation,
    /// Includes accepted work whose final result could not be confirmed.
    Indeterminate,
}

impl SpawnError {
    /// Inspect a received report without confirming completion or permitting replay.
    pub fn completion_failure(&self) -> Option<&CompilerCompletionFailure> {
        match &self.source.inner {
            SpawnErrorCauseKind::Daemon(cause) => cause.completion_failure(),
            _ => None,
        }
    }

    /// Assess an accepted-response refusal without discarding its original cause
    /// or changing the submission and settlement facts held by this error.
    pub fn response_rejection(&self) -> Option<CompilerResponseRejection> {
        match &self.source.inner {
            SpawnErrorCauseKind::ResponseRejection(reason) => Some(*reason),
            SpawnErrorCauseKind::ResponseFailure(failure) => Some(failure.reason()),
            _ => None,
        }
    }

    /// Inspect the original decoder or output-reader cause of a response refusal.
    pub fn response_failure(&self) -> Option<&CompilerResponseFailure> {
        match &self.source.inner {
            SpawnErrorCauseKind::ResponseFailure(failure) => Some(failure),
            _ => None,
        }
    }

    /// Launching the compiler reported a missing executable, interpreter, or loader.
    pub fn is_not_found(&self) -> bool {
        matches!(&self.source.inner, SpawnErrorCauseKind::ExecutableLaunch(cause)
            if cause.kind() == std::io::ErrorKind::NotFound)
    }

    pub fn submission_status(&self) -> SubmissionStatus {
        self.settlement
    }

    pub fn permits_rebind(&self) -> bool {
        self.settlement == SubmissionStatus::RebindPermitted
    }

    /// This observation cannot erase a prior accepted or uncertain
    /// submission in the same operation.
    pub fn definitely_unsubmitted(&self) -> bool {
        self.settlement != SubmissionStatus::Indeterminate
    }

    fn cancelled_before_submission(bin: impl AsRef<OsStr>) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "compiler transaction was cancelled before admission",
            )),
            SubmissionStatus::UnsubmittedCancellation,
        )
    }

    fn daemon_failure(
        bin: impl AsRef<OsStr>,
        error: daemon::DaemonError,
        unconfirmed: impl FnOnce(daemon::DaemonError) -> Self,
    ) -> Self {
        match error {
            daemon::DaemonError::Busy => Self::capacity(bin),
            daemon::DaemonError::CapacityRefusal(_) => {
                Self::capacity_refusal(bin, error.to_string())
            }
            daemon::DaemonError::CancelledBeforeSubmission => {
                Self::cancelled_before_submission(bin)
            }
            error if error.permits_rebind() => Self::not_submitted_daemon(bin, error),
            error => unconfirmed(error),
        }
    }

    fn not_submitted(bin: impl AsRef<OsStr>, source: std::io::Error) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Io(source),
            SubmissionStatus::RebindPermitted,
        )
    }

    fn executable_launch(bin: impl AsRef<OsStr>, source: std::io::Error) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::ExecutableLaunch(source),
            SubmissionStatus::RebindPermitted,
        )
    }

    fn not_submitted_daemon(bin: impl AsRef<OsStr>, source: daemon::DaemonError) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Daemon(source),
            SubmissionStatus::RebindPermitted,
        )
    }

    fn with_cause(
        bin: impl AsRef<OsStr>,
        cause: SpawnErrorCauseKind,
        settlement: SubmissionStatus,
    ) -> Self {
        Self {
            bin: bin.as_ref().to_owned(),
            source: SpawnErrorCause { inner: cause },
            settlement,
        }
    }

    fn capacity(bin: impl AsRef<OsStr>) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "compiler daemon remained busy until admission deadline",
            )),
            SubmissionStatus::UnsubmittedCapacity,
        )
    }

    fn capacity_refusal(bin: impl AsRef<OsStr>, message: String) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Io(std::io::Error::new(std::io::ErrorKind::WouldBlock, message)),
            SubmissionStatus::UnsubmittedCapacity,
        )
    }

    fn indeterminate(bin: impl AsRef<OsStr>, source: std::io::Error) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Io(source),
            SubmissionStatus::Indeterminate,
        )
    }

    fn indeterminate_daemon(bin: impl AsRef<OsStr>, source: daemon::DaemonError) -> Self {
        Self::with_cause(
            bin,
            SpawnErrorCauseKind::Daemon(source),
            SubmissionStatus::Indeterminate,
        )
    }
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "failed to spawn {}: {}",
            Path::new(&self.bin).display(),
            self.source
        )
    }
}

impl std::error::Error for SpawnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_error())
    }
}

/// One finished `tidepool-extract` process.
#[derive(Debug)]
pub struct ExtractRun {
    /// Actual daemon worker that began this transaction. Direct and ordinary
    /// one-shot transports make no cross-process residency promise.
    pub worker_location: Option<CompilerWorkerLocation>,
    /// Logical request correlation issued by the physical transport owner.
    /// This diagnostic identity grants no compiler or runtime authority.
    pub request_correlation: String,
    /// The raw process output. Parsing it (diagnostics JSON, CBOR payloads)
    /// is the caller's job — see the module doc.
    pub output: Output,
    /// Wall time from just before the spawn to the process's exit. Callers
    /// forward this to their own timing collector (`timing::record_stage` /
    /// `record_turn_stage`), so the "extract_spawn" stage is measured
    /// identically everywhere.
    pub elapsed: Duration,
}

impl ExtractRun {
    /// Exited 0.
    pub fn success(&self) -> bool {
        self.output.status.success()
    }

    /// `stderr` as text — the human diagnostic channel, and where the
    /// `tidepool-timing phase=… ms=…` lines callers forward come from.
    pub fn stderr_lossy(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.output.stderr)
    }
}

// ---------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------

/// A typed compiler-worker request and its frontend selection.
///
/// Request fields retain their types through [`ExtractRequest::encode`]. A
/// CLI argv rendering remains available for cache key classification and
/// diagnostics; normal execution binds a [`CompilerEndpoint`] first and the
/// Haskell worker consumes only the versioned request payload.
#[derive(Clone, Debug)]
pub struct ExtractCmd {
    program: OsString,
    bin_source: BinSource,
    request: ExtractRequest,
    worker_affinity_hint: Option<CompilerWorkerLocation>,
}

impl ExtractCmd {
    /// Resolve the binary per [`resolve_bin`] and start building.
    pub fn new() -> Result<Self, BinError> {
        let resolved = resolve_bin()?;
        Ok(ExtractCmd {
            program: resolved.path.into_os_string(),
            bin_source: resolved.source,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        })
    }

    /// Start building against an already-resolved binary. For a caller that
    /// resolves once at construction and reuses the result across many
    /// invocations from a resident compiler caller, which is handed the binary
    /// path rather than re-reading the environment per turn).
    ///
    /// Takes [`ResolvedExtractBin`] rather than an arbitrary string, so the
    /// only way to reach this constructor is through a real [`resolve_bin`]
    /// call or the named escape hatch — never a guessed fallback name.
    pub fn with_bin(bin: ResolvedExtractBin) -> Self {
        ExtractCmd {
            program: bin.into_os_string(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        }
    }

    /// Where this command's binary name came from.
    pub fn bin_source(&self) -> BinSource {
        self.bin_source
    }

    /// Prefer this daemon instance before lazy BEGIN. Eligible idle workers
    /// come first. A pending foreground job may follow a matching foreground
    /// worker. Stale hints are ignored and active scopes stay pinned.
    pub fn set_worker_affinity_hint(&mut self, hint: Option<CompilerWorkerLocation>) {
        self.worker_affinity_hint = hint;
    }

    /// Resolve and bind the exact producer that will execute this request.
    /// Daemon discovery, direct frontend loading, worker selection, and GHC
    /// libdir capture all happen here, before callers derive cache or build
    /// product identity.
    pub fn bind(&self) -> Result<CompilerEndpoint, SpawnError> {
        CompilerEndpoint::bind(self)
    }

    /// Bind the exact service selected by the enclosing owned-daemon launcher.
    /// Missing ownership, stale identity and unavailable service refuse before
    /// submission; this path cannot select an ambient endpoint or run direct.
    pub fn bind_owned(&self) -> Result<CompilerEndpoint, SpawnError> {
        CompilerEndpoint::bind_owned(self)
    }

    /// Bind the macro's explicit `nix run <flake>#tidepool-extract` fallback.
    /// The returned endpoint reports the producer loaded by Nix itself.
    pub fn bind_nix_fallback(&self, flake_root: &Path) -> Result<CompilerEndpoint, SpawnError> {
        CompilerEndpoint::bind_nix(flake_root)
    }

    /// Bind this command's own binary, ignoring any resident daemon named by
    /// [`DAEMON_SOCKET_ENV`]. The endpoint reports the producer this binary
    /// would load; dropping it closes the endpoint before any worker starts.
    pub fn bind_direct(&self) -> Result<CompilerEndpoint, SpawnError> {
        CompilerEndpoint::bind_direct(self)
    }

    /// A positional input file. Repeatable; order is preserved (the classify
    /// mode's verdict list is positional).
    pub fn input(&mut self, path: impl AsRef<OsStr>) -> &mut Self {
        self.request.input(path);
        self
    }

    /// `--output-dir <dir>`.
    pub fn output_dir(&mut self, dir: impl AsRef<OsStr>) -> &mut Self {
        self.request.output_dir(dir);
        self
    }

    /// Source compilation: `--target <name>` compiles one named top-level binder.
    pub fn target(&mut self, name: impl AsRef<OsStr>) -> &mut Self {
        self.request.target(name);
        self
    }

    /// Source compilation: `--targets a,b,c` compiles named binders in one spawn
    /// against a shared merged `meta.cbor`.
    pub fn targets<I, S>(&mut self, names: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.request.targets(names);
        self
    }

    /// `--include <dir>`. Repeatable; order preserved.
    pub fn include(&mut self, dir: impl AsRef<OsStr>) -> &mut Self {
        self.request.include(dir);
        self
    }

    /// `--include <dir>` for each entry, in order.
    pub fn includes<I, P>(&mut self, dirs: I) -> &mut Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<OsStr>,
    {
        for dir in dirs {
            self.include(dir);
        }
        self
    }

    /// Check the supplied complete source module without emitting native products.
    pub fn check_source(&mut self) -> &mut Self {
        self.request.check_source();
        self
    }

    /// `--turn` — the session-turn mode (extract classifies, picks its own
    /// wrapper template, compiles, and writes the `TurnOut` sidecar).
    pub fn turn(&mut self) -> &mut Self {
        self.request.turn();
        self
    }

    /// `--turn-template <kind>=<path>`. Repeatable; order preserved.
    pub fn turn_template(&mut self, kind: &str, path: &Path) -> &mut Self {
        self.request.turn_template(kind, path);
        self
    }

    /// Replace turn outputs with a single owning compilation directory.
    pub fn relocate_turn_outputs(&mut self, root: &Path) -> &mut Self {
        self.request.relocate_turn_outputs(root);
        self
    }

    /// `--turn-out <path>` — where the `TurnOut` CBOR sidecar is written.
    pub fn turn_out(&mut self, path: impl AsRef<OsStr>) -> &mut Self {
        self.request.turn_out(path);
        self
    }

    /// `--turn-verdict <kind[:binders]>` — a caller-supplied verdict, which
    /// skips the extract's internal re-parse.
    pub fn turn_verdict(&mut self, verdict: impl AsRef<OsStr>) -> &mut Self {
        self.request.turn_verdict(verdict);
        self
    }

    /// `--classify` — the parse-only batch classification mode.
    pub fn classify(&mut self) -> &mut Self {
        self.request.classify();
        self
    }

    /// `--classify-out <path>` — where the verdict JSON is written.
    pub fn classify_out(&mut self, path: impl AsRef<OsStr>) -> &mut Self {
        self.request.classify_out(path);
        self
    }

    /// Parse an ordered cell plan without checking types or compiling products.
    /// Its bounded receipt is written to the request's `cell_out` path.
    pub fn cell_plan(&mut self) -> &mut Self {
        self.request.cell_plan();
        self
    }

    /// Runtime-authored template for the ordered cell-plan parser.
    pub fn cell_template(&mut self, path: &Path) -> &mut Self {
        self.request.cell_template(path);
        self
    }

    /// CBOR output path for the ordered cell-plan parser receipt.
    pub fn cell_out(&mut self, path: impl AsRef<OsStr>) -> &mut Self {
        self.request.cell_out(path);
        self
    }

    /// Logical root for GHC interface/object products. The process boundary
    /// appends a private invocation or daemon-epoch/worker-slot namespace.
    /// Requests in one slot reuse validated interfaces; rotation reuses that
    /// placement only after the previous child is reaped. The logical root is
    /// retained in the artifact recipe, independently of physical placement.
    /// Final process retirement removes its private scratch after reaping;
    /// materialized caller artifacts and the logical root remain intact.
    pub fn build_products_dir(&mut self, dir: impl AsRef<OsStr>) -> &mut Self {
        self.request.build_products_dir(dir);
        self
    }

    /// Supply one bounded candidate manifest for the worker to validate
    /// against its current downsweep before reusing any home module.
    pub fn module_candidates(&mut self, path: &Path) -> &mut Self {
        self.request.module_candidates(path);
        self
    }

    /// Export the source target's complete portable executable closure.
    pub fn portable_output(&mut self) -> &mut Self {
        self.request.portable_output();
        self
    }

    /// Require executable products for every home module in this compile.
    /// Used by authored declaration certification, including empty modules.
    pub fn certify_home_products(&mut self) -> &mut Self {
        self.request.certify_home_products();
        self
    }

    pub fn session_artifacts(&mut self, path: &Path) -> &mut Self {
        self.request.session_artifacts(path);
        self
    }

    pub fn declaration_join(&mut self, path: &Path) -> &mut Self {
        self.request.declaration_join(path);
        self
    }

    pub fn declaration_join_out(&mut self, path: &Path) -> &mut Self {
        self.request.declaration_join_out(path);
        self
    }

    /// `--session-root <dir>` — where `Tidepool.Session.Val.G<g>` ifaces are
    /// written and where `--inject-val` ifaces are looked up.
    pub fn session_root(&mut self, dir: impl AsRef<OsStr>) -> &mut Self {
        self.request.session_root(dir);
        self
    }

    /// `--session-incarnation <id>` — this session's incarnation identity
    /// (decimal text), so the worker's `GutsMemo` can retain a
    /// `Tidepool.Session.*` entry across transactions within one
    /// incarnation instead of evicting it unconditionally.
    pub fn session_incarnation(&mut self, id: impl AsRef<OsStr>) -> &mut Self {
        self.request.session_incarnation(id);
        self
    }

    /// `--inject-val <module>`. Repeatable; order preserved.
    pub fn inject_val(&mut self, module: impl AsRef<OsStr>) -> &mut Self {
        self.request.inject_val(module);
        self
    }

    /// `--inject-val <module>` for each entry, in order.
    pub fn inject_vals<I, S>(&mut self, modules: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for m in modules {
            self.inject_val(m);
        }
        self
    }

    /// Values selected by the typed injection fields, in request order.
    ///
    /// This preserves duplicates and the original OS strings without parsing
    /// module names. Read it after any command mutation that adds selections.
    pub fn selected_session_values(&self) -> impl Iterator<Item = &OsStr> {
        self.request.selected_session_values()
    }

    /// `--bind-gen <n>` — the session generation this turn binds into.
    pub fn bind_gen(&mut self, gen: u64) -> &mut Self {
        self.request.bind_gen(gen);
        self
    }

    /// Tag an executable demand for `identity` at `generation`: the
    /// projection excludes its own body from recovery and
    /// declares it as a global carrying that generation, even when its
    /// defining module is compiled alongside this request as a home module.
    /// This metadata grants no lexical import or live runtime root. Repeatable;
    /// a later call for the same identity wins. Exact offers reject conflicts
    /// against their authenticated original demand tags before execution.
    pub fn retained_generation(&mut self, identity: SymbolIdentity, generation: u64) -> &mut Self {
        self.request.retained_generation(identity, generation);
        self
    }

    /// Select the generated child-activation input/preview compile path.
    pub fn activation_preview(&mut self) -> &mut Self {
        self.request.activation_preview();
        self
    }

    /// Ask the compiler worker for GHC's type of an expression.
    pub fn inspect_type(&mut self, expression: &str) -> &mut Self {
        self.request.inspect_type(expression);
        self
    }

    pub fn inspect_info(&mut self, name: &str) -> &mut Self {
        self.request.inspect_info(name);
        self
    }

    pub fn inspect_scope_browse(&mut self) -> &mut Self {
        self.request.inspect_scope_browse();
        self
    }

    pub fn inspect_browse(&mut self, module: &str, expanded: bool) -> &mut Self {
        self.request.inspect_browse(module, expanded);
        self
    }

    /// Enumerate a module's exports, stopping the compiler at `budget` names.
    pub fn inspect_browse_bounded(
        &mut self,
        module: &str,
        expanded: bool,
        budget: u32,
    ) -> &mut Self {
        self.request
            .inspect_browse_bounded(module, expanded, budget);
        self
    }

    /// Search the exact inspection scope for values compatible with a Haskell type.
    pub fn inspect_search(&mut self, query: &str) -> &mut Self {
        self.request.inspect_search(query);
        self
    }

    /// Type search whose encoded match list stops at `budget`.
    pub fn inspect_search_bounded(&mut self, query: &str, budget: u32) -> &mut Self {
        self.request.inspect_search_bounded(query, budget);
        self
    }

    /// Acquire the exact logical world on the current pinned worker transaction.
    pub fn ensure_exact_inputs(&mut self, request: ExactInputsRequest) -> &mut Self {
        self.request.ensure_exact_inputs(request);
        self
    }

    /// Query public metadata in the exact world held by the current transaction.
    pub fn world_cell_plan(
        &mut self,
        request: WorldCellPlanRequest,
    ) -> Result<&mut Self, ProtocolError> {
        self.request.world_cell_plan(request)?;
        Ok(self)
    }

    pub fn world_cell_prepare(
        &mut self,
        request: WorldCellPrepareRequest,
    ) -> Result<&mut Self, ProtocolError> {
        self.request.world_cell_prepare(request)?;
        Ok(self)
    }

    pub fn world_query(&mut self, request: WorldQueryRequest) -> &mut Self {
        self.request.world_query(request);
        self
    }

    /// Ask for a structured declaration of one resolved identifier.
    pub fn inspect_structured_info(&mut self, query: StructuredInspection) -> &mut Self {
        self.request.inspect_structured_info(query);
        self
    }

    /// Ask for a structured canonical type of one resolved identifier.
    pub fn inspect_structured_type(&mut self, query: StructuredInspection) -> &mut Self {
        self.request.inspect_structured_type(query);
        self
    }

    /// Inspection-result CBOR sidecar.
    pub fn inspect_out(&mut self, path: impl AsRef<OsStr>) -> &mut Self {
        self.request.inspect_out(path);
        self
    }

    /// Provide one module containing all indexed `inspect_type` probes.
    /// Individual input modules remain the per-query fallback on source errors.
    pub fn inspect_type_batch(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.request.inspect_type_batch(path.as_ref());
        self
    }

    /// Preserve compiler source errors as request-level structured diagnostics.
    /// Declaration staging uses this because rejection must retain exact spans;
    /// ordinary interactive inspection keeps per-query failure isolation.
    pub fn inspection_strict(&mut self) -> &mut Self {
        self.request.inspection_strict();
        self
    }

    /// The full argv (positional inputs first, then flags in the order they
    /// were set), without the program. Exposed for tests and diagnostics.
    pub fn argv(&self) -> Vec<OsString> {
        self.request.cli_argv()
    }

    /// Versioned worker request bytes. Unlike [`Self::argv`], this preserves
    /// field types and cannot reinterpret an unknown option as an input file.
    pub fn request_bytes(&self) -> Vec<u8> {
        self.request.encode()
    }

    /// Select the workload declared before transaction admission.
    pub fn workload(&mut self, workload: CompileWorkload) -> &mut Self {
        self.request.set_workload(workload);
        self
    }

    /// Version marker and hex payload for process command lines.
    /// Bound endpoints carry the binary request directly.
    pub fn worker_argv(&self) -> Vec<OsString> {
        self.request.worker_argv()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_cell_builder_refusal_leaves_existing_command_unchanged() {
        let mut command = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        command.input("already-selected.hs");
        let before = command.request_bytes();
        let refused = command.world_cell_plan(WorldCellPlanRequest {
            world: [0xaa; 32],
            import_lines: std::sync::Arc::default(),
            declaration_module: None,
            recipe: std::sync::Arc::new(WorldCellRecipe {
                source: "pure ()".into(),
                environment: WorldCellEnvironment::Custom("template".into()),
            }),
            operand: None,
            output: "plan.cbor".into(),
        });
        assert!(matches!(refused, Err(ProtocolError::InvalidWorldCell)));
        assert_eq!(command.request_bytes(), before);
    }

    #[test]
    fn world_transport_builders_preserve_exclusive_domain_requests() {
        let mut ensure = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        ensure.ensure_exact_inputs(ExactInputsRequest {
            root: "a".repeat(64),
            acquisition: ExactInputsAcquisition::Resident(
                crate::WorldRealizationRef::parse(&("11".repeat(32) + ".7")).unwrap(),
            ),
        });
        assert!(ExtractRequest::decode(&ensure.request_bytes()).is_ok());
        ensure.input("source.hs");
        assert_eq!(
            ExtractRequest::decode(&ensure.request_bytes()).unwrap_err(),
            ProtocolError::InvalidExactInputs
        );

        let mut query = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        query.world_query(WorldQueryRequest {
            world: "a".repeat(64),
            realization: crate::WorldRealizationRef::parse(&("11".repeat(32) + ".7")).unwrap(),
            question: WorldQueryQuestion::PublicType(StructuredInspection {
                scope: InspectionScope::PublicModule("Data.List".into()),
                namespace: InspectionNamespace::Value,
                name: "map".into(),
                generation: 1,
                fingerprint: "display-only".into(),
            }),
            output: "answer.bin".into(),
        });
        assert!(ExtractRequest::decode(&query.request_bytes()).is_ok());
        query.inspect_out("other.bin");
        assert_eq!(
            ExtractRequest::decode(&query.request_bytes()).unwrap_err(),
            ProtocolError::InvalidWorldQuery
        );
    }
    use std::sync::Mutex;

    #[test]
    fn daemon_capacity_never_permits_direct_rebind() {
        let capacity = SpawnError::capacity("daemon.sock");
        assert_eq!(capacity.source.kind(), std::io::ErrorKind::TimedOut);
        assert!(!capacity.permits_rebind());
        let stale_epoch = SpawnError::not_submitted(
            "daemon.sock",
            std::io::Error::other("daemon boot epoch changed"),
        );
        assert!(stale_epoch.permits_rebind());
    }
    /// Serializes tests that mutate process-global environment or counters.
    /// The crate must also pass ordinary multi-threaded `cargo test`; process
    /// isolation by a particular test runner is not part of its contract.
    static PROCESS_STATE: Mutex<()> = Mutex::new(());

    fn strs(argv: &[OsString]) -> Vec<String> {
        argv.iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn argv_puts_inputs_first_then_flags_in_order() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("tidepool-extract"));
        cmd.input("/tmp/Expr.hs")
            .output_dir("/tmp/out")
            .targets(["a", "b"])
            .includes(["/inc/one", "/inc/two"]);
        assert_eq!(
            strs(&cmd.argv()),
            vec![
                "/tmp/Expr.hs",
                "--output-dir",
                "/tmp/out",
                "--targets",
                "a,b",
                "--include",
                "/inc/one",
                "--include",
                "/inc/two",
            ]
        );
    }

    /// The classify mode is positional-order-sensitive: verdict N belongs to
    /// input N.
    #[test]
    fn classify_mode_preserves_input_order() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        cmd.input("item-0.hs")
            .input("item-1.hs")
            .classify()
            .classify_out("/tmp/classify.json");
        assert_eq!(
            strs(&cmd.argv()),
            vec![
                "item-0.hs",
                "item-1.hs",
                "--classify",
                "--classify-out",
                "/tmp/classify.json",
            ]
        );
    }

    #[test]
    fn turn_mode_spells_every_flag() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        cmd.input("turn.txt")
            .turn()
            .turn_template("expr", Path::new("/tmp/t.hs"))
            .turn_out("/tmp/turn.cbor")
            .session_root("/tmp/session")
            .inject_vals(["Tidepool.Session.Val.G1"])
            .bind_gen(2)
            .turn_verdict("bind:x,y");
        assert_eq!(
            strs(&cmd.argv()),
            vec![
                "turn.txt",
                "--turn",
                "--turn-template",
                "expr=/tmp/t.hs",
                "--turn-out",
                "/tmp/turn.cbor",
                "--session-root",
                "/tmp/session",
                "--inject-val",
                "Tidepool.Session.Val.G1",
                "--bind-gen",
                "2",
                "--turn-verdict",
                "bind:x,y",
            ]
        );
    }

    #[test]
    fn selected_session_values_preserve_typed_fields_and_late_appends() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        assert_eq!(cmd.selected_session_values().count(), 0);
        cmd.input("Tidepool.Session.Val.G900")
            .include("Tidepool.Session.Val.G901")
            .session_root("Tidepool.Session.Val.G902")
            .inspect_type("Tidepool.Session.Val.G903")
            .inject_vals([
                "Tidepool.Session.Val.G2",
                "Tidepool.Session.Val.G1",
                "Tidepool.Session.Val.G2",
                "Tidepool.Session.Val.G0",
                "not a session value",
            ]);
        let expected: Vec<OsString> = [
            "Tidepool.Session.Val.G2",
            "Tidepool.Session.Val.G1",
            "Tidepool.Session.Val.G2",
            "Tidepool.Session.Val.G0",
            "not a session value",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let bytes = cmd.request_bytes();
        let snapshot: Vec<OsString> = cmd.selected_session_values().map(OsStr::to_owned).collect();
        assert_eq!(snapshot, expected);
        assert_eq!(cmd.request_bytes(), bytes);
        let decoded = ExtractRequest::decode(&bytes).unwrap();
        assert_eq!(
            decoded.selected_session_values().collect::<Vec<_>>(),
            expected.iter().map(OsString::as_os_str).collect::<Vec<_>>()
        );

        cmd.module_candidates(Path::new("Tidepool.Session.Val.G904"))
            .inject_val("Tidepool.Session.Val.G3");
        let mut appended = expected.clone();
        appended.push(OsString::from("Tidepool.Session.Val.G3"));
        assert_eq!(snapshot, expected);
        assert_eq!(
            cmd.selected_session_values()
                .map(OsStr::to_owned)
                .collect::<Vec<_>>(),
            appended
        );
        let transported = ExtractRequest::decode_worker_argv(&cmd.worker_argv()).unwrap();
        assert_eq!(
            transported.selected_session_values().collect::<Vec<_>>(),
            appended.iter().map(OsString::as_os_str).collect::<Vec<_>>()
        );

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let raw = OsString::from_vec(b"Tidepool.Session.Val.G\xff".to_vec());
            cmd.inject_val(&raw);
            assert_eq!(cmd.selected_session_values().last(), Some(raw.as_os_str()));
        }
    }

    #[test]
    fn build_products_dir_emits_the_flag() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        cmd.input("/tmp/Expr.hs")
            .output_dir("/tmp/out")
            .build_products_dir("/tmp/bp")
            .targets(["a"]);
        assert_eq!(
            strs(&cmd.argv()),
            vec![
                "/tmp/Expr.hs",
                "--output-dir",
                "/tmp/out",
                "--build-products-dir",
                "/tmp/bp",
                "--targets",
                "a",
            ]
        );
    }

    #[test]
    fn inspection_request_keeps_query_and_output_typed() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        cmd.input("Expr.hs")
            .inspect_type("fmap")
            .inspect_out("inspection.cbor");
        assert_eq!(
            strs(&cmd.argv()),
            vec![
                "Expr.hs",
                "--inspect-type",
                "fmap",
                "--inspect-out",
                "inspection.cbor",
            ]
        );
        let decoded = ExtractRequest::decode(&cmd.request_bytes()).unwrap();
        assert_eq!(decoded.cli_argv(), cmd.argv());
    }

    #[test]
    fn structured_inspection_request_round_trips_scope_namespace_and_provenance() {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved("x"));
        cmd.input("Expr.hs")
            .inspect_structured_info(StructuredInspection {
                scope: InspectionScope::PublicModule("Project.Work".into()),
                namespace: InspectionNamespace::Type,
                name: "WorkProgress".into(),
                generation: 7,
                fingerprint: "scope-abc".into(),
            })
            .inspect_out("inspection.cbor");

        let decoded = ExtractRequest::decode(&cmd.request_bytes()).unwrap();
        assert_eq!(decoded.cli_argv(), cmd.argv());
        assert!(strs(&decoded.cli_argv()).iter().any(|arg| {
            arg == "scope=module:Project.Work;namespace=Type;name=WorkProgress;generation=7;fingerprint=scope-abc"
        }));
    }

    /// One test owns `$TIDEPOOL_EXTRACT` for this binary (all cases in
    /// sequence) so no two tests race on the same process-global env var.
    #[test]
    fn bin_resolution_is_strict() {
        let _state = PROCESS_STATE.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let old_extract = std::env::var_os("TIDEPOOL_EXTRACT");
        let dir = std::env::temp_dir().join(format!(
            "tidepool-extract-cmd-resolve-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Set-but-unreadable is a hard error, NEVER a fall-through to PATH.
        let missing = dir.join("nope");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&missing).ok();
        std::env::set_var("TIDEPOOL_EXTRACT", &missing);
        let err = resolve_bin().unwrap_err();
        assert_eq!(err.path(), missing.as_path());
        assert!(
            err.to_string().contains("not a readable file"),
            "unexpected message: {err}"
        );
        // ...and it reads as NotFound to an io-typed caller.
        let io: std::io::Error = err.into();
        assert_eq!(io.kind(), std::io::ErrorKind::NotFound);

        // A file that EXISTS but has no permission bits at all (`chmod 000`)
        // must be rejected AT RESOLUTION, with the same "not a readable
        // file" error — not accepted here and left to fail later, as an
        // opaque OS error, at spawn.
        let unreadable = dir.join("chmod-000-extract");
        std::fs::write(&unreadable, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::env::set_var("TIDEPOOL_EXTRACT", &unreadable);
        let err = resolve_bin().unwrap_err();
        assert_eq!(err.path(), unreadable.as_path());
        assert!(
            err.to_string().contains("not a readable file"),
            "unexpected message: {err}"
        );
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_file(&unreadable).ok();

        // A readable file with no EXECUTE bit set is rejected the same way —
        // `is_file` alone would have accepted it.
        let not_executable = dir.join("not-executable-extract");
        std::fs::write(&not_executable, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&not_executable, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::env::set_var("TIDEPOOL_EXTRACT", &not_executable);
        let err = resolve_bin().unwrap_err();
        assert_eq!(err.path(), not_executable.as_path());

        // Set-and-readable-and-executable wins over PATH.
        let real = dir.join("tidepool-extract");
        std::fs::write(&real, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("TIDEPOOL_EXTRACT", &real);
        let resolved = resolve_bin().unwrap();
        assert_eq!(resolved.path, real);
        assert_eq!(resolved.source, BinSource::Env);

        // Unset falls back to the bare name.
        std::env::remove_var("TIDEPOOL_EXTRACT");
        let resolved = resolve_bin().unwrap();
        assert_eq!(resolved.path, PathBuf::from(DEFAULT_BIN));
        assert_eq!(resolved.source, BinSource::PathLookup);

        // Endpoint binding preserves that interpretation: the bare name is
        // resolved by the actual launch through PATH, and the identity comes
        // from that launched producer rather than a separate path scan.
        std::fs::write(
            &real,
            b"#!/bin/sh\nprintf TPCID003\nhead -c 64 /dev/zero\ncat >/dev/null\n",
        )
        .unwrap();
        let old_path = std::env::var_os("PATH");
        let mut paths = vec![dir.clone()];
        if let Some(path) = &old_path {
            paths.extend(std::env::split_paths(path));
        }
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        let old_socket = std::env::var_os("TIDEPOOL_EXTRACT_DAEMON_SOCKET");
        std::env::remove_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET");
        let endpoint = ExtractCmd::new().unwrap().bind().unwrap();
        assert_eq!(endpoint.identity().producer_bytes(), &[0; 32]);
        drop(endpoint);
        match old_path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        match old_socket {
            Some(socket) => std::env::set_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET", socket),
            None => std::env::remove_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET"),
        }
        match old_extract {
            Some(extract) => std::env::set_var("TIDEPOOL_EXTRACT", extract),
            None => std::env::remove_var("TIDEPOOL_EXTRACT"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The counter increments on a spawn that RAN, whatever its exit status,
    /// and not on a spawn that never launched.
    #[test]
    fn counter_tracks_spawns_that_ran() {
        let _state = PROCESS_STATE.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "tidepool-extract-cmd-counter-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-extract");
        std::fs::write(
            &fake,
            b"#!/bin/sh\nprintf TPCID003\nhead -c 64 /dev/zero\ncat >/dev/null\nprintf '\\003\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000\\000'\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        reset_extract_spawn_count();

        // This test is about the DIRECT-SPAWN counter: under an inherited
        // live daemon socket execution would
        // route to the daemon and return Ok(diagnostics) instead of the
        // NotFound this asserts. The shared test lock prevents another test
        // from observing the temporary removal.
        std::env::remove_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET");

        // Never launched: not counted.
        let mut missing = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(
            dir.join("does-not-exist"),
        ));
        missing.input("x.hs");
        let err = missing.bind().unwrap_err();
        assert!(err.is_not_found(), "expected NotFound, got {err}");
        assert_eq!(extract_spawn_count(), 0);

        // Ran and failed: still counted.
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&fake));
        cmd.input("x.hs");
        let endpoint = cmd.bind().unwrap();
        let run = endpoint.execute(&cmd).unwrap();
        assert!(!run.success());
        assert_eq!(extract_spawn_count(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn role_probe_does_not_count_as_a_compiler_spawn() {
        let _state = PROCESS_STATE.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "tidepool-extract-cmd-role-probe-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-extract");
        std::fs::write(
            &fake,
            b"#!/bin/sh\ntest \"$1\" = --print-tidepool-role-v1 || exit 4\nprintf 'tidepool-extractor-role-v1 worker\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        reset_extract_spawn_count();
        let output = probe_binary(&fake).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, EXTRACTOR_WORKER_ROLE_RESPONSE);
        assert_eq!(extract_spawn_count(), 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dead_socket_falls_back_to_direct() {
        let _state = PROCESS_STATE.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "tidepool-extract-cmd-daemon-fallback-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_bin = dir.join("fake-extract");
        std::fs::write(
            &fake_bin,
            b"#!/bin/sh\nprintf TPCID003\nhead -c 64 /dev/zero\ncat >/dev/null\nprintf '\\000\\000\\000\\000\\015\\000\\000\\000fallback-ran\\012\\000\\000\\000\\000'\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Never bound by anything — connecting must fail with NotFound.
        let dead_sock = dir.join("dead.sock");
        // best-effort: test cleanup of a temp path.
        std::fs::remove_file(&dead_sock).ok();

        std::env::set_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET", &dead_sock);
        reset_extract_spawn_count();
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&fake_bin));
        cmd.input("Expr.hs");
        let endpoint = cmd.bind().unwrap();
        let run = endpoint.execute(&cmd).unwrap();
        std::env::remove_var("TIDEPOOL_EXTRACT_DAEMON_SOCKET");

        assert!(run.success());
        assert_eq!(
            String::from_utf8_lossy(&run.output.stdout).trim(),
            "fallback-ran"
        );
        // Exactly one spawn counted — the Direct fallback, not a phantom
        // daemon attempt plus a real spawn.
        assert_eq!(extract_spawn_count(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }
}
