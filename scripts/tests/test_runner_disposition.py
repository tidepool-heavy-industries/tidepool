"""Actual local processes exercise result publication and owned-tree disposition."""
import contextlib
import errno
import hashlib
import importlib.util
import io
import json
import os
import shutil
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from scripts.tests.test_buck_isolated_libtest import runner


class RunnerDispositionTests(unittest.TestCase):
    def setUp(self):
        self.files = tempfile.TemporaryDirectory()
        self.addCleanup(self.files.cleanup)
        self.root = Path(self.files.name)
        self.output = self.root / 'results'
        self.external = self.root / 'external'
        self.external.mkdir()
        self.sentinel = self.external / 'keep'
        self.sentinel.write_bytes(b'outside bytes\n')
        self.sentinel.chmod(0o444)
        self.external.chmod(0o755)
        self.baseline = (self.sentinel.read_bytes(), stat.S_IMODE(self.sentinel.stat().st_mode),
                         stat.S_IMODE(self.external.stat().st_mode))
        self.binary = self.root / 'local-libtest'
        self.binary.write_text('#!' + sys.executable + '\n' + '''import os,pathlib,sys,time
if '--list' in sys.argv:
    if '--ignored' not in sys.argv or os.environ.get('PROPTEST_CASES'):
        print('suite::first: test\\nsuite::second: test\\nsuite::third: test')
else:
    root=pathlib.Path(os.environ.get('TIDEPOOL_TEST_ARTIFACT_ROOT',os.environ['TIDEPOOL_COMPILE_CACHE_DIR']))
    deployment=root/'prepared-deployment';deployment.mkdir()
    workspace=deployment/'workspace';workspace.mkdir()
    (workspace/'input').write_bytes(b'private prepared input')
    (workspace/'input').chmod(0o444)
    (workspace/'external-dir').symlink_to(EXTERNAL,target_is_directory=True)
    (workspace/'external-file').symlink_to(SENTINEL)
    os.link(SENTINEL,workspace/'hardlink')
    root.chmod(0o555) if os.environ.get('TEST_READONLY_SIDECAR') else None
    if os.environ.get('TEST_DEEP') and sys.argv[2]=='suite::first':
        deep=workspace
        for _ in range(200):
            deep=deep/'d';deep.mkdir()
    workspace.chmod(0o555);deployment.chmod(0o555)
    if os.environ.get('TEST_CONCURRENT') and sys.argv[2] != 'suite::third':
        shared=pathlib.Path(SHARED);(shared/sys.argv[2].split('::')[1]).touch()
        deadline=time.monotonic()+5
        while not all((shared/name).exists() for name in ('first','second')):
            assert time.monotonic()<deadline, 'other process missing'
            time.sleep(.005)
    if os.environ.get('TEST_WAIT_FOR_PUBLICATION') and sys.argv[2]=='suite::second':
        deadline=time.monotonic()+5
        while not (pathlib.Path(SHARED)/'publication-refused').exists():
            assert time.monotonic()<deadline, 'first publication refusal missing'
            time.sleep(.005)
    if os.environ.get('TEST_WAIT_FOR_RELEASE'):
        shared=pathlib.Path(SHARED);(shared/'case-started').touch()
        deadline=time.monotonic()+10
        while not (shared/'case-release').exists():
            assert time.monotonic()<deadline, 'case release missing'
            time.sleep(.005)
    print('body marker: '+sys.argv[2])
    if 'PROPTEST_CASES' in os.environ:
        print('configured_fresh_cases='+os.environ['PROPTEST_CASES'])
    print('test result: ok. 1 passed; 0 failed; 0 ignored;')
'''.replace('EXTERNAL', repr(str(self.external))).replace('SENTINEL', repr(str(self.sentinel)))
            .replace('SHARED', repr(str(self.root))))
        self.binary.chmod(0o700)
        self.requirement = {'compiler': 'none', 'isolation': 'process', 'resource_env': [], 'env': {}}
        self.contract = self.root / 'execution-contract.json'
        self.contract.write_text(json.dumps({'schema': 1, 'binary': '//test:disposition', 'families': {
            'local': {**self.requirement, 'disposition': 'ordinary', 'members': {'all': True}}}}))
        self.addCleanup(self.restore_private_directories)

    def restore_private_directories(self):
        # Exact test-private directories only; never symlink targets or files.
        for directory, dirs, _ in os.walk(self.root, followlinks=False):
            path = Path(directory)
            if path != self.external:
                path.chmod(stat.S_IMODE(path.stat().st_mode) | 0o700)

    def external_unchanged(self):
        self.assertEqual((self.sentinel.read_bytes(), stat.S_IMODE(self.sentinel.stat().st_mode),
                          stat.S_IMODE(self.external.stat().st_mode)), self.baseline)

    def run_history(self, count=2, jobs=1, retain_artifacts=False, **environment):
        arguments = [str(self.binary), '--execution-contract', str(self.contract), '--expected-count', str(count), '--jobs', str(jobs),
                     '--output-dir', str(self.output)]
        for name in ('first', 'second', 'third')[:count]:
            arguments.extend(['--exact', 'suite::' + name])
        if retain_artifacts:
            arguments.append('--retain-artifacts')
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, environment), contextlib.redirect_stdout(stdout), \
                contextlib.redirect_stderr(stderr):
            code = runner.main(arguments)
        records = [json.loads(p.read_text()) for p in self.output.glob('*.json')]
        self.external_unchanged()
        return code, {r['test']: r for r in records}, stdout.getvalue(), stderr.getvalue()

    def test_reused_output_refuses_without_changing_retained_evidence(self):
        code, records, _, errors = self.run_history(count=1, retain_artifacts=True)
        self.assertEqual(code, 0, errors)
        self.assertTrue(records['suite::first']['passed'])

        def snapshot():
            result = {}
            for path in [self.output, *self.output.rglob('*')]:
                metadata = path.lstat()
                contents = (os.readlink(path) if path.is_symlink() else
                            path.read_bytes() if path.is_file() else None)
                result[str(path.relative_to(self.output))] = (
                    metadata.st_mode, metadata.st_mtime_ns, contents)
            return result

        before = snapshot()
        with patch.object(runner, 'run_one', wraps=runner.run_one) as run_one:
            code, _, _, errors = self.run_history(count=1, retain_artifacts=True)
        self.assertEqual(code, 1)
        self.assertEqual(snapshot(), before)
        self.assertIn('libtest output admission failed:', errors)
        run_one.assert_not_called()

    def test_explicit_empty_output_directory_is_admitted(self):
        self.output.mkdir()
        code, records, _, errors = self.run_history(count=1)
        self.assertEqual(code, 0, errors)
        self.assertTrue(records['suite::first']['passed'])

    def test_concurrent_runner_refuses_claimed_root_before_first_report(self):
        command = [sys.executable, str(Path(runner.__file__)), str(self.binary),
                   '--execution-contract', str(self.contract),
                   '--exact', 'suite::first', '--expected-count', '1',
                   '--output-dir', str(self.output)]
        environment = {**os.environ, 'TEST_WAIT_FOR_RELEASE': '1'}
        with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, env=environment) as first:
            try:
                deadline = time.monotonic() + 10
                while not (self.root / 'case-started').exists():
                    self.assertIsNone(first.poll(), 'first runner exited before its case started')
                    self.assertLess(time.monotonic(), deadline, 'first case did not start')
                    time.sleep(.005)
                self.assertFalse(list(self.output.glob('*.json')))
                refused = subprocess.run(command, capture_output=True, text=True, timeout=10)
                self.assertEqual(refused.returncode, 1, refused.stderr)
                self.assertIn('libtest output admission failed:', refused.stderr)
                self.assertFalse(list(self.output.glob('*.json')))
            finally:
                (self.root / 'case-release').touch()
                stdout, stderr = first.communicate(timeout=10)
        self.assertEqual(first.returncode, 0, stderr)
        self.assertIn('Isolated libtest: 1 passed; 0 failed;', stdout)
        self.assertTrue(self.record('suite::first')['passed'])
        self.external_unchanged()

    def test_persistence_wrapper_uses_receipt_streams_and_preserves_reused_root(self):
        script = Path(runner.__file__).with_name('proptest-persistence.py')
        spec = importlib.util.spec_from_file_location('persistence_wrapper', script)
        wrapper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(wrapper)
        source = self.root / 'property.rs'
        source.write_text('// local wrapper control; no Rust property execution\n')
        output = self.root / 'persistence-results'
        command = [str(script), '--binary', str(self.binary), '--runner', str(Path(runner.__file__)),
                   '--execution-contract', str(self.contract),
                   '--output-dir', str(output)]
        phase = wrapper.PersistenceTests()
        suite = unittest.TestSuite([unittest.FunctionTestCase(
            lambda: phase.phase('suite::first', 'fresh', 0, False))])
        with patch.object(sys, 'argv', command), patch.object(wrapper, 'SOURCE', source), \
             patch.object(unittest.defaultTestLoader, 'loadTestsFromTestCase', return_value=suite), \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(wrapper.main(), 0)

        phase_output = output / 'suite::first' / 'fresh'
        key = hashlib.sha256(b'suite::first').hexdigest()
        report = json.loads((phase_output / f'{key}.json').read_text())
        self.assertTrue(report['passed'])
        self.assertNotEqual(report['streams']['stdout']['path'], f'{key}.stdout.log')
        self.assertTrue((phase_output / 'observations.json').is_file())
        invocation = phase_output / 'invocation.json'
        before = {str(p.relative_to(output)): (p.read_bytes(), p.stat().st_mtime_ns)
                  for p in output.rglob('*') if p.is_file() and not p.is_symlink()}
        with patch.object(sys, 'argv', command), patch.object(wrapper, 'SOURCE', source), \
             patch.object(unittest.defaultTestLoader, 'loadTestsFromTestCase') as load, \
             contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as refused:
            wrapper.main()
        self.assertEqual(refused.exception.code, 2)
        self.assertEqual({str(p.relative_to(output)): (p.read_bytes(), p.stat().st_mtime_ns)
                          for p in output.rglob('*') if p.is_file() and not p.is_symlink()}, before)
        self.assertEqual(json.loads(invocation.read_text())['exit_status'], 0)
        load.assert_not_called()
        self.external_unchanged()

    def test_concurrent_persistence_wrapper_refuses_before_first_phase_report(self):
        script = Path(runner.__file__).with_name('proptest-persistence.py')
        spec = importlib.util.spec_from_file_location('concurrent_persistence_wrapper', script)
        wrapper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(wrapper)
        source = self.root / 'property.rs'
        source.write_text('// local wrapper admission control\n')
        output = self.root / 'persistence-results'
        phase_output = output / 'suite::first' / 'fresh'
        command = [str(script), '--binary', str(self.binary), '--runner', str(Path(runner.__file__)),
                   '--execution-contract', str(self.contract),
                   '--output-dir', str(output)]
        phase = wrapper.PersistenceTests()
        suite = unittest.TestSuite([unittest.FunctionTestCase(
            lambda: phase.phase('suite::first', 'fresh', 0, False))])
        with patch.object(sys, 'argv', command), patch.object(wrapper, 'SOURCE', source), \
             patch.object(unittest.defaultTestLoader, 'loadTestsFromTestCase', return_value=suite) as load, \
             patch.dict(os.environ, TEST_WAIT_FOR_RELEASE='1'), \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()), \
             runner.concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            first = pool.submit(wrapper.main)
            try:
                deadline = time.monotonic() + 10
                while not (self.root / 'case-started').exists():
                    self.assertFalse(first.done(), 'first wrapper exited before its phase started')
                    self.assertLess(time.monotonic(), deadline, 'first phase did not start')
                    time.sleep(.005)
                self.assertFalse(list(phase_output.glob('*.json')))
                with self.assertRaises(SystemExit) as refused:
                    wrapper.main()
                self.assertEqual(refused.exception.code, 2)
                self.assertFalse(list(phase_output.glob('*.json')))
            finally:
                (self.root / 'case-release').touch()
            self.assertEqual(first.result(timeout=10), 0)
            load.assert_called_once()
        self.external_unchanged()

    def record(self, name):
        return json.loads((self.output / (hashlib.sha256(name.encode()).hexdigest() + '.json')).read_text())

    def assert_body_preserved(self, record):
        self.assertEqual(record['execution']['exit_code'], 0)
        self.assertEqual(record['execution']['executed_test_count'], 1)
        self.assertEqual(record['execution']['passed_test_count'], 1)
        self.assertTrue(record['execution']['libtest_passed'])
        stream = (self.output / record['streams']['stdout']['path']).read_bytes()
        self.assertIn(('body marker: ' + record['test']).encode(), stream)
        self.assertEqual(hashlib.sha256(stream).hexdigest(), record['streams']['stdout']['sha256'])

    def test_actual_runner_sealed_tree_publishes_before_disposal_and_runs_next(self):
        remove = runner.remove_owned_tree
        observed = []
        def check(custody):
            key = Path(custody['path']).parent.name
            record = json.loads((self.output / (key + '.json')).read_text())
            self.assert_body_preserved(record)
            self.assertFalse(record['passed'])
            self.assertEqual(record['execution']['disposal']['status'], 'pending')
            observed.append(record['test'])
            return remove(custody)
        with patch.object(runner, 'remove_owned_tree', side_effect=check):
            code, records, _, _ = self.run_history()
        self.assertEqual(code, 0)
        self.assertEqual(len(records), 2)
        self.assertCountEqual(observed, records)
        for record in records.values():
            self.assert_body_preserved(record)
            self.assertTrue(record['passed'])
            self.assertEqual(record['execution']['disposal']['status'], 'removed')
            self.assertFalse(Path(record['execution']['artifact_root']).exists())

    def fail_first_disposal(self, custody):
        if hashlib.sha256(b'suite::first').hexdigest() in custody['path']:
            raise PermissionError(errno.EACCES, 'injected exact disposal refusal', custody['path'])
        return self.remove(custody)

    def test_disposal_refusal_retains_actual_result_and_later_cases(self):
        self.remove = runner.remove_owned_tree
        with patch.object(runner, 'remove_owned_tree', side_effect=self.fail_first_disposal):
            code, records, _, _ = self.run_history()
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 2)
        first = records['suite::first']
        self.assert_body_preserved(first)
        self.assertFalse(first['passed'])
        self.assertEqual(first['execution']['disposal']['status'], 'failed')
        self.assertEqual(first['execution']['disposal']['error']['errno'], errno.EACCES)
        self.assertEqual(first['execution']['artifact_disposition'], 'partially_retained')
        self.assertTrue(records['suite::second']['passed'])

    def test_disposal_and_sidecar_failures_preserve_both_causes_and_continue(self):
        self.remove = runner.remove_owned_tree
        with patch.object(runner, 'remove_owned_tree', side_effect=self.fail_first_disposal):
            code, records, _, _ = self.run_history(TEST_READONLY_SIDECAR='1')
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 2)
        first = records['suite::first']
        self.assert_body_preserved(first)
        self.assertEqual(first['execution']['disposal']['error']['errno'], errno.EACCES)
        self.assertEqual(first['execution']['artifact_record_error']['type'], 'PermissionError')
        self.assertTrue(records['suite::second']['passed'])

    def test_concurrent_disposal_failure_drains_results_and_schedules_tail(self):
        self.remove = runner.remove_owned_tree
        with patch.object(runner, 'remove_owned_tree', side_effect=self.fail_first_disposal):
            code, records, _, _ = self.run_history(3, 2, TEST_CONCURRENT='1')
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 3)
        for record in records.values():
            self.assert_body_preserved(record)
        self.assertEqual(sum(r['passed'] for r in records.values()), 2)

    def test_final_publication_failure_keeps_prior_count_and_drains_existing_case(self):
        replace = runner._replace_result_file
        writes = 0
        first = hashlib.sha256(b'suite::first').hexdigest() + '.json'
        def fail(path, data):
            nonlocal writes
            if path.name == first:
                writes += 1
                if writes == 2:
                    (self.root/'publication-refused').touch()
                    raise OSError(errno.ENOSPC, 'injected final publication failure', str(path))
            return replace(path, data)
        with patch.object(runner, '_replace_result_file', side_effect=fail):
            code, records, _, stderr = self.run_history(3, 2, TEST_CONCURRENT='1', TEST_WAIT_FOR_PUBLICATION='1')
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 2)
        self.assertNotIn('suite::third', records)
        self.assertIn('publication failed', stderr)
        self.assertIn('suite::second', records)
        self.assertTrue(records['suite::second']['passed'])
        self.assert_body_preserved(records['suite::first'])
        self.assertFalse(records['suite::first']['passed'])
        self.assertEqual(records['suite::first']['execution']['disposal']['status'], 'pending')

    def test_disposal_and_final_publication_failure_leave_pending_stream_hashes_valid(self):
        self.remove = runner.remove_owned_tree
        replace = runner._replace_result_file
        first = hashlib.sha256(b'suite::first').hexdigest() + '.json'
        writes = 0
        def fail(path, data):
            nonlocal writes
            if path.name == first:
                writes += 1
                if writes == 2:
                    raise OSError(errno.ENOSPC, 'injected final publication failure', str(path))
            return replace(path, data)
        with patch.object(runner, 'remove_owned_tree', side_effect=self.fail_first_disposal), \
                patch.object(runner, '_replace_result_file', side_effect=fail):
            code, records, _, _ = self.run_history()
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 1)
        pending = records['suite::first']
        self.assertFalse(pending['passed'])
        self.assert_body_preserved(pending)
        self.assertEqual(pending['execution']['disposal']['status'], 'pending')
        for stream in pending['streams'].values():
            data = (self.output / stream['path']).read_bytes()
            self.assertEqual(len(data), stream['retained_bytes'])
            self.assertEqual(hashlib.sha256(data).hexdigest(), stream['sha256'])

    def test_deep_tree_failure_is_retained_and_next_case_runs(self):
        remove = runner.remove_owned_tree
        def shallow_stack(custody):
            limit = sys.getrecursionlimit()
            try:
                sys.setrecursionlimit(80)
                return remove(custody)
            finally:
                sys.setrecursionlimit(limit)
        with patch.object(runner, 'remove_owned_tree', side_effect=shallow_stack):
            code, records, _, _ = self.run_history(TEST_DEEP='1')
        self.assertEqual(code, 1)
        self.assertEqual(len(records), 2)
        first = records['suite::first']
        self.assert_body_preserved(first)
        self.assertFalse(first['passed'])
        self.assertEqual(first['execution']['disposal']['error']['type'], 'RecursionError')
        self.assertTrue(records['suite::second']['passed'])

    def owned_directory(self, name='private'):
        directory = self.root / name
        directory.mkdir(mode=0o700)
        return directory, runner.disposable_tree_custody(directory)

    def test_search_only_ancestor_does_not_require_directory_listing(self):
        ancestor = self.root / 'search-only'; ancestor.mkdir(mode=0o700)
        private = ancestor / 'private'; private.mkdir(mode=0o700)
        custody = runner.disposable_tree_custody(private, private_parent=True)
        # The immediate case parent remains private; only its ancestor is search-only.
        outer = self.root / 'outer'; outer.mkdir(mode=0o700)
        ancestor.rename(outer / 'search-only')
        private = outer / 'search-only' / 'private'
        custody = runner.disposable_tree_custody(private, private_parent=True)
        outer.chmod(0o111)
        try:
            runner.remove_owned_tree(custody)
            self.assertFalse(private.exists())
        finally:
            outer.chmod(0o700)

    def test_observed_root_replacement_refuses_without_touching_replacement(self):
        directory, custody = self.owned_directory()
        directory.rename(self.root / 'original')
        directory.mkdir(mode=0o700)
        (directory / 'keep').write_bytes(b'replacement')
        with self.assertRaises(PermissionError):
            runner.remove_owned_tree(custody)
        self.assertEqual((directory / 'keep').read_bytes(), b'replacement')

    def test_observed_parent_replacement_refuses(self):
        parent = self.root / 'parent'; parent.mkdir(mode=0o700)
        directory = parent / 'private'; directory.mkdir(mode=0o700)
        custody = runner.disposable_tree_custody(directory)
        parent.rename(self.root / 'original-parent')
        parent.mkdir(mode=0o700); directory.mkdir(mode=0o700)
        with self.assertRaises(PermissionError):
            runner.remove_owned_tree(custody)
        self.assertTrue(directory.is_dir())

    def test_case_parent_permission_loss_refuses_disposal(self):
        parent = self.root / 'private-parent'; parent.mkdir(mode=0o700)
        directory = parent / 'private'; directory.mkdir(mode=0o700)
        custody = runner.disposable_tree_custody(directory, private_parent=True)
        parent.chmod(0o755)
        with self.assertRaises(PermissionError):
            runner.remove_owned_tree(custody)
        self.assertTrue(directory.is_dir())

    def test_root_symlink_and_missing_root_refuse(self):
        for kind in ('link', 'missing'):
            with self.subTest(kind=kind):
                directory, custody = self.owned_directory(kind)
                directory.rmdir()
                if kind == 'link':
                    directory.symlink_to(self.external, target_is_directory=True)
                with self.assertRaises(OSError):
                    runner.remove_owned_tree(custody)
                self.external_unchanged()

    def test_child_replaced_by_symlink_at_open_is_not_followed(self):
        directory, custody = self.owned_directory()
        child = directory / 'child'; child.mkdir(mode=0o555)
        original_open = runner.os.open
        replaced = False
        def replace(name, *args, **kwargs):
            nonlocal replaced
            if name == 'child' and not replaced:
                replaced = True
                child.rmdir(); child.symlink_to(self.external, target_is_directory=True)
            return original_open(name, *args, **kwargs)
        with patch.object(runner.os, 'open', side_effect=replace), self.assertRaises(OSError):
            runner.remove_owned_tree(custody)
        self.assertTrue(replaced)
        self.external_unchanged()

    def test_unowned_or_other_device_child_refuses_before_permission_change(self):
        for field in ('st_uid', 'st_dev'):
            with self.subTest(field=field):
                directory, custody = self.owned_directory(field)
                child = directory / 'child'; child.mkdir(mode=0o555)
                inode = child.stat().st_ino
                original = runner.os.fstat
                def different(fd):
                    metadata = original(fd)
                    if metadata.st_ino == inode:
                        values = list(metadata)
                        values[4 if field == 'st_uid' else 2] += 1
                        return os.stat_result(values)
                    return metadata
                with patch.object(runner.os, 'fstat', side_effect=different), self.assertRaises(OSError):
                    runner.remove_owned_tree(custody)
                self.assertEqual(stat.S_IMODE(child.stat().st_mode), 0o555)

    def test_uncertain_settlement_refuses_disposal_with_count_intact(self):
        # Actual local execution issues custody; then challenge its release facts.
        record = {}
        outcome = runner.run_one(str(self.binary), 'suite::first', False, 5, record, self.requirement,
                                 artifact_root=self.root / 'artifacts')
        record['process_cleanup_status'] = 'unknown'
        passed, _ = runner.retain_case_result(self.output, 'suite::first', *outcome, record)
        self.assertFalse(passed)
        retained = self.record('suite::first')
        self.assert_body_preserved(retained)
        self.assertEqual(retained['execution']['disposal']['status'], 'failed')
        self.assertTrue(Path(record['artifact_root']).is_dir())

    def test_default_direct_execution_retains_result_without_enabling_diagnostics(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        observed = []
        execute = runner.execute
        def check(args, *rest, **kwargs):
            if '--list' in args:
                return execute(args, *rest, **kwargs)
            self.assertNotIn('TIDEPOOL_TEST_ARTIFACT_ROOT', kwargs['environment'])
            observed.append(kwargs['environment']['TIDEPOOL_COMPILE_CACHE_DIR'])
            return execute(args, *rest, **kwargs)
        with patch.dict(os.environ):
            os.environ.pop('TIDEPOOL_TEST_ARTIFACT_ROOT', None)
            with patch.object(runner, 'execute', side_effect=check), \
                    contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                code = runner.main([str(self.binary), '--execution-contract', str(self.contract), '--exact', 'suite::first', '--expected-count', '1'])
        self.assertEqual(code, 0, stderr.getvalue())
        self.assertEqual(len(observed), 1)
        line = next(line for line in stdout.getvalue().splitlines() if line.startswith('Case evidence '))
        directory = Path(line.split(': ', 1)[1])
        self.addCleanup(lambda: shutil.rmtree(directory))
        record = json.loads(next(directory.glob('*.json')).read_text())
        self.assertEqual(record['execution']['executed_test_count'], 1)
        self.assertIsNone(record['execution']['artifact_root'])
        self.assertEqual(record['execution']['disposal']['kind'], 'compile_cache')
        self.assertFalse(Path(observed[0]).exists())
        self.external_unchanged()

    def test_no_artifact_cache_uses_same_disposition_owner(self):
        record = {}
        outcome = runner.run_one(str(self.binary), 'suite::first', False, 5, record, self.requirement)
        self.assertEqual(record['disposal']['kind'], 'compile_cache')
        passed, _ = runner.retain_case_result(self.output, 'suite::first', *outcome, record)
        self.assertTrue(passed)
        self.assertFalse(Path(record['compile_cache_root']).exists())
        self.assert_body_preserved(self.record('suite::first'))
        self.external_unchanged()
