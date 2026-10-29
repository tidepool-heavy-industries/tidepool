#!/usr/bin/env python3
"""Local runtime inputs and the owned compiler package-source lifecycle."""
from __future__ import annotations


import argparse


import atexit


import ctypes


import errno


from contextlib import contextmanager




import hashlib


import importlib.util


import json


import os


from pathlib import Path




import re


import shutil




import signal


import stat


import struct


import subprocess


import sys


import tempfile


import time




from typing import NamedTuple


HARNESS_PERFORMANCE_REPORTER = "scripts/harness-usecase-perf-report.py"


UNSET_ENVIRONMENT = (
    "TIDEPOOL_OWNED_COMPILER_SERVICE",
    "TIDEPOOL_TOOLCHAIN_STAMP", "TIDEPOOL_TOOLCHAIN_HANDSHAKE", "TIDEPOOL_CONFIG_DIR",
    "TIDEPOOL_CACHE_DIR", "TIDEPOOL_COMPILE_CACHE_DIR", "TIDEPOOL_BUILD_PRODUCTS_DIR",
    "TIDEPOOL_EXTRACT_DAEMON_SOCKET", "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT", "TIDEPOOL_COMPILER_MODULES",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID", "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH",
    "TIDEPOOL_COMPILER_DEPLOYMENT", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE", "TIDEPOOL_COMPILER_PACKAGE_PROFILE_SHA256",
    "TIDEPOOL_COMPILER_SERVICE_EPOCH", "TIDEPOOL_COMPILER_PACKAGE_SOURCE_ID",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE_ID", "TIDEPOOL_COMPILER_WORKER_INSTANCE",
    "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES",
    "TIDEPOOL_EXTRACT", "TIDEPOOL_PRELUDE_DIR", "TIDEPOOL_GHC_LIBDIR",
    "TIDEPOOL_TEST_SYSTEMD_RUN", "TIDEPOOL_TEST_SYSTEMCTL",
    "TIDEPOOL_TEST_FIXTURE_ROOT", "TIDEPOOL_RECIPE_WORKSPACE",
    "EXOMONAD_OFFLINE_RUSTC", "EXOMONAD_OFFLINE_CC",
    "EXOMONAD_EMBEDDED_ASSET_ROOT", "EXOMONAD_WORKSPACE_GITLINK", "EXOMONAD_WORKSPACE_GIT_BUNDLE", "EXOMONAD_NIX_BIN", "EXOMONAD_NIX_OFFLINE", "LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "TIDEPOOL_EXTRACT_NO_DAEMON",
)


OFFLINE_COMPILERS = ("EXOMONAD_OFFLINE_RUSTC", "EXOMONAD_OFFLINE_CC")


REQUIRED_RUNTIME_EXECUTABLES = (
    "bash", "python3", "dirname", "git", "bwrap", "tmux", "systemd-run", "systemctl", "nix", "nix-store",
    "rg", "find", "sed",
)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def write_private_json(path: Path, value: dict) -> None:
    """Atomically publish one owner receipt readable only by its Unix owner."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, temporary = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    output = None
    try:
        os.fchmod(fd, 0o600)
        output = os.fdopen(fd, "w")
        fd = None
        json.dump(value, output, indent=2, sort_keys=True)
        output.write("\n")
        output.flush()
        os.fsync(output.fileno())
        closing, output = output, None
        closing.close()
        os.replace(temporary, path)
        os.chmod(path, 0o600)
        _sync_directory(path.parent)
    except BaseException as primary:
        secondary = []
        if output is not None or fd is not None:
            try:
                if output is not None:
                    output.close()
                else:
                    os.close(fd)
            except BaseException as error:
                error.add_note("private receipt cleanup stage: close temporary output")
                secondary.append(error)
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
        except BaseException as error:
            error.add_note("private receipt cleanup stage: unlink temporary output")
            secondary.append(error)
        if secondary:
            if primary.__cause__ is not None:
                secondary.insert(0, primary.__cause__)
            raise primary from BaseExceptionGroup("private receipt cleanup failures", secondary)
        raise


def _sync_directory(path: Path) -> None:
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def process_start_identity(pid: int) -> dict:
    """Bind a local PID to this boot and its kernel start-time tick."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    if len(fields) <= 19:
        raise ValueError(f"/proc/{pid}/stat is truncated")
    return {
        "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
        "start_time_ticks": int(fields[19]),
    }


def cancel_qualification(receipt_path: Path) -> str:
    """Signal only the qualification owner bound by this private receipt."""
    if not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal"):
        raise OSError("safe qualification cancellation requires Linux pidfd support")
    def read_private_receipt():
        flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
        receipt_fd = os.open(receipt_path, flags)
        try:
            metadata = os.fstat(receipt_fd)
            if not stat.S_ISREG(metadata.st_mode):
                raise ValueError("qualification owner receipt must be a regular file")
            if metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
                raise ValueError("qualification owner receipt must be private to the current user")
            with os.fdopen(receipt_fd, "r") as source:
                receipt_fd = -1
                return json.load(source)
        finally:
            if receipt_fd >= 0:
                os.close(receipt_fd)

    receipt = read_private_receipt()
    owner = receipt.get("owner")
    if (receipt.get("schema") != 1 or not isinstance(owner, dict)
            or type(owner.get("pid")) is not int or not 0 < owner["pid"] < (1 << 31)
            or not isinstance(owner.get("start_identity"), dict)):
        raise ValueError("qualification owner receipt lacks its process identity")
    pid = owner["pid"]
    try:
        pidfd = os.pidfd_open(pid, 0)
    except ProcessLookupError:
        return "owner_already_exited"
    try:
        if process_start_identity(pid) != owner["start_identity"]:
            raise ValueError("qualification owner PID no longer matches the receipt start identity")
        current_receipt = read_private_receipt()
        current_owner = current_receipt.get("owner", {})
        if (current_owner.get("pid") != pid
                or current_owner.get("start_identity") != owner["start_identity"]):
            raise ValueError("qualification owner identity changed in the running receipt")
        if current_receipt.get("status") not in ("running", "cancellation_requested"):
            return "qualification_not_running"
        status = Path(f"/proc/{pid}/status").read_text()
        uid_line = next(line for line in status.splitlines() if line.startswith("Uid:"))
        if int(uid_line.split()[1]) != os.getuid():
            raise ValueError("qualification owner is not owned by the current user")
        try:
            signal.pidfd_send_signal(pidfd, signal.SIGTERM, None, 0)
        except ProcessLookupError:
            return "owner_already_exited"
        return "signal_sent"
    finally:
        os.close(pidfd)


def _forward_runner_signal(process, identity: dict | None, signum: int) -> str:
    if process.poll() is not None:
        return "runner_already_exited"
    if identity is None:
        return "runner_identity_unavailable"
    try:
        if process_start_identity(process.pid) != identity:
            return "runner_identity_mismatch"
    except (OSError, ValueError):
        return "runner_identity_unavailable"
    try:
        os.kill(process.pid, signum)
    except ProcessLookupError:
        return "runner_already_exited"
    except OSError:
        return "forward_failed"
    return "forwarded"


class _QualificationSignalOwner:
    """Keep cancellation ownership through publication of the runner result."""

    def __init__(self):
        self.depth = 0
        self.phase = "running"
        self.process = None
        self.runner_identity = None
        self.receipt = None
        self.receipt_path = None
        self.dirty = False

    def bind(self, receipt_path: Path, receipt: dict) -> None:
        self.receipt_path = receipt_path
        self.receipt = receipt
        receipt["owner_state"] = self.phase

    def runner_started(self, process, identity: dict | None) -> None:
        self.process = process
        self.runner_identity = identity

    def request(self, signum: int) -> None:
        event = {"signal": signum, "name": signal.Signals(signum).name,
                 "forwarding_status": "pending"}
        if self.receipt is not None:
            self.receipt.setdefault("cancellation_requests", []).append(event)
            self.dirty = True
        if self.phase in ("reaped", "published"):
            event["forwarding_status"] = "runner_already_exited"
        elif self.process is not None:
            event["forwarding_status"] = _forward_runner_signal(
                self.process, self.runner_identity, signum)

    def persist_dirty(self) -> None:
        while self.dirty and self.receipt_path is not None:
            self.dirty = False
            try:
                write_private_json(self.receipt_path, self.receipt)
            except OSError:
                self.dirty = True
                return


_active_qualification_signal_owner = None
_qualification_signal_handlers = None


def _acquire_qualification_signal_owner():
    global _active_qualification_signal_owner, _qualification_signal_handlers
    owner = _active_qualification_signal_owner
    if owner is None:
        owner = _QualificationSignalOwner()

        def forward(signum, _frame):
            owner.request(signum)

        prior_handlers = {}
        try:
            for signum in (signal.SIGINT, signal.SIGTERM):
                prior_handlers[signum] = signal.signal(signum, forward)
        except BaseException:
            for signum, handler in prior_handlers.items():
                signal.signal(signum, handler)
            raise
        _active_qualification_signal_owner = owner
        _qualification_signal_handlers = prior_handlers
    owner.depth += 1
    return owner


def _release_qualification_signal_owner(owner) -> None:
    global _active_qualification_signal_owner, _qualification_signal_handlers
    owner.depth -= 1
    if owner.depth:
        return
    owner.persist_dirty()
    for signum, handler in (_qualification_signal_handlers or {}).items():
        signal.signal(signum, handler)
    _qualification_signal_handlers = None
    _active_qualification_signal_owner = None


@contextmanager
def qualification_signal_owner():
    """Acquire the process signal owner, reusing it across nested API scopes."""
    owner = _acquire_qualification_signal_owner()
    try:
        yield owner
    finally:
        _release_qualification_signal_owner(owner)


def run_owned_qualification_runner(command: list[str], environment: dict, stdout, stderr,
                                   receipt_path: Path, descriptor_path: Path,
                                   descriptor: dict, cohort: str) -> tuple[subprocess.CompletedProcess, dict]:
    """Own the isolated runner until its retained result and cleanup are observable."""
    with qualification_signal_owner() as signal_owner:
        return _run_owned_qualification_runner(command, environment, stdout, stderr,
                                               receipt_path, descriptor_path,
                                               descriptor, cohort, signal_owner)


def _run_owned_qualification_runner(command: list[str], environment: dict, stdout, stderr,
                                    receipt_path: Path, descriptor_path: Path,
                                    descriptor: dict, cohort: str,
                                    signal_owner: _QualificationSignalOwner) -> tuple[subprocess.CompletedProcess, dict]:
    owner_pid = os.getpid()
    receipt = {
        "schema": 1,
        "status": "starting",
        "descriptor": str(descriptor_path.absolute()),
        "descriptor_sha256": sha256(descriptor_path),
        "source_oid": descriptor["source_oid"],
        "harness_revision": descriptor["harness_revision"],
        "cohort": cohort,
        "output_directory": str(receipt_path.parent),
        "owner": {"pid": owner_pid, "start_identity": process_start_identity(owner_pid)},
        "runner": None,
        "cancellation_requests": [],
        "runner_reaped": False,
        "owner_state": "running",
    }
    os.chmod(receipt_path.parent, 0o700)
    write_private_json(receipt_path, receipt)
    process = None
    runner_identity = None
    cancellation_requests = receipt["cancellation_requests"]
    published_request_count = 0
    signal_owner.bind(receipt_path, receipt)

    publication_failure = None

    def publish_receipt():
        nonlocal publication_failure
        try:
            write_private_json(receipt_path, receipt)
        except BaseException as error:
            publication_failure = error
            receipt["receipt_publication_error"] = {
                "type": type(error).__name__, "message": str(error),
                "errno": getattr(error, "errno", None),
                "observed_owner_state": receipt["owner_state"],
            }
            raise

    def publish_request_state():
        nonlocal published_request_count
        generation = len(cancellation_requests)
        publish_receipt()
        published_request_count = generation

    try:
        process = subprocess.Popen(command, env=environment, stdout=stdout, stderr=stderr,
                                   start_new_session=True)
        try:
            runner_identity = process_start_identity(process.pid)
        except (OSError, ValueError):
            runner_identity = None
        receipt["runner"] = {"pid": process.pid, "start_identity": runner_identity}
        signal_owner.runner_started(process, runner_identity)
        if runner_identity is None:
            # Keep ownership with this exact Popen child even if procfs could
            # not provide the stronger externally verifiable identity.
            process.send_signal(signal.SIGTERM)
            receipt["status"] = "runner_identity_unavailable"
            receipt["error"] = "could not bind runner PID to boot and start identity"
            try:
                process.wait(timeout=5)
                receipt["runner_reaped"] = True
            except subprocess.TimeoutExpired:
                receipt["runner_reap_status"] = "unconfirmed"
            publish_receipt()
            raise RuntimeError(receipt["error"])
        receipt["status"] = "running"
        publish_receipt()
        for event in cancellation_requests:
            if event["forwarding_status"] in ("pending", "runner_identity_unavailable"):
                event["forwarding_status"] = _forward_runner_signal(process, runner_identity,
                                                                      event["signal"])
        if any(event["forwarding_status"] == "forwarded" for event in cancellation_requests):
            receipt["status"] = "cancellation_requested"
            publish_request_state()
        while True:
            try:
                returncode = process.wait(timeout=0.2)
                break
            except subprocess.TimeoutExpired:
                has_forwarded_request = any(event["forwarding_status"] == "forwarded"
                                            for event in cancellation_requests)
                state_changed = (len(cancellation_requests) != published_request_count
                                 or has_forwarded_request and receipt["status"] != "cancellation_requested")
                if state_changed:
                    if has_forwarded_request:
                        receipt["status"] = "cancellation_requested"
                    publish_request_state()
        receipt["runner_reaped"] = True
        receipt["runner_exit_code"] = returncode
        signal_owner.phase = "reaped"
        receipt["owner_state"] = "reaped"
        confirmed_interruptions = [
            event for event in cancellation_requests
            if event["forwarding_status"] == "forwarded"
            and returncode == 128 + event["signal"]
        ]
        receipt["confirmed_interruptions"] = confirmed_interruptions
        receipt["status"] = "interrupted" if confirmed_interruptions else "finished"
        receipt["interruption_signal"] = (confirmed_interruptions[0]["signal"]
                                           if confirmed_interruptions else None)
        publish_receipt()
        return subprocess.CompletedProcess(command, returncode), receipt
    except BaseException as error:
        publication_failed = publication_failure is error
        receipt["failure_stage"] = ("receipt_publication" if publication_failed else
                                    "completion_assessment" if receipt["runner_reaped"] else
                                    "runner_spawn_or_wait")
        if not receipt["runner_reaped"]:
            signal_owner.phase = "failed"
            receipt["owner_state"] = "failed"
            receipt["status"] = ("receipt_publication_failed" if publication_failed else
                                 "runner_spawn_or_wait_failed")
        receipt["error"] = f"{type(error).__name__}: {error}"
        if process is not None and not receipt["runner_reaped"]:
            receipt["runner"] = {"pid": process.pid, "start_identity": runner_identity}
            if process.poll() is None:
                status = _forward_runner_signal(process, runner_identity, signal.SIGTERM)
                receipt["failure_cleanup_signal_status"] = status
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    receipt["runner_reap_status"] = "unconfirmed"
            receipt["runner_reaped"] = process.poll() is not None
            if receipt["runner_reaped"]:
                receipt["runner_exit_code"] = process.returncode
            elif receipt.get("runner_reap_status") is None:
                receipt["runner_reap_status"] = "unconfirmed"
        elif process is None:
            receipt["runner_reap_status"] = "not_started"
        if receipt["runner_reaped"]:
            signal_owner.phase = "reaped"
            receipt["owner_state"] = "reaped"
            receipt.setdefault("runner_exit_code", process.returncode)
        receipt["cancellation_requests"] = cancellation_requests
        try:
            write_private_json(receipt_path, receipt)
        except BaseException as publication_error:
            publication_error.add_note("qualification failure receipt publication failed")
            secondary = ([error.__cause__] if error.__cause__ is not None else []) + [publication_error]
            raise error from BaseExceptionGroup("qualification receipt secondary failures", secondary)
        raise


def inventory(root: Path, excluded=()) -> dict:
    """Bind copied bytes and declared immutable closure references, including modes."""
    entries = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if relative in excluded:
            continue
        if path.is_symlink():
            resolved = path.resolve(strict=True)
            if not (resolved.is_relative_to(root) or str(resolved).startswith("/nix/store/")):
                raise ValueError(f"runtime input escapes the bundle and declared Nix closure: {path} -> {resolved}")
            item = {"kind": "symlink", "target": os.readlink(path), "resolved": str(resolved)}
            if resolved.is_file():
                item.update(sha256=sha256(resolved), bytes=resolved.stat().st_size)
        elif path.is_file():
            item = {"kind": "file", "sha256": sha256(path), "bytes": path.stat().st_size,
                    "executable": bool(path.stat().st_mode & 0o111)}
        elif path.is_dir():
            item = {"kind": "directory"}
        else:
            raise ValueError(f"unsupported runtime input: {path}")
        entries[relative] = item
    return entries


def digest_inventory(entries: dict) -> str:
    return hashlib.sha256(json.dumps(entries, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def nix_path(path: Path) -> Path:
    resolved = path.resolve(strict=True)
    if not str(resolved).startswith("/nix/store/"):
        raise ValueError(f"toolchain inputs must be declared immutable Nix paths: {path}")
    return resolved


def native_runtime_tools(path: Path) -> Path:
    """Validate the executable closure used by the supported native runtime."""
    tools = nix_path(path)
    for name in REQUIRED_RUNTIME_EXECUTABLES:
        executable = tools / "bin" / name
        if not executable.is_file() or not os.access(executable, os.X_OK):
            raise ValueError(f"declared native runtime tools lack executable {name}: {executable}")
        nix_path(executable)
    return tools


def store_root(path: Path) -> Path:
    return Path(*nix_path(path).parts[:4])


_package_child_libc = None


def _package_subprocess(command, *, stdout_only=False, **options):
    """Run one direct package-provider child with its actual parent's lifetime.

    The sealed provider is synchronous. Python preexec hooks are unsafe with
    other threads, so refuse before fork if the kernel observes another thread.
    The normal subprocess owner still waits, including its timeout kill/wait.
    Parent death only kills this direct child: it proves neither an observed
    reap nor cancellation of requests already sent to the shared Nix daemon.
    """
    global _package_child_libc
    if sys.platform != "linux":
        raise OSError("package-provider child ownership requires Linux")
    if "preexec_fn" in options or "executable" in options or options.get("shell"):
        raise ValueError("package-provider child must execute its exact declared program")
    if not command or not os.path.isabs(executable := os.fspath(command[0])):
        raise ValueError("package-provider child requires its declared absolute executable")
    if _package_child_libc is None:
        library = ctypes.CDLL(None, use_errno=True)
        library.prctl.argtypes = [ctypes.c_int, ctypes.c_ulong, ctypes.c_ulong,
                                  ctypes.c_ulong, ctypes.c_ulong]
        library.prctl.restype = ctypes.c_int
        library.getppid.argtypes = []
        library.getppid.restype = ctypes.c_int
        _package_child_libc = library
    library = _package_child_libc
    if len(os.listdir("/proc/self/task")) != 1:
        raise RuntimeError("package-provider child spawn requires one kernel thread")
    parent = os.getpid()

    def inherit_parent_lifetime():
        # Linux clears this setting at fork. Arm before checking the captured
        # parent, so parent exit on either side of prctl prevents execution.
        if library.prctl(1, signal.SIGKILL, 0, 0, 0) != 0 or library.getppid() != parent:
            os._exit(125)
        try:
            metadata = os.stat(executable)
            if (not stat.S_ISREG(metadata.st_mode)
                    or metadata.st_mode & (stat.S_ISUID | stat.S_ISGID)):
                os._exit(126)
            try:
                os.getxattr(executable, "security.capability")
            except OSError as error:
                if error.errno not in (errno.ENODATA, errno.ENOTSUP):
                    os._exit(126)
            else:
                # Privileged exec can clear PDEATHSIG. Declared nix-store is
                # unprivileged; special exec and later credential changes are
                # outside this direct-child lifetime contract.
                os._exit(126)
        except OSError:
            os._exit(126)

    if not options.get("capture_output"):
        options.setdefault("stderr", subprocess.PIPE)
    operation = subprocess.check_output if stdout_only else subprocess.run
    return operation(command, preexec_fn=inherit_parent_lifetime, **options)


def nix_metadata(tools: Path, roots: list[str]) -> dict:
    executable = str(tools / "bin/nix-store")
    closure = sorted(set(_package_subprocess(
        [executable, "--query", "--requisites", *roots], stdout_only=True, text=True, timeout=60).splitlines()))
    hashes = _package_subprocess(
        [executable, "--query", "--hash", *closure], stdout_only=True, text=True, timeout=60).splitlines()
    if len(hashes) != len(closure) or not closure or any(not value.startswith("sha256:") for value in hashes):
        raise ValueError("declared Nix closure lacks complete SHA-256 NAR evidence")
    return {"roots": roots, "closure": closure, "nar_hashes": dict(zip(closure, hashes))}


def pin_nix_closure(root: Path, tools: Path, selected: list[Path]) -> tuple[dict, list[dict]]:
    roots = sorted({str(owner) for path in selected for owner in _package_nix_roots(path)})
    pinned = []
    plan = root / "share/exomonad/closure-retention.json"
    retention = {"schema": 1, "kind": "native-runtime-root-retention", "status": "acquiring",
                 "roots": [{"path": str(root / "share/exomonad/gc-roots" / hashlib.sha256(value.encode()).hexdigest()),
                            "store_path": value, "status": "planned"} for value in roots]}
    write_private_json(plan, retention)
    for selected_root in roots:
        target = root / "share/exomonad/gc-roots" / hashlib.sha256(selected_root.encode()).hexdigest()
        target.parent.mkdir(parents=True, exist_ok=True)
        command = [str(tools / "bin/nix-store"), "--add-root", str(target), "--indirect", "--realise", selected_root]
        _package_subprocess(command, check=True, capture_output=True, timeout=60)
        if not _package_root_present({"path": str(target), "store_path": selected_root}):
            raise ValueError(f"Nix did not retain the requested deployment root: {target}")
        pinned.append({"path": str(target), "store_path": selected_root, "command": command, "exit_code": 0})
        next(item for item in retention["roots"] if item["store_path"] == selected_root)["status"] = "registered"
        write_private_json(plan, retention)
    verify_registered_gc_roots(tools, pinned)
    retention["status"] = "retained"
    write_private_json(plan, retention)
    return nix_metadata(tools, roots), pinned


PACKAGE_PROFILE_LIMIT = 16 * 1024 * 1024


PACKAGE_PROFILE_DOMAIN = b"Tidepool GHC supported package profile v2\0"


PACKAGE_SOURCE_DOMAIN = b"Tidepool compiler service package source v1\0"


PACKAGE_ROOTED_ENVIRONMENT = (
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE", "TIDEPOOL_COMPILER_PACKAGE_PROFILE_SHA256",
    "TIDEPOOL_COMPILER_SERVICE_EPOCH", "TIDEPOOL_COMPILER_PACKAGE_SOURCE_ID",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE_ID", "TIDEPOOL_COMPILER_WORKER_INSTANCE",
)


class _PackageProfileReader:
    def __init__(self, body: bytes):
        if len(body) > PACKAGE_PROFILE_LIMIT:
            raise ValueError(f"package profile has {len(body)} bytes; bound {PACKAGE_PROFILE_LIMIT}")
        self.body, self.position = body, 0

    def take(self, size: int) -> bytes:
        end = self.position + size
        if end > len(self.body):
            raise ValueError("truncated package profile")
        value, self.position = self.body[self.position:end], end
        return value

    def count(self, minimum_bytes: int) -> int:
        count = struct.unpack("<I", self.take(4))[0]
        if count > (len(self.body) - self.position) // minimum_bytes:
            raise ValueError("package profile count exceeds remaining bytes")
        return count

    def text(self) -> str:
        size = struct.unpack("<I", self.take(4))[0]
        value = self.take(size).decode("utf-8")
        if not value or "\0" in value:
            raise ValueError("empty or NUL-containing package profile field")
        return value

    def finish(self) -> None:
        if self.position != len(self.body):
            raise ValueError("trailing package profile bytes")


def _package_frame(value: bytes | str) -> bytes:
    value = value.encode() if isinstance(value, str) else value
    return struct.pack("<I", len(value)) + value


def package_profile_facts(body: bytes) -> dict:
    """Read the actual worker's closed GHC facts; never guess package.conf expansion."""
    reader = _PackageProfileReader(body)
    if reader.take(8) != b"TPGHC002":
        raise ValueError("unsupported GHC package profile")
    result = dict(zip(("ghc_version", "target", "libdir", "global_database"),
                      (reader.text() for _ in range(4))))
    units = []
    for _ in range(reader.count(24)):
        unit = {"unit_id": reader.text(), "abi": reader.text()}
        for field in ("import_dirs", "static_library_dirs", "dynamic_library_dirs", "include_dirs"):
            unit[field] = [reader.text() for _ in range(reader.count(5))]
        units.append(unit)
    reader.finish()
    if not units or [u["unit_id"] for u in units] != sorted({u["unit_id"] for u in units}):
        raise ValueError("GHC package profile requires nonempty sorted unique actual units")
    result["units"] = units
    return result


def _package_nix_roots(path: Path) -> list[Path]:
    """Retain each immutable alias owner as well as its target; no mutable hops."""
    pending = path.parts
    if pending[:3] != ("/", "nix", "store") or len(pending) < 4:
        raise ValueError(f"supported package path is outside immutable Nix storage: {path}")
    pending, current, roots, links = list(pending[3:]), Path("/nix/store"), set(), 0
    while pending:
        component = pending.pop(0)
        if component == "..":
            if current == Path("/nix/store"):
                raise ValueError(f"supported package alias crosses mutable storage: {path}")
            current = current.parent
            continue
        current /= component
        roots.add(Path(*current.parts[:4]))
        info = current.lstat()
        if stat.S_ISLNK(info.st_mode):
            links += 1
            if links > 40:  # Linux pathname-resolution symlink limit.
                raise ValueError(f"supported package path exceeds symlink resolution limit: {path}")
            target = Path(os.readlink(current))
            if target.is_absolute():
                if target.parts[:3] != ("/", "nix", "store") or len(target.parts) < 4:
                    raise ValueError(f"supported package alias crosses mutable storage: {current}")
                pending = list(target.parts[3:]) + pending
                current = Path("/nix/store")
            else:
                pending = list(target.parts) + pending
                current = current.parent
        elif pending and not stat.S_ISDIR(info.st_mode):
            raise ValueError(f"supported package path traverses a non-directory: {current}")
    if len(current.parts) < 4:
        raise ValueError(f"supported package path names the whole Nix store: {path}")
    return sorted(roots)


def _package_profile_paths(facts: dict) -> list[Path]:
    values = [facts["libdir"], facts["global_database"]]
    values += [path for unit in facts["units"]
               for field in ("import_dirs", "static_library_dirs", "dynamic_library_dirs", "include_dirs")
               for path in unit[field]]
    result = []
    for value in values:
        path = Path(value)
        result.extend(_package_nix_roots(path))
    # GHC's fixed settings file may be an immutable Nix symlink. Its issuer
    # path and canonical target are both covered; mutable/external aliases fail.
    settings = Path(facts["libdir"]) / "settings"
    result.extend(_package_nix_roots(settings))
    return result


def _package_environment(ghc_libdir: Path) -> dict:
    for name in ("LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH"):
        if os.environ.get(name):
            raise ValueError(f"supported package profile refuses ambient {name}")
    environment = execution_environment({"environment": {"TIDEPOOL_GHC_LIBDIR": str(ghc_libdir)}})
    for name in (*PACKAGE_ROOTED_ENVIRONMENT, "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256", "LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH"):
        environment.pop(name, None)
    return environment


def _package_loader_roots(programs: list[Path], environment: dict) -> list[Path]:
    result = []
    for program in programs:
        interpreter = elf_interpreter(program)
        if interpreter is None:
            continue
        loader = nix_path(Path(interpreter))
        result.extend(_package_nix_roots(Path(interpreter)))
        loaded = _package_subprocess([str(loader), "--list", str(program)], env=environment,
                                capture_output=True, text=True, check=True, timeout=60)
        if "not found" in loaded.stdout:
            raise ValueError(f"unresolved supported package loader dependency: {program}")
        for match in re.finditer(r"(?:=>\s+)?(/[^\s]+)\s+\(0x", loaded.stdout):
            result.extend(_package_nix_roots(Path(match[1])))
    return result


def _package_nar_bytes(tools: Path, closure: list[str]) -> int:
    values = _package_subprocess([str(tools / "bin/nix-store"), "--query", "--size", *closure],
                                 stdout_only=True, text=True, timeout=60).splitlines()
    if len(values) != len(closure) or any(not value.isdecimal() for value in values):
        raise ValueError("package closure lacks complete NAR serialized size evidence")
    return sum(map(int, values))


def _package_source_id(record: dict) -> str:
    facts = {key: value for key, value in record.items() if key != "source_id"}
    return hashlib.sha256(PACKAGE_SOURCE_DOMAIN + _canonical_json(facts)).hexdigest()


def declare_compiler_service_source(args) -> Path:
    """Declare one supported profile. Retention starts only at actual service acquisition."""
    tools, libdir = native_runtime_tools(args.runtime_tools), nix_path(args.ghc_libdir)
    frontend, worker = args.frontend.resolve(strict=True), args.worker.resolve(strict=True)
    output = args.output.absolute()
    if output != output.resolve():
        raise ValueError("compiler service declaration requires a canonical final output path")
    output.mkdir(parents=True, exist_ok=False)
    environment = _package_environment(libdir)
    authority_path = output / "compiler-deployment.json"
    _package_subprocess([str(frontend), "--compiler-deployment-manifest", str(authority_path)],
                        env={**environment, "TIDEPOOL_EXTRACT_WORKER": str(worker)},
                        check=True, capture_output=True, timeout=60)
    authority = json.loads(authority_path.read_text())
    if (authority.get("schema") != 2 or authority.get("package_source") != {"kind": "observation-only"}
            or any(authority.get(key) != str(value) for key, value in
            (("frontend_path", frontend), ("worker_path", worker), ("ghc_libdir", libdir)))):
        raise ValueError("compiler service declaration does not match actual frontend/worker/libdir")
    with tempfile.TemporaryFile() as captured:
        _package_subprocess([str(worker), "--capture-supported-package-profile-v2"], env=environment,
                       stdout=captured, check=True, timeout=120)
        captured.seek(0)
        body = captured.read(PACKAGE_PROFILE_LIMIT + 1)
    facts = package_profile_facts(body)
    if facts["libdir"] != str(libdir):
        raise ValueError("captured GHC profile used another libdir")
    selected = _package_profile_paths(facts)
    selected += [tools]
    # The configured compiler's own iserv participates in package/native loading.
    iserv = libdir.parent / "bin/ghc-iserv"
    if not iserv.is_file():
        raise ValueError(f"supported compiler lacks its fixed ghc-iserv: {iserv}")
    selected += [*_package_nix_roots(iserv), *_package_loader_roots([frontend, worker, iserv], environment)]
    python = nix_path(tools / "bin/python3")
    python_roots = _package_nix_roots(python)
    if len(python_roots) != 1:
        raise ValueError("provider Python requires one canonical Nix object")
    provider_guard = str(python_roots[0])
    roots = sorted({provider_guard, *(str(root) for path in selected for root in _package_nix_roots(path))})
    # TPSPF001 admits canonical top-level objects; aliases within those objects
    # retain their source and target roots through the single route validator.
    if any(Path(root).resolve(strict=True) != Path(root) for root in roots):
        raise ValueError("supported package profile requires canonical top-level Nix objects")
    closure = nix_metadata(tools, roots)
    if any(Path(root).resolve(strict=True) != Path(root) for root in closure["closure"]):
        raise ValueError("supported package profile requires canonical top-level closure objects")
    wrapper = (b"TPSPF001" + _package_frame(body) + struct.pack("<I", len(closure["closure"]))
               + b"".join(_package_frame(path) for path in closure["closure"]))
    if len(wrapper) > PACKAGE_PROFILE_LIMIT:
        raise ValueError(f"package profile wrapper has {len(wrapper)} bytes; bound {PACKAGE_PROFILE_LIMIT}")
    profile = output / "compiler-package-profile-v1"
    profile.write_bytes(wrapper)
    profile_hash = sha256(profile)
    profile_store = _package_subprocess(
        [str(tools / "bin/nix-store"), "--print-fixed-path", "sha256", profile_hash, profile.name],
        stdout_only=True, text=True, timeout=60).strip()
    if not re.fullmatch(r"/nix/store/[a-z0-9]{32}-compiler-package-profile-v1", profile_store):
        raise ValueError("Nix did not predict the immutable package profile path")
    provider = output / "qualification.py"
    shutil.copyfile(Path(__file__).resolve(), provider)
    record = {
        "schema": 2, "kind": "compiler-service-package-source", "build_profile": args.profile,
        "frontend_path": str(frontend), "frontend_sha256": sha256(frontend),
        "worker_path": str(worker), "worker_sha256": sha256(worker),
        "producer_identity": authority["producer_identity"],
        "consumed_worker_identity": authority["consumed_worker_identity"],
        "ghc_libdir": str(libdir), "runtime_tools": str(tools),
        "provider_path": str(provider), "provider_sha256": sha256(provider),
        "python_path": str(python), "provider_guard_store_path": provider_guard,
        "python_sha256": sha256(python),
        "profile_path": str(profile), "profile_sha256": profile_hash,
        "profile_store_path": profile_store,
        "profile_id": hashlib.sha256(PACKAGE_PROFILE_DOMAIN + body).hexdigest(),
        "capture_bytes": len(body), "profile_bytes": len(wrapper), "profile_bound_bytes": PACKAGE_PROFILE_LIMIT,
        "nix_closure": closure, "acquisition_roots": sorted({*roots, provider_guard, profile_store}),
        "nar_serialized_bytes": _package_nar_bytes(tools, closure["closure"]),
    }
    record["declaration"] = {"kind": "declared-native-configuration"}
    record["source_id"] = _package_source_id(record)
    record_path = output / "compiler-service-source.json"
    write_json(record_path, record)
    configuration = (b"TPSCF002" + bytes([0]) + _package_frame(record["python_path"])
                     + bytes.fromhex(record["python_sha256"])
                     + _package_frame(str(provider)) + bytes.fromhex(record["provider_sha256"])
                     + _package_frame(str(record_path))
                     + bytes.fromhex(sha256(record_path)) + bytes.fromhex(record["source_id"])
                     + bytes.fromhex(record["profile_id"]))
    (output / "compiler-service-source.bin").write_bytes(configuration)
    configuration_hash = hashlib.sha256(configuration).hexdigest()
    (output / "compiler-service-source.sha256").write_text(configuration_hash + "\n")
    authority.update(schema=2, package_source={
        "kind": "rooted", "source_id": list(bytes.fromhex(record["source_id"])),
        "supported_profile_id": list(bytes.fromhex(record["profile_id"])),
        "launch_configuration_sha256": list(bytes.fromhex(configuration_hash)),
    })
    write_json(authority_path, authority)
    return authority_path


def _package_digest(value: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None or value == "0" * 64:
        raise ValueError("package source requires a nonzero lowercase SHA-256 identity")
    return value


def _private_package_directory(path: Path) -> Path:
    if not path.is_absolute() or path != path.resolve(strict=True):
        raise ValueError("package source owner directory must be canonical")
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("package source owner directory must be private to the current Unix owner")
    return path


def _private_package_record(path: Path) -> dict:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("package source receipt must be a private regular owner file")
    return json.loads(path.read_text())


def _verify_package_source_record(args) -> tuple[dict, Path]:
    record_path = args.record.resolve(strict=True)
    if sha256(record_path) != _package_digest(args.record_sha256):
        raise ValueError("compiler package source record changed")
    record = json.loads(record_path.read_text())
    if (record.get("schema") != 2 or record.get("kind") != "compiler-service-package-source"
            or record.get("source_id") != _package_digest(args.source_id)
            or record.get("profile_id") != _package_digest(args.profile_id)
            or _package_source_id(record) != args.source_id):
        raise ValueError("compiler package source association mismatch")
    declaration = record.get("declaration")
    if declaration != {"kind": "declared-native-configuration"}:
        raise ValueError("unsupported compiler package source declaration")
    for path_key, seal_key in (("frontend_path", "frontend_sha256"), ("worker_path", "worker_sha256"),
                               ("provider_path", "provider_sha256"), ("profile_path", "profile_sha256")):
        if sha256(Path(record[path_key])) != record[seal_key]:
            raise ValueError(f"compiler package source input changed: {path_key}")
    tools = native_runtime_tools(Path(record["runtime_tools"]))
    if nix_metadata(tools, record["nix_closure"]["roots"]) != record["nix_closure"]:
        raise ValueError("compiler package source Nix closure changed")
    _package_environment(Path(record["ghc_libdir"]))
    return record, tools


def _package_root_present(item: dict) -> bool:
    target = Path(item["path"])
    try:
        info = target.lstat()
    except FileNotFoundError:
        return False
    if not stat.S_ISLNK(info.st_mode) or target.readlink() != Path(item["store_path"]):
        raise ValueError(f"package root is not the issued exact symlink: {target}")
    _package_nix_roots(Path(item["store_path"]))
    return True


def _settle_preboot_package_roots(state: dict, plan: Path) -> tuple[str, list[str], list[str]]:
    """Settle only the exact immutable attempt scope before a receipt is issued."""
    cleanup, publication = [], []
    try:
        directory = plan.parent / "gc-roots"
        try:
            _private_package_directory(directory)
        except FileNotFoundError:
            # Every planned root is observed independently below; this is only
            # the optional directory-sync obligation before first registration.
            directory = None
        present = [item for item in state["roots"] if _package_root_present(item)]
    except BaseException as error:
        cleanup.append(_package_failure(error))
    else:
        # Failed unlink or sync does not prevent independent safe settlement.
        for item in present:
            try:
                Path(item["path"]).unlink()
            except BaseException as error:
                cleanup.append(_package_failure(error))
        if directory is not None:
            try:
                _sync_directory(directory)
            except BaseException as error:
                cleanup.append(_package_failure(error))
    if cleanup:
        state.update(status="retained-unknown", cleanup_failure=cleanup)
    else:
        for item in state["roots"]:
            item["state"] = "preboot-released"
        state["status"] = "preboot-released"
    try:
        write_private_json(plan, state)
    except BaseException as error:
        publication.append(_package_failure(error))
    return state["status"].replace("-", "_"), cleanup, publication


def _package_failure(error: BaseException) -> str:
    """Bounded diagnostics retain the exact command and status of subprocess failures."""
    message = type(error).__name__ + ": " + str(error)
    if isinstance(error, subprocess.CalledProcessError):
        # Keep stderr independently budgeted even for closure-sized argv lists.
        message = type(error).__name__ + "; status=" + str(error.returncode)
        message += "; argv=" + repr(error.cmd)[:8192]
        stderr = error.stderr or b""
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", errors="replace")
        message += "; stderr=" + stderr[:4096]
    return message[:16384]


def _retain_package_failure(args, error: BaseException) -> tuple[str, list[str]]:
    primary = _package_failure(error)
    path = args.owner_directory / "package-provider.failure.json"
    evidence = {"schema": 1, "kind": "compiler-service-provider-failure",
                "exception": type(error).__name__, "message": str(error)[:16384],
                "stderr_log": str(args.owner_directory / "package-provider.stderr")}
    if isinstance(error, (subprocess.CalledProcessError, subprocess.TimeoutExpired)):
        command = error.cmd
        evidence["argv"] = [str(item) for item in command] if isinstance(command, (list, tuple)) else command
        if isinstance(error, subprocess.CalledProcessError):
            evidence["returncode"] = error.returncode
        else:
            evidence["timeout_seconds"] = error.timeout
        stderr = error.stderr or b""
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", errors="replace")
        evidence["stderr"] = stderr[:4096]
    try:
        write_private_json(path, evidence)
        return primary + "; diagnostics=" + str(path) + "; sha256=" + sha256(path), []
    except BaseException as publication_error:
        return primary, [_package_failure(publication_error)]


def _package_reference(path: Path) -> dict:
    return {"path": str(path), "sha256": list(bytes.fromhex(sha256(path)))}


def _package_attempt(args) -> tuple[dict, dict]:
    owner = _private_package_directory(args.owner_directory)
    path = args.attempt.absolute()
    if path != owner / "compiler-service-source.attempt.json" or sha256(path) != _package_digest(args.attempt_sha256):
        raise ValueError("compiler package acquisition attempt identity differs")
    attempt = _private_package_record(path)
    expected = {"schema": 1, "kind": "compiler-service-package-acquisition-attempt",
                "owner_directory": str(owner), "service_epoch": _package_digest(args.service_epoch),
                "source_id": _package_digest(args.source_id), "profile_id": _package_digest(args.profile_id),
                "source_record_sha256": _package_digest(args.record_sha256),
                "source_record": str(args.record)}
    if any(attempt.get(key) != value for key, value in expected.items()):
        raise ValueError("compiler package acquisition attempt association differs")
    _package_digest(attempt["attempt_id"])
    _package_digest(attempt["launch_configuration_sha256"])
    roots = attempt.get("roots")
    if not isinstance(roots, list) or not roots:
        raise ValueError("compiler package attempt lacks its exact root scope")
    for item in roots:
        value = item["store_path"]
        expected_path = owner / "package-source/gc-roots" / hashlib.sha256(value.encode()).hexdigest()
        if item != {"path": str(expected_path), "store_path": value}:
            raise ValueError("compiler package attempt has another root scope")
    if len({item["store_path"] for item in roots}) != len(roots):
        raise ValueError("compiler package attempt repeats a root")
    return attempt, _package_reference(path)


def acquire_compiler_service_source(args) -> bytes:
    """One bounded provider frame; mutable progress never supplies authority."""
    try:
        attempt, reference = _package_attempt(args)
    except BaseException as error:
        payload = _canonical_json({"status": "unknown", "attempt": None, "failure": _package_failure(error)})
        return b"TPSAO001" + struct.pack("<I", len(payload)) + payload
    root = args.owner_directory / "package-source"
    no_roots = False
    phase = {"mutation_started": False}
    try:
        try:
            root.lstat()
        except FileNotFoundError:
            no_roots = True
        else:
            raise ValueError("compiler package acquisition owner is already populated")
        receipt, publication = _acquire_compiler_service_source(args, attempt, phase)
        observation = {"status": "acquired", "attempt": reference,
                       "receipt": _package_reference(receipt),
                       "profile": {"path": attempt["profile_store_path"],
                                   "sha256": list(bytes.fromhex(attempt["profile_sha256"]))}, "publication": publication}
    except BaseException as error:
        settlement = getattr(error, "package_settlement", "no_roots_issued" if no_roots and not phase["mutation_started"] else "retained_unknown")
        primary, diagnostic_publication = _retain_package_failure(args, error)
        observation = {"status": "refused", "attempt": reference, "primary": primary,
                       "settlement": settlement,
                       "cleanup": getattr(error, "package_cleanup", []),
                       "publication": [*getattr(error, "package_publication", []), *diagnostic_publication]}
    payload = _canonical_json(observation)
    if len(payload) > 65536:
        raise ValueError("compiler package acquisition outcome exceeds 64 KiB")
    return b"TPSAO001" + struct.pack("<I", len(payload)) + payload


def _acquire_compiler_service_source(args, attempt: dict, phase: dict) -> tuple[Path, list[str]]:
    record, tools = _verify_package_source_record(args)
    epoch = _package_digest(args.service_epoch)
    owner = _private_package_directory(args.owner_directory)
    root = owner / "package-source"
    profile_store = record["profile_store_path"]
    roots = record["acquisition_roots"]
    if (attempt["roots"] != [{"path": str(root / "gc-roots" / hashlib.sha256(value.encode()).hexdigest()),
                              "store_path": value} for value in roots]
            or attempt["profile_store_path"] != profile_store
            or attempt["profile_sha256"] != record["profile_sha256"]):
        raise ValueError("compiler package source differs from its immutable attempt scope")
    phase["mutation_started"] = True
    root.mkdir(mode=0o700, exist_ok=False)
    _sync_directory(owner)
    planned = [{**item, "state": "planned"} for item in attempt["roots"]]
    state = {"schema": 2, "kind": "compiler-service-package-acquisition", "status": "acquiring",
             "service_epoch": epoch, "source_id": args.source_id, "profile_id": args.profile_id,
             "source_record_sha256": args.record_sha256, "attempt_sha256": args.attempt_sha256, "runtime_tools": str(tools),
             "provider_guard_store_path": record["provider_guard_store_path"],
             "roots": planned, "acquire_count": 1, "release_count": 0,
             "capture_bytes": record["capture_bytes"], "profile_declaration_write_bytes": record["profile_bytes"],
             "provider_profile_hash_passes": 1, "provider_profile_hash_bytes": record["profile_bytes"],
             "nix_profile_import_attempts": 0,
             "base_nar_serialized_bytes": record["nar_serialized_bytes"]}
    plan = root / "acquisition.json"
    # The durable plan precedes --add AND the first root registration. No failure
    # can turn a partially registered root set into an unowned ordinary miss.
    write_private_json(plan, state)
    receipt_started = False
    try:
        state["nix_profile_import_attempts"] = 1
        write_private_json(plan, state)
        added = _package_subprocess([str(tools / "bin/nix-store"), "--add-fixed", "sha256", record["profile_path"]],
                                    stdout_only=True, text=True, timeout=60).strip()
        if added != profile_store:
            raise ValueError("Nix-added immutable profile path differs from the declared profile")
        state["provider_profile_hash_passes"] += 1
        state["provider_profile_hash_bytes"] += record["profile_bytes"]
        if sha256(Path(added)) != record["profile_sha256"]:
            raise ValueError("Nix-added immutable profile differs from the declared profile")
        (root / "gc-roots").mkdir(mode=0o700)
        for item in planned:
            item["state"] = "registering"
            write_private_json(plan, state)
            _package_subprocess([str(tools / "bin/nix-store"), "--add-root", item["path"],
                                 "--indirect", "--realise", item["store_path"]],
                                check=True, capture_output=True, timeout=60)
            if not _package_root_present(item):
                raise ValueError("Nix registered another service package root")
            item["state"] = "registered"
            write_private_json(plan, state)
        verify_registered_gc_roots(tools, planned)
        closure = nix_metadata(tools, roots)
        state.update(status="acquired", nix_closure=closure,
                     nar_serialized_bytes=_package_nar_bytes(tools, closure["closure"]),
                     unique_store_objects=len(closure["closure"]), retained_root_count=len(roots),
                     immutable_profile_path=profile_store, immutable_profile_sha256=record["profile_sha256"])
        write_private_json(plan, state)
        receipt = root / "receipt.json"
        receipt_started = True
        try:
            write_private_json(receipt, state)
        except BaseException as publication_error:
            # Rename may have succeeded before directory fsync failed. A valid
            # acquired receipt can never be reclassified as a preboot attempt.
            try:
                visible = _private_package_record(receipt)
            except BaseException:
                raise publication_error
            if visible != state:
                raise publication_error
            return receipt, [_package_failure(publication_error)]
        return receipt, []
    except BaseException as error:
        state.update(status="retained-unknown", failure=_package_failure(error))
        if receipt_started:
            # A failed observation after receipt publication cannot establish
            # that no worker could ever use that receipt. Retain exact roots.
            settlement, cleanup, publication = "retained_unknown", [], [_package_failure(error)]
            try:
                write_private_json(plan, state)
            except BaseException as publication_error:
                publication.append(_package_failure(publication_error))
        else:
            settlement, cleanup, publication = _settle_preboot_package_roots(state, plan)
        error.package_settlement = settlement
        error.package_cleanup = cleanup
        error.package_publication = publication
        raise


def settle_compiler_service_attempt(args) -> Path:
    """Resume only the frozen partial scope after matching native retirement."""
    attempt, reference = _package_attempt(args)
    owner = args.owner_directory
    outcome_path = owner / "package-provider.stdout"
    if args.provider_outcome != outcome_path or sha256(outcome_path) != _package_digest(args.provider_outcome_sha256):
        raise ValueError("partial settlement provider outcome differs")
    with outcome_path.open("rb") as source:
        frame = source.read(65549)
    if len(frame) > 65548 or len(frame) < 12 or frame[:8] != b"TPSAO001" or struct.unpack("<I", frame[8:12])[0] != len(frame) - 12:
        raise ValueError("partial settlement requires a complete provider frame")
    outcome = json.loads(frame[12:])
    if (outcome.get("status") != "refused" or outcome.get("attempt") != reference
            or outcome.get("settlement") != "retained_unknown"):
        raise ValueError("partial settlement requires its exact retained provider refusal")
    complete_path = owner / "compiler-service-complete-retirement.json"
    if args.complete_retirement != complete_path:
        raise ValueError("partial settlement requires native retirement at its exact owner")
    complete = _private_package_record(complete_path)
    expected = {"schema": 2, "kind": "compiler-service-attempt-retirement", "complete": True,
                "attempt_sha256": args.attempt_sha256, "provider_outcome_sha256": args.provider_outcome_sha256,
                **{key: attempt[key] for key in ("owner_directory", "service_epoch", "source_id", "profile_id")}}
    if complete != expected:
        raise ValueError("partial settlement lacks the matching native retirement")
    receipt = owner / "package-source/receipt.json"
    try:
        receipt.lstat()
    except FileNotFoundError:
        pass
    else:
        # Receipt publication may have succeeded before its observer failed.
        # That case retains acquired custody and cannot use preboot settlement.
        raise ValueError("partial settlement refuses an issued or ambiguous acquired receipt")
    state = {"schema": 2, "kind": "compiler-service-attempt-settlement",
             "attempt_sha256": args.attempt_sha256, "complete_retirement_sha256": sha256(complete_path),
             "status": "retained-unknown", "roots": [{**item, "state": "planned"} for item in attempt["roots"]]}
    root = owner / "package-source"
    _private_package_directory(root)
    settlement = root / "attempt-settlement.json"
    status, cleanup, publication = _settle_preboot_package_roots(state, settlement)
    if status != "preboot_released" or cleanup or publication:
        raise ValueError("partial settlement incomplete: " + repr({"cleanup": cleanup, "publication": publication}))
    return settlement


def release_compiler_service_source(args) -> Path:
    receipt = args.receipt.absolute()
    _private_package_directory(receipt.parent)
    if sha256(receipt) != _package_digest(args.receipt_sha256):
        raise ValueError("compiler package source receipt changed")
    state = _private_package_record(receipt)
    complete_path = args.complete_retirement.absolute()
    if complete_path != receipt.parent.parent / "compiler-service-complete-retirement.json":
        raise ValueError("compiler package release requires the issued parent control record")
    _private_package_directory(complete_path.parent)
    complete = _private_package_record(complete_path)
    expected = {"schema": 1, "kind": "compiler-service-complete-retirement", "complete": True,
                "receipt_sha256": args.receipt_sha256,
                **{key: state[key] for key in ("service_epoch", "source_id", "profile_id")}}
    if (complete != expected or state.get("schema") != 2 or state.get("kind") != "compiler-service-package-acquisition"
            or state.get("status") != "acquired" or state.get("release_count") != 0):
        raise ValueError("compiler package release lacks the exact complete parent retirement")
    if receipt.name != "receipt.json" or receipt.parent.name != "package-source":
        raise ValueError("compiler package release receipt is outside its issued owner")
    settlement = receipt.parent / "release.json"
    prior = _private_package_record(settlement) if settlement.exists() else None
    if prior is not None:
        if any(prior.get(key) != state.get(key) for key in ("service_epoch", "source_id", "profile_id")) or prior.get("complete_retirement_sha256") != sha256(complete_path):
            raise ValueError("compiler package release progress belongs to another retirement")
        # Recovery supplies only progress for the sealed owner's exact roots.
        # Scope, guard, counters and measurements remain acquisition facts.
        if (prior.get("provider_guard_store_path") != state["provider_guard_store_path"]
                or [(item.get("path"), item.get("store_path")) for item in prior.get("roots", [])]
                != [(item["path"], item["store_path"]) for item in state["roots"]]):
            raise ValueError("compiler package release progress differs from its sealed acquisition plan")
        state["roots"] = [{**issued, "state": progress.get("state")}
                          for issued, progress in zip(state["roots"], prior["roots"])]
    roots = state["roots"]
    guard = state["provider_guard_store_path"]
    if sum(item["store_path"] == guard for item in roots) != 1:
        raise ValueError("compiler package release lacks its exact provider guard")
    guard_item = next(item for item in roots if item["store_path"] == guard)
    if guard_item["state"] != "registered" or not _package_root_present(guard_item):
        raise ValueError("compiler package release cannot confirm its exact retained root guard")
    for item in roots:
        target = receipt.parent / "gc-roots" / hashlib.sha256(item["store_path"].encode()).hexdigest()
        if item["path"] != str(target) or item["state"] not in ("registered", "releasing", "released"):
            raise ValueError("compiler package release root differs from the issued plan")
        present = _package_root_present(item)
        if item["state"] == "released" and present:
            raise ValueError("compiler package root reappeared after release")
        if item["state"] == "registered" and not present:
            raise ValueError("compiler package release cannot confirm exact retained root")
    result = {**state, "status": "releasing", "complete_retirement_sha256": sha256(complete_path)}
    write_private_json(settlement, result)
    try:
        for item in roots:
            if item["store_path"] == guard or item["state"] == "released":
                continue
            item["state"] = "releasing"
            write_private_json(settlement, result)
            if _package_root_present(item):
                Path(item["path"]).unlink()
            _sync_directory(Path(item["path"]).parent)
            item["state"] = "released"
            write_private_json(settlement, result)
        # The existing closed native parent owns final guard removal. Keeping the
        # Python object makes every provider retry possible until that transfer.
        result.update(status="package-settled-guard-held", package_release_count=1, release_count=0, retained_root_count=1)
        write_private_json(settlement, result)
    except BaseException as error:
        result.update(status="retained-unknown", failure=type(error).__name__ + ": " + str(error))
        try:
            write_private_json(settlement, result)
        except BaseException as publication_error:
            error.add_note("release progress publication failed: " + _package_failure(publication_error))
        raise
    return settlement


class _RegisteredGcRoots:
    """One current collector observation shared only within a verification."""

    __slots__ = ("tools", "store_paths", "_pairs")

    def __init__(self, tools: Path, store_paths: list[str]):
        object.__setattr__(self, "tools", tools)
        object.__setattr__(self, "store_paths", frozenset(store_paths))
        object.__setattr__(self, "_pairs", None)

    def __setattr__(self, name, value):
        raise AttributeError("collector observations are immutable")

    @property
    def pairs(self) -> frozenset[tuple[str, ...]]:
        if self._pairs is None:
            registered = _package_subprocess(
                [str(self.tools / "bin/nix-store"), "--query", "--roots", *sorted(self.store_paths)],
                stdout_only=True, text=True, timeout=60).splitlines()
            object.__setattr__(self, "_pairs", frozenset(tuple(line.split(" -> ", 1)) for line in registered))
        return self._pairs


def verify_registered_gc_roots(tools: Path, pins: list[dict],
                               _registered_roots: _RegisteredGcRoots | None = None) -> None:
    """A symlink alone does not establish registration with the Nix collector."""
    expected = set()
    for pinned in pins:
        target = Path(pinned["path"])
        if not target.is_absolute():
            raise ValueError("deployment Nix GC root was removed or changed")
        try:
            present = _package_root_present(pinned)
        except ValueError as error:
            raise ValueError("deployment Nix GC root was removed or changed") from error
        if not present:
            raise FileNotFoundError(target)
        expected.add((str(target), pinned["store_path"]))
    if not expected:
        return
    store_paths = {store_path for _, store_path in expected}
    observation = _registered_roots or _RegisteredGcRoots(tools, sorted(store_paths))
    if (type(observation) is not _RegisteredGcRoots
            or observation.tools != tools or not store_paths <= observation.store_paths):
        raise ValueError("Nix GC root observation does not cover the selected tools and roots")
    if not expected <= observation.pairs:
        raise ValueError("deployment Nix GC root is not registered")


def _owned_service_report_codec():
    # The source runner and frozen runner package this exact companion module.
    # Provider acquisition does not load report code from its memfd directory.
    path = Path(__file__).with_name("owned_service_report.py")
    spec = importlib.util.spec_from_file_location("tidepool_owned_service_report", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def validate_owned_service_report(report: dict, owner: Path) -> dict:
    return _owned_service_report_codec().validate_owned_service_report(report, owner)


def read_owned_service_report(owner: Path) -> dict:
    return _owned_service_report_codec().read_owned_service_report(owner)


def workspace_gitlink(path: Path) -> dict:
    record = json.loads(path.read_text())
    if not isinstance(record, dict):
        raise ValueError("workspace Gitlink input must be an object")
    expected = {"schema": 1, "path": ".exomonad/workspace", "mode": "160000", "revision": record.get("revision")}
    if record != expected or not isinstance(record["revision"], str) or re.fullmatch(r"[0-9a-f]{40}", record["revision"]) is None:
        raise ValueError("workspace Gitlink input must describe one exact recorded submodule revision")
    return record


def verify_workspace_bundle(bundle: Path, record: dict, git: Path) -> None:
    heads = _package_subprocess([str(git), "bundle", "list-heads", str(bundle)], stdout_only=True, text=True)
    if heads != f'{record["revision"]} HEAD\n{record["revision"]} refs/heads/workspace\n':
        raise ValueError("workspace Git bundle differs from its exact recorded Gitlink")
    # Import into an empty repository to reject prerequisite-only or damaged
    # bundles. Git verifies the original commit and all reachable object hashes.
    with tempfile.TemporaryDirectory(prefix="qualify-workspace-git-") as temporary:
        repository = Path(temporary) / "workspace.git"
        _package_subprocess([str(git), "-c", "protocol.file.allow=always", "clone", "--quiet",
                        "--bare", "--", str(bundle), str(repository)], check=True)
        actual = _package_subprocess([str(git), "-C", str(repository), "rev-parse",
                                     "refs/heads/workspace^{commit}"], stdout_only=True, text=True).strip()
        if actual != record["revision"]:
            raise ValueError("workspace bundle contains a different commit object")
        _package_subprocess([str(git), "-C", str(repository), "fsck", "--no-dangling"], check=True,
                       stdout=subprocess.DEVNULL)


def _canonical_json(value: dict) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def execution_environment(descriptor: dict) -> dict:
    environment = dict(os.environ)
    # No resident endpoint, project catalog or compiler selection may override
    # the pair and source mode that the exact bundle was qualified with.
    for key in UNSET_ENVIRONMENT:
        environment.pop(key, None)
    environment.update(descriptor["environment"])
    return environment


def qualification_execution_environment(descriptor: dict, *, inherit_parent: bool = True) -> dict:
    """Qualification may resolve only already retained Nix inputs."""
    environment = execution_environment(descriptor) if inherit_parent else dict(descriptor["environment"])
    environment["EXOMONAD_NIX_OFFLINE"] = "1"
    return environment


class NativeRunnerResources(NamedTuple):
    """Path declarations from a bundle environment, not ambient selections.

    The qualification owner has already verified these inputs. The runner still
    resolves each declared path and clears undeclared compiler selectors before
    execution; this selection grants no artifact or compiler authority.
    """
    names: tuple[str, ...]

    @classmethod
    def from_environment(cls, environment: dict, *, require_catalog: bool = False):
        return cls(tuple(name for name in (
            *OFFLINE_COMPILERS,
            "TIDEPOOL_EXTRACT", "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_COMPILER_DEPLOYMENT",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
            "TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
            "TIDEPOOL_PREPARED_BUILTIN_ENTRIES", "TIDEPOOL_TEST_FIXTURE_ROOT", "TIDEPOOL_RECIPE_WORKSPACE",
        ) if name in environment or (require_catalog and name == "TIDEPOOL_COMPILER_MODULES")))

    def arguments(self) -> list[str]:
        return [argument for name in self.names for argument in ("--resource-env", name)]


def elf_interpreter(path: Path) -> str | None:
    with path.open("rb") as source:
        header = source.read(64)
        if header[:4] != b"\x7fELF" or header[4:6] != b"\x02\x01":
            raise ValueError(f"expected native ELF64 little-endian executable: {path}")
        offset, entry_size, count = struct.unpack_from("<Q", header, 32)[0], *struct.unpack_from("<HH", header, 54)
        for index in range(count):
            source.seek(offset + index * entry_size)
            entry = source.read(entry_size)
            if struct.unpack_from("<I", entry)[0] == 3:  # PT_INTERP
                position, length = struct.unpack_from("<Q", entry, 8)[0], struct.unpack_from("<Q", entry, 32)[0]
                if length > 4096:
                    raise ValueError("ELF interpreter exceeds path bound")
                source.seek(position)
                return source.read(length).rstrip(b"\0").decode()
    return None


def compiler_trace_selection(execution: dict, profile: str) -> bool:
    """An applied compiler writer, not a requested label, owns capture evidence."""
    expected_path = str(Path(execution.get("artifact_root", "/missing")) / "compiler")
    roots = (execution.get("diagnostic_summaries") or {}).get("owned_compiler_roots", [])
    selected = [root for root in roots if root.get("path") == expected_path]
    if len(selected) != 1:
        return False
    capture = selected[0].get("trace_capture") or {}
    receipts = capture.get("applied_profiles", [])
    if capture.get("complete") is not True or len(receipts) != 1:
        return False
    receipt = receipts[0]
    boots = capture.get("compiler_boots", [])
    if (len(boots) != 1 or type(receipt.get("process_id")) is not int
            or receipt["process_id"] <= 0 or type(boots[0].get("daemon_pid")) is not int
            or receipt["process_id"] != boots[0]["daemon_pid"]):
        return False
    if (receipt.get("profile") != profile
            or receipt.get("raw_detail") != ("debug" if profile == "full" else "off")
            or type(receipt.get("filter_contract")) is not int or receipt["filter_contract"] != 1
            or receipt.get("writer") != str(Path(expected_path) / "compiler.jsonl")):
        return False
    if profile == "minimal" and (type(capture.get("raw_detail_lines")) is not int or capture["raw_detail_lines"] != 0):
        return False
    physical = selected[0].get("physical_compiler_timing") or {}
    return (physical.get("request_count_complete") is True
            and physical.get("request_identities_truncated") is False
            and type(physical.get("unclassified_request_records")) is int
            and physical["unclassified_request_records"] == 0
            and type(physical.get("physical_request_count")) is int
            and physical["physical_request_count"] >= 0
            and (physical["physical_request_count"] == 0
                 or type(capture.get("summary_lines")) is int and capture["summary_lines"] > 0))


def run_cohort(args) -> int:
    """Keep owner signal handling active through report publication."""
    with qualification_signal_owner():
        return _run_cohort(args)


def _run_cohort(args) -> int:
    if 'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS' in os.environ:
        raise ValueError('diagnostic startup overrides cannot qualify a frozen cohort')
    compiler_workers = getattr(args, 'compiler_workers', None)
    if compiler_workers is not None and (type(compiler_workers) is not int or compiler_workers <= 0):
        raise ValueError('--compiler-workers must be positive')
    allowances = {name: getattr(args, name, None) for name in ('foreground_jobs', 'preparation_jobs')}
    for name, value in allowances.items():
        if value is not None and (type(value) is not int or not 0 < value < 1 << 32):
            raise ValueError('--' + name.replace('_', '-') + ' must be a positive u32')
    if args.jobs <= 0:
        raise ValueError("--jobs must be positive")
    if args.service_slice is not None and not args.delegated_service:
        raise ValueError("--service-slice requires --delegated-service")
    service_slice = (args.service_slice or "app.slice") if args.delegated_service else None
    if service_slice is not None and not re.fullmatch(r"[A-Za-z0-9_.@:-]+\.slice", service_slice):
        raise ValueError("--service-slice must name one systemd slice")
    descriptor = verify(args.descriptor.absolute())
    tools = Path(descriptor["external_inputs"]["runtime_tools"]["path"])
    cohort = descriptor["cohorts"][args.cohort]
    requested_tests = getattr(args, "exact_test", None)
    if requested_tests is not None:
        if not requested_tests or any(not name for name in requested_tests):
            raise ValueError("--exact-test requires a nonempty cohort selection")
        if len(set(requested_tests)) != len(requested_tests):
            raise ValueError("--exact-test cannot repeat a test")
        if not set(requested_tests) <= set(cohort["tests"]):
            raise ValueError("--exact-test must select only tests in the sealed cohort")
    selected_tests = [name for name in cohort["tests"]
                      if requested_tests is None or name in requested_tests]
    selected_count = len(selected_tests)
    selected_timeouts = {name: timeout for name, timeout in cohort.get("case_timeouts", {}).items()
                         if name in selected_tests}
    requested_trace_profile = getattr(args, "trace_profile", None)
    trace_profile = requested_trace_profile or "minimal"
    required_compiler_mode = cohort.get("compiler_mode")
    if required_compiler_mode not in ("direct", "owned-resident"):
        raise ValueError(f"{args.cohort} requires an explicit sealed compiler mode")
    minimum_workers = cohort.get("minimum_compiler_workers", 1)
    if compiler_workers is None and "minimum_compiler_workers" in cohort:
        compiler_workers = minimum_workers
    if compiler_workers is not None and compiler_workers < minimum_workers:
        raise ValueError(f"{args.cohort} requires at least {minimum_workers} compiler workers")
    for name in allowances:
        required = cohort.get("required_" + name)
        if required is not None:
            if allowances[name] is not None and allowances[name] != required:
                raise ValueError(f"{args.cohort} requires {name} {required}")
            allowances[name] = required
    compiler_mode = getattr(args, "compiler_mode", None) or required_compiler_mode
    if compiler_mode != required_compiler_mode:
        raise ValueError(f"{args.cohort} requires compiler mode {required_compiler_mode}")
    if compiler_workers is not None and compiler_mode != "owned-resident":
        raise ValueError("compiler workers require the sealed owned-resident mode")
    selected_workers = (compiler_workers or 1) if compiler_mode == "owned-resident" else None
    if any(value is not None for value in allowances.values()) and compiler_mode != "owned-resident":
        raise ValueError("compiler job allowances require the sealed owned-resident mode")
    if args.jobs > cohort.get("max_jobs", args.jobs):
        raise ValueError(f"{args.cohort} permits at most {cohort['max_jobs']} test process")
    for field in ("stdlib_mode", "startup_mode"):
        required = cohort.get("required_" + field)
        if required is not None and descriptor.get(field) != required:
            raise ValueError(f"{args.cohort} requires {field} {required}")
    missing_environment = [name for name in cohort.get("required_environment", [])
                           if not descriptor.get("environment", {}).get(name)]
    if missing_environment:
        raise ValueError(f"{args.cohort} requires bundle-owned inputs: {', '.join(missing_environment)}")
    output = args.output.absolute()
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    command = [str(tools / "bin/python3"), descriptor["programs"]["runner"], descriptor["programs"]["libtest"],
               "--expected-count", str(selected_count), "--jobs", str(args.jobs), "--timeout", str(cohort["timeout"]),
               "--output-dir", str(output / "tests"), "--compiler-mode", compiler_mode]
    if compiler_workers is not None:
        command.extend(["--compiler-workers", str(compiler_workers)])
    if trace_profile is not None:
        command.extend(["--trace-profile", trace_profile])
    for name, value in allowances.items():
        if value is not None:
            command.extend(["--" + name.replace("_", "-"), str(value)])
    if trace_profile == "full" or cohort.get("retain_artifacts", False):
        command.append("--retain-artifacts")
    for name, timeout in sorted(selected_timeouts.items()):
        command.extend(["--case-timeout", f"{name}={timeout}"])
    if args.delegated_service:
        command.extend(["--delegated-service", "--service-slice", service_slice])
    command.extend(NativeRunnerResources.from_environment(descriptor["environment"]).arguments())
    for name in selected_tests:
        command.extend(["--exact", name])
    if cohort["ignored"]:
        command.append("--ignored")
    started = time.monotonic_ns()
    with (output / "runner.stdout").open("wb") as stdout, (output / "runner.stderr").open("wb") as stderr:
        result, owner_receipt = run_owned_qualification_runner(
            command, qualification_execution_environment(descriptor), stdout, stderr,
            output / "run-owner.json", args.descriptor.absolute(), descriptor, args.cohort,
        )
    record_paths = sorted((output / "tests").glob("*.json"))
    records = [json.loads(path.read_text()) for path in record_paths]
    exact = {record["test"] for record in records} == set(selected_tests)
    def case_confirmed(record):
        execution = record["execution"]
        return (record["passed"] and type(execution.get("executed_test_count")) is int
                and execution["executed_test_count"] == 1
                and execution["exit_code"] == 0
                and execution.get("startup_diagnostic_seconds") is None
                and (not cohort.get("require_confirmed_cleanup", False)
                     or all(execution.get(domain + "_cleanup_status") == "confirmed"
                            for domain in ("process", "hosted", "compiler"))))
    confirmed = exact and len(records) == selected_count and all(
        case_confirmed(record) for record in records)
    case_premises = {}
    for name, premises in cohort.get("case_premises", {}).items():
        if name not in selected_tests:
            continue
        matching = [record for record in records if record["test"] == name]
        case_premises[name] = {
            "premises": premises,
            "verified": len(matching) == 1 and case_confirmed(matching[0]),
        }
    compiler_allowance_selection_confirmed = True
    if compiler_workers is not None or any(value is not None for value in allowances.values()):
        compiler_allowance_selection_confirmed = exact and len(records) == selected_count and all(
            (record.get("execution") or {}).get("compiler_allowances") == {
                "requested_foreground_jobs": allowances["foreground_jobs"],
                "requested_preparation_jobs": allowances["preparation_jobs"], "worker_processes": selected_workers}
            for record in records)
    case_cleanup = [{
        "test": record.get("test"),
        "status": (record.get("execution") or {}).get("status"),
        "passed": record.get("passed"),
        "exit_code": (record.get("execution") or {}).get("exit_code"),
        "executed_test_count": (record.get("execution") or {}).get("executed_test_count"),
        "process_cleanup_status": (record.get("execution") or {}).get("process_cleanup_status"),
        "hosted_cleanup_status": (record.get("execution") or {}).get("hosted_cleanup_status"),
        "compiler_cleanup_status": (record.get("execution") or {}).get("compiler_cleanup_status"),
        "interrupt_signal": (record.get("execution") or {}).get("interrupt_signal"),
    } for record in records]
    cleanup_values = [row["process_cleanup_status"] for row in case_cleanup]
    if (owner_receipt.get("runner_reaped") is not True or not cleanup_values
            or any(value in (None, "unknown") for value in cleanup_values)):
        case_process_cleanup_status = "unknown"
    elif "unconfirmed" in cleanup_values:
        case_process_cleanup_status = "unconfirmed"
    elif all(value == "confirmed" for value in cleanup_values):
        case_process_cleanup_status = "confirmed"
    elif all(value == "not_started" for value in cleanup_values):
        case_process_cleanup_status = "not_started"
    elif set(cleanup_values) <= {"confirmed", "not_started"}:
        case_process_cleanup_status = "partial"
    else:
        case_process_cleanup_status = "unknown"
    behavioral_completed = (result.returncode == 0 and confirmed
                            and owner_receipt.get("runner_reaped") is True
                            and case_process_cleanup_status == "confirmed")
    measurement = {"schema": 2, "assessment": {
        "kind": "frozen_workload_timing", "status": "not_applicable",
        "reason": "cohort has no measurement scope"}}
    if "measurement_reporter" in cohort:
        measurement = analyze_harness_performance(
            descriptor, records, record_paths, cohort, behavioral_completed, args.descriptor.absolute(),
            compiler_allowance_selection_confirmed=compiler_allowance_selection_confirmed,
            requested_trace_profile=trace_profile)
        measurement.setdefault("reporter", cohort["measurement_reporter"])
    trace_selection_confirmed = exact and len(records) == selected_count and all(
        compiler_trace_selection(record.get("execution") or {}, trace_profile) for record in records)
    completed = behavioral_completed and compiler_allowance_selection_confirmed and trace_selection_confirmed
    code = result.returncode if result.returncode else int(not completed)
    execution_counts = [(record.get("execution") or {}).get("executed_test_count") for record in records]
    observed_counts = [value for value in execution_counts if type(value) is int and value >= 0]
    unknown_counts = len(execution_counts) - len(observed_counts) + max(selected_count - len(records), 0)
    report = {"schema": 2, "descriptor": str(args.descriptor.absolute()), "descriptor_sha256": sha256(args.descriptor),
              "source_oid": descriptor["source_oid"], "harness_revision": descriptor["harness_revision"],
              "profile": descriptor["profile"], "stdlib_mode": descriptor["stdlib_mode"], "cohort": args.cohort,
              "sealed_cohort": cohort, "selected_tests": selected_tests,
              "command": command, "exit_code": code, "runner_exit_code": result.returncode,
              "trace_selection_confirmed": trace_selection_confirmed,
              "scheduling": {"jobs": args.jobs, "effective_jobs": min(args.jobs, selected_count),
                             "delegated_service": args.delegated_service, "service_slice": service_slice,
                             "compiler_mode": compiler_mode, "trace_profile": trace_profile,
                             "compiler_allowances": {"requested_foreground_jobs": allowances["foreground_jobs"],
                                                     "requested_preparation_jobs": allowances["preparation_jobs"],
                                                     "worker_processes": selected_workers},
                             "timeout_seconds": cohort["timeout"], "case_timeout_seconds": selected_timeouts},
              "elapsed_ns": time.monotonic_ns() - started, "expected_count": selected_count,
              "executed_test_count": sum(observed_counts) if exact and len(records) == selected_count and not unknown_counts else None,
              "observed_executed_test_subtotal": sum(observed_counts),
              "unknown_execution_count": unknown_counts,
              "behavioral_completed": behavioral_completed,
              "case_premises": case_premises,
              "compiler_allowance_selection_confirmed": compiler_allowance_selection_confirmed,
              "measurement": measurement, "behavior_selection_completed": completed, "tests": records}
    interruption_receipts = []
    for event in owner_receipt.get("confirmed_interruptions", []):
        signal_number = event["signal"]
        interruption_receipts.append({
            "status": "interrupted",
            "signal": signal_number,
            "forwarding_status": event["forwarding_status"],
            "runner_exit_code": owner_receipt.get("runner_exit_code"),
            "runner_reaped": owner_receipt.get("runner_reaped"),
            "case_process_cleanup_status": case_process_cleanup_status,
            "case_cleanup": case_cleanup,
        })
    report["run_owner_receipt"] = str(output / "run-owner.json")
    report["runner_process"] = owner_receipt["runner"]
    report["owner_cancellation_requests"] = owner_receipt.get("cancellation_requests", [])
    report["confirmed_interruptions"] = owner_receipt.get("confirmed_interruptions", [])
    report["case_interruption_records"] = [row for row in case_cleanup if row["status"] == "interrupted"]
    owner_receipt.update(
        interruption_receipts=interruption_receipts,
        owner_cancellation_requests=owner_receipt.get("cancellation_requests", []),
        confirmed_interruptions=owner_receipt.get("confirmed_interruptions", []),
        case_cleanup=case_cleanup,
        case_process_cleanup_status=case_process_cleanup_status,
        owner_state="reaped",
    )
    publication_stage = "report_publication"
    publication_operation = "write"
    try:
        if "measurement_reporter" in cohort:
            publication_stage = "measurement_publication"
            measurement_path = output / "harness-usecase-perf-report.json"
            write_json(measurement_path, measurement)
            publication_operation = "stat"
            measurement_bytes = measurement_path.stat().st_size
            publication_operation = "hash"
            measurement_digest = sha256(measurement_path)
            report["measurement"] = {key: measurement[key] for key in
                                     ("schema", "assessment", "workload_assessment", "reporter") if key in measurement}
            report["measurement"]["observation_report"] = {
                "path": measurement_path.name, "bytes": measurement_bytes,
                "sha256": measurement_digest}
        publication_stage = "report_publication"
        publication_operation = "write"
        write_json(output / "report.json", report)
    except (OSError, ValueError, TypeError) as error:
        owner_receipt.pop("report_path", None)
        owner_receipt["owner_state"] = "failed"
        owner_receipt[publication_stage] = {
            "status": "failed", "operation": publication_operation,
            "error": f"{type(error).__name__}: {error}"}
        signal_owner = _active_qualification_signal_owner
        if signal_owner is not None:
            signal_owner.phase = "failed"
        try:
            write_private_json(output / "run-owner.json", owner_receipt)
        except OSError:
            pass
        return result.returncode if result.returncode else 1
    owner_receipt["report_path"] = str(output / "report.json")
    owner_receipt["owner_state"] = "published"
    signal_owner = _active_qualification_signal_owner
    if signal_owner is not None:
        signal_owner.phase = "published"
    try:
        write_private_json(output / "run-owner.json", owner_receipt)
    except OSError as error:
        owner_receipt["owner_state"] = "failed"
        owner_receipt["receipt_publication"] = {
            "status": "failed", "error": f"{type(error).__name__}: {error}"}
        return result.returncode if result.returncode else 1
    return code


def read_measurement(report_path: Path) -> dict:
    """Read the exact owner-issued sidecar; schema1 is not a measurement claim."""
    report_path = Path(report_path)
    report = json.loads(report_path.read_bytes())
    if type(report.get("schema")) is not int or report["schema"] != 2:
        raise ValueError("historical cohort schema is unassessed")
    measurement = report["measurement"]
    reference = measurement.get("observation_report")
    if reference is None:
        if measurement.get("assessment", {}).get("status") == "not_applicable":
            return measurement
        raise ValueError("measurement has no observation reference")
    path = report_path.parent / reference["path"]
    data = path.read_bytes()
    if len(data) != reference["bytes"] or hashlib.sha256(data).hexdigest() != reference["sha256"]:
        raise ValueError("measurement observation identity mismatch")
    observation = json.loads(data)
    if type(observation.get("schema")) is not int or observation["schema"] != 2:
        raise ValueError("historical observation schema is unassessed")
    for key in ("assessment", "workload_assessment"):
        if observation.get(key) != measurement.get(key):
            raise ValueError(f"measurement {key} differs from its observation")
    return observation


def analyze_harness_performance(descriptor, records, record_paths, cohort, behavioral_completed, descriptor_path,
                                compiler_allowance_selection_confirmed=True, requested_trace_profile=None):
    def unavailable(reason, *, unassessed=False, **facts):
        execution = (records[0].get("execution") or {}) if len(records) == 1 else {}
        failed = (type(execution.get("exit_code")) is int and execution["exit_code"] != 0
                  or execution.get("status") in ("timeout", "interrupted", "spawn_failed", "launch_identity_failed", "runner_failed")
                  or len(records) == 1 and records[0].get("passed") is False
                     and type(execution.get("executed_test_count")) is int)
        status = ("failed_workload_diagnostics" if failed else "unassessed" if unassessed
                  else "insufficient_observations")
        return {"schema": 2, "assessment": {
            "kind": "frozen_workload_timing",
            "status": status, "reason": reason},
            "workload_assessment": {"kind": "workload_timing", "status": status, "reason": reason},
            "reporter": cohort["measurement_reporter"], **facts}

    if len(records) != 1:
        return unavailable("performance report requires exactly one retained runner record",
                           runner_record_count=len(records))
    if len(record_paths) != 1:
        return unavailable("performance report requires exactly one retained runner record path",
                           runner_record_path_count=len(record_paths))
    runner_record_path = record_paths[0]
    reporter_path = Path(programs(Path(descriptor["bundle_root"]))["harness_perf_reporter"])
    if not reporter_path.is_file():
        return unavailable("frozen bundle is missing its Harness performance reporter")
    spec = importlib.util.spec_from_file_location("frozen_harness_usecase_perf_report", reporter_path)
    if spec is None or spec.loader is None:
        return unavailable("frozen Harness performance reporter could not be loaded")
    reporter = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(reporter)
    try:
        report = reporter.analyze(runner_record_path)
        if not isinstance(report, dict) or type(report.get("schema")) is not int or report["schema"] != 2:
            return unavailable("historical observation schema is unassessed", unassessed=True)
        if (not callable(getattr(reporter, "claim_assessment", None))
                or not hasattr(getattr(reporter, "ClaimKind", None), "WORKLOAD_TIMING")
                or not all(hasattr(getattr(reporter, "AssessmentStatus", None), name)
                           for name in ("UNASSESSED", "DIAGNOSTICS", "QUALIFIED", "INSUFFICIENT"))):
            return unavailable("reporter claim API is unassessed", unassessed=True)
        source_assessment = reporter.claim_assessment(report, reporter.ClaimKind.WORKLOAD_TIMING)
        if source_assessment["status"] == reporter.AssessmentStatus.UNASSESSED.value:
            return unavailable("historical observation schema is unassessed", unassessed=True)
    except (OSError, ValueError, TypeError, KeyError) as error:
        return unavailable(f"Harness performance evidence was rejected: {error}",
                           runner_record=str(runner_record_path))
    record = records[0]
    execution = record.get("execution") or {}
    phase_env = report.get("environment") or {}
    observed_deployment = report.get("environment", {}).get("deployment") or {}
    expected_entry = descriptor.get("environment", {}).get("TIDEPOOL_PREPARED_ROOT_ENTRY")
    required_profile_inputs = ("TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                               "TIDEPOOL_COMPILER_DEPLOYMENT")
    observed_input_mismatches = [name for name in required_profile_inputs
                                 if descriptor.get("environment", {}).get(name) is None
                                 or str(descriptor["environment"][name]) != str(observed_deployment.get(name))]
    phase_entry = observed_deployment.get("TIDEPOOL_PREPARED_ROOT_ENTRY")
    prepared_match = (phase_env.get("prepared_root_entry_supplied") is True
                      and expected_entry is not None and str(expected_entry) == str(phase_entry))
    coverage = report.get("phase_coverage") or {}
    expected_workload = cohort.get("workload_cohort")
    expected_roster = reporter.KNOWN_ROSTERS.get(expected_workload)
    workload_matches = (expected_roster is not None and coverage.get("cohort") == expected_workload
                        and coverage.get("expected_order") == list(expected_roster))
    prerequisites = {
        **source_assessment["prerequisites"],
        "trace_profile_selection_matches_owner": requested_trace_profile in ("full", "minimal")
                                                 and execution.get("trace_profile") == requested_trace_profile,
        "workload_contract_matches_selected_cohort": workload_matches,
        "selected_workspace_route_consumed": (cohort.get("required_workspace_route") is None or (
            (report.get("workspace_route") or {}).get("selected") == cohort["required_workspace_route"]
            and (report.get("workspace_route") or {}).get("verified") is True)),
        "whole_case_wall_complete": (cohort.get("required_workspace_route") is None
                                    or (report.get("whole_case_wall") or {}).get("status") == "complete"),
        "resident_compiler_mode_matches_cohort": source_assessment["prerequisites"]["resident_compiler_mode_matches_cohort"]
                                                 and execution.get("compiler_mode") == cohort.get("compiler_mode"),
        "counted_behavior_passed": source_assessment["prerequisites"]["counted_behavior_passed"]
                                  and behavioral_completed,
        "prepared_frozen_root_entry_matches_descriptor": prepared_match,
        "frozen_native_inputs_match_descriptor": not observed_input_mismatches,
        "compiler_allowance_selection_confirmed": compiler_allowance_selection_confirmed,
    }
    complete = all(prerequisites.values())
    source_status = source_assessment["status"]
    status = (reporter.AssessmentStatus.DIAGNOSTICS
              if source_status == reporter.AssessmentStatus.DIAGNOSTICS.value else
              reporter.AssessmentStatus.QUALIFIED if complete else reporter.AssessmentStatus.INSUFFICIENT)
    report["workload_assessment"] = source_assessment
    report["assessment"] = {"kind": reporter.ClaimKind.FROZEN_WORKLOAD_TIMING.value,
                            "status": status.value, "scope": expected_workload,
                            "prerequisites": prerequisites}
    report["reporter"] = str(reporter_path)
    report["qualification"] = {
        "descriptor": str(descriptor_path), "descriptor_sha256": sha256(descriptor_path),
        "source_oid": descriptor["source_oid"], "harness_revision": descriptor["harness_revision"],
        "profile": descriptor["profile"], "stdlib_mode": descriptor["stdlib_mode"],
        "requested_trace_profile": requested_trace_profile,
        "startup_mode": descriptor["startup_mode"], "runner_record": str(runner_record_path),
        "runner_record_sha256": sha256(runner_record_path),
        "observed_input_mismatches": observed_input_mismatches,
    }
    return report


# Runtime records retain exact local inputs; service epochs own their separate roots.
LOCAL_RUNTIME = "share/exomonad/runtime-inputs.json"
RUN_RUNTIME = "runtime-inputs.json"
RUNTIME_PROGRAMS = {"host": "exomonad", "view_helper": "exomonad-view-helper",
                    "frontend": "tidepool-extract", "worker": "tidepool-extract-worker"}
RUNTIME_ENVIRONMENT = frozenset((
    "PATH", "TIDEPOOL_EXTRACT", "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_GHC_LIBDIR",
    "TIDEPOOL_COMPILER_DEPLOYMENT", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
    "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256", "TIDEPOOL_PRELUDE_DIR",
    "EXOMONAD_EMBEDDED_ASSET_ROOT", "EXOMONAD_WORKSPACE_GITLINK",
    "EXOMONAD_WORKSPACE_GIT_BUNDLE", "EXOMONAD_NIX_BIN", "EXOMONAD_RUNTIME_INPUTS",
))


def runtime_file(path: Path) -> dict:
    selected = path.resolve(strict=True)
    if not selected.is_file():
        raise ValueError(f"runtime input is not a regular file: {path}")
    return {"path": str(selected), "sha256": sha256(selected)}


def _runtime_inventory(root: Path, scopes: list[str]) -> dict:
    result = {}
    for scope in scopes:
        path = root / scope
        if path.is_file():
            result[scope] = {"kind": "file", "sha256": sha256(path),
                             "bytes": path.stat().st_size,
                             "executable": bool(path.stat().st_mode & 0o111)}
        elif path.is_dir():
            result.update({scope + "/" + name: entry for name, entry in inventory(path).items()})
        else:
            raise ValueError(f"missing runtime input scope: {path}")
    return result


def _runtime_environment(root: Path, record_path: Path, tools: Path, ghc: Path,
                         programs: dict, data: Path, service: Path) -> dict:
    config = service / "compiler-service-source.bin"
    return {
        "PATH": str(tools / "bin") + ":" + str(root / "bin") + ":/run/current-system/sw/bin",
        "TIDEPOOL_EXTRACT": programs["frontend"]["path"],
        "TIDEPOOL_EXTRACT_WORKER": programs["worker"]["path"],
        "TIDEPOOL_GHC_LIBDIR": str(ghc),
        "TIDEPOOL_COMPILER_DEPLOYMENT": str(root / "compiler-deployment.json"),
        "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": str(config),
        "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256": sha256(config),
        "TIDEPOOL_PRELUDE_DIR": str(data / "sources/lib"),
        "EXOMONAD_EMBEDDED_ASSET_ROOT": str(data / "web"),
        "EXOMONAD_WORKSPACE_GITLINK": str(data / "workspace-gitlink.json"),
        "EXOMONAD_WORKSPACE_GIT_BUNDLE": str(data / "workspace.bundle"),
        "EXOMONAD_NIX_BIN": str(tools / "bin/nix"),
        "EXOMONAD_RUNTIME_INPUTS": str(record_path),
    }


def _declare_runtime_compiler(root: Path, data: Path, programs: dict, tools: Path,
                              ghc: Path, profile: str) -> dict:
    service = root / "compiler-service"
    authority = declare_compiler_service_source(argparse.Namespace(
        frontend=Path(programs["frontend"]["path"]), worker=Path(programs["worker"]["path"]),
        ghc_libdir=ghc, runtime_tools=tools, output=service, profile=profile))
    shutil.copyfile(authority, root / "compiler-deployment.json")
    source = service / "compiler-service-source.json"
    value = json.loads(source.read_text())
    return {"record_path": str(source), "record_sha256": sha256(source),
            "source_id": value["source_id"], "profile_id": value["profile_id"],
            "launch_configuration_sha256": sha256(service / "compiler-service-source.bin")}


def _runtime_record(root: Path, data: Path, record_path: Path, programs: dict,
                    tools: Path, ghc: Path, profile: str, kind: str) -> dict:
    if profile not in ("fast-dev", "debug", "production"):
        raise ValueError("unsupported native runtime profile")
    source = _declare_runtime_compiler(root, data, programs, tools, ghc, profile)
    return {"schema": 1, "kind": kind, "run_root" if kind == "exomonad-run-runtime" else "root": str(root),
            "profile": profile, "programs": programs, "runtime_tools": str(tools), "ghc_libdir": str(ghc),
            "issuer": {"python": str(nix_path(tools / "bin/python3")),
                       "qualification": str(data / "qualification.py")},
            "compiler_service_source": source,
            "environment": _runtime_environment(root, record_path, tools, ghc, programs, data, root / "compiler-service")}


def assemble_local_runtime(args) -> Path:
    """One Buck action selects local runtime inputs, independently of test resources."""
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=True)
    tools, ghc = native_runtime_tools(args.runtime_tools), nix_path(args.ghc_libdir)
    data = root / "share/exomonad"
    data.mkdir(parents=True)
    (root / "bin").mkdir()
    (data / "runtime-tools").symlink_to(tools)
    programs = {}
    for name, source in (("host", args.host), ("view_helper", args.view_helper),
                         ("frontend", args.frontend), ("worker", args.worker)):
        destination = root / "bin" / ("exomonad-unwrapped" if name == "host" else RUNTIME_PROGRAMS[name])
        shutil.copy2(source.resolve(strict=True), destination)
        programs[name] = runtime_file(destination)
    shutil.copytree(args.sources.resolve(strict=True), data / "sources", symlinks=False)
    shutil.copytree((args.assets / "web").resolve(strict=True), data / "web", symlinks=False)
    for name, source in (("workspace-gitlink.json", args.workspace_gitlink),
                         ("workspace.bundle", args.workspace_git_bundle),
                         ("qualification.py", Path(__file__)),
                         ("owned_service_report.py", Path(__file__).with_name("owned_service_report.py"))):
        shutil.copy2(source.resolve(strict=True), data / name)
    verify_workspace_bundle(data / "workspace.bundle", workspace_gitlink(data / "workspace-gitlink.json"), tools / "bin/git")
    if not (data / "web/index.html").is_file():
        raise ValueError("local runtime requires the built web assets")
    wrapper = root / "bin/exomonad"
    wrapper.write_text(f"#!{tools}/bin/bash\n" + args.entrypoint_template.read_text().split("\n", 1)[1])
    wrapper.chmod(0o755)
    path = root / LOCAL_RUNTIME
    record = _runtime_record(root, data, path, programs, tools, ghc, args.profile, "exomonad-local-runtime")
    record["scopes"] = ["bin", "share/exomonad", "compiler-service", "compiler-deployment.json"]
    record["inventory"] = _runtime_inventory(root, record["scopes"])
    record["inventory"].pop(LOCAL_RUNTIME, None)
    write_json(path, record)
    return path


def _verify_runtime_record(path: Path, kind: str) -> dict:
    path = path.absolute()
    if path != path.resolve(strict=True):
        raise ValueError("runtime record must use its canonical path")
    record = json.loads(path.read_text())
    if record.get("schema") != 1 or record.get("kind") != kind:
        raise ValueError("unsupported runtime input record")
    root = Path(record["run_root" if kind == "exomonad-run-runtime" else "root"])
    if root != root.resolve(strict=True) or path != root / (RUN_RUNTIME if kind == "exomonad-run-runtime" else LOCAL_RUNTIME):
        raise ValueError("runtime record moved from its issued location")
    if record.get("profile") not in ("fast-dev", "debug", "production"):
        raise ValueError("unsupported native runtime profile")
    expected_scopes = (["bin", "runtime", "compiler-service", "compiler-deployment.json"] if kind == "exomonad-run-runtime"
                       else ["bin", "share/exomonad", "compiler-service", "compiler-deployment.json"])
    if record.get("scopes") != expected_scopes:
        raise ValueError("runtime inventory scope changed")
    observed = _runtime_inventory(root, expected_scopes)
    observed.pop(path.relative_to(root).as_posix(), None)
    if observed != record["inventory"]:
        raise ValueError("runtime input inventory changed")
    tools, ghc = native_runtime_tools(Path(record["runtime_tools"])), nix_path(Path(record["ghc_libdir"]))
    data = root / ("runtime" if kind == "exomonad-run-runtime" else "share/exomonad")
    issuer = {"python": str(nix_path(tools / "bin/python3")), "qualification": str(data / "qualification.py")}
    if record.get("issuer") != issuer:
        raise ValueError("runtime issuer changed")
    programs = record.get("programs", {})
    if set(programs) != set(RUNTIME_PROGRAMS):
        raise ValueError("runtime program selection changed")
    for name, item in programs.items():
        target = root / "bin" / ("exomonad-unwrapped" if name == "host" and kind == "exomonad-local-runtime" else RUNTIME_PROGRAMS[name])
        if item != runtime_file(target) or not os.access(target, os.X_OK):
            raise ValueError("runtime program changed: " + name)
    source = record["compiler_service_source"]
    if source["record_path"] != str(root / "compiler-service/compiler-service-source.json"):
        raise ValueError("runtime compiler source moved")
    service, _ = _verify_package_source_record(argparse.Namespace(
        record=Path(source["record_path"]), record_sha256=source["record_sha256"],
        source_id=source["source_id"], profile_id=source["profile_id"]))
    if service["frontend_path"] != programs["frontend"]["path"] or service["worker_path"] != programs["worker"]["path"]:
        raise ValueError("runtime compiler source selects other binaries")
    if service["build_profile"] != record["profile"] or service["ghc_libdir"] != str(ghc) or service["runtime_tools"] != str(tools):
        raise ValueError("runtime compiler profile differs from its declaration")
    authority = json.loads((root / "compiler-deployment.json").read_text())
    if authority != json.loads((root / "compiler-service/compiler-deployment.json").read_text()):
        raise ValueError("runtime compiler authority differs from its issuer")
    expected_env = _runtime_environment(root, path, tools, ghc, programs, data, root / "compiler-service")
    if record.get("environment") != expected_env or set(expected_env) != RUNTIME_ENVIRONMENT:
        raise ValueError("runtime environment differs from its inputs")
    if source["launch_configuration_sha256"] != expected_env["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256"]:
        raise ValueError("runtime compiler configuration seal changed")
    if kind == "exomonad-run-runtime":
        if record["nix_closure"] != nix_metadata(tools, record["nix_closure"]["roots"]):
            raise ValueError("run runtime Nix closure changed")
        verify_registered_gc_roots(tools, record["gc_roots"])
    return record


def verify(path: Path) -> dict:
    return _verify_runtime_record(path, "exomonad-local-runtime")


def _verified_launch_view(record: dict) -> dict:
    return {"schema": 1, "run_root": record["run_root"], "issuer": record["issuer"],
            "programs": {name: item["path"] for name, item in record["programs"].items()},
            "environment": record["environment"],
            "compiler_deployment": record["environment"]["TIDEPOOL_COMPILER_DEPLOYMENT"]}


def retain_run_runtime(args) -> dict:
    """Issue once at permanent run paths; failures retain partial evidence and roots."""
    selected = verify(args.runtime)
    if sha256(args.expect_host.resolve(strict=True)) != selected["programs"]["host"]["sha256"]:
        raise ValueError("running host differs from the selected runtime")
    root = args.run_root.absolute()
    _private_package_directory(root)
    if (root / RUN_RUNTIME).exists():
        raise FileExistsError("run runtime was already admitted; reopen it with verify-run-runtime")
    (root / "bin").mkdir()
    programs = {}
    for name, item in selected["programs"].items():
        destination = root / "bin" / RUNTIME_PROGRAMS[name]
        shutil.copy2(item["path"], destination)
        programs[name] = runtime_file(destination)
        if programs[name]["sha256"] != item["sha256"]:
            raise ValueError("runtime program changed while retaining: " + name)
    data = root / "runtime"
    selected_data = Path(selected["root"]) / "share/exomonad"
    shutil.copytree(selected_data, data, symlinks=False,
                    ignore=lambda directory, names: ["runtime-inputs.json", "runtime-tools"]
                    if Path(directory) == selected_data else [])
    tools, ghc = native_runtime_tools(Path(selected["runtime_tools"])), nix_path(Path(selected["ghc_libdir"]))
    (data / "runtime-tools").symlink_to(tools)
    expected_data = {name.removeprefix("share/exomonad/"): item for name, item in selected["inventory"].items()
                     if name.startswith("share/exomonad/")}
    if inventory(data) != expected_data:
        raise ValueError("runtime data changed while retaining")
    path = root / RUN_RUNTIME
    record = _runtime_record(root, data, path, programs, tools, ghc, selected["profile"], "exomonad-run-runtime")
    service = json.loads(Path(record["compiler_service_source"]["record_path"]).read_text())
    environment = _package_environment(ghc)
    closure_inputs = [Path(value) for value in service["nix_closure"]["roots"]]
    closure_inputs += [tools, *_package_loader_roots([Path(item["path"]) for item in programs.values()], environment)]
    record["nix_closure"], record["gc_roots"] = pin_nix_closure(data, tools, closure_inputs)
    record["scopes"] = ["bin", "runtime", "compiler-service", "compiler-deployment.json"]
    record["inventory"] = _runtime_inventory(root, record["scopes"])
    for scope in record["scopes"]:
        selected_path = root / scope
        paths = list(selected_path.rglob("*")) if selected_path.is_dir() else [selected_path]
        for retained in paths:
            if retained.is_file() and not retained.is_symlink():
                with retained.open("rb") as stream:
                    os.fsync(stream.fileno())
        for directory in sorted((item for item in paths if item.is_dir() and not item.is_symlink()),
                                key=lambda item: len(item.parts), reverse=True):
            _sync_directory(directory)
        if selected_path.is_dir():
            _sync_directory(selected_path)
    write_private_json(path, record)
    return _verified_launch_view(_verify_runtime_record(path, "exomonad-run-runtime"))


def verify_run_runtime(root: Path) -> dict:
    return _verified_launch_view(_verify_runtime_record(root / RUN_RUNTIME, "exomonad-run-runtime"))


def exec_local_runtime(args) -> None:
    record = verify(args.runtime)
    arguments = args.arguments[1:] if args.arguments[:1] == ["--"] else args.arguments
    environment = execution_environment(record)
    os.execvpe(record["programs"]["host"]["path"], [record["programs"]["host"]["path"], *arguments], environment)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    declaration = commands.add_parser("declare-compiler-service-source")
    for key in ("frontend", "worker", "ghc-libdir", "runtime-tools", "output"):
        declaration.add_argument("--" + key, required=True, type=Path)
    declaration.add_argument("--profile", required=True, choices=("fast-dev", "debug", "production"))
    acquire = commands.add_parser("acquire-compiler-service-source")
    for key in ("record", "owner-directory", "attempt"):
        acquire.add_argument("--" + key, required=True, type=Path)
    for key in ("record-sha256", "source-id", "profile-id", "service-epoch", "attempt-sha256"):
        acquire.add_argument("--" + key, required=True)
    release = commands.add_parser("release-compiler-service-source")
    for key in ("receipt", "complete-retirement"):
        release.add_argument("--" + key, required=True, type=Path)
    release.add_argument("--receipt-sha256", required=True)
    settle = commands.add_parser("settle-compiler-service-attempt")
    for key in ("record", "owner-directory", "attempt", "provider-outcome", "complete-retirement"):
        settle.add_argument("--" + key, required=True, type=Path)
    for key in ("record-sha256", "source-id", "profile-id", "service-epoch", "attempt-sha256", "provider-outcome-sha256"):
        settle.add_argument("--" + key, required=True)
    assemble = commands.add_parser("assemble-local-runtime")
    for key in ("output", "host", "view-helper", "frontend", "worker", "sources", "assets", "workspace-gitlink", "workspace-git-bundle", "runtime-tools", "ghc-libdir", "entrypoint-template"):
        assemble.add_argument("--" + key, required=True, type=Path)
    assemble.add_argument("--profile", required=True, choices=("fast-dev", "debug", "production"))
    retain = commands.add_parser("retain-run-runtime")
    for key in ("runtime", "run-root", "expect-host"):
        retain.add_argument("--" + key, required=True, type=Path)
    reopen = commands.add_parser("verify-run-runtime")
    reopen.add_argument("--run-root", required=True, type=Path)
    execute = commands.add_parser("exec-local-runtime")
    execute.add_argument("runtime", type=Path)
    execute.add_argument("arguments", nargs=argparse.REMAINDER)
    cancel = commands.add_parser("cancel")
    cancel.add_argument("receipt", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "declare-compiler-service-source":
            print(declare_compiler_service_source(args))
        elif args.command == "acquire-compiler-service-source":
            sys.stdout.buffer.write(acquire_compiler_service_source(args))
        elif args.command == "release-compiler-service-source":
            print(release_compiler_service_source(args))
        elif args.command == "settle-compiler-service-attempt":
            print(settle_compiler_service_attempt(args))
        elif args.command == "assemble-local-runtime":
            print(assemble_local_runtime(args))
        elif args.command == "retain-run-runtime":
            print(json.dumps(retain_run_runtime(args), sort_keys=True))
        elif args.command == "verify-run-runtime":
            print(json.dumps(verify_run_runtime(args.run_root), sort_keys=True))
        elif args.command == "exec-local-runtime":
            exec_local_runtime(args)
        elif args.command == "cancel":
            print(cancel_qualification(args.receipt))
        return 0
    except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError) as error:
        category = ("Command" if isinstance(error, subprocess.SubprocessError)
                    else "Io" if isinstance(error, OSError) else "InvalidInputs")
        message = _package_failure(error)
        if args.command == "retain-run-runtime" and isinstance(error, subprocess.SubprocessError):
            diagnostic = args.run_root / "runtime-admission-error.json"
            try:
                _private_package_directory(args.run_root)
                def stream_text(value):
                    return value.decode("utf-8", errors="replace") if isinstance(value, bytes) else value
                write_private_json(diagnostic, {"schema": 1, "kind": "runtime-command-failure",
                    "command": getattr(error, "cmd", None), "message": str(error),
                    "stdout": stream_text(getattr(error, "stdout", None)),
                    "stderr": stream_text(getattr(error, "stderr", None))})
                message += "; diagnostic=" + str(diagnostic)
            except (OSError, ValueError) as publication_error:
                message += "; diagnostic publication failed: " + str(publication_error)
        print(json.dumps({"schema": 1, "kind": "runtime-input-error",
                          "error": {"kind": category, "message": message}}), file=sys.stderr)
        return 1


def cli_entrypoint(argv=None) -> None:
    """Keep the generic native test owner's signal lease through interpreter exit."""
    cli_args = sys.argv[1:] if argv is None else argv
    if cli_args[:1] == ["run"]:
        owner = _acquire_qualification_signal_owner()
        try:
            exit_code = main(cli_args)
        except BaseException:
            _release_qualification_signal_owner(owner)
            raise
        atexit.register(owner.persist_dirty)
        raise SystemExit(exit_code)
    raise SystemExit(main(cli_args))


if __name__ == "__main__":
    cli_entrypoint()
