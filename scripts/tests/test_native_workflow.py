"""Selection contracts for thin native frontends, without invoking Buck."""
import importlib.util
import contextlib
import io
import json
import os
import shutil
import subprocess
import tempfile
import sys
import types
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("native_workflow", Path(__file__).parents[1] / "native-workflow.py")
workflow = importlib.util.module_from_spec(spec)
spec.loader.exec_module(workflow)


def suite(kind, **attrs):
    return {"buck.type": "sh_test", "labels": [kind, "test_binary=:unit"], **attrs}


TARGETS = {
    "//pkg:lib": {"buck.type": "rust_library", "labels": ["tidepool_library"]},
    "//pkg:bin": {"buck.type": "rust_binary", "labels": ["tidepool_binary"]},
    "//pkg:helper": {"buck.type": "rust_binary", "labels": ["tidepool_helper"]},
    "//pkg:unit": {"buck.type": "rust_binary", "labels": ["tidepool_test_binary"]},
    "//pkg:pure": suite("tidepool_ordinary"),
    "//pkg:hosted": suite("tidepool_ordinary", test_rule_timeout_ms=12345),
    "//pkg:alias": suite("tidepool_alias"),
    "//pkg:measure": suite("tidepool_manual_measurement"),
    "//pkg:child": suite("tidepool_support_process"),
}


class NativeWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.calls = self.enterContext(patch.object(workflow.subprocess, "call", return_value=0))
        self.queries = self.enterContext(patch.object(workflow.subprocess, "run", return_value=types.SimpleNamespace(
            stdout=json.dumps({"root" + k: v for k, v in TARGETS.items()}))))
        self.enterContext(patch.object(workflow, "packages", return_value={"example": "//pkg:"}))

    def execute(self, *arguments):
        self.calls.reset_mock()
        self.assertEqual(workflow.main(arguments), 0)
        self.calls.assert_called_once()
        return self.calls.call_args.args[0]

    def test_check_only_requests_strict_products_and_is_preemptible(self):
        args = self.execute("check", "example")
        self.assertEqual(args[args.index("--preemptible"):],
                         ["--preemptible", "ondifferentstate", "//pkg:lib_check", "//pkg:bin_check"])
        self.assertEqual(self.queries.call_args.args[0][-1], "set(//pkg:)")
        self.assertEqual(self.execute("check", "//pkg:unit")[-1], "//pkg:unit_check")
        self.assertEqual(self.execute("check")[-2:], ["//pkg:lib_check", "//pkg:bin_check"])

    def test_build_and_link_tests_are_independent(self):
        self.assertEqual(self.execute("build", "example")[-2:], ["//pkg:lib[static_pic]", "//pkg:bin"])
        self.assertEqual(self.execute("build", "//pkg:lib")[-1], "//pkg:lib[static_pic]")
        self.assertEqual(self.execute("build", "//pkg:bin", "--out", "path")[-3:],
                         ["--out", "path", "//pkg:bin"])
        self.assertEqual(self.execute("build", "-j", "4", "//pkg:bin")[-3:],
                         ["-j", "4", "//pkg:bin"])
        for arguments in (["--show-output", "//pkg:lib"], ["//pkg:lib", "--show-output"]):
            self.assertEqual(self.execute("build", *arguments)[-2:], ["--show-output", "//pkg:lib[static_pic]"])
        self.assertEqual(self.execute("build", "example", "--show-output")[-3:],
                         ["--show-output", "//pkg:lib[static_pic]", "//pkg:bin"])
        self.assertEqual(self.execute("build", "//pkg:lib[check]")[-1], "//pkg:lib[check]")
        for selector in ("example", "//pkg:unit", "//pkg:pure", "//pkg:alias"):
            args = self.execute("compile-tests", selector)
            self.assertEqual(args[-1], "//pkg:unit")
            self.assertNotIn("--preemptible", args)
        self.assertEqual(self.execute("lint", "example")[-4:],
                         ["//pkg:lib_lint", "//pkg:bin_lint", "//pkg:helper_lint", "//pkg:unit_lint"])

    def test_bad_or_empty_selections_refuse_before_execution(self):
        for args in (("check", "absent"), ("check", "//pkg:bad) + set(//pkg:lib"),
                     ("compile-tests", "//pkg:lib"), ("tests", "//pkg:absent"),
                     ("test", "//pkg:bin"), ("test", "//pkg:child"),
                     ("test", "example", "--exact", "case")):
            with self.subTest(args=args), self.assertRaises(ValueError):
                workflow.main(args)
        self.calls.assert_not_called()

    def test_package_lists_aliases_and_manual_suites_but_runs_only_ordinary(self):
        with contextlib.redirect_stdout(io.StringIO()) as listing:
            self.assertEqual(workflow.main(["tests", "example"]), 0)
        self.calls.assert_not_called()
        self.assertIn("//pkg:measure manual_measurement", listing.getvalue())
        self.assertIn("//pkg:alias alias", listing.getvalue())
        args = self.execute("test", "example")
        self.assertEqual(args[args.index("--print-passing-details") + 1:],
                         ["//pkg:pure", "//pkg:hosted", "--", "--timeout", "13"])
        self.assertEqual(self.execute("test", "//pkg:measure")[-1], "//pkg:measure")

    def test_quick_links_the_derive_crate_and_executes_all_other_units(self):
        suites = {label: suite("tidepool_ordinary") for label in workflow.QUICK}
        with patch.object(workflow, "query", return_value=suites):
            self.assertEqual(workflow.main(["quick"]), 0)
        build, tests = (call.args[0] for call in self.calls.call_args_list)
        self.assertEqual(build[-1], "//tidepool/bridge-derive:tidepool_bridge_derive[static_pic]")
        self.assertEqual(tests[-len(suites):], list(suites))

    def test_named_selection_and_executor_deadline_are_forwarded_in_order(self):
        flags = ["--exact", "one", "--exact", "two", "--expected-count", "2", "--jobs", "1"]
        args = self.execute("--profile", "debug", "test", "root//pkg:hosted", *flags)
        self.assertIn("tidepool.profile=debug", self.queries.call_args.args[0])
        self.assertIn("tidepool.profile=debug", args)
        self.assertEqual(args[args.index("//pkg:hosted"):],
                         ["//pkg:hosted", "--", "--timeout", "13", "--test-arg", *flags])
        self.assertEqual(self.execute("tests", "//pkg:pure")[-3:], ["--", "--test-arg", "--list"])

    def test_cannot_claim_a_pass_by_listing_or_overriding_target_policy(self):
        for flag in ("--list", "--list-tests", "--resource-env=X", "--declared-count=1",
                     "--help", "-h", "-hh", "-hfoo", "-ll", "--execution-contract", "--execution-family", "--declared-exact"):
            with self.subTest(flag=flag), self.assertRaises(ValueError):
                workflow.main(["test", "//pkg:alias", flag])
        self.calls.assert_not_called()

    def test_cabal_freshness_gate_comes_before_discovery_and_testing(self):
        target = "//bridge/haskell:suite"
        self.calls.return_value = 4
        self.assertEqual(workflow.main(["test", target, "--pattern", "selected"]), 4)
        self.queries.assert_not_called()
        self.calls.return_value = 0
        with patch.object(workflow, "query", return_value={target: suite("haskell_component_suite")}):
            self.assertEqual(workflow.main(["tests", target]), 0)
            self.assertEqual(self.calls.call_args.args[0][-2:], ["--test-arg", "--list-tests"])

    def test_fresh_corpus_budget_does_not_leak_to_other_targets(self):
        fresh = "//bridge/haskell:corpus_suite_test"
        workflow.execute_tests({fresh: {"test_rule_timeout_ms": 10001}, "//pkg:other": {}}, "debug")
        first, second = (call.args[0] for call in self.calls.call_args_list)
        self.assertEqual(first[-4:], [fresh, "--", "--timeout", "11"])
        self.assertEqual(second[-1], "//pkg:other")
        self.assertNotIn("--timeout", second)
        for value in (None, 0, -1, 1.2, True):
            with self.subTest(value=value), self.assertRaises(ValueError):
                workflow.execute_tests({fresh: {"test_rule_timeout_ms": value}}, "debug")

    def test_preserve_failure_without_launching_remaining_verification(self):
        with patch.object(workflow, "check_haskell_projection", return_value=0):
            self.calls.return_value = 5
            self.assertEqual(workflow.main(["verify"]), 5)
            self.assertEqual(self.calls.call_args.args[0][-1], "//bridge/protocol:snapshots_check")
            self.queries.assert_not_called()


class UnittestAdapterTests(unittest.TestCase):
    def test_standard_unittest_adapter_executes_control_and_refuses_zero(self):
        adapter_spec = importlib.util.spec_from_file_location("native_unittest", Path(__file__).parents[1] / "unittest-main.py")
        adapter = importlib.util.module_from_spec(adapter_spec)
        adapter_spec.loader.exec_module(adapter)
        control = types.ModuleType("native_control")
        empty = types.ModuleType("native_empty")
        executed = []
        class Control(unittest.TestCase):
            def test_control(self):
                executed.append("control")
        control.Control = Control
        with patch.dict(os.environ, TIDEPOOL_SCRIPT_TEST_ROOT=str(Path(__file__).parents[2])), patch.dict(sys.modules, native_control=control, native_empty=empty), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(adapter.main(["native_control"]), 0)
            self.assertEqual(executed, ["control"])
            with self.assertRaises(ValueError):
                adapter.main(["native_empty"])

    def test_standard_unittest_imports_declared_package_from_resource_root(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "scripts/tests").mkdir(parents=True)
            shutil.copyfile(Path(__file__).parents[1] / "unittest-main.py", root / "scripts/unittest-main.py")
            (root / "scripts/tests/import_control.py").write_text(
                "import unittest\nfrom pathlib import Path\nclass DeclaredControl(unittest.TestCase):\n"
                "    def test_declared_control(self):\n        Path('executed').write_text('declared-control')\n")
            environment = dict(os.environ, TIDEPOOL_SCRIPT_TEST_ROOT=str(root), PYTHONPATH="")
            result = subprocess.run([sys.executable, str(root / "scripts/unittest-main.py"),
                                     "scripts.tests.import_control"], cwd=root,
                                    env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Ran 1 test", result.stderr)
            self.assertEqual((root / "executed").read_text(), "declared-control")
            environment.pop("TIDEPOOL_SCRIPT_TEST_ROOT")
            refused = subprocess.run([sys.executable, str(root / "scripts/unittest-main.py"),
                                      "scripts.tests.import_control"], cwd=root,
                                     env=environment, capture_output=True, text=True)
            self.assertEqual(refused.returncode, 2, refused.stderr)
            self.assertIn("declare TIDEPOOL_SCRIPT_TEST_ROOT", refused.stderr)
