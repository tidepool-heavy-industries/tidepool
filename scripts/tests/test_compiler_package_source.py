"""Compiler package-source authority and retirement controls."""
import importlib.util



import contextlib
import hashlib




import json

import os

from pathlib import Path


import stat

import struct

import tempfile

import subprocess




from types import SimpleNamespace

import unittest

from unittest.mock import patch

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
        fixed = '/nix/store/' + 'a' * 32 + '-compiler-package-profile-v2'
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
            return original_hash(output / 'compiler-package-profile-v2' if str(path) == fixed else path)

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
            profile = (provider.output / 'compiler-package-profile-v2').read_bytes()
            self.assertEqual(profile[:8], b'TPSPF002')
            self.assertEqual(profile[-4:], struct.pack('<I', 0))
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

    def test_failure_diagnostics_retain_exact_large_argv_and_complete_stderr_with_tail(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            outer = owner / 'package-provider.stderr'
            outer.write_bytes(b'outer provider stream')
            command = ['/nix/bin/nix-store', '--query', *['/nix/store/' + str(index) + '-' + 'x' * 100 for index in range(200)]]
            stderr = b'nix diagnostic' * 1000 + b'\xff\nfatal: final child diagnostic\n'
            failure = subprocess.CalledProcessError(23, command, stderr=stderr)
            primary, publication = qualification._retain_package_failure(SimpleNamespace(owner_directory=owner), failure)
            evidence = owner / 'package-provider.failure.json'
            diagnostic = json.loads(evidence.read_text())
            self.assertEqual(diagnostic['schema'], 2)
            self.assertEqual(diagnostic['argv'], command)
            self.assertEqual(diagnostic['returncode'], 23)
            captured = diagnostic['stderr']
            self.assertEqual(captured['capture'], 'bytes')
            self.assertEqual(captured['bytes'], len(stderr))
            self.assertEqual(captured['sha256'], hashlib.sha256(stderr).hexdigest())
            self.assertEqual(captured['tail'], stderr[-4096:].decode('utf-8', errors='replace'))
            self.assertEqual(captured['tail_bytes'], 4096)
            artifact = Path(captured['artifact']['path'])
            self.assertNotEqual(artifact, outer)
            self.assertEqual(artifact.read_bytes(), stderr)
            self.assertEqual(captured['artifact']['bytes'], len(stderr))
            self.assertEqual(captured['artifact']['sha256'], hashlib.sha256(stderr).hexdigest())
            self.assertEqual(outer.read_bytes(), b'outer provider stream')
            self.assertEqual(stat.S_IMODE(artifact.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(evidence.stat().st_mode), 0o600)
            self.assertIn('fatal: final child diagnostic', primary)
            self.assertIn('sha256=' + qualification.sha256(evidence), primary)
            self.assertFalse(publication)
            self.assertLess(len(primary), 17000)

    def test_failure_diagnostics_preserve_bytes_and_text_for_exit_and_timeout(self):
        for exception in (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            for stderr in (b'noise\xff\nfatal byte tail\n', 'noise\nfatal text tail: λ\n', b'', ''):
                with self.subTest(exception=exception.__name__, stderr=stderr), tempfile.TemporaryDirectory() as temporary:
                    owner = Path(temporary)
                    command = ['/declared/child', 'argument with spaces']
                    failure = (exception(19, command, stderr=stderr) if exception is subprocess.CalledProcessError
                               else exception(command, 0.25, stderr=stderr))
                    primary, publication = qualification._retain_package_failure(SimpleNamespace(owner_directory=owner), failure)
                    diagnostic = json.loads((owner / 'package-provider.failure.json').read_text())
                    captured = diagnostic['stderr']
                    expected = stderr.encode('utf-8') if isinstance(stderr, str) else stderr
                    self.assertEqual(Path(captured['artifact']['path']).read_bytes(), expected)
                    self.assertEqual(captured['bytes'], len(expected))
                    self.assertEqual(captured['sha256'], hashlib.sha256(expected).hexdigest())
                    self.assertEqual(captured['tail'], expected.decode('utf-8', errors='replace'))
                    self.assertEqual(captured['capture'], 'utf-8-text' if isinstance(stderr, str) else 'bytes')
                    self.assertEqual(diagnostic['argv'], command)
                    if exception is subprocess.TimeoutExpired:
                        self.assertEqual(diagnostic['timeout_seconds'], 0.25)
                        self.assertIn('timeout_seconds=0.25', primary)
                    else:
                        self.assertEqual(diagnostic['returncode'], 19)
                        self.assertIn('status=19', primary)
                    self.assertIn(captured['tail'], primary)
                    self.assertFalse(publication)

    def test_child_stderr_publication_failure_keeps_primary_and_report(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            artifact = owner / 'package-provider.child.stderr'
            artifact.write_bytes(b'earlier artifact')
            original_replace = qualification.os.replace
            def fail_artifact(source, target):
                if target == artifact:
                    raise OSError('artifact disk failure')
                return original_replace(source, target)
            failure = subprocess.CalledProcessError(23, ['/declared/child'], stderr=b'primary fatal tail')
            failure.package_cleanup = ['separate cleanup failure']
            failure.package_publication = ['separate progress publication failure']
            with patch.object(qualification.os, 'replace', side_effect=fail_artifact):
                primary, publication = qualification._retain_package_failure(SimpleNamespace(owner_directory=owner), failure)
            self.assertIn('status=23', primary)
            self.assertIn('primary fatal tail', primary)
            self.assertNotIn('disk failure', primary)
            self.assertEqual(publication, ['child stderr publication: OSError: artifact disk failure'])
            diagnostic = json.loads((owner / 'package-provider.failure.json').read_text())
            self.assertEqual(diagnostic['cleanup'], ['separate cleanup failure'])
            self.assertEqual(diagnostic['publication'], ['separate progress publication failure', *publication])
            self.assertNotIn('artifact', diagnostic['stderr'])
            self.assertEqual(diagnostic['stderr']['tail'], 'primary fatal tail')
            self.assertEqual(artifact.read_bytes(), b'earlier artifact')
            self.assertEqual(list(owner.glob('.*')), [])

    def test_report_publication_failure_keeps_primary_and_retained_child_stderr(self):
        with tempfile.TemporaryDirectory() as temporary:
            owner = Path(temporary)
            failure = subprocess.TimeoutExpired(['/declared/child'], 0.25, stderr=b'primary fatal tail')
            with patch.object(qualification, 'write_private_json', side_effect=OSError('report disk failure')):
                primary, publication = qualification._retain_package_failure(SimpleNamespace(owner_directory=owner), failure)
            self.assertEqual(primary, qualification._package_failure(failure))
            self.assertEqual(publication, ['failure report publication: OSError: report disk failure'])
            self.assertEqual((owner / 'package-provider.child.stderr').read_bytes(), failure.stderr)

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
                    closure, pins = qualification.pin_nix_closure(root / 'frozen', tools, [alias], root)
                self.assertEqual(set(closure['roots']), {str(tools), str(alias)})
                self.assertTrue(any(Path(item['path']).readlink() == alias for item in pins))

    def test_runtime_pin_uses_owned_child_after_publishing_its_exact_plan(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            root = Path(temporary) / 'runtime'
            tools = Path(provider.record['runtime_tools'])
            original = qualification._package_subprocess
            observed = []
            def owned(command, **options):
                if '--add-root' in command:
                    plan = json.loads((root / 'share/exomonad/closure-retention.json').read_text())
                    target = command[command.index('--add-root') + 1]
                    self.assertEqual(plan['status'], 'acquiring')
                    self.assertIn(target, [item['path'] for item in plan['roots']])
                    observed.append(target)
                return original(command, **options)
            with patch.object(qualification, '_package_subprocess', side_effect=owned):
                _, pins = qualification.pin_nix_closure(root, tools, [tools], root)
            self.assertEqual(observed, [item['path'] for item in pins])
            self.assertTrue(observed)
            plan = json.loads((root / 'share/exomonad/closure-retention.json').read_text())
            self.assertEqual(plan['status'], 'retained')

    def test_interrupted_runtime_pin_retains_the_unsettled_plan(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            root = Path(temporary) / 'runtime'
            tools = Path(provider.record['runtime_tools'])
            with patch.object(qualification, '_package_subprocess', side_effect=InterruptedError('interrupted')):
                with self.assertRaises(InterruptedError):
                    qualification.pin_nix_closure(root, tools, [tools], root)
            plan = json.loads((root / 'share/exomonad/closure-retention.json').read_text())
            self.assertEqual(plan['status'], 'acquiring')
            self.assertTrue(all(item['status'] == 'planned' for item in plan['roots']))

    def test_changed_profile_refuses_before_service_side_effects(self):
        with tempfile.TemporaryDirectory() as temporary, self.declared_provider(Path(temporary)) as provider:
            acquire = provider.acquire_args()
            (provider.output / 'compiler-package-profile-v2').write_bytes(b'changed')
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

    def test_interface_routes_bind_unit_import_ordinal_and_every_alias_owner(self):
        with tempfile.TemporaryDirectory() as temp:
            store = Path(temp) / 'store'
            package, transit, target = (store / name for name in ('package', 'transit', 'target'))
            imports = package / 'interfaces'
            for directory in (imports, transit, target):
                directory.mkdir(parents=True)
            leaf = target / 'X.hi'
            leaf.write_bytes(b'opaque interface')
            (imports / 'Z.hi').write_bytes(b'other interface')
            (transit / 'alias').symlink_to('../target')
            (imports / 'A').symlink_to('../../transit/alias')
            (imports / 'A.hi').symlink_to('A/X.hi')
            # An unretained intermediary and a mutable intermediary can both
            # return to the very same retained file.
            omitted = store / 'omitted'
            omitted.mkdir()
            for via in [omitted / 'X.hi', Path(temp) / 'X.hi']:
                via.symlink_to(leaf)
                (imports / (via.parent.name + '.hi')).symlink_to(via)
            (imports / 'Back').symlink_to('.')
            (imports / 'Loop.hi').symlink_to('Loop.hi')
            (imports / 'Missing.hi').symlink_to('absent.hi')
            (imports / 'Slash.hi').symlink_to(str(leaf) + '/.')
            (imports / 'Other.dyn_hi').symlink_to(leaf)
            (imports / '.hi').symlink_to(leaf)
            (imports / 'Bad\\Name.hi').symlink_to(leaf)
            os.mkfifo(imports / 'Pipe.hi')
            facts = {'units': [
                {'unit_id': 'a', 'import_dirs': [str(imports / '../interfaces'), str(target)]},
                {'unit_id': 'b', 'import_dirs': [str(imports)]}]}
            objects = sorted(map(str, [package, transit, target]))
            with patch.object(qualification, '_NIX_STORE', store):
                wrapper = qualification._package_profile_wrapper(b'facts', facts, objects)
                # A cached prefix in another qualification cannot authorize a
                # route whose intermediate owner has since been left out.
                self.assertEqual(list(qualification._package_interface_suffixes(imports, {package, target})),
                                 ['Z.hi'])
            reader = qualification._PackageProfileReader(wrapper)
            self.assertEqual((reader.take(8), reader.text()), (b'TPSPF002', 'facts'))
            self.assertEqual([reader.text() for _ in range(reader.count(5))], objects)
            rows = [(reader.text(), struct.unpack('<I', reader.take(4))[0], reader.text())
                    for _ in range(reader.count(14))]
            reader.finish()
            self.assertEqual(rows, [
                ('a', 0, 'A.hi'), ('a', 0, 'A/X.hi'), ('a', 0, 'Z.hi'), ('a', 1, 'X.hi'),
                ('b', 0, 'A.hi'), ('b', 0, 'A/X.hi'), ('b', 0, 'Z.hi')])

    def test_interface_routes_reject_duplicate_unit_path_across_distinct_ordinals(self):
        with tempfile.TemporaryDirectory() as temp:
            store = Path(temp)
            package = store / 'package'
            child = package / 'Nested'
            child.mkdir(parents=True)
            (child / 'Leaf.hi').write_bytes(b'interface')
            with patch.object(qualification, '_NIX_STORE', store):
                for other in (package, child):
                    facts = {'units': [{'unit_id': 'unit', 'import_dirs': [str(package), str(other)]}]}
                    with self.subTest(other=other), self.assertRaisesRegex(ValueError, 'duplicate package route for unit'):
                        qualification._package_profile_wrapper(b'facts', facts, [str(package)])

    def test_interface_route_link_limit_includes_the_import_prefix(self):
        with tempfile.TemporaryDirectory() as temp:
            store = Path(temp)
            package = store / 'package'
            imports = package / 'imports'
            imports.mkdir(parents=True)
            (package / 'start').symlink_to('imports')
            (package / '0').write_bytes(b'interface')
            for index in range(1, 40):
                (package / str(index)).symlink_to(str(index - 1))
            (imports / 'Forty.hi').symlink_to('../38')
            (imports / 'FortyOne.hi').symlink_to('../39')
            with patch.object(qualification, '_NIX_STORE', store):
                routes = qualification._package_interface_suffixes(package / 'start', {package})
                self.assertEqual(list(routes), ['Forty.hi'])

    def test_profile_budget_stops_route_collection_before_sorting(self):
        facts = {'units': [{'unit_id': 'unit', 'import_dirs': ['/test']}]}
        def suffixes(*_):
            yield 'A.hi'
            self.fail('read another route after exhausting the profile budget')
        with patch.object(qualification, 'PACKAGE_PROFILE_LIMIT', 44), \
                patch.object(qualification, '_package_interface_suffixes', side_effect=suffixes):
            with self.assertRaisesRegex(ValueError, 'at least 45 bytes; bound 44'):
                qualification._package_profile_wrapper(b'facts', facts, [])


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
            result = qualification.read_owned_service_report(owner)
            self.assertTrue(result['complete'])
            self.assertEqual(result['action']['exit_code'], 19)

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
            with self.assertRaises((OSError, ValueError)):
                qualification.read_owned_service_report(owner)
            old = self.report(owner)
            old['schema'] = 1
            qualification.write_json(owner / 'owned-service.json', old)
            with self.assertRaises((OSError, ValueError)):
                qualification.read_owned_service_report(owner)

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
