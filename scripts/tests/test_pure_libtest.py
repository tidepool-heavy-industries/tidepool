import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().parents[2] / 'build/rust/pure-libtest.py'
spec = importlib.util.spec_from_file_location('pure_libtest', SCRIPT)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)

LIST = 'module::short: test\nmodule::shorter: test\nother: test\n'
ONE = '''running 1 test
test module::short ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.01s
'''


class PureLibtest(unittest.TestCase):
    def invoke(self, *args, listing=LIST, ignored='', stdout=ONE, code=0):
        def execute(command, **kwargs):
            if '--list' in command:
                return subprocess.CompletedProcess(command, 0, ignored if '--ignored' in command else listing, '')
            if isinstance(stdout, Exception):
                raise stdout
            return subprocess.CompletedProcess(command, code, stdout, '')

        output = io.StringIO()
        with patch.object(subprocess, 'run', side_effect=execute) as run, \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            self.status = runner.main([str(SCRIPT), *args])
        self.text = output.getvalue()
        self.commands = [call for call in run.call_args_list if '--list' not in call.args[0]]

    def test_exact_default_one_thread_and_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            self.invoke('--exact', 'module::short', '--output-dir', directory)
            self.assertEqual(self.status, 0, self.text)
            self.assertIn('module::short', self.text)
            self.assertIn('1 passed', self.text)
            command, = self.commands
            self.assertEqual(command.args[0][-4:], ['--test-threads', '1', '--exact', 'module::short'])
            evidence = json.loads((Path(directory) / 'pure-libtest.json').read_text())
            self.assertEqual(evidence['binary_sha256'], hashlib.sha256(SCRIPT.read_bytes()).hexdigest())
            self.assertEqual(evidence['selected'], ['module::short'])
            self.assertEqual(evidence['executed_count'], 1)
            self.invoke('--exact', 'module::short', '--output-dir', directory)
            self.assertNotEqual(self.status, 0)
            self.assertFalse(self.commands)

    def test_parallel_exact_names_share_one_bounded_invocation_and_finish_out_of_order(self):
        result = ONE.replace('running 1 test', 'running 2 tests\ntest other ... ok')
        result = result.replace('1 passed', '2 passed').replace('2 filtered', '1 filtered')
        self.invoke('--exact', 'module::short', '--exact', 'other', '--expected-count', '2',
                    '--jobs', '2', '--timeout', '15', stdout=result)
        self.assertEqual(self.status, 0, self.text)
        command, = self.commands
        self.assertEqual(command.args[0][-5:], ['--test-threads', '2', '--exact', 'module::short', 'other'])
        self.assertEqual(command.kwargs['timeout'], 15)

    def test_declared_alias_keeps_its_deadline_and_allows_an_explicit_shorter_timeout(self):
        for extra, expected in (([], 600), (['--timeout', '20'], 20)):
            self.invoke('--declared-exact', 'module::short', '--declared-timeout', '600',
                        '--declared-jobs', '1', *extra)
            self.assertEqual(self.status, 0, self.text)
            command, = self.commands
            self.assertEqual(command.kwargs['timeout'], expected)
            self.assertEqual(command.args[0][-4:], ['--test-threads', '1', '--exact', 'module::short'])

    def test_full_selection_uses_one_group_and_no_filter(self):
        extra = 'test module::shorter - should panic ... ok\ntest other ... ok'
        result = ONE.replace('running 1 test', 'running 3 tests\n' + extra)
        result = result.replace('1 passed', '3 passed').replace('2 filtered', '0 filtered')
        self.invoke(stdout=result)
        self.assertEqual(self.status, 0, self.text)
        command, = self.commands
        self.assertNotIn('--exact', command.args[0])
        self.assertLessEqual(int(command.args[0][-1]), 3)

    def test_list_never_runs(self):
        self.invoke('--list')
        self.assertEqual(self.status, 0, self.text)
        self.assertEqual(self.text, LIST)
        self.assertFalse(self.commands)

    def test_incomplete_duplicate_or_incompatible_selection_never_runs(self):
        for args, kwargs in [
            ([], {'listing': ''}), ([], {'listing': LIST + LIST}),
            ([], {'listing': LIST + 'bench: benchmark\n'}), ([], {'ignored': 'other: test\n'}),
            (['--exact', 'module::short', '--exact', 'module::sh'], {}),
            (['--expected-count', '2'], {}),
        ]:
            with self.subTest(args=args, kwargs=kwargs):
                self.invoke(*args, **kwargs)
                self.assertNotEqual(self.status, 0)
                self.assertFalse(self.commands)

    def test_refuse_invalid_options(self):
        for args in [['--exact', 'a', '--exact', 'a'], ['--jobs', '0'], ['--timeout', 'nan'],
                     ['--expected-count', '1', '--expected-count', '2'], ['--exa', 'a']]:
            with self.subTest(args=args), self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                runner.parse_args(args, require_binary=False)

    def test_failed_partial_ambiguous_or_mismatched_results(self):
        for result in [ONE + ONE, ONE.replace('1 passed', '0 passed'), ONE.replace('2 filtered', '0 filtered'),
                       ONE.replace('module::short', 'module::shorter'), ONE.replace(' ... ok', ' ... ignored'),
                       'test extra ... FAILED\n' + ONE, ONE.split('test result:')[0], subprocess.TimeoutExpired(['binary'], 1)]:
            with self.subTest(result=result):
                self.invoke('--exact', 'module::short', stdout=result)
                self.assertNotEqual(self.status, 0)
        self.invoke('--exact', 'module::short', code=101)
        self.assertNotEqual(self.status, 0)
