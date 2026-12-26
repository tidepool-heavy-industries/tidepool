"""Exercise the authored Rust declarations through the Buck macros and runner policy."""

from copy import deepcopy
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

from scripts.tests.test_buck2_profiles import resolve as profile_rules

ROOT = Path(__file__).resolve().parents[2]


def load_module(path):
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


with patch.object(sys, "path", [str(ROOT / "scripts"), *sys.path]):
    graph = load_module(ROOT / "scripts/check-rust-graph.py")
policy = load_module(ROOT / "build/rust/execution-contract.py")
runner = load_module(ROOT / "build/rust/isolated-libtest.py")


def options(args, option):
    return [args[i + 1] for i, item in enumerate(args) if item == option]


class FirstPartySources(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        members = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["members"]
        cls.packages = {path: graph.read_rules(ROOT / path / "BUCK") for path in members}

    def rule(self, directory, name, macro=None):
        kind, rule = self.packages[directory][name]
        if macro:
            self.assertEqual(kind, macro, f"//{directory}:{name}")
        return rule

    def sources(self, directory, target):
        group = self.rule(directory, target)["srcs_filegroup"].removeprefix(":")
        return self.rule(directory, group, "rust_filegroup")["mapped_srcs"]

    def contract(self, directory, target):
        label = self.rule(directory, target)["execution_contract"].removeprefix(":")
        rule = self.rule(directory, label, "test_execution_contract")
        return policy.validate_contract(json.loads(rule["requirements_json"]))

    def assert_owners(self, directory, target, cases):
        families = self.contract(directory, target)["families"]
        for case, expected in cases.items():
            owners = [name for name, family in families.items() if policy.family_matches(family, case)]
            self.assertEqual(owners, [expected], case)

    def test_duplicate_names_and_dynamic_contracts_refuse_inspection(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "BUCK"
            path.write_text('rust_filegroup(name = "lib")\ntidepool_rust_library(name = "lib")\n')
            with self.assertRaisesRegex(ValueError, "duplicate Buck target"):
                graph.read_rules(path)
            path.write_text('test_execution_contract(name = "contract", requirements_json = lookup())\n')
            with self.assertRaisesRegex(ValueError, "requirements_json"):
                graph.read_rules(path)

    def test_only_reviewed_pure_units_share_a_process(self):
        grouped = set()
        namespace, calls = profile_rules("fast-dev")
        for directory, rules in self.packages.items():
            for macro, rule in rules.values():
                if not rule.get("grouped"):
                    continue
                self.assertEqual(macro, "tidepool_rust_test")
                name = rule["name"]
                grouped.add((directory, name))
                for key in ("resources", "resource_env", "haskell_worker", "execution_contract",
                            "execution_family", "companion_executables"):
                    self.assertNotIn(key, rule, name)
                calls.clear()
                namespace[macro](**rule)
                wrappers = {entry["name"]: entry for kind, entry in calls if kind == "runner"}
                self.assertEqual(set(wrappers), {name, *rule.get("aliases", {})})
                for label, wrapper in wrappers.items():
                    self.assertEqual(wrapper["test"], "//build/rust:pure_libtest")
                    self.assertEqual(wrapper["args"][0], f"$(location :{name}_binary)")
                    cases = [] if label == name else rule["aliases"][label]
                    self.assertEqual(options(wrapper["args"], "--declared-exact"), cases)
                    if cases:
                        self.assertEqual(options(wrapper["args"], "--declared-jobs"), ["1"])
                        self.assertEqual(options(wrapper["args"], "--declared-timeout"), ["600"])
                        self.assertEqual(wrapper["test_rule_timeout_ms"], 14400000)
                    self.assertEqual(len(cases), len(set(cases)), label)
                    self.assertEqual(wrapper["labels"], ["tidepool_ordinary" if label == name else "tidepool_alias", f"test_binary=:{name}_binary"])
        self.assertEqual(grouped, {
            ("exomonad/workspace", "exomonad_workspace_unit_tests"),
            ("exomonad/model", "exomonad_model_unit_tests"),
            ("exomonad/run-state", "exomonad_run_state_unit_tests"),
        })

    def test_every_family_has_one_canonical_runner_with_its_declared_inputs(self):
        namespace, calls = profile_rules("fast-dev")
        namespace["executable_companions"] = lambda **kwargs: None
        for directory, rules in self.packages.items():
            contracts = {":" + name: policy.validate_contract(json.loads(rule["requirements_json"]))
                         for name, (macro, rule) in rules.items() if macro == "test_execution_contract"}
            expected = {(label, family) for label, contract in contracts.items()
                        for family in contract["families"]}
            seen = set()
            labels = set(rules)
            for name, (macro, rule) in rules.items():
                if macro not in ("tidepool_rust_test", "tidepool_rust_test_cases") or rule.get("grouped"):
                    continue
                with self.subTest(target=f"//{directory}:{name}"):
                    label = rule["execution_contract"]
                    contract = contracts[label]
                    binary = rule.get("binary", ":" + name + "_binary")
                    self.assertEqual(contract["binary"], "//" + directory + binary)
                    family_name = rule.get("execution_family")
                    calls.clear()
                    namespace[macro](**rule)
                    wrappers = {entry["name"]: entry for kind, entry in calls if kind == "runner"}
                    if not family_name:
                        # A mixed libtest has no implicit union of runtime inputs.
                        with self.assertRaisesRegex(ValueError, "requires a named family"):
                            policy.resolve_family(contract)
                        for key in ("resource_env", "resources", "haskell_worker"):
                            self.assertNotIn(key, rule)
                        self.assertFalse(wrappers)
                        continue
                    family = policy.resolve_family(contract, family_name)
                    self.assertEqual(rule.get("disposition", "ordinary"), family["disposition"])
                    if not rule.get("exact_tests"):
                        self.assertNotIn((label, family_name), seen)
                        seen.add((label, family_name))
                    self.assertEqual(rule.get("haskell_worker", False), family["compiler"] != "none")
                    aliases = rule.get("aliases", {})
                    self.assertFalse(labels.intersection(aliases))
                    labels.update(aliases)
                    self.assertEqual(set(wrappers), {name, *aliases})
                    for target, wrapper in wrappers.items():
                        args = wrapper["args"]
                        disposition = family["disposition"] if target == name else "alias"
                        self.assertEqual(wrapper["labels"], ["tidepool_" + disposition, "test_binary=" + binary])
                        self.assertEqual(wrapper["env"], wrappers[name]["env"])
                        self.assertEqual(wrapper["resources"], wrappers[name]["resources"])
                        self.assertEqual(options(args, "--execution-contract"), [f"$(location {label})"])
                        self.assertEqual(options(args, "--execution-family"), [family_name])
                        self.assertCountEqual(options(args, "--resource-env"), family["resource_env"])
                        cases = rule.get("exact_tests", []) if target == name else rule["aliases"][target]
                        self.assertEqual(options(args, "--declared-exact"), cases, target)
                        if cases:
                            self.assertEqual(options(args, "--declared-count"), [str(len(cases))], target)
                            self.assertEqual(len(set(cases)), len(cases), target)
                            for case in cases:
                                owners = [key for key, owner in contract["families"].items()
                                          if policy.family_matches(owner, case)]
                                self.assertEqual(owners, [family_name], (target, case))
            self.assertEqual(seen, expected, directory)

    def test_missing_contract_and_miscounted_selection_are_rejected(self):
        namespace, _ = profile_rules("fast-dev")
        cases = namespace["tidepool_rust_test_cases"]
        for family in ("ordinary", None):
            with self.subTest(family=family), self.assertRaisesRegex(ValueError, "contract"):
                cases(name="missing", binary=":binary", execution_family=family)
        with self.assertRaisesRegex(ValueError, "expected_count"):
            cases(name="wrong_count", binary=":binary", execution_contract=":contract",
                  execution_family="ordinary", exact_tests=["module::example"], expected_count=2)

    def test_empty_alias_cannot_expand_into_the_full_suite(self):
        namespace, _ = profile_rules("fast-dev")
        for options in ({"grouped": True}, {"execution_contract": ":contract", "execution_family": "ordinary"}):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "empty test alias"):
                namespace["tidepool_rust_test_cases"](
                    name="suite", binary=":binary", aliases={"subset": []}, **options)

    def test_grouping_rejects_resource_or_process_requirements(self):
        namespace, _ = profile_rules("fast-dev")
        for options in ({"resource_env": {"REQUIRED": "$(location :asset)"}},
                        {"companion_executables": {"helper": ":helper"}}, {"haskell_worker": True},
                        {"disposition": "support_process"}, {"ignored": True}):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "self-contained"):
                namespace["tidepool_rust_test_cases"](name="suite", binary=":binary", grouped=True, **options)

    def test_codegen_measurements_have_exclusive_runtime_fixture_ownership(self):
        directory = "tidepool/codegen"
        cpu = self.rule(directory, "tidepool_codegen_cpu_measurements_tests")
        compiler = self.rule(directory, "tidepool_codegen_measurements_tests")
        self.assertEqual(cpu["binary"], compiler["binary"])
        binary = self.rule(directory, "tidepool_codegen_unit_tests")
        for target in (cpu, binary):
            for key in ("resources", "resource_env", "haskell_worker"):
                self.assertNotIn(key, target)
        self.assertFalse(any("//bridge/haskell:" in dep for dep in binary["deps"]))
        self.assertEqual(binary["named_deps"]["prepared_md5_native"], ":prepared_md5_native")
        self.assertEqual(compiler["resource_env"], {
            "TIDEPOOL_FREER_RESUME_FIXTURE_DIR": "$(location //bridge/haskell:freer_resume_prepared)",
        })
        contract = self.contract(directory, binary["name"])
        self.assertEqual(contract["families"]["cpu_measurements"]["disposition"], "manual_measurement")
        prefix = "prepared_program::foreign_apply_tests::measurements::"
        numeric = [prefix + "execution_cpu_budget_paired_overhead", prefix + "execution_cpu_budget_interval_sweep"]
        dispatch = prefix + "foreign_dispatch_cost_on_freer_artifact"
        names = [module + "::fixture" for module in contract["families"]["ordinary"]["members"]["modules"]]
        assignment = policy.validate_discovery(contract, names + numeric + [dispatch])
        self.assertEqual(assignment[dispatch], "measurements")
        self.assertTrue(all(assignment[name] == "cpu_measurements" for name in numeric))
        self.assertTrue(all(assignment[name] == "ordinary" for name in names))
        crossed = deepcopy(contract)
        crossed["families"]["measurements"]["members"]["exclude_exact"] = []
        del contract["families"]["cpu_measurements"]
        for invalid in (crossed, contract):
            with self.assertRaisesRegex(ValueError, "must match exactly one family"):
                policy.validate_discovery(invalid, assignment)

    def test_host_profiles_and_child_processes_keep_distinct_requirements(self):
        directory = "exomonad/host"
        contract = self.contract(directory, "exomonad_host_hosted_tests")
        families = contract["families"]
        minimal, full = families["latency_measurements"], families["measurements"]
        self.assertEqual(minimal["env"]["TIDEPOOL_TEST_TRACE_PROFILE"], "minimal")
        self.assertEqual(full["env"]["TIDEPOOL_TEST_TRACE_PROFILE"], "full")
        for key in ("compiler", "isolation", "resource_env", "disposition"):
            self.assertEqual(minimal[key], full[key])
        self.assertEqual(minimal["compiler"], "owned-rooted")
        self.assertTrue(minimal["members"]["exact"])
        self.assertEqual(set(minimal["members"]["exact"]), set(full["members"]["exclude_exact"]))
        for name in minimal["members"]["exact"]:
            self.assert_owners(directory, "exomonad_host_hosted_tests", {
                name: "latency_measurements", name.removesuffix("_minimal"): "measurements",
            })
        self.assertEqual(families["hosted"]["compiler"], "owned-rooted")
        aliases = self.rule(directory, "exomonad_host_hosted_tests")["aliases"]
        self.assertLessEqual({"facade_host_tests", "facade_recipe_source_capture_test",
                              "facade_prepared_recipe_contract_test"}, aliases.keys())
        self.assertEqual(families["cli"]["compiler"], "rooted")
        self.assert_owners(directory, "exomonad_host_hosted_tests", {
            "exomonad::source::tests::coherent_candidate_single_compile_checks_added_deleted_and_warmed_modules": "hosted",
            "exomonad::source::tests::coherent_source_generation_retains_reads_prompts_and_recovers_without_links": "cli",
        })
        with self.assertRaisesRegex(ValueError, "owning parent"):
            policy.resolve_family(contract, "process_helpers", public_execution=True)
        families["hosted"]["members"]["exclude_modules"].append("unrelated_suite")
        with self.assertRaisesRegex(ValueError, "exclusion module cannot intersect positive membership"):
            policy.validate_contract(contract)

    def test_host_runtime_inputs_stay_out_of_the_shared_compile_action(self):
        directory = "exomonad/host"
        pure = self.rule(directory, "exomonad_host_pure_tests")
        hosted = self.rule(directory, "exomonad_host_hosted_tests")
        browser = self.rule(directory, "exomonad_host_browser_tests")
        self.assertNotIn("TIDEPOOL_EXTRACT", pure["resource_env"])
        self.assertNotIn("TIDEPOOL_TEST_FIXTURE_ROOT", pure["resource_env"])
        self.assertNotIn("//web:dist", pure["resources"])
        self.assertEqual(hosted["resource_env"]["TIDEPOOL_TEST_FIXTURE_ROOT"],
                         "$(location //bridge/testing:haskell_test_fixtures)")
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", hosted["resource_env"])
        self.assertNotIn("LD_LIBRARY_PATH", hosted["resource_env"])
        self.assertNotIn("TIDEPOOL_BROWSER_DRIVER", hosted["resource_env"])
        self.assertIn("TIDEPOOL_BROWSER_DRIVER", browser["resource_env"])
        unit = self.rule(directory, "exomonad_host_unit_tests")
        self.assertIn("//bridge/testing:tidepool_testing", unit["deps"])
        self.assertNotIn("//web:dist", unit["deps"])
        self.assertNotIn("resources", unit)
        measurement = "exomonad/host/src/actor_host/m1_cancel_cell.hs"
        self.assertIn(measurement, unit["test_fixtures"])
        self.assertNotIn(measurement, self.sources(directory, unit["name"]).values())
        for helper in ("m1_cancel_performance.rs", "m1_browser_runner.rs", "test_campaign.rs"):
            path = "src/actor_host/" + helper
            self.assertIn(path, self.sources(directory, unit["name"]))
            self.assertNotIn(path, self.sources(directory, "exomonad_host"))

    def test_runtime_recovery_and_observers_own_the_correct_compiler(self):
        directory, target = "tidepool/runtime", "tidepool_runtime_pure_tests"
        families = self.contract(directory, target)["families"]
        self.assertEqual(families["pure"]["compiler"], "none")
        self.assertEqual(families["owned"]["compiler"], "owned-rooted")
        self.assertEqual(families["fresh_process"]["env"]["TIDEPOOL_TEST_COMPILER_ROTATE_AFTER"], "1")
        self.assertEqual(families["direct_measurements"]["compiler"], "portable")
        self.assertEqual(families["durable_measurements"]["compiler"], "owned-rooted")
        durable = self.rule(directory, "tidepool_runtime_durable_measurements_tests")
        self.assertIsNone(durable["resource_env"]["TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT"])
        self.assertEqual(families["packet_replay"]["disposition"], "manual_measurement")
        self.assertEqual(families["active_only"]["env"]["TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"], "0")
        fresh = "session::resident::exact_recovery_acceptance_tests::"
        observer = "session::turn::scaling_tests::cell_request_observer_tests::"
        self.assert_owners(directory, target, {
            fresh + "initial_public_owner_survives_restart_before_first_cell": "pure",
            fresh + "process_helpers::exact_recovery_fresh_process_child": "process_helpers",
            fresh + "materialization_retraction_attaches_authored_owner_before_publication": "owned",
            fresh + "exact_publication_recovery_in_fresh_worker_preserves_originals_checked_shadows_and_raw_retraction_refusal": "fresh_process",
            observer + "cell_capture_retains_existing_typed_host_timings_in_logical_order": "pure",
            observer + "cell_requests_belong_to_the_sequential_active_cell": "pure",
            "session::turn::scaling_tests::guarded_integer_capture_rejects_wrong_native_result": "owned",
            "session::resident::authored_publication_tests::successor_initialization_refuses_changed_or_released_native_dependencies": "owned",
        })

    def test_toolchain_parent_and_retained_input_families_are_exclusive(self):
        directory, target = "tidepool/toolchain", "tidepool_toolchain_owned_tests"
        self.assert_owners(directory, target, {
            "module_candidates::tests::real_worker_source_boot_products_reuse_and_refuse_changed_boot": "cold_workers",
            "module_candidates::fixture_packets::published_fixture_intent_refuses_malformed_or_combined_selections": "owned",
            "module_candidates::fixture_packets::packet_helpers::source_boot_published_candidate_packet_producer": "packet_helpers",
            "module_candidates::fixture_packets::process_helpers::source_boot_candidate_packet_producer": "process_helpers",
            "recovery_artifacts::tests::process_helpers::materialization_sync_fault_child": "process_helpers",
            "certified_products::tests::measurements::retained_original_package_validation_cost": "retained_diagnostics",
            "module_candidates::codec_measurement::retained_record_codec_measurement": "retained_diagnostics",
            "checked_cell::tests::external_vectors::canonical_input_witness_matches_haskell_original_and_preview": "retained_diagnostics",
            "artifacts::world_value_selection_tests::active_only::real_world_reference_history_restores_same_owner_and_rejects_crossed_ready": "active_only",
        })
        families = self.contract(directory, target)["families"]
        cold = families["cold_workers"]
        self.assertEqual(cold["compiler"], "owned-rooted")
        self.assertEqual(cold["env"]["TIDEPOOL_TEST_COMPILER_ROTATE_AFTER"], "1")
        self.assertIn("TIDEPOOL_SOURCE_BOOT_FIXTURES", cold["resource_env"])
        self.assertEqual(families["packet_helpers"]["compiler"], "owned-rooted")
        self.assertEqual(families["process_helpers"]["disposition"], "support_process")
        self.assertEqual(families["retained_diagnostics"]["disposition"], "manual_measurement")
        proof = self.rule(directory, target)["aliases"]["toolchain_source_proof_pairing_test"]
        self.assertEqual(len(proof), 6)
        self.assertIn("artifacts::source_proof_pairing_tests::source_selected_receipt_pairs_prior_program_support_with_actual_original_proof", proof)

    def test_catalog_resources_reach_the_delegated_child_command(self):
        rule = self.rule("tidepool/toolchain", "tidepool_toolchain_owned_tests")
        namespace, calls = profile_rules("fast-dev")
        namespace["tidepool_rust_test_cases"](**rule)
        wrapper = next(data for kind, data in calls if kind == "runner" and data["name"] == rule["name"])
        declared = options(wrapper["args"], "--resource-env")
        expected = {
            "TIDEPOOL_CATALOG_TEST_PYTHON": sys.executable,
            "TIDEPOOL_CATALOG_QUALIFICATION_SCRIPT": str(ROOT / "build/package/qualification.py"),
        }
        environment = {
            **wrapper["env"], **expected,
            "TIDEPOOL_TEST_SYSTEMD_RUN": sys.executable,
            "TIDEPOOL_TEST_SYSTEMCTL": sys.executable,
            "UNDECLARED_RESOURCE": "/ambient/resource",
        }
        record = {}
        command, _ = runner.delegated_command(
            ["/declared/libtest"], 300, "app.slice", record,
            environment=environment, declared_resources=declared)
        for key, value in expected.items():
            self.assertIn(key, declared)
            self.assertIn("--setenv=" + key + "=" + value, command)
            self.assertIn(key, record["environment_names"])
        self.assertNotIn("UNDECLARED_RESOURCE", record["environment_names"])

    def test_portable_direct_marker_crosses_delegated_environment(self):
        requirement = {"compiler": "portable", "isolation": "delegated", "resource_env": [], "env": {}}
        environment = runner.project_family_environment(requirement, [])
        environment.update({"TIDEPOOL_TEST_SYSTEMD_RUN": sys.executable,
                            "TIDEPOOL_TEST_SYSTEMCTL": sys.executable})
        command, _ = runner.delegated_command([sys.executable], 10, "app.slice", {}, environment=environment)
        self.assertIn("--setenv=TIDEPOOL_EXTRACT_NO_DAEMON=1", command)

    def test_daemon_lifecycle_only_binds_rooted_resources_for_owning_cases(self):
        directory = "tidepool/extract-cmd"
        cases = {
            "portable_case": "portable",
            "compiler_inputs::inputs": "pure",
            "native_fairness::scheduling": "pure",
            "native_fairness::measurements::timing": "measurements",
            "rooted_controls::owned_compiler_case_preserves_isolation_and_confirms_cleanup": "rooted",
            "rooted_controls::process_helpers::child": "process_helpers",
        }
        contract = self.contract(directory, "daemon_integration")
        self.assertEqual(policy.validate_discovery(contract, cases), cases)
        aliases = self.rule(directory, "daemon_integration_rooted_tests")["aliases"]
        self.assertEqual(aliases["owned_compiler_lifecycle_test"], [
            "rooted_controls::owned_compiler_case_preserves_isolation_and_confirms_cleanup",
        ])
        for family in set(cases.values()):
            rule = self.rule(directory, f"daemon_integration_{family}_tests")
            self.assertEqual(rule["execution_family"], family)
            rooted = family in ("rooted", "measurements", "process_helpers")
            self.assertEqual("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG" in rule.get("resource_env", {}), rooted)
            self.assertEqual("//build/package:compiler_service_deployment" in rule.get("resources", []), rooted)

    def test_public_protocol_driver_uses_one_bundle_without_an_outer_compiler(self):
        directory = "exomonad/host"
        group = self.rule(directory, "host_protocol_acceptance")
        family = self.contract(directory, group["name"])["families"]["ordinary"]
        self.assertEqual(family["compiler"], "none")
        self.assertEqual(family["isolation"], "delegated")
        self.assertEqual(group["resource_env"], {
            "EXOMONAD_TEST_RUNTIME_BUNDLE": "$(location //build/package:local_runtime)",
            "EXOMONAD_PERSONA_SEED": "$(location //exomonad/examples/persona:seed)",
            "TIDEPOOL_JEV_SOURCE_DIR": "$(location toolchains//:jev_sources)",
        })
        self.assertNotIn(":exomonad_host", group.get("deps", []))
        self.assertNotIn("//exomonad/host:exomonad_host", group.get("deps", []))
        self.assertEqual(group["jobs"], 1)
        self.assertIn("exomonad/host/tests/support/host_protocol/provider_http.rs", group["required_test_modules"])

    def test_cli_child_has_the_correct_executable_and_compiler(self):
        namespace = self.rule("exomonad/cli", "exomonad_namespace_entry")
        check = self.rule("exomonad/cli", "exomonad_workspace_check")
        for rule in (namespace, check):
            self.assertEqual(rule["compile_env"], {"CARGO_BIN_EXE_exomonad": "$(location //exomonad/cli:exomonad)"})
            self.assertIn("toolchains//:exomonad_runtime_tools", rule["resources"])
            self.assertIn("//build/rust:workspace_git_bundle", rule["resources"])
        self.assertNotIn("TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", namespace["resource_env"])
        for name, value in {
            "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
            "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
            "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT": "$(location //build/package:compiler_service_deployment)/compiler-deployment.json",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin",
        }.items():
            self.assertEqual(check["resource_env"][name], value)
        for name in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(name, check["resource_env"])

    def test_view_companion_uses_the_node_binary(self):
        helper = "exomonad-view-helper"
        binary = self.rule("exomonad/node", helper, "tidepool_rust_binary")
        self.assertIn(":exomonad_node", binary["deps"])
        self.assertEqual(binary["crate_root"], f"exomonad/node/src/bin/{helper}.rs")
        consumers = [self.rule("exomonad/worktree", "worktree")]
        for family in ("ordinary", "delegated", "measurements"):
            consumers.append(self.rule("exomonad/node", f"overlay_rotation_{family}_tests"))
        for consumer in consumers:
            self.assertEqual(consumer["companion_executables"], {helper: "//exomonad/node:" + helper})

    def test_run_map_reader_has_no_host_or_compiler_resources(self):
        directory = "exomonad/run-map"
        group = self.rule(directory, "run_map")
        self.assertIn(":exomonad_run_map", group["deps"])
        self.assertFalse(group.get("resources"))
        self.assertFalse(group.get("resource_env"))
        self.assertFalse(group.get("haskell_worker"))
        self.assertEqual(set(self.sources(directory, "run_map")), {"Cargo.toml", "tests/run_map.rs"})
        self.assertNotIn("tests/run_map.rs", self.sources(directory, "exomonad_run_map"))

    def test_haskell_runtime_fixtures_resolve_to_their_owning_package(self):
        fixtures = self.rule("bridge/testing", "haskell_test_fixtures", "filegroup")["srcs"]
        self.assertIn("exomonad/host/src/actor_host/m1_cancel_cell.hs", fixtures)
        self.assertIn("exomonad/actor/src/fixtures/quoted-agent-provider.hs", fixtures)
        self.assertEqual(fixtures[".exomonad/workspace/Jev/Operators.hs"],
                         "toolchains//:workspace_git_resource[source_Jev_Operators_hs]")
        self.assertEqual(fixtures["exomonad/examples/workspace/.exomonad/AgentSpec.hs"],
                         "//exomonad/examples/workspace:authored_haskell_AgentSpec_hs")
        for path, label in fixtures.items():
            self.assertEqual(str(Path(path)), path)
            self.assertNotIn("..", Path(path).parts)
            self.assertFalse(Path(path).is_absolute())
            if not label.startswith("//"):
                continue
            directory, name = label[2:].split(":")
            if directory in self.packages:
                export = self.rule(directory, name, "export_file")
                self.assertEqual(directory + "/" + export["src"], path)

    def test_exported_haskell_files_keep_their_compiler_filenames(self):
        for directory, rules in self.packages.items():
            for macro, export in rules.values():
                if macro == "export_file" and export.get("src", "").endswith((".hs", ".hs-boot", ".lhs", ".lhs-boot")):
                    self.assertEqual(export["out"], Path(export["src"]).name, directory)

    def test_prepared_program_bytes_remain_runtime_inputs(self):
        for directory, rules in self.packages.items():
            for macro, group in rules.values():
                if macro != "rust_filegroup":
                    continue
                for path in group["mapped_srcs"].values():
                    if path.endswith(".cbor"):
                        self.assertFalse(path.startswith(("bridge/haskell/test-prepared-stg/fixtures/",
                                                          "bridge/haskell/test-execution-schema-encode/fixtures/")),
                                         f"{directory}: prepared programs must be runtime resources: {path}")

    def test_declaration_join_compiler_and_vectors_have_distinct_owners(self):
        directory = "tidepool/toolchain"
        rule = self.rule(directory, "declaration_join_worker")
        self.assertEqual(rule["resource_env"]["TIDEPOOL_GHC"], "$(exe toolchains//:ghc)")
        self.assertEqual(rule["resource_env"]["TIDEPOOL_JOIN_PROOF_BIN"],
                         "$(exe //bridge/haskell:declaration_join_consumer)")
        production = set(self.sources(directory, "tidepool_toolchain").values())
        tests = set(self.sources(directory, "tidepool_toolchain_unit_tests").values())
        vectors = {path for path in tests if "/fixtures/declaration-join/" in path}
        self.assertLessEqual({"join-v2.json", "join-v3.json", "join-v4.cbor", "join-v5.json",
                              "join-typed-v4.cbor", "join-typed-v5.json"},
                             {Path(path).name for path in vectors})
        self.assertFalse(vectors & production)

    def test_facade_build_omits_exomonad_and_browser_inputs(self):
        directory = "bridge/facade"
        inputs = self.rule(directory, "tidepool_build_source_tree", "tidepool_facade_build_inputs")
        self.assertEqual(inputs["haskell_sources"], "//bridge/haskell:stdlib_embedded_sources")
        for name, (_, args) in self.packages[directory].items():
            for forbidden in ("//web:", "//exomonad/", "workspace_gitlink", "facade_embedded_sources", "harness"):
                self.assertNotIn(forbidden, str(args), name)

    def test_only_the_asset_crate_receives_generated_exomonad_sources(self):
        directory = "exomonad/assets"
        self.assertEqual(self.rule("exomonad/host", "host_cargo_manifest", "export_file")["src"], "Cargo.toml")
        inputs = self.rule(directory, "tidepool_build_source_tree", "exomonad_assets_build_inputs")
        self.assertEqual(inputs["workspace_gitlink"], "//build/rust:workspace_gitlink")
        self.assertEqual(inputs["haskell_sources"], "//bridge/haskell:facade_embedded_sources")
        self.assertEqual(inputs["workspace_sources"], "//exomonad/examples/workspace:facade_scaffold_sources")
        run = self.rule(directory, "tidepool_build_script_run", "tidepool_buildscript_run")
        self.assertEqual(run["env"]["TIDEPOOL_EMBED_HASKELL"], "1")
        self.assertEqual(run["env"]["TIDEPOOL_BUILD_SOURCE_ROOT"], ".")
        self.assertIn("src/scaffold_gitlink.rs", self.sources(directory, "tidepool_build_script"))
        self.assertIn("//exomonad/prompts:base_prompt", self.sources(directory, "exomonad_assets"))
        out_dir = "$(location :tidepool_build_script_run[out_dir])"
        self.assertEqual(self.rule(directory, "exomonad_assets")["env"]["OUT_DIR"], out_dir)
        self.assertEqual(self.rule(directory, "exomonad_assets_unit_tests")["compile_env"]["OUT_DIR"], out_dir)
        host = self.rule("exomonad/host", "exomonad_host")
        self.assertIn("//exomonad/assets:exomonad_assets", host["deps"])
        self.assertNotIn("//exomonad/prompts:base_prompt", self.sources("exomonad/host", "exomonad_host"))
        for _, args in self.packages["exomonad/host"].values():
            for field in ("env", "compile_env"):
                self.assertNotIn("OUT_DIR", args.get(field, {}))

    def test_compile_failures_have_paired_controls_and_pinned_diagnostics(self):
        for directory, library in (("tidepool/runtime", "tidepool_runtime"),
                                   ("tidepool/toolchain", "tidepool_toolchain")):
            failures = [rule for kind, rule in self.packages[directory].values() if kind == "rust_compile_fail"]
            self.assertTrue(failures)
            for rule in failures:
                source = Path(rule["source"])
                self.assertEqual(source.parent, Path("tests/compile_fail"))
                self.assertEqual(Path(rule["control"]), Path("tests/compile_pass") / source.name)
                self.assertEqual(Path(rule["expected"]), source.with_suffix(".stderr"))
                self.assertEqual(rule["dependencies"][library], ":" + library)
                self.assertFalse(any("trybuild" in value for value in rule["dependencies"].values()))


if __name__ == "__main__":
    unittest.main()
