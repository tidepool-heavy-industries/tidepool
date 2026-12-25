"""Process regressions for thin native operator command orchestration."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[2]


class NativeOperatorFrontends(unittest.TestCase):


    def test_main_acceptance_preserves_failure_and_attempts_all_native_owners(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            frontend = root / 'bridge/haskell/test-check/run-main-acceptance.sh'
            frontend.parent.mkdir(parents=True)
            shutil.copyfile(REPO / frontend.relative_to(root), frontend)
            (root / 'scripts').mkdir()
            buck = root / 'scripts/buck2-run.sh'
            buck.write_text("""#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$RECORD"
[[ "$*" != *facade_prepared_recipe_contract_test* ]] || exit 7
""")
            output = root / 'evidence'
            record = root / 'commands'
            env = os.environ | {'RECORD': str(record)}
            result = subprocess.run(['bash', str(frontend), str(output)],
                                    env=env, text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            commands = record.read_text().splitlines()
            self.assertEqual(len(commands), 6)
            self.assertTrue(all(command.startswith('run --local-only -c remote.enabled=false //')
                                for command in commands))
            self.assertEqual((output / 'facade_prepared_recipe_contract_test.log.status').read_text(), '7\n')
            self.assertEqual((output / 'browser_scenario_contract.log.status').read_text(), '0\n')
            repeated = subprocess.run(['bash', str(frontend), str(output)],
                                      env=env, text=True, capture_output=True, timeout=10)
            self.assertEqual(repeated.returncode, 2)
            self.assertEqual(len(record.read_text().splitlines()), 6)

    def test_delegated_resources_keeps_caller_evidence_path_when_buck_changes_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            frontend = root / 'repo/exomonad/scripts/test-command-resources-delegated.sh'
            frontend.parent.mkdir(parents=True)
            shutil.copyfile(REPO / 'exomonad/scripts/test-command-resources-delegated.sh', frontend)
            (root / 'repo/scripts').mkdir()
            buck = root / 'repo/scripts/buck2-run.sh'
            buck.write_text("""#!/usr/bin/env bash
cd "$(dirname "$0")/.."
for argument in "$@"; do
  case "$argument" in
    --compiler-mode|--delegated-service|--service-slice) exit 9 ;;
  esac
done
while [[ $# -gt 0 ]]; do
  if [[ "$1" == --output-dir ]]; then
    mkdir "$2"
    pwd > "$2/launch-directory"
    exit 0
  fi
  shift
done
exit 8
""")
            result = subprocess.run(['bash', str(frontend), 'evidence'], cwd=root,
                                    text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertTrue((root / 'evidence/launch-directory').is_file())
            self.assertFalse((root / 'repo/evidence').exists())

    def test_recipe_checks_use_local_owner_and_preserve_child_status(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            frontend = root / 'repo/exomonad/scripts/exomonad-check-recipes.sh'
            frontend.parent.mkdir(parents=True)
            shutil.copyfile(REPO / 'exomonad/scripts/exomonad-check-recipes.sh', frontend)
            buck = root / 'repo/scripts/buck2-run.sh'
            buck.parent.mkdir()
            buck.write_text('#!/usr/bin/env bash\nprintf \'%s\\n\' "$@" > "$RECORD"\nexit 9\n')
            record = root / 'argv'
            command = ['bash', str(frontend), str(root / 'workspace')]
            result = subprocess.run(command, env=os.environ | {'RECORD': str(record)},
                                    text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 9, result.stdout + result.stderr)
            self.assertEqual(record.read_text().splitlines(), [
                'run', '--local-only', '-c', 'remote.enabled=false', '-c', 'tidepool.profile=production',
                '//build/package:local_runtime',
                '--', 'check', '--workspace', str(root / 'workspace'), '--recipes'])
            record.unlink()
            rejected = subprocess.run(command + ['obsolete-descriptor'], text=True,
                                      capture_output=True, timeout=10)
            self.assertEqual(rejected.returncode, 2)
            self.assertFalse(record.exists())



if __name__ == '__main__':
    unittest.main()
