#!/usr/bin/env python3
"""Protect external consumers while Buck schedules its own transactions."""

from contextlib import ExitStack
import fcntl
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
ENTRYPOINTS = {"buck": "buck2-run.sh", "configure": "buck2-configure.sh"}


class WaitingCancelled(Exception):
    pass


def local_request(argv):
    """Recognize only the local native workflow before cache flag normalization."""
    if argv[:1] != ["buck"] or len(argv) < 2 or os.environ.get("TIDEPOOL_BUCK_CONFIG_FILE"):
        return None, []
    command, args = argv[1], argv[2:]
    if args[:1] == ["--local-only"]:
        args = args[1:]
    elif command != "uquery":
        return None, []
    if (args[:3] != ["-c", "remote.enabled=false", "-c"] or len(args) < 5
            or not args[3].startswith("tidepool.profile=")):
        return None, []
    return command, args[4:]


def buck_owns_consumption(command, args):
    # Buck keeps its own test transactions live through executor completion.
    # A run command instead hands mutable paths to an external program.
    if command == "uquery":
        if args[:2] == ["--json", "--output-attribute"]:
            args = args[3:]
        return len(args) == 1 and not args[0].startswith(("-", "@"))
    if command == "test":
        if args[:1] == ["--print-passing-details"]:
            args = args[1:]
        if "--" in args:
            args = args[:args.index("--")]  # Remainder belongs to the test executor.
    elif command == "build":
        if args[:2] == ["--preemptible", "ondifferentstate"]:
            args = args[2:]
    else:
        return False
    return bool(args) and all(label.startswith("//") for label in args)


def init_admission(stack, argv):
    # A private endpoint belongs only to this launch. No daemon, compiler or
    # subsequent invocation inherits a descriptor or environment capability.
    try:
        directory = stack.enter_context(tempfile.TemporaryDirectory(dir="/tmp", ignore_cleanup_errors=True))
        channel = stack.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM))
        channel.bind(str(Path(directory) / "admission"))
        channel.settimeout(0.1)
    except OSError:
        return None
    start = argv.index("--") + 2  # Immediately after the init subcommand.
    argv[start:start] = ["--admission-socket", channel.getsockname()]
    return channel


def wait_for_admission(channel, child, lease):
    expected = b"admitted-v1"
    while child.poll() is None:
        try:
            if channel.recv(len(expected) + 1) == expected:
                lease.close()
            return
        except socket.timeout:
            continue
        except OSError:
            return  # Keep the exclusive lease for the entire command.


def main(argv):
    if not argv or argv[0] not in ENTRYPOINTS:
        raise ValueError("expected buck or configure entrypoint")
    command, args = local_request(argv)
    mode = fcntl.LOCK_SH if buck_owns_consumption(command, args) else fcntl.LOCK_EX
    directory = ROOT / ".buck2-toolchains"
    directory.mkdir(exist_ok=True)
    child = None
    waiting = False
    interrupted = None

    def cancel(signum, _frame):
        nonlocal interrupted
        if interrupted is not None:
            return
        interrupted = signum
        if waiting:
            raise WaitingCancelled()
        if child is not None:
            try:
                child.send_signal(signum)
            except ProcessLookupError:
                pass

    old_handlers = {signum: signal.signal(signum, cancel)
                    for signum in (signal.SIGINT, signal.SIGTERM)}
    try:
        # Keep this inode outside Buck's disposable outputs. Python descriptors
        # are non-inheritable; close_fds also excludes it from every child exec.
        # Only this short-lived supervisor owns the lease, never a Buck daemon.
        with (directory / "output.lock").open("a") as lease:
            if interrupted is not None:
                return 128 + interrupted
            try:
                waiting = True
                try:
                    fcntl.flock(lease, mode | fcntl.LOCK_NB)
                except BlockingIOError:
                    print(f"Waiting for checkout Buck output lease: {ROOT}",
                          file=sys.stderr, flush=True)
                    fcntl.flock(lease, mode)
            except WaitingCancelled:
                return 128 + interrupted
            finally:
                waiting = False
            if interrupted is not None:
                return 128 + interrupted
            script = ROOT / "scripts" / ENTRYPOINTS[argv[0]]
            with ExitStack() as stack:
                admission = None
                if command == "run" and args[:3] == ["//build/package:local_runtime", "--", "init"]:
                    admission = init_admission(stack, argv)
                # Sourcing enters the implementation without another acquisition.
                # No inherited environment marker can bypass a later invocation.
                child = subprocess.Popen(
                    ["bash", "-c", 'entrypoint=$1; shift; source "$entrypoint" "$@"',
                     "buck-output-lease-child", str(script), *argv[1:]],
                    cwd=ROOT, close_fds=True,
                )
                if interrupted is not None:
                    child.send_signal(interrupted)
                if admission is not None:
                    wait_for_admission(admission, child, lease)
            # Admission releases only output custody. Success, cancellation and
            # cleanup still belong to the original synchronous command.
            status = child.wait()
    finally:
        for signum, handler in old_handlers.items():
            signal.signal(signum, handler)
    if status < 0:
        signum = -status
        signal.signal(signum, signal.SIG_DFL)
        os.kill(os.getpid(), signum)
    return status


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError) as error:
        print(f"Buck output lease: {error}", file=sys.stderr)
        sys.exit(2)
