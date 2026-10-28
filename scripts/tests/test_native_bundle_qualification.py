"""Artifact mutation and runtime selection checks for native qualification."""
import importlib.util
import ast
import re
import contextlib
import io
import errno
import hashlib
import json
import os
from pathlib import Path
import signal
import stat
import struct
import tempfile
import subprocess
import shutil
import sys
import time
from types import SimpleNamespace
import unittest
from unittest.mock import ANY, patch

SCRIPT = Path(__file__).resolve().parents[2] / 'build/package/qualification.py'
SPEC = importlib.util.spec_from_file_location('native_qualification', SCRIPT)
qualification = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(qualification)


def runtime_tools_fixture(root):
    """Permission fixtures only; these files are never compiler/tool executions."""
    tools = root / 'runtime-tools-fixture'
    (tools / 'bin').mkdir(parents=True)
    for name in qualification.REQUIRED_RUNTIME_EXECUTABLES:
        path = tools / 'bin' / name
        path.write_text('source-only executable permission fixture\n')
        path.chmod(0o755)
    return tools


def offline_compiler_fixture(root):
    """Permission/identity fixture; never executed as a compiler."""
    result = {}
    for name in qualification.OFFLINE_COMPILERS:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('declared compiler permission fixture\n')
        path.chmod(0o755)
        result[name] = str(path)
    return result


def browser_driver_fixture(source, driver):
    """Small source/artifact identity fixture; no browser execution evidence."""
    inputs = {}
    for relative, original in qualification.BROWSER_DRIVER_SOURCES.items():
        path = source / original
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('declared browser input: ' + original + '\n')
        copied = driver / relative
        copied.parent.mkdir(parents=True, exist_ok=True)
        copied.write_bytes(path.read_bytes())
        inputs[original] = qualification.sha256(path)
    dependency = driver / 'node_modules/playwright/index.js'
    dependency.parent.mkdir(parents=True)
    dependency.write_text('locked dependency bytes\n')
    return inputs


def recipe_workspace_fixture(source, resource):
    inputs = {}
    for relative in ('flake.nix', 'flake.lock', '.exomonad/AgentSpec.hs',
                     '.exomonad/Project/Tools.hs'):
        path = source / qualification.RECIPE_WORKSPACE_SOURCE / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('declared recipe input: ' + relative + '\n')
        copied = resource / relative
        copied.parent.mkdir(parents=True, exist_ok=True)
        copied.write_bytes(path.read_bytes())
        inputs[path.relative_to(source).as_posix()] = qualification.sha256(path)
    return inputs


def root_entry_source_fixture(root, modules):
    """Generated source declaration fixture, without compilation authority."""
    path = root / qualification.ROOT_ENTRY_SOURCE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text('module TidepoolPreparedDriver where\n')
    for relative in qualification.CATALOG_SOURCE_ROOTS.values():
        (root / relative).mkdir(parents=True, exist_ok=True)
    (root / 'TidepoolCatalog.hs').write_text(qualification.catalog_probe(modules))
    generated = qualification.root_entry_source_record(root)
    for path, _ in qualification.BUILTIN_ENTRY_SOURCES.values():
        (root / path).write_text('module ' + Path(path).stem + ' where\n')
    qualification.write_json(root / qualification.CATALOG_SOURCE_METADATA, {
        'schema': 2, 'kind': 'native-catalog-source-snapshot', 'components': ['fixture'],
        'modules': modules, 'roots': qualification.CATALOG_SOURCE_ROOTS,
        'probe': 'TidepoolCatalog.hs', 'targets': ['catalogSentinel'], 'root_entry': generated,
        'builtin_entries': qualification.builtin_entry_source_records(root)})
    return generated


class RegisteredGcRootTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.tools = self.root / 'tools'
        self.stores = [self.root / 'store-a', self.root / 'store-b']
        self.links = [self.root / 'root-a', self.root / 'root-b']
        for store, link in zip(self.stores, self.links):
            store.mkdir()
            link.symlink_to(store)
        self.pins = [{'path': str(link), 'store_path': str(store)}
                     for link, store in zip(self.links, self.stores)]
        boundary = patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path])
        boundary.start()
        self.addCleanup(boundary.stop)

    def test_one_query_verifies_every_exact_pair_and_deduplicates_store_paths(self):
        alias = self.root / 'another-root-a'
        alias.symlink_to(self.stores[0])
        pins = self.pins + [{'path': str(alias), 'store_path': str(self.stores[0])}]
        output = (f'{self.links[1]} -> {self.stores[1]}\n'
                  f'{alias} -> {self.stores[0]}\n'
                  f'{self.root / "unrelated-root"} -> {self.stores[1]}\n'
                  f'{self.links[0]} -> {self.stores[0]}\n')
        with patch.object(qualification.subprocess, 'check_output', return_value=output) as query:
            qualification.verify_registered_gc_roots(self.tools, pins)
        query.assert_called_once_with(
            [str(self.tools / 'bin/nix-store'), '--query', '--roots',
             str(self.stores[0]), str(self.stores[1])], preexec_fn=ANY, text=True, timeout=60)
        self.assertTrue(callable(query.call_args.kwargs['preexec_fn']))

    def test_missing_pair_refuses_despite_another_registered_root_for_its_store(self):
        output = (f'{self.links[0]} -> {self.stores[0]}\n'
                  f'{self.root / "other-root-b"} -> {self.stores[1]}\n')
        with patch.object(qualification.subprocess, 'check_output', return_value=output):
            with self.assertRaisesRegex(ValueError, 'not registered'):
                qualification.verify_registered_gc_roots(self.tools, self.pins)

    def test_wrong_pairs_refuse_despite_all_expected_root_and_store_names(self):
        output = (f'{self.links[0]} -> {self.stores[1]}\n'
                  f'{self.links[1]} -> {self.stores[0]}\n')
        with patch.object(qualification.subprocess, 'check_output', return_value=output):
            with self.assertRaisesRegex(ValueError, 'not registered'):
                qualification.verify_registered_gc_roots(self.tools, self.pins)

    def test_malformed_registration_does_not_establish_the_expected_pair(self):
        for invalid in ('', str(self.links[1]), f'{self.links[1]} -> ',
                        f'{self.links[1]} -> {self.stores[1]} trailing-junk'):
            with self.subTest(output=invalid):
                output = f'{self.links[0]} -> {self.stores[0]}\n{invalid}\n'
                with patch.object(qualification.subprocess, 'check_output', return_value=output):
                    with self.assertRaisesRegex(ValueError, 'not registered'):
                        qualification.verify_registered_gc_roots(self.tools, self.pins)

    def test_query_failure_or_timeout_cannot_establish_registration(self):
        for failure in (subprocess.CalledProcessError(1, ['nix-store']),
                        subprocess.TimeoutExpired(['nix-store'], 60)):
            with self.subTest(failure=type(failure).__name__):
                with patch.object(qualification.subprocess, 'check_output', side_effect=failure):
                    with self.assertRaises(type(failure)):
                        qualification.verify_registered_gc_roots(self.tools, self.pins)

    def test_changed_or_removed_symlink_refuses_before_the_query(self):
        self.links[1].unlink()
        with patch.object(qualification.subprocess, 'check_output') as query:
            with self.assertRaises(FileNotFoundError):
                qualification.verify_registered_gc_roots(self.tools, self.pins)
            self.links[1].symlink_to(self.stores[0])
            with self.assertRaisesRegex(ValueError, 'removed or changed'):
                qualification.verify_registered_gc_roots(self.tools, self.pins)
            query.assert_not_called()

    def test_relative_root_refuses_before_the_query(self):
        pins = [self.pins[0] | {'path': 'relative-root'}]
        with patch.object(qualification.subprocess, 'check_output') as query:
            with self.assertRaisesRegex(ValueError, 'removed or changed'):
                qualification.verify_registered_gc_roots(self.tools, pins)
            query.assert_not_called()

    def test_no_pins_requires_no_query(self):
        with patch.object(qualification.subprocess, 'check_output') as query:
            qualification.verify_registered_gc_roots(self.tools, [])
            query.assert_not_called()

    def test_canonical_destination_cannot_replace_the_immediate_registered_target(self):
        self.links[0].unlink()
        mutable = self.root / 'mutable-hop'
        mutable.symlink_to(self.stores[0])
        self.links[0].symlink_to(mutable)
        self.assertEqual(self.links[0].resolve(), self.stores[0])
        with patch.object(qualification.subprocess, 'check_output') as query:
            with self.assertRaisesRegex(ValueError, 'removed or changed'):
                qualification.verify_registered_gc_roots(self.tools, self.pins)
            query.assert_not_called()


def captured_execution(execution, profile="minimal"):
    """Synthetic runner capture for qualification refusal tests, never native evidence."""
    execution = dict(execution)
    root = execution.setdefault("artifact_root", "/synthetic/case/artifacts")
    compiler = str(Path(root) / "compiler")
    execution["diagnostic_summaries"] = {"owned_compiler_roots": [{
        "path": compiler,
        "physical_compiler_timing": {"physical_request_count": 1,
                                     "request_count_complete": True,
                                     "request_identities_truncated": False,
                                     "unclassified_request_records": 0},
        "trace_capture": {"complete": True, "summary_lines": 1, "raw_detail_lines": 0,
                          "compiler_boots": [{"daemon_pid": 42}],
                          "applied_profiles": [{"profile": profile,
                              "raw_detail": "debug" if profile == "full" else "off",
                              "filter_contract": 1, "process_id": 42, "writer": compiler + "/compiler.jsonl"}]},
    }]}
    return execution


class NativeQualificationTests(unittest.TestCase):
    def test_private_receipt_publish_replaces_atomically_and_removes_temporary(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / 'owner.json'
            path.write_text('previous receipt')
            qualification.write_private_json(path, {'published': 'actual Unicode λ'})
            self.assertEqual(json.loads(path.read_text()), {'published': 'actual Unicode λ'})
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(list(root.iterdir()), [path])

    def test_private_receipt_preserves_write_and_unlink_failures(self):
        for primary in (OSError(errno.ENOSPC, 'actual fsync failed'),
                        KeyboardInterrupt('original publisher interruption')):
            with self.subTest(primary=type(primary).__name__), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                path = root / 'owner.json'
                path.write_text('previous receipt')
                unlink_error = OSError(errno.EACCES, 'temporary unlink refused')
                with patch.object(qualification.os, 'fsync', side_effect=primary), \
                        patch.object(qualification.os, 'unlink', side_effect=unlink_error):
                    try:
                        qualification.write_private_json(path, {'body': 'written before fsync'})
                    except BaseException as error:
                        failure = error
                    else:
                        self.fail('required publication must refuse')
                self.assertIs(failure, primary)
                self.assertEqual(failure.__cause__.exceptions, (unlink_error,))
                self.assertEqual(unlink_error.__notes__,
                                 ['private receipt cleanup stage: unlink temporary output'])
                self.assertEqual(path.read_text(), 'previous receipt')
                temporary, = root.glob('.owner.json.*')
                self.assertEqual(json.loads(temporary.read_text()), {'body': 'written before fsync'})
                temporary.unlink()

    def test_private_receipt_never_closes_reused_transferred_descriptor(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / 'owner.json'
            sentinel = root / 'sentinel'
            sentinel.write_text('external descriptor remains usable')
            original = OSError(errno.EIO, 'actual replace failed')
            reused = []
            original_fdopen = qualification.os.fdopen
            transferred = []
            def own_output(fd, *args, **kwargs):
                transferred.append(fd)
                return original_fdopen(fd, *args, **kwargs)
            def replace(*args):
                reused.append(os.open(sentinel, os.O_RDONLY))
                self.assertEqual(reused[0], transferred[0])
                raise original
            try:
                with patch.object(qualification.os, 'fdopen', side_effect=own_output), \
                        patch.object(qualification.os, 'replace', side_effect=replace):
                    with self.assertRaises(OSError) as caught:
                        qualification.write_private_json(path, {'body': 'complete'})
                self.assertIs(caught.exception, original)
                self.assertEqual(os.read(reused[0], 100), b'external descriptor remains usable')
                self.assertFalse(path.exists())
                self.assertEqual(list(root.glob('.owner.json.*')), [])
            finally:
                for fd in reused:
                    try:
                        os.close(fd)
                    except OSError:
                        pass

    def test_private_receipt_attempts_unlink_after_close_failure_without_losing_write(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            primary = OSError(errno.ENOSPC, 'fsync failed')
            close_error = OSError(errno.EIO, 'close failed after releasing descriptor')
            unlink_error = OSError(errno.EACCES, 'unlink refused')
            actual_fdopen = qualification.os.fdopen
            class FailingClose:
                def __init__(self, output):
                    self.output = output
                def __getattr__(self, name):
                    return getattr(self.output, name)
                def __enter__(self):
                    return self
                def __exit__(self, *args):
                    self.close()
                def close(self):
                    self.output.close()
                    raise close_error
            with patch.object(qualification.os, 'fdopen',
                              side_effect=lambda *args: FailingClose(actual_fdopen(*args))), \
                    patch.object(qualification.os, 'fsync', side_effect=primary), \
                    patch.object(qualification.os, 'unlink', side_effect=unlink_error) as unlink:
                with self.assertRaises(OSError) as caught:
                    qualification.write_private_json(root / 'owner.json', {'actual': 'file bytes'})
            self.assertIs(caught.exception, primary)
            self.assertEqual(primary.__cause__.exceptions, (close_error, unlink_error))
            self.assertEqual(close_error.__notes__,
                             ['private receipt cleanup stage: close temporary output'])
            unlink.assert_called_once()
            temporary, = root.glob('.owner.json.*')
            temporary.unlink()

    def test_declared_recipe_package_matches_the_source_snapshot(self):
        source = SCRIPT.parents[2] / qualification.RECIPE_WORKSPACE_SOURCE
        inputs = {qualification.RECIPE_WORKSPACE_SOURCE + '/' + path.relative_to(source).as_posix():
                  qualification.sha256(path) for path in source.rglob('*') if path.is_file()}
        resource = Path(os.environ['TIDEPOOL_SCRIPT_RECIPE_PACKAGE'])
        with tempfile.TemporaryDirectory() as directory:
            bundle = Path(directory)
            record = qualification.copy_recipe_workspace(inputs, resource, bundle)
            contract = {'source_inputs': inputs, 'recipe_workspace': record}
            qualification.verify_recipe_workspace(bundle, contract, qualification.inventory(bundle))
            self.assertTrue((bundle / qualification.RECIPE_WORKSPACE_ROOT / 'flake.lock').is_file())
            self.assertTrue((bundle / qualification.RECIPE_WORKSPACE_ROOT / '.exomonad/Project/Tools.hs').is_file())

    def test_recipe_package_refuses_incoherent_missing_extra_and_aliased_bytes(self):
        for mutation in ('changed-pin', 'missing-module', 'extra-module', 'frozen-alias', 'source-hash', 'owner'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                resource = root / 'resource'
                inputs = recipe_workspace_fixture(root / 'source', resource)
                if mutation == 'changed-pin':
                    (resource / 'flake.lock').write_text('different revision')
                elif mutation == 'missing-module':
                    (resource / '.exomonad/Project/Tools.hs').unlink()
                elif mutation == 'extra-module':
                    (resource / '.exomonad/Extra.hs').write_text('undeclared')
                bundle = root / 'bundle'
                if mutation in ('changed-pin', 'missing-module', 'extra-module'):
                    with self.assertRaisesRegex(ValueError, 'recipe workspace'):
                        qualification.copy_recipe_workspace(inputs, resource, bundle)
                    continue
                record = qualification.copy_recipe_workspace(inputs, resource, bundle)
                if mutation == 'frozen-alias':
                    path = bundle / qualification.RECIPE_WORKSPACE_ROOT / 'flake.lock'
                    path.unlink()
                    path.symlink_to(resource / 'flake.lock')
                elif mutation == 'source-hash':
                    inputs[qualification.RECIPE_WORKSPACE_SOURCE + '/flake.lock'] = '0' * 64
                else:
                    record['target'] = '//unrelated:workspace'
                with self.assertRaisesRegex(ValueError, 'recipe workspace|runtime input escapes'):
                    qualification.verify_recipe_workspace(bundle, {'source_inputs': inputs, 'recipe_workspace': record})

    def test_recipe_package_requires_modules_and_both_flake_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            inputs = recipe_workspace_fixture(root / 'source', root / 'resource')
            for name in ('flake.nix', 'flake.lock', '.exomonad/AgentSpec.hs'):
                incomplete = dict(inputs)
                incomplete.pop(qualification.RECIPE_WORKSPACE_SOURCE + '/' + name)
                with self.assertRaisesRegex(ValueError, 'complete recipe workspace'):
                    qualification.copy_recipe_workspace(incomplete, root / 'resource', root / 'bundle')

    def test_trace_scanner_and_qualification_distinguish_idle_from_unclassified_work(self):
        runner_path = SCRIPT.parents[1] / 'rust/isolated-libtest.py'
        spec = importlib.util.spec_from_file_location('qualification_trace_scanner', runner_path)
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        for scenario, expected in (("idle", True), ("work", True), ("work-without-summary", False),
                                   ("unclassified", False), ("truncated", False), ("missing", False)):
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                compiler = root / 'compiler'
                compiler.mkdir()
                trace = compiler / 'compiler.jsonl'
                rows = [
                    {'fields': {'message': 'compiler trace profile applied', 'profile': 'minimal',
                                'raw_detail': 'off', 'filter_contract': 1, 'process_id': 42,
                                'writer': str(trace)}},
                    {'fields': {'message': 'compiler daemon ready', 'daemon_pid': 42}},
                ]
                if scenario not in ('idle', 'missing'):
                    rows.append({'fields': {'message': 'compiler request started',
                        'compile_request': 'logical-request', 'physical_execution': 'physical-request',
                        'execution_layer': 'unknown' if scenario == 'unclassified' else 'physical'}})
                if scenario == 'work':
                    rows.append({'fields': {'message': 'compiler timing',
                                           'line': 'tidepool-compile-summary modules=1'}})
                if scenario != 'missing':
                    trace.write_text(''.join(json.dumps(row) + '\n' for row in rows))
                with patch.object(runner, 'TRACE_IDENTITY_LIMIT', 0 if scenario == 'truncated' else runner.TRACE_IDENTITY_LIMIT):
                    summaries = runner.diagnostic_summaries(root)
                execution = {'artifact_root': str(root), 'diagnostic_summaries': summaries}
                self.assertEqual(qualification.compiler_trace_selection(execution, 'minimal'), expected)
                if scenario == 'idle':
                    physical = summaries['owned_compiler_roots'][0]['physical_compiler_timing']
                    self.assertEqual(physical['physical_request_count'], 0)
                    for key in ('request_count_complete', 'request_identities_truncated', 'unclassified_request_records'):
                        saved = physical.pop(key)
                        self.assertFalse(qualification.compiler_trace_selection(execution, 'minimal'), key)
                        physical[key] = saved
                if scenario == 'unclassified':
                    selected = summaries['owned_compiler_roots'][0]
                    self.assertTrue(selected['trace_capture']['complete'])
                    self.assertEqual(selected['physical_compiler_timing']['physical_request_count'], 0)
                    self.assertEqual(selected['physical_compiler_timing']['unclassified_request_records'], 1)
                if scenario == 'truncated':
                    physical = summaries['owned_compiler_roots'][0]['physical_compiler_timing']
                    self.assertTrue(physical['request_identities_truncated'])
                    self.assertFalse(physical['request_count_complete'])

    def test_trace_scanner_rejects_module_counts_only_for_minimal_and_requires_summaries(self):
        runner_path = SCRIPT.parents[1] / 'rust/isolated-libtest.py'
        spec = importlib.util.spec_from_file_location('qualification_module_counts_scanner', runner_path)
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        for profile in ('minimal', 'full'):
            for with_summary in (False, True):
                with self.subTest(profile=profile, summary=with_summary), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    compiler = root / 'compiler'
                    compiler.mkdir()
                    trace = compiler / 'compiler.jsonl'
                    rows = [
                        {'fields': {'message': 'compiler trace profile applied', 'profile': profile,
                                    'raw_detail': 'off' if profile == 'minimal' else 'debug',
                                    'filter_contract': 1, 'process_id': 42, 'writer': str(trace)}},
                        {'fields': {'message': 'compiler daemon ready', 'daemon_pid': 42}},
                        {'fields': {'message': 'compiler request started', 'compile_request': 'logical',
                                    'physical_execution': 'physical', 'execution_layer': 'physical'}},
                        {'fields': {'message': 'compiler timing',
                                    'line': 'tidepool-module-counts name=raw_projection_output owner_unit=main owner_module=Main count_ns=21 successful_groups=1 original_encoding_bytes=70'}},
                    ]
                    if with_summary:
                        rows.append({'fields': {'message': 'compiler timing',
                                                'line': 'tidepool-compile-summary modules=1'}})
                    trace.write_text(''.join(json.dumps(row) + '\n' for row in rows))
                    summaries = runner.diagnostic_summaries(root)
                    capture = summaries['owned_compiler_roots'][0]['trace_capture']
                    execution = {'artifact_root': str(root), 'diagnostic_summaries': summaries}
                    self.assertEqual(qualification.compiler_trace_selection(execution, profile),
                                     profile == 'full' and with_summary)
                    self.assertEqual(capture['raw_detail_lines'], 1)
                    self.assertEqual(capture['summary_lines'], int(with_summary))

    def test_applied_trace_selection_requires_writer_and_summary_evidence(self):
        import copy
        for profile in ("minimal", "full"):
            execution = captured_execution({}, profile)
            self.assertTrue(qualification.compiler_trace_selection(execution, profile))
            for mutation in ("missing", "wrong-profile", "writer", "summary", "incomplete", "duplicate", "raw-detail"):
                if mutation == "raw-detail" and profile == "full":
                    continue
                changed = copy.deepcopy(execution)
                capture = changed['diagnostic_summaries']['owned_compiler_roots'][0]['trace_capture']
                if mutation == "missing":
                    capture['applied_profiles'] = []
                elif mutation == "wrong-profile":
                    capture['applied_profiles'][0]['profile'] = "full" if profile == "minimal" else "minimal"
                elif mutation == "writer":
                    capture['applied_profiles'][0]['writer'] = "/other/compiler.jsonl"
                elif mutation == "summary":
                    capture['summary_lines'] = 0
                elif mutation == "incomplete":
                    capture['complete'] = False
                elif mutation == "duplicate":
                    capture['applied_profiles'] *= 2
                else:
                    capture['raw_detail_lines'] = 1
                with self.subTest(profile=profile, mutation=mutation):
                    self.assertFalse(qualification.compiler_trace_selection(changed, profile))

    def setUp(self):
        # Legacy run_cohort fixtures mock subprocess.run to synthesize runner
        # records. Keep that seam behind the new owner boundary by adapting
        # their mocked invocation into a completed owner result.
        self._owned_runner_patch = patch.object(
            qualification, 'run_owned_qualification_runner',
            side_effect=self.run_mocked_owned_runner)
        self._owned_runner_patch.start()
        self.addCleanup(self._owned_runner_patch.stop)

    @staticmethod
    def run_mocked_owned_runner(command, environment, stdout, stderr, receipt_path,
                                descriptor_path, descriptor, cohort):
        result = qualification.subprocess.run(
            command, env=environment, stdout=stdout, stderr=stderr, check=False)
        # These existing process mocks synthesize a completed runner; supply its
        # explicit capture fixture along with its pre-existing count/cleanup fields.
        for path in (receipt_path.parent / 'tests').glob('*.json'):
            record = json.loads(path.read_text())
            if 'execution' in record:
                profile = command[command.index('--trace-profile') + 1]
                record['execution'] = captured_execution(record['execution'], profile)
                path.write_text(json.dumps(record))
        return result, {
            'runner': {'pid': -1, 'start_identity': None},
            'runner_reaped': True,
            'runner_exit_code': result.returncode,
            'cancellation_requests': [],
            'confirmed_interruptions': [],
        }

    def fixture_source(self, root, relative='workspace/fixtures/sample.hs', track_fixture=True):
        source = root / 'source'
        source.mkdir()
        subprocess.run(['git', 'init', '-q', str(source)], check=True)
        fixture = source / relative
        fixture.parent.mkdir(parents=True, exist_ok=True)
        fixture.write_text('module Sample where\n')
        resource_root = root / 'runtime-fixtures'
        resource = resource_root / relative
        resource.parent.mkdir(parents=True, exist_ok=True)
        resource.write_bytes(fixture.read_bytes())
        manifest = {'schema': 1, 'kind': 'haskell-test-fixtures', 'files': [relative]}
        manifest_path = source / qualification.TEST_FIXTURE_MANIFEST
        manifest_path.parent.mkdir(parents=True, exist_ok=True)
        manifest_path.write_text(json.dumps(manifest, sort_keys=True) + '\n')
        subprocess.run(['git', '-C', str(source), 'add', qualification.TEST_FIXTURE_MANIFEST], check=True)
        if track_fixture:
            subprocess.run(['git', '-C', str(source), 'add', relative], check=True)
        return source, fixture, manifest, resource_root

    def frozen_fixture(self, root):
        source, fixture, _, resource_root = self.fixture_source(root)
        bundle = root / 'bundle'
        (bundle / 'share/exomonad').mkdir(parents=True)
        record = qualification.copy_test_fixtures(source, source / qualification.TEST_FIXTURE_MANIFEST,
                                                  resource_root, bundle / 'share/exomonad')
        contract = {'source_inputs': {qualification.TEST_FIXTURE_MANIFEST:
                                     qualification.sha256(source / qualification.TEST_FIXTURE_MANIFEST),
                                     fixture.relative_to(source).as_posix(): qualification.sha256(fixture)},
                    'test_fixtures': record}
        qualification.write_json(bundle / 'share/exomonad/native-build-contract.json', contract)
        record = qualification.freeze_test_fixtures(source, bundle)
        return source, fixture, bundle, record

    def test_frozen_fixture_inventory_rejects_changed_missing_and_extra_files(self):
        for change in ('changed', 'missing', 'extra'):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as directory:
                _, _, bundle, record = self.frozen_fixture(Path(directory))
                fixture = bundle / qualification.TEST_FIXTURE_ROOT / 'workspace/fixtures/sample.hs'
                if change == 'changed':
                    fixture.write_text('module Changed where\n')
                elif change == 'missing':
                    fixture.unlink()
                else:
                    (fixture.parent / 'extra.hs').write_text('module Extra where\n')
                with self.assertRaisesRegex(ValueError, 'fixture'):
                    qualification.verify_frozen_test_fixtures(bundle, record)

    def test_fixture_snapshot_rejects_absent_and_symlinked_roots_or_directories(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            record = {'manifest': {'schema': 1, 'kind': 'haskell-test-fixtures', 'files': []},
                      'manifest_sha256': '0' * 64, 'files': {}}
            with self.assertRaises((FileNotFoundError, ValueError)):
                qualification.verify_frozen_test_fixtures(root / 'absent', record)
            source, fixture, bundle, frozen = self.frozen_fixture(root)
            fixture.unlink()
            fixture.parent.rmdir()
            outside = root / 'outside'
            outside.mkdir()
            (outside / 'sample.hs').write_text('module Sample where\n')
            (source / 'workspace/fixtures').symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, 'missing or aliased'):
                qualification.fixture_manifest(source)
            fixture_dir = bundle / qualification.TEST_FIXTURE_ROOT / 'workspace/fixtures'
            shutil.rmtree(fixture_dir)
            fixture_dir.symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, 'inventory|aliases'):
                qualification.verify_frozen_test_fixtures(bundle, frozen)
            fixture_dir.unlink()
            shutil.rmtree(bundle / qualification.TEST_FIXTURE_ROOT)
            (bundle / qualification.TEST_FIXTURE_ROOT).symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, 'root is missing or aliased'):
                qualification.verify_frozen_test_fixtures(bundle, frozen)

    def test_frozen_fixture_verifier_rejects_identical_manifest_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            _, _, bundle, record = self.frozen_fixture(Path(directory))
            manifest = bundle / 'share/exomonad/test-fixtures.json'
            external = Path(directory) / 'external-manifest.json'
            shutil.copyfile(manifest, external)
            manifest.unlink()
            manifest.symlink_to(external)
            with self.assertRaisesRegex(ValueError, 'manifest path.*aliased'):
                qualification.verify_frozen_test_fixtures(bundle, record)

    def test_frozen_fixture_verifier_rejects_identical_exomonad_ancestor_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            _, _, bundle, record = self.frozen_fixture(root)
            external_shared = root / 'external/exomonad'
            shutil.copytree(bundle / 'share/exomonad', external_shared)
            shutil.rmtree(bundle / 'share/exomonad')
            (bundle / 'share/exomonad').symlink_to(external_shared)
            with self.assertRaisesRegex(ValueError, 'manifest path.*aliased'):
                qualification.verify_frozen_test_fixtures(bundle, record)

    def test_fixture_manifest_rejects_noncanonical_traversal_and_absolute_names(self):
        invalid = ('./workspace/sample.hs', 'workspace//sample.hs', '../sample.hs', '/sample.hs')
        for relative in invalid:
            with self.subTest(relative=relative), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source, _, _, _ = self.fixture_source(root)
                manifest = {'schema': 1, 'kind': 'haskell-test-fixtures', 'files': [relative]}
                qualification.write_json(source / qualification.TEST_FIXTURE_MANIFEST, manifest)
                with self.assertRaisesRegex(ValueError, 'fixture'):
                    qualification.fixture_manifest(source)

    def test_fixture_manifest_rejects_untracked_source_file(self):
        with tempfile.TemporaryDirectory() as directory:
            source, _, _, _ = self.fixture_source(Path(directory), track_fixture=False)
            with self.assertRaisesRegex(ValueError, 'not tracked'):
                qualification.fixture_manifest(source)

    def test_fixture_manifest_accepts_a_tracked_file_in_initialized_source_submodule(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            submodule_source = root / 'fixture-source'
            submodule_source.mkdir()
            subprocess.run(['git', 'init', '-q', str(submodule_source)], check=True)
            subprocess.run(['git', '-C', str(submodule_source), 'config', 'user.name', 'fixture test'], check=True)
            subprocess.run(['git', '-C', str(submodule_source), 'config', 'user.email', 'fixture@example.invalid'], check=True)
            (submodule_source / 'fixtures').mkdir()
            (submodule_source / 'fixtures/sample.hs').write_text('module Sample where\n')
            subprocess.run(['git', '-C', str(submodule_source), 'add', '.'], check=True)
            subprocess.run(['git', '-C', str(submodule_source), 'commit', '-qm', 'fixture source'], check=True)

            source = root / 'source'; source.mkdir()
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            subprocess.run(['git', '-C', str(source), 'config', 'user.name', 'fixture test'], check=True)
            subprocess.run(['git', '-C', str(source), 'config', 'user.email', 'fixture@example.invalid'], check=True)
            subprocess.run(['git', '-C', str(source), '-c', 'protocol.file.allow=always',
                            'submodule', 'add', '-q', str(submodule_source), 'workspace'], check=True)
            manifest_path = source / qualification.TEST_FIXTURE_MANIFEST
            manifest_path.parent.mkdir(parents=True, exist_ok=True)
            manifest_path.write_text(json.dumps({'schema': 1, 'kind': 'haskell-test-fixtures',
                                                 'files': ['workspace/fixtures/sample.hs']}, sort_keys=True) + '\n')
            subprocess.run(['git', '-C', str(source), 'add', qualification.TEST_FIXTURE_MANIFEST], check=True)
            subprocess.run(['git', '-C', str(source), 'commit', '-qm', 'source manifest'], check=True)
            manifest, hashes = qualification.fixture_manifest(source)
            self.assertEqual(manifest['files'], ['workspace/fixtures/sample.hs'])
            self.assertEqual(hashes['workspace/fixtures/sample.hs'],
                             qualification.sha256(source / 'workspace/fixtures/sample.hs'))

    def test_fixture_descriptor_must_match_native_source_contract(self):
        with tempfile.TemporaryDirectory() as directory:
            source, _, bundle, record = self.frozen_fixture(Path(directory))
            contract = {'test_fixtures': record, 'source_inputs': {
                qualification.TEST_FIXTURE_MANIFEST: qualification.sha256(source / qualification.TEST_FIXTURE_MANIFEST),
                **record['files']}}
            qualification.verify_fixture_source_contract(record, contract)
            contract['source_inputs'][next(iter(record['files']))] = '0' * 64
            with self.assertRaisesRegex(ValueError, 'source contract'):
                qualification.verify_fixture_source_contract(record, contract)
            self.assertTrue(bundle.exists())

    def test_bundle_assembly_refuses_runtime_fixture_drift_and_unlisted_files(self):
        for mutation in ('changed', 'missing', 'extra'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source, _, _, resource_root = self.fixture_source(root)
                if mutation == 'changed':
                    (resource_root / 'workspace/fixtures/sample.hs').write_text('module Changed where\n')
                elif mutation == 'missing':
                    (resource_root / 'workspace/fixtures/sample.hs').unlink()
                else:
                    (resource_root / 'workspace/fixtures/extra.hs').write_text('module Extra where\n')
                shared = root / 'bundle/share/exomonad'
                shared.mkdir(parents=True)
                with self.assertRaisesRegex(ValueError, 'fixture'):
                    qualification.copy_test_fixtures(source, source / qualification.TEST_FIXTURE_MANIFEST,
                                                     resource_root, shared)
                self.assertEqual(list(shared.iterdir()), [])

    def test_native_bundle_assembly_copies_and_records_declared_fixture_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, fixture, _, resource_root = self.fixture_source(root)
            resource_fixture = resource_root / fixture.relative_to(source)
            resource_fixture.unlink()
            resource_fixture.symlink_to(fixture)
            assets = root / 'assets/web'; assets.mkdir(parents=True)
            (assets / 'index.html').write_text('web')
            sources = root / 'sources'
            for name in ('lib', 'actors'):
                (sources / name).mkdir(parents=True)
            libraries = root / 'libraries'; libraries.mkdir()
            (libraries / 'libfixture.so').write_bytes(b'library')
            inputs = {}
            for name in ('host', 'view-helper', 'frontend', 'worker', 'libtest'):
                path = root / name; path.write_bytes(name.encode()); inputs[name] = path
            workspace_gitlink = root / 'workspace-gitlink.json'
            workspace_gitlink.write_text(json.dumps({
                'schema': 1, 'path': '.exomonad/workspace', 'mode': '160000', 'revision': 'a' * 40}))
            workspace_bundle = root / 'workspace.bundle'; workspace_bundle.write_bytes(b'bundle')
            harness_revision = root / 'harness-revision'; harness_revision.write_text('revision\n')
            entrypoint = root / 'entrypoint.sh'; entrypoint.write_text('#!/bin/bash\nexec "$@"\n')
            tools = root / 'runtime-tools'; tools.mkdir()
            compilers = offline_compiler_fixture(tools)
            ghc = root / 'ghc-libdir'; ghc.mkdir()
            output = root / 'assembled'
            browser_driver = root / 'browser-driver'
            browser_driver_fixture(source, browser_driver)
            recipe_resource = root / 'recipe-package'
            recipe_workspace_fixture(source, recipe_resource)
            roster = source / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE
            roster.parent.mkdir(parents=True, exist_ok=True)
            roster.write_bytes((Path(__file__).resolve().parents[2] / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE).read_bytes())
            args = SimpleNamespace(
                output=output, host=inputs['host'], view_helper=inputs['view-helper'],
                frontend=inputs['frontend'], worker=inputs['worker'], libtest=inputs['libtest'],
                build_sources=source, test_fixtures=resource_root,
                fixture_manifest=source / qualification.TEST_FIXTURE_MANIFEST,
                recipe_workspace=recipe_resource,
                workspace_gitlink=workspace_gitlink, workspace_git_bundle=workspace_bundle,
                sources=sources, assets=root / 'assets', libraries=libraries,
                harness_revision=harness_revision, runtime_tools=tools, ghc_libdir=ghc,
                rustc=compilers['EXOMONAD_OFFLINE_RUSTC'], cc=compilers['EXOMONAD_OFFLINE_CC'],
                entrypoint_template=entrypoint, browser_driver=browser_driver, profile='fast-dev')
            with patch.object(qualification, 'native_runtime_tools', return_value=tools), \
                 patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)), \
                 patch.object(qualification, 'verify_workspace_bundle'):
                qualification.assemble(args)
            contract = json.loads((output / 'share/exomonad/native-build-contract.json').read_text())
            qualification.verify_recipe_workspace(output, contract)
            self.assertEqual(contract['test_fixtures']['files'], {
                fixture.relative_to(source).as_posix(): qualification.sha256(fixture)})
            self.assertEqual((output / qualification.TEST_FIXTURE_ROOT / fixture.relative_to(source)).read_bytes(),
                             fixture.read_bytes())
            self.assertFalse((output / qualification.TEST_FIXTURE_ROOT / fixture.relative_to(source)).is_symlink())
            self.assertEqual((output / 'share/exomonad/test-fixtures.json').read_bytes(),
                             (source / qualification.TEST_FIXTURE_MANIFEST).read_bytes())
            qualification.verify_browser_driver(output / qualification.BROWSER_DRIVER_ROOT, contract)
            qualification.verify_harness_performance_roster(output, contract)
            self.assertEqual((output / qualification.HARNESS_PERFORMANCE_ROSTER_RESOURCE).read_bytes(), roster.read_bytes())
            self.assertEqual(contract['source_inputs'][qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE], qualification.sha256(roster))
            self.assertNotIn(qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE, contract['test_fixtures']['files'])
            reporter_source = Path(__file__).resolve().parents[1] / 'harness-usecase-perf-report.py'
            reporter_path = output / 'share/exomonad/harness-usecase-perf-report.py'
            shutil.copy2(reporter_source, reporter_path)
            frozen = root / 'frozen'
            shutil.copytree(output, frozen, symlinks=False)
            for layout in (output, frozen):
                retained_reporter = layout / 'share/exomonad/harness-usecase-perf-report.py'
                spec = importlib.util.spec_from_file_location('retained_roster', retained_reporter)
                reporter = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(reporter)
                self.assertEqual(reporter.THREE_ACTOR_ROSTER_PATH, layout / qualification.HARNESS_PERFORMANCE_ROSTER_RESOURCE)
                qualification.verify_harness_performance_roster(layout, contract)
            for change in ('missing', 'changed'):
                with self.subTest(change=change):
                    resource = frozen / qualification.HARNESS_PERFORMANCE_ROSTER_RESOURCE
                    if change == 'missing':
                        resource.unlink()
                        with self.assertRaises(FileNotFoundError):
                            spec.loader.exec_module(reporter)
                    else:
                        resource.write_text('["different-phase"]\n')
                    with self.assertRaisesRegex(ValueError, 'performance roster'):
                        qualification.verify_harness_performance_roster(frozen, contract)
                    resource.write_bytes(roster.read_bytes())
            roster.unlink()
            args.output = root / 'missing-roster-assembly'
            with patch.object(qualification, 'native_runtime_tools', return_value=tools), \
                 patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)), \
                 patch.object(qualification, 'verify_workspace_bundle'), \
                 self.assertRaisesRegex(ValueError, 'source snapshot lacks'):
                qualification.assemble(args)
            self.assertEqual(qualification.inventory(output / qualification.BROWSER_DRIVER_ROOT),
                             qualification.inventory(browser_driver))

    def test_performance_roster_requires_declared_source_and_regular_retained_bytes(self):
        for mutation in ('missing-source-contract', 'wrong-source-hash', 'missing', 'changed', 'alias'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                bundle = Path(directory) / 'bundle'
                source = Path(__file__).resolve().parents[2]
                qualification.copy_harness_performance_roster(source, bundle)
                resource = bundle / qualification.HARNESS_PERFORMANCE_ROSTER_RESOURCE
                contract = {'source_inputs': {qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE:
                                             qualification.sha256(source / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE)}}
                qualification.verify_harness_performance_roster(bundle, contract)
                if mutation == 'missing-source-contract':
                    contract['source_inputs'].clear()
                elif mutation == 'wrong-source-hash':
                    contract['source_inputs'][qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE] = '0' * 64
                elif mutation == 'missing':
                    resource.unlink()
                elif mutation == 'changed':
                    resource.write_text('["changed"]\n')
                else:
                    retained = resource.with_suffix('.retained')
                    resource.rename(retained)
                    resource.symlink_to(retained.name)
                with self.assertRaisesRegex(ValueError, 'performance roster'):
                    qualification.verify_harness_performance_roster(bundle, contract)
                observed = qualification.inventory(bundle)
                with self.assertRaisesRegex(ValueError, 'performance roster'):
                    qualification.verify_harness_performance_roster(bundle, contract, observed)

    def test_browser_driver_rejects_changed_authored_inputs_and_dependency_artifacts(self):
        for relative in ('driver.mjs', 'package.json', 'package-lock.json',
                         'node_modules/playwright/index.js'):
            for change in ('replace', 'delete'):
                with self.subTest(relative=relative, change=change), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    driver = root / 'driver'
                    inputs = browser_driver_fixture(root / 'source', driver)
                    contract = {'source_inputs': inputs,
                                'browser_driver': qualification.browser_driver_record(driver, inputs)}
                    qualification.verify_browser_driver(driver, contract)
                    path = driver / relative
                    if change == 'replace':
                        path.write_text('bytes from another build\n')
                    else:
                        path.unlink()
                    with self.assertRaisesRegex(ValueError, 'browser driver differs'):
                        qualification.verify_browser_driver(driver, contract)

    def test_browser_driver_requires_owned_source_and_complete_dependency_tree(self):
        for change in ('missing-source', 'missing-contract', 'wrong-target', 'missing-dependencies',
                       'extra-dependency', 'changed-mode'):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                driver = root / 'driver'
                inputs = browser_driver_fixture(root / 'source', driver)
                contract = {'source_inputs': inputs,
                            'browser_driver': qualification.browser_driver_record(driver, inputs)}
                if change == 'missing-source':
                    del inputs['build/testing/browser/driver.mjs']
                elif change == 'missing-contract':
                    del contract['browser_driver']
                elif change == 'wrong-target':
                    contract['browser_driver']['target'] = '//other:driver'
                elif change == 'missing-dependencies':
                    shutil.rmtree(driver / 'node_modules')
                elif change == 'extra-dependency':
                    (driver / 'node_modules/extra.js').write_text('unowned code')
                else:
                    (driver / 'driver.mjs').chmod(0o755)
                with self.assertRaisesRegex(ValueError, 'browser driver'):
                    qualification.verify_browser_driver(driver, contract)

    def test_former_facade_target_cannot_issue_a_host_bundle_artifact(self):
        # Matching bytes from an obsolete issuing target do not establish the
        # ownership required by a bundle built from the split host package.
        for relative, old_target in (
            ('bin/exomonad-unwrapped', '//bridge/facade:exomonad'),
            ('bin/exomonad-view-helper', '//bridge/facade:exomonad-view-helper'),
            ('bin/tidepool-tests', '//bridge/facade:tidepool_unit_tests'),
        ):
            with self.subTest(relative=relative), tempfile.TemporaryDirectory() as directory:
                bundle = Path(directory)
                contract = {'artifacts': {}}
                observed = {}
                for path, target in qualification.ARTIFACT_TARGETS.items():
                    contract['artifacts'][path] = {'target': target, 'sha256': 'same-bytes'}
                    observed[path] = {'sha256': 'same-bytes'}
                contract['artifacts'][relative]['target'] = old_target
                with self.assertRaisesRegex(ValueError, 'mixed native build artifact: ' + relative):
                    qualification.verify_artifact_contract(bundle, contract, observed)

    def test_artifact_contract_reuses_the_verified_inventory_without_rehashing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            bundle = root / 'bundle'
            inputs = browser_driver_fixture(root / 'source', bundle / qualification.BROWSER_DRIVER_ROOT)
            inputs.update(recipe_workspace_fixture(root / 'source', root / 'recipe-resource'))
            contract = {'source_inputs': inputs, 'artifacts': {},
                        'browser_driver': qualification.browser_driver_record(
                            bundle / qualification.BROWSER_DRIVER_ROOT, inputs)}
            contract['recipe_workspace'] = qualification.copy_recipe_workspace(inputs, root / 'recipe-resource', bundle)
            for relative, target in qualification.ARTIFACT_TARGETS.items():
                path = bundle / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('artifact: ' + relative)
                contract['artifacts'][relative] = {'target': target, 'sha256': qualification.sha256(path)}
            qualification.copy_harness_performance_roster(Path(__file__).resolve().parents[2], bundle)
            contract['source_inputs'][qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE] = qualification.sha256(
                Path(__file__).resolve().parents[2] / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE)
            files = qualification.inventory(bundle)
            descriptor = {'inventory': files, 'inventory_sha256': qualification.digest_inventory(files)}
            observed = qualification.verify_frozen_inventory(bundle, descriptor)
            with patch.object(qualification, 'sha256', side_effect=AssertionError('duplicate file scan')):
                qualification.verify_artifact_contract(bundle, contract, observed)
                del observed['bin/tidepool-tests']
                with self.assertRaisesRegex(ValueError, 'mixed native build artifact'):
                    qualification.verify_artifact_contract(bundle, contract, observed)

    def test_frozen_roster_requires_shutdown_and_restored_settlement_regressions(self):
        cohorts = qualification.cohorts()
        self.assertIn(qualification.M2_SHUTDOWN_TEST, cohorts['m2']['tests'])
        self.assertIn(qualification.M2_COORDINATOR_TEST, cohorts['m2']['tests'])
        regressions = cohorts['unified-regressions']
        self.assertEqual(regressions['expected_count'], 5)
        self.assertEqual(len(set(regressions['tests'])), 5)
        self.assertFalse(regressions['ignored'])

    def test_specialist_cohort_seals_real_harness_scenarios_and_cleanup(self):
        specialist = qualification.cohorts()['persona-specialists']
        self.assertEqual(specialist['tests'], [
            'actor_host::researcher_acceptance_tests::source_backed_web_researcher_settles_two_typed_requests',
            'actor_host::researcher_acceptance_tests::dedicated_web_researcher_uses_the_same_injected_transport',
            'actor_host::researcher_acceptance_tests::source_backed_reply_refuses_invalid_and_queued_domain_then_settles_once',
            'actor_host::persona_file_tools_acceptance_tests::installed_file_tools_repair_a_draft_after_notebook_refusal_without_compilation',
        ])
        self.assertEqual(specialist['expected_count'], 4)
        self.assertFalse(specialist['ignored'])
        self.assertEqual(specialist['compiler_mode'], 'owned-resident')
        self.assertEqual(specialist['max_jobs'], 1)
        self.assertTrue(specialist['retain_artifacts'])
        self.assertTrue(specialist['require_confirmed_cleanup'])
        self.assertEqual(specialist['required_startup_mode'], 'prepared')
        self.assertEqual(specialist['required_stdlib_mode'], 'catalog-backed')
        self.assertEqual(set(specialist['required_environment']), {
            'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_PREPARED_ROOT_ENTRY',
            'EXOMONAD_EMBEDDED_ASSET_ROOT', 'TIDEPOOL_TEST_FIXTURE_ROOT',
        })

    def test_recursive_m3_seals_recursive_and_asynchronous_cases_with_existing_runtime_owner(self):
        recursive = qualification.cohorts()['m3-recursive']
        self.assertEqual(recursive['tests'], [
            'actor_host::scripted_recursive_acceptance::production_harness_recursive_captured_helper_and_typed_replies',
            'actor_host::scripted_recursive_acceptance::production_harness_fresh_default_workspace_shell_and_typed_text_reply',
            'actor_host::embedded_agent_spec_tests::accepted_reply_resumes_after_parked_notebook_and_provider_completion',
        ])
        self.assertEqual(recursive['expected_count'], 3)
        self.assertTrue(recursive['ignored'])
        self.assertEqual(recursive['compiler_mode'], 'owned-resident')
        self.assertEqual(recursive['max_jobs'], 1)
        self.assertEqual(recursive['required_startup_mode'], 'prepared')
        self.assertEqual(recursive['required_stdlib_mode'], 'catalog-backed')
        self.assertEqual(set(recursive['required_environment']),
                         {'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_PREPARED_ROOT_ENTRY'})
        self.assertNotIn('measurement_reporter', recursive)

    def test_skill_workflow_uses_the_counted_production_recipe_scenarios(self):
        skill = qualification.cohorts()['skill-workflow']
        self.assertEqual(skill['tests'], [
            'actor_host::documentation_tests::actor_reuse_skill_recipe_retains_typed_request_history',
            'actor_host::documentation_tests::routing_skill_recipe_executes_the_published_record_join',
            'actor_host::documentation_tests::notebook_forms_skill_recipe_executes_published_authoring_forms',
            'actor_host::documentation_tests::jev_skill_recipe_executes_the_published_packets',
        ])
        self.assertEqual(skill['expected_count'], 4)
        self.assertFalse(skill['ignored'])
        self.assertEqual(skill['timeout'], 1800)
        self.assertEqual(skill['compiler_mode'], 'owned-resident')
        self.assertEqual(skill['max_jobs'], 1)
        self.assertTrue(skill['retain_artifacts'])
        self.assertEqual(skill['required_startup_mode'], 'prepared')
        self.assertEqual(skill['required_stdlib_mode'], 'catalog-backed')
        self.assertEqual(set(skill['required_environment']),
                         {'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_PREPARED_ROOT_ENTRY'})
        self.assertNotIn('actor_host::documentation_tests::skill_recipe_receives_its_typed_request',
                         skill['tests'])

    def test_production_performance_controls_have_separate_sealed_rosters(self):
        expected = {
            "repeat-launch": ("prepare-once-repeated-launch", "production_harness_prepare_once_repeated_launch"),
            "notebook-reuse": ("notebook-a-a-b-a", "production_harness_notebook_a_a_b_a"),
            "persona": ("persona-workbench", "production_harness_persona_workbench_history"),
            "concurrent-children": ("two-children-concurrent", "production_harness_two_children_execute_concurrently"),
        }
        selected = qualification.cohorts()
        for suffix, (roster, test) in expected.items():
            with self.subTest(control=suffix):
                cohort = selected["harness-performance-" + suffix]
                self.assertEqual(cohort["workload_cohort"], roster)
                self.assertEqual(cohort["expected_count"], 1)
                self.assertEqual(len(cohort["tests"]), 1)
                self.assertTrue(cohort["tests"][0].endswith("::" + test))
                self.assertTrue(cohort["ignored"])
                self.assertEqual(cohort["compiler_mode"], "owned-resident")
                self.assertEqual(cohort["max_jobs"], 1)
                self.assertEqual(cohort["required_stdlib_mode"], "catalog-backed")
                self.assertEqual(cohort["required_startup_mode"], "prepared")
                self.assertIn("TIDEPOOL_PREPARED_BUILTIN_ENTRIES", cohort["required_environment"])
                self.assertEqual(cohort["measurement_reporter"], qualification.HARNESS_PERFORMANCE_REPORTER)
                if suffix in ("persona", "notebook-reuse"):
                    self.assertEqual(cohort["required_workspace_route"], "prepared-workspace")

    def test_result_delivery_seals_actual_machine_and_value_premises_separately_from_m2(self):
        cohorts = qualification.cohorts()
        result = cohorts['result-delivery']
        self.assertEqual(len(result['tests']), len(set(result['tests'])))
        self.assertEqual(result['expected_count'], 6)
        self.assertEqual(len(result['tests']), result['expected_count'])
        self.assertFalse(result['ignored'])
        self.assertEqual(result['compiler_mode'], 'owned-resident')
        self.assertEqual(result['max_jobs'], 2)
        self.assertTrue(result['retain_artifacts'])
        self.assertTrue(result['require_confirmed_cleanup'])
        self.assertEqual(result['mode'], 'model_free_resident_cluster')
        self.assertEqual(set(result['case_premises']), set(result['tests']))
        self.assertTrue(set(result['tests']).isdisjoint(cohorts['m2']['tests']))
        self.assertEqual(len(cohorts['m2']['tests']), 9)
        for premises in result['case_premises'].values():
            self.assertIn('placement', premises)
            self.assertIn('input_path', premises)

    def test_result_delivery_preserves_failed_missing_and_unconfirmed_runner_receipts(self):
        """Synthetic receipts test qualification refusal, not runtime success."""
        selected = list(qualification.RESULT_DELIVERY_CASES)
        for mutation in ('control', 'missing', 'duplicate', 'zero', 'unknown', 'boolean',
                         'failed', 'nonzero_exit', 'missing_hosted_cleanup',
                         'failed_compiler_cleanup'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                path = root / 'descriptor.json'
                path.write_text('sealed descriptor')
                descriptor = {
                    'external_inputs': {'runtime_tools': {'path': '/frozen/tools'}},
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'cohorts': qualification.cohorts(), 'environment': {},
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                    'profile': 'fast-dev', 'stdlib_mode': 'catalog-backed',
                }
                output = root / 'evidence'

                def execute(command, **kwargs):
                    self.assertEqual([command[i + 1] for i, word in enumerate(command)
                                      if word == '--exact'], selected)
                    self.assertEqual(command[command.index('--expected-count') + 1], '6')
                    self.assertIn('--retain-artifacts', command)
                    self.assertNotIn('--ignored', command)
                    names = selected[:-1] if mutation == 'missing' else list(selected)
                    if mutation == 'duplicate':
                        names[-1] = names[0]
                    for index, name in enumerate(names):
                        execution = {
                            'executed_test_count': 1, 'exit_code': 0,
                            'process_cleanup_status': 'confirmed',
                            'hosted_cleanup_status': 'confirmed',
                            'compiler_cleanup_status': 'confirmed',
                        }
                        if index == len(names) - 1:
                            if mutation in ('zero', 'unknown', 'boolean'):
                                execution['executed_test_count'] = {'zero': 0, 'unknown': None, 'boolean': True}[mutation]
                            elif mutation == 'nonzero_exit':
                                execution['exit_code'] = 101
                            elif mutation == 'missing_hosted_cleanup':
                                del execution['hosted_cleanup_status']
                            elif mutation == 'failed_compiler_cleanup':
                                execution['compiler_cleanup_status'] = 'unconfirmed'
                        qualification.write_json(output / f'tests/{index}.json', {
                            'test': name, 'execution': execution,
                            'passed': not (mutation == 'failed' and index == len(names) - 1),
                        })
                    return subprocess.CompletedProcess(command, 0)

                with patch.dict(os.environ, {}, clear=True), \
                     patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    code = qualification.main([
                        'run', str(path), '--cohort', 'result-delivery',
                        '--output', str(output), '--jobs', '2'])
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(code, int(mutation != 'control'))
                self.assertEqual(report['behavior_selection_completed'], mutation == 'control')
                self.assertEqual(report['expected_count'], 6)
                self.assertEqual(report['runner_exit_code'], 0)
                if mutation in ('missing', 'duplicate', 'unknown', 'boolean'):
                    self.assertIsNone(report['executed_test_count'])
                if mutation in ('missing', 'unknown', 'boolean'):
                    self.assertEqual(report['unknown_execution_count'], 1)
                    self.assertEqual(report['observed_executed_test_subtotal'], 5)
                self.assertEqual(set(report['case_premises']), set(selected))
                self.assertEqual(all(case['verified'] for case in report['case_premises'].values()),
                                 mutation == 'control')
                for name, case in report['case_premises'].items():
                    self.assertEqual(case['premises'], qualification.RESULT_DELIVERY_CASES[name])

    def test_recursive_m3_requires_every_exact_executed_receipt(self):
        selected = qualification.M3_RECURSIVE_TESTS
        cases = [('control', None)] + [
            (mutation, index)
            for index in range(len(selected))
            for mutation in ('missing', 'duplicate', 'zero', 'failed')
        ]
        for mutation, affected in cases:
            with self.subTest(mutation=mutation, affected=affected), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor_path = root / 'descriptor.json'
                descriptor_path.write_text('sealed descriptor')
                environment = {name: '/frozen/' + name for name in
                               qualification.cohorts()['m3-recursive']['required_environment']}
                descriptor = {
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(), 'stdlib_mode': 'catalog-backed',
                    'startup_mode': 'prepared', 'environment': environment,
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40, 'profile': 'fast-dev',
                }
                output = root / 'evidence'

                def execute(command, **kwargs):
                    self.assertEqual([command[index + 1] for index, value in enumerate(command)
                                      if value == '--exact'], selected)
                    self.assertEqual(command[command.index('--expected-count') + 1], str(len(selected)))
                    self.assertEqual(command[command.index('--jobs') + 1], '1')
                    self.assertEqual(command[command.index('--compiler-mode') + 1], 'owned-resident')
                    self.assertIn('--ignored', command)
                    self.assertIn('--delegated-service', command)
                    self.assertEqual(command[command.index('--service-slice') + 1],
                                     'tidepool-completion-build.slice')
                    self.assertEqual(kwargs['env'], {**qualification.execution_environment(descriptor),
                                                    'EXOMONAD_NIX_OFFLINE': '1'})
                    tests = output / 'tests'
                    tests.mkdir()
                    names = selected.copy()
                    if mutation == 'missing':
                        names.pop(affected)
                    if mutation == 'duplicate':
                        names[affected] = selected[(affected + 1) % len(selected)]
                    for index, name in enumerate(names):
                        qualification.write_json(tests / f'{index}.json', {
                            'test': name,
                            'passed': not (index == affected and mutation == 'failed'),
                            'execution': {'executed_test_count': int(not (index == affected and mutation == 'zero')),
                                          'exit_code': 0, 'process_cleanup_status': 'confirmed',
                                          'hosted_cleanup_status': 'confirmed', 'compiler_cleanup_status': 'confirmed'},
                        })
                    return subprocess.CompletedProcess(command, 0)

                with patch.dict(os.environ, {}, clear=True), \
                     patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    code = qualification.main([
                        'run', str(descriptor_path), '--cohort', 'm3-recursive', '--jobs', '1',
                        '--output', str(output), '--delegated-service',
                        '--service-slice', 'tidepool-completion-build.slice',
                    ])
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(code, int(mutation != 'control'))
                self.assertEqual(report['behavior_selection_completed'], mutation == 'control')
                self.assertEqual(report['expected_count'], len(selected))
                self.assertEqual(report['runner_exit_code'], 0)

    def test_recursive_m3_missing_bundle_resources_refuses_before_execution(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor = {
                'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                'cohorts': qualification.cohorts(), 'stdlib_mode': 'catalog-backed',
                'startup_mode': 'prepared', 'environment': {},
            }
            output = root / 'evidence'
            with patch.object(qualification, 'verify', return_value=descriptor), \
                 patch.object(qualification.subprocess, 'run') as execute, \
                 contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(qualification.main([
                    'run', str(root / 'qualification.json'), '--cohort', 'm3-recursive',
                    '--output', str(output)]), 1)
            execute.assert_not_called()
            self.assertFalse(output.exists())

    def test_old_qualification_schema_requires_its_own_frozen_reader(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            path = root / qualification.DESCRIPTOR
            qualification.write_json(path, {'schema': 1, 'kind': 'native-runtime-qualification',
                                             'bundle_root': str(root)})
            with self.assertRaisesRegex(ValueError, 'unsupported schema'):
                qualification.verify(path)

    def test_older_unsealed_cohorts_require_their_own_frozen_reader(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            path = root / qualification.DESCRIPTOR
            older = qualification.cohorts()
            older.pop('harness-performance')
            for name in ('m2', 'm1', 'unified-regressions'):
                older[name].pop('compiler_mode')
            qualification.write_json(path, {
                'schema': qualification.QUALIFICATION_SCHEMA, 'kind': 'native-runtime-qualification',
                'bundle_root': str(root), 'stdlib_mode': 'catalog-backed',
                'feature_profile': 'embedded-native', 'programs': qualification.programs(root),
                'cohorts': older,
            })
            with self.assertRaisesRegex(ValueError, 'mandatory test cohorts'):
                qualification.verify(path)

    def test_runtime_cohorts_refuse_direct_or_unsealed_modes_before_launch(self):
        for name in qualification.cohorts():
            for mode in ('direct', None, 'unrecognized'):
                with self.subTest(cohort=name, mode=mode), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    descriptor = {
                        'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                        'cohorts': qualification.cohorts(),
                    }
                    options = []
                    if mode == 'direct':
                        options = ['--compiler-mode', 'direct']
                    elif mode is None:
                        descriptor['cohorts'][name].pop('compiler_mode')
                    else:
                        descriptor['cohorts'][name]['compiler_mode'] = mode
                    output = root / 'evidence'
                    with patch.object(qualification, 'verify', return_value=descriptor), \
                         patch.object(qualification.subprocess, 'run') as execute, \
                         contextlib.redirect_stderr(io.StringIO()):
                        self.assertEqual(qualification.main([
                            'run', str(root / 'qualification.json'), '--cohort', name,
                            '--output', str(output), *options]), 1)
                    execute.assert_not_called()
                    self.assertFalse(output.exists())

    def test_catalog_resources_cross_frozen_cohort_delegation_without_ambient_selection(self):
        runner_spec = importlib.util.spec_from_file_location(
            'frozen_resource_runner', SCRIPT.parent.parent / 'rust/isolated-libtest.py')
        runner = importlib.util.module_from_spec(runner_spec)
        runner_spec.loader.exec_module(runner)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            resources = {}
            for name in (*runner.OWNED_COMPILER_RESOURCES, 'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_PREPARED_ROOT_ENTRY',
                         'TIDEPOOL_PREPARED_BUILTIN_ENTRIES', 'TIDEPOOL_TEST_FIXTURE_ROOT'):
                resource = root / name
                resource.write_text('declared runtime resource')
                resources[name] = str(resource)
            config = Path(resources['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'])
            config.with_suffix('.sha256').write_text(hashlib.sha256(config.read_bytes()).hexdigest() + '\n')
            descriptor_path = root / 'qualification.json'
            descriptor_path.write_text('sealed descriptor')
            descriptor = {
                'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                'cohorts': qualification.cohorts(), 'environment': resources,
                'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                'profile': 'production', 'stdlib_mode': 'catalog-backed',
            }

            def execute(command, **kwargs):
                declared = [command[index + 1] for index, value in enumerate(command)
                            if value == '--resource-env']
                self.assertEqual(set(declared), set(resources))
                with patch.dict(os.environ, kwargs['env'], clear=True):
                    runner.resolve_resource_environment(declared)
                    runner.validate_owned_compiler_resources(declared)
                    delegated, _ = runner.delegated_command(
                        ['/frozen/libtest'], 1800, 'app.slice', {},
                        environment=os.environ, declared_resources=declared)
                    for name, path in resources.items():
                        self.assertIn(f'--setenv={name}={path}', delegated)
                    self.assertFalse(any('ambient-endpoint' in value for value in delegated))
                tests = root / 'evidence/tests'
                tests.mkdir()
                for index, test in enumerate(qualification.PREPARED_CHILD_TESTS):
                    qualification.write_json(tests / f'case-{index}.json', {
                        'test': test, 'passed': True,
                        'execution': {'executed_test_count': 1, 'exit_code': 0,
                                      'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                                      'compiler_cleanup_status': 'confirmed'}})
                return subprocess.CompletedProcess(command, 0)

            with patch.object(qualification, 'verify', return_value=descriptor), \
                 patch.object(qualification.subprocess, 'run', side_effect=execute), \
                 patch.dict(os.environ, {
                     'TIDEPOOL_COMPILER_MODULES': '/ambient-catalog',
                     'TIDEPOOL_PREPARED_ROOT_ENTRY': '/ambient-entry',
                     'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/ambient-endpoint'}):
                self.assertEqual(qualification.main([
                    'run', str(descriptor_path), '--cohort', 'prepared-child',
                    '--output', str(root / 'evidence'), '--delegated-service']), 0)

    def test_prepared_child_cohort_selects_frozen_native_case_and_refuses_incomplete_execution(self):
        outcomes = [('complete', 1, True, 0), ('missing-default', 1, True, 1), ('empty', 0, True, 1),
                    ('unknown', None, True, 1), ('failed', 1, False, 1)]
        for label, count, passed, expected in outcomes:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor_path = root / 'qualification.json'
                descriptor_path.write_text('frozen descriptor')
                descriptor = {
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(), 'environment': {},
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                    'profile': 'production', 'stdlib_mode': 'catalog-backed',
                }
                output = root / 'evidence'
                commands = []
                def execute(command, **kwargs):
                    commands.append(command)
                    selected = qualification.PREPARED_CHILD_TESTS
                    if label == 'missing-default':
                        selected = selected[:1]
                    for index, test in enumerate(selected):
                        qualification.write_json(output / f'tests/case-{index}.json', {
                            'test': test, 'passed': passed,
                            'execution': {'executed_test_count': count, 'exit_code': 0 if passed else 101,
                                          'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                                          'compiler_cleanup_status': 'confirmed'}})
                    return subprocess.CompletedProcess(command, 0)
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    code = qualification.main(['run', str(descriptor_path), '--cohort', 'prepared-child',
                                               '--output', str(output)])
                self.assertEqual(code, expected)
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(report['behavior_selection_completed'], expected == 0)
                self.assertEqual(report['expected_count'], len(qualification.PREPARED_CHILD_TESTS))
                command = commands[0]
                self.assertEqual(command[2], '/frozen/libtest')
                self.assertEqual(command[command.index('--compiler-mode') + 1], 'owned-resident')
                self.assertEqual(command[command.index('--expected-count') + 1],
                                 str(len(qualification.PREPARED_CHILD_TESTS)))
                self.assertEqual(command[command.index('--timeout') + 1], '1800')
                self.assertIn('--ignored', command)
                self.assertEqual([command[index + 1] for index, value in enumerate(command)
                                  if value == '--exact'], qualification.PREPARED_CHILD_TESTS)

    def test_prepared_child_cohort_refuses_other_compiler_mode_and_parallel_execution(self):
        for options in (['--compiler-mode', 'direct'], ['--jobs', '2']):
            with self.subTest(options=options), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor = {'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                              'cohorts': qualification.cohorts()}
                output = root / 'evidence'
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run') as execute, \
                     contextlib.redirect_stderr(io.StringIO()):
                    self.assertEqual(qualification.main(['run', str(root / 'qualification.json'),
                        '--cohort', 'prepared-child', '--output', str(output), *options]), 1)
                execute.assert_not_called()
                self.assertFalse(output.exists())

    def test_prepared_child_smoke_seals_one_original_case_and_rejects_incomplete_receipts(self):
        cohort = qualification.cohorts()['prepared-child-smoke']
        self.assertEqual(cohort['tests'], [
            'actor_host::prepared_runtime_acceptance::production_prepared_toolset_one_child_executes_original_native_probe'])
        self.assertEqual(cohort['expected_count'], 1)
        self.assertTrue(cohort['ignored'])
        self.assertEqual(cohort['max_jobs'], 1)
        self.assertEqual(cohort['compiler_mode'], 'owned-resident')
        self.assertEqual(cohort['required_startup_mode'], 'prepared')
        self.assertEqual(cohort['required_stdlib_mode'], 'catalog-backed')
        outcomes = [('complete', 1, True, 0), ('zero', 0, True, 1),
                    ('unknown', None, True, 1), ('missing', None, True, 1), ('failed', 1, False, 1)]
        for label, count, passed, expected in outcomes:
            with self.subTest(outcome=label), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor_path = root / 'qualification.json'
                descriptor_path.write_text('frozen descriptor')
                output = root / 'evidence'
                descriptor = {
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(),
                    'environment': {name: '/frozen/' + name for name in cohort['required_environment']},
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                    'profile': 'fast-dev', 'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                }
                def execute(command, **kwargs):
                    self.assertEqual([command[index + 1] for index, value in enumerate(command)
                                      if value == '--exact'], cohort['tests'])
                    self.assertEqual(command[command.index('--expected-count') + 1], '1')
                    self.assertIn('--ignored', command)
                    execution = captured_execution({
                        'schema': 1, 'status': 'finished', 'executed_test_count': count,
                        'exit_code': 0 if passed else 101,
                        'process_cleanup_status': 'confirmed',
                        'hosted_cleanup_status': 'confirmed',
                        'compiler_cleanup_status': 'confirmed',
                    })
                    if label == 'missing':
                        del execution['executed_test_count']
                    qualification.write_json(output / 'tests/case.json', {
                        'version': 2, 'test': cohort['tests'][0], 'passed': passed,
                        'execution': execution})
                    return subprocess.CompletedProcess(command, 0)
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    self.assertEqual(qualification.main([
                        'run', str(descriptor_path), '--cohort', 'prepared-child-smoke',
                        '--output', str(output), '--jobs', '1']), expected)
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(report['schema'], 2)
                self.assertEqual(report['behavioral_completed'], expected == 0)
                self.assertEqual(report['behavior_selection_completed'], expected == 0)
                self.assertEqual(report['executed_test_count'], count)
                self.assertEqual(report['unknown_execution_count'], int(count is None))
                self.assertEqual(report['tests'][0]['passed'], passed)

    def test_persona_startup_seals_exact_history_and_preserves_incomplete_receipts(self):
        cohort = qualification.cohorts()['persona-startup']
        self.assertEqual(cohort['tests'], [
            'actor_host::startup_persona_acceptance_tests::actual_persona_arrives_refreshes_and_retires_without_judgment',
            'actor_host::startup_persona_acceptance_tests::persona_web_selection_retains_native_judgment_and_empty_control',
            'actor_host::startup_persona_acceptance_tests::persona_with_shared_workspace_keeps_effects_and_later_cells_usable',
            'actor_host::embedded_recovery_tests::production_persona_crash_preserves_edited_context_without_reinitialization',
            'actor_host::coherent_reload_acceptance_tests::coherent_reload_replaces_the_notebook_and_prompts_without_rewriting_issued_work',
            'actor_host::embedded_recovery_tests::production_coherent_reload_recovers_published_configuration_without_recapturing_draft',
            'actor_host::embedded_recovery_tests::production_coherent_reload_recovery_refuses_corrupt_selected_installer',
            'actor_host::coherent_reload_acceptance_tests::standard_reload_retains_complete_large_source_receipts_after_publication',
            'actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_binding_without_trailing_units',
            'actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_declaration_without_trailing_units',
            'actor_host::coherent_reload_acceptance_tests::reload_rejects_bound_result_without_trailing_units',
            'actor_host::coherent_reload_acceptance_tests::bindingless_reload_rejects_trailing_effects_without_replaying_reload',
            'actor_host::startup_context_acceptance_tests::released_root_startup_already_owns_its_source_generation'])
        self.assertEqual(cohort['expected_count'], 13)
        self.assertFalse(cohort['ignored'])
        self.assertEqual(cohort['max_jobs'], 1)
        self.assertEqual(cohort['compiler_mode'], 'owned-resident')
        shared_history = 'actor_host::startup_persona_acceptance_tests::persona_with_shared_workspace_keeps_effects_and_later_cells_usable'
        crash_history = 'actor_host::embedded_recovery_tests::production_persona_crash_preserves_edited_context_without_reinitialization'
        for mutation in ('control', 'missing', 'missing_shared_history', 'duplicate', 'zero', 'unknown', 'failed', 'nonzero_exit', 'unobserved_host'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor_path = root / 'qualification.json'
                descriptor_path.write_text('frozen descriptor')
                output = root / 'evidence'
                resources = {name: '/frozen/' + name for name in cohort['required_environment']}
                descriptor = {
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(), 'environment': resources,
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                    'profile': 'fast-dev', 'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                }

                def execute(command, **kwargs):
                    self.assertEqual(command[:3], ['/frozen/runtime-tools/bin/python3',
                                                   '/frozen/runner', '/frozen/libtest'])
                    self.assertEqual([command[i + 1] for i, word in enumerate(command)
                                      if word == '--exact'], cohort['tests'])
                    self.assertEqual(command[command.index('--expected-count') + 1], '13')
                    self.assertIn('--retain-artifacts', command)
                    self.assertNotIn('--ignored', command)
                    for name, path in resources.items():
                        self.assertEqual(kwargs['env'][name], path)
                    self.assertIn('TIDEPOOL_TEST_FIXTURE_ROOT',
                                  [command[i + 1] for i, word in enumerate(command)
                                   if word == '--resource-env'])
                    names = list(cohort['tests'])
                    if mutation == 'missing':
                        names.pop()
                    elif mutation == 'missing_shared_history':
                        names.remove(shared_history)
                    elif mutation == 'duplicate':
                        names[-1] = names[0]
                    for index, name in enumerate(names):
                        count = 0 if mutation == 'zero' else None if mutation == 'unknown' else 1
                        qualification.write_json(output / f'tests/{index}.json', {
                            'test': name, 'passed': mutation != 'failed',
                            'execution': {'executed_test_count': count,
                                          'exit_code': 101 if mutation == 'nonzero_exit' else 0,
                                          'process_cleanup_status': 'confirmed',
                                          'hosted_cleanup_status': 'not_observed' if mutation == 'unobserved_host' and name == crash_history else 'confirmed',
                                          'compiler_cleanup_status': 'confirmed'}})
                    return subprocess.CompletedProcess(command, 0)

                with patch.dict(os.environ, {'EXOMONAD_EMBEDDED_ASSET_ROOT': '/ambient/web'}), \
                     patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    code = qualification.main(['run', str(descriptor_path), '--cohort', 'persona-startup',
                                               '--output', str(output), '--jobs', '1'])
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(code, int(mutation != 'control'))
                self.assertEqual(report['behavior_selection_completed'], mutation == 'control')
                self.assertEqual(report['expected_count'], 13)
                if mutation in ('control', 'unobserved_host'):
                    crash = next(record for record in report['tests']
                                 if record['test'] == crash_history)
                    self.assertEqual(crash['execution']['hosted_cleanup_status'],
                                     'not_observed' if mutation == 'unobserved_host' else 'confirmed')

    def test_reload_and_startup_roster_uses_existing_host_selectors_and_resources(self):
        root = SCRIPT.parents[2]
        host = root / 'exomonad/host'
        rules = {}
        for node in ast.parse((host / 'BUCK').read_text()).body:
            if isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
                fields = {field.arg: field.value for field in node.value.keywords}
                if isinstance(fields.get('name'), ast.Constant):
                    rules[fields['name'].value] = fields
        binary = 'exomonad_host_unit_tests'
        self.assertEqual(qualification.ARTIFACT_TARGETS['bin/tidepool-tests'], '//exomonad/host:' + binary)
        self.assertEqual(qualification.programs(Path('/frozen'))['libtest'], '/frozen/bin/tidepool-tests')
        sources = ast.literal_eval(rules[binary + '_sources']['mapped_srcs'])
        self.assertEqual(ast.literal_eval(rules[binary]['srcs_filegroup']), ':' + binary + '_sources')
        required = {
            'facade_root_startup_source_test': [
                'actor_host::startup_context_acceptance_tests::released_root_startup_already_owns_its_source_generation'],
            'facade_reload_default_publication_test': [
                'actor_host::coherent_reload_acceptance_tests::standard_reload_retains_complete_large_source_receipts_after_publication'],
            'facade_reload_supersession_test': [
                'actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_binding_without_trailing_units',
                'actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_declaration_without_trailing_units',
                'actor_host::coherent_reload_acceptance_tests::reload_rejects_bound_result_without_trailing_units',
                'actor_host::coherent_reload_acceptance_tests::bindingless_reload_rejects_trailing_effects_without_replaying_reload'],
        }
        cohorts = qualification.cohorts()
        cohort = cohorts['persona-startup']
        self.assertFalse(cohort['ignored'])
        self.assertEqual(cohort['compiler_mode'], 'owned-resident')
        self.assertEqual(cohort['required_stdlib_mode'], 'catalog-backed')
        self.assertEqual(cohort['required_startup_mode'], 'prepared')
        self.assertTrue({'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_PREPARED_ROOT_ENTRY',
                         'EXOMONAD_EMBEDDED_ASSET_ROOT', 'TIDEPOOL_TEST_FIXTURE_ROOT'}
                        <= set(cohort['required_environment']))
        for definition in cohorts.values():
            self.assertEqual(len(definition['tests']), len(set(definition['tests'])))
            self.assertEqual(definition['expected_count'], len(definition['tests']))
        for target, names in required.items():
            rule = rules[target]
            self.assertEqual(ast.literal_eval(rule['binary']), ':' + binary)
            self.assertEqual(ast.literal_eval(rule['exact_tests']), names)
            self.assertFalse(ast.literal_eval(rule['ignored']))
            self.assertEqual(ast.literal_eval(rule['case_compiler_modes']),
                             dict.fromkeys(names, 'owned-resident'))
            self.assertTrue({'TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER', 'TIDEPOOL_TEST_FIXTURE_ROOT',
                             'EXOMONAD_EMBEDDED_ASSET_ROOT', 'TIDEPOOL_COMPILER_DEPLOYMENT',
                             'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'}
                            <= ast.literal_eval(rule['resource_env']).keys())
            for name in names:
                with self.subTest(selector=name):
                    self.assertEqual(sum(definition['tests'].count(name) for definition in cohorts.values()), 1)
                    self.assertIn(name, cohort['tests'])
                    _, module, function = name.split('::')
                    relative = f'src/actor_host/{module}.rs'
                    self.assertEqual(sources[relative], 'exomonad/host/' + relative)
                    source = (host / relative).read_text()
                    self.assertRegex(source, r'#\[tokio::test[^\n]*\]\nasync fn ' + re.escape(function) + r'\(')
                    self.assertIn('mod ' + module + ';', (host / 'src/actor_host.rs').read_text())

    def test_persona_startup_refuses_unmatched_resources_and_parallel_execution(self):
        cohort = qualification.cohorts()['persona-startup']
        mutations = [('jobs', 2), ('stdlib_mode', 'source-backed'), ('startup_mode', 'unprepared')]
        mutations.extend(('environment', name) for name in cohort['required_environment'])
        for field, value in mutations:
            with self.subTest(field=field, value=value), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor = {
                    'cohorts': qualification.cohorts(),
                    'external_inputs': {'runtime_tools': {'path': '/frozen/tools'}},
                    'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                    'environment': {name: '/frozen/' + name for name in cohort['required_environment']}}
                jobs = value if field == 'jobs' else 1
                if field == 'environment':
                    descriptor['environment'].pop(value)
                elif field != 'jobs':
                    descriptor[field] = value
                output = root / 'evidence'
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run') as execute:
                    self.assertEqual(qualification.main([
                        'run', str(root / 'qualification.json'), '--cohort', 'persona-startup',
                        '--output', str(output), '--jobs', str(jobs)]), 1)
                execute.assert_not_called()
                self.assertFalse(output.exists())

    def test_persona_startup_cannot_be_removed_from_the_frozen_descriptor(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            path = root / qualification.DESCRIPTOR
            cohorts = qualification.cohorts()
            cohorts.pop('persona-startup')
            qualification.write_json(path, {
                'schema': qualification.QUALIFICATION_SCHEMA, 'kind': 'native-runtime-qualification',
                'bundle_root': str(root), 'stdlib_mode': 'catalog-backed',
                'feature_profile': 'embedded-native', 'programs': qualification.programs(root),
                'cohorts': cohorts})
            with self.assertRaisesRegex(ValueError, 'mandatory test cohorts'):
                qualification.verify(path)

    def test_harness_performance_seals_resources_and_keeps_behavior_separate_from_measurement(self):
        for label, count, diagnostics, retained, expected in (
                ('complete', 1, True, True, 0),
                ('missing-phase-artifact', 1, True, True, 0),
                ('unjoined-physical-request', 1, True, True, 0),
                ('missing-timing', 1, False, True, 0),
                ('unknown-timing', 1, None, True, 0),
                ('discarded-artifacts', 1, True, False, 0),
                ('empty', 0, True, True, 1)):
            with self.subTest(outcome=label), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                path = root / 'qualification.json'
                path.write_text('frozen descriptor')
                descriptor = {
                    'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(),
                    'environment': {'TIDEPOOL_COMPILER_MODULES': '/frozen/catalog/catalog.json',
                                    'TIDEPOOL_PREPARED_ROOT_ENTRY': '/frozen/root-entry'},
                    'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                    'profile': 'production', 'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                }
                output = root / 'evidence'

                def execute(command, **kwargs):
                    self.assertIn('--retain-artifacts', command)
                    self.assertEqual(command[command.index('--trace-profile') + 1], 'minimal')
                    self.assertIn('--ignored', command)
                    self.assertEqual(command[command.index('--compiler-mode') + 1], 'owned-resident')
                    self.assertEqual([command[index + 1] for index, value in enumerate(command)
                                      if value == '--exact'], qualification.HARNESS_PERFORMANCE_TESTS)
                    self.assertEqual({command[index + 1] for index, value in enumerate(command)
                                      if value == '--resource-env'}, set(descriptor['environment']))
                    qualification.write_json(output / 'tests/case.json', {
                        'test': qualification.HARNESS_PERFORMANCE_TESTS[0], 'passed': True,
                        'execution': {'artifact_root': str(root / 'case/artifacts'),
                                      'executed_test_count': count, 'exit_code': 0,
                                      'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                                      'compiler_cleanup_status': 'confirmed',
                                      'diagnostic_evidence_complete': diagnostics,
                                      'artifacts_retained_after_success': retained}})
                    return subprocess.CompletedProcess(command, 0)

                def measurement(*args, compiler_allowance_selection_confirmed, requested_trace_profile):
                    self.assertEqual(requested_trace_profile, "minimal")
                    self.assertTrue(compiler_allowance_selection_confirmed)
                    records = args[1]
                    paths = args[2]
                    return {'schema': 2, 'assessment': {'kind': 'frozen_workload_timing', 'status': 'insufficient_observations'},
                            'reporter': qualification.HARNESS_PERFORMANCE_REPORTER,
                            'runner_record': str(paths[0]) if paths else None,
                            'qualification': {'prerequisites': {
                                'artifacts_retained': retained, 'runner_passed': count == 1}}}

                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute), \
                     patch.object(qualification, 'analyze_harness_performance', side_effect=measurement) as analyze:
                    code = qualification.main(['run', str(path), '--cohort', 'harness-performance',
                                               '--output', str(output), '--trace-profile', 'minimal'])
                self.assertEqual(code, expected)
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(report['behavioral_completed'], count == 1)
                observed = qualification.read_measurement(output / 'report.json')
                self.assertEqual(report['measurement']['assessment']['kind'], 'frozen_workload_timing')
                self.assertEqual(report['measurement']['assessment']['status'], 'insufficient_observations')
                self.assertEqual(report['measurement']['reporter'], qualification.HARNESS_PERFORMANCE_REPORTER)
                self.assertEqual(report['scheduling']['trace_profile'], 'minimal')
                if count:
                    analyze.assert_called_once()
                    self.assertEqual(observed['runner_record'], str(output / 'tests/case.json'))
                self.assertNotIn('qualification', report['measurement'])
                self.assertEqual(report['behavior_selection_completed'], expected == 0)
                self.assertTrue(report['tests'][0]['passed'])

    def test_actual_report_entry_binds_claims_and_sidecar_without_promoting_behavior_exit(self):
        from scripts.tests.test_harness_usecase_perf_report import HarnessUsecasePerfReportTests, reporter

        publication_faults = {
            "publication-failed": "write", "failed-publication": "write",
            "publication-stat-failed": "stat", "failed-publication-stat": "stat",
            "publication-hash-failed": "hash", "failed-publication-hash": "hash",
        }
        scenarios = [("harness-eight-phase", mutation) for mutation in (
            "control", "source-backed", "partial", "missing", "failed", "cleanup-failed",
            *publication_faults, "historical", "missing-api")]
        scenarios.extend((scope, mutation) for scope in ("persona-workbench", "notebook-a-a-b-a")
                         for mutation in ("control", "wrong-route", "missing-summary", "failed-publication"))
        for scope, mutation in scenarios:
            cohort_name = {"harness-eight-phase": "harness-performance",
                           "persona-workbench": "harness-performance-persona",
                           "notebook-a-a-b-a": "harness-performance-notebook-reuse"}[scope]
            with self.subTest(scope=scope, mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                fixture = HarnessUsecasePerfReportTests()
                fixture.root = root / "case"
                fixture.root.mkdir()
                runner_path = fixture.make_complete_case(scope, trace_profile="minimal")
                fixture.add_owner_summaries()
                phase_path = fixture.root / "artifacts/phases.jsonl"
                phases = reporter.read_jsonl(phase_path)
                if scope in ("persona-workbench", "notebook-a-a-b-a"):
                    phases[0]["workspace_route"] = "prepared-workspace"
                    phases[0]["deployment"]["TIDEPOOL_PREPARED_BUILTIN_ENTRIES"] = "/fixture/builtins"
                    activation = phases[1]
                    activation.update(start_ns=10, end_ns=10 + activation["wall_ns"],
                                      prepared_workspace_selection={"kind": "builtin_deployment_program",
                                  "program": {"policy": "workbench", "manifest_blake3": "a" * 64}})
                    activation.update(installation_verification_start_ns=activation["end_ns"] + 1,
                                      installation_verification_end_ns=activation["end_ns"] + 11,
                                      installation_verification_ns=10)
                    cursor = activation["installation_verification_end_ns"] + 1
                    for phase in phases[2:]:
                        phase.update(start_ns=cursor, end_ns=cursor + phase["wall_ns"])
                        cursor = phase["end_ns"] + 1
                    phases.append({"schema": 1, "phase": "measurement-summary", "completed": True,
                                   "start_ns": cursor, "end_ns": cursor + 10, "wall_ns": 10,
                                   "case_wall_ns": cursor + 10, "logical_compiler_requests": 0})
                    if mutation == "wrong-route":
                        phases[0]["workspace_route"] = "unprepared-workspace"
                    elif mutation == "missing-summary":
                        phases.pop()
                environment = dict(phases[0]["deployment"])
                if mutation == "source-backed":
                    phases[0]["prepared_root_entry_supplied"] = False
                if mutation == "partial":
                    phases.pop()
                fixture.write_jsonl(phase_path, phases)
                if mutation == "missing":
                    phase_path.unlink()
                payload = json.loads(runner_path.read_text())
                payload["test"] = qualification.cohorts()[cohort_name]["tests"][0]
                failed_body = mutation == "failed" or mutation.startswith("failed-publication")
                if failed_body or mutation == "cleanup-failed":
                    payload["passed"] = False
                    if failed_body:
                        payload["execution"]["exit_code"] = 101
                    else:
                        payload["execution"]["hosted_cleanup_status"] = "unconfirmed"
                bundle = root / "bundle"
                reporter_path = bundle / "share/exomonad/harness-usecase-perf-report.py"
                reporter_path.parent.mkdir(parents=True)
                shutil.copy2(Path(__file__).resolve().parents[1] / "harness-usecase-perf-report.py", reporter_path)
                if mutation in ("historical", "missing-api"):
                    schema = 1 if mutation == "historical" else 2
                    reporter_path.write_text(f"def analyze(path):\n    return {{'schema': {schema}}}\n")
                qualification.copy_harness_performance_roster(Path(__file__).resolve().parents[2], bundle)
                descriptor_path = root / "qualification.json"
                descriptor_path.write_text("report-composition fixture; not frozen authority")
                descriptor = {
                    "bundle_root": str(bundle), "cohorts": qualification.cohorts(),
                    "programs": {"runner": "/fixture/runner", "libtest": "/fixture/libtest"},
                    "external_inputs": {"runtime_tools": {"path": "/fixture/tools"}},
                    "source_oid": "a" * 40, "harness_revision": "b" * 40,
                    "profile": "fast-dev", "stdlib_mode": "catalog-backed", "startup_mode": "prepared",
                    "environment": environment,
                }
                output = root / "output"

                def execute(command, **kwargs):
                    qualification.write_json(output / "tests/case.json", payload)
                    return subprocess.CompletedProcess(command, 101 if failed_body else 0)

                real_write = qualification.write_json
                real_stat = Path.stat
                real_hash = qualification.sha256
                fault = publication_faults.get(mutation)

                def write(path, value):
                    if fault == "write" and path.name == "harness-usecase-perf-report.json":
                        raise OSError(errno.ENOSPC, "controlled sidecar publication failure")
                    real_write(path, value)

                def stat(path, *args, **kwargs):
                    if fault == "stat" and path.name == "harness-usecase-perf-report.json":
                        raise OSError(errno.EIO, "controlled sidecar stat failure")
                    return real_stat(path, *args, **kwargs)

                def digest(path):
                    if fault == "hash" and path.name == "harness-usecase-perf-report.json":
                        raise OSError(errno.EIO, "controlled sidecar hash failure")
                    return real_hash(path)

                def run_owned(*args, **kwargs):
                    result, receipt = self.run_mocked_owned_runner(*args, **kwargs)
                    path = output / "tests/case.json"
                    actual = json.loads(path.read_text())
                    # The legacy process adapter supplies its compiler-selection
                    # fixture; retain this real reporter fixture's separate raw
                    # scan observations rather than replacing them with it.
                    actual["execution"]["diagnostic_summaries"].update(payload["execution"]["diagnostic_summaries"])
                    real_write(path, actual)
                    return result, receipt

                with patch.object(qualification, "verify", return_value=descriptor), \
                     patch.object(qualification.subprocess, "run", side_effect=execute) as launch, \
                     patch.object(qualification, "run_owned_qualification_runner", side_effect=run_owned), \
                     patch.object(qualification, "write_json", side_effect=write), \
                     patch.object(Path, "stat", stat), \
                     patch.object(qualification, "sha256", side_effect=digest), \
                     contextlib.redirect_stderr(io.StringIO()):
                    code = qualification.main(["run", str(descriptor_path), "--cohort", cohort_name,
                                               "--output", str(output), "--jobs", "1"])
                launch.assert_called_once()
                self.assertEqual(json.loads((output / "tests/case.json").read_text())["execution"]["executed_test_count"], 1)
                if fault:
                    self.assertEqual(code, 101 if failed_body else 1)
                    self.assertFalse((output / "report.json").exists())
                    owner = json.loads((output / "run-owner.json").read_text())
                    self.assertTrue(owner["runner_reaped"])
                    self.assertEqual(owner["runner_exit_code"], 101 if failed_body else 0)
                    self.assertEqual(owner["measurement_publication"]["operation"], fault)
                    self.assertEqual(owner["measurement_publication"]["status"], "failed")
                    self.assertEqual(owner["case_cleanup"][0]["executed_test_count"], 1)
                    self.assertNotIn("report_path", owner)
                    continue
                report = json.loads((output / "report.json").read_text())
                self.assertEqual(report["schema"], 2)
                self.assertNotIn("completed", report)
                self.assertEqual(code, 101 if mutation == "failed" else 1 if mutation == "cleanup-failed" else 0)
                self.assertEqual(report["behavior_selection_completed"], mutation not in ("failed", "cleanup-failed"))
                measurement = qualification.read_measurement(output / "report.json")
                expected = ("qualified_frozen_timing" if mutation == "control" else
                            "failed_workload_diagnostics" if mutation in ("failed", "cleanup-failed") else
                            "unassessed" if mutation in ("historical", "missing-api") else
                            "insufficient_observations")
                self.assertEqual(measurement["assessment"]["status"], expected, measurement["assessment"])
                if mutation == "source-backed":
                    reporter.require_claim(measurement, "workload_timing", scope=scope)
                    with self.assertRaises(ValueError):
                        reporter.require_claim(measurement, "frozen_workload_timing", scope=scope)
                if scope in ("persona-workbench", "notebook-a-a-b-a"):
                    if mutation == "control":
                        reporter.require_claim(measurement, "workload_timing", scope=scope)
                        reporter.require_claim(measurement, "frozen_workload_timing", scope=scope)
                    else:
                        self.assertEqual(measurement["workload_assessment"]["status"], "insufficient_observations")
                        for kind in ("workload_timing", "frozen_workload_timing"):
                            with self.assertRaises(ValueError):
                                reporter.require_claim(measurement, kind, scope=scope)
                self.assertNotIn("phases", report["measurement"])
                sidecar = output / report["measurement"]["observation_report"]["path"]
                original = sidecar.read_bytes()
                sidecar.write_bytes(original + b" ")
                with self.assertRaisesRegex(ValueError, "identity mismatch"):
                    qualification.read_measurement(output / "report.json")
                sidecar.write_bytes(original)
                report["measurement"]["assessment"]["status"] = (
                    "insufficient_observations" if expected == "unassessed" else "unassessed")
                qualification.write_json(output / "report.json", report)
                with self.assertRaisesRegex(ValueError, "assessment differs"):
                    qualification.read_measurement(output / "report.json")
                sidecar.unlink()
                with self.assertRaises(FileNotFoundError):
                    qualification.read_measurement(output / "report.json")

    def test_historical_cohort_measurement_is_unassessed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "report.json"
            qualification.write_json(path, {"schema": 1, "completed": True,
                                            "measurement": {"completed": True}})
            with self.assertRaisesRegex(ValueError, "historical cohort schema is unassessed"):
                qualification.read_measurement(path)

    def test_harness_performance_refuses_unprepared_inputs_and_parallel_execution(self):
        mutations = (
            ('source-backed', {'stdlib_mode': 'source-backed'}, None, []),
            ('unprepared', {'startup_mode': 'unprepared'}, None, []),
            ('missing-catalog', {}, 'TIDEPOOL_COMPILER_MODULES', []),
            ('missing-entry', {}, 'TIDEPOOL_PREPARED_ROOT_ENTRY', []),
            ('parallel', {}, None, ['--jobs', '2']),
        )
        for cohort, (label, changed, missing, options) in (
                (cohort, mutation) for cohort in ("harness-performance", "harness-performance-persona",
                                                  "harness-performance-notebook-reuse") for mutation in mutations):
            with self.subTest(cohort=cohort, input=label), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor = {
                    'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                    'cohorts': qualification.cohorts(), 'stdlib_mode': 'catalog-backed',
                    'startup_mode': 'prepared',
                    'environment': {'TIDEPOOL_COMPILER_MODULES': '/frozen/catalog.json',
                                    'TIDEPOOL_PREPARED_ROOT_ENTRY': '/frozen/root-entry',
                                    'TIDEPOOL_PREPARED_BUILTIN_ENTRIES': '/frozen/builtin-entries'},
                    **changed,
                }
                if missing is not None:
                    descriptor['environment'].pop(missing)
                output = root / 'evidence'
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.object(qualification.subprocess, 'run') as execute, \
                     contextlib.redirect_stderr(io.StringIO()):
                    self.assertEqual(qualification.main([
                        'run', str(root / 'qualification.json'), '--cohort', cohort,
                        '--output', str(output), *options]), 1)
                execute.assert_not_called()
                self.assertFalse(output.exists())

    def test_frozen_harness_reporter_qualifies_only_complete_descriptor_bound_measurement(self):
        import shutil
        from scripts.tests.test_harness_usecase_perf_report import HarnessUsecasePerfReportTests, reporter

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = HarnessUsecasePerfReportTests()
            fixture.root = root / 'case'
            fixture.root.mkdir()
            runner_path = fixture.make_case()
            artifact_root = fixture.root / 'artifacts'
            phase_path = artifact_root / 'phases.jsonl'
            phases = reporter.read_jsonl(phase_path)
            env = phases[0]
            env['prepared_root_entry_supplied'] = True
            env['deployment']['TIDEPOOL_PREPARED_ROOT_ENTRY'] = '/frozen/root-entry'
            env['deployment']['TIDEPOOL_COMPILER_MODULES'] = '/frozen/catalog/catalog.json'
            env['deployment']['TIDEPOOL_COMPILER_DEPLOYMENT'] = '/frozen/compiler/compiler-deployment.json'
            phases[1]['logical_compiler_requests'] = 0
            workload = []
            for sequence, name in enumerate(reporter.EXPECTED_PHASES):
                workload.append({
                    'schema': 1, 'phase': name, 'sequence': sequence, 'completed': True,
                    'call_id': 'usecase-3' if sequence == 3 else f'usecase-{sequence}',
                    'logical_compiler_requests': 1 if sequence == 3 else 0,
                    'wall_ns': 1000, 'source': 'retained source',
                })
            phases = [env, phases[1], *workload]
            phase_path.write_text(''.join(json.dumps(row) + '\n' for row in phases))
            record = json.loads(runner_path.read_text())
            record['execution'].update({
                'exit_code': 0,
                'executed_test_count': 1,
                'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                'compiler_cleanup_status': 'confirmed', 'compiler_cleanup_observation_complete': True,
                'artifacts_retained_after_success': True,
            })
            runner_path.write_text(json.dumps(record) + '\n')
            descriptor_path = root / 'qualification.json'
            descriptor_path.write_text('verified by run_cohort')
            bundle = root / 'bundle'
            reporter_path = bundle / 'share/exomonad/harness-usecase-perf-report.py'
            reporter_path.parent.mkdir(parents=True)
            source_reporter = Path(__file__).resolve().parents[1] / 'harness-usecase-perf-report.py'
            shutil.copy2(source_reporter, reporter_path)
            qualification.copy_harness_performance_roster(Path(__file__).resolve().parents[2], bundle)
            descriptor = {
                'bundle_root': str(bundle), 'source_oid': 'a' * 40,
                'harness_revision': 'b' * 40, 'profile': 'production',
                'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                'environment': {'TIDEPOOL_PREPARED_ROOT_ENTRY': '/frozen/root-entry',
                                'TIDEPOOL_COMPILER_MODULES': '/frozen/catalog/catalog.json',
                                'TIDEPOOL_COMPILER_DEPLOYMENT': '/frozen/compiler/compiler-deployment.json'},
            }
            fixture.add_owner_summaries()
            fixture.add_execution_capture(runner_path)
            measured = qualification.analyze_harness_performance(
                descriptor, [record], [runner_path],
                qualification.cohorts()['harness-performance'],
                True, descriptor_path, requested_trace_profile="full")
            self.assertEqual(measured['assessment']['status'], 'qualified_frozen_timing')
            reporter.require_claim(measured, reporter.ClaimKind.FROZEN_WORKLOAD_TIMING, scope="harness-eight-phase")
            self.assertTrue(measured['assessment']['prerequisites']['prepared_frozen_root_entry_matches_descriptor'])
            self.assertTrue(measured['assessment']['prerequisites']['startup_owner_complete'])
            self.assertTrue(measured['whole_physical_stream_reconciliation']['detailed_compiler_sample_records_truncated'])

            descriptor['environment']['TIDEPOOL_PREPARED_ROOT_ENTRY'] = '/different/root-entry'
            refused_match = qualification.analyze_harness_performance(
                descriptor, [record], [runner_path],
                qualification.cohorts()['harness-performance'],
                True, descriptor_path, requested_trace_profile="full")
            self.assertEqual(refused_match['assessment']['status'], 'insufficient_observations')
            self.assertFalse(refused_match['assessment']['prerequisites']['prepared_frozen_root_entry_matches_descriptor'])

    def test_measurement_mutants_cannot_qualify_a_passing_frozen_case(self):
        from scripts.tests.test_harness_usecase_perf_report import HarnessUsecasePerfReportTests, reporter
        mutations = {
            "control": None,
            "short_unknown_roster": "workload_contract_matches_selected_cohort",
            "missing_wall": "phase_measurements_complete",
            "missing_owner_summary": "bounded_owner_observations_complete",
            "negative_wall": "phase_measurements_complete",
            "malformed_duplicate_queue": "queue_evidence_complete",
            "missing_compiler_grant": "compiler_job_grants_complete",
            "capacity_capped_grant": None,
            "excessive_compiler_grant": "compiler_job_grants_complete",
            "conflicting_owners": "workload_request_service_joins_complete",
            "wrong_compiler_mode": "resident_compiler_mode_matches_cohort",
            "missing_applied_receipt": "applied_trace_profile_confirmed",
            "custom_observer": "applied_trace_profile_confirmed",
            "missing_terminal": "applicable_execution_observations_complete",
            "wrong_requested_profile": "trace_profile_selection_matches_owner",
        }
        for mutation, refused_dimension in mutations.items():
            with self.subTest(mutation=mutation):
                fixture = HarnessUsecasePerfReportTests()
                fixture.setUp()
                self.addCleanup(fixture.tearDown)
                runner_path = fixture.make_complete_case()
                phase_path = fixture.root / "artifacts/phases.jsonl"
                phases = reporter.read_jsonl(phase_path)
                if mutation == "missing_applied_receipt":
                    phases[0].pop("campaign_trace_capture")
                elif mutation == "custom_observer":
                    phases[0]["campaign_trace_capture"]["status"] = "existing_unverified"
                elif mutation == "missing_terminal":
                    host_path = fixture.root / "artifacts/host.jsonl"
                    host = reporter.read_jsonl(host_path)
                    fixture.write_jsonl(host_path, [row for row in host
                        if not (row["fields"].get("message") == "call timing"
                                and row["fields"].get("execution") == "exec-3")])
                elif mutation == "short_unknown_roster":
                    phases[0].update(workload_cohort="typo-cohort", workload_roster=["reuse-retained"])
                    only_phase = next(phase for phase in phases if phase["phase"] == "reuse-retained")
                    only_phase["sequence"] = 0
                    phases = [*phases[:2], only_phase]
                elif mutation in ("missing_wall", "negative_wall"):
                    for phase in phases[1:]:
                        if mutation == "missing_wall":
                            phase.pop("wall_ns", None)
                        else:
                            phase["wall_ns"] = -1
                elif mutation == "malformed_duplicate_queue":
                    compiler_path = fixture.root / "artifacts/compiler/compiler.jsonl"
                    daemon = reporter.read_jsonl(compiler_path)
                    duplicate = json.loads(json.dumps(daemon[-1]))
                    duplicate["fields"].pop("queue_ms")
                    fixture.write_jsonl(compiler_path, [*daemon, duplicate])
                elif mutation in ("missing_compiler_grant", "capacity_capped_grant", "excessive_compiler_grant"):
                    compiler_path = fixture.root / "artifacts/compiler/compiler.jsonl"
                    daemon = reporter.read_jsonl(compiler_path)
                    if mutation == "missing_compiler_grant":
                        daemon[-1]["fields"].pop("compiler_jobs")
                    elif mutation == "capacity_capped_grant":
                        daemon[-1]["fields"].update(compiler_jobs=4, compiler_capabilities=4)
                    else:
                        daemon[-1]["fields"].update(compiler_jobs=32, compiler_capabilities=32)
                    fixture.write_jsonl(compiler_path, daemon)
                elif mutation == "conflicting_owners":
                    next(phase for phase in phases if phase["phase"] == "first-arithmetic")["logical_compiler_requests"] = 1
                    host_path = fixture.root / "artifacts/host.jsonl"
                    host = reporter.read_jsonl(host_path)
                    host[-1]["fields"]["workload_phase"] = "first-arithmetic"
                    fixture.write_jsonl(host_path, host)
                fixture.write_jsonl(phase_path, phases)
                record = json.loads(runner_path.read_text())
                if mutation in ("capacity_capped_grant", "excessive_compiler_grant"):
                    record["execution"]["compiler_allowances"] = {"requested_foreground_jobs": 16,
                                                                 "requested_preparation_jobs": None,
                                                                 "worker_processes": 1}
                    fixture.write_json(runner_path, record)
                if mutation == "wrong_compiler_mode":
                    record["execution"]["compiler_mode"] = "direct"
                    fixture.write_json(runner_path, record)
                bundle = fixture.root / "bundle"
                reporter_path = bundle / "share/exomonad/harness-usecase-perf-report.py"
                reporter_path.parent.mkdir(parents=True)
                shutil.copy2(Path(__file__).resolve().parents[1] / "harness-usecase-perf-report.py", reporter_path)
                qualification.copy_harness_performance_roster(Path(__file__).resolve().parents[2], bundle)
                descriptor_path = fixture.root / "qualification.json"
                descriptor_path.write_text("verified by run_cohort")
                descriptor = {
                    "bundle_root": str(bundle), "source_oid": "a" * 40,
                    "harness_revision": "b" * 40, "profile": "production",
                    "stdlib_mode": "catalog-backed", "startup_mode": "prepared",
                    "environment": phases[0]["deployment"],
                }
                if mutation != "missing_owner_summary":
                    fixture.add_owner_summaries()
                measured = qualification.analyze_harness_performance(
                    descriptor, [record], [runner_path], qualification.cohorts()["harness-performance"],
                    True, descriptor_path, requested_trace_profile="minimal" if mutation == "wrong_requested_profile" else "full")
                self.assertEqual(measured["assessment"]["status"] == "qualified_frozen_timing", mutation in ("control", "capacity_capped_grant"))
                self.assertTrue(measured["assessment"]["prerequisites"]["counted_behavior_passed"])
                if refused_dimension:
                    self.assertFalse(measured["assessment"]["prerequisites"][refused_dimension])
                    self.assertEqual(measured["assessment"]["status"], "insufficient_observations")

    def test_prepared_persona_measurement_requires_consumed_route_and_complete_phase_roster(self):
        from scripts.tests.test_harness_usecase_perf_report import HarnessUsecasePerfReportTests, reporter
        for mutation in (None, "missing_route", "wrong_route", "missing_selection", "invalid_selection", "missing_phase", "missing_summary"):
            with self.subTest(mutation=mutation):
                fixture = HarnessUsecasePerfReportTests()
                fixture.setUp()
                self.addCleanup(fixture.tearDown)
                runner_path = fixture.make_complete_case("persona-workbench")
                phases_path = fixture.root / "artifacts/phases.jsonl"
                phases = reporter.read_jsonl(phases_path)
                phases[0]["workspace_route"] = "prepared-workspace"
                active = phases[1]
                active.update(start_ns=10, end_ns=10 + active["wall_ns"],
                              prepared_workspace_selection={"kind": "builtin_deployment_program",
                                  "program": {"policy": "workbench", "manifest_blake3": "a" * 64}})
                active.update(installation_verification_start_ns=active["end_ns"] + 1,
                              installation_verification_end_ns=active["end_ns"] + 11,
                              installation_verification_ns=10)
                cursor = active["installation_verification_end_ns"] + 1
                for phase in phases[2:]:
                    phase.update(start_ns=cursor, end_ns=cursor + phase["wall_ns"])
                    cursor = phase["end_ns"] + 1
                phases.append({"schema": 1, "phase": "measurement-summary", "completed": True,
                               "start_ns": cursor, "end_ns": cursor + 10, "wall_ns": 10,
                               "case_wall_ns": cursor + 10, "logical_compiler_requests": 0})
                if mutation == "missing_route":
                    phases[0].pop("workspace_route")
                elif mutation == "wrong_route":
                    phases[0]["workspace_route"] = "unprepared-workspace"
                elif mutation == "missing_selection":
                    active.pop("prepared_workspace_selection")
                elif mutation == "invalid_selection":
                    active["prepared_workspace_selection"] = {"kind": "workspace_original", "recipe": "a" * 64, "original": "not-an-original"}
                elif mutation == "missing_summary":
                    phases.pop()
                elif mutation == "missing_phase":
                    phases.pop(2)
                fixture.write_jsonl(phases_path, phases)
                fixture.add_owner_summaries()
                record = json.loads(runner_path.read_text())
                bundle = fixture.root / "bundle"
                reporter_path = bundle / "share/exomonad/harness-usecase-perf-report.py"
                reporter_path.parent.mkdir(parents=True)
                shutil.copy2(Path(__file__).resolve().parents[1] / "harness-usecase-perf-report.py", reporter_path)
                qualification.copy_harness_performance_roster(Path(__file__).resolve().parents[2], bundle)
                descriptor_path = fixture.root / "qualification.json"
                descriptor_path.write_text("verified by run_cohort")
                descriptor = {"bundle_root": str(bundle), "source_oid": "a" * 40,
                              "harness_revision": "b" * 40, "profile": "production",
                              "stdlib_mode": "catalog-backed", "startup_mode": "prepared",
                              "environment": phases[0]["deployment"]}
                measured = qualification.analyze_harness_performance(
                    descriptor, [record], [runner_path], qualification.cohorts()["harness-performance-persona"],
                    True, descriptor_path, requested_trace_profile="full")
                self.assertEqual(measured["assessment"]["status"], "qualified_frozen_timing" if mutation is None
                                 else "insufficient_observations", measured["assessment"])
                if mutation is None:
                    reporter.require_claim(measured, "workload_timing", scope="persona-workbench")
                    reporter.require_claim(measured, "frozen_workload_timing", scope="persona-workbench")
                else:
                    for kind in ("workload_timing", "frozen_workload_timing"):
                        with self.assertRaises(ValueError):
                            reporter.require_claim(measured, kind, scope="persona-workbench")
                if mutation in ("missing_route", "wrong_route", "missing_selection", "invalid_selection"):
                    self.assertFalse(measured["assessment"]["prerequisites"]["selected_workspace_route_consumed"])
                elif mutation == "missing_phase":
                    self.assertFalse(measured["assessment"]["prerequisites"]["phase_coverage_complete"])
                elif mutation == "missing_summary":
                    self.assertFalse(measured["assessment"]["prerequisites"]["whole_case_wall_complete"])

    def test_browser_node_requires_an_immutable_executable_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            node = root / 'node'
            node.write_text('fixture executable; never launched\n')
            node.chmod(0o755)
            with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)):
                self.assertEqual(qualification.browser_node_executable(node), node)
                for invalid in (root, node):
                    if invalid == node:
                        node.chmod(0o644)
                    with self.subTest(path=invalid), self.assertRaisesRegex(ValueError, 'not an executable file'):
                        qualification.browser_node_executable(invalid)
                    with self.assertRaisesRegex(ValueError, 'not an executable file'), \
                         patch.object(qualification, 'native_runtime_tools') as tools:
                        qualification.freeze(SimpleNamespace(browser_node=invalid))
                    tools.assert_not_called()
            with self.assertRaisesRegex(ValueError, 'immutable Nix paths'):
                qualification.browser_node_executable(node)

    def test_offline_compiler_selection_is_exact_immutable_and_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = offline_compiler_fixture(root)
            with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)):
                self.assertEqual(qualification.offline_compilers(selected), selected)
                for bad in ({}, {**selected, 'extra': selected['EXOMONAD_OFFLINE_CC']},
                            {**selected, 'EXOMONAD_OFFLINE_CC': 7},
                            {**selected, 'EXOMONAD_OFFLINE_CC': 'relative'}):
                    with self.subTest(selection=bad), self.assertRaises(ValueError):
                        qualification.offline_compilers(bad)
                Path(selected['EXOMONAD_OFFLINE_CC']).chmod(0o644)
                with self.assertRaisesRegex(ValueError, 'not executable'):
                    qualification.offline_compilers(selected)
            with self.assertRaisesRegex(ValueError, 'immutable Nix paths'):
                qualification.offline_compilers(selected)

    def test_qualification_nix_policy_reaches_direct_child_without_changing_deployment(self):
        for ambient in (None, '0', '1'):
            with self.subTest(ambient=ambient), patch.dict(os.environ, {}, clear=False):
                os.environ.pop('EXOMONAD_NIX_OFFLINE', None)
                if ambient is not None:
                    os.environ['EXOMONAD_NIX_OFFLINE'] = ambient
                descriptor = {'environment': {}}
                self.assertNotIn('EXOMONAD_NIX_OFFLINE', qualification.execution_environment(descriptor))
                environment = qualification.qualification_execution_environment(descriptor)
                child = subprocess.run([sys.executable, '-c',
                    'import os; print(os.environ["EXOMONAD_NIX_OFFLINE"])'],
                    env=environment, capture_output=True, text=True, check=True)
                self.assertEqual(child.stdout, '1\n')
                self.assertEqual(descriptor, {'environment': {}})

    def test_current_schema_refuses_old_descriptor_before_any_runtime_query(self):
        self.assertEqual(qualification.QUALIFICATION_SCHEMA, 5)
        self.assertEqual(qualification.EXTERNAL_INPUTS, {
            'TIDEPOOL_GHC_LIBDIR', 'TIDEPOOL_BROWSER_NODE', 'PLAYWRIGHT_BROWSERS_PATH',
            'runtime_tools', 'EXOMONAD_OFFLINE_RUSTC', 'EXOMONAD_OFFLINE_CC'})
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            path = root / qualification.DESCRIPTOR
            qualification.write_json(path, {'bundle_root': str(root), 'schema': 3,
                                           'kind': 'native-runtime-qualification'})
            with patch.object(qualification, 'verify_frozen_inventory') as query:
                with self.assertRaisesRegex(ValueError, 'unsupported schema'):
                    qualification.verify(path)
                query.assert_not_called()

    def test_deepseek_cohort_seals_defaults_and_refuses_invalid_or_missing_inputs_before_launch(self):
        class ObserveLaunch(Exception):
            pass
        cohort = qualification.cohorts()['deepseek-offline-hosted']
        self.assertEqual((cohort['expected_count'], cohort['ignored'], cohort['timeout']), (1, True, 1800))
        for mutation in ('default', 'one_worker', 'wrong_foreground', 'wrong_preparation', 'missing_rustc'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                env = {name: '/declared/' + name for name in cohort['required_environment']}
                if mutation == 'missing_rustc':
                    del env['EXOMONAD_OFFLINE_RUSTC']
                descriptor = {'external_inputs': {'runtime_tools': {'path': '/declared/tools'}},
                              'cohorts': {'deepseek-offline-hosted': cohort}, 'environment': env,
                              'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                              'programs': {'runner': '/declared/runner', 'libtest': '/declared/libtest'}}
                args = SimpleNamespace(descriptor=root / 'descriptor', output=root / 'out',
                                       cohort='deepseek-offline-hosted', jobs=1, delegated_service=True,
                                       service_slice='qualified.slice', compiler_workers=1 if mutation == 'one_worker' else None,
                                       foreground_jobs=2 if mutation == 'wrong_foreground' else None,
                                       preparation_jobs=2 if mutation == 'wrong_preparation' else None)
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.dict(os.environ, {'EXOMONAD_OFFLINE_RUSTC': '/ambient/rustc',
                                             'EXOMONAD_NIX_OFFLINE': '0'}), \
                     patch.object(qualification, 'run_owned_qualification_runner', side_effect=ObserveLaunch) as launch:
                    if mutation == 'default':
                        with self.assertRaises(ObserveLaunch):
                            qualification.run_cohort(args)
                        command, child_env = launch.call_args.args[:2]
                        for flag, value in [('--compiler-workers', '2'), ('--foreground-jobs', '1'),
                                            ('--preparation-jobs', '1'), ('--trace-profile', 'minimal'),
                                            ('--timeout', '1800'), ('--expected-count', '1')]:
                            self.assertEqual(command[command.index(flag) + 1], value)
                        self.assertIn('--ignored', command)
                        self.assertEqual(child_env['EXOMONAD_OFFLINE_RUSTC'], env['EXOMONAD_OFFLINE_RUSTC'])
                        self.assertEqual(child_env['EXOMONAD_NIX_OFFLINE'], '1')
                        resources = [command[i + 1] for i, word in enumerate(command) if word == '--resource-env']
                        self.assertTrue(set(qualification.OFFLINE_COMPILERS) <= set(resources))
                    else:
                        with self.assertRaises(ValueError):
                            qualification.run_cohort(args)
                        launch.assert_not_called()

    def test_frozen_cohort_refuses_diagnostic_startup_override_before_execution(self):
        with patch.dict(os.environ, {'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS': '600'}):
            with patch.object(qualification, 'verify') as verify:
                with self.assertRaisesRegex(ValueError, 'diagnostic startup overrides'):
                    qualification.run_cohort(SimpleNamespace())
                verify.assert_not_called()

    def test_resident_cohort_requires_reaped_runner_and_each_cleanup_domain(self):
        missing = object()
        mutations = [('control', None)]
        mutations.extend(('runner_reaped', value) for value in (missing, False, None, 1))
        mutations.extend((domain, value)
                         for domain in ('process', 'hosted', 'compiler')
                         for value in (missing, 'unknown', 'unconfirmed', 'not_observed', 'not_started'))
        for cohort_name, cohort in qualification.cohorts().items():
            self.assertEqual(cohort['compiler_mode'], 'owned-resident')
            self.assertIs(cohort['require_confirmed_cleanup'], True)
            for field, value in mutations:
                with self.subTest(cohort=cohort_name, field=field, value=value), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    descriptor_path = root / 'descriptor.json'
                    descriptor_path.write_text('{}')
                    name = cohort['tests'][0]
                    descriptor = {
                        'external_inputs': {'runtime_tools': {'path': '/declared/tools'}},
                        'cohorts': {cohort_name: cohort},
                        'programs': {'runner': '/declared/runner', 'libtest': '/declared/libtest'},
                        'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                        'profile': 'fast-dev', 'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared',
                        'environment': {key: '/declared/' + key for key in cohort.get('required_environment', [])},
                    }
                    args = SimpleNamespace(jobs=1, service_slice=None, delegated_service=False,
                                           descriptor=descriptor_path, cohort=cohort_name, output=root / 'out',
                                           exact_test=[name])
                    execution = {'status': 'finished', 'executed_test_count': 1, 'exit_code': 0,
                                 'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                                 'compiler_cleanup_status': 'confirmed'}
                    if 'minimum_compiler_workers' in cohort:
                        execution['compiler_allowances'] = {
                            'requested_foreground_jobs': cohort.get('required_foreground_jobs'),
                            'requested_preparation_jobs': cohort.get('required_preparation_jobs'),
                            'worker_processes': cohort['minimum_compiler_workers']}
                    owner = {'runner': {'pid': -1, 'start_identity': None}, 'runner_reaped': True,
                             'runner_exit_code': 0, 'cancellation_requests': [], 'confirmed_interruptions': []}
                    if field == 'runner_reaped':
                        if value is missing:
                            owner.pop(field)
                        else:
                            owner[field] = value
                    elif field != 'control':
                        key = field + '_cleanup_status'
                        if value is missing:
                            execution.pop(key)
                        else:
                            execution[key] = value
                    record = {'test': name, 'passed': True, 'execution': captured_execution(execution)}

                    def run_owned(command, environment, stdout, stderr, receipt_path, *unused):
                        qualification.write_json(receipt_path.parent / 'tests/case.json', record)
                        return subprocess.CompletedProcess(command, 0), owner

                    def measurement(*args, **kwargs):
                        return {'schema': 2, 'assessment': {
                            'status': 'qualified_frozen_timing' if args[4] else 'insufficient_observations'}}

                    with patch.dict(os.environ, {}, clear=True), \
                         patch.object(qualification, 'verify', return_value=descriptor), \
                         patch.object(qualification, 'run_owned_qualification_runner', side_effect=run_owned), \
                         patch.object(qualification, 'analyze_harness_performance', side_effect=measurement) as analyze:
                        code = qualification.run_cohort(args)
                    report = json.loads((args.output / 'report.json').read_text())
                    retained = json.loads((args.output / 'run-owner.json').read_text())
                    accepted = field == 'control'
                    self.assertEqual(code, int(not accepted))
                    self.assertEqual(report['behavioral_completed'], accepted)
                    self.assertEqual(report['behavior_selection_completed'], accepted)
                    self.assertEqual(report['runner_exit_code'], 0)
                    self.assertEqual(report['executed_test_count'], 1)
                    self.assertTrue(report['trace_selection_confirmed'])
                    self.assertTrue(report['compiler_allowance_selection_confirmed'])
                    self.assertTrue(report['tests'][0]['passed'])
                    if 'measurement_reporter' in cohort:
                        self.assertEqual(analyze.call_args.args[4], accepted)
                        self.assertEqual(report['measurement']['assessment']['status'],
                                         'qualified_frozen_timing' if accepted else 'insufficient_observations')
                    else:
                        analyze.assert_not_called()
                    self.assertEqual(retained.get('runner_reaped', missing), owner.get('runner_reaped', missing))
                    expected_process = 'confirmed'
                    if field == 'runner_reaped':
                        expected_process = 'unknown'
                    elif field == 'process':
                        expected_process = 'unknown' if value in (missing, 'not_observed') else value
                    self.assertEqual(retained['case_process_cleanup_status'], expected_process)
                    self.assertNotIn('case_process_cleanup_status', report['tests'][0]['execution'])
                    for domain in ('process', 'hosted', 'compiler'):
                        key = domain + '_cleanup_status'
                        self.assertEqual(retained['case_cleanup'][0][key], execution.get(key))

    def test_frozen_cohort_rejects_otherwise_passing_diagnostic_receipt(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'descriptor.json'
            descriptor_path.write_text('{}')
            descriptor = {
                'external_inputs': {'runtime_tools': {'path': str(root / 'tools')}},
                'cohorts': {'m2': {'tests': ['suite::works'], 'expected_count': 1,
                                  'timeout': 900, 'ignored': False,
                                  'compiler_mode': 'owned-resident'}},
                'programs': {'runner': '/declared/runner', 'libtest': '/declared/libtest'},
                'source_oid': 'recorded-source', 'harness_revision': 'recorded-harness',
                'profile': 'recorded-profile', 'stdlib_mode': 'source-backed',
                'environment': {},
            }
            for label, marker, expected in [('standard', None, 0), ('diagnostic', '600', 1)]:
                with self.subTest(label=label):
                    output = root / label
                    args = SimpleNamespace(jobs=1, service_slice=None, delegated_service=False,
                                           descriptor=descriptor_path, cohort='m2', output=output)
                    execution = {'executed_test_count': 1, 'exit_code': 0, 'process_cleanup_status': 'confirmed',
                                 'hosted_cleanup_status': 'confirmed', 'compiler_cleanup_status': 'confirmed'}
                    if marker is not None:
                        execution['startup_diagnostic_seconds'] = marker
                    receipt = {'test': 'suite::works', 'passed': True, 'execution': captured_execution(execution)}
                    def run_owned(command, environment, stdout, stderr, receipt_path,
                                  descriptor_path, descriptor_value, cohort):
                        tests = output / 'tests'
                        tests.mkdir()
                        (tests / 'case.json').write_text(json.dumps(receipt))
                        owner = {'runner': {'pid': 123, 'start_identity': {'boot_id': 'fixture',
                                                                          'start_time_ticks': 1}},
                                 'runner_reaped': True, 'cancellation_requests': [],
                                 'confirmed_interruptions': []}
                        return subprocess.CompletedProcess(command, 0), owner
                    with patch.dict(os.environ, {}, clear=True), \
                         patch.object(qualification, 'verify', return_value=descriptor), \
                         patch.object(qualification, 'run_owned_qualification_runner', side_effect=run_owned):
                        code = qualification.run_cohort(args)
                    report = json.loads((output / 'report.json').read_text())
                    self.assertEqual(code, expected)
                    self.assertEqual(report['behavior_selection_completed'], expected == 0)
                    self.assertEqual(report['runner_exit_code'], 0)
                    self.assertEqual(report['executed_test_count'], 1)
                    self.assertTrue(report['tests'][0]['passed'])

    def test_qualification_signal_preserves_completed_case_and_cancels_active_before_queued_tail(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tools = root / 'tools/bin'
            tools.mkdir(parents=True)
            (tools / 'python3').symlink_to(sys.executable)
            starts = root / 'started.txt'
            child_pid = root / 'child.pid'
            fake_libtest = root / 'fake-libtest'
            fake_libtest.write_text(
                '#!' + sys.executable + '\n'
                'import subprocess, sys, time\n'
                "names = ['suite::complete', 'suite::active', 'suite::queued']\n"
                "if '--list' in sys.argv:\n"
                "    print(''.join(name + ': test\\n' for name in ([] if '--ignored' in sys.argv else names)))\n"
                "    raise SystemExit(0)\n"
                "name = sys.argv[sys.argv.index('--exact') + 1]\n"
                f"open({str(starts)!r}, 'a').write(name + '\\n')\n"
                "if name == 'suite::complete':\n"
                "    print('test suite::complete ... ok')\n"
                "    print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s')\n"
                "    raise SystemExit(0)\n"
                "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
                f"open({str(child_pid)!r}, 'w').write(str(child.pid))\n"
                'time.sleep(60)\n'
            )
            fake_libtest.chmod(0o755)
            descriptor = {
                'external_inputs': {'runtime_tools': {'path': str(root / 'tools')}},
                'programs': {'runner': str(Path(__file__).resolve().parents[2] / 'build/rust/isolated-libtest.py'),
                             'libtest': str(fake_libtest)},
                'cohorts': {'interrupt': {'tests': ['suite::complete', 'suite::active', 'suite::queued'],
                                          'expected_count': 3, 'timeout': 60, 'ignored': False,
                                          'compiler_mode': 'direct'}},
                'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                'profile': 'fixture', 'stdlib_mode': 'source-backed', 'startup_mode': 'prepared',
                'environment': {},
            }
            descriptor_path = root / 'descriptor.json'
            descriptor_path.write_text(json.dumps(descriptor))
            output = root / 'output'
            helper = root / 'qualification-owner.py'
            helper.write_text(
                'import importlib.util, os, sys\n'
                'from pathlib import Path\n'
                'from types import SimpleNamespace\n'
                f'script = Path({str(SCRIPT)!r})\n'
                'spec = importlib.util.spec_from_file_location("qualification_under_test", script)\n'
                'module = importlib.util.module_from_spec(spec); spec.loader.exec_module(module)\n'
                'descriptor = __import__("json").loads(Path(sys.argv[1]).read_text())\n'
                'module.verify = lambda _: descriptor\n'
                'module.execution_environment = lambda _: dict(os.environ)\n'
                'args = SimpleNamespace(jobs=1, service_slice=None, delegated_service=False, '
                'descriptor=Path(sys.argv[1]), cohort="interrupt", output=Path(sys.argv[2]), '
                'foreground_jobs=None, preparation_jobs=None, compiler_mode=None, trace_profile=None)\n'
                'raise SystemExit(module.run_cohort(args))\n'
            )
            owner = subprocess.Popen([sys.executable, str(helper), str(descriptor_path), str(output)],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            owner_identity = qualification.process_start_identity(owner.pid)
            receipt_path = output / 'run-owner.json'
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                if child_pid.exists() and receipt_path.exists():
                    receipt = json.loads(receipt_path.read_text())
                    if receipt.get('runner') and receipt.get('status') == 'running':
                        break
                time.sleep(0.05)
            else:
                owner.kill()
                stdout, stderr = owner.communicate(timeout=5)
                detail = []
                for path in root.rglob('*'):
                    if path.is_file() and not path.is_symlink() and path.stat().st_size < 20000:
                        detail.append((str(path.relative_to(root)), path.read_text(errors='replace')))
                self.fail(f'qualification runner did not reach active child: {stdout!r} {stderr!r}; '
                          f'artifacts={detail!r}')
            initial_receipt = json.loads(receipt_path.read_text())
            self.assertEqual(receipt_path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(output.stat().st_mode & 0o777, 0o700)
            self.assertEqual(initial_receipt['owner']['pid'], owner.pid)
            self.assertEqual(initial_receipt['owner']['start_identity'], owner_identity)
            self.assertEqual(initial_receipt['descriptor_sha256'], qualification.sha256(descriptor_path))
            self.assertEqual(initial_receipt['source_oid'], descriptor['source_oid'])
            child = int(child_pid.read_text())
            child_identity = qualification.process_start_identity(child)
            cancel_command = [sys.executable, str(SCRIPT), 'cancel', str(receipt_path)]
            first_cancel = subprocess.run(cancel_command, capture_output=True, text=True, check=False)
            second_cancel = subprocess.run(cancel_command, capture_output=True, text=True, check=False)
            self.assertEqual(first_cancel.returncode, 0, first_cancel.stderr)
            self.assertEqual(first_cancel.stdout.strip(), 'signal_sent')
            self.assertEqual(second_cancel.returncode, 0, second_cancel.stderr)
            self.assertIn(second_cancel.stdout.strip(),
                          ('signal_sent', 'owner_already_exited', 'qualification_not_running'))
            returncode = owner.wait(timeout=15)
            stdout, stderr = owner.communicate()
            self.assertEqual(returncode, 128 + signal.SIGTERM, (stdout, stderr))
            self.assertEqual(starts.read_text().splitlines(), ['suite::complete', 'suite::active'])
            deadline = time.monotonic() + 5
            child_gone = False
            while time.monotonic() < deadline:
                try:
                    stat_fields = Path(f'/proc/{child}/stat').read_text().rsplit(')', 1)[1].split()
                    child_gone = stat_fields[0] == 'Z' or qualification.process_start_identity(child) != child_identity
                except (FileNotFoundError, ProcessLookupError, ValueError):
                    child_gone = True
                if child_gone:
                    break
                time.sleep(0.05)
            self.assertTrue(child_gone, 'the exact active case child remained alive')
            receipt = json.loads(receipt_path.read_text())
            self.assertEqual(receipt['status'], 'interrupted')
            self.assertTrue(receipt['runner_reaped'])
            self.assertEqual(receipt['runner_exit_code'], 128 + signal.SIGTERM)
            self.assertTrue(receipt['cancellation_requests'])
            self.assertEqual(receipt['cancellation_requests'][0]['forwarding_status'], 'forwarded')
            self.assertTrue(receipt['confirmed_interruptions'])
            self.assertTrue(receipt['interruption_receipts'], receipt)
            interruption = receipt['interruption_receipts'][0]
            self.assertEqual(interruption['status'], 'interrupted', receipt)
            self.assertEqual(interruption['forwarding_status'], 'forwarded')
            cases = {case['test']: case for case in interruption['case_cleanup']}
            self.assertEqual(set(cases), {'suite::complete', 'suite::active'})
            self.assertTrue(cases['suite::complete']['passed'])
            self.assertEqual(cases['suite::complete']['exit_code'], 0)
            self.assertEqual(cases['suite::complete']['executed_test_count'], 1)
            self.assertFalse(cases['suite::active']['passed'])
            self.assertEqual(cases['suite::active']['exit_code'], -signal.SIGKILL)
            self.assertIsNone(cases['suite::active']['executed_test_count'])
            self.assertEqual(cases['suite::active']['process_cleanup_status'], 'confirmed')
            self.assertEqual(receipt['case_process_cleanup_status'], 'confirmed')
            self.assertEqual({case['test'] for case in receipt['case_cleanup']},
                             {'suite::complete', 'suite::active'})

    def test_cancel_refuses_receipt_with_stale_owner_start_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            receipt_path = Path(directory) / 'run-owner.json'
            identity = qualification.process_start_identity(os.getpid())
            identity['start_time_ticks'] += 1
            receipt_path.write_text(json.dumps({
                'schema': 1,
                'status': 'running',
                'owner': {'pid': os.getpid(), 'start_identity': identity},
            }))
            receipt_path.chmod(0o600)
            with patch.object(qualification.signal, 'pidfd_send_signal') as send_signal:
                with self.assertRaisesRegex(ValueError, 'start identity'):
                    qualification.cancel_qualification(receipt_path)
            send_signal.assert_not_called()

    def test_signal_after_runner_success_records_request_without_relabeling_run(self):
        self._owned_runner_patch.stop()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'descriptor.json'
            descriptor_path.write_text('{}')
            output = root / 'output'
            output.mkdir(mode=0o700)
            receipt_path = output / 'run-owner.json'

            class CompletedRunner:
                pid = os.getpid()
                returncode = None

                def poll(self):
                    return self.returncode

                def wait(self, timeout=None):
                    self.returncode = 0
                    os.kill(os.getpid(), signal.SIGTERM)
                    return self.returncode

            descriptor = {'source_oid': 'a' * 40, 'harness_revision': 'b' * 40}
            with patch.object(qualification.subprocess, 'Popen', return_value=CompletedRunner()):
                result, receipt = qualification.run_owned_qualification_runner(
                    ['runner'], {}, io.BytesIO(), io.BytesIO(), receipt_path,
                    descriptor_path, descriptor, 'fixture')
            self.assertEqual(result.returncode, 0)
            self.assertEqual(receipt['status'], 'finished')
            self.assertEqual(receipt['runner_exit_code'], 0)
            self.assertEqual(receipt['cancellation_requests'][0]['forwarding_status'], 'runner_already_exited')
            self.assertEqual(receipt['confirmed_interruptions'], [])

    def real_runner_with_failed_final_receipt(self, exit_code, *, fallback_fails, interrupt=None):
        self._owned_runner_patch.stop()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'descriptor.json'; descriptor_path.write_text('{}')
            output = root / 'output'; output.mkdir(mode=0o700)
            receipt_path = output / 'run-owner.json'
            first = interrupt or OSError(errno.ENOSPC, 'first reaped receipt publication failed')
            fallback = OSError(errno.EACCES, 'fallback receipt publication failed')
            writer = qualification.write_private_json
            snapshots, processes = [], []
            actual_popen = qualification.subprocess.Popen
            def launch(*args, **kwargs):
                process = actual_popen(*args, **kwargs)
                processes.append(process)
                return process
            def publish(path, value):
                snapshots.append(json.loads(json.dumps(value)))
                if value.get('runner_reaped'):
                    if 'error' in value:
                        if fallback_fails:
                            raise fallback
                    elif value.get('owner_state') == 'reaped':
                        raise first
                return writer(path, value)
            descriptor = {'source_oid': 'a' * 40, 'harness_revision': 'b' * 40}
            with (output / 'stdout').open('wb') as stdout, (output / 'stderr').open('wb') as stderr, \
                    patch.object(qualification.subprocess, 'Popen', side_effect=launch), \
                    patch.object(qualification, 'write_private_json', side_effect=publish), \
                    patch.object(qualification, '_forward_runner_signal', wraps=qualification._forward_runner_signal) as forward:
                try:
                    qualification.run_owned_qualification_runner(
                        [sys.executable, '-c', 'import sys; print("actual runner body"); sys.exit(' + str(exit_code) + ')'],
                        {}, stdout, stderr, receipt_path, descriptor_path, descriptor, 'fixture')
                except BaseException as error:
                    failure = error
                else:
                    self.fail('required final publication failure cannot report successful delivery')
            self.assertIs(failure, first)
            self.assertEqual(len(processes), 1)
            self.assertEqual(processes[0].returncode, exit_code)
            self.assertFalse(Path('/proc/' + str(processes[0].pid)).exists())
            forward.assert_not_called()
            final = snapshots[-1]
            self.assertTrue(final['runner_reaped'])
            self.assertEqual(final['runner_exit_code'], exit_code)
            self.assertEqual(final['owner_state'], 'reaped')
            self.assertEqual(final['status'], 'finished')
            self.assertEqual(final['failure_stage'], 'receipt_publication')
            self.assertEqual(final['receipt_publication_error']['observed_owner_state'], 'reaped')
            self.assertEqual((output / 'stdout').read_text(), 'actual runner body\n')
            if fallback_fails:
                self.assertEqual(failure.__cause__.exceptions, (fallback,))
            else:
                self.assertIsNone(failure.__cause__)
                self.assertEqual(json.loads(receipt_path.read_text()), final)

    def test_reaped_real_success_keeps_actual_exit_when_receipt_publication_fails(self):
        self.real_runner_with_failed_final_receipt(0, fallback_fails=False)

    def test_reaped_real_failure_preserves_first_and_secondary_publication_causes(self):
        self.real_runner_with_failed_final_receipt(23, fallback_fails=True)

    def test_reaped_real_runner_keeps_cancellation_identity_through_publication_failure(self):
        self.real_runner_with_failed_final_receipt(0, fallback_fails=True,
                                                  interrupt=KeyboardInterrupt('original cancellation'))

    def test_reaped_real_runner_retains_nested_publisher_cleanup_causes(self):
        self._owned_runner_patch.stop()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'descriptor.json'; descriptor_path.write_text('{}')
            output = root / 'output'; output.mkdir(mode=0o700)
            receipt_path = output / 'run-owner.json'
            first = KeyboardInterrupt('original reaped publication cancellation')
            later = OSError(errno.ENOSPC, 'failure receipt fsync refused')
            first_unlink = OSError(errno.EACCES, 'original temporary unlink refused')
            later_unlink = OSError(errno.EACCES, 'failure receipt temporary unlink refused')
            writer = qualification.write_private_json
            real_fsync, real_unlink = qualification.os.fsync, qualification.os.unlink
            current, processes = [], []
            actual_popen = qualification.subprocess.Popen
            def launch(*args, **kwargs):
                process = actual_popen(*args, **kwargs)
                processes.append(process)
                return process
            def publish(path, value):
                if value.get('runner_reaped'):
                    current[:] = [later, later_unlink] if 'error' in value else [first, first_unlink]
                return writer(path, value)
            def fsync(fd):
                if current:
                    raise current[0]
                return real_fsync(fd)
            def unlink(path, *args, **kwargs):
                if current:
                    raise current[1]
                return real_unlink(path, *args, **kwargs)
            descriptor = {'source_oid': 'a' * 40, 'harness_revision': 'b' * 40}
            with (output / 'stdout').open('wb') as stdout, (output / 'stderr').open('wb') as stderr, \
                    patch.object(qualification.subprocess, 'Popen', side_effect=launch), \
                    patch.object(qualification, 'write_private_json', side_effect=publish), \
                    patch.object(qualification.os, 'fsync', side_effect=fsync), \
                    patch.object(qualification.os, 'unlink', side_effect=unlink), \
                    patch.object(qualification, '_forward_runner_signal') as forward:
                try:
                    qualification.run_owned_qualification_runner(
                        [sys.executable, '-c', 'print("actual completed body")'], {},
                        stdout, stderr, receipt_path, descriptor_path, descriptor, 'fixture')
                except BaseException as error:
                    failure = error
                else:
                    self.fail('required publication failure cannot pass')
            self.assertIs(failure, first)
            original_cleanup, fallback = failure.__cause__.exceptions
            self.assertEqual(original_cleanup.exceptions, (first_unlink,))
            self.assertIs(fallback, later)
            self.assertEqual(fallback.__cause__.exceptions, (later_unlink,))
            self.assertEqual(len(processes), 1)
            self.assertEqual(processes[0].returncode, 0)
            self.assertFalse(Path('/proc/' + str(processes[0].pid)).exists())
            forward.assert_not_called()
            self.assertEqual((output / 'stdout').read_text(), 'actual completed body\n')

    def test_runner_spawn_failure_retains_private_owner_receipt(self):
        self._owned_runner_patch.stop()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'descriptor.json'
            descriptor_path.write_text('{}')
            output = root / 'output'
            output.mkdir(mode=0o700)
            receipt_path = output / 'run-owner.json'
            descriptor = {'source_oid': 'a' * 40, 'harness_revision': 'b' * 40}
            with patch.object(qualification.subprocess, 'Popen', side_effect=OSError('fixture spawn failure')):
                with self.assertRaisesRegex(OSError, 'fixture spawn failure'):
                    qualification.run_owned_qualification_runner(
                        ['runner'], {}, io.BytesIO(), io.BytesIO(), receipt_path,
                        descriptor_path, descriptor, 'fixture')
            receipt = json.loads(receipt_path.read_text())
            self.assertEqual(receipt['status'], 'runner_spawn_or_wait_failed')
            self.assertIn('fixture spawn failure', receipt['error'])
            self.assertIsNone(receipt['runner'])
            self.assertFalse(receipt['runner_reaped'])
            self.assertEqual(receipt['runner_reap_status'], 'not_started')
            self.assertEqual(receipt_path.stat().st_mode & 0o777, 0o600)

    def test_runtime_tool_owner_checks_declared_executable_files(self):
        for name in ('nix-store', 'rg', 'find', 'sed'):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                tools = runtime_tools_fixture(root)
                with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)):
                    self.assertEqual(qualification.native_runtime_tools(tools), tools)
                    required = tools / 'bin' / name
                    required.unlink()
                    with self.assertRaisesRegex(ValueError, f'lack executable {name}'):
                        qualification.native_runtime_tools(tools)
                    required.mkdir()
                    with self.assertRaisesRegex(ValueError, f'lack executable {name}'):
                        qualification.native_runtime_tools(tools)
                    required.rmdir()
                    required.write_text('nonexecutable tool fixture\n')
                    required.chmod(0o644)
                    with self.assertRaisesRegex(ValueError, f'lack executable {name}'):
                        qualification.native_runtime_tools(tools)

    def test_missing_or_nonexecutable_interpreter_and_preview_tool_refuse_before_work(self):
        for name in ('python3', 'sed'):
            for stage in ('assemble', 'freeze', 'environment'):
                for condition in ('missing', 'nonexecutable'):
                    with self.subTest(name=name, stage=stage, condition=condition), tempfile.TemporaryDirectory() as directory:
                        root = Path(directory)
                        tools = runtime_tools_fixture(root)
                        required = tools / 'bin' / name
                        if condition == 'missing':
                            required.unlink()
                        else:
                            required.chmod(0o644)
                        bundle = root / 'bundle'
                        (bundle / 'share/exomonad').mkdir(parents=True)
                        (bundle / 'share/exomonad/runtime-tools').symlink_to(tools)
                        output = root / 'assembled'
                        browser_node = root / 'browser-node'
                        browser_node.write_text('fixture executable; never launched\n')
                        browser_node.chmod(0o755)
                        args = SimpleNamespace(runtime_tools=tools, ghc_libdir=tools, output=output,
                                               bundle=bundle, browser_node=browser_node)
                        with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)), \
                             patch.object(qualification.subprocess, 'run') as execute, \
                             patch.object(qualification.subprocess, 'check_output') as query:
                            with self.assertRaisesRegex(ValueError, f'lack executable {name}'):
                                if stage == 'assemble':
                                    qualification.assemble(args)
                                elif stage == 'freeze':
                                    qualification.freeze(args)
                                else:
                                    qualification.native_environment(bundle, package_scope=qualification.CompilerPackageScope.OBSERVATION_ONLY)
                        self.assertFalse(output.exists())
                        execute.assert_not_called()
                        query.assert_not_called()

    def test_exact_cohort_subsets_preserve_full_contract_and_selected_counts(self):
        for selected in (qualification.M2_TESTS[:1], qualification.M2_TESTS[1:],
                         list(reversed(qualification.M2_TESTS))):
            with self.subTest(selected=selected):
                self.assert_run_scheduling('owned-resident', 1, 1, compiler_workers=2,
                                           exact_tests=selected)

    def test_exact_cohort_subset_refuses_empty_duplicate_and_nonmembers_before_launch(self):
        for selected in ([], [''], ['outside::cohort'],
                         [qualification.M2_TESTS[0], qualification.M2_TESTS[0]],
                         [qualification.M2_TESTS[0], qualification.M1_TESTS[0]]):
            with self.subTest(selected=selected), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                descriptor = {'external_inputs': {'runtime_tools': {'path': '/frozen/tools'}},
                              'cohorts': qualification.cohorts()}
                args = SimpleNamespace(jobs=1, service_slice=None, delegated_service=False,
                                       descriptor=root / 'descriptor', cohort='m2', output=root / 'output',
                                       exact_test=selected)
                with patch.dict(os.environ, {}, clear=True), \
                     patch.object(qualification, 'verify', return_value=descriptor) as verify, \
                     patch.object(qualification, 'run_owned_qualification_runner') as launch:
                    with self.assertRaises(ValueError):
                        qualification.run_cohort(args)
                    verify.assert_called_once()
                    launch.assert_not_called()
                self.assertFalse(args.output.exists())

    def test_run_forwards_scheduling_and_sealed_watchdogs_and_records_them(self):
        for compiler_mode in (None, 'owned-resident'):
            with self.subTest(compiler_mode=compiler_mode):
                self.assert_run_scheduling(compiler_mode)

    def test_run_forwards_compiler_allowance_matrix_separately_from_test_processes(self):
        for width in (2, 8, 16):
            with self.subTest(width=width):
                self.assert_run_scheduling('owned-resident', width, width + 1)

    def test_run_accepts_maximum_u32_compiler_allowances_without_real_launch(self):
        self.assert_run_scheduling('owned-resident', (1 << 32) - 1, (1 << 32) - 1)

    def test_run_retains_behavior_pass_but_refuses_wrong_compiler_allowance_receipt(self):
        self.assert_run_scheduling('owned-resident', 16, 8, receipt_foreground_jobs=2, expected_code=1)

    def test_run_forwards_two_workers_and_refuses_mismatched_topology_receipt(self):
        self.assert_run_scheduling('owned-resident', 2, 16, compiler_workers=2)
        self.assert_run_scheduling('owned-resident', compiler_workers=2, receipt_workers=1, expected_code=1)

    def test_correctness_behavior_pass_cannot_replace_missing_applied_capture(self):
        self.assert_run_scheduling('owned-resident', trace_profile='full', invalid_capture=True, expected_code=1)

    def test_full_capture_is_available_for_correctness_cohort(self):
        self.assert_run_scheduling('owned-resident', trace_profile='full')

    def assert_run_scheduling(self, compiler_mode, foreground_jobs=None, preparation_jobs=None,
                              receipt_foreground_jobs=None, expected_code=0, compiler_workers=None, receipt_workers=None, trace_profile=None, invalid_capture=False, exact_tests=None):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'qualification.json'
            descriptor_path.write_text('sealed descriptor')
            descriptor = {'programs': {'runner': '/frozen/runner', 'libtest': '/frozen/libtest'},
                          'cohorts': qualification.cohorts(),
                          'environment': {'PATH': '/frozen/runtime-tools/bin'},
                          'external_inputs': {'runtime_tools': {'path': '/frozen/runtime-tools'}},
                          'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                          'profile': 'fast-dev', 'stdlib_mode': 'source-backed'}

            selected = [name for name in qualification.M2_TESTS
                        if exact_tests is None or name in exact_tests]

            def execute(command, **kwargs):
                tests = root / 'evidence/tests'
                tests.mkdir()
                cohort = descriptor['cohorts']['m2']
                for index, name in enumerate(selected):
                    qualification.write_json(tests / f'{index}.json', {
                        'test': name, 'passed': True,
                        'execution': {'executed_test_count': 1, 'exit_code': 0,
                                      'process_cleanup_status': 'confirmed', 'hosted_cleanup_status': 'confirmed',
                                      'compiler_cleanup_status': 'confirmed',
                                      'compiler_allowances': {'requested_foreground_jobs': receipt_foreground_jobs if receipt_foreground_jobs is not None else foreground_jobs,
                                                              'requested_preparation_jobs': preparation_jobs,
                                                              'worker_processes': receipt_workers if receipt_workers is not None else (compiler_workers or 1)}}})
                self.assertEqual(kwargs['env'], {**qualification.execution_environment(descriptor),
                                                    'EXOMONAD_NIX_OFFLINE': '1'})
                self.assertEqual(command[0], '/frozen/runtime-tools/bin/python3')
                self.assertEqual(kwargs['env']['PATH'], '/frozen/runtime-tools/bin')
                return subprocess.CompletedProcess(command, 0)

            with patch.object(qualification, 'verify', return_value=descriptor), \
                 patch.object(qualification.sys, 'executable', '/ambient/unqualified-python'), \
                 patch.dict(os.environ, {'PATH': '/ambient/unqualified-tools'}), \
                 patch.object(qualification.subprocess, 'run', side_effect=execute):
                arguments = ['run', str(descriptor_path), '--cohort', 'm2',
                    '--output', str(root / 'evidence'), '--jobs', '4', '--delegated-service',
                    '--service-slice', 'tidepool-completion-build.slice']
                if exact_tests is not None:
                    for name in exact_tests:
                        arguments.extend(["--exact-test", name])
                if trace_profile is not None:
                    arguments.extend(['--trace-profile', trace_profile])
                if compiler_mode is not None:
                    arguments.extend(['--compiler-mode', compiler_mode])
                if compiler_workers is not None:
                    arguments.extend(['--compiler-workers', str(compiler_workers)])
                for flag, value in (('--foreground-jobs', foreground_jobs), ('--preparation-jobs', preparation_jobs)):
                    if value is not None:
                        arguments.extend([flag, str(value)])
                if invalid_capture:
                    original = self.run_mocked_owned_runner
                    def missing_capture(*args, **kwargs):
                        result = original(*args, **kwargs)
                        for path in (root / 'evidence/tests').glob('*.json'):
                            record = json.loads(path.read_text())
                            record['execution'].pop('diagnostic_summaries', None)
                            path.write_text(json.dumps(record))
                        return result
                    with patch.object(qualification, 'run_owned_qualification_runner', side_effect=missing_capture):
                        code = qualification.main(arguments)
                else:
                    code = qualification.main(arguments)
            self.assertEqual(code, expected_code)
            report = json.loads((root / 'evidence/report.json').read_text())
            command = report['command']
            if compiler_workers is not None:
                self.assertEqual(command[command.index('--compiler-workers') + 1], str(compiler_workers))
            self.assertEqual(command[command.index('--jobs') + 1], '4')
            self.assertIn('--delegated-service', command)
            self.assertEqual(command[command.index('--service-slice') + 1], 'tidepool-completion-build.slice')
            self.assertEqual([command[index + 1] for index, value in enumerate(command) if value == '--exact'], selected)
            self.assertEqual([command[index + 1] for index, value in enumerate(command) if value == '--case-timeout'],
                             [f'{name}=900' for name in sorted([qualification.M2_SURVIVAL_TEST, qualification.M2_NOMINAL_JOIN_TEST, qualification.M2_CHECKPOINT_RELEASE_TEST, qualification.M2_SELECTED_CODING_TEST]) if name in selected])
            self.assertEqual(report['scheduling'], {
                'jobs': 4, 'effective_jobs': min(4, len(selected)), 'delegated_service': True,
                'service_slice': 'tidepool-completion-build.slice', 'compiler_mode': 'owned-resident',
                'trace_profile': trace_profile or 'minimal',
                'compiler_allowances': {'requested_foreground_jobs': foreground_jobs,
                                        'requested_preparation_jobs': preparation_jobs, 'worker_processes': compiler_workers or 1},
                'timeout_seconds': 600,
                'case_timeout_seconds': {name: 900 for name in [qualification.M2_SURVIVAL_TEST, qualification.M2_NOMINAL_JOIN_TEST, qualification.M2_CHECKPOINT_RELEASE_TEST, qualification.M2_SELECTED_CODING_TEST] if name in selected}})
            for flag, value in (('--foreground-jobs', foreground_jobs), ('--preparation-jobs', preparation_jobs)):
                if value is None:
                    self.assertNotIn(flag, command)
                else:
                    self.assertEqual(command[command.index(flag) + 1], str(value))
            self.assertEqual(command[command.index('--compiler-mode') + 1], 'owned-resident')
            self.assertEqual(report['expected_count'], len(selected))
            self.assertEqual(report['executed_test_count'], len(selected))
            self.assertEqual(report['selected_tests'], selected)
            self.assertEqual(report['sealed_cohort'], descriptor['cohorts']['m2'])
            self.assertEqual(descriptor['cohorts'], qualification.cohorts())
            self.assertEqual(command[command.index('--expected-count') + 1], str(len(selected)))
            self.assertTrue(report['behavioral_completed'])
            self.assertEqual(report['compiler_allowance_selection_confirmed'], expected_code == 0 or invalid_capture)
            self.assertEqual(report['trace_selection_confirmed'], not invalid_capture)
            self.assertEqual(report['behavior_selection_completed'], expected_code == 0)

    def test_invalid_run_scheduling_refuses_before_verification_or_launch(self):
        invalid = (['--foreground-jobs', '0'], ['--preparation-jobs', '-1'],
                   ['--foreground-jobs', str(1 << 32)], ['--preparation-jobs', str(1 << 32)],
                   ['--foreground-jobs', str(1 << 64)], ['--jobs', '0'], ['--jobs', '-1'], ['--service-slice', 'app.slice'],
                   ['--delegated-service', '--service-slice', '../unsafe.slice'],
                   ['--delegated-service', '--service-slice', 'not-a-slice'])
        for options in invalid:
            with self.subTest(options=options), patch.object(qualification, 'verify') as verify, \
                 patch.object(qualification.subprocess, 'run') as execute, \
                 contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(qualification.main(['run', '/missing/descriptor', '--cohort', 'm2',
                                                     '--output', '/missing/evidence', *options]), 1)
            verify.assert_not_called()
            execute.assert_not_called()

    def test_shared_execution_provider_records_actual_process_and_declared_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            descriptor_path = root / 'qualification.json'
            descriptor_path.write_text('retained descriptor bytes')
            admitted_digest = qualification.sha256(descriptor_path)
            descriptor = {'programs':{'host':sys.executable}, 'environment':{'TIDEPOOL_EXTRACT':'/frozen/compiler'},
                          'source_oid':'a' * 40, 'harness_revision':'b' * 40,
                          'profile':'fast-dev', 'stdlib_mode':'source-backed'}
            code = "import os,json; print(json.dumps([os.environ['TIDEPOOL_EXTRACT'],os.environ.get('TIDEPOOL_COMPILER_MODULES'),os.environ['XDG_CACHE_HOME']]))"
            with patch.object(qualification, 'verify', return_value=descriptor), \
                 patch.dict(os.environ, {'TIDEPOOL_EXTRACT':'/ambient/compiler', 'TIDEPOOL_COMPILER_MODULES':'/ambient/catalog'}):
                execution = qualification.launch_execution(descriptor_path, ['-c', code],
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, cache_root=root)
                stdout, stderr = execution.process.communicate(timeout=5)
                descriptor_path.write_text('changed after admission')
                execution.record(root / 'process.json')
            self.assertEqual(execution.process.returncode, 0, stderr)
            self.assertEqual(json.loads(stdout), ['/frozen/compiler', None, str(root)])
            receipt = json.loads((root / 'process.json').read_text())
            self.assertEqual(receipt['command'], [sys.executable, '-c', code])
            self.assertEqual(receipt['process_execution_count'], 1)
            self.assertEqual(receipt['descriptor_sha256'], admitted_digest)
            self.assertEqual(receipt['exit_code'], 0)

    def test_shared_execution_provider_refuses_before_launch(self):
        with patch.object(qualification, 'verify', side_effect=ValueError('changed bundle')), \
             patch.object(qualification.subprocess, 'Popen') as spawn:
            with self.assertRaisesRegex(ValueError, 'changed bundle'):
                qualification.launch_execution(Path('/missing/qualification.json'), ['init'])
        spawn.assert_not_called()
        with patch.object(qualification, 'verify', return_value={}), \
             patch.object(qualification.subprocess, 'Popen') as spawn:
            with self.assertRaisesRegex(ValueError, 'actual package operation'):
                qualification.launch_execution(Path('/missing/qualification.json'), ['--help'])
        spawn.assert_not_called()

    def test_workspace_descriptor_must_match_the_actual_committed_gitlink(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory)
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            (source / 'tracked.txt').write_text('first commit\n')
            subprocess.run(['git', '-C', str(source), 'add', 'tracked.txt'], check=True)
            commit = ['git', '-C', str(source), '-c', 'user.name=Qualification test',
                      '-c', 'user.email=qualification@example.invalid', 'commit', '-qm']
            subprocess.run([*commit, 'fixture commit'], check=True)
            revision = subprocess.check_output(['git', '-C', str(source), 'rev-parse', 'HEAD'], text=True).strip()
            subprocess.run(['git', '-C', str(source), 'update-index', '--add', '--cacheinfo',
                            f'160000,{revision},.exomonad/workspace'], check=True)
            subprocess.run([*commit, 'record workspace Gitlink'], check=True)
            descriptor = source / 'workspace-gitlink.json'
            record = {'schema': 1, 'path': '.exomonad/workspace', 'mode': '160000', 'revision': revision}
            qualification.write_json(descriptor, record)
            self.assertEqual(qualification.verify_workspace_gitlink(source, descriptor), record)
            record['revision'] = '0' * 40
            qualification.write_json(descriptor, record)
            with self.assertRaisesRegex(ValueError, 'differs from the source HEAD recorded submodule'):
                qualification.verify_workspace_gitlink(source, descriptor)

    def test_owned_build_contract_rejects_mixed_revision_profile_and_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, bundle = root / 'source', root / 'bundle'
            source.mkdir()
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            (source / 'native.rs').write_text('fn shipped() {}\n')
            inputs = browser_driver_fixture(source, bundle / qualification.BROWSER_DRIVER_ROOT)
            inputs.update(recipe_workspace_fixture(source, root / 'recipe-resource'))
            recipe_record = qualification.copy_recipe_workspace(inputs, root / 'recipe-resource', bundle)
            roster = source / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE
            roster.parent.mkdir(parents=True, exist_ok=True)
            roster.write_bytes((Path(__file__).resolve().parents[2] / qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE).read_bytes())
            qualification.copy_harness_performance_roster(source, bundle)
            inputs[qualification.HARNESS_PERFORMANCE_ROSTER_SOURCE] = qualification.sha256(roster)
            subprocess.run(['git', '-C', str(source), 'add', '.'], check=True)
            commit = ['git', '-C', str(source), '-c', 'user.name=Qualification test',
                      '-c', 'user.email=qualification@example.invalid', 'commit', '-qm']
            subprocess.run([*commit, 'first revision'], check=True)
            inputs['native.rs'] = qualification.sha256(source / 'native.rs')
            contract = {'profile': 'fast-dev', 'startup_mode': 'unprepared', 'source_inputs': inputs,
                        'recipe_workspace': recipe_record,
                        'source_inputs_sha256': qualification.digest_inventory(inputs), 'artifacts': {},
                        'browser_driver': qualification.browser_driver_record(
                            bundle / qualification.BROWSER_DRIVER_ROOT, inputs)}
            for relative, target in qualification.ARTIFACT_TARGETS.items():
                path = bundle / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('owned build bytes: ' + relative)
                contract['artifacts'][relative] = {'target': target, 'sha256': qualification.sha256(path)}
            qualification.verify_build_contract(source, bundle, contract, 'fast-dev')
            with self.assertRaisesRegex(ValueError, 'profile differs'):
                qualification.verify_build_contract(source, bundle, contract, 'production')
            libtest = bundle / 'bin/tidepool-tests'
            original = libtest.read_bytes()
            libtest.write_bytes(b'libtest from a different build')
            with self.assertRaisesRegex(ValueError, 'mixed native build artifact: bin/tidepool-tests'):
                qualification.verify_build_contract(source, bundle, contract, 'fast-dev')
            libtest.write_bytes(original)
            (source / 'native.rs').write_text('fn shipped() { broken_revision(); }\n')
            subprocess.run(['git', '-C', str(source), 'add', 'native.rs'], check=True)
            subprocess.run([*commit, 'different revision'], check=True)
            with self.assertRaisesRegex(ValueError, 'different source bytes: native.rs'):
                qualification.verify_build_contract(source, bundle, contract, 'fast-dev')

    def test_native_build_contract_rejects_untracked_source_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory)
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            (source / 'undeclared.rs').write_text('fn undeclared() {}\n')
            inputs = {'undeclared.rs': qualification.sha256(source / 'undeclared.rs')}
            contract = {'profile': 'fast-dev', 'source_inputs': inputs,
                        'source_inputs_sha256': qualification.digest_inventory(inputs)}
            with self.assertRaisesRegex(ValueError, 'not tracked in the recorded source'):
                qualification.verify_build_contract(source, source, contract, 'fast-dev')

    def test_untracked_haskell_cannot_enter_a_bundle_with_clean_tracked_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, bundle = root / 'source', root / 'bundle'
            source.mkdir()
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            for folder, packaged in (('lib', 'stdlib'), ('actors', 'actors')):
                declared = source / 'bridge/haskell' / folder / 'Declared.hs'
                declared.parent.mkdir(parents=True)
                declared.write_text('module Declared where\n')
                copied = bundle / 'share/exomonad' / packaged / 'Declared.hs'
                copied.parent.mkdir(parents=True)
                copied.write_bytes(declared.read_bytes())
            subprocess.run(['git', '-C', str(source), 'add', 'bridge'], check=True)
            qualification.declared_haskell_sources(source, bundle)
            (source / 'bridge/haskell/lib/Undeclared.hs').write_text('module Undeclared where\n')
            (bundle / 'share/exomonad/stdlib/Undeclared.hs').write_text('module Undeclared where\n')
            with self.assertRaisesRegex(ValueError, 'tracked declared Haskell source bytes'):
                qualification.declared_haskell_sources(source, bundle)

    def test_catalog_source_provenance_checks_original_trees_without_unused_bundle_copies(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, original, bundle = root / 'source', root / 'original', root / 'bundle'
            source.mkdir()
            bundle.mkdir()
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            for relative in ('lib/Library.hs', 'actors/Actor.hs'):
                tracked = source / 'bridge/haskell' / relative
                retained = original / relative
                tracked.parent.mkdir(parents=True, exist_ok=True)
                retained.parent.mkdir(parents=True, exist_ok=True)
                tracked.write_text('source ' + relative)
                retained.write_bytes(tracked.read_bytes())
            subprocess.run(['git', '-C', str(source), 'add', 'bridge'], check=True)
            generated = root_entry_source_fixture(original, {'Library': 'lib/Library.hs', 'Actor': 'actors/Actor.hs'})
            evidence = qualification.declared_haskell_sources(source, bundle, original, generated)
            self.assertEqual(set(evidence), {'stdlib', 'actors'})
            self.assertFalse((bundle / 'share/exomonad/stdlib').exists())
            (original / 'actors/Actor.hs').write_text('changed actor')
            with self.assertRaisesRegex(ValueError, 'tracked declared Haskell source bytes'):
                qualification.declared_haskell_sources(source, bundle, original, generated)

    def test_generated_driver_requires_declared_bytes_and_rejects_missing_contract_or_extra_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, original = root / 'source', root / 'original'
            source.mkdir()
            subprocess.run(['git', 'init', '-q', str(source)], check=True)
            for relative in ('lib/Library.hs', 'actors/Actor.hs'):
                tracked = source / 'bridge/haskell' / relative
                retained = original / relative
                tracked.parent.mkdir(parents=True, exist_ok=True)
                retained.parent.mkdir(parents=True, exist_ok=True)
                tracked.write_text('source ' + relative)
                retained.write_bytes(tracked.read_bytes())
            subprocess.run(['git', '-C', str(source), 'add', 'bridge'], check=True)
            generated = root_entry_source_fixture(original, {'Library': 'lib/Library.hs', 'Actor': 'actors/Actor.hs'})
            evidence = qualification.declared_haskell_sources(source, root, original, generated)
            self.assertEqual(evidence['actors'], {'Actor.hs': qualification.sha256(original / 'actors/Actor.hs')})
            self.assertEqual(generated['path'], 'TidepoolPreparedDriver.hs')
            self.assertEqual(qualification.catalog_source_inventory(original)[generated['path']]['sha256'],
                             generated['sha256'])
            self.assertFalse((original / 'actors/TidepoolPreparedDriver.hs').exists())
            with self.assertRaisesRegex(ValueError, 'absent from the owning native build contract'):
                qualification.declared_haskell_sources(source, root, original)
            extra = original / 'actors/Unexpected.hs'
            extra.write_text('module Unexpected where\n')
            with self.assertRaisesRegex(ValueError, 'tracked declared Haskell source bytes'):
                qualification.declared_haskell_sources(source, root, original, generated)
            extra.unlink()
            (original / qualification.ROOT_ENTRY_SOURCE).write_text('module DifferentDriver where\n')
            with self.assertRaisesRegex(ValueError, 'declared generated source bytes'):
                qualification.declared_haskell_sources(source, root, original, generated)

    def test_runtime_environment_rejects_ambient_catalog_and_daemon_selection(self):
        with patch.dict(os.environ, {
            'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/tmp/unqualified.sock',
            'TIDEPOOL_COMPILER_MODULES': '/nix/store/older-project/catalog.json',
            'TIDEPOOL_EXTRACT_NO_DAEMON': '1',
            'TIDEPOOL_EXTRACT': '/tmp/older-extract',
            'TIDEPOOL_TEST_SYSTEMD_RUN': '/tmp/hostile-systemd-run',
            'TIDEPOOL_TEST_SYSTEMCTL': '/tmp/hostile-systemctl',
            'TIDEPOOL_TEST_FIXTURE_ROOT': '/tmp/source-fixtures',
            'TIDEPOOL_RECIPE_WORKSPACE': '/tmp/ambient-workspace/.exomonad',
            'EXOMONAD_WORKSPACE_GITLINK': '/tmp/older-workspace-gitlink.json',
            'EXOMONAD_NIX_BIN': '/tmp/hostile-nix',
            'EXOMONAD_NIX_OFFLINE': '1',
        }):
            environment = qualification.execution_environment({'environment': {
                'TIDEPOOL_EXTRACT': '/frozen/bin/tidepool-extract',
                'EXOMONAD_NIX_BIN': '/frozen/runtime-tools/bin/nix',
            }})
        self.assertEqual(environment['TIDEPOOL_EXTRACT'], '/frozen/bin/tidepool-extract')
        self.assertEqual(environment['EXOMONAD_NIX_BIN'], '/frozen/runtime-tools/bin/nix')
        for key in ('TIDEPOOL_EXTRACT_DAEMON_SOCKET', 'TIDEPOOL_COMPILER_MODULES', 'TIDEPOOL_EXTRACT_NO_DAEMON', 'EXOMONAD_WORKSPACE_GITLINK', 'EXOMONAD_NIX_OFFLINE', 'TIDEPOOL_TEST_SYSTEMD_RUN', 'TIDEPOOL_TEST_SYSTEMCTL', 'TIDEPOOL_TEST_FIXTURE_ROOT', 'TIDEPOOL_RECIPE_WORKSPACE'):
            self.assertNotIn(key, environment)

    def test_frozen_bytes_may_not_change_and_descriptor_may_not_move(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / 'share/exomonad').mkdir(parents=True)
            binary = root / 'host'
            binary.write_bytes(b'original-host')
            descriptor_path = root / qualification.DESCRIPTOR
            descriptor = {
                'schema': qualification.QUALIFICATION_SCHEMA, 'kind': 'native-runtime-qualification',
                'bundle_root': str(root), 'stdlib_mode': 'source-backed',
                'feature_profile': 'embedded-native', 'environment': {},
                'external_inputs': {}, 'elf_runtime': {},
            }
            descriptor['inventory'] = qualification.inventory(root, [qualification.DESCRIPTOR])
            descriptor['inventory_sha256'] = qualification.digest_inventory(descriptor['inventory'])
            qualification.write_json(descriptor_path, descriptor)
            qualification.verify_frozen_inventory(root, descriptor)
            binary.write_bytes(b'different-host')
            with self.assertRaisesRegex(ValueError, 'inventory changed'):
                qualification.verify_frozen_inventory(root, descriptor)
            moved = root / 'moved.json'
            moved.write_text(json.dumps(descriptor))
            with self.assertRaisesRegex(ValueError, 'relocated'):
                qualification.verify(moved)

    def test_source_symlinks_cannot_retain_mutable_checkout_dependencies(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory).resolve()
            root = parent / 'bundle'
            root.mkdir()
            source = parent / 'checkout-source.hs'
            source.write_text('mutable source')
            (root / 'source.hs').symlink_to(source)
            with self.assertRaisesRegex(ValueError, 'escapes the bundle'):
                qualification.inventory(root)

    def test_catalog_gate_rejects_source_mode_before_launch(self):
        with patch.object(qualification, 'verify', return_value={'stdlib_mode': 'source-backed'}), \
             patch.object(qualification.subprocess, 'run') as execute:
            with self.assertRaisesRegex(ValueError, 'qualified native catalog mode'):
                qualification.run_catalog_gate(SimpleNamespace(descriptor=Path('/missing/descriptor'), output=Path('/missing/evidence')))
        execute.assert_not_called()

    def test_catalog_gate_requires_one_executed_passing_case_and_retains_admitted_digest(self):
        cases = [('passing', 1, True, 0), ('zero', 0, True, 1), ('unknown', None, True, 1),
                 ('failed', 1, False, 1), ('missing', None, None, 1)]
        for label, count, passed, expected_code in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                path = root / 'qualification.json'
                path.write_text('admitted descriptor')
                admitted_digest = qualification.sha256(path)
                output = root / 'evidence'
                descriptor = {'bundle_root': str(root), 'stdlib_mode': 'catalog-backed',
                              'external_inputs': {'runtime_tools': {'path': '/pinned/runtime-tools'}},
                              'environment': {}, 'source_oid': 'a' * 40, 'harness_revision': 'b' * 40,
                              'profile': 'fast-dev', 'native_catalog': {'catalog_sha256': 'c' * 64}}
                def execute(command, **kwargs):
                    self.assertEqual(kwargs['env']['EXOMONAD_NIX_OFFLINE'], '1')
                    self.assertEqual(command, ['/pinned/runtime-tools/bin/bash', str(root / 'share/exomonad/packaged-catalog-consumer.sh'),
                        str(path), '/pinned/runtime-tools/bin/bwrap', str(output), '/pinned/runtime-tools/bin/python3'])
                    if passed is not None:
                        qualification.write_json(output / 'tests/case.json', {'test': qualification.CATALOG_TEST,
                            'passed': passed, 'execution': {'executed_test_count': count, 'exit_code': 0}})
                    path.write_text('changed after admission')
                    return subprocess.CompletedProcess(command, 0)
                with patch.object(qualification, 'verify', return_value=descriptor), \
                     patch.dict(os.environ, {'EXOMONAD_NIX_OFFLINE': '0'}), \
                     patch.object(qualification.subprocess, 'run', side_effect=execute):
                    self.assertEqual(qualification.run_catalog_gate(SimpleNamespace(descriptor=path, output=output)), expected_code)
                report = json.loads((output / 'report.json').read_text())
                self.assertEqual(report['descriptor_sha256'], admitted_digest)
                self.assertEqual(report['selected_test_count'], 1)
                self.assertEqual(report['completed'], expected_code == 0)


class CatalogSourceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.sources = self.root / 'sources'
        self.effects = self.root / 'generated'
        self.snapshot = self.root / 'snapshot'
        self.jev_sources = self.root / 'jev'
        (self.jev_sources / 'core/Jev').mkdir(parents=True)
        (self.jev_sources / 'core/Jev/Core.hs').write_text('module Jev.Core where\n')
        self.modules = {
            'Library': 'lib/Library.hs', 'Actor': 'actors/Actor.hs', 'Jev.Core': 'jev/core/Jev/Core.hs',
            'Tidepool.Effects.Core': 'effects/Tidepool/Effects/Core.hs',
            'Tidepool.Effects.Authored': 'effects/Tidepool/Effects/Authored.hs',
        }
        for relative in ('lib/Library.hs', 'actors/Actor.hs'):
            path = self.sources / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('source ' + relative)
        for relative in ('Tidepool/Effects/Core.hs', 'Tidepool/Effects/Authored.hs', 'Tidepool/Effects.hs'):
            path = self.effects / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('generated ' + relative)
        self.cohort = self.root / 'cohort.json'
        qualification.write_json(self.cohort, {'components': ['native-helper-contract'], 'modules': self.modules})
        self.root_entry_source = self.root / 'TidepoolPreparedDriver.hs'
        self.root_entry_source.write_text('module TidepoolPreparedDriver where\n')
        self.args = SimpleNamespace(sources=self.sources, effects=self.effects,
                                    cohort=self.cohort, output=self.snapshot, jev_sources=self.jev_sources,
                                    root_entry_source=self.root_entry_source)
        for name, (path, _) in qualification.BUILTIN_ENTRY_SOURCES.items():
            source = self.root / path
            source.write_text('module ' + Path(path).stem + ' where\n')
            setattr(self.args, name + '_entry_source', source)

    def test_snapshot_keeps_library_roles_and_uses_declared_generated_bytes(self):
        source = self.sources / 'lib/Library.hs'
        original = self.root / 'buck-generated-source'
        source.rename(original)
        source.symlink_to(original)
        qualification.snapshot_catalog_sources(self.args)
        self.assertFalse((self.snapshot / 'lib/Library.hs').is_symlink())
        self.assertEqual((self.snapshot / 'lib/Library.hs').read_bytes(), original.read_bytes())
        self.assertEqual(qualification.catalog_source_metadata(self.snapshot)['modules'], self.modules)
        self.assertEqual((self.snapshot / 'effects/Tidepool/Effects/Core.hs').read_bytes(),
                         (self.effects / 'Tidepool/Effects/Core.hs').read_bytes())
        self.assertFalse((self.snapshot / 'effects/Tidepool/Effects.hs').exists())
        self.assertEqual((self.snapshot / 'TidepoolCatalog.hs').read_text().count('import '), 5)
        self.assertEqual((self.snapshot / qualification.ROOT_ENTRY_SOURCE).read_bytes(),
                         self.root_entry_source.read_bytes())
        for relative in ('lib', 'actors'):
            inventories = [
                {path.relative_to(root).as_posix(): qualification.sha256(path)
                 for path in root.rglob('*') if path.is_file()}
                for root in (self.snapshot / relative, self.sources / relative)]
            self.assertEqual(*inventories)
        self.assertFalse((self.snapshot / 'actors/TidepoolPreparedDriver.hs').exists())
        original.write_text('changed after source action')
        self.assertNotEqual((self.snapshot / 'lib/Library.hs').read_bytes(), original.read_bytes())

    def test_original_source_alias_and_cohort_probe_changes_refuse(self):
        qualification.snapshot_catalog_sources(self.args)
        path = self.snapshot / 'actors/Actor.hs'
        path.unlink()
        path.symlink_to(self.snapshot / 'lib/Library.hs')
        with self.assertRaisesRegex(ValueError, 'without aliases'):
            qualification.catalog_source_inventory(self.snapshot)
        path.unlink()
        path.write_text('actor')
        (self.snapshot / 'TidepoolCatalog.hs').write_text('module Different where')
        with self.assertRaisesRegex(ValueError, 'probe differs'):
            qualification.catalog_source_metadata(self.snapshot)

    def test_retention_returns_original_root_and_rechecks_nar_bytes_and_gc_root(self):
        qualification.snapshot_catalog_sources(self.args)
        retained = self.root / 'registered-source'
        tools = self.root / 'nix-tools'
        observed = []
        nar = {'roots': [str(retained)], 'closure': [str(retained)],
               'nar_hashes': {str(retained): 'sha256:original'}}

        def add(command, **kwargs):
            observed.append(command)
            if command[1:3] == ['--query', '--roots']:
                pins = list((self.root / 'retention/share/exomonad/gc-roots').iterdir())
                return '\n'.join(str(pin) + ' -> ' + str(retained) for pin in pins)
            self.assertEqual(command[1], '--add')
            staged = Path(command[2])
            self.assertEqual(staged.name, 'tidepool-catalog-sources')
            shutil.copytree(staged, retained)
            return str(retained) + '\n'

        def run(command, **kwargs):
            observed.append(command)
            if '--add-root' in command:
                Path(command[command.index('--add-root') + 1]).symlink_to(retained)
            else:
                self.assertEqual(command[1:], ['--verify-path', str(retained)])
            return subprocess.CompletedProcess(command, 0)

        with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)), \
             patch.object(qualification, 'store_root', side_effect=lambda path: path.resolve(strict=True)), \
             patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path]), \
             patch.object(qualification, 'nix_metadata', return_value=nar) as metadata, \
             patch.object(qualification.subprocess, 'check_output', side_effect=add), \
             patch.object(qualification.subprocess, 'run', side_effect=run):
            tools.mkdir()
            selected = qualification.retain_catalog_sources(SimpleNamespace(
                snapshot=self.snapshot, output=self.root / 'retention', runtime_tools=tools))
            self.assertEqual(selected, retained)
            record = self.root / 'retention' / qualification.RETAINED_CATALOG_SOURCES
            self.assertEqual(qualification.verify_retained_catalog_sources(record, self.snapshot, tools), retained)
            self.assertGreaterEqual(sum('--verify-path' in command for command in observed), 3)
            metadata.return_value = nar | {'nar_hashes': {str(retained): 'sha256:changed'}}
            with self.assertRaisesRegex(ValueError, 'NAR registration changed'):
                qualification.verify_retained_catalog_sources(record, self.snapshot, tools)
            metadata.return_value = nar
            source = retained / 'lib/Library.hs'
            original = source.read_bytes()
            source.write_text('changed source')
            with self.assertRaisesRegex(ValueError, 'declared action snapshot'):
                qualification.verify_retained_catalog_sources(record, self.snapshot, tools)
            source.write_bytes(original)
            value = json.loads(record.read_text())
            Path(value['gc_roots'][0]['path']).unlink()
            with self.assertRaises(FileNotFoundError):
                qualification.verify_retained_catalog_sources(record, self.snapshot, tools)

    def retained_fixture(self):
        qualification.snapshot_catalog_sources(self.args)
        original = self.root / 'registered-source'
        shutil.copytree(self.snapshot, original)
        tools = runtime_tools_fixture(self.root)
        record = self.root / 'retention' / qualification.RETAINED_CATALOG_SOURCES
        pin = record.parent / 'gc-roots' / qualification.hashlib.sha256(str(original).encode()).hexdigest()
        pin.parent.mkdir(parents=True)
        pin.symlink_to(original)
        nar = {'roots': [str(original)], 'closure': [str(original)],
               'nar_hashes': {str(original): 'sha256:original'}}
        inventory = qualification.catalog_source_inventory(original)
        qualification.write_json(record, {
            'schema': 1, 'kind': 'native-catalog-source-retention', 'original_root': str(original),
            'inventory': inventory, 'inventory_sha256': qualification.digest_inventory(inventory),
            'nix_closure': nar, 'gc_roots': [{'path': str(pin), 'store_path': str(original),
                                             'command': ['fixture'], 'exit_code': 0}]})
        return original, tools, record, pin, nar

    @contextlib.contextmanager
    def nix_checks(self, nar, pins):
        def roots(command, **kwargs):
            self.assertEqual(command[1:3], ['--query', '--roots'])
            return '\n'.join(str(pin) + ' -> ' + nar['roots'][0] for pin in pins)
        with patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)), \
             patch.object(qualification, 'store_root', side_effect=lambda path: path.resolve(strict=True)), \
             patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path]), \
             patch.object(qualification, 'nix_metadata', return_value=nar), \
             patch.object(qualification.subprocess, 'check_output', side_effect=roots):
            yield

    def selection(self, original):
        return {'snapshot_root': str(original), 'roles': qualification.NATIVE_SOURCE_ROLES,
                'source_files': [{'path': relative, 'sha256': item['sha256']} for relative, item in
                    sorted(qualification.catalog_source_inventory(original).items())
                    if item['kind'] == 'file' and relative.endswith(('.hs', '.hs-boot', '.lhs', '.lhs-boot'))]}

    def catalog_fixture(self, original, tools, record):
        bundle = self.root / 'bundle'
        shared = bundle / 'share/exomonad'
        catalog = shared / 'catalog/catalog.json'
        qualification.write_json(catalog, {'schema': 5, 'source_selection': self.selection(original),
                                          'producer_identity': [3] * 32, 'consumed_worker_identity': [4] * 32,
                                          'modules': []})
        shutil.copy2(record, catalog.parent / 'source-retention.json')
        selected = {'catalog_sha256': qualification.sha256(catalog),
                    'source_selection': self.selection(original),
                    'source_inventory_sha256': json.loads(record.read_text())['inventory_sha256'],
                    'product_inventory_sha256': qualification.digest_inventory(qualification.native_catalog_products(catalog.parent))}
        qualification.write_json(catalog.parent / qualification.NATIVE_CATALOG_BUILD, {
            'schema': 1, 'kind': 'native-catalog-build',
            'producer_target': '//tidepool/toolchain:tidepool-module-package',
            'retention_record_origin': str(record),
            'product_inventory': qualification.native_catalog_products(catalog.parent), **selected})
        entry = shared / 'root-entry'
        qualification.write_json(entry / 'entry.json', {
            'schema': qualification.PRODUCTION_ENTRY_SCHEMA, 'purpose': 'original_source', 'target': '__prepared',
            'source': str(original / qualification.ROOT_ENTRY_SOURCE),
            'sources': {'kind': 'native_catalog', 'selection': self.selection(original)},
            'dependencies': None,
            'producer': [3] * 32, 'worker': [4] * 32, 'files': {}})
        shutil.copy2(record, entry / 'source-retention.json')
        entry_products = qualification.native_catalog_products(entry, qualification.NATIVE_ROOT_ENTRY_BUILD)
        selected_entry = {'manifest_sha256': qualification.sha256(entry / 'entry.json'),
                          'source_selection': self.selection(original),
                          'source_inventory_sha256': selected['source_inventory_sha256'],
                          'product_inventory_sha256': qualification.digest_inventory(entry_products)}
        qualification.write_json(entry / qualification.NATIVE_ROOT_ENTRY_BUILD, {
            'schema': 1, 'kind': 'native-root-entry-build',
            'producer_target': '//tidepool/toolchain:tidepool-module-package',
            'product_inventory': entry_products, **selected_entry})
        contract = {'stdlib_mode': 'catalog-backed', 'startup_mode': 'prepared', 'native_catalog': selected,
                    'offline_compilers': offline_compiler_fixture(tools),
                    'native_root_entry': selected_entry,
                    'generated_root_source': qualification.catalog_source_metadata(original)['root_entry']}
        contract['native_builtin_entries'] = {}
        contract['generated_builtin_sources'] = qualification.catalog_source_metadata(original)['builtin_entries']
        for name, (source_name, _) in qualification.BUILTIN_ENTRY_SOURCES.items():
            directory = shared / 'builtin-entries' / name
            qualification.write_json(directory / 'entry.json', {
                'schema': qualification.PRODUCTION_ENTRY_SCHEMA, 'purpose': 'original_source', 'target': '__prepared',
                'source': str(original / source_name),
                'sources': {'kind': 'native_catalog', 'selection': self.selection(original)},
                'dependencies': None,
                'producer': [3] * 32, 'worker': [4] * 32, 'files': {}})
            shutil.copy2(record, directory / 'source-retention.json')
            products = qualification.native_catalog_products(directory, qualification.NATIVE_ROOT_ENTRY_BUILD)
            selected_builtin = {
                'manifest_sha256': qualification.sha256(directory / 'entry.json'),
                'source_selection': self.selection(original),
                'source_inventory_sha256': selected['source_inventory_sha256'],
                'product_inventory_sha256': qualification.digest_inventory(products)}
            qualification.write_json(directory / qualification.NATIVE_ROOT_ENTRY_BUILD, {
                'schema': 1, 'kind': 'native-root-entry-build',
                'producer_target': '//tidepool/toolchain:tidepool-module-package',
                'product_inventory': products, **selected_builtin})
            contract['native_builtin_entries'][name] = selected_builtin
        qualification.write_json(shared / 'native-build-contract.json', contract)
        (shared / 'runtime-tools').symlink_to(tools)
        (shared / 'ghc-libdir.txt').write_text(str(tools) + '\n')
        return bundle, contract, catalog

    def test_registered_collector_root_is_required_beyond_a_matching_symlink(self):
        original, tools, record, pin, nar = self.retained_fixture()
        with self.nix_checks(nar, []), patch.object(qualification.subprocess, 'run'):
            with self.assertRaisesRegex(ValueError, 'not registered'):
                qualification.verify_retained_catalog_sources(record, self.snapshot, tools)
        self.assertEqual(pin.resolve(), original)

    def test_one_collector_observation_checks_all_expected_pairs_and_later_calls_refresh(self):
        original, tools, record, pin, nar = self.retained_fixture()
        other = self.root / 'other-store-root'
        other.mkdir()
        other_pin = self.root / 'other-pin'
        other_pin.symlink_to(other)
        first = {'path': str(pin), 'store_path': str(original)}
        second = {'path': str(other_pin), 'store_path': str(other)}
        with patch.object(qualification.subprocess, 'check_output', return_value=
                          f'{pin} -> {original}\n{other_pin} -> {other}') as query, \
             patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path]):
            observation = qualification._RegisteredGcRoots(tools, [str(original), str(other)])
            qualification.verify_registered_gc_roots(tools, [first], observation)
            qualification.verify_registered_gc_roots(tools, [first, second], observation)
            query.assert_called_once()
            self.assertEqual(query.call_args.args[0][3:], sorted([str(original), str(other)]))
            with self.assertRaisesRegex(ValueError, 'selected tools and roots'):
                qualification.verify_registered_gc_roots(other, [first], observation)
            uncovered = qualification._RegisteredGcRoots(tools, [str(original)])
            with self.assertRaisesRegex(ValueError, 'selected tools and roots'):
                qualification.verify_registered_gc_roots(tools, [second], uncovered)
            query.return_value = f'{pin} -> {original}'
            with self.assertRaisesRegex(ValueError, 'not registered'):
                qualification.verify_registered_gc_roots(tools, [first, second])
            self.assertEqual(query.call_count, 2)
            other_pin.unlink()
            with self.assertRaises(FileNotFoundError):
                qualification.verify_registered_gc_roots(tools, [second], observation)

    def test_frozen_source_verification_uses_owned_retention_and_loader_children(self):
        original, tools, record, pin, nar = self.retained_fixture()
        loader = tools / 'bin/fixture-loader'
        loader.write_text('unexecuted loader fixture')
        calls = []
        def execute(command, **options):
            self.assertTrue(callable(options['preexec_fn']))
            calls.append(command)
            return subprocess.CompletedProcess(command, 0, stdout='')
        with self.nix_checks(nar, [pin]), \
             patch.object(qualification.subprocess, 'run', side_effect=execute), \
             patch.object(qualification, 'elf_interpreter', return_value=str(loader)):
            self.assertEqual(qualification.verify_retained_catalog_sources(record, original, tools), original)
            evidence=qualification.loader_evidence(self.root, {})
        self.assertEqual(calls[0], [str(tools / 'bin/nix-store'), '--verify-path', str(original)])
        self.assertEqual(len(calls), 6)
        self.assertEqual(len(evidence), 5)
        self.assertTrue(all(command[:2]==[str(loader), '--list'] for command in calls[1:]))

    def test_retention_inventories_each_distinct_tree_and_rechecks_on_later_calls(self):
        original, tools, record, pin, nar = self.retained_fixture()
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run'), \
             patch.object(qualification, 'catalog_source_inventory',
                          wraps=qualification.catalog_source_inventory) as inventory:
            self.assertEqual(qualification.verify_retained_catalog_sources(record, original, tools), original)
            self.assertEqual([call.args[0] for call in inventory.call_args_list], [original])
            inventory.reset_mock()
            self.assertEqual(qualification.verify_retained_catalog_sources(record, self.snapshot, tools), original)
            self.assertEqual([call.args[0] for call in inventory.call_args_list], [self.snapshot, original])
            (original / 'lib/Library.hs').write_text('changed source')
            with self.assertRaisesRegex(ValueError, 'declared action snapshot'):
                qualification.verify_retained_catalog_sources(record, original, tools)

    def test_declared_record_copy_keeps_the_original_gc_evidence_location(self):
        original, tools, record, pin, nar = self.retained_fixture()
        declared = self.root / 'declared.json'
        shutil.copy2(record, declared)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run'):
            self.assertEqual(qualification.verify_retained_catalog_sources(
                declared, self.snapshot, tools, record_origin=record), original)
            with self.assertRaisesRegex(ValueError, 'GC root is missing'):
                qualification.verify_retained_catalog_sources(declared, self.snapshot, tools)

    def test_catalog_binds_exact_roles_manifest_and_unmodified_producer_bytes(self):
        original, tools, record, pin, nar = self.retained_fixture()
        bundle, contract, catalog = self.catalog_fixture(original, tools, record)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run'):
            environment = qualification.native_environment(bundle, package_scope=qualification.CompilerPackageScope.OBSERVATION_ONLY)
            self.assertEqual(environment['TIDEPOOL_PRELUDE_DIR'], str(original / 'lib'))
            self.assertEqual(environment['TIDEPOOL_COMPILER_MODULES'], str(catalog))
            self.assertEqual(environment['TIDEPOOL_RECIPE_WORKSPACE'],
                             str(bundle / qualification.RECIPE_WORKSPACE_ROOT / '.exomonad'))
            self.assertEqual(qualification.verify_native_catalog(bundle, tools), contract['native_catalog'])
            before = catalog.read_bytes()
            altered = json.loads(before)
            altered['source_selection']['roles'].reverse()
            qualification.write_json(catalog, altered)
            with self.assertRaisesRegex(ValueError, 'ordered source roles'):
                qualification.verify_native_catalog(bundle, tools)
            altered = json.loads(before)
            altered['source_selection']['source_files'].pop()
            qualification.write_json(catalog, altered)
            with self.assertRaisesRegex(ValueError, 'complete source manifest'):
                qualification.verify_native_catalog(bundle, tools)
            altered = json.loads(before)
            altered['source_selection']['source_files'] = [
                [file['path'], file['sha256']]
                for file in altered['source_selection']['source_files']]
            qualification.write_json(catalog, altered)
            with self.assertRaisesRegex(ValueError, 'complete source manifest'):
                qualification.verify_native_catalog(bundle, tools)
            altered = json.loads(before)
            altered['consumed_worker_identity'][0] = 9
            qualification.write_json(catalog, altered)
            with self.assertRaisesRegex(ValueError, 'product inventory changed'):
                qualification.verify_native_catalog(bundle, tools)
            catalog.write_bytes(before)
            self.assertEqual(qualification.verify_native_catalog(bundle, tools), contract['native_catalog'])
            self.assertEqual(catalog.read_bytes(), before)

    def test_verify_reuses_catalog_validation_and_a_later_verify_detects_source_drift(self):
        original, tools, record, _, retained_nar = self.retained_fixture()
        bundle, contract, _ = self.catalog_fixture(original, tools, record)
        shared = bundle / 'share/exomonad'
        contract.update(
            profile='production', feature_profile='embedded-native',
            source_inputs={'fixture': '1' * 64},
            source_inputs_sha256=qualification.digest_inventory({'fixture': '1' * 64}),
            artifacts={}, browser_driver={},
        )
        qualification.write_json(shared / 'native-build-contract.json', contract)
        workspace = {'schema': 1, 'path': '.exomonad/workspace', 'mode': '160000',
                     'revision': 'c' * 40}
        qualification.write_json(shared / 'workspace-gitlink.json', workspace)
        (shared / 'workspace.bundle').write_bytes(b'fixture workspace bundle')
        ghc = tools / 'ghc-libdir'
        ghc.mkdir()
        browser_node = tools / 'bin/browser-node'
        browser_node.write_text('fixture node executable')
        browser_node.chmod(0o755)
        playwright = self.root / 'playwright-browsers'
        playwright.mkdir()
        external_inputs = {
            'TIDEPOOL_GHC_LIBDIR': ghc,
            'TIDEPOOL_BROWSER_NODE': browser_node,
            'PLAYWRIGHT_BROWSERS_PATH': playwright,
            'runtime_tools': tools,
            **{name: Path(value) for name, value in contract['offline_compilers'].items()},
        }
        external = {
            name: {'path': str(path), 'store_path': str(path.resolve())}
            for name, path in external_inputs.items()
        }

        def metadata(_tools, selected):
            roots = sorted(str(Path(path).resolve()) for path in selected)
            if roots == [str(original.resolve())]:
                return retained_nar
            return {'roots': roots, 'closure': roots,
                    'nar_hashes': {path: 'sha256:' + qualification.hashlib.sha256(
                        path.encode()).hexdigest() for path in roots}}

        descriptor = {
            'schema': qualification.QUALIFICATION_SCHEMA,
            'kind': 'native-runtime-qualification', 'bundle_root': str(bundle),
            'stdlib_mode': 'catalog-backed', 'feature_profile': 'embedded-native',
            'profile': 'production', 'startup_mode': contract['startup_mode'],
            'source_inputs': contract['source_inputs'],
            'source_inputs_sha256': contract['source_inputs_sha256'],
            'artifacts': contract['artifacts'], 'browser_driver': contract['browser_driver'],
            'offline_compilers': contract['offline_compilers'],
            'native_catalog': contract['native_catalog'],
            'native_root_entry': contract['native_root_entry'],
            'generated_root_source': contract['generated_root_source'],
            'native_builtin_entries': contract['native_builtin_entries'],
            'generated_builtin_sources': contract['generated_builtin_sources'],
            'programs': qualification.programs(bundle), 'cohorts': qualification.cohorts(),
            'test_fixtures': {}, 'workspace_gitlink': workspace,
            'external_inputs': external, 'elf_runtime': {},
            'nix_closure': {}, 'gc_roots': [],
        }
        # Representation fixtures for this catalog-verification test. These do
        # not instantiate a compiler service or issue a boot/source capability.
        descriptor['source_oid'] = 'a' * 40
        descriptor_path = bundle / qualification.DESCRIPTOR
        service_directory = shared / 'compiler-service'
        service_directory.mkdir()
        config = service_directory / 'compiler-service-source.bin'
        config.write_bytes(b'opaque compiler configuration representation fixture')
        config_hash = qualification.sha256(config)
        (service_directory / 'compiler-service-source.sha256').write_text(config_hash + '\n')
        service_record = {
            'profile_id': 'b' * 64, 'nix_closure': {'roots': []},
            'declaration': {'kind': 'frozen-native-bundle', 'descriptor': str(descriptor_path),
                            'source_oid': descriptor['source_oid'],
                            'build_contract_sha256': qualification.sha256(shared / 'native-build-contract.json')},
        }
        service_record['source_id'] = qualification._package_source_id(service_record)
        service_record_path = service_directory / 'compiler-service-source.json'
        qualification.write_json(service_record_path, service_record)
        descriptor['compiler_service_source'] = {
            'record_path': str(service_record_path), 'record_sha256': qualification.sha256(service_record_path),
            'source_id': service_record['source_id'], 'profile_id': service_record['profile_id'],
            'launch_configuration_sha256': config_hash,
        }
        selected_roots = [item['store_path'] for item in external.values()]
        selected_roots.append(str(original.resolve()))
        descriptor['nix_closure'] = metadata(tools, selected_roots)
        gc_root_directory = shared / 'gc-roots'
        gc_root_directory.mkdir()
        for selected in sorted(set(selected_roots)):
            path = gc_root_directory / qualification.hashlib.sha256(selected.encode()).hexdigest()
            path.symlink_to(selected)
            descriptor['gc_roots'].append({'path': str(path), 'store_path': selected})
        with patch.object(qualification, 'nix_path', side_effect=lambda path: Path(path).resolve()), \
             patch.object(qualification, 'store_root', side_effect=lambda path: Path(path).resolve()), \
             patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path]), \
             patch.object(qualification, 'nix_metadata', side_effect=metadata), \
             patch.object(qualification, 'verify_registered_gc_roots'), \
             patch.object(qualification.subprocess, 'run'):
            environment = qualification.native_environment(bundle, package_scope=qualification.CompilerPackageScope.ROOTED_SERVICE)
        environment.update(
            TIDEPOOL_BROWSER_NODE=str(browser_node),
            TIDEPOOL_BROWSER_DRIVER=str(bundle / qualification.BROWSER_DRIVER_ROOT / 'driver.mjs'),
            PLAYWRIGHT_BROWSERS_PATH=str(playwright),
        )
        descriptor['environment'] = environment
        descriptor_path = shared / qualification.DESCRIPTOR.split('/')[-1]
        qualification.write_json(descriptor_path, descriptor)

        with patch.object(qualification, 'nix_path', side_effect=lambda path: Path(path).resolve()), \
             patch.object(qualification, 'store_root', side_effect=lambda path: Path(path).resolve()), \
             patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [path]), \
             patch.object(qualification, 'nix_metadata', side_effect=metadata), \
             patch.object(qualification, 'native_runtime_tools', return_value=tools), \
             patch.object(qualification, 'verify_frozen_inventory', return_value={}), \
             patch.object(qualification, 'verify_frozen_test_fixtures'), \
             patch.object(qualification, 'verify_fixture_source_contract'), \
             patch.object(qualification, 'verify_artifact_contract'), \
             patch.object(qualification, 'verify_registered_gc_roots'), \
             patch.object(qualification, 'loader_evidence', return_value={}), \
             patch.object(qualification.subprocess, 'run'), \
             patch.object(qualification, 'verify_native_catalog',
                          wraps=qualification.verify_native_catalog) as verify_catalog, \
             patch.object(qualification, 'verify_native_root_entry',
                          wraps=qualification.verify_native_root_entry) as verify_root:
            self.assertEqual(qualification.verify(descriptor_path), descriptor)
            self.assertEqual(verify_catalog.call_count, 1)
            self.assertEqual(verify_root.call_count, 3)

            for invalid in (tools, browser_node):
                changed = json.loads(json.dumps(descriptor))
                if invalid == browser_node:
                    browser_node.chmod(0o644)
                changed['external_inputs']['TIDEPOOL_BROWSER_NODE'] = {
                    'path': str(invalid), 'store_path': str(invalid),
                }
                qualification.write_json(descriptor_path, changed)
                try:
                    with self.subTest(browser_node=invalid), self.assertRaisesRegex(ValueError, 'not an executable file'):
                        qualification.verify(descriptor_path)
                finally:
                    browser_node.chmod(0o755)
                    qualification.write_json(descriptor_path, descriptor)

            for mutation in ('missing_compiler', 'extra_compiler', 'wrong_store', 'wrong_nar', 'old_schema', 'coherent_other_compiler', 'online_nix_environment', 'missing_service_source', 'changed_service_launch', 'changed_service_provenance'):
                changed = json.loads(json.dumps(descriptor))
                if mutation == 'missing_compiler':
                    del changed['external_inputs']['EXOMONAD_OFFLINE_RUSTC']
                elif mutation == 'extra_compiler':
                    changed['external_inputs']['other'] = changed['external_inputs']['runtime_tools']
                elif mutation == 'wrong_store':
                    changed['external_inputs']['EXOMONAD_OFFLINE_RUSTC']['store_path'] = '/unselected/store'
                elif mutation == 'wrong_nar':
                    first = next(iter(changed['nix_closure']['nar_hashes']))
                    changed['nix_closure']['nar_hashes'][first] = 'changed-nar'
                elif mutation == 'online_nix_environment':
                    changed['environment']['EXOMONAD_NIX_OFFLINE'] = '0'
                elif mutation == 'missing_service_source':
                    del changed['compiler_service_source']
                elif mutation == 'changed_service_launch':
                    changed['compiler_service_source']['launch_configuration_sha256'] = 'd' * 64
                elif mutation == 'changed_service_provenance':
                    changed['source_oid'] = 'd' * 40
                elif mutation == 'coherent_other_compiler':
                    original_compiler = changed['external_inputs']['EXOMONAD_OFFLINE_RUSTC']['store_path']
                    changed['external_inputs']['EXOMONAD_OFFLINE_RUSTC'] = dict(
                        changed['external_inputs']['EXOMONAD_OFFLINE_CC'])
                    roots = [value for value in changed['nix_closure']['roots'] if value != original_compiler]
                    changed['nix_closure'] = metadata(tools, roots)
                    changed['gc_roots'] = [value for value in changed['gc_roots']
                                           if value['store_path'] != original_compiler]
                else:
                    changed['schema'] = 4
                qualification.write_json(descriptor_path, changed)
                message = 'assembled compiler contract' if mutation == 'coherent_other_compiler' else ''
                with self.subTest(mutation=mutation), self.assertRaisesRegex(ValueError, message):
                    qualification.verify(descriptor_path)
            qualification.write_json(descriptor_path, descriptor)

            with self.assertRaises(TypeError):
                qualification.native_environment(bundle, verified_catalog=contract['native_catalog'])
            with self.assertRaisesRegex(ValueError, 'requires this bundle\'s verified catalog'):
                qualification._native_environment(bundle, contract['native_catalog'], package_scope=qualification.CompilerPackageScope.OBSERVATION_ONLY)

            catalog_calls_before_drift = verify_catalog.call_count
            root_calls_before_drift = verify_root.call_count
            source = original / 'lib/Library.hs'
            before = source.read_bytes()
            source.write_text('changed after first verify')
            with self.assertRaisesRegex(ValueError, 'retained catalog sources differ'):
                qualification.verify(descriptor_path)
            self.assertEqual(verify_catalog.call_count, catalog_calls_before_drift + 1)
            self.assertEqual(verify_root.call_count, root_calls_before_drift)
            source.write_bytes(before)

    def test_root_entry_requires_current_schema_and_typed_source_selection(self):
        original, tools, record, _, _ = self.retained_fixture()
        bundle, _, _ = self.catalog_fixture(original, tools, record)
        path = bundle / 'share/exomonad/root-entry/entry.json'
        self.assertEqual(qualification.root_entry_selection(path, original), self.selection(original))
        manifest = json.loads(path.read_text())
        manifest['source'] = str(original / 'actors/TidepoolPreparedDriver.hs')
        qualification.write_json(path, manifest)
        with self.assertRaisesRegex(ValueError, 'declared original settled driver'):
            qualification.root_entry_selection(path, original)
        manifest['source'] = str(original / qualification.ROOT_ENTRY_SOURCE)
        for legacy_schema in (1, 2):
            with self.subTest(legacy_schema=legacy_schema):
                manifest['schema'] = legacy_schema
                qualification.write_json(path, manifest)
                with self.assertRaisesRegex(ValueError, 'declared original settled driver'):
                    qualification.root_entry_selection(path, original)

    def test_native_entries_require_explicit_standalone_dependency_ownership(self):
        original, tools, record, _, _ = self.retained_fixture()
        bundle, _, _ = self.catalog_fixture(original, tools, record)
        entries = [('root-entry', qualification.ROOT_ENTRY_SOURCE)] + [
            (f'builtin-entries/{name}', source)
            for name, (source, _) in qualification.BUILTIN_ENTRY_SOURCES.items()
        ]
        for directory, source in entries:
            path = bundle / 'share/exomonad' / directory / 'entry.json'
            original_manifest = json.loads(path.read_text())
            self.assertEqual(qualification.root_entry_selection(path, original, source), self.selection(original))
            for dependency in ({'catalog_path': '/another/catalog.json'}, {}, [], False):
                with self.subTest(entry=directory, dependency=dependency):
                    qualification.write_json(path, {**original_manifest, 'dependencies': dependency})
                    with self.assertRaisesRegex(ValueError, 'standalone dependency ownership'):
                        qualification.root_entry_selection(path, original, source)
            with self.subTest(entry=directory, dependency='missing'):
                manifest = dict(original_manifest)
                del manifest['dependencies']
                qualification.write_json(path, manifest)
                with self.assertRaisesRegex(ValueError, 'standalone dependency ownership'):
                    qualification.root_entry_selection(path, original, source)
            qualification.write_json(path, original_manifest)
            self.assertEqual(qualification.root_entry_selection(path, original, source), self.selection(original))

    def test_frozen_bundle_transfers_real_source_root_and_survives_old_pin_removal(self):
        original, tools, record, pin, nar = self.retained_fixture()
        bundle, contract, catalog = self.catalog_fixture(original, tools, record)
        before = catalog.read_bytes()
        new_pin = bundle / 'share/exomonad/gc-roots' / pin.name
        new_pin.parent.mkdir(parents=True)
        new_pin.symlink_to(original)
        pins = [{'path': str(new_pin), 'store_path': str(original), 'exit_code': 0, 'command': ['fixture']}]
        with self.nix_checks(nar, [pin, new_pin]), patch.object(qualification.subprocess, 'run'):
            qualification.transfer_catalog_retention(bundle, contract, pins, tools)
        pin.unlink()
        with self.nix_checks(nar, [new_pin]), patch.object(qualification.subprocess, 'run'):
            qualification.verify_native_catalog(bundle, tools)
            self.assertEqual(catalog.read_bytes(), before)
            new_pin.unlink()
            with self.assertRaises(FileNotFoundError):
                qualification.verify_native_catalog(bundle, tools)

    def test_catalog_schema_five_refuses_legacy_four_with_matching_envelopes(self):
        original, tools, record, pin, nar = self.retained_fixture()
        bundle, contract, catalog = self.catalog_fixture(original, tools, record)
        current = json.loads(catalog.read_text())
        self.assertEqual(current['schema'], 5)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run'):
            self.assertEqual(qualification.verify_native_catalog(bundle, tools), contract['native_catalog'])
            qualification.write_json(catalog, {**current, 'schema': 4})
            products = qualification.native_catalog_products(catalog.parent)
            selected = {**contract['native_catalog'],
                        'catalog_sha256': qualification.sha256(catalog),
                        'product_inventory_sha256': qualification.digest_inventory(products)}
            receipt_path = catalog.parent / qualification.NATIVE_CATALOG_BUILD
            receipt = json.loads(receipt_path.read_text())
            receipt.update(selected, product_inventory=products)
            qualification.write_json(receipt_path, receipt)
            contract['native_catalog'] = selected
            qualification.write_json(bundle / 'share/exomonad/native-build-contract.json', contract)
            with self.assertRaisesRegex(ValueError, 'expected 5, observed 4'):
                qualification.verify_native_catalog(bundle, tools)
        for altered in ({key: value for key, value in current.items() if key != 'schema'},
                        {**current, 'schema': None}, {**current, 'schema': '5'}, {**current, 'schema': 5.0}):
            with self.subTest(schema=altered.get('schema', 'missing')):
                qualification.write_json(catalog, altered)
                with self.assertRaisesRegex(ValueError, 'unsupported native catalog schema'):
                    qualification.native_catalog_selection(catalog, original)
        qualification.write_json(catalog, current)
        self.assertEqual(qualification.native_catalog_selection(catalog, original), self.selection(original))

    def test_catalog_refuses_wrong_source_digest_even_when_bundle_envelopes_match(self):
        original, tools, record, pin, nar = self.retained_fixture()
        bundle, contract, catalog = self.catalog_fixture(original, tools, record)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run'):
            self.assertEqual(qualification.verify_native_catalog(bundle, tools), contract['native_catalog'])
            altered = json.loads(catalog.read_text())
            file = altered['source_selection']['source_files'][0]
            file['sha256'] = ('0' if file['sha256'][0] != '0' else '1') + file['sha256'][1:]
            qualification.write_json(catalog, altered)
            products = qualification.native_catalog_products(catalog.parent)
            selected = {**contract['native_catalog'],
                        'source_selection': altered['source_selection'],
                        'catalog_sha256': qualification.sha256(catalog),
                        'product_inventory_sha256': qualification.digest_inventory(products)}
            receipt_path = catalog.parent / qualification.NATIVE_CATALOG_BUILD
            receipt = json.loads(receipt_path.read_text())
            receipt.update(selected, product_inventory=products)
            qualification.write_json(receipt_path, receipt)
            contract['native_catalog'] = selected
            qualification.write_json(bundle / 'share/exomonad/native-build-contract.json', contract)
            with self.assertRaisesRegex(ValueError, 'complete source manifest'):
                qualification.native_catalog_selection(catalog, original)
            with self.assertRaisesRegex(ValueError, 'complete source manifest'):
                qualification.verify_native_catalog(bundle, tools)

    def test_native_action_refuses_changed_declared_snapshot_before_production(self):
        original, tools, record, pin, nar = self.retained_fixture()
        declared = self.root / 'declared'
        shutil.copytree(original, declared)
        (declared / 'actors/Actor.hs').write_text('substituted actor bytes')
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run') as execute:
            with self.assertRaisesRegex(ValueError, 'complete declared source snapshot'):
                qualification.build_native_catalog(SimpleNamespace(
                    runtime_tools=tools, retention_record=record, snapshot=self.snapshot,
                    retention_record_origin=record, source_root=original, declared_source_root=declared))
            self.assertEqual(len(execute.call_args_list), 1)
            self.assertIn('--verify-path', execute.call_args_list[0].args[0])

    def test_native_action_refuses_legacy_catalog_before_publishing_build_evidence(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'legacy-catalog-products')
        def execute(command, **kwargs):
            if '--verify-path' not in command:
                self.complete_compiler(command)
                qualification.write_json(args.output / 'catalog.json',
                                         {'schema': 4, 'source_selection': self.selection(original)})
            return subprocess.CompletedProcess(command, 0)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            with self.assertRaisesRegex(ValueError, 'expected 5, observed 4') as failure:
                qualification.build_native_catalog(args)
        self.assertIn(str(args.output / 'catalog.json'), str(failure.exception))
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())
        outcome = json.loads((args.output.with_name(args.output.name + '.invocation') / 'outcome.json').read_text())
        self.assertTrue(outcome['completed'], 'producer completion is separate from catalog qualification')

    def test_native_action_uses_original_probe_and_explicit_compiler_then_rechecks(self):
        original, tools, record, pin, nar = self.retained_fixture()
        output = self.root / 'native-products'
        args = self.producer_args(original, tools, record, output)
        calls = []
        def execute(command, **kwargs):
            calls.append(command)
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            producer = self.complete_compiler(command)
            self.assertEqual(producer, [str(args.producer), 'build', '--source', str(original / 'TidepoolCatalog.hs'),
                '--target', 'catalogSentinel', '--source-root', str(original), '--output-root', str(output)])
            env = kwargs['env']
            self.assertEqual(env['TIDEPOOL_EXTRACT'], str(args.frontend))
            self.assertEqual(env['TIDEPOOL_EXTRACT_WORKER'], str(args.worker))
            self.assertEqual(env['TIDEPOOL_COMPILER_DEPLOYMENT'], str(args.compiler_service / 'compiler-deployment.json'))
            configuration = args.compiler_service / 'compiler-service-source.bin'
            self.assertEqual(env['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'], str(configuration))
            self.assertEqual(env['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256'], qualification.sha256(configuration))
            self.assertNotIn('TIDEPOOL_COMPILER_MODULES', env)
            self.assertNotIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', env)
            self.assertNotIn('TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH', env)
            for key in ('LD_LIBRARY_PATH', 'LD_PRELOAD', 'LD_AUDIT'):
                self.assertNotIn(key, env)
            qualification.write_json(output / 'catalog.json', {'schema': 5, 'source_selection': self.selection(original)})
            return subprocess.CompletedProcess(command, 0)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute), \
             patch.dict(os.environ, {'TIDEPOOL_COMPILER_MODULES': '/ambient/catalog',
                                     'TIDEPOOL_EXTRACT_DAEMON_SOCKET': '/ambient/daemon',
                                     'TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH': 'ambient-epoch',
                                     'LD_LIBRARY_PATH': '/ambient/library',
                                     'LD_PRELOAD': '/ambient/preload', 'LD_AUDIT': '/ambient/audit'}):
            qualification.build_native_catalog(args)
        self.assertEqual(sum('--verify-path' in command for command in calls), 2)
        self.assertEqual((output / 'source-retention.json').read_bytes(), record.read_bytes())
        receipt = json.loads((output / qualification.NATIVE_CATALOG_BUILD).read_text())
        self.assertEqual(receipt['catalog_sha256'], qualification.sha256(output / 'catalog.json'))

    def producer_args(self, original, tools, record, output):
        paths = {}
        for name in ('producer', 'frontend', 'worker'):
            paths[name] = self.root / name
            paths[name].write_text(name)
        service = self.root / 'compiler-service'
        service.mkdir(exist_ok=True)
        (service / 'compiler-deployment.json').write_text('declared rooted deployment')
        configuration = service / 'compiler-service-source.bin'
        configuration.write_bytes(b'declared service configuration')
        (service / 'compiler-service-source.sha256').write_text(qualification.sha256(configuration) + '\n')
        return SimpleNamespace(runtime_tools=tools, retention_record=record, snapshot=self.snapshot,
            retention_record_origin=record, source_root=original, declared_source_root=original,
            ghc_libdir=tools, compiler_service=service, output=output, timeout=900, **paths)

    def complete_compiler(self, command, code=0):
        # Script controls supply the native owner's records explicitly. They
        # do not establish real worker boot or package-root retirement.
        self.assertEqual(command[1], '--owned-daemon-run')
        self.assertEqual(command[3:10], ['--workers', '1', '--foreground-jobs', '1', '--preparation-jobs', '1', '--'])
        root = Path(command[2])
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        root.chmod(0o700)
        report = OwnedServiceReportTests().report(root)
        report['action'].update(exit_code=code, success=code == 0)
        qualification.write_private_json(root / 'owned-service.json', report)
        return command[10:]

    def test_root_entry_producer_selects_retained_direct_target_outside_library_roots(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'entry-products')
        args.invocation_output = self.root / 'declared-entry-evidence'
        commands = []
        def execute(command, **kwargs):
            if '--verify-path' not in command:
                self.assertEqual(command[2], str(args.invocation_output / 'compiler'))
                self.assertEqual(kwargs['cwd'], args.invocation_output)
                commands.append(self.complete_compiler(command))
            return subprocess.CompletedProcess(command, 0)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            self.assertEqual(qualification.invoke_retained_catalog_producer(
                args, qualification.CatalogProducerOperation.ENTRY), original)
        target = original / qualification.ROOT_ENTRY_SOURCE
        self.assertEqual(commands, [[str(args.producer), 'entry', '--source', str(target),
            '--target', '__prepared', '--source-root', str(original), '--output-root', str(args.output)]])
        self.assertTrue(target.is_file())
        self.assertTrue(all(not target.is_relative_to(original / relative)
                            for relative in qualification.CATALOG_SOURCE_ROOTS.values()))
        self.assertIn(qualification.ROOT_ENTRY_SOURCE, qualification.catalog_source_inventory(original))

    def test_builtin_producer_uses_each_declared_named_source_on_the_same_entry_path(self):
        original, tools, record, pin, nar = self.retained_fixture()
        for name, (source_name, _) in qualification.BUILTIN_ENTRY_SOURCES.items():
            args = self.producer_args(original, tools, record, self.root / ('entry-' + name))
            args.entry_name = name
            commands = []
            def execute(command, **kwargs):
                if '--verify-path' not in command:
                    commands.append(self.complete_compiler(command))
                return subprocess.CompletedProcess(command, 0)
            with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
                qualification.invoke_retained_catalog_producer(args, qualification.CatalogProducerOperation.ENTRY)
            self.assertEqual(commands, [[str(args.producer), 'entry', '--source', str(original / source_name),
                '--target', '__prepared', '--source-root', str(original), '--output-root', str(args.output)]])

    def test_builtin_selection_refuses_missing_policy_and_substituted_root_source(self):
        original, tools, record, _, _ = self.retained_fixture()
        bundle, contract, _ = self.catalog_fixture(original, tools, record)
        self.assertEqual(qualification.verify_native_builtin_entries(bundle, contract['native_catalog']),
                         contract['native_builtin_entries'])
        manifest = bundle / 'share/exomonad/builtin-entries/workbench/entry.json'
        before = manifest.read_bytes()
        changed = json.loads(before)
        changed['source'] = str(original / qualification.ROOT_ENTRY_SOURCE)
        qualification.write_json(manifest, changed)
        with self.assertRaisesRegex(ValueError, 'declared original'):
            qualification.verify_native_builtin_entries(bundle, contract['native_catalog'])
        manifest.write_bytes(before)
        del contract['native_builtin_entries']['async_workbench']
        qualification.write_json(bundle / 'share/exomonad/native-build-contract.json', contract)
        with self.assertRaisesRegex(ValueError, 'both standard'):
            qualification.verify_native_builtin_entries(bundle, contract['native_catalog'])

    def test_snapshot_v1_is_refused_without_inferred_named_entry_provenance(self):
        qualification.snapshot_catalog_sources(self.args)
        path = self.snapshot / qualification.CATALOG_SOURCE_METADATA
        value = json.loads(path.read_text())
        value['schema'] = 1
        qualification.write_json(path, value)
        with self.assertRaisesRegex(ValueError, 'invalid native catalog source metadata'):
            qualification.catalog_source_metadata(self.snapshot)

    def test_build_producer_refusal_still_rechecks_complete_retention(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'refused-products')
        calls = []
        def execute(command, **kwargs):
            calls.append(command)
            if '--verify-path' not in command:
                self.complete_compiler(command, 7)
            return subprocess.CompletedProcess(command, 0 if '--verify-path' in command else 7)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                qualification.build_native_catalog(args)
        self.assertEqual(failure.exception.returncode, 7)
        self.assertEqual(sum('--verify-path' in command for command in calls), 2)
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())
        outcome = json.loads((args.output.with_name(args.output.name + '.invocation') / 'outcome.json').read_text())
        self.assertEqual(outcome['compiler_settlement']['status'], 'confirmed')
        self.assertFalse(outcome['completed'])

    def test_native_service_seal_refuses_before_starting_any_process(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'bad-service-seal')
        (args.compiler_service / 'compiler-service-source.sha256').write_text('0' * 64 + '\n')
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run') as execute:
            with self.assertRaisesRegex(ValueError, 'configuration seal changed'):
                qualification.build_native_catalog(args)
        self.assertEqual(len(execute.call_args_list), 1)
        self.assertIn('--verify-path', execute.call_args_list[0].args[0])

    def test_unconfirmed_service_or_inconsistent_outcome_cannot_publish_a_build_receipt(self):
        original, tools, record, pin, nar = self.retained_fixture()
        for changed in ('missing', 'malformed', 'unfinished', 'different-exit', 'missing-child'):
            with self.subTest(changed=changed):
                args = self.producer_args(original, tools, record, self.root / ('unsettled-' + changed))
                def execute(command, **kwargs):
                    if '--verify-path' in command:
                        return subprocess.CompletedProcess(command, 0)
                    if changed != 'missing':
                        self.complete_compiler(command, 7 if changed == 'different-exit' else 0)
                        root = Path(command[2])
                        if changed == 'malformed':
                            (root / 'owned-service.json').write_text('{broken')
                        elif changed == 'unfinished':
                            report = json.loads((root / 'owned-service.json').read_text())
                            report['complete'] = False
                            qualification.write_private_json(root / 'owned-service.json', report)
                        elif changed == 'missing-child':
                            report = json.loads((root / 'owned-service.json').read_text())
                            report['action'].update(exit_code=None, success=None)
                            qualification.write_private_json(root / 'owned-service.json', report)
                    qualification.write_json(args.output / 'catalog.json',
                        {'schema': 5, 'source_selection': self.selection(original)})
                    return subprocess.CompletedProcess(command, 0)
                with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
                    with self.assertRaisesRegex(ValueError, 'compiler settlement unconfirmed|producer outcome unavailable or inconsistent'):
                        qualification.build_native_catalog(args)
                self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())
                outcome = json.loads((args.output.with_name(args.output.name + '.invocation') / 'outcome.json').read_text())
                self.assertEqual(outcome['compiler_settlement']['status'],
                                 'confirmed' if changed in ('different-exit', 'missing-child') else 'unconfirmed')
                self.assertEqual(outcome['producer_exit_code'],
                                 7 if changed == 'different-exit' else None if changed in ('missing', 'missing-child', 'malformed') else 0)
                self.assertFalse(outcome['completed'])

    def test_producer_failure_remains_primary_when_native_service_cleanup_is_unknown(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'unknown-service-after-refusal')
        def execute(command, **kwargs):
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            kwargs['stderr'].write(b'original native producer refusal\n')
            return subprocess.CompletedProcess(command, 23)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                qualification.build_native_catalog(args)
        self.assertEqual(failure.exception.returncode, 23)
        self.assertIn('compiler settlement unconfirmed', str(failure.exception.__cause__.exceptions[0]))
        evidence = args.output.with_name(args.output.name + '.invocation')
        self.assertEqual((evidence / 'stderr.log').read_bytes(), b'original native producer refusal\n')
        outcome = json.loads((evidence / 'outcome.json').read_text())
        self.assertEqual(outcome['schema'], 2)
        self.assertEqual(outcome['invocation_exit_code'], 23)
        self.assertIsNone(outcome['producer_exit_code'])
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())

    def test_early_child_outcome_survives_unconfirmed_compiler_retirement(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'retirement-failed-after-child')
        def execute(command, **kwargs):
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            self.complete_compiler(command, 7)
            root = Path(command[2])
            report = json.loads((root / 'owned-service.json').read_text())
            report['complete'] = False
            report['source_settlement']['status'] = 'retained'
            qualification.write_private_json(root / 'owned-service.json', report)
            return subprocess.CompletedProcess(command, 1)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                qualification.build_native_catalog(args)
        self.assertEqual(failure.exception.returncode, 1)
        outcome = json.loads((args.output.with_name(args.output.name + '.invocation') / 'outcome.json').read_text())
        self.assertEqual(outcome['invocation_exit_code'], 1)
        self.assertEqual(outcome['producer_exit_code'], 7)
        self.assertEqual(outcome['compiler_settlement']['status'], 'unconfirmed')
        self.assertFalse(outcome['completed'])

    def test_inspection_preserves_refusal_and_secondary_retention_failure_distinctly(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'inspection')
        def execute(command, **kwargs):
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            self.assertEqual(self.complete_compiler(command, 9)[1], 'inspect')
            self.assertEqual(kwargs['cwd'], args.output.with_name(args.output.name + '.invocation'))
            self.assertFalse(args.output.exists())
            kwargs['stderr'].write(b'unsafe cache_safe refusal\n')
            (original / 'lib/Library.hs').write_text('source changed during failed inspection')
            return subprocess.CompletedProcess(command, 9)
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute):
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                qualification.inspect_native_catalog(args)
        evidence = args.output.with_name(args.output.name + '.invocation')
        self.assertEqual(failure.exception.returncode, 9)
        self.assertIsInstance(failure.exception.__cause__, BaseExceptionGroup)
        self.assertIsInstance(failure.exception.__cause__.exceptions[0], ValueError)
        report = json.loads((evidence / 'outcome.json').read_text())
        self.assertEqual(report['producer_exit_code'], 9)
        self.assertEqual(report['invocation_exit_code'], 9)
        self.assertIn('returned non-zero exit status 9', report['invocation_error'])
        self.assertFalse(report['retention_recheck']['passed'])
        self.assertIn('declared action snapshot', report['retention_recheck']['error'])
        self.assertFalse(report['catalog_qualified'])
        self.assertFalse(report['completed'])
        self.assertEqual((evidence / 'stderr.log').read_bytes(), b'unsafe cache_safe refusal\n')
        self.assertFalse((args.output / 'catalog.json').exists())
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())

    def test_inspection_timeout_keeps_durable_logs_and_rechecks_retention(self):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'timed-out-inspection')
        calls = []
        def execute(command, **kwargs):
            calls.append(command)
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            self.assertEqual(kwargs['timeout'], 900)
            self.assertEqual(kwargs['cwd'], args.output.with_name(args.output.name + '.invocation'))
            kwargs['stdout'].write(b'compiler started\n')
            kwargs['stderr'].write(b'partial compiler diagnostics\n')
            raise subprocess.TimeoutExpired(command, kwargs['timeout'])
        with self.nix_checks(nar, [pin]), patch.object(qualification.subprocess, 'run', side_effect=execute), \
             patch.dict(os.environ, {'INSPECTION_AMBIENT_SECRET': 'private-ambient-credential'}):
            with self.assertRaises(subprocess.TimeoutExpired):
                qualification.inspect_native_catalog(args)
        evidence = args.output.with_name(args.output.name + '.invocation')
        report = json.loads((evidence / 'outcome.json').read_text())
        self.assertNotIn('INSPECTION_AMBIENT_SECRET', (evidence / 'invocation.json').read_text())
        self.assertNotIn('private-ambient-credential', (evidence / 'outcome.json').read_text())
        self.assertTrue(report['timed_out'])
        self.assertIsNone(report['producer_exit_code'])
        self.assertTrue(report['retention_recheck']['passed'])
        self.assertFalse(report['catalog_qualified'])
        self.assertFalse(report['completed'])
        self.assertEqual(report['compiler_settlement']['status'], 'unconfirmed')
        self.assertEqual(sum('--verify-path' in command for command in calls), 2)
        self.assertEqual((evidence / 'stdout.log').read_bytes(), b'compiler started\n')
        self.assertEqual((evidence / 'stderr.log').read_bytes(), b'partial compiler diagnostics\n')
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())

    def real_inspection_with_failed_publication(self, *, exit_code, change_source=False, interrupt=None):
        original, tools, record, pin, nar = self.retained_fixture()
        args = self.producer_args(original, tools, record, self.root / 'real-inspection')
        args.producer.write_text('#!' + sys.executable + '\n' +
            'import pathlib,sys\n' +
            ('pathlib.Path(' + repr(str(original / 'lib/Library.hs')) +
             ').write_text("changed by real local producer")\n' if change_source else '') +
            'print("actual local producer stdout", flush=True)\n' +
            'print("actual local producer stderr", file=sys.stderr, flush=True)\n' +
            'sys.exit(' + str(exit_code) + ')\n')
        args.producer.chmod(0o700)
        actual_run, write_json = qualification.subprocess.run, qualification.write_json
        publication = OSError(errno.ENOSPC, 'injected outcome publication failure')
        observed = []
        def execute(command, **kwargs):
            if '--verify-path' in command:
                return subprocess.CompletedProcess(command, 0)
            producer = self.complete_compiler(command, exit_code)
            result = actual_run(producer, **kwargs)
            observed.append(result.returncode)
            if interrupt is not None:
                raise interrupt
            return result
        def publish(path, value):
            if path.name == 'outcome.json':
                raise publication
            return write_json(path, value)
        with self.nix_checks(nar, [pin]), \
                patch.object(qualification.subprocess, 'run', side_effect=execute), \
                patch.object(qualification, 'write_json', side_effect=publish):
            try:
                qualification.inspect_native_catalog(args)
            except BaseException as error:
                failure = error
            else:
                self.fail('required outcome publication failure must refuse completion')
        self.assertEqual(observed, [exit_code])
        evidence = args.output.with_name(args.output.name + '.invocation')
        self.assertEqual((evidence / 'stdout.log').read_text(), 'actual local producer stdout\n')
        self.assertEqual((evidence / 'stderr.log').read_text(), 'actual local producer stderr\n')
        self.assertFalse((evidence / 'outcome.json').exists())
        self.assertFalse((args.output / qualification.NATIVE_CATALOG_BUILD).exists())
        return failure, publication

    def test_real_inspection_body_retention_and_publication_failures_preserve_primary_and_order(self):
        failure, publication = self.real_inspection_with_failed_publication(exit_code=17, change_source=True)
        self.assertIsInstance(failure, subprocess.CalledProcessError)
        self.assertEqual(failure.returncode, 17)
        secondary = failure.__cause__.exceptions
        self.assertEqual(len(secondary), 2)
        self.assertIsInstance(secondary[0], ValueError)
        self.assertIn('declared action snapshot', str(secondary[0]))
        self.assertIs(secondary[1], publication)

    def test_real_inspection_interrupt_identity_survives_publication_failure(self):
        interrupt = KeyboardInterrupt('original invocation cancellation')
        failure, publication = self.real_inspection_with_failed_publication(exit_code=0, interrupt=interrupt)
        self.assertIs(failure, interrupt)
        self.assertEqual(failure.__cause__.exceptions, (publication,))

    def test_real_inspection_preserves_existing_primary_cause_before_later_publication(self):
        interrupt = KeyboardInterrupt('original invocation cancellation')
        cause = OSError(errno.EIO, 'existing invocation cause')
        interrupt.__cause__ = cause
        failure, publication = self.real_inspection_with_failed_publication(exit_code=0, interrupt=interrupt)
        self.assertIs(failure, interrupt)
        self.assertEqual(failure.__cause__.exceptions, (cause, publication))

    def test_real_inspection_clean_body_publication_failure_remains_nonpass(self):
        failure, publication = self.real_inspection_with_failed_publication(exit_code=0)
        self.assertIs(failure, publication)

    def test_inspection_cli_preserves_secondary_publication_diagnostic(self):
        primary = subprocess.CalledProcessError(17, ['local-producer'])
        secondary = OSError(errno.ENOSPC, 'actual outcome publication unavailable')
        secondary.add_note('catalog invocation outcome publication failed')
        primary.__cause__ = BaseExceptionGroup('catalog invocation secondary failures', [secondary])
        arguments = ['inspect-catalog', '--timeout', '900']
        for name in ('snapshot', 'source-root', 'declared-source-root', 'retention-record',
                     'retention-record-origin', 'runtime-tools', 'producer', 'frontend',
                     'worker', 'compiler-service', 'ghc-libdir', 'output'):
            arguments.extend(['--' + name, str(self.root / name)])
        stderr = io.StringIO()
        with patch.object(qualification, 'inspect_native_catalog', side_effect=primary), \
                contextlib.redirect_stderr(stderr):
            code = qualification.main(arguments)
        self.assertEqual(code, 1)
        self.assertIn('exit status 17', stderr.getvalue())
        self.assertIn('catalog invocation outcome publication failed', stderr.getvalue())
        self.assertIn('actual outcome publication unavailable', stderr.getvalue())

    def test_inspection_timeout_bounds_refuse_before_source_or_process_work(self):
        for timeout in (-1, 0, 599, 1801):
            with self.subTest(timeout=timeout), patch.object(qualification, 'nix_path') as selected, \
                 patch.object(qualification.subprocess, 'run') as execute:
                with self.assertRaisesRegex(ValueError, 'between 600 and 1800'):
                    qualification.inspect_native_catalog(SimpleNamespace(timeout=timeout))
            selected.assert_not_called()
            execute.assert_not_called()


class CatalogConsumerNamespaceTests(unittest.TestCase):
    def test_namespace_refuses_missing_bundle_resource_policy_before_launch(self):
        script = (SCRIPT.parent / 'packaged-catalog-consumer.sh').read_text()
        namespace_source = script.split("<<'PY'\n", 1)[1].rsplit('\nPY', 1)[0]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            shared = root / 'share/exomonad'
            shared.mkdir(parents=True)
            descriptor = shared / 'qualification.json'
            policy = shared / 'qualification.py'
            descriptor.write_text(json.dumps({
                'bundle_root': str(root), 'stdlib_mode': 'catalog-backed',
                'programs': {'libtest': str(root / 'bin/tidepool-tests'),
                             'runner': str(root / 'runner.py')},
                'environment': {'TIDEPOOL_COMPILER_MODULES': '/frozen/catalog.json'},
            }))
            for older_policy in (False, True):
                with self.subTest(older_policy=older_policy):
                    if older_policy:
                        policy.write_text('# prior bundle without the shared resource policy\n')
                    # No checkout/ambient helper can substitute for the exact
                    # bundled policy; failure occurs before bubblewrap starts.
                    with patch.object(sys, 'argv', ['namespace', str(descriptor),
                                                   '/pinned/bwrap', str(root / 'evidence'), sys.executable]), \
                         patch.object(subprocess, 'run') as execute, \
                         self.assertRaises(KeyError if older_policy else FileNotFoundError):
                        exec(compile(namespace_source, 'packaged-catalog-consumer.sh', 'exec'), {})
                    execute.assert_not_called()

    def test_declared_namespace_resources_survive_isolated_runner_without_ambient_authority(self):
        script = (SCRIPT.parent / 'packaged-catalog-consumer.sh').read_text()
        namespace_source = script.split("<<'PY'\n", 1)[1].rsplit('\nPY', 1)[0]
        runner_spec = importlib.util.spec_from_file_location(
            'catalog_namespace_runner', SCRIPT.parent.parent / 'rust/isolated-libtest.py')
        runner = importlib.util.module_from_spec(runner_spec)
        runner_spec.loader.exec_module(runner)
        optional = ('TIDEPOOL_PREPARED_ROOT_ENTRY', 'TIDEPOOL_PREPARED_BUILTIN_ENTRIES',
                    'TIDEPOOL_TEST_FIXTURE_ROOT', 'TIDEPOOL_RECIPE_WORKSPACE')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # A candidate namespace consumes its own packaged policy. An old
            # frozen bundle cannot acquire the candidate helper implicitly.
            policy = root / 'share/exomonad/qualification.py'
            policy.parent.mkdir(parents=True)
            shutil.copyfile(SCRIPT, policy)
            with policy.open('a') as output:
                output.write("\ndef verify(path):\n    return json.loads(Path(path).read_text())\n")
            paths = {}
            required = ('TIDEPOOL_COMPILER_MODULES', *runner.OWNED_COMPILER_RESOURCES)
            for name in (*required, *optional):
                path = root / name
                path.write_text('immutable resource fixture')
                paths[name] = str(path)
            config = Path(paths['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'])
            config.with_suffix('.sha256').write_text(hashlib.sha256(config.read_bytes()).hexdigest() + '\n')
            for subset in range(1 << len(optional)):
                for reverse in (False, True):
                    with self.subTest(subset=subset, reverse=reverse):
                        selected = {name: paths[name] for name in required}
                        selected.update({name: paths[name] for index, name in enumerate(optional)
                                         if subset & (1 << index)})
                        environment = dict(reversed(list(selected.items()))) if reverse else dict(selected)
                        environment['TIDEPOOL_EXTRACT_DAEMON_SOCKET'] = '/ambient/daemon.sock'
                        descriptor = root / 'share/exomonad/qualification.json'
                        descriptor.write_text(json.dumps({
                            'bundle_root': str(root), 'stdlib_mode': 'catalog-backed',
                            'programs': {'libtest': str(root / 'bin/tidepool-tests'),
                                         'runner': str(root / 'runner.py')},
                            'environment': environment,
                        }))

                        def consume(command, **kwargs):
                            declared = [command[index + 1] for index, value in enumerate(command)
                                        if value == '--resource-env']
                            self.assertEqual(set(declared), set(selected))
                            self.assertEqual(len(declared), len(selected))
                            supplied = {command[index + 1]: command[index + 2]
                                        for index, value in enumerate(command) if value == '--setenv'}
                            self.assertNotIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', supplied)
                            self.assertEqual(supplied['EXOMONAD_NIX_OFFLINE'], '1')
                            self.assertEqual(set(supplied), set(selected) | {
                                'EXOMONAD_NIX_OFFLINE', 'HOME', 'TMPDIR', 'XDG_CACHE_HOME',
                                'TIDEPOOL_COMPILE_CACHE_DIR',
                                'TIDEPOOL_BUILD_PRODUCTS_DIR'})
                            self.assertEqual(command[command.index('--compiler-mode') + 1], 'owned-resident')
                            self.assertEqual(command[command.index('--compiler-workers') + 1], '1')
                            self.assertEqual(command[command.index('--output-dir') + 1], str(root / 'evidence/tests'))
                            self.assertIn('--retain-artifacts', command)
                            mounts = [(command[index + 1], command[index + 2])
                                      for index, value in enumerate(command) if value in ('--bind', '--ro-bind')]
                            socket = '/nix/var/nix/daemon-socket/socket'
                            self.assertEqual(mounts, [('/nix/store', '/nix/store'), (str(root), str(root)),
                                (str(root / 'evidence'), str(root / 'evidence')), (socket, socket)])
                            descriptor_index = command.index('--ro-bind-data')
                            config_fd = int(command[descriptor_index + 1])
                            self.assertEqual(command[descriptor_index + 2], '/etc/nix/nix.conf')
                            self.assertEqual(kwargs['pass_fds'], (config_fd,))
                            self.assertEqual(os.pread(config_fd, 64, 0), b'store = daemon\n')
                            self.assertIn('--unshare-all', command)
                            for name in ('POISON_AMBIENT_SENTINEL', 'POISON_AMBIENT_SECRET', 'HTTP_PROXY'):
                                self.assertNotIn(name, supplied)
                            self.assertIn('--clearenv', command)
                            # Actual receiving owner clears ambient selection and binds only
                            # the paths carried by the production namespace command.
                            supplied['TIDEPOOL_EXTRACT_DAEMON_SOCKET'] = '/ambient/injected.sock'
                            if 'TIDEPOOL_RECIPE_WORKSPACE' not in selected:
                                supplied['TIDEPOOL_RECIPE_WORKSPACE'] = str(paths['TIDEPOOL_RECIPE_WORKSPACE'])
                            with patch.dict(os.environ, supplied, clear=True):
                                runner.resolve_resource_environment(declared)
                                runner.validate_owned_compiler_resources(declared)
                                for name, value in selected.items():
                                    self.assertEqual(os.environ[name], value)
                                for name in set(optional) - set(selected):
                                    self.assertNotIn(name, os.environ)
                                self.assertNotIn('TIDEPOOL_EXTRACT_DAEMON_SOCKET', os.environ)
                                self.assertNotIn('TIDEPOOL_EXTRACT_NO_DAEMON', os.environ)
                            # Missing issued resources must refuse before a test process.
                            for missing in declared:
                                for mutation in ('absent', 'empty', 'missing-path'):
                                    with patch.dict(os.environ, supplied, clear=True):
                                        if mutation == 'absent':
                                            os.environ.pop(missing)
                                        else:
                                            os.environ[missing] = ('' if mutation == 'empty'
                                                                   else str(root / 'missing-resource'))
                                        with self.assertRaisesRegex(RuntimeError, 'declared resource'):
                                            runner.resolve_resource_environment(declared)
                            return subprocess.CompletedProcess(command, 0)

                        with patch.object(sys, 'argv', ['namespace', str(descriptor),
                                                       '/pinned/bwrap', str(root / 'evidence'), sys.executable]), \
                             patch.dict(os.environ, {'EXOMONAD_NIX_OFFLINE': '0',
                                                     'POISON_AMBIENT_SENTINEL': 'never-forward',
                                                     'POISON_AMBIENT_SECRET': 'synthetic-secret-sentinel',
                                                     'HTTP_PROXY': 'http://ambient.invalid'}), \
                             patch.object(subprocess, 'run', side_effect=consume), \
                             self.assertRaises(SystemExit) as stopped:
                            exec(compile(namespace_source, 'packaged-catalog-consumer.sh', 'exec'), {})
                        self.assertEqual(stopped.exception.code, 0)


class CompilerServicePackageTests(unittest.TestCase):
    def profile_body(self, libdir):
        frame = qualification._package_frame
        return (b'TPGHC002' + b''.join(frame(value) for value in
                ('9.12.2', 'x86_64-linux', str(libdir), str(libdir / 'package.conf.d')))
                + struct.pack('<I', 1) + frame('base-actual-unit') + frame('actual-abi')
                + struct.pack('<I', 0) * 4)

    @contextlib.contextmanager
    def declared_provider(self, root, retain_alias=False, closure_alias=False, extra_package=False):
        """Real declaration/acquisition entrypoints; external compiler/Nix are mocked."""
        tools = runtime_tools_fixture(root)
        libdir = root / 'compiler/lib'
        libdir.mkdir(parents=True)
        (libdir.parent / 'bin').mkdir()
        (libdir.parent / 'bin/ghc-iserv').write_bytes(b'iserv')
        frontend, worker = root / 'frontend', root / 'worker'
        frontend.write_bytes(b'frontend')
        worker.write_bytes(b'worker')
        body = self.profile_body(libdir)
        output = root / 'declaration'
        fixed = '/nix/store/' + 'a' * 32 + '-compiler-package-profile-v1'
        commands = []
        alias = root / 'immutable-alias-fixture'
        alias.symlink_to(tools, target_is_directory=True)
        selected_roots = [tools, alias] if retain_alias else [tools]
        if extra_package:
            package = root / "package-object"
            package.mkdir()
            selected_roots.append(package)
        original_hash = qualification.sha256
        original_root_present = qualification._package_root_present

        def read_hash(path):
            return original_hash(output / 'compiler-package-profile-v1' if str(path) == fixed else path)

        def run(command, **kwargs):
            commands.append(command)
            if '--compiler-deployment-manifest' in command:
                qualification.write_json(Path(command[-1]), {
                    'schema': 2, 'package_source': {'kind': 'observation-only'}, 'producer_identity': [1] * 32, 'consumed_worker_identity': [2] * 32,
                    'frontend_path': str(frontend), 'worker_path': str(worker), 'ghc_libdir': str(libdir)})
            elif '--capture-supported-package-profile-v2' in command:
                self.assertTrue(all(name not in kwargs['env'] for name in qualification.PACKAGE_ROOTED_ENVIRONMENT))
                kwargs['stdout'].write(body)
            elif '--add-root' in command:
                target = Path(command[command.index('--add-root') + 1])
                if target.parent.parent.name == 'package-source':
                    plan = json.loads((target.parent.parent / 'acquisition.json').read_text())
                    self.assertEqual(plan['status'], 'acquiring')
                    self.assertIn(str(target), [item['path'] for item in plan['roots']])
                target.symlink_to(command[-1])
            else:
                self.fail(f'unexpected external command {command}')
            return subprocess.CompletedProcess(command, 0)

        def output_command(command, **kwargs):
            commands.append(command)
            if '--print-fixed-path' in command:
                return fixed + '\n'
            if '--add-fixed' in command:
                # The persisted plan must precede the first Nix side effect.
                plans = list(root.glob('service-*/package-source/acquisition.json'))
                self.assertTrue(plans)
                self.assertTrue(all(json.loads(path.read_text())['nix_profile_import_attempts'] == 1 for path in plans))
                self.assertEqual(command[-2], 'sha256')
                return fixed + '\n'
            if '--requisites' in command:
                return '\n'.join(sorted(set(command[3:]) | ({str(alias)} if closure_alias else set()))) + '\n'
            if '--hash' in command:
                return 'sha256:fixture-nar\n' * (len(command) - 3)
            if '--size' in command:
                return '17\n' * (len(command) - 3)
            self.fail(f'unexpected external query {command}')

        def root_present(item):
            if item['store_path'] != fixed:
                return original_root_present(item)
            target = Path(item['path'])
            try:
                info = target.lstat()
            except FileNotFoundError:
                return False
            if not stat.S_ISLNK(info.st_mode) or str(target.readlink()) != fixed:
                raise ValueError('ambiguous fixture Nix symlink')
            return True

        with contextlib.ExitStack() as stack:
            stack.enter_context(patch.dict(os.environ, {}, clear=True))
            stack.enter_context(patch.object(qualification, 'native_runtime_tools', return_value=tools))
            stack.enter_context(patch.object(qualification, 'nix_path', side_effect=lambda path: path.resolve(strict=True)))
            stack.enter_context(patch.object(qualification, '_package_profile_paths', return_value=[tools]))
            stack.enter_context(patch.object(qualification, '_package_nix_roots', side_effect=lambda path: [tools] if path == tools / 'bin/python3' else selected_roots))
            stack.enter_context(patch.object(qualification, '_package_loader_roots', return_value=[tools]))
            stack.enter_context(patch.object(qualification, 'verify_registered_gc_roots'))
            stack.enter_context(patch.object(qualification, '_package_root_present', side_effect=root_present))
            stack.enter_context(patch.object(qualification, 'sha256', side_effect=read_hash))
            stack.enter_context(patch.object(subprocess, 'run', side_effect=run))
            stack.enter_context(patch.object(subprocess, 'check_output', side_effect=output_command))
            authority = qualification.declare_compiler_service_source(SimpleNamespace(
                frontend=frontend, worker=worker, ghc_libdir=libdir, runtime_tools=tools,
                profile='fast-dev', output=output))
            record_path = output / 'compiler-service-source.json'
            record = json.loads(record_path.read_text())
            def acquire_args(epoch='03'):
                owner = root / ('service-' + epoch)
                owner.mkdir(mode=0o700)
                attempt = owner / 'compiler-service-source.attempt.json'
                roots = record['acquisition_roots']
                qualification.write_private_json(attempt, {
                    'schema': 1, 'kind': 'compiler-service-package-acquisition-attempt',
                    'attempt_id': 'ab' * 32, 'owner_directory': str(owner), 'service_epoch': epoch * 32,
                    'source_id': record['source_id'], 'profile_id': record['profile_id'],
                    'source_record': str(record_path), 'source_record_sha256': original_hash(record_path),
                    'launch_configuration_sha256': original_hash(output / 'compiler-service-source.bin'),
                    'profile_store_path': fixed, 'profile_sha256': record['profile_sha256'],
                    'roots': [{'path': str(owner / 'package-source/gc-roots' / qualification.hashlib.sha256(value.encode()).hexdigest()),
                               'store_path': value} for value in roots]})
                return SimpleNamespace(record=record_path, record_sha256=original_hash(record_path),
                                       source_id=record['source_id'], profile_id=record['profile_id'],
                                       service_epoch=epoch * 32, owner_directory=owner,
                                       attempt=attempt, attempt_sha256=original_hash(attempt))
            yield SimpleNamespace(authority=authority, record=record, record_path=record_path,
                                  output=output, acquire_args=acquire_args, commands=commands, run=run)

    def retirement_args(self, acquire):
        receipt = acquire.owner_directory / 'package-source/receipt.json'
        receipt_hash = qualification.sha256(receipt)
        complete = acquire.owner_directory / 'compiler-service-complete-retirement.json'
        qualification.write_private_json(complete, {
            'schema': 1, 'kind': 'compiler-service-complete-retirement', 'complete': True,
            'service_epoch': acquire.service_epoch, 'source_id': acquire.source_id,
            'profile_id': acquire.profile_id, 'receipt_sha256': receipt_hash})
        return SimpleNamespace(receipt=receipt, receipt_sha256=receipt_hash, complete_retirement=complete)

    def test_actual_declaration_acquisition_and_exact_retirement(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            authority = json.loads(provider.authority.read_text())
            self.assertEqual(authority['schema'], 2)
            self.assertEqual(authority['package_source']['source_id'], list(bytes.fromhex(provider.record['source_id'])))
            config = (provider.output / 'compiler-service-source.bin').read_bytes()
            self.assertEqual(config[:9], b'TPSCF002\0')
            self.assertEqual(authority['package_source']['launch_configuration_sha256'],
                             list(qualification.hashlib.sha256(config).digest()))
            self.assertIn(bytes.fromhex(provider.record['python_sha256']), config)
            self.assertIn(bytes.fromhex(provider.record['provider_sha256']), config)
            profile = (provider.output / 'compiler-package-profile-v1').read_bytes()
            self.assertNotIn(bytes.fromhex(provider.record['source_id']), profile)
            acquire = provider.acquire_args()
            wire = qualification.acquire_compiler_service_source(acquire)
            self.assertEqual(wire[:8], b'TPSAO001')
            outcome = json.loads(wire[12:])
            self.assertEqual(outcome['status'], 'acquired')
            self.assertEqual(outcome['attempt']['sha256'], list(bytes.fromhex(acquire.attempt_sha256)))
            receipt = json.loads((acquire.owner_directory / 'package-source/receipt.json').read_text())
            self.assertEqual((receipt['acquire_count'], receipt['retained_root_count'], receipt['unique_store_objects']), (1, 2, 2))
            self.assertEqual(receipt['nar_serialized_bytes'], 34)
            self.assertEqual(receipt['provider_profile_hash_passes'], 2)
            release = self.retirement_args(acquire)
            settled = qualification.release_compiler_service_source(release)
            self.assertEqual(json.loads(settled.read_text())['status'], 'package-settled-guard-held')
            self.assertEqual(qualification.release_compiler_service_source(release), settled)
            remaining = list((acquire.owner_directory / 'package-source/gc-roots').iterdir())
            self.assertEqual(len(remaining), 1)
            self.assertEqual(str(remaining[0].readlink()), receipt['provider_guard_store_path'])
            self.assertEqual(json.loads(settled.read_text())['release_count'], 0)

    def test_provider_replay_requires_guard_still_retained(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            qualification.release_compiler_service_source(release)
            receipt = json.loads(release.receipt.read_text())
            guard = next(item for item in receipt['roots'] if item['store_path'] == receipt['provider_guard_store_path'])
            Path(guard['path']).unlink()
            with self.assertRaisesRegex(ValueError, 'exact retained root'):
                qualification.release_compiler_service_source(release)

    def test_release_progress_preserves_the_sealed_acquisition_plan(self):
        for change in ('omit-package', 'replace-guard'):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
                acquire = provider.acquire_args()
                qualification.acquire_compiler_service_source(acquire)
                release = self.retirement_args(acquire)
                receipt = json.loads(release.receipt.read_text())
                progress = json.loads(release.receipt.read_text())
                progress.update(status='releasing', complete_retirement_sha256=qualification.sha256(release.complete_retirement))
                if change == 'omit-package':
                    progress['roots'] = [item for item in progress['roots'] if item['store_path'] == progress['provider_guard_store_path']]
                else:
                    progress['provider_guard_store_path'] = next(item['store_path'] for item in progress['roots'] if item['store_path'] != progress['provider_guard_store_path'])
                qualification.write_private_json(release.receipt.parent / 'release.json', progress)
                with self.assertRaisesRegex(ValueError, 'sealed acquisition plan'):
                    qualification.release_compiler_service_source(release)
                self.assertTrue(all(Path(item['path']).is_symlink() for item in receipt['roots']))

    def test_settled_phase_cannot_skip_outstanding_package_roots(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            progress = json.loads(release.receipt.read_text())
            progress.update(status='package-settled-guard-held', retained_root_count=1,
                            complete_retirement_sha256=qualification.sha256(release.complete_retirement))
            qualification.write_private_json(release.receipt.parent / 'release.json', progress)
            settled = qualification.release_compiler_service_source(release)
            result = json.loads(settled.read_text())
            self.assertEqual(result['retained_root_count'], 1)
            for item in result['roots']:
                self.assertEqual(Path(item['path']).is_symlink(), item['store_path'] == result['provider_guard_store_path'])

    def test_guard_cannot_reuse_package_root_recovery_states(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            settled = qualification.release_compiler_service_source(release)
            progress = json.loads(settled.read_text())
            guard = next(item for item in progress['roots'] if item['store_path'] == progress['provider_guard_store_path'])
            Path(guard['path']).unlink()
            guard['state'] = 'released'
            qualification.write_private_json(settled, progress)
            with self.assertRaisesRegex(ValueError, 'retained root guard'):
                qualification.release_compiler_service_source(release)

    def test_partial_registration_is_owned_and_settled_before_boot(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            count = 0
            def fail_second(command, **kwargs):
                nonlocal count
                if '--add-root' in command:
                    count += 1
                    if count == 2:
                        # Nix may register the root and fail before returning.
                        provider.run(command, **kwargs)
                        raise subprocess.CalledProcessError(1, command)
                return provider.run(command, **kwargs)
            with patch.object(subprocess, 'run', side_effect=fail_second):
                outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['status'], 'refused')
            self.assertEqual(outcome['settlement'], 'preboot_released')
            self.assertIn('status=1', outcome['primary'])
            state = json.loads((acquire.owner_directory / 'package-source/acquisition.json').read_text())
            self.assertEqual(state['status'], 'preboot-released')
            self.assertEqual(list((acquire.owner_directory / 'package-source/gc-roots').iterdir()), [])
            self.assertFalse((acquire.owner_directory / 'package-source/receipt.json').exists())

    def test_ambiguous_partial_registration_retains_plan_and_roots(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            def ambiguous(command, **kwargs):
                target = Path(command[command.index('--add-root') + 1])
                target.write_text('not an issued symlink')
                raise subprocess.CalledProcessError(1, command)
            with patch.object(subprocess, 'run', side_effect=ambiguous):
                outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['settlement'], 'retained_unknown')
            self.assertTrue(outcome['cleanup'])
            state = json.loads((acquire.owner_directory / 'package-source/acquisition.json').read_text())
            self.assertEqual(state['status'], 'retained-unknown')
            self.assertTrue(state['roots'])

    def test_failure_diagnostics_retain_exact_large_argv_and_bounded_stderr(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            command = ['/nix/bin/nix-store', '--query', *['/nix/store/' + str(index) + '-' + 'x' * 100 for index in range(200)]]
            failure = subprocess.CalledProcessError(23, command, stderr=b'nix diagnostic' * 1000)
            primary, publication = qualification._retain_package_failure(SimpleNamespace(owner_directory=owner), failure)
            evidence = owner / 'package-provider.failure.json'
            diagnostic = json.loads(evidence.read_text())
            self.assertEqual(diagnostic['argv'], command)
            self.assertEqual(diagnostic['returncode'], 23)
            self.assertEqual(len(diagnostic['stderr']), 4096)
            self.assertIn('sha256=' + qualification.sha256(evidence), primary)
            self.assertFalse(publication)
            self.assertLess(len(primary), 17000)

    def test_provider_failure_preserves_primary_cleanup_and_publication_failures(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            original_write = qualification.write_private_json
            def fail_command(command, **kwargs):
                if '--add-root' in command:
                    provider.run(command, **kwargs)
                    raise subprocess.CalledProcessError(17, command, stderr=b'original nix stderr')
                return provider.run(command, **kwargs)
            def fail_publication(path, state):
                if state.get('status') == 'retained-unknown':
                    raise OSError('secondary publication failure')
                original_write(path, state)
            with patch.object(subprocess, 'run', side_effect=fail_command), patch.object(
                    Path, 'unlink', side_effect=PermissionError('secondary cleanup failure')), patch.object(
                    qualification, 'write_private_json', side_effect=fail_publication):
                frame = qualification.acquire_compiler_service_source(acquire)
            self.assertEqual(frame[:8], b'TPSAO001')
            self.assertEqual(struct.unpack('<I', frame[8:12])[0], len(frame) - 12)
            outcome = json.loads(frame[12:])
            self.assertEqual(outcome['status'], 'refused')
            self.assertEqual(outcome['settlement'], 'retained_unknown')
            self.assertIn('status=17', outcome['primary'])
            self.assertIn('original nix stderr', outcome['primary'])
            self.assertNotIn('secondary', outcome['primary'])
            self.assertIn('cleanup failure', outcome['cleanup'][0])
            self.assertIn('publication failure', outcome['publication'][0])
            self.assertTrue(any((acquire.owner_directory / 'package-source/gc-roots').iterdir()))

    def test_visible_acquired_receipt_never_becomes_preboot_on_sync_failure(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            original_write = qualification.write_private_json
            def fail_after_receipt(path, state):
                original_write(path, state)
                if path.name == 'receipt.json':
                    raise OSError('receipt directory sync failed after rename')
            with patch.object(qualification, 'write_private_json', side_effect=fail_after_receipt):
                outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['status'], 'acquired')
            self.assertIn('sync failed', outcome['publication'][0])
            receipt = json.loads((acquire.owner_directory / 'package-source/receipt.json').read_text())
            self.assertEqual(receipt['status'], 'acquired')
            self.assertTrue(all(Path(item['path']).is_symlink() for item in receipt['roots']))

    def test_unobservable_receipt_publication_retains_roots(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            original_write = qualification.write_private_json
            def fail_receipt(path, state):
                if path.name == 'receipt.json':
                    raise PermissionError('receipt publication inaccessible')
                original_write(path, state)
            with patch.object(qualification, 'write_private_json', side_effect=fail_receipt):
                outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['settlement'], 'retained_unknown')
            self.assertIn('receipt publication inaccessible', outcome['primary'])
            self.assertTrue(all(Path(item['path']).is_symlink() for item in json.loads(
                (acquire.owner_directory / 'package-source/acquisition.json').read_text())['roots']))

    def test_immutable_attempt_scope_is_checked_before_mutation(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            attempt = json.loads(acquire.attempt.read_text())
            attempt['roots'] = attempt['roots'][:-1]
            qualification.write_private_json(acquire.attempt, attempt)
            acquire.attempt_sha256 = qualification.sha256(acquire.attempt)
            outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['settlement'], 'no_roots_issued')
            self.assertIn('immutable attempt scope', outcome['primary'])
            self.assertFalse((acquire.owner_directory / 'package-source').exists())

    def test_changed_attempt_is_unknown_and_cannot_claim_no_roots(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            acquire.attempt.write_text('{}')
            outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['status'], 'unknown')
            self.assertNotIn('settlement', outcome)
            self.assertFalse((acquire.owner_directory / 'package-source').exists())

    def partial_args(self, acquire, frame):
        outcome = acquire.owner_directory / 'package-provider.stdout'
        outcome.write_bytes(frame)
        complete = acquire.owner_directory / 'compiler-service-complete-retirement.json'
        qualification.write_private_json(complete, {
            'schema': 2, 'kind': 'compiler-service-attempt-retirement', 'complete': True,
            'owner_directory': str(acquire.owner_directory), 'service_epoch': acquire.service_epoch,
            'source_id': acquire.source_id, 'profile_id': acquire.profile_id,
            'attempt_sha256': acquire.attempt_sha256, 'provider_outcome_sha256': qualification.sha256(outcome)})
        return SimpleNamespace(**vars(acquire), provider_outcome=outcome,
            provider_outcome_sha256=qualification.sha256(outcome), complete_retirement=complete)

    def test_preboot_cleanup_attempts_each_independent_exact_root(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary), extra_package=True) as provider:
            acquire = provider.acquire_args()
            def fail_closure(tools, roots):
                raise ValueError('primary post-registration closure refusal')
            original_metadata = qualification.nix_metadata
            def metadata(tools, roots):
                if str(provider.record['profile_store_path']) in roots:
                    return fail_closure(tools, roots)
                return original_metadata(tools, roots)
            original_unlink = Path.unlink
            attempts = []
            def unlink(path, *args, **kwargs):
                if path.parent.name == 'gc-roots':
                    attempts.append(path)
                    if len(attempts) == 1:
                        raise PermissionError('first independent unlink refused')
                return original_unlink(path, *args, **kwargs)
            with patch.object(qualification, 'nix_metadata', side_effect=metadata), patch.object(Path, 'unlink', new=unlink):
                outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertEqual(outcome['settlement'], 'retained_unknown')
            self.assertIn('primary post-registration', outcome['primary'])
            self.assertEqual(len(attempts), len(provider.record['acquisition_roots']))
            self.assertEqual(sum(path.is_symlink() for path in attempts), 1)

    def test_matching_partial_settlement_uses_immutable_scope_not_mutable_progress(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            def fail_command(command, **kwargs):
                if '--add-root' in command:
                    provider.run(command, **kwargs)
                    raise subprocess.CalledProcessError(17, command)
                return provider.run(command, **kwargs)
            with patch.object(subprocess, 'run', side_effect=fail_command), patch.object(
                    Path, 'unlink', side_effect=PermissionError('controlled partial cleanup refusal')):
                frame = qualification.acquire_compiler_service_source(acquire)
            self.assertEqual(json.loads(frame[12:])['settlement'], 'retained_unknown')
            partial = self.partial_args(acquire, frame)
            unrelated = acquire.owner_directory / 'unrelated'
            unrelated.write_text('must survive')
            qualification.write_private_json(acquire.owner_directory / 'package-source/acquisition.json', {
                'status': 'acquiring', 'roots': [{'path': str(unrelated), 'store_path': '/unknown'}]})
            settled = qualification.settle_compiler_service_attempt(partial)
            self.assertEqual(json.loads(settled.read_text())['status'], 'preboot-released')
            self.assertEqual(list((acquire.owner_directory / 'package-source/gc-roots').iterdir()), [])
            self.assertEqual(unrelated.read_text(), 'must survive')
            self.assertEqual(qualification.settle_compiler_service_attempt(partial), settled)

    def test_partial_settlement_rejects_crossed_retirement_and_issued_receipt(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            def fail_command(command, **kwargs):
                if '--add-root' in command:
                    provider.run(command, **kwargs)
                    raise subprocess.CalledProcessError(17, command)
                return provider.run(command, **kwargs)
            with patch.object(subprocess, 'run', side_effect=fail_command), patch.object(
                    Path, 'unlink', side_effect=PermissionError('controlled partial cleanup refusal')):
                frame = qualification.acquire_compiler_service_source(acquire)
            partial = self.partial_args(acquire, frame)
            complete = json.loads(partial.complete_retirement.read_text())
            qualification.write_private_json(partial.complete_retirement, {**complete, 'service_epoch': '09' * 32})
            with self.assertRaisesRegex(ValueError, 'matching native retirement'):
                qualification.settle_compiler_service_attempt(partial)
            self.assertTrue(any((acquire.owner_directory / 'package-source/gc-roots').iterdir()))
            qualification.write_private_json(partial.complete_retirement, complete)
            (acquire.owner_directory / 'package-source/receipt.json').write_text('ambiguous issued receipt')
            with self.assertRaisesRegex(ValueError, 'issued or ambiguous acquired receipt'):
                qualification.settle_compiler_service_attempt(partial)
            self.assertTrue(any((acquire.owner_directory / 'package-source/gc-roots').iterdir()))

    def test_retirement_other_epoch_refuses_before_root_removal(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            complete = json.loads(release.complete_retirement.read_text())
            complete['service_epoch'] = '04' * 32
            qualification.write_private_json(release.complete_retirement, complete)
            with self.assertRaisesRegex(ValueError, 'exact complete parent'):
                qualification.release_compiler_service_source(release)
            self.assertEqual(len(list((acquire.owner_directory / 'package-source/gc-roots').iterdir())), 2)

    def test_partial_release_resumes_only_its_exact_progress(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary), extra_package=True) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            original_unlink, count = Path.unlink, 0
            def unlink(path, *args, **kwargs):
                nonlocal count
                if path.parent.name == 'gc-roots':
                    count += 1
                    if count == 2:
                        raise PermissionError('controlled second root failure')
                return original_unlink(path, *args, **kwargs)
            with patch.object(Path, 'unlink', new=unlink), self.assertRaises(PermissionError):
                qualification.release_compiler_service_source(release)
            receipt = json.loads(release.receipt.read_text())
            guard = next(item for item in receipt['roots'] if item['store_path'] == receipt['provider_guard_store_path'])
            # Model GC between failed provider invocations: only a live guard
            # keeps the interpreter/import closure available to restart release.
            self.assertTrue(Path(guard['path']).is_symlink())
            collected = {item['store_path'] for item in receipt['roots'] if not Path(item['path']).exists()}
            self.assertTrue(collected)
            self.assertNotIn(guard['store_path'], collected)
            settled = qualification.release_compiler_service_source(release)
            result = json.loads(settled.read_text())
            self.assertEqual((result['status'], result['release_count']), ('package-settled-guard-held', 0))

    def test_resumed_absent_root_is_synced_before_release_is_published(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            qualification.acquire_compiler_service_source(acquire)
            release = self.retirement_args(acquire)
            original_sync, fail = qualification._sync_directory, True
            def sync(path):
                nonlocal fail
                if path.name == 'gc-roots' and fail:
                    fail = False
                    raise OSError('controlled directory fsync failure after unlink')
                original_sync(path)
            with patch.object(qualification, '_sync_directory', side_effect=sync), self.assertRaises(OSError):
                qualification.release_compiler_service_source(release)
            with patch.object(qualification, '_sync_directory', wraps=original_sync) as observed:
                settled = qualification.release_compiler_service_source(release)
            self.assertGreaterEqual(sum(call.args[0].name == 'gc-roots' for call in observed.call_args_list), 1)
            self.assertEqual(json.loads(settled.read_text())['status'], 'package-settled-guard-held')

    def test_declaration_refuses_noncanonical_top_level_objects(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaisesRegex(ValueError, 'canonical top-level Nix objects'):
                with self.declared_provider(root, retain_alias=True):
                    self.fail('noncanonical profile declaration succeeded')
            self.assertFalse(list(root.glob('service-*/package-source')))
            self.assertFalse((root / 'declaration/compiler-service-source.bin').exists())

    def test_declaration_refuses_transitive_noncanonical_closure_objects(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaisesRegex(ValueError, 'canonical top-level closure objects'):
                with self.declared_provider(root, closure_alias=True):
                    self.fail('transitive alias profile declaration succeeded')
            self.assertFalse(list(root.glob('service-*/package-source')))
            self.assertFalse((root / 'declaration/compiler-service-source.bin').exists())

    def test_generic_pin_owner_preserves_root_object_alias(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.declared_provider(root) as provider:
                alias = root / 'immutable-alias-fixture'
                tools = root / 'runtime-tools-fixture'
                # Mock only the external Nix route/collector boundary; the generic
                # pin owner must preserve the exact immediate source object.
                with patch.object(qualification, '_package_nix_roots', return_value=[tools, alias]):
                    closure, pins = qualification.pin_nix_closure(root / 'frozen', tools, [alias])
                self.assertEqual(set(closure['roots']), {str(tools), str(alias)})
                self.assertTrue(any(Path(item['path']).readlink() == alias for item in pins))

    def test_changed_profile_refuses_before_service_side_effects(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            (provider.output / 'compiler-package-profile-v1').write_bytes(b'changed')
            outcome = json.loads(qualification.acquire_compiler_service_source(acquire)[12:])
            self.assertIn('input changed: profile_path', outcome['primary'])
            self.assertEqual(outcome['settlement'], 'no_roots_issued')
            self.assertFalse((acquire.owner_directory / 'package-source').exists())

    def test_profile_reader_rejects_counts_duplicates_trailing_and_budget(self):
        body = self.profile_body(Path('/nix/store/example/lib'))
        unit = qualification._package_frame('base-actual-unit') + qualification._package_frame('actual-abi') + struct.pack('<I', 0) * 4
        duplicate = body[:-len(unit) - 4] + struct.pack('<I', 2) + unit * 2
        self.assertEqual(qualification.package_profile_facts(body)['units'][0]['unit_id'], 'base-actual-unit')
        for invalid in (body[:-1], body + b'extra', duplicate, b'TPGHC002' + struct.pack('<I', 0xffffffff),
                        b'x' * (qualification.PACKAGE_PROFILE_LIMIT + 1)):
            with self.subTest(length=len(invalid)), self.assertRaises(ValueError):
                qualification.package_profile_facts(invalid)

    def test_profile_capture_refuses_ambient_native_loader_overrides(self):
        for name in ('LD_LIBRARY_PATH', 'LD_PRELOAD', 'LD_AUDIT'):
            with patch.dict(os.environ, {name: '/mutable'}, clear=True), self.assertRaisesRegex(ValueError, name):
                qualification._package_environment(Path('/nix/store/example/lib'))

    def test_preassembly_scope_is_explicit_and_files_cannot_upgrade_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shared = root / 'share/exomonad'
            shared.mkdir(parents=True)
            (shared / 'ghc-libdir.txt').write_text('/nix/store/example/lib\n')
            qualification.write_json(shared / 'native-build-contract.json', {'stdlib_mode': 'source-backed', 'offline_compilers': {}})
            with patch.object(qualification, 'offline_compilers', return_value={}):
                with self.assertRaises(FileNotFoundError):
                    qualification._native_environment(root, tools=root, package_scope=qualification.CompilerPackageScope.ROOTED_SERVICE)
                service = shared / 'compiler-service'
                service.mkdir()
                (service / 'compiler-service-source.bin').write_bytes(b'opaque configuration fixture')
                (service / 'compiler-service-source.sha256').write_text(qualification.sha256(service / 'compiler-service-source.bin') + '\n')
                observed = qualification._native_environment(root, tools=root, package_scope=qualification.CompilerPackageScope.OBSERVATION_ONLY)
                self.assertNotIn('TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG', observed)
                rooted = qualification._native_environment(root, tools=root, package_scope=qualification.CompilerPackageScope.ROOTED_SERVICE)
                self.assertIn('TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256', rooted)
                self.assertNotIn('LD_LIBRARY_PATH', rooted)

    def test_immutable_alias_owners_survive_and_mutable_hops_with_dotdot_refuse(self):
        a, b = Path('/nix/store/source'), Path('/nix/store/target')
        aliases = {a: str(b), b / 'settings': str(b / 'actual-settings')}
        def info(path):
            return SimpleNamespace(st_mode=stat.S_IFLNK if path in aliases else stat.S_IFDIR)
        with patch.object(Path, 'lstat', new=info), patch.object(os, 'readlink', side_effect=lambda path: aliases[path]):
            self.assertEqual(qualification._package_nix_roots(a / 'settings'), [a, b])
            aliases[a] = str(b / 'link/../settings')
            aliases[b / 'link'] = '/tmp/mutable/subdir'
            with self.assertRaisesRegex(ValueError, 'mutable'):
                qualification._package_nix_roots(a / 'settings')

    def test_path_resolution_refuses_whole_store_and_file_before_dotdot(self):
        root = Path('/nix/store/origin')
        def info(path):
            return SimpleNamespace(st_mode=stat.S_IFREG if path == root / 'file' else stat.S_IFDIR)
        with patch.object(Path, 'lstat', new=info):
            with self.assertRaisesRegex(ValueError, 'whole Nix store'):
                qualification._package_nix_roots(root / '..')
            with self.assertRaisesRegex(ValueError, 'non-directory'):
                qualification._package_nix_roots(root / 'file/../settings')



class OwnedServiceReportTests(unittest.TestCase):
    def report(self, owner):
        def observation(status, code=None):
            return {'status': status, 'exit_code': code, 'success': code == 0 if code is not None else None,
                    'signal': None, 'failure': None}
        return {'schema': 2, 'kind': 'owned-compiler-service', 'owner_directory': str(owner),
                'operation': '01' * 32, 'daemon_epoch': '02' * 32, 'daemon_pid': 42,
                'producer': '03' * 32, 'endpoint': '04' * 32, 'socket_path': str(owner / 'socket'),
                'action': observation('exited', 0), 'acquisition': {'status': 'not_configured'},
                'daemon_reap': observation('reaped', 0), 'service_terminal': {
                    'epoch': [2] * 32, 'workers_retired': True, 'socket_retired': True, 'failures': []},
                'source_settlement': observation('not_configured'), 'artifact_retention': observation('removed'),
                'settlement_failures': [], 'publication_failures': [], 'complete': True}

    def test_schema2_cleanup_and_workload_are_independent(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            report = self.report(owner)
            report['action'].update(exit_code=19, success=False)
            report['daemon_reap'].update(exit_code=1, success=False)
            report['service_terminal']['failures'] = ['startup action refused']
            qualification.write_private_json(owner / 'owned-service.json', report)
            result = qualification.catalog_compiler_settlement(owner, 19)
            self.assertEqual(result['status'], 'confirmed')
            self.assertEqual(result['producer_exit_code'], 19)
            self.assertTrue(result['invocation_result_consistent'])

    def test_operation_bytes_follow_native_codec_without_reserved_zero(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            report = self.report(owner)
            report['operation'] = '00' * 32
            self.assertEqual(qualification.validate_owned_service_report(report, owner), report)
            for invalid in ('0' * 63, 'g' * 64, [], None):
                report['operation'] = invalid
                with self.subTest(operation=invalid), self.assertRaises(ValueError):
                    qualification.validate_owned_service_report(report, owner)

    def test_report_endpoint_rejects_mistaken_concatenated_identity(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            report = self.report(owner)
            for invalid in ('04' * 96, '0' * 63, 'g' * 64):
                report['endpoint'] = invalid
                with self.subTest(endpoint=invalid), self.assertRaises(ValueError):
                    qualification.validate_owned_service_report(report, owner)

    def test_schema1_pair_cannot_qualify_new_invocation(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            qualification.write_json(owner / 'lifecycle.json', {'schema': 1, 'exit_code': 0, 'cleanup_confirmed': True})
            qualification.write_json(owner / 'owned-compiler-outcome.json', {'schema': 1, 'cleanup': {'status': 'confirmed'}})
            self.assertEqual(qualification.catalog_compiler_settlement(owner, 0)['status'], 'unconfirmed')
            old = self.report(owner)
            old['schema'] = 1
            qualification.write_json(owner / 'owned-service.json', old)
            self.assertEqual(qualification.catalog_compiler_settlement(owner, 0)['status'], 'unconfirmed')

    def test_report_reader_refuses_symlinked_report_and_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            actual = owner / 'report.json'
            qualification.write_private_json(actual, self.report(owner))
            (owner / 'owned-service.json').symlink_to(actual)
            with self.assertRaises((ValueError, OSError)):
                qualification.read_owned_service_report(owner)
            other = owner / 'alias'
            other.symlink_to(owner, target_is_directory=True)
            with self.assertRaises(ValueError):
                qualification.read_owned_service_report(other)

    def test_crossed_or_incomplete_observation_cannot_claim_completion(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            mutations = [lambda r: r.update(owner_directory=str(owner / 'other')),
                         lambda r: r['service_terminal'].update(epoch=[9] * 32),
                         lambda r: r['service_terminal'].update(workers_retired=False),
                         lambda r: r['daemon_reap'].update(status='unconfirmed'),
                         lambda r: r['publication_failures'].append('publication failed'),
                         lambda r: r['action'].update(status='settled'),
                         lambda r: r['source_settlement'].update(status='settled'),
                         lambda r: r['acquisition'].update(status=[]),
                         lambda r: r.update(acquisition={'status': 'unknown', 'attempt': None, 'failure': 'provider truncated'})]
            for mutate in mutations:
                report = self.report(owner)
                mutate(report)
                with self.subTest(report=report), self.assertRaises(ValueError):
                    qualification.validate_owned_service_report(report, owner)

    def test_acquired_publication_failure_is_preserved_without_confirmation(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            report = self.report(owner)
            def reference(path):
                return {'path': str(path), 'sha256': [3] * 32}
            report['acquisition'] = {'status': 'acquired', 'attempt': reference(owner / 'compiler-service-source.attempt.json'),
                'receipt': reference(owner / 'package-source/receipt.json'),
                'profile': reference(Path('/nix/store/' + 'a' * 32 + '-profile')), 'publication': ['receipt fsync failed']}
            report['source_settlement']['status'] = 'settled'
            with self.assertRaises(ValueError):
                qualification.validate_owned_service_report(report, owner)
            report['complete'] = False
            self.assertEqual(qualification.validate_owned_service_report(report, owner), report)


if __name__ == '__main__':
    unittest.main()
