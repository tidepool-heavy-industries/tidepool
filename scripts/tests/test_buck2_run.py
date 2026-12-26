"""Exercise retained-generation launch without starting Buck, Nix or a shell."""

import json
import os
from pathlib import Path
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "buck2-run.sh"


class BuckRunnerTests(unittest.TestCase):
    def setUp(self):
        self.storage = tempfile.TemporaryDirectory()
        self.addCleanup(self.storage.cleanup)
        self.root = Path(self.storage.name) / "checkout with spaces"
        (self.root / "scripts").mkdir(parents=True)
        for script in ("buck2-run.sh", "buck-output-lease.py", "toolchain-inputs.sh", "buck2-config-args.py"):
            shutil.copyfile(SCRIPT.parent / script, self.root / "scripts" / script)
        self.git = shutil.which("git")
        self.git_command("init", "-q")
        (self.root / "flake.nix").write_text("pinned toolchain\n")
        self.package = self.root / "bridge/haskell/resume"
        self.resume = self.package / "src/Tidepool/Internal/Resume.hs"
        self.resume.parent.mkdir(parents=True)
        self.resume.write_text("module Tidepool.Internal.Resume where\n")
        (self.package / "tidepool-resume.cabal").write_text("name: tidepool-resume\n")
        (self.root / "flake.lock").write_text("locked inputs\n")
        (self.root / "rust-toolchain.toml").write_text("pinned Rust\n")
        (self.root / "nix").mkdir()
        (self.root / "nix/ghc.patch").write_text("pinned GHC patch\n")
        self.commit(".")
        self.workspace_revision = "a" * 40
        self.git_command("update-index", "--add", "--cacheinfo",
                         f"160000,{self.workspace_revision},.exomonad/workspace")
        subprocess.run([self.git, "-C", str(self.root), "-c", "user.name=test",
                        "-c", "user.email=test@invalid", "commit", "-qm",
                        "record workspace Gitlink"], check=True)
        self.tools = self.root / "tools"
        self.tools.mkdir()
        # Launcher bootstrap receives only Bash/coreutils and the Python lease owner.
        # Optional host utilities must not hide a missing action dependency.
        self.bootstrap_tools = self.root / "bootstrap tools"
        self.bootstrap_tools.mkdir()
        for name in ("bash", "cat", "dirname", "id", "readlink", "python3"):
            executable = shutil.which(name)
            self.assertIsNotNone(executable, f"declared {name} executable")
            (self.bootstrap_tools / name).symlink_to(executable)
        self.buck_output = self.root / "outputs/buck"
        (self.buck_output / "bin").mkdir(parents=True)
        self.action_output = self.root / "outputs/action tools"
        self.action_output.mkdir()
        # Real declared utilities only serve the stub's Git/config checks.
        self.action_tools = self.action_output / "bin"
        self.action_tools.mkdir()
        for name in ("git", "mktemp", "rm", "python3"):
            (self.action_tools / name).symlink_to(shutil.which(name))
        self.shell_log = self.root / "dev-shell.log"
        self.buck_log = self.root / "buck.json"
        self.program(self.tools / "mountpoint", 'exit "$MOUNT_EXIT"')
        self.program(self.root / "scripts/dev-shell.sh", 'echo invoked > "$DEV_SHELL_LOG"; exit 96')
        self.program(self.tools / "nix", 'echo invoked > "$DEV_SHELL_LOG"; exit 97')
        self.program(self.tools / "buck2", "exit 95")
        self.buck = self.buck_output / "bin/buck2"
        self.buck.write_text(f"""#!{sys.executable}
import json, os, signal, sys
from pathlib import Path
Path(os.environ["BUCK_LOG"]).write_text(json.dumps({{
    "args": sys.argv[1:], "cwd": os.getcwd(), "path": os.environ["PATH"],
    "pid": os.getpid(), "cgroup": Path('/proc/self/cgroup').read_text(),
}}))
if os.environ.get('BUCK_SIGNAL'):
    os.kill(os.getpid(), signal.SIGTERM)
sys.exit(int(os.environ.get('BUCK_EXIT', '0')))
""")
        self.buck.chmod(0o755)
        self.generation = self.root / ".buck2-toolchains/generations/generation.test"
        (self.generation / "roots").mkdir(parents=True)
        self.selection = "git+file:///project?rev=" + "1" * 40 + "#default"
        tree = subprocess.check_output(
            ["bash", "-c", 'source scripts/toolchain-inputs.sh; toolchain_input_tree'],
            cwd=self.root, text=True,
        ).strip()
        (self.generation / "owner").write_text(
            f"checkout={self.root}\nuid={os.getuid()}\nselection={self.selection}\nselection_mode=checkout\ntoolchain_tree={tree}\n"
        )
        (self.generation / "status").write_text("configured\n")
        records = []
        for name, output in (("buck-buck2", self.buck_output), ("buck-test-git", self.action_output)):
            root = self.generation / "roots" / name
            root.symlink_to(output)
            records.append(f"{name}\t{self.selection.split('#')[0]}#packages.test.{name}\t{output}\t{root}\n")
        self.workspace_resource_output = self.root / "outputs/workspace-git-resource"
        self.workspace_resource_output.mkdir(parents=True)
        (self.workspace_resource_output / "workspace-gitlink.json").write_text(json.dumps({
            "schema": 1, "path": ".exomonad/workspace", "mode": "160000",
            "revision": self.workspace_revision,
        }))
        workspace_root = self.generation / "roots/workspace-git-resource"
        workspace_root.symlink_to(self.workspace_resource_output)
        records.append(
            f"workspace-git-resource\tgitlink:{self.workspace_revision}\t"
            f"{self.workspace_resource_output}\t{workspace_root}\n")
        (self.generation / "outputs.tsv").write_text("".join(records))
        self.config = self.root / ".buckconfig.local"
        self.write_config(f"buck2 = {self.buck}\ngit = {self.action_tools}/git\naction_path = {self.action_tools}\n")
        self.env = dict(os.environ)
        self.env.pop("TIDEPOOL_BUCK_SHELL", None)
        self.env.pop("TIDEPOOL_BUCK_CONFIG_FILE", None)
        self.env.update(
            PATH=str(self.tools) + os.pathsep + str(self.bootstrap_tools), MOUNT_EXIT="0",
            DEV_SHELL_LOG=str(self.shell_log), BUCK_LOG=str(self.buck_log),
        )

    def git_command(self, *args):
        return subprocess.run([self.git, "-C", str(self.root), *args], check=True, capture_output=True)

    def commit(self, path):
        self.git_command("add", path)
        self.git_command("-c", "user.name=test", "-c", "user.email=test@invalid", "commit", "-qm", "source")

    def write_config(self, values):
        content = f"# Retained toolchain generation: {self.generation}\n[nix]\n{values}"
        self.config.write_text(content)
        (self.generation / "config").write_text(content)

    def program(self, path, body):
        path.write_text(f"#!{shutil.which('bash')}\nset -euo pipefail\n" + body + "\n")
        path.chmod(0o755)

    def run_runner(self, *args, timeout_seconds=10, **environment):
        with subprocess.Popen(
            ["bash", str(self.root / "scripts/buck2-run.sh"), *args], cwd="/",
            env=dict(self.env, **environment), text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        ) as process:
            self.launch_pid = process.pid
            try:
                stdout, stderr = process.communicate(timeout=timeout_seconds)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.communicate()
                self.fail(f"Buck launcher did not finish within {timeout_seconds} seconds")
            return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)

    def assert_no_shell_or_buck(self):
        self.assertFalse(self.shell_log.exists())
        self.assertFalse(self.buck_log.exists())

    def assert_refused(self, message):
        result = self.run_runner("build", "//pkg:target", TIDEPOOL_BUCK_SHELL="ready")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)
        self.assert_no_shell_or_buck()

    def test_missing_mount_fails_before_launch(self):
        result = self.run_runner("build", "//pkg:target", MOUNT_EXIT="1")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("Buck requires the per-checkout buck-out bind mount", result.stderr)
        self.assert_no_shell_or_buck()

    def test_missing_config_fails_before_launch(self):
        self.config.unlink()
        result = self.run_runner("build", "//pkg:target")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("Run scripts/buck2-configure.sh first", result.stderr)
        self.assert_no_shell_or_buck()

    def test_configured_launch_preserves_arguments_cwd_cgroup_and_path(self):
        args = ["build", "--local-only", "-c", "remote.enabled=false", "//pkg:target", "with spaces", ""]
        result = self.run_runner(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.shell_log.exists())
        record = json.loads(self.buck_log.read_text())
        self.assertNotEqual(record.pop("pid"), self.launch_pid)
        self.assertEqual(record, {
            "args": args, "cwd": str(self.root),
            "path": f"{self.action_tools}:/run/current-system/sw/bin",
            "cgroup": Path("/proc/self/cgroup").read_text(),
        })

    def test_cache_mode_drops_buck_local_flags_and_preserves_program_arguments(self):
        self.write_config(
            f"buck2 = {self.buck}\ngit = {self.action_tools}/git\n"
            f"action_path = {self.action_tools}\n"
            "[remote]\nenabled = false\nlocal = true\ncache = true\n"
        )
        program_args = [
            "--local-only", "-c", "remote.enabled=false", "-cremote.enabled=false",
            "-c=remote.enabled=false", "with spaces", "", "--",
        ]
        result = self.run_runner(
            "run", "--local-only", "-c", "remote.enabled=false",
            "-c", "tidepool.profile=fast-dev", "//pkg:target", "--", *program_args,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("cache mode owns execution", result.stderr)
        self.assertEqual(
            json.loads(self.buck_log.read_text())["args"],
            ["run", "-c", "tidepool.profile=fast-dev", "//pkg:target", "--", *program_args],
        )

    def test_ready_marker_does_not_change_explicit_remote_arguments(self):
        args = ["test", "--remote-only", "-c", "remote.enabled=true", "//pkg:target"]
        result = self.run_runner(*args, TIDEPOOL_BUCK_SHELL="ready")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.shell_log.exists())
        self.assertEqual(json.loads(self.buck_log.read_text())["args"], args)

    def test_private_shared_configuration_is_added_for_every_buck_command(self):
        config_file = self.root / "retained-buck-config.json"
        config_file.write_text(json.dumps({
            "nix.native_catalog_source_root": "/nix/store/catalog-snapshot",
            "nix.native_catalog_retention_record": "/evidence/retained.json",
            "nix.native_catalog_retention": '{"gc_roots": []}',
        }))
        config_file.chmod(0o600)
        result = self.run_runner(
            "build", "--local-only", "-c", "remote.enabled=false",
            TIDEPOOL_BUCK_CONFIG_FILE=str(config_file),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        args = json.loads(self.buck_log.read_text())["args"]
        self.assertEqual(args[0], "build")
        self.assertEqual(args.count("-c"), 4)
        self.assertIn("nix.native_catalog_source_root=/nix/store/catalog-snapshot", args)
        self.assertIn("nix.native_catalog_retention_record=/evidence/retained.json", args)
        self.assertIn('nix.native_catalog_retention={"gc_roots": []}', args)

    def test_shared_configuration_requires_matching_explicit_values(self):
        config_file = self.root / "retained-buck-config.json"
        config_file.write_text(json.dumps({"tidepool.profile": "fast-dev"}))
        config_file.chmod(0o600)
        result = self.run_runner(
            "build", "-c", "tidepool.profile=production",
            TIDEPOOL_BUCK_CONFIG_FILE=str(config_file),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("conflicts with command-line configuration", result.stderr)
        self.assertFalse(self.buck_log.exists())

    def test_shared_configuration_refuses_group_readable_files(self):
        config_file = self.root / "retained-buck-config.json"
        config_file.write_text(json.dumps({"tidepool.profile": "fast-dev"}))
        config_file.chmod(0o640)
        result = self.run_runner(
            "build", TIDEPOOL_BUCK_CONFIG_FILE=str(config_file),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("shared Buck configuration is invalid", result.stderr)
        self.assertFalse(self.buck_log.exists())

    def test_shared_configuration_refuses_a_private_fifo_without_blocking(self):
        config_file = self.root / "retained-buck-config.json"
        os.mkfifo(config_file, mode=0o600)
        config_file.chmod(0o600)
        result = self.run_runner(
            "build", TIDEPOOL_BUCK_CONFIG_FILE=str(config_file), timeout_seconds=2,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("shared Buck configuration is invalid", result.stderr)
        self.assertFalse(self.buck_log.exists())

    def test_shared_configuration_refuses_symlinks_to_private_regular_files(self):
        target = self.root / "actual-config.json"
        target.write_text(json.dumps({"tidepool.profile": "fast-dev"}))
        target.chmod(0o600)
        config_file = self.root / "retained-buck-config.json"
        config_file.symlink_to(target)
        result = self.run_runner(
            "build", TIDEPOOL_BUCK_CONFIG_FILE=str(config_file),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("shared Buck configuration is invalid", result.stderr)
        self.assertFalse(self.buck_log.exists())

    def test_buck_exit_status_and_signal_are_preserved(self):
        result = self.run_runner("build", BUCK_EXIT="37")
        self.assertEqual(result.returncode, 37, result.stderr)
        result = self.run_runner("build", BUCK_SIGNAL="1")
        self.assertEqual(result.returncode, -signal.SIGTERM, result.stderr)

    def custody_fixture(self):
        runner = SCRIPT.parents[1] / "build/rust/isolated-libtest.py"
        shutil.copyfile(runner, self.root / "isolated-libtest.py")
        shutil.copyfile(runner.with_name("execution-contract.py"), self.root / "execution-contract.py")
        (self.root / "execution-contract.json").write_text(json.dumps({
            "schema": 1, "binary": "fixture", "families": {"ordinary": {
                "compiler": "none", "isolation": "process", "resource_env": [],
                "disposition": "ordinary", "members": {"all": True},
            }},
        }))
        (self.root / "buck-out").mkdir()
        case_source = self.root / "case.py"
        case_source.write_text(f'''#!{sys.executable}
import os, signal, subprocess, sys, time
from pathlib import Path
root = Path(__file__).parent.parent
resource = Path(__file__).parent / 'resource'
if '--list' in sys.argv:
    if '--ignored' not in sys.argv:
        print('first: test\\nsecond: test')
    sys.exit(0)
if '--successor' in sys.argv:
    assert resource.read_text() == 'original'
    sys.exit(0)
name = sys.argv[sys.argv.index('--exact') + 1]
assert resource.read_text() == 'original'
if name == 'first':
    (root / 'entered').touch()
    while not (root / 'release').exists():
        time.sleep(0.01)
subprocess.run([str(Path(__file__).absolute()), '--successor'], check=True)
if os.environ.get('CASE_FAIL'):
    print('test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out')
    sys.exit(1)
print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')
''')
        self.buck.write_text(f'''#!{sys.executable}
import os, shutil, signal, subprocess, sys, time
from pathlib import Path
root = Path.cwd()
binary = root / 'buck-out/libtest'
resource = root / 'buck-out/resource'
if 'init' in sys.argv:
    import socket
    destination = sys.argv[sys.argv.index('--admission-socket') + 1]
    (root / 'entered').touch()
    while not (root / 'admit').exists():
        time.sleep(0.01)
    message = b'admitted-v1'
    if os.environ.get('INVALID_ADMISSION'):
        message += b'-invalid'
    with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sender:
        sender.sendto(message, destination)
    (root / 'sent').touch()
    while not (root / 'release').exists():
        time.sleep(0.01)
    sys.exit(23)
gate = os.environ.get('COMMAND_GATE')
if gate:
    (root / gate).touch()
    while not (root / (gate + '-release')).exists():
        time.sleep(0.01)
    sys.exit(0)
if sys.argv[1] == 'build':
    binary.unlink(missing_ok=True)
    resource.write_text('replaced')
    (root / 'mutated').touch()
    sys.exit(0)
shutil.copyfile(root / 'case.py', binary)
binary.chmod(0o755)
resource.write_text('original')
if os.environ.get('CLEANUP_DELAY'):
    def cancel(signum, frame):
        (root / 'cancelling').touch()
        while not (root / 'cleanup-release').exists():
            time.sleep(0.01)
        (root / 'settled').touch()
        sys.exit(128 + signum)
    signal.signal(signal.SIGTERM, cancel)
    (root / 'entered').touch()
    while True:
        time.sleep(0.01)
if os.environ.get('START_DAEMON'):
    daemon = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'],
                              close_fds=False, start_new_session=True,
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    (root / 'daemon.pid').write_text(str(daemon.pid))
os.execv(sys.executable, [sys.executable, str(root / 'isolated-libtest.py'),
    str(binary), '--execution-contract', str(root / 'execution-contract.json'), '--exact', 'first', '--exact', 'second',
    '--expected-count', '2', '--jobs', '1', '--timeout', '10'])
''')

    def start_custody_command(self, *args, **environment):
        process = subprocess.Popen(
            ["bash", str(self.root / "scripts/buck2-run.sh"), *args],
            env=dict(self.env, **environment), cwd=self.root,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            start_new_session=True,
        )

        def cleanup():
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
            process.communicate(timeout=5)

        self.addCleanup(cleanup)
        return process

    def wait_path(self, path, process):
        deadline = time.monotonic() + 5
        while not path.exists():
            if process.poll() is not None:
                stdout, stderr = process.communicate(timeout=5)
                self.fail(f"command exited before creating {path}: {stdout}\n{stderr}")
            if time.monotonic() > deadline:
                self.fail(f"command did not create {path}")
            time.sleep(0.01)

    def assert_waiting(self, process):
        # The owner prints this only after a failed nonblocking lock attempt.
        with selectors.DefaultSelector() as selector:
            selector.register(process.stderr, selectors.EVENT_READ)
            self.assertTrue(selector.select(timeout=5), "command did not report lease contention")
        self.assertIn("Waiting for checkout Buck output lease", process.stderr.readline())
        self.assertIsNone(process.poll())
        self.assertFalse((self.root / "mutated").exists())

    def test_compile_only_builds_overlap_while_consumers_wait(self):
        self.custody_fixture()
        build = ("build", "--local-only", "-c", "remote.enabled=false", "-c", "tidepool.profile=fast-dev")
        first = self.start_custody_command(*build, "//pkg:a", "//pkg:b", COMMAND_GATE="first")
        self.wait_path(self.root / "first", first)
        second = self.start_custody_command(*build, "//build/package:local_runtime", COMMAND_GATE="second")
        self.wait_path(self.root / "second", second)
        self.assertIsNone(first.poll())
        # A bare invocation omits the local execution and configuration overrides.
        bare = self.start_custody_command("build", "-c", "tidepool.profile=fast-dev", "//pkg:a")
        self.assert_waiting(bare)
        run = self.start_custody_command("run")
        self.assert_waiting(run)
        (self.root / "first-release").touch()
        first.communicate(timeout=5)
        self.assertEqual(first.returncode, 0)
        output = self.start_custody_command(*build, "--show-full-simple-output", "//pkg:a")
        self.assert_waiting(output)
        self.assertFalse((self.root / "entered").exists())
        (self.root / "second-release").touch()
        second.communicate(timeout=5)
        self.assertEqual(second.returncode, 0)
        self.wait_path(self.root / "entered", run)
        (self.root / "release").touch()
        for process in (run, output, bare):
            _, stderr = process.communicate(timeout=10)
            self.assertEqual(process.returncode, 0, stderr)

    def test_buck_owned_commands_overlap_but_external_consumers_wait(self):
        self.custody_fixture()
        profile = ("-c", "remote.enabled=false", "-c", "tidepool.profile=fast-dev")
        local = ("--local-only", *profile)
        commands = {
            "test": ("test", *local, "--print-passing-details", "//pkg:test", "--",
                     "--test-arg", "--exact", "--test-arg", "my_test"),
            "build": ("build", *local, "--preemptible", "ondifferentstate", "//pkg:lib[check]"),
            "query": ("uquery", *profile, "--json", "--output-attribute", "^timeout$", "//pkg:test"),
        }
        active = {}
        for name, args in commands.items():
            process = self.start_custody_command(*args, COMMAND_GATE=name)
            self.wait_path(self.root / name, process)
            active[name] = process
        consumer = self.start_custody_command("run", *local, "//pkg:test", "--", "--exact", "case")
        self.assert_waiting(consumer)
        for name, process in active.items():
            self.assertIsNone(process.poll())
            (self.root / (name + "-release")).touch()
            _, stderr = process.communicate(timeout=5)
            self.assertEqual(process.returncode, 0, stderr)
        self.wait_path(self.root / "entered", consumer)
        (self.root / "release").touch()
        _, stderr = consumer.communicate(timeout=10)
        self.assertEqual(consumer.returncode, 0, stderr)

    def start_init(self, **env):
        self.custody_fixture()
        return self.start_custody_command(
            "run", "--local-only", "-c", "remote.enabled=false", "-c", "tidepool.profile=fast-dev",
            "//build/package:local_runtime", "--", "init", "--no-attach", **env)

    def test_init_handoff_releases_outputs_without_detaching_the_command(self):
        init = self.start_init()
        self.wait_path(self.root / "entered", init)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        (self.root / "admit").touch()
        self.wait_path(self.root / "mutated", build)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)
        self.assertIsNone(init.poll())
        init.send_signal(signal.SIGTERM)
        init.communicate(timeout=5)
        self.assertEqual(init.returncode, -signal.SIGTERM)

    def test_invalid_admission_retains_lease_and_preserves_failure(self):
        init = self.start_init(INVALID_ADMISSION="1")
        (self.root / "admit").touch()
        self.wait_path(self.root / "sent", init)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        (self.root / "release").touch()
        init.communicate(timeout=5)
        self.assertEqual(init.returncode, 23)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)

    def test_build_waits_through_counted_cases_and_successor_exec(self):
        self.custody_fixture()
        test = self.start_custody_command("run")
        self.wait_path(self.root / "entered", test)
        build = self.start_custody_command(
            "build", "--local-only", "-c", "remote.enabled=false", "-c", "tidepool.profile=fast-dev", "//pkg:a")
        self.assert_waiting(build)
        (self.root / "release").touch()
        stdout, stderr = test.communicate(timeout=10)
        self.assertEqual(test.returncode, 0, stderr)
        self.assertIn("Isolated libtest: 2 passed; 0 failed", stdout)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)
        self.assertTrue((self.root / "mutated").exists())

    def test_failed_suite_releases_waiting_build(self):
        self.custody_fixture()
        test = self.start_custody_command("test", CASE_FAIL="1")
        self.wait_path(self.root / "entered", test)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        (self.root / "release").touch()
        stdout, stderr = test.communicate(timeout=10)
        self.assertEqual(test.returncode, 1, stderr)
        self.assertIn("Isolated libtest: 0 passed; 2 failed", stdout)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)

    def test_cancelled_suite_settles_and_releases_waiting_build(self):
        self.custody_fixture()
        test = self.start_custody_command("run")
        self.wait_path(self.root / "entered", test)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        test.send_signal(signal.SIGTERM)
        _, stderr = test.communicate(timeout=10)
        self.assertEqual(test.returncode, 128 + signal.SIGTERM, stderr)
        self.assertIn("libtest runner interrupted", stderr)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)

    def test_cancelled_waiter_never_starts_mutating_command(self):
        self.custody_fixture()
        test = self.start_custody_command("run")
        self.wait_path(self.root / "entered", test)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        build.send_signal(signal.SIGINT)
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 128 + signal.SIGINT)
        self.assertFalse((self.root / "mutated").exists())
        (self.root / "release").touch()
        test.communicate(timeout=10)
        self.assertEqual(test.returncode, 0)

    def test_cancellation_keeps_lease_until_child_cleanup_settles(self):
        self.custody_fixture()
        test = self.start_custody_command("run", CLEANUP_DELAY="1")
        self.wait_path(self.root / "entered", test)
        build = self.start_custody_command("build")
        self.assert_waiting(build)
        test.send_signal(signal.SIGTERM)
        self.wait_path(self.root / "cancelling", test)
        self.assertFalse((self.root / "mutated").exists())
        self.assertIsNone(build.poll())
        (self.root / "cleanup-release").touch()
        test.communicate(timeout=5)
        build.communicate(timeout=5)
        self.assertEqual(test.returncode, 128 + signal.SIGTERM)
        self.assertEqual(build.returncode, 0)
        self.assertTrue((self.root / "settled").exists())

    def test_distinct_checkout_build_overlaps_running_suite(self):
        self.custody_fixture()
        other = BuckRunnerTests()
        other.setUp()
        self.addCleanup(other.doCleanups)
        other.custody_fixture()
        test = self.start_custody_command("run")
        self.wait_path(self.root / "entered", test)
        build = other.start_custody_command("build")
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)
        self.assertTrue((other.root / "mutated").exists())
        self.assertIsNone(test.poll())
        (self.root / "release").touch()
        test.communicate(timeout=10)
        self.assertEqual(test.returncode, 0)

    def test_daemon_cannot_retain_output_lease_after_command(self):
        self.custody_fixture()
        test = self.start_custody_command("run", START_DAEMON="1")
        self.wait_path(self.root / "entered", test)
        daemon_pid = int((self.root / "daemon.pid").read_text())
        self.addCleanup(os.kill, daemon_pid, signal.SIGKILL)
        (self.root / "release").touch()
        test.communicate(timeout=10)
        self.assertEqual(test.returncode, 0)
        os.kill(daemon_pid, 0)
        self.assertFalse(any(
            path.resolve() == self.root / ".buck2-toolchains/output.lock"
            for path in Path(f"/proc/{daemon_pid}/fd").iterdir()
        ))
        build = self.start_custody_command("build")
        build.communicate(timeout=5)
        self.assertEqual(build.returncode, 0)

    def test_legacy_config_requires_explicit_preparation(self):
        self.config.write_text("[nix]\naction_path = /somewhere\n")
        self.assert_refused("missing retained generation")

    def test_generation_status_and_published_copy_are_checked(self):
        (self.generation / "status").write_text("failed\n")
        self.assert_refused("generation was not configured")
        (self.generation / "status").write_text("configured\n")
        self.config.write_text(self.config.read_text() + "# changed\n")
        self.assert_refused("published configuration changed")

    def test_published_copy_compares_exact_bytes_including_trailing_newlines(self):
        original = self.config.read_bytes()
        for suffix in (b"\n", b"\n\n", b"\0", b"\0\n"):
            with self.subTest(suffix=suffix):
                self.config.write_bytes(original + suffix)
                self.assert_refused("published configuration changed")
        self.config.write_bytes(original.rstrip(b"\n"))
        self.assert_refused("published configuration changed")
        self.config.write_bytes(original)
        result = self.run_runner("build")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_checkout_and_user_ownership_are_checked(self):
        owner = self.generation / "owner"
        owner.write_text(owner.read_text().replace(f"uid={os.getuid()}", "uid=invalid"))
        self.assert_refused("another checkout or user")

    def test_root_unavailability_and_mismatch_are_checked(self):
        root = self.generation / "roots/buck-buck2"
        root.unlink()
        self.assert_refused("retained output buck-buck2")
        root.symlink_to(self.action_output)
        self.assert_refused("retained output buck-buck2")

    def test_missing_buck_does_not_fall_back_to_ambient_executable(self):
        self.buck.unlink()
        self.assert_refused("Buck executable does not match")

    def test_unrooted_and_empty_action_path_are_refused(self):
        for path in (str(self.tools), str(self.action_tools) + ":", ":" + str(self.action_tools)):
            with self.subTest(path=path):
                self.write_config(f"buck2 = {self.buck}\ngit = {self.action_tools}/git\naction_path = {path}\n")
                self.assert_refused("action PATH")

    def test_selection_reference_is_checked(self):
        roster = self.generation / "outputs.tsv"
        roster.write_text(roster.read_text().replace("1" * 40, "2" * 40))
        self.assert_refused("output selection")

    def test_changed_toolchain_pin_requires_reconfiguration(self):
        (self.root / "flake.nix").write_text("new toolchain\n")
        self.assert_refused("changed toolchain inputs")
        self.commit("flake.nix")
        self.assert_refused("changed toolchain input pin")

    def test_changed_committed_workspace_gitlink_refuses_before_buck(self):
        revision = "b" * 40
        self.git_command("update-index", "--cacheinfo",
                         f"160000,{revision},.exomonad/workspace")
        subprocess.run([self.git, "-C", str(self.root), "-c", "user.name=test",
                        "-c", "user.email=test@invalid", "commit", "-qm",
                        "change workspace Gitlink"], check=True)
        self.assert_refused("changed workspace Gitlink")

    def test_changed_staged_workspace_gitlink_refuses_before_buck(self):
        self.git_command("update-index", "--cacheinfo",
                         f"160000,{'b' * 40},.exomonad/workspace")
        self.assert_refused("workspace Gitlink index differs from retained pin")

    def test_missing_index_workspace_gitlink_refuses_before_buck(self):
        self.git_command("update-index", "--force-remove", ".exomonad/workspace")
        self.assert_refused("workspace Gitlink index differs from retained pin")

    def test_unmerged_workspace_gitlink_refuses_before_buck(self):
        self.git_command("update-index", "--force-remove", ".exomonad/workspace")
        entries = "".join(
            f"160000 {revision * 40} {stage}\t.exomonad/workspace\n"
            for stage, revision in ((1, "a"), (2, "b"), (3, "c"))
        )
        subprocess.run([self.git, "-C", str(self.root), "update-index", "--index-info"],
                       input=entries.encode(), check=True, capture_output=True)
        self.assert_refused("workspace Gitlink index differs from retained pin")

    def input_tree(self, revision="HEAD"):
        return subprocess.check_output(
            ["bash", "-c", 'source scripts/toolchain-inputs.sh; toolchain_input_tree git "$1"', "bash", revision],
            cwd=self.root, text=True,
        ).strip()

    def test_toolchain_snapshot_retains_nested_package_and_original_inputs(self):
        index = self.root / ".git/index"
        before_index = index.read_bytes()
        tree = self.input_tree()
        self.assertEqual(before_index, index.read_bytes())
        for path in ("flake.nix", "flake.lock", "rust-toolchain.toml", "nix/ghc.patch",
                     "bridge/haskell/resume/tidepool-resume.cabal",
                     "bridge/haskell/resume/src/Tidepool/Internal/Resume.hs"):
            with self.subTest(path=path):
                self.assertEqual(self.git_command("show", f"{tree}:{path}").stdout,
                                 (self.root / path).read_bytes())
        self.assertEqual(self.git_command("ls-tree", "--name-only", f"{tree}:bridge/haskell").stdout,
                         b"resume\n")

    def test_package_source_changes_refuse_until_reconfiguration(self):
        before = self.input_tree()
        old_revision = self.git_command("rev-parse", "HEAD").stdout.decode().strip()
        self.resume.write_text("module Tidepool.Internal.Resume where\nchanged = ()\n")
        self.assert_refused("changed toolchain inputs")
        self.git_command("add", "bridge/haskell/resume")
        self.assert_refused("changed toolchain inputs")
        self.commit("bridge/haskell/resume")
        self.assert_refused("changed toolchain input pin")
        self.assertNotEqual(before, self.input_tree())
        self.assertEqual(before, self.input_tree(old_revision))

    def test_untracked_package_sources_cannot_be_omitted_from_snapshot(self):
        (self.package / "src/New.hs").write_text("module New where\n")
        self.assert_refused("changed toolchain inputs")

    def test_unrelated_bridge_source_does_not_change_toolchain_snapshot(self):
        before = self.input_tree()
        unrelated = self.root / "bridge/haskell/src/Compiler.hs"
        unrelated.parent.mkdir(parents=True)
        unrelated.write_text("module Compiler where\n")
        self.assertEqual(before, self.input_tree())
        self.commit("bridge/haskell/src")
        self.assertEqual(before, self.input_tree())
        result = self.run_runner("build")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_explicit_selection_ignores_dirty_and_changed_local_toolchain_inputs(self):
        owner = self.generation / "owner"
        owner.write_text(owner.read_text().replace("selection_mode=checkout", "selection_mode=explicit"))
        (self.root / "flake.nix").write_text("uncommitted local experiment\n")
        result = self.run_runner("build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.shell_log.exists())
        self.commit("flake.nix")
        result = self.run_runner("build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(self.buck_log.read_text())["args"], ["build"])

    def test_missing_selection_mode_requires_configuration(self):
        owner = self.generation / "owner"
        owner.write_text(owner.read_text().replace("selection_mode=checkout\n", ""))
        self.assert_refused("generation selection mode")

    def test_unrelated_source_commit_reuses_exact_generation(self):
        (self.root / "program.rs").write_text("source change\n")
        self.commit("program.rs")
        result = self.run_runner("build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.shell_log.exists())


if __name__ == "__main__":
    unittest.main()
