"""Run selected Buck-built libtest cases in fresh, bounded processes."""
import argparse
import concurrent.futures
import contextlib
import errno
from enum import Enum
from concurrent.futures import FIRST_COMPLETED, wait
import os
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
from typing import NamedTuple
import uuid


DEFAULT_TIMEOUT = 300
DISCOVERY_TIMEOUT = 30
# Bound how long a delegated pipe wait can defer its owner's cancellation stop.
CANCELLATION_POLL_INTERVAL = 0.1
# The native owner budgets 30s for STOP/reap, 5s for fallback reap, and
# 5s plus 5s reap for source release. Add 15s for durable reporting/scheduling;
# expiration remains unconfirmed cleanup, never retirement proof.
OWNER_FINISH_GRACE = 60
OUTPUT_LIMIT = 4 << 20
TRACE_LINE_LIMIT = 1 << 20
TRACE_IDENTITY_LIMIT = 4096
TRACE_IDENTITY_BYTE_LIMIT = 512
TRACE_RECORD_LIMIT = 512
TRACE_RECORD_BYTE_LIMIT = 256 << 10
TRACE_QUEUE_LIMIT = 256
TRACE_QUEUE_BYTE_LIMIT = 64 << 10
TRANSACTION_DIRECTORY_LIMIT = 4096
TRANSACTION_CAPTURE_LIMIT = 256
# Diagnostic request/cwd observations use the compiler's 16 MiB request frame
# ceiling. Hash incrementally; oversized or unstable evidence stays incomplete.
TRANSACTION_REQUEST_BYTE_LIMIT = 16 << 20
_CONTRACT_SPEC = importlib.util.spec_from_file_location(
    'libtest_execution_contract', Path(__file__).with_name('execution-contract.py'))
execution_contract = importlib.util.module_from_spec(_CONTRACT_SPEC)
_CONTRACT_SPEC.loader.exec_module(execution_contract)

ROOTED_COMPILER_RESOURCES = execution_contract.ROOTED_RESOURCES
EXECUTION_RESULT = re.compile(
    r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;.*$",
    re.MULTILINE,
)
ACTIVE_PROCESSES = {}
ACTIVE_PROCESSES_LOCK = threading.Lock()
ACTIVE_PROCESS_SNAPSHOT = ()
INTERRUPT_SIGNAL = None


class RunnerInterrupted(Exception):
    def __init__(self, signum):
        self.signum = signum
        self.output = ''
        self.stderr = ''


def _signal_active_processes(signum, _frame):
    global INTERRUPT_SIGNAL
    if INTERRUPT_SIGNAL is None:
        INTERRUPT_SIGNAL = signum
    # Signal handlers do not take locks: a repeated signal must not deadlock
    # against a worker registering or retiring a child process.
    for process in ACTIVE_PROCESS_SNAPSHOT:
        if (getattr(process, 'returncode', None) is None
                and not getattr(process, '_tidepool_delegated', False)):
            _kill_group(process.pid)


def _kill_group(pgid):
    try:
        os.killpg(pgid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def confirm_process_group_cleanup(pgid):
    _kill_group(pgid)
    deadline = time.monotonic() + 5
    while True:
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return True
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.05)


def _register_process(process):
    global ACTIVE_PROCESS_SNAPSHOT
    with ACTIVE_PROCESSES_LOCK:
        ACTIVE_PROCESSES[process.pid] = process
        ACTIVE_PROCESS_SNAPSHOT = tuple(ACTIVE_PROCESSES.values())
    if INTERRUPT_SIGNAL is not None:
        if not getattr(process, '_tidepool_delegated', False):
            _kill_group(process.pid)
        # execute owns stop-before-drain ordering for delegated pipe writers.
        raise RunnerInterrupted(INTERRUPT_SIGNAL)


def _unregister_process(process):
    global ACTIVE_PROCESS_SNAPSHOT
    with ACTIVE_PROCESSES_LOCK:
        ACTIVE_PROCESSES.pop(process.pid, None)
        ACTIVE_PROCESS_SNAPSHOT = tuple(ACTIVE_PROCESSES.values())


def _kill_and_reap(process):
    if not getattr(process, '_tidepool_delegated', False) or getattr(process, 'returncode', None) is None:
        _kill_group(process.pid)
    try:
        return process.communicate(timeout=5)
    except subprocess.TimeoutExpired as error:
        # Do not wait indefinitely on inherited pipes from an escaped child.
        stdout, stderr = error.output or '', error.stderr or ''
        if isinstance(stdout, bytes):
            stdout = stdout.decode(errors='replace')
        if isinstance(stderr, bytes):
            stderr = stderr.decode(errors='replace')
        if process.stdout is not None:
            process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            return stdout, stderr
        return stdout, stderr


# Only declared runtime selections, standard test campaign controls and
# user-service coordinates cross this boundary. Provider credentials remain in the user's own authentication owner.
DELEGATED_ENVIRONMENT = (
    'EXOMONAD_OFFLINE_RUSTC', 'EXOMONAD_OFFLINE_CC',
    'PATH', 'HOME', 'USER', 'LOGNAME', 'XDG_RUNTIME_DIR', 'DBUS_SESSION_BUS_ADDRESS',
    'LD_LIBRARY_PATH', 'TMPDIR', 'TMP', 'TEMP', 'TEMPDIR',
    'TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER', 'TIDEPOOL_COMPILER_DEPLOYMENT',
    'TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT',
    'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG',
    'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256',
    'TIDEPOOL_PRELUDE_DIR', 'TIDEPOOL_GHC_LIBDIR', 'GHC_LIBDIR',
    'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES', 'TIDEPOOL_EXTRACT_DAEMON_SOCKET', 'TIDEPOOL_EXTRACT_NO_DAEMON',
    'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT',
    'TIDEPOOL_EXTRACT_DAEMON_LOG', 'TIDEPOOL_KEEP_TEST_LOGS',
    'TIDEPOOL_TEST_ARTIFACT_ROOT', 'TIDEPOOL_TEST_DIAGNOSTIC_SCOPE',
    'TIDEPOOL_TEST_COMPILER_DIAGNOSTICS', 'TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC',
    'TIDEPOOL_COMPILE_CACHE_DIR',
    'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS', 'TIDEPOOL_TIMING', 'TIDEPOOL_MEMO_TRACE',
    'TIDEPOOL_TEST_TRACE_PROFILE', 'TIDEPOOL_TIMING_SUMMARY',
    'RUST_LOG', 'RUST_BACKTRACE', 'TIDEPOOL_LOG',
    'TIDEPOOL_TEST_BASH', 'TIDEPOOL_TEST_SLEEP', 'TIDEPOOL_BROWSER_NODE',
    'TIDEPOOL_TEST_SYSTEMD_RUN', 'TIDEPOOL_TEST_SYSTEMCTL',
    'TIDEPOOL_BROWSER_DRIVER', 'EXOMONAD_EMBEDDED_ASSET_ROOT',
    'EXOMONAD_WORKSPACE_GITLINK', 'EXOMONAD_WORKSPACE_GIT_BUNDLE',
    'EXOMONAD_NIX_BIN', 'EXOMONAD_NIX_OFFLINE',
    'PLAYWRIGHT_BROWSERS_PATH', 'TIDEPOOL_M3_FIXTURE_DIR',
    'TIDEPOOL_FREER_RESUME_FIXTURE_DIR', 'TIDEPOOL_FREER_RETENTION_FIXTURE_DIR',
    # proptest 1.11 Config::contextualize_config owns these standard controls.
    'PROPTEST_CASES', 'PROPTEST_RNG_SEED', 'PROPTEST_RNG_ALGORITHM',
    'PROPTEST_MAX_LOCAL_REJECTS', 'PROPTEST_MAX_GLOBAL_REJECTS',
    'PROPTEST_MAX_FLAT_MAP_REGENS', 'PROPTEST_MAX_SHRINK_TIME',
    'PROPTEST_MAX_SHRINK_ITERS', 'PROPTEST_MAX_DEFAULT_SIZE_RANGE',
    'PROPTEST_FORK', 'PROPTEST_TIMEOUT', 'PROPTEST_VERBOSE',
    'PROPTEST_DISABLE_FAILURE_PERSISTENCE',
)


def delegated_tools(environment):
    """Bind both manager tools once; declared tools never fall back to PATH."""
    selections = {'systemd-run': 'TIDEPOOL_TEST_SYSTEMD_RUN',
                  'systemctl': 'TIDEPOOL_TEST_SYSTEMCTL'}
    declared = [key in environment for key in selections.values()]
    if any(declared) and not all(declared):
        raise OSError('delegated runner requires both declared systemd tools')
    tools = {}
    for executable, key in selections.items():
        if not any(declared):
            # Frozen qualification supplies its verified runtime-tools PATH.
            tools[executable] = executable
            continue
        path = Path(environment[key])
        if not path.is_absolute() or not path.is_file() or not os.access(path, os.X_OK):
            raise OSError(f'declared delegated tool is not an absolute executable: {key}={path}')
        tools[executable] = str(path.resolve(strict=True))
    return tools


def delegated_command(args, timeout, service_slice, record, environment=None, declared_resources=()):
    unit = 'tidepool-libtest-' + uuid.uuid4().hex + '.service'
    for key in ('manager_admission', 'manager_wait_success', 'launcher_wait_exit_code',
                'admission_observer_stopped', 'cleanup_error'):
        record.pop(key, None)
    child_environment = os.environ if environment is None else environment
    tools = delegated_tools(child_environment)
    environment_names = sorted(set(DELEGATED_ENVIRONMENT).union(declared_resources).intersection(child_environment))
    # Keep failed units loaded until the observer captures their invocation;
    # successful units are fenced by --wait before systemd unloads them.
    owned = record.get('compiler_mode') == 'owned-resident'
    # Integer seconds preserve the grace even for large finite action budgets;
    # systemd owns refusal of durations outside its supported range.
    watchdog = math.ceil(timeout) + OWNER_FINISH_GRACE + 5 if owned else timeout
    watchdog_argument = str(watchdog) if owned else format(watchdog, 'g')
    record['service_watchdog_seconds'] = watchdog
    command = [
        tools['systemd-run'], '--user', '--pipe', '--wait',
        '--service-type=exec', '--property=Delegate=yes',
        '--property=KillMode=control-group', '--property=TimeoutStopSec=5s',
        f'--property=RuntimeMaxSec={watchdog_argument}s', '--slice=' + service_slice,
        '--unit=' + unit, '--working-directory=' + os.getcwd(),
    ]
    if record.get('compiler_mode') == 'owned-resident':
        command.append('--property=DelegateSubgroup=compiler-owner')
        separator = args.index('--')
        frontend, child = args[0], args[separator + 1:]
        helper = [sys.executable, str(Path(__file__).resolve()),
                  '--exec-delegated-child', unit, frontend,
                  record['child_scope_report'], '--', *child]
        args = [*args[:separator + 1], *helper]
        record['child_scope_helper'] = {
            'interpreter': launch_file_identity(sys.executable),
            'script': launch_file_identity(Path(__file__).resolve()),
            'report': record['child_scope_report'],
        }
    excluded = record.get('excluded_environment_names', [])
    if excluded:
        command.append('--property=UnsetEnvironment=' + ' '.join(excluded))
    command.extend('--setenv=' + key + '=' + child_environment[key] for key in environment_names)
    command.extend(['--', *args])
    record.update(unit=unit, service_slice=service_slice,
                  environment_names=environment_names, systemd_tools=tools,
                  cleanup_confirmed=False)
    return command, unit


def cgroup_membership(pid):
    entries = [line[3:] for line in Path(f'/proc/{pid}/cgroup').read_text().splitlines()
               if line.startswith('0::')]
    if (len(entries) != 1 or not entries[0].startswith('/')
            or any(part in ('', '.', '..') for part in entries[0].split('/')[1:])):
        raise ValueError('one absolute cgroup v2 membership is required')
    return Path(entries[0])


def exec_delegated_child(argv):
    """Join only this child to its fresh delegated leaf, then preserve its PID by exec."""
    if (len(argv) < 5 or argv[3] != '--'
            or not re.fullmatch(r'tidepool-libtest-[0-9a-f]{32}\.service', argv[0])):
        raise ValueError('invalid delegated child invocation')
    unit, frontend_text, report_text, _, *program = argv
    frontend, report = Path(frontend_text), Path(report_text)
    if (not frontend.is_absolute() or not frontend.is_file()
            or not report.is_absolute() or not report.parent.is_dir()
            or not Path(program[0]).is_absolute() or not Path(program[0]).is_file()):
        raise ValueError('delegated child requires explicit executable and report paths')
    pid, parent_pid = os.getpid(), os.getppid()
    membership = cgroup_membership('self')
    if (membership.name != 'compiler-owner' or membership.parent.name != unit
            or cgroup_membership(parent_pid) != membership
            or not os.path.samefile(f'/proc/{parent_pid}/exe', frontend)):
        raise ValueError('delegated child is not attached to its issuing compiler owner')
    service = Path('/sys/fs/cgroup') / str(membership.parent).lstrip('/')
    leaf = service / 'test'
    # systemd starts the owner in its subgroup, leaving the delegated service
    # root empty. Kernel controller admission refuses any unexpected root process.
    leaf.mkdir()
    (service / 'cgroup.subtree_control').write_text('+memory')
    (leaf / 'cgroup.procs').write_text('0')
    expected = membership.parent / 'test'
    if os.getppid() != parent_pid or cgroup_membership('self') != expected:
        raise ValueError('delegated child placement changed before exec')
    with report.open('x') as stream:
        json.dump({'schema': 1, 'unit': unit, 'pid': pid, 'parent_pid': parent_pid,
                   'compiler_cgroup': str(membership), 'test_cgroup': str(expected)}, stream)
        stream.write('\n')
    os.execv(program[0], program)


def observe_delegated_admission(unit, record, finished, final=False):
    """A registered transient invocation proves this launch reached the manager."""
    first = True
    while first or (not final and not finished.is_set()):
        first = False
        try:
            observed = subprocess.run([
                record.get('systemd_tools', {}).get('systemctl', 'systemctl'),
                '--user', 'show', '--property=Id',
                '--property=LoadState', '--property=Transient',
                '--property=InvocationID', '--property=ControlGroup', unit,
            ], capture_output=True, text=True, timeout=1, check=False)
            state = dict(line.split('=', 1) for line in observed.stdout.splitlines() if '=' in line)
            if (observed.returncode == 0 and state.get('Id') == unit
                    and state.get('LoadState') == 'loaded' and state.get('Transient') == 'yes'
                    and re.fullmatch(r'[a-fA-F0-9]{32}', state.get('InvocationID', ''))):
                record['manager_admission'] = state
                return
        except (OSError, subprocess.SubprocessError) as error:
            record['manager_observation_error'] = str(error)
        if final:
            return
        finished.wait(0.05)


def finish_delegated_owner(unit, record, process):
    """Cancel only the authenticated workload; let its existing owner finish."""
    try:
        admitted = record.get('manager_admission')
        if not admitted:
            raise ValueError('no observed manager invocation for workload cancellation')
        observed = subprocess.run([
            record['systemd_tools']['systemctl'], '--user', 'show',
            '--property=Id', '--property=InvocationID', '--property=ControlGroup', unit,
        ], capture_output=True, text=True, timeout=2, check=False)
        current = dict(line.split('=', 1) for line in observed.stdout.splitlines() if '=' in line)
        group = current.get('ControlGroup', '')
        if (observed.returncode != 0 or current.get('Id') != unit
                or current.get('InvocationID') != admitted.get('InvocationID')
                or not group.startswith('/') or str(Path(group)) != group
                or '..' in Path(group).parts or Path(group).name != unit
                or group != admitted.get('ControlGroup')):
            raise ValueError('manager invocation or service cgroup changed')
        scope = json.loads(Path(record['child_scope_report']).read_text())
        if (not isinstance(scope, dict) or scope.get('unit') != unit
                or scope.get('compiler_cgroup') != group + '/compiler-owner'
                or scope.get('test_cgroup') != group + '/test'):
            raise ValueError('workload scope report differs from admitted service')
        # cgroup.kill recursively targets only the issued test subtree; the
        # compiler-owner sibling remains available to issue retirement proof.
        (Path('/sys/fs/cgroup') / group.lstrip('/') / 'test/cgroup.kill').write_text('1')
        record['workload_cancellation'] = {'status': 'requested', 'invocation': current,
                                           'owner_finish_grace_seconds': OWNER_FINISH_GRACE}
        stdout, stderr = process.communicate(timeout=OWNER_FINISH_GRACE)
        record.update(owner_finish_exit_code=process.returncode,
                      launcher_wait_exit_code=process.returncode,
                      manager_wait_success=process.returncode == 0)
        record['workload_cancellation']['owner_wait'] = 'exited'
        return stdout, stderr
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        record['owner_finish_error'] = str(error)
        return None


def stop_delegated_service(unit, record):
    """Stop only this launch's service, including descendants outside client PGID."""
    base = [record.get('systemd_tools', {}).get('systemctl', 'systemctl'), '--user']
    try:
        try:
            stopped = subprocess.run([*base, 'stop', unit], capture_output=True,
                                     text=True, timeout=10, check=False)
        except subprocess.TimeoutExpired:
            subprocess.run([*base, 'kill', '--kill-whom=all', '--signal=KILL', unit],
                           capture_output=True, text=True, timeout=5, check=False)
            stopped = subprocess.run([*base, 'stop', unit], capture_output=True,
                                     text=True, timeout=10, check=False)
        observed = subprocess.run([
            *base, 'show', '--property=LoadState', '--property=ActiveState', unit,
        ], capture_output=True, text=True, timeout=5, check=False)
        state = dict(line.split('=', 1) for line in observed.stdout.splitlines() if '=' in line)
        reset_failed_exit_code = None
        if (observed.returncode == 0 and state.get('LoadState') == 'loaded'
                and state.get('ActiveState') == 'failed'):
            reset = subprocess.run([*base, 'reset-failed', unit], capture_output=True,
                                   text=True, timeout=5, check=False)
            reset_failed_exit_code = reset.returncode
            if reset.returncode == 0:
                observed = subprocess.run([
                    *base, 'show', '--property=LoadState', '--property=ActiveState', unit,
                ], capture_output=True, text=True, timeout=5, check=False)
                state = dict(line.split('=', 1) for line in observed.stdout.splitlines() if '=' in line)
        wait_fenced = record.get('manager_wait_success') is True
        service_stopped = (
            observed.returncode == 0 and state.get('LoadState') == 'not-found'
            and (wait_fenced or (stopped.returncode == 0
                                 and reset_failed_exit_code in (None, 0)))
        ) or (
            stopped.returncode == 0 and observed.returncode == 0
            and state.get('LoadState') == 'loaded' and state.get('ActiveState') == 'inactive'
        )
        record.update(stop_exit_code=stopped.returncode,
                      observation_exit_code=observed.returncode, state=state,
                      reset_failed_exit_code=reset_failed_exit_code,
                      cleanup_confirmed=((bool(record.get('manager_admission')) or wait_fenced)
                                         and record.get('admission_observer_stopped', True)
                                         and service_stopped))
        if not record['cleanup_confirmed']:
            record['cleanup_error'] = ('delegated launch admission is unknown; absent unit does not fence a queued start'
                if not (record.get('manager_admission') or record.get('manager_wait_success') is True)
                else 'exact delegated service is not confirmed stopped')
    except (OSError, subprocess.SubprocessError) as error:
        record.update(cleanup_confirmed=False, cleanup_error=str(error))


def execute(args, timeout, service_slice=None, service_record=None, environment=None, declared_resources=()):
    """Run a command in its own process group, reaping it even after timeout."""
    if INTERRUPT_SIGNAL is not None:
        error = RunnerInterrupted(INTERRUPT_SIGNAL)
        error.process_cleanup_status = 'not_started'
        raise error
    command, unit = args, None
    try:
        if service_slice is not None:
            command, unit = delegated_command(args, timeout, service_slice, service_record, environment, declared_resources)
        process = subprocess.Popen(
            command,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            errors='replace',
            start_new_session=True,
            env=environment,
        )
    except OSError as error:
        error.process_cleanup_status = 'not_started'
        raise
    process._tidepool_delegated = unit is not None
    observer, observer_finished = None, threading.Event()
    failure = None
    try:
        _register_process(process)
        if unit is not None:
            observer = threading.Thread(target=observe_delegated_admission,
                args=(unit, service_record, observer_finished), daemon=True)
            observer.start()
        if unit is None:
            stdout, stderr = process.communicate(timeout=timeout)
        else:
            deadline = time.monotonic() + timeout
            while True:
                if INTERRUPT_SIGNAL is not None:
                    raise RunnerInterrupted(INTERRUPT_SIGNAL)
                remaining = max(0, deadline - time.monotonic())
                try:
                    stdout, stderr = process.communicate(
                        timeout=min(remaining, CANCELLATION_POLL_INTERVAL))
                    break
                except subprocess.TimeoutExpired:
                    # communicate retains partial output across retries. The
                    # service can hold its pipes after the client was killed.
                    if INTERRUPT_SIGNAL is not None:
                        raise RunnerInterrupted(INTERRUPT_SIGNAL)
                    if time.monotonic() >= deadline:
                        raise
        if unit is not None:
            # A successful --wait fences a queued start even when a fast
            # successful unit unloaded before InvocationID polling saw it.
            # Failed units remain loaded without --collect until exact cleanup
            # resets their failure; nonzero service status is not a wait fence.
            service_record.update(launcher_wait_exit_code=process.returncode,
                                  manager_wait_success=process.returncode == 0)
    except subprocess.TimeoutExpired as error:
        failure = error
    except BaseException as error:
        failure = error
    finally:
        try:
            if unit is not None:
                observer_finished.set()
                if observer is not None:
                    observer.join(timeout=2)
                service_record['admission_observer_stopped'] = observer is None or not observer.is_alive()
                if (not service_record.get('manager_admission')
                        and service_record.get('manager_wait_success') is not True):
                    # The polling observer can finish just before systemd retains
                    # a fast failed unit. Query once synchronously before stop or
                    # reset-failed can erase the exact invocation receipt.
                    observe_delegated_admission(unit, service_record,
                                                observer_finished, final=True)
                if (failure is not None
                        and service_record.get('compiler_mode') == 'owned-resident'):
                    drained = finish_delegated_owner(unit, service_record, process)
                    if drained is not None:
                        stdout, stderr = drained
                stop_delegated_service(unit, service_record)
            if failure is not None:
                stdout, stderr = _kill_and_reap(process)
                if isinstance(failure, subprocess.TimeoutExpired):
                    failure = subprocess.TimeoutExpired(
                        args, timeout, output=stdout or failure.output,
                        stderr=stderr or failure.stderr)
                elif isinstance(failure, RunnerInterrupted):
                    failure.output, failure.stderr = stdout, stderr
        finally:
            _unregister_process(process)
    # Test leaders sometimes leave a detached same-group child after a passing
    # result. The process group remains the cleanup owner through this point.
    cleanup_confirmed = (confirm_process_group_cleanup(process.pid) if unit is None
                         else service_record.get('cleanup_confirmed') is True)
    if failure is not None:
        failure.cleanup_confirmed = cleanup_confirmed
        raise failure
    result = subprocess.CompletedProcess(args, process.returncode, stdout, stderr)
    result.cleanup_confirmed = cleanup_confirmed
    return result


def names(binary, *args):
    result = execute([binary, '--list', '--format', 'terse', *args], DISCOVERY_TIMEOUT)
    if result.returncode:
        raise RuntimeError(f"test discovery failed ({result.returncode}): {result.stderr}")
    found = []
    for line in result.stdout.splitlines():
        if not line:
            continue
        if not line.endswith(': test'):
            raise RuntimeError(f'unexpected libtest discovery output: {line!r}')
        found.append(line[:-6])
    if len(found) != len(set(found)):
        raise RuntimeError('duplicate libtest names')
    return found


def resolve_resource_environment(names):
    """Bind declared paths after clearing ambient compiler selections."""
    selected = {}
    for name in names:
        value = os.environ.get(name)
        if not value:
            raise RuntimeError(f'declared resource environment is missing: {name}')
        # Keep Buck's logical artifact/symlink path. Resource consumers retain
        # their own authority checks; the runner only supplies an absolute path.
        path = Path(value).absolute()
        if not path.exists():
            raise RuntimeError(f'declared resource does not exist: {name}={path}')
        selected[name] = str(path)
    source_config = selected.get('TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG')
    if source_config is not None:
        # The declared service producer owns this fixed sibling. This is launch
        # data, not service authority. The frontend must measure these bytes;
        # admission must check the independently configured deployment digest.
        digest_file = Path(source_config).with_suffix('.sha256')
        with digest_file.open('rb') as stream:
            digest = stream.read(66)
        if re.fullmatch(rb'[0-9a-f]{64}\n', digest) is None:
            raise RuntimeError(f'invalid declared compiler service digest: {digest_file}')
        selected['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256'] = digest[:-1].decode('ascii')
    # Source-backed libtests may inherit caller variables even when Buck did
    # not declare them. Clear these selectors before either direct or delegated
    # execution, then restore only paths explicitly bound as runner resources.
    for name in execution_contract.COMPILER_ENV:
        os.environ.pop(name, None)
    os.environ.update(selected)


def validate_rooted_compiler_resources(declared_resources):
    missing = sorted(set(ROOTED_COMPILER_RESOURCES) - set(declared_resources))
    if missing:
        raise RuntimeError('rooted compiler requires declared service resources: ' + ', '.join(missing))
    for name in ('LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES'):
        if name in declared_resources:
            raise RuntimeError('rooted compiler refuses generic loader resource: ' + name)


class SingleSelection(argparse.Action):
    """Target-owned selections cannot be replaced by appended argv."""
    def __call__(self, parser, namespace, value, option_string=None):
        if getattr(namespace, self.dest, None) is not None:
            parser.error(f'{option_string} may be supplied only once')
        setattr(namespace, self.dest, value)


def parse_args(argv, *, require_binary=True):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    if require_binary:
        parser.add_argument('binary', type=lambda value: str(Path(value).resolve(strict=True)))
    parser.add_argument('--execution-contract', type=Path, action=SingleSelection, required=require_binary,
                        help='owner-issued canonical test family contract')
    parser.add_argument('--execution-family', action=SingleSelection,
                        help='select one canonical execution family')
    parser.add_argument('--declared-exact', action='append', default=[], metavar='TEST_NAME',
                        help='target-declared alias member; public --exact can only narrow these')
    parser.add_argument('--declared-count', type=int, action=SingleSelection,
                        help='target-declared alias count, checked before public selection')
    parser.add_argument('--resource-env', action='append', default=[], metavar='NAME',
                        help='resolve this declared single-path environment input before any test process')
    parser.add_argument('--list', action='store_true',
                        help='list selected cases without preparing or running them')
    parser.add_argument(
        '--exact', action='append', dest='exact_names', metavar='TEST_NAME',
        help='run this exact fully qualified test name; may be repeated',
    )
    parser.add_argument(
        '--expected-count', type=int, action=SingleSelection,
        help='require this many selected tests (defaults to the number of --exact names)',
    )
    parser.add_argument(
        '--ignored', action='store_true', default=None,
        help='narrow selected family or alias to ignored tests',
    )
    parser.add_argument(
        '--timeout', type=float, default=DEFAULT_TIMEOUT,
        help=f'default seconds per test process unless a case has its own timeout (default: {DEFAULT_TIMEOUT})',
    )
    parser.add_argument(
        '--case-timeout', action='append', default=[], metavar='NAME=SECONDS',
        help='override the timeout of a selected exact test name; may be repeated',
    )
    parser.add_argument(
        '--jobs', type=int,
        help='maximum concurrent test processes (focused selection defaults to 1)',
    )
    for flag in ('foreground-jobs', 'preparation-jobs'):
        parser.add_argument('--' + flag, type=int,
                            help='positive per-request compiler allowance; owned-resident only')
    parser.add_argument('--compiler-lanes', type=int,
                        help='concurrent transactions per resident compiler worker process')
    parser.add_argument('--compiler-workers', type=int,
                        help='resident compiler worker processes; owned-resident only (default: 1)')
    parser.add_argument('--retained-workspace', type=Path, action=SingleSelection,
                        help='existing absolute parent for a family requiring retained workspace evidence')
    parser.add_argument('--output-dir', type=Path,
                         help='retain bounded stdout/stderr and outcomes in a fresh or empty directory')
    parser.add_argument('--retain-artifacts', action='store_true',
                        help='preserve per-case artifact roots after passing tests')
    parser.add_argument('--trace-profile', choices=('full', 'minimal'),
                        help='compiler/campaign trace detail profile for a retained case')
    parser.add_argument('--compiler-diagnostics', choices=('capture', 'off'), default='capture',
                        help='compiler output/source retention, independent of trace detail (default: capture)')
    parser.add_argument('--transaction-gc-diagnostic', action='store_true',
                        help='force and verify a major GC at compiler END (owned full traces only)')
    options = parser.parse_args(argv)
    if options.transaction_gc_diagnostic and not options.retain_artifacts:
        parser.error('--transaction-gc-diagnostic requires --retain-artifacts')
    if options.compiler_workers is not None and options.compiler_workers <= 0:
        parser.error('--compiler-workers must be positive')
    if options.transaction_gc_diagnostic and (options.compiler_lanes or 1) > 1:
        parser.error('--transaction-gc-diagnostic requires one transaction at a time per process')
    for flag in ('foreground_jobs', 'preparation_jobs', 'compiler_lanes'):
        value = getattr(options, flag)
        if value is not None:
            if value <= 0 or value > (1 << 32) - 1:
                parser.error('--' + flag.replace('_', '-') + ' must be a positive u32')
    if options.retain_artifacts and options.output_dir is None:
        parser.error('--retain-artifacts requires --output-dir')
    if options.trace_profile is not None and options.output_dir is None:
        parser.error('--trace-profile requires --output-dir')
    if options.compiler_diagnostics == 'off' and options.output_dir is None:
        parser.error('--compiler-diagnostics off requires --output-dir')
    if options.trace_profile == 'full' and not options.retain_artifacts:
        parser.error('--trace-profile full requires --retain-artifacts')
    if (len(options.resource_env) != len(set(options.resource_env))
            or any(not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]*', name)
                   for name in options.resource_env)):
        parser.error('--resource-env names must be valid and unique')
    if not math.isfinite(options.timeout) or options.timeout <= 0:
        parser.error('--timeout must be positive and finite')
    case_timeouts = {}
    for override in options.case_timeout:
        name, separator, value = override.partition('=')
        try:
            seconds = float(value)
        except ValueError:
            parser.error('--case-timeout must be NAME=SECONDS with positive finite seconds')
        if not name or not separator or not math.isfinite(seconds) or seconds <= 0:
            parser.error('--case-timeout must be NAME=SECONDS with positive finite seconds')
        if name in case_timeouts:
            parser.error('--case-timeout names must be unique')
        case_timeouts[name] = seconds
    options.case_timeouts = case_timeouts
    if options.jobs is not None and options.jobs <= 0:
        parser.error('--jobs must be positive')
    if options.declared_count is not None:
        if options.declared_count <= 0 or not options.declared_exact:
            parser.error('--declared-count requires --declared-exact and a positive count')
    if len(options.declared_exact) != len(set(options.declared_exact)):
        parser.error('--declared-exact names must be unique')
    if options.expected_count is not None and options.expected_count <= 0:
        parser.error('--expected-count must be positive')
    if options.exact_names and options.expected_count is None:
        options.expected_count = len(options.exact_names)
    if options.exact_names and len(options.exact_names) != len(set(options.exact_names)):
        parser.error('--exact names must be unique')
    return options


def select_tests(all_names, ignored_names, options, assignment, family_name):
    if not ignored_names.issubset(all_names):
        raise RuntimeError('ignored tests missing from discovery')
    candidates = [name for name in all_names if assignment[name] == family_name]
    if options.declared_exact:
        outsiders = sorted(set(options.declared_exact) - set(candidates))
        if outsiders:
            raise RuntimeError(f'declared alias names are outside selected family: {outsiders!r}')
        candidates = list(options.declared_exact)
        if options.declared_count is not None and len(candidates) != options.declared_count:
            raise RuntimeError(f'expected {options.declared_count} declared alias tests, discovered {len(candidates)}')
    if options.exact_names is not None:
        missing = [name for name in options.exact_names if name not in all_names]
        if missing:
            raise RuntimeError(f'exact test names not discovered: {missing!r}')
        outsiders = [name for name in options.exact_names if name not in candidates]
        if outsiders:
            raise RuntimeError(f'exact test names are outside selected family or alias: {outsiders!r}')
        selected = list(options.exact_names)
    else:
        selected = [name for name in candidates if options.ignored is None or name in ignored_names]
    wrong_ignored_mode = [name for name in selected if options.ignored is True and name not in ignored_names]
    if wrong_ignored_mode:
        raise RuntimeError(f'exact test names are not all ignored: {wrong_ignored_mode!r}')
    if not selected:
        raise RuntimeError('no tests selected')
    if options.expected_count is not None and len(selected) != options.expected_count:
        raise RuntimeError(f'expected {options.expected_count} selected tests, discovered {len(selected)}')
    unknown_timeouts = sorted(set(options.case_timeouts) - set(selected))
    if unknown_timeouts:
        raise RuntimeError(f'case timeout names are not selected: {unknown_timeouts!r}')
    return selected


def validate_family_resources(family, declared_resources, *,
                              foreground_jobs=None, preparation_jobs=None, compiler_workers=None, compiler_lanes=None):
    requirement = execution_contract.family_requirement(family)
    required = set(requirement['resource_env'])
    declared = set(declared_resources)
    if required != declared:
        raise ValueError('execution family resource bindings differ: missing ' + repr(sorted(required - declared))
                         + ', unexpected ' + repr(sorted(declared - required)))
    if requirement['compiler'] in ('rooted', 'owned-rooted'):
        validate_rooted_compiler_resources(requirement['resource_env'])
    topology = (foreground_jobs, preparation_jobs, compiler_workers, compiler_lanes)
    if any(value is not None for value in topology) and requirement['compiler'] != 'owned-rooted':
        raise ValueError('compiler allowances and workers require owned-rooted execution')
    return requirement


def validate_transaction_gc(requirement, profile, retain):
    if requirement['compiler'] != 'owned-rooted' or family_trace_profile(requirement, profile) != 'full' or not retain:
        raise ValueError('transaction GC diagnostic requires an owned compiler with retained full traces')


def retained_workspace_binding(requirement, path):
    name = 'TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT'
    if name not in requirement['resource_env']:
        if path is not None:
            raise ValueError('selected family does not accept --retained-workspace')
        return {}
    if path is None:
        raise ValueError('selected family requires --retained-workspace with an existing absolute directory')
    path = Path(path)
    if not path.is_absolute():
        raise ValueError('--retained-workspace must be an absolute directory')
    if not stat.S_ISDIR(path.stat().st_mode):
        raise ValueError('--retained-workspace must name a directory')
    return {name: str(path)}


class LibtestSummary(NamedTuple):
    succeeded: bool
    passed: int
    failed: int
    ignored: int


def terminal_summary(stdout):
    """The last unprefixed libtest result owns both outcome and counts."""
    if isinstance(stdout, bytes):
        stdout = stdout.decode(errors='replace')
    last = None
    for line in (stdout or '').splitlines():
        if not line.startswith('test result: '):
            continue
        match = EXECUTION_RESULT.fullmatch(line)
        if match is None:
            last = None
            continue
        outcome, passed, failed, ignored = match.groups()
        last = LibtestSummary(outcome == 'ok', int(passed), int(failed), int(ignored))
    return last


def record_actual_counts(record, summary, delegated=False):
    if record is not None and summary is not None:
        record.update(executed_test_count=summary.passed + summary.failed,
                      passed_test_count=summary.passed, failed_test_count=summary.failed,
                      ignored_test_count=summary.ignored)
        if delegated and summary.passed + summary.failed > 0:
            record['process_execution_count'] = 1


def compiler_trace_context(row):
    """Resolve tracing's nearest request context without counting span copies."""
    if not isinstance(row, dict):
        raise ValueError('compiler trace row is not an object')
    contexts = row.get('spans', [])
    if not isinstance(contexts, list):
        raise ValueError('compiler trace spans are not a list')
    contexts = [*contexts, row.get('span', {}), row.get('fields', row)]
    merged = {}
    request = False
    for context in contexts:
        if not isinstance(context, dict):
            raise ValueError('compiler trace context is not an object')
        request |= context.get('name') == 'compile_request' or 'compile_request' in context
        for key in ('execution_layer', 'physical_execution', 'request_mode',
                    'compile_request', 'daemon_epoch', 'admission_id', 'request_ordinal'):
            if key in context:
                merged[key] = context[key]
    return merged, request


class CompilerTraceLayer(Enum):
    PHYSICAL = 'physical'
    ENDPOINT_SUBMISSION = 'endpoint_submission'
    TRANSACTION_WRAPPER = 'transaction_wrapper'
    REQUEST_PREPARATION = 'request_preparation'


class CompilerPreparationStage(Enum):
    INGRESS = 'ingress_and_correlation'
    WORKER_ENCODING = 'worker_encoding'


def compiler_request_owner(context):
    """Exact daemon request coordinates, never inferred from a display token."""
    epoch, admission, ordinal, correlation = (context.get(key) for key in
        ('daemon_epoch', 'admission_id', 'request_ordinal', 'compile_request'))
    if (bounded_trace_identity(epoch) and bounded_trace_identity(correlation)
            and type(admission) is int and 0 < admission < 1 << 64
            and type(ordinal) is int and 0 < ordinal < 1 << 64):
        return epoch, admission, ordinal, correlation
    return None


def compiler_preparation_observation(context, fields):
    """Decode one preparation stage; absent owner/metrics remain unknown."""
    stage = CompilerPreparationStage(fields.get('stage'))
    owner = compiler_request_owner(context)
    if owner is None:
        raise ValueError('preparation has no issued daemon request owner')
    if stage is CompilerPreparationStage.INGRESS:
        elapsed = ('decode_ns', 'grant_ns', 'correlation_ns')
        counts = ('ingress_argument_bytes', 'typed_decodes', 'cli_parses',
                  'correlation_encoded_bytes')
    else:
        elapsed = ('placement_ns', 'encoding_ns')
        counts = ('worker_encoded_bytes',)
    metrics = {key: fields.get(key) for key in (*elapsed, *counts)}
    if any(type(value) is not int or not 0 <= value < 1 << 64
           for value in metrics.values()):
        raise ValueError('preparation metrics are missing or invalid')
    return {'stage': stage.value, 'daemon_epoch': owner[0], 'admission_id': owner[1],
            'request_ordinal': owner[2], 'compile_request': owner[3], 'metrics': metrics,
            'elapsed_ns': sum(metrics[key] for key in elapsed)}, owner


def compiler_job_grants(queue, requested):
    """Summarize exact dequeued admission grants; missing fields stay unknown."""
    admissions, invalid = [], 0
    for record in queue.get('records', []):
        fields = record['row'].get('fields', record['row'])
        workload, jobs, capabilities = (fields.get(key) for key in
                                      ('compiler_workload', 'compiler_jobs', 'compiler_capabilities'))
        valid = (workload in ('foreground', 'preparation') and type(jobs) is int and jobs > 0
                 and type(capabilities) is int and capabilities > 0)
        invalid += not valid
        maximum = requested.get('requested_' + str(workload) + '_jobs')
        admissions.append({
            'daemon_epoch': record['daemon_epoch'], 'admission_id': record['admission_id'],
            'workload': workload, 'jobs': jobs, 'capabilities': capabilities,
            'requested_jobs': maximum,
            'below_requested_maximum': jobs < maximum if valid and maximum is not None else None,
            'exceeds_requested_maximum': jobs > maximum if valid and maximum is not None else None,
            'valid': valid, 'source': 'compiler job dequeued',
        })
    complete = (queue.get('complete') is True and bool(admissions) and invalid == 0
                and not any(row['exceeds_requested_maximum'] is True for row in admissions))
    return {'status': 'observed' if complete else 'partial_or_unknown', 'complete': complete,
            'admissions': admissions, 'invalid_grant_count': invalid,
            'observed_jobs': sorted({row['jobs'] for row in admissions if row['valid']}),
            'observed_capabilities': sorted({row['capabilities'] for row in admissions if row['valid']}),
            'interpretation': 'Requested widths are maxima; admitted grants may be capacity capped. Worker processes and test concurrency are separate.'}


def compiler_trace_rows(trace, scan):
    """Scan a finite file snapshot with bounded rows, draining oversized lines.

    Retention limits belong to the aggregators. A row limit is missing evidence,
    not proof of malformed JSON; only complete, bounded rows are decoded.
    """
    scan.update(complete=False, examined_bytes=0, row_count=0, malformed_lines=0,
                oversized_lines=0, incomplete_lines=0, changed_during_scan=False)
    if trace.is_symlink():
        raise ValueError('compiler diagnostic trace must not be a symlink')
    with trace.open('rb') as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise ValueError('compiler diagnostic trace must be a regular file')
        scan['trace_bytes'] = before.st_size
        remaining = before.st_size
        digest = hashlib.sha256()
        while remaining:
            line = stream.readline(min(remaining, TRACE_LINE_LIMIT + 1))
            if not line:
                scan['incomplete_lines'] += 1
                break
            remaining -= len(line)
            scan['examined_bytes'] += len(line)
            digest.update(line)
            if len(line) > TRACE_LINE_LIMIT:
                scan['oversized_lines'] += 1
                # Recover the next line without treating fragments as JSON.
                while not line.endswith(b'\n') and remaining:
                    line = stream.readline(min(remaining, 64 << 10))
                    if not line:
                        break
                    remaining -= len(line)
                    scan['examined_bytes'] += len(line)
                    digest.update(line)
                if not line.endswith(b'\n'):
                    scan['incomplete_lines'] += 1
                continue
            if not line.endswith(b'\n'):
                scan['incomplete_lines'] += 1
                continue
            scan['row_count'] += 1
            try:
                yield json.loads(line), len(line)
            except (ValueError, UnicodeDecodeError):
                scan['malformed_lines'] += 1
        after = os.fstat(stream.fileno())
        current = trace.stat()
        def stamp(value):
            return (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns)
        scan['changed_during_scan'] = stamp(before) != stamp(after) or stamp(after) != stamp(current)
        scan['sha256'] = digest.hexdigest()
        scan['sha256_scope'] = 'examined_bytes'
        scan['complete'] = (scan['examined_bytes'] == before.st_size
                            and not scan['changed_during_scan']
                            and not scan['malformed_lines']
                            and not scan['oversized_lines']
                            and not scan['incomplete_lines'])


def bounded_trace_identity(value):
    return (isinstance(value, str) and bool(value)
            and len(value.encode('utf-8')) <= TRACE_IDENTITY_BYTE_LIMIT)


def transaction_input_identity(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, 'rb') as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise ValueError('transaction input is not a regular file')
        if before.st_size == 0:
            raise ValueError('transaction input is empty')
        if before.st_size > TRANSACTION_REQUEST_BYTE_LIMIT:
            raise ValueError('transaction input exceeds diagnostic request bound')
        digest, size = hashlib.sha256(), 0
        while chunk := stream.read(64 << 10):
            size += len(chunk)
            if size > TRANSACTION_REQUEST_BYTE_LIMIT:
                raise ValueError('transaction input exceeds diagnostic request bound')
            digest.update(chunk)
        after = os.fstat(stream.fileno())
        current = path.stat(follow_symlinks=False)
    def identity(value):
        return (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns)
    if identity(before) != identity(after) or identity(before) != identity(current):
        raise ValueError('transaction input changed during observation')
    return size, digest.hexdigest()


def associate_prepared_captures(summaries, capture_paths):
    transactions = summaries['transactions']
    associations = {}
    if (any(row['phase'] == 'prepared' for row in transactions)
            and summaries['transaction_discovery_complete']
            and not summaries['transactions_truncated']):
        by_path = {row['path']: row for row in transactions}
        by_input = {}
        identities_complete = True
        for path in capture_paths:
            directory = path.parent
            try:
                key = (transaction_input_identity(directory / 'compiler-request.bin'),
                       transaction_input_identity(directory / 'compiler-cwd.bin'))
            except (OSError, ValueError) as error:
                summaries['issues'].append(f"{path}: cannot associate prepared capture: {error}")
                identities_complete = False
                continue
            row = by_path.get(str(path))
            if (directory / 'transaction.json.pending').exists() or (directory / 'transaction.json.pending').is_symlink():
                summaries['issues'].append(f'{path}: cannot associate prepared capture: transaction capture still has a pending marker')
                row = None
            # A skipped manifest still occupies its request group. Otherwise an
            # unread duplicate could make a parsed pair appear uniquely issued.
            by_input.setdefault(key, []).append(row)
        # Request content is diagnostic correlation, not a physical-attempt ID.
        # Preparation may retain a separate directory from relocated execution;
        # neither a phase label nor a same-request retry proves unique execution.
        # Unknown input identities could belong to any group, so they prevent
        # every uniqueness claim. Known unrelated groups fail independently.
        if identities_complete:
            for rows in by_input.values():
                if (len(rows) != 2 or any(row is None or row['issue_count'] for row in rows)):
                    continue
                prepared = [row for row in rows if row['phase'] == 'prepared']
                completed = [row for row in rows if row['phase'] == 'compiler_completed']
                if len(prepared) != 1 or len(completed) != 1:
                    continue
                before, after = prepared[0], completed[0]
                if (before['submission'] == 'not_attempted'
                        and before['compiler_process_success'] is None
                        and after['submission'] == 'observed'
                        and type(after['compiler_process_success']) is bool
                        and before['primary_error'] is None and after['primary_error'] is None):
                    associations[before['path']] = after['path']
    for row in transactions:
        if row['path'] in associations:
            row['associated_completed_capture'] = associations[row['path']]
            row['association_basis'] = 'unique_same_case_request_and_cwd_content'
        elif row['phase'] != 'compiler_completed':
            summaries['issues'].append(f"{row['path']}: compiler transaction capture is not completed")


def diagnostic_summaries(artifact_root, compiler_mode='direct'):
    """Keep bounded compiler outcome/timing evidence after success scratch removal."""
    def read_json(path):
        with path.open('rb') as stream:
            data = stream.read((1 << 20) + 1)
        if len(data) > 1 << 20:
            raise ValueError('diagnostic JSON exceeds one MiB summary bound')
        value = json.loads(data)
        if not isinstance(value, dict):
            raise ValueError('diagnostic JSON is not an object')
        return value

    discovery = {'complete': True, 'issues': []}
    summaries = {'transactions': [], 'issues': [], 'owned_compiler_discovery': discovery}
    def incomplete_discovery(kind, path):
        discovery['complete'] = False
        discovery['issues'].append({'kind': kind, 'path': str(path)})
    transaction_root = artifact_root / 'compiler-transactions'
    transactions, transaction_count, scratch_count = [], 0, 0
    summaries['transaction_discovery_complete'] = True
    if transaction_root.is_symlink() or (transaction_root.exists() and not transaction_root.is_dir()):
        summaries['issues'].append('compiler transaction directory must be a directory, not a symlink')
        summaries['transaction_discovery_complete'] = False
    elif transaction_root.exists():
        # Scratch is allocated before admission/cache lookup. Capture.start
        # writes request/cwd before its atomic transaction marker, so only
        # issued capture markers establish an obligation to read that report.
        with os.scandir(transaction_root) as directories:
            for index, entry in enumerate(directories):
                if index >= TRANSACTION_DIRECTORY_LIMIT:
                    summaries['transaction_discovery_complete'] = False
                    summaries['issues'].append('compiler transaction directory discovery bound exceeded')
                    break
                directory = Path(entry.path)
                if entry.is_symlink():
                    summaries['transaction_discovery_complete'] = False
                    summaries['issues'].append(f'compiler transaction directory must not be a symlink: {directory}')
                    continue
                if not entry.is_dir():
                    continue
                markers = ('transaction.json', 'transaction.json.pending', 'compiler-request.bin',
                           'compiler-cwd.bin', 'compiler.stderr', 'consumed-sources.json')
                if any((directory / marker).exists() or (directory / marker).is_symlink()
                       for marker in markers):
                    transaction_count += 1
                    if len(transactions) < TRANSACTION_CAPTURE_LIMIT:
                        transactions.append(directory / 'transaction.json')
                else:
                    scratch_count += 1
        transactions.sort()
    summaries['scratch_without_capture_marker_count'] = scratch_count
    summaries['transaction_count'] = transaction_count
    for path in transactions:
        try:
            if path.is_symlink() or path.parent.is_symlink():
                raise ValueError('compiler transaction marker must not be a symlink')
            report = read_json(path)
            summary = {key: report.get(key) for key in (
                'phase', 'compiler_process_success', 'original_directory',
                'artifact_bytes', 'artifact_byte_limit', 'artifact_entry_limit',
                'submission', 'primary_error')}
            summary['path'] = str(path)
            files = report['files']
            if not isinstance(files, list):
                raise ValueError('compiler diagnostic files are not an array')
            summary['file_count'] = len(files)
            issues = report['issues']
            if not isinstance(issues, list) or any(not isinstance(issue, str) for issue in issues):
                raise ValueError('compiler diagnostic issues are not an array')
            summary['issues'] = [str(issue)[:2048] for issue in issues[:8]]
            summary['issue_count'] = len(issues)
            summary['issues_truncated'] = len(issues) > len(summary['issues'])
            if issues:
                summaries['issues'].append(f'{path}: compiler artifact capture has {len(issues)} issue(s)')
            summaries['transactions'].append(summary)
        except (OSError, ValueError, TypeError, AttributeError, KeyError) as error:
            summaries['issues'].append(f'{path}: {error}')
    summaries['transactions_truncated'] = transaction_count > len(transactions)
    associate_prepared_captures(summaries, transactions)
    def summarize_compiler(compiler):
        result = {'path': str(compiler), 'authority': False, 'issues': []}
        marker = compiler / 'owned-service.json'
        historical = any((compiler / filename).exists() or (compiler / filename).is_symlink()
                         for filename in ('owned-compiler-outcome.json', 'lifecycle.json'))
        if marker.exists() or marker.is_symlink() or historical:
            result['owned_cleanup_status'] = 'unknown'
            try:
                report = read_owned_service_report(compiler)
                result['owned_service'] = report
                result['owned_cleanup_status'] = 'confirmed' if report['complete'] else 'unconfirmed'
            except (OSError, ValueError, TypeError, AttributeError, KeyError) as error:
                result['issues'].append(f'{marker}: {error}')
        trace = compiler / 'compiler.jsonl'
        if not trace.exists():
            result['physical_compiler_timing'] = {
                'records': [], 'physical_record_count': 0, 'physical_request_count': 0,
                'retained_record_count': 0, 'data_status': 'trace_absent', 'complete': False,
            }
            result['compiler_job_queue'] = {'records': [], 'data_status': 'trace_absent', 'complete': False}
            return result
        profile_receipts, compiler_boots, summary_lines, raw_detail_lines = [], [], 0, 0
        gc_transactions = set()
        physical, retained_bytes, total = [], 0, 0
        unknown, physical_requests, physical_jobs = 0, set(), set()
        requests_truncated = jobs_truncated = False
        prepared, preparation_bytes, preparation_rows, preparation_unknown = [], 0, 0, 0
        preparation_stages = {stage.value: {'record_count': 0, 'elapsed_ns': 0}
                              for stage in CompilerPreparationStage}
        preparation_owners, physical_owners = {}, set()
        preparation_identities_truncated = preparation_records_truncated = False
        queued, queue_bytes, queue_rows, queue_unknown = {}, 0, 0, 0
        queue_truncated = False
        scan = {}
        try:
            for row, line_bytes in compiler_trace_rows(trace, scan):
                try:
                    context, request = compiler_trace_context(row)
                    fields = row.get('fields', row)
                    if fields.get('message') == 'compiler trace profile applied' and len(profile_receipts) < 2:
                        profile_receipts.append(fields)
                    if fields.get('message') == 'compiler daemon ready' and len(compiler_boots) < 2:
                        compiler_boots.append(fields)
                    if fields.get('message') == 'compiler worker RSS after transaction GC diagnostic':
                        key = fields.get('worker_pid'), fields.get('transaction_ordinal')
                        if (fields.get('boundary') != 'orderly_end' or type(fields.get('worker_rss_mb')) is not int
                                or any(type(n) is not int or n <= 0 for n in key)
                                or key in gc_transactions or len(gc_transactions) >= TRACE_IDENTITY_LIMIT):
                            raise ValueError('invalid transaction GC observation')
                        gc_transactions.add(key)
                    line = fields.get('line', '')
                    if fields.get('message') == 'compiler timing' and isinstance(line, str):
                        if line.startswith(('tidepool-compile-summary ', 'tidepool-validation ', 'tidepool-reuse ')):
                            summary_lines += 1
                        if line.startswith(('tidepool-count ', 'tidepool-timing-detail ', 'tidepool-timing-module-detail ', 'tidepool-module-counts ')):
                            raw_detail_lines += 1
                    if fields.get('phase') == 'compiler_queue':
                        queue_rows += 1
                        epoch, admission, elapsed = (fields.get(key) for key in
                                                     ('daemon_epoch', 'admission_id', 'queue_ms'))
                        if (not bounded_trace_identity(epoch)
                                or type(admission) is not int or not 0 <= admission < 1 << 64
                                or type(elapsed) not in (int, float)
                                or not math.isfinite(elapsed) or elapsed < 0):
                            queue_unknown += 1
                        else:
                            job = (epoch, admission)
                            if job in queued:
                                prior = queued[job]['row'].get('fields', queued[job]['row'])
                                if (queued[job]['queue_ms'] != elapsed
                                        or any(prior.get(key) != fields.get(key) for key in
                                               ('compiler_workload', 'compiler_jobs', 'compiler_capabilities',
                                                'worker_pid', 'worker_slot', 'worker_lane', 'daemon_pid'))):
                                    queue_unknown += 1
                            elif len(queued) < TRACE_QUEUE_LIMIT and queue_bytes + line_bytes <= TRACE_QUEUE_BYTE_LIMIT:
                                queued[job] = {'daemon_epoch': epoch, 'admission_id': admission,
                                               'queue_ms': elapsed, 'row': row}
                                queue_bytes += line_bytes
                            else:
                                queue_truncated = True
                    try:
                        layer = CompilerTraceLayer(context.get('execution_layer'))
                    except ValueError:
                        layer = None
                    if layer is CompilerTraceLayer.REQUEST_PREPARATION:
                        preparation_rows += 1
                        try:
                            observation, owner = compiler_preparation_observation(context, fields)
                        except ValueError:
                            preparation_unknown += 1
                            unknown += 1
                        else:
                            if owner in preparation_owners or len(preparation_owners) < TRACE_IDENTITY_LIMIT:
                                preparation_owners[owner] = preparation_owners.get(owner, 0) + 1
                            else:
                                preparation_identities_truncated = True
                            stage = preparation_stages[observation['stage']]
                            stage['record_count'] += 1
                            stage['elapsed_ns'] += observation['elapsed_ns']
                            if preparation_bytes + line_bytes <= TRACE_RECORD_BYTE_LIMIT and len(prepared) < TRACE_RECORD_LIMIT:
                                prepared.append({**observation, 'row': row})
                                preparation_bytes += line_bytes
                            else:
                                preparation_records_truncated = True
                    elif layer is CompilerTraceLayer.PHYSICAL and bounded_trace_identity(context.get('physical_execution')):
                        owner = compiler_request_owner(context)
                        if owner is not None:
                            if owner in physical_owners or len(physical_owners) < TRACE_IDENTITY_LIMIT:
                                physical_owners.add(owner)
                            else:
                                preparation_identities_truncated = True
                        total += 1
                        identity = context['physical_execution']
                        if identity in physical_requests or len(physical_requests) < TRACE_IDENTITY_LIMIT:
                            physical_requests.add(identity)
                        else:
                            requests_truncated = True
                        epoch, admission = context.get('daemon_epoch'), context.get('admission_id')
                        if epoch is not None or admission is not None:
                            if not bounded_trace_identity(epoch) or type(admission) is not int or not 0 <= admission < 1 << 64:
                                unknown += 1
                            else:
                                job = (epoch, admission)
                                if job in physical_jobs or len(physical_jobs) < TRACE_IDENTITY_LIMIT:
                                    physical_jobs.add(job)
                                else:
                                    jobs_truncated = True
                        if retained_bytes + line_bytes <= TRACE_RECORD_BYTE_LIMIT and len(physical) < TRACE_RECORD_LIMIT:
                            physical.append({**row, 'physical_context': context})
                            retained_bytes += line_bytes
                    elif request and layer not in (CompilerTraceLayer.ENDPOINT_SUBMISSION,
                                                    CompilerTraceLayer.TRANSACTION_WRAPPER):
                        unknown += 1
                except (ValueError, TypeError, AttributeError):
                    scan['malformed_lines'] += 1
        except (OSError, ValueError) as error:
            scan['complete'] = False
            scan['error'] = str(error)
            result['issues'].append(f'{trace}: {error}')
        # Schema failures discovered by the consumer also invalidate the scan.
        scanned = scan.get('complete', False) and scan.get('malformed_lines', 0) == 0
        scan['complete'] = scanned
        result['compiler_trace_scan'] = scan
        if gc_transactions:
            result['transaction_gc_keys'] = sorted(gc_transactions)
        result['trace_capture'] = {'applied_profiles': profile_receipts, 'compiler_boots': compiler_boots,
                                   'summary_lines': summary_lines, 'raw_detail_lines': raw_detail_lines,
                                   'complete': scanned}
        unmatched_preparation_owners = preparation_owners.keys() - physical_owners
        unmatched_preparation_records = sum(preparation_owners[owner] for owner in unmatched_preparation_owners)
        unknown += unmatched_preparation_records
        preparation_aggregate_complete = (scanned and not preparation_identities_truncated
            and preparation_unknown == 0 and not unmatched_preparation_owners)
        result['compiler_request_preparation'] = {
            'records': prepared, 'record_count': preparation_rows,
            'retained_record_count': len(prepared), 'stages': preparation_stages,
            'unclassified_record_count': preparation_unknown,
            'unmatched_request_count': len(unmatched_preparation_owners),
            'request_identities_truncated': preparation_identities_truncated,
            'records_truncated': preparation_records_truncated,
            'aggregate_complete': preparation_aggregate_complete,
            'complete': preparation_aggregate_complete and not preparation_records_truncated,
            # Worker encoding is enclosed by service timing. These stage costs
            # remain separate observations, never additional physical execution.
            'timing_relationship': 'worker_encoding_included_in_compiler_service',
            'data_status': 'observed' if preparation_rows else 'no_observed_preparation',
        }
        result['physical_compiler_timing'] = {
            'records': physical, 'physical_record_count': total,
            'physical_request_count': len(physical_requests),
            'request_count_complete': scanned and not requests_truncated,
            'request_identities_truncated': requests_truncated,
            'unclassified_request_records': unknown,
            'retained_record_count': len(physical),
            'records_truncated': total > len(physical),
            'malformed_lines': scan.get('malformed_lines', 0),
            'data_status': 'observed' if total else 'no_identified_physical_requests',
            # Preserve the original full-record completeness contract. Aggregate
            # completeness is separate from the explicitly bounded row sample.
            'aggregate_complete': scanned and not requests_truncated and unknown == 0 and total > 0,
            'complete': (scanned and not requests_truncated and unknown == 0
                         and total > 0 and total == len(physical)),
            'trace_bytes': scan.get('trace_bytes'),
        }
        result['compiler_job_queue'] = {
            'records': list(queued.values()), 'observed_record_count': queue_rows,
            'retained_job_count': len(queued), 'unclassified_record_count': queue_unknown,
            'records_truncated': queue_truncated,
            'physical_job_count': len(physical_jobs),
            'physical_job_count_complete': scanned and not jobs_truncated,
            'physical_job_identities_truncated': jobs_truncated,
            'physical_jobs_without_queue': len(physical_jobs.difference(queued)),
            'data_status': 'observed' if queue_rows else 'no_observed_job_queue',
            'complete': (scanned and not jobs_truncated and not queue_truncated
                         and queue_unknown == 0 and queue_rows > 0
                         and physical_jobs.issubset(queued)),
        }

        return result

    roots = []
    compiler = artifact_root / 'compiler'
    if (compiler_mode == 'owned-resident' and transactions) or compiler.exists() or compiler.is_symlink():
        roots.append((compiler, 'case_compiler'))
    # The native lifecycle control creates one immediate test-data directory.
    # Only its immediate marker-bearing compiler children are considered; no
    # source trees or arbitrary recursive paths become compiler roots.
    for index, control in enumerate(artifact_root.glob('owned-compiler-control-*')):
        if index >= 64:
            incomplete_discovery('control_limit', control)
            summaries['issues'].append('owned compiler control directory bound exceeded')
            break
        if control.is_symlink() or not control.is_dir():
            incomplete_discovery('unsafe_control', control)
            summaries['issues'].append(f'unsafe owned compiler control directory: {control}')
            continue
        for child_index, candidate in enumerate(control.iterdir()):
            if child_index >= 32:
                incomplete_discovery('child_limit', control)
                summaries['issues'].append(f'owned compiler control child bound exceeded: {control}')
                break
            if candidate.is_symlink():
                incomplete_discovery('unsafe_child', candidate)
                summaries['issues'].append(f'unsafe owned compiler control child: {candidate}')
                continue
            if not candidate.is_dir():
                continue
            markers = [(candidate / filename).exists() or (candidate / filename).is_symlink() for filename in
                       ('owned-service.json', 'owned-compiler-outcome.json', 'lifecycle.json')]
            if any(markers):
                if len(roots) < 8:
                    roots.append((candidate, 'native_test_control'))
                else:
                    incomplete_discovery('root_limit', candidate)
                    summaries['issues'].append('owned compiler diagnostic root bound exceeded')
    summaries['owned_compiler_roots'] = []
    for compiler, role in roots:
        if compiler.is_symlink() or (compiler.exists() and not compiler.is_dir()):
            incomplete_discovery('unsafe_compiler_root', compiler)
            summaries['issues'].append(f'unsafe compiler diagnostic directory: {compiler}')
            continue
        result = summarize_compiler(compiler)
        result['role'] = role
        summaries['owned_compiler_roots'].append(result)
        if role == 'case_compiler':
            summaries.update({key: value for key, value in result.items()
                              if key not in ('path', 'authority', 'issues', 'role')})
        summaries['issues'].extend(result['issues'])
    return summaries


def launch_file_identity(path):
    """Hash the selected file before launch, fencing replacement during capture."""
    selected = Path(path).absolute()
    with selected.open('rb') as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise RuntimeError(f'launch input is not a regular file: {selected}')
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        after = os.fstat(stream.fileno())
    current = selected.stat()
    def stamp(value):
        return (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns)
    if stamp(before) != stamp(after) or stamp(after) != stamp(current):
        raise RuntimeError(f'launch input changed during hash capture: {selected}')
    return {'status': 'captured_before_execution', 'path': str(selected),
            'sha256': digest, 'bytes': before.st_size, 'device': before.st_dev,
            'inode': before.st_ino, 'mtime_ns': before.st_mtime_ns, 'ctime_ns': before.st_ctime_ns}


def capture_launch_inputs(binary, environment, declared_resources):
    started = time.monotonic_ns()
    resources = {}
    result = {'schema': 1, 'capture_started_ns': started, 'executable': None,
              'resources': resources, 'status': 'UNKNOWN',
              'resource_selection': 'declared resource environment plus explicitly bound frontend/worker'}
    try:
        result['executable'] = launch_file_identity(binary)
        names = set(declared_resources).union(
            name for name in ('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER') if environment.get(name))
        for name in sorted(names):
            value = environment.get(name)
            if not value:
                raise RuntimeError(f'declared launch input is missing: {name}')
            path = Path(value).absolute()
            if path.is_dir():
                resources[name] = {'path': str(path), 'status': 'UNKNOWN',
                                   'reason': 'directory contents require their owning resource manifest'}
            else:
                resources[name] = launch_file_identity(path)
        for reference in [result['executable'], *resources.values()]:
            if reference['status'] == 'UNKNOWN':
                continue
            current = Path(reference['path']).stat()
            observed = (current.st_dev, current.st_ino, current.st_size, current.st_mtime_ns, current.st_ctime_ns)
            captured = tuple(reference[key] for key in ('device', 'inode', 'bytes', 'mtime_ns', 'ctime_ns'))
            if observed != captured:
                raise RuntimeError(f"launch input changed before capture completed: {reference['path']}")
        result['status'] = 'captured_before_execution'
        result['resource_hashes_complete'] = all(value['status'] != 'UNKNOWN' for value in resources.values())
    except (OSError, RuntimeError) as error:
        result['error'] = str(error)
    result['capture_finished_ns'] = time.monotonic_ns()
    result['compiler_bindings'] = {name: resources.get(name, {}).get('status', 'UNKNOWN')
                                   for name in ('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER')}
    return result


def process_cleanup_status(result, service_record=None):
    status = getattr(result, 'process_cleanup_status', None)
    if status in ('not_started', 'confirmed', 'unconfirmed', 'unknown'):
        return status
    confirmed = getattr(result, 'cleanup_confirmed', None)
    if service_record is not None:
        service_confirmed = service_record.get('cleanup_confirmed')
        if confirmed is False or service_confirmed is False:
            return 'unconfirmed'
        if confirmed is not True or service_confirmed is not True:
            return 'unknown'
    return 'confirmed' if confirmed is True else 'unconfirmed' if confirmed is False else 'unknown'


_OWNED_SERVICE_READER = None


def read_owned_service_report(owner):
    """Consume the qualification owner's schema codec in source and frozen layouts."""
    global _OWNED_SERVICE_READER
    if _OWNED_SERVICE_READER is None:
        directory = Path(__file__).resolve().parent
        codec = (directory.parent / 'package/owned_service_report.py'
                 if directory.name == 'rust' and directory.parent.name == 'build'
                 else directory / 'owned_service_report.py')
        spec = importlib.util.spec_from_file_location('isolated_libtest_owned_service_report', codec)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        _OWNED_SERVICE_READER = module.read_owned_service_report
    return _OWNED_SERVICE_READER(owner)


def case_artifact_evidence(artifact_root, compiler_mode, record):
    """Capture diagnostic completeness and each resource owner on every exit path."""
    cleanup_complete = True
    stderr = ""
    hosted_runtime_not_started = False
    if artifact_root is not None:
        reports = sorted(path / 'hosted-outcome.json' for path in artifact_root.glob('hosted-campaign-*')
                         if path.is_dir() or path.is_symlink())
        if compiler_mode == 'owned-resident':
            reports.append(artifact_root / 'compiler/owned-service.json')
        cleanup_reports = []
        for report in reports:
            outcome = {}
            try:
                if report.is_symlink() or report.parent.is_symlink():
                    raise ValueError('cleanup marker must not be a symlink')
                if report.name == 'owned-service.json':
                    outcome = read_owned_service_report(report.parent)
                    status = 'confirmed' if outcome['complete'] else 'unconfirmed'
                    # A deadline remains a failed action even after the owner
                    # exits. Compare its observed exit, never the timeout status,
                    # with the workload observation carried by the native owner.
                    observed_exit = record.get('exit_code')
                    if observed_exit is None:
                        observed_exit = (record.get('delegated_service') or {}).get('owner_finish_exit_code')
                    action = outcome['action']
                    # The frontend maps a signalled workload to exit 1.
                    expected_exit = action['exit_code'] if action['signal'] is None else 1
                    record['owned_service_action_consistent'] = (
                        action['status'] == 'exited' and type(observed_exit) is int
                        and expected_exit == observed_exit)
                    if not record['owned_service_action_consistent']:
                        stderr += f'\nowned service action differs from process result: {report}'
                else:
                    outcome = json.loads(report.read_text())
                    status = outcome['cleanup']['status']
                    if not isinstance(status, str):
                        raise ValueError('cleanup status is not a string')
                # This is a host-runtime admission fact, not a teardown receipt.
                # The passing libtest and enclosing process/service cleanup are
                # still mandatory; retain the original refusal evidence below.
                not_started = (
                    report.name == 'hosted-outcome.json'
                    and type(outcome.get('schema')) is int
                    and outcome['schema'] in (1, 2)
                    and outcome.get('scenario', {}).get('status') == 'failed'
                    and outcome.get('scenario', {}).get('phase') == 'startup'
                    and outcome['cleanup'].get('executor_joined') is True
                    and outcome['cleanup'] == {
                        'status': 'not_started', 'domain': 'host_runtime',
                        'owner_admission': 'not_admitted', 'executor_joined': True,
                    }
                )
            except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
                status = 'unknown'
                not_started = False
                stderr += f'\ncleanup report unavailable: {report}: {error}'
            cleanup_reports.append({'path': str(report), 'status': status,
                                    'domain': ('host_runtime' if report.name == 'hosted-outcome.json'
                                               else 'compiler_runtime'),
                                    'host_runtime_not_started': not_started,
                                    'startup': outcome.get('startup') if isinstance(outcome, dict) else None})
            hosted_runtime_not_started |= not_started
            if status != 'confirmed' and not not_started:
                cleanup_complete = False
                stderr += f'\ncleanup remains {status}: {report}'
        record['cleanup_reports'] = cleanup_reports
        for domain, key in (('host_runtime', 'hosted_cleanup_status'),
                            ('compiler_runtime', 'compiler_cleanup_status')):
            reports = [report for report in cleanup_reports if report['domain'] == domain]
            statuses = set('not_started' if report['host_runtime_not_started'] else
                           'unconfirmed' if report['status'] == 'not_started' else report['status']
                           for report in reports)
            record[key] = ('not_observed' if not reports else
                           next(iter(statuses)) if len(statuses) == 1 else 'mixed')
        try:
            record['diagnostic_summaries'] = diagnostic_summaries(artifact_root, compiler_mode)
        except (OSError, ValueError, TypeError) as error:
            record['diagnostic_summaries'] = {'issues': [str(error)]}
    summaries = record.get('diagnostic_summaries', {})
    compiler_statuses = {root['owned_cleanup_status'] for root in summaries.get('owned_compiler_roots', [])
                         if 'owned_cleanup_status' in root}
    if record['compiler_cleanup_status'] != 'not_observed':
        compiler_statuses.add(record['compiler_cleanup_status'])
    if compiler_statuses:
        record['compiler_cleanup_status'] = (next(iter(compiler_statuses))
                                             if len(compiler_statuses) == 1 else 'mixed')
    for root in summaries.get('owned_compiler_roots', []):
        status = root.get('owned_cleanup_status')
        if status is not None and status != 'confirmed':
            cleanup_complete = False
            stderr += f"\nowned compiler cleanup remains {status}: {root['path']}"
    record['compiler_job_grants'] = compiler_job_grants(
        summaries.get('compiler_job_queue', {}), record.get('compiler_allowances', {}))
    record['compiler_cleanup_observation_complete'] = (
        summaries.get('owned_compiler_discovery', {}).get('complete') is True
        if artifact_root is not None else None)
    if record['compiler_cleanup_observation_complete'] is False:
        record['compiler_cleanup_status'] = 'unknown'
        cleanup_complete = False
        stderr += '\nowned compiler cleanup observation is incomplete'
    evidence_complete = (not summaries.get('issues')
                         and not summaries.get('transactions_truncated')
                         and summaries.get('compiler_request_preparation', {}).get('complete', True)
                         and summaries.get('physical_compiler_timing', {}).get('complete', True)
                         and all(root.get('physical_compiler_timing', {}).get('complete', False)
                                 and root.get('compiler_request_preparation', {}).get('complete', True)
                                 and root.get('owned_cleanup_status', 'not_required') in ('confirmed', 'not_required')
                                 and (not root.get('compiler_job_queue', {}).get('physical_job_count')
                                      or root['compiler_job_queue'].get('complete', False))
                                 for root in summaries.get('owned_compiler_roots', [])))
    record['diagnostic_evidence_complete'] = evidence_complete if artifact_root is not None else None
    return cleanup_complete, hosted_runtime_not_started, evidence_complete, stderr


def project_family_environment(requirement, declared_resources, declared_environment=()):
    environment = dict(os.environ)
    selected_resources = set(requirement['resource_env'])
    for key in declared_environment:
        if key not in selected_resources:
            environment.pop(key, None)
    environment.update(requirement['env'])
    for key in set(declared_resources) | execution_contract.COMPILER_ENV:
        if key not in selected_resources:
            environment.pop(key, None)
    if requirement['compiler'] == 'portable':
        environment['TIDEPOOL_EXTRACT_NO_DAEMON'] = '1'
    if 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG' in selected_resources:
        # The digest was validated against this declared path before discovery.
        environment['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256'] = os.environ[
            'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256']
    if requirement['compiler'] in ('rooted', 'owned-rooted'):
        environment['TIDEPOOL_COMPILER_DEPLOYMENT'] = environment['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT']
    return environment


def family_trace_profile(requirement, requested):
    fixed = requirement['env'].get('TIDEPOOL_TEST_TRACE_PROFILE')
    if fixed is not None and fixed not in ('minimal', 'full'):
        raise ValueError(f'unsupported family trace profile {fixed!r}')
    if fixed is not None and requested is not None and fixed != requested:
        raise ValueError(f'family requires trace profile {fixed!r}, received {requested!r}')
    return fixed or requested


def cold_worker_observation(summaries):
    owner = summaries.get('owned_service', {})
    queue = summaries.get('compiler_job_queue', {})
    workers = set()
    if not owner.get('complete') or not queue.get('complete'):
        return 'owned daemon or compiler job trace is incomplete'
    for job in queue['records']:
        fields = job['row'].get('fields', job['row'])
        pid, slot = fields.get('worker_pid'), fields.get('worker_slot')
        if (job['daemon_epoch'] != owner['daemon_epoch'] or fields.get('daemon_pid') != owner['daemon_pid']
                or type(pid) is not int or pid <= 0 or type(slot) is not int or slot < 0):
            return 'compiler job lacks a worker identity from the owned daemon'
        if pid in workers:
            return f'worker PID {pid} served multiple compiler jobs'
        workers.add(pid)
    if queue['physical_job_count'] < 2:
        return 'fewer than two physical compiler jobs observed'
    return None


def transaction_gc_observation(compiler, summaries):
    """Join each daemon RSS sample to one actual orderly worker collection."""
    remaining = set(summaries.get('transaction_gc_keys', ()))
    if not remaining or not summaries.get('compiler_trace_scan', {}).get('complete'):
        raise ValueError('missing daemon transaction GC evidence')
    count, elapsed = len(remaining), 0
    path = compiler / 'daemon.stderr.log'
    if path.is_symlink() or not path.is_file():
        raise ValueError('missing regular worker diagnostics')
    with path.open('rb') as diagnostics:
        while line := diagnostics.readline(TRACE_LINE_LIMIT + 1):
            if len(line) > TRACE_LINE_LIMIT or not line.endswith(b'\n'):
                raise ValueError('truncated or oversized worker diagnostics')
            if not line.startswith(b'tidepool-transaction-gc-v1 '):
                continue
            fields = dict(part.split('=', 1) for part in line.decode().split()[1:])
            key = int(fields['worker_pid']), int(fields['transaction_ordinal'])
            wall = int(fields['gc_wall_ns'])
            if (key not in remaining or fields['boundary'] != 'orderly_end'
                    or fields['rts'] != 'enabled' or fields['gc'] != 'forced_major'
                    or int(fields['major_gcs_after']) <= int(fields['major_gcs_before']) or wall < 0):
                raise ValueError(f'unmatched worker collection {key}')
            remaining.remove(key)
            elapsed += wall
    if remaining:
        raise ValueError(f'missing {len(remaining)} worker collections')
    return {'observed_transactions': count, 'gc_wall_ns': elapsed}


def run_one(binary, name, ignored, timeout, record=None, execution_requirement=None,
            artifact_root=None, declared_resources=(),
            retain_artifacts=False, foreground_jobs=None, preparation_jobs=None,
            trace_profile=None, compiler_workers=None, compiler_diagnostics='capture',
            declared_environment=(), transaction_gc_diagnostic=False, compiler_lanes=None):
    requirement = execution_contract.validate_requirement(execution_requirement)
    if transaction_gc_diagnostic:
        validate_transaction_gc(requirement, trace_profile, retain_artifacts and artifact_root is not None)
    trace_profile = family_trace_profile(requirement, trace_profile)
    compiler_mode = 'owned-resident' if requirement['compiler'] == 'owned-rooted' else 'direct'
    service_slice = (requirement.get('service_slice', 'app.slice')
                     if requirement['isolation'] == 'delegated' else None)
    if record is None:
        record = {}
    for key in ('artifact_disposition', 'artifacts_removed_after_success',
                'artifacts_retained_after_success', 'artifacts_retained_after_failure'):
        record.pop(key, None)
    record.update(schema=1, process_cleanup_status='not_started', hosted_cleanup_status='not_observed',
                  compiler_cleanup_status='not_observed', compiler_cleanup_observation_complete=None,
                  diagnostic_evidence_complete=None, libtest_passed=None)
    if compiler_diagnostics not in ('capture', 'off'):
        raise ValueError('unsupported compiler diagnostic capture mode')
    if compiler_diagnostics == 'off' and artifact_root is None:
        raise ValueError('compiler diagnostics off requires a retained case root')
    record['execution_requirement'] = requirement
    record['transaction_gc_diagnostic'] = transaction_gc_diagnostic
    record['compiler_diagnostics'] = compiler_diagnostics if artifact_root is not None else 'not_requested'
    record['compiler_allowances'] = {
        'requested_foreground_jobs': foreground_jobs,
        'requested_preparation_jobs': preparation_jobs,
        'worker_processes': (compiler_workers or 1) if compiler_mode == 'owned-resident' else None,
    }
    if compiler_lanes is not None:
        if compiler_mode != 'owned-resident' or type(compiler_lanes) is not int or not 0 < compiler_lanes < 1 << 32:
            raise ValueError('compiler lanes require owned-resident and a positive u32 count')
        if transaction_gc_diagnostic and compiler_lanes > 1:
            raise ValueError('transaction GC requires one transaction at a time per process')
        record['compiler_allowances']['requested_lanes_per_worker'] = compiler_lanes
    if (foreground_jobs is not None or preparation_jobs is not None) and compiler_mode != 'owned-resident':
        raise ValueError('compiler job allowances require owned-resident mode')
    for value in (foreground_jobs, preparation_jobs):
        if value is not None and (type(value) is not int or not 0 < value < 1 << 32):
            raise ValueError('compiler job allowances must be positive u32 values')
    if compiler_workers is not None and (compiler_mode != 'owned-resident'
            or type(compiler_workers) is not int or compiler_workers <= 0):
        raise ValueError('compiler workers require owned-resident and a positive count')
    record['process_cleanup_scope'] = 'delegated_service' if service_slice is not None else 'process_group'
    args = [binary, '--exact', name, '--nocapture']
    if ignored:
        args.append('--ignored')
    environment = project_family_environment(requirement, declared_resources, declared_environment)
    if transaction_gc_diagnostic:
        environment['TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC'] = '1'
    startup_diagnostic_seconds = environment.get('TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS')
    if startup_diagnostic_seconds is not None:
        record['startup_diagnostic_seconds'] = startup_diagnostic_seconds
    if artifact_root is not None:
        artifact_root = Path(artifact_root).absolute()
        if trace_profile is None:
            trace_profile = environment.get('TIDEPOOL_TEST_TRACE_PROFILE') or (
                'full' if environment.get('TIDEPOOL_TIMING') == '1' else 'minimal')
        if trace_profile not in ('minimal', 'full'):
            raise ValueError('unsupported trace profile')
        artifact_root.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        artifact_root.mkdir(exist_ok=False, mode=0o700)
        record['artifact_custody'] = disposable_tree_custody(artifact_root, private_parent=True)
        environment.update(TIDEPOOL_TEST_ARTIFACT_ROOT=str(artifact_root),
                           TIDEPOOL_TEST_DIAGNOSTIC_SCOPE='1',
                           TIDEPOOL_TEST_COMPILER_DIAGNOSTICS=compiler_diagnostics)
        if trace_profile is not None:
            environment['TIDEPOOL_TEST_TRACE_PROFILE'] = trace_profile
            environment['TIDEPOOL_TIMING'] = '0' if trace_profile == 'minimal' else '1'
            environment['TIDEPOOL_TIMING_SUMMARY'] = '1'
        (artifact_root / 'case.json').write_text(json.dumps({
            'schema': 1, 'test': name, 'scenario': 'running', 'process_cleanup_status': 'not_started',
            'hosted_cleanup_status': 'not_observed', 'compiler_cleanup_status': 'not_observed',
            'compiler_mode': compiler_mode, 'execution_requirement': requirement,
            'compiler_allowances': record['compiler_allowances'],
            'trace_profile': trace_profile,
            'compiler_diagnostics': compiler_diagnostics,
            'transaction_gc_diagnostic': transaction_gc_diagnostic,
        }, indent=2) + '\n')
    if compiler_mode == 'owned-resident':
        frontend = (environment or os.environ).get('TIDEPOOL_EXTRACT')
        if artifact_root is None or not frontend:
            raise RuntimeError('owned-resident requires a declared compiler and per-case artifact root')
        options = []
        if rotation := requirement['env'].get('TIDEPOOL_TEST_COMPILER_ROTATE_AFTER'):
            options.extend(['--rotate-after', rotation])
        if compiler_workers is not None:
            options.extend(['--workers', str(compiler_workers)])
        if compiler_lanes is not None:
            options.extend(['--lanes', str(compiler_lanes)])
        for flag, value in (('--foreground-jobs', foreground_jobs), ('--preparation-jobs', preparation_jobs)):
            if value is not None:
                options.extend([flag, str(value)])
        args = [frontend, '--owned-daemon-run', str(artifact_root / 'compiler'), *options, '--', *args]
    # Candidate evidence may name a case's temporary authored sources. Sharing
    # that mutable cache lets another case delete an acquired input mid-compile.
    compile_cache = (artifact_root / 'compile-cache' if artifact_root is not None
                     else Path(tempfile.mkdtemp(prefix='tidepool-libtest-cache-')))
    if artifact_root is not None:
        compile_cache.mkdir(mode=0o700)
    environment['TIDEPOOL_COMPILE_CACHE_DIR'] = str(compile_cache)
    record['compile_cache_root'] = str(compile_cache)
    if artifact_root is None:
        record['cache_custody'] = disposable_tree_custody(compile_cache)
    started = time.monotonic_ns()
    record.update(command=args, started_ns=started, exit_code=None,
                  timeout_seconds=timeout,
                  executed_test_count=None, passed_test_count=None,
                  failed_test_count=None, process_execution_count=0)
    record.update(artifact_root=str(artifact_root) if artifact_root is not None else None,
                  compiler_mode=compiler_mode, trace_profile=trace_profile)
    service_record = {} if service_slice is not None else None
    if service_record is not None:
        service_record.update(compiler_mode=compiler_mode,
            excluded_environment_names=sorted((set(declared_environment) | execution_contract.COMPILER_ENV)
                                              - set(environment)))
        if compiler_mode == 'owned-resident':
            service_record['child_scope_report'] = str(artifact_root / 'delegated-child-cgroup.json')
        record['delegated_service'] = service_record
    launch_inputs = capture_launch_inputs(binary, environment or os.environ, requirement['resource_env'])
    record['launch_inputs'] = launch_inputs
    if artifact_root is not None:
        (artifact_root / 'launch-inputs.json').write_text(json.dumps(launch_inputs, indent=2) + '\n')
    def finish(passed, stdout, stderr):
        cleanup_complete, hosted_runtime_not_started, evidence_complete, errors = case_artifact_evidence(
            artifact_root, compiler_mode, record)
        passed = (passed and cleanup_complete
                  and record.get('owned_service_action_consistent', True))
        if requirement['env'].get('TIDEPOOL_TEST_COMPILER_ROTATE_AFTER') == '1':
            problem = cold_worker_observation(record.get('diagnostic_summaries', {}))
            record['cold_workers_confirmed'] = problem is None
            if problem:
                passed = False
                errors += f'\ncold compiler worker qualification: {problem}'
        if transaction_gc_diagnostic:
            try:
                record['transaction_gc'] = transaction_gc_observation(
                    artifact_root / 'compiler', record.get('diagnostic_summaries', {}))
            except (OSError, ValueError, KeyError) as error:
                passed = evidence_complete = record['diagnostic_evidence_complete'] = False
                errors += f'\ntransaction GC diagnostic: {error}'
        record['acceptance_before_disposal'] = passed
        stderr += errors
        remove_artifacts = (passed and artifact_root is not None and evidence_complete
                            and not hosted_runtime_not_started and startup_diagnostic_seconds is None
                            and not retain_artifacts)
        remove_cache = artifact_root is None and passed and not retain_artifacts
        record['disposal'] = {
            'status': 'pending' if remove_artifacts or remove_cache else 'not_requested',
            'path': str(artifact_root if remove_artifacts else compile_cache) if
                    remove_artifacts or remove_cache else None,
            'kind': 'artifacts' if remove_artifacts else 'compile_cache' if remove_cache else None,
        }
        _observe_artifact_disposition(record, passed)
        if artifact_root is None and compile_cache.is_dir() and not remove_cache:
            stderr += f'\ncompile cache retained at {compile_cache}'
        return passed, stdout, stderr

    if launch_inputs['status'] == 'UNKNOWN':
        record.update(status='launch_identity_failed', elapsed_ns=time.monotonic_ns() - started)
        return finish(False, f"could not capture launch inputs: {launch_inputs['error']}", '')
    try:
        record['process_cleanup_status'] = 'unknown'
        record['execution_started_ns'] = time.monotonic_ns()
        execution_kwargs = {'environment': environment} if environment is not None else {}
        if service_slice is not None and (requirement['resource_env'] or requirement['env']):
            execution_kwargs['declared_resources'] = [*requirement['resource_env'], *requirement['env']]
        result = (execute(args, timeout, service_slice, service_record, **execution_kwargs)
                  if service_slice is not None else execute(args, timeout, **execution_kwargs))
    except subprocess.TimeoutExpired as error:
        record['process_cleanup_status'] = process_cleanup_status(error, service_record)
        record.update(status='timeout', process_execution_count=(None if service_record is not None else 1),
                      elapsed_ns=time.monotonic_ns() - started)
        stdout = error.output or ''
        stderr = error.stderr or ''
        if isinstance(stdout, bytes):
            stdout = stdout.decode(errors='replace')
        if isinstance(stderr, bytes):
            stderr = stderr.decode(errors='replace')
        record_actual_counts(record, terminal_summary(stdout), service_record is not None)
        detail = f'timed out after {timeout:g}s'
        if stdout:
            detail += f'\n{stdout}'
        return finish(False, detail, stderr)
    except RunnerInterrupted as error:
        record['process_cleanup_status'] = process_cleanup_status(error, service_record)
        record.update(status='interrupted', interrupt_signal=error.signum,
                      process_execution_count=None, elapsed_ns=time.monotonic_ns() - started)
        record_actual_counts(record, terminal_summary(error.output), service_record is not None)
        detail = f'interrupted by signal {error.signum}'
        if error.output:
            detail += f'\n{error.output}'
        return finish(False, detail, error.stderr)
    except OSError as error:
        record['process_cleanup_status'] = process_cleanup_status(error, service_record)
        record.update(status='spawn_failed', elapsed_ns=time.monotonic_ns() - started)
        return finish(False, f'could not start test process: {error}', '')
    except Exception as error:
        record['process_cleanup_status'] = process_cleanup_status(error, service_record)
        record.update(status='runner_failed', process_execution_count=None,
                      elapsed_ns=time.monotonic_ns() - started)
        return finish(False, f'test process observation failed: {type(error).__name__}: {error}', '')
    record.update(status='finished', process_execution_count=(None if service_record is not None else 1),
                  exit_code=result.returncode, elapsed_ns=time.monotonic_ns() - started,
                  process_cleanup_status=process_cleanup_status(result, service_record))
    summary = terminal_summary(result.stdout)
    record_actual_counts(record, summary, service_record is not None)
    record['libtest_passed'] = result.returncode == 0 and summary == LibtestSummary(True, 1, 0, 0)
    passed = (
        record['libtest_passed']
        and record['process_cleanup_status'] == 'confirmed'
        and (service_record is None or service_record.get('cleanup_confirmed') is True)
    )
    stderr = result.stderr
    if service_record is not None and not service_record.get('cleanup_confirmed'):
        stderr += '\n' + service_record.get('cleanup_error', 'delegated cleanup is unconfirmed')
    if record['process_cleanup_status'] != 'confirmed':
        stderr += '\nisolated process cleanup is unconfirmed'
    return finish(passed, result.stdout, stderr)



def disposable_tree_custody(path, private_parent=False):
    def identity(metadata):
        return {'device': metadata.st_dev, 'inode': metadata.st_ino, 'uid': metadata.st_uid}
    metadata = path.lstat()
    if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o077:
        raise PermissionError(errno.EPERM, 'disposable root must be a private owned directory', str(path))
    parent = path.parent.lstat()
    if private_parent and (not stat.S_ISDIR(parent.st_mode)
            or parent.st_uid != os.geteuid() or parent.st_mode & 0o077):
        raise PermissionError(errno.EPERM, 'case parent must be a private owned directory', str(path.parent))
    return {'path': str(path), 'identity': identity(metadata),
            'parent_identity': identity(parent), 'private_parent': private_parent}


def remove_owned_tree(custody):
    """Dispose a quiescent private tree under the runner's exclusive case lease.

    Nofollow/identity checks protect observed custody and symlink boundaries;
    they are not a lock against hostile same-uid real-directory replacement.
    """
    if not shutil.rmtree.avoids_symlink_attacks:
        raise OSError('artifact disposal requires fd-safe rmtree')
    path = Path(custody['path']).absolute()
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    # Ancestors need traversal permission, not read permission. Evidence roots
    # may deliberately permit search without directory listing.
    ancestor_flags = getattr(os, 'O_PATH', os.O_RDONLY) | os.O_DIRECTORY | os.O_NOFOLLOW
    parent = os.open(path.anchor, ancestor_flags)
    try:
        # Do not admit an ancestor symlink into this disposable-tree authority.
        for component in path.parts[1:-1]:
            child = os.open(component, ancestor_flags, dir_fd=parent)
            os.close(parent)
            parent = child
        parent_stat = os.fstat(parent)
        if any(getattr(parent_stat, {'device': 'st_dev', 'inode': 'st_ino', 'uid': 'st_uid'}[key]) != value
               for key, value in custody['parent_identity'].items()):
            raise PermissionError(errno.EPERM, 'disposable parent identity changed')
        if custody['private_parent'] and parent_stat.st_mode & 0o077:
            raise PermissionError(errno.EPERM, 'case parent is no longer private')
        root = os.open(path.name, flags, dir_fd=parent)
        try:
            identity = os.fstat(root)
            if any(getattr(identity, {'device': 'st_dev', 'inode': 'st_ino', 'uid': 'st_uid'}[key]) != value
                   for key, value in custody['identity'].items()):
                raise PermissionError(errno.EPERM, 'disposable root identity changed')
            def prepare(directory):
                metadata = os.fstat(directory)
                if metadata.st_uid != os.geteuid() or metadata.st_dev != identity.st_dev:
                    raise PermissionError(errno.EPERM, 'disposable directory ownership or device changed')
                mode = stat.S_IMODE(metadata.st_mode)
                writable = mode | stat.S_IWUSR | stat.S_IXUSR
                if mode != writable:
                    os.fchmod(directory, writable)
                with os.scandir(directory) as entries:
                    for entry in entries:
                        if not entry.is_dir(follow_symlinks=False):
                            continue
                        child = os.open(entry.name, flags, dir_fd=directory)
                        try:
                            if not os.path.samestat(entry.stat(follow_symlinks=False), os.fstat(child)):
                                raise OSError('disposable directory changed during observation')
                            prepare(child)
                        finally:
                            os.close(child)
            prepare(root)
            if not os.path.samestat(identity, os.stat(path.name, dir_fd=parent, follow_symlinks=False)):
                raise OSError('disposable root changed during observation')
            shutil.rmtree(path.name, dir_fd=parent)
        finally:
            os.close(root)
    finally:
        os.close(parent)


def _observe_artifact_disposition(record, passed):
    disposal = record.get('disposal', {})
    artifact_root = record.get('artifact_root')
    for key in ('artifacts_removed_after_success', 'artifacts_retained_after_success',
                'artifacts_retained_after_failure'):
        record.pop(key, None)
    if artifact_root is not None:
        root = Path(artifact_root)
        retained = root.is_dir() and not root.is_symlink()
        removed = disposal.get('status') == 'removed' and disposal.get('kind') == 'artifacts'
        record['artifact_disposition'] = ('partially_retained' if retained and
            disposal.get('status') == 'failed' else 'retained' if retained else
            'removed' if removed else 'missing')
        if removed:
            record['artifacts_removed_after_success'] = True
        elif retained and disposal.get('status') != 'failed':
            record['artifacts_retained_after_success' if passed else
                   'artifacts_retained_after_failure'] = True
    if not record.get('compile_cache_root'):
        return
    cache = Path(record['compile_cache_root'])
    cache_retained = cache.is_dir() and not cache.is_symlink()
    removed = disposal.get('status') == 'removed'
    record['compile_cache_disposition'] = ('partially_retained' if cache_retained and
        disposal.get('status') == 'failed' else 'retained' if cache_retained else
        'removed' if removed else 'missing')


def _dispose_case(record, passed, stderr):
    disposal = record.get('disposal', {})
    if disposal.get('status') == 'pending':
        try:
            custody = record.get('artifact_custody' if disposal['kind'] == 'artifacts' else 'cache_custody')
            if (not custody or custody['path'] != disposal['path']
                    or record.get('acceptance_before_disposal') is not True
                    or record.get('process_cleanup_status') != 'confirmed'
                    or record.get('hosted_cleanup_status') not in ('confirmed', 'not_observed')
                    or record.get('compiler_cleanup_status') not in ('confirmed', 'not_observed')):
                raise PermissionError(errno.EPERM, 'disposal requires issued private-tree custody and confirmed settlement')
            remove_owned_tree(custody)
        except RunnerInterrupted:
            raise
        except Exception as error:
            disposal.update(status='failed', error={
                'type': type(error).__name__, 'errno': getattr(error, 'errno', None),
                'path': str(error.filename) if getattr(error, 'filename', None) is not None else disposal['path'],
                'message': str(error),
            })
            passed = False
            stderr += f"\nartifact disposal failed: {type(error).__name__}: {error}"
        else:
            disposal['status'] = 'removed'
    _observe_artifact_disposition(record, passed)
    return passed, stderr


def _replace_result_file(path, data):
    fd, temporary = tempfile.mkstemp(prefix='.' + path.name + '-', dir=path.parent)
    try:
        with os.fdopen(fd, 'wb') as output:
            output.write(data)
        os.replace(temporary, path)
    except BaseException as error:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
        except OSError as cleanup_error:
            error.add_note(f'result temporary cleanup failed: {cleanup_error}')
        raise


def retain_output(directory, name, passed, stdout, stderr, record=None):
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    key = hashlib.sha256(name.encode()).hexdigest()
    streams = {}
    for label, text in (("stdout", stdout), ("stderr", stderr)):
        data = text.encode()
        retained = data[:OUTPUT_LIMIT]
        # Each JSON generation names immutable bounded stream contents. A failed
        # later JSON replacement cannot invalidate the already-published receipt.
        stream_hash = hashlib.sha256(retained).hexdigest()
        path = directory / f"{key}.{label}.{stream_hash}.log"
        _replace_result_file(path, retained)
        streams[label] = {
            "path": path.name,
            "bytes": len(data),
            "retained_bytes": min(len(data), OUTPUT_LIMIT),
            "sha256": hashlib.sha256(data).hexdigest(),
            "truncated": len(data) > OUTPUT_LIMIT,
        }
    _replace_result_file(directory / f"{key}.json", (json.dumps({
        "version": 2, "test": name, "passed": passed, "streams": streams,
        "execution": record,
    }, indent=2) + "\n").encode())


def retain_case_result(directory, name, passed, stdout, stderr, record):
    # A pending disposition cannot certify acceptance. Publish the actual
    # execution facts and bounded streams before any destructive operation.
    retain_output(directory, name,
                  passed and record.get('disposal', {}).get('status') != 'pending',
                  stdout, stderr, record)
    passed, stderr = _dispose_case(record, passed, stderr)
    artifact_root = Path(record['artifact_root']) if record.get('artifact_root') else None
    if artifact_root is not None and artifact_root.exists():
        try:
            if artifact_root.is_symlink():
                raise PermissionError(errno.EPERM, 'artifact sidecar root is a symlink', str(artifact_root))
            custody = record.get('artifact_custody')
            if custody:
                metadata = artifact_root.lstat()
                if (metadata.st_ino != custody['identity']['inode']
                        or metadata.st_dev != custody['identity']['device']
                        or metadata.st_uid != custody['identity']['uid']):
                    raise PermissionError(errno.EPERM, 'artifact sidecar root changed', str(artifact_root))
            _replace_result_file(artifact_root / 'case.json', (json.dumps({
                'test': name, 'passed': passed, 'execution': record,
                'scenario': 'failed' if record.get('failed_test_count') else record['status'],
                'cleanup': record.get('delegated_service', {}).get('cleanup_confirmed'),
            }, indent=2) + '\n').encode())
        except OSError as error:
            record['artifact_record_error'] = {
                'type': type(error).__name__, 'errno': error.errno,
                'path': str(error.filename), 'message': str(error),
            }
            passed = False
            stderr += f'\nartifact record publication failed: {error}'
    retain_output(directory, name, passed, stdout, stderr, record)
    return passed, stderr


def claim_output_directory(directory):
    if directory.is_symlink():
        raise OSError(errno.ELOOP, 'output directory is a symlink', str(directory))
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    # Compiler issuance, cleanup receipts and result files must use one path.
    # Resolve after creation: collapsing ".." lexically can cross a symlink
    # to a different parent. Keep the original leaf's identity through resolution.
    selected = directory.lstat()
    directory = directory.resolve(strict=True)
    if not os.path.samestat(selected, directory.lstat()):
        raise OSError(errno.ESTALE, 'output directory changed during resolution', str(directory))
    if next(directory.iterdir(), None) is not None:
        raise FileExistsError(errno.EEXIST, 'output directory is not empty', str(directory))
    # Keep the claim after interruption, too. Exclusive creation admits only one
    # concurrent runner even when both observed an empty directory.
    (directory / '.isolated-libtest-run').mkdir(mode=0o700)
    return directory


def family_discovery_summary(contract, assignment, family_name, selected_count):
    counts = {name: 0 for name in contract['families']}
    for owner in assignment.values():
        counts[owner] += 1
    return {'schema': 1, 'binary': contract['binary'], 'selected_family': family_name,
            'selected_test_count': selected_count,
            'families': {name: {'disposition': family['disposition'], 'discovered_count': counts[name]}
                         for name, family in contract['families'].items()}}


@contextlib.contextmanager
def child_process_signals():
    """One cancellation owner for public suites and concrete parent issuers."""
    global INTERRUPT_SIGNAL
    with ACTIVE_PROCESSES_LOCK:
        if ACTIVE_PROCESSES:
            raise RuntimeError('libtest runner already has active child processes')
        INTERRUPT_SIGNAL = None
    old_handlers = {}
    for signum in (signal.SIGINT, signal.SIGTERM):
        old_handlers[signum] = signal.signal(signum, _signal_active_processes)
    try:
        yield
    finally:
        for signum, handler in old_handlers.items():
            signal.signal(signum, handler)


def fixture_regeneration_modes():
    return sorted(name for name in (
        'TIDEPOOL_REGEN_BRIDGED', 'TIDEPOOL_REGEN_PROTOCOL_GOLDENS',
    ) if name in os.environ)


def parent_issued_case(binary, name, requirement, output_dir, *, timeout=600):
    """Run one concrete parent's child, without public family admission."""
    mutation_modes = fixture_regeneration_modes()
    if mutation_modes:
        raise ValueError('libtest acceptance refuses fixture regeneration: ' + ', '.join(mutation_modes))
    requirement = execution_contract.validate_requirement(requirement)
    validate_family_resources(requirement, requirement['resource_env'])
    resolve_resource_environment(requirement['resource_env'])
    output_dir = claim_output_directory(Path(output_dir))
    record = {'execution_origin': 'parent_issued'}
    artifact_root = output_dir / hashlib.sha256(name.encode()).hexdigest() / 'artifacts'
    with child_process_signals():
        passed, stdout, stderr = run_one(binary, name, True, timeout, record, requirement,
            artifact_root, requirement['resource_env'], retain_artifacts=True)
        passed, stderr = retain_case_result(output_dir, name, passed, stdout, stderr, record)
        if stdout:
            print(stdout, end='' if stdout.endswith('\n') else '\n', flush=True)
        if stderr:
            print(stderr, end='' if stderr.endswith('\n') else '\n', file=sys.stderr, flush=True)
        return 128 + INTERRUPT_SIGNAL if INTERRUPT_SIGNAL is not None else int(not passed)


def main(argv=None):
    global INTERRUPT_SIGNAL
    options = parse_args(sys.argv[1:] if argv is None else argv)
    mutation_modes = fixture_regeneration_modes()
    if mutation_modes:
        print('libtest acceptance refuses fixture regeneration: ' + ', '.join(mutation_modes), file=sys.stderr)
        return 2
    with child_process_signals():
        try:
            contract = execution_contract.load_contract(options.execution_contract)
            family = execution_contract.resolve_family(contract, options.execution_family, public_execution=True)
            requirement = validate_family_resources(family, options.resource_env,
                foreground_jobs=options.foreground_jobs, preparation_jobs=options.preparation_jobs,
                compiler_workers=options.compiler_workers, compiler_lanes=options.compiler_lanes)
            options.trace_profile = family_trace_profile(requirement, options.trace_profile)
            if options.transaction_gc_diagnostic:
                validate_transaction_gc(requirement, options.trace_profile, options.retain_artifacts)
            declared_environment = execution_contract.declared_environment_names(contract)
            if options.list:
                # Discovery needs only the binary and static family settings.
                for name in declared_environment | execution_contract.COMPILER_ENV:
                    os.environ.pop(name, None)
                os.environ.update(requirement['env'])
            else:
                os.environ.update(retained_workspace_binding(requirement, options.retained_workspace))
                resolve_resource_environment(options.resource_env)
                selected_environment = project_family_environment(
                    requirement, options.resource_env, declared_environment)
                os.environ.clear()
                os.environ.update(selected_environment)
            all_names = names(options.binary)
            ignored_names = set(names(options.binary, '--ignored'))
            assignment = execution_contract.validate_discovery(contract, all_names)
            selected = select_tests(all_names, ignored_names, options, assignment, family['name'])
        except RunnerInterrupted as error:
            print(f'libtest runner interrupted by signal {error.signum}', file=sys.stderr)
            return 128 + error.signum
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
            if INTERRUPT_SIGNAL is not None:
                print(f'libtest runner interrupted by signal {INTERRUPT_SIGNAL}', file=sys.stderr)
                return 128 + INTERRUPT_SIGNAL
            print(f'libtest selection failed: {error}', file=sys.stderr)
            if isinstance(error, subprocess.TimeoutExpired):
                for label, output in (('stdout', error.output), ('stderr', error.stderr)):
                    if output:
                        data = output if isinstance(output, bytes) else output[:OUTPUT_LIMIT + 1].encode()
                        print(f'Discovery {label}:\n' + data[:OUTPUT_LIMIT].decode(errors='replace'),
                              file=sys.stderr)
                        if len(data) > OUTPUT_LIMIT:
                            print(f'Discovery {label} truncated to {OUTPUT_LIMIT} bytes', file=sys.stderr)
            return 1
        if INTERRUPT_SIGNAL is not None:
            print(f'libtest runner interrupted by signal {INTERRUPT_SIGNAL}', file=sys.stderr)
            return 128 + INTERRUPT_SIGNAL

        if options.list:
            for name in selected:
                print(f'{name}: test')
            return 0

        if options.output_dir is not None:
            try:
                options.output_dir = claim_output_directory(options.output_dir)
            except OSError as error:
                print(f'libtest output admission failed: {error}', file=sys.stderr)
                return 1

        discovery = family_discovery_summary(contract, assignment, family['name'], len(selected))
        if options.output_dir is not None:
            try:
                discovery_dir = options.output_dir / 'discovery'
                discovery_dir.mkdir(mode=0o700)
                (discovery_dir / 'family-discovery.json').write_text(json.dumps(discovery, indent=2) + '\n')
            except OSError as error:
                print(f'libtest discovery publication failed: {error}', file=sys.stderr)
                return 1
        print('Libtest family discovery: ' + json.dumps(discovery, sort_keys=True), flush=True)
        failures = 0
        case_timeouts = family.get('case_timeouts', {}) | options.case_timeouts

        def run(name):
            if INTERRUPT_SIGNAL is not None:
                raise RunnerInterrupted(INTERRUPT_SIGNAL)
            record = {}
            record.update(execution_family=family['name'], family_disposition=family['disposition'],
                          binary_contract=contract['binary'])
            # Caller TMPDIR may be removed by the enclosing Buck/dev shell.
            # The runner retains failed-case evidence outside that lifetime.
            temporary_output = (Path(tempfile.mkdtemp(prefix='tidepool-libtest-case-', dir='/tmp'))
                                if options.output_dir is None else None)
            output_dir = options.output_dir or temporary_output
            record['temporary_output_dir'] = str(temporary_output) if temporary_output else None
            artifact_root = (output_dir / hashlib.sha256(name.encode()).hexdigest() / 'artifacts'
                             if options.output_dir is not None or requirement['compiler'] == 'owned-rooted' else None)
            try:
                outcome = run_one(
                    options.binary, name, name in ignored_names,
                    case_timeouts.get(name, options.timeout), record,
                    requirement, artifact_root, options.resource_env,
                    options.retain_artifacts, options.foreground_jobs, options.preparation_jobs,
                    options.trace_profile, options.compiler_workers,
                    options.compiler_diagnostics,
                    transaction_gc_diagnostic=options.transaction_gc_diagnostic,
                    compiler_lanes=options.compiler_lanes,
                    declared_environment=declared_environment,
                )
            except RunnerInterrupted:
                raise
            except Exception as error:
                record.setdefault('status', 'runner_failed')
                record['runner_error'] = {'type': type(error).__name__, 'message': str(error)}
                outcome = False, '', f'test runner failed: {type(error).__name__}: {error}'

            return name, outcome, record

        passed_cases = 0
        def retain_result(name, outcome):
            nonlocal failures, passed_cases
            _, (passed, output, stderr), record = outcome
            output_dir = options.output_dir or record.get('temporary_output_dir')
            passed, stderr = retain_case_result(Path(output_dir), name, passed, output, stderr, record)
            if record.get('temporary_output_dir'):
                print(f'Case evidence {name}: {output_dir}', flush=True)
            print(f'{"PASS" if passed else "FAIL"} {name}', flush=True)
            if passed:
                passed_cases += 1
            if not passed:
                failures += 1
                if output:
                    print(output, end='' if output.endswith('\n') else '\n')
                if stderr:
                    print(stderr, end='' if stderr.endswith('\n') else '\n', file=sys.stderr)

        jobs = options.jobs
        if jobs is None:
            jobs = 1 if options.exact_names else min(8, os.cpu_count() or 1)
        jobs = min(jobs, len(selected))
        pool = concurrent.futures.ThreadPoolExecutor(max_workers=jobs)
        pending = {}
        next_test = 0
        interrupted = None
        publication_failed = False
        def observe_result(name, future):
            nonlocal publication_failed, failures
            try:
                retain_result(name, future.result())
            except OSError as error:
                publication_failed = True
                failures += 1
                print(f'case evidence publication failed for {name}: {type(error).__name__}: {error}',
                      file=sys.stderr, flush=True)
        try:
            # Keep at most `jobs` futures outstanding so cancellation cannot
            # start a large queued tail after the runner receives a signal.
            while (not publication_failed and next_test < len(selected) and len(pending) < jobs):
                name = selected[next_test]
                pending[pool.submit(run, name)] = name
                next_test += 1
            while pending:
                if INTERRUPT_SIGNAL is not None:
                    interrupted = INTERRUPT_SIGNAL
                    for future in pending:
                        future.cancel()
                    break
                completed, _ = wait(pending, return_when=FIRST_COMPLETED)
                for future in completed:
                    name = pending.pop(future)
                    try:
                        observe_result(name, future)
                    except RunnerInterrupted:
                        interrupted = INTERRUPT_SIGNAL or signal.SIGTERM
                        continue
                if interrupted is not None or INTERRUPT_SIGNAL is not None:
                    interrupted = interrupted or INTERRUPT_SIGNAL
                    for future in pending:
                        future.cancel()
                    break
                while (not publication_failed and next_test < len(selected) and len(pending) < jobs):
                    name = selected[next_test]
                    pending[pool.submit(run, name)] = name
                    next_test += 1
        finally:
            for future in pending:
                future.cancel()
            pool.shutdown(wait=True, cancel_futures=True)
            for future, name in pending.items():
                if future.cancelled():
                    continue
                try:
                    observe_result(name, future)
                except RunnerInterrupted:
                    interrupted = INTERRUPT_SIGNAL or signal.SIGTERM
        if interrupted is not None:
            print(f'libtest runner interrupted by signal {interrupted}', file=sys.stderr)
            return 128 + interrupted

        passed = passed_cases
        if publication_failed:
            print(f'case evidence publication failed; {next_test} of {len(selected)} cases submitted',
                  file=sys.stderr)
        print(
            f'Isolated libtest: {passed} passed; {failures} failed; '
            f'{len(ignored_names)} ignored in binary',
            flush=True,
        )
        return int(failures != 0)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--exec-delegated-child']:
        exec_delegated_child(sys.argv[2:])
    else:
        sys.exit(main())
