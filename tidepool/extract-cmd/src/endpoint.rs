use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::time::Instant;

use crate::{daemon, process, CompileWorkload, ExtractCmd, ExtractRun, SpawnError};

static PHYSICAL_REQUEST_SEQUENCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

pub(crate) const BOUND_ENDPOINT_FLAG: &str = "--compiler-endpoint-v2";
pub(crate) const IDENTITY_MAGIC: &[u8; 8] = b"TPCID003";
const COMPILER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Actual daemon worker placement observed after worker BEGIN. This optional
/// accelerator grants no compiler-input or runtime authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerWorkerLocation {
    epoch: [u8; 32],
    slot: u32,
    instance: [u8; 32],
}
impl CompilerWorkerLocation {
    pub(crate) fn started(epoch: [u8; 32], slot: u32, instance: [u8; 32]) -> Self {
        Self {
            epoch,
            slot,
            instance,
        }
    }
    pub fn epoch(&self) -> &[u8; 32] {
        &self.epoch
    }
    pub fn slot(&self) -> u32 {
        self.slot
    }
    pub fn instance(&self) -> &[u8; 32] {
        &self.instance
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerIdentity {
    producer: [u8; 32],
    consumed_worker: [u8; 32],
    endpoint: [u8; 32],
    package_source: Option<CompilerPackageSourceAssociation>,
}

/// The package source retained by this actual compiler service. This is a
/// remote owner association, not ownership of another process's GC roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerPackageSourceAssociation {
    source_id: [u8; 32],
    profile_id: [u8; 32],
    service_epoch: [u8; 32],
    boot_profile_commitment: [u8; 32],
    launch_configuration_sha256: [u8; 32],
}

impl CompilerPackageSourceAssociation {
    pub(crate) fn from_booted_source(
        source: &crate::package_source::ServicePackageSource,
        receipts: &[Option<crate::package_source::WorkerPackageBootReceipt>],
    ) -> io::Result<Self> {
        let [source_id, profile_id, service_epoch, boot_profile_commitment, launch_configuration_sha256] =
            source.validated_association_parts(receipts)?;
        Ok(Self {
            source_id,
            profile_id,
            service_epoch,
            boot_profile_commitment,
            launch_configuration_sha256,
        })
    }

    pub(crate) fn write_optional(value: Option<&Self>, mut writer: impl Write) -> io::Result<()> {
        writer.write_all(&[u8::from(value.is_some())])?;
        if let Some(value) = value {
            for part in [
                &value.source_id,
                &value.profile_id,
                &value.service_epoch,
                &value.boot_profile_commitment,
                &value.launch_configuration_sha256,
            ] {
                writer.write_all(part)?;
            }
        }
        Ok(())
    }

    pub(crate) fn read_optional(
        mut reader: impl Read,
        epoch: &[u8; 32],
    ) -> io::Result<Option<Self>> {
        let mut tag = [0];
        reader.read_exact(&mut tag)?;
        match tag {
            [0] => Ok(None),
            [1] => {
                let mut parts = [[0; 32]; 5];
                for part in &mut parts {
                    reader.read_exact(part)?;
                }
                let [source_id, profile_id, service_epoch, boot_profile_commitment, launch_configuration_sha256] =
                    parts;
                if &service_epoch != epoch {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "service source association belongs to another endpoint epoch",
                    ));
                }
                Ok(Some(Self {
                    source_id,
                    profile_id,
                    service_epoch,
                    boot_profile_commitment,
                    launch_configuration_sha256,
                }))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unknown service package source association tag",
            )),
        }
    }

    pub fn launch_configuration_sha256(&self) -> &[u8; 32] {
        &self.launch_configuration_sha256
    }

    pub fn source_id(&self) -> &[u8; 32] {
        &self.source_id
    }

    pub fn profile_id(&self) -> &[u8; 32] {
        &self.profile_id
    }

    pub fn service_epoch(&self) -> &[u8; 32] {
        &self.service_epoch
    }

    pub fn boot_profile_commitment(&self) -> &[u8; 32] {
        &self.boot_profile_commitment
    }
}

impl CompilerIdentity {
    pub(crate) fn direct(producer: [u8; 32], consumed_worker: [u8; 32]) -> Self {
        Self {
            producer,
            consumed_worker,
            endpoint: producer,
            package_source: None,
        }
    }

    pub(crate) fn daemon_endpoint(producer: &[u8; 32], epoch: &[u8; 32]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        frame(&mut hasher, b"tidepool-daemon-endpoint-v1");
        frame(&mut hasher, producer);
        frame(&mut hasher, epoch);
        *hasher.finalize().as_bytes()
    }

    pub(crate) fn daemon(producer: [u8; 32], consumed_worker: [u8; 32], epoch: [u8; 32]) -> Self {
        Self {
            producer,
            consumed_worker,
            endpoint: Self::daemon_endpoint(&producer, &epoch),
            package_source: None,
        }
    }

    pub(crate) fn with_service_association(
        mut self,
        association: Option<CompilerPackageSourceAssociation>,
    ) -> Self {
        self.package_source = association;
        self
    }

    /// Identity of the exact bound endpoint, including a daemon's boot epoch.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.endpoint
    }

    /// Stable producer identity used by the deploy handshake.
    pub fn producer_bytes(&self) -> &[u8; 32] {
        &self.producer
    }

    /// Digest of the exact worker executable bytes pinned by this endpoint.
    pub fn consumed_worker_bytes(&self) -> &[u8; 32] {
        &self.consumed_worker
    }

    pub fn package_source_association(&self) -> Option<&CompilerPackageSourceAssociation> {
        self.package_source.as_ref()
    }

    pub fn to_hex(&self) -> String {
        hex(&self.endpoint)
    }

    pub fn producer_hex(&self) -> String {
        hex(&self.producer)
    }
}

impl std::fmt::Display for CompilerIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

pub(crate) fn producer_identity(frontend: &[u8], worker: &[u8], ghc_libdir: &OsStr) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    // Executable locations are deployment provenance. Retaining identical
    // compiler bytes for a run must preserve its configured authority and
    // certified module products. The GHC directory still selects package inputs.
    frame(&mut hasher, b"tidepool-compiler-producer-v2");
    frame(&mut hasher, frontend);
    frame(&mut hasher, worker);
    frame(&mut hasher, ghc_libdir.as_encoded_bytes());
    *hasher.finalize().as_bytes()
}

fn frame(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

#[derive(Debug)]
pub(crate) struct LaunchSpec {
    pub(crate) program: OsString,
    pub(crate) prefix: Vec<OsString>,
}

impl LaunchSpec {
    pub(crate) fn direct(program: OsString) -> Self {
        Self {
            program,
            prefix: Vec::new(),
        }
    }

    pub(crate) fn nix(flake_root: &Path) -> Self {
        Self {
            program: "nix".into(),
            prefix: vec![
                "run".into(),
                format!("{}#{}", flake_root.display(), crate::DEFAULT_BIN).into(),
                "--".into(),
            ],
        }
    }
}

#[derive(Debug)]
pub struct CompilerEndpoint {
    identity: CompilerIdentity,
    transport: Transport,
}

/// An action and its independent compiler lifecycle observation for reporting.
/// Joined invocations may finish before their outer compiler owner closes.
/// Changing this reporting data cannot issue a settled publication product.
#[must_use]
#[derive(Debug)]
pub struct CompilerTransactionOutcome<T> {
    pub action: T,
    pub close: CompilerTransactionClose,
}

/// The action returned by one outer compiler owner after that owner settled.
/// Only the compiler transaction runner issues this affine product. Its close
/// may be unconfirmed; publication consumers must still refuse that observation.
/// Extracting a reporting outcome discards the publication authority.
#[must_use]
#[derive(Debug)]
pub struct CompilerTransactionSettled<T> {
    outcome: CompilerTransactionOutcome<T>,
    origin: CompilerTransactionOrigin,
    host_admission: Option<HostAdmissionCancellation>,
}

impl<T> CompilerTransactionSettled<T> {
    pub fn action(&self) -> &T {
        &self.outcome.action
    }

    pub fn close(&self) -> &CompilerTransactionClose {
        &self.outcome.close
    }

    pub fn host_admission_cancellation(&self) -> Option<&HostAdmissionCancellation> {
        self.host_admission.as_ref()
    }

    pub fn belongs_to(&self, origin: &CompilerTransactionOrigin) -> bool {
        &self.origin == origin
    }

    pub fn into_outcome(self) -> CompilerTransactionOutcome<T> {
        self.outcome
    }
}

/// Exact identity of the compiler scope that prepared a product. This handle
/// retains no compiler transport and cannot authorize publication on its own.
#[derive(Clone, Debug)]
pub struct CompilerTransactionOrigin(Arc<()>);

impl PartialEq for CompilerTransactionOrigin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for CompilerTransactionOrigin {}

impl CompilerTransactionOrigin {
    pub fn current() -> Option<Self> {
        TRANSACTION_SCOPE.with(|scope| scope.borrow().as_ref().map(|scope| scope.origin.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilerTransactionPublicationError {
    MissingOwner,
    DifferentOwner,
}

impl std::fmt::Display for CompilerTransactionPublicationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::MissingOwner => "compiler preparation requires its owning transaction",
            Self::DifferentOwner => "compiler product belongs to another transaction",
        })
    }
}

impl std::error::Error for CompilerTransactionPublicationError {}

#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerTransactionClose {
    NotStarted,
    Clean,
    Retired(CompilerTransactionCloseEvidence),
    Unconfirmed(CompilerTransactionCloseEvidence),
}

impl CompilerTransactionClose {
    pub fn is_clean(&self) -> bool {
        matches!(self, Self::Clean)
    }

    /// Resource settlement is independent of successful compiler action/END.
    pub fn resources_retired(&self) -> bool {
        match self {
            Self::Clean | Self::NotStarted => true,
            Self::Retired(evidence) => Self::retirement_observed(evidence),
            Self::Unconfirmed(_) => false,
        }
    }

    fn retirement_observed(evidence: &CompilerTransactionCloseEvidence) -> bool {
        let confirmed = match &evidence.retirement {
            CompilerTransactionRetirement::DaemonObserved(DaemonCompilerRetirement {
                worker:
                    CompilerWorkerRetirement::Reaped(_) | CompilerWorkerRetirement::LaneRetired(_),
                ..
            })
            | CompilerTransactionRetirement::DaemonNotStarted(_)
            | CompilerTransactionRetirement::DaemonEndAcknowledged(_) => true,
            CompilerTransactionRetirement::DaemonObserved(_)
            | CompilerTransactionRetirement::DaemonUnobserved { .. }
            | CompilerTransactionRetirement::Direct(_) => false,
        };
        confirmed && evidence.earlier.iter().all(Self::resources_retired)
    }

    fn abnormal(evidence: CompilerTransactionCloseEvidence) -> Self {
        if Self::retirement_observed(&evidence) {
            Self::Retired(evidence)
        } else {
            Self::Unconfirmed(evidence)
        }
    }

    fn merge(self, incoming: Self) -> Self {
        use CompilerTransactionClose::{Clean, NotStarted, Retired, Unconfirmed};
        let normalize = |close| match close {
            Self::Retired(evidence) => Self::abnormal(evidence),
            close => close,
        };
        match (normalize(self), normalize(incoming)) {
            (Unconfirmed(mut evidence), previous @ (Retired(_) | Unconfirmed(_))) => {
                evidence.earlier.push(previous);
                Unconfirmed(evidence)
            }
            (Retired(previous), Unconfirmed(mut evidence)) => {
                evidence.earlier.push(Retired(previous));
                Unconfirmed(evidence)
            }
            (Retired(mut evidence), Retired(previous)) => {
                evidence.earlier.push(Retired(previous));
                Retired(evidence)
            }
            (abnormal @ (Retired(_) | Unconfirmed(_)), Clean | NotStarted)
            | (Clean | NotStarted, abnormal @ (Retired(_) | Unconfirmed(_))) => abnormal,
            (Clean, Clean) | (Clean, NotStarted) | (NotStarted, Clean) => Clean,
            (NotStarted, NotStarted) => NotStarted,
        }
    }
}

/// Bounded reporting facts, never a compiler settlement or publication permit.
/// Input custody and recursively retained closes remain with their original owner.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompilerCloseDiagnostic {
    pub kind: CompilerCloseKind,
    pub resources_retired: bool,
    pub reason: Option<CompilerCloseReasonDiagnostic>,
    pub retirement: Option<CompilerRetirementDiagnostic>,
    pub earlier_closes: usize,
    pub earlier_unconfirmed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilerCloseKind {
    NotStarted,
    Clean,
    Retired,
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompilerCloseReasonDiagnostic {
    AdmissionAborted {
        phase: CompilerTransactionClosePhase,
    },
    AdmissionFailed {
        phase: CompilerTransactionClosePhase,
        error: CompilerIoDiagnostic,
    },
    FailedRequest,
    Abandoned,
    Cancelled,
    EndFailed {
        phase: CompilerTransactionClosePhase,
        error: CompilerIoDiagnostic,
    },
    FrontendExitUnsuccessful,
    FrontendRetirementUnconfirmed,
    FrontendReportedFailure,
}

impl CompilerCloseReasonDiagnostic {
    pub fn category(&self) -> &'static str {
        match self {
            Self::AdmissionAborted { .. } => "admission_aborted",
            Self::AdmissionFailed { .. } => "admission_failed",
            Self::FailedRequest => "failed_request",
            Self::Abandoned => "abandoned",
            Self::Cancelled => "cancelled",
            Self::EndFailed { .. } => "end_failed",
            Self::FrontendExitUnsuccessful => "frontend_exit_unsuccessful",
            Self::FrontendRetirementUnconfirmed => "frontend_retirement_unconfirmed",
            Self::FrontendReportedFailure => "frontend_reported_failure",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompilerIoDiagnostic {
    pub kind: String,
    pub raw_os_error: Option<i32>,
}
impl CompilerIoDiagnostic {
    fn from_io(error: &io::Error) -> Self {
        Self {
            kind: format!("{:?}", error.kind()),
            raw_os_error: error.raw_os_error(),
        }
    }
    fn from_cause(error: &CompilerIoCause) -> Self {
        Self {
            kind: format!("{:?}", error.kind),
            raw_os_error: error.raw_os_error,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompilerWorkerDiagnostic {
    LaneRetired {
        lane: u32,
    },
    Reaped {
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    WaitUnconfirmed {
        error: CompilerIoDiagnostic,
    },
}
impl CompilerWorkerDiagnostic {
    fn exit(status: &std::process::ExitStatus) -> Self {
        use std::os::unix::process::ExitStatusExt;
        Self::Reaped {
            exit_code: status.code(),
            signal: status.signal(),
        }
    }
    fn worker(worker: &CompilerWorkerRetirement) -> Self {
        match worker {
            CompilerWorkerRetirement::LaneRetired(lane) => Self::LaneRetired { lane: *lane },
            CompilerWorkerRetirement::Reaped(status) => Self::exit(&status.exit_status()),
            CompilerWorkerRetirement::WaitUnconfirmed(error) => Self::WaitUnconfirmed {
                error: CompilerIoDiagnostic::from_cause(error),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompilerRetirementDiagnostic {
    DaemonUnobserved {
        disconnect_error: Option<CompilerIoDiagnostic>,
    },
    DaemonNotStarted {
        epoch: [u8; 32],
        admission_id: u64,
    },
    DaemonEndAcknowledged {
        epoch: [u8; 32],
        admission_id: u64,
    },
    DaemonObserved {
        epoch: [u8; 32],
        admission_id: u64,
        worker_slot: u32,
        worker: CompilerWorkerDiagnostic,
        termination_error: Option<CompilerIoDiagnostic>,
        failure: CompilerIoDiagnostic,
    },
    Direct {
        frontend: CompilerWorkerDiagnostic,
        worker: Option<CompilerWorkerDiagnostic>,
    },
}

impl CompilerTransactionClose {
    pub fn diagnostic(&self) -> CompilerCloseDiagnostic {
        let (kind, evidence) = match self {
            Self::NotStarted => (CompilerCloseKind::NotStarted, None),
            Self::Clean => (CompilerCloseKind::Clean, None),
            Self::Retired(evidence) => (CompilerCloseKind::Retired, Some(evidence)),
            Self::Unconfirmed(evidence) => (CompilerCloseKind::Unconfirmed, Some(evidence)),
        };
        let mut summary = CompilerCloseDiagnostic {
            kind,
            resources_retired: self.resources_retired(),
            reason: None,
            retirement: None,
            earlier_closes: 0,
            earlier_unconfirmed: 0,
        };
        if let Some(evidence) = evidence {
            use CompilerTransactionCloseReason as Reason;
            summary.reason = Some(match &evidence.reason {
                Reason::AdmissionAborted(phase) => {
                    CompilerCloseReasonDiagnostic::AdmissionAborted { phase: *phase }
                }
                Reason::AdmissionFailed(error) => CompilerCloseReasonDiagnostic::AdmissionFailed {
                    phase: error.phase,
                    error: CompilerIoDiagnostic::from_io(&error.source),
                },
                Reason::EndFailed(error) => CompilerCloseReasonDiagnostic::EndFailed {
                    phase: error.phase,
                    error: CompilerIoDiagnostic::from_io(&error.source),
                },
                Reason::FailedRequest => CompilerCloseReasonDiagnostic::FailedRequest,
                Reason::Abandoned => CompilerCloseReasonDiagnostic::Abandoned,
                Reason::Cancelled => CompilerCloseReasonDiagnostic::Cancelled,
                Reason::FrontendExitUnsuccessful => {
                    CompilerCloseReasonDiagnostic::FrontendExitUnsuccessful
                }
                Reason::FrontendRetirementUnconfirmed => {
                    CompilerCloseReasonDiagnostic::FrontendRetirementUnconfirmed
                }
                Reason::FrontendReportedFailure => {
                    CompilerCloseReasonDiagnostic::FrontendReportedFailure
                }
            });
            summary.retirement = Some(match &evidence.retirement {
                CompilerTransactionRetirement::DaemonUnobserved { disconnect } => {
                    CompilerRetirementDiagnostic::DaemonUnobserved {
                        disconnect_error: disconnect
                            .as_ref()
                            .and_then(|result| result.as_ref().err())
                            .map(|error| CompilerIoDiagnostic::from_io(&error.source)),
                    }
                }
                CompilerTransactionRetirement::DaemonNotStarted(proof) => {
                    CompilerRetirementDiagnostic::DaemonNotStarted {
                        epoch: proof.epoch,
                        admission_id: proof.admission_id.get(),
                    }
                }
                CompilerTransactionRetirement::DaemonEndAcknowledged(ack) => {
                    CompilerRetirementDiagnostic::DaemonEndAcknowledged {
                        epoch: ack.epoch,
                        admission_id: ack.admission_id,
                    }
                }
                CompilerTransactionRetirement::DaemonObserved(retirement) => {
                    CompilerRetirementDiagnostic::DaemonObserved {
                        epoch: retirement.epoch,
                        admission_id: retirement.admission_id,
                        worker_slot: retirement.worker_slot,
                        worker: CompilerWorkerDiagnostic::worker(&retirement.worker),
                        termination_error: retirement
                            .termination
                            .as_ref()
                            .err()
                            .map(CompilerIoDiagnostic::from_cause),
                        failure: CompilerIoDiagnostic::from_cause(&retirement.failure),
                    }
                }
                CompilerTransactionRetirement::Direct(retirement) => {
                    CompilerRetirementDiagnostic::Direct {
                        frontend: match &retirement.exit {
                            Ok(status) => CompilerWorkerDiagnostic::exit(status),
                            Err(error) => CompilerWorkerDiagnostic::WaitUnconfirmed {
                                error: CompilerIoDiagnostic::from_io(&error.source),
                            },
                        },
                        worker: retirement
                            .worker_report
                            .as_ref()
                            .map(|report| CompilerWorkerDiagnostic::worker(&report.worker)),
                    }
                }
            });
            let mut pending: Vec<_> = evidence.earlier.iter().collect();
            while let Some(close) = pending.pop() {
                summary.earlier_closes += 1;
                summary.earlier_unconfirmed += usize::from(!close.resources_retired());
                if let Self::Retired(evidence) | Self::Unconfirmed(evidence) = close {
                    pending.extend(&evidence.earlier);
                }
            }
        }
        summary
    }

    /// Action failure and physical retirement remain independent observations.
    pub fn failure_message(&self, primary: Option<&dyn std::fmt::Display>) -> String {
        let close = match self {
            Self::NotStarted => "compiler transaction was not started",
            Self::Clean => "compiler transaction closed cleanly",
            Self::Retired(_) if self.resources_retired() => {
                "compiler action retired; resources confirmed retired"
            }
            Self::Retired(_) | Self::Unconfirmed(_) => "compiler close remains unconfirmed",
        };
        match primary {
            Some(primary) => format!("{primary}; {close}"),
            None => close.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerTransactionCloseEvidence {
    pub reason: CompilerTransactionCloseReason,
    pub retirement: CompilerTransactionRetirement,
    pub earlier: Vec<CompilerTransactionClose>,
    input_custody: CompilerInputCustody,
}

impl CompilerTransactionCloseEvidence {
    pub fn new(
        reason: CompilerTransactionCloseReason,
        retirement: CompilerTransactionRetirement,
    ) -> Self {
        Self {
            reason,
            retirement,
            earlier: Vec::new(),
            input_custody: CompilerInputCustody::default(),
        }
    }
}

/// Physical input custody only; artifact selection and validation belong to the
/// caller. Descriptors preserve published /proc paths; directory owners preserve
/// path-based inputs and their companion lookup files.
#[derive(Clone, Debug, Default)]
struct CompilerInputCustody {
    files: BTreeMap<RawFd, Arc<File>>,
    directories: BTreeMap<usize, Arc<tempfile::TempDir>>,
}

impl CompilerInputCustody {
    fn insert(&mut self, file: Arc<File>) {
        self.files.entry(file.as_raw_fd()).or_insert(file);
    }

    fn insert_directory(&mut self, directory: Arc<tempfile::TempDir>) {
        self.directories
            .entry(Arc::as_ptr(&directory) as usize)
            .or_insert(directory);
    }

    fn extend(&mut self, files: Self) {
        for directory in files.directories.into_values() {
            self.insert_directory(directory);
        }
        for file in files.files.into_values() {
            self.insert(file);
        }
    }
}

impl PartialEq for CompilerInputCustody {
    fn eq(&self, other: &Self) -> bool {
        self.files.len() == other.files.len()
            && self.directories.len() == other.directories.len()
            && self.directories.iter().all(|(key, directory)| {
                other
                    .directories
                    .get(key)
                    .is_some_and(|other| Arc::ptr_eq(directory, other))
            })
            && self.files.iter().all(|(fd, file)| {
                other
                    .files
                    .get(fd)
                    .is_some_and(|other| Arc::ptr_eq(file, other))
            })
    }
}
impl Eq for CompilerInputCustody {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerTransactionCloseReason {
    AdmissionAborted(CompilerTransactionClosePhase),
    AdmissionFailed(CompilerTransactionCloseFailure),
    FailedRequest,
    Abandoned,
    Cancelled,
    EndFailed(CompilerTransactionCloseFailure),
    FrontendExitUnsuccessful,
    FrontendRetirementUnconfirmed,
    FrontendReportedFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilerTransactionClosePhase {
    IdentityHandshake,
    BeginHandshake,
    EndWrite,
    EndRead,
    DaemonEndAcknowledgement,
    DaemonDisconnect,
    FrontendWait,
    FrontendKill,
}

/// Equality preserves the identity of the retained IO cause across clones.
#[derive(Clone, Debug)]
pub struct CompilerTransactionCloseFailure {
    pub phase: CompilerTransactionClosePhase,
    pub source: Arc<io::Error>,
}

impl PartialEq for CompilerTransactionCloseFailure {
    fn eq(&self, other: &Self) -> bool {
        self.phase == other.phase && Arc::ptr_eq(&self.source, &other.source)
    }
}
impl Eq for CompilerTransactionCloseFailure {}

impl CompilerTransactionCloseFailure {
    fn new(phase: CompilerTransactionClosePhase, source: io::Error) -> Self {
        Self {
            phase,
            source: Arc::new(source),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerTransactionRetirement {
    DaemonUnobserved {
        disconnect: Option<Result<(), CompilerTransactionCloseFailure>>,
    },
    Direct(DirectCompilerRetirement),
    DaemonObserved(DaemonCompilerRetirement),
    DaemonNotStarted(DaemonUnstartedAdmission),
    DaemonEndAcknowledged(DaemonEndAcknowledgement),
}

impl From<daemon::DaemonClose> for CompilerTransactionRetirement {
    fn from(close: daemon::DaemonClose) -> Self {
        match close {
            daemon::DaemonClose::Clean(acknowledgement) => {
                Self::DaemonEndAcknowledged(acknowledgement)
            }
            daemon::DaemonClose::Retired(retirement) => Self::DaemonObserved(retirement),
            daemon::DaemonClose::NotStarted(proof) => Self::DaemonNotStarted(proof),
        }
    }
}

/// The daemon accepted this exact admission but never handed it to a worker.
/// Its inputs are released. No successful action, END or process reap is implied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaemonUnstartedAdmission {
    pub(crate) epoch: [u8; 32],
    pub(crate) admission_id: std::num::NonZeroU64,
}

/// Issued only by the sole reader after this accepted transaction's END byte
/// was sent and its acknowledgement decoded. Warm worker/slot custody remains
/// with the daemon; acknowledgement grants no compiler-action success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonEndAcknowledgement {
    pub(crate) epoch: [u8; 32],
    pub(crate) admission_id: u64,
}

/// The exact worker's retirement observation. When reaping is confirmed, its
/// warm namespace remains with the issuing daemon slot at settlement; this is
/// neither scratch deletion nor future liveness. A wait error is not confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonCompilerRetirement {
    pub(crate) epoch: [u8; 32],
    pub(crate) admission_id: u64,
    pub(crate) worker_slot: u32,
    pub(crate) worker: CompilerWorkerRetirement,
    pub(crate) termination: Result<(), CompilerIoCause>,
    pub(crate) failure: CompilerIoCause,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectCompilerRetirement {
    pub exit: Result<std::process::ExitStatus, CompilerTransactionCloseFailure>,
    pub termination: CompilerTermination,
    pub worker_report: Option<CompilerFrontendCloseReport>,
    _retained_child: Option<RetainedCompilerChild>,
}

/// Facts reported by the paired frontend; its own reap remains independent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerFrontendCloseReport {
    pub worker: CompilerWorkerRetirement,
    pub scratch: CompilerScratchRetirement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerWorkerRetirement {
    /// Acknowledged lane cleanup. Other transactions in this process may still run.
    LaneRetired(u32),
    Reaped(crate::CompilerProcessExit),
    WaitUnconfirmed(CompilerIoCause),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerScratchRetirement {
    NotObserved,
    Confirmed,
    Unconfirmed(Vec<CompilerScratchFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerScratchFailure {
    pub path: PathBuf,
    pub phase: crate::frontend::ScratchCleanupPhase,
    pub cause: CompilerIoCause,
}

/// The exact OS code and diagnostic observation cross the process boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerIoCause {
    pub raw_os_error: Option<i32>,
    pub kind: io::ErrorKind,
    pub message: String,
}

impl From<&io::Error> for CompilerIoCause {
    fn from(error: &io::Error) -> Self {
        Self {
            raw_os_error: error.raw_os_error(),
            kind: error.kind(),
            message: error.to_string(),
        }
    }
}

const FAILURE_END_MAGIC: &[u8; 8] = b"TPCEND01";
const MAX_FAILURE_END_BYTES: usize = 64 * 1024;
const MAX_SCRATCH_FAILURES: usize = 128;
pub(crate) const DIRECT_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

fn invalid_close(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl CompilerFrontendCloseReport {
    fn validate(&self) -> io::Result<()> {
        match (&self.worker, &self.scratch) {
            (
                CompilerWorkerRetirement::WaitUnconfirmed(_),
                CompilerScratchRetirement::NotObserved,
            ) => Ok(()),
            (CompilerWorkerRetirement::Reaped(status), CompilerScratchRetirement::Confirmed)
                if !status.success() =>
            {
                Ok(())
            }
            (
                CompilerWorkerRetirement::Reaped(_),
                CompilerScratchRetirement::Unconfirmed(failures),
            ) if !failures.is_empty() && failures.len() <= MAX_SCRATCH_FAILURES => Ok(()),
            _ => Err(invalid_close("contradictory compiler failure END report")),
        }
    }
}

fn append_close_bytes(output: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_FAILURE_END_BYTES.saturating_sub(output.len()) {
        return Err(invalid_close(
            "compiler failure END report exceeds total budget",
        ));
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn append_close_field(output: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    let size =
        u32::try_from(bytes.len()).map_err(|_| invalid_close("oversized compiler close field"))?;
    append_close_bytes(output, &size.to_le_bytes())?;
    append_close_bytes(output, bytes)
}

// Non-OS IO failures use a bounded typed vocabulary. OS errors retain their
// exact errno; ErrorKind is derived by the matching frontend/caller platform.
const CLOSE_IO_KINDS: &[io::ErrorKind] = &[
    io::ErrorKind::Other,
    io::ErrorKind::NotFound,
    io::ErrorKind::PermissionDenied,
    io::ErrorKind::ConnectionRefused,
    io::ErrorKind::ConnectionReset,
    io::ErrorKind::ConnectionAborted,
    io::ErrorKind::NotConnected,
    io::ErrorKind::AddrInUse,
    io::ErrorKind::AddrNotAvailable,
    io::ErrorKind::BrokenPipe,
    io::ErrorKind::AlreadyExists,
    io::ErrorKind::WouldBlock,
    io::ErrorKind::InvalidInput,
    io::ErrorKind::InvalidData,
    io::ErrorKind::TimedOut,
    io::ErrorKind::WriteZero,
    io::ErrorKind::Interrupted,
    io::ErrorKind::UnexpectedEof,
    io::ErrorKind::Unsupported,
    io::ErrorKind::OutOfMemory,
];

fn append_close_cause(output: &mut Vec<u8>, cause: &CompilerIoCause) -> io::Result<()> {
    match cause.raw_os_error {
        Some(code) => {
            if io::Error::from_raw_os_error(code).kind() != cause.kind {
                return Err(invalid_close("compiler close errno/kind mismatch"));
            }
            append_close_bytes(output, &[1])?;
            append_close_bytes(output, &code.to_le_bytes())?;
        }
        None => {
            let kind = CLOSE_IO_KINDS
                .iter()
                .position(|kind| *kind == cause.kind)
                .ok_or_else(|| invalid_close("unsupported non-OS compiler close IO kind"))?;
            append_close_bytes(output, &[0, kind as u8])?;
        }
    }
    append_close_field(output, cause.message.as_bytes())
}

pub(crate) fn write_retirement_cause(
    writer: &mut impl Write,
    cause: &CompilerIoCause,
) -> io::Result<()> {
    let mut body = Vec::new();
    append_close_cause(&mut body, cause)?;
    writer.write_all(&(body.len() as u32).to_le_bytes())?;
    writer.write_all(&body)
}

pub(crate) fn read_retirement_cause(reader: &mut impl Read) -> io::Result<CompilerIoCause> {
    let mut length = [0u8; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_FAILURE_END_BYTES {
        return Err(invalid_close("oversized retirement cause"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let mut decoder = CloseDecoder(&body);
    let cause = decoder.cause()?;
    if !decoder.0.is_empty() {
        return Err(invalid_close("trailing retirement cause"));
    }
    Ok(cause)
}

fn encode_failure_end(report: &CompilerFrontendCloseReport) -> io::Result<Vec<u8>> {
    report.validate()?;
    let mut body = Vec::new();
    match &report.worker {
        CompilerWorkerRetirement::LaneRetired(_) => {
            return Err(invalid_close("direct compiler reported lane retirement"))
        }
        CompilerWorkerRetirement::Reaped(status) => {
            append_close_bytes(&mut body, &[1])?;
            append_close_bytes(&mut body, &status.exit_status().into_raw().to_le_bytes())?;
        }
        CompilerWorkerRetirement::WaitUnconfirmed(cause) => {
            append_close_bytes(&mut body, &[2])?;
            append_close_cause(&mut body, cause)?;
        }
    }
    match &report.scratch {
        CompilerScratchRetirement::NotObserved => append_close_bytes(&mut body, &[0])?,
        CompilerScratchRetirement::Confirmed => append_close_bytes(&mut body, &[1])?,
        CompilerScratchRetirement::Unconfirmed(failures) => {
            append_close_bytes(&mut body, &[2])?;
            append_close_bytes(&mut body, &(failures.len() as u32).to_le_bytes())?;
            for failure in failures {
                let phase = match failure.phase {
                    crate::frontend::ScratchCleanupPhase::Products => 1,
                    crate::frontend::ScratchCleanupPhase::EmptyNamespace => 2,
                };
                append_close_bytes(&mut body, &[phase])?;
                append_close_field(&mut body, failure.path.as_os_str().as_bytes())?;
                append_close_cause(&mut body, &failure.cause)?;
            }
        }
    }
    Ok(body)
}

pub(crate) fn write_failure_end(
    writer: &mut impl Write,
    report: &CompilerFrontendCloseReport,
) -> io::Result<()> {
    let body = encode_failure_end(report)?;
    writer.write_all(FAILURE_END_MAGIC)?;
    writer.write_all(&(body.len() as u32).to_le_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

struct CloseDecoder<'a>(&'a [u8]);
impl<'a> CloseDecoder<'a> {
    fn take(&mut self, size: usize) -> io::Result<&'a [u8]> {
        if size > self.0.len() {
            return Err(invalid_close("truncated compiler close field"));
        }
        let (value, rest) = self.0.split_at(size);
        self.0 = rest;
        Ok(value)
    }
    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> io::Result<[u8; 4]> {
        self.take(4)?
            .try_into()
            .map_err(|_| invalid_close("truncated compiler close word"))
    }
    fn field(&mut self) -> io::Result<&'a [u8]> {
        let size = u32::from_le_bytes(self.word()?) as usize;
        self.take(size)
    }
    fn cause(&mut self) -> io::Result<CompilerIoCause> {
        let (raw_os_error, kind) = match self.byte()? {
            1 => {
                let code = i32::from_le_bytes(self.word()?);
                (Some(code), io::Error::from_raw_os_error(code).kind())
            }
            0 => {
                let code = self.byte()? as usize;
                let kind = *CLOSE_IO_KINDS
                    .get(code)
                    .ok_or_else(|| invalid_close("unknown compiler close IO kind"))?;
                (None, kind)
            }
            _ => return Err(invalid_close("unknown compiler close IO cause")),
        };
        let message = std::str::from_utf8(self.field()?)
            .map_err(|_| invalid_close("non-UTF8 compiler IO diagnostic"))?
            .to_owned();
        Ok(CompilerIoCause {
            raw_os_error,
            kind,
            message,
        })
    }
}

fn decode_failure_end(body: &[u8]) -> io::Result<CompilerFrontendCloseReport> {
    if body.len() > MAX_FAILURE_END_BYTES {
        return Err(invalid_close("oversized compiler failure END report"));
    }
    let mut decoder = CloseDecoder(body);
    let worker = match decoder.byte()? {
        1 => CompilerWorkerRetirement::Reaped(crate::CompilerProcessExit::decode(
            i32::from_le_bytes(decoder.word()?),
        )?),
        2 => CompilerWorkerRetirement::WaitUnconfirmed(decoder.cause()?),
        _ => return Err(invalid_close("unknown compiler worker retirement")),
    };
    let scratch = match decoder.byte()? {
        0 => CompilerScratchRetirement::NotObserved,
        1 => CompilerScratchRetirement::Confirmed,
        2 => {
            let count = u32::from_le_bytes(decoder.word()?) as usize;
            if count == 0 || count > MAX_SCRATCH_FAILURES {
                return Err(invalid_close("invalid scratch failure count"));
            }
            let mut failures = Vec::with_capacity(count);
            for _ in 0..count {
                let phase = match decoder.byte()? {
                    1 => crate::frontend::ScratchCleanupPhase::Products,
                    2 => crate::frontend::ScratchCleanupPhase::EmptyNamespace,
                    _ => return Err(invalid_close("unknown scratch cleanup phase")),
                };
                let path = PathBuf::from(OsString::from_vec(decoder.field()?.to_owned()));
                let cause = decoder.cause()?;
                failures.push(CompilerScratchFailure { path, phase, cause });
            }
            CompilerScratchRetirement::Unconfirmed(failures)
        }
        _ => return Err(invalid_close("unknown scratch retirement")),
    };
    if !decoder.0.is_empty() {
        return Err(invalid_close("trailing compiler failure END fields"));
    }
    let report = CompilerFrontendCloseReport { worker, scratch };
    report.validate()?;
    Ok(report)
}

fn read_failure_end(
    reader: &mut (impl Read + AsRawFd),
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> io::Result<Option<CompilerFrontendCloseReport>> {
    let accept_eof = || {
        if cancelled() {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "compiler close cancelled",
            ))
        } else if Instant::now() >= deadline {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "compiler close deadline exceeded",
            ))
        } else {
            Ok(())
        }
    };
    let mut magic = [0u8; 8];
    match process::read_exact_until(reader, &mut magic[..1], deadline, &cancelled) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            accept_eof()?;
            return Ok(None);
        }
        result => result?,
    }
    process::read_exact_until(reader, &mut magic[1..], deadline, &cancelled)?;
    if &magic != FAILURE_END_MAGIC {
        return Err(invalid_close("invalid compiler failure END magic"));
    }
    let mut length = [0u8; 4];
    process::read_exact_until(reader, &mut length, deadline, &cancelled)?;
    let size = u32::from_le_bytes(length) as usize;
    if size > MAX_FAILURE_END_BYTES {
        return Err(invalid_close(
            "compiler failure END exceeds allocation budget",
        ));
    }
    let mut body = vec![0u8; size];
    process::read_exact_until(reader, &mut body, deadline, &cancelled)?;
    let report = decode_failure_end(&body)?;
    let mut trailing = [0u8; 1];
    match process::read_exact_until(reader, &mut trailing, deadline, &cancelled) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            accept_eof()?;
            Ok(Some(report))
        }
        Err(error) => Err(error),
        Ok(()) => Err(invalid_close("trailing bytes after compiler failure END")),
    }
}

/// Retains the exact unreaped child when retirement could not be confirmed.
#[derive(Clone)]
struct RetainedCompilerChild(Arc<Mutex<Child>>);
impl std::fmt::Debug for RetainedCompilerChild {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("RetainedCompilerChild")
            .field(
                &self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .id(),
            )
            .finish()
    }
}
impl PartialEq for RetainedCompilerChild {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for RetainedCompilerChild {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerTermination {
    NotRequested,
    Requested,
    Failed(CompilerTransactionCloseFailure),
}

/// A lease on one compiler worker. Requests execute in order against one
/// resident GHC transaction. Dropping requests retirement; unresolved use may
/// retain the daemon slot and its admission until the owning process settles.
#[derive(Debug)]
pub struct CompilerTransaction {
    workload: CompileWorkload,
    identity: CompilerIdentity,
    transport: Option<TransactionTransport>,
    failed: bool,
    cancellation: Option<CompilerTransactionCancellation>,
}

/// A cloneable cancellation edge for a scoped compiler transaction. It owns
/// only the exact direct child or duplicated daemon connection armed by that
/// scope, so cancellation cannot affect a later transaction or a reused PID.
#[derive(Clone, Debug)]
pub struct CompilerTransactionCancellation {
    state: Arc<Mutex<CancellationState>>,
    host: HostAdmissionCancellation,
}

/// Logical cancellation for host admission after the compiler lease closes.
/// This retains no compiler connection or child and acquires no admission.
#[derive(Clone, Debug, Default)]
pub struct HostAdmissionCancellation {
    cancelled: Arc<AtomicBool>,
}

thread_local! {
    static HOST_ADMISSION_CHECKPOINTS: RefCell<Vec<HostCheckpointObserver>> = const { RefCell::new(Vec::new()) };
}

enum HostCheckpointObserver {
    Cancellation(HostAdmissionCancellation),
    NativeDemand(crate::NativeDemandControl),
}
impl HostCheckpointObserver {
    fn checkpoint(&self) -> io::Result<()> {
        match self {
            Self::Cancellation(observer) => observer.checkpoint(),
            Self::NativeDemand(control) => control.checkpoint(),
        }
    }
}

pub(crate) fn with_native_demand_control<T>(
    control: crate::NativeDemandControl,
    action: impl FnOnce() -> T,
) -> T {
    HOST_ADMISSION_CHECKPOINTS.with(|scopes| {
        scopes
            .borrow_mut()
            .push(HostCheckpointObserver::NativeDemand(control))
    });
    let _scope = HostCheckpointScope;
    action()
}

struct HostCheckpointScope;

impl Drop for HostCheckpointScope {
    fn drop(&mut self) {
        HOST_ADMISSION_CHECKPOINTS.with(|scopes| {
            scopes.borrow_mut().pop();
        });
    }
}

impl HostAdmissionCancellation {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn checkpoint(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "compiler host work was cancelled",
            ))
        } else {
            Ok(())
        }
    }

    /// Propagate this observer to existing synchronous host checkpoints.
    /// This scope owns no endpoint or admission and restores observers on unwind.
    /// Pass the observer explicitly when moving work to another thread; this
    /// synchronous extent does not propagate across await or thread boundaries.
    pub fn run_sync<T>(&self, action: impl FnOnce() -> T) -> T {
        HOST_ADMISSION_CHECKPOINTS.with(|scopes| {
            scopes
                .borrow_mut()
                .push(HostCheckpointObserver::Cancellation(self.clone()));
        });
        let _scope = HostCheckpointScope;
        action()
    }
}

#[derive(Debug, Default)]
struct CancellationState {
    cancelled: bool,
    cancelled_at: Option<Instant>,
    target: Option<CancellationTarget>,
}

#[derive(Debug)]
enum CancellationTarget {
    Direct(Arc<Mutex<Child>>),
    Daemon(UnixStream),
}

#[derive(Debug)]
enum TransactionTransport {
    Direct(DirectEndpoint),
    Daemon {
        transaction: daemon::DaemonTransaction,
        socket: PathBuf,
    },
}

#[derive(Debug)]
enum Transport {
    Direct(DirectEndpoint),
    Daemon { socket: PathBuf, epoch: [u8; 32] },
    Scoped,
}

impl Transport {
    fn name(&self) -> &'static str {
        match self {
            Self::Direct(_) => "direct",
            Self::Daemon { .. } => "daemon",
            Self::Scoped => "transaction",
        }
    }
}

#[derive(Debug)]
struct DirectEndpoint {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    program: OsString,
    retired: bool,
    admission_phase: CompilerTransactionClosePhase,
    #[cfg(test)]
    wait_observation_fault: bool,
}

impl DirectEndpoint {
    fn read_handshake(
        &mut self,
        bytes: &mut [u8],
        deadline: Instant,
        cancellation: Option<&CompilerTransactionCancellation>,
    ) -> io::Result<()> {
        let stdout = self.stdout.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "bound endpoint stdout is closed")
        })?;
        process::read_exact_until(stdout, bytes, deadline, || {
            cancellation.is_some_and(CompilerTransactionCancellation::is_cancelled)
        })
    }

    fn abort(&mut self) -> DirectCompilerRetirement {
        drop(self.stdin.take());
        drop(self.stdout.take());
        self.retired = true;
        #[cfg(test)]
        if self.wait_observation_fault {
            return retire_owned_child_observing(&self.child, true, || {
                Err(io::Error::other("injected retirement observation failure"))
            });
        }
        retire_owned_child(&self.child, true)
    }

    fn stdout_mut(&mut self) -> Result<&mut ChildStdout, SpawnError> {
        self.stdout.as_mut().ok_or_else(|| {
            SpawnError::indeterminate(
                self.program.clone(),
                io::Error::new(io::ErrorKind::BrokenPipe, "bound endpoint is closed"),
            )
        })
    }
}

impl CompilerTransactionCancellation {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(CancellationState::default())),
            host: HostAdmissionCancellation::new(),
        }
    }

    /// Preserve the invocation's stop relationship through post-close sealing.
    #[must_use]
    pub fn host_admission_cancellation(&self) -> HostAdmissionCancellation {
        self.host.clone()
    }

    /// Stop post-close host work without interrupting an armed compiler child.
    /// Sealing consumers only receive the read-only host observer.
    pub fn cancel_host_admission(&self) {
        self.host.cancel();
    }

    /// Interrupt the currently armed transaction, if any. Repeated calls are
    /// harmless and an arm installed after cancellation is interrupted
    /// immediately.
    pub fn cancel(&self) {
        self.cancel_host_admission();
        let target = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.cancelled = true;
            state.cancelled_at.get_or_insert_with(Instant::now);
            state.target.take()
        };
        cancel_target(target);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cancelled
    }

    pub(crate) fn retirement_deadline(&self) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cancelled_at
            .map(|started| started + DIRECT_CLOSE_TIMEOUT)
    }

    pub(crate) fn arm_daemon(&self, stream: &UnixStream) -> io::Result<()> {
        self.arm(CancellationTarget::Daemon(stream.try_clone()?));
        Ok(())
    }

    fn arm(&self, target: CancellationTarget) {
        let target = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.cancelled {
                Some(target)
            } else {
                state.target = Some(target);
                None
            }
        };
        cancel_target(target);
    }

    pub(crate) fn disarm(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .target = None;
    }
}

impl Default for CompilerTransactionCancellation {
    fn default() -> Self {
        Self::new()
    }
}

fn cancel_target(target: Option<CancellationTarget>) {
    match target {
        Some(CancellationTarget::Direct(child)) => {
            if let Ok(mut child) = child.lock() {
                // The Child remains unreaped in its owning DirectEndpoint,
                // so its PID cannot be reused before that owner observes the
                // cancellation and waits it.
                if let Err(error) = child.kill() {
                    tracing::warn!(%error, "failed to kill cancelled direct-mode compiler worker");
                }
            }
        }
        Some(CancellationTarget::Daemon(stream)) => {
            // best-effort: the daemon connection may already be closed by
            // the peer or by a concurrent cancellation.
            stream.shutdown(Shutdown::Write).ok();
        }
        None => {}
    }
}

/// Bound a direct-mode worker's exit the same way `OwnedSocket::retire`
/// bounds the daemon's own shutdown: an orderly exit is given a fixed
/// window, past which the child is killed outright rather than left to
/// wedge whoever is dropping this endpoint (this function is reachable from
/// `Drop`, where blocking forever is not an option).
fn wait_for_owned_child(child: &Arc<Mutex<Child>>) -> DirectCompilerRetirement {
    retire_owned_child(child, false)
}

fn retire_owned_child(child: &Arc<Mutex<Child>>, abort: bool) -> DirectCompilerRetirement {
    retire_owned_child_observing(child, abort, || {
        child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_wait()
    })
}

fn retire_owned_child_observing(
    child: &Arc<Mutex<Child>>,
    abort: bool,
    mut observe: impl FnMut() -> io::Result<Option<std::process::ExitStatus>>,
) -> DirectCompilerRetirement {
    let mut termination = CompilerTermination::NotRequested;
    let mut deadline = Instant::now() + Duration::from_secs(5);
    if abort {
        termination = request_child_termination(child);
    }
    loop {
        match observe().and_then(crate::CompilerProcessExit::observed) {
            Ok(Some(status)) => {
                return DirectCompilerRetirement {
                    worker_report: None,
                    exit: Ok(status.exit_status()),
                    termination,
                    _retained_child: None,
                }
            }
            Err(source) => {
                if matches!(termination, CompilerTermination::NotRequested) {
                    termination = request_child_termination(child);
                }
                return DirectCompilerRetirement {
                    worker_report: None,
                    exit: Err(CompilerTransactionCloseFailure::new(
                        CompilerTransactionClosePhase::FrontendWait,
                        source,
                    )),
                    termination,
                    _retained_child: Some(RetainedCompilerChild(Arc::clone(child))),
                };
            }
            Ok(None) => {}
        }
        if Instant::now() >= deadline {
            if matches!(termination, CompilerTermination::NotRequested) {
                termination = request_child_termination(child);
                deadline = Instant::now() + Duration::from_secs(5);
            } else {
                return DirectCompilerRetirement {
                    worker_report: None,
                    exit: Err(CompilerTransactionCloseFailure::new(
                        CompilerTransactionClosePhase::FrontendWait,
                        io::Error::new(
                            io::ErrorKind::TimedOut,
                            "direct compiler retirement remains unconfirmed",
                        ),
                    )),
                    termination,
                    _retained_child: Some(RetainedCompilerChild(Arc::clone(child))),
                };
            }
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "sync compiler owner polls bounded retirement"
        )]
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn request_child_termination(child: &Arc<Mutex<Child>>) -> CompilerTermination {
    match child
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .kill()
    {
        Ok(()) => CompilerTermination::Requested,
        Err(source) => CompilerTermination::Failed(CompilerTransactionCloseFailure::new(
            CompilerTransactionClosePhase::FrontendKill,
            source,
        )),
    }
}

impl Drop for DirectEndpoint {
    fn drop(&mut self) {
        if self.retired {
            return;
        }
        let retirement = self.abort();
        TRANSACTION_SCOPE.with(|scope| {
            if let Ok(mut scope) = scope.try_borrow_mut() {
                if let Some(scope) = scope.as_mut() {
                    scope
                        .admission_close
                        .push(CompilerTransactionCloseEvidence {
                            reason: CompilerTransactionCloseReason::AdmissionAborted(
                                self.admission_phase,
                            ),
                            retirement: CompilerTransactionRetirement::Direct(retirement.clone()),
                            earlier: Vec::new(),
                            input_custody: CompilerInputCustody::default(),
                        });
                }
            }
        });
        if retirement.exit.is_err() {
            tracing::warn!(
                ?retirement,
                "direct compiler abandonment remains unconfirmed"
            );
        }
    }
}

/// Request transport resources transferred together to the existing compiler
/// transaction before submission. They carry no artifact or selection authority.
#[derive(Default)]
pub struct CompilerInputResources {
    files: Vec<Arc<File>>,
    directories: Vec<Arc<tempfile::TempDir>>,
}
impl std::fmt::Debug for CompilerInputResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompilerInputResources")
            .field("files", &self.files.len())
            .field("directories", &self.directories.len())
            .finish()
    }
}
impl CompilerInputResources {
    pub fn file_count(&self) -> usize {
        self.files.len()
    }
    pub fn add_file(&mut self, file: Arc<File>) {
        self.files.push(file);
    }
    pub fn add_directory(&mut self, directory: Arc<tempfile::TempDir>) {
        self.directories.push(directory);
    }
    pub fn extend(&mut self, other: Self) {
        self.files.extend(other.files);
        self.directories.extend(other.directories);
    }
    pub fn retain_in_transaction(self) -> Result<(), Self> {
        TRANSACTION_SCOPE.with(|scope| {
            let mut scope = scope.borrow_mut();
            let Some(scope) = scope.as_mut() else {
                return Err(self);
            };
            for file in self.files {
                scope.input_custody.insert(file);
            }
            for directory in self.directories {
                scope.input_custody.insert_directory(directory);
            }
            Ok(())
        })
    }
}

fn daemon_admission_failure(socket: &OsStr, error: daemon::DaemonError) -> SpawnError {
    let (cause, retirement) = match error {
        daemon::DaemonError::Withdrawn { cause, retirement } => (
            cause,
            retirement.map(|failure| daemon::DaemonClose::from(*failure).into()),
        ),
        error => (
            daemon::AdmissionWithdrawal::Failed(io::Error::other(error)),
            None,
        ),
    };
    let (primary, reason) = match cause {
        daemon::AdmissionWithdrawal::Cancelled => (
            SpawnError::indeterminate_daemon(socket, daemon::DaemonError::Cancelled),
            CompilerTransactionCloseReason::Cancelled,
        ),
        daemon::AdmissionWithdrawal::Failed(source) => {
            let failure = CompilerTransactionCloseFailure::new(
                CompilerTransactionClosePhase::BeginHandshake,
                source,
            );
            (
                SpawnError::indeterminate(
                    socket,
                    io::Error::new(failure.source.kind(), Arc::clone(&failure.source)),
                ),
                CompilerTransactionCloseReason::AdmissionFailed(failure),
            )
        }
    };
    TRANSACTION_SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            scope
                .admission_close
                .push(CompilerTransactionCloseEvidence::new(
                    reason,
                    retirement.unwrap_or(CompilerTransactionRetirement::DaemonUnobserved {
                        disconnect: None,
                    }),
                ));
        }
    });
    primary
}

impl CompilerEndpoint {
    #[tracing::instrument(
        target = "exomonad_harness::timing",
        name = "compiler_endpoint.bind",
        level = "debug",
        skip_all,
        fields(inclusive = true)
    )]
    pub(crate) fn bind(cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        refuse_native_demand_reentry(&cmd.program)?;
        if TRANSACTION_SCOPE.with(|scope| scope.borrow().is_some()) {
            let identity = bind_scoped_endpoint(cmd, None, |cancellation| {
                Self::bind_unscoped_with_cancellation(cmd, cancellation)
            })?;
            return Ok(Self {
                identity,
                transport: Transport::Scoped,
            });
        }
        Self::bind_unscoped(cmd)
    }

    pub(crate) fn bind_owned(cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        refuse_native_demand_reentry(&cmd.program)?;
        let required = std::env::var_os(crate::REQUIRED_DAEMON_ENDPOINT_ENV).ok_or_else(|| {
            SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native build action requires an explicitly owned compiler service",
                ),
            )
        })?;
        if TRANSACTION_SCOPE.with(|scope| scope.borrow().is_some()) {
            let identity = bind_scoped_endpoint(cmd, Some(&required), |cancellation| {
                Self::bind_unscoped_with_required(cmd, cancellation, Some(&required))
            })?;
            return Ok(Self {
                identity,
                transport: Transport::Scoped,
            });
        }
        Self::bind_unscoped_with_required(cmd, None, Some(&required))
    }

    fn bind_unscoped(cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        Self::bind_unscoped_with_cancellation(cmd, None)
    }

    fn bind_unscoped_with_cancellation(
        cmd: &ExtractCmd,
        cancellation: Option<&CompilerTransactionCancellation>,
    ) -> Result<Self, SpawnError> {
        let required = std::env::var_os(crate::REQUIRED_DAEMON_ENDPOINT_ENV);
        Self::bind_unscoped_with_required(cmd, cancellation, required.as_deref())
    }

    pub(crate) fn from_daemon_binding(
        socket: PathBuf,
        binding: daemon::DaemonBinding,
        required: Option<&OsStr>,
    ) -> Result<Self, SpawnError> {
        let identity = binding.identity();
        if required.is_some_and(|expected| expected != OsStr::new(&identity.to_hex())) {
            return Err(SpawnError::not_submitted(
                &socket,
                io::Error::other("required compiler daemon epoch or producer changed"),
            ));
        }
        Ok(Self {
            identity,
            transport: Transport::Daemon {
                socket,
                epoch: binding.epoch,
            },
        })
    }

    fn bind_unscoped_with_required(
        cmd: &ExtractCmd,
        cancellation: Option<&CompilerTransactionCancellation>,
        required: Option<&OsStr>,
    ) -> Result<Self, SpawnError> {
        if let Some(socket) = std::env::var_os(crate::DAEMON_SOCKET_ENV) {
            let socket = PathBuf::from(socket);
            if let Ok(binding) = daemon::preflight(&socket) {
                return Self::from_daemon_binding(socket, binding, required);
            }
        }
        if required.is_some() {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::other(
                    "required owned compiler daemon is unavailable; direct fallback is forbidden",
                ),
            ));
        }
        Self::bind_launch_with_cancellation(
            LaunchSpec::direct(cmd.program.clone()),
            cancellation,
            COMPILER_HANDSHAKE_TIMEOUT,
        )
    }

    pub(crate) fn bind_direct(cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        Self::bind_launch(LaunchSpec::direct(cmd.program.clone()))
    }

    pub(crate) fn bind_nix(flake_root: &Path) -> Result<Self, SpawnError> {
        Self::bind_launch(LaunchSpec::nix(flake_root))
    }

    fn bind_launch(spec: LaunchSpec) -> Result<Self, SpawnError> {
        Self::bind_launch_with_cancellation(spec, None, COMPILER_HANDSHAKE_TIMEOUT)
    }

    fn bind_launch_with_cancellation(
        spec: LaunchSpec,
        cancellation: Option<&CompilerTransactionCancellation>,
        timeout: Duration,
    ) -> Result<Self, SpawnError> {
        refuse_native_demand_reentry(&spec.program)?;
        let mut command = process::command(&spec.program);
        command
            .args(&spec.prefix)
            .arg(BOUND_ENDPOINT_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command
            .spawn()
            .map_err(|source| SpawnError::executable_launch(spec.program.clone(), source))?;
        // Own and arm the child before any identity IO can block. The
        // cancellation target is the same unreaped child retained by this
        // endpoint, including during an abandoned async caller's binding.
        let mut direct = DirectEndpoint {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            child: Arc::new(Mutex::new(child)),
            program: spec.program.clone(),
            retired: false,
            admission_phase: CompilerTransactionClosePhase::IdentityHandshake,
            #[cfg(test)]
            wait_observation_fault: false,
        };
        if let Some(cancellation) = cancellation {
            cancellation.arm(CancellationTarget::Direct(Arc::clone(&direct.child)));
        }
        let deadline = Instant::now() + timeout;
        let mut magic = [0u8; 8];
        let mut producer = [0u8; 32];
        let mut consumed_worker = [0u8; 32];
        direct
            .read_handshake(&mut magic, deadline, cancellation)
            .map_err(|source| SpawnError::not_submitted(spec.program.clone(), source))?;
        if &magic != IDENTITY_MAGIC {
            return Err(SpawnError::not_submitted(
                spec.program.clone(),
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid compiler endpoint identity",
                ),
            ));
        }
        direct
            .read_handshake(&mut producer, deadline, cancellation)
            .map_err(|source| SpawnError::not_submitted(spec.program.clone(), source))?;
        direct
            .read_handshake(&mut consumed_worker, deadline, cancellation)
            .map_err(|source| SpawnError::not_submitted(spec.program.clone(), source))?;
        Ok(Self {
            identity: CompilerIdentity::direct(producer, consumed_worker),
            transport: Transport::Direct(direct),
        })
    }

    pub fn identity(&self) -> &CompilerIdentity {
        &self.identity
    }

    pub fn package_source_association(&self) -> Option<&CompilerPackageSourceAssociation> {
        self.identity.package_source_association()
    }

    pub fn transaction(self) -> Result<CompilerTransaction, SpawnError> {
        self.transaction_with_cancellation(CompileWorkload::Foreground, None)
    }

    pub fn transaction_for_workload(
        self,
        workload: CompileWorkload,
    ) -> Result<CompilerTransaction, SpawnError> {
        self.transaction_with_cancellation(workload, None)
    }

    fn transaction_with_cancellation(
        self,
        workload: CompileWorkload,
        cancellation: Option<CompilerTransactionCancellation>,
    ) -> Result<CompilerTransaction, SpawnError> {
        self.transaction_with_cancellation_timeout(
            workload,
            cancellation,
            COMPILER_HANDSHAKE_TIMEOUT,
        )
    }

    fn transaction_with_cancellation_timeout(
        self,
        workload: CompileWorkload,
        cancellation: Option<CompilerTransactionCancellation>,
        timeout: Duration,
    ) -> Result<CompilerTransaction, SpawnError> {
        self.transaction_with_cancellation_timeout_hint(workload, cancellation, timeout, None)
    }

    #[tracing::instrument(
        target = "exomonad_harness::timing",
        name = "compiler_transaction.begin",
        level = "debug",
        skip_all,
        fields(inclusive = true)
    )]
    fn transaction_with_cancellation_timeout_hint(
        self,
        workload: CompileWorkload,
        cancellation: Option<CompilerTransactionCancellation>,
        timeout: Duration,
        hint: Option<&CompilerWorkerLocation>,
    ) -> Result<CompilerTransaction, SpawnError> {
        refuse_native_demand_reentry(OsStr::new("compiler transaction"))?;
        let identity = self.identity.clone();
        let transport_name = self.transport.name();
        let admission_started = Instant::now();
        let transport = match self.transport {
            Transport::Direct(mut endpoint) => {
                endpoint.admission_phase = CompilerTransactionClosePhase::BeginHandshake;
                if let Some(cancellation) = &cancellation {
                    cancellation.arm(CancellationTarget::Direct(Arc::clone(&endpoint.child)));
                }
                let deadline = Instant::now() + timeout;
                let stdin = endpoint.stdin.as_mut().ok_or_else(|| {
                    SpawnError::indeterminate(
                        endpoint.program.clone(),
                        io::Error::new(io::ErrorKind::BrokenPipe, "bound endpoint is closed"),
                    )
                })?;
                stdin
                    .write_all(daemon::DIRECT_TRANSACTION)
                    .map_err(|source| {
                        SpawnError::indeterminate(endpoint.program.clone(), source)
                    })?;
                stdin.flush().map_err(|source| {
                    SpawnError::indeterminate(endpoint.program.clone(), source)
                })?;
                let mut accepted = [0u8; 1];
                endpoint
                    .read_handshake(&mut accepted, deadline, cancellation.as_ref())
                    .map_err(|source| {
                        SpawnError::indeterminate(endpoint.program.clone(), source)
                    })?;
                if accepted != [1] {
                    return Err(SpawnError::indeterminate(
                        endpoint.program.clone(),
                        io::Error::new(io::ErrorKind::InvalidData, "compiler rejected transaction"),
                    ));
                }
                TransactionTransport::Direct(endpoint)
            }
            Transport::Daemon { socket, epoch } => {
                let transaction = daemon::begin_transaction_for_workload_with_hint(
                    &socket,
                    &epoch,
                    workload,
                    cancellation.as_ref(),
                    hint,
                    timeout,
                )
                .map_err(|error| {
                    SpawnError::daemon_failure(socket.as_os_str(), error, |error| {
                        daemon_admission_failure(socket.as_os_str(), error)
                    })
                })?;
                TransactionTransport::Daemon {
                    transaction,
                    socket,
                }
            }
            Transport::Scoped => {
                return Err(SpawnError::not_submitted(
                    "compiler transaction",
                    io::Error::other("compiler transaction is already scoped"),
                ));
            }
        };
        tracing::info!(
            transport = transport_name,
            phase = "compiler_transaction_admission",
            producer = %identity.producer_hex(),
            endpoint = %identity,
            elapsed_ms = u64::try_from(admission_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            queue_ms = u64::try_from(admission_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "compiler transaction admitted"
        );
        Ok(CompilerTransaction {
            workload,
            identity,
            transport: Some(transport),
            failed: false,
            cancellation,
        })
    }

    /// Execute against this exact endpoint, retaining the original input
    /// descriptors through transaction cleanup. A scoped endpoint joins its
    /// existing owner; `NotStarted` then means this invocation opened no local
    /// transaction, and only the outer owner can establish final settlement.
    ///
    /// A standalone invocation opens and closes an explicit transaction on the
    /// already bound endpoint. Its affine sink receives close evidence once on
    /// normal finish or unwind, and must retain it without panicking. The action
    /// and independent close remain separate; an uncertain close never permits
    /// replay, even when the action returned a successful response.
    pub fn execute_with_input_files(
        self,
        cmd: &ExtractCmd,
        input_files: Vec<Arc<File>>,
        close_sink: impl FnOnce(CompilerTransactionClose),
    ) -> CompilerTransactionOutcome<Result<ExtractRun, SpawnError>> {
        self.invoke_with_input_files(cmd, input_files, close_sink, |endpoint| {
            endpoint.execute(cmd)
        })
    }

    pub fn execute_with_input_resources(
        self,
        cmd: &ExtractCmd,
        resources: CompilerInputResources,
        close_sink: impl FnOnce(CompilerTransactionClose),
    ) -> CompilerTransactionOutcome<Result<ExtractRun, SpawnError>> {
        self.invoke_with_input_resources(
            cmd,
            resources.files,
            resources.directories,
            close_sink,
            |endpoint| endpoint.execute(cmd),
        )
    }

    /// Keep path-based compiler inputs under their issuing temporary directory.
    /// A confirmed close releases the directory; uncertain close evidence owns
    /// it until the last observer releases that evidence.
    pub fn execute_with_input_directories(
        self,
        cmd: &ExtractCmd,
        input_directories: Vec<Arc<tempfile::TempDir>>,
        close_sink: impl FnOnce(CompilerTransactionClose),
    ) -> CompilerTransactionOutcome<Result<ExtractRun, SpawnError>> {
        self.invoke_with_input_resources(
            cmd,
            Vec::new(),
            input_directories,
            close_sink,
            |endpoint| endpoint.execute(cmd),
        )
    }

    fn invoke_with_input_files<T>(
        self,
        cmd: &ExtractCmd,
        input_files: Vec<Arc<File>>,
        close_sink: impl FnOnce(CompilerTransactionClose),
        action: impl FnOnce(CompilerEndpoint) -> Result<T, SpawnError>,
    ) -> CompilerTransactionOutcome<Result<T, SpawnError>> {
        self.invoke_with_input_resources(cmd, input_files, Vec::new(), close_sink, action)
    }

    fn invoke_with_input_resources<T>(
        self,
        cmd: &ExtractCmd,
        input_files: Vec<Arc<File>>,
        input_directories: Vec<Arc<tempfile::TempDir>>,
        close_sink: impl FnOnce(CompilerTransactionClose),
        action: impl FnOnce(CompilerEndpoint) -> Result<T, SpawnError>,
    ) -> CompilerTransactionOutcome<Result<T, SpawnError>> {
        let invoke = || {
            let endpoint = self.join_transaction_scope(cmd)?;
            TRANSACTION_SCOPE.with(|scope| {
                let mut scope = scope.borrow_mut();
                let scope = scope.as_mut().expect("owned compiler invocation scope");
                for file in input_files {
                    scope.input_custody.insert(file);
                }
                for directory in input_directories {
                    scope.input_custody.insert_directory(directory);
                }
            });
            action(endpoint)
        };
        if TRANSACTION_SCOPE.with(|scope| scope.borrow().is_some()) {
            CompilerTransactionOutcome {
                action: invoke(),
                close: CompilerTransactionClose::NotStarted,
            }
        } else {
            with_compiler_transaction_for_workload(cmd.request.workload(), close_sink, invoke)
        }
    }

    /// Adopt an already bound endpoint only when this scope has no compiler
    /// selection. Borrowed endpoints continue through their original owner.
    fn join_transaction_scope(self, cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        refuse_native_demand_reentry(&cmd.program)?;
        if matches!(self.transport, Transport::Scoped) {
            return Ok(self);
        }
        let (workload, cancellation) = TRANSACTION_SCOPE.with(|scope| {
            let scope = scope.borrow();
            let state = scope.as_ref().expect("owned compiler invocation scope");
            if !matches!(state.compiler, ScopedCompiler::Unbound) {
                return Err(SpawnError::not_submitted(
                    &cmd.program,
                    io::Error::other("compiler scope already owns a bound endpoint"),
                ));
            }
            Ok((state.workload, state.cancellation.clone()))
        })?;
        if cancellation
            .as_ref()
            .is_some_and(CompilerTransactionCancellation::is_cancelled)
        {
            return Err(SpawnError::cancelled_before_submission(&cmd.program));
        }
        let identity = self.identity.clone();
        let transaction = self.transaction_with_cancellation(workload, cancellation)?;
        TRANSACTION_SCOPE.with(|scope| {
            scope.borrow_mut().as_mut().expect("owning scope").compiler = ScopedCompiler::Active {
                transaction,
                program: cmd.program.clone(),
            };
        });
        Ok(Self {
            identity,
            transport: Transport::Scoped,
        })
    }

    /// Execute World preparation with the exact held input owner's narrow
    /// dependency resolver. The outer scope retains input/END custody.
    pub fn execute_with_native_demand<S: crate::NativeDemandSession>(
        self,
        cmd: &ExtractCmd,
        mut session: S,
    ) -> S::Outcome {
        let result = (|| {
            let owner = session.owner();
            if !matches!(self.transport, Transport::Scoped) {
                return Err(SpawnError::not_submitted(
                    &cmd.program,
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "native demand requires an explicit compiler transaction scope",
                    ),
                ));
            }
            refuse_native_demand_reentry(&cmd.program)?;
            ensure_scoped_transaction(cmd, &self.identity)?;
            let mut lease = NativeTransactionLease::take(cmd)?;
            lease
                .transaction
                .as_mut()
                .expect("leased transaction")
                .execute_native_borrowed(cmd, owner, &mut session)
        })();
        // The lease restores the transaction before semantic completion. Neither
        // resolution nor completion holds the enclosing scope's RefMut.
        session.complete(result)
    }

    /// Execute `cmd` through the producer captured by this endpoint.
    pub fn execute(mut self, cmd: &ExtractCmd) -> Result<ExtractRun, SpawnError> {
        refuse_native_demand_reentry(&cmd.program)?;
        if cmd.request.requires_native_demand() {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "World preparation requires native demand exchange capability",
                ),
            ));
        }
        if cmd.request.is_exact_inputs() && !matches!(self.transport, Transport::Scoped) {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "exact input acquisition requires a pinned compiler transaction",
                ),
            ));
        }
        let cwd = std::env::current_dir()
            .map_err(|source| SpawnError::not_submitted("current directory", source))?;
        // Both sides retain the same input digest. Daemon acceptance adds
        // an exact invocation identity in the transport-owned request event.
        let physical_execution = if matches!(self.transport, Transport::Direct(_)) {
            Some(format!(
                "{}:{}",
                std::process::id(),
                PHYSICAL_REQUEST_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ))
        } else {
            None
        };
        let mut request_correlation = daemon::compile_request_correlation(&cwd, &cmd.request);
        let span = tracing::info_span!(
            "compile_request",
            compile_request = %request_correlation,
            request_mode = %cmd.request.mode(),
            execution_layer = match self.transport { Transport::Scoped => "transaction_wrapper", Transport::Direct(_) => "physical", Transport::Daemon { .. } => "endpoint_submission" },
            physical_execution = physical_execution.as_deref(),
            transport = self.transport.name(),
            producer = %self.identity.producer_hex(),
            endpoint = %self.identity,
        );
        let _entered = span.enter();
        let start = Instant::now();
        let mut worker_location = None;
        let output = match &mut self.transport {
            Transport::Direct(endpoint) => {
                let request = daemon::encode_request(&cwd, &cmd.request);
                let mut stdin = endpoint.stdin.take().ok_or_else(|| {
                    SpawnError::indeterminate(
                        endpoint.program.clone(),
                        io::Error::new(io::ErrorKind::BrokenPipe, "bound endpoint is closed"),
                    )
                })?;
                stdin.write_all(&request).map_err(|source| {
                    SpawnError::indeterminate(endpoint.program.clone(), source)
                })?;
                stdin.flush().map_err(|source| {
                    SpawnError::indeterminate(endpoint.program.clone(), source)
                })?;
                drop(stdin);
                crate::EXTRACT_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                daemon::decode_output(endpoint.stdout_mut()?).map_err(|error| {
                    SpawnError::indeterminate_daemon(endpoint.program.clone(), error)
                })?
            }
            Transport::Daemon { socket, epoch } => {
                match daemon::execute(socket, epoch, &cwd, &cmd.request) {
                    Ok(output) => {
                        crate::EXTRACT_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        output
                    }
                    Err(error) => {
                        if error.was_accepted() {
                            crate::EXTRACT_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                        return Err(SpawnError::daemon_failure(
                            socket.as_os_str(),
                            error,
                            |error| SpawnError::indeterminate_daemon(socket.as_os_str(), error),
                        ));
                    }
                }
            }
            Transport::Scoped => {
                ensure_scoped_transaction(cmd, &self.identity)?;
                TRANSACTION_SCOPE.with(|scope| {
                    let mut scope = scope.borrow_mut();
                    let Some(ScopedCompiler::Active { transaction, .. }) =
                        scope.as_mut().map(|state| &mut state.compiler)
                    else {
                        return Err(SpawnError::indeterminate(
                            "compiler transaction",
                            io::Error::other("compiler transaction scope ended before execution"),
                        ));
                    };
                    transaction.execute(cmd).map(|run| {
                        request_correlation = run.request_correlation;
                        worker_location = run.worker_location;
                        run.output
                    })
                })?
            }
        };
        Ok(ExtractRun {
            worker_location,
            request_correlation,
            output,
            elapsed: start.elapsed(),
        })
    }
}

/// A daemon preflight retains identity without acquiring a worker or CPU grant.
/// Direct identity handshakes own a child and keep their existing admission path.
#[derive(Clone)]
struct BoundDaemonEndpoint {
    identity: CompilerIdentity,
    socket: PathBuf,
    epoch: [u8; 32],
    program: OsString,
}

enum ScopedCompiler {
    Unbound,
    DaemonBound(BoundDaemonEndpoint),
    Active {
        transaction: CompilerTransaction,
        program: OsString,
    },
    /// The exact active transaction is temporarily held by NativeTransactionLease.
    /// Scope identity and input custody stay available to resolver completion.
    Executing {
        identity: CompilerIdentity,
        program: OsString,
        daemon: bool,
        rejected: bool,
    },
    /// An uncertain BEGIN cannot be retried by a later borrowed endpoint.
    AdmissionFailed(BoundDaemonEndpoint),
}

impl ScopedCompiler {
    fn identity_and_program(&self) -> Option<(&CompilerIdentity, &OsStr)> {
        match self {
            Self::Unbound => None,
            Self::DaemonBound(bound) | Self::AdmissionFailed(bound) => {
                Some((&bound.identity, &bound.program))
            }
            Self::Active {
                transaction,
                program,
            } => Some((&transaction.identity, program)),
            Self::Executing {
                identity, program, ..
            } => Some((identity, program)),
        }
    }
}

struct TransactionScope {
    origin: CompilerTransactionOrigin,
    workload: CompileWorkload,
    compiler: ScopedCompiler,
    cancellation: Option<CompilerTransactionCancellation>,
    admission_close: Vec<CompilerTransactionCloseEvidence>,
    reported_close: Vec<CompilerTransactionClose>,
    input_custody: CompilerInputCustody,
}

/// Temporarily borrows the active compiler without borrowing its enclosing
/// scope across resolver callbacks. Drop restores it before the original scope
/// guard can settle END or input custody, including during unwinding.
struct NativeTransactionLease {
    transaction: Option<CompilerTransaction>,
    program: OsString,
}

impl NativeTransactionLease {
    fn take(cmd: &ExtractCmd) -> Result<Self, SpawnError> {
        TRANSACTION_SCOPE.with(|scope| {
            let mut scope = scope.borrow_mut();
            let Some(scope) = scope.as_mut() else {
                return Err(SpawnError::indeterminate(
                    &cmd.program,
                    io::Error::other("compiler scope ended before native demand execution"),
                ));
            };
            let ScopedCompiler::Active {
                transaction,
                program,
            } = &scope.compiler
            else {
                return Err(SpawnError::indeterminate(
                    &cmd.program,
                    io::Error::other("compiler scope has no available native transaction"),
                ));
            };
            let executing = ScopedCompiler::Executing {
                identity: transaction.identity.clone(),
                program: program.clone(),
                daemon: matches!(
                    &transaction.transport,
                    Some(TransactionTransport::Daemon { .. })
                ),
                rejected: false,
            };
            let ScopedCompiler::Active {
                transaction,
                program,
            } = std::mem::replace(&mut scope.compiler, executing)
            else {
                unreachable!("active transaction checked before leasing")
            };
            Ok(Self {
                transaction: Some(transaction),
                program,
            })
        })
    }
}

impl Drop for NativeTransactionLease {
    fn drop(&mut self) {
        let Some(mut transaction) = self.transaction.take() else {
            return;
        };
        TRANSACTION_SCOPE.with(|scope| {
            let mut scope = scope.borrow_mut();
            let scope = scope
                .as_mut()
                .expect("native lease retains its enclosing compiler scope");
            let ScopedCompiler::Executing {
                identity,
                program,
                rejected,
                ..
            } = &scope.compiler
            else {
                unreachable!("native lease restores only its exact executing transaction");
            };
            assert_eq!(identity, &transaction.identity);
            assert_eq!(program, &self.program);
            transaction.failed |= *rejected;
            scope.compiler = ScopedCompiler::Active {
                transaction,
                program: std::mem::take(&mut self.program),
            };
        });
    }
}

thread_local! {
    static TRANSACTION_SCOPE: RefCell<Option<TransactionScope>> = const { RefCell::new(None) };
}

/// A typed artifact response failed validation after the worker accepted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilerResponseRejection {
    Malformed,
    ProvenanceMismatch,
    UnreadableOutput,
}

impl std::fmt::Display for CompilerResponseRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed accepted compiler response",
            Self::ProvenanceMismatch => "accepted compiler response provenance differs",
            Self::UnreadableOutput => "accepted compiler response output is unreadable",
        })
    }
}

impl std::error::Error for CompilerResponseRejection {}

/// Keep refusal and cleanup on the transaction that actually produced the
/// rejected bytes. Its next request is poisoned; END retains all input custody.
pub fn reject_compiler_response(reason: CompilerResponseRejection) -> SpawnError {
    TRANSACTION_SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow_mut().as_mut() {
            match &mut scope.compiler {
                ScopedCompiler::Active { transaction, .. } => transaction.failed = true,
                ScopedCompiler::Executing { rejected, .. } => *rejected = true,
                ScopedCompiler::Unbound
                | ScopedCompiler::DaemonBound(_)
                | ScopedCompiler::AdmissionFailed(_) => {}
            }
        }
    });
    SpawnError::with_cause(
        "compiler response",
        crate::SpawnErrorCauseKind::ResponseRejection(reason),
        crate::SubmissionStatus::Indeterminate,
    )
}

/// A response refusal retaining the error from the decoder or output reader.
/// The reason describes the boundary; the cause keeps its original type and I/O kind.
#[derive(Debug)]
pub struct CompilerResponseFailure {
    reason: CompilerResponseRejection,
    cause: io::Error,
}

impl CompilerResponseFailure {
    pub fn reason(&self) -> CompilerResponseRejection {
        self.reason
    }

    pub fn cause(&self) -> &io::Error {
        &self.cause
    }
}

impl std::fmt::Display for CompilerResponseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason, self.cause)
    }
}

impl std::error::Error for CompilerResponseFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

/// Refuse the accepted response on its original transaction without discarding
/// the decoder or filesystem failure. The refusal grants no retry permission.
pub fn reject_compiler_response_with_cause(
    reason: CompilerResponseRejection,
    cause: io::Error,
) -> SpawnError {
    let mut rejection = reject_compiler_response(reason);
    rejection.source = crate::SpawnErrorCause {
        inner: crate::SpawnErrorCauseKind::ResponseFailure(CompilerResponseFailure {
            reason,
            cause,
        }),
    };
    rejection
}

/// Retain an input descriptor through the enclosing compiler transaction's END
/// acknowledgement. An unconfirmed close carries it with the close evidence.
/// This grants no artifact authority and never duplicates the descriptor.
///
/// Returns false outside a scoped transaction, without acquiring custody. An
/// explicit transaction's caller must retain inputs through `finish`; an
/// indeterminate one-shot failure is not proof that the worker has stopped.
#[must_use]
pub fn retain_compiler_input_file(file: Arc<File>) -> bool {
    TRANSACTION_SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let Some(scope) = scope.as_mut() else {
            return false;
        };
        scope.input_custody.insert(file);
        true
    })
}

/// Retain path-based inputs and outputs until the enclosing END settles.
/// An unconfirmed close carries the original directory owner in its evidence.
#[must_use]
pub fn retain_compiler_input_directory(directory: Arc<tempfile::TempDir>) -> bool {
    TRANSACTION_SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let Some(scope) = scope.as_mut() else {
            return false;
        };
        scope.input_custody.insert_directory(directory);
        true
    })
}

/// Check cooperative host work against its enclosing compiler cancellation owner.
/// Unscoped work is allowed. An interrupted checkpoint leaves accepted requests
/// and transaction cleanup custody with the existing scope.
pub fn compiler_host_checkpoint() -> io::Result<()> {
    HOST_ADMISSION_CHECKPOINTS.with(|scopes| {
        scopes
            .borrow()
            .iter()
            .try_for_each(HostCheckpointObserver::checkpoint)
    })
}

fn refuse_native_demand_reentry(program: &OsStr) -> Result<(), SpawnError> {
    let resolving = HOST_ADMISSION_CHECKPOINTS.with(|scopes| {
        scopes
            .borrow()
            .iter()
            .any(|observer| matches!(observer, HostCheckpointObserver::NativeDemand(_)))
    });
    if resolving {
        return Err(SpawnError::not_submitted(
            program,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "native demand resolution cannot start nested compiler work",
            ),
        ));
    }
    Ok(())
}

fn bind_scoped_endpoint(
    cmd: &ExtractCmd,
    required_owned: Option<&OsStr>,
    bind: impl FnOnce(Option<&CompilerTransactionCancellation>) -> Result<CompilerEndpoint, SpawnError>,
) -> Result<CompilerIdentity, SpawnError> {
    refuse_native_demand_reentry(&cmd.program)?;
    let existing = TRANSACTION_SCOPE.with(|scope| {
        let scope = scope.borrow();
        let state = scope.as_ref()?;
        let (identity, program) = state.compiler.identity_and_program()?;
        Some((
            identity.clone(),
            program.to_owned(),
            matches!(&state.compiler, ScopedCompiler::AdmissionFailed(_)),
            match &state.compiler {
                ScopedCompiler::DaemonBound(_) | ScopedCompiler::AdmissionFailed(_) => true,
                ScopedCompiler::Active { transaction, .. } => matches!(
                    &transaction.transport,
                    Some(TransactionTransport::Daemon { .. })
                ),
                ScopedCompiler::Executing { daemon, .. } => *daemon,
                ScopedCompiler::Unbound => false,
            },
        ))
    });
    if let Some((identity, program, failed, daemon)) = existing {
        if failed {
            return Err(SpawnError::indeterminate(
                &cmd.program,
                io::Error::other("compiler transaction cannot continue after uncertain admission"),
            ));
        }
        if program != cmd.program {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "compiler transaction cannot switch compiler producers",
                ),
            ));
        }
        if required_owned
            .is_some_and(|expected| !daemon || expected != OsStr::new(&identity.to_hex()))
        {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::other("active compiler scope differs from the required owned service"),
            ));
        }
        return Ok(identity);
    }
    let (workload, cancellation) = TRANSACTION_SCOPE
        .with(|scope| {
            scope
                .borrow()
                .as_ref()
                .map(|state| (state.workload, state.cancellation.clone()))
        })
        .ok_or_else(|| {
            SpawnError::not_submitted(
                &cmd.program,
                io::Error::other("compiler transaction scope ended before binding"),
            )
        })?;
    if cancellation
        .as_ref()
        .is_some_and(CompilerTransactionCancellation::is_cancelled)
    {
        return Err(SpawnError::cancelled_before_submission(&cmd.program));
    }
    let endpoint = bind(cancellation.as_ref())?;
    let identity = endpoint.identity.clone();
    let compiler = match endpoint {
        CompilerEndpoint {
            identity,
            transport: Transport::Daemon { socket, epoch },
        } => ScopedCompiler::DaemonBound(BoundDaemonEndpoint {
            identity,
            socket,
            epoch,
            program: cmd.program.clone(),
        }),
        endpoint => ScopedCompiler::Active {
            transaction: endpoint.transaction_with_cancellation(workload, cancellation)?,
            program: cmd.program.clone(),
        },
    };
    TRANSACTION_SCOPE.with(|scope| -> Result<(), SpawnError> {
        let mut scope = scope.borrow_mut();
        let state = scope.as_mut().ok_or_else(|| {
            SpawnError::indeterminate(
                "compiler transaction",
                io::Error::other("compiler transaction scope ended while binding"),
            )
        })?;
        state.compiler = compiler;
        Ok(())
    })?;
    Ok(identity)
}

fn ensure_scoped_transaction(
    cmd: &ExtractCmd,
    expected: &CompilerIdentity,
) -> Result<(), SpawnError> {
    let (bound, workload, cancellation) = TRANSACTION_SCOPE.with(|scope| {
        let scope = scope.borrow();
        let state = scope.as_ref().ok_or_else(|| {
            SpawnError::indeterminate(
                "compiler transaction",
                io::Error::other("compiler transaction scope ended before execution"),
            )
        })?;
        let Some((identity, program)) = state.compiler.identity_and_program() else {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::other("borrowed endpoint has no bound compiler owner"),
            ));
        };
        if identity != expected || program != cmd.program.as_os_str() {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "borrowed endpoint differs from its bound compiler owner",
                ),
            ));
        }
        match &state.compiler {
            ScopedCompiler::DaemonBound(bound) => Ok((
                Some(bound.clone()),
                state.workload,
                state.cancellation.clone(),
            )),
            ScopedCompiler::Active { .. } => Ok((None, state.workload, state.cancellation.clone())),
            ScopedCompiler::Executing { .. } => Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "compiler transaction is executing native resolution",
                ),
            )),
            ScopedCompiler::AdmissionFailed(_) => Err(SpawnError::indeterminate(
                &cmd.program,
                io::Error::other("compiler transaction cannot continue after uncertain admission"),
            )),
            ScopedCompiler::Unbound => unreachable!("bound identity checked"),
        }
    })?;
    let Some(bound) = bound else {
        return Ok(());
    };
    if cancellation
        .as_ref()
        .is_some_and(CompilerTransactionCancellation::is_cancelled)
    {
        return Err(SpawnError::cancelled_before_submission(&cmd.program));
    }
    // Use the authenticated socket/epoch captured before host preparation. A
    // rejected epoch returns to the caller; it never selects a new producer.
    let endpoint = CompilerEndpoint {
        identity: bound.identity.clone(),
        transport: Transport::Daemon {
            socket: bound.socket.clone(),
            epoch: bound.epoch,
        },
    };
    match endpoint.transaction_with_cancellation_timeout_hint(
        workload,
        cancellation,
        COMPILER_HANDSHAKE_TIMEOUT,
        cmd.worker_affinity_hint.as_ref(),
    ) {
        Ok(transaction) => TRANSACTION_SCOPE.with(|scope| {
            scope.borrow_mut().as_mut().expect("owning scope").compiler = ScopedCompiler::Active {
                transaction,
                program: bound.program,
            };
            Ok(())
        }),
        Err(error) => {
            if !error.definitely_unsubmitted() {
                TRANSACTION_SCOPE.with(|scope| {
                    scope.borrow_mut().as_mut().expect("owning scope").compiler =
                        ScopedCompiler::AdmissionFailed(bound);
                });
            }
            Err(error)
        }
    }
}

struct TransactionScopeGuard<C: FnOnce(CompilerTransactionClose)> {
    close_sink: Option<C>,
}

#[tracing::instrument(
    target = "exomonad_harness::timing",
    name = "compiler_transaction.finish_scope",
    level = "debug",
    skip_all,
    fields(abandoned, inclusive = true)
)]
fn finish_scope(abandoned: bool) -> CompilerTransactionClose {
    let Some(scope) = TRANSACTION_SCOPE.with(|scope| scope.borrow_mut().take()) else {
        return CompilerTransactionClose::NotStarted;
    };
    let close = match scope.compiler {
        ScopedCompiler::Active {
            mut transaction, ..
        } if abandoned => transaction.abandon(),
        ScopedCompiler::Active { transaction, .. } => transaction.finish(),
        ScopedCompiler::Executing { .. } => {
            unreachable!("native transaction lease restores before scope close")
        }
        ScopedCompiler::Unbound
        | ScopedCompiler::DaemonBound(_)
        | ScopedCompiler::AdmissionFailed(_) => {
            if let Some(cancellation) = scope.cancellation {
                cancellation.disarm();
            }
            CompilerTransactionClose::NotStarted
        }
    };
    let mut close = scope
        .admission_close
        .into_iter()
        .fold(close, |combined, evidence| {
            combined.merge(CompilerTransactionClose::abnormal(evidence))
        });
    for observed in scope.reported_close {
        close = close.merge(observed);
    }
    if let CompilerTransactionClose::Unconfirmed(evidence) = &mut close {
        evidence.input_custody.extend(scope.input_custody);
    }
    close
}

impl<C: FnOnce(CompilerTransactionClose)> TransactionScopeGuard<C> {
    fn finish(mut self) -> CompilerTransactionClose {
        let close = finish_scope(false);
        if let Some(sink) = self.close_sink.take() {
            sink(close.clone());
        }
        close
    }
}

impl<C: FnOnce(CompilerTransactionClose)> Drop for TransactionScopeGuard<C> {
    fn drop(&mut self) {
        if let Some(sink) = self.close_sink.take() {
            // The owning sink retains exact retirement custody even during unwind.
            sink(finish_scope(true));
        }
    }
}

/// Run synchronous compiler preparation calls against one pinned worker.
/// The affine close sink is armed before the first action and invoked once on
/// normal finish or abandonment. It must retain close evidence without panicking
/// or performing asynchronous work. Cleanup never replaces the action result.
pub fn with_compiler_transaction<T>(
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionOutcome<T> {
    with_compiler_transaction_inner(CompileWorkload::Foreground, None, close_sink, action)
        .into_outcome()
}

/// As [`with_compiler_transaction`], with an external cancellation edge that
/// may be triggered when the async owner of the blocking preparation is dropped.
pub fn with_compiler_transaction_cancellable<T>(
    cancellation: CompilerTransactionCancellation,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionOutcome<T> {
    with_compiler_transaction_inner(
        CompileWorkload::Foreground,
        Some(cancellation),
        close_sink,
        action,
    )
    .into_outcome()
}

/// Declare the workload before execution admits the pinned daemon transaction.
/// Binding observes its authenticated identity without reserving capacity.
/// Invoke inside the blocking compiler task; the typed class is not propagated
/// implicitly across async or OS-thread boundaries.
pub fn with_compiler_transaction_for_workload<T>(
    workload: CompileWorkload,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionOutcome<T> {
    with_compiler_transaction_inner(workload, None, close_sink, action).into_outcome()
}

pub fn with_compiler_transaction_cancellable_for_workload<T>(
    workload: CompileWorkload,
    cancellation: CompilerTransactionCancellation,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionOutcome<T> {
    with_compiler_transaction_inner(workload, Some(cancellation), close_sink, action).into_outcome()
}

/// Run preparation and issue its exact settled product after END. Reporting
/// observations passed by nested work can only strengthen uncertainty; they
/// cannot replace the action or remove an earlier unconfirmed close.
/// The close sink receives the same aggregate during normal return or unwind.
pub fn settle_compiler_transaction_cancellable_for_workload<T>(
    workload: CompileWorkload,
    cancellation: CompilerTransactionCancellation,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce(&mut dyn FnMut(CompilerTransactionClose)) -> T,
) -> CompilerTransactionSettled<T> {
    with_compiler_transaction_inner(workload, Some(cancellation), close_sink, || {
        action(&mut |close| {
            TRANSACTION_SCOPE.with(|scope| {
                scope
                    .borrow_mut()
                    .as_mut()
                    .expect("reporting inside the owning compiler transaction")
                    .reported_close
                    .push(close);
            });
        })
    })
}

pub fn settle_compiler_transaction_cancellable<T>(
    cancellation: CompilerTransactionCancellation,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionSettled<T> {
    settle_compiler_transaction_cancellable_for_workload(
        CompileWorkload::Foreground,
        cancellation,
        close_sink,
        |_| action(),
    )
}

#[tracing::instrument(
    target = "exomonad_harness::timing",
    name = "compiler_transaction.scope",
    level = "debug",
    skip_all,
    fields(inclusive = true)
)]
fn with_compiler_transaction_inner<T>(
    workload: CompileWorkload,
    cancellation: Option<CompilerTransactionCancellation>,
    close_sink: impl FnOnce(CompilerTransactionClose),
    action: impl FnOnce() -> T,
) -> CompilerTransactionSettled<T> {
    let origin = CompilerTransactionOrigin(Arc::new(()));
    let host_admission = cancellation
        .as_ref()
        .map(CompilerTransactionCancellation::host_admission_cancellation);
    TRANSACTION_SCOPE.with(|scope| {
        assert!(
            scope.borrow().is_none(),
            "compiler transaction scopes cannot nest"
        );
        *scope.borrow_mut() = Some(TransactionScope {
            origin: origin.clone(),
            workload,
            compiler: ScopedCompiler::Unbound,
            cancellation,
            admission_close: Vec::new(),
            reported_close: Vec::new(),
            input_custody: CompilerInputCustody::default(),
        });
    });
    let guard = TransactionScopeGuard {
        close_sink: Some(close_sink),
    };
    let action = match &host_admission {
        Some(observer) => observer.run_sync(action),
        None => action(),
    };
    let close = guard.finish();
    CompilerTransactionSettled {
        origin,
        host_admission,
        outcome: CompilerTransactionOutcome { action, close },
    }
}

impl CompilerTransaction {
    pub fn identity(&self) -> &CompilerIdentity {
        &self.identity
    }

    pub fn execute(&mut self, cmd: &ExtractCmd) -> Result<ExtractRun, SpawnError> {
        refuse_native_demand_reentry(&cmd.program)?;
        if self.failed {
            return Err(SpawnError::indeterminate(
                "compiler transaction",
                io::Error::other("compiler transaction cannot continue after a failed request"),
            ));
        }
        let result = self.execute_inner(cmd).and_then(|run| {
            cmd.request
                .validate_exact_inputs_response(&run.output)
                .map_err(|error| {
                    SpawnError::indeterminate(
                        &cmd.program,
                        io::Error::new(io::ErrorKind::InvalidData, error),
                    )
                })?;
            Ok(run)
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn execute_with_native_demand<S: crate::NativeDemandSession>(
        &mut self,
        cmd: &ExtractCmd,
        mut session: S,
    ) -> S::Outcome {
        let result = (|| {
            let owner = session.owner();
            refuse_native_demand_reentry(&cmd.program)?;
            self.execute_native_borrowed(cmd, owner, &mut session)
        })();
        session.complete(result)
    }

    fn execute_native_borrowed(
        &mut self,
        cmd: &ExtractCmd,
        owner: crate::NativeDemandOwner,
        resolver: &mut dyn crate::NativeDemandResolver,
    ) -> Result<ExtractRun, SpawnError> {
        if self.failed {
            return Err(SpawnError::indeterminate(
                "compiler transaction",
                io::Error::other("compiler transaction cannot continue after a failed request"),
            ));
        }
        let mut exchange = crate::native_demand::Exchange::new(owner)
            .map_err(|source| SpawnError::indeterminate(&cmd.program, source))?;
        // A resolver may unwind and its caller may catch that panic inside the
        // scope. Until normal completion, the worker still awaits this reply.
        self.failed = true;
        let result = self.execute_inner_with_native(cmd, Some((&mut exchange, resolver)));
        if result.is_ok() {
            self.failed = false;
        }
        result
    }

    fn execute_inner(&mut self, cmd: &ExtractCmd) -> Result<ExtractRun, SpawnError> {
        if cmd.request.requires_native_demand() {
            return Err(SpawnError::not_submitted(
                &cmd.program,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "World preparation requires native demand exchange capability",
                ),
            ));
        }
        self.execute_inner_with_native(cmd, None)
    }

    fn execute_inner_with_native(
        &mut self,
        cmd: &ExtractCmd,
        mut native: Option<(
            &mut crate::native_demand::Exchange,
            &mut dyn crate::NativeDemandResolver,
        )>,
    ) -> Result<ExtractRun, SpawnError> {
        let mut cmd = cmd.clone();
        cmd.request.set_workload(self.workload);
        let cwd = std::env::current_dir()
            .map_err(|source| SpawnError::indeterminate("current directory", source))?;
        let start = Instant::now();
        // The surrounding transaction already crossed its acceptance fence.
        // Count the logical request before transport so a lost response (or
        // an ambiguous partial write) cannot disappear from structural
        // compiler-request accounting.
        crate::EXTRACT_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let transport = self.transport.as_mut().ok_or_else(|| {
            SpawnError::indeterminate(
                "compiler transaction",
                io::Error::other("compiler transaction is closed"),
            )
        })?;
        let request_correlation = daemon::compile_request_correlation(&cwd, &cmd.request);
        let span = tracing::info_span!(
            "compile_request",
            compile_request = %request_correlation,
            request_mode = %cmd.request.mode(),
            execution_layer = if matches!(transport, TransactionTransport::Direct(_)) { "physical" } else { "endpoint_submission" },
            physical_execution = if matches!(transport, TransactionTransport::Direct(_)) { Some(format!("{}:{}", std::process::id(), PHYSICAL_REQUEST_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed))) } else { None }.as_deref(),
            transport = match transport {
                TransactionTransport::Direct(_) => "direct",
                TransactionTransport::Daemon { .. } => "daemon",
            },
            transaction = true,
            producer = %self.identity.producer_hex(),
            endpoint = %self.identity,
        );
        let _entered = span.enter();
        let mut worker_location = None;
        let output = match transport {
            TransactionTransport::Direct(endpoint) => {
                let request = daemon::encode_request(&cwd, &cmd.request);
                let stdin = endpoint.stdin.as_mut().ok_or_else(|| {
                    SpawnError::indeterminate(
                        endpoint.program.clone(),
                        io::Error::new(io::ErrorKind::BrokenPipe, "compiler transaction is closed"),
                    )
                })?;
                let send = |writer: &mut dyn Write| -> io::Result<()> {
                    writer.write_all(&[if native.is_some() {
                        crate::native_demand::REQUEST
                    } else {
                        daemon::TRANSACTION_REQUEST
                    }])?;
                    if let Some((exchange, _)) = native.as_ref() {
                        exchange.write(writer)?;
                    }
                    writer.write_all(&request)?;
                    writer.flush()
                };
                let sent = match native.as_ref() {
                    Some((exchange, _)) => {
                        let control = exchange.control(self.cancellation.clone());
                        control
                            .writer(stdin)
                            .and_then(|mut writer| send(&mut writer))
                    }
                    None => send(stdin),
                };
                sent.map_err(|source| SpawnError::indeterminate(endpoint.program.clone(), source))?;
                let output = if let Some((exchange, resolver)) = native.as_mut() {
                    let stdout = endpoint.stdout.as_mut().ok_or_else(|| {
                        SpawnError::indeterminate(
                            endpoint.program.clone(),
                            io::Error::other("direct compiler stdout is closed"),
                        )
                    })?;
                    daemon::read_direct_native_output(
                        stdout,
                        stdin,
                        exchange,
                        *resolver,
                        self.cancellation.clone(),
                    )
                } else {
                    daemon::decode_output(endpoint.stdout_mut()?)
                };
                output.map_err(|error| {
                    SpawnError::indeterminate_daemon(endpoint.program.clone(), error)
                })?
            }
            TransactionTransport::Daemon {
                transaction,
                socket,
            } => {
                let output = match native.as_mut() {
                    Some((exchange, resolver)) => daemon::execute_native_transaction_request(
                        transaction,
                        &cwd,
                        &cmd.request,
                        exchange,
                        *resolver,
                    ),
                    None => daemon::execute_transaction_request(transaction, &cwd, &cmd.request),
                }
                .map_err(|error| SpawnError::indeterminate_daemon(socket.as_os_str(), error))?;
                worker_location = transaction.worker_location().cloned();
                output
            }
        };
        Ok(ExtractRun {
            worker_location,
            request_correlation,
            output,
            elapsed: start.elapsed(),
        })
    }

    pub fn finish(mut self) -> CompilerTransactionClose {
        self.close(false)
    }

    fn abandon(&mut self) -> CompilerTransactionClose {
        self.close(true)
    }

    #[tracing::instrument(
        target = "exomonad_harness::timing",
        name = "compiler_transaction.close",
        level = "debug",
        skip_all,
        fields(abandoned, inclusive = true)
    )]
    fn close(&mut self, abandoned: bool) -> CompilerTransactionClose {
        let Some(transport) = self.transport.take() else {
            return CompilerTransactionClose::NotStarted;
        };
        let cancelled = self
            .cancellation
            .as_ref()
            .is_some_and(CompilerTransactionCancellation::is_cancelled);
        let prior = if abandoned {
            Some(CompilerTransactionCloseReason::Abandoned)
        } else if self.failed {
            Some(CompilerTransactionCloseReason::FailedRequest)
        } else if cancelled {
            Some(CompilerTransactionCloseReason::Cancelled)
        } else {
            None
        };
        let close = match transport {
            TransactionTransport::Direct(mut endpoint) => {
                if let Some(reason) = prior {
                    CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence {
                        reason,
                        retirement: CompilerTransactionRetirement::Direct(endpoint.abort()),
                        earlier: Vec::new(),
                        input_custody: CompilerInputCustody::default(),
                    })
                } else {
                    let end = endpoint
                        .stdin
                        .as_mut()
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::BrokenPipe,
                                "direct compiler stdin is closed",
                            )
                        })
                        .and_then(|stdin| {
                            stdin
                                .write_all(&[daemon::TRANSACTION_END])
                                .and_then(|()| stdin.flush())
                        });
                    drop(endpoint.stdin.take());
                    let report = endpoint
                        .stdout
                        .as_mut()
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::BrokenPipe,
                                "direct compiler stdout is closed",
                            )
                        })
                        .and_then(|stdout| {
                            read_failure_end(stdout, Instant::now() + DIRECT_CLOSE_TIMEOUT, || {
                                self.cancellation
                                    .as_ref()
                                    .is_some_and(CompilerTransactionCancellation::is_cancelled)
                            })
                        });
                    drop(endpoint.stdout.take());
                    let mut retirement = wait_for_owned_child(&endpoint.child);
                    if let Ok(Some(report)) = &report {
                        retirement.worker_report = Some(report.clone());
                    }
                    endpoint.retired = true;
                    let clean_exit = matches!(&retirement.exit, Ok(status) if status.success())
                        && matches!(retirement.termination, CompilerTermination::NotRequested);
                    if end.is_ok() && matches!(report, Ok(None)) && clean_exit {
                        CompilerTransactionClose::Clean
                    } else {
                        let reason = match (end, report) {
                            (Err(source), _) => CompilerTransactionCloseReason::EndFailed(
                                CompilerTransactionCloseFailure::new(
                                    CompilerTransactionClosePhase::EndWrite,
                                    source,
                                ),
                            ),
                            (Ok(()), Err(source)) => CompilerTransactionCloseReason::EndFailed(
                                CompilerTransactionCloseFailure::new(CompilerTransactionClosePhase::EndRead, source),
                            ),
                            (Ok(()), Ok(Some(_))) if matches!(&retirement.exit, Ok(status) if status.success()) => {
                                CompilerTransactionCloseReason::EndFailed(CompilerTransactionCloseFailure::new(
                                    CompilerTransactionClosePhase::EndRead,
                                    invalid_close("failure END report conflicts with successful frontend exit"),
                                ))
                            }
                            (Ok(()), Ok(Some(_))) => CompilerTransactionCloseReason::FrontendReportedFailure,
                            (Ok(()), Ok(None)) if retirement.exit.is_err() => {
                                CompilerTransactionCloseReason::FrontendRetirementUnconfirmed
                            }
                            (Ok(()), Ok(None)) => CompilerTransactionCloseReason::FrontendExitUnsuccessful,
                        };
                        CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence {
                            reason,
                            retirement: CompilerTransactionRetirement::Direct(retirement),
                            earlier: Vec::new(),
                            input_custody: CompilerInputCustody::default(),
                        })
                    }
                }
            }
            TransactionTransport::Daemon {
                mut transaction,
                socket: _,
            } => {
                // A failed action does not invalidate known response framing. The
                // sole reader drains its retirement event without replaying work.
                match daemon::end_transaction(&mut transaction) {
                    Ok(close) => {
                        let reason = match &close {
                            daemon::DaemonClose::Clean(_) => prior.or_else(|| {
                                self.cancellation
                                    .as_ref()
                                    .is_some_and(CompilerTransactionCancellation::is_cancelled)
                                    .then_some(CompilerTransactionCloseReason::Cancelled)
                            }),
                            _ => Some(prior.unwrap_or(
                                CompilerTransactionCloseReason::FrontendReportedFailure,
                            )),
                        };
                        match reason {
                            None => CompilerTransactionClose::Clean,
                            Some(reason) => CompilerTransactionClose::abnormal(
                                CompilerTransactionCloseEvidence::new(reason, close.into()),
                            ),
                        }
                    }
                    Err(error) => {
                        let reason = prior.unwrap_or_else(|| {
                            CompilerTransactionCloseReason::EndFailed(
                                CompilerTransactionCloseFailure::new(
                                    CompilerTransactionClosePhase::DaemonEndAcknowledgement,
                                    io::Error::other(error),
                                ),
                            )
                        });
                        CompilerTransactionClose::Unconfirmed(
                            CompilerTransactionCloseEvidence::new(
                                reason,
                                CompilerTransactionRetirement::DaemonUnobserved {
                                    disconnect: Some(
                                        transaction.stream.shutdown(Shutdown::Both).map_err(
                                            |source| {
                                                CompilerTransactionCloseFailure::new(
                                                    CompilerTransactionClosePhase::DaemonDisconnect,
                                                    source,
                                                )
                                            },
                                        ),
                                    ),
                                },
                            ),
                        )
                    }
                }
            }
        };
        if let Some(cancellation) = self.cancellation.take() {
            cancellation.disarm();
        }
        close
    }
}

impl Drop for CompilerTransaction {
    fn drop(&mut self) {
        if self.transport.is_some() {
            let close = self.abandon();
            tracing::warn!(
                ?close,
                "compiler transaction abandoned without explicit finish"
            );
        }
    }
}

pub(crate) fn write_identity(
    mut writer: impl Write,
    producer: &[u8; 32],
    consumed_worker: &[u8; 32],
) -> io::Result<()> {
    writer.write_all(IDENTITY_MAGIC)?;
    writer.write_all(producer)?;
    writer.write_all(consumed_worker)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BinSource, ExtractRequest};
    use std::time::{Duration, Instant};

    fn property_config(cases: u32, test_name: &'static str) -> proptest::test_runner::Config {
        use proptest::test_runner::{contextualize_config, Config, FileFailurePersistence};
        let mut config = Config {
            cases,
            ..Config::default()
        };
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        let mut config = contextualize_config(config);
        config.source_file = Some("tidepool/extract-cmd/src/endpoint.rs");
        config.test_name = Some(test_name);
        config
    }

    #[test]
    fn rejected_response_preserves_io_kind_and_original_typed_cause() {
        #[derive(Debug)]
        struct OutputAccessDenied;
        impl std::fmt::Display for OutputAccessDenied {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("output access denied")
            }
        }
        impl std::error::Error for OutputAccessDenied {}

        let rejection = reject_compiler_response_with_cause(
            CompilerResponseRejection::UnreadableOutput,
            io::Error::new(io::ErrorKind::PermissionDenied, OutputAccessDenied),
        );
        assert_eq!(rejection.source.kind(), io::ErrorKind::PermissionDenied);
        let failure = rejection
            .response_failure()
            .expect("response refusal retains its boundary reason");
        assert_eq!(
            failure.reason(),
            CompilerResponseRejection::UnreadableOutput
        );
        assert_eq!(failure.cause().kind(), io::ErrorKind::PermissionDenied);
        let source = std::error::Error::source(&rejection).unwrap();
        assert_eq!(source.to_string(), failure.to_string());
        assert_eq!(
            source.source().unwrap().to_string(),
            failure.cause().to_string()
        );
        assert!(failure
            .cause()
            .get_ref()
            .is_some_and(|cause| cause.is::<OutputAccessDenied>()));
        assert!(!rejection.definitely_unsubmitted());
        assert!(!rejection.permits_rebind());
    }

    #[test]
    fn acknowledged_end_preserves_abnormal_action_and_late_cancellation() {
        for phase in 0..5 {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let cancellation = CompilerTransactionCancellation::new();
            cancellation.arm_daemon(&stream).unwrap();
            let server_cancel = cancellation.clone();
            let server = std::thread::spawn(move || {
                daemon::write_worker_started(&mut peer, &[0; 32], 0, &[1; 32]).unwrap();
                let mut command = [0];
                let count = peer.read(&mut command).unwrap();
                if phase == 4 {
                    assert_eq!(
                        count, 0,
                        "early cancellation must half-close instead of sending END"
                    );
                } else {
                    assert_eq!(count, 1);
                    assert_eq!(command, [daemon::TRANSACTION_END]);
                    if phase == 3 {
                        server_cancel.cancel();
                    }
                }
                peer.write_all(&[daemon::TRANSACTION_END_ACK]).unwrap();
            });
            let mut transaction = CompilerTransaction {
                workload: CompileWorkload::Foreground,
                identity: CompilerIdentity::direct([1; 32], [2; 32]),
                transport: Some(TransactionTransport::Daemon {
                    transaction: daemon::DaemonTransaction::for_test_with_cancellation(
                        stream,
                        Some(cancellation.clone()),
                    ),
                    socket: "/unused".into(),
                }),
                failed: phase == 2,
                cancellation: Some(cancellation.clone()),
            };
            if phase == 4 {
                cancellation.cancel();
            }
            let close = if phase == 1 {
                transaction.abandon()
            } else {
                transaction.finish()
            };
            match (phase, close) {
                (0, CompilerTransactionClose::Clean) => {}
                (1..=3, CompilerTransactionClose::Retired(evidence)) => {
                    assert_eq!(
                        evidence.reason,
                        match phase {
                            1 => CompilerTransactionCloseReason::Abandoned,
                            2 => CompilerTransactionCloseReason::FailedRequest,
                            3 => CompilerTransactionCloseReason::Cancelled,
                            _ => unreachable!(),
                        }
                    );
                    assert!(matches!(
                        &evidence.retirement,
                        CompilerTransactionRetirement::DaemonEndAcknowledged(_)
                    ));
                    let close = CompilerTransactionClose::Retired(evidence);
                    assert!(close.resources_retired());
                    assert!(!close.is_clean());
                    assert!(!close
                        .clone()
                        .merge(CompilerTransactionClose::Unconfirmed(
                            CompilerTransactionCloseEvidence::new(
                                CompilerTransactionCloseReason::FailedRequest,
                                CompilerTransactionRetirement::DaemonUnobserved {
                                    disconnect: None
                                },
                            )
                        ))
                        .resources_retired());
                }
                (4, CompilerTransactionClose::Unconfirmed(_)) => {}
                (phase, close) => {
                    panic!("wrong END/cancellation settlement at phase {phase}: {close:?}")
                }
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn close_merge_preserves_retired_action_and_all_earlier_uncertainty() {
        fn retired() -> CompilerTransactionClose {
            CompilerTransactionClose::Retired(CompilerTransactionCloseEvidence::new(
                CompilerTransactionCloseReason::Cancelled,
                CompilerTransactionRetirement::DaemonObserved(DaemonCompilerRetirement {
                    epoch: [1; 32],
                    admission_id: 1,
                    worker_slot: 0,
                    worker: CompilerWorkerRetirement::Reaped(
                        crate::CompilerProcessExit::decode(9).unwrap(),
                    ),
                    termination: Ok(()),
                    failure: CompilerIoCause {
                        raw_os_error: None,
                        kind: io::ErrorKind::Interrupted,
                        message: "cancelled test request".into(),
                    },
                }),
            ))
        }
        fn uncertain() -> CompilerTransactionClose {
            CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence::new(
                CompilerTransactionCloseReason::FailedRequest,
                CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
            ))
        }
        fn count(close: &CompilerTransactionClose) -> usize {
            match close {
                CompilerTransactionClose::Retired(evidence)
                | CompilerTransactionClose::Unconfirmed(evidence) => {
                    1 + evidence.earlier.iter().map(count).sum::<usize>()
                }
                _ => 0,
            }
        }
        for neutral in [
            CompilerTransactionClose::Clean,
            CompilerTransactionClose::NotStarted,
        ] {
            for combined in [neutral.clone().merge(retired()), retired().merge(neutral)] {
                assert!(matches!(combined, CompilerTransactionClose::Retired(_)));
                assert!(combined.resources_retired());
                assert!(!combined.is_clean());
                assert_eq!(count(&combined), 1);
            }
        }
        for combined in [retired().merge(uncertain()), uncertain().merge(retired())] {
            assert!(matches!(combined, CompilerTransactionClose::Unconfirmed(_)));
            assert!(!combined.resources_retired());
            assert_eq!(count(&combined), 2);
        }
        let repeated = retired()
            .merge(retired())
            .merge(uncertain())
            .merge(retired());
        assert_eq!(count(&repeated), 4);
        assert!(!repeated.resources_retired());
        let left = retired().merge(uncertain()).merge(retired());
        let right = retired().merge(uncertain().merge(retired()));
        assert_eq!(count(&left), count(&right));
        assert_eq!(left.resources_retired(), right.resources_retired());
    }

    #[test]
    fn manual_property_campaign_controls_preserve_cases_seed_shrinking_and_replay() {
        use proptest::prelude::*;
        use proptest::test_runner::{FileFailurePersistence, RngSeed, TestCaseError, TestRunner};
        const MODE: &str = "TIDEPOOL_PROPERTY_CONFIG_PROBE";
        const NAME: &str = concat!(
            module_path!(),
            "::manual_property_campaign_controls_preserve_cases_seed_shrinking_and_replay"
        );
        let Ok(mode) = std::env::var(MODE) else {
            for (mode, cases, shrink) in [
                ("defaults", None, "4"),
                ("campaign", Some("1"), "4"),
                ("no-shrink", Some("1"), "0"),
                ("disabled", Some("1"), "4"),
                ("replay", Some("1"), "0"),
            ] {
                let mut child = Command::new(std::env::current_exe().unwrap());
                child.args(["--exact", NAME.split_once("::").unwrap().1, "--nocapture"]);
                for (name, _) in std::env::vars_os() {
                    if name
                        .to_str()
                        .is_some_and(|name| name.starts_with("PROPTEST_"))
                    {
                        child.env_remove(name);
                    }
                }
                child
                    .env(MODE, mode)
                    .env("PROPTEST_RNG_SEED", "123")
                    .env("PROPTEST_MAX_SHRINK_ITERS", shrink);
                if let Some(cases) = cases {
                    child.env("PROPTEST_CASES", cases);
                }
                if mode == "disabled" {
                    child.env("PROPTEST_DISABLE_FAILURE_PERSISTENCE", "1");
                }
                let output = child.output().unwrap();
                assert!(
                    output.status.success(),
                    "{mode}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    stdout.contains(&format!("campaign mode={mode} fresh=")),
                    "child must execute the selected control probe: {stdout}"
                );
                print!("{stdout}");
            }
            return;
        };
        let config = property_config(128, NAME);
        let expected_cases = if mode == "defaults" { 128 } else { 1 };
        let expected_shrink_iters = if matches!(mode.as_str(), "no-shrink" | "replay") {
            0
        } else {
            4
        };
        assert_eq!(config.max_shrink_iters, expected_shrink_iters);
        assert_eq!(config.rng_seed, RngSeed::Fixed(123));
        assert_eq!(
            config.source_file,
            Some("tidepool/extract-cmd/src/endpoint.rs")
        );
        assert_eq!(config.test_name, Some(NAME));
        if mode == "disabled" {
            assert!(config.failure_persistence.is_none());
        } else {
            assert!(config.failure_persistence.is_some());
        }
        let mut fresh_config = config.clone();
        fresh_config.failure_persistence = None;
        let sample = || {
            let values = RefCell::new(Vec::new());
            TestRunner::new(fresh_config.clone())
                .run(&any::<u64>(), |value| {
                    values.borrow_mut().push(value);
                    Ok(())
                })
                .unwrap();
            values.into_inner()
        };
        let fresh = sample();
        println!(
            "campaign mode={mode} fresh={} configured_cases={} seed={}",
            fresh.len(),
            config.cases,
            config.rng_seed
        );
        assert_eq!(config.cases, expected_cases);
        assert_eq!(fresh.len(), expected_cases as usize);
        assert_eq!(
            fresh,
            sample(),
            "environment seed must reproduce the fresh sequence"
        );
        let shrinking = RefCell::new(Vec::new());
        let failure = TestRunner::new(fresh_config).run(&(1u64..1024), |value| {
            shrinking.borrow_mut().push(value);
            Err(TestCaseError::fail("deliberate control probe"))
        });
        assert!(failure.is_err());
        let shrinking = shrinking.into_inner();
        if expected_shrink_iters == 0 {
            assert_eq!(shrinking.len(), 1);
        } else {
            assert_eq!(config.max_shrink_iters, 4);
            assert!(shrinking.len() > 1 && shrinking.len() <= 5);
        }
        println!(
            "shrinking mode={mode} failure_callbacks={} shrink_limit={}",
            shrinking.len(),
            config.max_shrink_iters
        );
        if mode == "replay" {
            let directory = tempfile::tempdir().unwrap();
            let seed_path = directory.path().join("regressions.txt");
            let seed_path = Box::leak(seed_path.to_str().unwrap().to_owned().into_boxed_str());
            let mut persisted = config;
            persisted.failure_persistence =
                Some(Box::new(FileFailurePersistence::Direct(seed_path)));
            let generated = RefCell::new(Vec::new());
            assert!(TestRunner::new(persisted.clone())
                .run(&any::<u64>(), |value| {
                    generated.borrow_mut().push(value);
                    Err(TestCaseError::fail("persisted control probe"))
                })
                .is_err());
            assert_eq!(generated.borrow().len(), 1);
            assert_eq!(
                persisted
                    .failure_persistence
                    .as_ref()
                    .unwrap()
                    .load_persisted_failures2(persisted.source_file)
                    .len(),
                1
            );
            persisted.cases = 0;
            let replayed = RefCell::new(Vec::new());
            TestRunner::new(persisted.clone())
                .run(&any::<u64>(), |value| {
                    replayed.borrow_mut().push(value);
                    Ok(())
                })
                .unwrap();
            assert_eq!(*replayed.borrow(), *generated.borrow());
            persisted.cases = 1;
            let callbacks = RefCell::new(0);
            TestRunner::new(persisted)
                .run(&any::<u64>(), |_| {
                    *callbacks.borrow_mut() += 1;
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                *callbacks.borrow(),
                2,
                "persisted replay does not consume a fresh case"
            );
            println!("persistence generated_failures=1 replay_only_callbacks=1 fresh=1 replay=1 total_callbacks=2");
        }
    }

    fn direct_handshake_fixture(directory: &Path, phase: u8) -> LaunchSpec {
        let source = directory.join("endpoint.rs");
        std::fs::write(&source, include_str!("test_fixtures/control_ack_worker.rs")).unwrap();
        std::fs::write(directory.join("phase"), [phase]).unwrap();
        let executable = directory.join("endpoint");
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compile the existing immutable transport worker"
        )]
        let built = Command::new("rustc")
            .arg(source)
            .arg("-o")
            .arg(&executable)
            .status()
            .unwrap();
        assert!(built.success());
        LaunchSpec::direct(executable.into_os_string())
    }

    fn owned_direct_child(
        cancellation: &CompilerTransactionCancellation,
    ) -> Option<Arc<Mutex<Child>>> {
        let state = cancellation.state.lock().unwrap();
        match state.target.as_ref() {
            Some(CancellationTarget::Direct(child)) => Some(Arc::clone(child)),
            _ => None,
        }
    }

    fn settle_handshake_fixture<T>(
        binding: std::thread::ScopedJoinHandle<'_, T>,
        cancellation: &CompilerTransactionCancellation,
        deadline: Instant,
    ) -> T {
        while !binding.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !binding.is_finished() {
            // Keep a removed-deadline regression bounded through the same
            // exact child owner, never a PID reconstructed from a fixture.
            cancellation.cancel();
        }
        binding.join().unwrap()
    }

    fn cancel_stalled_direct_handshake(phase: u8) {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), phase);
        let cancellation = CompilerTransactionCancellation::new();
        let reader_cancellation = cancellation.clone();
        std::thread::scope(|scope| {
            let binding = scope.spawn(move || {
                CompilerEndpoint::bind_launch_with_cancellation(
                    spec,
                    Some(&reader_cancellation),
                    Duration::from_secs(5),
                )
                .and_then(|endpoint| {
                    endpoint.transaction_with_cancellation(
                        CompileWorkload::Foreground,
                        Some(reader_cancellation),
                    )
                })
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while !directory.path().join("stalled").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if !directory.path().join("stalled").exists() {
                cancellation.cancel();
                let _ = binding.join();
                panic!("fixture did not reach the actual handshake barrier");
            }
            let child = owned_direct_child(&cancellation);
            let started = Instant::now();
            // This is the same token edge invoked by the actor's async-drop guard.
            cancellation.cancel();
            let error =
                settle_handshake_fixture(binding, &cancellation, started + Duration::from_secs(2))
                    .unwrap_err();
            let child = child.expect("direct child must be armed before the barrier");
            assert_eq!(error.source.kind(), io::ErrorKind::Interrupted);
            assert_eq!(error.permits_rebind(), phase == 3);
            assert!(started.elapsed() < Duration::from_secs(2));
            let status = child
                .lock()
                .unwrap()
                .try_wait()
                .unwrap()
                .expect("binding owner must reap");
            assert!(!status.success());
        });
    }

    #[test]
    fn direct_identity_handshake_is_cancellable_before_transaction_admission() {
        cancel_stalled_direct_handshake(3);
    }

    #[test]
    fn direct_begin_handshake_is_cancellable_before_acknowledgement() {
        cancel_stalled_direct_handshake(4);
    }

    fn timeout_stalled_direct_handshake(phase: u8) {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), phase);
        let cancellation = CompilerTransactionCancellation::new();
        let reader_cancellation = cancellation.clone();
        let started = Instant::now();
        let error = std::thread::scope(|scope| {
            let binding = scope.spawn(move || {
                CompilerEndpoint::bind_launch_with_cancellation(
                    spec,
                    Some(&reader_cancellation),
                    Duration::from_secs(1),
                )
                .and_then(|endpoint| {
                    endpoint.transaction_with_cancellation_timeout(
                        CompileWorkload::Foreground,
                        Some(reader_cancellation),
                        Duration::from_secs(1),
                    )
                })
            });
            settle_handshake_fixture(binding, &cancellation, started + Duration::from_secs(3))
                .unwrap_err()
        });
        assert_eq!(error.source.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.permits_rebind(), phase == 3);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(directory.path().join("stalled").exists());
        let child = owned_direct_child(&cancellation).expect("direct child must be armed");
        let status = child
            .lock()
            .unwrap()
            .try_wait()
            .unwrap()
            .expect("timeout owner must reap");
        assert!(!status.success());
    }

    #[test]
    fn direct_identity_handshake_deadline_terminates_and_reaps_the_child() {
        timeout_stalled_direct_handshake(3);
    }

    #[test]
    fn direct_begin_handshake_deadline_terminates_and_reaps_the_child() {
        timeout_stalled_direct_handshake(4);
    }

    #[test]
    fn native_session_completes_once_on_normal_admission_failures_outside_scope_borrow() {
        struct CompletionProbe<'a>(&'a std::cell::Cell<usize>);
        impl crate::NativeDemandResolver for CompletionProbe<'_> {
            fn resolve_native_demand(
                &mut self,
                _: &crate::NativeDemand,
                _: &crate::NativeDemandControl,
            ) -> io::Result<crate::NativeReply> {
                panic!("admission failure cannot invoke resolution");
            }
        }
        impl crate::NativeDemandSession for CompletionProbe<'_> {
            type Outcome = Result<ExtractRun, SpawnError>;
            fn owner(&self) -> crate::NativeDemandOwner {
                crate::NativeDemandOwner {
                    admission: [1; 32],
                    world: [2; 32],
                    inputs: [3; 32],
                }
            }
            fn complete(self, execution: Result<ExtractRun, SpawnError>) -> Self::Outcome {
                TRANSACTION_SCOPE.with(|scope| assert!(scope.try_borrow_mut().is_ok()));
                assert_eq!(self.0.replace(1), 0, "complete must run exactly once");
                execution
            }
        }
        let command = ExtractCmd {
            program: "native-session-control".into(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };
        // No transport or subprocess is needed for these production refusals.
        for scoped in [false, true] {
            let calls = std::cell::Cell::new(0);
            let endpoint = CompilerEndpoint {
                identity: CompilerIdentity::direct([1; 32], [2; 32]),
                transport: if scoped {
                    Transport::Scoped
                } else {
                    Transport::Daemon {
                        socket: "/unused".into(),
                        epoch: [3; 32],
                    }
                },
            };
            let error = endpoint
                .execute_with_native_demand(&command, CompletionProbe(&calls))
                .unwrap_err();
            assert_eq!(calls.get(), 1);
            assert_eq!(error.definitely_unsubmitted(), !scoped);
        }

        let calls = std::cell::Cell::new(0);
        let mut transaction = CompilerTransaction {
            workload: CompileWorkload::Foreground,
            identity: CompilerIdentity::direct([1; 32], [2; 32]),
            transport: None,
            failed: true,
            cancellation: None,
        };
        let error = transaction
            .execute_with_native_demand(&command, CompletionProbe(&calls))
            .unwrap_err();
        assert_eq!(calls.get(), 1);
        assert!(!error.permits_rebind());

        let calls = std::cell::Cell::new(0);
        transaction.failed = false;
        let error = transaction
            .execute_with_native_demand(&command, CompletionProbe(&calls))
            .unwrap_err();
        assert_eq!(calls.get(), 1);
        assert!(transaction.failed);
        assert!(!error.permits_rebind());

        let calls = std::cell::Cell::new(0);
        transaction.failed = false;
        let exchange = crate::native_demand::Exchange::new(crate::NativeDemandOwner {
            admission: [1; 32],
            world: [2; 32],
            inputs: [3; 32],
        })
        .unwrap();
        let error = with_native_demand_control(exchange.control(None), || {
            transaction.execute_with_native_demand(&command, CompletionProbe(&calls))
        })
        .unwrap_err();
        assert_eq!(calls.get(), 1);
        assert!(error.definitely_unsubmitted());
        assert_eq!(error.source.kind(), io::ErrorKind::InvalidInput);
        assert!(
            !transaction.failed,
            "reentry refusal must precede transaction use"
        );
    }

    #[test]
    fn explicit_native_transaction_stays_failed_when_resolver_panic_is_caught() {
        struct PanicSession;
        impl crate::NativeDemandResolver for PanicSession {
            fn resolve_native_demand(
                &mut self,
                _: &crate::NativeDemand,
                _: &crate::NativeDemandControl,
            ) -> io::Result<crate::NativeReply> {
                panic!("explicit native panic control");
            }
        }
        impl crate::NativeDemandSession for PanicSession {
            type Outcome = Result<ExtractRun, SpawnError>;
            fn owner(&self) -> crate::NativeDemandOwner {
                crate::NativeDemandOwner {
                    admission: [1; 32],
                    world: [2; 32],
                    inputs: [3; 32],
                }
            }
            fn complete(self, _: Self::Outcome) -> Self::Outcome {
                panic!("semantic completion cannot handle panic");
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 26);
        let endpoint = CompilerEndpoint::bind_launch(spec).unwrap();
        let mut transaction = endpoint.transaction().unwrap();
        let command = ExtractCmd {
            program: "fixture".into(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            transaction.execute_with_native_demand(&command, PanicSession)
        }))
        .err()
        .expect("resolver must unwind");
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"explicit native panic control")
        );
        assert!(transaction.failed);
        let error = transaction.execute(&command).unwrap_err();
        assert!(error.source.to_string().contains("failed request"));
        assert!(!transaction.finish().is_clean());
    }

    #[test]
    fn direct_native_reply_write_obeys_original_deadline_and_reaps_nonreading_peer() {
        struct LargeReply;
        impl crate::NativeDemandResolver for LargeReply {
            fn resolve_native_demand(
                &mut self,
                demand: &crate::NativeDemand,
                control: &crate::NativeDemandControl,
            ) -> io::Result<crate::NativeReply> {
                control.checkpoint()?;
                assert_eq!((demand.stage, demand.sequence), (0, 1));
                Ok(crate::NativeReply::Resolved(vec![42; 1024 * 1024]))
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 26);
        let endpoint = CompilerEndpoint::bind_launch(spec).unwrap();
        let mut transaction = endpoint.transaction().unwrap();
        let child = match transaction.transport.as_ref().unwrap() {
            TransactionTransport::Direct(endpoint) => endpoint.child.clone(),
            _ => panic!("direct fixture"),
        };
        let command = ExtractCmd {
            program: "fixture".into(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };
        let mut exchange = crate::native_demand::Exchange::new(crate::NativeDemandOwner {
            admission: [1; 32],
            world: [2; 32],
            inputs: [3; 32],
        })
        .unwrap();
        exchange.limit_deadline(Duration::from_millis(200)).unwrap();
        let started = Instant::now();
        let error = transaction
            .execute_inner_with_native(&command, Some((&mut exchange, &mut LargeReply)))
            .unwrap_err();
        assert!(!error.permits_rebind());
        assert!(
            matches!(&error.source.inner, crate::SpawnErrorCauseKind::Daemon(daemon::DaemonError::Io(cause)) if cause.kind() == io::ErrorKind::TimedOut)
        );
        assert!(
            directory.path().join("stalled").exists(),
            "peer never reached its nonreading barrier"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        transaction.failed = true;
        let close = transaction.finish();
        assert!(
            matches!(close, CompilerTransactionClose::Unconfirmed(_)),
            "a killed frontend without worker END evidence cannot confirm cleanup: {close:?}"
        );
        assert!(
            child.lock().unwrap().try_wait().unwrap().is_some(),
            "direct owner must reap its exact child"
        );
    }

    #[test]
    fn direct_handshake_success_keeps_one_worker_for_ordered_requests() {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 5);
        let cancellation = CompilerTransactionCancellation::new();
        let endpoint = CompilerEndpoint::bind_launch_with_cancellation(
            spec,
            Some(&cancellation),
            Duration::from_secs(5),
        )
        .unwrap();
        let child = owned_direct_child(&cancellation).expect("successful bind must arm child");
        let mut transaction = endpoint
            .transaction_with_cancellation(CompileWorkload::Foreground, Some(cancellation.clone()))
            .unwrap();
        let command = ExtractCmd {
            program: "fixture".into(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };
        for expected in [b"1", b"2"] {
            let response = transaction.execute(&command).unwrap();
            assert!(response.success());
            assert_eq!(response.output.stdout.as_slice(), expected.as_slice());
        }
        assert!(transaction.finish().is_clean());
        assert!(child
            .lock()
            .unwrap()
            .try_wait()
            .unwrap()
            .expect("close must reap")
            .success());
        assert!(cancellation.state.lock().unwrap().target.is_none());
    }

    #[test]
    fn settled_products_keep_exact_owner_when_actions_move_between_scopes() {
        assert!(CompilerTransactionOrigin::current().is_none());
        let original = settle_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || CompilerTransactionOrigin::current().expect("preparing scope"),
        );
        assert!(original.belongs_to(original.action()));
        assert!(CompilerTransactionOrigin::current().is_none());
        let reassociated = settle_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || original.into_outcome().action,
        );
        assert_eq!(*reassociated.close(), CompilerTransactionClose::NotStarted);
        assert!(!reassociated.belongs_to(reassociated.action()));
        assert!(CompilerTransactionOrigin::current().is_none());
    }

    #[test]
    fn settled_publication_product_preserves_nested_uncertainty_histories() {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;
        let config = property_config(
            128,
            concat!(
                module_path!(),
                "::settled_publication_product_preserves_nested_uncertainty_histories"
            ),
        );
        #[derive(Clone, Debug)]
        enum Observation {
            NotStarted,
            Clean,
            Cancelled,
            FailedRequest,
            Retired,
        }
        let observation = prop_oneof![
            Just(Observation::NotStarted),
            Just(Observation::Clean),
            Just(Observation::Cancelled),
            Just(Observation::FailedRequest),
            Just(Observation::Retired),
        ];
        TestRunner::new(config)
            .run(&prop::collection::vec(observation, 0..32), |history| {
                let observed = std::cell::RefCell::new(None);
                let file = compiler_input_file(b"original physical input");
                let weak = Arc::downgrade(&file);
                let settled = settle_compiler_transaction_cancellable_for_workload(
                    CompileWorkload::Foreground,
                    CompilerTransactionCancellation::new(),
                    |close| *observed.borrow_mut() = Some(close),
                    |report| {
                        assert!(retain_compiler_input_file(file));
                        for step in &history {
                            report(match step {
                                Observation::NotStarted => CompilerTransactionClose::NotStarted,
                                Observation::Clean => CompilerTransactionClose::Clean,
                                Observation::Retired => CompilerTransactionClose::Retired(
                                    CompilerTransactionCloseEvidence::new(
                                        CompilerTransactionCloseReason::Cancelled,
                                        CompilerTransactionRetirement::DaemonObserved(
                                            DaemonCompilerRetirement {
                                                epoch: [1; 32],
                                                admission_id: 1,
                                                worker_slot: 0,
                                                worker: CompilerWorkerRetirement::Reaped(
                                                    crate::CompilerProcessExit::decode(9).unwrap(),
                                                ),
                                                termination: Ok(()),
                                                failure: CompilerIoCause {
                                                    raw_os_error: None,
                                                    kind: io::ErrorKind::Interrupted,
                                                    message: "cancelled test request".into(),
                                                },
                                            },
                                        ),
                                    ),
                                ),
                                Observation::Cancelled | Observation::FailedRequest => {
                                    CompilerTransactionClose::Unconfirmed(
                                        CompilerTransactionCloseEvidence::new(
                                            if matches!(step, Observation::Cancelled) {
                                                CompilerTransactionCloseReason::Cancelled
                                            } else {
                                                CompilerTransactionCloseReason::FailedRequest
                                            },
                                            CompilerTransactionRetirement::DaemonUnobserved {
                                                disconnect: None,
                                            },
                                        ),
                                    )
                                }
                            });
                        }
                        Ok::<_, &'static str>(42)
                    },
                );
                prop_assert_eq!(settled.action(), &Ok(42));
                {
                    let observed_close = observed.borrow();
                    prop_assert_eq!(observed_close.as_ref(), Some(settled.close()));
                }
                let uncertain = history
                    .iter()
                    .filter(|step| {
                        matches!(step, Observation::Cancelled | Observation::FailedRequest)
                    })
                    .count();
                let retired = history
                    .iter()
                    .filter(|step| matches!(step, Observation::Retired))
                    .count();
                fn count(evidence: &CompilerTransactionCloseEvidence) -> usize {
                    1 + evidence
                        .earlier
                        .iter()
                        .map(|close| match close {
                            CompilerTransactionClose::Retired(evidence)
                            | CompilerTransactionClose::Unconfirmed(evidence) => count(evidence),
                            _ => 0,
                        })
                        .sum::<usize>()
                }
                match settled.close() {
                    CompilerTransactionClose::Unconfirmed(evidence) => {
                        prop_assert_eq!(count(evidence), uncertain + retired);
                        prop_assert!(weak.upgrade().is_some());
                    }
                    CompilerTransactionClose::Retired(evidence) => {
                        prop_assert_eq!(uncertain, 0);
                        prop_assert!(retired > 0);
                        prop_assert_eq!(count(evidence), retired);
                        prop_assert!(settled.close().resources_retired());
                        prop_assert!(!settled.close().is_clean());
                        prop_assert!(weak.upgrade().is_none());
                    }
                    CompilerTransactionClose::Clean => {
                        prop_assert_eq!(retired, 0);
                        prop_assert_eq!(uncertain, 0);
                        prop_assert!(history
                            .iter()
                            .any(|step| matches!(step, Observation::Clean)));
                        prop_assert!(weak.upgrade().is_none());
                    }
                    CompilerTransactionClose::NotStarted => {
                        prop_assert_eq!(retired, 0);
                        prop_assert_eq!(uncertain, 0);
                        prop_assert!(!history
                            .iter()
                            .any(|step| matches!(step, Observation::Clean)));
                        prop_assert!(weak.upgrade().is_none());
                    }
                }
                drop(settled);
                prop_assert_eq!(weak.upgrade().is_some(), uncertain > 0);
                drop(observed);
                prop_assert!(weak.upgrade().is_none());
                Ok(())
            })
            .unwrap();
    }

    fn observed_scope<T>(action: impl FnOnce() -> T) -> CompilerTransactionOutcome<T> {
        let retained = std::cell::RefCell::new(None);
        let outcome =
            with_compiler_transaction(|close| *retained.borrow_mut() = Some(close), action);
        assert_eq!(retained.into_inner(), Some(outcome.close.clone()));
        outcome
    }

    fn scoped_transport_fixture(
        phase: u8,
        primary_failure: bool,
    ) -> CompilerTransactionOutcome<Result<Vec<u8>, &'static str>> {
        let directory = tempfile::tempdir().unwrap();
        scoped_transport_fixture_in(directory.path(), phase, primary_failure)
    }

    fn scoped_transport_fixture_in(
        directory: &Path,
        phase: u8,
        primary_failure: bool,
    ) -> CompilerTransactionOutcome<Result<Vec<u8>, &'static str>> {
        let spec = direct_handshake_fixture(directory, phase);
        scoped_transport_fixture_after_response(spec, primary_failure, || {})
    }

    fn scoped_transport_fixture_after_response(
        spec: LaunchSpec,
        primary_failure: bool,
        action: impl FnOnce(),
    ) -> CompilerTransactionOutcome<Result<Vec<u8>, &'static str>> {
        observed_scope(|| {
            let endpoint = CompilerEndpoint::bind_launch(spec).unwrap();
            let identity = endpoint.identity.clone();
            let transaction = endpoint.transaction().unwrap();
            // Install the genuinely admitted transport in the same private scope
            // populated by lazy bind; this fixture never issues compiler authority.
            TRANSACTION_SCOPE.with(|scope| {
                scope.borrow_mut().as_mut().unwrap().compiler = ScopedCompiler::Active {
                    transaction,
                    program: "fixture".into(),
                }
            });
            let command = ExtractCmd {
                program: "fixture".into(),
                bin_source: BinSource::Explicit,
                request: ExtractRequest::default(),
                worker_affinity_hint: None,
            };
            let response = CompilerEndpoint {
                identity,
                transport: Transport::Scoped,
            }
            .execute(&command)
            .unwrap();
            action();
            if primary_failure {
                Err("primary action refusal")
            } else {
                Ok(response.output.stdout)
            }
        })
    }

    fn compiler_input_file(bytes: &[u8]) -> Arc<File> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        Arc::new(file)
    }

    fn compiler_input_path(file: &File) -> String {
        format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd())
    }

    fn standalone_input_fixture(
        directory: &Path,
        phase: u8,
    ) -> (CompilerEndpoint, ExtractCmd, Arc<File>) {
        let spec = direct_handshake_fixture(directory, phase);
        let command = ExtractCmd::with_bin(crate::ResolvedExtractBin::assume_resolved(
            PathBuf::from(&spec.program),
        ));
        let endpoint = CompilerEndpoint::bind_launch(spec).unwrap();
        let file = compiler_input_file(b"standalone compiler input");
        std::fs::write(directory.join("input-at-end"), compiler_input_path(&file)).unwrap();
        (endpoint, command, file)
    }

    fn standalone_directory_fixture(
        phase: u8,
    ) -> (
        tempfile::TempDir,
        CompilerEndpoint,
        ExtractCmd,
        Arc<tempfile::TempDir>,
        PathBuf,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let (endpoint, command, _) = standalone_input_fixture(fixture.path(), phase);
        let inputs = Arc::new(tempfile::tempdir().unwrap());
        let input = inputs.path().join("original.hi");
        std::fs::write(&input, b"owned directory input").unwrap();
        std::fs::write(fixture.path().join("input-at-end"), input.to_str().unwrap()).unwrap();
        (fixture, endpoint, command, inputs, input)
    }

    #[test]
    fn scoped_directory_owner_survives_unconfirmed_end_and_completed_output() {
        let fixture = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(fixture.path(), 6);
        let directory = Arc::new(tempfile::tempdir().unwrap());
        let weak = Arc::downgrade(&directory);
        let path = directory.path().join("prepared.cbor");
        std::fs::write(&path, b"completed host preparation").unwrap();
        let outcome = scoped_transport_fixture_after_response(spec, false, move || {
            assert!(retain_compiler_input_directory(directory));
        });
        assert!(
            outcome.action.is_ok(),
            "completed output and close are independent"
        );
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(_)
        ));
        let close = outcome.close.clone();
        drop(outcome);
        assert!(weak.upgrade().is_some());
        assert_eq!(std::fs::read(&path).unwrap(), b"completed host preparation");
        drop(close);
        assert!(weak.upgrade().is_none());
        assert!(!path.exists());
    }

    #[test]
    fn standalone_directory_inputs_survive_until_actual_clean_end() {
        let (fixture, endpoint, command, directory, path) = standalone_directory_fixture(5);
        let weak = Arc::downgrade(&directory);
        let observed = RefCell::new(None);
        let outcome = endpoint.execute_with_input_directories(&command, vec![directory], |close| {
            *observed.borrow_mut() = Some(close)
        });
        assert_eq!(observed.into_inner(), Some(outcome.close.clone()));
        assert!(outcome.action.unwrap().success());
        assert!(outcome.close.is_clean());
        assert_eq!(
            std::fs::read(fixture.path().join("observed-input")).unwrap(),
            b"owned directory input"
        );
        assert!(weak.upgrade().is_none());
        assert!(!path.exists());
    }

    #[test]
    fn standalone_directory_inputs_follow_last_uncertain_close_observer() {
        let (_fixture, endpoint, command, directory, path) = standalone_directory_fixture(6);
        let observed = RefCell::new(None);
        let outcome = endpoint.execute_with_input_directories(&command, vec![directory], |close| {
            *observed.borrow_mut() = Some(close)
        });
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(_)
        ));
        let observer = observed.into_inner().unwrap();
        drop(outcome);
        assert_eq!(std::fs::read(&path).unwrap(), b"owned directory input");
        drop(observer);
        assert!(!path.exists());
    }

    #[test]
    fn standalone_directory_unwind_transfers_path_custody_to_affine_sink() {
        let (_fixture, endpoint, command, directory, path) = standalone_directory_fixture(6);
        let observed = RefCell::new(None);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            endpoint.invoke_with_input_resources::<()>(
                &command,
                Vec::new(),
                vec![directory],
                |close| *observed.borrow_mut() = Some(close),
                |_| panic!("unwind after directory submission"),
            );
        }));
        assert!(unwind.is_err());
        let observer = observed.into_inner().unwrap();
        assert!(matches!(observer, CompilerTransactionClose::Unconfirmed(_)));
        assert!(path.exists());
        drop(observer);
        assert!(!path.exists());
    }

    #[test]
    fn standalone_input_invocation_releases_only_after_actual_clean_end() {
        for phase in [5, 15] {
            let directory = tempfile::tempdir().unwrap();
            let (endpoint, command, file) = standalone_input_fixture(directory.path(), phase);
            let weak = Arc::downgrade(&file);
            let input_directory = Arc::new(tempfile::tempdir().unwrap());
            let directory_weak = Arc::downgrade(&input_directory);
            let mut resources = CompilerInputResources::default();
            resources.add_directory(input_directory);
            resources.add_file(file);
            let observed = RefCell::new(None);
            let outcome = endpoint.execute_with_input_resources(&command, resources, |close| {
                *observed.borrow_mut() = Some(close)
            });
            assert_eq!(outcome.close, CompilerTransactionClose::Clean);
            assert_eq!(observed.into_inner(), Some(outcome.close.clone()));
            let run = outcome.action.unwrap();
            assert_eq!(run.success(), phase == 5);
            assert_eq!(run.output.stdout, b"1");
            assert_eq!(
                std::fs::read(directory.path().join("observed-input")).unwrap(),
                b"standalone compiler input"
            );
            assert!(weak.upgrade().is_none());
            assert!(directory_weak.upgrade().is_none());
        }
    }

    #[test]
    fn standalone_input_invocation_preserves_response_failure_and_uncertain_close() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 14);
        let weak = Arc::downgrade(&file);
        let input_directory = Arc::new(tempfile::tempdir().unwrap());
        let directory_weak = Arc::downgrade(&input_directory);
        let mut resources = CompilerInputResources::default();
        resources.add_directory(input_directory);
        resources.add_file(file);
        let observed = RefCell::new(None);
        let before = crate::extract_spawn_count();
        let outcome = endpoint.execute_with_input_resources(&command, resources, |close| {
            *observed.borrow_mut() = Some(close)
        });
        assert_eq!(crate::extract_spawn_count() - before, 1);
        let failure = outcome.action.as_ref().unwrap_err();
        assert!(!failure.permits_rebind());
        assert!(!failure.definitely_unsubmitted());
        let CompilerTransactionClose::Unconfirmed(evidence) = &outcome.close else {
            panic!("accepted response loss remains uncertain");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::FailedRequest
        );
        assert!(weak.upgrade().is_some());
        assert!(directory_weak.upgrade().is_some());
        drop(outcome);
        let observed = observed.into_inner().unwrap();
        assert!(weak.upgrade().is_some());
        assert!(directory_weak.upgrade().is_some());
        drop(observed);
        assert!(weak.upgrade().is_none());
        assert!(directory_weak.upgrade().is_none());
    }

    #[test]
    fn standalone_input_invocation_preserves_completed_response_after_end_failure() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 6);
        let weak = Arc::downgrade(&file);
        let input_directory = Arc::new(tempfile::tempdir().unwrap());
        let directory_weak = Arc::downgrade(&input_directory);
        let mut resources = CompilerInputResources::default();
        resources.add_directory(input_directory);
        resources.add_file(file);
        let observed = RefCell::new(None);
        let outcome = endpoint.execute_with_input_resources(&command, resources, |close| {
            *observed.borrow_mut() = Some(close)
        });
        let run = outcome.action.as_ref().unwrap();
        assert!(run.success());
        assert_eq!(run.output.stdout, b"1");
        let CompilerTransactionClose::Unconfirmed(evidence) = &outcome.close else {
            panic!("response success cannot substitute for END");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::FrontendExitUnsuccessful
        );
        assert_eq!(
            std::fs::read(directory.path().join("observed-input")).unwrap(),
            b"standalone compiler input"
        );
        drop(outcome);
        assert!(weak.upgrade().is_some());
        assert!(directory_weak.upgrade().is_some());
        drop(observed.into_inner());
        assert!(weak.upgrade().is_none());
        assert!(directory_weak.upgrade().is_none());
    }

    #[test]
    fn standalone_input_invocation_close_timeout_retains_exact_descriptor() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 16);
        let weak = Arc::downgrade(&file);
        let input_directory = Arc::new(tempfile::tempdir().unwrap());
        let directory_weak = Arc::downgrade(&input_directory);
        let mut resources = CompilerInputResources::default();
        resources.add_directory(input_directory);
        resources.add_file(file);
        let observed = RefCell::new(None);
        let outcome = endpoint.execute_with_input_resources(&command, resources, |close| {
            *observed.borrow_mut() = Some(close)
        });
        assert!(outcome.action.as_ref().unwrap().success());
        let CompilerTransactionClose::Unconfirmed(evidence) = &outcome.close else {
            panic!("missing END acknowledgement cannot release inputs");
        };
        let CompilerTransactionCloseReason::EndFailed(failure) = &evidence.reason else {
            panic!("absolute END deadline is retained");
        };
        assert_eq!(failure.phase, CompilerTransactionClosePhase::EndRead);
        assert_eq!(failure.source.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            std::fs::read(directory.path().join("observed-input")).unwrap(),
            b"standalone compiler input"
        );
        drop(outcome);
        assert!(weak.upgrade().is_some());
        assert!(directory_weak.upgrade().is_some());
        drop(observed.into_inner());
        assert!(weak.upgrade().is_none());
        assert!(directory_weak.upgrade().is_none());
    }

    #[test]
    fn standalone_input_invocation_unwind_transfers_custody_to_affine_sink() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 5);
        let weak = Arc::downgrade(&file);
        let observed = RefCell::new(None);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            endpoint.invoke_with_input_files(
                &command,
                vec![file],
                |close| *observed.borrow_mut() = Some(close),
                |endpoint| -> Result<ExtractRun, SpawnError> {
                    assert!(endpoint.execute(&command).unwrap().success());
                    TRANSACTION_SCOPE.with(|scope| {
                        let mut scope = scope.borrow_mut();
                        let ScopedCompiler::Active { transaction, .. } =
                            &mut scope.as_mut().unwrap().compiler
                        else {
                            panic!("admitted invocation retains original owner");
                        };
                        let Some(TransactionTransport::Direct(endpoint)) =
                            transaction.transport.as_mut()
                        else {
                            panic!("direct fixture required");
                        };
                        endpoint.wait_observation_fault = true;
                    });
                    panic!("standalone action unwind");
                },
            )
        }));
        assert_eq!(
            unwind.unwrap_err().downcast_ref::<&str>(),
            Some(&"standalone action unwind")
        );
        assert!(weak.upgrade().is_some());
        let close = observed.into_inner().unwrap();
        let CompilerTransactionClose::Unconfirmed(evidence) = &close else {
            panic!("unwind close sink retains exact evidence");
        };
        assert_eq!(evidence.reason, CompilerTransactionCloseReason::Abandoned);
        let CompilerTransactionRetirement::Direct(retirement) = &evidence.retirement else {
            panic!("same direct process owner must retain retirement");
        };
        let retained = retirement._retained_child.as_ref().unwrap();
        assert!(retire_owned_child(&retained.0, false).exit.is_ok());
        drop(close);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn input_invocations_join_outer_transaction_and_keep_its_workload() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 5);
        let identity = endpoint.identity.clone();
        let weak = Arc::downgrade(&file);
        let outer_close = RefCell::new(None);
        let outer = with_compiler_transaction_for_workload(
            CompileWorkload::Preparation,
            |close| *outer_close.borrow_mut() = Some(close),
            || {
                let first = endpoint.execute_with_input_files(&command, vec![file], |_| {
                    panic!("joined invocation does not acquire a local close owner")
                });
                assert_eq!(first.close, CompilerTransactionClose::NotStarted);
                assert_eq!(first.action.unwrap().output.stdout, b"1");
                assert!(weak.upgrade().is_some());
                assert!(!directory.path().join("observed-input").exists());
                TRANSACTION_SCOPE.with(|scope| {
                    let scope = scope.borrow();
                    let ScopedCompiler::Active { transaction, .. } =
                        &scope.as_ref().unwrap().compiler
                    else {
                        panic!("one outer transport owner");
                    };
                    assert_eq!(transaction.workload, CompileWorkload::Preparation);
                });
                let second = CompilerEndpoint {
                    identity,
                    transport: Transport::Scoped,
                }
                .execute_with_input_files(&command, Vec::new(), |_| {
                    panic!("borrowed invocation cannot close the outer transaction")
                });
                assert_eq!(second.close, CompilerTransactionClose::NotStarted);
                assert_eq!(second.action.unwrap().output.stdout, b"2");
            },
        );
        assert_eq!(outer.close, CompilerTransactionClose::Clean);
        assert_eq!(outer_close.into_inner(), Some(outer.close));
        assert_eq!(
            std::fs::read(directory.path().join("observed-input")).unwrap(),
            b"standalone compiler input"
        );
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn standalone_input_invocation_begin_refusal_does_not_retain_unsubmitted_inputs() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 13);
        let weak = Arc::downgrade(&file);
        let observed = RefCell::new(None);
        let outcome = endpoint.execute_with_input_files(&command, vec![file], |close| {
            *observed.borrow_mut() = Some(close)
        });
        assert!(outcome.action.is_err());
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(_)
        ));
        assert!(weak.upgrade().is_none());
        assert!(!directory.path().join("observed-input").exists());
    }

    #[test]
    fn input_invocation_retains_files_when_earlier_admission_overrides_clean_end() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 5);
        let refused = tempfile::tempdir().unwrap();
        let refusal_spec = direct_handshake_fixture(refused.path(), 8);
        let weak = Arc::downgrade(&file);
        let observed = RefCell::new(None);
        let outer = with_compiler_transaction(
            |close| *observed.borrow_mut() = Some(close),
            || {
                assert!(CompilerEndpoint::bind_launch(refusal_spec).is_err());
                let local = endpoint.execute_with_input_files(&command, vec![file], |_| {
                    panic!("outer owner retains all admission history")
                });
                assert_eq!(local.close, CompilerTransactionClose::NotStarted);
                assert_eq!(local.action.unwrap().output.stdout, b"1");
            },
        );
        let CompilerTransactionClose::Unconfirmed(evidence) = &outer.close else {
            panic!("clean final END cannot erase earlier uncertain admission");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::AdmissionAborted(
                CompilerTransactionClosePhase::IdentityHandshake
            )
        );
        assert_eq!(
            std::fs::read(directory.path().join("observed-input")).unwrap(),
            b"standalone compiler input"
        );
        drop(outer);
        assert!(weak.upgrade().is_some());
        drop(observed.into_inner());
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn input_invocation_pre_begin_cancellation_releases_unsubmitted_files() {
        let directory = tempfile::tempdir().unwrap();
        let (endpoint, command, file) = standalone_input_fixture(directory.path(), 5);
        let weak = Arc::downgrade(&file);
        let input_directory = Arc::new(tempfile::tempdir().unwrap());
        let directory_weak = Arc::downgrade(&input_directory);
        let mut resources = CompilerInputResources::default();
        resources.add_directory(input_directory);
        resources.add_file(file);
        let observed = RefCell::new(None);
        let cancellation = CompilerTransactionCancellation::new();
        cancellation.cancel();
        let outer = with_compiler_transaction_cancellable(
            cancellation,
            |close| *observed.borrow_mut() = Some(close),
            || {
                let local = endpoint.execute_with_input_resources(&command, resources, |_| {
                    panic!("existing cancellation and close owner remain authoritative")
                });
                let error = local.action.unwrap_err();
                assert!(error.definitely_unsubmitted());
                assert_eq!(error.source.kind(), io::ErrorKind::Interrupted);
                assert_eq!(local.close, CompilerTransactionClose::NotStarted);
            },
        );
        assert_eq!(observed.into_inner(), Some(outer.close));
        assert!(weak.upgrade().is_none());
        assert!(directory_weak.upgrade().is_none());
        assert!(!directory.path().join("observed-input").exists());
    }

    #[test]
    fn compiler_input_files_survive_action_return_until_real_end() {
        for primary_failure in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let spec = direct_handshake_fixture(directory.path(), 5);
            let mut weak = std::sync::Weak::new();
            let outcome = scoped_transport_fixture_after_response(spec, primary_failure, || {
                let file = compiler_input_file(b"retained through actual END");
                std::fs::write(
                    directory.path().join("input-at-end"),
                    compiler_input_path(&file),
                )
                .unwrap();
                weak = Arc::downgrade(&file);
                assert!(retain_compiler_input_file(Arc::clone(&file)));
                assert!(retain_compiler_input_file(Arc::clone(&file)));
                assert_eq!(
                    Arc::strong_count(&file),
                    2,
                    "one lease per original descriptor"
                );
                // Returning drops the final action-local owner before the real
                // transport fixture reads the input while processing END.
            });
            assert_eq!(outcome.close, CompilerTransactionClose::Clean);
            assert_eq!(outcome.action.is_err(), primary_failure);
            assert_eq!(
                std::fs::read(directory.path().join("observed-input")).unwrap(),
                b"retained through actual END"
            );
            assert!(
                weak.upgrade().is_none(),
                "clean END releases physical custody"
            );
        }
    }

    #[test]
    fn compiler_input_files_follow_last_uncertain_close_observer() {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 6);
        let mut weak = std::sync::Weak::new();
        let outcome = scoped_transport_fixture_after_response(spec, false, || {
            let file = compiler_input_file(b"uncertain settlement");
            std::fs::write(
                directory.path().join("input-at-end"),
                compiler_input_path(&file),
            )
            .unwrap();
            weak = Arc::downgrade(&file);
            assert!(retain_compiler_input_file(file));
        });
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(_)
        ));
        assert_eq!(outcome.action, Ok(b"1".to_vec()));
        assert_eq!(
            std::fs::read(directory.path().join("observed-input")).unwrap(),
            b"uncertain settlement"
        );
        let observer = outcome.close.clone();
        drop(outcome);
        assert!(
            weak.upgrade().is_some(),
            "observed uncertainty still owns its inputs"
        );
        drop(observer);
        assert!(
            weak.upgrade().is_none(),
            "the final observation releases the file"
        );
    }

    #[test]
    fn compiler_input_files_have_no_unscoped_or_unstarted_owner() {
        let file = compiler_input_file(b"not submitted");
        let weak = Arc::downgrade(&file);
        assert!(!retain_compiler_input_file(Arc::clone(&file)));
        assert_eq!(Arc::strong_count(&file), 1);
        let outcome = observed_scope(|| {
            assert!(retain_compiler_input_file(file));
            assert!(weak.upgrade().is_some());
        });
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn compiler_input_file_histories_preserve_physical_custody() {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;
        let config = property_config(
            128,
            concat!(
                module_path!(),
                "::compiler_input_file_histories_preserve_physical_custody"
            ),
        );
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 6);
        let program = spec.program;
        TestRunner::new(config)
            .run(
                &(
                    proptest::collection::vec((0u8..3, 0usize..4), 0..64),
                    0usize..8,
                ),
                |(history, observations)| {
                    let mut owners: Vec<_> =
                        (0..4).map(|i| Some(compiler_input_file(&[i]))).collect();
                    let weak: Vec<_> = owners
                        .iter()
                        .map(|file| Arc::downgrade(file.as_ref().unwrap()))
                        .collect();
                    let mut retained = [false; 4];
                    let outcome = scoped_transport_fixture_after_response(
                        LaunchSpec::direct(program.clone()),
                        false,
                        || {
                            // Always reach repeated retention and dropping a local
                            // owner, then diversify surrounding observations/history.
                            for (operation, index) in
                                [(0, 0), (0, 0), (1, 0)].into_iter().chain(history)
                            {
                                match operation {
                                    0 => {
                                        if let Some(file) = &owners[index] {
                                            assert!(retain_compiler_input_file(Arc::clone(file)));
                                            retained[index] = true;
                                        }
                                    }
                                    1 => owners[index] = None,
                                    _ => {}
                                }
                                for index in 0..4 {
                                    assert_eq!(
                                        weak[index].strong_count(),
                                        usize::from(owners[index].is_some())
                                            + usize::from(retained[index])
                                    );
                                }
                            }
                        },
                    );
                    prop_assert!(matches!(
                        outcome.close,
                        CompilerTransactionClose::Unconfirmed(_)
                    ));
                    let mut observers: Vec<_> =
                        (0..observations).map(|_| outcome.close.clone()).collect();
                    drop(owners);
                    drop(outcome);
                    while !observers.is_empty() {
                        for index in 0..4 {
                            prop_assert_eq!(weak[index].upgrade().is_some(), retained[index]);
                        }
                        observers.pop();
                    }
                    prop_assert!(weak.iter().all(|file| file.upgrade().is_none()));
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn completed_success_survives_unsuccessful_frontend_close() {
        let outcome = scoped_transport_fixture(6, false);
        assert_eq!(outcome.action, Ok(b"1".to_vec()));
        let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
            panic!("close failure must remain separate");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::FrontendExitUnsuccessful
        );
        let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
            panic!("exact direct retirement required");
        };
        assert_eq!(retirement.exit.unwrap().code(), Some(17));
        assert_eq!(retirement.termination, CompilerTermination::NotRequested);
    }

    #[test]
    fn primary_failure_survives_unsuccessful_frontend_close() {
        let outcome = scoped_transport_fixture(6, true);
        assert_eq!(outcome.action, Err("primary action refusal"));
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence {
                reason: CompilerTransactionCloseReason::FrontendExitUnsuccessful,
                ..
            })
        ));
    }

    #[test]
    fn clean_scope_explicitly_closes_before_returning_completed_action() {
        let outcome = scoped_transport_fixture(5, false);
        assert_eq!(outcome.action, Ok(b"1".to_vec()));
        assert_eq!(outcome.close, CompilerTransactionClose::Clean);
    }

    #[test]
    fn abandonment_quarantines_and_reaps_exact_direct_transport() {
        let directory = tempfile::tempdir().unwrap();
        let cancellation = CompilerTransactionCancellation::new();
        let endpoint = CompilerEndpoint::bind_launch_with_cancellation(
            direct_handshake_fixture(directory.path(), 5),
            Some(&cancellation),
            Duration::from_secs(5),
        )
        .unwrap();
        let child = owned_direct_child(&cancellation).unwrap();
        let mut transaction = endpoint
            .transaction_with_cancellation(CompileWorkload::Foreground, Some(cancellation.clone()))
            .unwrap();
        let close = transaction.abandon();
        assert!(
            transaction.transport.is_none(),
            "quarantined transport cannot serve another request"
        );
        assert!(matches!(
            close,
            CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence {
                reason: CompilerTransactionCloseReason::Abandoned,
                ..
            })
        ));
        assert!(child.lock().unwrap().try_wait().unwrap().is_some());
        assert!(cancellation.state.lock().unwrap().target.is_none());
    }

    #[test]
    fn withdrawn_admission_releases_inputs_only_with_exact_retirement() {
        use std::os::unix::net::UnixListener;
        const EPOCH: [u8; 32] = [7; 32];
        const ID: u64 = 256;
        for (cancel, proof_epoch, proof_id) in [
            (true, EPOCH, ID),
            (true, EPOCH, ID + 1),
            (false, EPOCH, ID),
            (false, [8; 32], ID),
            (false, EPOCH, ID + 1),
        ] {
            let cancellation = cancel.then(CompilerTransactionCancellation::new);
            let peer_cancel = cancellation.clone();
            let directory = tempfile::tempdir().unwrap();
            let socket = directory.path().join("compiler.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let endpoint = CompilerEndpoint {
                identity: CompilerIdentity::daemon([3; 32], [4; 32], EPOCH),
                transport: Transport::Daemon {
                    socket,
                    epoch: EPOCH,
                },
            };
            let peer = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                stream.read_exact(&mut [0; 42]).unwrap();
                stream.write_all(&[1]).unwrap(); // ACCEPTED
                stream.write_all(&ID.to_le_bytes()[..3]).unwrap();
                if let Some(cancel) = peer_cancel {
                    cancel.cancel();
                }
                // No request or END. The client withdraws before it can
                // receive the rest of this exact admission and terminal.
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                let mut tail = ID.to_le_bytes()[3..].to_vec();
                tail.push(7); // TRANSACTION_UNSTARTED
                tail.extend(proof_epoch);
                tail.extend(proof_id.to_le_bytes());
                stream.write_all(&tail).unwrap();
            });
            let file = compiler_input_file(b"admission custody");
            let weak = Arc::downgrade(&file);
            let outcome = observed_scope(|| {
                assert!(retain_compiler_input_file(file));
                endpoint.transaction_with_cancellation_timeout(
                    CompileWorkload::Foreground,
                    cancellation,
                    if cancel {
                        Duration::from_secs(3)
                    } else {
                        Duration::from_millis(50)
                    },
                )
            });
            peer.join().unwrap();
            let error = outcome.action.unwrap_err();
            assert!(!error.permits_rebind());
            assert!(!error.definitely_unsubmitted());
            let exact = (proof_epoch, proof_id) == (EPOCH, ID);
            assert_eq!(
                outcome.close.resources_retired(),
                exact,
                "{:?}",
                outcome.close
            );
            assert!(!outcome.close.is_clean());
            let (CompilerTransactionClose::Retired(evidence)
            | CompilerTransactionClose::Unconfirmed(evidence)) = &outcome.close
            else {
                panic!("withdrawn admission must settle abnormally");
            };
            if cancel {
                assert_eq!(evidence.reason, CompilerTransactionCloseReason::Cancelled);
            } else {
                assert!(matches!(
                    evidence.reason,
                    CompilerTransactionCloseReason::AdmissionFailed(_)
                ));
                assert_eq!(error.source.kind(), io::ErrorKind::TimedOut);
            }
            if exact {
                assert!(matches!(
                    &evidence.retirement,
                    CompilerTransactionRetirement::DaemonNotStarted(proof)
                        if proof.epoch == EPOCH && proof.admission_id.get() == ID
                ));
            } else {
                assert!(matches!(
                    &evidence.retirement,
                    CompilerTransactionRetirement::DaemonUnobserved { .. }
                ));
            }
            assert_eq!(weak.upgrade().is_none(), exact);
            drop(outcome.close);
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    fn begin_refusal_retains_actual_retirement_in_scoped_close_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 4);
        let outcome = observed_scope(|| {
            CompilerEndpoint::bind_launch(spec).and_then(|endpoint| {
                endpoint.transaction_with_cancellation_timeout(
                    CompileWorkload::Foreground,
                    None,
                    Duration::from_millis(100),
                )
            })
        });
        let primary = outcome.action.unwrap_err();
        assert_eq!(primary.source.kind(), io::ErrorKind::TimedOut);
        assert!(!primary.permits_rebind());
        let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
            panic!("owned BEGIN cannot become NotStarted");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::AdmissionAborted(
                CompilerTransactionClosePhase::BeginHandshake
            )
        );
        let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
            panic!("actual direct retirement required");
        };
        assert!(
            retirement.exit.is_ok(),
            "refusal must retain actual reap evidence"
        );
    }

    #[test]
    fn close_diagnostic_distinguishes_action_retirement_from_earlier_uncertainty() {
        let confirmed = CompilerTransactionClose::Retired(CompilerTransactionCloseEvidence::new(
            CompilerTransactionCloseReason::FailedRequest,
            CompilerTransactionRetirement::DaemonEndAcknowledged(DaemonEndAcknowledgement {
                epoch: [7; 32],
                admission_id: 19,
            }),
        ));
        let primary = "actual compiler refusal";
        assert_eq!(
            confirmed.failure_message(Some(&primary)),
            "actual compiler refusal; compiler action retired; resources confirmed retired"
        );
        let diagnostic = confirmed.diagnostic();
        assert!(diagnostic.resources_retired);
        assert_eq!(diagnostic.kind, CompilerCloseKind::Retired);
        assert!(matches!(
            diagnostic.reason,
            Some(CompilerCloseReasonDiagnostic::FailedRequest)
        ));
        assert!(matches!(
            diagnostic.retirement,
            Some(CompilerRetirementDiagnostic::DaemonEndAcknowledged {
                admission_id: 19,
                ..
            })
        ));
        let CompilerTransactionClose::Retired(mut evidence) = confirmed else {
            unreachable!()
        };
        evidence.earlier.push(CompilerTransactionClose::Unconfirmed(
            CompilerTransactionCloseEvidence::new(
                CompilerTransactionCloseReason::AdmissionAborted(
                    CompilerTransactionClosePhase::BeginHandshake,
                ),
                CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
            ),
        ));
        // Even an unnormalized retained observation cannot hide earlier uncertainty.
        let uncertain = CompilerTransactionClose::Retired(evidence);
        let diagnostic = uncertain.diagnostic();
        assert!(!diagnostic.resources_retired);
        assert_eq!(
            (diagnostic.earlier_closes, diagnostic.earlier_unconfirmed),
            (1, 1)
        );
        assert_eq!(
            uncertain.failure_message(Some(&primary)),
            "actual compiler refusal; compiler close remains unconfirmed"
        );
        let bytes = serde_json::to_vec(&diagnostic).unwrap();
        assert!(bytes.len() < 1536);
        assert_eq!(
            serde_json::from_slice::<CompilerCloseDiagnostic>(&bytes).unwrap(),
            diagnostic
        );
    }

    #[test]
    fn clean_final_close_does_not_erase_earlier_admission_retirement_uncertainty() {
        let refused = tempfile::tempdir().unwrap();
        let refused_spec = direct_handshake_fixture(refused.path(), 8);
        let healthy = tempfile::tempdir().unwrap();
        let healthy_spec = direct_handshake_fixture(healthy.path(), 5);
        let outcome = observed_scope(|| {
            let refusal = CompilerEndpoint::bind_launch(refused_spec).unwrap_err();
            assert!(
                refusal.permits_rebind(),
                "identity refusal submitted no compiler request"
            );
            let endpoint = CompilerEndpoint::bind_launch(healthy_spec).unwrap();
            let identity = endpoint.identity.clone();
            let transaction = endpoint.transaction().unwrap();
            TRANSACTION_SCOPE.with(|scope| {
                scope.borrow_mut().as_mut().unwrap().compiler = ScopedCompiler::Active {
                    transaction,
                    program: "fixture".into(),
                }
            });
            let command = ExtractCmd {
                program: "fixture".into(),
                bin_source: BinSource::Explicit,
                request: ExtractRequest::default(),
                worker_affinity_hint: None,
            };
            CompilerEndpoint {
                identity,
                transport: Transport::Scoped,
            }
            .execute(&command)
            .unwrap()
            .output
            .stdout
        });
        assert_eq!(outcome.action, b"1".to_vec());
        assert!(matches!(
            outcome.close,
            CompilerTransactionClose::Unconfirmed(CompilerTransactionCloseEvidence {
                reason: CompilerTransactionCloseReason::AdmissionAborted(
                    CompilerTransactionClosePhase::IdentityHandshake
                ),
                ..
            })
        ));
    }

    fn scratch_close_report() -> CompilerFrontendCloseReport {
        CompilerFrontendCloseReport {
            worker: CompilerWorkerRetirement::Reaped(
                crate::CompilerProcessExit::decode(0).unwrap(),
            ),
            scratch: CompilerScratchRetirement::Unconfirmed(vec![CompilerScratchFailure {
                path: PathBuf::from(OsString::from_vec(b"/owned/products/invalid-\xff".to_vec())),
                phase: crate::frontend::ScratchCleanupPhase::Products,
                cause: CompilerIoCause::from(&io::Error::from_raw_os_error(20)),
            }]),
        }
    }

    fn report_transport_fixture(
        bytes: &[u8],
        phase: u8,
        primary: bool,
    ) -> CompilerTransactionOutcome<Result<Vec<u8>, &'static str>> {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("failure-end"), bytes).unwrap();
        scoped_transport_fixture_in(directory.path(), phase, primary)
    }

    #[test]
    fn completed_action_retains_reported_worker_reap_and_exact_scratch_failure() {
        let report = scratch_close_report();
        let mut bytes = Vec::new();
        write_failure_end(&mut bytes, &report).unwrap();
        for primary in [false, true] {
            let outcome = report_transport_fixture(&bytes, 7, primary);
            if primary {
                assert_eq!(outcome.action, Err("primary action refusal"));
            } else {
                assert_eq!(outcome.action, Ok(b"1".to_vec()));
            }
            let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
                panic!("negative END cannot confirm close");
            };
            assert_eq!(
                evidence.reason,
                CompilerTransactionCloseReason::FrontendReportedFailure
            );
            let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
                panic!("direct facts required");
            };
            assert_eq!(retirement.exit.unwrap().code(), Some(17));
            assert_eq!(retirement.termination, CompilerTermination::NotRequested);
            assert_eq!(retirement.worker_report, Some(report.clone()));
        }
    }

    #[test]
    fn malformed_truncated_oversized_and_trailing_end_reports_never_confirm_close() {
        let mut valid = Vec::new();
        write_failure_end(&mut valid, &scratch_close_report()).unwrap();
        let mut oversized = FAILURE_END_MAGIC.to_vec();
        oversized.extend_from_slice(&((MAX_FAILURE_END_BYTES + 1) as u32).to_le_bytes());
        let mut trailing = valid.clone();
        trailing.push(0);
        let cases = [
            b"INVALID!".to_vec(),
            valid[..7].to_vec(),
            oversized,
            trailing,
        ];
        for bytes in cases {
            let outcome = report_transport_fixture(&bytes, 7, false);
            assert_eq!(outcome.action, Ok(b"1".to_vec()));
            let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
                panic!("bad END cannot confirm close");
            };
            let CompilerTransactionCloseReason::EndFailed(error) = evidence.reason else {
                panic!("typed protocol failure required");
            };
            assert_eq!(error.phase, CompilerTransactionClosePhase::EndRead);
            let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
                panic!("frontend retirement required");
            };
            assert!(retirement.exit.is_ok());
            assert!(
                retirement.worker_report.is_none(),
                "malformed frame proves no worker facts"
            );
        }
    }

    #[test]
    fn failure_end_report_conflicting_with_exit_zero_is_unconfirmed() {
        let report = scratch_close_report();
        let mut bytes = Vec::new();
        write_failure_end(&mut bytes, &report).unwrap();
        let outcome = report_transport_fixture(&bytes, 11, false);
        let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
            panic!("contradiction cannot confirm close");
        };
        let CompilerTransactionCloseReason::EndFailed(error) = evidence.reason else {
            panic!("typed contradiction required");
        };
        assert_eq!(error.phase, CompilerTransactionClosePhase::EndRead);
        assert_eq!(error.source.kind(), io::ErrorKind::InvalidData);
        let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
            panic!("direct facts required");
        };
        assert!(retirement.exit.unwrap().success());
        assert_eq!(retirement.worker_report, Some(report));
    }

    #[test]
    fn end_report_requires_eof_under_the_same_absolute_deadline() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        write_failure_end(&mut writer, &scratch_close_report()).unwrap();
        // Keep the writer alive: valid frame bytes alone cannot prove close.
        let error = read_failure_end(
            &mut reader,
            Instant::now() + Duration::from_millis(50),
            || false,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn empty_close_eof_after_deadline_cannot_confirm_success() {
        struct DelayedEof(UnixStream);
        impl std::os::fd::AsRawFd for DelayedEof {
            fn as_raw_fd(&self) -> std::os::fd::RawFd {
                self.0.as_raw_fd()
            }
        }
        impl Read for DelayedEof {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "deterministic delayed EOF observation"
                )]
                std::thread::sleep(Duration::from_millis(75));
                self.0.read(bytes)
            }
        }
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(writer);
        let error = read_failure_end(
            &mut DelayedEof(reader),
            Instant::now() + Duration::from_millis(50),
            || false,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn close_report_requires_a_terminal_wait_status() {
        let mut body = encode_failure_end(&scratch_close_report()).unwrap();
        for raw in [0x137fi32, 0xffff, 0x80, 0x0109, 0x10000, -1] {
            body[1..5].copy_from_slice(&raw.to_le_bytes());
            assert_eq!(
                decode_failure_end(&body).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "raw {raw:#x}"
            );
        }
        for raw in [
            0i32,
            0xff00,
            libc::SIGTERM,
            libc::SIGSEGV | 0x80,
            libc::SIGRTMAX(),
        ] {
            body[1..5].copy_from_slice(&raw.to_le_bytes());
            assert_eq!(
                encode_failure_end(&decode_failure_end(&body).unwrap()).unwrap(),
                body
            );
        }
    }

    #[test]
    fn close_codec_refuses_contradictory_worker_scratch_facts_and_count_growth() {
        let clean = CompilerFrontendCloseReport {
            worker: CompilerWorkerRetirement::Reaped(
                crate::CompilerProcessExit::decode(0).unwrap(),
            ),
            scratch: CompilerScratchRetirement::Confirmed,
        };
        assert!(
            encode_failure_end(&clean).is_err(),
            "successful close has no extra ACK"
        );
        let mut oversized = scratch_close_report();
        let CompilerScratchRetirement::Unconfirmed(failures) = &mut oversized.scratch else {
            unreachable!()
        };
        failures.resize(MAX_SCRATCH_FAILURES + 1, failures[0].clone());
        assert!(encode_failure_end(&oversized).is_err());
        let mut malformed = encode_failure_end(&scratch_close_report()).unwrap();
        malformed[5] = 0; // Reaped worker with unobserved scratch is not a closed fact.
        assert!(decode_failure_end(&malformed).is_err());
    }

    #[test]
    fn unwind_close_sink_retains_exact_child_after_retirement_observation_failure() {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 5);
        let retained = RefCell::new(None);
        let input = RefCell::new(std::sync::Weak::new());
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_compiler_transaction(
                |close| *retained.borrow_mut() = Some(close),
                || {
                    let file = compiler_input_file(b"input surviving unwind");
                    *input.borrow_mut() = Arc::downgrade(&file);
                    assert!(retain_compiler_input_file(file));
                    let endpoint = CompilerEndpoint::bind_launch(spec).unwrap();
                    let mut transaction = endpoint.transaction().unwrap();
                    let Some(TransactionTransport::Direct(endpoint)) =
                        transaction.transport.as_mut()
                    else {
                        panic!("direct fixture required");
                    };
                    endpoint.wait_observation_fault = true;
                    TRANSACTION_SCOPE.with(|scope| {
                        scope.borrow_mut().as_mut().unwrap().compiler = ScopedCompiler::Active {
                            transaction,
                            program: "fixture".into(),
                        }
                    });
                    panic!("original action unwind");
                },
            )
        }));
        assert_eq!(
            unwind.unwrap_err().downcast_ref::<&str>(),
            Some(&"original action unwind")
        );
        let Some(CompilerTransactionClose::Unconfirmed(evidence)) = retained.into_inner() else {
            panic!("owning sink must survive unwind");
        };
        assert!(
            input.borrow().upgrade().is_some(),
            "unwind sink retains input custody"
        );
        assert_eq!(evidence.reason, CompilerTransactionCloseReason::Abandoned);
        let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
            panic!("exact process custody required");
        };
        assert!(retirement.exit.is_err());
        let held = retirement
            ._retained_child
            .as_ref()
            .expect("failed observation must retain exact child");
        let actual = retire_owned_child(&held.0, false);
        assert!(
            actual.exit.is_ok(),
            "same owner can subsequently observe actual reap"
        );
        assert!(actual._retained_child.is_none());
        drop(evidence.input_custody);
        assert!(input.borrow().upgrade().is_none());
    }

    #[test]
    fn stale_direct_frontend_success_cannot_confirm_strengthened_close_contract() {
        let directory = tempfile::tempdir().unwrap();
        let spec = direct_handshake_fixture(directory.path(), 13);
        let outcome = observed_scope(|| {
            CompilerEndpoint::bind_launch(spec).and_then(CompilerEndpoint::transaction)
        });
        let primary = outcome.action.unwrap_err();
        assert!(
            !primary.permits_rebind(),
            "stale accepted grammar cannot authorize replay"
        );
        assert_eq!(primary.source.kind(), io::ErrorKind::UnexpectedEof);
        let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
            panic!("legacy frontend cannot confirm direct transaction close");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::AdmissionAborted(
                CompilerTransactionClosePhase::BeginHandshake
            )
        );
        let CompilerTransactionRetirement::Direct(retirement) = evidence.retirement else {
            panic!("actual stale frontend retirement required");
        };
        assert!(
            retirement.exit.unwrap().success(),
            "stale exit0 alone is not close evidence"
        );
        assert!(retirement.worker_report.is_none());
    }

    #[derive(Clone, Copy)]
    enum DaemonFixtureBehavior {
        Normal,
        CancelBeforeAdmission,
        CancelBegin,
        CancelRequest,
    }

    #[derive(Default, Debug)]
    struct DaemonFixtureCounts {
        preflights: usize,
        begins: usize,
        admissions: usize,
        requests: usize,
        ends: usize,
        active: usize,
        hints: Vec<Option<CompilerWorkerLocation>>,
    }

    /// The peer speaks the actual preflight/transaction protocol. Its census is
    /// independent of the client's private scope state and uses no ambient env.
    struct DeferredDaemonFixture {
        _directory: tempfile::TempDir,
        socket: PathBuf,
        epoch: Arc<Mutex<[u8; 32]>>,
        counts: Arc<Mutex<DaemonFixtureCounts>>,
        server: Option<std::thread::JoinHandle<()>>,
    }

    impl DeferredDaemonFixture {
        fn new(
            behavior: DaemonFixtureBehavior,
            cancellation: CompilerTransactionCancellation,
        ) -> Self {
            use std::os::unix::net::UnixListener;
            let directory = tempfile::tempdir().unwrap();
            let socket = directory.path().join("compiler.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let epoch = Arc::new(Mutex::new([9; 32]));
            let counts = Arc::new(Mutex::new(DaemonFixtureCounts::default()));
            let server_epoch = Arc::clone(&epoch);
            let server_counts = Arc::clone(&counts);
            let server = std::thread::spawn(move || {
                let mut handlers = Vec::new();
                for connection in listener.incoming() {
                    let mut connection = connection.unwrap();
                    connection
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    connection
                        .set_write_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut kind = [0; 8];
                    connection.read_exact(&mut kind).unwrap();
                    if &kind == b"TESTSTOP" {
                        break;
                    }
                    if &kind == b"TPDPF001" {
                        server_counts.lock().unwrap().preflights += 1;
                        connection.write_all(b"TPDPI006").unwrap();
                        connection.write_all(&[7; 32]).unwrap();
                        connection.write_all(&[8; 32]).unwrap();
                        connection
                            .write_all(&*server_epoch.lock().unwrap())
                            .unwrap();
                        connection.write_all(&[0]).unwrap();
                        continue;
                    }
                    assert_eq!(&kind, daemon::TRANSACTION);
                    let mut requested_epoch = [0; 32];
                    connection.read_exact(&mut requested_epoch).unwrap();
                    let mut workload = [0];
                    connection.read_exact(&mut workload).unwrap();
                    assert_eq!(workload, [0]);
                    let mut affinity = [0];
                    connection.read_exact(&mut affinity).unwrap();
                    let hint = match affinity[0] {
                        0 => None,
                        1 => {
                            let mut slot = [0; 4];
                            let mut instance = [0; 32];
                            connection.read_exact(&mut slot).unwrap();
                            connection.read_exact(&mut instance).unwrap();
                            Some(CompilerWorkerLocation::started(
                                requested_epoch,
                                u32::from_le_bytes(slot),
                                instance,
                            ))
                        }
                        _ => panic!("invalid affinity frame"),
                    };
                    server_counts.lock().unwrap().hints.push(hint);
                    server_counts.lock().unwrap().begins += 1;
                    if requested_epoch != *server_epoch.lock().unwrap() {
                        let message = b"replaced daemon epoch";
                        connection.write_all(&[0]).unwrap();
                        connection
                            .write_all(&(message.len() as u32).to_le_bytes())
                            .unwrap();
                        connection.write_all(message).unwrap();
                        continue;
                    }
                    if matches!(behavior, DaemonFixtureBehavior::CancelBeforeAdmission) {
                        cancellation.cancel();
                        // Same explicit BUSY reply as a cancelled waiter.
                        assert_eq!(connection.read(&mut [0]).unwrap(), 0);
                        connection.write_all(&[2]).unwrap();
                        continue;
                    }
                    let admission = {
                        let mut counts = server_counts.lock().unwrap();
                        counts.admissions += 1;
                        counts.active += 1;
                        counts.admissions as u64
                    };
                    let counts = Arc::clone(&server_counts);
                    let cancellation = cancellation.clone();
                    handlers.push(std::thread::spawn(move || {
                        struct Permit(Arc<Mutex<DaemonFixtureCounts>>);
                        impl Drop for Permit {
                            fn drop(&mut self) {
                                self.0.lock().unwrap().active -= 1;
                            }
                        }
                        let _permit = Permit(counts.clone());
                        if matches!(behavior, DaemonFixtureBehavior::CancelBegin) {
                            cancellation.cancel();
                            return;
                        }
                        connection.write_all(&[1]).unwrap();
                        connection.write_all(&admission.to_le_bytes()).unwrap();
                        daemon::write_worker_started(
                            &mut connection,
                            &requested_epoch,
                            0,
                            &[1; 32],
                        )
                        .unwrap();
                        loop {
                            let mut command = [0];
                            if connection.read_exact(&mut command).is_err() {
                                break;
                            }
                            match command[0] {
                                daemon::TRANSACTION_END => {
                                    counts.lock().unwrap().ends += 1;
                                    connection
                                        .write_all(&[daemon::TRANSACTION_END_ACK])
                                        .unwrap();
                                    break;
                                }
                                daemon::TRANSACTION_REQUEST => {
                                    let _ = daemon::read_request(&mut connection).unwrap();
                                    let request = {
                                        let mut counts = counts.lock().unwrap();
                                        counts.requests += 1;
                                        counts.requests
                                    };
                                    if matches!(behavior, DaemonFixtureBehavior::CancelRequest) {
                                        cancellation.cancel();
                                        break;
                                    }
                                    connection.write_all(&[daemon::TRANSACTION_OUTPUT]).unwrap();
                                    daemon::write_response(
                                        &mut connection,
                                        &crate::ReceivedCompilerDiagnostic {
                                            code: 0,
                                            stdout: vec![request as u8],
                                            stderr: Vec::new(),
                                        },
                                    )
                                    .unwrap();
                                }
                                _ => panic!("invalid transaction command"),
                            }
                        }
                    }));
                }
                for handler in handlers {
                    handler.join().unwrap();
                }
            });
            Self {
                _directory: directory,
                socket,
                epoch,
                counts,
                server: Some(server),
            }
        }

        fn command(&self) -> ExtractCmd {
            ExtractCmd {
                program: "fixture".into(),
                bin_source: BinSource::Explicit,
                request: ExtractRequest::default(),
                worker_affinity_hint: None,
            }
        }

        fn bind(&self, command: &ExtractCmd) -> Result<CompilerEndpoint, SpawnError> {
            let identity = bind_scoped_endpoint(command, None, |_| {
                let binding = daemon::preflight(&self.socket).unwrap();
                Ok(CompilerEndpoint {
                    identity: CompilerIdentity::daemon(
                        binding.producer,
                        binding.consumed_worker,
                        binding.epoch,
                    ),
                    transport: Transport::Daemon {
                        socket: self.socket.clone(),
                        epoch: binding.epoch,
                    },
                })
            })?;
            Ok(CompilerEndpoint {
                identity,
                transport: Transport::Scoped,
            })
        }

        fn settle(&mut self) {
            let Some(server) = self.server.take() else {
                return;
            };
            UnixStream::connect(&self.socket)
                .unwrap()
                .write_all(b"TESTSTOP")
                .unwrap();
            server.join().unwrap();
        }
    }

    impl Drop for DeferredDaemonFixture {
        fn drop(&mut self) {
            self.settle();
        }
    }

    #[test]
    fn owned_binding_refuses_absent_stale_and_unavailable_service() {
        struct Restore(Vec<(&'static str, Option<OsString>)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (name, value) in self.0.drain(..) {
                    match value {
                        Some(value) => std::env::set_var(name, value),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let _restore = Restore(
            [
                crate::DAEMON_SOCKET_ENV,
                crate::REQUIRED_DAEMON_ENDPOINT_ENV,
            ]
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect(),
        );
        let fixture = DeferredDaemonFixture::new(
            DaemonFixtureBehavior::Normal,
            CompilerTransactionCancellation::new(),
        );
        let command = fixture.command();
        std::env::remove_var(crate::REQUIRED_DAEMON_ENDPOINT_ENV);
        std::env::set_var(crate::DAEMON_SOCKET_ENV, &fixture.socket);
        assert!(command.bind_owned().unwrap_err().definitely_unsubmitted());
        assert_eq!(fixture.counts.lock().unwrap().preflights, 0);

        let identity = daemon::preflight(&fixture.socket).unwrap().identity();
        std::env::set_var(crate::REQUIRED_DAEMON_ENDPOINT_ENV, "stale owned identity");
        assert!(command.bind_owned().unwrap_err().definitely_unsubmitted());

        std::env::set_var(crate::REQUIRED_DAEMON_ENDPOINT_ENV, identity.to_hex());
        std::env::set_var(
            crate::DAEMON_SOCKET_ENV,
            fixture.socket.with_extension("absent"),
        );
        assert!(command.bind_owned().unwrap_err().definitely_unsubmitted());

        std::env::set_var(crate::DAEMON_SOCKET_ENV, &fixture.socket);
        let bound = command.bind_owned().unwrap();
        assert_eq!(bound.identity(), &identity);
        assert!(matches!(bound.transport, Transport::Daemon { .. }));
        drop(bound);
        let outcome = with_compiler_transaction_for_workload(
            CompileWorkload::Foreground,
            |_| {},
            || {
                let scoped = fixture.bind(&command).unwrap();
                assert_eq!(scoped.identity(), &identity);
                std::env::set_var(
                    crate::REQUIRED_DAEMON_ENDPOINT_ENV,
                    "another owned identity",
                );
                assert!(command.bind_owned().unwrap_err().definitely_unsubmitted());
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
        let counts = fixture.counts.lock().unwrap();
        assert_eq!((counts.begins, counts.requests), (0, 0));
        drop(counts);

        std::env::remove_var(crate::DAEMON_SOCKET_ENV);
        std::env::remove_var(crate::REQUIRED_DAEMON_ENDPOINT_ENV);
        let directory = tempfile::tempdir().unwrap();
        let direct = direct_handshake_fixture(directory.path(), 5);
        let mut command = fixture.command();
        command.program = direct.program;
        let outcome = with_compiler_transaction_for_workload(
            CompileWorkload::Foreground,
            |_| {},
            || {
                let scoped = command.bind().unwrap();
                std::env::set_var(
                    crate::REQUIRED_DAEMON_ENDPOINT_ENV,
                    scoped.identity().to_hex(),
                );
                assert!(
                    command.bind_owned().unwrap_err().definitely_unsubmitted(),
                    "matching text cannot turn a direct scope into an owned service"
                );
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::Clean);
    }

    #[test]
    fn malformed_exact_inputs_response_poisoning_preserves_original_end_owner() {
        let mut fixture = DeferredDaemonFixture::new(
            DaemonFixtureBehavior::Normal,
            CompilerTransactionCancellation::new(),
        );
        let mut command = fixture.command();
        command.ensure_exact_inputs(crate::ExactInputsRequest {
            root: "a".repeat(64),
            acquisition: crate::ExactInputsAcquisition::Resident(
                crate::WorldRealizationRef::parse(&("11".repeat(32) + ".7")).unwrap(),
            ),
        });
        let settled = with_compiler_transaction(
            |_| {},
            || {
                let file = compiler_input_file(b"exact input ownership");
                let weak = Arc::downgrade(&file);
                assert!(retain_compiler_input_file(file));
                let endpoint = fixture.bind(&command).unwrap();
                let failure = endpoint.execute(&command).unwrap_err();
                assert!(!failure.permits_rebind());
                assert!(!failure.definitely_unsubmitted());
                assert!(
                    weak.upgrade().is_some(),
                    "response failure cannot release inputs before END"
                );
                // The same pinned transaction refuses another submission after the
                // accepted machine response failed validation.
                let failure = fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap_err();
                assert!(!failure.permits_rebind());
            },
        );
        assert!(matches!(
            settled.close,
            CompilerTransactionClose::Retired(_)
        ));
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(
            (
                counts.begins,
                counts.admissions,
                counts.requests,
                counts.ends,
                counts.active
            ),
            (1, 1, 1, 1, 0)
        );
    }

    #[test]
    fn scoped_worker_hint_is_placement_only_and_active_transactions_stay_pinned() {
        let mut fixture = DeferredDaemonFixture::new(
            DaemonFixtureBehavior::Normal,
            CompilerTransactionCancellation::new(),
        );
        let mut command = fixture.command();
        let first = with_compiler_transaction(
            |_| {},
            || {
                fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap()
                    .worker_location
                    .unwrap()
            },
        );
        assert_eq!(first.close, CompilerTransactionClose::Clean);
        let actual = first.action;
        command.set_worker_affinity_hint(Some(actual.clone()));
        let before = daemon::compile_request_correlation(Path::new("/tmp"), &command.request);
        let second = with_compiler_transaction(
            |_| {},
            || {
                let endpoint = fixture.bind(&command).unwrap();
                assert_eq!(
                    fixture.counts.lock().unwrap().begins,
                    1,
                    "hint selection precedes lazy BEGIN"
                );
                assert_eq!(
                    endpoint.execute(&command).unwrap().worker_location.as_ref(),
                    Some(&actual)
                );
                command.set_worker_affinity_hint(None);
                assert_eq!(
                    fixture
                        .bind(&command)
                        .unwrap()
                        .execute(&command)
                        .unwrap()
                        .worker_location
                        .as_ref(),
                    Some(&actual)
                );
            },
        );
        assert_eq!(second.close, CompilerTransactionClose::Clean);
        assert_eq!(
            before,
            daemon::compile_request_correlation(Path::new("/tmp"), &command.request)
        );
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(counts.hints, [None, Some(actual)]);
        assert_eq!((counts.begins, counts.requests, counts.ends), (2, 3, 2));
    }

    #[test]
    fn standalone_daemon_input_invocation_keeps_exact_admission_and_close() {
        for behavior in [
            DaemonFixtureBehavior::Normal,
            DaemonFixtureBehavior::CancelRequest,
        ] {
            let mut fixture =
                DeferredDaemonFixture::new(behavior, CompilerTransactionCancellation::new());
            let command = fixture.command();
            let binding = daemon::preflight(&fixture.socket).unwrap();
            let endpoint = CompilerEndpoint {
                identity: CompilerIdentity::daemon(
                    binding.producer,
                    binding.consumed_worker,
                    binding.epoch,
                ),
                transport: Transport::Daemon {
                    socket: fixture.socket.clone(),
                    epoch: binding.epoch,
                },
            };
            let file = compiler_input_file(b"exact standalone daemon input");
            let weak = Arc::downgrade(&file);
            let observed = RefCell::new(None);
            let outcome = endpoint.execute_with_input_files(&command, vec![file], |close| {
                *observed.borrow_mut() = Some(close)
            });
            let expected_ends = if matches!(behavior, DaemonFixtureBehavior::Normal) {
                assert_eq!(outcome.action.as_ref().unwrap().output.stdout, [1]);
                assert_eq!(outcome.close, CompilerTransactionClose::Clean);
                assert!(weak.upgrade().is_none());
                1
            } else {
                let error = outcome.action.as_ref().unwrap_err();
                assert!(!error.permits_rebind());
                assert!(!error.definitely_unsubmitted());
                assert!(matches!(
                    outcome.close,
                    CompilerTransactionClose::Unconfirmed(_)
                ));
                assert!(weak.upgrade().is_some());
                0
            };
            drop(outcome);
            assert_eq!(weak.upgrade().is_some(), expected_ends == 0);
            drop(observed.into_inner());
            assert!(weak.upgrade().is_none());
            fixture.settle();
            let counts = fixture.counts.lock().unwrap();
            assert_eq!(
                (
                    counts.preflights,
                    counts.begins,
                    counts.admissions,
                    counts.requests,
                    counts.ends,
                    counts.active
                ),
                (1, 1, 1, 1, expected_ends, 0),
                "already bound endpoint admits and submits once without rebinding"
            );
        }
    }

    #[test]
    fn scoped_daemon_host_preparation_has_no_admission_and_reuses_exact_binding() {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;
        let config = property_config(
            128,
            concat!(
                module_path!(),
                "::scoped_daemon_host_preparation_has_no_admission_and_reuses_exact_binding"
            ),
        );
        let mut runner = TestRunner::new(config);
        // Host reads/work can surround any physical request. Exact protocol
        // admissions independently distinguish availability from capacity use.
        runner
            .run(
                &proptest::collection::vec((0_u8..3, 0_usize..32), 0..32),
                |history| {
                    let cancellation = CompilerTransactionCancellation::new();
                    let mut fixture = DeferredDaemonFixture::new(
                        DaemonFixtureBehavior::Normal,
                        cancellation.clone(),
                    );
                    let command = fixture.command();
                    let mut requests = 0;
                    let outcome = with_compiler_transaction_cancellable(
                        cancellation,
                        |_| {},
                        || {
                            let expected = fixture.bind(&command).unwrap().identity.clone();
                            let history = [(0, 0), (1, 17)].into_iter().chain(history).chain([
                                (2, 0),
                                (1, 23),
                                (2, 0),
                            ]);
                            for (operation, work) in history {
                                let bound = fixture.bind(&command).unwrap();
                                assert_eq!(bound.identity, expected);
                                if operation == 2 {
                                    requests += 1;
                                    assert_eq!(
                                        bound.execute(&command).unwrap().output.stdout,
                                        [requests as u8]
                                    );
                                } else if operation == 1 {
                                    // Reversible host preparation does not execute GHC.
                                    let digest = blake3::hash(&vec![7; work]);
                                    assert_ne!(digest.as_bytes(), &[0; 32]);
                                }
                                let counts = fixture.counts.lock().unwrap();
                                assert_eq!(counts.preflights, 1);
                                assert_eq!(counts.admissions, usize::from(requests > 0));
                                assert_eq!(counts.active, usize::from(requests > 0));
                                assert_eq!(counts.requests, requests);
                                assert_eq!(counts.begins, usize::from(requests > 0),
                            "first physical use alone admits; dependent requests remain pinned");
                            }
                        },
                    );
                    prop_assert_eq!(outcome.close, CompilerTransactionClose::Clean);
                    fixture.settle();
                    prop_assert_eq!(fixture.counts.lock().unwrap().active, 0);
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn synchronous_host_checkpoints_after_end_do_not_admit_a_compiler() {
        let cancellation = CompilerTransactionCancellation::new();
        let host = cancellation.host_admission_cancellation();
        let mut fixture =
            DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
        let command = fixture.command();
        let outcome = with_compiler_transaction_cancellable(
            cancellation.clone(),
            |_| {},
            || {
                fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap()
                    .output
                    .stdout
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::Clean);
        fixture.settle();
        host.run_sync(|| {
            TRANSACTION_SCOPE.with(|scope| assert!(scope.borrow().is_none()));
            compiler_host_checkpoint().unwrap();
            let inner = HostAdmissionCancellation::new();
            let mut steps = 0;
            let work: io::Result<()> = inner.run_sync(|| {
                for _ in 0..4096 {
                    compiler_host_checkpoint()?;
                    steps += 1;
                    if steps == 3 {
                        cancellation.cancel_host_admission();
                    }
                }
                Ok(())
            });
            assert_eq!(work.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert_eq!(
                steps, 3,
                "a deep checkpoint observes its cancelled outer owner"
            );
        });
        compiler_host_checkpoint().unwrap();
        assert_eq!(outcome.action, [1]);
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(
            (
                counts.requests,
                counts.begins,
                counts.admissions,
                counts.ends,
                counts.active
            ),
            (1, 1, 1, 1, 0)
        );
    }

    #[test]
    fn nested_host_checkpoints_preserve_ancestors_and_restore_after_panic() {
        let outer_owner = CompilerTransactionCancellation::new();
        let outer = outer_owner.host_admission_cancellation();
        let inner_owner = CompilerTransactionCancellation::new();
        let inner = inner_owner.host_admission_cancellation();
        compiler_host_checkpoint().unwrap();
        outer.run_sync(|| {
            let panic = std::panic::catch_unwind(|| {
                inner.run_sync(|| {
                    inner_owner.cancel_host_admission();
                    assert_eq!(
                        compiler_host_checkpoint().unwrap_err().kind(),
                        io::ErrorKind::Interrupted
                    );
                    panic!("restore nested host observer");
                })
            });
            assert!(panic.is_err());
            compiler_host_checkpoint().unwrap();
            outer_owner.cancel_host_admission();
            HostAdmissionCancellation::new().run_sync(|| {
                assert_eq!(
                    compiler_host_checkpoint().unwrap_err().kind(),
                    io::ErrorKind::Interrupted
                );
            });
        });
        compiler_host_checkpoint().unwrap();
        let panic =
            std::panic::catch_unwind(|| outer.run_sync(|| panic!("restore outer host observer")));
        assert!(panic.is_err());
        compiler_host_checkpoint().unwrap();
        TRANSACTION_SCOPE.with(|scope| assert!(scope.borrow().is_none()));
    }

    #[test]
    fn host_admission_cancellation_survives_confirmed_end_without_compiler_scope() {
        let cancellation = CompilerTransactionCancellation::new();
        let host = cancellation.host_admission_cancellation();
        let mut fixture =
            DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
        let command = fixture.command();
        let outcome = with_compiler_transaction_cancellable(
            cancellation.clone(),
            |_| {},
            || {
                fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap()
                    .output
                    .stdout
            },
        );
        assert_eq!(outcome.action, [1]);
        assert_eq!(outcome.close, CompilerTransactionClose::Clean);
        fixture.settle();
        host.checkpoint().unwrap();
        cancellation.cancel();
        assert_eq!(
            host.checkpoint().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        // The scoped checkpoint cannot express the invocation's stop edge once
        // END has removed the thread-local compiler owner.
        compiler_host_checkpoint().unwrap();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!((counts.requests, counts.ends, counts.active), (1, 1, 0));
    }

    #[test]
    fn detached_host_admission_cancellation_retains_only_logical_stop_edge() {
        let cancellation = CompilerTransactionCancellation::new();
        let host = cancellation.host_admission_cancellation();
        cancellation.disarm();
        let detached = host.clone();
        let detached_owner = cancellation.clone();
        let task = std::thread::spawn(move || {
            detached_owner.cancel_host_admission();
            detached.checkpoint().unwrap_err().kind()
        });
        assert_eq!(task.join().unwrap(), io::ErrorKind::Interrupted);
        assert_eq!(
            host.checkpoint().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(
            !cancellation.is_cancelled(),
            "host stop does not rearm compiler transport"
        );
    }

    #[test]
    fn scoped_host_checkpoint_refuses_prebind_cancellation_and_fresh_scope_recovers() {
        let cancellation = CompilerTransactionCancellation::new();
        let mut fixture =
            DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
        let command = fixture.command();
        compiler_host_checkpoint().unwrap();
        let refused = with_compiler_transaction_cancellable(
            cancellation.clone(),
            |_| {},
            || {
                compiler_host_checkpoint().unwrap();
                cancellation.cancel();
                assert_eq!(
                    compiler_host_checkpoint().unwrap_err().kind(),
                    io::ErrorKind::Interrupted
                );
                TRANSACTION_SCOPE.with(|scope| {
                    assert!(matches!(
                        scope.borrow().as_ref().unwrap().compiler,
                        ScopedCompiler::Unbound
                    ));
                });
                let counts = fixture.counts.lock().unwrap();
                assert_eq!(
                    (
                        counts.preflights,
                        counts.begins,
                        counts.admissions,
                        counts.requests
                    ),
                    (0, 0, 0, 0)
                );
            },
        );
        assert_eq!(refused.close, CompilerTransactionClose::NotStarted);
        compiler_host_checkpoint().unwrap();
        let recovered = with_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || {
                compiler_host_checkpoint().unwrap();
                let body = fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap()
                    .output
                    .stdout;
                compiler_host_checkpoint().unwrap();
                body
            },
        );
        assert_eq!(recovered.action, [1]);
        assert_eq!(recovered.close, CompilerTransactionClose::Clean);
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(
            counts.ends, 1,
            "clean close follows the peer's END acknowledgement"
        );
        assert_eq!(
            (
                counts.preflights,
                counts.begins,
                counts.admissions,
                counts.requests,
                counts.active
            ),
            (1, 1, 1, 1, 0)
        );
    }

    #[test]
    fn scoped_daemon_unexecuted_and_pre_admission_cancelled_bindings_have_no_permit() {
        for cancel in [false, true] {
            let cancellation = CompilerTransactionCancellation::new();
            let mut fixture =
                DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
            let command = fixture.command();
            let outcome = with_compiler_transaction_cancellable(
                cancellation.clone(),
                |_| {},
                || {
                    let endpoint = fixture.bind(&command).unwrap();
                    if cancel {
                        cancellation.cancel();
                        let error = endpoint.execute(&command).unwrap_err();
                        assert!(error.definitely_unsubmitted());
                        assert!(!error.permits_rebind());
                        assert_eq!(error.source.kind(), io::ErrorKind::Interrupted);
                    }
                },
            );
            assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
            fixture.settle();
            let counts = fixture.counts.lock().unwrap();
            assert_eq!(
                (
                    counts.preflights,
                    counts.begins,
                    counts.admissions,
                    counts.requests,
                    counts.active
                ),
                (1, 0, 0, 0, 0)
            );
        }
    }

    #[test]
    fn scoped_daemon_epoch_replacement_refuses_original_offer_without_rebinding() {
        for replace_after_admission in [false, true] {
            let cancellation = CompilerTransactionCancellation::new();
            let mut fixture =
                DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
            let command = fixture.command();
            let outcome = with_compiler_transaction_cancellable(
                cancellation,
                |_| {},
                || {
                    let endpoint = fixture.bind(&command).unwrap();
                    let original = endpoint.identity.clone();
                    if replace_after_admission {
                        endpoint.execute(&command).unwrap();
                    }
                    *fixture.epoch.lock().unwrap() = [10; 32];
                    let still_original = fixture.bind(&command).unwrap();
                    assert_eq!(still_original.identity, original);
                    let result = still_original.execute(&command);
                    if replace_after_admission {
                        assert_eq!(result.unwrap().output.stdout, [2]);
                    } else {
                        let error = result.unwrap_err();
                        assert!(error.permits_rebind());
                        assert!(error.definitely_unsubmitted());
                    }
                },
            );
            assert_eq!(
                outcome.close,
                if replace_after_admission {
                    CompilerTransactionClose::Clean
                } else {
                    CompilerTransactionClose::NotStarted
                }
            );
            fixture.settle();
            let counts = fixture.counts.lock().unwrap();
            assert_eq!(counts.preflights, 1);
            assert_eq!(counts.begins, 1);
            assert_eq!(counts.admissions, usize::from(replace_after_admission));
            assert_eq!(counts.requests, if replace_after_admission { 2 } else { 0 });
            assert_eq!(counts.active, 0);
        }
    }

    #[test]
    fn host_after_response_and_projection_histories_preserve_owned_transaction_until_close() {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;
        #[derive(Clone, Debug)]
        enum Step {
            HostRead,
            Request,
        }
        let config = property_config(256, concat!(module_path!(), "::host_after_response_and_projection_histories_preserve_owned_transaction_until_close"));
        let strategy = (
            proptest::collection::vec(
                prop_oneof![Just(Step::HostRead), Just(Step::Request)],
                0..24,
            ),
            any::<bool>(),
        );
        TestRunner::new(config)
            .run(&strategy, |(history, cancel)| {
                let cancellation = CompilerTransactionCancellation::new();
                let mut fixture =
                    DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
                let command = fixture.command();
                let mut projection = fixture.command();
                projection.declaration_join(Path::new("projection-input.cbor"));
                projection.declaration_join_out(Path::new("projection-output.cbor"));
                assert_eq!(
                    projection.request.mode(),
                    crate::request::RequestMode::DeclarationInterface
                );
                let mut bodies = Vec::new();
                let retained_close = RefCell::new(None);
                let outcome = with_compiler_transaction_cancellable(
                    cancellation.clone(),
                    |close| *retained_close.borrow_mut() = Some(close),
                    || {
                        let endpoint = fixture.bind(&command).unwrap();
                        let identity = endpoint.identity().clone();
                        bodies.push(endpoint.execute(&command).unwrap().output.stdout);
                        // Host reads precede a required later declaration-interface
                        // request. The first response is not the sequence's end.
                        compiler_host_checkpoint().unwrap();
                        assert_eq!(fixture.counts.lock().unwrap().active, 1);
                        for step in history {
                            match step {
                                Step::HostRead => {
                                    compiler_host_checkpoint().unwrap();
                                    assert_eq!(fixture.counts.lock().unwrap().active, 1);
                                }
                                Step::Request => {
                                    let bound = fixture.bind(&command).unwrap();
                                    assert_eq!(bound.identity(), &identity);
                                    bodies.push(bound.execute(&command).unwrap().output.stdout);
                                }
                            }
                        }
                        let bound = fixture.bind(&projection).unwrap();
                        assert_eq!(bound.identity(), &identity);
                        bodies.push(bound.execute(&projection).unwrap().output.stdout);
                        compiler_host_checkpoint().unwrap();
                        assert_eq!(fixture.counts.lock().unwrap().active, 1);
                        if cancel {
                            cancellation.cancel();
                            assert_eq!(
                                compiler_host_checkpoint().unwrap_err().kind(),
                                io::ErrorKind::Interrupted
                            );
                        }
                    },
                );
                prop_assert_eq!(retained_close.into_inner(), Some(outcome.close.clone()));
                if cancel {
                    let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
                        return Err(TestCaseError::fail(
                            "cancelled host work cannot acknowledge END",
                        ));
                    };
                    prop_assert_eq!(evidence.reason, CompilerTransactionCloseReason::Cancelled);
                } else {
                    prop_assert_eq!(outcome.close, CompilerTransactionClose::Clean);
                }
                fixture.settle();
                let counts = fixture.counts.lock().unwrap();
                prop_assert_eq!(counts.preflights, 1);
                prop_assert_eq!(counts.begins, 1);
                prop_assert_eq!(counts.admissions, 1);
                prop_assert_eq!(counts.requests, bodies.len());
                prop_assert_eq!(counts.ends, usize::from(!cancel));
                prop_assert_eq!(counts.active, 0);
                // The independent response sequence detects replay, dropped later
                // requests, and loss of completed bodies after host cancellation.
                for (index, body) in bodies.iter().enumerate() {
                    prop_assert_eq!(body, &vec![(index + 1) as u8]);
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn scoped_daemon_cancelled_after_response_preserves_body_and_prevents_further_work() {
        let cancellation = CompilerTransactionCancellation::new();
        let mut fixture =
            DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
        let command = fixture.command();
        let outcome = with_compiler_transaction_cancellable(
            cancellation.clone(),
            |_| {},
            || {
                let body = fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap()
                    .output
                    .stdout;
                cancellation.cancel();
                assert_eq!(
                    compiler_host_checkpoint().unwrap_err().kind(),
                    io::ErrorKind::Interrupted
                );
                let error = fixture
                    .bind(&command)
                    .unwrap()
                    .execute(&command)
                    .unwrap_err();
                assert!(!error.definitely_unsubmitted());
                body
            },
        );
        assert_eq!(outcome.action, [1]);
        let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
            panic!("disconnect cannot acknowledge daemon cleanup");
        };
        assert_eq!(
            evidence.reason,
            CompilerTransactionCloseReason::FailedRequest
        );
        assert_eq!(
            evidence.retirement,
            CompilerTransactionRetirement::DaemonUnobserved {
                disconnect: Some(Ok(())),
            }
        );
        assert!(evidence.earlier.is_empty());
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(counts.ends, 0, "no END acknowledgement was requested");
        assert_eq!(
            (
                counts.preflights,
                counts.begins,
                counts.admissions,
                counts.requests,
                counts.active
            ),
            (1, 1, 1, 1, 0)
        );
    }

    #[test]
    fn scoped_daemon_cancel_and_unwind_preserve_body_and_observed_cleanup() {
        for unwind in [false, true] {
            let cancellation = CompilerTransactionCancellation::new();
            let mut fixture =
                DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
            let command = fixture.command();
            let retained = RefCell::new(None);
            let body = RefCell::new(None);
            let action = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_compiler_transaction_cancellable(
                    cancellation.clone(),
                    |close| *retained.borrow_mut() = Some(close),
                    || {
                        *body.borrow_mut() = Some(
                            fixture
                                .bind(&command)
                                .unwrap()
                                .execute(&command)
                                .unwrap()
                                .output
                                .stdout,
                        );
                        if unwind {
                            panic!("original action unwind");
                        }
                        cancellation.cancel();
                    },
                )
            }));
            if unwind {
                assert_eq!(
                    action.unwrap_err().downcast_ref::<&str>(),
                    Some(&"original action unwind")
                );
            } else {
                assert_eq!(action.unwrap().close, retained.borrow().clone().unwrap());
            }
            assert_eq!(body.into_inner(), Some(vec![1]));
            let evidence = match (unwind, retained.into_inner().unwrap()) {
                (true, CompilerTransactionClose::Retired(evidence)) => {
                    assert_eq!(evidence.reason, CompilerTransactionCloseReason::Abandoned);
                    assert!(matches!(
                        evidence.retirement,
                        CompilerTransactionRetirement::DaemonEndAcknowledged(_)
                    ));
                    evidence
                }
                (false, CompilerTransactionClose::Unconfirmed(evidence)) => {
                    assert_eq!(evidence.reason, CompilerTransactionCloseReason::Cancelled);
                    assert_eq!(
                        evidence.retirement,
                        CompilerTransactionRetirement::DaemonUnobserved {
                            disconnect: Some(Ok(())),
                        }
                    );
                    evidence
                }
                (_, close) => panic!("wrong cleanup evidence for unwind={unwind}: {close:?}"),
            };
            assert!(evidence.earlier.is_empty());
            fixture.settle();
            let counts = fixture.counts.lock().unwrap();
            assert_eq!(counts.requests, 1, "completed body is never replayed");
            assert_eq!(
                counts.ends,
                usize::from(unwind),
                "only cancellation closes the write half before END"
            );
            assert_eq!(counts.active, 0, "peer releases its own independent permit");
        }
    }

    #[test]
    fn scoped_daemon_borrowed_identity_and_program_cannot_replace_bound_owner() {
        let cancellation = CompilerTransactionCancellation::new();
        let mut fixture =
            DeferredDaemonFixture::new(DaemonFixtureBehavior::Normal, cancellation.clone());
        let command = fixture.command();
        let outcome = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || {
                let mut endpoint = fixture.bind(&command).unwrap();
                endpoint.identity = CompilerIdentity::daemon([7; 32], [8; 32], [10; 32]);
                assert!(endpoint
                    .execute(&command)
                    .unwrap_err()
                    .definitely_unsubmitted());
                let mut another_program = fixture.command();
                another_program.program = "another compiler".into();
                assert!(fixture
                    .bind(&another_program)
                    .unwrap_err()
                    .definitely_unsubmitted());
                let endpoint = fixture.bind(&command).unwrap();
                assert!(endpoint
                    .execute(&another_program)
                    .unwrap_err()
                    .definitely_unsubmitted());
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(
            (
                counts.preflights,
                counts.begins,
                counts.admissions,
                counts.requests
            ),
            (1, 0, 0, 0)
        );
    }

    #[test]
    fn cancelled_waiter_with_explicit_refusal_owns_no_daemon_work() {
        let cancellation = CompilerTransactionCancellation::new();
        let mut fixture = DeferredDaemonFixture::new(
            DaemonFixtureBehavior::CancelBeforeAdmission,
            cancellation.clone(),
        );
        let command = fixture.command();
        let outcome = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || {
                let endpoint = fixture.bind(&command).unwrap();
                let error = endpoint.execute(&command).unwrap_err();
                assert!(error.definitely_unsubmitted(), "{error:?}");
                assert!(!error.permits_rebind());
                assert_eq!(error.source.kind(), io::ErrorKind::Interrupted);
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
        fixture.settle();
        let counts = fixture.counts.lock().unwrap();
        assert_eq!(
            (
                counts.begins,
                counts.admissions,
                counts.requests,
                counts.ends
            ),
            (1, 0, 0, 0)
        );
    }

    #[test]
    fn scoped_daemon_cancellation_during_admission_or_request_retains_uncertainty() {
        for behavior in [
            DaemonFixtureBehavior::CancelBegin,
            DaemonFixtureBehavior::CancelRequest,
        ] {
            let cancellation = CompilerTransactionCancellation::new();
            let mut fixture = DeferredDaemonFixture::new(behavior, cancellation.clone());
            let command = fixture.command();
            let outcome = with_compiler_transaction_cancellable(
                cancellation,
                |_| {},
                || {
                    let endpoint = fixture.bind(&command).unwrap();
                    assert!(!endpoint
                        .execute(&command)
                        .unwrap_err()
                        .definitely_unsubmitted());
                    // An uncertain admission/request cannot submit another body.
                    if let Ok(endpoint) = fixture.bind(&command) {
                        assert!(!endpoint.execute(&command).unwrap_err().permits_rebind());
                    }
                },
            );
            let CompilerTransactionClose::Unconfirmed(evidence) = outcome.close else {
                panic!("cancelled admission/request cannot acknowledge daemon cleanup");
            };
            match behavior {
                DaemonFixtureBehavior::CancelBegin => {
                    assert!(matches!(
                        evidence.reason,
                        CompilerTransactionCloseReason::AdmissionFailed(
                            CompilerTransactionCloseFailure {
                                phase: CompilerTransactionClosePhase::BeginHandshake,
                                ..
                            }
                        )
                    ));
                    assert_eq!(
                        evidence.retirement,
                        CompilerTransactionRetirement::DaemonUnobserved { disconnect: None }
                    );
                }
                DaemonFixtureBehavior::CancelRequest => {
                    assert_eq!(
                        evidence.reason,
                        CompilerTransactionCloseReason::FailedRequest
                    );
                    assert_eq!(
                        evidence.retirement,
                        CompilerTransactionRetirement::DaemonUnobserved {
                            disconnect: Some(Ok(())),
                        }
                    );
                }
                DaemonFixtureBehavior::Normal | DaemonFixtureBehavior::CancelBeforeAdmission => {
                    unreachable!()
                }
            }
            assert!(evidence.earlier.is_empty());
            fixture.settle();
            let counts = fixture.counts.lock().unwrap();
            assert_eq!(counts.ends, 0, "no END acknowledgement was requested");
            assert_eq!(
                (
                    counts.preflights,
                    counts.begins,
                    counts.admissions,
                    counts.active
                ),
                (1, 1, 1, 0)
            );
            assert_eq!(
                counts.requests,
                usize::from(matches!(behavior, DaemonFixtureBehavior::CancelRequest))
            );
        }
    }

    #[test]
    fn scoped_endpoints_borrow_preparation_owner_without_finishing_close() {
        assert!(
            std::env::var_os(crate::DAEMON_SOCKET_ENV).is_none()
                && std::env::var_os(crate::REQUIRED_DAEMON_ENDPOINT_ENV).is_none(),
            "transport fixture requires the runner's explicit direct compiler mode"
        );
        let directory = tempfile::tempdir().unwrap();
        let launch = direct_handshake_fixture(directory.path(), 5);
        let command = ExtractCmd {
            program: launch.program,
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };
        let retained = RefCell::new(None);
        let outcome = with_compiler_transaction_for_workload(
            CompileWorkload::Preparation,
            |close| *retained.borrow_mut() = Some(close),
            || {
                for expected in [b"1", b"2"] {
                    let borrowed = command.bind().unwrap();
                    assert!(matches!(borrowed.transport, Transport::Scoped));
                    let body = borrowed.execute(&command).unwrap();
                    assert_eq!(body.output.stdout.as_slice(), expected);
                    assert!(retained.borrow().is_none());
                    TRANSACTION_SCOPE.with(|scope| {
                        let scope = scope.borrow();
                        let scope = scope.as_ref().unwrap();
                        assert_eq!(scope.workload, CompileWorkload::Preparation);
                        assert_eq!(
                            match &scope.compiler {
                                ScopedCompiler::Active { transaction, .. } => transaction.workload,
                                _ => panic!("execution admits the owning transaction"),
                            },
                            CompileWorkload::Preparation
                        );
                    });
                }
            },
        );
        assert_eq!(outcome.close, CompilerTransactionClose::Clean);
        assert_eq!(retained.into_inner(), Some(outcome.close));
        assert!(TRANSACTION_SCOPE.with(|scope| scope.borrow().is_none()));
        let error = SpawnError::capacity_refusal("daemon.sock", "no background capacity".into());
        assert!(!error.permits_rebind());
        assert!(error.definitely_unsubmitted());
        assert_eq!(error.source.kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn producer_identity_retains_each_compiler_input() {
        let identity = producer_identity(b"frontend", b"worker", OsStr::new("/ghc/lib"));
        for changed in [
            producer_identity(b"changed", b"worker", OsStr::new("/ghc/lib")),
            producer_identity(b"frontend", b"changed", OsStr::new("/ghc/lib")),
            producer_identity(b"frontend", b"worker", OsStr::new("/other/ghc/lib")),
        ] {
            assert_ne!(identity, changed);
        }
    }

    #[test]
    fn a_failed_transaction_refuses_later_requests() {
        let (stream, peer) = UnixStream::pair().unwrap();
        drop(peer);
        let mut transaction = CompilerTransaction {
            workload: CompileWorkload::Foreground,
            identity: CompilerIdentity::direct([1; 32], [2; 32]),
            transport: Some(TransactionTransport::Daemon {
                transaction: daemon::DaemonTransaction::for_test(stream),
                socket: "/tmp/compiler.sock".into(),
            }),
            failed: false,
            cancellation: None,
        };
        let command = ExtractCmd {
            program: "unused".into(),
            bin_source: BinSource::Explicit,
            request: ExtractRequest::default(),
            worker_affinity_hint: None,
        };

        assert!(transaction.execute(&command).is_err());
        let second = transaction.execute(&command).unwrap_err().to_string();
        assert!(second.contains("cannot continue after a failed request"));
    }

    #[test]
    fn cancellation_interrupts_only_the_owned_direct_child() {
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: throwaway child to test cancellation, not a production launch site"
        )]
        let child = Arc::new(Mutex::new(Command::new("sleep").arg("30").spawn().unwrap()));
        let cancellation = CompilerTransactionCancellation::new();
        cancellation.arm(CancellationTarget::Direct(Arc::clone(&child)));
        let started = Instant::now();
        cancellation.cancel();
        let status = child.lock().unwrap().wait().unwrap();
        assert!(!status.success());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn cancellation_disconnects_the_owned_daemon_transaction() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let cancellation = CompilerTransactionCancellation::new();
        cancellation.arm(CancellationTarget::Daemon(stream));
        cancellation.cancel();
        let mut byte = [0u8; 1];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn wait_for_owned_child_does_not_wait_forever_for_an_unresponsive_child() {
        // A child that never exits on its own (nothing closes its stdio,
        // nothing sends it a signal) must not wedge whoever is waiting on
        // it — `wait_for_owned_child` is reachable from `Drop`.
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: throwaway unresponsive child, not a production launch site"
        )]
        let child = Arc::new(Mutex::new(Command::new("sleep").arg("60").spawn().unwrap()));
        let started = Instant::now();
        let retirement = wait_for_owned_child(&child);
        assert!(matches!(retirement.exit, Ok(status) if !status.success()));
        assert_eq!(retirement.termination, CompilerTermination::Requested);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "wait_for_owned_child did not bound its wait: {:?}",
            started.elapsed()
        );
        // `kill()` is asynchronous: give the kernel a moment to make the
        // process waitable before asserting it was reaped.
        let reap_deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = child.lock().unwrap().try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < reap_deadline,
                "the deadline branch did not kill and reap the child"
            );
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync poll loop waiting for the child to be reaped"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(!status.success());
    }
}
