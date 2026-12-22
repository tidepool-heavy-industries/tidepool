//! Finite observations from the compiler service process owner. Serialized
//! observations never issue the private retirement capability.
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const REPORT: &str = "owned-service.json";
const MAX_FRAME: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ServiceReference {
    pub path: PathBuf,
    pub sha256: [u8; 32],
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceSettlement {
    NoRootsIssued,
    PrebootReleased,
    RetainedUnknown,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AcquisitionObservation {
    NotConfigured,
    Acquired {
        attempt: ServiceReference,
        receipt: ServiceReference,
        profile: ServiceReference,
        publication: Vec<String>,
    },
    Refused {
        attempt: ServiceReference,
        primary: String,
        settlement: SourceSettlement,
        cleanup: Vec<String>,
        publication: Vec<String>,
    },
    Unknown {
        attempt: Option<ServiceReference>,
        failure: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServiceTerminal {
    pub epoch: [u8; 32],
    pub workers_retired: bool,
    pub socket_retired: bool,
    pub failures: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ServiceMessage {
    Boot { epoch: [u8; 32] },
    Acquisition { outcome: AcquisitionObservation },
    Ready { endpoint: String },
    StopRequested,
    Terminal { observation: ServiceTerminal },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u32,
    operation: [u8; 32],
    message: ServiceMessage,
}

pub(crate) fn send(
    stream: &mut UnixStream,
    operation: [u8; 32],
    message: ServiceMessage,
    deadline: Instant,
) -> io::Result<()> {
    struct BoundedFrame(Vec<u8>);
    impl Write for BoundedFrame {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0.len().saturating_add(bytes.len()) > MAX_FRAME {
                return Err(invalid("service control frame exceeds budget"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut bytes = BoundedFrame(Vec::new());
    serde_json::to_writer(
        &mut bytes,
        &Envelope {
            schema: 2,
            operation,
            message,
        },
    )?;
    let bytes = bytes.0;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "service control deadline expired",
        ));
    }
    stream.set_nonblocking(true)?;
    let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&bytes);
    crate::process::write_all_until(stream, &frame, deadline)
}

/// Nonblocking incremental decoder, retained across startup, action and shutdown.
/// Partial reads never renew the caller-owned deadline.
pub(crate) struct ServicePump {
    stream: UnixStream,
    operation: [u8; 32],
    daemon_pid: u32,
    owner: PathBuf,
    pending: Vec<u8>,
    epoch: Option<[u8; 32]>,
    acquisition: Option<AcquisitionObservation>,
    endpoint: Option<String>,
    stop_requested: bool,
    terminal: Option<ServiceTerminal>,
    ended: bool,
    broken: bool,
    partial_since: Option<Instant>,
}
impl ServicePump {
    pub fn new(
        stream: UnixStream,
        operation: [u8; 32],
        daemon_pid: u32,
        owner: PathBuf,
    ) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            operation,
            daemon_pid,
            owner,
            pending: Vec::new(),
            epoch: None,
            acquisition: None,
            endpoint: None,
            stop_requested: false,
            terminal: None,
            ended: false,
            broken: false,
            partial_since: None,
        })
    }
    pub fn epoch(&self) -> Option<[u8; 32]> {
        self.epoch
    }
    pub fn acquisition(&self) -> Option<&AcquisitionObservation> {
        self.acquisition.as_ref()
    }
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }
    pub fn terminal(&self) -> Option<&ServiceTerminal> {
        self.terminal.as_ref()
    }
    pub fn stop_requested(&self) -> bool {
        self.stop_requested
    }
    pub fn poll(&mut self) -> io::Result<()> {
        if self.broken {
            return Err(invalid("service control stream is broken"));
        }
        let result = self.poll_inner();
        if result.is_err() {
            self.broken = true;
        }
        result
    }
    fn poll_inner(&mut self) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        let mut chunk = [0u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    self.ended = true;
                    if !self.pending.is_empty() || self.terminal.is_none() {
                        return Err(invalid("truncated service control stream"));
                    }
                    break;
                }
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            self.decode()?;
            if self.pending.len() > MAX_FRAME + 4 {
                return Err(invalid("service control buffer exceeds budget"));
            }
        }
        self.decode()?;
        if self.pending.is_empty() {
            self.partial_since = None;
        } else {
            let since = self.partial_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(5) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "partial service control frame deadline expired",
                ));
            }
        }
        Ok(())
    }
    pub fn retirement(
        &self,
        reaped: &crate::process::OwnedChildReaped,
    ) -> io::Result<CompleteServiceRetirement> {
        let terminal = self
            .terminal
            .as_ref()
            .ok_or_else(|| invalid("terminal service observation absent"))?;
        if self.broken
            || !self.pending.is_empty()
            || self.daemon_pid != reaped.pid()
            || self.epoch != Some(terminal.epoch)
            || !terminal.workers_retired
            || !terminal.socket_retired
        {
            return Err(invalid("service retirement obligations remain unconfirmed"));
        }
        Ok(CompleteServiceRetirement {
            owner: self.owner.clone(),
            epoch: terminal.epoch,
        })
    }
    fn decode(&mut self) -> io::Result<()> {
        while self.pending.len() >= 4 {
            let length = u32::from_le_bytes(self.pending[..4].try_into().unwrap()) as usize;
            if length > MAX_FRAME {
                return Err(invalid("service control frame exceeds budget"));
            }
            if self.pending.len() < 4 + length {
                break;
            }
            let frame: Envelope = serde_json::from_slice(&self.pending[4..4 + length])?;
            if frame.schema != 2 || frame.operation != self.operation || self.terminal.is_some() {
                return Err(invalid("foreign or late service control frame"));
            }
            match frame.message {
                ServiceMessage::Boot { epoch } if self.epoch.is_none() => self.epoch = Some(epoch),
                ServiceMessage::Acquisition { outcome }
                    if self.epoch.is_some()
                        && self.acquisition.is_none()
                        && self.endpoint.is_none() =>
                {
                    self.acquisition = Some(outcome)
                }
                ServiceMessage::Ready { endpoint }
                    if self.epoch.is_some()
                        && matches!(
                            self.acquisition,
                            Some(
                                AcquisitionObservation::NotConfigured
                                    | AcquisitionObservation::Acquired { .. }
                            )
                        )
                        && self.endpoint.is_none() =>
                {
                    if endpoint.len() != 64 || !endpoint.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(invalid("invalid service endpoint identity"));
                    }
                    self.endpoint = Some(endpoint);
                }
                ServiceMessage::StopRequested
                    if self.endpoint.is_some() && !self.stop_requested =>
                {
                    self.stop_requested = true;
                }
                ServiceMessage::Terminal { observation }
                    if self.epoch == Some(observation.epoch) =>
                {
                    self.terminal = Some(observation)
                }
                _ => return Err(invalid("duplicate or out-of-order service control frame")),
            }
            self.pending.drain(..4 + length);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObservationStatus {
    NotStarted,
    Running,
    Exited,
    Failed,
    Pending,
    Reaped,
    Unconfirmed,
    Settled,
    NotConfigured,
    Retained,
    Removed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    pub status: ObservationStatus,
    pub exit_code: Option<u8>,
    pub success: Option<bool>,
    pub signal: Option<i32>,
    pub failure: Option<String>,
}
impl Observation {
    pub fn state(status: ObservationStatus) -> Self {
        Self {
            status,
            exit_code: None,
            success: None,
            signal: None,
            failure: None,
        }
    }
    pub fn failed(status: ObservationStatus, error: impl std::fmt::Display) -> Self {
        Self {
            failure: Some(error.to_string()),
            ..Self::state(status)
        }
    }
    fn process_success(&self) -> Option<bool> {
        let code = self.exit_code?;
        let success = self.success?;
        // The writer represents a signal with exit code one.
        (success == (code == 0) && self.signal.is_none_or(|_| code == 1)).then_some(success)
    }

    pub fn exited(status: ObservationStatus, value: std::process::ExitStatus) -> Self {
        use std::os::unix::process::ExitStatusExt;
        Self {
            exit_code: Some(value.code().unwrap_or(1).clamp(0, 255) as u8),
            success: Some(value.success()),
            signal: value.signal(),
            ..Self::state(status)
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnedServiceReport {
    pub schema: u32,
    pub kind: String,
    pub owner_directory: PathBuf,
    pub operation: String,
    pub daemon_epoch: Option<String>,
    pub daemon_pid: Option<u32>,
    pub producer: Option<String>,
    pub endpoint: Option<String>,
    pub socket_path: Option<PathBuf>,
    pub action: Observation,
    pub acquisition: AcquisitionObservation,
    pub daemon_reap: Observation,
    pub service_terminal: Option<ServiceTerminal>,
    pub source_settlement: Observation,
    pub artifact_retention: Observation,
    pub settlement_failures: Vec<String>,
    pub publication_failures: Vec<String>,
    pub complete: bool,
}
impl OwnedServiceReport {
    pub fn new(owner: PathBuf, operation: [u8; 32], configured: bool) -> Self {
        Self {
            schema: 2,
            kind: "owned-compiler-service".into(),
            owner_directory: owner,
            operation: crate::endpoint::hex(&operation),
            daemon_epoch: None,
            daemon_pid: None,
            producer: None,
            endpoint: None,
            socket_path: None,
            action: Observation::state(ObservationStatus::NotStarted),
            acquisition: if configured {
                AcquisitionObservation::Unknown {
                    attempt: None,
                    failure: "acquisition not observed".into(),
                }
            } else {
                AcquisitionObservation::NotConfigured
            },
            daemon_reap: Observation::state(ObservationStatus::NotStarted),
            service_terminal: None,
            source_settlement: Observation::state(if configured {
                ObservationStatus::Pending
            } else {
                ObservationStatus::NotConfigured
            }),
            artifact_retention: Observation::state(ObservationStatus::Pending),
            settlement_failures: vec![],
            publication_failures: vec![],
            complete: false,
        }
    }
    pub fn publish(&mut self) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        tidepool_atomic_write::write_durable(&self.owner_directory.join(REPORT), &bytes)
            .map_err(io::Error::other)
    }
}

/// Outcome of a fully retired service. No variant issues process or source
/// release authority. A failed daemon can also have a failed workload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilerServiceRetirement {
    Successful,
    ActionFailed,
    DaemonFailed,
}

/// Validated observations from one frontend owner. Reading or cloning this
/// report confers no source-release or process-retirement authority.
#[derive(Clone, Debug)]
pub struct OwnedCompilerServiceReport {
    pub socket_path: Option<PathBuf>,
    report: OwnedServiceReport,
}

impl OwnedCompilerServiceReport {
    /// Process observation only; pair it with exact service/epoch readiness.
    pub fn daemon_pid(&self) -> Option<u32> {
        self.report.daemon_pid
    }

    fn acquisition_succeeded(&self) -> bool {
        match &self.report.acquisition {
            AcquisitionObservation::NotConfigured => true,
            AcquisitionObservation::Acquired { publication, .. } => publication.is_empty(),
            _ => false,
        }
    }
    fn identifies_endpoint(&self) -> bool {
        let r = &self.report;
        let parse = |text: &Option<String>| blake3::Hash::from_hex(text.as_deref()?).ok();
        let (Some(producer), Some(epoch), Some(endpoint)) = (
            parse(&r.producer),
            parse(&r.daemon_epoch),
            parse(&r.endpoint),
        ) else {
            return false;
        };
        crate::CompilerIdentity::daemon_endpoint(producer.as_bytes(), epoch.as_bytes())
            == *endpoint.as_bytes()
    }

    pub fn is_ready(&self) -> bool {
        let r = &self.report;
        r.action.status == ObservationStatus::Running
            && r.daemon_reap.status == ObservationStatus::Pending
            && r.service_terminal.is_none()
            && self.identifies_endpoint()
            && r.daemon_pid.is_some()
            && r.socket_path.is_some()
            && r.publication_failures.is_empty()
            && r.settlement_failures.is_empty()
            && self.acquisition_succeeded()
    }

    pub fn matches_endpoint(&self, identity: &crate::CompilerIdentity) -> bool {
        let r = &self.report;
        r.endpoint.as_deref() == Some(identity.to_hex().as_str())
            && r.producer.as_deref() == Some(identity.producer_hex().as_str())
            && match (&r.acquisition, identity.package_source_association()) {
                (AcquisitionObservation::NotConfigured, None) => true,
                (AcquisitionObservation::Acquired { .. }, Some(source)) => {
                    r.daemon_epoch.as_deref()
                        == Some(crate::endpoint::hex(source.service_epoch()).as_str())
                }
                _ => false,
            }
    }

    /// Terminal owner publication, including retained or failed settlement.
    pub fn is_finished(&self) -> bool {
        matches!(
            self.report.action.status,
            ObservationStatus::Exited | ObservationStatus::Failed
        ) && self.report.daemon_reap.status != ObservationStatus::Pending
            && self.report.artifact_retention.status != ObservationStatus::Pending
    }

    pub fn same_service_as(&self, other: &Self) -> bool {
        let (a, b) = (&self.report, &other.report);
        a.owner_directory == b.owner_directory
            && a.operation == b.operation
            && a.daemon_epoch.is_some()
            && a.daemon_epoch == b.daemon_epoch
            && a.daemon_pid.is_some()
            && a.daemon_pid == b.daemon_pid
            && a.endpoint.is_some()
            && a.endpoint == b.endpoint
            && a.producer == b.producer
            && a.socket_path == b.socket_path
    }

    /// The validated complete report proves matching worker and socket
    /// retirement, daemon reap, source settlement and final publication.
    /// A service must also have published its endpoint before it can be a
    /// retired predecessor. Completion alone can describe a refused startup.
    pub fn retirement(&self) -> Option<CompilerServiceRetirement> {
        let r = &self.report;
        if !r.complete
            || !self.identifies_endpoint()
            || r.socket_path.is_none()
            || r.daemon_reap.failure.is_some()
            || !matches!(
                r.artifact_retention.status,
                ObservationStatus::Removed | ObservationStatus::Retained
            )
            || r.artifact_retention.failure.is_some()
            || r.source_settlement.failure.is_some()
            || !self.acquisition_succeeded()
        {
            return None;
        }
        let daemon_succeeded = r.daemon_reap.process_success()?;
        let action_succeeded = match r.action.status {
            ObservationStatus::Exited => r.action.process_success()? && r.action.failure.is_none(),
            ObservationStatus::Failed if r.action.failure.is_some() => false,
            _ => return None,
        };
        Some(
            if !daemon_succeeded || !r.service_terminal.as_ref()?.failures.is_empty() {
                CompilerServiceRetirement::DaemonFailed
            } else if !action_succeeded {
                CompilerServiceRetirement::ActionFailed
            } else {
                CompilerServiceRetirement::Successful
            },
        )
    }

    /// A workload check requires a successful daemon, even when the
    /// workload itself failed and the owner retained its diagnostics.
    pub fn retirement_confirmed(&self) -> bool {
        matches!(
            self.retirement(),
            Some(CompilerServiceRetirement::Successful | CompilerServiceRetirement::ActionFailed)
        )
    }

    pub fn is_retired_successfully(&self) -> bool {
        self.retirement() == Some(CompilerServiceRetirement::Successful)
    }
}

/// Read a bounded, private, exact-owner schema-2 record without following a
/// final symlink. This decoder never constructs `CompleteServiceRetirement`.
pub fn read_owned_compiler_service_report(owner: &Path) -> io::Result<OwnedCompilerServiceReport> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    const LIMIT: u64 = 16 * 1024 * 1024;
    let private = |metadata: &std::fs::Metadata| {
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    };
    if !owner.is_absolute() || std::fs::canonicalize(owner)?.as_os_str() != owner.as_os_str() {
        return Err(invalid("owned service report owner must be canonical"));
    }
    let metadata = std::fs::metadata(owner)?;
    if !metadata.is_dir() || !private(&metadata) {
        return Err(invalid("owned service report owner must be private"));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(owner.join(REPORT))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !private(&metadata) || metadata.len() > LIMIT {
        return Err(invalid(
            "owned service report must be a private regular file within 16 MiB",
        ));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid("owned service report grew beyond 16 MiB"));
    }
    let report: OwnedServiceReport = serde_json::from_slice(&bytes)?;
    validate_report(&report, owner)?;
    Ok(OwnedCompilerServiceReport {
        socket_path: report.socket_path.clone(),
        report,
    })
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_report(r: &OwnedServiceReport, owner: &Path) -> io::Result<()> {
    use ObservationStatus::*;
    let normalized = |p: &Path| {
        p.is_absolute()
            && !p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            && p.components().collect::<PathBuf>().as_os_str() == p.as_os_str()
    };
    if r.schema != 2
        || r.kind != "owned-compiler-service"
        || r.owner_directory.as_os_str() != owner.as_os_str()
        || !digest(&r.operation)
        || [&r.daemon_epoch, &r.producer, &r.endpoint]
            .into_iter()
            .flatten()
            .any(|v| !digest(v))
        || r.daemon_pid == Some(0)
        || r.socket_path.as_ref().is_some_and(|p| !normalized(p))
    {
        return Err(invalid(
            "owned service report has invalid identity or owner",
        ));
    }
    for (o, allowed) in [
        (&r.action, &[NotStarted, Running, Exited, Failed][..]),
        (
            &r.daemon_reap,
            &[NotStarted, Pending, Reaped, Unconfirmed][..],
        ),
        (
            &r.source_settlement,
            &[Pending, Settled, NotConfigured, Retained][..],
        ),
        (
            &r.artifact_retention,
            &[Pending, Removed, Failed, Retained][..],
        ),
    ] {
        if !allowed.contains(&o.status)
            || (!matches!(o.status, Exited | Reaped)
                && (o.exit_code.is_some() || o.success.is_some() || o.signal.is_some()))
            || o.signal
                .is_some_and(|signal| !crate::process::valid_signal(signal))
            || (o.success == Some(true) && (o.exit_code != Some(0) || o.signal.is_some()))
        {
            return Err(invalid("owned service report has invalid observation"));
        }
    }
    let reference = |r: &ServiceReference| {
        if normalized(&r.path) {
            Ok(())
        } else {
            Err(invalid("invalid service reference"))
        }
    };
    let attempt = match &r.acquisition {
        AcquisitionObservation::NotConfigured => None,
        AcquisitionObservation::Acquired {
            attempt,
            receipt,
            profile,
            ..
        } => {
            reference(receipt)?;
            reference(profile)?;
            if receipt.path != owner.join("package-source/receipt.json") {
                return Err(invalid("foreign source receipt"));
            }
            Some(attempt)
        }
        AcquisitionObservation::Refused { attempt, .. } => Some(attempt),
        AcquisitionObservation::Unknown { attempt, .. } => attempt.as_ref(),
    };
    if let Some(attempt) = attempt {
        reference(attempt)?;
        if attempt.path != owner.join("compiler-service-source.attempt.json") {
            return Err(invalid("foreign source attempt"));
        }
    }
    if let Some(t) = &r.service_terminal {
        if r.daemon_epoch.as_deref() != Some(crate::endpoint::hex(&t.epoch).as_str()) {
            return Err(invalid("foreign service terminal"));
        }
    }
    let acquisition_complete = match &r.acquisition {
        AcquisitionObservation::NotConfigured => r.source_settlement.status == NotConfigured,
        AcquisitionObservation::Acquired { publication, .. }
        | AcquisitionObservation::Refused { publication, .. } => {
            publication.is_empty() && r.source_settlement.status == Settled
        }
        AcquisitionObservation::Unknown { .. } => false,
    };
    if r.complete
        && (!r
            .service_terminal
            .as_ref()
            .is_some_and(|t| t.workers_retired && t.socket_retired)
            || r.daemon_reap.status != Reaped
            || r.daemon_reap.exit_code.is_none()
            || r.daemon_pid.is_none()
            || !r.settlement_failures.is_empty()
            || !r.publication_failures.is_empty()
            || !acquisition_complete)
    {
        return Err(invalid(
            "service completeness lacks matching settlement observations",
        ));
    }
    Ok(())
}

/// Request STOP only from the exact epoch recorded by the selected frontend.
/// An acknowledgement is not retirement: await a matching successful report.
#[allow(
    clippy::disallowed_methods,
    reason = "bounded synchronous STOP request"
)]
pub fn request_owned_compiler_service_stop(report: &OwnedCompilerServiceReport) -> io::Result<()> {
    if !report.is_ready() {
        return Err(invalid("selected service is not ready for STOP"));
    }
    let epoch = report
        .report
        .daemon_epoch
        .as_deref()
        .ok_or_else(|| invalid("missing service epoch"))?;
    let mut bytes = [0; 32];
    for (out, pair) in bytes.iter_mut().zip(epoch.as_bytes().chunks_exact(2)) {
        *out = u8::from_str_radix(std::str::from_utf8(pair).map_err(io::Error::other)?, 16)
            .map_err(io::Error::other)?;
    }
    let mut request = crate::daemon::StopRequest::start_epoch(
        report
            .report
            .socket_path
            .as_ref()
            .ok_or_else(|| invalid("missing service socket"))?,
        &bytes,
    )?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !request.poll()? {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "service STOP acknowledgement unconfirmed",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Affine authority produced from the authenticated child observation and the
/// actual owned daemon reap. This type deliberately has no decoder/serializer.
pub(crate) struct CompleteServiceRetirement {
    owner: PathBuf,
    epoch: [u8; 32],
}
impl CompleteServiceRetirement {
    pub fn owner(&self) -> &Path {
        &self.owner
    }
    pub fn epoch(&self) -> [u8; 32] {
        self.epoch
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) fn monotonic_nanos() -> io::Result<u64> {
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((time.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(time.tv_nsec as u64))
}
pub(crate) fn instant_deadline(absolute: u64) -> io::Result<Instant> {
    let left = absolute
        .checked_sub(monotonic_nanos()?)
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::TimedOut, "service startup deadline expired")
        })?;
    Ok(Instant::now() + Duration::from_nanos(left))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn completed_service_report(owner: &Path) -> OwnedServiceReport {
        use ObservationStatus::*;
        let mut r = OwnedServiceReport::new(owner.to_owned(), [1; 32], false);
        let identity = crate::CompilerIdentity::daemon([3; 32], [4; 32], [2; 32]);
        r.daemon_epoch = Some(crate::endpoint::hex(&[2; 32]));
        r.daemon_pid = Some(1234);
        r.endpoint = Some(identity.to_hex());
        r.producer = Some(identity.producer_hex());
        r.socket_path = Some(owner.join("compiler.sock"));
        r.action = Observation {
            exit_code: Some(0),
            success: Some(true),
            ..Observation::state(Exited)
        };
        r.daemon_reap = Observation {
            exit_code: Some(0),
            success: Some(true),
            ..Observation::state(Reaped)
        };
        r.service_terminal = Some(ServiceTerminal {
            epoch: [2; 32],
            workers_retired: true,
            socket_retired: true,
            failures: vec![],
        });
        r.artifact_retention = Observation::state(Removed);
        r.complete = true;
        r
    }

    #[test]
    fn retired_process_signals_must_be_possible() {
        let root = tempfile::tempdir().unwrap();
        let mut report = completed_service_report(root.path());
        report.daemon_reap.exit_code = Some(1);
        report.daemon_reap.success = Some(false);
        for signal in [libc::SIGKILL, libc::SIGRTMAX(), 0, -1, libc::SIGRTMAX() + 1] {
            report.daemon_reap.signal = Some(signal);
            assert_eq!(
                validate_report(&report, root.path()).is_ok(),
                (1..=libc::SIGRTMAX()).contains(&signal),
                "signal {signal}"
            );
        }
    }

    #[test]
    fn failed_service_retirement_requires_confirmed_resources_and_a_matching_endpoint() {
        use std::os::unix::fs::PermissionsExt;
        use ObservationStatus::*;
        let owner = tempfile::tempdir().unwrap();
        std::fs::set_permissions(owner.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut report = completed_service_report(owner.path());
        report.action = Observation::failed(Failed, "service lost");
        report.daemon_reap.exit_code = Some(1);
        report.daemon_reap.success = Some(false);
        report.artifact_retention = Observation::state(Retained);
        report
            .service_terminal
            .as_mut()
            .unwrap()
            .failures
            .push("worker scratch refused".into());
        let observe = |report: &mut OwnedServiceReport| {
            report.publish().unwrap();
            read_owned_compiler_service_report(owner.path())
                .unwrap()
                .retirement()
        };
        assert_eq!(
            observe(&mut report),
            Some(CompilerServiceRetirement::DaemonFailed)
        );

        let variations: &[fn(&mut OwnedServiceReport)] = &[
            |r| r.producer = None,
            |r| r.endpoint = None,
            |r| r.socket_path = None,
            |r| r.producer = Some(crate::endpoint::hex(&[7; 32])),
            |r| {
                r.endpoint =
                    Some(crate::CompilerIdentity::daemon([3; 32], [4; 32], [7; 32]).to_hex())
            },
            |r| r.daemon_reap.success = None,
            |r| r.daemon_reap.exit_code = Some(0),
            |r| r.daemon_reap.failure = Some("unknown reap".into()),
            |r| r.action.failure = None,
            |r| r.artifact_retention.failure = Some("unknown retention".into()),
            |r| r.source_settlement.failure = Some("unknown source settlement".into()),
            |r| r.complete = false,
        ];
        for change in variations {
            let mut broken = report.clone();
            change(&mut broken);
            assert_eq!(observe(&mut broken), None, "{broken:?}");
        }
        for (workers, socket) in [(false, true), (true, false)] {
            let mut broken = report.clone();
            let terminal = broken.service_terminal.as_mut().unwrap();
            terminal.workers_retired = workers;
            terminal.socket_retired = socket;
            broken.publish().unwrap();
            assert!(read_owned_compiler_service_report(owner.path()).is_err());
            broken.complete = false;
            assert_eq!(observe(&mut broken), None);
        }
    }

    #[test]
    fn successful_retirement_requires_success_beyond_complete() {
        use std::os::unix::fs::PermissionsExt;
        use ObservationStatus::*;
        let owner = tempfile::tempdir().unwrap();
        std::fs::set_permissions(owner.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut r = completed_service_report(owner.path());
        r.publish().unwrap();
        let accepted = read_owned_compiler_service_report(owner.path()).unwrap();
        assert!(accepted.is_retired_successfully());
        assert!(accepted.retirement_confirmed());
        assert!(accepted.is_finished());
        assert!(!accepted.is_ready());
        for failure in ["daemon-exit", "terminal", "action"] {
            let mut failed = r.clone();
            match failure {
                "daemon-exit" => {
                    failed.daemon_reap.exit_code = Some(37);
                    failed.daemon_reap.success = Some(false);
                }
                "terminal" => failed
                    .service_terminal
                    .as_mut()
                    .unwrap()
                    .failures
                    .push("worker failure".into()),
                "action" => {
                    failed.action.exit_code = Some(17);
                    failed.action.success = Some(false);
                }
                _ => unreachable!(),
            }
            failed.publish().unwrap();
            let failed = read_owned_compiler_service_report(owner.path()).unwrap();
            assert!(
                failed.report.complete,
                "complete remains independent: {failure}"
            );
            assert!(failed.is_finished());
            assert_eq!(
                failed.retirement(),
                Some(if failure == "action" {
                    CompilerServiceRetirement::ActionFailed
                } else {
                    CompilerServiceRetirement::DaemonFailed
                })
            );
            assert!(!failed.is_retired_successfully(), "{failure}");
            assert_eq!(
                failed.retirement_confirmed(),
                failure == "action",
                "{failure}"
            );
            assert!(accepted.same_service_as(&failed));
        }
        // Failed workloads retain diagnostics after the same confirmed retirement.
        for retention in [Removed, Retained] {
            for artifact_failure in [None, Some("artifact retention failed".to_owned())] {
                let mut failed_action = r.clone();
                failed_action.action.exit_code = Some(17);
                failed_action.action.success = Some(false);
                failed_action.artifact_retention = Observation {
                    failure: artifact_failure.clone(),
                    ..Observation::state(retention)
                };
                failed_action.publish().unwrap();
                let observed = read_owned_compiler_service_report(owner.path()).unwrap();
                assert_eq!(observed.retirement_confirmed(), artifact_failure.is_none());
                assert!(!observed.is_retired_successfully());
            }
        }
        let mut source_unconfirmed = r.clone();
        source_unconfirmed.source_settlement = Observation {
            failure: Some("source retirement unconfirmed".into()),
            ..Observation::state(Retained)
        };
        source_unconfirmed.publish().unwrap();
        assert!(read_owned_compiler_service_report(owner.path()).is_err());
        source_unconfirmed.complete = false;
        source_unconfirmed.publish().unwrap();
        assert!(!read_owned_compiler_service_report(owner.path())
            .unwrap()
            .retirement_confirmed());
        let mut draining = r.clone();
        draining.complete = false;
        draining.daemon_reap = Observation::state(Pending);
        draining.artifact_retention = Observation::state(Pending);
        draining.publish().unwrap();
        assert!(
            !read_owned_compiler_service_report(owner.path())
                .unwrap()
                .is_finished(),
            "STOP acknowledgement does not finish the owner"
        );
        r.service_terminal.as_mut().unwrap().epoch = [9; 32];
        r.publish().unwrap();
        assert!(
            read_owned_compiler_service_report(owner.path()).is_err(),
            "foreign terminal must refuse"
        );
        r.service_terminal.as_mut().unwrap().epoch = [2; 32];
        r.owner_directory = owner.path().join(".");
        r.publish().unwrap();
        assert!(
            read_owned_compiler_service_report(owner.path()).is_err(),
            "normalized Path equality must not admit a different owner spelling"
        );
        r.owner_directory = owner.path().to_owned();
        r.publish().unwrap();
        assert!(
            read_owned_compiler_service_report(&owner.path().join(".")).is_err(),
            "owner argument must itself be canonical"
        );
    }
    fn child(code: u8) -> crate::process::OwnedChild {
        let mut command = crate::process::command(
            std::env::var_os("TIDEPOOL_TEST_BASH").expect("declared test Bash"),
        );
        command.args(["-c", &format!("exit {code}")]);
        crate::process::OwnedChild(command.spawn().unwrap())
    }
    fn reap(child: &mut crate::process::OwnedChild) -> crate::process::OwnedChildReaped {
        let result = crate::process::observe_child_until(
            || child.0.try_wait(),
            Instant::now() + Duration::from_secs(5),
        );
        assert!(matches!(result, crate::CompilerWorkerRetirement::Reaped(_)));
        child.observe().unwrap().unwrap()
    }
    fn terminal(epoch: [u8; 32]) -> ServiceMessage {
        ServiceMessage::Terminal {
            observation: ServiceTerminal {
                epoch,
                workers_retired: true,
                socket_retired: true,
                failures: vec!["startup refused".into()],
            },
        }
    }
    #[test]
    fn terminal_before_ready_requires_matching_reap_and_accepts_nonzero_exit() {
        let owner = tempfile::tempdir().unwrap();
        let mut daemon = child(37);
        let mut foreign = child(0);
        let (read, mut write) = UnixStream::pair().unwrap();
        let mut pump =
            ServicePump::new(read, [1; 32], daemon.0.id(), owner.path().to_owned()).unwrap();
        send(
            &mut write,
            [1; 32],
            ServiceMessage::Boot { epoch: [2; 32] },
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        send(
            &mut write,
            [1; 32],
            terminal([2; 32]),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        pump.poll().unwrap();
        let foreign = reap(&mut foreign);
        assert!(pump.retirement(&foreign).is_err());
        let actual = reap(&mut daemon);
        assert_eq!(actual.status().code(), Some(37));
        let proof = pump.retirement(&actual).unwrap();
        assert_eq!(proof.owner(), owner.path());
        assert_eq!(proof.epoch(), [2; 32]);
    }
    #[test]
    fn process_reap_without_terminal_cannot_issue_retirement() {
        let owner = tempfile::tempdir().unwrap();
        let mut daemon = child(0);
        let actual = reap(&mut daemon);
        let (read, write) = UnixStream::pair().unwrap();
        let mut pump =
            ServicePump::new(read, [1; 32], actual.pid(), owner.path().to_owned()).unwrap();
        drop(write);
        assert!(pump.poll().is_err());
        assert!(pump.retirement(&actual).is_err());
    }
    #[test]
    fn carrier_refuses_foreign_duplicate_late_and_crossed_terminal() {
        for messages in [
            vec![([9; 32], ServiceMessage::Boot { epoch: [2; 32] })],
            vec![
                ([1; 32], ServiceMessage::Boot { epoch: [2; 32] }),
                ([1; 32], ServiceMessage::Boot { epoch: [2; 32] }),
            ],
            vec![
                ([1; 32], ServiceMessage::Boot { epoch: [2; 32] }),
                ([1; 32], terminal([3; 32])),
            ],
            vec![(
                [1; 32],
                ServiceMessage::Ready {
                    endpoint: "a".repeat(64),
                },
            )],
            vec![
                ([1; 32], ServiceMessage::Boot { epoch: [2; 32] }),
                ([1; 32], terminal([2; 32])),
                (
                    [1; 32],
                    ServiceMessage::Acquisition {
                        outcome: AcquisitionObservation::NotConfigured,
                    },
                ),
            ],
        ] {
            let (read, mut write) = UnixStream::pair().unwrap();
            let mut pump =
                ServicePump::new(read, [1; 32], 123, PathBuf::from("/fixture-owner")).unwrap();
            for (operation, message) in messages {
                send(
                    &mut write,
                    operation,
                    message,
                    Instant::now() + Duration::from_secs(1),
                )
                .unwrap();
            }
            assert!(pump.poll().is_err());
            assert!(pump.poll().is_err(), "protocol break must persist");
        }
    }
    #[test]
    fn carrier_partial_deadline_truncation_and_oversize_are_bounded() {
        for mode in 0..3 {
            let (read, mut write) = UnixStream::pair().unwrap();
            let mut pump =
                ServicePump::new(read, [1; 32], 123, PathBuf::from("/fixture-owner")).unwrap();
            if mode == 2 {
                write
                    .write_all(&((MAX_FRAME + 1) as u32).to_le_bytes())
                    .unwrap();
                assert!(pump.poll().is_err());
                continue;
            }
            write.write_all(&[10, 0]).unwrap();
            pump.poll().unwrap();
            if mode == 0 {
                drop(write);
            } else {
                pump.partial_since = Some(Instant::now() - Duration::from_secs(6));
            }
            assert!(pump.poll().is_err());
        }
    }
    fn emit_owned_service_report_fixtures(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        for name in [
            "initial",
            "live-pending",
            "complete",
            "failed-action",
            "startup-failed",
            "source-retained",
            "unknown",
            "retirement-unconfirmed",
        ] {
            let directory = root.join(name);
            std::fs::create_dir_all(&directory).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
            let directory = std::fs::canonicalize(directory).unwrap();
            let mut report = OwnedServiceReport::new(
                directory,
                [1; 32],
                matches!(
                    name,
                    "initial"
                        | "live-pending"
                        | "source-retained"
                        | "unknown"
                        | "retirement-unconfirmed"
                ),
            );
            if name == "initial" {
                report.publish().unwrap();
                continue;
            }
            let epoch = [2; 32];
            let identity = crate::CompilerIdentity::daemon([3; 32], [4; 32], epoch);
            report.daemon_pid = Some(1234);
            report.daemon_epoch = Some(crate::endpoint::hex(&epoch));
            report.producer = Some(identity.producer_hex());
            report.endpoint = Some(identity.to_hex());
            report.socket_path = Some(root.join(name).join("compiler.sock"));
            if name == "live-pending" {
                report.action = Observation::state(ObservationStatus::Running);
                report.daemon_reap = Observation::state(ObservationStatus::Pending);
                report.acquisition = AcquisitionObservation::Acquired {
                    attempt: ServiceReference {
                        path: report
                            .owner_directory
                            .join("compiler-service-source.attempt.json"),
                        sha256: [5; 32],
                    },
                    receipt: ServiceReference {
                        path: report.owner_directory.join("package-source/receipt.json"),
                        sha256: [6; 32],
                    },
                    profile: ServiceReference {
                        path: "/nix/store/00000000000000000000000000000000-profile".into(),
                        sha256: [7; 32],
                    },
                    publication: vec![],
                };
                report.publish().unwrap();
                continue;
            }
            report.action = Observation {
                exit_code: Some(if name == "failed-action" { 17 } else { 0 }),
                success: Some(name != "failed-action"),
                ..Observation::state(ObservationStatus::Exited)
            };
            report.daemon_reap = Observation {
                exit_code: Some(0),
                success: Some(true),
                ..Observation::state(ObservationStatus::Reaped)
            };
            report.service_terminal = Some(ServiceTerminal {
                epoch,
                workers_retired: true,
                socket_retired: true,
                failures: vec![],
            });
            report.artifact_retention = Observation::state(if name == "complete" {
                ObservationStatus::Removed
            } else {
                ObservationStatus::Retained
            });
            report.complete = true;
            if name == "startup-failed" {
                report.action = Observation::failed(ObservationStatus::Failed, "startup refusal");
                report.daemon_reap.exit_code = Some(1);
                report.daemon_reap.success = Some(false);
                report
                    .service_terminal
                    .as_mut()
                    .unwrap()
                    .failures
                    .push("startup refusal".into());
            }
            if name == "source-retained" {
                report.acquisition = AcquisitionObservation::Refused {
                    attempt: ServiceReference {
                        path: report
                            .owner_directory
                            .join("compiler-service-source.attempt.json"),
                        sha256: [5; 32],
                    },
                    primary: "provider refusal".into(),
                    settlement: SourceSettlement::RetainedUnknown,
                    cleanup: vec!["source cleanup pending".into()],
                    publication: vec![],
                };
            }
            if name == "retirement-unconfirmed" {
                report.daemon_reap =
                    Observation::failed(ObservationStatus::Unconfirmed, "wait failure");
            }
            if matches!(
                name,
                "source-retained" | "unknown" | "retirement-unconfirmed"
            ) {
                report.source_settlement = Observation::state(ObservationStatus::Retained);
                report.complete = false;
            }
            report.publish().unwrap();
        }
    }

    #[test]
    fn published_reports_round_trip_through_python_reader() {
        let temporary = tempfile::tempdir().unwrap();
        let fixtures = std::env::var_os("TIDEPOOL_SERVICE_REPORT_FIXTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|| temporary.path().join("reports"));
        emit_owned_service_report_fixtures(&fixtures);
        let fixtures = std::fs::canonicalize(fixtures).unwrap();
        let codec = temporary.path().join("owned_service_report.py");
        std::fs::write(
            &codec,
            include_bytes!("../../../build/package/owned_service_report.py"),
        )
        .unwrap();
        let script = r#"
import importlib.util, json, pathlib, sys
spec = importlib.util.spec_from_file_location('owned_service_report', sys.argv[1])
codec = importlib.util.module_from_spec(spec)
spec.loader.exec_module(codec)
fixtures = pathlib.Path(sys.argv[2])
expected = {'initial': False, 'live-pending': False, 'complete': True,
            'failed-action': True, 'startup-failed': True,
            'source-retained': False, 'unknown': False, 'retirement-unconfirmed': False}
for name, complete in expected.items():
    owner = fixtures / name
    emitted = json.loads((owner / 'owned-service.json').read_text())
    decoded = codec.read_owned_service_report(owner)
    assert decoded == emitted, name
    assert decoded['complete'] is complete, name
    if decoded['endpoint'] is not None:
        malformed = dict(decoded, endpoint=decoded['endpoint'] * 3)
        try:
            codec.validate_owned_service_report(malformed, owner)
        except ValueError:
            pass
        else:
            raise AssertionError('concatenated endpoint accepted')
    if name == 'live-pending':
        assert decoded['daemon_reap']['status'] == 'pending'
        assert decoded['acquisition']['status'] == 'acquired'
owner = fixtures / 'complete'
complete = codec.read_owned_service_report(owner)
import signal
for sig in (signal.SIGKILL, signal.SIGRTMAX, signal.SIGRTMAX + 1):
    signaled = dict(complete['daemon_reap'], exit_code=1, success=False, signal=int(sig))
    try:
        codec.validate_owned_service_report(dict(complete, daemon_reap=signaled), owner)
    except ValueError:
        assert sig > signal.SIGRTMAX
    else:
        assert sig <= signal.SIGRTMAX
pending_observation = codec.read_owned_service_report(fixtures / 'live-pending')['daemon_reap']
pending = dict(complete, daemon_reap=pending_observation)
incomplete = dict(pending, complete=False)
assert codec.validate_owned_service_report(incomplete, owner) == incomplete
try:
    codec.validate_owned_service_report(pending, owner)
except ValueError:
    pass
else:
    raise AssertionError('pending daemon reap claimed completed retirement')
print('8 Rust-published reports preserved by production Python reader')
"#;
        let output = crate::process::command(
            std::env::var_os("TIDEPOOL_TEST_PYTHON").expect("declared test Python"),
        )
        .args(["-I", "-c", script])
        .arg(codec)
        .arg(&fixtures)
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("8 Rust-published reports"));
    }

    #[test]
    fn report_writer_keeps_primary_and_independent_observations() {
        let owner = tempfile::tempdir().unwrap();
        let mut report = OwnedServiceReport::new(owner.path().to_owned(), [1; 32], true);
        report.action = Observation::failed(ObservationStatus::Failed, "primary startup failure");
        report.daemon_reap = Observation::failed(ObservationStatus::Unconfirmed, "wait failure");
        report.settlement_failures = vec!["worker retirement".into(), "source settlement".into()];
        report.publication_failures = vec!["earlier publication".into()];
        report.publish().unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(owner.path().join(REPORT)).unwrap()).unwrap();
        assert_eq!(value["schema"], 2);
        assert_eq!(value["action"]["failure"], "primary startup failure");
        assert_eq!(value["settlement_failures"].as_array().unwrap().len(), 2);
        assert_eq!(value["publication_failures"].as_array().unwrap().len(), 1);
        assert_eq!(value["complete"], false);
        assert_eq!(value["acquisition"]["status"], "unknown");
    }
}
