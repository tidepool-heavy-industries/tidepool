use std::ffi::{OsStr, OsString};
use std::fmt::Write as FmtWrite;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::daemon::WorkerTransport;
use crate::request::{PRINT_WORKER_REQUEST_FLAG, WORKER_REQUEST_FLAG};
use crate::{daemon, ExtractRequest};

const WORKER_ENV: &str = "TIDEPOOL_EXTRACT_WORKER";
const USAGE: &str = "Usage: tidepool-extract [OPTIONS] <file.hs> ...";

fn cli_request(args: &[OsString]) -> Result<ExtractRequest, FrontendError> {
    if args.iter().any(|arg| arg == WORKER_REQUEST_FLAG) {
        if !matches!(args, [flag, _] if flag == WORKER_REQUEST_FLAG) {
            return Err(FrontendError::Usage(
                "typed worker request must contain exactly a marker and payload".to_owned(),
            ));
        }
        Ok(ExtractRequest::decode_worker_argv(args)?)
    } else {
        Ok(ExtractRequest::from_cli(args)?)
    }
}

pub fn run(args: Vec<OsString>) -> Result<u8, FrontendError> {
    if args.as_slice() == [OsString::from(crate::EXTRACTOR_ROLE_PROBE_FLAG)] {
        io::stdout()
            .write_all(crate::EXTRACTOR_FRONTEND_ROLE_RESPONSE)
            .map_err(FrontendError::Io)?;
        return Ok(0);
    }
    crate::process::current_process_dies_with_parent().map_err(FrontendError::Io)?;
    if args.is_empty() {
        return Err(FrontendError::Usage(USAGE.to_owned()));
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--finish-compiler-service-source-retirement")
    {
        let [_, owner] = args.as_slice() else {
            return Err(FrontendError::Usage(
                "--finish-compiler-service-source-retirement requires one owner directory".into(),
            ));
        };
        crate::package_source::finish_retirement(Path::new(owner)).map_err(FrontendError::Io)?;
        return Ok(0);
    }
    if args.first().is_some_and(|arg| arg == "--owned-daemon-run") {
        return owned_daemon_run(&args[1..]);
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--owned-daemon-serve")
    {
        return owned_daemon_serve(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--daemon") {
        let config = parse_daemon(&args[1..])?;
        // Named binding: dropping the guard would close the trace appender's
        // flush channel before the daemon serves its first request.
        let mut _trace_guard = None;
        let result = if std::env::var_os("TIDEPOOL_OWNED_COMPILER_SERVICE").is_some() {
            let owner =
                std::sync::Arc::new(read_owned_service_startup().map_err(FrontendError::Io)?);
            daemon::serve(&config, Some(owner.clone()), || {
                _trace_guard = Some(daemon::init_tracing(&config)?);
                PreparedWorker::prepare_until(owner.deadline)
            })
        } else {
            _trace_guard = Some(daemon::init_tracing(&config)?);
            daemon::serve(&config, None, prepare_worker)
        };
        match &result {
            Ok(_) => tracing::info!(
                target: "tidepool_extract_cmd::daemon",
                run_id = config.run_id.as_deref().unwrap_or("standalone"),
                "compiler daemon stopped"
            ),
            Err(error) => tracing::error!(
                target: "tidepool_extract_cmd::daemon",
                run_id = config.run_id.as_deref().unwrap_or("standalone"),
                %error,
                "compiler daemon failed"
            ),
        }
        return result;
    }
    if args
        .first()
        .is_some_and(|arg| arg == crate::endpoint::BOUND_ENDPOINT_FLAG)
    {
        return serve_bound_endpoint();
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--compiler-deployment-manifest")
    {
        let [_, path] = args.as_slice() else {
            return Err(FrontendError::Usage(
                "--compiler-deployment-manifest requires exactly one output path".to_owned(),
            ));
        };
        write_compiler_deployment_manifest(Path::new(path))?;
        return Ok(0);
    }
    if args.first().is_some_and(|arg| arg == "--connect") {
        return connect(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--stop-daemon") {
        return stop_daemon(&args[1..]);
    }

    for key in crate::package_source::worker_boot_environment_names() {
        if std::env::var_os(key).is_some() {
            return Err(FrontendError::Usage(format!(
                "owned daemon refuses inherited {key}"
            )));
        }
    }
    let profile = crate::CompilerTraceProfile::select(
        std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").ok().as_deref(),
        std::env::var("TIDEPOOL_TIMING").ok().as_deref(),
    )?;
    let mut request = cli_request(&args)?;
    if request.requires_native_demand() {
        return Err(FrontendError::Usage(
            "World preparation requires native demand exchange capability in an explicit compiler transaction"
                .to_owned(),
        ));
    }
    let mut build_products = daemon::BuildProductsNamespace::direct()?;
    let cwd = std::env::current_dir().map_err(FrontendError::Io)?;
    let diagnostics = build_products.place(&cwd, &mut request);
    io::stderr()
        .write_all(&diagnostics)
        .map_err(FrontendError::Io)?;
    let worker = prepare_worker()?;
    let mut command = worker.command()?;
    profile.apply_logging_environment(&mut command);
    command.args(request.worker_argv());
    let status = command.status().map_err(FrontendError::Io)?;
    build_products.cleanup();
    Ok(exit_code(status))
}

/// A private inherited process-owner carrier, created only for the owned
/// runner's daemon child. Ordinary workload children do not inherit either end.
pub(crate) struct OwnedServiceStartup {
    directory: PathBuf,
    control: std::sync::Mutex<std::os::unix::net::UnixStream>,
    operation: [u8; 32],
    pub(crate) deadline: std::time::Instant,
}

impl OwnedServiceStartup {
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }
    pub(crate) fn send(&self, message: crate::service::ServiceMessage) -> io::Result<()> {
        let mut stream = self
            .control
            .lock()
            .map_err(|_| io::Error::other("service carrier lock poisoned"))?;
        let deadline = if matches!(
            &message,
            crate::service::ServiceMessage::Terminal { .. }
                | crate::service::ServiceMessage::StopRequested
        ) {
            std::time::Instant::now() + std::time::Duration::from_secs(5)
        } else {
            self.deadline
        };
        crate::service::send(&mut stream, self.operation, message, deadline)
    }
}

pub(crate) fn read_owned_service_startup() -> io::Result<OwnedServiceStartup> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;
    let fd = unsafe { libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut control = unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) };
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            control.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut peer as *mut libc::ucred).cast(),
            &mut size,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if size as usize != std::mem::size_of::<libc::ucred>()
        || peer.pid != unsafe { libc::getppid() }
        || peer.uid != unsafe { libc::getuid() }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service carrier is not issued by its actual parent",
        ));
    }
    let parent = std::fs::metadata(format!("/proc/{}/exe", peer.pid))?;
    let current = std::fs::metadata("/proc/self/exe")?;
    if parent.dev() != current.dev() || parent.ino() != current.ino() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service parent differs from owning frontend",
        ));
    }
    // The duplicate is the sole control carrier. No worker/provider may inherit
    // the original fd0 socket through Command::stdin inheritance.
    let null = File::open("/dev/null")?;
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let initial = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut fixed = [0u8; 64];
    crate::process::read_exact_until(&mut control, &mut fixed, initial, || false)?;
    if &fixed[..8] != b"TPSOWN02" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported service startup carrier",
        ));
    }
    let start = u64::from_le_bytes(fixed[8..16].try_into().unwrap());
    if crate::process::process_start_ticks(peer.pid as u32)? != Some(start) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "service parent incarnation differs",
        ));
    }
    let deadline =
        crate::service::instant_deadline(u64::from_le_bytes(fixed[16..24].try_into().unwrap()))?;
    let operation = fixed[24..56].try_into().unwrap();
    let length = u64::from_le_bytes(fixed[56..64].try_into().unwrap()) as usize;
    if length > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "service owner path exceeds control budget",
        ));
    }
    let mut bytes = vec![0; length];
    crate::process::read_exact_until(&mut control, &mut bytes, deadline, || false)?;
    use std::os::unix::ffi::OsStringExt;
    let directory = PathBuf::from(OsString::from_vec(bytes));
    if !directory.is_absolute() || std::fs::canonicalize(&directory)? != directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "service owner must be its canonical directory",
        ));
    }
    Ok(OwnedServiceStartup {
        directory,
        control: std::sync::Mutex::new(control),
        operation,
        deadline,
    })
}

struct OwnedSocketDirectory(PathBuf);

impl OwnedSocketDirectory {
    fn cleanup(&self) -> io::Result<()> {
        // The daemon retains its lock inode by design. This namespace has one
        // owner and can be retired only after that daemon and its children reap.
        std::fs::remove_dir_all(&self.0)
    }

    fn create() -> io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..32 {
            let path = PathBuf::from(format!(
                "/tmp/tp-owned-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    return Ok(Self(path));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "owned compiler socket namespace exhausted",
        ))
    }
}

fn owned_timing_command(
    program: impl AsRef<OsStr>,
    profile: crate::CompilerTraceProfile,
) -> Command {
    let mut command = crate::process::command(program);
    profile.apply_logging_environment(&mut command);
    command
}

/// One preflight identity feeds the workload environment and retained report.
struct OwnedCompilerEvidence<'a> {
    identity: &'a crate::CompilerIdentity,
    epoch: &'a [u8; 32],
    pid: u32,
    socket: &'a Path,
}
impl OwnedCompilerEvidence<'_> {
    fn configure_child(&self, command: &mut Command) {
        command
            .env(crate::DAEMON_SOCKET_ENV, self.socket)
            .env(crate::REQUIRED_DAEMON_ENDPOINT_ENV, self.identity.to_hex())
            .env(
                "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID",
                self.pid.to_string(),
            )
            .env(
                "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER",
                self.identity.producer_hex(),
            )
            .env(
                "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH",
                crate::endpoint::hex(self.epoch),
            );
    }
}

/// Constructed before identity IO. Every subsequent normal exit runs finish.
struct OwnedServiceRun {
    report: crate::service::OwnedServiceReport,
    daemon: Option<crate::process::OwnedChild>,
    workload: Option<crate::process::OwnedChild>,
    socket_directory: Option<OwnedSocketDirectory>,
    pump: Option<crate::service::ServicePump>,
    configuration: Option<std::sync::Arc<crate::package_source::ConfiguredSource>>,
    publication: Vec<io::Error>,
    settlements: Vec<FrontendError>,
    carrier_broken: bool,
}
impl OwnedServiceRun {
    fn publish(&mut self) {
        if let Err(e) = self.report.publish() {
            self.report.publication_failures.push(e.to_string());
            self.publication.push(e);
        }
    }
    fn poll(&mut self) {
        if self.carrier_broken {
            return;
        }
        if let Some(pump) = &mut self.pump {
            if let Err(e) = pump.poll() {
                self.carrier_broken = true;
                self.settlements.push(FrontendError::Io(e));
            }
            self.report.daemon_epoch = pump.epoch().as_ref().map(|v| crate::endpoint::hex(v));
            if let Some(acquisition) = pump.acquisition() {
                if self.configuration.is_none()
                    != matches!(
                        acquisition,
                        crate::service::AcquisitionObservation::NotConfigured
                    )
                {
                    self.carrier_broken = true;
                    self.settlements.push(FrontendError::Daemon(
                        "service source acquisition differs from configured owner".into(),
                    ));
                } else {
                    self.report.acquisition = acquisition.clone();
                }
            }
            self.report.service_terminal = pump.terminal().cloned();
        }
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "bounded service-owner settlement and carrier observation"
    )]
    fn finish(mut self, action: Result<u8, FrontendError>) -> Result<u8, FrontendError> {
        use crate::service::{Observation, ObservationStatus};
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        if let Some(mut child) = self.workload.take() {
            if let Err(error) = child.0.kill() {
                self.settlements.push(FrontendError::Io(error));
            }
            loop {
                self.poll();
                match child.observe() {
                    Ok(Some(reaped)) => {
                        self.report.action = Observation::exited(
                            crate::service::ObservationStatus::Exited,
                            reaped.status(),
                        );
                        break;
                    }
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(10))
                    }
                    Ok(None) => {
                        self.settlements
                            .push(FrontendError::Daemon("workload reap unconfirmed".into()));
                        break;
                    }
                    Err(error) => {
                        self.settlements.push(FrontendError::Io(error));
                        break;
                    }
                }
            }
        }
        self.publish();
        // The daemon can retire between the last carrier poll and observation
        // of its exit. Drain queued evidence before addressing the socket.
        self.poll();
        let mut stop = match (&self.daemon, &self.pump, &self.report.socket_path) {
            (Some(_), Some(pump), Some(socket))
                if !pump.stop_requested() && pump.terminal().is_none() =>
            {
                pump.epoch().map(|epoch| {
                    daemon::StopRequest::start_epoch(socket, &epoch).map_err(|error| {
                        FrontendError::Daemon(format!("compiler STOP failed: {error}"))
                    })
                })
            }
            _ => None,
        };
        let mut reaped = None;
        while self.daemon.is_some() && std::time::Instant::now() < deadline {
            self.poll();
            if let Some(Ok(request)) = &mut stop {
                match request.poll() {
                    Ok(true) => stop = None,
                    Ok(false) => {}
                    Err(error) => stop = Some(Err(FrontendError::Io(error))),
                }
            }
            match self.daemon.as_mut().unwrap().observe() {
                Ok(Some(status)) => {
                    reaped = Some(status);
                    break;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(e) => {
                    self.settlements.push(FrontendError::Io(e));
                    break;
                }
            }
        }
        if reaped.is_none() {
            if let Some(child) = &mut self.daemon {
                let (kill, reap) = child
                    .terminate(std::time::Instant::now() + crate::endpoint::DIRECT_CLOSE_TIMEOUT);
                if let Err(e) = kill {
                    self.settlements.push(FrontendError::Io(e));
                }
                match reap {
                    crate::CompilerWorkerRetirement::LaneRetired(_) => {
                        unreachable!("the daemon owner reaps a process")
                    }
                    crate::CompilerWorkerRetirement::Reaped(_) => {
                        reaped = child.observe().ok().flatten();
                    }
                    crate::CompilerWorkerRetirement::WaitUnconfirmed(e) => self.settlements.push(
                        FrontendError::Daemon(format!("compiler daemon reap unconfirmed: {e:?}")),
                    ),
                }
            }
        }
        self.poll();
        self.report.daemon_reap = match reaped.as_ref() {
            Some(s) => Observation::exited(crate::service::ObservationStatus::Reaped, s.status()),
            None if self.daemon.is_none() => {
                Observation::state(crate::service::ObservationStatus::NotStarted)
            }
            None => Observation::state(crate::service::ObservationStatus::Unconfirmed),
        };
        let proof = if !self.carrier_broken {
            self.pump
                .as_ref()
                .zip(reaped.as_ref())
                .and_then(|(pump, reaped)| pump.retirement(reaped).ok())
        } else {
            None
        };
        if self.daemon.is_some() && proof.is_none() {
            // A STOP can race independent teardown. Its transport failure
            // matters only when the exact terminal and reap did not settle
            // ownership. An ACK alone can never establish that proof.
            if let Some(attempt) = stop {
                self.settlements.push(match attempt {
                    Ok(_) => {
                        FrontendError::Daemon("compiler STOP acknowledgement unconfirmed".into())
                    }
                    Err(error) => error,
                });
            }
            self.settlements.push(FrontendError::Daemon(
                "complete matching worker/socket retirement not observed".into(),
            ));
        }
        if let Some(configuration) = &self.configuration {
            self.report.source_settlement = match proof.as_ref() {
                Some(proof) => match configuration
                    .release_after_complete(&self.report.owner_directory, proof)
                {
                    Ok(()) => Observation::state(crate::service::ObservationStatus::Settled),
                    Err(e) => {
                        let observation =
                            Observation::failed(crate::service::ObservationStatus::Retained, &e);
                        self.settlements.push(FrontendError::Io(e));
                        observation
                    }
                },
                None => Observation::failed(
                    crate::service::ObservationStatus::Retained,
                    "complete matching service retirement not observed",
                ),
            };
        }
        if let Some(directory) = &self.socket_directory {
            if proof.is_some() {
                if let Err(e) = directory.cleanup() {
                    self.settlements.push(FrontendError::Io(e));
                }
            }
        }
        let mut service = self
            .report
            .service_terminal
            .as_ref()
            .map(|terminal| terminal.failures.clone())
            .unwrap_or_default();
        if let Some(reaped) = &reaped {
            if !reaped.status().success() {
                service.push(format!("compiler daemon exited with {}", reaped.status()));
            }
        }
        let cache = self.report.owner_directory.join("cache");
        self.report.artifact_retention = if action.as_ref().is_ok_and(|code| *code == 0)
            && proof.is_some()
            && service.is_empty()
        {
            match std::fs::remove_dir_all(cache) {
                Ok(()) => Observation::state(crate::service::ObservationStatus::Removed),
                Err(e) => {
                    let o = Observation::failed(crate::service::ObservationStatus::Failed, &e);
                    self.settlements.push(FrontendError::Io(e));
                    o
                }
            }
        } else {
            Observation::state(crate::service::ObservationStatus::Retained)
        };
        if let Err(error) = &action {
            self.report.action.failure = Some(error.to_string());
            if self.report.action.status != ObservationStatus::Exited {
                self.report.action =
                    Observation::failed(crate::service::ObservationStatus::Failed, error);
            }
        }
        if let crate::service::AcquisitionObservation::Acquired { publication, .. }
        | crate::service::AcquisitionObservation::Refused { publication, .. } =
            &self.report.acquisition
        {
            self.report
                .publication_failures
                .extend(publication.iter().cloned());
        }
        self.report.settlement_failures =
            self.settlements.iter().map(ToString::to_string).collect();
        self.report.complete = proof.is_some()
            && self.settlements.is_empty()
            && self.publication.is_empty()
            && self.report.publication_failures.is_empty()
            && matches!(
                self.report.source_settlement.status,
                ObservationStatus::Settled | ObservationStatus::NotConfigured
            );
        self.publish();
        if self.settlements.is_empty()
            && self.publication.is_empty()
            && service.is_empty()
            && self.report.complete
        {
            return action;
        }
        Err(FrontendError::OwnedService {
            action: action.map_err(Box::new),
            settlement: self.settlements,
            publication: self.publication,
            service,
        })
    }
}

fn positive_size(count: u64, flag: &str) -> Result<std::num::NonZeroUsize, FrontendError> {
    let count =
        usize::try_from(count).map_err(|_| FrontendError::Usage(format!("{flag} is too large")))?;
    std::num::NonZeroUsize::new(count)
        .ok_or_else(|| FrontendError::Usage(format!("{flag} must be at least 1")))
}

fn job_slot<'a>(
    allowances: &'a mut crate::CompilerJobAllowances,
    flag: &str,
) -> Option<&'a mut Option<std::num::NonZeroU32>> {
    let slot = match flag {
        "--lanes" => &mut allowances.lanes,
        "--foreground-jobs" => &mut allowances.foreground,
        "--preparation-jobs" => &mut allowances.preparation,
        _ => return None,
    };
    slot.is_none().then_some(slot)
}

struct OwnedInvocation<'a> {
    root: &'a OsStr,
    workers: usize,
    rotate_after: Option<std::num::NonZeroUsize>,
    allowances: crate::CompilerJobAllowances,
    action: OwnedAction<'a>,
}

enum OwnedAction<'a> {
    Workload {
        program: &'a OsStr,
        child_args: &'a [OsString],
    },
    Serve {
        socket: PathBuf,
        log: PathBuf,
        run_id: String,
        rss_ceiling_mb: Option<u64>,
    },
}

fn parse_owned_invocation(args: &[OsString]) -> Result<OwnedInvocation<'_>, FrontendError> {
    let usage = || {
        FrontendError::Usage(
        "--owned-daemon-run ROOT [--rotate-after N] [--workers N] [--lanes N] [--foreground-jobs N] [--preparation-jobs N] -- PROGRAM [ARGS]".into(),
    )
    };
    let (root, mut remaining) = args.split_first().ok_or_else(usage)?;
    let mut workers = None;
    let mut allowances = crate::CompilerJobAllowances::default();
    let mut rotate_after = None;
    while remaining.first().is_some_and(|arg| arg != "--") {
        let [flag, count, rest @ ..] = remaining else {
            return Err(usage());
        };
        let flag = flag.to_str().ok_or_else(usage)?;
        let count = number(&mut std::iter::once(count), flag)?;
        match flag {
            "--workers" if workers.is_none() => workers = Some(positive_size(count, flag)?),
            "--rotate-after" if rotate_after.is_none() => {
                rotate_after = Some(positive_size(count, flag)?)
            }
            _ => {
                let slot = job_slot(&mut allowances, flag).ok_or_else(usage)?;
                *slot = Some(compiler_job_count(count, flag)?);
            }
        }
        remaining = rest;
    }
    let [separator, program, child_args @ ..] = remaining else {
        return Err(usage());
    };
    if separator != "--" {
        return Err(FrontendError::Usage(
            "owned daemon requires an explicit command separator".into(),
        ));
    }
    Ok(OwnedInvocation {
        root,
        workers: workers.map_or(1, std::num::NonZeroUsize::get),
        rotate_after,
        allowances,
        action: OwnedAction::Workload {
            program,
            child_args,
        },
    })
}

fn owned_daemon_serve(args: &[OsString]) -> Result<u8, FrontendError> {
    owned_daemon(parse_resident_invocation(
        args,
        crate::resources::capacity().cpus,
    )?)
}

fn parse_resident_invocation(
    args: &[OsString],
    cpus: usize,
) -> Result<OwnedInvocation<'_>, FrontendError> {
    let usage = || {
        FrontendError::Usage(
        "--owned-daemon-serve ROOT --socket SOCKET --log-path LOG --run-id ID [OPTIONS] requires absolute socket and log paths and an explicit run ID".into(),
    )
    };
    let (root, options) = args.split_first().ok_or_else(usage)?;
    let DaemonConfig {
        socket,
        log_path: Some(log),
        run_id: Some(run_id),
        workers,
        mut allowances,
        rss_ceiling_mb,
        rotate_after: None,
        request_deadline_secs: None,
        watch_stamp: None,
        persistent: _,
    } = parse_daemon(options)?
    else {
        return Err(usage());
    };
    std::os::unix::net::SocketAddr::from_pathname(&socket).map_err(FrontendError::Io)?;
    if !socket.is_absolute() || !log.is_absolute() || run_id.is_empty() {
        return Err(usage());
    }
    let workers = workers.unwrap_or(1);
    // Four shared transactions balanced throughput and collection cost on
    // eight-actor histories. Explicit multi-process pools size their own lanes.
    if workers == 1 && allowances.lanes.is_none() {
        allowances.lanes = std::num::NonZeroU32::new(cpus.clamp(1, 4) as u32);
    }
    Ok(OwnedInvocation {
        root,
        workers,
        allowances,
        rotate_after: None,
        action: OwnedAction::Serve {
            socket,
            log,
            run_id,
            rss_ceiling_mb,
        },
    })
}

/// Qualify one isolated process against its own exact persistent compiler.
/// The frontend owns all process edges; test helpers do not launch compilers.
#[allow(
    clippy::disallowed_methods,
    reason = "bounded synchronous owned compiler readiness and acknowledged shutdown"
)]
fn owned_daemon_run(args: &[OsString]) -> Result<u8, FrontendError> {
    owned_daemon(parse_owned_invocation(args)?)
}

#[allow(
    clippy::disallowed_methods,
    reason = "synchronous compiler owner readiness, action and retirement"
)]
fn owned_daemon(invocation: OwnedInvocation<'_>) -> Result<u8, FrontendError> {
    let OwnedInvocation {
        root,
        workers,
        rotate_after,
        allowances,
        action: owned_action,
    } = invocation;
    for key in crate::fresh_compiler_owner_environment_keys() {
        if std::env::var_os(key).is_some() {
            return Err(FrontendError::Usage(format!(
                "owned daemon refuses inherited {key}"
            )));
        }
    }
    let service_configuration =
        crate::package_source::ConfiguredSource::from_environment().map_err(FrontendError::Io)?;
    let profile = crate::CompilerTraceProfile::select(
        std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").ok().as_deref(),
        std::env::var("TIDEPOOL_TIMING").ok().as_deref(),
    )?;
    let frontend = std::env::current_exe().map_err(FrontendError::Io)?;
    let selected = crate::resolve_bin().map_err(|error| FrontendError::Io(error.into()))?;
    if !same_file_path(&frontend, &selected.path)
        || std::env::var_os("TIDEPOOL_EXTRACT").is_none()
        || std::env::var_os("TIDEPOOL_COMPILER_DEPLOYMENT").is_none()
        || std::env::var_os(WORKER_ENV).is_none()
    {
        return Err(FrontendError::Usage(
            "owned daemon requires its explicitly selected frontend, worker and deployment".into(),
        ));
    }
    let root = Path::new(root);
    if !root.is_absolute() {
        return Err(FrontendError::Usage(
            "owned daemon root must be absolute and fresh".into(),
        ));
    }
    let parent = std::fs::canonicalize(root.parent().ok_or_else(|| {
        FrontendError::Usage("owned daemon root needs a parent directory".into())
    })?)
    .map_err(FrontendError::Io)?;
    let root = parent.join(root.file_name().ok_or_else(|| {
        FrontendError::Usage("owned daemon root needs a fresh directory name".into())
    })?);
    let mut operation = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut operation))
        .map_err(FrontendError::Io)?;
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .map_err(FrontendError::Io)?;
    let mut owner = OwnedServiceRun {
        report: crate::service::OwnedServiceReport::new(
            root.clone(),
            operation,
            service_configuration.is_some(),
        ),
        daemon: None,
        workload: None,
        socket_directory: None,
        pump: None,
        configuration: service_configuration,
        publication: vec![],
        settlements: vec![],
        carrier_broken: false,
    };
    owner.publish();
    let action = (|| -> Result<u8, FrontendError> {
        if !owner.publication.is_empty() {
            return Err(FrontendError::Daemon(
                "initial service evidence publication failed".into(),
            ));
        }
        let selected_worker = prepare_worker()?;
        let expected = crate::CompilerIdentity::direct(
            selected_worker.producer_identity()?,
            selected_worker.consumed_worker_identity(),
        );
        drop(selected_worker);
        let cache = root.join("cache");
        std::fs::create_dir(&cache).map_err(FrontendError::Io)?;
        let (socket, log, run_id, rss) = match &owned_action {
            OwnedAction::Serve {
                socket,
                log,
                run_id,
                rss_ceiling_mb,
            } => (
                socket.clone(),
                log.clone(),
                run_id.as_str(),
                *rss_ceiling_mb,
            ),
            OwnedAction::Workload { .. } => {
                owner.socket_directory =
                    Some(OwnedSocketDirectory::create().map_err(FrontendError::Io)?);
                (
                    owner
                        .socket_directory
                        .as_ref()
                        .unwrap()
                        .0
                        .join("compiler.sock"),
                    root.join("compiler.log"),
                    "isolated-qualification",
                    Some(crate::SESSION_WORKER_RSS_CEILING_MB),
                )
            }
        };
        owner.report.socket_path = Some(socket.clone());
        let daemon_log = File::create(root.join("daemon.stderr.log")).map_err(FrontendError::Io)?;
        let mut arguments =
            crate::persistent_daemon_arguments(&socket, &log, run_id, workers, rss, allowances);
        if let Some(limit) = rotate_after {
            arguments.extend([OsString::from("--rotate-after"), limit.to_string().into()]);
        }
        let mut command = owned_timing_command(&frontend, profile);
        let (mut owner_control, daemon_control) =
            std::os::unix::net::UnixStream::pair().map_err(FrontendError::Io)?;
        let absolute = crate::service::monotonic_nanos()
            .map_err(FrontendError::Io)?
            .saturating_add(30_000_000_000);
        let deadline = crate::service::instant_deadline(absolute).map_err(FrontendError::Io)?;
        command
            .args(&arguments)
            .env("TIDEPOOL_OWNED_COMPILER_SERVICE", "1")
            .env("XDG_CACHE_HOME", &cache)
            .env("TIDEPOOL_CACHE_DIR", cache.join("tidepool"))
            .env("TIDEPOOL_COMPILE_CACHE_DIR", cache.join("artifacts"))
            .env("TIDEPOOL_BUILD_PRODUCTS_DIR", cache.join("products"))
            .stdin(Stdio::from(std::os::fd::OwnedFd::from(daemon_control)))
            .stdout(Stdio::null())
            .stderr(Stdio::from(daemon_log));
        owner.daemon = Some(crate::process::OwnedChild(
            command.spawn().map_err(FrontendError::Io)?,
        ));
        drop(command);
        owner.report.daemon_pid = Some(owner.daemon.as_ref().unwrap().0.id());
        owner.report.daemon_reap =
            crate::service::Observation::state(crate::service::ObservationStatus::Pending);
        owner.publish();
        use std::os::unix::ffi::OsStrExt;
        let bytes = root.as_os_str().as_bytes();
        let parent_start = crate::process::process_start_ticks(std::process::id())
            .map_err(FrontendError::Io)?
            .ok_or_else(|| {
                FrontendError::Daemon("owning frontend incarnation unavailable".into())
            })?;
        owner_control
            .set_nonblocking(true)
            .map_err(FrontendError::Io)?;
        let mut header = b"TPSOWN02".to_vec();
        header.extend_from_slice(&parent_start.to_le_bytes());
        header.extend_from_slice(&absolute.to_le_bytes());
        header.extend_from_slice(&operation);
        header.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        header.extend_from_slice(bytes);
        crate::process::write_all_until(&mut owner_control, &header, deadline)
            .map_err(FrontendError::Io)?;
        owner.pump = Some(
            crate::service::ServicePump::new(
                owner_control,
                operation,
                owner.daemon.as_ref().unwrap().0.id(),
                root.clone(),
            )
            .map_err(FrontendError::Io)?,
        );
        let binding = loop {
            owner.poll();
            if owner.carrier_broken {
                return Err(FrontendError::Daemon(
                    "owned compiler service carrier failed".into(),
                ));
            }
            if let Some(terminal) = &owner.report.service_terminal {
                return Err(FrontendError::Daemon(format!(
                    "owned compiler terminated during startup: {:?}",
                    terminal.failures
                )));
            }
            if let Some(status) = owner
                .daemon
                .as_mut()
                .unwrap()
                .0
                .try_wait()
                .map_err(FrontendError::Io)?
            {
                return Err(FrontendError::Daemon(format!(
                    "owned compiler exited before readiness: {status}"
                )));
            }
            if owner.pump.as_ref().is_some_and(|p| p.endpoint().is_some()) {
                if let Ok(binding) = daemon::preflight_until(&socket, deadline) {
                    break binding;
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(FrontendError::Daemon(
                    "owned compiler readiness deadline expired".into(),
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let identity = binding.identity();
        if identity.producer_bytes() != expected.producer_bytes()
            || identity.consumed_worker_bytes() != expected.consumed_worker_bytes()
            || owner.pump.as_ref().unwrap().epoch() != Some(binding.epoch)
            || owner.pump.as_ref().unwrap().endpoint() != Some(identity.to_hex().as_str())
        {
            return Err(FrontendError::Daemon(
                "owned compiler differs from exact service identity".into(),
            ));
        }
        owner.report.producer = Some(identity.producer_hex());
        owner.report.endpoint = Some(identity.to_hex());
        owner.report.action =
            crate::service::Observation::state(crate::service::ObservationStatus::Running);
        owner.publish();
        let (program, child_args) = match &owned_action {
            OwnedAction::Workload {
                program,
                child_args,
            } => (*program, *child_args),
            OwnedAction::Serve { .. } => loop {
                // Drain after the exit observation so a final StopRequested
                // cannot be mistaken for an unsolicited daemon exit.
                let exited = owner
                    .daemon
                    .as_mut()
                    .unwrap()
                    .observe()
                    .map_err(FrontendError::Io)?
                    .is_some();
                owner.poll();
                if owner.carrier_broken {
                    return Err(FrontendError::Daemon(
                        "owned service control carrier failed while serving".into(),
                    ));
                }
                if owner
                    .pump
                    .as_ref()
                    .is_some_and(|pump| pump.stop_requested())
                {
                    owner.report.action = crate::service::Observation {
                        exit_code: Some(0),
                        success: Some(true),
                        ..crate::service::Observation::state(
                            crate::service::ObservationStatus::Exited,
                        )
                    };
                    return Ok(0);
                }
                if owner.report.service_terminal.is_some() || exited {
                    return Err(FrontendError::Daemon(
                        "compiler service terminated without an orderly STOP request".into(),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            },
        };
        let evidence = OwnedCompilerEvidence {
            identity: &identity,
            epoch: &binding.epoch,
            pid: owner.daemon.as_ref().unwrap().0.id(),
            socket: &socket,
        };
        let mut child_command = owned_timing_command(program, profile);
        evidence.configure_child(&mut child_command);
        child_command
            .args(child_args)
            .env_remove("TIDEPOOL_OWNED_COMPILER_SERVICE")
            .env(
                "TIDEPOOL_PERFORMANCE_COMPILER_TRACE",
                root.join("compiler.jsonl"),
            )
            .env("XDG_CACHE_HOME", &cache)
            .env("TIDEPOOL_CACHE_DIR", cache.join("tidepool"))
            .env("TIDEPOOL_COMPILE_CACHE_DIR", cache.join("artifacts"))
            .env("TIDEPOOL_BUILD_PRODUCTS_DIR", cache.join("products"));
        owner.report.action =
            crate::service::Observation::state(crate::service::ObservationStatus::Running);
        owner.publish();
        owner.workload = Some(crate::process::OwnedChild(
            child_command.spawn().map_err(FrontendError::Io)?,
        ));
        loop {
            owner.poll();
            if let Some(reaped) = owner
                .workload
                .as_mut()
                .unwrap()
                .observe()
                .map_err(FrontendError::Io)?
            {
                let status = reaped.status();
                owner.report.action = crate::service::Observation::exited(
                    crate::service::ObservationStatus::Exited,
                    status,
                );
                owner.workload.take();
                return Ok(exit_code(status));
            }
            if owner.carrier_broken {
                return Err(FrontendError::Daemon(
                    "owned service control carrier failed during workload".into(),
                ));
            }
            if owner.report.service_terminal.is_some() {
                return Err(FrontendError::Daemon(
                    "compiler service terminated during workload".into(),
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    })();
    owner.finish(action)
}

fn connect(args: &[OsString]) -> Result<u8, FrontendError> {
    let Some((socket, request_args)) = args.split_first() else {
        return Err(FrontendError::Usage(
            "--connect requires a socket path".to_owned(),
        ));
    };
    let request = ExtractRequest::from_cli(request_args)?;
    let cwd = std::env::current_dir().map_err(FrontendError::Io)?;
    let socket = PathBuf::from(socket);
    let binding =
        daemon::preflight(&socket).map_err(|error| FrontendError::Daemon(error.to_string()))?;
    let output = daemon::execute(&socket, &binding.epoch, &cwd, &request)
        .map_err(|error| FrontendError::Daemon(error.to_string()))?;
    io::stdout()
        .write_all(&output.stdout)
        .map_err(FrontendError::Io)?;
    io::stderr()
        .write_all(&output.stderr)
        .map_err(FrontendError::Io)?;
    Ok(exit_code(output.status))
}

/// `--stop-daemon --socket <path>`: request a graceful stop of a running
/// persistent daemon and wait for its ack (or an idempotent no-op if nothing
/// is listening). This is `scripts/lib-extract.sh`'s preferred path before it
/// falls back to signaling the process directly — a signal has no orderly
/// exit here (the daemon does not handle one) and can kill an in-flight
/// compile another caller is waiting on.
fn stop_daemon(args: &[OsString]) -> Result<u8, FrontendError> {
    let mut socket = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let option = arg.to_str().ok_or_else(|| {
            FrontendError::Usage("--stop-daemon options must be UTF-8".to_owned())
        })?;
        match option {
            "--socket" => socket = Some(PathBuf::from(next(&mut args, option)?)),
            _ => {
                return Err(FrontendError::Usage(format!(
                    "unknown --stop-daemon option: {option}"
                )))
            }
        }
    }
    let socket =
        socket.ok_or_else(|| FrontendError::Usage("--stop-daemon requires --socket".to_owned()))?;
    daemon::request_stop(&socket).map_err(|error| FrontendError::Daemon(error.to_string()))?;
    Ok(0)
}

/// Resolve the worker paired with a selected frontend before relocating it.
pub fn worker_for_frontend(frontend: &std::path::Path) -> PathBuf {
    if let Some(path) = std::env::var_os(WORKER_ENV) {
        return path.into();
    }
    frontend.with_file_name("tidepool-extract-bin")
}

fn worker_bin() -> Result<PathBuf, FrontendError> {
    let current = std::env::current_exe().map_err(FrontendError::Io)?;
    Ok(worker_for_frontend(&current))
}

pub(crate) struct PreparedWorker {
    file: File,
    selection: PathBuf,
    bytes: Vec<u8>,
    ghc_libdir: OsString,
    pub(crate) service_source: Option<std::sync::Arc<crate::package_source::ServicePackageSource>>,
}

impl PreparedWorker {
    pub(crate) fn prepare() -> Result<Self, FrontendError> {
        Self::prepare_until(std::time::Instant::now() + std::time::Duration::from_secs(300))
    }
    fn prepare_until(deadline: std::time::Instant) -> Result<Self, FrontendError> {
        let selection = std::fs::canonicalize(worker_bin()?).map_err(FrontendError::Io)?;
        let mut file = File::open(&selection).map_err(FrontendError::Io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(FrontendError::Io)?;
        file.rewind().map_err(FrontendError::Io)?;
        let ghc_libdir = resolve_ghc_libdir_until(deadline)?;
        let prepared = Self {
            file,
            selection,
            bytes,
            ghc_libdir,
            service_source: None,
        };
        prepared.check_request_protocol_until(deadline)?;
        Ok(prepared)
    }

    /// Ask the resolved worker binary, once, what request protocol it speaks
    /// (`--print-worker-request-flag`, outside the versioned request grammar)
    /// and compare it against this frontend's own. A stale built worker after
    /// a protocol bump otherwise fails every real request with an obscure
    /// argv-parse rejection instead of naming the mismatch; an old worker
    /// that predates the probe flag (unknown flag, or any nonzero exit)
    /// is reported the same way, as speaking an older protocol.
    fn check_request_protocol_until(
        &self,
        deadline: std::time::Instant,
    ) -> Result<(), FrontendError> {
        let mut command = self.command()?;
        command
            .arg(PRINT_WORKER_REQUEST_FLAG)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let worker_flag = match crate::process::output_until(&mut command, deadline) {
            Ok(output) if output.status.success() => std::str::from_utf8(&output.stdout)
                .ok()
                .map(|text| text.trim().to_owned()),
            Ok(_) => None,
            Err(error) => return Err(FrontendError::Io(error)),
        };
        if worker_flag.as_deref() == Some(WORKER_REQUEST_FLAG) {
            return Ok(());
        }
        Err(FrontendError::WorkerVersionMismatch {
            path: self.selection.clone(),
            worker_flag,
        })
    }

    pub(crate) fn producer_identity(&self) -> Result<[u8; 32], FrontendError> {
        let frontend = std::fs::read("/proc/self/exe").map_err(FrontendError::Io)?;
        Ok(crate::endpoint::producer_identity(
            &frontend,
            &self.bytes,
            &self.ghc_libdir,
        ))
    }

    pub(crate) fn consumed_worker_identity(&self) -> [u8; 32] {
        *blake3::hash(&self.bytes).as_bytes()
    }

    fn deployment_manifest(&self) -> Result<String, FrontendError> {
        let frontend_bytes = std::fs::read("/proc/self/exe").map_err(FrontendError::Io)?;
        let frontend_path = std::env::current_exe()
            .and_then(|path| std::fs::canonicalize(path))
            .map_err(FrontendError::Io)?;
        let producer_identity =
            crate::endpoint::producer_identity(&frontend_bytes, &self.bytes, &self.ghc_libdir);
        let frontend_path = json_path(&frontend_path)?;
        let worker_path = json_path(&self.selection)?;
        let ghc_libdir = json_os_str(&self.ghc_libdir)?;
        Ok(format!(
            "{{\n  \"schema\": 2,\n  \"producer_identity\": {producer_identity:?},\n  \"consumed_worker_identity\": {:?},\n  \"frontend_path\": {frontend_path},\n  \"worker_path\": {worker_path},\n  \"ghc_libdir\": {ghc_libdir},\n  \"package_source\": {{\"kind\":\"observation-only\"}}\n}}\n",
            self.consumed_worker_identity()
        ))
    }

    pub(crate) fn command(&self) -> Result<Command, FrontendError> {
        // The opened descriptor pins the selected inode. `execve` resolves
        // this path before applying close-on-exec, so an atomic replacement of
        // the worker path cannot change which bytes execute.
        let executable = format!("/proc/self/fd/{}", self.file.as_raw_fd());
        let mut command = crate::process::command(executable);
        command.env("TIDEPOOL_GHC_LIBDIR", &self.ghc_libdir);
        // Candidate manifests cannot choose their own compiler authority. The
        // pinned process owner supplies it independently at worker launch.
        command.env(
            "TIDEPOOL_COMPILER_PRODUCER",
            crate::endpoint::hex(&self.producer_identity()?),
        );
        Ok(command)
    }

    pub(crate) fn selection(&self) -> &std::path::Path {
        &self.selection
    }

    /// Build a `PreparedWorker` around an arbitrary executable, for tests
    /// outside this module that need to fake the resident GHC worker (this
    /// struct's fields are private, matching production's strict binary
    /// resolution — `daemon.rs`'s own daemon-loop tests use this instead).
    #[cfg(test)]
    pub(crate) fn for_test(selection: PathBuf) -> Result<Self, FrontendError> {
        let mut file = File::open(&selection).map_err(FrontendError::Io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(FrontendError::Io)?;
        file.rewind().map_err(FrontendError::Io)?;
        Ok(Self {
            file,
            selection,
            bytes,
            ghc_libdir: "unused".into(),
            service_source: None,
        })
    }
}

fn write_compiler_deployment_manifest(path: &Path) -> Result<(), FrontendError> {
    let prepared = PreparedWorker::prepare()?;
    let frontend_path = std::env::current_exe()
        .and_then(|path| std::fs::canonicalize(path))
        .map_err(FrontendError::Io)?;
    if same_file_path(path, &frontend_path) || same_file_path(path, &prepared.selection) {
        return Err(FrontendError::Usage(
            "deployment manifest path must not replace the configured frontend or worker"
                .to_owned(),
        ));
    }
    let contents = prepared.deployment_manifest()?;
    atomic_write_manifest(path, contents.as_bytes()).map_err(FrontendError::Io)
}

fn same_file_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    left.exists()
        && right.exists()
        && std::fs::canonicalize(left).ok() == std::fs::canonicalize(right).ok()
}

fn json_path(path: &Path) -> Result<String, FrontendError> {
    let text = path.to_str().ok_or_else(|| {
        FrontendError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "compiler deployment paths must be UTF-8",
        ))
    })?;
    Ok(json_string(text))
}

fn json_os_str(path: &OsStr) -> Result<String, FrontendError> {
    let text = path.to_str().ok_or_else(|| {
        FrontendError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "compiler deployment paths must be UTF-8",
        ))
    })?;
    Ok(json_string(text))
}

fn json_string(text: &str) -> String {
    let mut output = String::with_capacity(text.len() + 2);
    output.push('"');
    for character in text.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character.is_control() => {
                let _ = write!(output, "\\u{:04x}", character as u32);
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

fn atomic_write_manifest(path: &Path, bytes: &[u8]) -> io::Result<()> {
    tidepool_atomic_write::write_durable(path, bytes).map_err(Into::into)
}

fn prepare_worker() -> Result<PreparedWorker, FrontendError> {
    PreparedWorker::prepare()
}

fn resolve_ghc_libdir_until(deadline: std::time::Instant) -> Result<OsString, FrontendError> {
    if let Some(value) = std::env::var_os("TIDEPOOL_GHC_LIBDIR") {
        return Ok(value);
    }
    let mut command = crate::process::command("ghc");
    command.arg("--print-libdir").stdin(Stdio::null());
    let output = crate::process::output_until(&mut command, deadline).map_err(FrontendError::Io)?;
    if !output.status.success() {
        return Err(FrontendError::Io(io::Error::other(format!(
            "ghc --print-libdir exited with {}",
            output.status
        ))));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|error| FrontendError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    let libdir = text.trim();
    if libdir.is_empty() {
        return Err(FrontendError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "ghc --print-libdir returned an empty path",
        )));
    }
    Ok(OsString::from(libdir))
}

fn serve_bound_endpoint() -> Result<u8, FrontendError> {
    let prepared = prepare_worker()?;
    let identity = prepared.producer_identity()?;
    let consumed_worker = prepared.consumed_worker_identity();
    crate::endpoint::write_identity(io::stdout().lock(), &identity, &consumed_worker)
        .map_err(FrontendError::Io)?;
    // Readiness checks observe the kernel descriptor. A StdinLock may retain
    // bytes in its BufReader after that descriptor stops reporting readiness.
    // This machine channel has one unbuffered reader from its first byte.
    let mut stdin = File::from(
        io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map_err(FrontendError::Io)?,
    );
    let mut prefix = [0u8; 8];
    stdin.read_exact(&mut prefix).map_err(FrontendError::Io)?;
    if &prefix == daemon::DIRECT_TRANSACTION {
        let mut worker = daemon::Worker::spawn(&prepared)?;
        let result = (|| {
            worker.begin_transaction()?;
            io::stdout().write_all(&[1]).map_err(FrontendError::Io)?;
            io::stdout().flush().map_err(FrontendError::Io)?;
            loop {
                let mut command = [0u8; 1];
                // EOF is abandonment, not an implicit successful END.
                stdin.read_exact(&mut command).map_err(FrontendError::Io)?;
                match command[0] {
                    daemon::TRANSACTION_END => break,
                    command @ (daemon::TRANSACTION_REQUEST | crate::native_demand::REQUEST) => {
                        let exchange = if command == crate::native_demand::REQUEST {
                            Some(
                                crate::native_demand::Exchange::read(&mut stdin)
                                    .map_err(FrontendError::Io)?,
                            )
                        } else {
                            None
                        };
                        let (cwd, payload) = daemon::read_request(&mut stdin)?;
                        let mut prepared_request = daemon::prepare_worker_request(payload)?;
                        if let Some(exchange) = exchange {
                            let control = exchange.control(None);
                            let response = worker.native_request(
                                &cwd,
                                &mut prepared_request.request,
                                &exchange,
                                &mut stdin,
                                |stage, sequence, payload| {
                                    let mut stdout = io::stdout().lock();
                                    let mut writer =
                                        control.writer(&mut stdout).map_err(FrontendError::Io)?;
                                    crate::native_demand::write_demand(
                                        &mut writer,
                                        &exchange,
                                        stage,
                                        sequence,
                                        payload,
                                    )
                                    .map_err(FrontendError::Io)
                                },
                            )?;
                            let mut stdout = io::stdout().lock();
                            let mut writer =
                                control.writer(&mut stdout).map_err(FrontendError::Io)?;
                            writer
                                .write_all(&[daemon::TRANSACTION_OUTPUT])
                                .map_err(FrontendError::Io)?;
                            daemon::write_response(&mut writer, &response)?;
                            writer.flush().map_err(FrontendError::Io)?;
                        } else {
                            let response = worker.request(&cwd, &mut prepared_request.request)?;
                            daemon::write_response(io::stdout().lock(), &response)?;
                            io::stdout().flush().map_err(FrontendError::Io)?;
                        }
                    }
                    other => {
                        return Err(FrontendError::Daemon(format!(
                            "unknown compiler transaction command {other}"
                        )))
                    }
                }
            }
            worker.end_transaction()
        })();
        let result = match result {
            Ok(()) => worker.shutdown_confirmed(),
            Err(primary) => {
                worker.abort();
                Err(primary)
            }
        };
        if let Err(error) = &result {
            if let Some(report) = error.close_report() {
                if let Err(report_error) =
                    crate::endpoint::write_failure_end(&mut io::stdout().lock(), &report)
                {
                    tracing::warn!(%report_error, "could not deliver compiler failure END evidence");
                }
            }
        }
        return result.map(|()| 0);
    }
    let mut request = io::Cursor::new(prefix).chain(stdin);
    let (cwd, payload) = daemon::read_request(&mut request)?;
    let mut prepared_request = daemon::prepare_worker_request(payload)?;
    let mut worker = daemon::Worker::spawn(&prepared)?;
    let mut received_before_failed_end = None;
    let result: Result<_, FrontendError> = (|| {
        worker.begin_transaction()?;
        let response = worker.request(&cwd, &mut prepared_request.request)?;
        if let Err(error) = worker.end_transaction() {
            received_before_failed_end = Some(response);
            return Err(error);
        }
        Ok(response)
    })();
    let result = match result {
        Ok(report) => match worker.shutdown_confirmed() {
            Ok(()) => Ok(report),
            Err(error) => {
                received_before_failed_end = Some(report);
                Err(error)
            }
        },
        Err(error) => {
            // A rejected frame can leave the worker blocked writing its unread
            // body. Waiting for stdin EOF would not make that worker exit.
            worker.abort();
            Err(error)
        }
    };
    // A successful response releases the caller's direct endpoint, which can
    // immediately terminate this frontend. Reap and retire scratch ownership
    // before publishing that final response.
    drop(worker);
    if let (Err(error), Some(response)) = (&result, received_before_failed_end) {
        if let Err(delivery_error) =
            daemon::write_unconfirmed_response(io::stdout().lock(), &response, &error.to_string())
        {
            tracing::warn!(%delivery_error, "could not deliver report with failed END evidence");
        }
    }
    let response = result?;
    daemon::write_response(io::stdout().lock(), &response)?;
    Ok(0)
}

pub(crate) struct DaemonConfig {
    pub socket: PathBuf,
    pub rotate_after: Option<u64>,
    pub rss_ceiling_mb: Option<u64>,
    pub request_deadline_secs: Option<std::num::NonZeroU64>,
    pub watch_stamp: Option<PathBuf>,
    pub persistent: bool,
    pub run_id: Option<String>,
    pub log_path: Option<PathBuf>,
    /// Concurrent GHC worker slots (`daemon::DEFAULT_WORKER_COUNT` when
    /// unset). Only `--persistent` runs more than one; see that constant's
    /// doc comment.
    pub workers: Option<usize>,
    pub allowances: crate::CompilerJobAllowances,
}

fn parse_daemon(args: &[OsString]) -> Result<DaemonConfig, FrontendError> {
    let mut socket = None;
    let mut rotate_after = None;
    let mut rss_ceiling_mb = None;
    let mut request_deadline_secs = None;
    let mut watch_stamp = None;
    let mut persistent = false;
    let mut run_id = None;
    let mut log_path = None;
    let mut workers = None;
    let mut allowances = crate::CompilerJobAllowances::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let option = arg
            .to_str()
            .ok_or_else(|| FrontendError::Usage("daemon options must be UTF-8".to_owned()))?;
        match option {
            "--socket" => socket = Some(PathBuf::from(next(&mut args, option)?)),
            "--rotate-after" => rotate_after = Some(number(&mut args, option)?),
            "--rss-ceiling-mb" => rss_ceiling_mb = Some(number(&mut args, option)?),
            "--request-deadline-secs" => {
                request_deadline_secs = Some(
                    std::num::NonZeroU64::new(number(&mut args, option)?).ok_or_else(|| {
                        FrontendError::Usage(format!("{option} requires a positive duration"))
                    })?,
                );
            }
            "--watch-stamp" => watch_stamp = Some(PathBuf::from(next(&mut args, option)?)),
            "--persistent" => persistent = true,
            "--run-id" => {
                run_id = Some(
                    next(&mut args, option)?
                        .to_str()
                        .ok_or_else(|| FrontendError::Usage("--run-id must be UTF-8".to_owned()))?
                        .to_owned(),
                )
            }
            "--log-path" => log_path = Some(PathBuf::from(next(&mut args, option)?)),
            "--workers" if workers.is_none() => {
                workers = Some(positive_size(number(&mut args, option)?, option)?.get());
            }
            _ => {
                let slot = job_slot(&mut allowances, option).ok_or_else(|| {
                    FrontendError::Usage(format!("unknown or repeated daemon option: {option}"))
                })?;
                *slot = Some(compiler_job_count(number(&mut args, option)?, option)?);
            }
        }
    }
    Ok(DaemonConfig {
        socket: socket.ok_or_else(|| FrontendError::Usage("--socket is required".to_owned()))?,
        rotate_after,
        rss_ceiling_mb,
        request_deadline_secs,
        watch_stamp,
        persistent,
        run_id,
        log_path,
        workers,
        allowances,
    })
}

fn next<'a>(
    args: &mut impl Iterator<Item = &'a OsString>,
    option: &str,
) -> Result<&'a OsStr, FrontendError> {
    args.next()
        .map(OsString::as_os_str)
        .ok_or_else(|| FrontendError::Usage(format!("{option} requires a value")))
}

fn compiler_job_count(count: u64, option: &str) -> Result<std::num::NonZeroU32, FrontendError> {
    u32::try_from(count)
        .ok()
        .and_then(std::num::NonZeroU32::new)
        .ok_or_else(|| {
            FrontendError::Usage(format!("{option} requires a positive 32-bit job count"))
        })
}

fn number<'a>(
    args: &mut impl Iterator<Item = &'a OsString>,
    option: &str,
) -> Result<u64, FrontendError> {
    next(args, option)?
        .to_str()
        .and_then(|raw| raw.parse().ok())
        .ok_or_else(|| FrontendError::Usage(format!("{option} requires an unsigned integer")))
}

fn exit_code(status: ExitStatus) -> u8 {
    status.code().unwrap_or(1).clamp(0, 255) as u8
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScratchCleanupPhase {
    Products,
    EmptyNamespace,
}

#[derive(Debug)]
pub struct ScratchCleanupFailure {
    pub path: PathBuf,
    pub phase: ScratchCleanupPhase,
    pub source: io::Error,
}

#[derive(Debug)]
pub enum FrontendError {
    DaemonSettlement(Vec<FrontendError>),
    OwnedService {
        service: Vec<String>,
        action: Result<u8, Box<FrontendError>>,
        settlement: Vec<FrontendError>,
        publication: Vec<io::Error>,
    },
    Usage(String),
    ScratchCleanup {
        status: crate::CompilerProcessExit,
        failures: Vec<ScratchCleanupFailure>,
    },
    WorkerWait(io::Error),
    UnstartedWorker {
        primary: Box<FrontendError>,
        failures: Vec<ScratchCleanupFailure>,
        retained: crate::daemon::RetainedCompilerScratch,
    },
    WorkerBoot {
        primary: io::Error,
        status: crate::CompilerProcessExit,
        termination: Result<(), crate::endpoint::CompilerIoCause>,
        failures: Vec<ScratchCleanupFailure>,
        retained: Option<crate::daemon::RetainedCompilerScratch>,
    },
    UnconfirmedWorkers {
        retained: crate::daemon::RetainedDaemonWorkers,
        prior: Option<Box<FrontendError>>,
    },
    WorkerClose {
        status: crate::CompilerProcessExit,
        scratch: Vec<ScratchCleanupFailure>,
    },
    WorkerProtocol(crate::request::ProtocolError),
    /// The resolved worker binary's `--print-worker-request-flag` output
    /// (`None` if it doesn't understand the probe or exited nonzero) doesn't
    /// match [`WORKER_REQUEST_FLAG`]. Checked once per resolved worker binary
    /// in [`PreparedWorker::prepare`], before any real request is sent.
    WorkerVersionMismatch {
        path: PathBuf,
        worker_flag: Option<String>,
    },
    /// The accepted caller disconnected, so the daemon retired its pinned worker.
    /// The request remains indeterminate and must not be replayed.
    WorkerClientDisconnected,
    Io(io::Error),
    Daemon(String),
}

impl FrontendError {
    fn close_report(&self) -> Option<crate::endpoint::CompilerFrontendCloseReport> {
        use crate::endpoint::{
            CompilerFrontendCloseReport, CompilerIoCause, CompilerScratchFailure,
            CompilerScratchRetirement, CompilerWorkerRetirement,
        };
        let scratch_failures = |failures: &[ScratchCleanupFailure]| {
            CompilerScratchRetirement::Unconfirmed(
                failures
                    .iter()
                    .map(|failure| CompilerScratchFailure {
                        path: failure.path.clone(),
                        phase: failure.phase,
                        cause: CompilerIoCause::from(&failure.source),
                    })
                    .collect(),
            )
        };
        match self {
            Self::ScratchCleanup { status, failures } => Some(CompilerFrontendCloseReport {
                worker: CompilerWorkerRetirement::Reaped(*status),
                scratch: scratch_failures(failures),
            }),
            Self::WorkerClose { status, scratch } => Some(CompilerFrontendCloseReport {
                worker: CompilerWorkerRetirement::Reaped(*status),
                scratch: if scratch.is_empty() {
                    CompilerScratchRetirement::Confirmed
                } else {
                    scratch_failures(scratch)
                },
            }),
            Self::WorkerBoot {
                status, failures, ..
            } => Some(CompilerFrontendCloseReport {
                worker: CompilerWorkerRetirement::Reaped(*status),
                scratch: if failures.is_empty() {
                    CompilerScratchRetirement::Confirmed
                } else {
                    scratch_failures(failures)
                },
            }),
            Self::WorkerWait(cause) => Some(CompilerFrontendCloseReport {
                worker: CompilerWorkerRetirement::WaitUnconfirmed(CompilerIoCause::from(cause)),
                scratch: CompilerScratchRetirement::NotObserved,
            }),
            _ => None,
        }
    }
}

impl From<crate::request::CliError> for FrontendError {
    fn from(error: crate::request::CliError) -> Self {
        Self::Usage(error.to_string())
    }
}

impl From<crate::request::ProtocolError> for FrontendError {
    fn from(error: crate::request::ProtocolError) -> Self {
        Self::WorkerProtocol(error)
    }
}

impl std::fmt::Display for FrontendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message) | Self::Daemon(message) => f.write_str(message),
            Self::ScratchCleanup { status, failures } => write!(f, "compiler worker reaped with status {status}; scratch cleanup unconfirmed: {failures:?}"),
            Self::WorkerWait(error) => write!(f, "compiler worker wait unconfirmed: {error}"),
            Self::UnstartedWorker { primary, failures, retained } => write!(f,
                "compiler worker did not start: {primary}; scratch cleanup unconfirmed: {failures:?}; retained: {retained:?}"),
            Self::WorkerBoot { primary, status, termination, failures, retained } => write!(f,
                "compiler boot failed: {primary}; worker reaped with status {status}; termination: {termination:?}; scratch cleanup failures: {failures:?}; retained: {retained:?}"),
            Self::UnconfirmedWorkers { retained, prior } => write!(f,
                "compiler daemon retains unconfirmed worker retirement: {retained:?}; earlier: {prior:?}"),
            Self::WorkerClose { status, scratch } => write!(f, "compiler worker reaped with status {status}; scratch cleanup failures: {scratch:?}"),
            Self::WorkerClientDisconnected => {
                f.write_str("compiler worker retired after client disconnected")
            }
            Self::WorkerProtocol(error) => error.fmt(f),
            Self::WorkerVersionMismatch { path, worker_flag } => {
                let worker_version = worker_flag.as_deref().unwrap_or("an older protocol");
                write!(
                    f,
                    "compiler worker {} speaks {}, this frontend speaks {}: rebuild the worker (see bridge/haskell/CLAUDE.md)",
                    path.display(),
                    worker_version,
                    WORKER_REQUEST_FLAG,
                )
            }
            Self::OwnedService {action,settlement,publication,service}=>write!(f,"owned compiler action: {action:?}; service: {service:?}; settlement: {settlement:?}; publication: {publication:?}"),
            Self::DaemonSettlement(errors)=>write!(f,"compiler daemon independent failures: {errors:?}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FrontendError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());

    struct ServiceCarrier {
        stream: std::os::unix::net::UnixStream,
        // The daemon exits only after its last control frame is queued.
        _exit: std::process::ChildStdin,
    }

    impl ServiceCarrier {
        fn send(&mut self, message: crate::service::ServiceMessage) {
            crate::service::send(
                &mut self.stream,
                [1; 32],
                message,
                std::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .unwrap();
        }

        fn retire(mut self, failures: Vec<String>) {
            self.send(crate::service::ServiceMessage::Terminal {
                observation: crate::service::ServiceTerminal {
                    epoch: [2; 32],
                    workers_retired: true,
                    socket_retired: true,
                    failures,
                },
            });
        }
    }

    fn ready_service_owner(root: &Path, daemon_code: u8) -> (OwnedServiceRun, ServiceCarrier) {
        use crate::service::{
            AcquisitionObservation, Observation, ObservationStatus, ServiceMessage,
        };
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = crate::process::command(
            std::env::var_os("TIDEPOOL_TEST_BASH").expect("declared test Bash"),
        );
        command
            .stdin(Stdio::piped())
            .args(["-c", &format!("read -r _ || :; exit {daemon_code}")]);
        let mut daemon = crate::process::OwnedChild(command.spawn().unwrap());
        let (read, stream) = std::os::unix::net::UnixStream::pair().unwrap();
        let pump = crate::service::ServicePump::new(read, [1; 32], daemon.0.id(), root.to_owned())
            .unwrap();
        let identity = crate::CompilerIdentity::daemon([3; 32], [4; 32], [2; 32]);
        let mut carrier = ServiceCarrier {
            stream,
            _exit: daemon.0.stdin.take().unwrap(),
        };
        carrier.send(ServiceMessage::Boot { epoch: [2; 32] });
        carrier.send(ServiceMessage::Acquisition {
            outcome: AcquisitionObservation::NotConfigured,
        });
        carrier.send(ServiceMessage::Ready {
            endpoint: identity.to_hex(),
        });
        let mut report = crate::service::OwnedServiceReport::new(root.to_owned(), [1; 32], false);
        let mut workload_command =
            crate::process::command(std::env::var_os("TIDEPOOL_TEST_BASH").unwrap());
        let status = workload_command.args(["-c", "exit 0"]).status().unwrap();
        report.action = Observation::exited(ObservationStatus::Exited, status);
        report.daemon_pid = Some(daemon.0.id());
        report.daemon_reap = Observation::state(ObservationStatus::Pending);
        report.producer = Some(identity.producer_hex());
        report.endpoint = Some(identity.to_hex());
        report.socket_path = Some(root.join("compiler.sock"));
        std::fs::create_dir(root.join("cache")).unwrap();
        let mut owner = OwnedServiceRun {
            report,
            daemon: Some(daemon),
            workload: None,
            socket_directory: None,
            pump: Some(pump),
            configuration: None,
            publication: vec![],
            settlements: vec![],
            carrier_broken: false,
        };
        owner.poll();
        assert_eq!(
            owner.pump.as_ref().unwrap().endpoint(),
            owner.report.endpoint.as_deref()
        );
        (owner, carrier)
    }

    fn service_owner_fixture(
        root: &Path,
        daemon_code: u8,
        failures: Vec<String>,
    ) -> OwnedServiceRun {
        let (owner, carrier) = ready_service_owner(root, daemon_code);
        carrier.retire(failures);
        owner
    }

    #[test]
    fn owner_settles_terminal_queued_between_poll_and_daemon_exit_observation() {
        use crate::service::{Observation, ObservationStatus};
        for rebound in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (mut owner, carrier) = ready_service_owner(root.path(), 37);
            owner.report.action = Observation::state(ObservationStatus::Running);
            let path = owner.report.socket_path.as_ref().unwrap();
            drop(std::os::unix::net::UnixListener::bind(path).unwrap());
            std::fs::remove_file(path).unwrap();
            carrier.retire(vec!["worker replacement failed".into()]);
            assert_eq!(
                owner.daemon.as_mut().unwrap().0.wait().unwrap().code(),
                Some(37)
            );
            assert!(owner.report.service_terminal.is_none());
            let successor = rebound.then(|| std::os::unix::net::UnixListener::bind(path).unwrap());

            let action = Err(FrontendError::Daemon("service exited before STOP".into()));
            let FrontendError::OwnedService {
                action,
                settlement,
                service,
                ..
            } = owner.finish(action).unwrap_err()
            else {
                panic!("missing service failure");
            };
            assert!(action.is_err());
            assert!(service
                .iter()
                .any(|cause| cause == "worker replacement failed"));
            assert!(settlement.is_empty(), "{settlement:?}");
            let report = crate::read_owned_compiler_service_report(root.path()).unwrap();
            assert_eq!(
                report.retirement(),
                Some(crate::CompilerServiceRetirement::DaemonFailed)
            );
            assert!(root.path().join("cache").is_dir());
            if let Some(listener) = successor {
                listener.set_nonblocking(true).unwrap();
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    io::ErrorKind::WouldBlock,
                    "the retired epoch must never contact a replacement socket"
                );
            }
        }
    }

    #[test]
    fn owner_observes_retirement_independently_of_stop_acknowledgement() {
        use crate::service::ServiceMessage::StopRequested;
        use std::time::{Duration, Instant};

        #[derive(Clone, Copy)]
        enum Shutdown {
            FailedBeforeAck,
            AcceptedWithoutAck,
            AckWithoutTerminal,
        }
        use Shutdown::*;

        for shutdown in [FailedBeforeAck, AcceptedWithoutAck, AckWithoutTerminal] {
            let root = tempfile::tempdir().unwrap();
            let (owner, mut carrier) = ready_service_owner(root.path(), 0);
            let path = owner.report.socket_path.clone().unwrap();
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            listener.set_nonblocking(true).unwrap();
            let peer = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut connection = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::yield_now()
                        }
                        Err(e) => panic!("owner never requested STOP: {e}"),
                    }
                };
                let mut request = [0; 40];
                crate::process::read_exact_until(&mut connection, &mut request, deadline, || false)
                    .unwrap();
                assert_eq!(&request[8..], &[2; 32]);
                drop(listener);
                std::fs::remove_file(path).unwrap();
                match shutdown {
                    FailedBeforeAck => {
                        drop(connection);
                        carrier.retire(vec!["service failed".into()]);
                        None
                    }
                    AcceptedWithoutAck => {
                        carrier.send(StopRequested);
                        carrier.retire(vec![]);
                        // Keep the ack pending until the frontend observes the reap.
                        Some(connection)
                    }
                    AckWithoutTerminal => {
                        carrier.send(StopRequested);
                        connection.write_all(&[1]).unwrap();
                        None
                    }
                }
            });
            let outcome = owner.finish(Ok(0));
            drop(peer.join().unwrap());
            let report = crate::read_owned_compiler_service_report(root.path()).unwrap();
            match shutdown {
                FailedBeforeAck => {
                    let FrontendError::OwnedService {
                        action,
                        settlement,
                        service,
                        ..
                    } = outcome.unwrap_err()
                    else {
                        panic!("missing service failure");
                    };
                    assert_eq!(action.unwrap(), 0);
                    assert_eq!(service, ["service failed"]);
                    assert!(settlement.is_empty(), "{settlement:?}");
                    assert_eq!(
                        report.retirement(),
                        Some(crate::CompilerServiceRetirement::DaemonFailed)
                    );
                }
                AcceptedWithoutAck => {
                    assert_eq!(outcome.unwrap(), 0);
                    assert!(report.is_retired_successfully());
                }
                AckWithoutTerminal => {
                    assert!(outcome.is_err());
                    assert!(report.retirement().is_none());
                    assert!(root.path().join("cache").is_dir());
                }
            }
        }
    }

    #[test]
    fn invalid_lane_width_is_refused_before_preparation_or_socket_acquisition() {
        let root = tempfile::tempdir().unwrap();
        for flags in [
            &["--lanes", "2"][..],
            &["--persistent", "--lanes", "4294967295"][..],
        ] {
            let (read, write) = std::os::unix::net::UnixStream::pair().unwrap();
            let startup = std::sync::Arc::new(OwnedServiceStartup {
                directory: root.path().to_owned(),
                control: std::sync::Mutex::new(write),
                operation: [1; 32],
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
            });
            let socket = root.path().join("daemon/socket");
            let mut args = vec!["--socket".into(), socket.clone().into_os_string()];
            args.extend(flags.iter().map(OsString::from));
            let result = daemon::serve(&parse_daemon(&args).unwrap(), Some(startup), || {
                panic!("preparation started before lane admission");
            });
            assert!(matches!(result, Err(FrontendError::Usage(_))));
            assert!(!socket.parent().unwrap().exists());
            let mut pump = crate::service::ServicePump::new(
                read,
                [1; 32],
                std::process::id(),
                root.path().to_owned(),
            )
            .unwrap();
            pump.poll().unwrap();
            let terminal = pump.terminal().unwrap();
            assert!(terminal.workers_retired && terminal.socket_retired);
        }
    }

    #[test]
    fn daemon_preparation_failure_cannot_infer_retirement_from_empty_slots() {
        let root = tempfile::tempdir().unwrap();
        let (read, write) = std::os::unix::net::UnixStream::pair().unwrap();
        let startup = std::sync::Arc::new(OwnedServiceStartup {
            directory: root.path().to_owned(),
            control: std::sync::Mutex::new(write),
            operation: [1; 32],
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
        });
        let config = parse_daemon(&[
            "--socket".into(),
            root.path().join("compiler.sock").into_os_string(),
        ])
        .unwrap();
        let result = daemon::serve(&config, Some(startup), || {
            Err(FrontendError::Io(io::Error::other(
                "metadata child reap unconfirmed",
            )))
        });
        assert!(result.is_err());
        let mut pump = crate::service::ServicePump::new(
            read,
            [1; 32],
            std::process::id(),
            root.path().to_owned(),
        )
        .unwrap();
        pump.poll().unwrap();
        let terminal = pump.terminal().unwrap();
        assert!(
            !terminal.workers_retired,
            "failed preparation owns uncertainty before any slot exists"
        );
        assert!(
            terminal.socket_retired,
            "socket admission was never attempted"
        );
        assert!(terminal
            .failures
            .iter()
            .any(|failure| failure.contains("metadata child reap unconfirmed")));
    }

    #[test]
    fn owned_service_failure_survives_successful_workload_and_complete_retirement() {
        let root = tempfile::tempdir().unwrap();
        let owner = service_owner_fixture(root.path(), 37, vec!["worker scratch refused".into()]);
        let error = owner.finish(Ok(0)).unwrap_err();
        match error {
            FrontendError::OwnedService {
                action,
                service,
                settlement,
                publication,
            } => {
                assert_eq!(action.unwrap(), 0);
                assert!(service
                    .iter()
                    .any(|cause| cause.contains("worker scratch refused")));
                assert!(service.iter().any(|cause| cause.contains("37")));
                assert!(settlement.is_empty());
                assert!(publication.is_empty());
            }
            other => panic!("lost service failure: {other:?}"),
        }
        let report: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join(crate::service::REPORT)).unwrap(),
        )
        .unwrap();
        assert_eq!(report["action"]["exit_code"], 0);
        assert_eq!(report["daemon_reap"]["exit_code"], 37);
        assert_eq!(
            report["complete"], true,
            "settlement remains separate from daemon execution failure"
        );
    }
    #[test]
    fn owner_without_authenticated_epoch_never_stops_a_socket_occupant() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("foreign.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut owner = service_owner_fixture(root.path(), 0, vec![]);
        owner.pump = None;
        owner.report.socket_path = Some(socket);
        assert!(owner.finish(Ok(0)).is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
            "an unobserved service epoch cannot select an external STOP target"
        );
    }
    #[test]
    fn resident_defaults_share_one_process_within_observed_capacity() {
        for (cpus, workers, requested, expected) in [
            (0, 1, None, 1),
            (1, 1, None, 1),
            (2, 1, None, 2),
            (3, 1, None, 3),
            (64, 1, None, 4),
            (64, 2, None, 1),
            (64, 1, Some(1), 1),
            (64, 2, Some(8), 8),
            // Explicit widths survive to the daemon's admission check.
            (1, 1, Some(6), 6),
        ] {
            let args = crate::owned_daemon_serve_arguments(
                Path::new("/tmp/owner"),
                Path::new("/tmp/owner.sock"),
                Path::new("/tmp/owner.log"),
                "resident",
                workers,
                Some(8192),
                crate::CompilerJobAllowances {
                    lanes: requested.and_then(std::num::NonZeroU32::new),
                    ..Default::default()
                },
            );
            let invocation = parse_resident_invocation(&args[1..], cpus).unwrap();
            let OwnedAction::Serve {
                socket,
                log,
                run_id,
                rss_ceiling_mb,
            } = invocation.action
            else {
                panic!("expected service")
            };
            let daemon = crate::persistent_daemon_arguments(
                &socket,
                &log,
                &run_id,
                invocation.workers,
                rss_ceiling_mb,
                invocation.allowances,
            );
            let config = parse_daemon(&daemon[1..]).unwrap();
            assert_eq!(config.workers, Some(workers));
            assert_eq!(config.rss_ceiling_mb, Some(8192));
            assert_eq!(
                config.allowances.lane_count(),
                expected,
                "cpus {cpus} workers {workers} requested {requested:?}"
            );
            assert_eq!(config.allowances.foreground_limit(), 2);
            assert_eq!(config.allowances.preparation_limit(), 4);
        }
    }

    #[test]
    fn owned_persistent_socket_refuses_oversize_before_issuing_owner() {
        let directory = tempfile::tempdir().unwrap();
        let owner = directory.path().join("owner");
        let socket = PathBuf::from(format!("/tmp/{}", "socket".repeat(32)));
        let arguments = crate::owned_daemon_serve_arguments(
            &owner,
            &socket,
            &directory.path().join("compiler.log"),
            "oversize",
            1,
            None,
            Default::default(),
        );
        assert!(matches!(
            owned_daemon_serve(&arguments[1..]),
            Err(FrontendError::Io(_))
        ));
        assert!(
            !owner.exists(),
            "invalid socket cannot issue an owner or acquire roots"
        );
    }
    #[test]
    fn owned_service_attempts_independent_cleanup_and_report_publication() {
        let root = tempfile::tempdir().unwrap();
        let mut owner = service_owner_fixture(root.path(), 0, vec![]);
        owner.socket_directory = Some(OwnedSocketDirectory(
            root.path().join("missing-socket-owner"),
        ));
        std::fs::remove_dir(root.path().join("cache")).unwrap();
        std::fs::write(root.path().join("cache"), b"retained artifact").unwrap();
        std::fs::create_dir(root.path().join(crate::service::REPORT)).unwrap();
        match owner.finish(Ok(0)).unwrap_err() {
            FrontendError::OwnedService {
                action,
                settlement,
                publication,
                ..
            } => {
                assert_eq!(action.unwrap(), 0);
                assert_eq!(
                    settlement.len(),
                    2,
                    "independent socket and artifact cleanup both attempted"
                );
                assert_eq!(
                    publication.len(),
                    2,
                    "publication failures cannot bypass retirement"
                );
            }
            other => panic!("lost independent settlement: {other:?}"),
        }
    }

    #[test]
    fn daemon_rejects_unaccepted_requests_when_it_exits_on_an_error() {
        use std::time::{Duration, Instant};

        let dir = std::env::temp_dir().join(format!("tp-exit-reject-{}", std::process::id()));
        // best-effort: test cleanup of a temp path from a prior run.
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        let selection = std::env::current_exe().unwrap();
        let prepared = PreparedWorker {
            file: File::open(&selection).unwrap(),
            bytes: std::fs::read(&selection).unwrap(),
            selection,
            ghc_libdir: "unused".into(),
            service_source: None,
        };
        let config = DaemonConfig {
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: Some(stamp.clone()),
            persistent: false,
            run_id: None,
            log_path: None,
            workers: None,
            allowances: crate::CompilerJobAllowances::default(),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = crate::daemon::preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon to become ready"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        // An unreadable stamp makes the acceptance fence itself fail.
        std::fs::remove_file(&stamp).unwrap();
        std::fs::create_dir(&stamp).unwrap();
        let clients: Vec<_> = (0..3)
            .map(|_| {
                let socket = socket.clone();
                let dir = dir.clone();
                let epoch = binding.epoch;
                std::thread::spawn(move || {
                    crate::daemon::execute(
                        &socket,
                        &epoch,
                        &dir,
                        &ExtractRequest::from_cli(&["Expr.hs".into()]).unwrap(),
                    )
                })
            })
            .collect();
        for client in clients {
            let error = client.join().unwrap().unwrap_err();
            assert!(
                error.is_not_accepted(),
                "a request the daemon never accepted must prove it: {error}"
            );
        }
        assert!(server.join().unwrap().is_err());
        assert!(!socket.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn persistent_daemon_recovers_worker_crashes_without_replaying_requests() {
        use std::time::{Duration, Instant};

        let dir = std::env::temp_dir().join(format!("tp-crash-worker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("daemon.sock");
        let stamp = dir.join("stamp");
        std::fs::write(&stamp, b"boot").unwrap();
        // The test executable exits on the worker-only argument. It cannot
        // emit a valid response; every accepted request exercises child failure.
        let selection = std::env::current_exe().unwrap();
        let prepared = PreparedWorker {
            file: File::open(&selection).unwrap(),
            bytes: std::fs::read(&selection).unwrap(),
            selection,
            ghc_libdir: "unused".into(),
            service_source: None,
        };
        let config = DaemonConfig {
            socket: socket.clone(),
            rotate_after: None,
            rss_ceiling_mb: None,
            request_deadline_secs: None,
            watch_stamp: Some(stamp.clone()),
            persistent: true,
            run_id: None,
            log_path: None,
            workers: Some(1),
            allowances: crate::CompilerJobAllowances::default(),
        };
        let server =
            std::thread::spawn(move || crate::daemon::serve(&config, None, || Ok(prepared)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let binding = loop {
            if let Ok(binding) = crate::daemon::preflight(&socket) {
                break binding;
            }
            assert!(Instant::now() < deadline, "daemon did not become ready");
            #[allow(
                clippy::disallowed_methods,
                reason = "test: sync polling loop waiting for the daemon to become ready"
            )]
            std::thread::sleep(Duration::from_millis(10));
        };
        for _ in 0..2 {
            let error = crate::daemon::execute(
                &socket,
                &binding.epoch,
                &dir,
                &ExtractRequest::from_cli(&["Expr.hs".into()]).unwrap(),
            )
            .unwrap_err();
            assert!(error.was_accepted());
            assert!(!error.is_not_accepted());
            let next = crate::daemon::preflight(&socket).unwrap();
            assert_eq!(next.epoch, binding.epoch);
        }
        std::fs::write(&stamp, b"changed").unwrap();
        assert!(crate::daemon::preflight(&socket).is_err());
        // The replacement uses the same deliberately broken executable. Its
        // nonzero exit must survive final slot settlement too.
        assert!(matches!(
            server.join().unwrap(),
            Err(FrontendError::DaemonSettlement(errors)) if matches!(
                errors.as_slice(), [FrontendError::WorkerClose { status, .. }] if !status.success()
            )
        ));
        assert!(!socket.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn relocation_resolves_worker_from_original_frontend() {
        let _env = ENV.lock().unwrap();
        let previous = std::env::var_os(WORKER_ENV);
        std::env::remove_var(WORKER_ENV);
        assert_eq!(
            worker_for_frontend(std::path::Path::new("/selected/bin/tidepool-extract")),
            PathBuf::from("/selected/bin/tidepool-extract-bin")
        );
        std::env::set_var(WORKER_ENV, "/explicit/worker");
        assert_eq!(
            worker_for_frontend(std::path::Path::new("/selected/bin/tidepool-extract")),
            PathBuf::from("/explicit/worker")
        );
        match previous {
            Some(value) => std::env::set_var(WORKER_ENV, value),
            None => std::env::remove_var(WORKER_ENV),
        }
    }

    #[test]
    fn owned_compiler_requires_an_explicit_child_command() {
        assert!(matches!(
            owned_daemon_run(&[]),
            Err(FrontendError::Usage(_))
        ));
        assert!(matches!(
            owned_daemon_run(&["/tmp/fresh".into(), "--other".into(), "test".into()]),
            Err(FrontendError::Usage(_))
        ));
    }

    #[test]
    fn owned_compiler_workers_flow_to_existing_admission_command() {
        for (options, expected, rotation) in [
            (vec![], 1, None),
            (vec!["--workers", "1"], 1, None),
            (vec!["--workers", "2", "--rotate-after", "3"], 2, Some(3)),
        ] {
            let mut args = vec![OsString::from("/tmp/owned")];
            args.extend(options.into_iter().map(OsString::from));
            args.extend(["--", "/selected/child", "--child-option"].map(OsString::from));
            let invocation = parse_owned_invocation(&args).unwrap();
            assert_eq!(
                invocation.rotate_after.map(std::num::NonZeroUsize::get),
                rotation
            );
            assert_eq!(invocation.root, OsStr::new("/tmp/owned"));
            let OwnedAction::Workload {
                program,
                child_args,
            } = invocation.action
            else {
                panic!("expected workload")
            };
            assert_eq!(program, OsStr::new("/selected/child"));
            assert_eq!(child_args, &[OsString::from("--child-option")]);
            let arguments = crate::persistent_daemon_arguments(
                Path::new("/tmp/owned.sock"),
                Path::new("/tmp/compiler.jsonl"),
                "isolated-qualification",
                invocation.workers,
                Some(crate::SESSION_WORKER_RSS_CEILING_MB),
                crate::CompilerJobAllowances::default(),
            );
            let config = parse_daemon(&arguments[1..]).unwrap();
            assert_eq!(config.workers, Some(expected));
            assert!(config.persistent);
            assert_eq!(
                config.rss_ceiling_mb,
                Some(crate::SESSION_WORKER_RSS_CEILING_MB)
            );
        }
        for options in [
            vec!["--rotate-after", "0", "--", "child"],
            vec!["--rotate-after", "1", "--rotate-after", "2", "--", "child"],
            vec!["--workers", "0", "--", "child"],
            vec!["--workers", "-1", "--", "child"],
            vec!["--workers", "18446744073709551616", "--", "child"],
            vec!["--workers", "invalid", "--", "child"],
            vec!["--workers"],
            vec!["--workers", "2", "--"],
            vec!["--workers", "2", "--workers", "2", "--", "child"],
        ] {
            let mut args = vec![OsString::from("/tmp/owned")];
            args.extend(options.into_iter().map(OsString::from));
            assert!(parse_owned_invocation(&args).is_err(), "{args:?}");
        }
    }

    fn owned_invocation_property_config() -> proptest::test_runner::Config {
        let mut config = proptest::test_runner::Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(
                proptest::test_runner::FileFailurePersistence::Direct(path),
            ));
        }
        config
    }

    proptest::proptest! {
        #![proptest_config(owned_invocation_property_config())]
        #[test]
        fn owned_compiler_allowances_refuse_values_outside_daemon_domain(
            count in (u64::from(u32::MAX) + 1)..=u64::MAX,
            foreground in proptest::prelude::any::<bool>(),
        ) {
            let flag = if foreground { "--foreground-jobs" } else { "--preparation-jobs" };
            let args = [OsString::from("/tmp/owned"), OsString::from(flag), count.to_string().into(),
                OsString::from("--"), OsString::from("child")];
            proptest::prop_assert!(parse_owned_invocation(&args).is_err());
        }

        #[test]
        fn owned_compiler_allowances_roundtrip_independently_of_worker_count(
            workers in 1_usize..8,
            lanes in 1_u32..9,
            foreground in 1_u32..=u32::MAX,
            preparation in 1_u32..=u32::MAX,
            reverse in proptest::prelude::any::<bool>(),
        ) {
            let mut options = vec![
                [OsString::from("--workers"), workers.to_string().into()],
                [OsString::from("--lanes"), lanes.to_string().into()],
                [OsString::from("--foreground-jobs"), foreground.to_string().into()],
                [OsString::from("--preparation-jobs"), preparation.to_string().into()],
            ];
            if reverse { options.reverse(); }
            let mut args = vec![OsString::from("/tmp/owned")];
            args.extend(options.into_iter().flatten());
            args.extend(["--", "child", "--foreground-jobs", "child-owned"].map(OsString::from));
            let invocation = parse_owned_invocation(&args).unwrap();
            let arguments = crate::persistent_daemon_arguments(
                Path::new("/tmp/owned.sock"), Path::new("/tmp/compiler.jsonl"), "case",
                invocation.workers, Some(crate::SESSION_WORKER_RSS_CEILING_MB), invocation.allowances,
            );
            let config = parse_daemon(&arguments[1..]).unwrap();
            proptest::prop_assert_eq!(config.workers, Some(workers));
            proptest::prop_assert_eq!(config.allowances.lanes, std::num::NonZeroU32::new(lanes));
            proptest::prop_assert_eq!(config.allowances.foreground, std::num::NonZeroU32::new(foreground));
            proptest::prop_assert_eq!(config.allowances.preparation, std::num::NonZeroU32::new(preparation));
            let OwnedAction::Workload { child_args, .. } = invocation.action else { panic!("expected workload") };
            proptest::prop_assert_eq!(child_args, &[OsString::from("--foreground-jobs"), OsString::from("child-owned")]);
        }
    }

    #[test]
    fn daemon_and_workload_reject_ambiguous_shared_capacity() {
        for flag in [
            "--lanes",
            "--foreground-jobs",
            "--preparation-jobs",
            "--workers",
        ] {
            for duplicate in ["2", "3"] {
                let daemon =
                    ["--socket", "/tmp/owner.sock", flag, "2", flag, duplicate].map(OsString::from);
                let workload =
                    ["/tmp/owner", flag, "2", flag, duplicate, "--", "child"].map(OsString::from);
                assert!(
                    parse_daemon(&daemon).is_err(),
                    "{flag} repeated with {duplicate}"
                );
                assert!(parse_owned_invocation(&workload).is_err());
            }
        }
    }

    #[test]
    fn owned_compiler_allowances_refuse_invalid_or_duplicate_options() {
        for flag in ["--foreground-jobs", "--preparation-jobs", "--lanes"] {
            for value in ["0", "-1", "invalid", "4294967296", "18446744073709551616"] {
                assert!(parse_owned_invocation(
                    &["/tmp/owned", flag, value, "--", "child"].map(OsString::from)
                )
                .is_err());
            }
            assert!(parse_owned_invocation(
                &["/tmp/owned", flag, "2", flag, "8", "--", "child"].map(OsString::from)
            )
            .is_err());
            assert!(parse_owned_invocation(&["/tmp/owned", flag].map(OsString::from)).is_err());
        }
        let args = ["/tmp/owned", "--", "child"].map(OsString::from);
        assert_eq!(
            parse_owned_invocation(&args).unwrap().allowances,
            crate::CompilerJobAllowances::default()
        );
    }

    #[test]
    fn owned_compiler_allowance_boundaries_preserve_worker_domain() {
        for flag in ["--foreground-jobs", "--preparation-jobs"] {
            let args = ["/tmp/owned", flag, "4294967295", "--", "child"].map(OsString::from);
            let invocation = parse_owned_invocation(&args).unwrap();
            let selected = if flag == "--foreground-jobs" {
                invocation.allowances.foreground
            } else {
                invocation.allowances.preparation
            };
            assert_eq!(selected.unwrap().get(), u32::MAX);
        }
        if usize::BITS > 32 {
            let args = ["/tmp/owned", "--workers", "4294967296", "--", "child"].map(OsString::from);
            assert_eq!(
                parse_owned_invocation(&args).unwrap().workers as u64,
                1_u64 << 32
            );
        }
    }

    #[test]
    fn owned_compiler_timing_controls_daemon_and_child_commands() {
        let daemon_arguments = crate::persistent_daemon_arguments(
            Path::new("/tmp/owned.sock"),
            Path::new("/tmp/compiler.jsonl"),
            "isolated-qualification",
            1,
            Some(crate::SESSION_WORKER_RSS_CEILING_MB),
            crate::CompilerJobAllowances::default(),
        );
        for (timing, expected) in [
            (None, "0"),
            (Some(OsStr::new("0")), "0"),
            (Some(OsStr::new("1")), "1"),
        ] {
            let profile =
                crate::CompilerTraceProfile::select(None, timing.and_then(OsStr::to_str)).unwrap();
            let mut daemon = owned_timing_command("/selected/frontend", profile);
            daemon.args(&daemon_arguments);
            let mut child = owned_timing_command("/selected/libtest", profile);
            child.args(["--exact", "selected_case"]);
            for command in [&daemon, &child] {
                assert_eq!(
                    command
                        .get_envs()
                        .find(|(key, _)| *key == OsStr::new("TIDEPOOL_TIMING"))
                        .and_then(|(_, value)| value),
                    Some(OsStr::new(expected))
                );
            }
            assert_eq!(
                daemon.get_args().collect::<Vec<_>>(),
                daemon_arguments
                    .iter()
                    .map(OsString::as_os_str)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                child.get_args().collect::<Vec<_>>(),
                [OsStr::new("--exact"), OsStr::new("selected_case")]
            );
            let configuration = parse_daemon(&daemon_arguments[1..]).unwrap();
            assert!(configuration.persistent);
            assert_eq!(configuration.workers, Some(1));
            assert_eq!(
                configuration.rss_ceiling_mb,
                Some(crate::SESSION_WORKER_RSS_CEILING_MB)
            );
        }
    }

    #[test]
    fn shared_persistent_command_keeps_production_worker_limits() {
        let arguments = crate::persistent_daemon_arguments(
            Path::new("/tmp/owned.sock"),
            Path::new("/tmp/compiler.jsonl"),
            "case",
            1,
            Some(7168),
            crate::CompilerJobAllowances::default(),
        );
        let configuration = parse_daemon(&arguments[1..]).unwrap();
        assert!(configuration.persistent);
        assert_eq!(configuration.workers, Some(1));
        assert_eq!(configuration.rss_ceiling_mb, Some(7168));
    }

    #[test]
    fn persistent_daemon_command_forwards_only_an_explicit_foreground_job_limit() {
        for (jobs, expected, expected_width) in
            [(None, None, 2), (std::num::NonZeroU32::new(8), Some(8), 8)]
        {
            let arguments = crate::persistent_daemon_arguments(
                Path::new("/tmp/owned.sock"),
                Path::new("/tmp/compiler.jsonl"),
                "case",
                2,
                Some(10 * 1024),
                crate::CompilerJobAllowances {
                    lanes: None,
                    foreground: jobs,
                    preparation: None,
                },
            );
            let configuration = parse_daemon(&arguments[1..]).unwrap();
            assert_eq!(
                configuration
                    .allowances
                    .foreground
                    .map(std::num::NonZeroU32::get),
                expected
            );
            assert_eq!(configuration.allowances.foreground_limit(), expected_width);
            assert_eq!(configuration.workers, Some(2));
            assert_eq!(configuration.rss_ceiling_mb, Some(10 * 1024));
        }
    }

    #[test]
    fn daemon_frame_deadline_must_allow_control_commands() {
        let deadline = |seconds: &str| {
            parse_daemon(&[
                "--socket".into(),
                "/tmp/compiler.sock".into(),
                "--request-deadline-secs".into(),
                seconds.into(),
            ])
        };
        assert!(matches!(deadline("0"), Err(FrontendError::Usage(_))));
        assert!(deadline("1").is_ok());
    }

    #[test]
    fn compiler_job_limits_are_explicit_positive_allowances() {
        for count in [2, 4, 8, 16] {
            let config = parse_daemon(&[
                "--socket".into(),
                "/tmp/compiler.sock".into(),
                "--foreground-jobs".into(),
                count.to_string().into(),
                "--preparation-jobs".into(),
                count.to_string().into(),
            ])
            .unwrap();
            assert_eq!(
                config.allowances.foreground,
                std::num::NonZeroU32::new(count)
            );
            assert_eq!(
                config.allowances.preparation,
                std::num::NonZeroU32::new(count)
            );
        }
        assert!(parse_daemon(&[
            "--socket".into(),
            "/tmp/compiler.sock".into(),
            "--foreground-jobs".into(),
            "0".into()
        ])
        .is_err());
        assert!(parse_daemon(&[
            "--socket".into(),
            "/tmp/compiler.sock".into(),
            "--preparation-jobs".into(),
            "0".into()
        ])
        .is_err());
    }

    #[test]
    fn no_arguments_are_the_exact_usage_error() {
        assert!(matches!(run(Vec::new()), Err(FrontendError::Usage(message)) if message == USAGE));
    }

    #[test]
    fn typed_worker_request_must_be_the_complete_argv() {
        let valid = ExtractRequest::from_cli(&["Expr.hs".into()])
            .unwrap()
            .worker_argv();
        assert_eq!(cli_request(&valid).unwrap().worker_argv(), valid);
        assert!(cli_request(&[
            "Expr.hs".into(),
            WORKER_REQUEST_FLAG.into(),
            "payload".into()
        ])
        .is_err());
    }

    #[test]
    fn typed_worker_payload_must_decode() {
        assert!(cli_request(&[
            WORKER_REQUEST_FLAG.into(),
            "54505245513031320100000009".into(),
        ])
        .is_err());
    }

    #[test]
    fn persistent_daemon_is_an_explicit_lifecycle_mode() {
        let config = parse_daemon(&[
            "--socket".into(),
            "/tmp/compiler.sock".into(),
            "--persistent".into(),
            "--run-id".into(),
            "run-1".into(),
            "--log-path".into(),
            "/tmp/run-1-compiler.log".into(),
        ])
        .unwrap();
        assert!(config.persistent);
        assert_eq!(config.run_id.as_deref(), Some("run-1"));
        assert_eq!(
            config.log_path.as_deref(),
            Some(std::path::Path::new("/tmp/run-1-compiler.log"))
        );

        let rotating = parse_daemon(&[
            "--socket".into(),
            "/tmp/compiler.sock".into(),
            "--rotate-after".into(),
            "1".into(),
        ])
        .unwrap();
        assert!(!rotating.persistent);
    }

    /// Compile a tiny ELF fake worker (rustc, matching the style of
    /// `daemon.rs`'s hung-worker fixture) that answers this frontend's own
    /// `--print-worker-request-flag` probe correctly and otherwise prints
    /// `label` when `TIDEPOOL_PREPARED_WORKER_CHILD` is set. Compiled rather
    /// than a shebang script: `PreparedWorker::command` execs the selected
    /// binary via `/proc/self/fd/N`, which only resolves for a real ELF.
    fn compile_fake_worker(source_path: &std::path::Path, bin_path: &std::path::Path, label: &str) {
        std::fs::write(
            source_path,
            format!(
                r#"
fn main() {{
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(path) = std::env::var_os("TIDEPOOL_TEST_WORKER_LAUNCHES") {{
        use std::io::Write;
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        writeln!(out, "{{}}|{{}}|{{}}|{{}}",
            std::env::var("TIDEPOOL_TEST_TRACE_PROFILE").unwrap_or_default(),
            std::env::var("TIDEPOOL_TIMING").unwrap_or_default(),
            std::env::var("TIDEPOOL_TIMING_SUMMARY").unwrap_or_default(),
            std::env::var("TIDEPOOL_LOG").unwrap_or_default()).unwrap();
    }}
    if args == ["{probe}"] {{
        print!("{flag}");
        return;
    }}
    if std::env::var_os("TIDEPOOL_PREPARED_WORKER_CHILD").is_some() {{
        print!("{label}");
    }}
}}
"#,
                probe = PRINT_WORKER_REQUEST_FLAG,
                flag = WORKER_REQUEST_FLAG,
                label = label,
            ),
        )
        .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = std::process::Command::new("rustc")
            .arg(source_path)
            .arg("-o")
            .arg(bin_path)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");
    }

    #[test]
    fn direct_cli_applies_capture_before_worker_launch_and_refuses_invalid_profile() {
        let _env = ENV.lock().unwrap();
        struct Restore(Vec<(&'static str, Option<OsString>)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(value) => std::env::set_var(name, value),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let names = [
            WORKER_ENV,
            "TIDEPOOL_GHC_LIBDIR",
            "TIDEPOOL_BUILD_PRODUCTS_DIR",
            "TIDEPOOL_TEST_WORKER_LAUNCHES",
            "TIDEPOOL_TEST_TRACE_PROFILE",
            "TIDEPOOL_TIMING",
            "TIDEPOOL_TIMING_SUMMARY",
            "TIDEPOOL_LOG",
        ];
        let _restore = Restore(
            names
                .into_iter()
                .map(|name| (name, std::env::var_os(name)))
                .collect(),
        );
        let dir = tempfile::tempdir().unwrap();
        let worker = dir.path().join("worker");
        compile_fake_worker(&dir.path().join("worker.rs"), &worker, "capture");
        let launches = dir.path().join("launches");
        let source = dir.path().join("Input.hs");
        std::fs::write(&source, "module Input where\nanswer = 42\n").unwrap();
        std::env::set_var(WORKER_ENV, &worker);
        std::env::set_var("TIDEPOOL_GHC_LIBDIR", dir.path());
        std::env::set_var("TIDEPOOL_BUILD_PRODUCTS_DIR", dir.path().join("products"));
        std::env::set_var("TIDEPOOL_TEST_WORKER_LAUNCHES", &launches);
        for (profile, timing, log, expected) in [
            (None, None, None, "minimal|0|1|off"),
            (Some("minimal"), Some("1"), None, "minimal|0|1|off"),
            (Some("full"), Some("0"), None, "full|1|1|debug"),
            (None, Some("1"), None, "full|1|1|debug"),
            (Some("minimal"), None, Some("trace"), "minimal|0|1|trace"),
            (Some("full"), None, Some("trace"), "full|1|1|trace"),
        ] {
            match profile {
                Some(value) => std::env::set_var("TIDEPOOL_TEST_TRACE_PROFILE", value),
                None => std::env::remove_var("TIDEPOOL_TEST_TRACE_PROFILE"),
            }
            match timing {
                Some(value) => std::env::set_var("TIDEPOOL_TIMING", value),
                None => std::env::remove_var("TIDEPOOL_TIMING"),
            }
            match log {
                Some(value) => std::env::set_var("TIDEPOOL_LOG", value),
                None => std::env::remove_var("TIDEPOOL_LOG"),
            }
            std::env::set_var("TIDEPOOL_TIMING_SUMMARY", "0");
            assert_eq!(run(vec![source.clone().into_os_string()]).unwrap(), 0);
            let observed = std::fs::read_to_string(&launches).unwrap();
            assert_eq!(observed.lines().last(), Some(expected));
            std::fs::remove_file(&launches).unwrap();
        }
        std::env::set_var("TIDEPOOL_TEST_TRACE_PROFILE", "unknown");
        assert!(matches!(
            run(vec![source.into_os_string()]),
            Err(FrontendError::Daemon(_))
        ));
        assert!(
            !launches.exists(),
            "invalid capture must refuse before the worker protocol probe or launch"
        );
    }

    #[test]
    fn prepared_worker_identity_and_execution_survive_path_replacement() {
        let _env = ENV.lock().unwrap();
        let dir =
            std::env::temp_dir().join(format!("tidepool-prepared-worker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let worker = dir.join("worker");
        let replacement = dir.join("replacement");
        compile_fake_worker(&dir.join("worker.rs"), &worker, "old-worker");
        std::env::set_var(WORKER_ENV, &worker);
        std::env::set_var("TIDEPOOL_GHC_LIBDIR", "/ghc/lib-a");

        let prepared = PreparedWorker::prepare().unwrap();
        let old_identity = prepared.producer_identity().unwrap();
        let old_worker_identity = prepared.consumed_worker_identity();
        let command = prepared.command().unwrap();
        let configured_producer = command
            .get_envs()
            .find(|(name, _)| *name == OsStr::new("TIDEPOOL_COMPILER_PRODUCER"))
            .and_then(|(_, value)| value);
        let expected_producer = crate::endpoint::hex(&old_identity);
        assert_eq!(configured_producer, Some(OsStr::new(&expected_producer)));
        let manifest_path = dir.join("compiler-deployment.json");
        write_compiler_deployment_manifest(&manifest_path).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        assert_eq!(manifest["schema"], 2);
        assert_eq!(
            manifest["package_source"],
            serde_json::json!({"kind":"observation-only"})
        );
        assert_eq!(
            manifest["producer_identity"],
            serde_json::to_value(old_identity).unwrap()
        );
        assert_eq!(
            manifest["consumed_worker_identity"],
            serde_json::to_value(old_worker_identity).unwrap()
        );
        assert_eq!(
            manifest["frontend_path"],
            std::fs::canonicalize(std::env::current_exe().unwrap())
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        assert_eq!(manifest["worker_path"], worker.to_string_lossy().as_ref());
        assert_eq!(manifest["ghc_libdir"], "/ghc/lib-a");

        let alias = dir.join("worker-alias");
        std::os::unix::fs::symlink(&worker, &alias).unwrap();
        let mut relative_alias: PathBuf = std::env::current_dir()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|_| "..")
            .collect();
        relative_alias.push(alias.strip_prefix("/").unwrap());
        std::env::set_var(WORKER_ENV, relative_alias);
        let aliased = PreparedWorker::prepare().unwrap();
        std::fs::remove_file(&alias).unwrap();
        assert_eq!(aliased.selection(), prepared.selection());
        assert_eq!(aliased.producer_identity().unwrap(), old_identity);
        let aliased_manifest: serde_json::Value =
            serde_json::from_str(&aliased.deployment_manifest().unwrap()).unwrap();
        assert_eq!(aliased_manifest["worker_path"], manifest["worker_path"]);

        let retained_path = dir.join("run-worker");
        std::fs::copy(&worker, &retained_path).unwrap();
        std::env::set_var(WORKER_ENV, &retained_path);
        let retained = PreparedWorker::prepare().unwrap();
        assert_eq!(retained.producer_identity().unwrap(), old_identity);
        assert_eq!(retained.consumed_worker_identity(), old_worker_identity);
        let retained_manifest: serde_json::Value =
            serde_json::from_str(&retained.deployment_manifest().unwrap()).unwrap();
        assert_ne!(retained_manifest["worker_path"], manifest["worker_path"]);
        assert_eq!(
            retained_manifest["producer_identity"],
            manifest["producer_identity"]
        );
        let output = retained
            .command()
            .unwrap()
            .env("TIDEPOOL_PREPARED_WORKER_CHILD", "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"old-worker");
        std::env::set_var(WORKER_ENV, &worker);

        compile_fake_worker(&dir.join("replacement.rs"), &replacement, "new-worker");
        std::fs::rename(&replacement, &worker).unwrap();
        assert_eq!(
            prepared.producer_identity().unwrap(),
            old_identity,
            "a boot-bound worker must retain immutable identity after path replacement"
        );
        assert_eq!(
            prepared.consumed_worker_identity(),
            old_worker_identity,
            "a boot-bound worker must retain its exact consumed digest after path replacement"
        );

        let output = prepared
            .command()
            .unwrap()
            .env("TIDEPOOL_PREPARED_WORKER_CHILD", "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("old-worker"));

        let replacement_worker = PreparedWorker::prepare().unwrap();
        let new_identity = replacement_worker.producer_identity().unwrap();
        assert_ne!(old_identity, new_identity);
        assert_ne!(
            old_worker_identity,
            replacement_worker.consumed_worker_identity()
        );

        std::env::set_var("TIDEPOOL_GHC_LIBDIR", "/ghc/lib-b");
        let ghc_identity = PreparedWorker::prepare()
            .unwrap()
            .producer_identity()
            .unwrap();
        assert_ne!(new_identity, ghc_identity);

        std::env::remove_var(WORKER_ENV);
        std::env::remove_var("TIDEPOOL_GHC_LIBDIR");
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protocol_probe_uses_the_owned_parent_death_contract() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("worker.rs");
        let binary = work.path().join("worker");
        std::fs::write(
            &source,
            format!(
                r#"
unsafe extern "C" {{
    fn prctl(option: i32, ...) -> i32;
}}
fn main() {{
    assert_eq!(std::env::args().nth(1).as_deref(), Some("{probe}"));
    let mut signal = 0i32;
    assert_eq!(unsafe {{ prctl(2, &mut signal as *mut i32, 0usize, 0usize, 0usize) }}, 0);
    assert_eq!(signal, 9, "protocol probe lacks its owned parent-death signal");
    print!("{flag}");
}}
"#,
                probe = PRINT_WORKER_REQUEST_FLAG,
                flag = WORKER_REQUEST_FLAG,
            ),
        )
        .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compile a worker that checks its actual Linux parent-death signal"
        )]
        let status = Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap();
        assert!(status.success(), "protocol probe fixture failed to compile");
        PreparedWorker::for_test(binary)
            .unwrap()
            .check_request_protocol_until(
                std::time::Instant::now() + std::time::Duration::from_secs(5),
            )
            .unwrap();
    }

    #[test]
    fn a_worker_speaking_a_different_protocol_is_reported_by_name_and_version() {
        let dir = std::env::temp_dir().join(format!(
            "tidepool-worker-protocol-mismatch-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("worker.rs");
        let bin = dir.join("worker");
        std::fs::write(
            &source,
            r#"
fn main() {
    print!("--worker-request-v11");
}
"#,
        )
        .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = std::process::Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");

        let prepared = PreparedWorker::for_test(bin.clone()).unwrap();
        let error = prepared
            .check_request_protocol_until(
                std::time::Instant::now() + std::time::Duration::from_secs(5),
            )
            .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains(&format!("compiler worker {}", bin.display())),
            "{message}"
        );
        assert!(message.contains("speaks --worker-request-v11"), "{message}");
        assert!(
            message.contains(&format!("this frontend speaks {WORKER_REQUEST_FLAG}")),
            "{message}"
        );
        assert!(
            message.contains("rebuild the worker (see bridge/haskell/CLAUDE.md)"),
            "{message}"
        );

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_worker_that_predates_the_probe_flag_is_reported_as_speaking_an_older_protocol() {
        let dir = std::env::temp_dir().join(format!(
            "tidepool-worker-protocol-unknown-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("worker.rs");
        let bin = dir.join("worker");
        // An old worker that has never heard of the probe flag: it doesn't
        // recognize `--print-worker-request-flag` and exits nonzero, the way
        // an argv-parse rejection from before the probe existed would.
        std::fs::write(
            &source,
            r#"
fn main() {
    std::process::exit(2);
}
"#,
        )
        .unwrap();
        #[allow(
            clippy::disallowed_methods,
            reason = "test fixture: compiles a throwaway fake worker binary, not a production launch site"
        )]
        let rustc = std::process::Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap();
        assert!(rustc.success(), "fake worker failed to compile");

        let prepared = PreparedWorker::for_test(bin.clone()).unwrap();
        let error = prepared
            .check_request_protocol_until(
                std::time::Instant::now() + std::time::Duration::from_secs(5),
            )
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("speaks an older protocol"), "{message}");
        assert!(
            message.contains(&format!("this frontend speaks {WORKER_REQUEST_FLAG}")),
            "{message}"
        );

        std::fs::remove_dir_all(dir).ok();
    }
}
