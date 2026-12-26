import contextlib
import errno
import importlib.util
import io
import itertools
import json
import hashlib
import os
from pathlib import Path
import signal
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from scripts.tests.test_buck2_profiles import resolve as profile_rules
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[2] / 'build/rust/isolated-libtest.py'
spec = importlib.util.spec_from_file_location('isolated_libtest', SCRIPT)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


def owned_service_report(owner, *, complete=True, code=0):
    def observation(status, exit_code=None):
        return {'status': status, 'exit_code': exit_code,
                'success': exit_code == 0 if exit_code is not None else None,
                'signal': None, 'failure': None}
    return {'schema': 2, 'kind': 'owned-compiler-service', 'owner_directory': str(owner),
            'operation': '01' * 32, 'daemon_epoch': '02' * 32, 'daemon_pid': 73,
            'producer': '03' * 32, 'endpoint': '04' * 32, 'socket_path': str(owner / 'socket'),
            'action': observation('exited', code), 'acquisition': {'status': 'not_configured'},
            'daemon_reap': observation('reaped', 0), 'service_terminal': {
                'epoch': [2] * 32, 'workers_retired': complete, 'socket_retired': True, 'failures': []},
            'source_settlement': observation('not_configured'), 'artifact_retention': observation('removed'),
            'settlement_failures': [], 'publication_failures': [], 'complete': complete}


def write_owned_service_report(owner, **kwargs):
    owner.chmod(0o700)
    path = owner / 'owned-service.json'
    path.write_text(json.dumps(owned_service_report(owner, **kwargs)))
    path.chmod(0o600)


def completed_process(*args, **kwargs):
    """Test executions explicitly acknowledge their mocked envelope teardown."""
    result = subprocess.CompletedProcess(*args, **kwargs)
    result.cleanup_confirmed = True
    return result


class IsolatedLibtestTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.binary = Path(self.tmp.name) / 'test-binary'
        self.binary.write_text('placeholder')
        self.all_tests = 'suite::works: test\nsuite::also_works: test\nsuite::ignored: test\n'
        self.ignored_tests = 'suite::ignored: test\n'

    def tearDown(self):
        self.tmp.cleanup()

    def contract_arguments(self, *, default=None, families=None, family=None):
        path = Path(self.tmp.name) / ('execution-' + str(len(list(Path(self.tmp.name).glob('execution-*.json')))) + '.json')
        if families is None:
            families = {'fixture': {**(default or self.requirement()), 'members': {'all': True}}}
        families = {name: {'disposition': 'ordinary', **family} for name, family in families.items()}
        path.write_text(json.dumps({'schema': 1, 'binary': '//test:fixture', 'families': families}))
        return ['--execution-contract', str(path), *(['--execution-family', family] if family else [])]

    def requirement(self, compiler='none', isolation='process', resources=(), **extra):
        return {'compiler': compiler, 'isolation': isolation, 'resource_env': list(resources), **extra}

    def execution_arguments(self, arguments):
        arguments = list(arguments)
        if '--execution-contract' not in arguments:
            resources = [arguments[index + 1] for index, word in enumerate(arguments) if word == '--resource-env']
            arguments += self.contract_arguments(default=self.requirement(resources=resources))
        return arguments

    def parse_arguments(self, arguments, **kwargs):
        return runner.parse_args(self.execution_arguments(arguments), **kwargs)

    def run_main(self, arguments):
        return runner.main(self.execution_arguments(arguments))

    def run_case(self, binary, name, ignored, timeout, record=None, service_slice=None,
                 artifact_root=None, compiler='none', declared_resources=(), family_env=None, **kwargs):
        resources = list(declared_resources)
        fixture = {}
        if compiler in ('rooted', 'owned-rooted'):
            fixture = self.owned_service_resources()
            fixture.update({key: os.environ[key] for key in fixture if key in os.environ})
            resources = list(set(resources) | set(fixture))
        requirement = self.requirement(compiler, 'delegated' if service_slice else 'process', resources)
        if family_env is not None:
            requirement['env'] = family_env
        if service_slice:
            requirement['service_slice'] = service_slice
        if compiler == 'portable':
            requirement['resource_env'] = [key for key in resources if key not in ('TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT', 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG')]
        with patch.dict(os.environ, fixture):
            if fixture:
                runner.resolve_resource_environment(resources)
            return runner.run_one(binary, name, ignored, timeout, record, requirement,
                                  artifact_root, declared_resources, **kwargs)

    def owned_service_resources(self):
        config = Path(self.tmp.name) / 'compiler-service-source.bin'
        config.write_bytes(b'declared launch data; no compiler authority')
        config.with_suffix('.sha256').write_text(hashlib.sha256(config.read_bytes()).hexdigest() + '\n')
        return {name: str(config if name == 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG' else self.binary)
                for name in runner.ROOTED_COMPILER_RESOURCES}

    def test_argument_preflight_uses_the_runner_contract_without_binary_resolution(self):
        with patch.object(runner.Path, 'resolve') as resolve:
            options = self.parse_arguments([
                '--exact', 'suite::first', '--exact', 'suite::second'], require_binary=False)
        resolve.assert_not_called()
        self.assertEqual(options.exact_names, ['suite::first', 'suite::second'])
        self.assertEqual(options.expected_count, 2)

    def test_cannot_replace_a_mismatched_count_with_a_second_count(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as refused:
            self.parse_arguments(['--expected-count', '99', '--expected-count', '1'], require_binary=False)
        self.assertEqual(refused.exception.code, 2)

    def test_execution_parser_still_requires_and_resolves_the_binary(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as refused:
            self.parse_arguments(['--exact', 'suite::works', '--expected-count', '1'])
        self.assertEqual(refused.exception.code, 2)
        options = self.parse_arguments([str(self.binary), '--exact', 'suite::works',
                                     '--expected-count', '1'])
        self.assertEqual(options.binary, str(self.binary.resolve(strict=True)))

    def test_concurrent_cases_keep_candidate_sources_and_cache_reuse_in_their_own_scope(self):
        for diagnostic in (False, True):
            with self.subTest(diagnostic=diagnostic):
                rendezvous = Path(self.tmp.name) / f'cache-race-{diagnostic}'
                rendezvous.mkdir(mode=0o700)
                ambient = rendezvous / 'ambient-cache'
                ambient.mkdir()
                (ambient / 'candidate').write_text('ambient must remain untouched')
                self.binary.write_text('#!' + sys.executable + '\n' +
                    'import os, pathlib, subprocess, sys, time\n' +
                    f'root = pathlib.Path({str(rendezvous)!r})\n' +
                    'name = sys.argv[2]\n' +
                    'cache = pathlib.Path(os.environ["TIDEPOOL_COMPILE_CACHE_DIR"])\n' +
                    'source = root / (name + ".hs")\n' +
                    'source.write_text(name)\n' +
                    '(cache / "candidate").write_text(str(source))\n' +
                    '(root / (name + ".ready")).touch()\n' +
                    'deadline = time.monotonic() + 3\n' +
                    'while len(list(root.glob("*.ready"))) != 2:\n' +
                    '    assert time.monotonic() < deadline, "other case did not arrive"\n' +
                    '    time.sleep(0.005)\n' +
                    'assert (cache / "candidate").read_text() == str(source)\n' +
                    'if name == "suite::first":\n' +
                    '    source.unlink()\n' +
                    '    (root / "first-released").touch()\n' +
                    'else:\n' +
                    '    while not (root / "first-released").exists():\n' +
                    '        assert time.monotonic() < deadline, "first case did not release"\n' +
                    '        time.sleep(0.005)\n' +
                    '    assert pathlib.Path((cache / "candidate").read_text()).read_text() == name\n' +
                    'observed = subprocess.check_output([sys.executable, "-c",\n' +
                    '    "import os,pathlib;print((pathlib.Path(os.environ[\\\"TIDEPOOL_COMPILE_CACHE_DIR\\\"])/\\\"candidate\\\").read_text())"], text=True)\n' +
                    'assert observed.strip() == str(source), "same case lost its cache reuse"\n' +
                    'print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n')
                self.binary.chmod(0o700)
                records = [{}, {}]
                def run(index):
                    root = rendezvous / f'artifacts-{index}' if diagnostic else None
                    return self.run_case(str(self.binary), ('suite::first', 'suite::second')[index],
                        False, 5, records[index], artifact_root=root, retain_artifacts=diagnostic)
                with patch.dict(os.environ, {'TIDEPOOL_COMPILE_CACHE_DIR': str(ambient)}), \
                     runner.concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
                    outcomes = list(pool.map(run, range(2)))
                for index, (outcome, record) in enumerate(zip(outcomes, records)):
                    self.assertTrue(outcome[0], outcome[1:])
                    passed, _ = runner.retain_case_result(rendezvous / 'results',
                        ('suite::first', 'suite::second')[index], *outcome, record)
                    self.assertTrue(passed)
                caches = [Path(record['compile_cache_root']) for record in records]
                self.assertNotEqual(caches[0], caches[1])
                self.assertNotIn(ambient, caches)
                self.assertEqual((ambient / 'candidate').read_text(), 'ambient must remain untouched')
                for cache, record in zip(caches, records):
                    self.assertEqual(cache.is_dir(), diagnostic)
                    self.assertEqual(record['compile_cache_disposition'],
                                     'retained' if diagnostic else 'removed')

    def test_case_cache_selection_crosses_delegation_exactly(self):
        selected = '/case/artifacts/compile-cache'
        record = {}
        command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', record,
            environment={'TIDEPOOL_COMPILE_CACHE_DIR': selected, 'UNDECLARED_CACHE': '/ambient'})
        self.assertIn(f'--setenv=TIDEPOOL_COMPILE_CACHE_DIR={selected}', command)
        self.assertIn('TIDEPOOL_COMPILE_CACHE_DIR', record['environment_names'])
        self.assertFalse(any('UNDECLARED_CACHE' in word for word in command))

    def test_owned_delegated_compiler_preserves_exact_child_under_same_service(self):
        record = {'compiler_mode': 'owned-resident',
                  'child_scope_report': '/artifacts/delegated-child-cgroup.json'}
        args = ['/frontend', '--owned-daemon-run', '/artifacts/compiler',
                '--foreground-jobs', '2', '--', str(self.binary), '--exact', 'suite::works']
        command, unit = runner.delegated_command(args, 10, 'app.slice', record, environment={})
        self.assertIn('--property=DelegateSubgroup=compiler-owner', command)
        self.assertIn(f'--property=RuntimeMaxSec={10 + runner.OWNER_FINISH_GRACE + 5}s', command)
        separator = command.index('--')
        self.assertEqual(command[separator + 1:], [*args[:6], sys.executable,
            str(SCRIPT), '--exec-delegated-child', unit, '/frontend',
            '/artifacts/delegated-child-cgroup.json', '--', *args[6:]])
        self.assertEqual(record['child_scope_helper']['script']['sha256'],
                         hashlib.sha256(SCRIPT.read_bytes()).hexdigest())
        direct, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {}, environment={})
        self.assertNotIn('--property=DelegateSubgroup=compiler-owner', direct)
        self.assertEqual(direct[-2:], ['--', '/libtest'])

    def test_delegated_exec_moves_only_self_before_preserving_child_pid(self):
        unit = 'tidepool-libtest-' + 'a' * 32 + '.service'
        before = Path('/user.slice/app.slice') / unit / 'compiler-owner'
        after = before.parent / 'test'
        report = Path(self.tmp.name) / 'child-scope.json'
        argv = [unit, str(self.binary), str(report), '--', str(self.binary), '--exact', 'suite::works']
        with patch.object(runner, 'cgroup_membership', side_effect=[before, before, after]), \
             patch.object(runner.os, 'getpid', return_value=101), \
             patch.object(runner.os, 'getppid', return_value=102), \
             patch.object(runner.os.path, 'samefile', return_value=True), \
             patch.object(Path, 'mkdir') as mkdir, \
             patch.object(Path, 'write_text', autospec=True) as write, \
             patch.object(runner.os, 'execv') as execute:
            runner.exec_delegated_child(argv)
        mkdir.assert_called_once_with()
        self.assertEqual([(str(call.args[0]), call.args[1]) for call in write.call_args_list], [
            (str(Path('/sys/fs/cgroup') / str(before.parent).lstrip('/') / 'cgroup.subtree_control'), '+memory'),
            (str(Path('/sys/fs/cgroup') / str(after).lstrip('/') / 'cgroup.procs'), '0')])
        execute.assert_called_once_with(str(self.binary), argv[4:])
        evidence = json.loads(report.read_text())
        self.assertEqual((evidence['pid'], evidence['parent_pid']), (101, 102))
        self.assertEqual(evidence['compiler_cgroup'], str(before))
        self.assertEqual(evidence['test_cgroup'], str(after))

    def test_delegated_exec_refuses_malformed_or_unexpected_owner_before_writes(self):
        unit = 'tidepool-libtest-' + 'a' * 32 + '.service'
        before = Path('/user.slice/app.slice') / unit / 'compiler-owner'
        argv = [unit, str(self.binary), str(Path(self.tmp.name) / 'scope.json'), '--', str(self.binary)]
        for case in ('bad_unit', 'relative_executable', 'wrong_leaf', 'wrong_service',
                     'different_parent', 'wrong_executable'):
            with self.subTest(case=case):
                request = list(argv)
                current, parent, same_executable = before, before, True
                if case == 'bad_unit': request[0] = '../foreign.service'
                elif case == 'relative_executable': request[4] = 'ambient-program'
                elif case == 'wrong_leaf': current = before.parent
                elif case == 'wrong_service': current = Path('/foreign.service/compiler-owner')
                elif case == 'different_parent': parent = Path('/another.service/compiler-owner')
                else: same_executable = False
                with patch.object(runner, 'cgroup_membership', side_effect=[current, parent]), \
                     patch.object(runner.os.path, 'samefile', return_value=same_executable), \
                     patch.object(Path, 'mkdir') as mkdir, \
                     patch.object(Path, 'write_text') as write, \
                     patch.object(runner.os, 'execv') as execute:
                    with self.assertRaises(ValueError):
                        runner.exec_delegated_child(request)
                mkdir.assert_not_called()
                write.assert_not_called()
                execute.assert_not_called()

    def test_delegated_membership_refuses_ambiguous_or_escaping_paths(self):
        for text in ('0::relative\n', '0::/a/../b\n', '0::/a/./b\n',
                     '0::/a//b\n', '0::/a\n0::/b\n', '1:memory:/a\n'):
            with self.subTest(text=text), patch.object(Path, 'read_text', return_value=text):
                with self.assertRaises(ValueError):
                    runner.cgroup_membership('self')

    def test_missing_case_cache_is_not_reported_as_runner_cleanup(self):
        root = Path(self.tmp.name) / 'missing-cache-artifacts'
        record = {}
        def run(args, timeout, environment=None):
            Path(environment['TIDEPOOL_COMPILE_CACHE_DIR']).rmdir()
            return completed_process(args, 101,
                'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', '')
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::failure', False,
                5, record, artifact_root=root)
        self.assertFalse(passed)
        self.assertTrue(root.is_dir())
        self.assertEqual(record['compile_cache_disposition'], 'missing')

    def test_failure_and_timeout_preserve_preexecution_case_evidence(self):
        for timed_out in (False, True):
            with self.subTest(timed_out=timed_out):
                root = Path(self.tmp.name) / ('timeout-artifacts' if timed_out else 'failure-artifacts')
                self.binary.write_text('#!' + sys.executable + '\n' +
                    'import os, pathlib, time\n' +
                    'root = pathlib.Path(os.environ["TIDEPOOL_TEST_ARTIFACT_ROOT"])\n' +
                    'assert os.environ["TIDEPOOL_TEST_DIAGNOSTIC_SCOPE"] == "1"\n' +
                    'cache = pathlib.Path(os.environ["TIDEPOOL_COMPILE_CACHE_DIR"])\n' +
                    '(cache / "candidate").write_text("retained failed input")\n' +
                    '(root / "completed-compile.txt").write_text("retained before execution")\n' +
                    ('time.sleep(30)\n' if timed_out else
                     'print("test result: FAILED. 0 passed; 1 failed; 0 ignored;")\nraise SystemExit(101)\n'))
                self.binary.chmod(0o700)
                record = {}
                passed, _, _ = self.run_case(str(self.binary), 'suite::runtime_failure',
                    False, 0.5 if timed_out else 10, record, artifact_root=root)
                self.assertFalse(passed)
                self.assertTrue((root / 'case.json').is_file())
                self.assertEqual((root / 'completed-compile.txt').read_text(), 'retained before execution')
                self.assertEqual((root / 'compile-cache/candidate').read_text(), 'retained failed input')
                self.assertEqual(record['compile_cache_disposition'], 'retained')
                self.assertEqual(record['status'], 'timeout' if timed_out else 'finished')
                self.assertEqual(record['executed_test_count'], None if timed_out else 1)
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                self.assertEqual(record['hosted_cleanup_status'], 'not_observed')
                self.assertNotIn('cleanup_confirmed', record)

    def test_transaction_capture_failures_retain_passing_scratch_with_or_without_record(self):
        controls = {
            'artifact capture issue': {'phase': 'compiler_completed', 'files': [],
                                       'issues': ['source grew beyond diagnostic bound']},
            'issue array corrupt': {'phase': 'compiler_completed', 'files': [], 'issues': 'lost'},
            'file array corrupt': {'phase': 'compiler_completed', 'files': None, 'issues': []},
            'incomplete phase': {'phase': 'compiler_started', 'files': [], 'issues': []},
            'invalid json': '{',
            'missing marker': None,
        }
        for index, (label, report) in enumerate(controls.items()):
            for returned_record in (False, True):
                with self.subTest(label=label, returned_record=returned_record):
                    root = Path(self.tmp.name) / f'capture-{index}-{returned_record}'
                    record = {} if returned_record else None
                    def run(args, timeout, environment=None):
                        transaction = root / 'compiler-transactions/one'
                        transaction.mkdir(parents=True)
                        # The producer issues a request marker before writing
                        # transaction.json; absence after issuance is a failure.
                        (transaction / 'compiler-request.bin').write_bytes(b'issued request')
                        if report is not None:
                            (transaction / 'transaction.json').write_text(
                                report if isinstance(report, str) else json.dumps(report))
                        return completed_process(args, 0,
                            'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                    with patch.object(runner, 'execute', side_effect=run):
                        passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                            10, record, artifact_root=root)
                    self.assertTrue(passed)
                    self.assertTrue(root.exists())
                    if returned_record:
                        self.assertFalse(record['diagnostic_evidence_complete'])
                        self.assertTrue(record['diagnostic_summaries']['issues'])
                        self.assertNotIn('artifacts_removed_after_success', record)
                        self.assertTrue(record['artifacts_retained_after_success'])
                        self.assertEqual(record['artifact_disposition'], 'retained')

    def test_artifact_disposition_matches_observed_outcomes_across_operation_combinations(self):
        # Independently classify filesystem disposition after each run. Reusing
        # the outcome record must not carry a previous case's retention claim.
        record = {}
        for index, (libtest_passes, cleanup, complete, diagnostic, retain) in enumerate(
                itertools.product((False, True), repeat=5)):
            with self.subTest(libtest_passes=libtest_passes, cleanup=cleanup,
                              complete=complete, diagnostic=diagnostic, retain=retain):
                root = Path(self.tmp.name) / f'disposition-{index}'
                result = completed_process([], 0 if libtest_passes else 101,
                    'test result: ok. 1 passed; 0 failed; 0 ignored;\n' if libtest_passes else
                    'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', '')
                result.cleanup_confirmed = cleanup
                with patch.object(runner, 'execute', return_value=result), \
                     patch.object(runner, 'case_artifact_evidence',
                                  return_value=(cleanup, False, complete, '')), \
                     patch.dict(os.environ):
                    if diagnostic:
                        os.environ['TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS'] = '1'
                    else:
                        os.environ.pop('TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS', None)
                    passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root, retain_artifacts=retain)
                passed, _ = runner.retain_case_result(Path(self.tmp.name) / 'results',
                    'suite::works', passed, '', '', record)
                expected_pass = libtest_passes and cleanup
                expected_retained = not (expected_pass and complete and not diagnostic and not retain)
                self.assertEqual(passed, expected_pass)
                self.assertEqual(root.is_dir(), expected_retained)
                self.assertEqual(record['artifact_disposition'], 'retained' if expected_retained else 'removed')
                self.assertEqual(record.get('artifacts_retained_after_success', False),
                                 expected_retained and expected_pass)
                self.assertEqual(record.get('artifacts_retained_after_failure', False),
                                 expected_retained and not expected_pass)
                self.assertEqual(record.get('artifacts_removed_after_success', False), not expected_retained)

    def test_missing_artifact_root_never_claims_retention(self):
        root = Path(self.tmp.name) / 'missing-artifacts'
        def run(args, timeout, environment=None):
            import shutil
            shutil.rmtree(root)
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root, retain_artifacts=True)
        self.assertTrue(passed)
        self.assertEqual(record['artifact_disposition'], 'missing')
        self.assertNotIn('artifacts_retained_after_success', record)

    def test_scratch_without_capture_markers_has_no_transaction_report_obligation(self):
        root = Path(self.tmp.name) / 'unstarted-scratch'
        directory = root / 'compiler-transactions/scratch'
        directory.mkdir(parents=True)
        # Real pre-admission/cached scratch retains these inputs without ever
        # calling CompilerDiagnosticCapture.start.
        (directory / 'turn.txt').write_text('pure ()')
        (directory / 'template-0.hs').write_text('module Main where')
        (directory / 'module-candidates.cbor').write_bytes(b'candidate inputs')
        summary = runner.diagnostic_summaries(root)
        self.assertEqual(summary['transaction_count'], 0)
        self.assertEqual(summary['scratch_without_capture_marker_count'], 1)
        self.assertEqual(summary['issues'], [])
        self.assertNotIn('physical_compiler_timing', summary)

    def test_partial_capture_markers_require_the_issued_transaction_report(self):
        for marker in ('compiler-request.bin', 'compiler-cwd.bin', 'transaction.json.pending',
                       'compiler.stderr', 'consumed-sources.json'):
            with self.subTest(marker=marker):
                root = Path(self.tmp.name) / marker
                directory = root / 'compiler-transactions/issued'
                directory.mkdir(parents=True)
                (directory / marker).write_bytes(b'partial issued diagnostic')
                summary = runner.diagnostic_summaries(root)
                self.assertEqual(summary['transaction_count'], 1)
                self.assertEqual(summary['scratch_without_capture_marker_count'], 0)
                self.assertTrue(summary['issues'])

    def test_transaction_discovery_and_capture_retention_are_bounded_separately(self):
        root = Path(self.tmp.name) / 'bounded-transactions'
        for index in range(5):
            directory = root / f'compiler-transactions/{index}'
            directory.mkdir(parents=True)
            (directory / 'transaction.json').write_text(json.dumps({
                'phase': 'compiler_completed', 'files': [], 'issues': []}))
        with patch.object(runner, 'TRANSACTION_CAPTURE_LIMIT', 2):
            summary = runner.diagnostic_summaries(root)
        self.assertEqual(summary['transaction_count'], 5)
        self.assertEqual(len(summary['transactions']), 2)
        self.assertTrue(summary['transactions_truncated'])
        self.assertTrue(summary['transaction_discovery_complete'])
        with patch.object(runner, 'TRANSACTION_DIRECTORY_LIMIT', 3):
            summary = runner.diagnostic_summaries(root)
        self.assertEqual(summary['transaction_count'], 3)
        self.assertFalse(summary['transaction_discovery_complete'])
        self.assertTrue(summary['issues'])

    def test_transaction_capture_issue_summary_preserves_total_and_truncation(self):
        root = Path(self.tmp.name) / 'capture-issues'
        transaction = root / 'compiler-transactions/one'
        transaction.mkdir(parents=True)
        (transaction / 'transaction.json').write_text(json.dumps({
            'phase': 'compiler_completed', 'files': [], 'issues': ['x' * 3000] * 12}))
        summary = runner.diagnostic_summaries(root)
        self.assertTrue(summary['issues'])
        transaction = summary['transactions'][0]
        self.assertEqual(transaction['issue_count'], 12)
        self.assertTrue(transaction['issues_truncated'])
        self.assertEqual(len(transaction['issues']), 8)
        self.assertEqual(len(transaction['issues'][0]), 2048)

    def write_transaction_capture(self, root, name, phase, **changes):
        directory = root / 'compiler-transactions' / name
        directory.mkdir(parents=True)
        report = {'phase': phase, 'files': [], 'issues': [], 'primary_error': None,
                  'submission': 'observed' if phase == 'compiler_completed' else 'not_attempted',
                  'compiler_process_success': True if phase == 'compiler_completed' else None}
        report.update(changes)
        (directory / 'transaction.json').write_text(json.dumps(report))
        (directory / 'compiler-request.bin').write_bytes(b'fixed request with relocated output path')
        (directory / 'compiler-cwd.bin').write_bytes(b'/captured/working/directory')
        return directory

    def test_transaction_capture_requires_case_daemon_evidence_only_for_owned_mode(self):
        for mode, observed in itertools.product(('direct', 'owned-resident'), (False, True)):
            with self.subTest(compiler=('owned-rooted' if mode == 'owned-resident' else 'portable'), compiler_directory_observed=observed):
                root = Path(self.tmp.name) / f'case-daemon-{mode}-{observed}'
                self.write_transaction_capture(root, 'completed', 'compiler_completed')
                if observed:
                    (root / 'compiler').mkdir()
                record = {'compiler_cleanup_status': 'not_observed'}
                cleanup, _, complete, _ = runner.case_artifact_evidence(root, mode, record)
                summary = record['diagnostic_summaries']
                self.assertEqual(summary['transaction_count'], 1)
                self.assertEqual(summary['issues'], [])
                requires_daemon = mode == 'owned-resident' or observed
                self.assertEqual(len(summary['owned_compiler_roots']), int(requires_daemon))
                self.assertEqual(complete, not requires_daemon)
                self.assertEqual(cleanup, mode == 'direct')
                if requires_daemon:
                    daemon = summary['owned_compiler_roots'][0]
                    self.assertEqual(daemon['role'], 'case_compiler')
                    self.assertEqual(daemon['physical_compiler_timing']['data_status'], 'trace_absent')
                    self.assertFalse(daemon['physical_compiler_timing']['complete'])
                else:
                    self.assertNotIn('physical_compiler_timing', summary)

    def test_relocated_preparation_associates_with_complete_execution_without_relabeling(self):
        for success in (True, False):
            with self.subTest(compiler_process_success=success):
                root = Path(self.tmp.name) / f'relocated-{success}'
                preparation = self.write_transaction_capture(root, 'input', 'prepared')
                execution = self.write_transaction_capture(root, 'output', 'compiler_completed',
                                                           compiler_process_success=success)
                summary = runner.diagnostic_summaries(root, 'owned-resident')
                self.assertEqual(summary['issues'], [])
                rows = {row['path']: row for row in summary['transactions']}
                prepared = rows[str(preparation / 'transaction.json')]
                self.assertEqual(prepared['phase'], 'prepared')
                self.assertEqual(prepared['submission'], 'not_attempted')
                self.assertIsNone(prepared['compiler_process_success'])
                self.assertEqual(prepared['associated_completed_capture'], str(execution / 'transaction.json'))
                self.assertEqual(rows[str(execution / 'transaction.json')]['compiler_process_success'], success)
                self.assertEqual(summary['physical_compiler_timing']['physical_request_count'], 0)
                self.assertEqual(summary['physical_compiler_timing']['data_status'], 'trace_absent')
                self.assertFalse(summary['physical_compiler_timing']['complete'])

    def test_prepared_capture_requires_unique_complete_same_case_request_and_cwd(self):
        variants = ('absent', 'request', 'cwd', 'another_case', 'duplicate_preparation',
                    'duplicate_execution', 'started', 'preparing', 'refused', 'wrong_submission',
                    'missing_outcome', 'primary_error', 'capture_issue', 'pending', 'missing_input',
                    'symlink', 'nonregular', 'empty_request', 'empty_cwd')
        for variant in variants:
            with self.subTest(variant=variant):
                root = Path(self.tmp.name) / f'uncorrelated-{variant}'
                phase = {'preparing': 'preparing', 'refused': 'preparation_refused'}.get(variant, 'prepared')
                preparation = self.write_transaction_capture(root, 'input', phase)
                if variant != 'absent':
                    execution = self.write_transaction_capture(
                        root / 'different-case' if variant == 'another_case' else root,
                        'output', 'compiler_started' if variant == 'started' else 'compiler_completed',
                        **({'submission': 'not_observed'} if variant == 'wrong_submission' else
                           {'compiler_process_success': None} if variant == 'missing_outcome' else
                           {'primary_error': 'failed capture'} if variant == 'primary_error' else
                           {'issues': ['capture omitted bytes']} if variant == 'capture_issue' else {}))
                    if variant in ('request', 'cwd'):
                        (execution / f'compiler-{variant}.bin').write_bytes(b'different content')
                    elif variant in ('empty_request', 'empty_cwd'):
                        name = variant.removeprefix('empty_')
                        for directory in (preparation, execution):
                            (directory / f'compiler-{name}.bin').write_bytes(b'')
                    elif variant == 'duplicate_preparation':
                        self.write_transaction_capture(root, 'another-input', 'prepared')
                    elif variant == 'duplicate_execution':
                        self.write_transaction_capture(root, 'another-output', 'compiler_completed')
                    elif variant == 'pending':
                        (execution / 'transaction.json.pending').write_text('{}')
                    elif variant in ('missing_input', 'symlink', 'nonregular'):
                        path = execution / 'compiler-request.bin'
                        path.unlink()
                        if variant == 'symlink':
                            path.symlink_to(preparation / 'compiler-request.bin')
                        elif variant == 'nonregular':
                            path.mkdir()
                summary = runner.diagnostic_summaries(root)
                self.assertTrue(summary['issues'])
                self.assertFalse(any('associated_completed_capture' in row for row in summary['transactions']))

    def test_preparation_association_refuses_incomplete_discovery_and_oversized_inputs(self):
        for limit in ('TRANSACTION_CAPTURE_LIMIT', 'TRANSACTION_DIRECTORY_LIMIT', 'TRANSACTION_REQUEST_BYTE_LIMIT'):
            with self.subTest(limit=limit):
                root = Path(self.tmp.name) / limit
                self.write_transaction_capture(root, 'input', 'prepared')
                self.write_transaction_capture(root, 'output', 'compiler_completed')
                with patch.object(runner, limit, 1):
                    summary = runner.diagnostic_summaries(root)
                self.assertTrue(summary['issues'] or summary['transactions_truncated'])
                self.assertFalse(any('associated_completed_capture' in row for row in summary['transactions']))

    def test_unrelated_capture_issue_does_not_suppress_unique_preparation_association(self):
        for defect in ('oversized_manifest', 'malformed_manifest', 'capture_issue', 'pending', 'started'):
            with self.subTest(defect=defect):
                root = Path(self.tmp.name) / defect
                preparation = self.write_transaction_capture(root, 'input', 'prepared')
                execution = self.write_transaction_capture(root, 'output', 'compiler_completed')
                unrelated = self.write_transaction_capture(
                    root, 'unrelated', 'compiler_started' if defect == 'started' else 'compiler_completed',
                    **({'issues': ['unrelated artifact omitted']} if defect == 'capture_issue' else {}))
                (unrelated / 'compiler-request.bin').write_bytes(b'another compiler request')
                if defect == 'oversized_manifest':
                    report = json.loads((unrelated / 'transaction.json').read_text())
                    report['files'] = [{'original_path': 'x' * 400, 'retained_path': 'x' * 400}] * 1500
                    (unrelated / 'transaction.json').write_text(json.dumps(report))
                elif defect == 'malformed_manifest':
                    (unrelated / 'transaction.json').write_text('{')
                elif defect == 'pending':
                    (unrelated / 'transaction.json.pending').write_text('{}')
                summary = runner.diagnostic_summaries(root)
                rows = {row['path']: row for row in summary['transactions']}
                self.assertEqual(rows[str(preparation / 'transaction.json')]['associated_completed_capture'],
                                 str(execution / 'transaction.json'))
                self.assertTrue(any(str(unrelated / 'transaction.json') in issue for issue in summary['issues']))
                self.assertFalse(any('capture is not completed' in issue and
                                     str(preparation / 'transaction.json') in issue for issue in summary['issues']))
                _, _, complete, _ = runner.case_artifact_evidence(
                    root, 'direct', {'compiler_cleanup_status': 'not_observed'})
                self.assertFalse(complete, 'independent diagnostic omissions must remain incomplete')

    def test_unparsed_same_request_capture_prevents_unique_preparation_association(self):
        for defect in ('oversized_manifest', 'malformed_manifest'):
            with self.subTest(defect=defect):
                root = Path(self.tmp.name) / defect
                self.write_transaction_capture(root, 'input', 'prepared')
                self.write_transaction_capture(root, 'output', 'compiler_completed')
                omitted = self.write_transaction_capture(root, 'omitted', 'compiler_completed')
                if defect == 'oversized_manifest':
                    report = json.loads((omitted / 'transaction.json').read_text())
                    report['files'] = [{'original_path': 'x' * 400, 'retained_path': 'x' * 400}] * 1500
                    (omitted / 'transaction.json').write_text(json.dumps(report))
                else:
                    (omitted / 'transaction.json').write_text('{')
                summary = runner.diagnostic_summaries(root)
                self.assertTrue(summary['issues'])
                self.assertFalse(any('associated_completed_capture' in row for row in summary['transactions']))

    def test_unrelated_unknown_input_identity_prevents_preparation_association(self):
        for defect in ('missing', 'empty', 'symlink', 'nonregular', 'changed'):
            with self.subTest(defect=defect):
                root = Path(self.tmp.name) / defect
                preparation = self.write_transaction_capture(root, 'input', 'prepared')
                self.write_transaction_capture(root, 'output', 'compiler_completed')
                unrelated = self.write_transaction_capture(root, 'unrelated', 'compiler_completed')
                path = unrelated / 'compiler-request.bin'
                path.write_bytes(b'another compiler request')
                if defect == 'missing':
                    path.unlink()
                elif defect == 'empty':
                    path.write_bytes(b'')
                elif defect == 'symlink':
                    path.unlink()
                    path.symlink_to(preparation / 'compiler-request.bin')
                elif defect == 'nonregular':
                    path.unlink()
                    path.mkdir()
                original_identity = runner.transaction_input_identity
                def identity(candidate):
                    if defect == 'changed' and candidate == path:
                        raise ValueError('transaction input changed during observation')
                    return original_identity(candidate)
                with patch.object(runner, 'transaction_input_identity', side_effect=identity):
                    summary = runner.diagnostic_summaries(root)
                self.assertTrue(summary['issues'])
                self.assertFalse(any('associated_completed_capture' in row for row in summary['transactions']))

    def test_exception_paths_capture_hosted_cleanup_and_keep_process_fact_separate(self):
        for index, error in enumerate((subprocess.TimeoutExpired([], 1),
                                      runner.RunnerInterrupted(signal.SIGTERM), OSError('spawn failed'))):
            with self.subTest(exception=type(error).__name__):
                root = Path(self.tmp.name) / f'exception-cleanup-{index}'
                record = {}
                error.cleanup_confirmed = True
                def run(args, timeout, environment=None):
                    campaign = root / 'hosted-campaign-1'
                    campaign.mkdir()
                    (campaign / 'hosted-outcome.json').write_text(json.dumps({
                        'scenario': {'status': 'failed'}, 'cleanup': {'status': 'unknown'}}))
                    raise error
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root)
                self.assertFalse(passed)
                self.assertTrue(root.exists())
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                self.assertEqual(record['hosted_cleanup_status'], 'unknown')
                self.assertEqual(record['compiler_cleanup_status'], 'not_observed')
                self.assertIn('cleanup remains unknown', errors)
                self.assertNotIn('cleanup_confirmed', record)

    def test_missing_or_corrupt_hosted_cleanup_never_becomes_process_cleanup(self):
        for index, report in enumerate((None, '{', {'cleanup': {'status': []}})):
            with self.subTest(report=report):
                root = Path(self.tmp.name) / f'corrupt-hosted-{index}'
                record = {}
                def run(args, timeout, environment=None):
                    campaign = root / 'hosted-campaign-1'
                    campaign.mkdir()
                    if report is not None:
                        (campaign / 'hosted-outcome.json').write_text(
                            report if isinstance(report, str) else json.dumps(report))
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root)
                self.assertFalse(passed)
                self.assertTrue(root.exists())
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                self.assertEqual(record['hosted_cleanup_status'], 'unknown')

    def test_failed_process_creation_and_prelaunch_interruption_are_not_teardown_receipts(self):
        with patch.object(runner.subprocess, 'Popen', side_effect=OSError('creation refused')):
            record = {}
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record)
        self.assertFalse(passed)
        self.assertEqual(record['process_cleanup_status'], 'not_started')
        self.assertEqual(record['hosted_cleanup_status'], 'not_observed')
        self.assertEqual(record['compiler_cleanup_status'], 'not_observed')
        with patch.object(runner, 'INTERRUPT_SIGNAL', signal.SIGTERM), \
             patch.object(runner.subprocess, 'Popen') as launch:
            record = {}
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record)
        self.assertFalse(passed)
        launch.assert_not_called()
        self.assertEqual(record['process_cleanup_status'], 'not_started')

    def test_corrupt_owned_compiler_cleanup_cannot_certify_evidence(self):
        root = Path(self.tmp.name) / 'corrupt-compiler-cleanup'
        record = {}
        def run(args, timeout, environment=None):
            compiler = root / 'compiler'
            compiler.mkdir()
            (compiler / 'owned-compiler-outcome.json').write_text(json.dumps({'cleanup': {'status': []}}))
            (compiler / 'lifecycle.json').write_text('{}')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertFalse(passed)
        self.assertTrue(root.exists())
        self.assertFalse(record['diagnostic_evidence_complete'])
        self.assertEqual(record['process_cleanup_status'], 'confirmed')
        self.assertEqual(record['compiler_cleanup_status'], 'unknown')

    def test_nested_owned_compiler_receipts_gate_cleanup_independently_of_timing(self):
        for status in ('confirmed', 'unconfirmed'):
            with self.subTest(status=status):
                root = Path(self.tmp.name) / f'nested-owner-{status}'
                record = {}
                def run(args, timeout, environment=None):
                    compiler = root / 'owned-compiler-control-1/compiler'
                    compiler.mkdir(parents=True)
                    write_owned_service_report(compiler, complete=status == 'confirmed')
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root)
                self.assertEqual(passed, status == 'confirmed')
                self.assertTrue(root.exists(), 'missing timing retains diagnostics even after confirmed cleanup')
                self.assertEqual(record['compiler_cleanup_status'], 'confirmed' if status == 'confirmed' else 'unconfirmed')
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                self.assertEqual(record['executed_test_count'], 1)
                if status != 'confirmed':
                    self.assertIn('owned compiler cleanup remains unconfirmed', errors)

    def test_owned_lifecycle_with_missing_or_dangling_outcome_retains_unknown_cleanup(self):
        for nested in (False, True):
            for marker in ('lifecycle', 'dangling_outcome', 'dangling_lifecycle'):
                with self.subTest(nested=nested, marker=marker):
                    root = Path(self.tmp.name) / f'missing-owned-outcome-{nested}-{marker}'
                    record = {}
                    def run(args, timeout, environment=None):
                        compiler = root / ('owned-compiler-control-1/compiler' if nested else 'compiler')
                        compiler.mkdir(parents=True)
                        if marker == 'dangling_lifecycle':
                            (compiler / 'lifecycle.json').symlink_to(compiler / 'absent.json')
                        else:
                            (compiler / 'lifecycle.json').write_text('{}')
                        if marker == 'dangling_outcome':
                            (compiler / 'owned-compiler-outcome.json').symlink_to(compiler / 'absent.json')
                        return completed_process(args, 0,
                            'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                    with patch.object(runner, 'execute', side_effect=run):
                        passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                            10, record, artifact_root=root)
                    self.assertFalse(passed)
                    self.assertTrue(root.exists())
                    self.assertEqual(record['executed_test_count'], 1)
                    self.assertEqual(record['process_cleanup_status'], 'confirmed')
                    self.assertEqual(record['compiler_cleanup_status'], 'unknown')
                    self.assertIn('owned compiler cleanup remains unknown', errors)

    def test_compiler_cleanup_discovery_bounds_and_unsafe_paths_are_not_confirmed_subsets(self):
        def confirmed_owner(path):
            path.mkdir(parents=True)
            write_owned_service_report(path)
        for kind in ('complete', 'root_limit', 'control_limit', 'child_limit',
                     'unsafe_control', 'unsafe_child', 'unsafe_compiler_root', 'unsafe_compiler_file'):
            with self.subTest(kind=kind):
                root = Path(self.tmp.name) / f'owner-discovery-{kind}'
                record = {}
                def run(args, timeout, environment=None):
                    if kind in ('complete', 'root_limit'):
                        for index in range(8 if kind == 'complete' else 9):
                            confirmed_owner(root / f'owned-compiler-control-{index}/compiler')
                    elif kind == 'control_limit':
                        confirmed_owner(root / 'owned-compiler-control-0/compiler')
                        for index in range(1, 65):
                            (root / f'owned-compiler-control-{index}').mkdir()
                    elif kind == 'child_limit':
                        control = root / 'owned-compiler-control-0'
                        confirmed_owner(control / 'compiler')
                        for index in range(32):
                            (control / f'empty-{index}').mkdir()
                    elif kind == 'unsafe_compiler_file':
                        (root / 'compiler').write_text('not an owner directory')
                    else:
                        foreign = Path(self.tmp.name) / f'foreign-{kind}'
                        confirmed_owner(foreign / 'compiler')
                        if kind == 'unsafe_control':
                            (root / 'owned-compiler-control-link').symlink_to(foreign, target_is_directory=True)
                        elif kind == 'unsafe_child':
                            control = root / 'owned-compiler-control-0'
                            control.mkdir()
                            (control / 'compiler').symlink_to(foreign / 'compiler', target_is_directory=True)
                        else:
                            (root / 'compiler').symlink_to(foreign / 'compiler', target_is_directory=True)
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root)
                self.assertEqual(passed, kind == 'complete')
                self.assertTrue(root.exists())
                self.assertEqual(record['executed_test_count'], 1)
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                self.assertEqual(record['compiler_cleanup_observation_complete'], kind == 'complete')
                self.assertEqual(record['compiler_cleanup_status'], 'confirmed' if kind == 'complete' else 'unknown')
                discovery = record['diagnostic_summaries']['owned_compiler_discovery']
                self.assertEqual(discovery['complete'], kind == 'complete')
                if kind == 'complete':
                    self.assertEqual(len(record['diagnostic_summaries']['owned_compiler_roots']), 8)
                    self.assertFalse(record['diagnostic_evidence_complete'], 'timing absence is independent')
                else:
                    self.assertIn('unsafe_compiler_root' if kind == 'unsafe_compiler_file' else kind,
                                  [issue['kind'] for issue in discovery['issues']])
                    self.assertIn('owned compiler cleanup observation is incomplete', errors)

    def test_invalid_utf8_native_output_keeps_counts_and_cleanup_evidence(self):
        root = Path(self.tmp.name) / 'invalid-output'
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import json, os, pathlib\n' +
            'campaign = pathlib.Path(os.environ["TIDEPOOL_TEST_ARTIFACT_ROOT"]) / "hosted-campaign-1"\n' +
            'campaign.mkdir()\n' +
            '(campaign / "hosted-outcome.json").write_text(json.dumps({"cleanup": {"status": "unknown"}}))\n' +
            'os.write(1, b"\\xff\\ntest result: ok. 1 passed; 0 failed; 0 ignored;\\n")\n' +
            'os.write(2, b"\\xfe\\n")\n')
        self.binary.chmod(0o700)
        record = {}
        passed, stdout, stderr = self.run_case(str(self.binary), 'suite::works', False,
            10, record, artifact_root=root)
        self.assertFalse(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['process_cleanup_status'], 'confirmed')
        self.assertEqual(record['hosted_cleanup_status'], 'unknown')
        self.assertIn('\ufffd', stdout)
        self.assertIn('\ufffd', stderr)

    def test_unexpected_observation_error_settles_artifacts_without_hiding_interrupts(self):
        root = Path(self.tmp.name) / 'unexpected-observation'
        record = {}
        with patch.object(runner, 'execute', side_effect=ValueError('observation failed')):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertFalse(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['status'], 'runner_failed')
        self.assertEqual(record['process_cleanup_status'], 'unknown')
        self.assertIsNone(record['process_execution_count'])
        for error in (KeyboardInterrupt(), SystemExit(1)):
            with self.subTest(exception=type(error).__name__), \
                 patch.object(runner, 'execute', side_effect=error):
                with self.assertRaises(type(error)):
                    self.run_case(str(self.binary), 'suite::works', False, 10, {})

    def test_case_environment_isolated_and_success_removes_diagnostics(self):
        root = Path(self.tmp.name) / 'successful-artifacts'
        ambient = os.environ.get('TIDEPOOL_TEST_ARTIFACT_ROOT')
        def run(args, timeout, environment=None):
            self.assertEqual(environment['TIDEPOOL_TEST_ARTIFACT_ROOT'], str(root))
            self.assertEqual(environment['TIDEPOOL_TEST_DIAGNOSTIC_SCOPE'], '1')
            self.assertEqual(os.environ.get('TIDEPOOL_TEST_ARTIFACT_ROOT'), ambient)
            (root / 'completed-compile.txt').write_text('diagnostics')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertTrue(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['disposal']['status'], 'pending')
        passed, _ = runner.retain_case_result(Path(self.tmp.name) / 'results',
            'suite::works', passed, '', '', record)
        self.assertTrue(passed)
        self.assertFalse(root.exists())
        self.assertTrue(record['artifacts_removed_after_success'])

    def test_claimed_output_root_matches_owned_compiler_and_cleanup(self):
        root = Path(self.tmp.name).resolve()
        actual = root / 'actual'
        (actual / 'child').mkdir(parents=True)
        (root / 'alias').symlink_to(actual / 'child', target_is_directory=True)
        resources = self.owned_service_resources()
        requirement = self.requirement('owned-rooted', resources=resources)
        name = 'suite::works'
        key = hashlib.sha256(name.encode()).hexdigest()

        def execute(args, timeout, environment=None):
            if discovered := self.discover(args):
                return discovered
            compiler = Path(args[2])
            compiler.mkdir()
            write_owned_service_report(compiler.resolve(strict=True))
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        for origin in ('ordinary', 'parent'):
            with self.subTest(origin=origin), patch.dict(os.environ, resources):
                parent = actual / 'child' if origin == 'ordinary' else root / 'alias'
                requested = parent / '..' / origin
                expected = actual / origin
                if origin == 'ordinary':
                    result, _, errors = self.invoke([
                        '--exact', name, '--expected-count', '1', '--output-dir', str(requested),
                        *self.contract_arguments(default=requirement),
                        *[word for key_name in resources for word in ('--resource-env', key_name)]],
                        execute)
                else:
                    stderr = io.StringIO()
                    with patch.object(runner, 'execute', side_effect=execute), \
                         contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(stderr):
                        result = runner.parent_issued_case(str(self.binary), name, requirement, requested)
                    errors = stderr.getvalue()
                record = json.loads((expected / f'{key}.json').read_text())['execution']
                artifacts = expected / key / 'artifacts'
                self.assertEqual(record['command'][2], str(artifacts / 'compiler'))
                self.assertEqual(record['artifact_custody']['path'], str(artifacts))
                self.assertEqual(record['compiler_cleanup_status'], 'confirmed')
                self.assertEqual(result, 0, errors)

    def test_claim_refuses_leaf_symlinks_and_reusing_existing_output(self):
        root = Path(self.tmp.name)
        directory = root / 'results'
        directory.mkdir()
        link = root / 'link'
        link.symlink_to(directory, target_is_directory=True)
        with self.assertRaises(OSError) as refused:
            runner.claim_output_directory(link)
        self.assertEqual(refused.exception.errno, errno.ELOOP)
        self.assertEqual(list(directory.iterdir()), [])

        claimed = runner.claim_output_directory(Path(os.path.relpath(directory)))
        self.assertEqual(claimed, directory.resolve(strict=True))
        (claimed / 'result').write_text('earlier result')
        with self.assertRaises(FileExistsError):
            runner.claim_output_directory(directory)
        self.assertEqual((claimed / 'result').read_text(), 'earlier result')

    def test_claim_refuses_a_different_directory_during_resolution(self):
        directory = Path(self.tmp.name) / 'results'
        original = directory.with_name('original')
        resolve = Path.resolve

        def replace(path, *, strict):
            path.rename(original)
            path.mkdir()
            return resolve(path, strict=strict)

        with patch.object(Path, 'resolve', replace), self.assertRaises(OSError) as refused:
            runner.claim_output_directory(directory)
        self.assertEqual(refused.exception.errno, errno.ESTALE)
        self.assertEqual(list(directory.iterdir()), [])
        self.assertEqual(list(original.iterdir()), [])

    def test_concurrent_empty_root_observations_admit_only_one_runner(self):
        root = Path(self.tmp.name) / 'contended-results'
        root.mkdir()
        observed = threading.Barrier(2)
        iterdir = Path.iterdir

        def simultaneous_empty_observation(path):
            entries = list(iterdir(path))
            self.assertEqual(path, root)
            self.assertEqual(entries, [])
            observed.wait(timeout=2)
            return iter(entries)

        def claim():
            try:
                runner.claim_output_directory(root)
                return True
            except FileExistsError:
                return False

        with patch.object(Path, 'iterdir', simultaneous_empty_observation), \
             runner.concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(lambda _: claim(), range(2)))
        self.assertEqual(sorted(outcomes), [False, True])

    def test_retain_artifacts_option_controls_passing_case_cleanup(self):
        self.binary.write_text(
            '#!' + sys.executable + '\n'
            'import os, pathlib, sys\n'
            'args = sys.argv[1:]\n'
            'if "--list" in args:\n'
            '    print("suite::works: test\\nsuite::ignored: test" if "--ignored" not in args else "suite::ignored: test")\n'
            'elif "--exact" in args:\n'
            '    root = pathlib.Path(os.environ["TIDEPOOL_TEST_ARTIFACT_ROOT"])\n'
            '    (root / "host.jsonl").write_text("{\\\"phase\\\":\\\"retained\\\"}\\n")\n'
            '    print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n'
        )
        self.binary.chmod(0o700)

        for retain in (False, True):
            with self.subTest(retain=retain):
                output_dir = Path(self.tmp.name) / f'counted-retain-{retain}'
                arguments = [
                    str(self.binary), '--exact', 'suite::works', '--expected-count', '1',
                    '--output-dir', str(output_dir),
                ]
                if retain:
                    arguments.append('--retain-artifacts')
                output = io.StringIO()
                errors = io.StringIO()
                with patch.dict(os.environ):
                    os.environ.pop('TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS', None)
                    with contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
                        result = self.run_main(arguments)

                key = hashlib.sha256(b'suite::works').hexdigest()
                artifact_root = output_dir / key / 'artifacts'
                case_record = json.loads((output_dir / f'{key}.json').read_text())
                self.assertEqual(result, 0, errors.getvalue())
                self.assertIn('Isolated libtest: 1 passed; 0 failed;', output.getvalue())
                self.assertEqual(artifact_root.exists(), retain)
                if retain:
                    self.assertTrue(case_record['execution']['artifacts_retained_after_success'])
                    self.assertNotIn('artifacts_removed_after_success', case_record['execution'])
                else:
                    self.assertTrue(case_record['execution']['artifacts_removed_after_success'])
                    self.assertNotIn('artifacts_retained_after_success', case_record['execution'])

    def test_retain_artifacts_option_requires_output_directory(self):
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors), self.assertRaises(SystemExit) as raised:
            self.parse_arguments([str(self.binary), '--retain-artifacts'])

        self.assertEqual(raised.exception.code, 2)
        self.assertIn('--retain-artifacts requires --output-dir', errors.getvalue())

    def test_owned_compiler_receives_case_root_without_changing_libtest_selection(self):
        root = Path(self.tmp.name) / 'resident-artifacts'
        frontend = Path(self.tmp.name) / 'declared-frontend'
        frontend.write_text('declared compiler frontend')
        def run(args, timeout, environment=None):
            self.assertEqual(args, [str(frontend), '--owned-daemon-run',
                str(root / 'compiler'), '--', str(self.binary), '--exact', 'suite::works', '--nocapture'])
            self.assertEqual(environment['TIDEPOOL_TEST_ARTIFACT_ROOT'], str(root))
            (root / 'compiler').mkdir()
            write_owned_service_report(root / 'compiler')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(frontend), 'TIDEPOOL_TEST_COMPILER_ROTATE_AFTER': '7'}), \
             patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, artifact_root=root, compiler='owned-rooted')
        self.assertTrue(passed)

    def test_owned_service_report_requires_matching_action_and_independent_retirement(self):
        frontend = Path(self.tmp.name) / 'report-frontend'
        frontend.write_text('declared compiler frontend')
        for kind in ('valid', 'incomplete', 'different_action', 'action_not_started',
                     'crossed_owner', 'symlink', 'truncated', 'legacy_pair'):
            with self.subTest(kind=kind):
                root = Path(self.tmp.name) / ('owned-report-' + kind)
                record = {}
                def run(args, timeout, environment=None):
                    compiler = root / 'compiler'
                    compiler.mkdir(mode=0o700)
                    report = owned_service_report(compiler, complete=kind != 'incomplete')
                    if kind == 'different_action':
                        report['action'].update(exit_code=17, success=False)
                    elif kind == 'action_not_started':
                        report['action'].update(status='not_started', exit_code=None, success=None)
                    elif kind == 'crossed_owner':
                        report['owner_directory'] = str(compiler.parent / 'another-owner')
                    marker = compiler / 'owned-service.json'
                    if kind == 'legacy_pair':
                        (compiler / 'owned-compiler-outcome.json').write_text(
                            json.dumps({'schema': 1, 'cleanup': {'status': 'confirmed'}}))
                        (compiler / 'lifecycle.json').write_text(
                            json.dumps({'schema': 1, 'cleanup_confirmed': True}))
                    elif kind == 'symlink':
                        target = compiler / 'other-report.json'
                        target.write_text(json.dumps(report))
                        target.chmod(0o600)
                        marker.symlink_to(target)
                    else:
                        marker.write_text('{partial' if kind == 'truncated' else json.dumps(report))
                        marker.chmod(0o600)
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(frontend)}), \
                     patch.object(runner, 'execute', side_effect=run):
                    passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root, compiler='owned-rooted')
                self.assertEqual(passed, kind == 'valid')
                self.assertTrue(root.exists())
                self.assertEqual(record['executed_test_count'], 1)
                self.assertEqual(record['process_cleanup_status'], 'confirmed')
                if kind in ('different_action', 'action_not_started'):
                    self.assertFalse(record['owned_service_action_consistent'])
                    self.assertEqual(record['compiler_cleanup_status'], 'confirmed')
                elif kind == 'incomplete':
                    self.assertEqual(record['compiler_cleanup_status'], 'unconfirmed')
                elif kind != 'valid':
                    self.assertEqual(record['compiler_cleanup_status'], 'unknown')
                if not passed:
                    self.assertFalse(record['acceptance_before_disposal'])
                    self.assertEqual(record['disposal']['status'], 'not_requested')

    def test_exported_report_consumers_require_their_declared_sibling_codec(self):
        owner = Path(self.tmp.name) / 'service-owner'
        owner.mkdir(mode=0o700)
        write_owned_service_report(owner)
        for source in (SCRIPT, SCRIPT.parent.parent / 'package/qualification.py'):
            with self.subTest(entrypoint=source.name):
                exported = Path(self.tmp.name) / source.stem
                exported.mkdir()
                entrypoint = exported / source.name
                shutil.copy2(source, entrypoint)
                if source == SCRIPT:
                    shutil.copy2(SCRIPT.with_name('execution-contract.py'), exported / 'execution-contract.py')
                codec = exported / 'owned_service_report.py'
                shutil.copy2(SCRIPT.parent.parent / 'package/owned_service_report.py', codec)
                spec = importlib.util.spec_from_file_location('exported_report_consumer', entrypoint)
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                self.assertTrue(module.read_owned_service_report(owner)['complete'])
                codec.unlink()
                if source == SCRIPT:
                    module._OWNED_SERVICE_READER = None
                with self.assertRaises(FileNotFoundError):
                    module.read_owned_service_report(owner)

    def test_mixed_harness_selects_only_its_declared_mode_manifest(self):
        resources = self.owned_service_resources()
        resources['TIDEPOOL_COMPILER_DEPLOYMENT'] = str(self.binary)
        rooted = Path(self.tmp.name) / 'rooted-deployment.json'
        rooted.write_text('independently declared rooted manifest')
        resources['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT'] = str(rooted)
        for mode in ('direct', 'owned-resident'):
            root = Path(self.tmp.name) / ('mixed-' + mode)
            expected = str(rooted) if mode == 'owned-resident' else resources['TIDEPOOL_COMPILER_DEPLOYMENT']
            def execute(args, timeout, environment=None):
                self.assertEqual(environment['TIDEPOOL_COMPILER_DEPLOYMENT'], expected)
                self.assertEqual('--owned-daemon-run' in args, mode == 'owned-resident')
                if mode == 'owned-resident':
                    (root / 'compiler').mkdir()
                    write_owned_service_report(root / 'compiler')
                return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
            with self.subTest(mode=mode), patch.dict(os.environ, resources, clear=True), \
                 patch.object(runner, 'execute', side_effect=execute):
                runner.resolve_resource_environment(tuple(resources))
                passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                    10, artifact_root=root, compiler=('owned-rooted' if mode == 'owned-resident' else 'portable'), declared_resources=tuple(resources))
            self.assertTrue(passed)

    def test_missing_mixed_service_manifest_cannot_fall_back_to_direct_manifest(self):
        resources = self.owned_service_resources()
        resources['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT'] = str(Path(self.tmp.name) / 'absent-manifest')
        with patch.dict(os.environ, resources), patch.object(runner, 'run_one') as execute:
            result, _, errors = self.invoke([
                '--exact', 'suite::works', '--expected-count', '1',
                *self.contract_arguments(default=self.requirement('owned-rooted', resources=resources)),
                *[word for name in resources for word in ('--resource-env', name)]],
                lambda argv, *args, **kwargs: self.discover(argv))
        self.assertEqual(result, 1)
        self.assertIn('TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT', errors)
        execute.assert_not_called()

    def test_owned_compiler_allowances_forward_without_changing_child_or_worker_count(self):
        frontend = Path(self.tmp.name) / 'allowance-frontend'
        frontend.write_text('declared compiler frontend')
        for width in (2, 8, 16):
            root = Path(self.tmp.name) / f'allowance-{width}'
            record = {}
            def run(args, timeout, environment=None):
                self.assertEqual(args, [str(frontend), '--owned-daemon-run', str(root / 'compiler'),
                    '--foreground-jobs', str(width), '--preparation-jobs', str(width + 1),
                    '--', str(self.binary), '--exact', 'suite::works', '--nocapture'])
                case = json.loads((root / 'case.json').read_text())
                self.assertEqual(case['compiler_allowances'], record['compiler_allowances'])
                (root / 'compiler').mkdir()
                write_owned_service_report(root / 'compiler')
                return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
            with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(frontend)}), \
                 patch.object(runner, 'execute', side_effect=run):
                passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record,
                    artifact_root=root, compiler='owned-rooted', foreground_jobs=width, preparation_jobs=width + 1)
            self.assertTrue(passed)
            self.assertEqual(record['compiler_allowances'], {'requested_foreground_jobs': width,
                'requested_preparation_jobs': width + 1, 'worker_processes': 1})

    def test_owned_compiler_two_workers_forward_to_production_frontend(self):
        root = Path(self.tmp.name) / 'two-worker-artifacts'
        record = {}
        frontend = Path(self.tmp.name) / 'two-worker-frontend'
        frontend.write_text('declared compiler frontend')
        def run(args, timeout, environment=None):
            self.assertEqual(args[3:5], ['--workers', '2'])
            self.assertEqual(args[-5:], ['--', str(self.binary), '--exact', 'suite::works', '--nocapture'])
            (root / 'compiler').mkdir()
            write_owned_service_report(root / 'compiler')
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(frontend)}), \
             patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record,
                artifact_root=root, compiler='owned-rooted', compiler_workers=2,
                foreground_jobs=2, preparation_jobs=16)
        self.assertTrue(passed)
        self.assertEqual(record['compiler_allowances'], {'requested_foreground_jobs': 2,
            'requested_preparation_jobs': 16, 'worker_processes': 2})

    def test_shared_compiler_lanes_forward_to_owner_independently_of_workers(self):
        resources = self.owned_service_resources()
        contract = self.contract_arguments(default=self.requirement('owned-rooted', resources=resources))

        def run(args, timeout, environment=None):
            if discovered := self.discover(args):
                return discovered
            self.assertEqual(args[1], '--owned-daemon-run')
            launches.append(args[3:args.index('--')])
            owner = Path(args[2])
            owner.mkdir()
            write_owned_service_report(owner)
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        for workers, options, expected in (
            (1, [], ['--lanes', '4']),
            (2, ['--compiler-workers', '2'], ['--workers', '2', '--lanes', '4']),
        ):
            with self.subTest(workers=workers), patch.dict(os.environ, resources):
                root = Path(self.tmp.name) / f'shared-compiler-{workers}'
                launches = []
                result, _, errors = self.invoke([
                    '--exact', 'suite::works', '--expected-count', '1', '--output-dir', str(root),
                    '--compiler-lanes', '4', *options, *contract,
                    *[word for name in resources for word in ('--resource-env', name)]], run)
                self.assertEqual(result, 0, errors)
                self.assertEqual(launches, [expected])
                report, = root.glob('*.json')
                allowances = json.loads(report.read_text())['execution']['compiler_allowances']
                self.assertEqual(allowances['worker_processes'], workers)
                self.assertEqual(allowances['requested_lanes_per_worker'], 4)
        with self.assertRaises(ValueError):
            self.run_case(str(self.binary), 'suite::works', False, 10, compiler_lanes=2)
        with self.assertRaises(ValueError):
            self.run_case(str(self.binary), 'suite::works', False, 10, compiler='owned-rooted',
                          compiler_lanes=2, artifact_root=Path(self.tmp.name) / 'gc', trace_profile='full',
                          retain_artifacts=True, transaction_gc_diagnostic=True)

    def test_cold_worker_family_requires_distinct_owned_processes_for_physical_jobs(self):
        for label, worker_pids, daemon_pid, passed in (
            ('cold', [91, 92], 73, True),
            ('shared', [91, 91], 73, False),
            ('missing', [], 73, False),
            ('single', [91], 73, False),
            ('foreign', [91, 92], 74, False),
        ):
            with self.subTest(label=label):
                root = Path(self.tmp.name) / label
                def run(args, timeout, environment=None):
                    self.assertEqual(args[3:5], ['--rotate-after', '1'])
                    compiler = root / 'compiler'
                    compiler.mkdir()
                    write_owned_service_report(compiler)
                    rows = []
                    for admission, pid in enumerate(worker_pids, start=1):
                        identity = {'daemon_epoch': '02' * 32, 'admission_id': admission}
                        rows.append({'fields': {**identity, 'message': 'compiler job dequeued',
                            'phase': 'compiler_queue', 'queue_ms': 0, 'daemon_pid': daemon_pid,
                            'worker_slot': admission - 1, 'worker_pid': pid}})
                        rows.append({'fields': {**identity, 'execution_layer': 'physical',
                            'physical_execution': f'physical-{admission}'}})
                    (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
                    return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

                record = {}
                with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(self.binary)}), \
                     patch.object(runner, 'execute', side_effect=run):
                    outcome, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record,
                        artifact_root=root, compiler='owned-rooted',
                        family_env={'TIDEPOOL_TEST_COMPILER_ROTATE_AFTER': '1'})
                self.assertEqual(outcome, passed)
                self.assertEqual(record['cold_workers_confirmed'], passed)

    def test_worker_topology_refuses_invalid_counts_and_direct_requirement_before_start(self):
        for value in (0, -1, True):
            with self.subTest(value=value), patch.object(runner, 'execute') as execute:
                with self.assertRaises(ValueError):
                    self.run_case(str(self.binary), 'suite::works', False, 10,
                                  compiler='owned-rooted', compiler_workers=value)
                execute.assert_not_called()
        with self.assertRaises(ValueError):
            self.run_case(str(self.binary), 'suite::works', False, 10, compiler_workers=2)
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--compiler-workers', '0'])

    def test_compiler_allowance_parser_validates_values_independent_of_case_requirement(self):
        for flag in ('--foreground-jobs', '--preparation-jobs', '--compiler-lanes'):
            for value in ('0', '-1', 'invalid', str(1 << 32), str(1 << 64)):
                with self.subTest(flag=flag, value=value), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                    self.parse_arguments([str(self.binary), flag, value])
            options = self.parse_arguments([str(self.binary), flag, '16', '--jobs', '3'])
            self.assertEqual(options.jobs, 3)
            self.assertEqual(getattr(options, flag[2:].replace('-', '_')), 16)
            options = self.parse_arguments([str(self.binary), flag, str((1 << 32) - 1)])
            self.assertEqual(getattr(options, flag[2:].replace('-', '_')), (1 << 32) - 1)

    def test_trace_profile_reaches_child_and_is_recorded(self):
        root = Path(self.tmp.name) / 'minimal-trace-case'
        observed = {}

        def run(args, timeout, environment=None):
            observed.update(environment or {})
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, {},
                artifact_root=root, retain_artifacts=True, trace_profile='minimal')
        self.assertTrue(passed)
        self.assertEqual(observed['TIDEPOOL_TEST_TRACE_PROFILE'], 'minimal')
        self.assertEqual(observed['TIDEPOOL_TIMING'], '0')
        self.assertEqual(observed['TIDEPOOL_TIMING_SUMMARY'], '1')
        case = json.loads((root / 'case.json').read_text())
        self.assertEqual(case['trace_profile'], 'minimal')

    def test_full_timing_and_retained_case_survive_disabled_compiler_diagnostics(self):
        for mode in ('capture', 'off'):
            with self.subTest(mode=mode):
                root = Path(self.tmp.name) / ('capture-mode-' + mode)
                observed = {}
                record = {}

                def run(args, timeout, environment=None):
                    observed.update(environment or {})
                    return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

                with patch.dict(os.environ, {'TIDEPOOL_TEST_DIAGNOSTIC_SCOPE': '0',
                                             'TIDEPOOL_TEST_COMPILER_DIAGNOSTICS': 'ambient-invalid'}), \
                     patch.object(runner, 'execute', side_effect=run):
                    result = self.run_case(str(self.binary), 'suite::works', False, 10, record,
                        artifact_root=root, retain_artifacts=True, trace_profile='full',
                        compiler_diagnostics=mode)
                self.assertTrue(result[0])
                self.assertEqual(observed['TIDEPOOL_TEST_DIAGNOSTIC_SCOPE'], '1')
                self.assertEqual(observed['TIDEPOOL_TEST_COMPILER_DIAGNOSTICS'], mode)
                self.assertEqual(observed['TIDEPOOL_TEST_TRACE_PROFILE'], 'full')
                self.assertEqual(observed['TIDEPOOL_TIMING'], '1')
                self.assertEqual(observed['TIDEPOOL_TIMING_SUMMARY'], '1')
                self.assertEqual(observed['TIDEPOOL_TEST_ARTIFACT_ROOT'], str(root))
                self.assertEqual(record['compiler_diagnostics'], mode)
                self.assertEqual(json.loads((root / 'case.json').read_text())['compiler_diagnostics'], mode)

    def test_transaction_gc_diagnostic_requires_owned_retained_full_and_observed_collection(self):
        key = 'TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC'
        with self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--transaction-gc-diagnostic'])
        with patch.object(runner, 'execute') as execute:
            for compiler, profile in [('none', 'full'), ('owned-rooted', 'minimal')]:
                with self.assertRaisesRegex(ValueError, 'transaction GC'):
                    self.run_case(str(self.binary), 'suite::works', False, 10,
                        compiler=compiler, artifact_root=Path(self.tmp.name) / 'invalid',
                        trace_profile=profile, retain_artifacts=True, transaction_gc_diagnostic=True)
            execute.assert_not_called()
        for label, enabled, ordinal, passed in [('control', False, None, True),
                                                ('paired', True, 1, True),
                                                ('crossed', True, 2, False),
                                                ('missing', True, None, False)]:
            root = Path(self.tmp.name) / label
            record = {}
            def run(args, timeout, environment=None):
                self.assertEqual(environment.get(key), '1' if enabled else None)
                compiler = root / 'compiler'
                compiler.mkdir()
                write_owned_service_report(compiler)
                if ordinal:
                    fields = {'message': 'compiler worker RSS after transaction GC diagnostic',
                              'worker_pid': 72, 'transaction_ordinal': ordinal, 'boundary': 'orderly_end',
                              'worker_rss_mb': 200}
                    (compiler / 'compiler.jsonl').write_text(json.dumps({'fields': fields}) + '\n')
                    (compiler / 'daemon.stderr.log').write_text(
                        'tidepool-transaction-gc-v1 worker_pid=72 transaction_ordinal=1 boundary=orderly_end '
                        'rts=enabled gc=forced_major major_gcs_before=2 major_gcs_after=3 gc_wall_ns=456\n')
                return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
            with self.subTest(label=label), patch.dict(os.environ, {key:'1'}), \
                 patch.object(runner, 'execute', side_effect=run):
                result = self.run_case(str(self.binary), 'suite::works', False, 10, record, compiler='owned-rooted',
                    artifact_root=root, retain_artifacts=True, trace_profile='full',
                    transaction_gc_diagnostic=enabled)
                self.assertEqual(result[0], passed, result[2])
                self.assertEqual(record['transaction_gc_diagnostic'], enabled)
                self.assertEqual(json.loads((root / 'case.json').read_text())['transaction_gc_diagnostic'], enabled)
                if label == 'paired':
                    self.assertEqual(record['transaction_gc']['observed_transactions'], 1)
                    self.assertEqual(record['transaction_gc']['gc_wall_ns'], 456)
        self.assertIn(key, runner.DELEGATED_ENVIRONMENT)

    def test_compiler_diagnostic_capture_refusals_precede_execution(self):
        with patch.object(runner, 'execute') as execute:
            for mode in ('invalid', 'off'):
                with self.subTest(mode=mode), self.assertRaises(ValueError):
                    self.run_case(str(self.binary), 'suite::works', False, 10,
                                   compiler_diagnostics=mode)
            execute.assert_not_called()
        with self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--compiler-diagnostics', 'off'])
        with self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--compiler-diagnostics', 'invalid'])
        default = self.parse_arguments([str(self.binary)])
        self.assertEqual(default.compiler_diagnostics, 'capture')
        options = self.parse_arguments([str(self.binary), '--trace-profile', 'full',
            '--retain-artifacts', '--output-dir', str(Path(self.tmp.name) / 'pair'),
            '--compiler-diagnostics', 'off'])
        self.assertEqual(options.trace_profile, 'full')
        self.assertEqual(options.compiler_diagnostics, 'off')

    def test_trace_scan_retains_applied_profile_boot_and_generation_counts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            compiler = root / 'compiler'
            compiler.mkdir()
            rows = [
                {'fields': {'message': 'compiler trace profile applied', 'profile': 'minimal',
                            'raw_detail': 'off', 'filter_contract': 1, 'process_id': 42,
                            'writer': str(compiler / 'compiler.jsonl')}},
                {'fields': {'message': 'compiler daemon ready', 'daemon_pid': 42}},
                {'fields': {'message': 'compiler timing', 'line': 'tidepool-compile-summary modules=1'}},
                {'fields': {'message': 'compiler timing', 'line': 'tidepool-count forbidden=1'}},
            ]
            (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
            capture = runner.diagnostic_summaries(root)['trace_capture']
            self.assertTrue(capture['complete'])
            self.assertEqual(capture['applied_profiles'], [rows[0]['fields']])
            self.assertEqual(capture['compiler_boots'], [rows[1]['fields']])
            self.assertEqual(capture['summary_lines'], 1)
            self.assertEqual(capture['raw_detail_lines'], 1)

    def test_retained_default_resolves_summary_before_launch_and_receipt(self):
        for timing, expected in (("0", "minimal"), ("1", "full")):
            with self.subTest(timing=timing), tempfile.TemporaryDirectory() as directory:
                root = Path(directory) / "artifacts"
                observed = {}
                def execute(args, timeout, environment=None):
                    observed.update(environment or {})
                    return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                with patch.dict(os.environ, {'TIDEPOOL_TIMING': timing}), \
                     patch.object(runner, 'execute', side_effect=execute):
                    os.environ.pop('TIDEPOOL_TEST_TRACE_PROFILE', None)
                    result = self.run_case(str(self.binary), 'suite::works', False, 10, {},
                        artifact_root=root, retain_artifacts=True)
                self.assertTrue(result[0])
                self.assertEqual(observed['TIDEPOOL_TEST_TRACE_PROFILE'], expected)
                self.assertEqual(observed['TIDEPOOL_TIMING'], timing)
                self.assertEqual(observed['TIDEPOOL_TIMING_SUMMARY'], '1')
                self.assertEqual(json.loads((root / 'case.json').read_text())['trace_profile'], expected)

    def test_summary_capture_keeps_existing_artifact_retention_choice(self):
        with tempfile.TemporaryDirectory() as directory:
            options = self.parse_arguments([str(self.binary), '--trace-profile', 'minimal',
                                         '--output-dir', directory])
            self.assertFalse(options.retain_artifacts)
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.parse_arguments([str(self.binary), '--trace-profile', 'full', '--output-dir', directory])

    def test_trace_profile_parser_requires_retained_case_artifacts(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--trace-profile', 'minimal'])
        options = self.parse_arguments([str(self.binary), '--trace-profile', 'full',
            '--output-dir', self.tmp.name, '--retain-artifacts'])
        self.assertEqual(options.trace_profile, 'full')

    def test_compiler_allowance_domain_refuses_before_root_identity_or_launch(self):
        for flag in ('foreground_jobs', 'preparation_jobs'):
            root = Path(self.tmp.name) / flag
            with self.subTest(flag=flag), patch.object(runner, 'capture_launch_inputs') as identity, \
                 patch.object(runner, 'execute') as execute, self.assertRaisesRegex(ValueError, 'positive u32'):
                self.run_case(str(self.binary), 'suite::works', False, 10, {},
                    artifact_root=root, compiler='owned-rooted', **{flag: 1 << 32})
            self.assertFalse(root.exists())
            identity.assert_not_called()
            execute.assert_not_called()

    def test_compiler_grant_summary_preserves_capacity_caps_and_missing_evidence(self):
        requested = {'requested_foreground_jobs': 16, 'requested_preparation_jobs': 8}
        rows = [{'daemon_epoch': 'epoch-a', 'admission_id': i + 1, 'queue_ms': 0,
                 'row': {'fields': {'compiler_workload': workload, 'compiler_jobs': jobs,
                                    'compiler_capabilities': capabilities}}}
                for i, (workload, jobs, capabilities) in enumerate(
                    [('foreground', 4, 4), ('foreground', 16, 12), ('preparation', 8, 6)])]
        summary = runner.compiler_job_grants({'records': rows, 'complete': True}, requested)
        self.assertTrue(summary['complete'])
        self.assertEqual(summary['observed_jobs'], [4, 8, 16])
        self.assertEqual([row['below_requested_maximum'] for row in summary['admissions']], [True, False, False])
        self.assertEqual([row['requested_jobs'] for row in summary['admissions']], [16, 16, 8])
        for key, values in (('compiler_jobs', [None, 0, True, '16']),
                            ('compiler_capabilities', [None, 0, False, '8']),
                            ('compiler_workload', [None, 'Foreground', 'typo'])):
            for value in values:
                with self.subTest(key=key, value=value):
                    altered = json.loads(json.dumps(rows))
                    altered[0]['row']['fields'][key] = value
                    invalid = runner.compiler_job_grants({'records': altered, 'complete': True}, requested)
                    self.assertFalse(invalid['complete'])
                    self.assertEqual(invalid['invalid_grant_count'], 1)
                    self.assertIsNone(invalid['admissions'][0]['below_requested_maximum'])
        self.assertFalse(runner.compiler_job_grants({'records': rows, 'complete': False}, requested)['complete'])
        self.assertFalse(runner.compiler_job_grants({}, requested)['complete'])

    def test_launch_hashes_capture_actual_binary_and_compiler_files_before_execution(self):
        frontend, worker = [Path(self.tmp.name) / name for name in ('frontend', 'worker')]
        frontend.write_bytes(b'frontend at launch')
        worker.write_bytes(b'worker at launch')
        record = {}
        def run(args, timeout, environment=None):
            captured = record['launch_inputs']
            self.assertEqual(captured['executable']['sha256'], hashlib.sha256(self.binary.read_bytes()).hexdigest())
            self.assertEqual(captured['resources']['TIDEPOOL_EXTRACT']['sha256'], hashlib.sha256(frontend.read_bytes()).hexdigest())
            self.assertEqual(captured['resources']['TIDEPOOL_EXTRACT_WORKER']['sha256'], hashlib.sha256(worker.read_bytes()).hexdigest())
            # A later relink cannot replace the already captured launch identity.
            self.binary.write_bytes(b'new link after launch')
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        launch_hash = hashlib.sha256(self.binary.read_bytes()).hexdigest()
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': str(frontend), 'TIDEPOOL_EXTRACT_WORKER': str(worker)}), \
             patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record,
                compiler='portable', declared_resources=('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER'))
        self.assertTrue(passed)
        self.assertEqual(record['launch_inputs']['executable']['sha256'], launch_hash)
        self.assertTrue(record['launch_inputs']['resource_hashes_complete'])

    def test_launch_input_disappearance_or_replacement_refuses_execution(self):
        digest = runner.hashlib.file_digest
        for replacement in (False, True):
            with self.subTest(replacement=replacement):
                self.binary.write_bytes(b'before launch')
                record = {}
                def change(stream, algorithm):
                    result = digest(stream, algorithm)
                    self.binary.unlink()
                    if replacement:
                        self.binary.write_bytes(b'replaced before launch')
                    return result
                with patch.object(runner.hashlib, 'file_digest', side_effect=change), \
                     patch.object(runner, 'execute') as execute:
                    passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record)
                self.assertFalse(passed)
                execute.assert_not_called()
                self.assertEqual(record['status'], 'launch_identity_failed')
                self.assertEqual(record['launch_inputs']['status'], 'UNKNOWN')
                self.assertEqual(record['process_execution_count'], 0)

    def test_missing_declared_file_refuses_and_directory_resource_is_explicitly_unknown(self):
        directory = Path(self.tmp.name) / 'resources'
        directory.mkdir()
        record = {}
        with patch.dict(os.environ, {'DECLARED': str(directory)}), patch.object(runner, 'execute',
                return_value=completed_process([], 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, record, declared_resources=('DECLARED',))
        self.assertTrue(passed)
        self.assertEqual(record['launch_inputs']['resources']['DECLARED']['status'], 'UNKNOWN')
        self.assertFalse(record['launch_inputs']['resource_hashes_complete'])
        with patch.dict(os.environ, {'DECLARED': str(directory / 'missing')}), patch.object(runner, 'execute') as execute:
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, {}, declared_resources=('DECLARED',))
        self.assertFalse(passed)
        execute.assert_not_called()

    def test_binary_change_during_compiler_hash_capture_is_refused(self):
        worker = Path(self.tmp.name) / 'worker'
        worker.write_bytes(b'worker')
        digest = runner.hashlib.file_digest
        def change(stream, algorithm):
            result = digest(stream, algorithm)
            if Path(stream.name) == worker:
                self.binary.write_bytes(b'changed while hashing worker')
            return result
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT_WORKER': str(worker)}), \
             patch.object(runner.hashlib, 'file_digest', side_effect=change), patch.object(runner, 'execute') as execute:
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False, 10, {},
                compiler='portable', declared_resources=('TIDEPOOL_EXTRACT_WORKER',))
        self.assertFalse(passed)
        execute.assert_not_called()

    def test_passing_diagnostic_startup_retains_marked_campaign_evidence(self):
        root = Path(self.tmp.name) / 'diagnostic-startup'
        startup = {'policy': {'mode': 'diagnostic', 'seconds': 600},
                   'elapsed_ms': 310000, 'over_baseline_budget': True,
                   'outcome': {'status': 'ready'}}
        def run(args, timeout, environment=None):
            self.assertEqual(environment['TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS'], '600')
            campaign = root / 'hosted-campaign-1'
            campaign.mkdir()
            (campaign / 'hosted-outcome.json').write_text(json.dumps({
                'schema': 2, 'startup': startup,
                'scenario': {'status': 'passed'}, 'cleanup': {'status': 'confirmed'}}))
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.dict(os.environ, {'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS': '600'}), \
             patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                                         900, record, artifact_root=root)
        self.assertTrue(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['startup_diagnostic_seconds'], '600')
        self.assertEqual(record['cleanup_reports'][0]['startup'], startup)
        self.assertNotIn('artifacts_removed_after_success', record)

    def test_passing_libtest_with_unknown_campaign_cleanup_keeps_evidence(self):
        root = Path(self.tmp.name) / 'unconfirmed-artifacts'
        def run(args, timeout, environment=None):
            campaign = root / 'hosted-campaign-1'
            campaign.mkdir()
            (campaign / 'hosted-outcome.json').write_text(json.dumps({
                'scenario': {'status': 'passed'}, 'cleanup': {'status': 'unknown'}}))
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertFalse(passed)
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['exit_code'], 0)
        self.assertTrue(root.exists())
        self.assertIn('cleanup remains unknown', errors)

    def test_startup_non_admission_is_distinct_from_host_or_process_cleanup(self):
        valid = {
            'schema': 2,
            'startup': {'policy': {'mode': 'standard'}},
            'scenario': {'status': 'failed', 'phase': 'startup'},
            'cleanup': {'status': 'not_started', 'domain': 'host_runtime',
                        'owner_admission': 'not_admitted', 'executor_joined': True},
        }
        controls = [
            ('observed refusal', {}, True, 0, True),
            ('admitted host', {'owner_admission': 'admitted'}, True, 0, False),
            ('executor not joined', {'executor_joined': False}, True, 0, False),
            ('executor evidence not boolean', {'executor_joined': 1}, True, 0, False),
            ('foreign domain', {'domain': 'compiler'}, True, 0, False),
            ('unknown teardown', {'status': 'unknown'}, True, 0, False),
            ('process cleanup unknown', {}, False, 0, False),
            ('test failed', {}, True, 101, False),
        ]
        for index, (label, changes, process_cleanup, exit_code, expected) in enumerate(controls):
            with self.subTest(label=label):
                root = Path(self.tmp.name) / f'refusal-{index}'
                outcome = json.loads(json.dumps(valid))
                outcome['cleanup'].update(changes)
                def run(args, timeout, environment=None):
                    campaign = root / 'hosted-campaign-1'
                    campaign.mkdir()
                    (campaign / 'hosted-outcome.json').write_text(json.dumps(outcome))
                    result = completed_process(args, exit_code,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                    result.cleanup_confirmed = process_cleanup
                    return result
                record = {}
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, _ = self.run_case(str(self.binary), 'suite::refusal', False,
                        10, record, artifact_root=root)
                self.assertEqual(passed, expected)
                self.assertTrue(root.exists())
                self.assertEqual(record['process_cleanup_status'],
                                 'confirmed' if process_cleanup else 'unconfirmed')
                self.assertEqual(record['hosted_cleanup_status'],
                    'not_started' if record['cleanup_reports'][0]['host_runtime_not_started'] else
                    'unknown' if changes.get('status') == 'unknown' else 'unconfirmed')
                self.assertNotIn('artifacts_removed_after_success', record)
                self.assertEqual(record['cleanup_reports'][0]['status'], outcome['cleanup']['status'])

    def test_host_runtime_non_admission_requires_integer_schema_version(self):
        for index, schema in enumerate((True, 1.0)):
            with self.subTest(schema=schema, type=type(schema).__name__):
                root = Path(self.tmp.name) / f'invalid-schema-{index}'
                def run(args, timeout, environment=None):
                    campaign = root / 'hosted-campaign-1'
                    campaign.mkdir()
                    (campaign / 'hosted-outcome.json').write_text(json.dumps({
                        'schema': schema,
                        'scenario': {'status': 'failed', 'phase': 'startup'},
                        'cleanup': {'status': 'not_started', 'domain': 'host_runtime',
                                    'owner_admission': 'not_admitted', 'executor_joined': True},
                    }))
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                record = {}
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, errors = self.run_case(str(self.binary), 'suite::refusal',
                        False, 10, record, artifact_root=root)
                self.assertFalse(passed)
                self.assertFalse(record['cleanup_reports'][0]['host_runtime_not_started'])
                self.assertIn('cleanup remains not_started', errors)
                self.assertTrue(root.exists())

    def test_standard_property_campaign_controls_cross_delegation_explicitly(self):
        campaign = {
            'PROPTEST_CASES': '4000', 'PROPTEST_RNG_SEED': '781231',
            'PROPTEST_RNG_ALGORITHM': 'cc', 'PROPTEST_MAX_SHRINK_ITERS': '32',
            'PROPTEST_MAX_LOCAL_REJECTS': '64', 'PROPTEST_MAX_GLOBAL_REJECTS': '64',
            'PROPTEST_MAX_FLAT_MAP_REGENS': '64', 'PROPTEST_MAX_SHRINK_TIME': '100',
            'PROPTEST_MAX_DEFAULT_SIZE_RANGE': '64', 'PROPTEST_FORK': 'true',
            'PROPTEST_TIMEOUT': '1000', 'PROPTEST_VERBOSE': '1',
            'PROPTEST_DISABLE_FAILURE_PERSISTENCE': '1',
        }
        unrelated = {'PROPTEST_PRIVATE_TOKEN': 'private', 'OPENAI_API_KEY': 'private'}
        command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {},
            environment={**campaign, **unrelated})
        for name, value in campaign.items():
            self.assertIn(f'--setenv={name}={value}', command)
        for name in unrelated:
            self.assertFalse(any(word.startswith(f'--setenv={name}=') for word in command))

    def test_declared_resource_paths_cross_delegation_without_exporting_ambient_state(self):
        with patch.dict(os.environ, {'TIDEPOOL_HASKELL_ACTORS_DIR': '/declared/actors',
                                     'DECLARED_FIXTURE': '/declared/fixture',
                                     'UNDECLARED_FIXTURE': '/ambient/fixture'}):
            command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {},
                declared_resources=('TIDEPOOL_HASKELL_ACTORS_DIR', 'DECLARED_FIXTURE'))
        self.assertIn('--setenv=TIDEPOOL_HASKELL_ACTORS_DIR=/declared/actors', command)
        self.assertIn('--setenv=DECLARED_FIXTURE=/declared/fixture', command)
        self.assertFalse(any('UNDECLARED_FIXTURE' in word for word in command))

    def test_frozen_offline_compilers_cross_delegation_from_selected_environment(self):
        selected = {'EXOMONAD_OFFLINE_RUSTC': '/nix/store/selected-rust/bin/rustc',
                    'EXOMONAD_OFFLINE_CC': '/nix/store/selected-cc/bin/cc'}
        with patch.dict(os.environ, {'EXOMONAD_OFFLINE_RUSTC': '/ambient/rustc'}):
            command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {}, environment=selected)
        for name, value in selected.items():
            self.assertIn(f'--setenv={name}={value}', command)
        self.assertFalse(any('/ambient/rustc' in word for word in command))

    def test_selected_offline_nix_policy_crosses_delegation_against_online_ambient(self):
        with patch.dict(os.environ, {'EXOMONAD_NIX_OFFLINE': '0'}):
            command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {},
                environment={'EXOMONAD_NIX_OFFLINE': '1'})
        self.assertIn('--setenv=EXOMONAD_NIX_OFFLINE=1', command)
        self.assertNotIn('--setenv=EXOMONAD_NIX_OFFLINE=0', command)

    def test_structured_logging_crosses_delegation_explicitly(self):
        command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {},
            environment={'TIDEPOOL_LOG': 'trace',
                         'UNDECLARED_TRACE': '1'})
        self.assertIn('--setenv=TIDEPOOL_LOG=trace', command)
        self.assertFalse(any('UNDECLARED_TRACE' in word for word in command))

    def test_success_retains_physical_timing_and_outcome_before_scratch_deletion(self):
        root = Path(self.tmp.name) / 'timing-artifacts'
        def run(args, timeout, environment=None):
            compiler = root / 'compiler'
            compiler.mkdir()
            write_owned_service_report(compiler)
            rows = [
                {'fields': {'execution_layer': 'transaction_wrapper', 'elapsed_ms': 10}},
                {'fields': {'execution_layer': 'physical', 'physical_execution': '73:1', 'elapsed_ms': 9}},
            ]
            (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertTrue(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['disposal']['status'], 'pending')
        passed, _ = runner.retain_case_result(Path(self.tmp.name) / 'results',
            'suite::works', passed, '', '', record)
        self.assertTrue(passed)
        self.assertFalse(root.exists())
        summary = record['diagnostic_summaries']
        self.assertEqual(summary['owned_service']['daemon_pid'], 73)
        timing = summary['physical_compiler_timing']
        self.assertTrue(timing['complete'])
        self.assertEqual(timing['physical_record_count'], 1)
        self.assertEqual(timing['records'][0]['fields']['physical_execution'], '73:1')

    def test_full_trace_streaming_crosses_old_byte_cap_with_bounded_samples(self):
        root = Path(self.tmp.name) / 'large-trace'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        padding = json.dumps({'fields': {'padding': 'x' * (64 << 10)}}).encode() + b'\n'
        physical = json.dumps({'fields': {'execution_layer': 'physical',
                                         'physical_execution': 'after-old-cap'}}).encode() + b'\n'
        trace = compiler / 'compiler.jsonl'
        with trace.open('wb') as stream:
            for _ in range(513):
                stream.write(padding)
            stream.write(physical * 600)
        summary = runner.diagnostic_summaries(root)
        scan, timing = summary['compiler_trace_scan'], summary['physical_compiler_timing']
        self.assertTrue(scan['complete'])
        self.assertEqual(scan['malformed_lines'], 0)
        self.assertEqual(scan['examined_bytes'], trace.stat().st_size)
        self.assertEqual(scan['sha256'], hashlib.sha256(trace.read_bytes()).hexdigest())
        self.assertEqual(timing['physical_record_count'], 600)
        self.assertEqual(timing['physical_request_count'], 1)
        self.assertTrue(timing['aggregate_complete'])
        self.assertTrue(timing['records_truncated'])
        self.assertFalse(timing['complete'], 'aggregate completeness does not upgrade sampled evidence')
        self.assertLessEqual(len(timing['records']), runner.TRACE_RECORD_LIMIT)
        self.assertLessEqual(len(json.dumps(timing['records'])), 2 * runner.TRACE_RECORD_BYTE_LIMIT)

    def test_trace_limits_and_partial_tail_are_not_malformed_json(self):
        physical = json.dumps({'fields': {'execution_layer': 'physical',
                                         'physical_execution': 'request'}}).encode() + b'\n'
        controls = {
            'oversized-valid': (json.dumps({'padding': 'x' * 200}).encode() + b'\n', 0, 1, 0),
            'oversized-malformed': (b'{' + b'x' * 200 + b'\n', 0, 1, 0),
            'malformed': (b'{invalid}\n', 1, 0, 0),
            'partial-tail': (b'{"fields":', 0, 0, 1),
        }
        for name, (line, malformed, oversized, incomplete) in controls.items():
            with self.subTest(name=name):
                root = Path(self.tmp.name) / name
                compiler = root / 'compiler'
                compiler.mkdir(parents=True)
                # A later valid row proves oversized lines are drained fully.
                (compiler / 'compiler.jsonl').write_bytes(
                    physical + line + (b'' if incomplete else physical))
                with patch.object(runner, 'TRACE_LINE_LIMIT', 128):
                    summary = runner.diagnostic_summaries(root)
                scan = summary['compiler_trace_scan']
                self.assertEqual(scan['malformed_lines'], malformed)
                self.assertEqual(scan['oversized_lines'], oversized)
                self.assertEqual(scan['incomplete_lines'], incomplete)
                self.assertFalse(scan['complete'])
                self.assertEqual(summary['physical_compiler_timing']['physical_record_count'],
                                 1 if incomplete else 2)
                self.assertFalse(summary['physical_compiler_timing']['aggregate_complete'])

    def test_trace_growth_keeps_snapshot_finite_and_marks_scan_incomplete(self):
        trace = Path(self.tmp.name) / 'growing.jsonl'
        row = b'{"fields": {"message": "first"}}\n'
        trace.write_bytes(row * 2)
        scan = {}
        rows = runner.compiler_trace_rows(trace, scan)
        first = next(rows)
        with trace.open('ab') as stream:
            stream.write(row)
        self.assertEqual(len([first, *rows]), 2)
        self.assertEqual(scan['examined_bytes'], len(row) * 2)
        self.assertTrue(scan['changed_during_scan'])
        self.assertFalse(scan['complete'])
        self.assertEqual(scan['malformed_lines'], 0)
        self.assertEqual(scan['sha256'], hashlib.sha256(row * 2).hexdigest())

    def test_identity_and_queue_bounds_make_aggregation_explicitly_incomplete(self):
        root = Path(self.tmp.name) / 'bounded-identities'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        rows = []
        for index in range(5):
            rows.extend([
                {'fields': {'phase': 'compiler_queue', 'daemon_epoch': 'epoch',
                            'admission_id': index, 'queue_ms': index}},
                {'fields': {'execution_layer': 'physical', 'physical_execution': f'epoch:{index}:1',
                            'daemon_epoch': 'epoch', 'admission_id': index}},
            ])
        (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
        with patch.object(runner, 'TRACE_IDENTITY_LIMIT', 2), patch.object(runner, 'TRACE_QUEUE_LIMIT', 2):
            summary = runner.diagnostic_summaries(root)
        timing, queue = summary['physical_compiler_timing'], summary['compiler_job_queue']
        self.assertTrue(summary['compiler_trace_scan']['complete'])
        self.assertEqual(timing['malformed_lines'], 0)
        self.assertEqual(timing['physical_record_count'], 5)
        self.assertEqual(timing['physical_request_count'], 2)
        self.assertTrue(timing['request_identities_truncated'])
        self.assertFalse(timing['request_count_complete'])
        self.assertFalse(timing['aggregate_complete'])
        self.assertEqual(queue['physical_job_count'], 2)
        self.assertTrue(queue['physical_job_identities_truncated'])
        self.assertTrue(queue['records_truncated'])
        self.assertEqual(queue['unclassified_record_count'], 0)
        self.assertFalse(queue['complete'])

    def test_trace_aggregation_matches_exhaustive_small_histories(self):
        root = Path(self.tmp.name) / 'trace-histories'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        trace = compiler / 'compiler.jsonl'
        # Independent oracle: tokens name two physical identities or a wrapper.
        # Enumerating all length-four histories exposes repeated/retired IDs and
        # ordering effects without reproducing the consumer's context merging.
        for history in itertools.product(('one', 'two', None), repeat=4):
            with self.subTest(history=history):
                rows = [{'fields': ({'execution_layer': 'physical', 'physical_execution': token}
                                   if token else {'execution_layer': 'transaction_wrapper'})}
                        for token in history]
                trace.write_text(''.join(json.dumps(row) + '\n' for row in rows))
                with patch.object(runner, 'TRACE_RECORD_LIMIT', 1):
                    summary = runner.diagnostic_summaries(root)
                timing = summary['physical_compiler_timing']
                physical = [token for token in history if token]
                self.assertEqual(timing['physical_record_count'], len(physical))
                self.assertEqual(timing['physical_request_count'], len(set(physical)))
                self.assertTrue(summary['compiler_trace_scan']['complete'])
                self.assertEqual(timing['aggregate_complete'], bool(physical))
                self.assertEqual(timing['records_truncated'], len(physical) > 1)

    def test_actual_preparation_emission_is_classified_by_the_collector(self):
        # Five unmodified records emitted by the real service_transaction and
        # Worker control transaction_queue_and_repeated_requests_have_exact_identities.
        # The fixture retains submission, ingress, start, worker encoding and
        # finish for one request, without relabeling or reconstructing a row.
        root = Path(self.tmp.name) / 'actual-preparation-emission'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        fixture = Path(__file__).with_name('fixtures') / 'compiler-preparation-trace.jsonl'
        (compiler / 'compiler.jsonl').write_bytes(fixture.read_bytes())
        summary = runner.diagnostic_summaries(root)
        timing, preparation = summary['physical_compiler_timing'], summary['compiler_request_preparation']
        self.assertTrue(timing['complete'])
        self.assertEqual(timing['physical_request_count'], 1)
        self.assertEqual(timing['physical_record_count'], 2)
        self.assertEqual(timing['unclassified_request_records'], 0)
        self.assertTrue(preparation['complete'])
        self.assertEqual(preparation['record_count'], 2)
        self.assertEqual(preparation['unmatched_request_count'], 0)
        for stage in ('ingress_and_correlation', 'worker_encoding'):
            self.assertEqual(preparation['stages'][stage]['record_count'], 1)
            self.assertGreaterEqual(preparation['stages'][stage]['elapsed_ns'], 0)

    def test_request_preparation_retains_cost_without_counting_execution(self):
        root = Path(self.tmp.name) / 'request-preparation'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        owner = {'daemon_epoch': 'issued-epoch', 'admission_id': 7,
                 'request_ordinal': 2, 'compile_request': 'logical-request'}
        physical = {**owner, 'name': 'compile_request', 'execution_layer': 'physical',
                    'physical_execution': 'issued-epoch:7:2'}
        ingress = {**owner, 'execution_layer': 'request_preparation',
                   'stage': 'ingress_and_correlation', 'decode_ns': 10, 'grant_ns': 20,
                   'correlation_ns': 30, 'ingress_argument_bytes': 40, 'typed_decodes': 1,
                   'cli_parses': 0, 'correlation_encoded_bytes': 50}
        encoding = {'execution_layer': 'request_preparation', 'stage': 'worker_encoding',
                    'placement_ns': 40, 'encoding_ns': 50, 'worker_encoded_bytes': 60}
        rows = [
            {'fields': ingress},
            {'fields': {'message': 'started'}, 'span': physical},
            # Preparation overrides the enclosing physical layer. Neither the
            # arbitrary message label nor a service duration classifies it.
            {'fields': {**encoding, 'message': 'arbitrary observation'}, 'span': physical},
            {'fields': {'message': 'finished', 'elapsed_ns': 1000}, 'span': physical},
        ]
        (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
        summary = runner.diagnostic_summaries(root)
        timing, preparation = summary['physical_compiler_timing'], summary['compiler_request_preparation']
        self.assertTrue(timing['complete'])
        self.assertEqual(timing['physical_request_count'], 1)
        self.assertEqual(timing['physical_record_count'], 2)
        self.assertEqual(timing['unclassified_request_records'], 0)
        self.assertEqual(preparation['record_count'], 2)
        self.assertEqual(preparation['stages'], {
            'ingress_and_correlation': {'record_count': 1, 'elapsed_ns': 60},
            'worker_encoding': {'record_count': 1, 'elapsed_ns': 90}})
        self.assertEqual(preparation['records'][1]['metrics']['worker_encoded_bytes'], 60)
        self.assertEqual(preparation['timing_relationship'], 'worker_encoding_included_in_compiler_service')
        self.assertTrue(preparation['complete'])

    def test_unknown_or_unowned_preparation_remains_incomplete(self):
        root = Path(self.tmp.name) / 'unclassified-preparation'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        owner = {'daemon_epoch': 'issued-epoch', 'admission_id': 7,
                 'request_ordinal': 2, 'compile_request': 'logical-request'}
        physical = {**owner, 'execution_layer': 'physical', 'physical_execution': 'issued-epoch:7:2'}
        preparation = {**owner, 'execution_layer': 'request_preparation', 'stage': 'worker_encoding',
                       'placement_ns': 40, 'encoding_ns': 50, 'worker_encoded_bytes': 60}
        variants = [
            {**preparation, 'execution_layer': 'future-layer'},
            {**preparation, 'stage': 'future-stage'},
            {**preparation, 'daemon_epoch': None},
            {**preparation, 'admission_id': 0},
            {**preparation, 'request_ordinal': 0},
            {**preparation, 'request_ordinal': True},
            {**preparation, 'encoding_ns': -1},
            {**preparation, 'encoding_ns': None},
            {**preparation, 'daemon_epoch': 'crossed-epoch'},
            {**preparation, 'admission_id': 8},
            {**preparation, 'request_ordinal': 3},
            {**preparation, 'compile_request': 'crossed-request'},
            # The actual old ingress shape remains unclassified even though
            # its display message and phase are familiar to the reader.
            {**owner, 'message': 'compiler request prepared',
             'phase': 'compiler_request_preparation', 'stage': 'ingress_and_correlation'},
        ]
        for fields in variants:
            with self.subTest(fields=fields):
                rows = [{'fields': physical}, {'fields': fields}]
                (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
                summary = runner.diagnostic_summaries(root)
                timing = summary['physical_compiler_timing']
                self.assertEqual(timing['physical_request_count'], 1)
                self.assertEqual(timing['unclassified_request_records'], 1)
                self.assertFalse(timing['aggregate_complete'])
                self.assertFalse(timing['complete'])
                self.assertFalse(summary['compiler_request_preparation']['records_truncated'])

    def test_preparation_sample_omission_is_independent_of_classification(self):
        root = Path(self.tmp.name) / 'sampled-preparation'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        owner = {'daemon_epoch': 'issued-epoch', 'admission_id': 7,
                 'request_ordinal': 2, 'compile_request': 'logical-request'}
        physical = {**owner, 'execution_layer': 'physical', 'physical_execution': 'issued-epoch:7:2'}
        preparation = {**owner, 'execution_layer': 'request_preparation', 'stage': 'worker_encoding',
                       'placement_ns': 40, 'encoding_ns': 50, 'worker_encoded_bytes': 60}
        rows = [{'fields': {'phase': 'compiler_queue', 'daemon_epoch': owner['daemon_epoch'], 'admission_id': owner['admission_id'], 'queue_ms': 0, 'compiler_workload': 'foreground', 'compiler_jobs': 2, 'compiler_capabilities': 2}}, {'fields': physical}, {'fields': preparation}, {'fields': preparation}]
        (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
        write_owned_service_report(compiler)
        with patch.object(runner, 'TRACE_RECORD_LIMIT', 1):
            summary = runner.diagnostic_summaries(root)
            record = {}
            _, _, evidence_complete, _ = runner.case_artifact_evidence(root, 'direct', record)
        self.assertTrue(summary['physical_compiler_timing']['complete'])
        preparation = summary['compiler_request_preparation']
        self.assertEqual(preparation['unclassified_record_count'], 0)
        self.assertTrue(preparation['aggregate_complete'])
        self.assertTrue(preparation['records_truncated'])
        self.assertEqual(preparation['record_count'], 2)
        self.assertEqual(preparation['retained_record_count'], 1)
        self.assertFalse(preparation['complete'])
        self.assertFalse(evidence_complete)
        self.assertFalse(record['diagnostic_evidence_complete'])

    def test_actual_older_compiler_span_trace_is_explicitly_unclassified(self):
        # Four unmodified queue/start/timing/close rows from the retained 2026-10-05
        # lookup-owned-daemon/compiler.jsonl; this producer predates layer tags.
        root = Path(self.tmp.name) / 'older-trace-artifacts'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        fixture = Path(__file__).with_name('fixtures') / 'compiler-span-trace.jsonl'
        (compiler / 'compiler.jsonl').write_bytes(fixture.read_bytes())
        summary = runner.diagnostic_summaries(root)
        timing = summary['physical_compiler_timing']
        self.assertEqual(timing['physical_request_count'], 0)
        self.assertEqual(timing['unclassified_request_records'], 3)
        self.assertEqual(timing['data_status'], 'no_identified_physical_requests')
        self.assertFalse(timing['complete'])
        queue = summary['compiler_job_queue']
        self.assertEqual(queue['retained_job_count'], 1)
        self.assertEqual(queue['records'][0]['queue_ms'], 0)
        self.assertTrue(queue['complete'])

    def test_conflicting_duplicate_admission_grants_cannot_be_complete(self):
        root = Path(self.tmp.name) / 'conflicting-grants'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        fields = {'phase': 'compiler_queue', 'queue_ms': 0, 'daemon_epoch': 'epoch-a',
                  'admission_id': 7, 'compiler_workload': 'foreground',
                  'compiler_jobs': 2, 'compiler_capabilities': 2, 'worker_lane': 0}
        for conflict in ({'compiler_jobs': 8}, {'worker_lane': 1}):
            with self.subTest(conflict=conflict):
                rows = [{'fields': fields}, {'fields': {**fields, **conflict}}]
                (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
                summary = runner.diagnostic_summaries(root)
                self.assertFalse(summary['compiler_job_queue']['complete'])
                self.assertEqual(summary['compiler_job_queue']['unclassified_record_count'], 1)
                self.assertFalse(runner.compiler_job_grants(summary['compiler_job_queue'], {})['complete'])

    def test_nested_owned_control_preserves_job_queue_separately_from_request_service(self):
        root = Path(self.tmp.name) / 'nested-control-artifacts'
        fixture = Path(__file__).with_name('fixtures') / 'compiler-span-trace.jsonl'
        actual_queue = json.loads(fixture.read_text().splitlines()[0])
        epoch = actual_queue['fields']['daemon_epoch']
        def run(args, timeout, environment=None):
            control = root / 'owned-compiler-control-73'
            for name in ('compiler', 'failed-compiler'):
                compiler = control / name
                compiler.mkdir(parents=True)
                write_owned_service_report(compiler)
                rows = [actual_queue, actual_queue]
                for ordinal in (1, 2):
                    span = {'name': 'compile_request', 'execution_layer': 'physical',
                            'physical_execution': f'{epoch}:1:{ordinal}', 'daemon_epoch': epoch,
                            'admission_id': 1, 'request_ordinal': ordinal}
                    rows.append({'fields': {'message': 'close', 'time.busy': '31ns'},
                                 'span': span, 'spans': []})
                (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
            unrelated = control / 'source-tree'
            unrelated.mkdir()
            (unrelated / 'compiler.jsonl').write_text('not owned compiler evidence\n')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertTrue(passed)
        self.assertTrue(root.exists())
        self.assertEqual(record['disposal']['status'], 'pending')
        passed, _ = runner.retain_case_result(Path(self.tmp.name) / 'results',
            'suite::works', passed, '', '', record)
        self.assertTrue(passed)
        self.assertFalse(root.exists())
        roots = record['diagnostic_summaries']['owned_compiler_roots']
        self.assertEqual(len(roots), 2)
        for compiler in roots:
            self.assertEqual(compiler['role'], 'native_test_control')
            self.assertFalse(compiler['authority'])
            self.assertEqual(compiler['physical_compiler_timing']['physical_request_count'], 2)
            queue = compiler['compiler_job_queue']
            self.assertEqual(queue['observed_record_count'], 2)
            self.assertEqual(queue['retained_job_count'], 1)
            self.assertEqual(queue['physical_job_count'], 1)
            self.assertEqual(queue['records'][0]['queue_ms'], 0)
            self.assertTrue(queue['complete'])

    def test_nested_owned_control_missing_queue_retains_successful_case(self):
        root = Path(self.tmp.name) / 'missing-queue-artifacts'
        def run(args, timeout, environment=None):
            compiler = root / 'owned-compiler-control-73' / 'compiler'
            compiler.mkdir(parents=True)
            write_owned_service_report(compiler)
            row = {'fields': {'message': 'close'}, 'span': {
                'name': 'compile_request', 'execution_layer': 'physical',
                'physical_execution': 'epoch:1:1', 'daemon_epoch': 'epoch', 'admission_id': 1}}
            (compiler / 'compiler.jsonl').write_text(json.dumps(row) + '\n')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                10, record, artifact_root=root)
        self.assertTrue(passed)
        self.assertTrue(root.exists())
        queue = record['diagnostic_summaries']['owned_compiler_roots'][0]['compiler_job_queue']
        self.assertEqual(queue['physical_jobs_without_queue'], 1)
        self.assertEqual(queue['data_status'], 'no_observed_job_queue')
        self.assertFalse(queue['complete'])

    def test_owned_control_symlink_is_refused_and_partial_local_owner_remains_unknown(self):
        root = Path(self.tmp.name) / 'safe-root'
        root.mkdir()
        foreign = Path(self.tmp.name) / 'foreign'
        compiler = foreign / 'compiler'
        compiler.mkdir(parents=True)
        (compiler / 'owned-compiler-outcome.json').write_text('{}')
        (compiler / 'lifecycle.json').write_text('{}')
        (root / 'owned-compiler-control-link').symlink_to(foreign, target_is_directory=True)
        incomplete = root / 'owned-compiler-control-73' / 'compiler'
        incomplete.mkdir(parents=True)
        (incomplete / 'owned-compiler-outcome.json').write_text('{}')
        summary = runner.diagnostic_summaries(root)
        self.assertEqual(len(summary['owned_compiler_roots']), 1)
        self.assertEqual(summary['owned_compiler_roots'][0]['path'], str(incomplete))
        self.assertEqual(summary['owned_compiler_roots'][0]['owned_cleanup_status'], 'unknown')
        self.assertTrue(any('unsafe' in issue for issue in summary['issues']))
        self.assertTrue(any('owned-service.json' in issue for issue in summary['issues']))

    def test_span_and_span_list_physical_context_retains_timing_once_per_row(self):
        root = Path(self.tmp.name) / 'span-artifacts'
        compiler = root / 'compiler'
        compiler.mkdir(parents=True)
        physical = {'name': 'compile_request', 'execution_layer': 'physical',
                    'physical_execution': 'epoch:1:2', 'request_mode': 'compile'}
        rows = [
            {'fields': {'message': 'compiler timing', 'line': 'wall_ns=31'},
             'spans': [physical, {'name': 'worker_detail'}]},
            {'fields': {'message': 'close', 'time.busy': '31ns'},
             'span': physical, 'spans': []},
            {'fields': {'message': 'wrapper event'}, 'span': {
                'name': 'compile_request', 'execution_layer': 'transaction_wrapper'}},
        ]
        (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
        timing = runner.diagnostic_summaries(root)['physical_compiler_timing']
        self.assertTrue(timing['complete'])
        self.assertEqual(timing['physical_record_count'], 2)
        self.assertEqual(timing['physical_request_count'], 1)
        self.assertEqual(timing['records'][0]['physical_context']['request_mode'], 'compile')
        self.assertEqual(timing['records'][1]['fields']['time.busy'], '31ns')

    def test_zero_or_missing_compiler_timing_retains_successful_case_scratch(self):
        for trace in (None, [], [{'fields': {'message': 'daemon ready'}}]):
            with self.subTest(trace=trace):
                root = Path(self.tmp.name) / ('absent' if trace is None else 'trace-' + str(len(trace)))
                def run(args, timeout, environment=None):
                    compiler = root / 'compiler'
                    compiler.mkdir()
                    write_owned_service_report(compiler)
                    if trace is not None:
                        (compiler / 'compiler.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in trace))
                    return completed_process(args, 0,
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
                record = {}
                with patch.object(runner, 'execute', side_effect=run):
                    passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                        10, record, artifact_root=root)
                self.assertTrue(passed)
                self.assertTrue(root.exists())
                timing = record['diagnostic_summaries']['physical_compiler_timing']
                self.assertFalse(timing['complete'])
                self.assertEqual(timing['data_status'], 'trace_absent' if trace is None else 'no_identified_physical_requests')

    def test_regeneration_modes_refuse_before_discovery_or_execution(self):
        for name in ('TIDEPOOL_REGEN_BRIDGED', 'TIDEPOOL_REGEN_PROTOCOL_GOLDENS'):
            with self.subTest(name=name), patch.dict(os.environ, {name: '1'}), \
                 patch.object(runner, 'execute') as execute, \
                 contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(self.run_main([str(self.binary)]), 2)
                execute.assert_not_called()
                self.assertIn(name, errors.getvalue())

    def test_native_compile_regression_path_uses_declared_package_and_target(self):
        namespace, calls = profile_rules("fast-dev")
        declared_source = 'owned/component/src/lib.rs'
        namespace['tidepool_rust_test'](
            name='property_case', package_name='component', package_dir='owned/component',
            version='0.1.0', crate_root=declared_source,
            execution_contract=':property_case_contract', execution_family='default')
        self.assertEqual([kind for kind, _ in calls], ['binary', 'runner'])
        binary, runner_rule = (rule for _, rule in calls)
        self.assertEqual(binary['env']['TIDEPOOL_PROPTEST_REGRESSIONS'],
                         'owned/component/proptest-regressions/property_case.txt')
        self.assertEqual(binary['crate_root'], declared_source)
        self.assertNotIn('TIDEPOOL_PROPTEST_REGRESSIONS', runner_rule['env'])

    def test_shared_binary_regression_path_only_applies_to_libtest(self):
        calls = []
        namespace, _ = profile_rules("fast-dev")
        namespace.update({
            'rust_optimization_level': lambda *_: '1',
            'rust_binary': lambda **kwargs: calls.append(kwargs),
            'test_source_requirements': lambda **kwargs: None,
        })
        common = {
            'package_name': 'component', 'package_dir': 'owned/component',
            'version': '0.1.0', 'crate_root': 'owned/component/src/lib.rs',
        }

        namespace['tidepool_rust_binary'](
            name='shared_case', rustc_flags=['--test'], **common)
        namespace['tidepool_rust_binary'](
            name='ordinary_tool', rustc_flags=[], **common)

        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0]['env']['TIDEPOOL_PROPTEST_REGRESSIONS'],
                         'owned/component/proptest-regressions/shared_case.txt')
        self.assertIn('--test', calls[0]['rustc_flags'])
        self.assertNotIn('TIDEPOOL_PROPTEST_REGRESSIONS', calls[1]['env'])

    def test_declared_resources_are_absolute_for_discovery_and_execution(self):
        assets = Path(self.tmp.name) / 'web assets'
        assets.mkdir()
        (assets / 'index.html').write_text('declared web resource')
        link = Path(self.tmp.name) / 'Buck web link'
        link.symlink_to(assets, target_is_directory=True)
        relative = os.path.relpath(link)
        calls = []
        definitions = SCRIPT.with_name('defs.bzl').read_text()
        namespace = {'sh_test': lambda **kwargs: calls.append(kwargs)}
        exec('\n'.join(line for line in definitions.splitlines()
                       if not line.startswith('load(')), namespace)
        namespace['tidepool_rust_test_cases'](
            name='resource_control', binary=':libtest',
            execution_contract=':resource_control_contract', execution_family='fixture',
            exact_tests=['suite::works'], expected_count=1,
            env={'ORDINARY_FLAG': 'relative command or flag'},
            resource_env={'EXOMONAD_EMBEDDED_ASSET_ROOT': relative},
        )
        rule = calls.pop()
        contract_args = self.contract_arguments(default=self.requirement(resources=[
            'EXOMONAD_EMBEDDED_ASSET_ROOT', 'TIDEPOOL_TEST_SYSTEMD_RUN', 'TIDEPOOL_TEST_SYSTEMCTL'],
            env={'ORDINARY_FLAG': 'relative command or flag'}))
        self.assertIn('$(location :resource_control_contract)', rule['args'])
        rule['args'][rule['args'].index('$(location :resource_control_contract)')] = contract_args[1]
        self.assertIn('toolchains//:exomonad_runtime_tools', rule['resources'])
        for key in ('TIDEPOOL_TEST_SYSTEMD_RUN', 'TIDEPOOL_TEST_SYSTEMCTL'):
            self.assertIn(key, rule['args'])
            # This rule-shape control models Buck's location expansion with an
            # existing executable before exercising the resource binding owner.
            rule['env'][key] = sys.executable
        observed = []

        def run(args, timeout, environment=None):
            value = os.environ['EXOMONAD_EMBEDDED_ASSET_ROOT']
            self.assertTrue(Path(value).is_absolute())
            self.assertTrue(Path(value).is_symlink(), 'Buck artifact link must remain selected')
            self.assertTrue(Path(value).samefile(assets))
            self.assertTrue(Path(value).joinpath('index.html').is_file())
            self.assertEqual(os.environ['ORDINARY_FLAG'], 'relative command or flag')
            observed.append(args)
            discovered = self.discover(args)
            if discovered is not None:
                return discovered
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        with patch.dict(os.environ, rule['env']):
            result, _, _ = self.invoke(rule['args'][1:], run)
        self.assertEqual(result, 0)
        self.assertEqual(len([args for args in observed if '--list' in args]), 2)
        self.assertEqual(len([args for args in observed if '--exact' in args]), 1)

    def test_explicit_retained_workspace_crosses_declared_delegated_transport(self):
        key = 'TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT'
        workspace = Path(self.tmp.name) / 'caller retained workspace'
        workspace.mkdir()
        launcher = Path(self.tmp.name) / 'service-launcher'
        launcher.write_text('#!' + sys.executable + '\n' +
            'import os,sys\n' +
            'arguments=sys.argv[1:]; environment={}\n' +
            'for argument in arguments[:arguments.index("--")]:\n' +
            ' if argument.startswith("--setenv="):\n' +
            '  name,value=argument[len("--setenv="):].split("=",1); environment[name]=value\n' +
            'child=arguments[arguments.index("--")+1:]\n' +
            'os.execve(child[0],child,environment)\n')
        launcher.chmod(0o700)
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import os,pathlib,tempfile\n' +
            'root=pathlib.Path(os.environ["' + key + '"])\n' +
            'kept=pathlib.Path(tempfile.mkdtemp(prefix="durable-workspace-",dir=root))\n' +
            '(kept/"child-receipt").write_text(str(root))\n' +
            'print("test result: ok. 1 passed; 0 failed; 0 ignored; 0 filtered out")\n')
        self.binary.chmod(0o700)
        calls = []
        namespace = {'sh_test': lambda **kwargs: calls.append(kwargs)}
        exec('\n'.join(line for line in SCRIPT.with_name('defs.bzl').read_text().splitlines()
                       if not line.startswith('load(')), namespace)
        namespace['tidepool_rust_test_cases'](name='retained_input', binary=':binary',
            execution_contract=':contract', execution_family='fixture',
            exact_tests=['suite::works'], expected_count=1, resource_env={key: None})
        rule = calls.pop()
        self.assertNotIn(key, rule['env'])
        resources = [key, 'TIDEPOOL_TEST_SYSTEMD_RUN', 'TIDEPOOL_TEST_SYSTEMCTL']
        contract = self.contract_arguments(default=self.requirement(isolation='delegated', resources=resources))
        rule['args'][rule['args'].index('$(location :contract)')] = contract[1]
        rule['env'].update(TIDEPOOL_TEST_SYSTEMD_RUN=str(launcher), TIDEPOOL_TEST_SYSTEMCTL=sys.executable)
        def run(args, timeout, service_slice=None, service_record=None, environment=None, declared_resources=()):
            discovered = self.discover(args)
            if discovered is not None:
                return discovered
            command, _ = runner.delegated_command(args, timeout, service_slice, service_record,
                                                   environment, declared_resources)
            result = subprocess.run(command, env={}, capture_output=True, text=True, timeout=5)
            result.cleanup_confirmed = True
            service_record['cleanup_confirmed'] = True
            return result
        with patch.dict(os.environ, {**rule['env'], key: '/ambient/value/must/not/win'}):
            result, _, errors = self.invoke(rule['args'][1:] + ['--retained-workspace', str(workspace)], run)
        self.assertEqual(result, 0, errors)
        receipts = list(workspace.glob('durable-workspace-*/child-receipt'))
        self.assertEqual(len(receipts), 1)
        self.assertEqual(receipts[0].read_text(), str(workspace))

    def test_retained_workspace_refuses_missing_invalid_and_unselected_inputs_before_launch(self):
        key = 'TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT'
        root = Path(self.tmp.name)
        file = root / 'regular-file'
        file.write_text('not a directory')
        resources = [key]
        arguments = self.contract_arguments(default=self.requirement(resources=resources))
        cases = [([], 'requires --retained-workspace'),
                 (['--retained-workspace', 'relative'], 'absolute directory'),
                 (['--retained-workspace', str(file)], 'must name a directory'),
                 (['--retained-workspace', str(root / 'missing')], 'No such file')]
        for extra, expected in cases:
            with self.subTest(extra=extra), patch.dict(os.environ, {key: str(root)}), \
                 patch.object(runner, 'execute') as execute, patch.object(runner.tempfile, 'mkdtemp') as allocate, \
                 contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as errors:
                result = self.run_main([str(self.binary), *arguments, '--resource-env', key, *extra])
            self.assertEqual(result, 1)
            self.assertIn(expected, errors.getvalue())
            execute.assert_not_called()
            allocate.assert_not_called()
        with patch.object(runner, 'execute') as execute, \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as errors:
            result = self.run_main([str(self.binary), '--retained-workspace', str(root)])
        self.assertEqual(result, 1)
        self.assertIn('does not accept --retained-workspace', errors.getvalue())
        execute.assert_not_called()

    def test_declared_command_path_survives_haskell_setup_and_both_execution_modes(self):
        tools = Path(self.tmp.name) / 'declared-command-tools'
        tools.mkdir()
        command = tools / 'bwrap'
        command.write_text('#!' + sys.executable + '\nprint("declared-command-witness")\n')
        command.chmod(0o700)
        calls = []
        definitions = SCRIPT.with_name('defs.bzl').read_text()
        namespace = {
            'sh_test': lambda **kwargs: calls.append(kwargs),
            'read_root_config': lambda section, key: {
                'ghc_bin': '/declared/ghc/bin',
                'ghc_libdir': '/declared/ghc/lib',
                'action_path': '/compiler-actions/bin',
            }[key],
        }
        exec('\n'.join(line for line in definitions.splitlines()
                       if not line.startswith('load(')), namespace)
        namespace['tidepool_rust_test_cases'](
            name='command_control', binary=':libtest',
            execution_contract=':command_control_contract', execution_family='fixture',
            exact_tests=['suite::works'], expected_count=1,
            resource_env={'PATH': os.path.relpath(tools)}, haskell_worker=True,
        )
        rule = calls.pop()
        self.assertEqual(rule['env']['TIDEPOOL_GHC_LIBDIR'], '/declared/ghc/lib')
        self.assertEqual(rule['env']['PATH'], os.path.relpath(tools))
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import os, subprocess\n' +
            'print(os.environ["PATH"])\n' +
            'print(subprocess.check_output(["bwrap"], text=True).strip())\n')
        self.binary.chmod(0o700)
        with patch.dict(os.environ, {'PATH': rule['env']['PATH']}):
            runner.resolve_resource_environment(['PATH'])
            direct = runner.execute([str(self.binary)], 3)
            delegated, _ = runner.delegated_command([str(self.binary)], 3, 'app.slice', {})
            forwarded = {}
            for argument in delegated:
                if argument.startswith('--setenv='):
                    name, value = argument[len('--setenv='):].split('=', 1)
                    forwarded[name] = value
            child = subprocess.run([str(self.binary)], env=forwarded,
                                   capture_output=True, text=True, check=True)
        self.assertEqual(direct.returncode, 0)
        selected_path, witness = direct.stdout.splitlines()
        self.assertTrue(Path(selected_path).is_absolute())
        self.assertTrue(Path(selected_path).samefile(tools))
        self.assertEqual(witness, 'declared-command-witness')
        self.assertEqual(child.stdout, direct.stdout)
        self.assertNotIn('/compiler-actions/bin', direct.stdout)

    def test_declared_service_config_uses_its_digest_and_clears_ambient_selection(self):
        config = Path(self.tmp.name) / 'compiler-service-source.bin'
        config.write_bytes(b'TPSCF002 declared service data')
        digest_file = config.with_suffix('.sha256')
        digest_file.write_text('a' * 64 + '\n')
        config_name = 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'
        digest_name = 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256'
        with patch.dict(os.environ, {config_name: str(config), digest_name: 'ambient digest'}):
            runner.resolve_resource_environment([config_name])
            self.assertEqual(os.environ[digest_name], 'a' * 64)
            command, _ = runner.delegated_command(['/libtest'], 10, 'app.slice', {},
                environment=dict(os.environ), declared_resources=[config_name])
            self.assertIn(f'--setenv={config_name}={config.absolute()}', command)
            self.assertIn(f'--setenv={digest_name}=' + 'a' * 64, command)
            runner.resolve_resource_environment([])
            self.assertNotIn(config_name, os.environ)
            self.assertNotIn(digest_name, os.environ)

    def test_service_digest_is_required_and_bounded_before_execution(self):
        config = Path(self.tmp.name) / 'compiler-service-source.bin'
        config.write_bytes(b'TPSCF002 declared service data')
        config_name = 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'
        with patch.dict(os.environ, {config_name: str(config)}):
            with self.assertRaises(FileNotFoundError):
                runner.resolve_resource_environment([config_name])
            for contents in (b'a' * 64, b'A' * 64 + b'\n', b'a' * 64 + b'\nextra'):
                config.with_suffix('.sha256').write_bytes(contents)
                with self.assertRaisesRegex(RuntimeError, 'invalid declared compiler service digest'):
                    runner.resolve_resource_environment([config_name])

    def test_missing_declared_resource_refuses_before_discovery(self):
        for value in ('', str(Path(self.tmp.name) / 'missing web')):
            with self.subTest(value=value), \
                 patch.dict(os.environ, {'EXOMONAD_EMBEDDED_ASSET_ROOT': value}), \
                 patch.object(runner, 'execute') as execute, \
                 contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(self.run_main([str(self.binary), '--resource-env',
                    'EXOMONAD_EMBEDDED_ASSET_ROOT']), 1)
                execute.assert_not_called()
                self.assertIn('declared resource', errors.getvalue())

    def test_compiler_selection_is_equal_for_direct_and_delegated_libtest(self):
        catalog = Path(self.tmp.name) / 'declared-catalog.json'
        catalog.write_text('{}')
        root_entry = Path(self.tmp.name) / 'declared-root-entry'
        root_entry.mkdir()
        daemon = Path(self.tmp.name) / 'declared-daemon.sock'
        daemon.touch()
        declared = {
            **self.owned_service_resources(),
            'TIDEPOOL_COMPILER_MODULES': str(catalog),
            'TIDEPOOL_PREPARED_ROOT_ENTRY': str(root_entry),
            'TIDEPOOL_EXTRACT_DAEMON_SOCKET': str(daemon),
        }
        poisoned = {
            'TIDEPOOL_COMPILER_MODULES': '/ambient/catalog',
            'TIDEPOOL_PREPARED_ROOT_ENTRY': '/ambient/root-entry',
            'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/ambient/daemon.sock',
            'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT': 'ambient-endpoint',
            'TIDEPOOL_EXTRACT_NO_DAEMON': '1',
        }
        self.binary.write_text(
            '#!' + sys.executable + '\n'
            'import json, os, pathlib, sys\n'
            'if "--list" in sys.argv:\n'
            '    print("suite::ignored: test" if "--ignored" in sys.argv else "suite::works: test\\nsuite::ignored: test")\n'
            'elif "--exact" in sys.argv:\n'
            '    keys = ' + repr(sorted(poisoned)) + '\n'
            '    output = pathlib.Path(os.environ["TIDEPOOL_TEST_ARTIFACT_ROOT"])\n'
            '    (output / "compiler-selection.json").write_text(json.dumps({key: os.environ.get(key) for key in keys}))\n'
            '    print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n'
        )
        self.binary.chmod(0o700)
        outputs = {}
        original_execute = runner.execute

        def execute(args, timeout, service_slice=None, service_record=None,
                    environment=None, declared_resources=()):
            if service_slice is None:
                return original_execute(args, timeout, environment=environment)
            command, _ = runner.delegated_command(
                args, timeout, service_slice, service_record,
                environment=environment, declared_resources=declared_resources)
            child_environment = {}
            for value in command:
                if value.startswith('--setenv='):
                    key, selected = value[len('--setenv='):].split('=', 1)
                    child_environment[key] = selected
            result = subprocess.run(args, capture_output=True, text=True,
                                    errors='replace', env=child_environment, check=False)
            result.cleanup_confirmed = True
            service_record.update(cleanup_confirmed=True, manager_wait_success=True,
                                  admission_observer_stopped=True)
            return result

        for bind_resources in (False, True):
            for delegated in (False, True):
                with self.subTest(bind_resources=bind_resources, delegated=delegated), \
                     tempfile.TemporaryDirectory() as directory:
                    output = Path(directory) / 'runner-output'
                    arguments = [str(self.binary), '--exact', 'suite::works',
                                 '--expected-count', '1', '--output-dir', str(output),
                                 '--retain-artifacts']
                    selected_resources = declared if bind_resources else {}
                    for name in selected_resources:
                        arguments.extend(['--resource-env', name])
                    arguments += self.contract_arguments(default=self.requirement(
                        'rooted' if bind_resources else 'none',
                        'delegated' if delegated else 'process', resources=selected_resources))
                    stdout, stderr = io.StringIO(), io.StringIO()
                    with patch.dict(os.environ, clear=True):
                        os.environ.update({'PATH': os.environ.get('PATH', ''),
                                           **poisoned, **selected_resources})
                        with patch.object(runner, 'execute', side_effect=execute), \
                             contextlib.redirect_stdout(stdout), \
                             contextlib.redirect_stderr(stderr):
                            result = self.run_main(arguments)
                    self.assertEqual(result, 0, stderr.getvalue() + stdout.getvalue())
                    key = hashlib.sha256(b'suite::works').hexdigest()
                    captured = output / key / 'artifacts/compiler-selection.json'
                    outputs[(bind_resources, delegated)] = json.loads(captured.read_text())

        self.assertEqual(outputs[(False, False)], outputs[(False, True)])
        self.assertEqual(outputs[(False, False)], {name: None for name in poisoned})
        self.assertEqual(outputs[(True, False)], outputs[(True, True)])
        self.assertEqual(outputs[(True, False)], {name: declared[name] for name in poisoned if name in declared} | {
            'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT': None,
            'TIDEPOOL_EXTRACT_NO_DAEMON': None,
        })

    def test_delegated_command_forwards_bounded_startup_and_existing_compiler_diagnostics(self):
        environment = {
            'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS': '600',
            'TIDEPOOL_TIMING': '1',
            'TIDEPOOL_MEMO_TRACE': '1',
            'RUST_LOG': 'tidepool::artifact_inventory::ambiguity_trace=debug',
            'RUST_BACKTRACE': '1',
            'UNRELATED_VARIABLE': 'not-forwarded',
        }
        record = {}
        command, _ = runner.delegated_command(['/libtest'], 900, 'app.slice', record,
                                              environment=environment)
        for name, value in environment.items():
            if name != 'UNRELATED_VARIABLE':
                self.assertIn('--setenv=' + name + '=' + value, command)
                self.assertIn(name, record['environment_names'])
        self.assertNotIn('UNRELATED_VARIABLE', record['environment_names'])
        self.assertIn('--property=RuntimeMaxSec=900s', command)

    def test_delegated_command_exports_declared_inputs_and_only_test_process(self):
        record = {}
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT': '/qualified/compiler',
                                     'TIDEPOOL_KEEP_TEST_LOGS': '1',
                                     'TIDEPOOL_TEST_ARTIFACT_ROOT': '/retained/compiler failures',
                                     'EXOMONAD_WORKSPACE_GITLINK': '/qualified/workspace-pin',
                                     'EXOMONAD_WORKSPACE_GIT_BUNDLE': '/qualified/workspace.bundle',
                                     'EXOMONAD_NIX_BIN': '/declared/runtime-tools/bin/nix',
                                     'EXOMONAD_NIX_OFFLINE': '1',
                                     'OPENAI_API_KEY': 'never-forward',
                                     'UNRELATED_VARIABLE': 'never-forward'}):
            command, unit = runner.delegated_command(
                ['/declared/libtest', '--exact', 'suite::works'], 12, 'app.slice', record)
        split = command.index('--')
        self.assertEqual(command[split + 1:], ['/declared/libtest', '--exact', 'suite::works'])
        self.assertIn('--property=Delegate=yes', command)
        self.assertIn('--property=KillMode=control-group', command)
        self.assertIn('--setenv=TIDEPOOL_EXTRACT=/qualified/compiler', command)
        self.assertIn('--setenv=TIDEPOOL_KEEP_TEST_LOGS=1', command)
        self.assertIn('--setenv=TIDEPOOL_TEST_ARTIFACT_ROOT=/retained/compiler failures', command)
        self.assertIn('TIDEPOOL_TEST_ARTIFACT_ROOT', record['environment_names'])
        self.assertIn('--setenv=EXOMONAD_WORKSPACE_GITLINK=/qualified/workspace-pin', command)
        self.assertIn('--setenv=EXOMONAD_WORKSPACE_GIT_BUNDLE=/qualified/workspace.bundle', command)
        self.assertIn('--setenv=EXOMONAD_NIX_BIN=/declared/runtime-tools/bin/nix', command)
        self.assertIn('--setenv=EXOMONAD_NIX_OFFLINE=1', command)
        self.assertFalse(any('never-forward' in word for word in command))
        self.assertIn('--unit=' + unit, command)
        self.assertFalse(record['cleanup_confirmed'])

    def test_delegated_cleanup_failure_refuses_pass_without_erasing_actual_count(self):
        def result(args, timeout, service_slice, service_record, environment=None):
            self.assertEqual(service_slice, 'app.slice')
            service_record.update(cleanup_confirmed=False, cleanup_error='service still active')
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        record = {}
        with patch.object(runner, 'execute', side_effect=result):
            passed, _, errors = self.run_case(str(self.binary), 'suite::works', False,
                                               12, record, 'app.slice')
        self.assertFalse(passed)
        self.assertEqual(record['exit_code'], 0)
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['process_execution_count'], 1)
        self.assertIn('service still active', errors)
        self.assertEqual(record['process_cleanup_scope'], 'delegated_service')
        self.assertEqual(record['process_cleanup_status'], 'unconfirmed')

    def test_declared_manager_tools_launch_observe_and_cleanup_with_poisoned_path(self):
        tools = Path(self.tmp.name) / 'declared-tools'
        tools.mkdir()
        calls = tools / 'calls.jsonl'
        systemd_run, systemctl = tools / 'systemd-run', tools / 'systemctl'
        systemd_run.write_text(f'#!{sys.executable}\n' +
            'import json, os, sys\n' +
            f'with open({str(calls)!r}, "a") as stream: stream.write(json.dumps(sys.argv) + "\\n")\n' +
            'child = sys.argv[sys.argv.index("--") + 1:]\n' +
            'os.execv(child[0], child)\n')
        systemctl.write_text(f'#!{sys.executable}\n' +
            'import json, sys\n' +
            f'with open({str(calls)!r}, "a") as stream: stream.write(json.dumps(sys.argv) + "\\n")\n' +
            'print("Id=" + sys.argv[-1])\n' +
            'print("LoadState=loaded\\nActiveState=inactive\\nTransient=yes")\n' +
            'print("InvocationID=" + "ab" * 16)\n')
        self.binary.write_text(f'#!{sys.executable}\n' +
            'import time\ntime.sleep(0.1)\n' +
            'print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n')
        for executable in (systemd_run, systemctl, self.binary):
            executable.chmod(0o700)
        environment = {'PATH': '/nonexistent-poisoned-path',
                       'TIDEPOOL_TEST_SYSTEMD_RUN': str(systemd_run),
                       'TIDEPOOL_TEST_SYSTEMCTL': str(systemctl)}
        record = {}
        result = runner.execute([str(self.binary)], 3, 'app.slice', record,
                                environment=environment)
        self.assertEqual(result.returncode, 0)
        self.assertTrue(result.cleanup_confirmed)
        self.assertTrue(record['manager_admission'])
        self.assertEqual(record['systemd_tools']['systemctl'], str(systemctl.resolve()))
        commands = [json.loads(line) for line in calls.read_text().splitlines()]
        self.assertEqual(sum(command[0] == str(systemd_run.resolve()) for command in commands), 1)
        self.assertTrue(all(command[0] in (str(systemd_run.resolve()), str(systemctl.resolve()))
                            for command in commands))
        self.assertTrue(any('stop' in command for command in commands))
        for bad in ({'TIDEPOOL_TEST_SYSTEMD_RUN': str(systemd_run)},
                    {**environment, 'TIDEPOOL_TEST_SYSTEMCTL': 'relative-systemctl'},
                    {**environment, 'TIDEPOOL_TEST_SYSTEMCTL': str(tools / 'missing')}):
            with self.subTest(environment=bad), patch.object(runner.subprocess, 'Popen') as spawn:
                with self.assertRaises(OSError):
                    runner.execute([str(self.binary)], 3, 'app.slice', {}, environment=bad)
                spawn.assert_not_called()

    def test_delegated_launch_failure_keeps_test_execution_unknown(self):
        def refused(args, timeout, service_slice, service_record, environment=None):
            service_record.update(cleanup_confirmed=True)
            return completed_process(args, 1, '', 'service admission refused')
        record = {}
        with patch.object(runner, 'execute', side_effect=refused):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                                          12, record, 'app.slice')
        self.assertFalse(passed)
        self.assertIsNone(record['executed_test_count'])
        self.assertIsNone(record['process_execution_count'])
        self.assertEqual(record['exit_code'], 1)

    def test_delegated_registration_signal_and_timeout_stop_exact_service(self):
        class Process:
            pid = 781235
            stdout = None
            stderr = None
            returncode = -9
            def communicate(self, timeout=None):
                return '', ''
        def spawn(*_args, **_kwargs):
            runner._signal_active_processes(signal.SIGTERM, None)
            return Process()
        runner.INTERRUPT_SIGNAL = None
        with patch.object(runner.subprocess, 'Popen', side_effect=spawn), \
             patch.object(runner.os, 'killpg'), \
             patch.object(runner, 'observe_delegated_admission'), \
             patch.object(runner, 'stop_delegated_service') as stop, \
             self.assertRaises(runner.RunnerInterrupted):
            runner.execute(['fake-test'], 1, 'app.slice', {})
        self.assertEqual(stop.call_count, 1)
        self.assertRegex(stop.call_args.args[0], r'^tidepool-libtest-[a-f0-9]{32}\.service$')
        runner.INTERRUPT_SIGNAL = None
        process = Process()
        with patch.object(runner.subprocess, 'Popen', return_value=process), \
             patch.object(process, 'communicate', side_effect=[
                 subprocess.TimeoutExpired(['fake-test'], 1), ('', '')]), \
             patch.object(runner.time, 'monotonic', side_effect=[0, 0, 1]), \
             patch.object(runner.os, 'killpg'), \
             patch.object(runner, 'stop_delegated_service') as stop, \
             patch.object(runner, 'observe_delegated_admission'), \
             self.assertRaises(subprocess.TimeoutExpired):
            runner.execute(['fake-test'], 1, 'app.slice', {})
        self.assertEqual(stop.call_count, 1)
        self.assertEqual(runner.ACTIVE_PROCESSES, {})

    def test_timed_out_action_can_have_canonical_cleanup_without_passing(self):
        root = Path(self.tmp.name) / 'timeout-artifacts'
        owner = root / 'compiler'
        owner.mkdir(parents=True)
        report = owned_service_report(owner, code=1)
        report['action'].update(exit_code=None, signal=9, success=False)
        path = owner / 'owned-service.json'
        owner.chmod(0o700)
        path.write_text(json.dumps(report))
        path.chmod(0o600)
        record = {'status': 'timeout', 'exit_code': None,
                  'delegated_service': {'owner_finish_exit_code': 1}}
        runner.case_artifact_evidence(root, 'owned-resident', record)
        self.assertTrue(record['owned_service_action_consistent'])
        self.assertEqual(record['compiler_cleanup_status'], 'confirmed')
        self.assertEqual(record['status'], 'timeout')
        record['delegated_service']['owner_finish_exit_code'] = 2
        runner.case_artifact_evidence(root, 'owned-resident', record)
        self.assertFalse(record['owned_service_action_consistent'])
        record['delegated_service'].clear()
        runner.case_artifact_evidence(root, 'owned-resident', record)
        self.assertFalse(record['owned_service_action_consistent'])

    def test_owned_watchdog_preserves_grace_for_large_finite_budget(self):
        budget = 1e100
        record = {'compiler_mode': 'owned-resident', 'child_scope_report': '/scope.json'}
        command, _ = runner.delegated_command(['/owner', '--', '/test'], budget,
                                               'app.slice', record, environment={})
        expected = __import__('math').ceil(budget) + runner.OWNER_FINISH_GRACE + 5
        self.assertIn('--property=RuntimeMaxSec=' + str(expected) + 's', command)
        self.assertGreater(record['service_watchdog_seconds'], int(budget))

    def test_owned_workload_cancellation_checks_incarnation_and_waits_for_owner(self):
        unit = 'tidepool-libtest-' + 'a' * 32 + '.service'
        group = '/user.slice/' + unit
        state = {'Id': unit, 'InvocationID': 'b' * 32, 'ControlGroup': group}
        scope = {'unit': unit, 'compiler_cgroup': group + '/compiler-owner',
                 'test_cgroup': group + '/test'}
        for changed, cannot_finish in ((False, False), (True, False), (False, True)):
            with self.subTest(changed=changed, cannot_finish=cannot_finish):
                current = dict(state, InvocationID='c' * 32) if changed else state
                record = {'manager_admission': state, 'child_scope_report': '/scope.json',
                          'systemd_tools': {'systemctl': '/systemctl'}}
                process = unittest.mock.Mock(returncode=1)
                process.communicate.return_value = ('output', 'diagnostic')
                if cannot_finish:
                    process.communicate.side_effect = subprocess.TimeoutExpired(['owner'], 60)
                observed = subprocess.CompletedProcess([], 0,
                    ''.join(k + '=' + v + '\n' for k, v in current.items()), '')
                with patch.object(runner.subprocess, 'run', return_value=observed), \
                     patch.object(Path, 'read_text', return_value=json.dumps(scope)), \
                     patch.object(Path, 'write_text') as kill:
                    result = runner.finish_delegated_owner(unit, record, process)
                self.assertEqual(kill.call_count, 0 if changed else 1)
                if changed or cannot_finish:
                    self.assertIsNone(result)
                    self.assertIn('owner_finish_error', record)
                    self.assertNotIn('owner_finish_exit_code', record)
                else:
                    self.assertEqual(result, ('output', 'diagnostic'))
                    self.assertEqual(record['owner_finish_exit_code'], 1)
                    process.communicate.assert_called_once_with(timeout=runner.OWNER_FINISH_GRACE)

    def test_owned_workload_cancellation_refuses_missing_or_mismatched_scope(self):
        unit = 'tidepool-libtest-' + 'a' * 32 + '.service'
        group = '/user.slice/' + unit
        state = {'Id': unit, 'InvocationID': 'b' * 32, 'ControlGroup': group}
        scope = {'unit': unit, 'compiler_cgroup': group + '/compiler-owner',
                 'test_cgroup': group + '/test'}
        for refusal in ('missing_admission', 'changed_group', 'foreign_scope', 'missing_scope', 'malformed_scope'):
            with self.subTest(refusal=refusal):
                current = dict(state)
                record = {'manager_admission': state, 'child_scope_report': '/scope.json',
                          'systemd_tools': {'systemctl': '/systemctl'}}
                actual_scope = dict(scope)
                if refusal == 'missing_admission':
                    record.pop('manager_admission')
                elif refusal == 'changed_group':
                    current['ControlGroup'] = '/other.slice/' + unit
                elif refusal == 'foreign_scope':
                    actual_scope['test_cgroup'] = group + '/compiler-owner'
                observed = subprocess.CompletedProcess([], 0,
                    ''.join(k + '=' + v + '\n' for k, v in current.items()), '')
                process = unittest.mock.Mock()
                with patch.object(runner.subprocess, 'run', return_value=observed), \
                     patch.object(Path, 'read_text', side_effect=(FileNotFoundError('missing')
                         if refusal == 'missing_scope' else None),
                         return_value=json.dumps([] if refusal == 'malformed_scope' else actual_scope)), \
                     patch.object(Path, 'write_text') as kill:
                    self.assertIsNone(runner.finish_delegated_owner(unit, record, process))
                kill.assert_not_called()
                process.communicate.assert_not_called()
                self.assertIn('owner_finish_error', record)
                self.assertNotIn('owner_finish_exit_code', record)

    def test_owned_timeout_and_interruption_finish_owner_before_service_stop(self):
        for interrupted, refused in ((False, False), (True, False), (False, True), (True, True)):
            with self.subTest(interrupted=interrupted, owner_finish_refused=refused):
                events = []
                process = unittest.mock.Mock(pid=781240, returncode=None)
                def communicate(timeout=None):
                    if not events:
                        events.append('deadline')
                        if interrupted:
                            runner.INTERRUPT_SIGNAL = signal.SIGINT
                        raise subprocess.TimeoutExpired(['test'], timeout)
                    return 'partial', 'diagnostic'
                process.communicate.side_effect = communicate
                def finish(*args):
                    events.append('owner_finish')
                    if interrupted:
                        runner._signal_active_processes(signal.SIGTERM, None)
                    process.returncode = 1
                    return None if refused else ('partial', 'diagnostic')
                record = {'compiler_mode': 'owned-resident'}
                runner.INTERRUPT_SIGNAL = None
                try:
                    with patch.object(runner, 'delegated_command', return_value=(['test'], 'unit')), \
                         patch.object(runner.subprocess, 'Popen', return_value=process), \
                         patch.object(runner, 'observe_delegated_admission'), \
                         patch.object(runner, 'finish_delegated_owner', side_effect=finish), \
                         patch.object(runner, 'stop_delegated_service',
                                      side_effect=lambda *args: events.append('service_stop')), \
                         patch.object(runner.time, 'monotonic', side_effect=[0, 0, 1]), \
                         self.assertRaises(runner.RunnerInterrupted if interrupted else subprocess.TimeoutExpired):
                        runner.execute(['test'], 1, 'slice', record)
                    self.assertEqual(events, ['deadline', 'owner_finish', 'service_stop'])
                finally:
                    runner.INTERRUPT_SIGNAL = None

    def test_delegated_cancellation_stops_owner_before_draining_output(self):
        for confirmed in (True, False):
            with self.subTest(cleanup_confirmed=confirmed):
                events = []
                record = {}
                class Process:
                    pid = 781240
                    stdout = None
                    stderr = None
                    returncode = None
                    def communicate(self, timeout=None):
                        if not events:
                            events.append('pipe_wait')
                            runner._signal_active_processes(signal.SIGINT, None)
                            runner._signal_active_processes(signal.SIGTERM, None)
                            raise subprocess.TimeoutExpired(['fake-libtest'], timeout)
                        self_test.assertEqual(events, ['pipe_wait', 'stop'])
                        events.append('drain')
                        self.returncode = -9
                        return 'partial test output\n', 'partial test diagnostic\n'
                self_test = self
                def stop(unit, receipt):
                    self.assertEqual(unit, receipt['unit'])
                    self.assertTrue(receipt['admission_observer_stopped'])
                    events.append('stop')
                    receipt.update(cleanup_confirmed=confirmed,
                                   cleanup_error='stop refused' if not confirmed else '')
                runner.INTERRUPT_SIGNAL = None
                try:
                    with patch.object(runner.subprocess, 'Popen', return_value=Process()), \
                         patch.object(runner.os, 'killpg'), \
                         patch.object(runner, 'observe_delegated_admission'), \
                         patch.object(runner, 'stop_delegated_service', side_effect=stop), \
                         self.assertRaises(runner.RunnerInterrupted) as raised:
                        runner.execute(['fake-libtest'], 600, 'app.slice', record)
                    self.assertEqual(events, ['pipe_wait', 'stop', 'drain'])
                    self.assertEqual(raised.exception.signum, signal.SIGINT)
                    self.assertEqual(raised.exception.output, 'partial test output\n')
                    self.assertEqual(raised.exception.stderr, 'partial test diagnostic\n')
                    self.assertEqual(raised.exception.cleanup_confirmed, confirmed)
                    self.assertEqual(runner.ACTIVE_PROCESSES, {})
                finally:
                    runner.INTERRUPT_SIGNAL = None

    def test_interrupted_case_preserves_actual_summary_and_output_without_passing(self):
        error = runner.RunnerInterrupted(signal.SIGINT)
        error.output = 'test result: ok. 1 passed; 0 failed; 0 ignored;\n'
        error.stderr = 'diagnostic before cancellation\n'
        error.cleanup_confirmed = False
        record = {}
        with patch.object(runner, 'execute', side_effect=error):
            passed, output, stderr = self.run_case(str(self.binary), 'suite::works',
                                                    False, 600, record, 'app.slice')
        self.assertFalse(passed)
        self.assertEqual(record['status'], 'interrupted')
        self.assertEqual(record['interrupt_signal'], signal.SIGINT)
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['passed_test_count'], 1)
        self.assertEqual(record['process_cleanup_status'], 'unconfirmed')
        self.assertIn(error.output, output)
        self.assertIn(error.stderr, stderr)

    def test_failed_pipe_drain_keeps_partial_output_after_closing_inherited_pipes(self):
        class Process:
            pid = 781241
            returncode = 0
            _tidepool_delegated = True
            stdout = io.StringIO()
            stderr = io.StringIO()
            def communicate(self, timeout=None):
                raise subprocess.TimeoutExpired(['fake-libtest'], timeout,
                                                output=b'partial output\n', stderr=b'diagnostic\xff')
            def wait(self, timeout=None):
                return self.returncode
        process = Process()
        with patch.object(runner.os, 'killpg') as kill:
            output, stderr = runner._kill_and_reap(process)
        kill.assert_not_called()
        self.assertEqual(output, 'partial output\n')
        self.assertEqual(stderr, 'diagnostic\ufffd')
        self.assertTrue(process.stdout.closed)
        self.assertTrue(process.stderr.closed)

    def test_delegated_stop_escalates_only_exact_service_and_verifies_end_state(self):
        unit = 'tidepool-libtest-exact.service'
        calls = []
        def control(args, **_kwargs):
            calls.append(args)
            if len(calls) == 1:
                raise subprocess.TimeoutExpired(args, 10)
            output = 'LoadState=loaded\nActiveState=inactive\n' if 'show' in args else ''
            return completed_process(args, 0, output, '')
        record = {'manager_admission': {'Id': unit, 'Transient': 'yes',
                                        'InvocationID': 'ab' * 16}}
        with patch.object(runner.subprocess, 'run', side_effect=control):
            runner.stop_delegated_service(unit, record)
        self.assertTrue(record['cleanup_confirmed'])
        self.assertEqual([args[2] for args in calls], ['stop', 'kill', 'stop', 'show'])
        self.assertTrue(all(args[-1] == unit for args in calls))
        with patch.object(runner.subprocess, 'run', return_value=completed_process(
                [], 0, 'LoadState=loaded\nActiveState=active\n', '')):
            runner.stop_delegated_service(unit, record)
        self.assertFalse(record['cleanup_confirmed'])
        record = {'manager_admission': {'Id': unit, 'Transient': 'yes',
                                        'InvocationID': 'ab' * 16}}
        def collected_after_stop(args, **_kwargs):
            output = 'LoadState=not-found\nActiveState=inactive\n' if 'show' in args else ''
            return completed_process(args, 0, output, '')
        with patch.object(runner.subprocess, 'run', side_effect=collected_after_stop):
            runner.stop_delegated_service(unit, record)
        self.assertTrue(record['cleanup_confirmed'])
        self.assertIsNone(record['reset_failed_exit_code'])

    def test_delegated_options_do_not_apply_to_discovery(self):
        calls = []
        def run(args, timeout, service_slice=None, service_record=None, environment=None):
            calls.append((args, service_slice))
            discovered = self.discover(args)
            if discovered is not None:
                return discovered
            service_record.update(cleanup_confirmed=True)
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        result, _, _ = self.invoke(['--exact', 'suite::works', '--expected-count', '1',
                                  *self.contract_arguments(default=self.requirement(isolation='delegated'))], run)
        self.assertEqual(result, 0)
        self.assertTrue(all(service is None for args, service in calls if '--list' in args))
        self.assertEqual([service for args, service in calls if '--list' not in args], ['app.slice'])
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), '--service-slice', 'app.slice'])
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            self.parse_arguments([str(self.binary), *self.contract_arguments(default=self.requirement(isolation='delegated')), '--service-slice', '../unsafe'])

    def test_absent_unknown_launch_cannot_confirm_before_late_manager_registration(self):
        unit = 'tidepool-libtest-late.service'
        record = {}
        def absent(args, **_kwargs):
            return completed_process(args, 5 if 'stop' in args else 1,
                                                'LoadState=not-found\nActiveState=inactive\n', '')
        with patch.object(runner.subprocess, 'run', side_effect=absent):
            runner.stop_delegated_service(unit, record)
        self.assertFalse(record['cleanup_confirmed'])
        self.assertIn('queued start', record['cleanup_error'])
        late = f'Id={unit}\nLoadState=loaded\nTransient=yes\nInvocationID={"ab" * 16}\n'
        with patch.object(runner.subprocess, 'run', return_value=completed_process(
                [], 0, late, '')):
            runner.observe_delegated_admission(unit, record, runner.threading.Event())
        self.assertEqual(record['manager_admission']['Id'], unit)
        self.assertFalse(record['cleanup_confirmed'], 'late registration requires a new exact stop')
        with patch.object(runner.subprocess, 'run', return_value=completed_process(
                [], 0, 'LoadState=loaded\nActiveState=inactive\n', '')):
            runner.stop_delegated_service(unit, record)
        self.assertTrue(record['cleanup_confirmed'])

    def test_successful_delegated_launcher_is_not_signalled_after_reaping(self):
        class Process:
            pid = 781236
            stdout = None
            stderr = None
            returncode = 0
            def communicate(self, timeout=None):
                return 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', ''
        with patch.object(runner.subprocess, 'Popen', return_value=Process()), \
             patch.object(runner, 'observe_delegated_admission'), \
             patch.object(runner, 'stop_delegated_service'), \
             patch.object(runner.os, 'killpg') as kill:
            runner.execute(['fake-libtest'], 2, 'app.slice', {})
        kill.assert_not_called()

    def test_successful_wait_fences_fast_collected_unit_without_invocation_poll(self):
        for exit_code, query_exit, expected in ((0, 0, True), (1, 0, False), (0, 1, False)):
            with self.subTest(exit_code=exit_code, query_exit=query_exit):
                class Process:
                    pid = 781237
                    stdout = None
                    stderr = None
                    returncode = exit_code
                    def communicate(self, timeout=None):
                        return 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', ''
                def control(args, **kwargs):
                    return completed_process(args, 5 if 'stop' in args else query_exit,
                        'LoadState=not-found\nActiveState=inactive\n', '')
                record = {'manager_wait_success': True, 'launcher_wait_exit_code': 0,
                          'manager_admission': {'Id': 'previous-unit.service'}}
                with patch.object(runner.subprocess, 'Popen', return_value=Process()), \
                     patch.object(runner, 'observe_delegated_admission'), \
                     patch.object(runner.subprocess, 'run', side_effect=control):
                    result = runner.execute(['fake-libtest'], 2, 'app.slice', record)
                self.assertNotIn('manager_admission', record)
                self.assertEqual(record['manager_wait_success'], exit_code == 0)
                self.assertEqual(record['launcher_wait_exit_code'], exit_code)
                self.assertEqual(result.cleanup_confirmed, expected)
        # Timeout/reap may race with a successful launcher exit, but incomplete
        # wait communication is not evidence that the manager's job settled.
        record = {}
        process = Process()
        process.returncode = 0
        with patch.object(runner.subprocess, 'Popen', return_value=process), \
             patch.object(process, 'communicate', side_effect=[
                 subprocess.TimeoutExpired(['fake-libtest'], 2), ('', '')]), \
             patch.object(runner.time, 'monotonic', side_effect=[0, 0, 2]), \
             patch.object(runner, 'observe_delegated_admission'), \
             patch.object(runner.subprocess, 'run', side_effect=control), \
             self.assertRaises(subprocess.TimeoutExpired):
            runner.execute(['fake-libtest'], 2, 'app.slice', record)
        self.assertNotIn('manager_wait_success', record)
        self.assertFalse(record['cleanup_confirmed'])

    def test_fast_failed_service_stays_observable_until_exact_cleanup(self):
        admitted = runner.threading.Event()
        state_queries = 0
        calls = []

        class Process:
            pid = 781238
            stdout = None
            stderr = None
            returncode = 101

            def communicate(self, timeout=None):
                if not admitted.wait(2):
                    raise AssertionError('failed unit was collected before admission observation')
                return 'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', ''

        def control(args, **_kwargs):
            nonlocal state_queries
            calls.append(args)
            if '--property=InvocationID' in args:
                unit = args[-1]
                admitted.set()
                return completed_process(args, 0,
                    f'Id={unit}\nLoadState=loaded\nTransient=yes\nInvocationID={"ab" * 16}\n', '')
            if 'stop' in args:
                return completed_process(args, 0, '', '')
            if 'reset-failed' in args:
                return completed_process(args, 0, '', '')
            state_queries += 1
            state = ('LoadState=loaded\nActiveState=failed\n' if state_queries == 1
                     else 'LoadState=not-found\nActiveState=inactive\n')
            return completed_process(args, 0, state, '')

        record = {}
        with patch.object(runner.subprocess, 'Popen', return_value=Process()) as spawn, \
             patch.object(runner.subprocess, 'run', side_effect=control):
            result = runner.execute(['fake-libtest'], 2, 'app.slice', record)

        command = spawn.call_args.args[0]
        self.assertIn('--wait', command)
        self.assertNotIn('--collect', command)
        self.assertEqual(result.returncode, 101)
        self.assertTrue(result.cleanup_confirmed)
        self.assertFalse(record['manager_wait_success'])
        self.assertEqual(record['launcher_wait_exit_code'], 101)
        self.assertEqual(record['manager_admission']['InvocationID'], 'ab' * 16)
        self.assertEqual(record['reset_failed_exit_code'], 0)
        self.assertEqual(record['state'], {'LoadState': 'not-found', 'ActiveState': 'inactive'})
        unit = record['unit']
        self.assertTrue(all(args[-1] == unit for args in calls))

    def test_final_admission_observation_catches_failure_after_initial_not_found(self):
        first_query = runner.threading.Event()
        observer_finished = []
        calls = []
        admission_queries = 0
        state_queries = 0
        final_observations = []

        class Process:
            pid = 781239
            stdout = None
            stderr = None
            returncode = 101

            def communicate(self, timeout=None):
                if not first_query.wait(2):
                    raise AssertionError('observer did not perform its initial query')
                return 'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', ''

        def control(args, **_kwargs):
            nonlocal admission_queries
            nonlocal state_queries
            calls.append(args)
            if '--property=InvocationID' in args:
                admission_queries += 1
                if admission_queries == 1:
                    first_query.set()
                    if not observer_finished[0].wait(2):
                        raise AssertionError('polling query was not stopped before its reply')
                    return completed_process(args, 1,
                        'LoadState=not-found\nActiveState=inactive\n', '')
                unit = args[-1]
                return completed_process(args, 0,
                    f'Id={unit}\nLoadState=loaded\nTransient=yes\nInvocationID={"ab" * 16}\n', '')
            if 'stop' in args or 'reset-failed' in args:
                return completed_process(args, 0, '', '')
            state_queries += 1
            if state_queries == 1:
                return completed_process(args, 0,
                    'LoadState=loaded\nActiveState=failed\n', '')
            return completed_process(args, 0,
                'LoadState=not-found\nActiveState=inactive\n', '')

        observe = runner.observe_delegated_admission
        def observe_with_completion(unit, record, finished, final=False):
            if not final:
                observer_finished.append(finished)
            final_observations.append(final)
            return observe(unit, record, finished, final)

        record = {}
        with patch.object(runner.subprocess, 'Popen', return_value=Process()), \
             patch.object(runner, 'observe_delegated_admission', side_effect=observe_with_completion), \
             patch.object(runner.subprocess, 'run', side_effect=control):
            result = runner.execute(['fake-libtest'], 2, 'app.slice', record)

        unit = record['unit']
        final_query = next(index for index, args in enumerate(calls)
                           if '--property=InvocationID' in args and index > 0)
        stop = next(index for index, args in enumerate(calls) if 'stop' in args)
        self.assertEqual(admission_queries, 2)
        self.assertEqual(final_observations, [False, True])
        self.assertLess(final_query, stop)
        self.assertEqual(record['manager_admission']['Id'], unit)
        self.assertTrue(result.cleanup_confirmed)
        self.assertEqual(record['reset_failed_exit_code'], 0)

    def test_interrupted_launched_future_retains_unconfirmed_service_receipt(self):
        retained = Path(self.tmp.name) / 'interrupted'
        starts = []
        def run(args, timeout, service_slice=None, service_record=None, environment=None):
            discovered = self.discover(args)
            if discovered is not None:
                return discovered
            starts.append(args[2])
            service_record.update(unit='tidepool-libtest-pending.service',
                                  cleanup_confirmed=False, cleanup_error='launch admission unknown')
            runner._signal_active_processes(signal.SIGTERM, None)
            raise runner.RunnerInterrupted(signal.SIGTERM)
        result, _, _ = self.invoke(['--exact', 'suite::works', '--exact', 'suite::also_works',
            '--expected-count', '2', '--jobs', '1', *self.contract_arguments(default=self.requirement(isolation='delegated')),
            '--output-dir', str(retained)], run)
        self.assertEqual(result, 128 + signal.SIGTERM)
        self.assertEqual(starts, ['suite::works'])
        records = [json.loads(path.read_text()) for path in retained.glob('*.json')]
        self.assertEqual(len(records), 1)
        self.assertFalse(records[0]['passed'])
        execution = records[0]['execution']
        self.assertEqual(execution['status'], 'interrupted')
        self.assertIsNone(execution['executed_test_count'])
        self.assertEqual(execution['delegated_service']['unit'], 'tidepool-libtest-pending.service')
        self.assertFalse(execution['delegated_service']['cleanup_confirmed'])
        runner.INTERRUPT_SIGNAL = None

    def test_timeout_preserves_actual_partial_libtest_count_without_passing(self):
        record = {}
        with patch.object(runner, 'execute', side_effect=subprocess.TimeoutExpired(
                ['fake-libtest'], 2, output='test result: ok. 1 passed; 0 failed; 0 ignored;\n')):
            passed, _, _ = self.run_case(str(self.binary), 'suite::works', False,
                                          2, record, 'app.slice')
        self.assertFalse(passed)
        self.assertEqual(record['status'], 'timeout')
        self.assertIsNone(record['exit_code'])
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['process_execution_count'], 1)

    def test_timeout_bytes_retain_output_and_exact_cleanup_receipt(self):
        retained = Path(self.tmp.name) / 'timeout-bytes'
        def run(args, timeout, service_slice=None, service_record=None, environment=None):
            discovered = self.discover(args)
            if discovered is not None:
                return discovered
            service_record.update(unit='tidepool-libtest-timeout.service',
                                  cleanup_confirmed=False, cleanup_error='launch admission unknown')
            raise subprocess.TimeoutExpired(args, timeout,
                output=b'test result: ok. 1 passed; 0 failed; 0 ignored;\n',
                stderr=b'inherited pipe stalled\xff')
        result, _, _ = self.invoke(['--exact', 'suite::works', '--expected-count', '1',
            *self.contract_arguments(default=self.requirement(isolation='delegated')), '--output-dir', str(retained)], run)
        self.assertEqual(result, 1)
        records = [json.loads(path.read_text()) for path in retained.glob('*.json')]
        self.assertEqual(len(records), 1)
        self.assertFalse(records[0]['passed'])
        execution = records[0]['execution']
        self.assertEqual(execution['status'], 'timeout')
        self.assertEqual(execution['executed_test_count'], 1)
        self.assertIsNone(execution['exit_code'])
        self.assertEqual(execution['delegated_service']['unit'], 'tidepool-libtest-timeout.service')
        self.assertFalse(execution['delegated_service']['cleanup_confirmed'])
        self.assertIn('test result: ok. 1 passed',
            (retained / records[0]['streams']['stdout']['path']).read_text())
        self.assertEqual((retained / records[0]['streams']['stderr']['path']).read_text(),
                         'inherited pipe stalled\ufffd')

    def test_actual_failed_execution_count_is_retained_without_changing_pass_rule(self):
        record = {}
        result = completed_process([], 101,
            'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n', '')
        with patch.object(runner, 'execute', return_value=result):
            passed, _, _ = self.run_case(str(self.binary), 'suite::fails', False, 2, record)
        self.assertFalse(passed)
        self.assertEqual(record['exit_code'], 101)
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['failed_test_count'], 1)
        self.assertGreaterEqual(record['elapsed_ns'], 0)

    def test_zero_execution_and_unknown_timeout_remain_distinct(self):
        record = {}
        result = completed_process([], 0,
            'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n', '')
        with patch.object(runner, 'execute', return_value=result):
            passed, _, _ = self.run_case(str(self.binary), 'suite::absent', False, 2, record)
        self.assertFalse(passed)
        self.assertEqual(record['executed_test_count'], 0)
        with patch.object(runner, 'execute', side_effect=subprocess.TimeoutExpired([], 2)):
            passed, _, _ = self.run_case(str(self.binary), 'suite::hung', False, 2, record)
        self.assertFalse(passed)
        self.assertIsNone(record['exit_code'])
        self.assertIsNone(record['executed_test_count'])
        self.assertEqual(record['status'], 'timeout')

    def invoke(self, arguments, run):
        output = io.StringIO()
        errors = io.StringIO()
        with patch.object(runner, 'execute', side_effect=run), \
             contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            result = self.run_main([str(self.binary), *arguments])
        return result, output.getvalue(), errors.getvalue()

    def discover(self, argv):
        if '--list' not in argv:
            return None
        if '--ignored' in argv:
            return completed_process(argv, 0, self.ignored_tests, '')
        return completed_process(argv, 0, self.all_tests, '')

    def test_passing_output_is_retained_with_explicit_truncation(self):
        retained = Path(self.tmp.name) / 'retained'
        payload = 'witness' * 8 + '\n'
        summary = 'test result: ok. 1 passed; 0 failed; 0 ignored;\n'

        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(argv, 0, payload + summary, 'phase evidence')

        with patch.object(runner, 'OUTPUT_LIMIT', 16):
            result, output, _ = self.invoke([
                '--exact', 'suite::works', '--expected-count', '1',
                '--output-dir', str(retained),
            ], run)
        self.assertEqual(result, 0)
        self.assertIn('PASS suite::works', output)
        records = list(retained.glob('*.json'))
        self.assertEqual(len(records), 1)
        record = json.loads(records[0].read_text())
        self.assertTrue(record['passed'])
        self.assertEqual(record['test'], 'suite::works')
        witness = record['streams']['stdout']
        self.assertTrue(witness['truncated'])
        self.assertEqual(witness['sha256'], hashlib.sha256((payload + summary).encode()).hexdigest())
        self.assertEqual((retained / witness['path']).read_bytes(), (payload + summary).encode()[:16])
        self.assertFalse(record['streams']['stderr']['truncated'])
        self.assertEqual((retained / record['streams']['stderr']['path']).read_text(), 'phase evidence')

    def test_exact_selection_infers_count_and_runs_one_process_per_case(self):
        calls = []

        def run(argv, timeout, environment=None):
            calls.append((argv, timeout))
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', ''
            )

        result, output, errors = self.invoke(
            ['--exact', 'suite::works'], run
        )
        self.assertEqual(result, 0)
        self.assertIn('PASS suite::works', output)
        self.assertIn('1 passed; 0 failed', output)
        self.assertEqual(errors, '')
        test_calls = [argv for argv, _ in calls if '--list' not in argv]
        self.assertEqual(len(test_calls), 1, 'one fresh process must run per selected test')
        self.assertEqual(test_calls[0][1:], ['--exact', 'suite::works', '--nocapture'])

    def test_focused_jobs_default_to_one_and_can_be_overridden(self):
        class Executor:
            def __init__(self, max_workers):
                workers.append(max_workers)

            def __enter__(self):
                return self

            def __exit__(self, *_args):
                return False

            def submit(self, function, *args):
                future = runner.concurrent.futures.Future()
                future.set_result(function(*args))
                return future

            def shutdown(self, wait, cancel_futures):
                self.assert_shutdown = (wait, cancel_futures)

        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', ''
            )

        workers = []
        with patch.object(runner.concurrent.futures, 'ThreadPoolExecutor', Executor):
            result, _, _ = self.invoke(
                ['--exact', 'suite::works', '--exact', 'suite::also_works',
                 '--expected-count', '2'], run
            )
        self.assertEqual(result, 0)
        self.assertEqual(workers, [1])

        workers.clear()
        with patch.object(runner.concurrent.futures, 'ThreadPoolExecutor', Executor):
            result, _, _ = self.invoke(
                ['--exact', 'suite::works', '--exact', 'suite::also_works',
                 '--expected-count', '2', '--jobs', '2'], run
            )
        self.assertEqual(result, 0)
        self.assertEqual(workers, [2])

    def test_jobs_execute_distinct_cases_concurrently(self):
        together = threading.Barrier(2)
        launched = []

        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            launched.append(argv[2])
            together.wait(timeout=2)
            return completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        result, _, errors = self.invoke(
            ['--exact', 'suite::works', '--exact', 'suite::also_works',
             '--expected-count', '2', '--jobs', '2'], run)
        self.assertEqual(result, 0, errors)
        self.assertCountEqual(launched, ['suite::works', 'suite::also_works'])

    def test_execution_contract_requires_exclusive_raw_family_membership(self):
        families = {
            'normal': {**self.requirement(), 'members': {'modules': ['suite'], 'exclude_exact': ['suite::fault']}},
            'fault': {**self.requirement('portable'), 'members': {'exact': ['suite::fault']}}}
        families = {name: {'disposition': 'ordinary', **family} for name, family in families.items()}
        contract = runner.execution_contract.validate_contract({'schema': 1, 'binary': '//test:binary', 'families': families})
        self.assertEqual(runner.execution_contract.validate_discovery(contract, ['suite::works', 'suite::fault']),
                         {'suite::works': 'normal', 'suite::fault': 'fault'})
        families['normal']['members'].pop('exclude_exact')
        families = {name: {'disposition': 'ordinary', **family} for name, family in families.items()}
        contract = runner.execution_contract.validate_contract({'schema': 1, 'binary': '//test:binary', 'families': families})
        with self.assertRaisesRegex(ValueError, 'exactly one family'):
            runner.execution_contract.validate_discovery(contract, ['suite::works', 'suite::fault'])

    def test_execution_contract_requires_coverage_and_refuses_stale_members(self):
        for members, expected in (({'exact': ['suite::works']}, 'exactly one family'),
                                  ({'modules': ['suite'], 'exact': ['suite::absent']}, 'stale members.exact'),
                                  ({'modules': ['suite'], 'exclude_exact': ['suite::absent']}, 'stale members.exclude_exact'),
                                  ({'modules': ['suite'], 'exclude_modules': ['suite::absent']}, 'unused members.exclude_modules'),
                                  ({'modules': ['suite'], 'exclude_modules': ['other']}, 'exclusion module cannot intersect positive membership')):
            arguments = self.contract_arguments(families={'chosen': {**self.requirement(), 'members': members}})
            with patch.object(runner, 'run_one') as execute:
                result, _, errors = self.invoke(arguments + ['--exact', 'suite::works', '--expected-count', '1'],
                    lambda argv, *args, **kwargs: self.discover(argv))
            self.assertEqual(result, 1)
            self.assertIn(expected, errors)
            execute.assert_not_called()

    def test_contract_parser_refuses_invalid_and_duplicate_contract_facts(self):
        baseline = {'schema': 1, 'binary': '//test:binary', 'families': {
            'normal': {**self.requirement(), 'disposition': 'ordinary', 'members': {'all': True}}}}
        mutations = [
            lambda data: data.update(schema=True),
            lambda data: data.update(default={}),
            lambda data: data.update(families={}),
            lambda data: data['families']['normal'].update(compiler={}),
            lambda data: data['families']['normal'].update(compiler='direct'),
            lambda data: data['families']['normal'].update(disposition='ignored'),
            lambda data: data['families']['normal'].pop('disposition'),
            lambda data: data['families']['normal'].update(isolation='shared'),
            lambda data: data['families']['normal'].update(service_slice='app.slice'),
            lambda data: data['families']['normal'].update(resource_env=['INPUT', 'INPUT']),
            lambda data: data['families']['normal'].update(resource_env=['bad=input']),
            lambda data: data['families']['normal'].update(env={'PATH': '/ambient'}),
            lambda data: data['families']['normal'].update(env={'TIDEPOOL_COMPILER_DEPLOYMENT': '/ambient'}),
            lambda data: data['families']['normal'].update(env={'BAD': 7}),
            lambda data: data['families']['normal'].update(env={'BAD': '\0'}),
            lambda data: data['families']['normal'].update(members={'all': 1}),
            lambda data: data['families']['normal'].update(members={'exact': ['suite::one', 'suite::one']}),
            lambda data: data['families']['normal'].update(members={'modules': ['suite::']}),
            lambda data: data['families'].update(other={**self.requirement(), 'members': {'all': True}}),
        ]
        for index, mutation in enumerate(mutations):
            with self.subTest(index=index):
                data = json.loads(json.dumps(baseline))
                mutation(data)
                with self.assertRaises(ValueError):
                    runner.execution_contract.validate_contract(data)
        duplicate = Path(self.tmp.name) / 'duplicate.json'
        duplicate.write_text('{"schema":1,"schema":1,"binary":"//test:binary","families":{}}')
        with self.assertRaisesRegex(ValueError, 'duplicate execution contract key'):
            runner.execution_contract.load_contract(duplicate)

    def test_family_matches_respects_module_boundaries_and_explicit_exclusions(self):
        family = {'members': {'modules': ['suite'], 'exact': ['outside::one'],
                             'exclude_modules': ['suite::fault'], 'exclude_exact': ['suite::excluded']}}
        expected = {'suite::works': True, 'suitex::works': False, 'suite': False,
                    'suite::fault::works': False, 'suite::faulty::works': True,
                    'suite::excluded': False, 'outside::one': True}
        for name, matches in expected.items():
            self.assertEqual(runner.execution_contract.family_matches(family, name), matches)

    def test_packet_parent_uses_canonical_owned_profile_and_requires_fresh_packet(self):
        spec = importlib.util.spec_from_file_location('fixture_packet_parent', SCRIPT.with_name('fixture-packet-parent.py'))
        parent = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(parent)
        packet = Path(self.tmp.name) / 'packet'
        packet.mkdir()
        (packet / 'request.cbor').write_bytes(b'opaque request; the Rust issuer owns its admission')
        requirement = self.requirement('owned-rooted', resources=sorted(runner.ROOTED_COMPILER_RESOURCES))
        contract_args = self.contract_arguments(families={'packet_helpers': {**requirement,
            'disposition': 'support_process', 'members': {'modules': ['module_candidates::fixture_packets::packet_helpers']}}})
        environment = {'TIDEPOOL_CANDIDATE_FIXTURE_PACKET': str(packet),
                       'TIDEPOOL_CANDIDATE_FIXTURE_ISSUER': str(self.binary),
                       'TIDEPOOL_AUTHORED_FIXTURE_CONTRACT': contract_args[1],
                       'LD_PRELOAD': '/unselected-loader'}
        test = 'module_candidates::fixture_packets::packet_helpers::authored'
        with patch.dict(os.environ, environment), patch.object(parent.runner, 'parent_issued_case', return_value=0) as execute:
            self.assertEqual(parent.main([test]), 0)
            self.assertNotIn('LD_PRELOAD', os.environ)
        self.assertEqual(execute.call_args.args, (str(self.binary), test,
            runner.execution_contract.validate_requirement(requirement), packet / 'authored-producer-run'))
        (packet / 'completion.cbor').write_bytes(b'old completion')
        with patch.dict(os.environ, environment), patch.object(parent.runner, 'parent_issued_case') as execute, \
             self.assertRaisesRegex(ValueError, 'fresh request-bearing packet'):
            parent.main([test])
        execute.assert_not_called()

    def test_parent_issued_cancellation_oracle_detects_disabled_process_group_cleanup(self):
        def gone(pid):
            try:
                os.kill(pid, 0)
                return False
            except ProcessLookupError:
                return True
        outcomes = []
        for mutate in (False, True):
            root = Path(self.tmp.name) / ('physical-parent-' + str(mutate))
            root.mkdir()
            descendant = root / 'descendant.pid'
            leader = root / 'leader.pid'
            binary = root / 'local-support-child'
            binary.write_text('#!' + sys.executable + '\n' +
                'import os,pathlib,subprocess,sys,time\n' +
                f'pathlib.Path({str(leader)!r}).write_text(str(os.getpid()))\n' +
                'child=subprocess.Popen([sys.executable,"-c","import time;time.sleep(60)"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)\n' +
                f'pathlib.Path({str(descendant)!r}).write_text(str(child.pid))\n' +
                'time.sleep(60)\n')
            binary.chmod(0o700)
            launch = ('import importlib.util,sys\n' +
                f'spec=importlib.util.spec_from_file_location("issued_runtime",{str(SCRIPT)!r})\n' +
                'runtime=importlib.util.module_from_spec(spec);spec.loader.exec_module(runtime)\n' +
                ('runtime._kill_group=lambda _pid:None\n' if mutate else '') +
                f'sys.exit(runtime.parent_issued_case({str(binary)!r},"support_child",{self.requirement()!r},{str(root / "results")!r}))\n')
            process = subprocess.Popen([sys.executable, '-c', launch], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            child_pid = group_pid = None
            try:
                deadline = time.monotonic() + 3
                while not descendant.exists():
                    self.assertIsNone(process.poll(), 'issued parent exited before child context')
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.005)
                child_pid = int(descendant.read_text())
                group_pid = int(leader.read_text())
                process.send_signal(signal.SIGTERM)
                deadline = time.monotonic() + .75
                while not gone(child_pid) and time.monotonic() < deadline:
                    time.sleep(.005)
                outcomes.append(gone(child_pid))
                if not mutate:
                    stdout, stderr = process.communicate(timeout=3)
                    self.assertEqual(process.returncode, 128 + signal.SIGTERM, (stdout, stderr))
            finally:
                if group_pid is not None:
                    try:
                        os.killpg(group_pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                if process.poll() is None:
                    try:
                        process.communicate(timeout=3)
                    except subprocess.TimeoutExpired:
                        process.kill()
                process.communicate(timeout=3)
        self.assertEqual(outcomes, [True, False], 'the cancellation oracle must reject disabled cleanup')

    def test_public_support_and_implicit_manual_families_refuse_before_any_child(self):
        for disposition, selected_family in (('support_process', None), ('support_process', 'explicit'),
                                              ('manual_measurement', None)):
            arguments = self.contract_arguments(families={'explicit': {
                **self.requirement(), 'disposition': disposition, 'members': {'all': True}}}, family=selected_family)
            calls = []
            def execute(argv, *args, **kwargs):
                calls.append(argv)
                return self.discover(argv)
            for mode in ([], ['--list']):
                with self.subTest(disposition=disposition, selected_family=selected_family, mode=mode):
                    result, _, errors = self.invoke(arguments + mode, execute)
                    self.assertEqual(result, 1)
                    self.assertIn(disposition, errors)
                    self.assertEqual(calls, [], 'public refusal must precede even discovery children')

    def test_stale_positive_modules_and_root_module_refuse_at_actual_discovery(self):
        for members in ({'modules': ['suite', 'stale']}, {'root_module': True}):
            arguments = self.contract_arguments(families={'chosen': {**self.requirement(), 'members': members}})
            with self.subTest(members=members), patch.object(runner, 'run_one') as execute:
                result, _, errors = self.invoke(arguments, lambda argv, *args, **kwargs: self.discover(argv))
            self.assertEqual(result, 1)
            self.assertIn('stale members.', errors)
            execute.assert_not_called()

    def test_portable_derives_direct_marker_and_scrubs_ambient_daemon_coordinates(self):
        resources = self.owned_service_resources()
        for compiler in ('none', 'portable', 'rooted', 'owned-rooted'):
            selected = resources if compiler in ('rooted', 'owned-rooted') else {}
            with self.subTest(compiler=compiler), patch.dict(os.environ, {
                    'TIDEPOOL_EXTRACT_NO_DAEMON': 'ambient',
                    'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/ambient/compiler.sock',
                    'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT': 'ambient', **selected}):
                runner.resolve_resource_environment(selected)
                requirement = runner.execution_contract.validate_requirement(self.requirement(compiler, resources=selected))
                environment = runner.project_family_environment(requirement, selected)
            self.assertEqual(environment.get('TIDEPOOL_EXTRACT_NO_DAEMON'), '1' if compiler == 'portable' else None)
            self.assertNotIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', environment)
            self.assertNotIn('TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT', environment)

    def test_real_portable_child_observes_derived_direct_marker_without_ambient_socket(self):
        observed = Path(self.tmp.name) / 'portable-selection.json'
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import json,os,pathlib\n' +
            f'pathlib.Path({str(observed)!r}).write_text(json.dumps({{key:os.environ.get(key) for key in ["TIDEPOOL_EXTRACT_NO_DAEMON","TIDEPOOL_EXTRACT_DAEMON_SOCKET","TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT"]}}))\n' +
            'print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n')
        self.binary.chmod(0o700)
        with patch.dict(os.environ, {'TIDEPOOL_EXTRACT_NO_DAEMON': 'ambient',
                'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/ambient/compiler.sock',
                'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT': 'ambient'}):
            passed, stdout, stderr = runner.run_one(str(self.binary), 'portable_child', False, 2,
                execution_requirement=self.requirement('portable'))
        self.assertTrue(passed, (stdout, stderr))
        self.assertEqual(json.loads(observed.read_text()), {'TIDEPOOL_EXTRACT_NO_DAEMON': '1',
            'TIDEPOOL_EXTRACT_DAEMON_SOCKET': None, 'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT': None})

    def test_known_compiler_source_environment_is_scrubbed_unless_explicitly_bound(self):
        keys = ('TIDEPOOL_PRELUDE_DIR', 'TIDEPOOL_HASKELL_ACTORS_DIR', 'TIDEPOOL_GHC')
        for selected in (False, True):
            resources = {key: self.tmp.name for key in keys} if selected else {}
            with self.subTest(selected=selected), patch.dict(os.environ, {key: '/ambient/unknown' for key in keys}):
                os.environ.update(resources)
                runner.resolve_resource_environment(resources)
                environment = runner.project_family_environment(runner.execution_contract.validate_requirement(
                    self.requirement(resources=resources)), resources)
            self.assertEqual({key: environment.get(key) for key in keys},
                             resources if selected else {key: None for key in keys})

    def test_root_module_selector_matches_only_unqualified_rust_tests(self):
        family = {'members': {'root_module': True}}
        for name, expected in (('finite_control', True), ('rooted_controls::service', False),
                               ('rooted_controls::process_helpers::child', False)):
            with self.subTest(name=name):
                self.assertEqual(runner.execution_contract.family_matches(family, name), expected)

    def test_root_module_selector_requires_literal_true(self):
        for value in (False, 0, 1, 'true', None):
            with self.subTest(value=value):
                arguments = self.contract_arguments(families={
                    'finite': {**self.requirement(), 'members': {'root_module': value}}})
                with self.assertRaisesRegex(ValueError, 'members.root_module must be true'):
                    runner.execution_contract.load_contract(arguments[1])

    def test_root_and_child_modules_have_exclusive_raw_family_coverage(self):
        families = {
            'finite': {**self.requirement('portable'), 'members': {'root_module': True}},
            'rooted': {**self.requirement('rooted'), 'members': {
                'modules': ['rooted_controls'], 'exclude_modules': ['rooted_controls::process_helpers']}},
            'helper': {**self.requirement(), 'disposition': 'support_process',
                       'members': {'modules': ['rooted_controls::process_helpers']}}}
        arguments = self.contract_arguments(families=families)
        contract = runner.execution_contract.load_contract(arguments[1])
        names = ['finite_control', 'rooted_controls::service', 'rooted_controls::process_helpers::child']
        self.assertEqual(runner.execution_contract.validate_discovery(contract, names), {
            'finite_control': 'finite', 'rooted_controls::service': 'rooted',
            'rooted_controls::process_helpers::child': 'helper'})
        contract['families']['rooted']['members']['exclude_modules'] = []
        with self.assertRaisesRegex(ValueError, 'exactly one family'):
            runner.execution_contract.validate_discovery(contract, names)

    def test_family_discovery_receipt_counts_actual_inventory_and_separates_omitted_roles(self):
        self.all_tests += 'helper_entrypoint: test\n'
        families = {
            'ordinary': {**self.requirement(), 'members': {'exact': ['suite::works', 'suite::ignored']}},
            'manual': {**self.requirement(), 'disposition': 'manual_measurement',
                       'members': {'exact': ['suite::also_works']}},
            'helper': {**self.requirement(), 'disposition': 'support_process', 'members': {'root_module': True}}}
        output_dir = Path(self.tmp.name) / 'discovery-counts'
        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            return discovered if discovered is not None else completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        result, stdout, errors = self.invoke([*self.contract_arguments(families=families, family='ordinary'),
            '--output-dir', str(output_dir)], run)
        self.assertEqual(result, 0, errors)
        receipt = json.loads((output_dir / 'discovery/family-discovery.json').read_text())
        self.assertEqual(receipt['selected_test_count'], 2)
        self.assertEqual(receipt['families'], {
            'ordinary': {'disposition': 'ordinary', 'discovered_count': 2},
            'manual': {'disposition': 'manual_measurement', 'discovered_count': 1},
            'helper': {'disposition': 'support_process', 'discovered_count': 1}})
        line = next(line for line in stdout.splitlines() if line.startswith('Libtest family discovery: '))
        self.assertEqual(json.loads(line.removeprefix('Libtest family discovery: ')), receipt)
        self.assertEqual(len(list(output_dir.glob('*.json'))), 2, 'discovery metadata must not resemble a case result')

    def test_mixed_launch_requires_named_family_and_does_not_validate_unselected_bindings(self):
        families = {
            'normal': {**self.requirement(), 'members': {'exact': ['suite::works', 'suite::ignored']}},
            'other': {**self.requirement('rooted', resources=['UNBOUND_OTHER_INPUT']),
                      'members': {'exact': ['suite::also_works']}}}
        with patch.object(runner, 'execute') as execute:
            result, _, errors = self.invoke(self.contract_arguments(families=families), self.discover)
        self.assertEqual(result, 1)
        self.assertIn('--execution-family normal', errors)
        self.assertIn('--execution-family other', errors)
        execute.assert_not_called()
        launched = []
        def run(argv, timeout, **kwargs):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            launched.append(argv[2])
            return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        result, _, errors = self.invoke(self.contract_arguments(families=families, family='normal'), run)
        self.assertEqual(result, 0, errors)
        self.assertCountEqual(launched, ['suite::works', 'suite::ignored'])

    def test_owner_selections_cannot_be_overridden_by_appended_argv(self):
        arguments = self.contract_arguments(default=self.requirement())
        for extra in (arguments, ['--execution-family', 'fixture', '--execution-family', 'fixture'],
                      ['--declared-exact', 'suite::works', '--declared-count', '1', '--declared-count', '2']):
            with self.subTest(extra=extra), patch.object(runner, 'execute') as execute, \
                 contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.run_main([str(self.binary), *arguments, *extra])
            execute.assert_not_called()

    def test_alias_cardinality_is_checked_before_public_subset_filter(self):
        launched = []
        def run(argv, timeout, **kwargs):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            launched.append(argv[2])
            return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        alias = ['--declared-exact', 'suite::works', '--declared-exact', 'suite::also_works']
        for count, expected in (('2', 0), ('3', 1)):
            launched.clear()
            result, _, errors = self.invoke([*alias, '--declared-count', count,
                '--exact', 'suite::works', '--expected-count', '1'], run)
            self.assertEqual(result, expected, errors)
            self.assertEqual(launched, ['suite::works'] if expected == 0 else [])
        result, _, errors = self.invoke(['--declared-exact', 'suite::works', '--declared-count', '1',
            '--exact', 'suite::also_works', '--expected-count', '1'], run)
        self.assertEqual(result, 1)
        self.assertIn('outside selected family or alias', errors)

    def test_public_exact_and_declared_alias_refuse_other_family(self):
        families = {
            'normal': {**self.requirement(), 'members': {'exact': ['suite::works', 'suite::ignored']}},
            'other': {**self.requirement(), 'members': {'exact': ['suite::also_works']}}}
        for selection in (['--exact', 'suite::also_works', '--expected-count', '1'],
                          ['--declared-exact', 'suite::also_works', '--declared-count', '1']):
            with patch.object(runner, 'run_one') as execute:
                result, _, errors = self.invoke([*self.contract_arguments(families=families, family='normal'),
                                                *selection], lambda argv, *args, **kwargs: self.discover(argv))
            self.assertEqual(result, 1)
            self.assertIn('outside selected family', errors)
            execute.assert_not_called()

    def test_list_uses_discovered_family_alias_and_exact_selection_without_launch(self):
        resources = [*runner.ROOTED_COMPILER_RESOURCES, 'TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT']
        families = {
            'owned': {**self.requirement('owned-rooted', resources=resources),
                      'members': {'exact': ['suite::works', 'suite::ignored']}},
            'other': {**self.requirement(), 'members': {'exact': ['suite::also_works']}}}
        directory = Path(self.tmp.name) / 'unused'
        arguments = [*self.contract_arguments(families=families, family='owned'),
                     *[word for key in resources for word in ('--resource-env', key)],
                     '--list', '--output-dir', str(directory)]
        alias = ['--declared-exact', 'suite::ignored', '--declared-count', '1']
        with patch.dict(os.environ, {key: '/missing' for key in resources}), \
             patch.object(runner, 'run_one') as launch:
            for selection, expected in (
                    ([], 'suite::works: test\nsuite::ignored: test\n'),
                    (alias, self.ignored_tests),
                    (['--ignored'], self.ignored_tests),
                    (['--exact', 'suite::works'], 'suite::works: test\n')):
                with self.subTest(selection=selection):
                    result, output, errors = self.invoke(
                        arguments + selection, lambda argv, timeout: self.discover(argv))
                    self.assertEqual(result, 0, errors)
                    self.assertEqual(output, expected)
            for selection, reason in (
                    (alias + ['--exact', 'suite::works'], 'outside selected family or alias'),
                    (['--expected-count', '3'], 'expected 3 selected tests'),
                    (['--exact', 'suite::absent'], 'not discovered')):
                with self.subTest(selection=selection):
                    result, output, errors = self.invoke(
                        arguments + selection, lambda argv, timeout: self.discover(argv))
                    self.assertEqual(result, 1)
                    self.assertIn(reason, errors)
                    self.assertEqual(output, '')
            launch.assert_not_called()
            self.assertFalse(directory.exists())

    def test_family_rejects_unexpected_resource_bindings(self):
        with patch.object(runner, 'execute') as execute:
            result, _, errors = self.invoke([*self.contract_arguments(default=self.requirement()),
                                             '--resource-env', 'UNEXPECTED'], self.discover)
        self.assertEqual(result, 1)
        self.assertIn("unexpected ['UNEXPECTED']", errors)
        execute.assert_not_called()

    def test_real_selected_family_executes_only_its_alias_subset_with_exact_environment(self):
        result_file = Path(self.tmp.name) / 'selected-environment.json'
        selected_input = Path(self.tmp.name) / 'selected-input'
        selected_input.write_text('selected')
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import json, os, pathlib, sys\n' +
            'if "--list" in sys.argv:\n' +
            '    assert os.environ["FLAVOR"] == "chosen"\n' +
            '    print("suite::ignored: test" if "--ignored" in sys.argv else "suite::works: test\\nsuite::also_works: test\\nsuite::ignored: test")\n' +
            'else:\n' +
            '    pathlib.Path(os.environ["RESULT_FILE"]).write_text(json.dumps({key: os.environ.get(key) for key in ["FLAVOR", "SELECTED_INPUT", "UNBOUND_OTHER_INPUT", "OTHER_CONTROL"]}))\n' +
            '    print("test result: ok. 1 passed; 0 failed; 0 ignored;")\n')
        self.binary.chmod(0o700)
        families = {
            'chosen': {**self.requirement(resources=['SELECTED_INPUT'], env={
                'RESULT_FILE': str(result_file), 'FLAVOR': 'chosen'}),
                'members': {'exact': ['suite::works', 'suite::ignored']}},
            'other': {**self.requirement(resources=['UNBOUND_OTHER_INPUT'], env={'OTHER_CONTROL': 'other'}),
                      'members': {'exact': ['suite::also_works']}}}
        arguments = [str(self.binary), *self.contract_arguments(families=families, family='chosen'),
                     '--resource-env', 'SELECTED_INPUT', '--declared-exact', 'suite::works', '--declared-count', '1']
        output, errors = io.StringIO(), io.StringIO()
        with patch.dict(os.environ), contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            result = self.run_main([*arguments, '--list'])
        self.assertEqual(result, 0, errors.getvalue())
        self.assertEqual(output.getvalue(), 'suite::works: test\n')
        self.assertFalse(result_file.exists())

        output, errors = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, {'SELECTED_INPUT': str(selected_input),
                                    'UNBOUND_OTHER_INPUT': '/ambient/missing', 'OTHER_CONTROL': 'ambient'}), \
             contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            result = self.run_main([*arguments, '--exact', 'suite::works'])
        self.assertEqual(result, 0, errors.getvalue())
        self.assertEqual(json.loads(result_file.read_text()), {'FLAVOR': 'chosen', 'SELECTED_INPUT': str(selected_input),
                                                              'UNBOUND_OTHER_INPUT': None, 'OTHER_CONTROL': None})
        self.assertIn('1 passed; 0 failed', output.getvalue())

    def test_contract_trace_settings_are_applied_before_profile_selection(self):
        root = Path(self.tmp.name) / 'family-trace'
        record = {}
        family = self.requirement(env={'TIDEPOOL_TEST_TRACE_PROFILE': 'full'})
        with patch.object(runner, 'execute', return_value=completed_process([], 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')) as execute:
            passed, _, _ = runner.run_one(str(self.binary), 'suite::works', False, 2, record, family,
                                         artifact_root=root, retain_artifacts=True)
        self.assertTrue(passed)
        self.assertEqual(record['trace_profile'], 'full')
        self.assertEqual(execute.call_args.kwargs['environment']['TIDEPOOL_TIMING'], '1')
        self.assertEqual(json.loads((root / 'case.json').read_text())['trace_profile'], 'full')

    def test_conflicting_family_trace_profile_refuses_before_discovery(self):
        family = self.requirement(env={'TIDEPOOL_TEST_TRACE_PROFILE': 'full'})
        with patch.object(runner, 'names') as discover, contextlib.redirect_stderr(io.StringIO()) as errors:
            status = self.run_main([str(self.binary), *self.contract_arguments(default=family),
                '--trace-profile', 'minimal', '--output-dir', str(Path(self.tmp.name) / 'results')])
        self.assertNotEqual(status, 0)
        self.assertIn("family requires trace profile 'full'", errors.getvalue())
        discover.assert_not_called()

    def test_rooted_outer_libtest_does_not_start_a_second_owned_daemon(self):
        resources = self.owned_service_resources()
        for compiler in ('rooted', 'owned-rooted'):
            root = Path(self.tmp.name) / ('outer-' + compiler)
            def run(argv, timeout, **kwargs):
                self.assertEqual('--owned-daemon-run' in argv, compiler == 'owned-rooted')
                if compiler == 'owned-rooted':
                    (root / 'compiler').mkdir()
                    write_owned_service_report(root / 'compiler')
                return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
            with patch.dict(os.environ, resources), patch.object(runner, 'execute', side_effect=run):
                passed, _, errors = self.run_case(str(self.binary), 'suite::works', False, 2,
                    artifact_root=root, compiler=compiler, declared_resources=resources)
            self.assertTrue(passed, errors)

    def test_rooted_family_refuses_selected_loader_bindings_but_not_unused_portable_family(self):
        resources = self.owned_service_resources()
        family = {**self.requirement('rooted', resources=resources), 'members': {'all': True}}
        runner.validate_family_resources(family, list(resources))
        for loader in ('LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES'):
            selected = [*resources, loader]
            family['resource_env'] = selected
            with self.assertRaisesRegex(RuntimeError, 'refuses generic loader'):
                runner.validate_family_resources(family, selected)

    def test_delegated_family_explicitly_unsets_unselected_manager_coordinates(self):
        requirement = self.requirement(isolation='delegated', env={'CUSTOM_CONTROL': 'chosen'})
        record = {}
        def run(args, timeout, service_slice, service_record, environment=None, declared_resources=()):
            command, _ = runner.delegated_command(args, timeout, service_slice, service_record,
                                                   environment, declared_resources)
            self.assertIn('--setenv=CUSTOM_CONTROL=chosen', command)
            unsets = next(word for word in command if word.startswith('--property=UnsetEnvironment='))
            self.assertIn('OTHER_INPUT', unsets)
            self.assertIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', unsets)
            service_record['cleanup_confirmed'] = True
            return completed_process(args, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, errors = runner.run_one(str(self.binary), 'suite::works', False, 2, record, requirement,
                                               declared_environment=['OTHER_INPUT'])
        self.assertTrue(passed, errors)

    def test_compiler_and_isolation_overrides_are_not_cli_authority(self):
        for arguments in (['--compiler-mode', 'direct'],
                          ['--case-compiler-mode', 'suite::works=owned-resident'],
                          ['--delegated-service'], ['--service-slice', 'app.slice']):
            with self.subTest(arguments=arguments), patch.object(runner, 'execute') as execute, \
                 contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.run_main([str(self.binary), *arguments])
            execute.assert_not_called()

    def test_execution_entrypoint_refuses_missing_contract(self):
        with patch.object(runner, 'execute') as execute, contextlib.redirect_stderr(io.StringIO()), \
             self.assertRaises(SystemExit):
            runner.main([str(self.binary)])
        execute.assert_not_called()

    def test_selected_rooted_cases_require_exact_resources_before_allocation(self):
        resources = self.owned_service_resources()
        for compiler in ('rooted', 'owned-rooted'):
            for missing in resources:
                declared = set(resources) - {missing}
                arguments = self.contract_arguments(default=self.requirement(compiler, resources=declared))
                with self.subTest(compiler=compiler, missing=missing), patch.dict(os.environ, resources), \
                     patch.object(runner, 'run_one') as execute, \
                     patch.object(runner.tempfile, 'mkdtemp') as allocate:
                    result, _, errors = self.invoke([
                        '--exact', 'suite::works', '--expected-count', '1', *arguments,
                        *[word for name in sorted(declared) for word in ('--resource-env', name)]],
                        lambda argv, *args, **kwargs: self.discover(argv))
                self.assertEqual(result, 1)
                self.assertIn(missing, errors)
                execute.assert_not_called()
                allocate.assert_not_called()

    def test_allowances_refuse_nonowned_selected_plan_before_allocation(self):
        for compiler in ('none', 'portable', 'rooted'):
            resources = self.owned_service_resources() if compiler == 'rooted' else {}
            arguments = self.contract_arguments(default=self.requirement(compiler, resources=resources))
            with self.subTest(compiler=compiler), patch.dict(os.environ, resources), \
                 patch.object(runner, 'run_one') as execute:
                result, _, errors = self.invoke([
                    '--exact', 'suite::works', '--expected-count', '1', *arguments,
                    '--foreground-jobs', '2',
                    *[word for name in resources for word in ('--resource-env', name)]],
                    lambda argv, *args, **kwargs: self.discover(argv))
            self.assertEqual(result, 1)
            self.assertIn('require owned-rooted', errors)
            execute.assert_not_called()

    def test_case_timeouts_apply_to_process_and_delegated_watchdog_and_receipt(self):
        retained = Path(self.tmp.name) / 'case-timeouts'
        limits = {}

        def run(argv, timeout, service_slice=None, service_record=None, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            command, _ = runner.delegated_command(argv, timeout, service_slice, service_record)
            self.assertIn(f'--property=RuntimeMaxSec={timeout:g}s', command)
            limits[argv[2]] = timeout
            service_record.update(cleanup_confirmed=True)
            return completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

        result, _, errors = self.invoke(
            ['--exact', 'suite::works', '--exact', 'suite::also_works',
             '--expected-count', '2', '--timeout', '600',
             '--case-timeout', 'suite::works=900', *self.contract_arguments(default=self.requirement(isolation='delegated')),
             '--output-dir', str(retained)], run)
        self.assertEqual(result, 0, errors)
        self.assertEqual(limits, {'suite::works': 900, 'suite::also_works': 600})
        records = [json.loads(path.read_text()) for path in retained.glob('*.json')]
        self.assertEqual({record['test']: record['execution']['timeout_seconds'] for record in records}, limits)

    def test_invalid_case_timeouts_and_nonfinite_default_refuse_before_discovery(self):
        invalid = [
            ['--case-timeout', value] for value in
            ('missing-separator', '=12', 'suite::works=no', 'suite::works=0',
             'suite::works=-1', 'suite::works=nan', 'suite::works=inf')
        ]
        invalid.extend([
            ['--case-timeout', 'suite::works=1', '--case-timeout', 'suite::works=2'],
            ['--timeout', 'nan'], ['--timeout', 'inf'],
        ])
        for arguments in invalid:
            with self.subTest(arguments=arguments), patch.object(runner, 'execute') as execute, \
                 contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.run_main([str(self.binary), *arguments])
            execute.assert_not_called()

    def test_declared_case_timeout_follows_exact_member_through_selection(self):
        contract = self.contract_arguments(default=self.requirement(
            case_timeouts={'suite::works': 1200}))
        for test, overrides, expected in [
                ('suite::works', [], 1200),
                ('suite::also_works', [], 600),
                ('suite::works', ['--case-timeout', 'suite::works=90'], 90)]:
            launched = []

            def run(argv, timeout, environment=None):
                discovered = self.discover(argv)
                if discovered is not None:
                    return discovered
                launched.append((argv[2], timeout))
                return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')

            with self.subTest(test=test, overrides=overrides):
                result, _, errors = self.invoke([
                    '--exact', test, '--expected-count', '1', '--timeout', '600',
                    *overrides, *contract], run)
                self.assertEqual(result, 0, errors)
                self.assertEqual(launched, [(test, expected)])

    def test_declared_case_timeout_requires_a_discovered_member_and_positive_seconds(self):
        for test, seconds, refusal in [
                ('suite::gone', 1200, 'stale case_timeouts'),
                ('suite::also_works', 1200, 'outside family membership'),
                ('suite::works', False, 'positive and finite'),
                ('suite::works', 0, 'positive and finite'),
                ('suite::works', float('inf'), 'positive and finite')]:
            families = {
                'ordinary': {**self.requirement(), 'case_timeouts': {test: seconds},
                             'members': {'modules': ['suite'], 'exclude_exact': ['suite::also_works']}},
                'other': {**self.requirement(), 'members': {'exact': ['suite::also_works']}},
            }
            with self.subTest(test=test, seconds=seconds), patch.object(runner, 'run_one') as execute:
                result, _, errors = self.invoke([
                    '--exact', 'suite::works', '--expected-count', '1',
                    *self.contract_arguments(families=families, family='ordinary')],
                    lambda argv, *args, **kwargs: self.discover(argv))
                self.assertEqual(result, 1)
                self.assertIn(refusal, errors)
                execute.assert_not_called()

    def test_case_timeout_requires_selected_exact_name_before_execution(self):
        launched = []

        def run(argv, timeout, environment=None):
            if '--list' not in argv:
                launched.append(argv)
            return self.discover(argv)

        result, _, errors = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1',
             '--case-timeout', 'suite::also_works=900'], run)
        self.assertEqual(result, 1)
        self.assertIn('case timeout names are not selected', errors)
        self.assertEqual(launched, [])

    def test_overridden_timeout_never_qualifies_a_partial_success(self):
        retained = Path(self.tmp.name) / 'overridden-timeout'

        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            self.assertEqual(timeout, 900)
            raise subprocess.TimeoutExpired(argv, timeout,
                output='test result: ok. 1 passed; 0 failed; 0 ignored;\n')

        result, _, _ = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1',
             '--case-timeout', 'suite::works=900', '--output-dir', str(retained)], run)
        self.assertEqual(result, 1)
        record = json.loads(next(retained.glob('*.json')).read_text())
        self.assertFalse(record['passed'])
        self.assertEqual(record['execution']['timeout_seconds'], 900)
        self.assertEqual(record['execution']['status'], 'timeout')
        self.assertEqual(record['execution']['executed_test_count'], 1)
        self.assertIsNone(record['execution']['exit_code'])

    def test_zero_and_wrong_expected_counts_fail_before_execution(self):
        launched = []

        def run(argv, timeout, environment=None):
            if '--list' not in argv:
                launched.append(argv)
            return self.discover(argv)

        result, _, errors = self.invoke(
            ['--exact', 'suite::absent', '--expected-count', '1'], run
        )
        self.assertEqual(result, 1)
        self.assertIn('exact test names not discovered', errors)
        self.assertEqual(launched, [])

        result, _, errors = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '2'], run
        )
        self.assertEqual(result, 1)
        self.assertIn('expected 2 selected tests, discovered 1', errors)
        self.assertEqual(launched, [])

    def test_zero_expected_count_is_rejected(self):
        with patch.object(sys, 'stderr', io.StringIO()), self.assertRaises(SystemExit):
            self.parse_arguments([
                str(self.binary), '--exact', 'suite::works', '--expected-count', '0'
            ])

    def test_ignored_mode_runs_exact_ignored_test_explicitly(self):
        calls = []

        def run(argv, timeout, environment=None):
            calls.append(argv)
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(
                argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', ''
            )

        result, output, _ = self.invoke(
            ['--exact', 'suite::ignored', '--expected-count', '1', '--ignored'], run
        )
        self.assertEqual(result, 0)
        test_calls = [argv for argv in calls if '--list' not in argv]
        self.assertEqual(len(test_calls), 1)
        self.assertIn('--ignored', test_calls[0])
        self.assertIn('PASS suite::ignored', output)

    def test_family_default_and_exact_selection_run_ignored_members_using_actual_bit(self):
        for selection, expected in (([], ['suite::works', 'suite::also_works', 'suite::ignored']),
                                    (['--exact', 'suite::ignored', '--expected-count', '1'], ['suite::ignored']),
                                    (['--ignored'], ['suite::ignored'])):
            launched = []
            def run(argv, timeout, environment=None):
                discovered = self.discover(argv)
                if discovered is not None:
                    return discovered
                launched.append(argv[2])
                self.assertEqual('--ignored' in argv, argv[2] == 'suite::ignored')
                return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
            result, _, errors = self.invoke(selection, run)
            self.assertEqual(result, 0, errors)
            self.assertCountEqual(launched, expected)

    def test_manual_measurement_explicit_selection_is_independent_of_ignored_bit(self):
        families = {
            'ordinary': {**self.requirement(), 'members': {'exact': ['suite::works', 'suite::ignored']}},
            'explicit': {**self.requirement(), 'disposition': 'manual_measurement',
                         'members': {'exact': ['suite::also_works']}}}
        arguments = self.contract_arguments(families=families, family='explicit')
        contract = runner.execution_contract.load_contract(arguments[1])
        self.assertEqual(runner.execution_contract.resolve_family(contract, 'explicit')['disposition'], 'manual_measurement')
        launched = []
        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            launched.append(argv[2])
            return completed_process(argv, 0, 'test result: ok. 1 passed; 0 failed; 0 ignored;\n', '')
        result, _, errors = self.invoke(arguments, run)
        self.assertEqual(result, 0, errors)
        self.assertEqual(launched, ['suite::also_works'])

    def test_none_and_portable_preserve_explicit_tools_loaders_and_negative_config_inputs(self):
        config = Path(self.tmp.name) / 'negative-service-config.bin'
        config.write_bytes(b'explicit negative configuration input')
        digest = hashlib.sha256(config.read_bytes()).hexdigest()
        config.with_suffix('.sha256').write_text(digest + '\n')
        for compiler in ('none', 'portable'):
            resources = {'TIDEPOOL_EXTRACT': str(self.binary), 'LD_LIBRARY_PATH': self.tmp.name,
                         'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG': str(config)}
            with patch.dict(os.environ, resources):
                runner.resolve_resource_environment(resources)
                requirement = runner.execution_contract.validate_requirement(self.requirement(compiler, resources=resources))
                environment = runner.project_family_environment(requirement, resources)
            self.assertEqual({key: environment[key] for key in resources}, resources)
            self.assertEqual(environment['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256'], digest)
            self.assertNotIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', environment)

    def test_wrong_libtest_summary_fails_even_with_success_exit(self):
        def run(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(
                argv, 0, 'test result: ok. 0 passed; 0 failed; 0 ignored;\n', ''
            )

        result, output, _ = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1'], run
        )
        self.assertEqual(result, 1)
        self.assertIn('FAIL suite::works', output)
        self.assertIn('0 passed; 1 failed', output)

        reached = []
        def child_then_empty_parent(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            reached.append(argv[2])
            return completed_process(
                argv,
                0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n'
                'test result: ok. 0 passed; 0 failed; 0 ignored; 1 measured; 1 filtered out;\n',
                '',
            )

        retained = Path(self.tmp.name) / 'parent-summary'
        result, output, _ = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1',
             '--output-dir', str(retained)], child_then_empty_parent
        )
        self.assertEqual(result, 1)
        self.assertIn('FAIL suite::works', output)
        self.assertEqual(reached, ['suite::works'])
        records = [json.loads(path.read_text()) for path in retained.glob('*.json')]
        self.assertEqual(len(records), 1)
        execution = records[0]['execution']
        self.assertFalse(records[0]['passed'])
        self.assertEqual(execution['status'], 'finished')
        self.assertEqual(execution['exit_code'], 0)
        self.assertEqual(execution['executed_test_count'], 0)
        self.assertEqual(execution['passed_test_count'], 0)
        self.assertEqual(execution['failed_test_count'], 0)

    def test_contradictory_child_and_terminal_summaries_refuse_with_terminal_counts(self):
        record = {}
        reached = []
        def run(args, timeout, environment=None):
            reached.append(args[2])
            return completed_process(args, 0,
                'test result: ok. 1 passed; 0 failed; 0 ignored;\n'
                'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', '')
        with patch.object(runner, 'execute', side_effect=run):
            passed, _, _ = self.run_case(str(self.binary), 'suite::contradiction', False,
                5, record, artifact_root=Path(self.tmp.name) / 'contradictory-summary')
        self.assertFalse(passed)
        self.assertEqual(reached, ['suite::contradiction'])
        self.assertEqual(record['status'], 'finished')
        self.assertEqual(record['exit_code'], 0)
        self.assertEqual(record['executed_test_count'], 1)
        self.assertEqual(record['passed_test_count'], 0)
        self.assertEqual(record['failed_test_count'], 1)

    def test_generated_terminal_summaries_agree_with_independent_sequence_oracle(self):
        # Each producer model explicitly says whether it owns the terminal
        # result. The oracle folds these models, without parsing output text.
        rows = [
            ('ok', True, (True, 1, 0, 0), 'test result: ok. 1 passed; 0 failed; 0 ignored;\n'),
            ('failed', True, (False, 0, 1, 0), 'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n'),
            ('zero', True, (True, 0, 0, 0), 'test result: ok. 0 passed; 0 failed; 0 ignored;\n'),
            ('multiple', True, (True, 2, 0, 0), 'test result: ok. 2 passed; 0 failed; 0 ignored;\n'),
            ('ignored', True, (True, 0, 0, 1), 'test result: ok. 0 passed; 0 failed; 1 ignored;\n'),
            ('ok-with-failure', True, (True, 1, 1, 0), 'test result: ok. 1 passed; 1 failed; 0 ignored;\n'),
            ('failed-with-success', True, (False, 1, 0, 0), 'test result: FAILED. 1 passed; 0 failed; 0 ignored;\n'),
            ('prefixed-child', False, None, 'child output: test result: ok. 1 passed; 0 failed; 0 ignored;\n'),
            ('prefixed-child-failure', False, None, 'child output: test result: FAILED. 0 passed; 1 failed; 0 ignored;\n'),
            ('diagnostic', False, None, 'diagnostic after result\n'),
            ('invalid-tag', True, None, 'test result: UNKNOWN. 1 passed; 0 failed; 0 ignored;\n'),
            ('invalid-count', True, None, 'test result: ok. missing passed; 0 failed; 0 ignored;\n'),
        ]
        histories = itertools.chain.from_iterable(itertools.product(rows, repeat=n) for n in range(3))
        for index, history in enumerate(histories):
            expected = None
            for _, owns_terminal, result, _ in history:
                if owns_terminal:
                    expected = result
            stdout = ''.join(row[3] for row in history)
            self.assertEqual(runner.terminal_summary(stdout), expected)
            self.assertEqual(runner.terminal_summary(stdout.encode()), expected)
            for exit_code, cleanup in itertools.product((0, 101), (False, True)):
                with self.subTest(history=[row[0] for row in history], exit_code=exit_code, cleanup=cleanup):
                    record = {}
                    reached = []
                    def run(args, timeout, environment=None):
                        reached.append(args[2])
                        result = completed_process(args, exit_code, stdout, '')
                        result.cleanup_confirmed = cleanup
                        return result
                    root = Path(self.tmp.name) / f'summary-{index}-{exit_code}-{cleanup}'
                    with patch.object(runner, 'execute', side_effect=run):
                        passed, _, _ = self.run_case(str(self.binary), 'suite::summary', False,
                            5, record, artifact_root=root)
                    self.assertEqual(reached, ['suite::summary'])
                    self.assertEqual(record['status'], 'finished')
                    self.assertEqual(record['exit_code'], exit_code)
                    self.assertEqual(passed, exit_code == 0 and cleanup and expected == (True, 1, 0, 0))
                    self.assertEqual(record['executed_test_count'],
                                     None if expected is None else expected[1] + expected[2])
                    self.assertEqual(record['passed_test_count'], None if expected is None else expected[1])
                    self.assertEqual(record['failed_test_count'], None if expected is None else expected[2])
                    self.assertEqual(record.get('ignored_test_count'), None if expected is None else expected[3])

    def test_test_failure_and_timeout_are_counted(self):
        def fail(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            return completed_process(
                argv, 101, 'test result: FAILED. 0 passed; 1 failed; 0 ignored;\n', 'panic\n'
            )

        result, output, errors = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1'], fail
        )
        self.assertEqual(result, 1)
        self.assertIn('FAIL suite::works', output)
        self.assertIn('panic', errors)

        def timeout(argv, timeout, environment=None):
            discovered = self.discover(argv)
            if discovered is not None:
                return discovered
            self.assertEqual(timeout, 0.01)
            raise subprocess.TimeoutExpired(argv, timeout)

        result, output, _ = self.invoke(
            ['--exact', 'suite::works', '--expected-count', '1', '--timeout', '0.01'],
            timeout,
        )
        self.assertEqual(result, 1)
        self.assertIn('timed out after 0.01s', output)

    def test_real_timeout_kills_and_reaps_the_test_process(self):
        pid_file = Path(self.tmp.name) / 'child.pid'
        code = (
            'import os,time; '
            f"open({str(pid_file)!r}, 'w').write(str(os.getpid())); "
            'time.sleep(60)'
        )
        with self.assertRaises(subprocess.TimeoutExpired):
            runner.execute([sys.executable, '-c', code], 0.1)
        pid = int(pid_file.read_text())
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)

    def test_registration_race_and_repeated_signal_do_not_miss_process(self):
        runner.INTERRUPT_SIGNAL = None

        class Process:
            pid = 781234
            stdout = None
            stderr = None

            def communicate(self, timeout=None):
                return '', ''

        def spawn(*_args, **_kwargs):
            process = Process()
            # Simulate delivery after Popen created the child but before the
            # caller could register its process-group cleanup handle.
            runner._signal_active_processes(signal.SIGTERM, None)
            runner._signal_active_processes(signal.SIGTERM, None)
            return process

        with patch.object(runner.subprocess, 'Popen', side_effect=spawn), \
             patch.object(runner.os, 'killpg') as killpg, \
             self.assertRaises(runner.RunnerInterrupted):
            runner.execute(['fake-test'], 1)
        self.assertGreaterEqual(killpg.call_count, 1)
        runner.INTERRUPT_SIGNAL = None
        runner.ACTIVE_PROCESSES.clear()
        runner.ACTIVE_PROCESS_SNAPSHOT = ()

    def test_runner_signal_during_discovery_kills_process_group(self):
        binary = Path(self.tmp.name) / 'discovery-libtest'
        child_pid_file = Path(self.tmp.name) / 'discovery-child.pid'
        binary.write_text(
            '#!/usr/bin/env python3\n'
            'import subprocess, sys, time\n'
            "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
            f"open({str(child_pid_file)!r}, 'w').write(str(child.pid))\n"
            'time.sleep(60)\n'
        )
        binary.chmod(0o755)
        helper = subprocess.Popen(
            [sys.executable, str(SCRIPT), str(binary), *self.contract_arguments(default=self.requirement())],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        try:
            deadline = time.monotonic() + 5
            while not child_pid_file.exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertTrue(child_pid_file.exists(), 'discovery process never started')
            child_pid = int(child_pid_file.read_text())
            os.kill(helper.pid, signal.SIGTERM)
            stdout, stderr = helper.communicate(timeout=5)
            self.assertEqual(helper.returncode, 128 + signal.SIGTERM, (stdout, stderr))
            self.assertIn('interrupted by signal', stderr)
            self.assert_process_gone(child_pid)
        finally:
            if helper.poll() is None:
                helper.kill()
            helper.communicate(timeout=5)

    def test_runner_signal_with_single_job_does_not_start_queued_case(self):
        binary = Path(self.tmp.name) / 'fake-libtest'
        child_pid_file = Path(self.tmp.name) / 'descendant.pid'
        starts_file = Path(self.tmp.name) / 'starts.txt'
        binary.write_text(
            '#!/usr/bin/env python3\n'
            'import subprocess, sys, time\n'
            "if '--list' in sys.argv and '--ignored' in sys.argv:\n"
            '    raise SystemExit(0)\n'
            "if '--list' in sys.argv:\n"
            "    print('suite::first: test')\n"
            "    print('suite::second: test')\n"
            '    raise SystemExit(0)\n'
            f"open({str(starts_file)!r}, 'a').write(sys.argv[2] + '\\n')\n"
            "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
            f"open({str(child_pid_file)!r}, 'w').write(str(child.pid))\n"
            'time.sleep(60)\n'
        )
        binary.chmod(0o755)
        helper = subprocess.Popen(
            [
                sys.executable,
                str(SCRIPT),
                str(binary),
                *self.contract_arguments(default=self.requirement()),
                '--exact',
                'suite::first',
                '--exact',
                'suite::second',
                '--expected-count',
                '2',
                '--jobs',
                '1',
                '--timeout',
                '30',
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        try:
            deadline = time.monotonic() + 5
            while not child_pid_file.exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertTrue(child_pid_file.exists(), 'selected test process never started')
            child_pid = int(child_pid_file.read_text())
            os.kill(helper.pid, signal.SIGTERM)
            stdout, stderr = helper.communicate(timeout=5)
            self.assertEqual(helper.returncode, 128 + signal.SIGTERM, (stdout, stderr))
            self.assertIn('interrupted by signal', stderr)
            self.assertEqual(starts_file.read_text().splitlines(), ['suite::first'])
            self.assert_process_gone(child_pid)
        finally:
            if helper.poll() is None:
                helper.kill()
            helper.communicate(timeout=5)

    def test_successful_test_leader_kills_pipe_closed_descendant(self):
        binary = Path(self.tmp.name) / 'passing-libtest'
        child_pid_file = Path(self.tmp.name) / 'passing-child.pid'
        binary.write_text(
            '#!/usr/bin/env python3\n'
            'import subprocess, sys\n'
            "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], "
            'stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n'
            f"open({str(child_pid_file)!r}, 'w').write(str(child.pid))\n"
            "print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s')\n"
        )
        binary.chmod(0o755)
        passed, output, errors = self.run_case(str(binary), 'suite::pass', False, 2)
        self.assertTrue(passed, (output, errors))
        self.assert_process_gone(int(child_pid_file.read_text()))

    def assert_process_gone(self, pid):
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return
            time.sleep(0.02)
        self.fail(f'process {pid} survived cleanup')

    def test_discovery_timeout_fails_closed(self):
        def timeout(argv, timeout):
            raise subprocess.TimeoutExpired(argv, timeout)

        result, _, errors = self.invoke([], timeout)
        self.assertEqual(result, 1)
        self.assertIn('libtest selection failed', errors)

    def test_discovery_timeout_reports_original_diagnostics_and_reaps_child(self):
        pid_file = Path(self.tmp.name) / 'discovery.pid'
        self.binary.write_text('#!' + sys.executable + '\n' +
            'import os, pathlib, sys, time\n' +
            f'pathlib.Path({str(pid_file)!r}).write_text(str(os.getpid()))\n' +
            'print("listing started", flush=True)\n' +
            'print("required runtime input unavailable", file=sys.stderr, flush=True)\n' +
            'time.sleep(60)\n')
        self.binary.chmod(0o700)
        errors = io.StringIO()
        with patch.object(runner, 'DISCOVERY_TIMEOUT', 0.5), \
             contextlib.redirect_stderr(errors):
            result = self.run_main([str(self.binary)])
        self.assertEqual(result, 1)
        with self.assertRaises(ProcessLookupError):
            os.kill(int(pid_file.read_text()), 0)
        self.assertFalse(runner.ACTIVE_PROCESSES)
        diagnostic = errors.getvalue()
        self.assertIn('libtest selection failed', diagnostic)
        self.assertIn(str(self.binary), diagnostic)
        self.assertIn('0.5 seconds', diagnostic)
        self.assertIn('listing started', diagnostic)
        self.assertIn('required runtime input unavailable', diagnostic)

    def test_discovery_timeout_bounds_and_decodes_partial_streams(self):
        for binary_streams in (True, False):
            with self.subTest(binary_streams=binary_streams):
                output = b'listing\xff\n'
                stderr = b'root cause\xff\n' + b'x' * 64 + b'outside limit'
                if not binary_streams:
                    output, stderr = (value.decode(errors='replace') for value in (output, stderr))
                def timeout(argv, timeout):
                    raise subprocess.TimeoutExpired(argv, timeout, output=output, stderr=stderr)

                with patch.object(runner, 'OUTPUT_LIMIT', 32):
                    result, _, errors = self.invoke([], timeout)
                self.assertEqual(result, 1)
                self.assertIn('listing\ufffd', errors)
                self.assertIn('root cause\ufffd', errors)
                self.assertIn('stderr truncated to 32 bytes', errors)
                self.assertNotIn('outside limit', errors)

    def test_discovery_and_ignored_inventory_are_validated(self):
        def malformed(argv, timeout):
            if '--ignored' in argv:
                return completed_process(argv, 0, 'suite::absent: test\n', '')
            return completed_process(argv, 0, '2 tests, 0 benchmarks\n', '')

        result, _, errors = self.invoke([], malformed)
        self.assertEqual(result, 1)
        self.assertIn('unexpected libtest discovery output', errors)

        def unmatched_ignored(argv, timeout):
            if '--ignored' in argv:
                return completed_process(argv, 0, 'suite::absent: test\n', '')
            return completed_process(argv, 0, self.all_tests, '')

        result, _, errors = self.invoke([], unmatched_ignored)
        self.assertEqual(result, 1)
        self.assertIn('ignored tests missing from discovery', errors)


if __name__ == '__main__':
    unittest.main()
