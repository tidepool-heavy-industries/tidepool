"""Native check diagnostic contracts, without a compiler invocation."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("native_checks", Path(__file__).parents[2] / "build/rust/checks.py")
checks = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checks)


class NativeCheckDiagnostics(unittest.TestCase):
    def test_metadata_with_an_error_or_fatal_diagnostic_cannot_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            metadata, diagnostic, proof = root / "lib.rmeta", root / "diag.json", root / "proof.json"
            metadata.write_bytes(b"metadata")
            for item in ({"level": "error", "message": "mismatch", "rendered": "E0308: mismatch"},
                         {"message": {"level": "fatal", "message": "mismatch", "rendered": None}}):
                diagnostic.write_text(json.dumps(item))
                with self.subTest(item=item), contextlib.redirect_stdout(io.StringIO()) as report:
                    with self.assertRaises(SystemExit) as error:
                        checks.main(["--metadata", str(metadata), "--diagnostic", "//pkg:lib", str(diagnostic),
                                     "--output", str(proof)])
                    self.assertEqual(error.exception.code, 1)
                    self.assertIn("mismatch", report.getvalue())
                    self.assertFalse(proof.exists())

    def test_metadata_requires_a_file_but_permits_empty_binary_metadata_and_warnings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            metadata, diagnostic, proof = root / "bin.rmeta", root / "diag.json", root / "proof.json"
            diagnostic.write_text(json.dumps({"level": "warning", "message": "unused"}))
            args = ["--metadata", str(metadata), "--diagnostic", "//pkg:bin", str(diagnostic),
                    "--output", str(proof)]
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                checks.main(args)
            self.assertFalse(proof.exists())
            metadata.touch()
            checks.main(args)
            self.assertIn("//pkg:bin", json.loads(proof.read_text())["targets"])

    def test_malformed_diagnostic_shapes_fail_even_when_warnings_are_allowed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "diag.json"
            for item in (None, {}, {"level": "warning"}, {"level": "unknown", "message": "oops"},
                         {"level": "error", "message": {"level": "note", "message": "ok"}},
                         {"message": {"level": "note", "message": 1}}, {"level": "help", "message": "x", "rendered": []}):
                path.write_text(json.dumps(item))
                with self.subTest(item=item), self.assertRaises(ValueError):
                    checks.check_diagnostics("//pkg:consumer", path, deny_warnings=False)

    def test_nested_warning_and_error_are_failures_but_notes_are_not(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "diagnostics.json"
            path.write_text("\n".join(json.dumps({"message": {"level": level, "message": level, "rendered": level}})
                for level in ("note", "warning", "error")))
            self.assertEqual(checks.check_diagnostics("//pkg:consumer", path), ["//pkg:consumer: warning", "//pkg:consumer: error"])

    def test_top_level_fatal_and_malformed_diagnostics_cannot_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "diagnostics.json"
            path.write_text(json.dumps({"level": "fatal", "message": "compile refused"}))
            self.assertEqual(checks.check_diagnostics("//pkg:consumer", path), ["//pkg:consumer: compile refused"])
            path.write_text("not diagnostic JSON")
            with self.assertRaises(json.JSONDecodeError):
                checks.check_diagnostics("//pkg:consumer", path)


if __name__ == "__main__":
    unittest.main()
