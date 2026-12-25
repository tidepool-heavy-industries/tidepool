"""Selection contracts for thin native frontends, without invoking Buck."""
import importlib.util
import contextlib
import copy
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

ROSTER = {"example": {"libraries": {"example": {"build": "//pkg:example", "test_build": "//pkg:unit", "test": "//pkg:unit_all"}},
                      "binaries": {}, "integration": {"scenario": {"test_build": "//pkg:scenario_binary", "test": "//pkg:scenario"}}}}


FRESH_CORPUS = "//bridge/haskell:corpus_suite_test"


def verify_query(command, **kwargs):
    if command[-1] == FRESH_CORPUS:
        return types.SimpleNamespace(stdout=json.dumps({"root" + FRESH_CORPUS: {"test_rule_timeout_ms": 42000}}))
    return types.SimpleNamespace(stdout="root//bridge/haskell:control\n")


class NativeWorkflowTests(unittest.TestCase):
    def metadata(self, packages):
        packages = copy.deepcopy(packages)
        families = {}
        for package in packages.values():
            for kind in workflow.TARGET_KINDS:
                for target in package[kind].values():
                    binary = target.get('test_build')
                    label = target.get('test')
                    if not isinstance(binary, str) or not isinstance(label, str):
                        continue
                    disposition = target.get('execution_disposition', 'ordinary')
                    requirement = {'compiler': 'none', 'isolation': 'process', 'resource_env': [],
                                   'env': {}, 'disposition': disposition, 'members': {'all': True}}
                    families[binary] = {'contract': {'schema': 1, 'binary': binary,
                        'families': {'default': requirement}},
                        'targets': {'default': {'target': label, 'disposition': disposition}}, 'aliases': {}}
        return {'schema': 1, 'packages': packages, 'execution_families': families, 'retired_aliases': {}}

    def mixed_metadata(self, *, integration=False):
        data = self.metadata(ROSTER)
        binary = '//pkg:scenario_binary' if integration else '//pkg:unit'
        family_specs = {
            'ordinary': ('ordinary', {'modules': ['suite'], 'exclude_modules': ['suite::live', 'suite::helpers']}),
            'live': ('manual_measurement', {'modules': ['suite::live']}),
            'helper': ('support_process', {'modules': ['suite::helpers']})}
        entry = {'contract': {'schema': 1, 'binary': binary, 'families': {}}, 'targets': {}, 'aliases': {}}
        for name, (disposition, members) in family_specs.items():
            entry['contract']['families'][name] = {'compiler': 'none', 'isolation': 'process',
                'resource_env': [], 'env': {}, 'disposition': disposition, 'members': members}
            entry['targets'][name] = {'target': '//pkg:' + ('scenario_' if integration else 'unit_') + name,
                                      'disposition': disposition}
        entry['aliases']['//pkg:selected_alias'] = {'family': 'ordinary', 'tests': ['suite::first', 'suite::second']}
        data['execution_families'][binary] = entry
        return data

    def test_haskell_projection_preflight_settles_before_test_launch(self):
        # Execute a real child for the preflight boundary. The real generator's
        # projection correctness belongs to its owning tests; this checks argv,
        # exit propagation, ordering and the absence of a later test launch.
        for label in ("//bridge/haskell:source_boot_product_reuse_test",
                      "root//bridge/haskell:source_boot_product_reuse_test"):
            for status in (0, 1, 37):
                with self.subTest(label=label, status=status), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    scripts = root / "scripts"
                    scripts.mkdir()
                    receipt = root / "preflight.txt"
                    (scripts / "buck2-haskell-components.py").write_text(
                        "import sys\nfrom pathlib import Path\n"
                        "assert sys.argv[1:] == ['--check']\n"
                        "Path('preflight.txt').write_text('settled')\n"
                        f"raise SystemExit({status})\n")
                    def launch(*args, **kwargs):
                        self.assertEqual(receipt.read_text(), "settled")
                        return 19
                    with patch.object(workflow, "ROOT", root), \
                         patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
                         patch.object(workflow, "buck", side_effect=launch) as buck:
                        result = workflow.main(["test-native", label, "--pattern", "one leaf"])
                    self.assertEqual(result, status if status else 19)
                    self.assertEqual(receipt.read_text(), "settled")
                    if status:
                        buck.assert_not_called()
                    else:
                        buck.assert_called_once_with("run", [label], ["--pattern", "one leaf"],
                                                     profile="fast-dev")

    def test_non_haskell_native_tests_do_not_bootstrap_haskell_metadata(self):
        for label in ("//pkg:unit_ordinary", "root//pkg:unit_ordinary", "//bridge/haskell_extra:case"):
            with self.subTest(label=label), \
                 patch.object(workflow, "roster", return_value=self.mixed_metadata()), \
                 patch.object(workflow.subprocess, "call", side_effect=AssertionError("unexpected metadata bootstrap")), \
                 patch.object(workflow, "buck", return_value=0) as buck:
                self.assertEqual(workflow.main(["test-native", label]), 0)
            buck.assert_called_once()

    def test_mixed_generic_raw_and_guard_execution_refuses_before_buck(self):
        data = self.mixed_metadata()
        commands = [['test-lib', 'example'], ['test-native', '//pkg:unit'],
                    ['test-native', 'root//pkg:unit'], ['test-native', '//pkg:unit_all']]
        for command in commands:
            with self.subTest(command=command), patch.object(workflow, 'roster', return_value=data), \
                 patch.object(workflow, 'buck') as buck, self.assertRaisesRegex(ValueError, 'just test-native //pkg:unit_ordinary'):
                workflow.main(command)
            buck.assert_not_called()
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck', return_value=0) as buck:
            self.assertEqual(workflow.main(['test-list', 'example', 'libraries']), 0)
        self.assertEqual(buck.call_args.args, ('run', ['//pkg:unit'], ['--list', '--format', 'terse']))

    def test_named_family_and_alias_apply_shared_filter_contract_before_buck(self):
        data = self.mixed_metadata()
        for label in ('//pkg:unit_ordinary', '//pkg:selected_alias'):
            arguments = ['--exact', 'suite::first', '--expected-count', '1']
            with self.subTest(label=label), patch.object(workflow, 'roster', return_value=data), \
                 patch.object(workflow, 'buck', return_value=0) as buck:
                self.assertEqual(workflow.main(['test-native', label, '--', *arguments]), 0)
            self.assertEqual(buck.call_args.args, ('run', [label], arguments))
        for label, name in (('//pkg:unit_ordinary', 'suite::live::case'),
                            ('//pkg:selected_alias', 'suite::unbuilt_but_not_alias')):
            with self.subTest(label=label), patch.object(workflow, 'roster', return_value=data), \
                 patch.object(workflow, 'buck') as buck, self.assertRaisesRegex(ValueError, 'outside selected family or alias'):
                workflow.main(['test-native', label, '--exact', name, '--expected-count', '1'])
            buck.assert_not_called()
        # Module membership is known before Buck; actual test existence is not.
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck', return_value=0) as buck:
            self.assertEqual(workflow.main(['test-native', '//pkg:unit_ordinary', '--exact',
                                           'suite::not_discovered_yet', '--expected-count', '1']), 0)
        buck.assert_called_once()

    def test_retained_workspace_admission_precedes_buck_and_is_family_owned(self):
        data = self.mixed_metadata()
        key = 'TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT'
        data['execution_families']['//pkg:unit']['contract']['families']['live']['resource_env'] = [key]
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for arguments in ([], ['--retained-workspace', 'relative'],
                              ['--retained-workspace', str(root / 'missing')]):
                with self.subTest(arguments=arguments), patch.object(workflow, 'roster', return_value=data), \
                     patch.object(workflow, 'buck') as buck, self.assertRaises((ValueError, OSError)):
                    workflow.main(['test-native', '//pkg:unit_live', *arguments])
                buck.assert_not_called()
            arguments = ['--retained-workspace', str(root)]
            with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck', return_value=0) as buck:
                self.assertEqual(workflow.main(['test-native', '//pkg:unit_live', *arguments]), 0)
            self.assertEqual(buck.call_args.args, ('run', ['//pkg:unit_live'], arguments))
            with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
                 self.assertRaisesRegex(ValueError, 'does not accept'):
                workflow.main(['test-native', '//pkg:unit_ordinary', *arguments])
            buck.assert_not_called()

    def test_known_native_family_validates_args_and_refuses_ownership_overrides(self):
        data = self.mixed_metadata()
        invalid = [(['--exact', 'suite::first', '--expected-count', '2'], ValueError),
                   (['--jobs', '0'], SystemExit), (['--compiler-mode', 'direct'], SystemExit),
                   (['--execution-contract', '/other.json'], ValueError),
                   (['--execution-family', 'live'], ValueError),
                   (['--resource-env', 'FORGED_INPUT'], ValueError),
                   (['--declared-exact', 'suite::first'], ValueError),
                   (['--declared-exact', 'suite::first', '--declared-count', '1'], ValueError),
                   (['--foreground-jobs', '2'], ValueError), (['--compiler-lanes', '2'], ValueError)]
        for arguments, error_type in invalid:
            with self.subTest(arguments=arguments), patch.object(workflow, 'roster', return_value=data), \
                 patch.object(workflow, 'buck') as buck, contextlib.redirect_stderr(io.StringIO()), self.assertRaises(error_type):
                workflow.main(['test-native', '//pkg:unit_ordinary', *arguments])
            buck.assert_not_called()

    def test_alias_counts_timeouts_and_label_collisions_refuse_before_buck(self):
        data = self.mixed_metadata()
        for arguments in (['--expected-count', '3'], ['--case-timeout', 'suite::other=10']):
            with self.subTest(arguments=arguments), patch.object(workflow, 'roster', return_value=data), \
                 patch.object(workflow, 'buck') as buck, self.assertRaises(ValueError):
                workflow.main(['test-native', '//pkg:selected_alias', *arguments])
            buck.assert_not_called()
        entry = data['execution_families']['//pkg:unit']
        entry['aliases']['//pkg:unit_ordinary'] = entry['aliases']['//pkg:selected_alias']
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
             self.assertRaisesRegex(ValueError, 'duplicate family or alias target'):
            workflow.main(['test-native', '//pkg:unit_ordinary'])
        buck.assert_not_called()

    def test_support_family_and_implicit_manual_execution_refuse_before_buck(self):
        data = self.mixed_metadata()
        for command in (['test-native', '//pkg:unit_helper'],):
            with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
                 self.assertRaisesRegex(ValueError, 'support_process'):
                workflow.main(command)
            buck.assert_not_called()
        sole = self.metadata(ROSTER)
        entry = sole['execution_families']['//pkg:unit']
        entry['contract']['families']['default']['disposition'] = 'manual_measurement'
        entry['targets']['default']['disposition'] = 'manual_measurement'
        with patch.object(workflow, 'roster', return_value=sole), patch.object(workflow, 'buck') as buck, \
             self.assertRaisesRegex(ValueError, 'requires explicit --execution-family'):
            workflow.main(['test-lib', 'example'])
        buck.assert_not_called()

    def test_retired_alias_refuses_with_owner_issued_replacement_targets(self):
        data = self.mixed_metadata()
        data['retired_aliases']['//pkg:old'] = ['//pkg:unit_ordinary', '//pkg:unit_live']
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
             self.assertRaisesRegex(ValueError, 'just test-native //pkg:unit_ordinary'):
            workflow.main(['test-native', '//pkg:old'])
        buck.assert_not_called()

    def test_suite_plan_and_execution_cover_complete_ordinary_families_and_report_roles(self):
        data = self.mixed_metadata(integration=True)
        entry = data['execution_families']['//pkg:scenario_binary']
        entry['contract']['families']['additional'] = {
            'compiler': 'none', 'isolation': 'process', 'resource_env': [], 'env': {},
            'disposition': 'ordinary', 'members': {'modules': ['other']}}
        entry['targets']['additional'] = {'target': '//pkg:scenario_additional', 'disposition': 'ordinary'}
        expected = ['//pkg:scenario_additional', '//pkg:scenario_ordinary']
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
             contextlib.redirect_stdout(io.StringIO()) as plan, contextlib.redirect_stderr(io.StringIO()) as omissions:
            self.assertEqual(workflow.main(['suite-plan', 'example']), 0)
        buck.assert_not_called()
        self.assertEqual(plan.getvalue().splitlines(), expected)
        report = omissions.getvalue()
        self.assertIn('manual_measurement not executed / not qualified: just test-native //pkg:scenario_live', report)
        self.assertIn('support_process not executed / not qualified: //pkg:scenario_helper (owning parent process only)', report)
        self.assertIn('case count requires actual libtest discovery', report)
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck', return_value=0) as buck, \
             contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main(['suite', 'example']), 0)
        self.assertEqual(buck.call_args.args, ('test', expected))

    def test_verify_uses_canonical_ordinary_roster_without_generic_mixed_guard_or_alias(self):
        data = self.mixed_metadata(integration=True)
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck', return_value=0) as buck, \
             patch.object(workflow.subprocess, 'run', side_effect=verify_query), \
             contextlib.redirect_stderr(io.StringIO()) as omissions:
            self.assertEqual(workflow.main(['verify']), 0)
        targets = buck.call_args.args[1]
        self.assertIn('//pkg:scenario_ordinary', targets)
        for excluded in ('//pkg:scenario', '//pkg:scenario_live', '//pkg:scenario_helper', '//pkg:selected_alias'):
            self.assertNotIn(excluded, targets)
        self.assertIn('support_process not executed', omissions.getvalue())

    def test_missing_registered_binary_contract_cannot_escape_through_native_raw_target(self):
        data = self.metadata(ROSTER)
        del data['execution_families']['//pkg:unit']
        with patch.object(workflow, 'roster', return_value=data), patch.object(workflow, 'buck') as buck, \
             self.assertRaisesRegex(ValueError, 'missing canonical execution family'):
            workflow.main(['test-native', '//pkg:unit'])
        buck.assert_not_called()

    def test_production_binary_cannot_be_used_as_a_test_family_or_alias(self):
        packages = copy.deepcopy(ROSTER)
        packages["example"]["binaries"]["tool"] = {
            "build": "//pkg:tool", "test_build": "//pkg:tool_tests_binary",
            "test": "//pkg:tool_tests"}
        for collision in ("binary", "family", "alias"):
            data = self.metadata(packages)
            entry = data["execution_families"]["//pkg:tool_tests_binary"]
            if collision == "binary":
                data["execution_families"]["//pkg:tool"] = data["execution_families"].pop("//pkg:tool_tests_binary")
                entry["contract"]["binary"] = "//pkg:tool"
            elif collision == "family":
                entry["targets"]["default"]["target"] = "root//pkg:tool"
            else:
                entry["aliases"]["//pkg:tool"] = {"family": "default", "tests": ["suite::case"]}
            commands = (["test-bin", "example", "tool"], ["test-native", "//pkg:tool_tests"])
            for command in commands:
                with self.subTest(collision=collision, command=command), \
                     patch.object(workflow, "roster", return_value=data), \
                     patch.object(workflow, "buck") as buck, \
                     self.assertRaisesRegex(ValueError, "names a production binary"):
                    workflow.main([*command, "--exact", "suite::case", "--expected-count", "1"])
                buck.assert_not_called()

    def invoke(self, arguments, result=0):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck", return_value=result) as buck:
            status = workflow.main(arguments)
            return status, buck.call_args_list

    def test_manual_measurement_disposition_preserves_direct_target_and_excludes_broad_suite(self):
        packages = copy.deepcopy(ROSTER)
        packages['example']['integration']['manual'] = {
            'test': '//pkg:manual', 'test_build': '//pkg:manual_binary',
            'execution_disposition': 'manual_measurement'}
        with patch.object(workflow, 'roster', return_value=self.metadata(packages)), \
             patch.object(workflow, 'buck', return_value=0) as buck, \
             contextlib.redirect_stderr(io.StringIO()) as report:
            self.assertEqual(workflow.main(['suite', 'example']), 0)
            self.assertEqual(buck.call_args.args[1], ['//pkg:scenario'])
            self.assertIn('not executed / not qualified: just test-native //pkg:manual', report.getvalue())
            self.assertEqual(workflow.main(['test-native', '//pkg:manual', '--ignored',
                                            '--exact', 'case', '--expected-count', '1']), 0)
            self.assertIn('//pkg:manual', buck.call_args.args[1])

    def test_manual_only_suite_does_not_report_empty_execution_as_pass(self):
        packages = copy.deepcopy(ROSTER)
        packages['example']['integration']['scenario']['execution_disposition'] = 'manual_measurement'
        with patch.object(workflow, 'roster', return_value=self.metadata(packages)), \
             patch.object(workflow, 'buck') as buck, \
             contextlib.redirect_stderr(io.StringIO()), self.assertRaisesRegex(ValueError, 'no registered'):
            workflow.main(['suite', 'example'])
        buck.assert_not_called()

    def test_unknown_execution_disposition_refuses_broad_suite(self):
        packages = copy.deepcopy(ROSTER)
        packages['example']['integration']['scenario']['execution_disposition'] = 'guess'
        with patch.object(workflow, 'roster', return_value=self.metadata(packages)), \
             patch.object(workflow, 'buck') as buck, self.assertRaisesRegex(ValueError, 'disposition'):
            workflow.main(['suite', 'example'])
        buck.assert_not_called()

    def test_quick_builds_declared_compile_only_library_and_executes_remaining_suite(self):
        packages = copy.deepcopy(ROSTER)
        packages["compile_only"] = {"libraries": {"leaf": {"build": "//leaf:library"}},
                                    "binaries": {}, "integration": {}}
        for build_status in (0, 7):
            with self.subTest(build_status=build_status), patch.object(workflow, "QUICK_PACKAGES", ("compile_only", "example")), patch.object(workflow, "roster", return_value=self.metadata(packages)), patch.object(workflow, "buck", side_effect=[build_status, 0]) as buck, contextlib.redirect_stderr(io.StringIO()) as report:
                self.assertEqual(workflow.main(["quick"]), build_status)
                self.assertEqual([call.args for call in buck.call_args_list],
                                 [("build", ["//leaf:library"]), ("test", ["//pkg:unit_all"])])
                self.assertIn("Quick compile-only targets:\n//leaf:library", report.getvalue())

    def test_quick_refuses_incomplete_harness_metadata_before_launch(self):
        packages = copy.deepcopy(ROSTER)
        del packages["example"]["libraries"]["example"]["test_build"]
        with patch.object(workflow, "QUICK_PACKAGES", ("example",)), patch.object(workflow, "roster", return_value=self.metadata(packages)), patch.object(workflow, "buck") as buck:
            with self.assertRaisesRegex(ValueError, "missing native target labels"):
                workflow.main(["quick"])
            buck.assert_not_called()

    def test_passing_details_is_a_buck_test_option_before_labels(self):
        with patch.object(workflow.subprocess, "call", return_value=0) as call, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.buck("test", ["//pkg:corpus"], print_passing_details=True), 0)
        args = call.call_args.args[0]
        self.assertLess(args.index("--print-passing-details"), args.index("//pkg:corpus"))
        self.assertNotIn("--", args)
        with patch.object(workflow.subprocess, "call") as call:
            with self.assertRaisesRegex(ValueError, "Buck test"):
                workflow.buck("build", ["//pkg:corpus"], print_passing_details=True)
            call.assert_not_called()

    def test_focused_execution_uses_declared_runinfo_and_retains_exact_count(self):
        status, calls = self.invoke(["test-target", "example", "scenario", "--", "--exact", "scenario::valid", "--expected-count", "1"])
        self.assertEqual(status, 0)
        self.assertEqual(calls[0].args, ("run", ["//pkg:scenario"], ["--exact", "scenario::valid", "--expected-count", "1"]))

    def test_default_library_runs_counted_wrapper(self):
        status, calls = self.invoke(["test-lib", "example"])
        self.assertEqual(calls[0].args, ("test", ["//pkg:unit_all"], []))

    def test_malformed_libtest_arguments_refuse_before_any_buck_invocation(self):
        packages = copy.deepcopy(ROSTER)
        packages["example"]["binaries"]["tool"] = {
            "build": "//pkg:tool", "test_build": "//pkg:tool_tests_binary",
            "test": "//pkg:tool_tests"}
        commands = (["test-lib", "example"], ["test-target", "example", "scenario"],
                    ["test-bin", "example", "tool"])
        malformed = (["--filter", "case"], ["--exact"], ["--exact", "case"],
                     ["--exact", "case", "--exact", "case", "--expected-count", "2"],
                     ["--expected-count", "0"], ["--jobs", "0"], ["--timeout", "nan"])
        for command in commands:
            for arguments in malformed:
                with self.subTest(command=command, arguments=arguments):
                    with patch.object(workflow, "roster", return_value=self.metadata(packages)), \
                         patch.object(workflow, "buck") as buck, \
                         contextlib.redirect_stderr(io.StringIO()):
                        with self.assertRaises(SystemExit) as refused:
                            workflow.main([*command, *arguments])
                        self.assertEqual(refused.exception.code, 2)
                        buck.assert_not_called()

    def test_repeated_exact_names_reach_the_selected_runner_unchanged(self):
        packages = copy.deepcopy(ROSTER)
        packages["example"]["binaries"]["tool"] = {
            "build": "//pkg:tool", "test_build": "//pkg:tool_tests_binary",
            "test": "//pkg:tool_tests"}
        commands = ((["test-lib", "example"], "//pkg:unit_all"),
                    (["test-target", "example", "scenario"], "//pkg:scenario"),
                    (["test-bin", "example", "tool"], "//pkg:tool_tests"))
        arguments = ["--exact", "suite::first", "--exact", "suite::second",
                     "--expected-count", "2"]
        for command, label in commands:
            with self.subTest(command=command), \
                 patch.object(workflow, "roster", return_value=self.metadata(packages)), \
                 patch.object(workflow, "buck", return_value=0) as buck:
                self.assertEqual(workflow.main([*command, "--", *arguments]), 0)
                buck.assert_called_once_with("run", [label], arguments, profile="fast-dev")

    def test_unknown_target_and_retired_expression_refuse_before_buck(self):
        for arguments in (["test-target", "example", "unknown"], ["test-lib", "example", "test(valid)"]):
            with self.subTest(arguments=arguments), patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck") as buck:
                with self.assertRaises(ValueError):
                    workflow.main(arguments)
                buck.assert_not_called()

    def test_compile_check_does_not_execute_harnesses(self):
        _, calls = self.invoke(["check"])
        self.assertEqual(calls[0].args, ("build", ["//pkg:example", "//pkg:scenario_binary", "//pkg:unit"]))

    def test_typecheck_skips_unit_compilation_until_selected(self):
        with patch.object(workflow, "roster", return_value=self.mixed_metadata()), \
             patch.object(workflow, "buck", return_value=0) as buck, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main(["typecheck", "example"]), 0)
            buck.assert_called_once_with("build", ["//pkg:example[check]"], profile="fast-dev")
            buck.reset_mock()
            self.assertEqual(workflow.main(["typecheck", "//pkg:unit"]), 0)
            buck.assert_called_once_with("build", ["//pkg:unit[check]"], profile="fast-dev")

    def test_typecheck_can_include_the_unit_harness(self):
        data = self.mixed_metadata()
        data["packages"]["example"]["binaries"]["cli"] = {"build": "//pkg:cli"}
        with patch.object(workflow, "roster", return_value=data), \
             patch.object(workflow, "buck", return_value=7) as buck, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main(["typecheck", "--with-unit-tests", "example", "example"]), 7)
        buck.assert_called_once_with("build", ["//pkg:example[check]", "//pkg:unit[check]"], profile="fast-dev")

    def test_typecheck_accepts_exact_build_labels_and_packages_without_unit_or_library_targets(self):
        packages = copy.deepcopy(ROSTER)
        packages["derive"] = {"libraries": {"derive": {"build": "//derive:derive"}}, "binaries": {}, "integration": {}}
        packages["cli"] = {"libraries": {}, "integration": {}, "binaries": {"cli": {
            "build": "//cli:cli", "test": "//cli:tests", "test_build": "//cli:unit"}}}
        with patch.object(workflow, "roster", return_value=self.metadata(packages)), \
             patch.object(workflow, "buck", return_value=0) as buck, contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main(["--profile", "debug", "typecheck", "derive", "cli",
                                            "root//pkg:scenario_binary"]), 0)
        buck.assert_called_once_with("build", ["//cli:cli[check]", "//derive:derive[check]",
                                               "//pkg:scenario_binary[check]"], profile="debug")

    def test_typecheck_refuses_empty_unknown_and_execution_selectors_before_buck(self):
        for args in ([], ["unknown"], ["example", "//pkg:unknown"], ["//pkg:unit_all"], ["//pkg:unit[check]"]):
            with self.subTest(args=args), patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
                 patch.object(workflow, "buck") as buck, contextlib.redirect_stderr(io.StringIO()), \
                 self.assertRaises(ValueError if args else SystemExit):
                workflow.main(["typecheck", *args])
            buck.assert_not_called()

    def test_package_check_compiles_all_consumer_kinds_without_unselected_packages(self):
        packages = copy.deepcopy(ROSTER)
        packages["example"]["binaries"]["tool"] = {
            "build": "//pkg:tool", "test": "//pkg:tool_tests", "test_build": "//pkg:tool_tests_binary"}
        packages["example"]["binaries"]["without_harness"] = {"build": "//pkg:without_harness"}
        packages["unselected"] = {"libraries": {"other": {"build": "//other:other"}}, "binaries": {}, "integration": {}}
        expected = ["//pkg:example", "//pkg:scenario_binary", "//pkg:tool", "//pkg:tool_tests_binary", "//pkg:unit", "//pkg:without_harness"]
        with patch.object(workflow, "roster", return_value=self.metadata(packages)), patch.object(workflow, "buck", return_value=0) as buck, contextlib.redirect_stderr(io.StringIO()) as report:
            self.assertEqual(workflow.main(["check", "example", "example"]), 0)
        self.assertEqual(buck.call_args.args, ("build", expected))
        self.assertEqual(report.getvalue().splitlines()[1:], expected)

    def test_compile_plan_prints_the_same_selection_without_launching_buck(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck") as buck, contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(workflow.main(["check-plan", "example"]), 0)
        buck.assert_not_called()
        self.assertEqual(output.getvalue().splitlines(), workflow.compile_labels(ROSTER, ["example"]))

    def test_unknown_package_and_kind_refuse_before_compile(self):
        packages = copy.deepcopy(ROSTER)
        packages["example"]["invented"] = {"hidden_consumer": {"build": "//pkg:hidden"}}
        for roster, arguments in ((ROSTER, ["check", "missing"]), (ROSTER, ["check-plan", "missing"]), (packages, ["check", "example"])):
            with self.subTest(arguments=arguments), patch.object(workflow, "roster", return_value=self.metadata(roster)), patch.object(workflow, "buck") as buck:
                with self.assertRaises(ValueError):
                    workflow.main(arguments)
                buck.assert_not_called()
        with self.assertRaisesRegex(ValueError, "target kind"):
            workflow.package_target(ROSTER, "example", "unit_tests")

    def test_missing_or_invalid_compile_labels_cannot_silently_skip_a_consumer(self):
        for kind, name, key in (("libraries", "example", "build"), ("libraries", "example", "test_build"), ("integration", "scenario", "test_build"), ("integration", "scenario", "test")):
            for invalid in (None, "", "//pkg:", "unit_tests"):
                packages = copy.deepcopy(ROSTER)
                if invalid is None:
                    del packages["example"][kind][name][key]
                else:
                    packages["example"][kind][name][key] = invalid
                with self.subTest(kind=kind, key=key, invalid=invalid), patch.object(workflow, "roster", return_value=self.metadata(packages)), patch.object(workflow, "buck") as buck:
                    with self.assertRaises(ValueError):
                        workflow.main(["check", "example"])
                    buck.assert_not_called()

    def test_fixture_action_failure_preserved_and_cohort_still_attempted(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck", side_effect=[7, 0]) as buck:
            self.assertEqual(workflow.main(["fixtures-check", "containers-contract"]), 7)
            self.assertEqual(buck.call_args_list[1].args, ("test", ["//bridge/haskell:corpus_containers_contract_test"]))
            self.assertTrue(buck.call_args_list[1].kwargs["print_passing_details"])

    def test_fresh_corpus_forwards_its_declared_executor_budget_only_to_that_suite(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
             patch.object(workflow.subprocess, "run", side_effect=verify_query) as query, \
             patch.object(workflow.subprocess, "call", side_effect=[0, 7, 0]) as launch:
            status = workflow.main(["fixtures-check", "suite", "text-contract"])
        self.assertEqual(status, 7)
        self.assertEqual(query.call_args.args[0][-4:], ["--json", "--output-attribute", "^test_rule_timeout_ms$", FRESH_CORPUS])
        fresh, other = [call.args[0] for call in launch.call_args_list[1:]]
        self.assertEqual(fresh[-4:], [FRESH_CORPUS, "--", "--timeout", "42"])
        self.assertEqual(other[-1], "//bridge/haskell:corpus_text_contract_test")
        self.assertNotIn("--timeout", other)

    def test_duplicate_cohorts_and_missing_suite_refuse_without_fallback(self):
        for arguments in (["fixtures-check", "suite", "suite"], ["suite", "missing"]):
            with self.subTest(arguments=arguments), patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck") as buck:
                with self.assertRaises(ValueError):
                    workflow.main(arguments)
                buck.assert_not_called()

    def test_verify_discovers_haskell_suite_targets_from_the_native_graph(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck", return_value=0) as buck, patch.object(workflow.subprocess, "run", side_effect=verify_query) as query:
            self.assertEqual(workflow.main(["verify"]), 0)
        self.assertIn("haskell_component_suite", query.call_args_list[0].args[0][-1])
        self.assertIn("root//bridge/haskell:control", buck.call_args_list[-1].args[1])

    def test_verify_refuses_empty_haskell_graph_selection(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), patch.object(workflow, "buck", return_value=0) as buck, patch.object(workflow.subprocess, "run", return_value=types.SimpleNamespace(stdout="")):
            with self.assertRaisesRegex(ValueError, "no valid owning targets"):
                workflow.main(["verify"])
            buck.assert_called_once_with("build", ["//bridge/protocol:snapshots_check"], profile="fast-dev")

    def test_verify_stops_before_discovery_or_other_work_when_protocol_mirrors_differ(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
             patch.object(workflow, "buck", return_value=1) as buck, \
             patch.object(workflow.subprocess, "run") as query:
            self.assertEqual(workflow.main(["verify"]), 1)
        buck.assert_called_once_with("build", ["//bridge/protocol:snapshots_check"], profile="fast-dev")
        query.assert_not_called()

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

    def test_buck_run_separates_runner_arguments_from_buck_options(self):
        with patch.object(workflow.subprocess, "call", return_value=0) as call:
            workflow.buck("run", ["//pkg:scenario"], ["--exact", "scenario::valid"])
        self.assertEqual(call.call_args.args[0][-4:], ["//pkg:scenario", "--", "--exact", "scenario::valid"])

    def resolved_command(self, arguments):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
             patch.object(workflow.subprocess, "call", return_value=0) as call, \
             contextlib.redirect_stderr(io.StringIO()) as report:
            self.assertEqual(workflow.main(arguments), 0)
        return call.call_args.args[0], report.getvalue()

    def test_profile_is_explicit_and_reported_in_actual_focused_buck_argv(self):
        for profile in workflow.PROFILES:
            with self.subTest(profile=profile):
                command, report = self.resolved_command([
                    "--profile", profile, "test-target", "example", "scenario",
                    "--", "--exact", "scenario::valid", "--expected-count", "1",
                ])
                self.assertEqual(command[2:9], [
                    "run", "--local-only", "-c", "remote.enabled=false",
                    "-c", f"tidepool.profile={profile}", "//pkg:scenario",
                ])
                self.assertEqual(command[9:], [
                    "--", "--exact", "scenario::valid", "--expected-count", "1",
                ])
                self.assertIn(f"Tidepool native profile: {profile}", report)

    def test_library_default_ignores_ambient_profile_requests(self):
        with patch.dict(os.environ, {"TIDEPOOL_NATIVE_PROFILE": "production"}):
            command, report = self.resolved_command(["test-lib", "example"])
        self.assertIn("tidepool.profile=fast-dev", command)
        self.assertNotIn("tidepool.profile=production", command)
        self.assertIn("Tidepool native profile: fast-dev", report)

    def test_native_target_retains_runner_arguments_without_roster_discovery(self):
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)) as roster, \
             patch.object(workflow.subprocess, "call", return_value=0) as call, \
             contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main([
                "--profile", "production", "test-native", "//native:case",
                "--", "--pattern", "one leaf",
            ]), 0)
            roster.assert_called_once()
        command = call.call_args.args[0]
        self.assertEqual(command[-4:], ["//native:case", "--", "--pattern", "one leaf"])
        self.assertIn("tidepool.profile=production", command)

    def test_invalid_profile_refuses_before_native_launch(self):
        with patch.object(workflow.subprocess, "call") as call, \
             contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as refused:
                workflow.main(["--profile", "unknown", "test-lib", "example"])
        self.assertEqual(refused.exception.code, 2)
        call.assert_not_called()

    def test_discovery_and_compile_only_selection_use_the_explicit_profile(self):
        for arguments in (["test-list", "example", "libraries"], ["check"]):
            with self.subTest(arguments=arguments):
                command, _ = self.resolved_command(["--profile", "debug", *arguments])
                self.assertIn("tidepool.profile=debug", command)
        with patch.object(workflow, "roster", return_value=self.metadata(ROSTER)), \
             patch.object(workflow.subprocess, "call", return_value=0) as call, \
             patch.object(workflow.subprocess, "run", side_effect=verify_query) as query, \
             contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(workflow.main(["--profile", "production", "verify"]), 0)
        self.assertIn("tidepool.profile=production", query.call_args.args[0])
        for launch in call.call_args_list:
            self.assertIn("tidepool.profile=production", launch.args[0])


if __name__ == "__main__":
    unittest.main()
