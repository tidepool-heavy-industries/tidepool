//! GHC-backed acceptance for the resident compiler daemon.
//! Requires explicitly selected matched frontend/worker inputs. Missing source,
//! process startup failure, and readiness timeout are test failures.
//! Failed daemon logs are retained beside the test socket and named in diagnostics.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests assert on known-good values; .clippy.toml allows this in test code"
)]
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tidepool_extract_cmd::{
    preflight_compiler_daemon, CompilerIdentity, ExtractCmd, ResolvedExtractBin, SymbolIdentity,
};
#[path = "support/compiler_inputs.rs"]
mod compiler_inputs;
#[path = "daemon_integration/native_fairness.rs"]
mod native_fairness;

/// Honor declared native source resources; Cargo uses this checkout's library.
fn stdlib_lib_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("TIDEPOOL_PRELUDE_DIR") {
        let root = PathBuf::from(root);
        compiler_inputs::required_source(&root, "Tidepool/Prelude.hs").unwrap();
        return root;
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("tidepool-extract-cmd has a source-root parent")
        .parent()
        .expect("tidepool source root has a workspace parent")
        .join("bridge/haskell/lib")
}

/// Declared native source resource; Cargo uses the checkout's real source tree.
fn prepared_stg_fixture_dir() -> PathBuf {
    let root = std::env::var_os("TIDEPOOL_RETAINED_IMPORT_FIXTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("bridge/haskell/test-prepared-stg")
        });
    for relative in ["ImportProducerExposed.hs", "ImportConsumerExposed.hs"] {
        compiler_inputs::required_source(&root, relative).unwrap();
    }
    root
}

fn daemon_toolchain() -> (PathBuf, PathBuf) {
    let bin = compiler_inputs::require_compiler_executables();
    let lib = stdlib_lib_dir();
    compiler_inputs::required_source(&lib, "Tidepool/Prelude.hs").unwrap();
    (bin, lib)
}

fn unique_scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tp-extract-cmd-daemon-it-{name}-{}",
        std::process::id()
    ));
    // best-effort: cleanup of a temp path from a prior run.
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// Keep test socket paths directly in the temporary root, below sun_path's bound.
fn unique_socket_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tp-ecmd-it-{name}-{}.sock", std::process::id()))
}

struct DaemonHandle {
    child: Child,
    socket: PathBuf,
    logs: PathBuf,
    ready: bool,
}

impl DaemonHandle {
    fn stop(&mut self, bin: &Path) {
        #[allow(clippy::disallowed_methods, reason = "existing compiler stop owner")]
        let stop = Command::new(bin)
            .args(["--stop-daemon", "--socket"])
            .arg(&self.socket)
            .status()
            .expect("stop the owned compiler daemon");
        assert!(stop.success(), "owned daemon stop refused");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "daemon shutdown: {status}");
                break;
            }
            assert!(Instant::now() < deadline, "daemon shutdown timed out");
            #[allow(clippy::disallowed_methods, reason = "bounded owned daemon shutdown")]
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for DaemonHandle {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            if let Err(error) = self.child.kill() {
                eprintln!("daemon_integration: failed to kill test daemon process: {error}");
            }
        }
        if let Err(error) = self.child.wait() {
            eprintln!("daemon_integration: failed to reap test daemon process: {error}");
        }
        fs::remove_file(&self.socket).ok();
        if self.ready && !std::thread::panicking() {
            fs::remove_dir_all(&self.logs).ok();
        } else {
            eprintln!(
                "daemon_integration: retained daemon logs: {}",
                self.logs.display()
            );
        }
    }
}

fn startup_diagnostics(logs: &Path, failure: &str) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut detail = format!("{failure}; retained daemon logs: {}", logs.display());
    for name in ["stdout.log", "stderr.log"] {
        let path = logs.join(name);
        let text = fs::File::open(&path).and_then(|mut file| {
            let len = file.metadata()?.len();
            file.seek(SeekFrom::Start(len.saturating_sub(8192)))?;
            let mut tail = Vec::new();
            file.read_to_end(&mut tail)?;
            Ok(String::from_utf8_lossy(&tail).into_owned())
        });
        detail.push_str(&format!(
            "\n{name}: {}",
            text.unwrap_or_else(|error| format!("unreadable: {error}"))
        ));
    }
    detail
}

/// Readiness must be the actual daemon protocol, with one bounded startup wait.
/// Failed handles reap their child and retain file-backed stdout/stderr.
fn try_spawn_daemon(
    bin: &Path,
    socket: &Path,
    extra_args: &[&str],
) -> Result<DaemonHandle, String> {
    fs::remove_file(socket).ok();
    let logs = socket.with_extension("startup");
    fs::create_dir_all(&logs).map_err(|error| format!("create {}: {error}", logs.display()))?;
    #[allow(
        clippy::disallowed_methods,
        reason = "integration test: invokes the frontend's own daemon boundary"
    )]
    let mut cmd = Command::new(bin);
    cmd.arg("--daemon")
        .arg("--socket")
        .arg(socket)
        .args(extra_args)
        .stdout(Stdio::from(
            fs::File::create(logs.join("stdout.log")).map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(
            fs::File::create(logs.join("stderr.log")).map_err(|error| error.to_string())?,
        ));
    let child = cmd.spawn().map_err(|error| {
        startup_diagnostics(&logs, &format!("spawn {} failed: {error}", bin.display()))
    })?;
    let mut daemon = DaemonHandle {
        child,
        socket: socket.to_path_buf(),
        logs,
        ready: false,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last_preflight = "listener has not answered preflight".to_owned();
    loop {
        match daemon.child.try_wait() {
            Ok(Some(status)) => {
                return Err(startup_diagnostics(
                    &daemon.logs,
                    &format!("daemon exited before readiness: {status}"),
                ))
            }
            Err(error) => {
                return Err(startup_diagnostics(
                    &daemon.logs,
                    &format!("observe daemon startup: {error}"),
                ))
            }
            Ok(None) => {}
        }
        if Instant::now() >= deadline {
            return Err(startup_diagnostics(
                &daemon.logs,
                &format!("daemon protocol readiness timed out after 30s; last preflight: {last_preflight}"),
            ));
        }
        if socket.exists() {
            let path = socket.to_path_buf();
            let (completed, result) = std::sync::mpsc::channel();
            let preflight = std::thread::spawn(move || {
                let _ = completed.send(tidepool_extract_cmd::preflight_compiler_daemon(&path));
            });
            match result.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(_)) => {
                    preflight
                        .join()
                        .expect("daemon preflight observer panicked");
                    daemon.ready = true;
                    return Ok(daemon);
                }
                Ok(Err(error)) => {
                    last_preflight = error.to_string();
                    preflight
                        .join()
                        .expect("daemon preflight observer panicked");
                }
                Err(error) => {
                    // Killing our child closes the preflight socket, so the
                    // observer cannot outlive the failed startup transaction.
                    daemon.child.kill().ok();
                    daemon.child.wait().ok();
                    preflight
                        .join()
                        .expect("daemon preflight observer panicked");
                    return Err(startup_diagnostics(
                        &daemon.logs,
                        &format!("daemon protocol readiness timed out: {error}"),
                    ));
                }
            }
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "bounded integration daemon readiness polling"
        )]
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn spawn_daemon(bin: &Path, socket: &Path, extra_args: &[&str]) -> DaemonHandle {
    try_spawn_daemon(bin, socket, extra_args).unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn rejected_daemon_startup_fails_with_retained_diagnostics() {
    let (bin, _) = daemon_toolchain();
    let socket = unique_socket_path("rejected-startup");
    let failure = match try_spawn_daemon(&bin, &socket, &["--invalid-daemon-acceptance-option"]) {
        Err(failure) => failure,
        Ok(_) => panic!("invalid daemon argument unexpectedly passed protocol readiness"),
    };
    assert!(failure.contains("exited before readiness"), "{failure}");
    assert!(
        failure.contains("invalid-daemon-acceptance-option"),
        "{failure}"
    );
    assert!(socket
        .with_extension("startup")
        .join("stderr.log")
        .is_file());
}

fn write_fixture(dir: &Path, name: &str, contents: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, contents).expect("write fixture");
    path
}

#[derive(Clone, Copy)]
enum TurnShape {
    Bind,
    Expr,
}

impl TurnShape {
    fn template_key(self) -> &'static str {
        match self {
            Self::Bind => "bind",
            Self::Expr => "expr",
        }
    }

    fn verdict(self) -> &'static str {
        match self {
            Self::Bind => "bind:x",
            Self::Expr => "expr",
        }
    }
}

struct TurnFixture<'a> {
    label: &'a str,
    source: &'a str,
    template: &'a str,
    shape: TurnShape,
    output_dir: PathBuf,
    session_root: &'a Path,
    inject: &'a [&'a str],
    includes: &'a [&'a Path],
}

/// Build the low-level resident-turn request used by production. Keeping this
/// test crate dependency-light means it inspects the emitted files directly
/// rather than decoding runtime types.
fn turn_cmd(bin: &Path, dir: &Path, fixture: TurnFixture<'_>) -> ExtractCmd {
    let turn = write_fixture(dir, &format!("{}-turn.txt", fixture.label), fixture.source);
    let template = write_fixture(
        dir,
        &format!("{}-template.hs", fixture.label),
        fixture.template,
    );
    let turn_out = fixture.output_dir.join("turn.cbor");
    let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    cmd.input(turn)
        .turn()
        .turn_template(fixture.shape.template_key(), &template)
        .turn_out(turn_out)
        .turn_verdict(fixture.shape.verdict())
        .output_dir(&fixture.output_dir)
        .session_root(fixture.session_root)
        .bind_gen(1)
        .inject_vals(fixture.inject.iter().copied())
        .includes(fixture.includes.iter().copied());
    cmd
}

fn contains_extension(dir: &Path, extension: &str) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            let path = entry.path();
            (path.is_dir() && contains_extension(&path, extension))
                || path.extension().is_some_and(|ext| ext == extension)
        })
    })
}

fn env_socket(socket: &Path) -> (&'static str, OsString) {
    ("TIDEPOOL_EXTRACT_DAEMON_SOCKET", socket.as_os_str().into())
}

/// One bound endpoint execution with `$TIDEPOOL_EXTRACT_DAEMON_SOCKET` set for the
/// duration of the call, restored (removed) afterward.
fn run_via_env_socket(cmd: &ExtractCmd, socket: &Path) -> std::process::Output {
    let (k, v) = env_socket(socket);
    // The native runner isolates cases in separate processes. The calling
    // test runs these commands sequentially.
    std::env::set_var(k, &v);
    let result = cmd.bind().and_then(|endpoint| endpoint.execute(cmd));
    std::env::remove_var(k);
    result
        .expect("daemon-routed execution should complete (or safely fall back before submission)")
        .output
}

/// Require the observed resident endpoint; direct fallback cannot prove recovery.
fn run_via_pinned_daemon(
    cmd: &ExtractCmd,
    socket: &Path,
    expected: &CompilerIdentity,
) -> std::process::Output {
    let (key, value) = env_socket(socket);
    std::env::set_var(key, value);
    let endpoint = cmd.bind();
    std::env::remove_var(key);
    let endpoint = endpoint.expect("resident endpoint bind failed");
    assert_eq!(
        endpoint.identity(),
        expected,
        "request rebound away from daemon"
    );
    endpoint
        .execute(cmd)
        .expect("pinned resident execution failed")
        .output
}

fn run_direct(cmd: &ExtractCmd) -> std::process::Output {
    let endpoint = cmd.bind().expect("direct bind failed");
    endpoint
        .execute(cmd)
        .expect("direct execution failed")
        .output
}

fn cmd_for(bin: &Path, dir: &Path, out_dir: &str, target_file: &str, lib: &Path) -> ExtractCmd {
    let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    cmd.input(dir.join(target_file))
        .output_dir(dir.join(out_dir))
        .target("result")
        .include(lib);
    cmd
}

fn portable_command(bin: &Path, source: &Path, output: &Path) -> ExtractCmd {
    let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    cmd.input(source)
        .output_dir(output)
        .target("result")
        .portable_output();
    cmd
}

#[test]
fn warm_binary_endpoint_matches_direct_portable_products_across_source_refusal() {
    let (bin, _) = daemon_toolchain();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let socket = unique_socket_path("binary");
    let _daemon = spawn_daemon(&bin, &socket, &["--workers", "1"]);
    let identity = preflight_compiler_daemon(&socket).unwrap();
    let mut first = None;
    for (index, body) in ["41", "True", "42"].into_iter().enumerate() {
        let source = write_fixture(
            dir,
            "Portable.hs",
            &format!("module Portable where\nresult :: Int\nresult = {body}\n"),
        );
        let command = |output: &Path| portable_command(&bin, &source, output);
        let resident = dir.join(format!("resident {index}"));
        let direct = dir.join(format!("direct {index}"));
        let actual = run_via_pinned_daemon(&command(&resident), &socket, &identity);
        let expected = run_direct(&command(&direct));
        assert_eq!(actual.status, expected.status);
        assert_eq!(actual.stdout, expected.stdout);
        let report: serde_json::Value = serde_json::from_slice(&actual.stdout).unwrap();
        assert_eq!(actual.status.success(), index != 1, "{report}");
        let product = "result.prepared.cbor";
        if index == 1 {
            assert_eq!(report["outcome"], "source-failure");
            assert!(!resident.join(product).exists() && !direct.join(product).exists());
        } else {
            assert_eq!(report["outcome"], "success");
            let bytes = fs::read(resident.join(product)).unwrap();
            assert_eq!(bytes, fs::read(direct.join(product)).unwrap());
            assert_eq!(
                fs::read(resident.join("meta.cbor")).unwrap(),
                fs::read(direct.join("meta.cbor")).unwrap()
            );
            if let Some(original) = &first {
                assert_ne!(&bytes, original);
            }
            first = Some(bytes);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interruption {
    Cancel,
    KillWorker,
}

#[test]
fn shared_worker_cancellation_interrupts_active_command_and_reuses_lane() {
    check_shared_worker_interruption(Interruption::Cancel);
}

#[test]
fn shared_worker_loss_interrupts_both_transactions_and_replaces_process() {
    check_shared_worker_interruption(Interruption::KillWorker);
}

fn check_shared_worker_interruption(interruption: Interruption) {
    use tidepool_extract_cmd::{
        CompilerCloseKind, CompilerCloseReasonDiagnostic as Reason, CompilerRetirementDiagnostic,
        CompilerTransaction, CompilerTransactionClose, CompilerWorkerDiagnostic as Worker,
    };

    const PRODUCT: &str = "result.prepared.cbor";
    let (bin, _) = daemon_toolchain();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let socket = unique_socket_path("interrupt");
    let mut daemon = spawn_daemon(
        &bin,
        &socket,
        &[
            "--persistent",
            "--workers",
            "1",
            "--lanes",
            "2",
            "--foreground-jobs",
            "1",
            "--preparation-jobs",
            "1",
            "--request-deadline-secs",
            "60",
        ],
    );
    let identity = preflight_compiler_daemon(&socket).unwrap();
    let source = write_fixture(
        dir,
        "Portable.hs",
        &format!(
            "module Portable where\nresult :: String\nresult = \"{}\"\n",
            "a".repeat(64 * 1024)
        ),
    );

    // One isolated native test process. Bind the cancellable transaction
    // inside its scope, with the environment unchanged until that thread joins.
    let (key, value) = env_socket(&socket);
    assert!(std::env::var_os(key).is_none());
    std::env::set_var(key, value);
    let compile = |output: &str| {
        let output = dir.join(output);
        let cmd = portable_command(&bin, &source, &output);
        let endpoint = cmd.bind().unwrap();
        assert_eq!(endpoint.identity(), &identity);
        let mut transaction = endpoint.transaction().unwrap();
        let run = transaction.execute(&cmd).unwrap();
        assert!(run.output.status.success(), "{run:?}");
        assert!(transaction.finish().is_clean());
        assert!(output.join("portable-output.mode").is_file());
        (
            run.worker_location.unwrap(),
            fs::read(output.join(PRODUCT)).unwrap(),
        )
    };
    let (before, control) = compile("control");

    // A source compilation retains exclusive compiler access until END.
    // Classification exercises the other lane without taking that lease.
    let verdict = dir.join("classify.json");
    let mut probe = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&bin));
    probe
        .input(write_fixture(dir, "Probe.hs", "6 * 7"))
        .classify()
        .classify_out(&verdict);
    let classify = |sibling: &mut CompilerTransaction| {
        let run = sibling.execute(&probe).unwrap();
        assert!(run.output.status.success(), "{run:?}");
        assert_eq!(run.worker_location.as_ref(), Some(&before));
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&verdict).unwrap()).unwrap();
        assert_eq!(json["verdicts"][0]["kind"], "expr");
        fs::remove_file(&verdict).unwrap();
    };
    let mut sibling = probe.bind().unwrap().transaction().unwrap();
    classify(&mut sibling);
    let output = dir.join("active");
    fs::create_dir(&output).unwrap();
    let active = interrupt_output(
        &daemon,
        interruption,
        portable_command(&bin, &source, &output),
        &output.join(PRODUCT),
        &control,
    );
    assert_eq!(
        fs::read(output.join("meta.cbor")).unwrap(),
        fs::read(dir.join("control/meta.cbor")).unwrap()
    );
    assert!(!output.join("portable-output.mode").try_exists().unwrap());

    let retired = |close: CompilerTransactionClose, reason| {
        let diagnostic = close.diagnostic();
        assert_eq!(
            diagnostic.kind,
            CompilerCloseKind::Retired,
            "{diagnostic:?}"
        );
        assert!(diagnostic.resources_retired);
        assert_eq!(diagnostic.reason, Some(reason));
        let Some(CompilerRetirementDiagnostic::DaemonObserved {
            epoch,
            worker_slot,
            admission_id,
            worker,
            termination_error: None,
            ..
        }) = diagnostic.retirement
        else {
            panic!("missing worker retirement: {diagnostic:?}")
        };
        assert_eq!(&epoch, before.epoch());
        assert_eq!(worker_slot, before.slot());
        match interruption {
            Interruption::Cancel => {
                assert!(matches!(worker, Worker::LaneRetired { .. }), "{worker:?}")
            }
            Interruption::KillWorker => assert_eq!(
                worker,
                Worker::Reaped {
                    signal: Some(libc::SIGKILL),
                    exit_code: None
                }
            ),
        }
        admission_id
    };
    let active_id = retired(active, Reason::FailedRequest);
    let (after, retry) = match interruption {
        Interruption::Cancel => {
            classify(&mut sibling);
            // Keep this admission live so only the cancelled lane can serve the retry.
            let retry = compile("retry");
            assert!(sibling.finish().is_clean());
            retry
        }
        Interruption::KillWorker => {
            let sibling_id = retired(sibling.finish(), Reason::FrontendReportedFailure);
            assert_ne!(active_id, sibling_id);
            compile("retry")
        }
    };
    std::env::remove_var(key);
    assert_eq!(after.epoch(), before.epoch());
    assert_eq!(after.slot(), before.slot());
    match interruption {
        Interruption::Cancel => assert_eq!(after.instance(), before.instance()),
        Interruption::KillWorker => assert_ne!(after.instance(), before.instance()),
    }
    assert!(retry == control, "retry produced different prepared bytes");
    daemon.stop(&bin);
}

/// Hold a real compiler command inside writePreparedArtifacts. The compiler
/// has already written a sidecar and cannot finish the portable output.
fn interrupt_output(
    daemon: &DaemonHandle,
    interruption: Interruption,
    cmd: ExtractCmd,
    product: &Path,
    control: &[u8],
) -> tidepool_extract_cmd::CompilerTransactionClose {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::net::UnixStream;
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerTransactionCancellation,
    };

    let path = std::ffi::CString::new(product.as_os_str().as_bytes()).unwrap();
    // SAFETY: path is a live NUL-terminated string in the test's private directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut pipe = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(product)
        .unwrap();
    // SAFETY: the file is an open FIFO. Linux rounds this up to one page.
    let capacity = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 1) };
    assert!(
        capacity > 0 && control.len() > capacity as usize,
        "capacity={capacity}, product={}",
        control.len()
    );

    let (mut done, notify) = UnixStream::pair().unwrap();
    let cancel = CompilerTransactionCancellation::new();
    let token = cancel.clone();
    let request = std::thread::spawn(move || {
        let _notify = notify;
        with_compiler_transaction_cancellable(token, |_| {}, || cmd.bind()?.execute(&cmd))
    });
    // Also wake on early return or a panic, including if an atomic rename
    // replaced the FIFO. Never drain the writer until settlement is observed.
    let mut events = [pipe.as_raw_fd(), done.as_raw_fd()].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: the array and both descriptors remain live for the entire poll.
    let ready = unsafe { libc::poll(events.as_mut_ptr(), events.len() as _, 30_000) };
    let writing = ready == 1 && events[0].revents == libc::POLLIN;
    if writing && interruption == Interruption::KillWorker {
        kill_compiler_writer(daemon, &pipe);
    } else {
        cancel.cancel();
    }
    done.set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    assert_eq!(
        done.read(&mut [0]).expect("active command did not settle"),
        0
    );
    let outcome = request.join().unwrap();
    assert!(writing, "did not observe partial output: {outcome:?}");
    assert!(!outcome.action.unwrap_err().definitely_unsubmitted());
    let mut bytes = vec![0; capacity as usize];
    let read = pipe.read(&mut bytes).unwrap();
    assert!(read > 0 && control.starts_with(&bytes[..read]));
    outcome.close
}

/// Kill only the process holding the test's private FIFO. Pin it before
/// checking ownership, so a recycled PID cannot redirect the signal.
fn kill_compiler_writer(daemon: &DaemonHandle, pipe: &fs::File) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::MetadataExt;

    let tasks = fs::read_dir(format!("/proc/{}/task", daemon.child.id())).unwrap();
    let mut children = Vec::new();
    for task in tasks {
        let path = task.unwrap().path().join("children");
        let ids = match fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            other => other.unwrap(),
        };
        children.extend(
            ids.split_whitespace()
                .map(|id| id.parse::<libc::pid_t>().unwrap()),
        );
    }
    let [pid] = children.as_slice() else {
        panic!("expected one compiler child, found {children:?}")
    };
    // SAFETY: pidfd_open takes a PID and flags only.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, *pid, 0) };
    assert!(fd >= 0, "pidfd_open: {}", std::io::Error::last_os_error());
    // SAFETY: pidfd_open returned a fresh, owned descriptor.
    let process = unsafe { OwnedFd::from_raw_fd(fd as _) };
    let held = pipe.metadata().unwrap();
    let fds = fs::read_dir(format!("/proc/{pid}/fd")).unwrap();
    assert!(
        fds.filter_map(|entry| fs::metadata(entry.unwrap().path()).ok())
            .any(|fd| fd.dev() == held.dev() && fd.ino() == held.ino()),
        "child {pid} is not the active writer"
    );
    // SAFETY: process is live and owned. A null siginfo requests the default.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            process.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    assert_eq!(
        result,
        0,
        "pidfd_send_signal: {}",
        std::io::Error::last_os_error()
    );
}

#[test]
fn daemon_integration() {
    let (bin, lib) = daemon_toolchain();

    let dir = unique_scratch_dir("main");
    let socket = unique_socket_path("main");
    let daemon = spawn_daemon(&bin, &socket, &[]);

    // (a) runs LAST, not first: it must exercise a WARM daemon session (its
    // Unique counter already advanced by (b)/(c)/(d)'s many prior compiles),
    // not a fresh daemon's very first request — see its own doc comment for
    // why a first-request-only check would be a fresh-process-equals-
    // fresh-process tautology that never actually exercises the risk
    // stabilizeLocalUniques/externalizeInternalTops (GhcPipeline.hs,
    // Translate.hs) exist to close.
    check_b_failing_program_same_diagnostics(&bin, &dir, &lib, &socket);
    check_c_isolation_across_session_roots(&bin, &dir, &lib, &socket);
    check_d_relative_target_and_distinct_cwd(&bin, &dir, &lib, &socket);
    check_f_module_memo_follows_include_roots(&bin, &dir, &lib, &socket);
    check_g_shim_dependent_module_warm_second_request(&bin, &dir, &lib, &socket);
    check_h_request_build_products_dir(&bin, &dir, &lib, &socket);
    check_j_retained_generation_transitions_through_warm_daemon(&bin, &dir, &socket);
    let recovered_endpoint = check_k_parse_failure_preserves_endpoint(&bin, &dir, &lib, &socket);
    check_a_byte_identical_transport(&bin, &dir, &lib, &socket, &recovered_endpoint);

    drop(daemon);
    // best-effort: test cleanup of a temp path.
    fs::remove_dir_all(&dir).ok();

    check_e_rotation_then_fallback(&bin, &lib);
    check_i_persistent_rotation_keeps_serving(&bin, &lib);
}

/// A resident request applies its own build-products directory after daemon
/// startup; the setting is request data, not worker-process environment.
fn check_h_request_build_products_dir(bin: &Path, dir: &Path, lib: &Path, socket: &Path) {
    write_fixture(
        dir,
        "HBuildProducts.hs",
        "module HBuildProducts where\nresult :: Int\nresult = 42\n",
    );
    let products = dir.join("build-products-h");
    fs::create_dir_all(&products).unwrap();

    let mut cmd = cmd_for(bin, dir, "out-h", "HBuildProducts.hs", lib);
    cmd.build_products_dir(&products);
    let output = run_via_env_socket(&cmd, socket);
    assert!(
        output.status.success(),
        "resident build-products request failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        contains_extension(&products, "hi"),
        "resident request did not write interfaces under {}",
        products.display()
    );
}

/// (a) Same fixture via daemon vs. direct spawn → byte-identical CBOR +
/// diagnostics. Deliberately called LAST (see `daemon_integration`'s own
/// ordering comment) so the daemon serving this request is WARM — its
/// session-wide `Unique` counter has already advanced through many prior
/// compiles ((b)'s failing compile, (c)'s eight bind/reference turns, (d)'s
/// relative-path compile). This is the standing acceptance test for
/// `stabilizeLocalUniques`/`externalizeInternalTops`'s determinism fix (a
/// long-running session's advancing `Unique` counter must not leak into
/// nested-Id VarIds or the extract-fidelity/D1 disambiguator): comparing a
/// fresh daemon's FIRST request against a fresh direct spawn would be a
/// fresh-process-equals-fresh-process tautology that never exercises the
/// actual risk. If this fails, it names a real coverage gap in that pass,
/// not flakiness — the fix is never to weaken this to a semantic-equality
/// check or retry.
fn check_a_byte_identical_transport(
    bin: &Path,
    dir: &Path,
    lib: &Path,
    socket: &Path,
    expected: &CompilerIdentity,
) {
    write_fixture(
        dir,
        "Expr.hs",
        "module Expr where\nimport Tidepool.Prelude\nresult :: Int\nresult = 1 + 2\n",
    );

    let daemon_out = run_via_pinned_daemon(
        &cmd_for(bin, dir, "out-a-daemon", "Expr.hs", lib),
        socket,
        expected,
    );
    let direct_out = run_direct(&cmd_for(bin, dir, "out-a-direct", "Expr.hs", lib));

    assert!(daemon_out.status.success(), "daemon compile should succeed");
    assert!(direct_out.status.success(), "direct compile should succeed");
    assert_eq!(
        daemon_out.stdout, direct_out.stdout,
        "diagnostics JSON must match between transports"
    );

    let daemon_cbor = fs::read(dir.join("out-a-daemon/result.prepared.cbor")).unwrap();
    let direct_cbor = fs::read(dir.join("out-a-direct/result.prepared.cbor")).unwrap();
    assert_eq!(
        daemon_cbor, direct_cbor,
        "result.prepared.cbor must be byte-identical"
    );

    let daemon_meta = fs::read(dir.join("out-a-daemon/meta.cbor")).unwrap();
    let direct_meta = fs::read(dir.join("out-a-direct/meta.cbor")).unwrap();
    assert_eq!(daemon_meta, direct_meta, "meta.cbor must be byte-identical");
}

/// (k) A real parse failure preserves the resident endpoint. The immediately
/// following (a) request must succeed through this same endpoint and emit the
/// same prepared program and metadata as a direct worker.
fn check_k_parse_failure_preserves_endpoint(
    bin: &Path,
    dir: &Path,
    lib: &Path,
    socket: &Path,
) -> CompilerIdentity {
    let expected =
        preflight_compiler_daemon(socket).expect("resident preflight before parse error");
    write_fixture(
        dir,
        "Malformed.hs",
        "module Malformed where\nimport Tidepool.Prelude\nresult :: Int\nresult = )\n",
    );
    let daemon_out = run_via_pinned_daemon(
        &cmd_for(bin, dir, "out-k-daemon", "Malformed.hs", lib),
        socket,
        &expected,
    );
    let direct_out = run_direct(&cmd_for(bin, dir, "out-k-direct", "Malformed.hs", lib));
    assert!(
        !daemon_out.status.success(),
        "resident parse error succeeded"
    );
    assert!(!direct_out.status.success(), "direct parse error succeeded");
    assert_eq!(daemon_out.status.code(), direct_out.status.code());
    assert_eq!(
        daemon_out.stdout, direct_out.stdout,
        "parse diagnostics differ"
    );
    let diagnostics = String::from_utf8_lossy(&daemon_out.stdout);
    assert!(
        diagnostics.contains("parse error"),
        "not a compiler parse refusal: {diagnostics}"
    );
    for output in ["out-k-daemon", "out-k-direct"] {
        assert!(
            !dir.join(output).join("result.prepared.cbor").exists(),
            "failed parse emitted a prepared program"
        );
    }
    assert_eq!(
        preflight_compiler_daemon(socket).expect("resident preflight after parse error"),
        expected,
        "parse failure replaced the resident endpoint"
    );
    expected
}

/// (b) A failing program produces the same diagnostics over both transports.
fn check_b_failing_program_same_diagnostics(bin: &Path, dir: &Path, lib: &Path, socket: &Path) {
    write_fixture(
        dir,
        "Bad.hs",
        "module Bad where\nimport Tidepool.Prelude\nresult :: Int\nresult = \"not an int\"\n",
    );

    let daemon_out = run_via_env_socket(&cmd_for(bin, dir, "out-b-daemon", "Bad.hs", lib), socket);
    let direct_out = run_direct(&cmd_for(bin, dir, "out-b-direct", "Bad.hs", lib));

    assert!(
        !daemon_out.status.success(),
        "daemon must report the failure"
    );
    assert!(
        !direct_out.status.success(),
        "direct spawn must report the failure"
    );
    assert_eq!(
        daemon_out.status.code(),
        direct_out.status.code(),
        "exit codes must match"
    );
    assert_eq!(
        daemon_out.stdout, direct_out.stdout,
        "the diagnostics JSON document must match between transports"
    );
    let daemon_diags = String::from_utf8_lossy(&daemon_out.stdout);
    assert!(
        daemon_diags.contains("Couldn't match type"),
        "expected a real type-error diagnostic, got: {daemon_diags}"
    );
}

/// (c) THE isolation check: two independent session roots both minting
/// `__result` / `Tidepool.Session.Val.G1` through ONE daemon each get their
/// own correct output — proves `Tidepool.GhcPipeline.sanitizeMemo` actually
/// prevents the design §2.2 leak (a request-spanning `GutsMemo` serving one
/// session's guts to another's compile of the same name).
fn check_c_isolation_across_session_roots(bin: &Path, dir: &Path, lib: &Path, socket: &Path) {
    let session = |label: &str, bind_source: &str| -> PathBuf {
        let root = dir.join(format!("session-{label}-root"));
        fs::create_dir_all(&root).unwrap();
        let bind_cmd = turn_cmd(
            bin,
            dir,
            TurnFixture {
                label: &format!("c-{label}-bind"),
                source: bind_source,
                template: include_str!("daemon_integration/resident_bind.hs"),
                shape: TurnShape::Bind,
                output_dir: dir.join(format!("out-c-{label}-bind")),
                session_root: &root,
                inject: &[],
                includes: &[lib],
            },
        );
        let out = run_via_env_socket(&bind_cmd, socket);
        assert!(
            out.status.success(),
            "bind turn ({label}) should succeed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        root
    };

    let root_a = session("A", "x <- pure (111 :: Int)");
    let root_b = session("B", "x <- pure True");

    let reference = |root: &Path, label: &str, source: &str| -> Vec<u8> {
        let ref_cmd = turn_cmd(
            bin,
            dir,
            TurnFixture {
                label: &format!("c-{label}-ref"),
                source,
                template: include_str!("daemon_integration/session_ref.hs"),
                shape: TurnShape::Expr,
                output_dir: dir.join(format!("out-c-{label}-ref")),
                session_root: root,
                inject: &["Tidepool.Session.Val.G1"],
                includes: &[lib],
            },
        );
        let out = run_via_env_socket(&ref_cmd, socket);
        assert!(
            out.status.success(),
            "reference turn ({label}) should succeed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // A resident turn's compile target is always the fixed prepared
        // scaffold binder (`preparedScaffoldTargetName`/`PREPARED_SCAFFOLD_TARGET`
        // == "__prepared"), never the CLI's own `--targets` flag —
        // `runTurnMode` (bridge/haskell/app/Main.hs) hardcodes
        // `[preparedScaffoldTargetName]`, and `writePreparedArtifacts` names
        // the file after it: `<target>.prepared.cbor`.
        fs::read(dir.join(format!("out-c-{label}-ref/__prepared.prepared.cbor"))).unwrap()
    };

    let cbor_a = reference(&root_a, "A", "x + 1");
    let cbor_b = reference(&root_b, "B", "if x then 222 else 0");
    // Interleave: re-run session A's reference AFTER session B ran, proving
    // B's activity never mutated the shared memo entries A's compile reads.
    let cbor_a_again = reference(&root_a, "A", "x + 1");

    assert_ne!(
        cbor_a, cbor_b,
        "sessions A (x :: Int) and B (x :: Bool) must compile different reference programs despite both minting ResidentBind/Val.G1"
    );
    assert_eq!(
        cbor_a, cbor_a_again,
        "session A's reference output must be stable across an interleaved session B compile — a leak would corrupt it"
    );
}

/// (d) A relative target path resolves against the REQUEST's own cwd, not
/// the daemon process's launch directory — the single worker's per-cycle
/// `setCurrentDirectory` (design §2.3/GhcPipeline's resident API).
fn check_d_relative_target_and_distinct_cwd(bin: &Path, dir: &Path, lib: &Path, socket: &Path) {
    let sub = dir.join("nested/client-cwd");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        sub.join("RelExpr.hs"),
        "module RelExpr where\nimport Tidepool.Prelude\nresult :: Int\nresult = 41 + 1\n",
    )
    .unwrap();

    // A RELATIVE input path + output-dir, resolved against `sub` (the
    // client's own cwd) — never the daemon's own launch cwd, which is a
    // different directory entirely (wherever spawn_daemon's Command ran).
    let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    cmd.input("RelExpr.hs")
        .output_dir("out-d")
        .target("result")
        .include(lib);

    let saved_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(&sub).unwrap();
    let out = run_via_env_socket(&cmd, socket);
    std::env::set_current_dir(saved_cwd).unwrap();

    assert!(
        out.status.success(),
        "relative-path compile under a distinct client cwd should succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // `writePreparedArtifacts` (bridge/haskell/app/Main.hs) names every
    // compiled artifact `<target>.prepared.cbor`, target-based `--targets`
    // compiles included — never the bare `<target>.cbor` this assertion used
    // to check.
    assert!(sub.join("out-d/result.prepared.cbor").is_file());
}

/// A warm daemon must key resolved module guts by the request's include roots,
/// not only by module name. Two requests may intentionally resolve the same
/// module name to different files; the second must not reuse the first one's
/// binding. `Tidepool.Effects.Core` is merely a convenient fixture name here:
/// production Core is now universal, while the memoization invariant applies
/// to every generated or actor-supplied module.
fn check_f_module_memo_follows_include_roots(bin: &Path, dir: &Path, lib: &Path, socket: &Path) {
    let first_inc = dir.join("f-first-module");
    let second_inc = dir.join("f-second-module");
    fs::create_dir_all(first_inc.join("Tidepool/Effects")).unwrap();
    fs::create_dir_all(second_inc.join("Tidepool/Effects")).unwrap();

    // The first file has no `spawnSpec` and warms the memo entry under the
    // shared module name.
    fs::write(
        first_inc.join("Tidepool/Effects/Core.hs"),
        "module Tidepool.Effects.Core where\nimport Tidepool.Prelude\ncoreStub :: Int\ncoreStub = 0\n",
    )
    .unwrap();
    // The second include root resolves that same name to a different file.
    fs::write(
        second_inc.join("Tidepool/Effects/Core.hs"),
        "module Tidepool.Effects.Core where\nimport Tidepool.Prelude\nspawnSpec :: Int -> Int -> Int\nspawnSpec a b = a + b\n",
    )
    .unwrap();

    write_fixture(
        dir,
        "FNarrow.hs",
        "module FNarrow where\nimport Tidepool.Prelude\nimport Tidepool.Effects.Core\nresult :: Int\nresult = coreStub\n",
    );
    write_fixture(
        dir,
        "FWide.hs",
        "module FWide where\nimport Tidepool.Prelude\nimport Tidepool.Effects.Core\nresult :: Int\nresult = spawnSpec 40 2\n",
    );

    // Request 1 warms the shared memo with the spawnSpec-less module.
    let mut first_cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    first_cmd
        .input(dir.join("FNarrow.hs"))
        .output_dir(dir.join("out-f-narrow"))
        .target("result")
        .include(lib)
        .include(&first_inc);
    let first_out = run_via_env_socket(&first_cmd, socket);
    assert!(
        first_out.status.success(),
        "first warm-up compile should succeed: {}",
        String::from_utf8_lossy(&first_out.stderr)
    );

    // Request 2 through the same daemon must see its own include root's
    // `spawnSpec`, not request 1's stale binding.
    let mut second_cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    second_cmd
        .input(dir.join("FWide.hs"))
        .output_dir(dir.join("out-f-wide-daemon"))
        .target("result")
        .include(lib)
        .include(&second_inc);
    let second_daemon_out = run_via_env_socket(&second_cmd, socket);

    assert!(
        second_daemon_out.status.success(),
        "the second request (same module name, different include root) \
         must compile through the warm daemon, not fail as though spawnSpec were unresolved: {}",
        String::from_utf8_lossy(&second_daemon_out.stderr)
    );
    let daemon_stderr = String::from_utf8_lossy(&second_daemon_out.stderr);
    assert!(
        !daemon_stderr.contains("POISONED"),
        "spawnSpec must not be silently replaced with a poison sentinel: {daemon_stderr}"
    );

    // Baseline: a direct spawn of the same second fixture never touches the
    // daemon's shared memo at all, so it is the ground truth for "what does
    // this request's own include dir actually resolve to".
    let mut second_direct_cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    second_direct_cmd
        .input(dir.join("FWide.hs"))
        .output_dir(dir.join("out-f-wide-direct"))
        .target("result")
        .include(lib)
        .include(&second_inc);
    let second_direct_out = run_direct(&second_direct_cmd);
    assert!(
        second_direct_out.status.success(),
        "direct spawn baseline should succeed: {}",
        String::from_utf8_lossy(&second_direct_out.stderr)
    );

    assert_eq!(
        second_daemon_out.stdout, second_direct_out.stdout,
        "diagnostics JSON must match between the warm-daemon-served second request and a direct spawn"
    );
    let daemon_cbor = fs::read(dir.join("out-f-wide-daemon/result.prepared.cbor")).unwrap();
    let direct_cbor = fs::read(dir.join("out-f-wide-direct/result.prepared.cbor")).unwrap();
    assert_eq!(
        daemon_cbor, direct_cbor,
        "result.prepared.cbor must be byte-identical — spawnSpec (40+2=42) must be the ACTUAL binding \
         resolved from this request's own include dir, not a stale memo entry"
    );
}

/// An unchanged companion module imports an explicitly authored type alias
/// whose meaning changes between requests. The session-bound turn must reject
/// reuse based only on the companion's source hash and compile against the
/// current alias and target type.
fn check_g_shim_dependent_module_warm_second_request(
    bin: &Path,
    dir: &Path,
    lib: &Path,
    socket: &Path,
) {
    let a_inc = dir.join("g-pin-a");
    let b_inc = dir.join("g-pin-b");
    fs::create_dir_all(a_inc.join("Tidepool")).unwrap();
    fs::create_dir_all(b_inc.join("Tidepool")).unwrap();

    // One authored alias module name resolves to different types per request.
    fs::write(
        a_inc.join("Tidepool/Shim.hs"),
        "module Tidepool.Shim (Pinned) where\ntype Pinned = Int\n",
    )
    .unwrap();
    fs::write(
        b_inc.join("Tidepool/Shim.hs"),
        "module Tidepool.Shim (Pinned) where\ntype Pinned = Bool\n",
    )
    .unwrap();

    // The dependent module is byte-identical in both include directories —
    // `companionVal`'s type is frozen to whatever `Pinned` expanded to AT
    // THIS MODULE'S OWN compile time, only resolving to a different
    // expansion because it lives alongside a different `Tidepool/Shim.hs`
    // in each content-addressed dir.
    let companion_src =
        "module Tidepool.Companion (companionVal) where\nimport Tidepool.Shim\ncompanionVal :: Pinned\ncompanionVal = undefined\n";
    fs::write(a_inc.join("Tidepool/Companion.hs"), companion_src).unwrap();
    fs::write(b_inc.join("Tidepool/Companion.hs"), companion_src).unwrap();

    // A trivial session bind per side — `isSessionScopeActive` requires a
    // non-empty `ssValIfaces`, which is what actually routes the later
    // reference turn through `sessionVariant` (see the doc comment above).
    let bind = |label: &str| -> PathBuf {
        let root = dir.join(format!("g-session-{label}"));
        fs::create_dir_all(&root).unwrap();
        let bind_cmd = turn_cmd(
            bin,
            dir,
            TurnFixture {
                label: &format!("g-{label}-bind"),
                source: "x <- pure (0 :: Int)",
                template: include_str!("daemon_integration/resident_bind.hs"),
                shape: TurnShape::Bind,
                output_dir: dir.join(format!("out-g-{label}-bind")),
                session_root: &root,
                inject: &[],
                includes: &[lib],
            },
        );
        let out = run_via_env_socket(&bind_cmd, socket);
        assert!(
            out.status.success(),
            "session bind ({label}) should succeed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        root
    };
    let root_a = bind("A");
    let root_b = bind("B");

    // Request A: warms the shared memo's `Tidepool.Companion` entry against
    // dir A's own `Pinned` expansion (`= Int`) — just by IMPORTING it, same
    // as the real shim/orchestrate pair: downsweep compiles every imported
    // home module regardless of whether the target actually uses its
    // exports.
    let a_cmd = turn_cmd(
        bin,
        dir,
        TurnFixture {
            label: "g-a-ref",
            source: "x",
            template: include_str!("daemon_integration/shim_ref_a.hs"),
            shape: TurnShape::Expr,
            output_dir: dir.join("out-g-a-ref"),
            session_root: &root_a,
            inject: &["Tidepool.Session.Val.G1"],
            includes: &[lib, &a_inc],
        },
    );
    let a_out = run_via_env_socket(&a_cmd, socket);
    assert!(
        a_out.status.success(),
        "request A (Pinned = Int) should succeed: {}",
        String::from_utf8_lossy(&a_out.stderr)
    );

    // Request B, through the SAME warm daemon: `Tidepool.Companion`'s own
    // source is byte-identical to request A's, so a self-hash-only memo
    // check would wrongly reuse request A's compile — `companionVal`'s type
    // would stay frozen to request A's `Pinned = Int` instead of request
    // B's own `Pinned = Bool`, exactly like the real bug's
    // `paginateResult = paginateTrunc` freezing a stale `Finalize Int` row.
    // The byte-comparison assertions below (not necessarily a hard GHC
    // diagnostic — confirmed empirically red pre-fix via a silent
    // daemon-vs-direct-spawn CBOR divergence rather than a compile error
    // here) are the actual oracle; a GHC-level "Couldn't match type" is
    // rejected too, when it does surface.
    let b_cmd = turn_cmd(
        bin,
        dir,
        TurnFixture {
            label: "g-b-ref",
            source: "(if mine then 1 else 0) + x",
            template: include_str!("daemon_integration/shim_ref_b.hs"),
            shape: TurnShape::Expr,
            output_dir: dir.join("out-g-b-daemon"),
            session_root: &root_b,
            inject: &["Tidepool.Session.Val.G1"],
            includes: &[lib, &b_inc],
        },
    );
    let b_daemon_out = run_via_env_socket(&b_cmd, socket);

    let daemon_stderr = String::from_utf8_lossy(&b_daemon_out.stderr);
    assert!(
        b_daemon_out.status.success(),
        "request B (Pinned = Bool), through the warm daemon, must compile: {daemon_stderr}"
    );
    assert!(
        !daemon_stderr.contains("Couldn't match type"),
        "must not be a type mismatch between request A's frozen Pinned expansion and request B's own: {daemon_stderr}"
    );

    // Baseline: a direct spawn of the SAME request-B fixture never touches
    // the daemon's shared memo at all.
    let b_direct_cmd = turn_cmd(
        bin,
        dir,
        TurnFixture {
            label: "g-b-ref",
            source: "(if mine then 1 else 0) + x",
            template: include_str!("daemon_integration/shim_ref_b.hs"),
            shape: TurnShape::Expr,
            output_dir: dir.join("out-g-b-direct"),
            session_root: &root_b,
            inject: &["Tidepool.Session.Val.G1"],
            includes: &[lib, &b_inc],
        },
    );
    let b_direct_out = run_direct(&b_direct_cmd);
    assert!(
        b_direct_out.status.success(),
        "direct spawn baseline should succeed: {}",
        String::from_utf8_lossy(&b_direct_out.stderr)
    );

    assert_eq!(
        b_daemon_out.stdout, b_direct_out.stdout,
        "diagnostics JSON must match between the warm-daemon-served request B and a direct spawn"
    );
    // See check_c's `reference` closure for why this is `__prepared.prepared.cbor`
    // rather than `result.cbor` — a resident turn's compile target is always
    // the fixed prepared scaffold binder.
    let daemon_cbor = fs::read(dir.join("out-g-b-daemon/__prepared.prepared.cbor")).unwrap();
    let direct_cbor = fs::read(dir.join("out-g-b-direct/__prepared.prepared.cbor")).unwrap();
    assert_eq!(
        daemon_cbor, direct_cbor,
        "__prepared.prepared.cbor must be byte-identical — request B's own Pinned/companionVal must be what \
         actually compiles, not a stale request-A Tidepool.Companion memo entry"
    );
    assert_eq!(
        fs::read(dir.join("out-g-b-daemon/turn.cbor")).unwrap(),
        fs::read(dir.join("out-g-b-direct/turn.cbor")).unwrap(),
        "the resident-turn result must also be byte-identical across transports"
    );
}

/// (j) The resident daemon reuses ONE GHC session across requests
/// (`Tidepool.GhcPipeline`'s resident API), and `Tidepool.RetainedUnfoldings`
/// withholds unfoldings for a request's declared retained-generation set so
/// GHC's simplifier cannot inline/recover them into the target. This proves
/// the withholding plugin reads that set PER REQUEST — recompiling as it
/// changes — rather than latching onto whichever set first warmed the
/// session: it drives the SAME warm daemon through the retained set
/// growing, shrinking, and returning to empty, and after every step
/// compares the daemon's artifact against a fresh one-shot (non-daemon)
/// compile of the identical request.
///
/// Fixtures: `ImportProducerExposed.hs` declares `producerValue`/
/// `producerFn` with NO `NOINLINE` pragma (unlike the plain `ImportProducer`
/// pair used elsewhere in this crate) — nothing but the withholding plugin
/// stops GHC from inlining them. `ImportConsumerExposed.hs`'s
/// `consumerResult` imports and calls both. See
/// `ExecutionProjectionTest.verifyRetainedImportProjectionExposed` (Haskell
/// side) for the same contract proven directly against the pipeline API;
/// this check proves it survives the daemon's resident-worker/wire
/// boundary instead.
///
/// `tidepool-extract-cmd` is a dependency-leaf crate (see its own
/// `CLAUDE.md`) and does not depend on `tidepool-repr`, so this check
/// cannot decode the emitted `execution_schema::WireProgram` CBOR to read
/// `GlobalDecl`/`required_generation` directly. Two things stand in:
///   * daemon-vs-one-shot agreement is checked by exact CBOR BYTE equality
///     of `consumerResult.prepared.cbor`, for every retained-set step;
///   * the qualitative "recovered locally" vs. "global reference" split is
///     checked by literal ASCII substring search over those same bytes,
///     using the exact recovered-top marker names
///     `ExecutionProjectionTest`'s own doc comment on `consumerResult`
///     names: `producerValue1` (one of the floated list sub-bindings GHC's
///     simplifier produces when it inlines `producerValue`'s literal list)
///     and `$wproducerFn` (the specialised worker GHC produces when it
///     inlines/specialises `producerFn`). CBOR text strings store their
///     UTF-8 payload as contiguous raw bytes with no escaping, so a literal
///     ASCII needle is a sound (if syntactic, not semantically decoded)
///     presence/absence check.
fn check_j_retained_generation_transitions_through_warm_daemon(
    bin: &Path,
    dir: &Path,
    socket: &Path,
) {
    let lib = stdlib_lib_dir();
    let fixture_dir = prepared_stg_fixture_dir();
    assert!(
        fixture_dir.join("ImportProducerExposed.hs").is_file(),
        "expected fixture at {}",
        fixture_dir.join("ImportProducerExposed.hs").display()
    );
    assert!(
        fixture_dir.join("ImportConsumerExposed.hs").is_file(),
        "expected fixture at {}",
        fixture_dir.join("ImportConsumerExposed.hs").display()
    );

    let producer_value_id = SymbolIdentity {
        unit: "main".to_owned(),
        module: "ImportProducerExposed".to_owned(),
        namespace: "value".to_owned(),
        occurrence: "producerValue".to_owned(),
        record_parent: None,
    };
    let producer_fn_id = SymbolIdentity {
        unit: "main".to_owned(),
        module: "ImportProducerExposed".to_owned(),
        namespace: "value".to_owned(),
        occurrence: "producerFn".to_owned(),
        record_parent: None,
    };

    // Empty, {value, fn}, {fn} only, {value, fn} again, empty again — grows,
    // narrows, regrows, and fully retreats, so a session that only ever
    // reacts to warming up (not to the set actually changing back down)
    // cannot pass this by accident.
    let steps: [(&str, &[SymbolIdentity]); 5] = [
        ("empty-1", &[]),
        (
            "both-1",
            &[producer_value_id.clone(), producer_fn_id.clone()],
        ),
        ("fn-only", std::slice::from_ref(&producer_fn_id)),
        (
            "both-2",
            &[producer_value_id.clone(), producer_fn_id.clone()],
        ),
        ("empty-2", &[]),
    ];

    let build_cmd = |out_dir: PathBuf, retained: &[SymbolIdentity]| -> ExtractCmd {
        let mut cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
        cmd.input(fixture_dir.join("ImportConsumerExposed.hs"))
            .output_dir(out_dir)
            .target("consumerResult")
            .include(&lib)
            .include(&fixture_dir);
        for identity in retained {
            cmd.retained_generation(identity.clone(), 11);
        }
        cmd
    };

    for (label, retained) in steps {
        let daemon_out_dir = dir.join(format!("out-j-{label}-daemon"));
        let direct_out_dir = dir.join(format!("out-j-{label}-direct"));

        let daemon_cmd = build_cmd(daemon_out_dir.clone(), retained);
        let daemon_result = run_via_env_socket(&daemon_cmd, socket);
        assert!(
            daemon_result.status.success(),
            "daemon compile (retained set: {label}) should succeed: {}",
            String::from_utf8_lossy(&daemon_result.stderr)
        );

        let direct_cmd = build_cmd(direct_out_dir.clone(), retained);
        let direct_result = run_direct(&direct_cmd);
        assert!(
            direct_result.status.success(),
            "one-shot compile (retained set: {label}) should succeed: {}",
            String::from_utf8_lossy(direct_result.stderr.as_slice())
        );

        let daemon_cbor = fs::read(daemon_out_dir.join("consumerResult.prepared.cbor"))
            .unwrap_or_else(|e| panic!("read daemon artifact ({label}): {e}"));
        let direct_cbor = fs::read(direct_out_dir.join("consumerResult.prepared.cbor"))
            .unwrap_or_else(|e| panic!("read one-shot artifact ({label}): {e}"));
        assert_eq!(
            daemon_cbor, direct_cbor,
            "consumerResult.prepared.cbor must be byte-identical between the warm daemon and a \
             fresh one-shot compile for retained set '{label}' — the daemon's resident GHC \
             session must re-read the retained-generation set on every request, not reuse \
             whatever set warmed it"
        );

        let contains = |needle: &str| -> bool {
            daemon_cbor
                .windows(needle.len())
                .any(|w| w == needle.as_bytes())
        };
        // Without a decoder, show where a marker occurs so a failure names the
        // surrounding symbols instead of only asserting presence.
        let context = |needle: &str| -> String {
            daemon_cbor
                .windows(needle.len())
                .enumerate()
                .filter(|(_, w)| *w == needle.as_bytes())
                .map(|(at, _)| {
                    let start = at.saturating_sub(96);
                    let end = (at + needle.len() + 96).min(daemon_cbor.len());
                    daemon_cbor[start..end]
                        .iter()
                        .map(|b| {
                            if b.is_ascii_graphic() {
                                *b as char
                            } else {
                                '.'
                            }
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let retains_both = retained.len() == 2;
        if retains_both {
            assert!(
                !contains("producerValue1"),
                "retained set '{label}' retains both producer symbols, so producerValue's \
                 floated list sub-bindings must not be recovered into the consumer artifact; \
                 found at: {}",
                context("producerValue1")
            );
            assert!(
                !contains("$wproducerFn"),
                "retained set '{label}' retains both producer symbols, so no specialised \
                 producerFn worker should be recovered into the consumer artifact; found at: {}",
                context("$wproducerFn")
            );
        } else if retained.is_empty() {
            assert!(
                contains("producerValue1") || contains("$wproducerFn"),
                "retained set '{label}' is empty, so plain GHC behavior should recover at least \
                 one of producerValue's floated sub-bindings or producerFn's specialised worker \
                 into the consumer artifact"
            );
        }
    }
}

/// (e) rotation unpublishes the socket after its accepted request and lets the
/// next known-unsubmitted binding choose a direct endpoint.
fn check_e_rotation_then_fallback(bin: &Path, lib: &Path) {
    let dir = unique_scratch_dir("rotate");
    let socket = unique_socket_path("rotate");
    write_fixture(
        &dir,
        "Expr.hs",
        "module Expr where\nimport Tidepool.Prelude\nresult :: Int\nresult = 5\n",
    );

    let daemon = spawn_daemon(bin, &socket, &["--rotate-after", "1"]);

    let first = run_via_env_socket(&cmd_for(bin, &dir, "out-e-first", "Expr.hs", lib), &socket);
    assert!(first.status.success(), "rotation request should succeed");

    // The daemon should exit on its own shortly after serving the request —
    // wait for the process to actually terminate (bounded) rather than
    // asserting on the socket file alone (removed by the OS close, but the
    // process might still be mid-teardown).
    let start = Instant::now();
    let mut daemon = daemon;
    loop {
        if let Ok(Some(_status)) = daemon.child.try_wait() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "daemon did not exit after draining rotation clients within 15s"
        );
        #[allow(
            clippy::disallowed_methods,
            reason = "test: sync poll loop waiting for the daemon to exit after rotation"
        )]
        std::thread::sleep(Duration::from_millis(100));
    }

    // The client's next call must fall back to Direct cleanly — never an
    // error surfaced to the caller, never a hang.
    let out = run_via_env_socket(
        &cmd_for(bin, &dir, "out-e-fallback", "Expr.hs", lib),
        &socket,
    );
    assert!(
        out.status.success(),
        "post-rotation fallback compile should succeed via Direct: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // best-effort: test cleanup of a temp path.
    fs::remove_dir_all(&dir).ok();
}

/// A persistent daemon rotates only its GHC worker, retaining the protocol
/// endpoint so a long-lived owner never falls back to per-request processes.
fn check_i_persistent_rotation_keeps_serving(bin: &Path, lib: &Path) {
    let dir = unique_scratch_dir("persistent-rotate");
    let socket = unique_socket_path("persistent-rotate");
    write_fixture(
        &dir,
        "Expr.hs",
        "module Expr where\nimport Tidepool.Prelude\nresult :: Int\nresult = 6\n",
    );

    let mut daemon = spawn_daemon(bin, &socket, &["--rotate-after", "1", "--persistent"]);

    for output in ["out-i-first", "out-i-second"] {
        let result = run_via_env_socket(&cmd_for(bin, &dir, output, "Expr.hs", lib), &socket);
        assert!(
            result.status.success(),
            "persistent daemon request failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        tidepool_extract_cmd::preflight_compiler_daemon(&socket)
            .expect("persistent daemon socket must survive worker rotation");
        assert!(
            daemon.child.try_wait().unwrap().is_none(),
            "persistent daemon exited after rotating its worker"
        );
    }

    drop(daemon);
    // best-effort: test cleanup of a temp path.
    fs::remove_dir_all(&dir).ok();
}

/// Bind a daemon-routed endpoint through `socket` and return its identity.
/// Binding a daemon endpoint only preflights the wire handshake (see
/// `CompilerEndpoint::bind_unscoped`); it does not require a stdlib or an
/// actual compile.
fn bound_identity(bin: &Path, socket: &Path) -> tidepool_extract_cmd::CompilerIdentity {
    let cmd = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(bin));
    let (k, v) = env_socket(socket);
    std::env::set_var(k, &v);
    let endpoint = cmd.bind().expect("daemon bind should succeed");
    std::env::remove_var(k);
    endpoint.identity().clone()
}

/// Two daemons booted independently (each with its own random boot epoch —
/// `daemon.rs`'s `boot_epoch()`) from the SAME extract binary must still
/// report the SAME producer identity. This is the actual scenario
/// independent process owners exercise with fresh daemon launches: the
/// native candidate store and `-fwrite-interface` build-products directory
/// (`tidepool-toolchain`'s `paths::build_products_dir`) key off
/// `CompilerIdentity::producer_bytes()`/`producer_hex()`, not
/// `as_bytes()`/`to_hex()`, so a fresh daemon reuses a prior daemon's warm
/// cache namespace instead of starting cold every run. The wire endpoint
/// identity (`as_bytes()`/`to_hex()`) still differs per boot, since it folds
/// in the epoch to reject a stale connection — see
/// `daemon_boot_epoch_contributes_to_endpoint_identity` in `daemon.rs` for
/// that half of the contract.
#[test]
fn producer_identity_survives_independent_daemon_boots() {
    let (bin, _lib) = daemon_toolchain();

    let socket_a = unique_socket_path("producer-a");
    let socket_b = unique_socket_path("producer-b");
    let daemon_a = spawn_daemon(&bin, &socket_a, &[]);
    let daemon_b = spawn_daemon(&bin, &socket_b, &[]);

    let identity_a = bound_identity(&bin, &socket_a);
    let identity_b = bound_identity(&bin, &socket_b);

    assert_eq!(
        identity_a.producer_bytes(),
        identity_b.producer_bytes(),
        "two daemons booted from the same extract binary must share one producer identity"
    );
    assert_eq!(
        identity_a.producer_hex(),
        identity_b.producer_hex(),
        "producer_hex must match too — build-products and native candidates share this producer identity"
    );
    assert_ne!(
        identity_a.as_bytes(),
        identity_b.as_bytes(),
        "each daemon boot still gets a distinct wire endpoint identity from its own boot \
         epoch, which protects the wire protocol against a stale connection"
    );

    drop(daemon_a);
    drop(daemon_b);
}

#[allow(
    clippy::disallowed_methods,
    reason = "bounded real rooted persistent service acceptance"
)]
fn owned_persistent_rooted_service(bin: &Path, lib: &Path, root: &Path) {
    let owner = root.join("persistent-compiler");
    let socket = unique_socket_path("owned-persistent");
    let mut command = Command::new(bin);
    command
        .args(tidepool_extract_cmd::owned_daemon_serve_arguments(
            &owner,
            &socket,
            &root.join("persistent-compiler.log"),
            "rooted-persistent-control",
            1,
            Some(tidepool_extract_cmd::SESSION_WORKER_RSS_CEILING_MB),
            Default::default(),
        ))
        .env_remove(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
        .env_remove(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
        .env_remove("TIDEPOOL_EXTRACT_NO_DAEMON")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(root.join("persistent.frontend.stderr.log")).unwrap(),
        ));
    let mut handle = DaemonHandle {
        child: command.spawn().unwrap(),
        socket: socket.clone(),
        logs: owner.clone(),
        ready: false,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let live = loop {
        match tidepool_extract_cmd::read_owned_compiler_service_report(&owner) {
            Ok(report) if report.is_ready() => break report,
            Ok(report) => assert!(!report.is_finished(), "{report:?}"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("persistent owner observation failed: {error}"),
        }
        assert!(
            Instant::now() < deadline,
            "persistent service readiness expired"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let endpoint = preflight_compiler_daemon(&socket).unwrap();
    assert!(
        endpoint.package_source_association().is_some(),
        "actual persistent compiler must acquire its configured source"
    );
    assert!(live.matches_endpoint(&endpoint));
    let source = root.join("PersistentControl.hs");
    fs::write(
        &source,
        "module PersistentControl where\nimport Tidepool.Prelude\nresult :: Int\nresult = 42\n",
    )
    .unwrap();
    let output = Command::new(bin)
        .arg("--connect")
        .arg(&socket)
        .arg(&source)
        .arg("--output-dir")
        .arg(root.join("persistent-result"))
        .args(["--target", "result", "--include"])
        .arg(lib)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(root
        .join("persistent-result/result.prepared.cbor")
        .is_file());
    assert!(handle.child.try_wait().unwrap().is_none());
    tidepool_extract_cmd::request_owned_compiler_service_stop(&live).unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let report = tidepool_extract_cmd::read_owned_compiler_service_report(&owner).unwrap();
        assert!(live.same_service_as(&report));
        if report.is_finished() {
            assert!(report.is_retired_successfully(), "{report:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "persistent service settlement expired"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(handle.child.wait().unwrap().success());
    assert!(!owner.join("cache").exists());
    assert!(!socket.exists());
}

/// Transport control through the actual frontend/endpoint. The substitute
/// worker emits diagnostics only; it never issues compiler products.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "owned transport fixture and actual frontend control"
)]
fn direct_failed_end_retains_diagnostics_without_replay_or_worker_reuse() {
    use std::os::unix::ffi::OsStrExt;
    let frontend = compiler_inputs::require_compiler_executables();
    let actual_worker = compiler_inputs::required_executable(
        "TIDEPOOL_EXTRACT_WORKER",
        std::env::var_os("TIDEPOOL_EXTRACT_WORKER"),
    )
    .unwrap();
    let probe = Command::new(actual_worker)
        .arg("--print-worker-request-flag")
        .output()
        .unwrap();
    assert!(probe.status.success());
    assert!(!std::str::from_utf8(&probe.stdout)
        .unwrap()
        .trim()
        .is_empty());
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("control.rs");
    fs::write(
        &source,
        include_str!("../src/test_fixtures/control_ack_worker.rs"),
    )
    .unwrap();
    let fixture = scratch.path().join("worker");
    assert!(Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&fixture)
        .status()
        .unwrap()
        .success());
    fs::copy(&fixture, scratch.path().join("launcher")).unwrap();
    fs::write(scratch.path().join("phase"), [17]).unwrap();
    fs::write(scratch.path().join("release"), b"fail END immediately").unwrap();
    fs::write(scratch.path().join("request-flag"), probe.stdout).unwrap();
    fs::write(
        scratch.path().join("frontend-path"),
        frontend.as_os_str().as_bytes(),
    )
    .unwrap();
    let mut command = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(
        scratch.path().join("launcher"),
    ));
    command.input(scratch.path().join("TransportOnly.hs"));
    let error = command
        .bind_direct()
        .unwrap()
        .execute(&command)
        .unwrap_err();
    assert!(!error.definitely_unsubmitted());
    assert!(!error.permits_rebind());
    let retained = error
        .completion_failure()
        .expect("received report was lost with failed END");
    assert_eq!(retained.diagnostic().exit_code(), 23);
    assert_eq!(retained.diagnostic().stdout(), b"body-report-v1");
    // Direct keeps raw diagnostics; daemon's companion control retains only
    // its existing caller-visible projection. This is intentionally not parity.
    assert_eq!(
        retained.diagnostic().stderr(),
        b"visible diagnostic v1\ntidepool-timing phase=fixture ms=1\n"
    );
    assert!(!retained.end_cause().is_empty());
    let pids = fs::read_to_string(scratch.path().join("worker-pids")).unwrap();
    assert_eq!(pids.lines().count(), 1, "accepted request was replayed");
    let first = pids.lines().next().unwrap();
    assert!(
        !Path::new("/proc").join(first).exists(),
        "failed worker was not reaped before diagnostic delivery"
    );
    let next = command.bind_direct().unwrap().execute(&command).unwrap();
    assert!(next.success());
    assert_eq!(next.output.stdout, b"1");
    let pids = fs::read_to_string(scratch.path().join("worker-pids")).unwrap();
    assert_eq!(pids.lines().count(), 2);
    assert_ne!(pids.lines().next(), pids.lines().nth(1));
}

/// Exercise both real Main completion boundaries: ordinary direct worker CLI,
/// and the actual frontend's one-shot framed route, for success and source refusal.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "actual declared compiler boundary controls"
)]
fn production_main_reports_once_after_direct_and_framed_completion() {
    let frontend = compiler_inputs::require_compiler_executables();
    let worker = compiler_inputs::required_executable(
        "TIDEPOOL_EXTRACT_WORKER",
        std::env::var_os("TIDEPOOL_EXTRACT_WORKER"),
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("CompletionMain.hs");
    let command = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&frontend));
    let issuer = command.bind_direct().unwrap();
    let producer = issuer.identity().producer_hex();
    drop(issuer);
    for source_fails in [false, true] {
        fs::write(
            &source,
            if source_fails {
                "module CompletionMain where\nresult :: Int\nresult = True\n"
            } else {
                "module CompletionMain where\nresult :: Int\nresult = 41\n"
            },
        )
        .unwrap();
        let mut direct = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&frontend));
        direct.input(&source).check_source();
        let output = Command::new(&worker)
            .args(direct.worker_argv())
            .env("TIDEPOOL_COMPILER_PRODUCER", &producer)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            !source_fails,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["version"], 2);
        assert_eq!(
            report["outcome"],
            if source_fails {
                "source-failure"
            } else {
                "success"
            }
        );

        let out = scratch.path().join(if source_fails {
            "refused-products"
        } else {
            "products"
        });
        let mut framed = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&frontend));
        framed.input(&source).output_dir(&out).target("result");
        let result = framed.bind_direct().unwrap().execute(&framed).unwrap();
        assert_eq!(
            result.success(),
            !source_fails,
            "{}",
            String::from_utf8_lossy(&result.output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&result.output.stdout).unwrap();
        assert_eq!(report["version"], 2);
        assert_eq!(
            report["outcome"],
            if source_fails {
                "source-failure"
            } else {
                "success"
            }
        );
        assert_eq!(out.join("result.prepared.cbor").exists(), !source_fails);
        if !source_fails {
            assert!(out.join("module-products.cbor").is_file());
        }
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "actual direct CLI compiles explicit portable source with the declared GHC worker"
)]
fn direct_cli_explicit_portable_compiles_real_source_closure() {
    let frontend = compiler_inputs::require_compiler_executables();
    let scratch = tempfile::tempdir().unwrap();
    let source = scratch.path().join("PortableMain.hs");
    fs::write(
        scratch.path().join("PortableSupport.hs"),
        "module PortableSupport where\nanswer :: Int\nanswer = 41\n",
    )
    .unwrap();
    fs::write(
        &source,
        "module PortableMain where\nimport PortableSupport\nresult :: Int\nresult = answer\n",
    )
    .unwrap();
    let products = scratch.path().join("portable");
    let mut command = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&frontend));
    command
        .input(&source)
        .include(scratch.path())
        .output_dir(&products)
        .target("result")
        .portable_output();
    let argv = command.worker_argv();
    let worker = compiler_inputs::required_executable(
        "TIDEPOOL_EXTRACT_WORKER",
        std::env::var_os("TIDEPOOL_EXTRACT_WORKER"),
    )
    .unwrap();
    let probe = Command::new(&worker)
        .arg("--print-worker-request-flag")
        .output()
        .unwrap();
    assert!(probe.status.success());
    assert_eq!(
        std::str::from_utf8(&probe.stdout).unwrap().trim(),
        argv[0].to_str().unwrap(),
        "actual worker probe differs from the production request encoder"
    );
    for (flag, payload, rejection) in [
        (
            OsString::from("--worker-request-v28"),
            argv[1].clone(),
            "worker requires exactly one versioned request",
        ),
        (
            argv[0].clone(),
            {
                let mut payload = argv[1].to_str().unwrap().to_owned();
                payload.replace_range(..16, "5450524551303238"); // TPREQ028
                payload.into()
            },
            "worker request: unsupported magic or version",
        ),
    ] {
        let rejected = Command::new(&worker)
            .args([flag, payload])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!rejected.status.success(), "retired request was accepted");
        let diagnostics = [rejected.stdout, rejected.stderr].concat();
        assert!(
            String::from_utf8_lossy(&diagnostics).contains(rejection),
            "{}",
            String::from_utf8_lossy(&diagnostics)
        );
        assert!(!products.exists(), "retired request performed source work");
    }
    let output = Command::new(&frontend)
        .args(argv)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "success");
    for artifact in ["result.prepared.cbor", "meta.cbor"] {
        assert!(fs::metadata(products.join(artifact)).unwrap().len() > 0);
    }
    assert!(!products.join("module-products.cbor").exists());
}

mod rooted_controls {
    use super::*;

    #[test]
    #[ignore = "requires the declared rooted owned_compiler_lifecycle_test resources"]
    #[allow(
        clippy::disallowed_methods,
        reason = "isolated process lifecycle acceptance control"
    )]
    fn owned_compiler_case_preserves_isolation_and_confirms_cleanup() {
        let (bin, _) = daemon_toolchain();
        let root = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("owned-compiler-control-{}", std::process::id()));
        fs::create_dir(&root).expect("fresh control evidence root");
        let compiler = root.join("compiler");
        let poison = root.join("unowned-cache");
        let output = Command::new(&bin)
            .args([
                OsString::from("--owned-daemon-run"),
                compiler.clone().into_os_string(),
                OsString::from("--"),
            ])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rooted_controls::process_helpers::owned_compiler_case_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT", &root)
            .env("TIDEPOOL_CACHE_DIR", &poison)
            .env("TIDEPOOL_COMPILE_CACHE_DIR", &poison)
            .env("TIDEPOOL_BUILD_PRODUCTS_DIR", &poison)
            .env_remove(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .env_remove(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
            .env_remove("TIDEPOOL_EXTRACT_NO_DAEMON")
            .output()
            .expect("owned compiler frontend launches");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(compiler.join("owned-service.json")).unwrap())
                .unwrap();
        assert_eq!(report["complete"], true);
        assert!(!Path::new(report["socket_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .exists());
        assert!(!compiler.join("cache").exists());
        assert!(!poison.exists(), "inherited cache override was consumed");
        assert_eq!(report["schema"], 2);
        assert_eq!(report["action"]["exit_code"], 0);
        assert_eq!(report["acquisition"]["status"], "acquired");
        assert_eq!(report["source_settlement"]["status"], "settled");
        // The owner has completed retirement. Reuse its actual endpoint selection
        // in a fresh child to check fail-closed binding without stopping a service
        // that still belongs to a running workload.
        let stale = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rooted_controls::process_helpers::owned_compiler_case_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT", &root)
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_RETIRED", "1")
            .env(
                tidepool_extract_cmd::DAEMON_SOCKET_ENV,
                report["socket_path"].as_str().unwrap(),
            )
            .env(
                tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV,
                report["endpoint"].as_str().unwrap(),
            )
            .output()
            .unwrap();
        assert!(
            stale.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&stale.stdout),
            String::from_utf8_lossy(&stale.stderr)
        );
        let fresh_compiler = root.join("fresh-compiler");
        let fresh = Command::new(&bin)
            .arg("--owned-daemon-run")
            .arg(&fresh_compiler)
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rooted_controls::process_helpers::owned_compiler_case_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT", &root)
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_FRESH", "1")
            .env_remove(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .env_remove(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
            .env_remove("TIDEPOOL_EXTRACT_NO_DAEMON")
            .output()
            .unwrap();
        assert!(
            fresh.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&fresh.stdout),
            String::from_utf8_lossy(&fresh.stderr)
        );
        let fresh_report: serde_json::Value =
            serde_json::from_slice(&fs::read(fresh_compiler.join("owned-service.json")).unwrap())
                .unwrap();
        assert_eq!(fresh_report["complete"], true);
        assert_eq!(fresh_report["acquisition"]["status"], "acquired");
        assert_eq!(fresh_report["source_settlement"]["status"], "settled");
        assert_ne!(fresh_report["daemon_epoch"], report["daemon_epoch"]);
        assert!(!fresh_compiler.join("cache").exists());
        for index in [0, 2] {
            assert_eq!(
                fs::read(root.join(format!("request-{index}/result.prepared.cbor"))).unwrap(),
                fs::read(root.join(format!("fresh-request-{index}/result.prepared.cbor"))).unwrap(),
                "independently owned rooted services differ at request {index}"
            );
        }
        let failed_compiler = root.join("failed-compiler");
        let failed = Command::new(&bin)
            .arg("--owned-daemon-run")
            .arg(&failed_compiler)
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rooted_controls::process_helpers::owned_compiler_case_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT", &root)
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_FAIL", "1")
            .env_remove(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .env_remove(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
            .env_remove("TIDEPOOL_EXTRACT_NO_DAEMON")
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(101));
        let failed_outcome: serde_json::Value =
            serde_json::from_slice(&fs::read(failed_compiler.join("owned-service.json")).unwrap())
                .unwrap();
        assert_eq!(failed_outcome["complete"], true);
        assert_eq!(failed_outcome["action"]["exit_code"], 101);
        assert!(
            failed_compiler.join("cache").exists(),
            "failed child diagnostics must be retained"
        );
        owned_persistent_rooted_service(&bin, &stdlib_lib_dir(), &root);
        let refused = Command::new(&bin)
            .args([
                OsString::from("--owned-daemon-run"),
                root.join("refused").into_os_string(),
                OsString::from("--"),
            ])
            .arg(std::env::current_exe().unwrap())
            .env(
                tidepool_extract_cmd::DAEMON_SOCKET_ENV,
                "/tmp/unowned-compiler.sock",
            )
            .output()
            .unwrap();
        assert!(!refused.status.success());
        assert!(!root.join("refused").exists());
    }

    /// Keep the declared worker and immutable package contract, but ask that real
    /// worker to boot with a libdir outside its retained source profile. Its role
    /// probe succeeds before boot; refusal must happen after source acquisition.
    #[test]
    #[ignore = "requires the declared rooted_worker_boot_failure_test resources"]
    #[allow(
        clippy::disallowed_methods,
        reason = "actual owned compiler boot refusal control"
    )]
    fn owned_rooted_worker_rejects_outside_profile_libdir() {
        let (bin, _) = daemon_toolchain();
        let root = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!(
                "owned-compiler-boot-refusal-{}",
                std::process::id()
            ));
        fs::create_dir(&root).unwrap();
        let outside = root.join("outside-profile-libdir");
        fs::create_dir(&outside).unwrap();
        assert!(outside.is_absolute());
        let compiler = root.join("compiler");
        let marker = root.join("workload-reached");
        let output = Command::new(&bin)
            .arg("--owned-daemon-run")
            .arg(&compiler)
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rooted_controls::process_helpers::owned_compiler_case_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT", &root)
            .env("TIDEPOOL_OWNED_COMPILER_CONTROL_MARKER", &marker)
            .env("TIDEPOOL_GHC_LIBDIR", &outside)
            .env_remove(tidepool_extract_cmd::DAEMON_SOCKET_ENV)
            .env_remove(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
            .env_remove("TIDEPOOL_EXTRACT_NO_DAEMON")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            !marker.exists(),
            "boot-refused service launched its workload"
        );
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(compiler.join("owned-service.json")).unwrap())
                .unwrap();
        assert_eq!(report["acquisition"]["status"], "acquired", "{report:#}");
        assert!(
            report["endpoint"].is_null(),
            "boot refusal published readiness"
        );
        assert_eq!(report["action"]["status"], "failed");
        assert!(
            report["action"]["exit_code"].is_null(),
            "workload ran before refusal"
        );
        assert!(
            report["service_terminal"]["failures"]
                .as_array()
                .unwrap()
                .iter()
                .any(|failure| failure.as_str().unwrap().contains("WorkerBoot")),
            "{report:#}"
        );
        let daemon_stderr = fs::read_to_string(compiler.join("daemon.stderr.log")).unwrap();
        assert!(
            daemon_stderr
                .contains("declared compiler libdir is outside retained immutable sources"),
            "{daemon_stderr}"
        );
        assert_eq!(report["daemon_reap"]["status"], "reaped");
        assert_eq!(report["daemon_reap"]["success"], false);
        assert_eq!(report["service_terminal"]["workers_retired"], true);
        assert_eq!(report["service_terminal"]["socket_retired"], true);
        assert_eq!(report["source_settlement"]["status"], "settled");
        assert_eq!(report["settlement_failures"], serde_json::json!([]));
        assert_eq!(report["complete"], true);
        let receipt: serde_json::Value = serde_json::from_slice(
            &fs::read(compiler.join("package-source/receipt.json")).unwrap(),
        )
        .unwrap();
        let deployment: serde_json::Value = serde_json::from_slice(
            &fs::read(std::env::var_os("TIDEPOOL_COMPILER_DEPLOYMENT").unwrap()).unwrap(),
        )
        .unwrap();
        let identity_hex = |value: &serde_json::Value| -> String {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|byte| format!("{:02x}", byte.as_u64().unwrap()))
                .collect()
        };
        assert_eq!(
            receipt["source_id"],
            identity_hex(&deployment["package_source"]["source_id"])
        );
        assert_eq!(
            receipt["profile_id"],
            identity_hex(&deployment["package_source"]["supported_profile_id"])
        );
        assert_eq!(receipt["service_epoch"], report["daemon_epoch"]);
    }

    mod process_helpers {
        use super::*;

        #[test]
        #[ignore = "private child of the owned compiler lifecycle acceptance case"]
        #[allow(
            clippy::disallowed_methods,
            reason = "isolated owned compiler lifecycle child"
        )]
        fn owned_compiler_case_child() {
            let root = PathBuf::from(
                std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_ROOT")
                    .expect("owned control parent"),
            );
            if std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_RETIRED").is_some() {
                let error = ExtractCmd::new()
                    .unwrap()
                    .bind()
                    .err()
                    .expect("owned mode cannot fall back after retirement");
                assert!(error
                    .source
                    .to_string()
                    .contains("direct fallback is forbidden"));
                return;
            }
            if let Some(marker) = std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_MARKER") {
                fs::write(marker, b"workload reached").unwrap();
                return;
            }
            assert!(
                std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_FAIL").is_none(),
                "intentional owned compiler child failure"
            );
            if std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_WAIT").is_some() {
                fs::write(
                    root.join("owned-child-ready"),
                    std::process::id().to_string(),
                )
                .unwrap();
                std::thread::sleep(Duration::from_secs(600));
                panic!("outer timeout control did not stop the owned child");
            }
            let bin = compiler_inputs::require_compiler_executables();
            let lib = stdlib_lib_dir();
            let fresh = std::env::var_os("TIDEPOOL_OWNED_COMPILER_CONTROL_FRESH").is_some();
            let cache = root.join(if fresh {
                "fresh-compiler/cache"
            } else {
                "compiler/cache"
            });
            for (name, leaf) in [
                ("TIDEPOOL_CACHE_DIR", "tidepool"),
                ("TIDEPOOL_COMPILE_CACHE_DIR", "artifacts"),
                ("TIDEPOOL_BUILD_PRODUCTS_DIR", "products"),
            ] {
                assert_eq!(
                    PathBuf::from(std::env::var_os(name).unwrap()),
                    cache.join(leaf)
                );
            }
            let expected = ExtractCmd::new()
                .unwrap()
                .bind()
                .unwrap()
                .identity()
                .clone();
            assert_eq!(
                std::env::var(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV).unwrap(),
                expected.to_hex()
            );
            let source = root.join("OwnedControl.hs");
            let first = "module OwnedControl where\nimport Tidepool.Prelude\ndata InstanceProbe = InstanceProbe\nresult :: Int\nresult = 41\n";
            let second = "module OwnedControl where\nimport Tidepool.Prelude\ndata InstanceProbe = InstanceProbe deriving Show\ndata PrivateB = PrivateB deriving Show\nresult :: Int\nresult = 42\n";
            let mut original = None;
            let history = if fresh {
                vec![(0, first), (2, second)]
            } else {
                vec![(0, first), (1, first), (2, second), (3, first)]
            };
            for (index, text) in history {
                fs::write(&source, text).unwrap();
                let out = root.join(format!(
                    "{}request-{index}",
                    if fresh { "fresh-" } else { "" }
                ));
                let mut command = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&bin));
                command
                    .input(&source)
                    .output_dir(&out)
                    .target("result")
                    .include(&lib);
                let bound = command.bind().unwrap();
                assert_eq!(bound.identity(), &expected);
                let result = bound.execute(&command).unwrap();
                assert!(
                    result.success(),
                    "{}",
                    String::from_utf8_lossy(&result.output.stderr)
                );
                let program = fs::read(out.join("result.prepared.cbor")).unwrap();
                if index == 0 {
                    original = Some(program);
                } else if index == 2 {
                    assert_ne!(original.as_ref().unwrap(), &program);
                } else {
                    assert_eq!(original.as_ref().unwrap(), &program);
                }
            }
            fs::write(&source, "module OwnedControl where\nimport Tidepool.Prelude\nresult :: PrivateB\nresult = PrivateB\n").unwrap();
            let mut denied = ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&bin));
            denied
                .input(&source)
                .output_dir(root.join("denied"))
                .target("result")
                .include(&lib);
            let result = denied.bind().unwrap().execute(&denied).unwrap();
            assert!(
                !result.success(),
                "a previous request's private declaration leaked"
            );
            fs::write(&source, "module OwnedControl where\nimport Tidepool.Prelude\ndata InstanceProbe = InstanceProbe\nresult :: String\nresult = show InstanceProbe\n").unwrap();
            let mut denied_instance =
                ExtractCmd::with_bin(ResolvedExtractBin::assume_resolved(&bin));
            denied_instance
                .input(&source)
                .output_dir(root.join("denied-instance"))
                .target("result")
                .include(&lib);
            assert!(
                !denied_instance
                    .bind()
                    .unwrap()
                    .execute(&denied_instance)
                    .unwrap()
                    .success(),
                "a previous request's Show instance leaked"
            );
        }
    }
}
