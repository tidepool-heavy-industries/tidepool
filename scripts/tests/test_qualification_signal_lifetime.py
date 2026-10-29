"""Public cancellation of retained legacy qualification-owner receipts."""
import importlib.util
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / "build/package/qualification.py"
SPEC = importlib.util.spec_from_file_location("legacy_qualification_cancel", SCRIPT)
owner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(owner)


class QualificationCancellationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.receipt = Path(temporary.name) / "run-owner.json"
        self.process = subprocess.Popen(
            [sys.executable, "-u", "-c",
             "import signal; print('ready', flush=True); signal.pause()"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.settle_child)
        self.assertEqual(self.process.stdout.readline().strip(), "ready")
        self.record = {"schema": 1, "status": "running", "owner": {
            "pid": self.process.pid,
            "start_identity": owner.process_start_identity(self.process.pid)}}
        owner.write_private_json(self.receipt, self.record)

    def settle_child(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.communicate(timeout=5)

    def cancel(self):
        return subprocess.run([sys.executable, str(SCRIPT), "cancel", str(self.receipt)],
                              capture_output=True, text=True, timeout=5, check=False)

    def test_live_private_receipt_signals_exact_owner(self):
        result = self.cancel()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "signal_sent")
        self.assertEqual(self.process.wait(timeout=5), -signal.SIGTERM)

    def test_terminal_receipt_refuses_to_signal_live_owner(self):
        self.record["status"] = "completed"
        owner.write_private_json(self.receipt, self.record)
        result = self.cancel()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "qualification_not_running")
        self.assertIsNone(self.process.poll())

    def test_changed_start_identity_refuses_to_signal_live_owner(self):
        self.record["owner"]["start_identity"]["start_time_ticks"] += 1
        owner.write_private_json(self.receipt, self.record)
        result = self.cancel()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(result.stderr)["kind"], "runtime-input-error")
        self.assertEqual(result.stdout, "")
        self.assertIsNone(self.process.poll())

    def test_public_receipt_refuses_to_signal_live_owner(self):
        self.receipt.chmod(0o644)
        result = self.cancel()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(result.stderr)["kind"], "runtime-input-error")
        self.assertEqual(result.stdout, "")
        self.assertIsNone(self.process.poll())

    def test_removed_run_command_is_rejected_by_public_parser(self):
        result = subprocess.run([sys.executable, str(SCRIPT), "run"], capture_output=True,
                                text=True, timeout=5, check=False)
        self.assertEqual(result.returncode, 2)
        self.assertIn("invalid choice", result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertIsNone(self.process.poll())


if __name__ == "__main__":
    unittest.main()
